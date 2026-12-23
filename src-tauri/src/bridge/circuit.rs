//! The SL UDP circuit: one socket per session and a datagram relay.

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use once_cell::sync::Lazy;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager};
use tokio::net::UdpSocket;
use tokio::task::JoinHandle;

use crate::bridge::session::{self, Action, SessionState};
use crate::codec;
use crate::codec::template::Registry;
use crate::uitext::{ui_err, UiText};

/// A reliable send still waiting on its ack: the framed bytes, when we last sent it (ms), and the attempt count.
type Pending = (Vec<u8>, u64, u8);

/// Everything needed to start a circuit in native engine mode.
pub struct EngineInit {
    pub agent_id: String,
    pub session_uuid: String,
    pub sim_ip: String,
    pub sim_port: u16,
    pub circuit_code: u32,
    pub caps: HashMap<String, String>,
    /// The chats to keep closed from the first packet on (see
    /// `SessionState::closed_chats`); normalized ids.
    pub closed_chats: HashSet<String>,
    /// What the session this one resumes knew of its conversations (see
    /// `Session::take_im_memory`); empty for a fresh login.
    pub im_memory: ImMemory,
    /// Message names the grid listed at login as never valid over UDP (see
    /// `refused_over_udp`).
    pub udp_banned: HashSet<String>,
}

/// What the core remembers of a login's conversations beyond one circuit:
/// the private conversations' lines and history (`chathistory::Threads`) and
/// the stored messages already delivered (`SessionState::offline_seen`).
pub type ImMemory = (crate::bridge::chathistory::Threads, HashSet<u64>);

/// How often a region's seed is asked before its capabilities are given up on.
const SEED_ATTEMPTS: u32 = 30;

/// The wait before a region's seed is asked again, after `failed` attempts
/// that brought nothing: 2, 4, 8 and 16 seconds, then half a minute each
/// time. None once it has been asked often enough.
fn seed_retry_pause(failed: u32) -> Option<Duration> {
    (failed < SEED_ATTEMPTS).then(|| Duration::from_secs((1u64 << failed.min(5)).min(30)))
}

/// The seed capability of the region the circuit is in, and whether it is
/// being asked. A region can take several attempts to hand its capabilities
/// out: an asking that is still going when the region has changed again has
/// to find that out, and one seed needs no two askers.
#[derive(Default)]
struct RegionSeed {
    /// The seed's address, and the simulator's beside it.
    seed: Option<(String, String)>,
    /// Counts the seeds held: an asking goes on only while its own is the last.
    turn: u64,
    asking: bool,
}

impl RegionSeed {
    /// Hold a seed that nobody is asking.
    fn note(&mut self, seed_url: &str, sim_ip: &str) {
        self.seed = Some((seed_url.to_string(), sim_ip.to_string()));
        self.turn += 1;
        self.asking = false;
    }

    /// Begin to ask a seed: the turn to ask it under, or None when that very
    /// seed is being asked already.
    fn begin(&mut self, seed_url: &str, sim_ip: &str) -> Option<u64> {
        let held = self.seed.as_ref().is_some_and(|(url, ip)| url == seed_url && ip == sim_ip);
        if held && self.asking {
            return None;
        }
        self.note(seed_url, sim_ip);
        self.asking = true;
        Some(self.turn)
    }

    /// Whether the asking under `turn` is still the one that counts.
    fn holds(&self, turn: u64) -> bool {
        self.turn == turn
    }

    /// The asking under `turn` is over - unless another has taken its place.
    fn end(&mut self, turn: u64) {
        if self.turn == turn {
            self.asking = false;
        }
    }
}

pub struct Session {
    pub udp: Arc<UdpSocket>,
    pub target: Mutex<SocketAddr>,
    pub local_port: u16,
    seq: AtomicU32,
    tasks: Mutex<Vec<JoinHandle<()>>>,
    /// The parsed message template, used for both encode and decode.
    pub registry: Arc<Registry>,
    /// Engine state when this circuit drives the native session engine (the new
    /// path); `None` when it's the legacy raw-relay path the JS frontend uses.
    engine: Mutex<Option<SessionState>>,
    /// Reliable sends still waiting to be acked, keyed by sequence number.
    awaiting: Mutex<HashMap<u32, Pending>>,
    /// Sequence numbers of inbound reliable packets we still owe an ack for.
    pending_acks: Mutex<Vec<u32>>,
    /// Reliable inbound seqs we've handled recently (seq, received_ms), used to
    /// spot duplicate resends. Purged after 60s; a count cap backstops memory.
    recent_reliable: Mutex<VecDeque<(u32, u64)>>,
    /// Agent ids we recently asked names for (lowercased id -> mono ms), so the
    /// steady radar/roster refresh can't re-request the same unresolved id.
    recent_name_reqs: Mutex<HashMap<String, u64>>,
    /// The active EventQueue long-poll task, swapped out whenever the region
    /// changes, together with what it takes to tell that queue we are done.
    eq_task: Mutex<Option<(JoinHandle<()>, crate::bridge::eventqueue::EqPoll)>>,
    /// Set by `close()`. The socket itself goes away once the aborted tasks
    /// drop their handles; until then, and for any detached helper that still
    /// holds this session, nothing more goes out on the wire.
    closed: AtomicBool,
    /// The sim acknowledged our LogoutRequest (the engine routed LogoutReply),
    /// so a logout can tear the circuit down without waiting out its grace.
    logout_acked: AtomicBool,
    /// Wall-clock ms of the last inbound datagram we accepted, feeding the liveness
    /// watchdog (a silently dead sim sends nothing at all, not even ping checks).
    last_inbound: AtomicU64,
    /// The current region's seed, held from the login on and through every
    /// region change, so that capabilities which did not come, and an event
    /// queue that went away, can be asked for again.
    region_seed: Mutex<RegionSeed>,
    /// How many EventQueue recovery attempts we've made since the last healthy poll,
    /// bounded so a region whose EQ never comes back doesn't retry forever.
    eq_recover: AtomicU32,
    /// Generation counter for the object-properties drain. Each Load bumps this so
    /// any in-flight drain exits and a fresh one can start.
    props_drain_gen: AtomicU64,
    /// When we last started a FINISH_ANIM reply (mono ms). The sim repeats
    /// AvatarAnimation, and one finisher at a time is plenty.
    finish_anim_at: AtomicU64,
    /// A liveness probe after a network change is in flight (see
    /// probe_after_network_change); a second one waits for nothing.
    probing: AtomicBool,
    /// Region names being looked up on the sim's map (see
    /// `lookup_region_name`).
    region_lookups: crate::bridge::map::RegionLookups,
    /// Message names the grid listed at login (`udp_blacklist`) as never valid
    /// over UDP, on top of the ones the template itself marks.
    udp_banned: HashSet<String>,
}

impl Session {
    fn next_seq(&self) -> u32 {
        self.seq.fetch_add(1, Ordering::SeqCst)
    }

    pub async fn send_bytes(&self, bytes: &[u8]) -> usize {
        if self.closed.load(Ordering::SeqCst) {
            return 0;
        }
        let addr = *self.target.lock().unwrap();
        let n = self.udp.send_to(bytes, addr).await.unwrap_or(0);
        crate::bridge::netmeter::note_out(crate::bridge::netmeter::Lane::Udp, n);
        n
    }

    pub fn retarget(&self, addr: SocketAddr) {
        *self.target.lock().unwrap() = addr;
    }

    pub fn sim_ip(&self) -> String {
        self.target.lock().unwrap().ip().to_string()
    }

    /// Tear the circuit down: every background task (reader, resender,
    /// agent-update, net meter, watchdog) and the EventQueue poll are aborted,
    /// the poll is told `done`, and further sends become no-ops. The UDP socket
    /// is owned by those tasks' futures, so it closes as the aborts land. Safe
    /// to call more than once.
    pub fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        for t in self.tasks.lock().unwrap().drain(..) {
            t.abort();
        }
        if let Some((eq, poll)) = self.eq_task.lock().unwrap().take() {
            eq.abort();
            crate::bridge::eventqueue::send_done(poll);
        }
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    /// Whether this circuit is still the one the UI is looking at. A session
    /// that was logged out, replaced by a reconnect, or closed by a relogin is
    /// taken out of the shared state first, so anything it still has to say
    /// (a late watchdog verdict, a dying EventQueue) must not reach the UI.
    pub fn is_live(&self, app: &AppHandle) -> bool {
        let Some(state) = app.try_state::<Arc<crate::bridge::state::AppState>>() else {
            return false;
        };
        match state.active() {
            Some(active) => std::ptr::eq(Arc::as_ptr(&active), self),
            None => false,
        }
    }

    /// Emit a UI event, but only while this is the live session.
    pub fn emit_live(&self, app: &AppHandle, event: &str, payload: Value) {
        if !self.is_live(app) {
            crate::dlog!("circuit: dropped '{event}' from a circuit that is no longer the live session");
            return;
        }
        let _ = app.emit(&format!("minibee-viewer://{event}"), payload);
    }

    /// Wait for the sim's LogoutReply, but no longer than `max`. Returns whether it came.
    pub async fn wait_logout_ack(&self, max: Duration) -> bool {
        let deadline = Instant::now() + max;
        while Instant::now() < deadline {
            if self.logout_acked.load(Ordering::SeqCst) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        self.logout_acked.load(Ordering::SeqCst)
    }

    fn has_engine(&self) -> bool {
        self.engine.lock().unwrap().is_some()
    }

    /// The (agent_id, session_uuid) pair used to build outbound AgentData blocks.
    pub fn agent_ids(&self) -> Option<(String, String)> {
        self.engine
            .lock()
            .unwrap()
            .as_ref()
            .map(|s| (s.agent_id.clone(), s.session_uuid.clone()))
    }

    /// Look up a region capability URL by name.
    pub fn cap(&self, name: &str) -> Option<String> {
        self.engine.lock().unwrap().as_ref().and_then(|s| s.caps.get(name).cloned())
    }

    pub fn last_position(&self) -> Option<[f64; 3]> {
        self.engine.lock().unwrap().as_ref().and_then(|s| s.last_pos)
    }

    pub fn clear_objects_for_teleport(&self, grid_x: i64, grid_y: i64) {
        if let Some(st) = self.engine.lock().unwrap().as_mut() {
            if st.region_grid_x != grid_x || st.region_grid_y != grid_y {
                let here = (st.region_grid_x, st.region_grid_y);
                st.objects.clear_for_teleport(here);
            }
        }
    }

    pub fn is_current_eq(&self, cap_url: &str) -> bool {
        match self.engine.lock().unwrap().as_ref() {
            Some(st) => st.caps.get("EventQueueGet").map(|u| u == cap_url).unwrap_or(false),
            None => false,
        }
    }

    /// The region's capabilities as the engine holds them.
    pub fn caps_map(&self) -> HashMap<String, String> {
        self.engine.lock().unwrap().as_ref().map(|st| st.caps.clone()).unwrap_or_default()
    }

    /// Whether a poll that is still running asks the event queue at `cap_url`.
    pub fn polls_event_queue(&self, cap_url: &str) -> bool {
        let installed = self.eq_task.lock().unwrap();
        installed.as_ref().is_some_and(|(task, poll)| !task.is_finished() && poll.polls(cap_url))
    }

    pub fn circuit_alive(&self) -> bool {
        const RECENTLY_MS: u64 = 60_000;
        mono_ms().saturating_sub(self.last_inbound.load(Ordering::Relaxed)) < RECENTLY_MS
    }

    /// Build an AgentUpdate for where we are, with `extra_flags` OR'd onto the
    /// persistent ones (fly). None before the handshake completes.
    pub fn agent_update_body(&self, extra_flags: u64) -> Option<Value> {
        let guard = self.engine.lock().unwrap();
        let st = guard.as_ref()?;
        if st.agent_id.is_empty() || !st.handshake_reply_sent {
            return None;
        }
        let flags = extra_flags | if st.flying { session::AGENT_CONTROL_FLY } else { 0 };
        Some(session::build_agent_update(
            &st.agent_id,
            &st.session_uuid,
            st.last_pos.unwrap_or([128.0, 128.0, 25.0]),
            flags,
            session::interest_far(),
        ))
    }

    pub fn agent_update_keepalive(&self) -> Option<Value> {
        self.agent_update_body(0)
    }

    /// The AgentThrottle for this circuit as the data saver currently stands
    /// (see session::throttle_bps). None before the handshake completes.
    pub fn agent_throttle_body(&self) -> Option<Value> {
        let guard = self.engine.lock().unwrap();
        let st = guard.as_ref()?;
        if st.agent_id.is_empty() || !st.handshake_reply_sent {
            return None;
        }
        Some(session::build_agent_throttle(
            &st.agent_id,
            &st.session_uuid,
            st.circuit_code,
            session::data_saver(),
        ))
    }

    /// The device's network changed (a phone moving from wifi to mobile data).
    /// The circuit is then bound to a source address the sim no longer knows:
    /// nothing we send is answered and the sim's own traffic goes to the old
    /// address, so the watchdog would only notice after its 100 s of silence.
    /// This asks sooner. A reliable AgentUpdate has to be acked, so no inbound
    /// datagram at all within a few seconds - twice, to ride out one lost
    /// packet - means the circuit is dead, and the UI hears it the way the
    /// watchdog would say it (auto-reconnect then takes over). A change that
    /// kept the address (roaming between access points) answers and changes
    /// nothing. One probe at a time: a flapping network must not stack them.
    pub async fn probe_after_network_change(self: &Arc<Self>, app: AppHandle) {
        const WAIT_MS: u64 = 3000;
        if self.probing.swap(true, Ordering::SeqCst) {
            return;
        }
        let mut dead = false;
        for _ in 0..2 {
            let before = self.last_inbound.load(Ordering::Relaxed);
            if let Some(body) = self.agent_update_body(0) {
                self.send_encoded("AgentUpdate", &body, true).await;
            }
            tokio::time::sleep(Duration::from_millis(WAIT_MS)).await;
            if self.is_closed() {
                self.probing.store(false, Ordering::SeqCst);
                return;
            }
            dead = self.last_inbound.load(Ordering::Relaxed) == before;
            if !dead {
                break;
            }
        }
        self.probing.store(false, Ordering::SeqCst);
        if dead {
            crate::dlog!("circuit: no answer after a network change, reporting the session lost");
            let mut lost = json!({});
            UiText::new("session.networkChanged", json!({}))
            .fields(&mut lost, "reason");
            self.emit_live(&app, "session-lost", lost);
        }
    }

    pub async fn finish_transient_anim(self: &Arc<Self>, delay_ms: u64) {
        let now = mono_ms();
        let last = self.finish_anim_at.load(Ordering::SeqCst);
        if now.saturating_sub(last) < 1500 && last != 0 {
            return;
        }
        self.finish_anim_at.store(now, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(delay_ms)).await;
        if let Some(body) = self.agent_update_body(session::AGENT_CONTROL_FINISH_ANIM) {
            self.send_encoded("AgentUpdate", &body, false).await;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        if let Some(body) = self.agent_update_body(0) {
            self.send_encoded("AgentUpdate", &body, false).await;
        }
        if self.is_sitting() {
            return; // a seated avatar plays the seat's animation, not stand
        }
        if let Some((agent, sess)) = self.agent_ids() {
            self.send_encoded(
                "AgentAnimation",
                &session::build_agent_animation(&agent, &sess, session::ANIM_AGENT_STAND, true),
                true,
            )
            .await;
        }
    }

    /// Ask for the messages kept while the account was offline, unless this
    /// login already has or the switch is off. `overdue` stops the wait for
    /// the block list: its deadline has passed, or the user has just turned
    /// the switch on and is not to be kept waiting.
    pub async fn request_offline_messages(&self, overdue: bool) {
        let request = self
            .engine
            .lock()
            .unwrap()
            .as_mut()
            .and_then(|st| st.offline_messages_request(session::offline_messages(), overdue));
        if let Some(session::Action::Send { name, blocks, reliable }) = request {
            crate::dlog!("offline messages: asking the grid for what it kept (overdue={overdue})");
            self.send_encoded(&name, &blocks, reliable).await;
        }
    }

    pub fn own_attachment_count(&self) -> usize {
        let guard = self.engine.lock().unwrap();
        match guard.as_ref() {
            Some(st) => st.objects.attachments_of_avatar(&st.agent_id),
            None => 0,
        }
    }

    pub fn parcel_snapshot(&self) -> Option<session::ParcelSnapshot> {
        self.engine.lock().unwrap().as_ref().and_then(|s| s.parcel_snapshot.clone())
    }

    /// The id of the parcel stood on; none between a teleport or a region
    /// crossing and the first word about the parcel arrived at.
    pub fn parcel_local_id(&self) -> Option<i64> {
        self.engine.lock().unwrap().as_ref().and_then(|s| s.parcel_snapshot.as_ref().map(|p| p.local_id))
    }

    /// The question about the own id and traffic of the parcel stood on, if
    /// there is one to ask about (see `session::parcel_dwell_request`).
    pub fn parcel_dwell_request(&self) -> Option<Value> {
        self.engine.lock().unwrap().as_ref().and_then(session::parcel_dwell_request)
    }

    pub fn clear_access_list(&self, local_id: i64, flags: u32) {
        if let Some(st) = self.engine.lock().unwrap().as_mut() {
            st.access_lists.remove(&(local_id, flags));
        }
    }

    pub fn begin_covenant_transfer(&self, transfer_id: &str) {
        if let Some(st) = self.engine.lock().unwrap().as_mut() {
            st.covenant_xfer = Some((transfer_id.to_string(), session::TransferParts::default()));
        }
    }

    pub fn begin_script_transfer(&self, transfer_id: &str, item_id: &str, notecard: bool) {
        if let Some(st) = self.engine.lock().unwrap().as_mut() {
            st.script_xfer = Some(session::ScriptXfer {
                transfer_id: transfer_id.to_string(),
                item_id: item_id.to_string(),
                notecard,
                parts: session::TransferParts::default(),
            });
        }
    }

    pub fn resident_teleport_target(&self, agent_id: &str) -> Option<(i64, i64, String, [f64; 3])> {
        let guard = self.engine.lock().unwrap();
        let st = guard.as_ref()?;
        let pos = st.objects.resident_region_pos(agent_id)?;
        // Coarse Z tops out at 1020 and 0 means unknown; fall back to our own
        // altitude rather than aiming at the ground.
        let z = if pos[2] <= 0.0 {
            st.last_pos.map(|p| p[2]).unwrap_or(25.0)
        } else {
            pos[2] as f64
        };
        Some((
            st.region_grid_x,
            st.region_grid_y,
            st.region_name.clone(),
            [pos[0] as f64, pos[1] as f64, z],
        ))
    }

    /// Our avatar's grid-global position (region corner + local position),
    /// bumped to head height the way voice expects. None until the first
    /// position update lands.
    pub fn agent_global_position(&self) -> Option<[f64; 3]> {
        let guard = self.engine.lock().unwrap();
        let st = guard.as_ref()?;
        let p = st.last_pos?;
        Some([
            (st.region_grid_x * 256) as f64 + p[0],
            (st.region_grid_y * 256) as f64 + p[1],
            p[2] + 1.0,
        ])
    }

    /// Our avatar's body rotation as a quaternion, identity until known.
    pub fn agent_rotation(&self) -> [f64; 4] {
        self.engine
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|s| s.last_rot)
            .unwrap_or([0.0, 0.0, 0.0, 1.0])
    }

    /// Our avatar's region-local position, [0,0,0] until the first update.
    pub fn agent_position(&self) -> [f64; 3] {
        self.engine
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|s| s.last_pos)
            .unwrap_or([0.0, 0.0, 0.0])
    }

    /// The current parcel's (local id, raw flag bits), for voice-channel
    /// selection. None until the first parcel reply lands.
    pub fn parcel_voice(&self) -> Option<(i64, u32)> {
        let guard = self.engine.lock().unwrap();
        let st = guard.as_ref()?;
        st.parcel_snapshot.as_ref().map(|p| (p.local_id, p.flags))
    }

    pub fn region_name(&self) -> String {
        self.engine
            .lock()
            .unwrap()
            .as_ref()
            .map(|s| s.region_name.clone())
            .unwrap_or_default()
    }

    /// Let one more "use your cached copy" reply trigger a real fetch.
    ///
    /// The latch exists to stop an endless request/cached ping-pong, but as a
    /// once-per-session flag it also killed every later refresh: after a block
    /// the sim can answer UseCachedMuteList, and the reply was simply dropped.
    /// Re-arming on each explicit request gives every refresh one retry.
    pub fn arm_mute_retry(&self) {
        if let Some(st) = self.engine.lock().unwrap().as_mut() {
            st.mute_asked = false;
        }
    }

    /// Whether the history of the private conversation with `peer` is to be
    /// asked for now (see `SessionState::im_history_begin`).
    pub fn im_history_begin(&self, peer: &str) -> Result<(), &'static str> {
        match self.engine.lock().unwrap().as_mut() {
            Some(st) => st.im_history_begin(peer, now_ms()),
            None => Err("no-session"),
        }
    }

    /// The page of the conversation with `peer` as it is to be shown (see
    /// `SessionState::im_history_hand_over`).
    pub fn im_history_hand_over(
        &self,
        me: &str,
        peer: &str,
        rows: Vec<crate::bridge::chathistory::Row>,
    ) -> Result<Vec<Value>, &'static str> {
        match self.engine.lock().unwrap().as_mut() {
            Some(st) => st.im_history_hand_over(me, peer, rows),
            None => Err("no-session"),
        }
    }

    /// This account wrote `text` to `peer` in private: the line stands in
    /// that conversation from now on (see `chathistory::Threads`).
    pub fn note_sent_im(&self, peer: &str, text: &str) {
        if let Some(st) = self.engine.lock().unwrap().as_mut() {
            st.im_threads.said(peer, true, now_ms(), text);
        }
    }

    /// What this session knows of `agent_id`'s conversations, taken out of
    /// it for the session that resumes them after a reconnect. Nothing when
    /// the session is another account's.
    pub fn take_im_memory(&self, agent_id: &str) -> Option<ImMemory> {
        let mut guard = self.engine.lock().unwrap();
        let st = guard.as_mut()?;
        if !st.agent_id.trim().eq_ignore_ascii_case(agent_id.trim()) {
            return None;
        }
        Some((std::mem::take(&mut st.im_threads), std::mem::take(&mut st.offline_seen)))
    }

    /// Keep the inbound filters in step with a block the moment it is sent,
    /// under the name the write carries - the sim never echoes the write back.
    pub fn note_block(&self, id: &str, name: &str) {
        if let Some(st) = self.engine.lock().unwrap().as_mut() {
            st.note_block(id, name);
        }
    }

    /// The same for an unblock.
    pub fn note_unblock(&self, id: &str) {
        if let Some(st) = self.engine.lock().unwrap().as_mut() {
            st.note_unblock(id);
        }
    }

    /// Replace the set of chat sessions to keep closed (the interface's list,
    /// told whole on every change).
    pub fn set_closed_chats(&self, ids: HashSet<String>) {
        if let Some(st) = self.engine.lock().unwrap().as_mut() {
            st.set_closed_chats(ids);
        }
    }

    /// The user left a chat session: its roster goes with it.
    pub fn forget_chat_roster(&self, chat_id: &str) {
        if let Some(st) = self.engine.lock().unwrap().as_mut() {
            st.im_rosters.remove(chat_id);
            st.im_rosters.remove(&chat_id.trim().to_ascii_lowercase());
        }
    }

    /// The resolved legacy name for an agent, when the engine has seen one.
    pub fn cached_name_of(&self, id: &str) -> Option<String> {
        self.engine
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|s| s.cached_name(id).map(str::to_string))
    }

    /// Record that the AgentProfile cap delivered notes for `agent_id`, so the
    /// legacy `AvatarNotesReply` stops being applied for that resident.
    pub fn mark_cap_notes(&self, agent_id: &str) {
        if let Some(st) = self.engine.lock().unwrap().as_mut() {
            st.cap_notes.insert(agent_id.trim().to_ascii_lowercase());
        }
    }

    /// A sit is asked for: the number its answer is waited for under (see
    /// `SessionState::begin_sit`).
    pub fn begin_sit(&self) -> u64 {
        self.engine.lock().unwrap().as_mut().map_or(0, |st| st.begin_sit())
    }

    /// The wait for the answer to a sit request has run out: the verdict to
    /// report, if it is still that request's to give (see
    /// `SessionState::sit_timed_out`).
    pub fn sit_timed_out(&self, ticket: u64) -> Option<serde_json::Value> {
        self.engine.lock().unwrap().as_mut().and_then(|st| st.sit_timed_out(ticket))
    }

    pub fn objects_to_recover(&self, limit: usize) -> Vec<u32> {
        match self.engine.lock().unwrap().as_mut() {
            Some(st) if st.objects.is_empty() => {
                let here = (st.region_grid_x, st.region_grid_y);
                st.objects.take_dropped(here, limit)
            }
            Some(st) => {
                st.objects.forget_dropped();
                Vec::new()
            }
            None => Vec::new(),
        }
    }

    pub fn set_tp_target(&self, target: Option<serde_json::Value>) {
        if let Some(st) = self.engine.lock().unwrap().as_mut() {
            st.tp_target = target;
        }
    }

    pub fn is_sitting(&self) -> bool {
        self.engine.lock().unwrap().as_ref().map(|s| s.sitting).unwrap_or(false)
    }

    /// We asked to sit down on the ground (see `SessionState::sit_on_ground`).
    pub fn sit_on_ground(&self) {
        if let Some(st) = self.engine.lock().unwrap().as_mut() {
            st.sit_on_ground();
        }
    }

    /// We asked to stand up (see `SessionState::stand`).
    pub fn stand(&self) {
        if let Some(st) = self.engine.lock().unwrap().as_mut() {
            st.stand();
        }
    }

    pub fn is_flying(&self) -> bool {
        self.engine.lock().unwrap().as_ref().map(|s| s.flying).unwrap_or(false)
    }

    pub fn set_flying(&self, flying: bool) {
        if let Some(st) = self.engine.lock().unwrap().as_mut() {
            st.flying = flying;
        }
    }

    pub fn object_scan(&self) -> bool {
        self.engine.lock().unwrap().as_ref().map(|s| s.object_scan).unwrap_or(false)
    }

    pub fn set_object_scan(&self, on: bool) {
        if let Some(st) = self.engine.lock().unwrap().as_mut() {
            st.object_scan = on;
            if !on {
                st.objects.clear();
                st.props_asked_ms = 0;
            }
        }
    }

    pub fn missing_parent_object_ids(&self) -> Vec<u32> {
        self.engine
            .lock()
            .unwrap()
            .as_ref()
            .map(|st| st.objects.missing_parent_ids())
            .unwrap_or_default()
    }

    pub fn unresolved_parent_count(&self) -> usize {
        self.engine
            .lock()
            .unwrap()
            .as_ref()
            .map(|st| st.objects.unresolved_parent_count())
            .unwrap_or(0)
    }

    pub fn nearby_objects(
        &self,
        range: f32,
        filters: crate::bridge::objects::ListFilters,
    ) -> NearbyScan {
        match self.engine.lock().unwrap().as_ref() {
            Some(st) => scan_nearby(st, range, filters),
            None => (Vec::new(), Vec::new(), 0, 0, 0, -1.0, 0, 0, 0, 0, NO_FIX),
        }
    }

    /// Owner/creator ids we have not cached yet.
    pub fn filter_names_needed(&self, ids: Vec<String>) -> Vec<String> {
        let guard = self.engine.lock().unwrap();
        let st = match guard.as_ref() {
            Some(s) => s,
            None => return Vec::new(),
        };
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for id in ids {
            if id.is_empty() {
                continue;
            }
            let key = id.to_ascii_lowercase();
            if !seen.insert(key) {
                continue;
            }
            if st.knows_name(&id) {
                continue;
            }
            out.push(id);
        }
        out
    }

    /// Queue a UDP UUIDNameRequest for each chunk (the fallback when the cap is
    /// missing). Reliable: a dropped name request has no other retry path.
    pub async fn request_uuid_names(&self, ids: &[String]) {
        for chunk in ids.chunks(40) {
            let blocks = serde_json::json!({
                "UUIDNameBlock": chunk.iter().map(|id| serde_json::json!({ "ID": id })).collect::<Vec<_>>()
            });
            self.send_encoded("UUIDNameRequest", &blocks, true).await;
        }
    }

    pub fn objects_missing_from_cache(&self, limit: usize) -> Vec<u32> {
        self.engine
            .lock()
            .unwrap()
            .as_ref()
            .map(|st| st.objects.ids_missing_rows(limit))
            .unwrap_or_default()
    }

    pub fn objects_missing_from_cache_all(&self) -> Vec<u32> {
        self.engine
            .lock()
            .unwrap()
            .as_ref()
            .map(|st| st.objects.ids_missing_rows_all())
            .unwrap_or_default()
    }

    pub fn all_cached_object_ids(&self) -> Vec<u32> {
        self.engine
            .lock()
            .unwrap()
            .as_ref()
            .map(|st| st.objects.all_cached_ids())
            .unwrap_or_default()
    }

    pub fn clear_object_rows_keep_cache(&self) {
        if let Some(st) = self.engine.lock().unwrap().as_mut() {
            st.objects.clear_rows_keep_cache();
        }
    }

    pub fn allow_props_retry(&self, min_age_ms: u64) {
        if let Some(st) = self.engine.lock().unwrap().as_mut() {
            st.objects.allow_props_retry(mono_ms(), min_age_ms);
        }
    }

    pub fn bump_props_drain(&self) -> u64 {
        self.props_drain_gen.fetch_add(1, Ordering::SeqCst) + 1
    }

    pub fn props_drain_stale(&self, drain_gen: u64) -> bool {
        self.props_drain_gen.load(Ordering::SeqCst) != drain_gen
    }

    pub fn next_props_batch(&self, range: f32, limit: usize, timeout_ms: u64) -> Vec<u32> {
        match self.engine.lock().unwrap().as_mut() {
            Some(st) => {
                let from = agent_eye(st);
                st.objects.take_needing_props(from, range, limit, mono_ms(), timeout_ms)
            }
            None => Vec::new(),
        }
    }

    pub fn object_full_id(&self, local_id: u32) -> Option<String> {
        let guard = self.engine.lock().unwrap();
        let st = guard.as_ref()?;
        st.objects
            .nearby([0.0, 0.0, 0.0], f32::MAX)
            .into_iter()
            .find(|(r, _)| r.local_id == local_id)
            .map(|(r, _)| crate::bridge::objects::id_string(&r.full_id))
    }

    /// Swap in a fresh capability map for the engine, e.g. after a region change.
    pub fn set_caps(&self, caps: std::collections::HashMap<String, String>) {
        if let Some(st) = self.engine.lock().unwrap().as_mut() {
            st.caps = caps;
        }
    }

    /// Install the EventQueue task, aborting whichever one was running before
    /// and posting that queue its closing `done`.
    pub fn set_eq_task(&self, handle: JoinHandle<()>, poll: crate::bridge::eventqueue::EqPoll) {
        let old = self.eq_task.lock().unwrap().replace((handle, poll));
        if let Some((old_task, old_poll)) = old {
            old_task.abort();
            crate::bridge::eventqueue::send_done(old_poll);
        }
    }

    /// Hold the region's seed without asking it: the capabilities it gives
    /// are here already (the login brought them).
    pub fn note_seed(&self, seed_url: &str, sim_ip: &str) {
        self.region_seed.lock().unwrap().note(seed_url, sim_ip);
    }

    /// Ask a region's capabilities from its seed, in a task of its own, and
    /// bring the event queue up on what comes. A seed that is being asked
    /// already is not asked a second time beside that.
    pub fn refresh_caps(self: &Arc<Self>, app: &AppHandle, seed_url: String, sim_ip: String) {
        let Some(turn) = self.region_seed.lock().unwrap().begin(&seed_url, &sim_ip) else {
            crate::dlog!("caps: the region's seed is being asked already");
            return;
        };
        let me = self.clone();
        let app = app.clone();
        tokio::spawn(async move {
            me.refresh_region_caps(&app, turn, &seed_url, &sim_ip).await;
            me.region_seed.lock().unwrap().end(turn);
        });
    }

    /// A healthy EventQueue poll resets the recovery budget.
    pub fn note_eq_healthy(&self) {
        self.eq_recover.store(0, Ordering::SeqCst);
    }

    /// An event queue that answered 404 is gone. In case it was not meant to
    /// go, the region's capabilities are asked again and the queue they name
    /// is polled anew: at most EQ_MAX_RECOVER times between two event replies,
    /// and without waiting here - the asking has a task of its own. False
    /// when nothing is asked: no seed is held, the session is over, or it has
    /// been tried often enough.
    pub fn recover_eq(self: &Arc<Self>, app: &AppHandle) -> bool {
        const EQ_MAX_RECOVER: u32 = 6;
        if self.is_closed() {
            return false;
        }
        let Some((seed_url, sim_ip)) = self.region_seed.lock().unwrap().seed.clone() else {
            return false;
        };
        if self.eq_recover.fetch_add(1, Ordering::SeqCst) >= EQ_MAX_RECOVER {
            return false;
        }
        crate::dlog!("eventqueue: 404 recovery - asking the region's capabilities again");
        self.refresh_caps(app, seed_url, sim_ip);
        true
    }

    /// Progress of an in-flight directory search: (rows so far, wall-ms of the
    /// last reply packet). None until the first packet lands.
    pub fn dir_search_progress(&self, query_id: &str) -> Option<(usize, u64)> {
        let guard = self.engine.lock().unwrap();
        let st = guard.as_ref()?;
        st.dir_searches.get(query_id).map(|s| (s.rows.len(), s.last_ms))
    }

    /// Take a finished directory search out of the accumulator.
    pub fn take_dir_search(&self, query_id: &str) -> Option<session::DirSearch> {
        let mut guard = self.engine.lock().unwrap();
        guard.as_mut()?.dir_searches.remove(query_id)
    }

    /// Store resolved names in the engine cache; returns the entries that actually
    /// changed as `[{id,name}]`, ready for a names-updated event.
    pub fn merge_names(&self, resolved: &[(String, String)]) -> Vec<Value> {
        let mut guard = self.engine.lock().unwrap();
        let st = match guard.as_mut() {
            Some(s) => s,
            None => return Vec::new(),
        };
        let mut changed = Vec::new();
        for (id, name) in resolved {
            if st.set_name(id, name) {
                changed.push(json!({ "id": id, "name": name }));
            }
        }
        changed
    }

    /// Radar range reports that were waiting for a name `merge_names` just
    /// brought, as `chat` payloads for the caller to emit (see
    /// session::radar_range_reports).
    pub fn take_radar_lines(&self) -> Vec<Value> {
        let mut guard = self.engine.lock().unwrap();
        let st = match guard.as_mut() {
            Some(s) => s,
            None => return Vec::new(),
        };
        st.radar_lines_for_resolved_names(session::radar_alerts())
            .into_iter()
            .filter_map(|a| match a {
                // Lines leaving through this side door get the same id and
                // timestamp stamp as the ones the packet router emits (the
                // engine already dates them with the arrival, which stays).
                Action::Emit { event, mut payload } if event == "chat" => {
                    stamp_event("chat", &mut payload);
                    Some(payload)
                }
                _ => None,
            })
            .collect()
    }

    fn clear_acks(&self, ids: &[u32]) {
        if ids.is_empty() {
            return;
        }
        let mut a = self.awaiting.lock().unwrap();
        for id in ids {
            a.remove(id);
        }
    }

    /// Decode one datagram, handle its acks, run the session router, and carry out
    /// whatever sends/emits come back. Engine path only.
    async fn handle_datagram(self: &Arc<Self>, app: &AppHandle, bytes: &[u8]) {
        let reg = self.registry.clone();
        let decoded = match codec::decode(&reg, bytes) {
            Some(d) => d,
            None => {
                crate::dlog!("recv: undecodable datagram ({} bytes)", bytes.len());
                return;
            }
        };
        // A message the protocol reserves for the event queue is not acted on
        // when it arrives by UDP, where whoever sits on the path can forge it:
        // the template marks those, and the grid names more at login. Nothing
        // of such a packet is used - not its acks, not its sequence number.
        if let Some(name) = decoded.get("name").and_then(|v| v.as_str()) {
            if refused_over_udp(&reg, &self.udp_banned, name) {
                crate::dlog!("recv: dropped {} - never valid over UDP", name);
                return;
            }
        }
        // Log inbound message names, skipping the constant keepalive/ack chatter, so
        // a diagnostic run shows exactly which sim replies are landing.
        if let Some(name) = decoded.get("name").and_then(|v| v.as_str()) {
            if !matches!(name, "PacketAck" | "StartPingCheck" | "CompletePingCheck") {
                crate::dlog!("recv {}", name);
            }
        }

        // Clear out the reliable sends the sim just acked (both piggybacked and via PacketAck).
        if let Some(acks) = decoded.get("acks").and_then(|a| a.as_array()) {
            let ids: Vec<u32> = acks.iter().filter_map(|v| v.as_u64().map(|n| n as u32)).collect();
            self.clear_acks(&ids);
        }
        if decoded.get("name").and_then(|v| v.as_str()) == Some("PacketAck") {
            if let Some(pkts) = decoded.get("blocks").and_then(|b| b.get("Packets")).and_then(|a| a.as_array()) {
                let ids: Vec<u32> = pkts.iter().filter_map(|p| p.get("ID").and_then(|v| v.as_u64()).map(|n| n as u32)).collect();
                self.clear_acks(&ids);
            }
        }

        // We owe an ack for reliable inbound, and we drop duplicate resends: a
        // packet carrying the RESENT flag whose seq we've already processed gets
        // re-acked (so the sim stops resending) but isn't routed a second time.
        let mut duplicate_resend = false;
        if decoded.get("reliable").and_then(|v| v.as_bool()) == Some(true) {
            if let Some(seq) = decoded.get("seq").and_then(|v| v.as_u64()) {
                let seq = seq as u32;
                self.pending_acks.lock().unwrap().push(seq);
                let resent = decoded
                    .get("flags")
                    .and_then(|v| v.as_u64())
                    .map(|f| (f as u8) & codec::FLAG_RESENT != 0)
                    .unwrap_or(false);
                let now = mono_ms();
                let mut recent = self.recent_reliable.lock().unwrap();
                // Drop entries past the sim's ~60s resend window; anything still
                // inside it stays put, so a genuine resend is always caught.
                while let Some(&(_, t)) = recent.front() {
                    if now.saturating_sub(t) > 60_000 {
                        recent.pop_front();
                    } else {
                        break;
                    }
                }
                if recent.iter().any(|&(s, _)| s == seq) {
                    if resent {
                        duplicate_resend = true;
                    }
                } else {
                    recent.push_back((seq, now));
                    // Purely a memory backstop, set well above any 60s burst of reliables.
                    while recent.len() > 8192 {
                        recent.pop_front();
                    }
                }
            }
        }
        if duplicate_resend {
            self.flush_acks().await;
            return;
        }

        // Route while holding the lock (sync), then execute once it's released (async).
        let actions = {
            let mut guard = self.engine.lock().unwrap();
            match guard.as_mut() {
                Some(st) => {
                    st.now_ms = now_ms();
                    session::route(st, &decoded)
                }
                None => return,
            }
        };
        for action in actions {
            self.execute(app, &reg, action).await;
        }
        self.flush_acks().await;
    }

    /// Route a single EventQueue event (LLSD body) and carry out its actions.
    pub async fn handle_eq_event(self: &Arc<Self>, app: &AppHandle, name: &str, body: &Value) {
        // What arrived, how big, and which fields it has - not what they hold:
        // a body can carry a region's capability addresses and other people's
        // words, and this log is one that gets sent in with a bug report.
        crate::dlog!(
            "eq event {} ({} bytes) fields={:?}",
            name,
            body.to_string().len(),
            body.as_object().map(|m| m.keys().collect::<Vec<_>>()).unwrap_or_default()
        );
        let reg = self.registry.clone();
        let actions = {
            let mut guard = self.engine.lock().unwrap();
            match guard.as_mut() {
                Some(st) => {
                    st.now_ms = now_ms();
                    session::route_eq(st, name, body)
                }
                None => return,
            }
        };
        for action in actions {
            self.execute(app, &reg, action).await;
        }
    }

    /// Ask the sim's map where a region is, by name, and wait for what it
    /// says: the region, that there is none by that name, or - `None` -
    /// nothing within `wait` (or no session to ask through).
    ///
    /// This is the grid's own answer, over the circuit the session already
    /// runs on, so it is there whenever the session is. The request is sent
    /// reliably; the reply arrives as ordinary map blocks, which `execute`
    /// shows to the waiting lookup.
    pub async fn lookup_region_name(
        &self,
        name: &str,
        wait: Duration,
    ) -> Option<crate::bridge::map::MapNameAnswer> {
        let (agent, session_uuid) = self.agent_ids()?;
        let name = name.trim();
        if name.is_empty() {
            return None;
        }
        let request = json!({
            // Flags 2 is the map layer every request here asks for.
            "AgentData": [{ "AgentID": agent, "SessionID": session_uuid, "Flags": 2, "EstateID": 0, "Godlike": false }],
            "NameData": [{ "Name": B64.encode(format!("{name}\0").as_bytes()) }],
        });
        self.region_lookups
            .ask(name, wait, || self.send_encoded("MapNameRequest", &request, true))
            .await
    }

    /// Encode a message by name, send it, and - if it's reliable - track it for resend.
    pub async fn send_encoded(&self, name: &str, blocks: &Value, reliable: bool) {
        let seq = self.next_seq();
        let flags = if reliable { codec::FLAG_RELIABLE } else { 0 };
        if let Some(pkt) = codec::encode(&self.registry, name, blocks, seq, flags) {
            if reliable {
                self.awaiting.lock().unwrap().insert(seq, (pkt.clone(), mono_ms(), 0));
            }
            self.send_bytes(&pkt).await;
        }
    }

    /// Bring the circuit up: UseCircuitCode, then CompleteAgentMovement, both reliable.
    pub async fn start_handshake(&self, agent_id: &str, session_uuid: &str, circuit_code: u32) {
        self.send_encoded(
            "UseCircuitCode",
            &json!({ "CircuitCode": [{ "Code": circuit_code, "SessionID": session_uuid, "ID": agent_id }] }),
            true,
        )
        .await;
        self.send_encoded(
            "CompleteAgentMovement",
            &json!({ "AgentData": [{ "AgentID": agent_id, "SessionID": session_uuid, "CircuitCode": circuit_code }] }),
            true,
        )
        .await;
    }

    async fn execute(self: &Arc<Self>, app: &AppHandle, _reg: &Registry, action: Action) {
        match action {
            Action::Send { name, blocks, reliable } => {
                self.send_encoded(&name, &blocks, reliable).await;
            }
            Action::Emit { event, mut payload } => {
                stamp_event(&event, &mut payload);
                if event == "map-blocks" {
                    // A name lookup waiting on the sim reads the map's blocks
                    // first; the interface gets them as it always did, less
                    // the mark that closes a name search, which is no tile.
                    self.region_lookups.settle(&payload);
                    crate::bridge::map::without_search_marks(&mut payload);
                    if payload.as_array().is_some_and(|blocks| blocks.is_empty()) {
                        return;
                    }
                }
                if event == "disconnected" {
                    // LogoutReply: the logout grace period can end now.
                    self.logout_acked.store(true, Ordering::SeqCst);
                }
                self.emit_live(app, &event, payload);
            }
            Action::ResolveNames(ids) => {
                let batch: Vec<String> = {
                    let now = mono_ms();
                    let mut recent = self.recent_name_reqs.lock().unwrap();
                    const RETRY_MS: u64 = 30_000;
                    recent.retain(|_, &mut t| now.saturating_sub(t) < RETRY_MS);
                    ids.into_iter()
                        .filter(|id| !id.is_empty())
                        .filter(|id| {
                            let key = id.to_ascii_lowercase();
                            if recent.contains_key(&key) {
                                false
                            } else {
                                recent.insert(key, now);
                                true
                            }
                        })
                        .collect()
                };
                if !batch.is_empty() {
                    let state = app.state::<Arc<crate::bridge::state::AppState>>().inner().clone();
                    let me = self.clone();
                    let app = app.clone();
                    tokio::spawn(async move {
                        let _ = crate::bridge::caps::resolve_display_names(&app, &state, &me, &batch).await;
                    });
                }
            }
            Action::Retarget { sim_ip, sim_port, agent_id, session_uuid, circuit_code } => {
                if let Ok(addr) = format!("{sim_ip}:{sim_port}").parse::<SocketAddr>() {
                    self.retarget(addr);
                }
                // Once we switch sims, anything tied to the old sim's sequence space
                // is meaningless. Clear it so seq collisions cannot drop real packets.
                self.awaiting.lock().unwrap().clear();
                self.recent_reliable.lock().unwrap().clear();
                self.pending_acks.lock().unwrap().clear();
                // The old region's neighbours (and their voice endpoints) went with it.
                app.state::<Arc<crate::bridge::state::AppState>>()
                    .neighbour_voice
                    .lock()
                    .unwrap()
                    .clear();
                self.start_handshake(&agent_id, &session_uuid, circuit_code).await;
            }
            Action::RefreshCaps { seed_url, sim_ip } => {
                self.refresh_caps(app, seed_url, sim_ip);
            }
            Action::NeighbourVoiceCaps { key, grid_x, grid_y, seed_url, sim_ip } => {
                let me = self.clone();
                let app = app.clone();
                tokio::spawn(async move {
                    me.fetch_neighbour_voice_caps(&app, key, grid_x, grid_y, &seed_url, &sim_ip).await;
                });
            }
            Action::InterestList360 => {
                let state = app.state::<Arc<crate::bridge::state::AppState>>().inner().clone();
                let me = self.clone();
                tokio::spawn(async move {
                    crate::bridge::caps::interest_list_360(&state, &me).await;
                });
            }
            Action::FinishAnim { delay_ms } => {
                let me = self.clone();
                tokio::spawn(async move {
                    me.finish_transient_anim(delay_ms).await;
                });
            }
            Action::RestoreOutfit { delay_ms } => {
                let state = app.state::<Arc<crate::bridge::state::AppState>>().inner().clone();
                let me = self.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                    crate::bridge::outfit::restore(&state, &me).await;
                });
            }
            Action::OfflineMessagesDeadline { delay_ms } => {
                let me = self.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                    me.request_offline_messages(true).await;
                });
            }
            Action::AcceptChatSession { session_id } => {
                let state = app.state::<Arc<crate::bridge::state::AppState>>().inner().clone();
                tokio::spawn(async move {
                    let _ = crate::bridge::caps::chat_session_post(
                        &state,
                        "accept invitation",
                        &session_id,
                        &[],
                        None,
                    )
                    .await;
                });
            }
        }
    }

    /// Fetch a NEIGHBOUR region's capabilities from its seed and keep just the
    /// two voice endpoints, so spatial voice can reach across the border. The
    /// frontend hears about the updated neighbour set and connects when the
    /// avatar is close enough to that edge.
    async fn fetch_neighbour_voice_caps(
        self: &Arc<Self>,
        app: &AppHandle,
        key: String,
        grid_x: i64,
        grid_y: i64,
        seed_url: &str,
        sim_ip: &str,
    ) {
        let Some((_, session_uuid)) = self.agent_ids() else {
            return;
        };
        // The region this neighbour is next door to.
        let home = *self.target.lock().unwrap();
        let state = app.state::<Arc<crate::bridge::state::AppState>>().inner().clone();
        let Some(caps) = crate::bridge::login::fetch_region_caps(&state, seed_url, sim_ip, &session_uuid).await else {
            crate::dlog!("voice: neighbour {key} cap fetch failed");
            return;
        };
        let provision = caps.get("ProvisionVoiceAccountRequest").cloned().unwrap_or_default();
        let signaling = caps.get("VoiceSignalingRequest").cloned().unwrap_or_default();
        if provision.is_empty() {
            crate::dlog!("voice: neighbour {key} has no voice capability");
            return;
        }
        let neighbours: Vec<serde_json::Value> = {
            let mut guard = state.neighbour_voice.lock().unwrap();
            // The answer can be late: the session may be over by now, or the
            // avatar in another region, whose neighbour this is not. Both are
            // looked at with the list held: it is emptied only after a session
            // is taken out and after a circuit is turned to its new region, so
            // nothing is written into a list emptied for either reason.
            if !self.is_live(app) || *self.target.lock().unwrap() != home {
                crate::dlog!("voice: neighbour {key} answered too late to count");
                return;
            }
            guard.insert(key.clone(), (grid_x, grid_y, provision, signaling));
            guard
                .iter()
                .map(|(k, (gx, gy, _, _))| serde_json::json!({ "key": k, "gridX": gx, "gridY": gy }))
                .collect()
        };
        crate::dlog!("voice: neighbour {key} at ({grid_x},{grid_y}) voice-ready");
        self.emit_live(app, "voice-neighbours", serde_json::json!({ "neighbours": neighbours }));
    }

    /// Ask a region's capabilities from its seed until they come - a region
    /// can be slow to hand them out - and bring the event queue up on them.
    /// The circuit itself is left as it is throughout. `turn` is this
    /// asking's place in `region_seed`: one that has lost it, because the
    /// region changed again meanwhile, ends without a trace.
    async fn refresh_region_caps(self: &Arc<Self>, app: &AppHandle, turn: u64, seed_url: &str, sim_ip: &str) {
        let Some((_, session_uuid)) = self.agent_ids() else {
            return;
        };
        let state = app.state::<Arc<crate::bridge::state::AppState>>().inner().clone();
        let still_asked = || !self.is_closed() && self.region_seed.lock().unwrap().holds(turn);
        let mut failed = 0u32;
        let caps = loop {
            let answer = crate::bridge::login::fetch_region_caps(&state, seed_url, sim_ip, &session_uuid).await;
            if !still_asked() {
                return;
            }
            if let Some(caps) = answer {
                break caps;
            }
            failed += 1;
            // The circuit still works, but names, land and live updates will
            // not until this comes through. Said at the first failure, not at
            // every one after it.
            if failed == 1 && self.is_live(app) {
                crate::bridge::caps::emit_caps_status(app, None, "region-cross");
            }
            let Some(pause) = seed_retry_pause(failed) else {
                crate::dlog!("caps: the region's seed gave nothing in {failed} attempts - given up");
                return;
            };
            tokio::time::sleep(pause).await;
            if !still_asked() {
                return;
            }
        };
        let eq_url = caps.get("EventQueueGet").cloned().unwrap_or_default();
        {
            // With the seed held, so that a region change either came before
            // this - and then nothing of it is taken - or comes after all of it.
            let seed = self.region_seed.lock().unwrap();
            if self.is_closed() || !seed.holds(turn) {
                return;
            }
            // Re-evaluate against the new region's caps: clear the banner if this
            // region is healthy, raise it again if it isn't.
            if self.is_live(app) {
                crate::bridge::caps::emit_caps_status(app, Some(&caps), "region-cross");
            }
            self.set_caps(caps);
            // The queue first: nothing else brings a teleport's answer.
            if !eq_url.is_empty() {
                crate::bridge::eventqueue::start(app.clone(), self.clone(), state.ua.clone(), eq_url, session_uuid);
            }
        }
        crate::bridge::caps::interest_list_360(&state, self).await;
    }

    async fn flush_acks(&self) {
        let ids: Vec<u32> = {
            let mut p = self.pending_acks.lock().unwrap();
            if p.is_empty() {
                return;
            }
            p.drain(..).collect()
        };
        let blocks = json!({ "Packets": ids.iter().map(|id| json!({ "ID": id })).collect::<Vec<_>>() });
        let seq = self.next_seq();
        if let Some(pkt) = codec::encode(&self.registry, "PacketAck", &blocks, seq, 0) {
            self.send_bytes(&pkt).await;
        }
    }

    /// Resend reliable packets that still haven't been acked, up to 5 attempts,
    /// then drop the packet. Giving up on one does NOT tear the session down -
    /// circuit death is decided solely by the heartbeat watchdog, so a brief
    /// loss spike that eats one message's retries can't disconnect us.
    async fn resend_unacked(&self) {
        let now = mono_ms();
        let due: Vec<(u32, Vec<u8>)> = {
            let mut a = self.awaiting.lock().unwrap();
            let mut due = Vec::new();
            a.retain(|&_seq, (bytes, last, attempts)| {
                if now.saturating_sub(*last) < 2000 {
                    return true;
                }
                if *attempts >= 5 {
                    return false; // give up on just this one packet
                }
                *attempts += 1;
                *last = now;
                let mut resent = bytes.clone();
                resent[0] |= codec::FLAG_RESENT;
                due.push((_seq, resent));
                true
            });
            due
        };
        for (_seq, bytes) in due {
            self.send_bytes(&bytes).await;
        }
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Monotonic milliseconds since process start. Circuit liveness, resend, and
/// dedup timing all use this, so a wall-clock jump (NTP/VM/manual) can't fake a
/// >100s silence and trigger a spurious session-lost; `now_ms` (wall) stays for
/// the UI timestamps that genuinely want real time.
static MONO_BASE: Lazy<Instant> = Lazy::new(Instant::now);
fn mono_ms() -> u64 {
    MONO_BASE.elapsed().as_millis() as u64
}

/// A uuid-shaped id for UI list keys and request ids - not cryptographically secure.
pub(crate) fn gen_id() -> String {
    let h = now_id();
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_seed_is_asked_by_one_asker_and_a_new_region_takes_the_asking_over() {
        let mut seed = RegionSeed::default();
        assert!(seed.seed.is_none());
        let first = seed.begin("https://sim.example/seed/a", "192.0.2.1").expect("nobody is asking yet");
        assert!(seed.holds(first));
        assert_eq!(seed.seed, Some(("https://sim.example/seed/a".into(), "192.0.2.1".into())));
        // The same seed, while it is being asked, is not asked beside that.
        assert_eq!(seed.begin("https://sim.example/seed/a", "192.0.2.1"), None);
        assert!(seed.holds(first), "and the asking goes on");
        // Another region's seed is: the asking for the region left no longer counts.
        let second = seed.begin("https://sim.example/seed/b", "192.0.2.2").expect("a new region");
        assert!(seed.holds(second));
        assert!(!seed.holds(first));
        assert_eq!(seed.seed, Some(("https://sim.example/seed/b".into(), "192.0.2.2".into())));
        // That one ending leaves the new one asking...
        seed.end(first);
        assert_eq!(seed.begin("https://sim.example/seed/b", "192.0.2.2"), None);
        // ...and once the new one is over, the seed can be asked again.
        seed.end(second);
        let third = seed.begin("https://sim.example/seed/b", "192.0.2.2").expect("asked again");
        assert!(seed.holds(third));
        assert!(!seed.holds(second));
        // The same address at another simulator is another seed.
        assert!(seed.begin("https://sim.example/seed/b", "192.0.2.3").is_some());
        assert!(!seed.holds(third));
    }

    #[test]
    fn a_seed_that_came_with_its_answer_is_held_without_being_asked() {
        let mut seed = RegionSeed::default();
        seed.note("https://sim.example/seed/a", "192.0.2.1");
        assert_eq!(seed.seed, Some(("https://sim.example/seed/a".into(), "192.0.2.1".into())));
        // Nobody is asking it, so the first who has to, may.
        let asked = seed.begin("https://sim.example/seed/a", "192.0.2.1").expect("held, not asked");
        // A seed noted while another is asked ends that asking's turn.
        seed.note("https://sim.example/seed/b", "192.0.2.2");
        assert!(!seed.holds(asked));
        assert!(seed.begin("https://sim.example/seed/b", "192.0.2.2").is_some(), "and is itself not being asked");
    }

    #[test]
    fn a_seed_is_asked_again_after_a_growing_wait_and_not_for_ever() {
        let waits: Vec<u64> = (1..SEED_ATTEMPTS).map(|failed| seed_retry_pause(failed).expect("asked again").as_secs()).collect();
        assert_eq!(waits[..6], [2, 4, 8, 16, 30, 30]);
        assert!(waits[6..].iter().all(|wait| *wait == 30));
        assert_eq!(waits.len(), 29, "a wait before each attempt but the first");
        // The attempt after which there is no other.
        assert_eq!(seed_retry_pause(SEED_ATTEMPTS), None);
        assert_eq!(seed_retry_pause(SEED_ATTEMPTS + 1), None);
        assert_eq!(seed_retry_pause(u32::MAX), None);
    }

    #[test]
    fn stamp_adds_id_and_timestamp_to_chat() {
        let mut p = json!({ "text": "hi" });
        stamp_event("chat", &mut p);
        assert!(p.get("id").and_then(|v| v.as_str()).is_some());
        assert!(p.get("timestamp").and_then(|v| v.as_u64()).is_some());
    }

    #[test]
    fn stamp_keeps_a_timestamp_the_engine_set() {
        // Radar range reports are dated with the arrival, which can be
        // seconds before the line goes out; the stamp must not overwrite it.
        let mut p = json!({ "text": "entered radar range (12 m).", "timestamp": 1234 });
        stamp_event("chat", &mut p);
        assert_eq!(p["timestamp"], 1234);
        assert!(p.get("id").and_then(|v| v.as_str()).is_some());
    }

    #[test]
    fn stamp_targets_im_message_and_leaves_others() {
        let mut im = json!({ "sessionId": "s", "message": { "text": "hi" } });
        stamp_event("im", &mut im);
        assert!(im["message"].get("id").is_some());
        assert!(im.get("id").is_none()); // no top-level id for im, it goes on the message
        let mut region = json!({ "name": "Natoma" });
        stamp_event("region", &mut region);
        assert!(region.get("id").is_none()); // left untouched
    }

    #[test]
    fn stamp_marks_a_notice_in_a_conversation_like_a_line() {
        // The page keys the row by the id and dates it with the timestamp.
        let mut notice = json!({ "sessionId": "s", "text": "not sent" });
        stamp_event("im-session-notice", &mut notice);
        assert_eq!(notice.get("id").and_then(|v| v.as_str()).map(str::len), Some(36));
        assert!(notice.get("timestamp").and_then(|v| v.as_u64()).is_some_and(|at| at > 0));
        let first = notice["id"].clone();
        let mut next = json!({ "sessionId": "s", "text": "not sent" });
        stamp_event("im-session-notice", &mut next);
        assert_ne!(next["id"], first, "each notice is its own row");
    }

    #[test]
    fn gen_id_is_uuid_shaped() {
        let id = gen_id();
        assert_eq!(id.len(), 36);
        assert_eq!(id.as_bytes()[8], b'-');
    }

    #[test]
    fn inbound_pin_is_the_whole_address() {
        let target: SocketAddr = "216.82.44.10:13005".parse().unwrap();
        assert!(inbound_allowed("216.82.44.10:13005".parse().unwrap(), target));
        // A sibling region on the same host: same IP, another port. After a
        // teleport that is the region we just left, and its packets must not
        // land in the new region's state.
        assert!(!inbound_allowed("216.82.44.10:13006".parse().unwrap(), target));
        // Off-path entirely.
        assert!(!inbound_allowed("10.0.0.7:13005".parse().unwrap(), target));
    }

    #[test]
    fn messages_reserved_for_the_event_queue_are_refused_over_udp() {
        let reg = crate::codec::template::build_registry();
        let none = HashSet::new();
        // A region change names the simulator and the capabilities to move
        // to; over UDP it is only ever a forgery.
        for name in ["TeleportFinish", "CrossedRegion", "EnableSimulator"] {
            assert!(refused_over_udp(&reg, &none, name), "{name}");
        }
        assert!(!refused_over_udp(&reg, &none, "ChatFromSimulator"));
        assert!(!refused_over_udp(&reg, &none, "TeleportStart"));
        assert!(!refused_over_udp(&reg, &none, "NoSuchMessage"));
        // What the grid listed at login is refused as well as what the
        // template marks.
        let listed: HashSet<String> = ["ChatFromSimulator".to_string()].into_iter().collect();
        assert!(refused_over_udp(&reg, &listed, "ChatFromSimulator"));
        assert!(refused_over_udp(&reg, &listed, "TeleportFinish"));
        assert!(!refused_over_udp(&reg, &listed, "ImprovedInstantMessage"));
    }

    #[test]
    fn retarget_moves_the_pin_with_the_region() {
        // Before the crossing the old region is the pin; after `retarget` the
        // new one is, and the old region's traffic is what gets dropped.
        let old: SocketAddr = "216.82.44.10:13005".parse().unwrap();
        let new: SocketAddr = "216.82.44.10:13006".parse().unwrap();
        let target = Mutex::new(old);
        assert!(inbound_allowed(old, *target.lock().unwrap()));
        *target.lock().unwrap() = new;
        assert!(!inbound_allowed(old, *target.lock().unwrap()));
        assert!(inbound_allowed(new, *target.lock().unwrap()));
    }

    fn prim(local_id: u32, pos: [f32; 3]) -> crate::bridge::objects::ObjectRow {
        crate::bridge::objects::ObjectRow { local_id, pos, ..Default::default() }
    }

    #[test]
    fn a_scan_names_the_point_its_distances_are_measured_from() {
        // No avatar row yet, so the last position reported is where the agent is.
        let mut st = SessionState { last_pos: Some([100.0, 50.0, 30.0]), ..Default::default() };
        st.objects.upsert(prim(7, [103.0, 54.0, 30.0]));
        let scan = scan_nearby(&st, 32.0, Default::default());
        assert_eq!(scan.10, [100.0, 50.0, 30.0]);
        assert_eq!(scan.0.len(), 1);
        // The row's distance and its position agree with that point: 3, 4, 5.
        assert_eq!(scan.0[0]["distance"], 5.0);
        assert_eq!(scan.0[0]["position"]["x"], 103.0);
        assert_eq!(scan.0[0]["position"]["y"], 54.0);
        assert_eq!(scan.0[0]["position"]["z"], 30.0);
    }

    #[test]
    fn a_scan_measures_from_the_avatar_once_the_region_has_sent_it() {
        use crate::bridge::objects::{id_bytes, ObjectRow, PCODE_AVATAR};
        let me = "aa000000-0000-0000-0000-000000000001";
        let mut st = SessionState {
            agent_id: me.into(),
            last_pos: Some([100.0, 50.0, 30.0]),
            ..Default::default()
        };
        st.objects.upsert(ObjectRow {
            local_id: 42,
            full_id: id_bytes(me),
            pcode: PCODE_AVATAR,
            pos: [10.0, 20.0, 40.0],
            ..Default::default()
        });
        st.objects.upsert(prim(7, [10.0, 26.0, 48.0]));
        let scan = scan_nearby(&st, 32.0, Default::default());
        assert_eq!(scan.10, [10.0, 20.0, 40.0]);
        // 6 north and 8 up of the avatar, not 90 west of the stale report.
        assert_eq!(scan.0.len(), 1);
        assert_eq!(scan.0[0]["distance"], 10.0);
    }

    #[test]
    fn a_scan_before_any_position_is_known_still_names_a_point() {
        let scan = scan_nearby(&SessionState::default(), 32.0, Default::default());
        assert_eq!(scan.10, NO_FIX);
        assert!(scan.0.is_empty());
    }
}

/// Stamp `id` and `timestamp` onto the events the UI keys by them.
fn stamp_event(event: &str, payload: &mut Value) {
    let now = now_ms();
    if let Value::Object(m) = payload {
        match event {
            "chat" | "event" | "im-session-notice" => {
                m.entry("id").or_insert_with(|| json!(gen_id()));
                m.entry("timestamp").or_insert_with(|| json!(now));
            }
            "im" => {
                if let Some(Value::Object(msg)) = m.get_mut("message") {
                    msg.entry("id").or_insert_with(|| json!(gen_id()));
                    msg.entry("timestamp").or_insert_with(|| json!(now));
                }
            }
            _ => {}
        }
    }
}

fn now_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let c = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{:032x}", nanos ^ ((c as u128) << 96))
}

fn parse_addr(ip: &str, port: u16) -> Option<SocketAddr> {
    format!("{}:{}", ip, port).parse().ok()
}

/// Resolve a target that may be an IP literal or (rarely, on OpenSim) a hostname.
/// The DNS lookup is async so it never blocks a Tokio worker.
async fn resolve_target(ip: &str, port: u16) -> Option<SocketAddr> {
    if let Some(addr) = parse_addr(ip, port) {
        return Some(addr);
    }
    tokio::net::lookup_host((ip, port))
        .await
        .ok()
        .and_then(|mut it| it.find(|a| a.is_ipv4()).or_else(|| it.next()))
}

/// High-frequency inbound messages the UI never consumes (we have no 3D world).
/// These are single-byte message ids sitting at offset 6; we drop them only when
/// they're unreliable, so a needed ack is never skipped.
const IGNORED_HIGH_FREQ: &[u8] = &[
    11, // LayerData
    12, // ObjectUpdate
    13, // ObjectUpdateCompressed
    14, // ObjectUpdateCached
    15, // ImprovedTerseObjectUpdate
    16, // KillObject
    // 20 (AvatarAnimation) is routed: the sim waits on us to FINISH_ANIM
    29, // SoundTrigger
    30, // ObjectAnimation
];

/// The high-frequency object stream the engine DOES consume, carved back out
/// of the ignore list above: full/compressed/cached updates and kills, plus
/// ImprovedTerseObjectUpdate (15) - the per-frame movement channel, without
/// which every tracked object's position freezes at its entry point.
const OBJECT_HIGH_FREQ: &[u8] = &[12, 13, 14, 15, 16];

/// Medium-frequency inbound messages the UI never uses (encoded as `0xFF <n>`
/// at offset 6-7). These spike too when lots of avatars are around (gesture/typing
/// beams, object property pushes, attached sounds). We keep CoarseLocationUpdate
/// (6, radar) and CrossedRegion/ConfirmEnableSimulator (7/8, teleport).
const IGNORED_MEDIUM_FREQ: &[u8] = &[
    9,  // ObjectProperties
    10, // ObjectPropertiesFamily
    13, // AttachedSound
    14, // AttachedSoundGainChange
    15, // PreloadSound
    17, // ViewerEffect
];

/// Open a new circuit toward `sim_ip:sim_port` and spawn its background tasks.
/// `engine` = Some((agent_id, session_uuid)) runs the native session engine
/// (decoding and routing inbound); None falls back to the legacy raw relay (JS
/// frontend). Returns `(session_id, session, local_port)`.
pub async fn open(
    app: AppHandle,
    registry: Arc<Registry>,
    sim_ip: &str,
    sim_port: u16,
    engine: Option<EngineInit>,
) -> Result<(String, Arc<Session>, u16), String> {
    let target = resolve_target(sim_ip, sim_port)
        .await
        .ok_or_else(|| ui_err("err.invalidSimAddress", json!({})))?;
    let socket = UdpSocket::bind("0.0.0.0:0")
        .await
        .map_err(|e| ui_err("err.socketBindFailed", json!({ "error": e.to_string() })))?;
    let local_port = socket.local_addr().map(|a| a.port()).unwrap_or(0);
    let udp = Arc::new(socket);

    let udp_banned = engine.as_ref().map(|e| e.udp_banned.clone()).unwrap_or_default();
    let engine_state = engine.map(|e| SessionState {
        agent_id: e.agent_id,
        session_uuid: e.session_uuid,
        sim_ip: e.sim_ip,
        sim_port: e.sim_port,
        circuit_code: e.circuit_code,
        caps: e.caps,
        closed_chats: e.closed_chats,
        im_threads: e.im_memory.0,
        offline_seen: e.im_memory.1,
        ..Default::default()
    });
    let engine_mode = engine_state.is_some();

    let session = Arc::new(Session {
        udp: udp.clone(),
        target: Mutex::new(target),
        local_port,
        seq: AtomicU32::new(1),
        tasks: Mutex::new(Vec::new()),
        registry,
        engine: Mutex::new(engine_state),
        awaiting: Mutex::new(HashMap::new()),
        pending_acks: Mutex::new(Vec::new()),
        recent_reliable: Mutex::new(VecDeque::new()),
        recent_name_reqs: Mutex::new(HashMap::new()),
        eq_task: Mutex::new(None),
        closed: AtomicBool::new(false),
        logout_acked: AtomicBool::new(false),
        last_inbound: AtomicU64::new(mono_ms()),
        region_seed: Mutex::new(RegionSeed::default()),
        eq_recover: AtomicU32::new(0),
        props_drain_gen: AtomicU64::new(0),
        finish_anim_at: AtomicU64::new(0),
        probing: AtomicBool::new(false),
        region_lookups: Default::default(),
        udp_banned,
    });
    let session_id = now_id();

    // Nothing listens for connections from outside: everything a simulator
    // has to say arrives on this circuit's own socket or over the event queue.
    let reader = spawn_reader(app.clone(), session.clone(), session_id.clone());
    {
        let mut tasks = session.tasks.lock().unwrap();
        tasks.push(reader);
        if engine_mode {
            tasks.push(spawn_resender(session.clone()));
            tasks.push(spawn_watchdog(app.clone(), session.clone()));
            tasks.push(spawn_agent_update(session.clone()));
            tasks.push(spawn_net_meter(app, session.clone()));
        }
    }

    Ok((session_id, session, local_port))
}

/// Periodically resend unacked reliable packets (engine path). Declaring the
/// circuit dead is the watchdog's job, not the resender's, so this just loops for
/// the whole life of the session.
fn spawn_resender(session: Arc<Session>) -> JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_millis(1000)).await;
            session.resend_unacked().await;
        }
    })
}

/// Tell the sim where we're standing, once a second.
fn spawn_agent_update(session: Arc<Session>) -> JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_millis(1000)).await;
            if let Some(body) = session.agent_update_keepalive() {
                session.send_encoded("AgentUpdate", &body, false).await;
            }
        }
    })
}

/// Emit a throttled traffic rate for the top-bar indicator: one `net-rate`
/// event every 2s with bytes-per-second in/out since the last tick, plus the
/// running totals since launch. Skips the emit entirely when nothing moved,
/// so an idle session costs no DOM work.
fn spawn_net_meter(app: AppHandle, session: Arc<Session>) -> JoinHandle<()> {
    const TICK_MS: u64 = 2000;
    tokio::spawn(async move {
        let (mut last_in, mut last_out) = crate::bridge::netmeter::totals();
        let mut was_quiet = false;
        loop {
            tokio::time::sleep(Duration::from_millis(TICK_MS)).await;
            let (now_in, now_out) = crate::bridge::netmeter::totals();
            let in_bps = (now_in.saturating_sub(last_in)) * 1000 / TICK_MS;
            let out_bps = (now_out.saturating_sub(last_out)) * 1000 / TICK_MS;
            last_in = now_in;
            last_out = now_out;
            let quiet = in_bps == 0 && out_bps == 0;
            // Emit one zero-rate tick so the bar drains, then stay silent.
            if quiet && was_quiet {
                continue;
            }
            was_quiet = quiet;
            // The label and the log-scaled bar level ship precomputed; the
            // frontend only turns them into pixels (and the totals into its
            // own language). The shape is the NetRate struct, which is also
            // what generates the frontend's type.
            let totals = crate::bridge::netmeter::totals_line();
            session.emit_live(
                &app,
                "net-rate",
                crate::bridge::events::payload(crate::bridge::events::NetRate {
                    in_bps,
                    out_bps,
                    label: format!(
                        "\u{2193} {}  \u{2191} {}",
                        crate::bridge::netmeter::format_rate(in_bps),
                        crate::bridge::netmeter::format_rate(out_bps)
                    ),
                    level: crate::bridge::netmeter::rate_level(in_bps + out_bps),
                    in_total: now_in,
                    out_total: now_out,
                    totals_label: totals.text,
                    totals_label_key: totals.key,
                    totals_label_args: totals.args,
                }),
            );
        }
    })
}

/// Watchdog: a live sim always sends *something* within a minute or two (region
/// data, object/terse updates, or at least a periodic StartPingCheck), so if we
/// hear nothing for the whole heartbeat window the circuit is dead - report it and
/// stop. Catches silent network drops and OS suspend that no resend timeout would.
/// The verdict only goes to the UI while this is still the live session: a
/// circuit that was logged out or replaced has nothing to report.
fn spawn_watchdog(app: AppHandle, session: Arc<Session>) -> JoinHandle<()> {
    const HEARTBEAT_TIMEOUT_MS: u64 = 100_000; // 100s silence => dead circuit
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(15)).await;
            let last = session.last_inbound.load(Ordering::Relaxed);
            if mono_ms().saturating_sub(last) > HEARTBEAT_TIMEOUT_MS {
                let mut lost = json!({});
                UiText::new("session.lostConnectionNoResponse", json!({}))
                .fields(&mut lost, "reason");
                session.emit_live(&app, "session-lost", lost);
                break;
            }
        }
    })
}

/// Whether an inbound datagram is from the sim this circuit points at. The
/// whole address counts, not just the IP: Linden runs several regions per
/// host on different ports, so after a teleport to a sibling region the old
/// region's packets share the IP and differ only by port. `retarget` moves
/// the target before the new region's first packet lands, so comparing
/// against the current target is exactly right on both sides of a crossing.
fn inbound_allowed(from: SocketAddr, target: SocketAddr) -> bool {
    from == target
}

/// Whether a message is one the circuit must not act on when it arrives by
/// UDP: the template marks it `UDPBlackListed`, or the grid listed it at
/// login. Those travel over the event queue only - a region change among
/// them, which names the simulator and the capabilities to move to.
fn refused_over_udp(reg: &Registry, banned: &HashSet<String>, name: &str) -> bool {
    banned.contains(name) || reg.by_name(name).is_some_and(|def| def.udp_blacklisted)
}

fn spawn_reader(app: AppHandle, session: Arc<Session>, session_id: String) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut buf = vec![0u8; 65535];
        loop {
            let (n, from) = match session.udp.recv_from(&mut buf).await {
                Ok(v) => v,
                Err(_) => {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    continue;
                }
            };
            // Only accept datagrams from the sim this circuit currently points at,
            // IP and port both (see inbound_allowed). The socket is unconnected
            // (retarget swaps the sim on region change), so without this an
            // off-path attacker who found the ephemeral port could inject forged
            // sim traffic, and the region we just left could keep feeding its
            // packets into the new region's state.
            let pinned = *session.target.lock().unwrap();
            if !inbound_allowed(from, pinned) {
                // Rejected traffic does NOT refresh last_inbound, so a wrong pin
                // starves the heartbeat watchdog and surfaces as a bogus
                // "lost connection" - the connection dot flapping yellow while
                // the circuit is really fine. Say so, throttled, rather than
                // discarding in silence.
                static LAST_WARN: AtomicU64 = AtomicU64::new(0);
                let now = mono_ms();
                if now.saturating_sub(LAST_WARN.load(Ordering::Relaxed)) > 5_000 {
                    LAST_WARN.store(now, Ordering::Relaxed);
                    crate::dlog!(
                        "circuit: dropped {} bytes from {} - pinned to {} (off-path, or the region we just left)",
                        n, from, pinned
                    );
                }
                continue;
            }
            session.last_inbound.store(mono_ms(), Ordering::Relaxed);
            crate::bridge::netmeter::note_in(crate::bridge::netmeter::Lane::Udp, n);
            let datagram = &buf[..n];

            // Drop high/medium-frequency floods before they reach IPC, but only when
            // unreliable and ack-free (acks for our reliable sends ride along on these).
            if datagram.len() >= 7
                && (datagram[0] & codec::FLAG_RELIABLE) == 0
                && (datagram[0] & codec::FLAG_ACK) == 0
                && datagram[5] == 0
            {
                let b6 = datagram[6];
                if b6 != 0xFF {
                    if IGNORED_HIGH_FREQ.contains(&b6) && !OBJECT_HIGH_FREQ.contains(&b6) {
                        continue;
                    }
                } else if datagram.len() >= 8
                    && datagram[7] != 0xFF
                    && IGNORED_MEDIUM_FREQ.contains(&datagram[7])
                    // 9 = ObjectProperties (detail view), 10 = ObjectPropertiesFamily (list names)
                    && !(datagram[7] == 9 || datagram[7] == 10)
                {
                    continue;
                }
            }

            if session.has_engine() {
                // Native engine: decode, route, and perform the sends/emits right here.
                let dg = datagram.to_vec();
                session.handle_datagram(&app, &dg).await;
            } else {
                // Legacy raw relay: hand it off for the JS frontend's codec to decode and route.
                let _ = app.emit(
                    "minibee-viewer://packet-raw",
                    json!({ "sessionId": session_id, "packet": B64.encode(datagram) }),
                );
            }
        }
    })
}

/// Where distances are measured from before any position is known.
const NO_FIX: [f32; 3] = [128.0, 128.0, 25.0];

/// Where distances are measured from: the avatar's object-update position when known,
/// otherwise the last coarse/teleport position we emitted.
fn agent_eye(st: &SessionState) -> [f32; 3] {
    if !st.agent_id.is_empty() {
        if let Some(pos) = st.objects.agent_region_pos(&st.agent_id) {
            return pos;
        }
    }
    st.last_pos
        .map(|p| [p[0] as f32, p[1] as f32, p[2] as f32])
        .unwrap_or(NO_FIX)
}

/// One reading of the nearby table: the list rows, the ids whose names are still to be
/// looked up, then pending, tracked, cached, nearest, roots, unresolved parents,
/// attachments tracked and attachments in range, and last the point every distance in
/// it was measured from.
pub type NearbyScan = (
    Vec<serde_json::Value>,
    Vec<String>,
    usize,
    usize,
    usize,
    f32,
    usize,
    usize,
    usize,
    usize,
    [f32; 3],
);

fn scan_nearby(
    st: &SessionState,
    range: f32,
    filters: crate::bridge::objects::ListFilters,
) -> NearbyScan {
    let from = agent_eye(st);
    let (attachments_tracked, attachments_in_range) = st.objects.attachment_stats(from, range);
    let (entries, resolve_ids) = st.objects.nearby_list_entries(from, range, filters);
    let (tracked, roots, nearest_root, nearest) = st.objects.census(from);
    let cached = st.objects.cached_id_count();
    let unresolved = st.objects.unresolved_parent_count();
    crate::dlog!(
        "nearby: from=({:.0},{:.0},{:.0}) range={}m tracked={} roots={} attachments={}/{} unresolved_parents={} nearest_root={:.1}m nearest={:.1}m -> {} list root(s)",
        from[0],
        from[1],
        from[2],
        range,
        tracked,
        roots,
        attachments_in_range,
        attachments_tracked,
        unresolved,
        nearest_root,
        nearest,
        entries.len()
    );
    (
        entries,
        resolve_ids,
        st.objects.pending_props(from, range),
        tracked,
        cached,
        nearest,
        roots,
        unresolved,
        attachments_tracked,
        attachments_in_range,
        from,
    )
}
