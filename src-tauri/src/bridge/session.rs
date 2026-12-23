//! Session engine: turns decoded UDP packets into the responses we send back and
//! the UI-level events we surface, taking over from the frontend `Circuit` +
//! `sl-transport` layer.
//!
//! The heart of it, `route`, is a pure function: hand it the mutable session
//! state and a decoded packet and it hands back a list of `Action`s (packets to
//! send, events to emit). The caller does all the socket / IPC I/O, which keeps
//! the routing logic unit-testable without a live circuit. `route_eq` is the
//! same for what the event queue brings.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fmt::Write;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde_json::{json, Value};

use crate::bridge::util::truthy;
use crate::uitext::UiText;

/// A UI-facing event name; it goes out as `minibee-viewer://<event>`.
pub type EventName = String;

/// A single piece of work that routing a packet produces.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Encode this message and send it out on the circuit.
    Send { name: String, blocks: Value, reliable: bool },
    /// Hand a UI event to the frontend.
    Emit { event: EventName, payload: Value },
    /// Queue these agent ids for name resolution. The IO layer debounces them and
    /// uses the GetDisplayNames cap, falling back to UUIDNameRequest.
    ResolveNames(Vec<String>),
    /// Point the circuit at a new sim and re-handshake, as on a teleport or region cross.
    Retarget {
        sim_ip: String,
        sim_port: u16,
        agent_id: String,
        session_uuid: String,
        circuit_code: u32,
    },
    /// After moving to a different sim, re-fetch that region's capabilities from
    /// the new seed URL and restart the EventQueue against them. This is
    /// best-effort: if it fails, the (already retargeted) UDP circuit still works.
    RefreshCaps { seed_url: String, sim_ip: String },
    /// A neighbour sim introduced itself (EnableSimulator, then its seed via
    /// EstablishAgentCommunication): fetch that region's voice capabilities so
    /// spatial voice can span the border. Voice only - no circuit, no
    /// EventQueue against the neighbour.
    NeighbourVoiceCaps { key: String, grid_x: i64, grid_y: i64, seed_url: String, sim_ip: String },
    /// Accept a ChatterBox conference/ad-hoc invitation through the
    /// ChatSessionRequest cap, so the sim enrolls us and sends the roster plus any
    /// later messages. Skip it and the agent only ever sees a conference's first line.
    AcceptChatSession { session_id: String },
    /// Ask the region for a 360-degree interest list, so object updates aren't culled to
    /// a camera frustum we don't have. Sent on arrival, since each region decides this
    /// for itself. See `caps::interest_list_360`.
    InterestList360,
    /// A transient sim-driven animation (landing, standing up...) is playing on
    /// our avatar. A rendering viewer plays the clip and reports back when it
    /// ends; we wait roughly a clip length, then send AGENT_CONTROL_FINISH_ANIM
    /// and re-assert the default stand. Without that reply the sim's avatar
    /// state machine parks mid-transition ("about to land, forever").
    FinishAnim { delay_ms: u64 },
    /// Rez any Current Outfit Folder attachments the sim didn't restore by
    /// itself, a little while after arriving in a region. See `outfit::restore`.
    RestoreOutfit { delay_ms: u64 },
    /// The block list has this long to arrive; after that the messages kept
    /// while the account was offline are asked for without it. See
    /// `SessionState::offline_messages_request`.
    OfflineMessagesDeadline { delay_ms: u64 },
    /// A blocked resident's offer has left this object in the inventory, and
    /// nobody is asked about it: file it in Trash. See
    /// `inventory::discard_offer`.
    DiscardOffer { object_id: String },
}

impl Action {
    fn send(name: &str, blocks: Value, reliable: bool) -> Action {
        Action::Send { name: name.to_string(), blocks, reliable }
    }
    fn emit(event: &str, payload: Value) -> Action {
        Action::Emit { event: event.to_string(), payload }
    }
}

/// Live session state built up from the circuit. It grows as more handlers are ported.
#[derive(Debug, Default, Clone)]
pub struct SessionState {
    pub agent_id: String,
    pub session_uuid: String,
    pub region_name: String,
    pub region_id: String,
    /// Region grid coords (global/256) and access level. We keep these current
    /// across teleports and region crossings so region and position events carry
    /// them; otherwise the UI map's self-marker and "center on self" stay stuck on
    /// the old region. 0 means "not yet known", so don't overwrite the login value.
    pub region_grid_x: i64,
    pub region_grid_y: i64,
    pub region_access: i64,
    /// The sim product label from the handshake ("Mainland / Full Region"...).
    pub region_product: String,
    /// Region flags (extended when the sim sends them): resell/subdivide
    /// clauses for the Covenant tab live in bits 7 and 26.
    pub region_flags: u64,
    pub handshake_reply_sent: bool,
    /// Resolved display name per agent id, fed by name replies and agent data.
    pub names: HashMap<String, String>,
    /// Last self position we emitted (coarse), used for the 0.25m move threshold.
    pub last_pos: Option<[f64; 3]>,
    /// Our avatar's last known body rotation (quaternion), from its own full
    /// ObjectUpdate. Voice reports it so spatial pan tracks which way we face.
    pub last_rot: Option<[f64; 4]>,
    /// The last coarse self-position rejected as a wild jump (x, y). If the
    /// next radar tick lands on the same spot, last_pos is the stale side and
    /// the jump is accepted as a repair. See the CoarseLocationUpdate arm.
    pub coarse_repair: Option<[f64; 2]>,
    pub active_group_id: String,
    pub active_group_title: String,
    /// Current sim endpoint and circuit code, needed for the teleport/region-cross re-handshake.
    pub sim_ip: String,
    pub sim_port: u16,
    pub circuit_code: u32,
    /// Region capability URLs (EventQueueGet, GetDisplayNames, and so on).
    pub caps: HashMap<String, String>,
    /// Groups the agent belongs to (lowercased ids), used for parcel edit-gating.
    pub groups: HashSet<String>,
    /// The agent's group powers (lowercased group id -> GP_* bitmask), so that
    /// editing group land can demand the actual land power rather than mere membership.
    pub group_powers: HashMap<String, u64>,
    /// What we know about each group we belong to (lowercased id -> that group's
    /// row). The sim may describe our membership across several
    /// AgentGroupDataUpdate messages, so these accumulate rather than replace;
    /// see merge_group_data.
    pub group_data: HashMap<String, Value>,
    /// True while we're sitting on something, learned from AvatarSitResponse and
    /// cleared when we stand. Teleports check this: the sim won't move a seated
    /// avatar, so we have to stand up first.
    pub sitting: bool,
    /// The object we're sitting on, when we are.
    pub sit_object: String,
    /// True while the seat is the ground. That one is ours to remember: the sim
    /// has no message for it, and describes the avatar as it does one standing.
    pub ground_sit: bool,
    /// True between sending AgentRequestSit and hearing back. A named alert
    /// (CantSitNoRoom and friends) arriving while this is set means the sim
    /// refused the sit; a timeout in `sl_object_sit` covers the silent refusals.
    pub sit_pending: bool,
    /// Counts the sit requests made. The wait for one request's answer ends
    /// under its own number, so it never speaks for a later request.
    pub sit_ticket: u64,
    /// Whether we've asked to fly. Unlike the one-shot sit/stand requests, the sim
    /// expects AGENT_CONTROL_FLY on every AgentUpdate, so we have to remember it.
    pub flying: bool,
    /// Whether the Interactions tab has asked for the nearby list. Tracking itself is
    /// always on - this only records that somebody is looking.
    pub object_scan: bool,
    pub objects: crate::bridge::objects::ObjectTable,
    /// When we last asked the sim for object names, so a busy list can't turn into a
    /// stream of requests. Nothing here is worth annoying Linden Lab over.
    pub props_asked_ms: u64,
    /// Where the last teleport was aimed, so `teleport-started` can tell the UI the
    /// destination. TeleportStart itself only carries flags.
    pub tp_target: Option<Value>,
    /// The user called the running teleport off. Until another begins or this
    /// one ends, its progress notes are not passed on: nothing is under way
    /// for them to report on.
    pub tp_cancelled: bool,
    /// Wall-clock ms, refreshed by the IO layer before every route() call so that
    /// time-based dedup stays deterministic and testable.
    pub now_ms: u64,
    /// IM content dedup: key -> last-seen ms (see `note_im`/`im_recent`), capped
    /// at 600 entries.
    pub im_dedup: HashMap<String, u64>,
    /// Where the fetch of messages kept while the account was offline stands.
    pub offline: OfflineFetch,
    /// The stored messages delivered this login, by what identifies one (see
    /// `offline_replay`): the same stored message handed over twice is shown,
    /// and written to the chat log, once.
    pub offline_seen: HashSet<u64>,
    /// What stands in each private conversation of this login, and what each
    /// was handed as history (see `chathistory::Threads`).
    pub im_threads: crate::bridge::chathistory::Threads,
    /// Transaction ids whose payment description has already been surfaced, so a
    /// repeated MoneyBalanceReply for the same transaction updates the balance
    /// without posting a second transaction card.
    pub money_tx_seen: VecDeque<String>,
    /// Per-IM-session roster, so the incremental ChatterBoxSessionAgentListUpdates
    /// deltas can be merged into a full snapshot (the UI replaces the list wholesale).
    pub im_rosters: HashMap<String, ImRoster>,
    /// Chat sessions that are to stay closed, lowercased: the groups whose
    /// chat the user closed or muted (remembered by the interface across
    /// logins, and handed over when the session starts) and the conferences
    /// left during this login. The grid re-invites us to a group's chat with
    /// its next message; for these the invitation is not taken up, nothing
    /// is shown, and the grid is told we have left. The interface decides
    /// what is on the list - a muted group with its chat open is not, so
    /// that chat keeps filling quietly - and opening a chat from the group
    /// takes the id out again before the session is started (see
    /// `set_closed_chats`).
    pub closed_chats: HashSet<String>,
    /// Inbound file transfers in progress, keyed by the id we chose when asking. The mute
    /// list is the only thing we fetch this way.
    pub xfers: HashMap<u64, XferIn>,
    /// Counter feeding unique transfer ids.
    pub xfer_seq: u32,
    /// True once we've asked for the mute list, so `UseCachedMuteList` - which we can
    /// never honour, having no disk cache - can't bounce us into asking forever.
    pub mute_asked: bool,
    /// The grid block list as an inbound filter: lowercased id -> mute flags,
    /// agents, objects, and groups alike. Flag bits are exemptions - 0 is a
    /// full block, bit 1 spares text - which is how the grid's mute-list
    /// file encodes them.
    pub muted: HashMap<String, u32>,
    /// Names blocked as names: the entries of the grid's list that are made
    /// by name or carry no id. Whatever bears such a name is unheard, whoever
    /// owns it - how an object that comes back under a new id each time is
    /// kept quiet.
    pub muted_names: HashSet<String>,
    /// The account each blocked resident's entry names, by id (see
    /// `account_key`). The grid sends a group invitation and a group notice
    /// with their sender's name and no id for them, so a block can only meet
    /// those by name. A row may outlive its block: it counts only while its
    /// id is still blocked.
    pub muted_accounts: HashMap<String, String>,
    /// Blocks and unblocks made this session, by id, re-applied over every
    /// fetched list - the filter and the rows it is shown by. The sim's file
    /// can predate a write that's already on the wire, so a fetch alone
    /// would undo it.
    pub mute_overrides: HashMap<String, MuteWrite>,
    /// Names unblocked this session, taken out of every fetched list for the
    /// same reason.
    pub unmuted_names: HashSet<String>,
    /// Residents whose notes the AgentProfile cap has actually delivered, lowercased.
    ///
    /// The cap is authoritative where it answers, but it does not always carry a
    /// `notes` key - so the presence of the capability alone can't be what silences
    /// the legacy `AvatarNotesReply`, or notes would never arrive at all and the
    /// field would sit on "Loading notes" forever. Recording real deliveries lets
    /// the legacy reply fill in, while still keeping a late empty one from blanking
    /// notes the cap already gave us.
    pub cap_notes: HashSet<String>,
    /// Directory search results accumulated per QueryID. One DirFindQuery answer
    /// arrives as several UDP reply packets (~30 rows each); the search command
    /// polls this until a page is complete, then takes the whole batch at once.
    pub dir_searches: HashMap<String, DirSearch>,
    /// Highest agent-parcel SequenceID seen this region. The sim numbers its
    /// own parcel pushes; an out-of-order one is stale and must not repaint
    /// the Land tab / music stream with old data.
    pub agent_parcel_seq: i64,
    /// Hash of the last `parcel` payload we emitted, so duplicate replies
    /// (request races, resends) don't re-blink the UI.
    pub last_parcel_hash: u64,
    /// Authoritative snapshot of the current parcel, refreshed by every gated
    /// parcel emit. Money-moving commands (buy, buy pass) read price and area
    /// from HERE, never from the frontend - a stale or tampered UI must not be
    /// able to buy the wrong parcel or at the wrong price.
    pub parcel_snapshot: Option<ParcelSnapshot>,
    /// The description of the parcel stood on as it was last given, kept so
    /// that it can be given again once more is known: the parcel's own id
    /// and traffic, or the id of a region that had yet to name itself.
    pub parcel_payload: Option<Value>,
    /// The own id and the traffic of the parcel stood on, once asked for.
    pub parcel_dwell: Option<ParcelDwell>,
    /// Access/ban list entries accumulated across ParcelAccessListReply
    /// packets, keyed by (local_id, list flags).
    pub access_lists: HashMap<(i64, u32), Vec<Value>>,
    /// An in-flight covenant download over the estate transfer channel:
    /// (transfer id, the packets received so far).
    pub covenant_xfer: Option<(String, TransferParts)>,
    /// An in-flight script-source download over the asset transfer channel.
    pub script_xfer: Option<ScriptXfer>,
    /// Adjacent sims announced by EnableSimulator, keyed "ip:port", holding
    /// their grid coordinates until EstablishAgentCommunication brings the
    /// seed capability (voice needs both halves).
    pub neighbour_sims: HashMap<String, (i64, i64)>,
    /// Radar range reports (see `radar_range_reports`): who is within the
    /// alert range right now (lowercased ids), whether the first sweep after
    /// arriving has been taken (it only records who was already there), and
    /// the newcomers whose report is waiting for their name.
    pub radar_inside: HashSet<String>,
    pub radar_primed: bool,
    pub radar_pending: Vec<RadarPending>,
}

/// A resident newly within the radar's alert range whose name is still being
/// looked up; the report goes out when it lands, or after RADAR_NAME_WAIT_MS.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct RadarPending {
    pub id: String,
    pub range: f64,
    pub since_ms: u64,
}

/// The packets of one download over the transfer channel. They are joined in
/// the order of their numbers, whatever order they come in: a lost one is
/// sent again after its successors, which wait here until their turn.
#[derive(Debug, Default, Clone)]
pub struct TransferParts {
    /// The text so far: every packet before `next`, joined.
    joined: Vec<u8>,
    /// The number of the packet whose turn it is.
    next: i64,
    /// Packets that came ahead of their turn, each with its status.
    held: BTreeMap<i64, (i64, Vec<u8>)>,
    /// Bytes taken in, joined and held.
    bytes: usize,
}

/// Where a download stands after one more packet.
#[derive(Debug, PartialEq)]
pub(crate) enum TransferStep {
    More,
    Done(Vec<u8>),
    Failed,
}

impl TransferParts {
    /// More than any covenant, script or notecard holds.
    const MAX_BYTES: usize = 1 << 20;
    /// Packets carry about a thousand bytes each, and an empty one that
    /// waits still takes room.
    const MAX_HELD: usize = 4096;
    const MORE_FOLLOW: i64 = 0;
    const LAST: i64 = 1;

    /// Take one packet in. Status 0 says more follow and 1 that this packet
    /// closes the transfer; any other is the sim giving the transfer up.
    pub(crate) fn take(&mut self, packet: i64, status: i64, data: Vec<u8>) -> TransferStep {
        if !matches!(status, Self::MORE_FOLLOW | Self::LAST) {
            return TransferStep::Failed;
        }
        // The copy of a packet already here changes nothing.
        if packet < self.next || self.held.contains_key(&packet) {
            return TransferStep::More;
        }
        if self.bytes + data.len() > Self::MAX_BYTES {
            return TransferStep::Failed;
        }
        self.bytes += data.len();
        if packet > self.next {
            if self.held.len() >= Self::MAX_HELD {
                return TransferStep::Failed;
            }
            self.held.insert(packet, (status, data));
            return TransferStep::More;
        }
        // Its turn: join it, and after it every packet that waited for it.
        let mut turn = Some((status, data));
        while let Some((status, data)) = turn {
            self.joined.extend_from_slice(&data);
            if status == Self::LAST {
                return TransferStep::Done(std::mem::take(&mut self.joined));
            }
            self.next += 1;
            turn = self.held.remove(&self.next);
        }
        TransferStep::More
    }
}

/// Forget the download with this id and say that it failed, so that nothing
/// waits for a text that is not coming.
fn fail_transfer(state: &mut SessionState, id: &str) -> Option<Action> {
    if state.covenant_xfer.as_ref().is_some_and(|(t, _)| same_uuid(t, id)) {
        state.covenant_xfer = None;
        let mut failed = json!({ "ok": false });
        UiText::new("land.covenantDownloadFailed", json!({})).fields(&mut failed, "error");
        return Some(Action::emit("covenant-text", failed));
    }
    let x = state.script_xfer.take_if(|x| same_uuid(&x.transfer_id, id))?;
    let mut failed = json!({ "ok": false, "itemId": x.item_id });
    x.failure_line().fields(&mut failed, "error");
    Some(Action::emit(x.event(), failed))
}

/// A script or notecard text on its way down: which transfer, which inventory
/// item it is for, and the packets received so far.
#[derive(Debug, Default, Clone)]
pub struct ScriptXfer {
    pub transfer_id: String,
    pub item_id: String,
    /// true when this is a notecard download (unwrap the Linden text envelope,
    /// report as `notecard-source`); false for a plain script source.
    pub notecard: bool,
    pub parts: TransferParts,
}

impl ScriptXfer {
    fn event(&self) -> &'static str {
        if self.notecard { "notecard-source" } else { "script-source" }
    }
    /// The line reported when the sim refuses or drops the download.
    fn failure_line(&self) -> UiText {
        if self.notecard {
            UiText::new("notecards.downloadFailed", json!({}))
        } else {
            UiText::new("scripts.downloadFailed", json!({}))
        }
    }
}

/// Extract the plain text out of a Linden notecard container ("Linden text
/// version N { ... Text length NNN\n<text>}"). Anything that doesn't look
/// like a notecard comes back as-is - old covenants can be bare text.
pub(crate) fn notecard_text(raw: &[u8]) -> String {
    let looks_notecard = raw.starts_with(b"Linden text version");
    if looks_notecard && let Some(idx) = raw.windows(12).position(|w| w == b"Text length ") {
        let after = &raw[idx + 12..];
        if let Some(nl) = after.iter().position(|&b| b == b'\n') {
            let n: usize = String::from_utf8_lossy(&after[..nl]).trim().parse().unwrap_or(0);
            let body = &after[nl + 1..];
            let take = n.min(body.len());
            return String::from_utf8_lossy(&body[..take]).to_string();
        }
    }
    String::from_utf8_lossy(raw).trim_end_matches('\0').to_string()
}

/// How many inventory items ride embedded in a notecard container. A save
/// from this client writes text only, so anything above zero means a save
/// would drop those items - the editor warns first.
pub(crate) fn notecard_embedded_count(raw: &[u8]) -> i64 {
    if !raw.starts_with(b"Linden text version") {
        return 0;
    }
    let Some(idx) = raw.windows(6).position(|w| w == b"count ") else {
        return 0;
    };
    let after = &raw[idx + 6..];
    let end = after.iter().position(|&b| b == b'\n').unwrap_or(after.len());
    String::from_utf8_lossy(&after[..end]).trim().parse().unwrap_or(0)
}

/// What the money and voice paths need to know about the parcel under our feet.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ParcelSnapshot {
    /// The raw parcel flag bits, for voice-channel selection.
    pub flags: u32,
    pub local_id: i64,
    pub region_id: String,
    pub sale_price: i64,
    pub area: i64,
    pub auth_buyer_id: String,
    pub for_sale: bool,
    pub group_id: String,
    pub is_group_owned: bool,
    pub owner_id: String,
    pub pass_price: i64,
    pub pass_hours: f64,
    pub sell_passes: bool,
}

/// What a parcel's description leaves out and a question of its own brings:
/// the id the parcel has across the grid, and its traffic. `local_id` is the
/// parcel they were asked for.
#[derive(Debug, Clone, PartialEq)]
pub struct ParcelDwell {
    pub local_id: i64,
    pub parcel_id: String,
    pub dwell: f64,
}

/// The SequenceID our own parcel requests carry, and their answers with it.
pub(crate) const PARCEL_SEQ_OWN_REQUEST: i64 = -50000;

/// Gate a decoded parcel against staleness before it may repaint the UI.
/// `seq` is the reply's SequenceID (>= 0 are sim-initiated agent-parcel pushes,
/// PARCEL_SEQ_OWN_REQUEST answers our own requests); `aabb` is the parcel's
/// bounding box. Returns false when the parcel must be dropped.
fn parcel_fresh(state: &mut SessionState, seq: i64, aabb: Option<([f64; 3], [f64; 3])>) -> bool {
    // Any other negative number is a parcel the agent does not stand on: one
    // it ran into and may not enter (-20000 not in the group, -30000 not on
    // the list, -40000 banned), or a selected one (-10000). The box test
    // below would let it through - the agent is at its edge - and the land
    // pane, and what Buy acts on, would then be the neighbour's.
    if seq < 0 && seq != PARCEL_SEQ_OWN_REQUEST {
        crate::dlog!("parcel: dropped one the agent does not stand on (seq {seq})");
        return false;
    }
    // Sim pushes carry an increasing sequence; anything older than what we
    // already applied is a late duplicate.
    if seq > 0 {
        if seq <= state.agent_parcel_seq {
            crate::dlog!("parcel: dropped out-of-order push (seq {seq} <= {})", state.agent_parcel_seq);
            return false;
        }
        state.agent_parcel_seq = seq;
        return true;
    }
    // A reply to one of our own requests: it describes the parcel at wherever
    // we asked, which may no longer be where we stand (the login placeholder
    // race). If we know our position and the parcel's box, require a match.
    if let (Some(pos), Some((min, max))) = (state.last_pos, aabb) {
        let unset = min == [0.0; 3] && max == [0.0; 3];
        const PAD: f64 = 16.0; // absorbs movement between request and reply
        if !unset
            && (pos[0] < min[0] - PAD || pos[0] > max[0] + PAD
                || pos[1] < min[1] - PAD || pos[1] > max[1] + PAD)
        {
            crate::dlog!(
                "parcel: dropped stale reply (we stand at {:.0},{:.0}, parcel spans {:.0},{:.0}-{:.0},{:.0})",
                pos[0], pos[1], min[0], min[1], max[0], max[1]
            );
            return false;
        }
    }
    true
}

impl SessionState {
    /// The circuit moves to another simulator. The region arrived at has yet
    /// to name itself, and nothing held about the parcel stood on - its
    /// description, its own id and traffic, its lists, the numbering of what
    /// the region says about it - is about the place arrived at.
    fn enter_sim(&mut self, sim_ip: &str, sim_port: u16) {
        self.sim_ip = sim_ip.to_string();
        self.sim_port = sim_port;
        self.handshake_reply_sent = false;
        self.agent_parcel_seq = 0;
        self.last_parcel_hash = 0;
        self.parcel_snapshot = None;
        self.parcel_payload = None;
        self.parcel_dwell = None;
        self.access_lists.clear();
    }

    /// The region a parcel described now lies in. Until the region has named
    /// itself the id held is still that of the region left, so the parcel is
    /// given none (see `parcel_said_with_region`).
    fn parcel_region(&self) -> &str {
        if self.handshake_reply_sent { &self.region_id } else { "" }
    }
}

/// A parcel described before its region had named itself went out without
/// the region's id. Called when the region does name itself, this says the
/// parcel again with the id: a parcel's number is only its own within its
/// region, and the interface tells two parcels numbered alike apart by it.
fn parcel_said_with_region(state: &mut SessionState) -> Option<Action> {
    let mut payload = state.parcel_payload.take()?;
    payload.as_object_mut()?.insert("regionId".into(), json!(state.parcel_region()));
    emit_parcel_deduped(state, payload)
}

/// The question about the own id and the traffic of the parcel stood on, as
/// the blocks of a ParcelDwellRequest; the simulator fills in the id and
/// answers with a ParcelDwellReply. The parcel is the one the session knows
/// it stands on, by its number - never one worked out from a position, which
/// can lie a parcel behind. None where there is none to ask about: 0 is land
/// that is no parcel.
pub fn parcel_dwell_request(state: &SessionState) -> Option<Value> {
    let local_id = state.parcel_snapshot.as_ref().map(|p| p.local_id).filter(|id| *id > 0)?;
    Some(json!({
        "AgentData": [{ "AgentID": state.agent_id, "SessionID": state.session_uuid }],
        "Data": [{ "LocalID": local_id, "ParcelID": "00000000-0000-0000-0000-000000000000" }],
    }))
}

/// Emit a `parcel` payload unless it's byte-identical to the last one - the
/// request races used to repaint the Land tab with the same data several
/// times in a row, which read as "blinking". Every accepted parcel also
/// refreshes the engine's authoritative snapshot for the money commands.
fn emit_parcel_deduped(state: &mut SessionState, mut payload: Value) -> Option<Action> {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    // The parcel's own id and traffic ride with every description of the
    // parcel they were asked for, and with no other.
    let local_id = payload.get("localId").and_then(|v| v.as_i64()).unwrap_or(0);
    match (&state.parcel_dwell, payload.as_object_mut()) {
        (Some(known), Some(fields)) if known.local_id == local_id => {
            fields.insert("parcelId".into(), json!(known.parcel_id));
            fields.insert("dwell".into(), json!(known.dwell));
        }
        _ => state.parcel_dwell = None,
    }
    let g = |k: &str| payload.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let gi = |k: &str| payload.get(k).and_then(|v| v.as_i64()).unwrap_or(0);
    const PF_FOR_SALE: u32 = 1 << 2;
    let flags = payload.get("parcelFlags").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    state.parcel_snapshot = Some(ParcelSnapshot {
        flags,
        local_id,
        region_id: g("regionId"),
        sale_price: gi("salePrice"),
        area: gi("area"),
        auth_buyer_id: g("authBuyerId"),
        for_sale: flags & PF_FOR_SALE != 0,
        group_id: g("groupId"),
        is_group_owned: payload.get("isGroupOwned").and_then(|v| v.as_bool()).unwrap_or(false),
        owner_id: g("ownerId"),
        pass_price: gi("passPrice"),
        pass_hours: payload.get("passHours").and_then(|v| v.as_f64()).unwrap_or(0.0),
        sell_passes: flags & pflag::PASS_LIST != 0,
    });
    let mut h = DefaultHasher::new();
    payload.to_string().hash(&mut h);
    let hash = h.finish();
    state.parcel_payload = Some(payload.clone());
    if hash == state.last_parcel_hash {
        crate::dlog!("parcel: identical payload suppressed");
        return None;
    }
    state.last_parcel_hash = hash;
    Some(Action::emit("parcel", payload))
}

/// One in-flight directory search: every reply packet appends its rows here.
#[derive(Debug, Default, Clone)]
pub struct DirSearch {
    pub rows: Vec<Value>,
    /// Status bits from the reply's StatusData block (banned word, none found...).
    pub status: u64,
    /// When the last packet for this query arrived (state.now_ms), for idle detection.
    pub last_ms: u64,
}

/// A confused or hostile sim must not grow the search accumulator without bound.
const MAX_DIR_ROWS: usize = 1000;

/// Append one reply packet's rows into the per-query accumulator.
fn dir_accumulate(state: &mut SessionState, decoded: &Value, rows: Vec<Value>) -> String {
    let query_id = inst_str(block0(decoded, "QueryData").unwrap_or(&Value::Null), "QueryID");
    let status = block_instances(decoded, "StatusData")
        .first()
        .and_then(|s| s.get("Status"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let now = state.now_ms;
    // Drop stale finished searches so abandoned queries can't pile up.
    state.dir_searches.retain(|_, s| now.saturating_sub(s.last_ms) < 30_000);
    let entry = state.dir_searches.entry(query_id.clone()).or_default();
    let room = MAX_DIR_ROWS.saturating_sub(entry.rows.len());
    entry.rows.extend(rows.into_iter().take(room));
    entry.status |= status;
    entry.last_ms = now;
    query_id
}

/// A file the sim is sending us a packet at a time.
#[derive(Debug, Clone, Default)]
pub struct XferIn {
    pub data: Vec<u8>,
    /// The packet number we expect next; the sim numbers them from zero.
    pub next: u32,
    /// What to do with the bytes once they're all here.
    pub kind: String,
}

/// The mute list is a few hundred lines at most. A cap keeps a confused or hostile sim
/// from feeding us a file until we run out of memory.
const MAX_XFER_BYTES: usize = 1 << 20;

/// Mute-entry types. Only agents belong in a "blocked people" list.
const MUTE_TYPE_BY_NAME: i64 = 0;
const MUTE_TYPE_AGENT: i64 = 1;

/// What this session last wrote to the block list about one id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MuteWrite {
    /// A block, with the flags and the name it was sent under.
    Blocked { flags: u32, name: String },
    Unblocked,
}

/// AgentUpdate has to carry it or the sim quietly lands us.
pub const AGENT_CONTROL_FLY: u64 = 0x1 << 13;

/// "The transient animation you started on me has finished." The sim starts
/// landing/standup clips and then waits for the owning viewer to say so; this
/// bit on an AgentUpdate is that reply.
pub const AGENT_CONTROL_FINISH_ANIM: u64 = 0x1 << 15;

/// The built-in default standing animation.
pub const ANIM_AGENT_STAND: &str = "2408fe9e-df1d-1d7d-f4ff-1384fa7b350f";

/// Sim-driven transient locomotion clips: after starting one of these on our
/// avatar the sim waits for a FINISH_ANIM before moving on to stand.
const TRANSIENT_ANIMS: &[&str] = &[
    "7a17b059-12b2-41b1-570a-186368b6aa6f", // land
    "f4f00d6e-b9fe-9292-f4cb-0ae06ea58d57", // soft (medium) land
    "7a4e87fe-de39-6fcb-6223-024b00893244", // prejump
    "3da1d753-028a-5446-24f3-9c9b856d9422", // standup
    "666307d9-a860-572d-6fd4-c3ab8865c094", // falldown
];

/// Build an AgentAnimation request starting or stopping one animation.
pub fn build_agent_animation(agent: &str, sess: &str, anim_id: &str, start: bool) -> Value {
    json!({
        "AgentData": [{ "AgentID": agent, "SessionID": sess }],
        "AnimationList": [{ "AnimID": anim_id, "StartAnim": start }],
        "PhysicalAvatarEventList": [],
    })
}

/// How much of the region around us we ask the sim to describe, in metres.
pub const INTEREST_FAR: f64 = 128.0;
/// The same with the data saver on. Object updates - above all the per-frame
/// ImprovedTerseObjectUpdate stream of every moving avatar and attachment in
/// range - are what a busy region costs in traffic, and the sim only streams
/// what lies within this radius; three eighths of the distance is about a
/// seventh of the area. Wide enough to touch, sit on and pay what is around us.
pub const INTEREST_FAR_SAVER: f64 = 48.0;

/// The Settings toggle, mirrored here for the tasks that build AgentUpdate
/// and AgentThrottle. One live session, so a process-wide flag is enough.
static DATA_SAVER: AtomicBool = AtomicBool::new(false);

pub fn set_data_saver(on: bool) {
    DATA_SAVER.store(on, Ordering::Relaxed);
}

pub fn data_saver() -> bool {
    DATA_SAVER.load(Ordering::Relaxed)
}

/// The Radar tab's proximity alerts and range, mirrored here for the range
/// reports (`radar_range_reports`): a nearby-chat line under the resident's
/// name rather than a toast. Defaults match the settings schema (alerts on,
/// 96 m).
static RADAR_ALERTS: AtomicBool = AtomicBool::new(true);
static RADAR_RANGE_M: AtomicU32 = AtomicU32::new(96);

pub fn set_radar_alerts(enabled: bool, range_m: u32) {
    RADAR_ALERTS.store(enabled, Ordering::Relaxed);
    RADAR_RANGE_M.store(range_m.clamp(1, 1024), Ordering::Relaxed);
}

pub fn radar_alerts() -> bool {
    RADAR_ALERTS.load(Ordering::Relaxed)
}

pub fn radar_range_m() -> f64 {
    RADAR_RANGE_M.load(Ordering::Relaxed) as f64
}

/// Two things the interface decides about messages, mirrored here. Whether
/// what was sent while the account was offline is asked for at login (see
/// `OfflineFetch`) has a switch of its own, on by default. Whether a private
/// conversation opens with the earlier messages the grid keeps (see
/// `chathistory`) follows the switch for keeping chat logs of people: a
/// resident who keeps no transcripts is shown none from elsewhere either.
/// That one is off until the interface says otherwise, as the logs are.
static OFFLINE_MESSAGES: AtomicBool = AtomicBool::new(true);
static GRID_HISTORY: AtomicBool = AtomicBool::new(false);

pub fn set_message_options(offline_messages: bool, grid_history: bool) {
    OFFLINE_MESSAGES.store(offline_messages, Ordering::Relaxed);
    GRID_HISTORY.store(grid_history, Ordering::Relaxed);
}

pub fn offline_messages() -> bool {
    OFFLINE_MESSAGES.load(Ordering::Relaxed)
}

pub fn grid_history() -> bool {
    GRID_HISTORY.load(Ordering::Relaxed)
}

/// The grid's maturity ratings, in order: General (G), Moderate (M), Adult (A).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Maturity {
    General = 0,
    Moderate = 1,
    Adult = 2,
}

impl Maturity {
    /// Reads the Settings value ("general", "moderate", "adult") as well as
    /// the one-letter codes feeds and directory rows carry.
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "general" | "g" | "pg" => Some(Self::General),
            "moderate" | "m" | "mature" => Some(Self::Moderate),
            "adult" | "a" => Some(Self::Adult),
            _ => None,
        }
    }

    fn from_u8(value: u8) -> Self {
        match value {
            0 => Self::General,
            2 => Self::Adult,
            _ => Self::Moderate,
        }
    }
}

/// The highest maturity band directory searches and the Destination Guide
/// show, as chosen in Settings: Moderate by default, so Adult-rated entries
/// stay out until the user asks for them there. The dataserver intersects any
/// query with what the account may see, so this is a cap, never a grant.
static MAX_MATURITY: AtomicU8 = AtomicU8::new(Maturity::Moderate as u8);

pub fn set_max_maturity(level: Maturity) {
    MAX_MATURITY.store(level as u8, Ordering::Relaxed);
}

pub fn max_maturity() -> Maturity {
    Maturity::from_u8(MAX_MATURITY.load(Ordering::Relaxed))
}

/// The line a search or guide page shows while bands above the setting are
/// left out, so an empty page is not a mystery; `what` names the entries
/// ("groups", "places", "destinations" - each spelled out in full, so a
/// translation can decline the noun). Nothing at the top band.
pub fn maturity_hidden_line(level: Maturity, what: &str) -> Option<UiText> {
    Some(match (level, what) {
        (Maturity::Adult, _) => return None,
        (Maturity::Moderate, "groups") => UiText::new("search.hiddenAdultGroups", json!({})),
        (Maturity::Moderate, "places") => UiText::new("search.hiddenAdultPlaces", json!({})),
        (Maturity::Moderate, "destinations") => UiText::new("search.hiddenAdultDestinations", json!({})),
        (Maturity::Moderate, _) => UiText::new("search.hiddenAdult", json!({ "what": what })),
        (Maturity::General, "groups") => UiText::new("search.hiddenModerateAdultGroups", json!({})),
        (Maturity::General, "places") => UiText::new("search.hiddenModerateAdultPlaces", json!({})),
        (Maturity::General, "destinations") => UiText::new("search.hiddenModerateAdultDestinations", json!({})),
        (Maturity::General, _) => UiText::new("search.hiddenModerateAdult", json!({ "what": what })),
    })
}

/// The interest radius to ask the sim for right now.
pub fn interest_far() -> f64 {
    if data_saver() {
        INTEREST_FAR_SAVER
    } else {
        INTEREST_FAR
    }
}

/// Build an AgentUpdate body for the position we're standing at; `far` is
/// the interest radius (see `interest_far`).
pub fn build_agent_update(agent: &str, sess: &str, pos: [f64; 3], flags: u64, far: f64) -> Value {
    json!({
        "AgentData": [{
            "AgentID": agent, "SessionID": sess,
            // Identity orientation: we have no body to aim and the sim doesn't mind.
            "BodyRotation": [0.0, 0.0, 0.0, 1.0],
            "HeadRotation": [0.0, 0.0, 0.0, 1.0],
            "State": 0,
            "CameraCenter": [pos[0], pos[1], pos[2]],
            "CameraAtAxis": [1.0, 0.0, 0.0],
            "CameraLeftAxis": [0.0, 1.0, 0.0],
            "CameraUpAxis": [0.0, 0.0, 1.0],
            "Far": far,
            "ControlFlags": flags,
            "Flags": 0,
        }],
    })
}

/// The per-channel bandwidth we ask the sim to hold to, in bits per second,
/// in the wire order resend, land, wind, cloud, task, texture, asset. A
/// viewer is expected to send AgentThrottle on every region it enters; one
/// that never does is left to the sim's defaults. We ask for what we use:
/// the object channel (task) at the sim's own ceiling (446 kbps) so nothing
/// is slower than before, resend and asset at the usual 1000 kbps split, and
/// the channels this viewer drops unread (terrain, wind and cloud LayerData,
/// UDP textures - see circuit::IGNORED_HIGH_FREQ) at the floor the sim keeps
/// anyway. With the data saver on, the object channel is capped at 100 kbps:
/// a busy region then streams its updates in a trickle instead of a torrent.
pub fn throttle_bps(saver: bool) -> [f32; 7] {
    let task = if saver { 100_000.0 } else { 446_000.0 };
    let asset = if saver { 100_000.0 } else { 140_000.0 };
    [100_000.0, 10_000.0, 4_000.0, 4_000.0, task, 4_000.0, asset]
}

/// Build the AgentThrottle message for `throttle_bps`. The Throttles field is
/// the seven rates as little-endian F32s.
pub fn build_agent_throttle(agent: &str, sess: &str, circuit_code: u32, saver: bool) -> Value {
    let mut bytes = Vec::with_capacity(28);
    for rate in throttle_bps(saver) {
        bytes.extend_from_slice(&rate.to_le_bytes());
    }
    json!({
        "AgentData": [{ "AgentID": agent, "SessionID": sess, "CircuitCode": circuit_code }],
        "Throttle": [{ "GenCounter": 0, "Throttles": B64.encode(&bytes) }],
    })
}

/// An IRC-style emote: a line opening with "/me " or "/me'", shown as the
/// speaker's name run straight into the rest, no colon, in italics. The text
/// is passed through untouched (logs keep the prefix); the flag tells the UI.
pub fn is_emote(text: &str) -> bool {
    text.starts_with("/me ") || text.starts_with("/me'")
}

/// One participant of a chat session, as its moderators see them.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct RosterEntry {
    pub moderator: bool,
    /// A moderator has taken away this participant's text chat.
    pub text_muted: bool,
    /// A moderator has taken away this participant's voice.
    pub voice_muted: bool,
}

/// A chat session's live participant set, built up from delta updates.
#[derive(Debug, Default, Clone)]
pub struct ImRoster {
    /// participant id -> what is known of them. Kept ordered for stable output.
    pub participants: BTreeMap<String, RosterEntry>,
    /// The local agent's own moderator flag, held onto across deltas that leave it out.
    pub self_moderator: bool,
}

/// Fetching what was sent while the account was offline. The grid keeps such
/// messages until a client asks for them, and hands each one over once. They
/// are asked for once a login: when the avatar has been placed in a region,
/// and the block list is in - so that nothing from a blocked sender is shown
/// - or has had its time to arrive.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct OfflineFetch {
    /// The avatar has been placed in a region this login.
    pub placed: bool,
    /// The block list has arrived, came back empty, or failed.
    pub blocks_known: bool,
    /// The wait for the block list has been given its deadline.
    pub deadline_set: bool,
    /// The request went out.
    pub asked: bool,
}

/// How long the block list may take before the stored messages are asked for
/// without it.
const OFFLINE_BLOCK_LIST_WAIT_MS: u64 = 20_000;

impl SessionState {
    /// The request for the messages kept while the account was offline, when
    /// it is due: once a login, with the switch on (`enabled`), the avatar
    /// placed and the block list known. `overdue` says the block list's
    /// deadline has passed, which stands in for knowing it.
    pub(crate) fn offline_messages_request(&mut self, enabled: bool, overdue: bool) -> Option<Action> {
        if !enabled || self.offline.asked || !self.offline.placed || self.agent_id.is_empty() {
            return None;
        }
        if !self.offline.blocks_known && !overdue {
            return None;
        }
        self.offline.asked = true;
        Some(Action::send(
            "RetrieveInstantMessages",
            json!({ "AgentData": [{ "AgentID": self.agent_id, "SessionID": self.session_uuid }] }),
            true,
        ))
    }

    /// The avatar is in a region: the request itself when the block list is
    /// already in, the deadline for that list otherwise.
    fn offline_messages_on_arrival(&mut self, enabled: bool) -> Option<Action> {
        self.offline.placed = true;
        if let Some(request) = self.offline_messages_request(enabled, false) {
            return Some(request);
        }
        if enabled && !self.offline.asked && !self.offline.deadline_set {
            self.offline.deadline_set = true;
            return Some(Action::OfflineMessagesDeadline { delay_ms: OFFLINE_BLOCK_LIST_WAIT_MS });
        }
        None
    }

    /// The block list is in, or is known not to be coming.
    fn offline_messages_on_block_list(&mut self, enabled: bool) -> Option<Action> {
        self.offline.blocks_known = true;
        self.offline_messages_request(enabled, false)
    }

    /// Whether this stored message was already handed over in this login. A
    /// stored message carries the second it was sent, which with its sender,
    /// kind, id and words tells it from every other; a second copy of all of
    /// that is the same message delivered again, not somebody repeating
    /// themselves.
    fn offline_replay(&mut self, from_id: &str, dialog: i64, sent_at: i64, im_id: &str, text: &str) -> bool {
        use std::hash::{Hash, Hasher};
        // Far above what the grid keeps for one account.
        const CAP: usize = 4096;
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        (from_id.to_ascii_lowercase(), dialog, sent_at, im_id.to_ascii_lowercase(), text).hash(&mut hasher);
        if self.offline_seen.len() >= CAP {
            self.offline_seen.clear();
        }
        !self.offline_seen.insert(hasher.finish())
    }

    /// Insert a name only when we don't already have one (chat/radar hints).
    fn cache_name(&mut self, id: &str, name: &str) {
        if id.is_empty() || name.trim().is_empty() {
            return;
        }
        self.names.entry(id.to_string()).or_insert_with(|| name.to_string());
    }
    /// An authoritative name reply, so overwrite. Returns true if the label changed.
    pub(crate) fn set_name(&mut self, id: &str, name: &str) -> bool {
        if id.is_empty() || name.trim().is_empty() {
            return false;
        }
        match self.names.get(id) {
            Some(existing) if existing == name => false,
            _ => {
                self.names.insert(id.to_string(), name.to_string());
                true
            }
        }
    }
    pub(crate) fn cached_name(&self, id: &str) -> Option<&str> {
        self.names.get(id).map(|s| s.as_str())
    }

    pub(crate) fn knows_name(&self, id: &str) -> bool {
        self.cached_name(id).is_some_and(|n| !n.trim().is_empty())
    }

    const IM_DEDUP_WINDOW_MS: u64 = 5000;

    /// Whether this IM key was recorded within the dedup window.
    fn im_recent(&self, key: &str) -> bool {
        self.im_dedup
            .get(key)
            .is_some_and(|&last| self.now_ms.saturating_sub(last) < Self::IM_DEDUP_WINDOW_MS)
    }

    /// `im_recent`, but consuming the sighting: one recorded delivery pardons
    /// exactly one echo, so a later genuine repeat isn't swallowed with it.
    fn take_im(&mut self, key: &str) -> bool {
        let recent = self.im_recent(key);
        self.im_dedup.remove(key);
        recent
    }

    /// Record an IM key, pruning stale or oversized entries.
    fn note_im(&mut self, key: &str) {
        const CAP: usize = 600;
        let now = self.now_ms;
        self.im_dedup.retain(|_, &mut t| now.saturating_sub(t) < Self::IM_DEDUP_WINDOW_MS);
        if self.im_dedup.len() >= CAP {
            self.im_dedup.clear();
        }
        self.im_dedup.insert(key.to_string(), now);
    }

    /// Check-and-record in one step, for keys with a real identity of their own
    /// (a group notice id, say) where any repeat within the window is a replay.
    fn is_duplicate_im(&mut self, key: &str) -> bool {
        let dup = self.im_recent(key);
        self.note_im(key);
        dup
    }
}

/// Friendly wording for the named sit-refusal alerts the sim can send
/// (notification ids, also seen with a legacy "NOTIFY: " prefix).
fn sit_failure_line(alert_id: &str) -> Option<UiText> {
    Some(match alert_id {
        "CantSitNoRoom" => UiText::new("interact.sitNoRoom", json!({})),
        "CantSitNoSuitableSurface" => UiText::new("interact.sitNoSurface", json!({})),
        "SitFailCantMove" => UiText::new("interact.sitCannotMove", json!({})),
        "SitFailNotAllowedOnLand" => UiText::new("interact.sitNotAllowedOnLand", json!({})),
        "SitFailNotSameRegion" => UiText::new("interact.sitNotSameRegion", json!({})),
        _ => return None,
    })
}

/// What the grid's refusal of something done in a chat session reads as. The
/// grid names what was asked ("message": a line sent to the session, "mute":
/// a moderator's switch on one of its members) and why not; a pair with no
/// wording of its own is shown by its two ids.
fn session_event_line(event: &str, error: &str) -> UiText {
    let error_is = |ids: &[&str]| ids.iter().any(|id| error.trim().eq_ignore_ascii_case(id));
    match event.trim().to_ascii_lowercase().as_str() {
        "message" | "message_session_event" => {
            if error_is(&["muted", "muted_error"]) {
                UiText::new("im.noticeMuted", json!({}))
            } else {
                UiText::new("im.noticeNotDelivered", json!({}))
            }
        }
        "mute" => {
            if error_is(&["no_ability", "no_ability_error", "not_a_mod_error", "insufficient_perms_error"]) {
                UiText::new("im.noticeModerationRefused", json!({}))
            } else {
                UiText::new("im.noticeModerationFailed", json!({}))
            }
        }
        _ => UiText::new("im.noticeProblem", json!({ "event": shown_id(event), "error": shown_id(error) })),
    }
}

/// An id the grid sent, fit to stand in a line: its ASCII letters, digits,
/// "_", "-" and spaces, 32 of them at most, and "?" when that leaves nothing.
fn shown_id(id: &str) -> String {
    let kept: String = id
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ' '))
        .take(32)
        .collect();
    match kept.trim() {
        "" => "?".to_string(),
        kept => kept.to_string(),
    }
}

/// Join a legacy "First Last" name; a "Resident" last name collapses to just the first.
fn resident_name(first: &str, last: &str) -> String {
    let first = first.trim();
    let last = last.trim();
    if last.is_empty() || last.eq_ignore_ascii_case("Resident") {
        first.to_string()
    } else {
        format!("{first} {last}")
    }
}

fn as_i64(v: Option<&Value>) -> i64 {
    match v {
        Some(Value::Number(n)) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)).unwrap_or(0),
        Some(Value::String(s)) => s.parse().unwrap_or(0),
        _ => 0,
    }
}

fn as_f64(v: Option<&Value>) -> f64 {
    match v {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
        Some(Value::String(s)) => s.parse().unwrap_or(0.0),
        _ => 0.0,
    }
}

/// A decoded Vec3 field comes through as `[f32;3]`.
fn vec3(v: Option<&Value>) -> (f64, f64, f64) {
    if let Some(Value::Array(a)) = v {
        let g = |i: usize| a.get(i).and_then(|x| x.as_f64()).unwrap_or(0.0);
        (g(0), g(1), g(2))
    } else {
        (0.0, 0.0, 0.0)
    }
}

/// An EventQueue IPADDR arrives as a 4-byte LLSD binary array (`[a,b,c,d]`), though
/// some paths send it as a dotted string. Either way, normalize to `"a.b.c.d"`.
fn llsd_ip(v: Option<&Value>) -> String {
    match v {
        Some(Value::Array(a)) if a.len() == 4 => {
            let mut s = String::with_capacity(15);
            for (i, n) in a.iter().enumerate() {
                if i > 0 {
                    s.push('.');
                }
                let _ = write!(s, "{}", n.as_u64().unwrap_or(0));
            }
            s
        }
        Some(Value::String(s)) => s.clone(),
        _ => String::new(),
    }
}

/// Decode an EventQueue RegionHandle (8-byte big-endian LLSD binary: global X
/// then global Y) into region grid coordinates (global / 256), so the UI map can
/// recenter on the destination region once a teleport lands.
fn llsd_region_grid(v: Option<&Value>) -> Option<(i64, i64)> {
    if let Some(Value::Array(a)) = v && a.len() >= 8 {
        let u32be = |o: usize| -> i64 {
            (0..4).fold(0i64, |acc, i| (acc << 8) | (a[o + i].as_i64().unwrap_or(0) & 0xff))
        };
        return Some((u32be(0) / 256, u32be(4) / 256));
    }
    None
}

/// Remember a neighbour sim EnableSimulator announced, if it really is one:
/// directly adjacent on the grid and not the region we stand in. The seed
/// capability follows separately (EstablishAgentCommunication).
fn note_neighbour_sim(state: &mut SessionState, ip: &str, port: i64, gx: i64, gy: i64) {
    if ip.is_empty() || port <= 0 {
        return;
    }
    if state.region_grid_x != 0 {
        let (dx, dy) = (gx - state.region_grid_x, gy - state.region_grid_y);
        if (dx == 0 && dy == 0) || dx.abs() > 1 || dy.abs() > 1 {
            return;
        }
    }
    state.neighbour_sims.insert(format!("{ip}:{port}"), (gx, gy));
}

/// Grid coordinates from a template-decoded U64 RegionHandle (a decimal
/// string): high 32 bits = global X meters, low 32 = global Y, /256 = grid.
/// Zero on either axis means a malformed handle - no real region sits at
/// grid 0, and 0 is this codebase's "not yet known" sentinel.
fn wire_region_grid(handle: &str) -> Option<(i64, i64)> {
    let h: u64 = handle.trim().parse().ok()?;
    let (gx, gy) = (((h >> 32) / 256) as i64, ((h & 0xFFFF_FFFF) / 256) as i64);
    if gx == 0 || gy == 0 {
        return None;
    }
    Some((gx, gy))
}

/// An EventQueue U64 (e.g. GroupPowers) arrives as an 8-byte big-endian LLSD
/// binary array, though some sims send a plain number. Return a decimal string to
/// match what the UDP handler emits for the same field.
fn llsd_u64_str(v: Option<&Value>) -> String {
    match v {
        Some(Value::Array(a)) => {
            let n = a.iter().take(8).fold(0u64, |acc, b| (acc << 8) | (b.as_u64().unwrap_or(0) & 0xff));
            n.to_string()
        }
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::String(s)) => s.clone(),
        _ => String::new(),
    }
}

fn is_zero_uuid(s: &str) -> bool {
    s.is_empty() || s.chars().all(|c| c == '0' || c == '-')
}

/// Global SL coordinates -> (grid_x, grid_y, local_x, local_y, local_z). A region
/// is 256m, so the grid index is the region corner / 256 and the local coord is
/// the offset within it. This lets the UI show a pick/classified location and
/// teleport there without redoing the math in JS.
fn global_to_grid(gx: f64, gy: f64, gz: f64) -> (i64, i64, i64, i64, i64) {
    let grid_x = (gx / 256.0).floor();
    let grid_y = (gy / 256.0).floor();
    let local_x = (gx - grid_x * 256.0).round() as i64;
    let local_y = (gy - grid_y * 256.0).round() as i64;
    (grid_x as i64, grid_y as i64, local_x, local_y, gz.round() as i64)
}

/// The wording of one ScriptQuestion permission bit; None for a bit without a name.
fn script_permission_line(bit: u32) -> Option<UiText> {
    Some(match bit {
        2 => UiText::new("events.permDebit", json!({})),
        4 => UiText::new("events.permTakeControls", json!({})),
        8 => UiText::new("events.permRemapControls", json!({})),
        16 => UiText::new("events.permAnimate", json!({})),
        32 => UiText::new("events.permAttach", json!({})),
        64 => UiText::new("events.permReleaseOwnership", json!({})),
        128 => UiText::new("events.permLink", json!({})),
        256 => UiText::new("events.permJoints", json!({})),
        512 => UiText::new("events.permChangePermissions", json!({})),
        1024 => UiText::new("events.permTrackCamera", json!({})),
        2048 => UiText::new("events.permControlCamera", json!({})),
        4096 => UiText::new("events.permTeleport", json!({})),
        8192 => UiText::new("events.permExperience", json!({})),
        16384 => UiText::new("events.permEstateAccess", json!({})),
        32768 => UiText::new("events.permOverrideAnimations", json!({})),
        65536 => UiText::new("events.permReturnObjects", json!({})),
        131072 => UiText::new("events.permForceSit", json!({})),
        262144 => UiText::new("events.permEnvironment", json!({})),
        524288 => UiText::new("events.permLandAccess", json!({})),
        _ => return None,
    })
}

/// The permission bits worth a caution: money and privileged land access.
const SCRIPT_PERMISSION_CAUTION: u32 = 2 | 524288;

/// Every permission a script can be given here: the bits
/// `script_permission_line` has words for (1 << 1 to 1 << 19).
const SCRIPT_PERMISSIONS_KNOWN: u32 = 0x000F_FFFE;

/// What may be granted of a permission mask: a script gets what its card
/// listed and nothing besides, whatever else the request - or the answer the
/// page sends back - carries.
pub(crate) fn grantable_script_permissions(mask: i64) -> i64 {
    mask & i64::from(SCRIPT_PERMISSIONS_KNOWN)
}

/// Decode a ScriptQuestion permission mask into human-readable lines (lowest
/// bit first) plus a caution flag.
fn describe_script_permissions(mask: u32) -> (Vec<UiText>, bool) {
    let mut lines = Vec::new();
    let mut caution = false;
    for shift in 0..32 {
        let bit = 1u32 << shift;
        if mask & bit == 0 {
            continue;
        }
        if let Some(line) = script_permission_line(bit) {
            lines.push(line);
            if SCRIPT_PERMISSION_CAUTION & bit != 0 {
                caution = true;
            }
        }
    }
    (lines, caution)
}

/// The "I want to" interest a bit of WantToMask stands for.
fn want_to_line(bit: usize) -> Option<UiText> {
    Some(match bit {
        0 => UiText::new("profile.wantBuild", json!({})),
        1 => UiText::new("profile.wantExplore", json!({})),
        2 => UiText::new("profile.wantMeet", json!({})),
        3 => UiText::new("profile.wantGroup", json!({})),
        4 => UiText::new("profile.wantBuy", json!({})),
        5 => UiText::new("profile.wantSell", json!({})),
        6 => UiText::new("profile.wantBeHired", json!({})),
        7 => UiText::new("profile.wantHire", json!({})),
        _ => return None,
    })
}

/// The skill a bit of SkillsMask stands for.
fn skill_line(bit: usize) -> Option<UiText> {
    Some(match bit {
        0 => UiText::new("profile.skillTextures", json!({})),
        1 => UiText::new("profile.skillArchitecture", json!({})),
        2 => UiText::new("profile.skillEventPlanning", json!({})),
        3 => UiText::new("profile.skillModeling", json!({})),
        4 => UiText::new("profile.skillScripting", json!({})),
        5 => UiText::new("profile.skillCustomCharacters", json!({})),
        _ => return None,
    })
}

// Parcel flag bits - just the subset the UI surfaces.
mod pflag {
    pub const FLY: u32 = 1 << 0;
    pub const OTHER_SCRIPTS: u32 = 1 << 1;
    pub const FOR_SALE: u32 = 1 << 2;
    pub const TERRAFORM: u32 = 1 << 4;
    pub const DAMAGE: u32 = 1 << 5;
    pub const CREATE_OBJECTS: u32 = 1 << 6;
    pub const ACCESS_GROUP: u32 = 1 << 8;
    pub const ACCESS_LIST: u32 = 1 << 9;
    pub const BAN_LIST: u32 = 1 << 10;
    pub const PASS_LIST: u32 = 1 << 11;
    pub const SHOW_DIR: u32 = 1 << 12;
    pub const ALLOW_DEED_TO_GROUP: u32 = 1 << 13;
    pub const SOUND_LOCAL: u32 = 1 << 15;
    pub const SELL_PARCEL_OBJECTS: u32 = 1 << 16;
    /// "Moderate Content" on the Options tab - the parcel's listing rating.
    pub const MATURE_PUBLISH: u32 = 1 << 18;
    pub const RESTRICT_PUSH: u32 = 1 << 21;
    pub const DENY_ANONYMOUS: u32 = 1 << 22;
    pub const GROUP_SCRIPTS: u32 = 1 << 25;
    pub const CREATE_GROUP_OBJ: u32 = 1 << 26;
    pub const ALL_OBJECT_ENTRY: u32 = 1 << 27;
    pub const GROUP_OBJECT_ENTRY: u32 = 1 << 28;
    pub const VOICE: u32 = 1 << 29;
    /// Voice runs on the estate-wide channel rather than this parcel's own.
    pub const USE_ESTATE_VOICE_CHAN: u32 = 1 << 30;
    pub const DENY_AGEUNVERIFIED: u32 = 1 << 31;
}

fn set_flag(flags: u32, bit: u32, on: bool) -> u32 {
    if on { flags | bit } else { flags & !bit }
}

/// Every ParcelData field the sim is known to send, from the message template
/// plus the three the LLSD form adds (SeeAVs / GroupAVSounds / AnyAVSounds).
///
/// This exists as an early warning. The capability save replaces a parcel
/// wholesale, so a setting Linden Lab adds after this build ships is one this
/// build cannot echo back - and every capability save would quietly reset it.
/// Seeing an unknown name here is the signal to add support before that
/// matters.
const KNOWN_PARCEL_DATA_KEYS: &[&str] = &[
    "RequestResult", "SequenceID", "SnapSelection", "SelfCount", "OtherCount",
    "PublicCount", "LocalID", "OwnerID", "IsGroupOwned", "AuctionID", "ClaimDate",
    "ClaimPrice", "RentPrice", "AABBMin", "AABBMax", "Bitmap", "Area", "Status",
    "SimWideMaxPrims", "SimWideTotalPrims", "MaxPrims", "TotalPrims", "OwnerPrims",
    "GroupPrims", "OtherPrims", "SelectedPrims", "ParcelPrimBonus", "OtherCleanTime",
    "ParcelFlags", "SalePrice", "Name", "Desc", "MusicURL", "MediaURL", "MediaID",
    "MediaAutoScale", "GroupID", "PassPrice", "PassHours", "Category", "AuthBuyerID",
    "SnapshotID", "UserLocation", "UserLookAt", "LandingType", "RegionPushOverride",
    "RegionDenyAnonymous", "RegionDenyIdentified", "RegionDenyTransacted",
    "SeeAVs", "GroupAVSounds", "AnyAVSounds",
];

/// Log any ParcelData field this build does not know, once each per run.
fn note_unknown_parcel_fields(pd: &Value) {
    use std::collections::HashSet;
    use std::sync::{Mutex, OnceLock};
    static SEEN: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    let Some(map) = pd.as_object() else { return };
    let seen = SEEN.get_or_init(|| Mutex::new(HashSet::new()));
    let mut guard = match seen.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    for key in map.keys() {
        if KNOWN_PARCEL_DATA_KEYS.contains(&key.as_str()) {
            continue;
        }
        if guard.insert(key.clone()) {
            crate::dlog!(
                "ParcelProperties: unknown ParcelData field '{}' - this build cannot \
                 round-trip it, so a capability save would reset it",
                key
            );
        }
    }
}

/// A parcel BOOL that older sims leave out entirely. Absent means "allowed" -
/// the legacy default for the avatar visibility/sound trio when a sim
/// doesn't send all three.
fn parcel_bool_or_allowed(v: Option<&Value>) -> bool {
    match v {
        Some(x) => truthy(Some(x)),
        None => true,
    }
}

fn merge_group_data(state: &mut SessionState, incoming: Vec<Value>) -> Vec<Value> {
    for g in incoming {
        let id = g.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
        if is_zero_uuid(&id) {
            continue;
        }
        let key = id.to_lowercase();
        let powers = g
            .get("powers")
            .and_then(|v| v.as_str())
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        state.group_powers.insert(key.clone(), powers);
        state.groups.insert(key.clone());
        state.group_data.insert(key, g);
    }
    group_list(state)
}

/// The name of a group we belong to, if we know it.
fn group_name_of(state: &SessionState, group_id: &str) -> String {
    if is_zero_uuid(group_id) {
        return String::new();
    }
    state
        .group_data
        .get(&group_id.to_lowercase())
        .and_then(|g| g.get("name"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

/// Our membership as the UI wants it: every group we know of, sorted by name.
fn group_list(state: &SessionState) -> Vec<Value> {
    let mut out: Vec<Value> = state.group_data.values().cloned().collect();
    out.sort_by_key(|g| {
        g.get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_lowercase()
    });
    out
}

/// Forget a group we've left or been ejected from, and hand back what's left.
/// Because membership accumulates (see merge_group_data), this is the only thing
/// that removes a group - without it a group you left would linger until relog.
fn drop_group(state: &mut SessionState, group_id: &str) -> Vec<Value> {
    let key = group_id.to_lowercase();
    state.group_data.remove(&key);
    state.group_powers.remove(&key);
    state.groups.remove(&key);
    group_list(state)
}

/// Fold the About-Land checkbox booleans (from the UI's update payload) onto the
/// parcel's CURRENT flags, so that a save preserves every bit the UI doesn't
/// manage (mature/publish, landmark, allow-terraform, etc.) instead of zeroing
/// them - the payload only carries the handful of booleans the form exposes. Each
/// field toggles its bit only when it's present. `safeEnvironment` is the inverse
/// of DAMAGE.
pub fn fold_parcel_flags(baseline: u32, p: &Value) -> u32 {
    let mut f = baseline;
    let b = |k: &str| p.get(k).and_then(|v| v.as_bool());
    if let Some(v) = b("allowFly") { f = set_flag(f, pflag::FLY, v); }
    if let Some(v) = b("allowScriptsEveryone") { f = set_flag(f, pflag::OTHER_SCRIPTS, v); }
    if let Some(v) = b("allowScriptsGroup") { f = set_flag(f, pflag::GROUP_SCRIPTS, v); }
    if let Some(v) = b("allowBuildEveryone") { f = set_flag(f, pflag::CREATE_OBJECTS, v); }
    if let Some(v) = b("allowBuildGroup") { f = set_flag(f, pflag::CREATE_GROUP_OBJ, v); }
    if let Some(v) = b("safeEnvironment") { f = set_flag(f, pflag::DAMAGE, !v); }
    if let Some(v) = b("soundLocal") { f = set_flag(f, pflag::SOUND_LOCAL, v); }
    if let Some(v) = b("allowVoice") { f = set_flag(f, pflag::VOICE, v); }
    if let Some(v) = b("voiceUseEstate") { f = set_flag(f, pflag::USE_ESTATE_VOICE_CHAN, v); }
    if let Some(v) = b("maturePublish") { f = set_flag(f, pflag::MATURE_PUBLISH, v); }
    if let Some(v) = b("showInSearch") { f = set_flag(f, pflag::SHOW_DIR, v); }
    if let Some(v) = b("pushRestricted") { f = set_flag(f, pflag::RESTRICT_PUSH, v); }
    if let Some(v) = b("sellPasses") { f = set_flag(f, pflag::PASS_LIST, v); }
    if let Some(v) = b("allowTerraform") { f = set_flag(f, pflag::TERRAFORM, v); }
    if let Some(v) = b("allowObjectEntryAll") { f = set_flag(f, pflag::ALL_OBJECT_ENTRY, v); }
    if let Some(v) = b("allowObjectEntryGroup") { f = set_flag(f, pflag::GROUP_OBJECT_ENTRY, v); }
    if let Some(v) = b("allowDeedToGroup") { f = set_flag(f, pflag::ALLOW_DEED_TO_GROUP, v); }
    if let Some(v) = b("denyAnonymous") { f = set_flag(f, pflag::DENY_ANONYMOUS, v); }
    if let Some(v) = b("denyAgeUnverified") { f = set_flag(f, pflag::DENY_AGEUNVERIFIED, v); }
    if let Some(v) = b("useAccessGroup") { f = set_flag(f, pflag::ACCESS_GROUP, v); }
    if let Some(v) = b("useAccessList") { f = set_flag(f, pflag::ACCESS_LIST, v); }
    // The ban list is forced active on every Access-tab save, so a save that
    // carries access settings does the same here.
    if b("useAccessList").is_some() || b("useAccessGroup").is_some() {
        f = set_flag(f, pflag::BAN_LIST, true);
    }
    f
}

/// Compare two UUIDs ignoring case and formatting (decoded ids are lowercase, but
/// login ids may differ).
fn same_uuid(a: &str, b: &str) -> bool {
    a.trim().trim_matches(|c| c == '{' || c == '}').eq_ignore_ascii_case(b.trim().trim_matches(|c| c == '{' || c == '}'))
}

/// Whether an id the grid sent names somebody other than `own`. An id that is
/// left out, not text or all zeroes names nobody, and with no id of our own
/// there is nothing to hold it against.
fn names_another(sent: Option<&Value>, own: &str) -> bool {
    let sent = sent.and_then(|v| v.as_str()).map(str::trim).unwrap_or("");
    !is_zero_uuid(sent) && !is_zero_uuid(own.trim()) && !same_uuid(sent, own)
}

/// The region descriptor we emit with region/position events. Grid coords and
/// access go in only once they're known (nonzero), so an early handshake doesn't
/// clobber the coords the login already gave us.
fn region_obj(state: &SessionState) -> Value {
    let mut m = serde_json::Map::new();
    m.insert("name".into(), json!(state.region_name));
    m.insert("id".into(), json!(state.region_id));
    m.insert("regionId".into(), json!(state.region_id));
    if state.region_grid_x != 0 || state.region_grid_y != 0 {
        m.insert("x".into(), json!(state.region_grid_x));
        m.insert("y".into(), json!(state.region_grid_y));
        m.insert("gridX".into(), json!(state.region_grid_x));
        m.insert("gridY".into(), json!(state.region_grid_y));
        m.insert("globalX".into(), json!(state.region_grid_x * 256));
        m.insert("globalY".into(), json!(state.region_grid_y * 256));
    }
    if state.region_access != 0 {
        m.insert("access".into(), json!(state.region_access));
    }
    if !state.region_product.is_empty() {
        m.insert("productName".into(), json!(state.region_product));
    }
    if state.region_flags != 0 {
        const BLOCK_LAND_RESELL: u64 = 1 << 7;
        const ALLOW_PARCEL_CHANGES: u64 = 1 << 26;
        m.insert("blockLandResell".into(), json!(state.region_flags & BLOCK_LAND_RESELL != 0));
        m.insert("allowParcelChanges".into(), json!(state.region_flags & ALLOW_PARCEL_CHANGES != 0));
    }
    Value::Object(m)
}

/// The teleport destination's region name, when the teleport command recorded
/// one. The session's own region_name still names the ORIGIN region at
/// TeleportFinish time (the new handshake hasn't landed yet), so stamping it
/// on the arrival event mislabeled the destination on the map.
fn tp_target_region_name(state: &SessionState) -> Option<String> {
    state
        .tp_target
        .as_ref()
        .and_then(|t| t.get("regionName"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
}

/// The teleport flag that takes the trip out of the traveller's hands: a
/// summons, or being sent home.
pub const TELEPORT_DISABLE_CANCEL: u32 = 1 << 11;

/// Whether a teleport's own flags leave it the traveller's to call off.
fn teleport_may_be_cancelled(flags: i64) -> bool {
    flags & i64::from(TELEPORT_DISABLE_CANCEL) == 0
}

impl SessionState {
    /// A teleport was asked for: where it is aimed, when the asker knows, so
    /// that its start and its arrival can name the place. Whatever was known
    /// of an earlier trip goes.
    pub(crate) fn teleport_requested(&mut self, target: Option<Value>) {
        self.tp_target = target;
        self.tp_cancelled = false;
    }

    /// The user called the running teleport off. A trip called off never
    /// reaches the arrival that would use up its recorded destination, and
    /// its progress notes stop here.
    pub(crate) fn teleport_cancelled(&mut self) {
        self.tp_target = None;
        self.tp_cancelled = true;
    }

    /// The trip is over, one way or another, or the avatar is somewhere new:
    /// nothing recorded about a teleport outlives it.
    fn teleport_over(&mut self) {
        self.tp_target = None;
        self.tp_cancelled = false;
    }
}

/// Whether an IM carries the grid's own name where a resident's would stand:
/// "Second Life" on the main grid, "System" on others.
fn grid_signed(from_name: &str) -> bool {
    matches!(from_name.trim(), "Second Life" | "System")
}

/// A system chat line; the IO layer stamps in the id and timestamp. For the
/// grid's own words - a line the core phrases itself goes through
/// `system_line`, so it carries its key. The sender is the "System" stand-in,
/// keyed like any other line.
fn system_chat(text: &str) -> Action {
    let mut payload = json!({
        "fromId": "00000000-0000-0000-0000-000000000000",
        "text": text, "type": "normal", "source": "system", "ownerId": "", "channel": 0,
    });
    UiText::new("chat.systemName", json!({})).fields(&mut payload, "fromName");
    Action::emit("chat", payload)
}

/// A system chat line the core phrases itself: the English in `text`, the
/// key and arguments beside it (see uitext).
fn system_line(line: UiText) -> Action {
    let mut action = system_chat(&line.text);
    if let Action::Emit { payload, .. } = &mut action {
        line.fields(payload, "text");
    }
    action
}

/// A resident goes by another display name: "Ruthie (ruth.resident) is now
/// known as Ruth the Second." The account name stands beside the old name
/// unless it is one of the two names anyway. No line when the old name is
/// not known, or the two read the same.
fn now_known_as_line(old: &str, user: &str, new: &str) -> Option<Action> {
    let (old, user, new) = (old.trim(), user.trim(), new.trim());
    if old.is_empty() || new.is_empty() || old == new {
        return None;
    }
    let old_name = if user.is_empty() || user.eq_ignore_ascii_case(old) || user.eq_ignore_ascii_case(new) {
        old.to_string()
    } else {
        format!("{old} ({user})")
    };
    Some(system_line(UiText::new("chat.nowKnownAs", json!({ "oldName": old_name, "newName": new }))))
}

/// The name an object gets when the sim sends none.
fn object_default_name() -> UiText {
    UiText::new("events.objectDefaultName", json!({}))
}

/// The name a region gets when the sim sends none.
fn region_default_name() -> UiText {
    UiText::new("events.regionDefaultName", json!({}))
}

/// The name a resident goes by while theirs is still unknown.
fn someone() -> UiText {
    UiText::new("friends.someone", json!({}))
}

/// A name as the sim sent it, or `stand_in` when it sent none. The stand-in
/// comes back too, so its key can go beside every field that carries the
/// name (`mark_stand_in`).
fn name_or_stand_in(raw: String, stand_in: fn() -> UiText) -> (String, Option<UiText>) {
    if raw.trim().is_empty() {
        let line = stand_in();
        (line.text.clone(), Some(line))
    } else {
        (raw, None)
    }
}

/// Put a stand-in name's key and arguments beside each of `paths` (a field,
/// or a dotted path into a nested object: "dialog.objectName"), so the
/// interface shows the stand-in in its own language.
fn mark_stand_in(payload: &mut Value, line: &Option<UiText>, paths: &[&str]) {
    let Some(line) = line else { return };
    for path in paths {
        let mut parts: Vec<&str> = path.split('.').collect();
        let Some(last) = parts.pop() else { continue };
        let mut target = &mut *payload;
        for part in parts {
            target = &mut target[part];
        }
        line.fields(target, last);
    }
}

/// Which way a resident crossed the radar's alert range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RadarCrossing {
    Enter,
    Leave,
}

/// Someone crossed the radar's alert range: a system-sourced chat line under
/// the resident's id and name ("entered radar range (12 m).", "left radar
/// range (104 m)."), the name a clickable profile link. The line is dated
/// with the moment of the crossing (`at_ms`), not the moment it goes out: an
/// arrival can wait seconds for its name. An empty name is a resident whose
/// lookup never answered; the UI shows a profile link and fills the name in
/// itself. A leave without a range is someone gone from the sweep altogether
/// (left the region, logged out).
fn radar_line(id: &str, name: &str, crossing: RadarCrossing, range: Option<f64>, at_ms: u64) -> Action {
    let event = match crossing {
        RadarCrossing::Enter => "enter",
        RadarCrossing::Leave => "leave",
    };
    let metres = range.map(|r| r.round() as i64);
    let line = match (crossing, metres) {
        (RadarCrossing::Enter, m) => {
            UiText::new("radar.enteredRange", json!({ "metres": m.unwrap_or(0) }))
        }
        (RadarCrossing::Leave, Some(m)) => {
            UiText::new("radar.leftRange", json!({ "metres": m }))
        }
        (RadarCrossing::Leave, None) => UiText::new("radar.leftRegion", json!({})),
    };
    let mut payload = json!({
        "kind": "radar", "fromId": id, "fromName": name,
        "type": "normal", "source": "system", "ownerId": "", "channel": 0,
        "outgoing": false, "emote": false,
        "timestamp": at_ms,
        "radar": { "event": event, "range": range },
    });
    line.fields(&mut payload, "text");
    Action::emit("chat", payload)
}

/// How long a newcomer's report waits for their name before going out with a
/// profile link in its place.
const RADAR_NAME_WAIT_MS: u64 = 3000;
/// Someone already inside the range counts as inside until this far beyond
/// it, so a resident idling on the boundary is not reported on every sweep.
const RADAR_LEAVE_SLACK_M: f64 = 8.0;

/// The radar range reports for one CoarseLocationUpdate sweep (`entries` as
/// emitted in `radar-update`, ranges included). The first sweep after arriving
/// only records who is already around; from then on each resident newly within
/// `range_m` is reported once - as soon as their name is cached, otherwise when
/// it resolves (`SessionState::radar_lines_for_resolved_names`) or, failing
/// that, after RADAR_NAME_WAIT_MS with a profile link - and reported again
/// when they leave it: past the range plus the slack (with the distance), or
/// gone from the sweep altogether (without). Someone who comes and goes
/// before their arrival was announced is not announced at all. `alerts` off
/// keeps the bookkeeping (so switching it on later reports only real
/// newcomers) and drops anything waiting.
fn radar_range_reports(state: &mut SessionState, entries: &[Value], alerts: bool, range_m: f64) -> Vec<Action> {
    let mut inside: HashSet<String> = HashSet::new();
    let mut newcomers: Vec<(String, f64)> = Vec::new();
    // Where everyone in the sweep is, for the distance in a leave line.
    let mut seen_range: HashMap<String, f64> = HashMap::new();
    for e in entries {
        let id = e.get("id").and_then(|v| v.as_str()).unwrap_or("");
        if id.is_empty() {
            continue;
        }
        let key = id.to_lowercase();
        let range = e.get("range").and_then(|v| v.as_f64()).unwrap_or(f64::MAX);
        if range < f64::MAX {
            seen_range.insert(key.clone(), range);
        }
        let was_inside = state.radar_inside.contains(&key);
        if range <= range_m {
            inside.insert(key);
            if !was_inside {
                newcomers.push((id.to_string(), range));
            }
        } else if was_inside && range <= range_m + RADAR_LEAVE_SLACK_M {
            inside.insert(key);
        }
    }
    let previous = std::mem::replace(&mut state.radar_inside, inside);
    let now = state.now_ms;
    let mut actions = Vec::new();
    if !state.radar_primed {
        // Whoever is here when we arrive is not news.
        state.radar_primed = true;
        return actions;
    }
    if !alerts {
        state.radar_pending.clear();
        return actions;
    }
    // Inside last sweep, not this one: gone. Sorted so a sweep that loses
    // several people reports them in a stable order.
    let mut left: Vec<&String> = previous.iter().filter(|key| !state.radar_inside.contains(*key)).collect();
    left.sort();
    for key in left {
        if let Some(pos) = state.radar_pending.iter().position(|p| p.id.eq_ignore_ascii_case(key)) {
            // Never announced, so nothing to take back.
            state.radar_pending.remove(pos);
            continue;
        }
        let name = state.cached_name(key).map(|n| n.trim().to_string()).unwrap_or_default();
        actions.push(radar_line(key, &name, RadarCrossing::Leave, seen_range.get(key).copied(), now));
    }
    for (id, range) in newcomers {
        let name = state.cached_name(&id).map(|n| n.trim().to_string()).filter(|n| !n.is_empty());
        match name {
            Some(name) => actions.push(radar_line(&id, &name, RadarCrossing::Enter, Some(range), now)),
            None => {
                if !state.radar_pending.iter().any(|p| p.id.eq_ignore_ascii_case(&id)) {
                    state.radar_pending.push(RadarPending { id, range, since_ms: now });
                }
            }
        }
    }
    // Names that never came: report with a profile link after the wait,
    // still dated with the arrival.
    let pending = std::mem::take(&mut state.radar_pending);
    for p in pending {
        if now.saturating_sub(p.since_ms) >= RADAR_NAME_WAIT_MS {
            actions.push(radar_line(&p.id, "", RadarCrossing::Enter, Some(p.range), p.since_ms));
        } else {
            state.radar_pending.push(p);
        }
    }
    actions
}

impl SessionState {
    /// Range reports that were waiting for a name the cache now has (see
    /// `radar_range_reports`); called after every batch of resolved names.
    pub fn radar_lines_for_resolved_names(&mut self, alerts: bool) -> Vec<Action> {
        if !alerts {
            self.radar_pending.clear();
            return Vec::new();
        }
        let mut out = Vec::new();
        let pending = std::mem::take(&mut self.radar_pending);
        for p in pending {
            let name = self.cached_name(&p.id).map(|n| n.trim().to_string()).filter(|n| !n.is_empty());
            match name {
                Some(name) => out.push(radar_line(&p.id, &name, RadarCrossing::Enter, Some(p.range), p.since_ms)),
                None => self.radar_pending.push(p),
            }
        }
        out
    }

    /// A new region: whoever is there when we arrive is recorded by the next
    /// sweep, not reported, and nothing from the old region is still owed.
    pub fn reset_radar_tracking(&mut self) {
        self.radar_inside.clear();
        self.radar_primed = false;
        self.radar_pending.clear();
    }
}

/// The region-restart warning: its own event (the UI raises a modal with a live
/// countdown) plus a system chat line kept as the record.
fn region_restart_warning(seconds: i64, region: &str) -> [Action; 2] {
    let seconds = seconds.max(0);
    let line = if seconds >= 120 {
        UiText::new("session.regionRestartMinutes", json!({ "region": region, "minutes": seconds / 60 }))
    } else {
        UiText::new("session.regionRestartSeconds", json!({ "region": region, "seconds": seconds }))
    };
    [
        Action::emit("region-restart", json!({ "seconds": seconds, "regionName": region })),
        system_line(line),
    ]
}

fn chat_type_name(n: u64) -> &'static str {
    match n {
        0 => "whisper",
        2 => "shout",
        _ => "normal",
    }
}

/// A deterministic P2P session id: the two agent uuids XORed together.
fn xor_session_id(a: &str, b: &str) -> String {
    fn to_u128(s: &str) -> u128 {
        u128::from_str_radix(&s.replace('-', ""), 16).unwrap_or(0)
    }
    let x = to_u128(a) ^ to_u128(b);
    let h = format!("{x:032x}");
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

/// Whether a ChatterBox session id is a private (person-to-person) thread rather
/// than a group or conference. A P2P id is our agent id XOR the other party's, so
/// it is recognised when one of the agents the sim names in the event XORs back
/// to it - or, failing that, when the id XORs to someone we already know by name
/// (the sim can list only ourselves in a first delta). The grid started sending
/// AgentListUpdates for private threads with the WebRTC voice rollout, and
/// labelling those "conference" turned every IM tab into one.
fn is_p2p_session<'a>(state: &SessionState, session_id: &str, agents: impl IntoIterator<Item = &'a str>) -> bool {
    if state.agent_id.is_empty() || session_id.is_empty() {
        return false;
    }
    let matches_peer = |peer: &str| !same_uuid(peer, &state.agent_id) && same_uuid(&xor_session_id(&state.agent_id, peer), session_id);
    if agents.into_iter().any(matches_peer) {
        return true;
    }
    let peer = xor_session_id(&state.agent_id, session_id);
    !same_uuid(&peer, &state.agent_id) && state.knows_name(&peer)
}

/// The ids of the chats to keep closed, as `closed_chats` holds them:
/// trimmed, lowercased, and nothing that is not a session id.
pub fn normalize_closed_chats<I, S>(ids: I) -> HashSet<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    ids.into_iter()
        .map(|id| id.as_ref().trim().to_ascii_lowercase())
        .filter(|id| id.len() == 36 && !is_zero_uuid(id))
        .collect()
}

/// Tell the grid we are out of a chat session: IM_SESSION_LEAVE (dialog 18)
/// addressed to the session, whose id a group chat shares with its group.
/// Sent when the user closes a group chat or leaves a conference, and again
/// whenever the grid pulls us back into one that is to stay closed.
pub fn leave_chat_session(agent_id: &str, session_uuid: &str, chat_id: &str) -> Action {
    Action::send(
        "ImprovedInstantMessage",
        json!({
            "AgentData": [{ "AgentID": agent_id, "SessionID": session_uuid }],
            "MessageBlock": [{
                "FromGroup": false, "ToAgentID": chat_id,
                "ParentEstateID": 0, "RegionID": "00000000-0000-0000-0000-000000000000",
                "Position": [0.0, 0.0, 0.0], "Offline": 0, "Dialog": 18, "ID": chat_id,
                "Timestamp": 0, "FromAgentName": B64.encode(b"\0"),
                "Message": B64.encode(b"\0"), "BinaryBucket": B64.encode(b"\0"),
            }],
        }),
        true,
    )
}

impl SessionState {
    /// Whether the user closed this chat session and it is to stay closed.
    pub fn chat_closed(&self, chat_id: &str) -> bool {
        if chat_id.is_empty() || self.closed_chats.is_empty() {
            return false;
        }
        // Wire-decoded ids are already canonical; normalize only on a miss.
        self.closed_chats.contains(chat_id) || self.closed_chats.contains(&chat_id.trim().to_ascii_lowercase())
    }

    /// Replace the set of chats to keep closed. A chat that just joined the
    /// set has no roster worth keeping; one that left it starts clean.
    pub fn set_closed_chats(&mut self, ids: HashSet<String>) {
        for id in &ids {
            self.im_rosters.remove(id);
        }
        self.closed_chats = ids;
    }

    /// The reply to the grid pulling us into a chat that is to stay closed.
    fn refuse_closed_chat(&self, chat_id: &str) -> Action {
        leave_chat_session(&self.agent_id, &self.session_uuid, chat_id)
    }
}

/// Strip a trailing SLURL line (maps.secondlife.com / slurl) off a lure message.
fn strip_slurl(text: &str) -> String {
    let mut out = text;
    if let Some(idx) = text.find("\nhttp") {
        out = &text[..idx];
    }
    out.trim().to_string()
}

/// A group notice's message is "Subject|Body" - split at the first pipe.
fn split_notice_text(text: &str) -> (String, String) {
    match text.split_once('|') {
        Some((subject, body)) => (subject.trim().to_string(), body.trim().to_string()),
        None => (String::new(), text.trim().to_string()),
    }
}

/// A group notice's binary bucket: `[has_attachment u8][asset_type u8]
/// [group_id 16 bytes][attachment name, NUL-terminated]`. Returns
/// (has_attachment, group_id, attachment_name); empty/short buckets mean
/// "no attachment, group unknown".
fn parse_group_notice_bucket(raw: &[u8]) -> (bool, String, String) {
    if raw.len() < 18 {
        return (false, String::new(), String::new());
    }
    let has_attachment = raw[0] != 0;
    let mut gid = [0u8; 16];
    gid.copy_from_slice(&raw[2..18]);
    let group_id = crate::bridge::objects::id_string(&gid);
    let name_bytes = &raw[18..];
    let end = name_bytes.iter().position(|&b| b == 0).unwrap_or(name_bytes.len());
    let item = String::from_utf8_lossy(&name_bytes[..end]).trim().to_string();
    (has_attachment, group_id, item)
}

/// The item name of an inventory-offer IM. Object offers arrive as
/// "'Item name'  ( http://slurl.com/... )" - one line, location in parens -
/// while resident offers are just the item name (sometimes with a trailing
/// SLURL line). Both reduce to the bare name.
fn offer_item_name(text: &str) -> String {
    let t = text.trim();
    let t = t.find("( http").or_else(|| t.find("(http")).map_or(t, |i| &t[..i]);
    let t = t.find("\nhttp").map_or(t, |i| &t[..i]);
    t.trim().trim_matches('\'').trim().to_string()
}

/// The inventory object a resident's offer names. Its bucket is the asset
/// type in one byte and then the object's id - the copy the grid has already
/// made, an item or a folder - and not a byte more: a bucket of any other
/// length names nothing.
fn offered_object_id(bucket: &[u8]) -> Option<String> {
    let (_asset_type, id) = bucket.split_first()?;
    let id: [u8; 16] = id.try_into().ok()?;
    Some(crate::bridge::objects::id_string(&id))
}

/// Parse a teleport-lure BinaryBucket of the form `gx|gy|x|y|z|lx|ly|lz[|access]`.
fn parse_lure_bucket(text: &str) -> Option<Value> {
    let parts: Vec<&str> = text.split('|').collect();
    if parts.len() < 8 {
        return None;
    }
    let nums: Vec<f64> = parts.iter().take(8).map(|p| p.trim().parse::<f64>().ok()).collect::<Option<Vec<_>>>()?;
    let to_grid = |n: f64| -> f64 { if n >= 4096.0 { (n / 256.0).floor() } else { n } };
    let access = parts.get(8).map(|a| match a.trim() {
        "A" => "Adult",
        "M" => "Mature",
        _ => "PG",
    });
    Some(json!({
        "gridX": to_grid(nums[0]), "gridY": to_grid(nums[1]),
        "position": { "x": nums[2], "y": nums[3], "z": nums[4] },
        "lookAt": { "x": nums[5], "y": nums[6], "z": nums[7] },
        "regionAccess": access,
    }))
}

// --- decoded-packet field access ------------------------------------------

fn block0<'a>(d: &'a Value, block: &str) -> Option<&'a Value> {
    d.get("blocks")?.get(block)?.get(0)
}

fn field<'a>(d: &'a Value, block: &str, name: &str) -> Option<&'a Value> {
    block0(d, block)?.get(name)
}

/// A Variable/Fixed field decodes to base64, so render it as text and trim the
/// protocol's trailing NUL.
fn field_text(d: &Value, block: &str, name: &str) -> Option<String> {
    field(d, block, name).and_then(inst_text_val)
}

/// Every instance of a (possibly Variable/Multiple) block.
fn block_instances<'a>(d: &'a Value, block: &str) -> &'a [Value] {
    d.get("blocks")
        .and_then(|b| b.get(block))
        .and_then(|a| a.as_array())
        .map(|v| v.as_slice())
        .unwrap_or(&[])
}

fn inst_text_val(v: &Value) -> Option<String> {
    let bytes = B64.decode(v.as_str()?).ok()?;
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    Some(String::from_utf8_lossy(&bytes[..end]).into_owned())
}

/// The text of a Variable/Fixed field inside one specific block instance.
fn inst_text(inst: &Value, name: &str) -> String {
    inst.get(name).and_then(inst_text_val).unwrap_or_default()
}

fn inst_str(inst: &Value, name: &str) -> String {
    inst.get(name).and_then(|v| v.as_str()).unwrap_or("").to_string()
}

/// Raw bytes of a Variable field (no NUL trimming - some buckets are binary).
fn inst_bytes(inst: &Value, name: &str) -> Vec<u8> {
    inst.get(name)
        .and_then(|v| v.as_str())
        .and_then(|s| B64.decode(s).ok())
        .unwrap_or_default()
}

fn inst_i64(inst: &Value, name: &str) -> i64 {
    as_i64(inst.get(name))
}

/// Ask the sim for the block list. A zero CRC means "I have nothing cached, send it".
pub(crate) fn mute_list_request(state: &SessionState) -> Action {
    Action::send(
        "MuteListRequest",
        json!({
            "AgentData": [{ "AgentID": state.agent_id, "SessionID": state.session_uuid }],
            "MuteData": [{ "MuteCRC": 0 }],
        }),
        true,
    )
}

fn confirm_xfer(id: u64, packet: u32) -> Action {
    Action::send(
        "ConfirmXferPacket",
        json!({ "XferID": [{ "ID": id.to_string(), "Packet": packet }] }),
        false,
    )
}

/// Parse the sim's mute-list file into what the block list shows: every
/// entry that can be told from the others and taken off again, of whatever
/// type. One made by name - of that type, or with no id of its own - is told
/// by its name alone and listed once, with no id; any other is told by its id.
pub(crate) fn parse_mute_list(text: &str) -> Vec<Value> {
    let mut out = Vec::new();
    let mut names = HashSet::new();
    for line in text.lines() {
        let Some((kind, id, name, flags)) = parse_mute_line(line) else { continue };
        if kind != MUTE_TYPE_BY_NAME && has_mute_id(id) {
            out.push(json!({ "id": id, "name": name, "type": kind, "flags": flags }));
        } else if !name.is_empty() && names.insert(name) {
            out.push(json!({ "id": "", "name": name, "type": MUTE_TYPE_BY_NAME, "flags": flags }));
        }
    }
    out
}

/// One mute-list line: type, then id, then the name up to a '|', then the flags.
fn parse_mute_line(line: &str) -> Option<(i64, &str, &str, i64)> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    let (kind, rest) = line.split_once(char::is_whitespace)?;
    let kind: i64 = kind.trim().parse().ok()?;
    let rest = rest.trim_start();
    let (id, rest) = match rest.split_once(char::is_whitespace) {
        Some(p) => p,
        None => (rest, ""),
    };
    let (name, flags) = match rest.split_once('|') {
        Some((n, f)) => (n.trim(), f.trim().parse::<i64>().unwrap_or(0)),
        None => (rest.trim(), 0),
    };
    Some((kind, id, name, flags))
}

/// Flag bit meaning "this entry does NOT mute text" (flags are exemptions).
const MUTE_FLAG_TEXT_EXEMPT: u32 = 1;

/// Canonical key into the block-list filter map.
pub(crate) fn mute_key(id: &str) -> String {
    id.trim().to_ascii_lowercase()
}

/// Every entry of the mute-list file that is held by its id, whatever its
/// type - the map the inbound filters check. An entry made by name is held
/// by its name alone (see `parse_mute_names`): an id written beside it
/// blocks nothing, and taking the name off the list frees all it blocked.
pub(crate) fn parse_mute_filters(text: &str) -> HashMap<String, u32> {
    text.lines()
        .filter_map(parse_mute_line)
        .filter(|(kind, id, _, _)| *kind != MUTE_TYPE_BY_NAME && has_mute_id(id))
        .map(|(_, id, _, flags)| (mute_key(id), flags as u32))
        .collect()
}

/// Whether a mute-list line carries a real id (one made by name carries a null one).
fn has_mute_id(id: &str) -> bool {
    !is_zero_uuid(id) && id.len() >= 36
}

/// The names the mute-list file blocks as names: an entry of that type, or
/// one whose id is no id. An entry without a name blocks nothing - every
/// object nobody named would answer to it.
pub(crate) fn parse_mute_names(text: &str) -> HashSet<String> {
    text.lines()
        .filter_map(parse_mute_line)
        .filter(|(kind, id, name, _)| !name.is_empty() && (*kind == MUTE_TYPE_BY_NAME || !has_mute_id(id)))
        .map(|(_, _, name, _)| name.to_string())
        .collect()
}

/// The account a resident's name stands for, however it is spelled: "First
/// Last", "first.last", and a Resident with or without that last name all meet.
fn account_key(name: &str) -> String {
    let joined = name.split_whitespace().collect::<Vec<_>>().join(".").to_lowercase();
    joined.strip_suffix(".resident").unwrap_or(&joined).to_string()
}

impl SessionState {
    fn mute_flags(&self, id: &str) -> Option<u32> {
        if id.is_empty() || self.muted.is_empty() {
            return None;
        }
        // Wire-decoded ids are already canonical; normalize only on a miss.
        self.muted.get(id).or_else(|| self.muted.get(&mute_key(id))).copied()
    }

    /// Whether an id has any block-list entry at all, ignoring flags - the right
    /// question for script dialogs and prompts, which no exemption bit spares.
    pub fn is_muted(&self, id: &str) -> bool {
        self.mute_flags(id).is_some()
    }

    /// Whether an id's TEXT is blocked - chat, IMs, offers, invites. An entry
    /// can exempt text (say, a voice-only mute made in a full viewer).
    pub fn is_muted_text(&self, id: &str) -> bool {
        self.mute_flags(id).is_some_and(|flags| flags & MUTE_FLAG_TEXT_EXEMPT == 0)
    }

    /// Whether a name the grid put on chat, a message or a card is blocked as
    /// a name. The entry holds the name as it was typed, so the two are
    /// compared letter for letter.
    pub fn is_muted_name(&self, name: &str) -> bool {
        self.muted_names.contains(name.trim())
    }

    /// Whether a resident known by name alone is blocked: the entry of an id
    /// whose text is blocked names the same account.
    pub fn is_muted_account(&self, name: &str) -> bool {
        let account = account_key(name);
        self.muted_accounts.iter().any(|(id, held)| *held == account && self.is_muted_text(id))
    }

    /// Remember whose account a blocked resident's entry names. An entry
    /// without a name names nobody - a sender without one would answer to it.
    fn note_blocked_account(&mut self, id: &str, name: &str) {
        let account = account_key(name);
        if !account.is_empty() {
            self.muted_accounts.insert(mute_key(id), account);
        }
    }

    /// Record a block (full, flags 0) the moment its write is sent, under the
    /// name that write carries.
    pub fn note_block(&mut self, id: &str, name: &str) {
        let key = mute_key(id);
        self.muted.insert(key.clone(), 0);
        let write = MuteWrite::Blocked { flags: 0, name: name.trim().to_string() };
        self.mute_overrides.insert(key, write);
        self.note_blocked_account(id, name);
    }

    /// Record an unblock the moment its write is sent.
    pub fn note_unblock(&mut self, id: &str) {
        let key = mute_key(id);
        self.muted.remove(&key);
        self.mute_overrides.insert(key, MuteWrite::Unblocked);
    }

    /// The same for a name that was blocked as a name.
    pub fn note_unblock_name(&mut self, name: &str) {
        let name = name.trim();
        self.muted_names.remove(name);
        self.unmuted_names.insert(name.to_string());
    }

    /// Take a freshly fetched mute-list file as the block list, and hand back
    /// its entries - the list as this session has left it.
    fn take_mute_list(&mut self, text: &str) -> Vec<Value> {
        let mut entries = parse_mute_list(text);
        self.muted = parse_mute_filters(text);
        self.muted_names = parse_mute_names(text);
        for entry in entries.iter().filter(|entry| inst_i64(entry, "type") == MUTE_TYPE_AGENT) {
            self.note_blocked_account(&inst_str(entry, "id"), &inst_str(entry, "name"));
        }
        self.apply_mute_overrides();
        self.lay_mute_overrides_over(&mut entries);
        entries
    }

    /// Lay this session's own blocks/unblocks back over a freshly fetched list.
    fn apply_mute_overrides(&mut self) {
        for (key, write) in &self.mute_overrides {
            match write {
                MuteWrite::Blocked { flags, .. } => {
                    self.muted.insert(key.clone(), *flags);
                }
                MuteWrite::Unblocked => {
                    self.muted.remove(key);
                }
            }
        }
        for name in &self.unmuted_names {
            self.muted_names.remove(name);
        }
    }

    /// The same for the rows the list is shown by: what this session took
    /// off is not among them, and what it blocked is - as the file has it
    /// where the file has it, and else as a resident under the name the
    /// block was sent with.
    fn lay_mute_overrides_over(&self, entries: &mut Vec<Value>) {
        entries.retain(|entry| {
            let id = inst_str(entry, "id");
            if id.is_empty() {
                !self.unmuted_names.contains(&inst_str(entry, "name"))
            } else {
                self.mute_overrides.get(&mute_key(&id)) != Some(&MuteWrite::Unblocked)
            }
        });
        let mut added = Vec::new();
        for (key, write) in &self.mute_overrides {
            let MuteWrite::Blocked { flags, name } = write else { continue };
            let listed = entries.iter_mut().find(|entry| mute_key(&inst_str(entry, "id")) == *key);
            match listed {
                Some(entry) => entry["flags"] = json!(flags),
                None => added.push(json!({
                    "id": key,
                    "name": name,
                    "type": MUTE_TYPE_AGENT,
                    "flags": flags,
                })),
            }
        }
        // In the order of their ids: the map they come from has none of its own.
        added.sort_by_key(|entry| inst_str(entry, "id"));
        entries.append(&mut added);
    }
}

impl SessionState {
    /// We asked to sit down where we stand. The sim answers that with no
    /// message, so this is the only word of the seat.
    pub fn sit_on_ground(&mut self) {
        self.sitting = true;
        self.ground_sit = true;
    }

    /// We asked to stand up, from whatever the seat was.
    pub fn stand(&mut self) {
        self.sitting = false;
        self.ground_sit = false;
        self.sit_object.clear();
    }

    /// A sit is asked for, and its answer waited for from here on. The number
    /// handed back is this request's own.
    pub fn begin_sit(&mut self) -> u64 {
        self.sit_pending = true;
        self.sit_ticket += 1;
        self.sit_ticket
    }

    /// The wait for the answer to the request numbered `ticket` has run out:
    /// a sim can refuse a sit without a word. The verdict to report, or None
    /// when the request was answered meanwhile or another was made after it -
    /// that one has a wait of its own.
    pub fn sit_timed_out(&mut self, ticket: u64) -> Option<Value> {
        if !self.sit_pending || self.sit_ticket != ticket {
            return None;
        }
        self.sit_pending = false;
        Some(self.sit_not_done(&UiText::new("interact.sitNoResponse", json!({}))))
    }

    /// The `sit-state` of a sit that did not come about, with the reason. The
    /// seat is named as it is: asked from another seat, the avatar is still
    /// on that one.
    fn sit_not_done(&self, reason: &UiText) -> Value {
        let mut verdict = json!({ "sitting": self.sitting, "objectId": &self.sit_object });
        reason.fields(&mut verdict, "error");
        verdict
    }
}

/// You cannot arrive somewhere still sitting on the thing you left behind.
fn stand_up_on_arrival(state: &mut SessionState) -> Vec<Action> {
    if !state.sitting {
        return Vec::new();
    }
    state.stand();
    vec![Action::emit("sit-state", crate::bridge::events::SitState::standing())]
}

/// Fold our own avatar's ObjectUpdate into the session: where we are, and whether we're
/// sitting on something.
fn track_self(state: &mut SessionState, inst: &Value) -> Vec<Action> {
    let mut actions = Vec::new();
    let parent_id = inst_i64(inst, "ParentID") as u32;
    let blob = B64.decode(inst_str(inst, "ObjectData")).unwrap_or_default();
    let local = crate::bridge::objects::position_from_object_data(&blob);

    // A seated rotation is seat-relative; keep the last standing heading then.
    if parent_id == 0 && let Some(r) = crate::bridge::objects::rotation_from_object_data(&blob) {
        state.last_rot = Some([r[0] as f64, r[1] as f64, r[2] as f64, r[3] as f64]);
    }

    if let Some(local) = local {
        let region_pos = if parent_id == 0 {
            Some(local)
        } else {
            state.objects.frame_to_region(parent_id, local)
        };
        if let Some(p) = region_pos {
            let moved = state
                .last_pos
                .map(|old| {
                    (old[0] - p[0] as f64).abs() > 0.5
                        || (old[1] - p[1] as f64).abs() > 0.5
                        || (old[2] - p[2] as f64).abs() > 0.5
                })
                .unwrap_or(true);
            state.last_pos = Some([p[0] as f64, p[1] as f64, p[2] as f64]);
            if moved {
                actions.push(Action::emit(
                    "position",
                    json!({
                        "position": { "x": p[0], "y": p[1], "z": p[2] },
                        "region": region_obj(state),
                        "source": "object-update",
                    }),
                ));
            }
        }
    }

    // A parent is a seat on an object. Without one the avatar stands - or
    // sits on the ground, which this message tells from standing by nothing.
    let seated = parent_id != 0;
    if seated {
        state.ground_sit = false;
    }
    let sitting = seated || state.ground_sit;
    if sitting != state.sitting {
        state.sitting = sitting;
        if !sitting {
            state.sit_object.clear();
        }
        actions.push(Action::emit(
            "sit-state",
            crate::bridge::events::payload(crate::bridge::events::SitState {
                sitting,
                object_id: state.sit_object.clone(),
                error: None,
            }),
        ));
    }
    actions
}

/// Push a position event when the avatar row moves (full or terse update).
fn sync_self_from_avatar_row(state: &mut SessionState) -> Vec<Action> {
    let Some(p) = state.objects.agent_region_pos(&state.agent_id) else {
        return Vec::new();
    };
    let new_pos = [p[0] as f64, p[1] as f64, p[2] as f64];
    let moved = state.last_pos.is_none_or(|old| {
        (old[0] - new_pos[0]).abs() > 0.25
            || (old[1] - new_pos[1]).abs() > 0.25
            || (old[2] - new_pos[2]).abs() > 0.25
    });
    state.last_pos = Some(new_pos);
    if !moved {
        return Vec::new();
    }
    vec![Action::emit(
        "position",
        json!({
            "position": { "x": p[0], "y": p[1], "z": p[2] },
            "region": region_obj(state),
            "source": "object-update",
        }),
    )]
}

/// An object's CreationDate as seconds since the epoch, or 0 if the sim didn't say.
fn creation_seconds(inst: &Value) -> i64 {
    let raw = inst.get("CreationDate");
    let micros = raw
        .and_then(|v| v.as_str())
        .and_then(|s| s.trim().parse::<i64>().ok())
        .or_else(|| raw.and_then(|v| v.as_i64()))
        .unwrap_or(0);
    if micros <= 0 { 0 } else { micros / 1_000_000 }
}

/// Route a single decoded packet into outbound sends and UI events, updating state as it goes.
pub fn route(state: &mut SessionState, decoded: &Value) -> Vec<Action> {
    let name = decoded.get("name").and_then(|v| v.as_str()).unwrap_or("");
    let mut actions = Vec::new();
    match name {
        // Answer the sim's keepalive, echoing back the same ping id.
        "StartPingCheck" => {
            let ping = field(decoded, "PingID", "PingID").cloned().unwrap_or(json!(0));
            actions.push(Action::send(
                "CompletePingCheck",
                json!({ "PingID": [{ "PingID": ping }] }),
                false,
            ));
        }
        "CompletePingCheck" => {}

        // Nearby / object / system chat. The IO layer stamps `id` and `timestamp`
        // on emit, which keeps routing pure.
        "ChatFromSimulator" => {
            let source_id = field(decoded, "ChatData", "SourceID")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            // The sim echoes our own channel-0 chat back (SourceID == us), and that
            // echo IS how a viewer shows what you said - there's no local echo - so
            // render it (flagged outgoing) rather than dropping it.
            let is_self = !state.agent_id.is_empty() && same_uuid(&source_id, &state.agent_id);
            // ChatType START(4)/STOP(5) are just typing pings, so no transcript line.
            let chat_type = field(decoded, "ChatData", "ChatType").and_then(|v| v.as_u64()).unwrap_or(1);
            if chat_type == 4 || chat_type == 5 {
                return actions;
            }
            // Only fully-audible chat (1) gets a transcript line: 0 is the muffled
            // fringe just past the type's range and 255 (== -1) is out of range,
            // and neither carries text meant to be read.
            let audible = field(decoded, "ChatData", "Audible").and_then(|v| v.as_u64()).unwrap_or(1);
            if audible != 1 {
                return actions;
            }
            // EChatSourceType: 1 is agent, 2 is object, 5 is the region itself
            // (a region message), anything else is system.
            let source_type = field(decoded, "ChatData", "SourceType").and_then(|v| v.as_u64()).unwrap_or(0);
            let source = match source_type {
                1 => "agent",
                2 => "object",
                5 => "region",
                _ => "system",
            };
            let raw_name = field_text(decoded, "ChatData", "FromName").unwrap_or_default();
            let text = field_text(decoded, "ChatData", "Message").unwrap_or_default();
            // A region message (an estate manager's "Send message to region",
            // or any system-sourced line the sim signs with a resident's name
            // rather than its own) is meant for everyone present. It gets its
            // own framed card under the sender's name instead of the
            // anonymous system line, which dropped the name.
            let region_message = source == "region"
                || (source == "system"
                    && !raw_name.trim().is_empty()
                    && !raw_name.eq_ignore_ascii_case("Second Life")
                    && !raw_name.eq_ignore_ascii_case("System"));
            if region_message {
                if text.trim().is_empty() {
                    return actions;
                }
                actions.push(Action::emit(
                    "chat",
                    json!({
                        "kind": "region-message", "scope": "region",
                        "fromId": source_id, "fromName": raw_name, "text": text.trim(),
                        "type": "normal", "source": "region", "ownerId": "", "channel": 0,
                        "outgoing": false, "emote": false,
                    }),
                ));
                return actions;
            }
            let owner_id = if source == "object" {
                field(decoded, "ChatData", "OwnerID").and_then(|v| v.as_str()).unwrap_or("").to_string()
            } else {
                String::new()
            };
            // The block list: the sim keeps relaying chat from blocked residents
            // (and their objects), so dropping it is the viewer's job. A name
            // blocked as a name silences whoever and whatever speaks under it.
            if !is_self
                && (source == "agent" && state.is_muted_text(&source_id)
                    || source == "object"
                        && (state.is_muted_text(&source_id) || state.is_muted_text(&owner_id))
                    || state.is_muted_name(&raw_name))
            {
                return actions;
            }
            if source == "agent" {
                state.cache_name(&source_id, &raw_name);
            }
            let from_name = if source == "agent" {
                state.cached_name(&source_id).unwrap_or(&raw_name).to_string()
            } else {
                raw_name
            };
            let emote = source != "system" && is_emote(&text);
            actions.push(Action::emit(
                "chat",
                json!({
                    "fromId": source_id,
                    "fromName": from_name,
                    "text": text,
                    "type": chat_type_name(chat_type),
                    "source": source,
                    "ownerId": owner_id,
                    "channel": 0,
                    "outgoing": is_self,
                    "emote": emote,
                }),
            ));
        }

        // Instant messages fan out by dialog code into IM, typing, or teleport.
        "ImprovedInstantMessage" => {
            return route_im(state, decoded);
        }

        // A balance update, plus payment metadata when it's part of a transaction.
        "MoneyBalanceReply" => {
            let tx = inst_str(block0(decoded, "MoneyData").unwrap_or(&Value::Null), "TransactionID");
            let mut description = field_text(decoded, "MoneyData", "Description").unwrap_or_default();
            // The sim can repeat the reply for one transaction (payment push plus
            // the answer to our own balance request), so the description - which
            // becomes a transaction card - only survives the first copy. The
            // balance itself is always current and always passed through.
            if !description.is_empty() && !tx.is_empty() && !is_zero_uuid(&tx) {
                if state.money_tx_seen.contains(&tx) {
                    description.clear();
                } else {
                    state.money_tx_seen.push_back(tx.clone());
                    if state.money_tx_seen.len() > 30 {
                        state.money_tx_seen.pop_front();
                    }
                }
            }
            actions.push(Action::emit(
                "money-balance",
                json!({
                    "balance": as_i64(field(decoded, "MoneyData", "MoneyBalance")),
                    "landCredit": as_i64(field(decoded, "MoneyData", "SquareMetersCredit")),
                    "landCommitted": as_i64(field(decoded, "MoneyData", "SquareMetersCommitted")),
                    "description": description,
                    "transactionId": tx,
                    "transactionType": as_i64(field(decoded, "TransactionInfo", "TransactionType")),
                }),
            ));
        }

        // Our own agent data, including the active group and its title.
        "AgentDataUpdate" => {
            let id = inst_str(block0(decoded, "AgentData").unwrap_or(&Value::Null), "AgentID");
            let name = resident_name(
                &field_text(decoded, "AgentData", "FirstName").unwrap_or_default(),
                &field_text(decoded, "AgentData", "LastName").unwrap_or_default(),
            );
            if state.set_name(&id, &name) {
                actions.push(Action::emit("names-updated", json!({ "names": [{ "id": id, "name": name }] })));
            }
            let active = inst_str(block0(decoded, "AgentData").unwrap_or(&Value::Null), "ActiveGroupID");
            let title = field_text(decoded, "AgentData", "GroupTitle").unwrap_or_default();
            let group_name = field_text(decoded, "AgentData", "GroupName").unwrap_or_default();
            let norm_active = if same_uuid(&active, "00000000-0000-0000-0000-000000000000") { String::new() } else { active };
            crate::dlog!("AgentDataUpdate: activeGroup={} title='{}'", norm_active, title);
            if norm_active != state.active_group_id || title != state.active_group_title {
                state.active_group_id = norm_active.clone();
                state.active_group_title = title.clone();
                actions.push(Action::emit(
                    "active-group",
                    json!({ "id": norm_active, "name": group_name, "title": title }),
                ));
            }
        }

        // Name lookups, delivered as batched replies.
        "UUIDNameReply" => {
            let mut changed = Vec::new();
            for inst in block_instances(decoded, "UUIDNameBlock") {
                let id = inst_str(inst, "ID");
                let name = resident_name(&inst_text(inst, "FirstName"), &inst_text(inst, "LastName"));
                if state.set_name(&id, &name) {
                    changed.push(json!({ "id": id, "name": name }));
                }
            }
            if !changed.is_empty() {
                actions.push(Action::emit("names-updated", json!({ "names": changed })));
            }
            // A radar report held for one of these names goes out now.
            actions.extend(state.radar_lines_for_resolved_names(radar_alerts()));
        }

        // The block list. The sim doesn't send it inline - it writes a file and tells us
        // the name, and we fetch it over the Xfer protocol
        "MuteListUpdate" => {
            let filename = field_text(decoded, "MuteData", "Filename").unwrap_or_default();
            let filename = filename.trim().to_string();
            if filename.is_empty() || state.agent_id.is_empty() {
                return actions;
            }
            state.xfer_seq = state.xfer_seq.wrapping_add(1);
            let id = (state.now_ms << 20) | (state.xfer_seq as u64 & 0xF_FFFF);
            state.xfers.insert(id, XferIn { kind: "mute-list".into(), ..Default::default() });
            crate::dlog!("mute list: fetching {filename} as xfer {id}");
            actions.push(Action::send(
                "RequestXfer",
                json!({ "XferID": [{
                    "ID": id.to_string(),
                    "Filename": B64.encode(format!("{filename}\0").as_bytes()),
                    // LL_PATH_CACHE. The sim's xfer manager only serves path 0 (none)
                    // or 4 (cache) and silently drops anything else, mute list included.
                    "FilePath": 4,
                    "DeleteOnCompletion": true,
                    "UseBigPackets": false,
                    "VFileID": "00000000-0000-0000-0000-000000000000",
                    "VFileType": -1,
                }] }),
                true,
            ));
        }

        // "Use your cached copy" - which we haven't got, having no disk cache. Ask once
        // more with a zero CRC, which is what makes the sim send the file itself.
        "UseCachedMuteList" => {
            if !state.mute_asked && !state.agent_id.is_empty() {
                state.mute_asked = true;
                actions.push(mute_list_request(state));
            } else {
                // The same answer to the zero-CRC request: there is no file
                // to send, so what this session knows of the list is all
                // there is to wait for.
                actions.extend(state.offline_messages_on_block_list(offline_messages()));
            }
        }

        // One packet of a file we asked for.
        "SendXferPacket" => {
            let x = block0(decoded, "XferID").cloned().unwrap_or(Value::Null);
            let id: u64 = inst_str(&x, "ID").parse().unwrap_or(0);
            let packet = inst_i64(&x, "Packet") as u32;
            let is_last = packet & 0x8000_0000 != 0;
            let seq = packet & 0x7FFF_FFFF;
            // Raw bytes, not text: a file arrives a chunk at a time and the usual text
            // helper would trim a trailing NUL out of the middle of it.
            let data = field(decoded, "DataPacket", "Data")
                .and_then(|v| v.as_str())
                .and_then(|s| B64.decode(s).ok())
                .unwrap_or_default();

            let done = match state.xfers.get_mut(&id) {
                None => {
                    // Not ours, or already finished. Still acknowledge it, or the sim
                    // keeps resending.
                    actions.push(confirm_xfer(id, seq));
                    return actions;
                }
                Some(x) => {
                    if seq == x.next {
                        // First packet: total size prefix (4 bytes, big-endian), then payload.
                        let payload = if seq == 0 && data.len() >= 4 { &data[4..] } else { &data[..] };
                        if x.data.len() + payload.len() <= MAX_XFER_BYTES {
                            x.data.extend_from_slice(payload);
                        }
                        x.next += 1;
                    }
                    // A repeat of the packet before is a resend crossing our ack; confirm
                    // it again and otherwise ignore it.
                    is_last
                }
            };
            actions.push(confirm_xfer(id, seq));
            if done && let Some(x) = state.xfers.remove(&id) && x.kind == "mute-list" {
                let text = String::from_utf8_lossy(&x.data).to_string();
                let entries = state.take_mute_list(&text);
                crate::dlog!("mute list: {} entry/entries", entries.len());
                // Only a resident's name is the name service's to tell.
                let ids: Vec<String> = entries
                    .iter()
                    .filter(|entry| inst_i64(entry, "type") == MUTE_TYPE_AGENT)
                    .map(|entry| inst_str(entry, "id"))
                    .collect();
                actions.push(Action::emit("mute-list", json!({ "entries": entries })));
                if !ids.is_empty() {
                    actions.push(Action::ResolveNames(ids));
                }
                // With the list in, stored messages can be asked for:
                // a blocked sender's are dropped on the way in.
                actions.extend(state.offline_messages_on_block_list(offline_messages()));
            }
        }

        // Transfer-channel status (covenant or script-source download). Only
        // 0 says the text is coming; with any other the sim has ended the
        // transfer, so say that it failed instead of hanging.
        "TransferInfo" => {
            let ti = block0(decoded, "TransferInfo").cloned().unwrap_or(Value::Null);
            if inst_i64(&ti, "Status") != 0 {
                actions.extend(fail_transfer(state, &inst_str(&ti, "TransferID")));
            }
        }

        // The sim takes a download back before it is whole.
        "TransferAbort" => {
            let ti = block0(decoded, "TransferInfo").cloned().unwrap_or(Value::Null);
            actions.extend(fail_transfer(state, &inst_str(&ti, "TransferID")));
        }

        // One packet of a transfer-channel download (covenant or script text).
        "TransferPacket" => {
            let td = block0(decoded, "TransferData").cloned().unwrap_or(Value::Null);
            let id = inst_str(&td, "TransferID");
            let covenant = state.covenant_xfer.as_ref().is_some_and(|(t, _)| same_uuid(t, &id));
            let parts = if covenant {
                state.covenant_xfer.as_mut().map(|(_, parts)| parts)
            } else {
                state.script_xfer.as_mut().filter(|x| same_uuid(&x.transfer_id, &id)).map(|x| &mut x.parts)
            };
            let Some(parts) = parts else {
                return actions;
            };
            let data = td
                .get("Data")
                .and_then(|v| v.as_str())
                .and_then(|s| B64.decode(s).ok())
                .unwrap_or_default();
            match parts.take(inst_i64(&td, "Packet"), inst_i64(&td, "Status"), data) {
                TransferStep::More => {}
                TransferStep::Failed => actions.extend(fail_transfer(state, &id)),
                TransferStep::Done(raw) if covenant => {
                    state.covenant_xfer = None;
                    actions.push(Action::emit(
                        "covenant-text",
                        json!({ "ok": true, "text": notecard_text(&raw) }),
                    ));
                }
                TransferStep::Done(raw) => {
                    if let Some(x) = state.script_xfer.take() {
                        if x.notecard {
                            actions.push(Action::emit(
                                "notecard-source",
                                json!({
                                    "ok": true,
                                    "itemId": x.item_id,
                                    "text": notecard_text(&raw),
                                    "hasEmbeds": notecard_embedded_count(&raw) > 0,
                                }),
                            ));
                        } else {
                            let text = String::from_utf8_lossy(&raw).trim_end_matches('\0').to_string();
                            actions.push(Action::emit(
                                "script-source",
                                json!({ "ok": true, "itemId": x.item_id, "text": text }),
                            ));
                        }
                    }
                }
            }
        }

        // The sim refused or dropped a transfer we asked for. Without this the
        // failure is invisible and a mute-list fetch just never finishes.
        "AbortXfer" => {
            let x = block0(decoded, "XferID").cloned().unwrap_or(Value::Null);
            let id: u64 = inst_str(&x, "ID").parse().unwrap_or(0);
            if let Some(x) = state.xfers.remove(&id) {
                crate::dlog!("xfer {id} ({}) aborted by sim, result {}", x.kind, inst_i64(block0(decoded, "XferID").unwrap_or(&Value::Null), "Result"));
                if x.kind == "mute-list" {
                    let mut failed = json!({ "entries": [] });
                    UiText::new("buddies.blockListRefused", json!({}))
                        .fields(&mut failed, "error");
                    actions.push(Action::emit("mute-list", failed));
                    // The list is not coming; the stored messages do not wait for it.
                    actions.extend(state.offline_messages_on_block_list(offline_messages()));
                }
            }
        }

        // A group's name, for a group we aren't in.
        "UUIDGroupNameReply" => {
            let mut groups = Vec::new();
            for inst in block_instances(decoded, "UUIDNameBlock") {
                let id = inst_str(inst, "ID");
                let name = inst_text(inst, "GroupName").trim().to_string();
                if !id.is_empty() && !is_zero_uuid(&id) && !name.is_empty() {
                    groups.push(json!({ "id": id, "name": name }));
                }
            }
            if !groups.is_empty() {
                actions.push(Action::emit("group-names", json!({ "groups": groups })));
            }
        }

        // A simulator alert, which we surface as a system chat line.
        // AgentAlertMessage carries the same AlertData.Message as AlertMessage
        // (agent-directed notices like "not allowed on this land").
        "AlertMessage" | "AgentAlertMessage" => {
            let raw = field_text(decoded, "AlertData", "Message").unwrap_or_default();
            let raw = raw.trim().to_string();
            // Modern sims name the notification in AlertInfo; older ones prefix
            // AlertData with "ALERT: "/"NOTIFY: ". Normalise both into an id.
            let info_id = block_instances(decoded, "AlertInfo")
                .first()
                .map(|i| inst_text(i, "Message"))
                .unwrap_or_default();
            let alert_id = if info_id.trim().is_empty() {
                raw.strip_prefix("ALERT: ")
                    .or_else(|| raw.strip_prefix("NOTIFY: "))
                    .unwrap_or("")
                    .trim()
                    .to_string()
            } else {
                info_id.trim().to_string()
            };
            // A region restart countdown. It deserves more than a chat line -
            // the UI raises a modal - so it gets its own event, with the chat
            // line kept as the record.
            if alert_id == "RegionRestartMinutes" || alert_id == "RegionRestartSeconds" {
                let extra = block_instances(decoded, "AlertInfo")
                    .first()
                    .map(|i| inst_text(i, "ExtraParams"))
                    .unwrap_or_default();
                let parsed = crate::codec::llsd::parse(&extra, "application/llsd+xml").unwrap_or(Value::Null);
                let n = as_i64(parsed.get(if alert_id == "RegionRestartMinutes" { "MINUTES" } else { "SECONDS" }));
                let seconds = if alert_id == "RegionRestartMinutes" { n * 60 } else { n };
                let region = parsed
                    .get("NAME")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&state.region_name)
                    .to_string();
                actions.extend(region_restart_warning(seconds, &region));
                return actions;
            }
            // The legacy wrapper for the same warning: a system message like
            // "/RESTART_X_MINUTES 5", still sent by older estate tools and
            // OpenSim grids.
            let legacy = raw.strip_prefix('/').unwrap_or(&raw);
            if let Some((scale, rest)) = legacy
                .strip_prefix("RESTART_X_MINUTES")
                .map(|r| (60, r))
                .or_else(|| legacy.strip_prefix("RESTART_X_SECONDS").map(|r| (1, r)))
            {
                let n: i64 = rest.split_whitespace().next().and_then(|t| t.parse().ok()).unwrap_or(0);
                actions.extend(region_restart_warning(n * scale, &state.region_name));
                return actions;
            }
            // A sit refusal while our request is in flight: stop pretending the
            // sit might still land, and tell the user why it didn't.
            let sit_reason = sit_failure_line(&alert_id);
            if state.sit_pending && let Some(reason) = &sit_reason {
                state.sit_pending = false;
                actions.push(Action::emit("sit-state", state.sit_not_done(reason)));
            }
            // Prefer the friendly wording for ids we know; otherwise show the raw
            // text (when there is any - AlertInfo-only alerts used to vanish here).
            match sit_reason {
                Some(line) => actions.push(system_line(line)),
                None if !raw.is_empty() => actions.push(system_chat(&raw)),
                None => {}
            }
        }

        // Our own animation state, echoed back by the sim. When it starts a
        // transient locomotion clip (landing, standing up) it waits for the
        // owning viewer to report the clip finished; we have no renderer, so we
        // wait roughly a clip length and reply. See Action::FinishAnim.
        "AvatarAnimation" => {
            let sender = inst_str(block0(decoded, "Sender").unwrap_or(&Value::Null), "ID");
            if !same_uuid(&sender, &state.agent_id) {
                return actions;
            }
            let transient = block_instances(decoded, "AnimationList").iter().any(|a| {
                let id = inst_str(a, "AnimID").to_ascii_lowercase();
                TRANSIENT_ANIMS.contains(&id.as_str())
            });
            if transient {
                actions.push(Action::FinishAnim { delay_ms: 1000 });
            }
        }

        // Nearby-avatar positions for the radar, plus our own coarse position.
        "CoarseLocationUpdate" => {
            let locs = block_instances(decoded, "Location");
            let agents = block_instances(decoded, "AgentData");
            let you = as_i64(field(decoded, "Index", "You"));
            // Coarse Z is a byte * 4, capped at 1020. 0 and 255 mean unknown Z.
            let loc_pos = |i: usize| -> Option<(f64, f64, f64, bool)> {
                locs.get(i).map(|l| {
                    let rz = inst_i64(l, "Z");
                    let unknown_z = rz == 0 || rz == 255;
                    let z = rz as f64 * 4.0;
                    (
                        inst_i64(l, "X") as f64,
                        inst_i64(l, "Y") as f64,
                        z,
                        unknown_z,
                    )
                })
            };
            let self_pos = if you >= 0 {
                loc_pos(you as usize).and_then(|(x, y, z, unknown_z)| {
                    if unknown_z {
                        state.last_pos.map(|p| [x, y, p[2]])
                    } else {
                        Some([x, y, z])
                    }
                })
            } else {
                None
            };
            if let Some(sp) = self_pos {
                // Coarse self-positions are only a fallback
                let garbage = sp[0] == 0.0 && sp[1] == 0.0;
                let far = state
                    .last_pos
                    .is_some_and(|p| (p[0] - sp[0]).hypot(p[1] - sp[1]) > 100.0);
                // One far tick is radar noise. The SAME far spot on two ticks
                // running means last_pos is the stale side (e.g. poisoned by a
                // mis-framed update), and the radar is the only signal left
                // that can re-anchor a stationary avatar - take the repair.
                let confirmed_repair = far
                    && !garbage
                    && state
                        .coarse_repair
                        .is_some_and(|c| (c[0] - sp[0]).hypot(c[1] - sp[1]) < 8.0);
                state.coarse_repair = if far && !confirmed_repair && !garbage {
                    Some([sp[0], sp[1]])
                } else {
                    None
                };
                let wild_jump = far && !confirmed_repair;
                let moved = state
                    .last_pos
                    .is_none_or(|p| (p[0] - sp[0]).abs() > 0.25 || (p[1] - sp[1]).abs() > 0.25 || (p[2] - sp[2]).abs() > 0.25);
                if !garbage && !wild_jump && moved {
                    state.last_pos = Some(sp);
                    actions.push(Action::emit(
                        "position",
                        json!({
                            "position": { "x": sp[0], "y": sp[1], "z": sp[2] },
                            "region": region_obj(state),
                            "source": "coarse",
                        }),
                    ));
                }
            }
            let sp = self_pos.unwrap_or([128.0, 128.0, 25.0]);
            let mut entries = Vec::new();
            let mut resolve = Vec::new();
            for (i, inst) in agents.iter().enumerate() {
                if you >= 0 && i == you as usize {
                    continue;
                }
                let id = inst_str(inst, "AgentID");
                if id.is_empty()
                    || same_uuid(&id, &state.agent_id)
                    || same_uuid(&id, "00000000-0000-0000-0000-000000000000")
                {
                    continue;
                }
                let (x, y, z, unknown) = loc_pos(i).unwrap_or((0.0, 0.0, 0.0, true));
                let coarse_z = if unknown {
                    state
                        .last_pos
                        .map(|p| p[2] as f32)
                        .unwrap_or(25.0)
                } else {
                    z as f32
                };
                state
                    .objects
                    .note_coarse_agent(&id, [x as f32, y as f32, coarse_z]);
                let range = if unknown {
                    (x - sp[0]).hypot(y - sp[1]).round()
                } else {
                    (((x - sp[0]).powi(2) + (y - sp[1]).powi(2) + (z - sp[2]).powi(2)).sqrt()).round()
                };
                let name = state.cached_name(&id).unwrap_or("").to_string();
                if name.is_empty() {
                    resolve.push(id.clone());
                }
                entries.push(json!({
                    "id": id, "name": name, "pos": { "x": x, "y": y, "z": z },
                    "range": range, "unknownZ": unknown, "age": "?", "status": "",
                    "region": state.region_name,
                }));
            }
            // The range reports ride behind the list they describe.
            let reports = radar_range_reports(state, &entries, radar_alerts(), radar_range_m());
            actions.push(Action::emit("radar-update", json!(entries)));
            if !resolve.is_empty() {
                actions.push(Action::ResolveNames(resolve));
            }
            actions.extend(reports);
        }

        // Full parcel data for the parcel the agent is standing on.
        "ParcelProperties" => {
            let pd = block0(decoded, "ParcelData").cloned().unwrap_or(Value::Null);
            if inst_i64(&pd, "RequestResult") == -1 {
                return actions; // the sim has no parcel data here
            }
            let seq = inst_i64(&pd, "SequenceID");
            let aabb = Some((
                {
                    let (x, y, z) = vec3(pd.get("AABBMin"));
                    [x, y, z]
                },
                {
                    let (x, y, z) = vec3(pd.get("AABBMax"));
                    [x, y, z]
                },
            ));
            if !parcel_fresh(state, seq, aabb) {
                return actions;
            }
            let flags = inst_i64(&pd, "ParcelFlags") as u32;
            let has = |b: u32| flags & b != 0;
            let bonus = {
                let b = as_f64(pd.get("ParcelPrimBonus"));
                if b > 0.0 { b } else { 1.0 }
            };
            let used = inst_i64(&pd, "OwnerPrims") + inst_i64(&pd, "GroupPrims")
                + inst_i64(&pd, "OtherPrims") + inst_i64(&pd, "SelectedPrims");
            let capacity = (inst_i64(&pd, "MaxPrims") as f64 * bonus).round() as i64;
            let owner_id = inst_str(&pd, "OwnerID");
            let group_id = inst_str(&pd, "GroupID");
            let snapshot = inst_str(&pd, "SnapshotID");
            let (ux, uy, uz) = vec3(pd.get("UserLocation"));
            let (lx, ly, lz) = vec3(pd.get("UserLookAt"));
            // Landing heading in degrees (0-360), derived from the look-at vector for
            // the About Land Options tab; 0 when no landing direction is set.
            let landing_heading = if lx == 0.0 && ly == 0.0 {
                0.0
            } else {
                (ly.atan2(lx).to_degrees() + 360.0) % 360.0
            };
            let access = if has(pflag::ACCESS_LIST) { 1 } else if has(pflag::ACCESS_GROUP) { 2 } else { 0 };
            let is_group_owned = pd.get("IsGroupOwned").and_then(|v| v.as_bool()).unwrap_or(false);
            // Editable if you own it, or, for group land, if you belong to the owning
            // group. The sim enforces the actual land powers, and our update just
            // round-trips the current data, so a rejected attempt changes nothing.
            const GOVERNOR_LINDEN: &str = "3d6181b0-6a4b-97ef-18d8-722652995cf1";
            // GP_LAND_CHANGE_IDENTITY is the group power that lets you edit a
            // parcel's identity/options in About Land.
            const GP_LAND_CHANGE_IDENTITY: u64 = 1 << 18;
            let can_edit = if owner_id.is_empty() || same_uuid(&owner_id, GOVERNOR_LINDEN) {
                false
            } else if is_group_owned {
                state
                    .group_powers
                    .get(&owner_id.to_lowercase())
                    .is_some_and(|p| p & GP_LAND_CHANGE_IDENTITY != 0)
            } else {
                same_uuid(&owner_id, &state.agent_id)
            };
            let snapshot_url = if is_zero_uuid(&snapshot) {
                String::new()
            } else {
                format!("https://secondlife.com/app/image/{snapshot}/256")
            };
            let payload = json!({
                    "localId": inst_i64(&pd, "LocalID"),
                    "name": inst_text(&pd, "Name"),
                    "desc": inst_text(&pd, "Desc"),
                    "area": inst_i64(&pd, "Area"),
                    "primsUsed": used,
                    "primsTotal": if capacity > 0 { capacity } else { inst_i64(&pd, "MaxPrims") },
                    "parcelPrimBonus": bonus,
                    "ownerPrims": inst_i64(&pd, "OwnerPrims"),
                    "groupPrims": inst_i64(&pd, "GroupPrims"),
                    "otherPrims": inst_i64(&pd, "OtherPrims"),
                    "simWideTotalPrims": inst_i64(&pd, "SimWideTotalPrims"),
                    "simWideMaxPrims": inst_i64(&pd, "SimWideMaxPrims"),
                    "ownerId": owner_id,
                    "ownerName": state.cached_name(&inst_str(&pd, "OwnerID")).unwrap_or("").to_string(),
                    "isGroupOwned": is_group_owned,
                    "groupId": group_id,
                    "groupName": group_name_of(state, &group_id),
                    "parcelFlags": flags,
                    "access": access,
                    "pushRestricted": has(pflag::RESTRICT_PUSH),
                    "allowBuild": has(pflag::CREATE_OBJECTS) || has(pflag::CREATE_GROUP_OBJ),
                    "allowBuildEveryone": has(pflag::CREATE_OBJECTS),
                    "allowBuildGroup": has(pflag::CREATE_GROUP_OBJ),
                    "allowScripts": has(pflag::OTHER_SCRIPTS) || has(pflag::GROUP_SCRIPTS),
                    "allowScriptsEveryone": has(pflag::OTHER_SCRIPTS),
                    "allowScriptsGroup": has(pflag::GROUP_SCRIPTS),
                    "allowFly": has(pflag::FLY),
                    "allowTerraform": has(pflag::TERRAFORM),
                    "safeEnvironment": !has(pflag::DAMAGE),
                    "soundLocal": has(pflag::SOUND_LOCAL),
                    "allowVoice": has(pflag::VOICE),
                    "showInSearch": has(pflag::SHOW_DIR),
                    "sellPasses": has(pflag::PASS_LIST),
                    "allowObjectEntryAll": has(pflag::ALL_OBJECT_ENTRY),
                    "allowObjectEntryGroup": has(pflag::GROUP_OBJECT_ENTRY),
                    "allowDeedToGroup": has(pflag::ALLOW_DEED_TO_GROUP),
                    "denyAnonymous": has(pflag::DENY_ANONYMOUS),
                    "denyAgeUnverified": has(pflag::DENY_AGEUNVERIFIED),
                    "useAccessGroup": has(pflag::ACCESS_GROUP),
                    "useAccessList": has(pflag::ACCESS_LIST),
                    "forSale": has(pflag::FOR_SALE),
                    "sellWithObjects": has(pflag::SELL_PARCEL_OBJECTS),
                    "auctionId": inst_i64(&pd, "AuctionID"),
                    "status": inst_i64(&pd, "Status"),
                    "musicUrl": inst_text(&pd, "MusicURL"),
                    "mediaUrl": inst_text(&pd, "MediaURL"),
                    "mediaId": inst_str(&pd, "MediaID"),
                    "mediaAutoScale": inst_i64(&pd, "MediaAutoScale"),
                    "mediaType": field_text(decoded, "MediaData", "MediaType").unwrap_or_default(),
                    "mediaDesc": field_text(decoded, "MediaData", "MediaDesc").unwrap_or_default(),
                    // The rest of the Media 2.0 set, plus the avatar
                    // visibility/sound trio. None of these can be edited over
                    // UDP, but the capability save replaces the parcel
                    // wholesale, so they have to round-trip or they'd be lost.
                    "mediaWidth": as_i64(field(decoded, "MediaData", "MediaWidth")),
                    "mediaHeight": as_i64(field(decoded, "MediaData", "MediaHeight")),
                    "mediaLoop": as_i64(field(decoded, "MediaData", "MediaLoop")),
                    "mediaCurrentUrl": field_text(decoded, "MediaLinkSharing", "MediaCurrentURL").unwrap_or_default(),
                    "mediaAllowNavigate": truthy(field(decoded, "MediaLinkSharing", "MediaAllowNavigate")),
                    "mediaPreventCameraZoom": truthy(field(decoded, "MediaLinkSharing", "MediaPreventCameraZoom")),
                    "mediaUrlTimeout": as_f64(field(decoded, "MediaLinkSharing", "MediaURLTimeout")),
                    "seeAvs": parcel_bool_or_allowed(pd.get("SeeAVs")),
                    "anyAvSounds": parcel_bool_or_allowed(pd.get("AnyAVSounds")),
                    "groupAvSounds": parcel_bool_or_allowed(pd.get("GroupAVSounds")),
                    "obscureMoap": as_i64(field(decoded, "ParcelExtendedFlags", "Flags")) != 0,
                    "maturePublish": has(pflag::MATURE_PUBLISH),
                    "voiceUseEstate": has(pflag::USE_ESTATE_VOICE_CHAN),
                    // Only the capability save can write the avatar
                    // visibility/sound trio, so the UI greys them out where the
                    // region offers no capability rather than pretending.
                    "canEditCapFields": state.caps.contains_key("ParcelPropertiesUpdate"),
                    "salePrice": inst_i64(&pd, "SalePrice"),
                    "passPrice": inst_i64(&pd, "PassPrice"),
                    "passHours": as_f64(pd.get("PassHours")),
                    "category": inst_i64(&pd, "Category"),
                    "authBuyerId": inst_str(&pd, "AuthBuyerID"),
                    "snapshotId": snapshot,
                    "snapshotUrl": snapshot_url,
                    "landingPoint": { "x": ux.round(), "y": uy.round(), "z": uz.round() },
                    "landingHeading": landing_heading.round(),
                    // Exact vectors for the save round-trip; the rounded
                    // landingPoint/heading above are display-only. Rebuilding
                    // them from the rounded forms drifted the landing point by
                    // up to half a metre per save.
                    "userLocation": { "x": ux, "y": uy, "z": uz },
                    "userLookAt": { "x": lx, "y": ly, "z": lz },
                    "landingType": inst_i64(&pd, "LandingType"),
                    "claimDate": inst_i64(&pd, "ClaimDate"),
                    "otherCleanTime": inst_i64(&pd, "OtherCleanTime"),
                    // A LocalID is only unique per region; the save checks this
                    // so a pre-teleport baseline can't edit a same-id stranger.
                    "regionId": state.parcel_region(),
                    "canEdit": can_edit,
                    "source": "udp",
                    "stub": false,
            });
            actions.extend(emit_parcel_deduped(state, payload));
        }

        // The own id and the traffic of a parcel (see `sl_request_parcel_dwell`).
        // They are taken for the parcel stood on only - an answer that was on
        // its way while the avatar walked on is about the parcel left - and
        // then the parcel is said again, with them in it.
        "ParcelDwellReply" => {
            let d = block0(decoded, "Data").cloned().unwrap_or(Value::Null);
            let local_id = inst_i64(&d, "LocalID");
            let stood_on = state.parcel_snapshot.as_ref().map(|p| p.local_id);
            if local_id > 0 && stood_on == Some(local_id) {
                let parcel_id = inst_str(&d, "ParcelID");
                state.parcel_dwell = Some(ParcelDwell {
                    local_id,
                    parcel_id: if is_zero_uuid(&parcel_id) { String::new() } else { parcel_id },
                    dwell: as_f64(d.get("Dwell")),
                });
                if let Some(payload) = state.parcel_payload.take() {
                    actions.extend(emit_parcel_deduped(state, payload));
                }
            }
        }

        // The estate covenant header. The covenant text itself is a notecard
        // asset; the IO layer fetches it through the asset cap when the id is
        // set (see caps::fetch_covenant_text).
        "EstateCovenantReply" => {
            let d = block0(decoded, "Data").cloned().unwrap_or(Value::Null);
            actions.push(Action::emit(
                "covenant",
                json!({
                    "covenantId": inst_str(&d, "CovenantID"),
                    "timestamp": inst_i64(&d, "CovenantTimestamp"),
                    "estateName": inst_text(&d, "EstateName"),
                    "estateOwnerId": inst_str(&d, "EstateOwnerID"),
                }),
            ));
            let owner = inst_str(&d, "EstateOwnerID");
            if !owner.is_empty() && !is_zero_uuid(&owner) {
                actions.push(Action::ResolveNames(vec![owner]));
            }
        }

        // One page of a parcel's access or ban list. Pages accumulate per
        // (parcel, list) until the UI asks for the collected set - large lists
        // span several packets with the same SequenceID.
        "ParcelAccessListReply" => {
            let d = block0(decoded, "Data").cloned().unwrap_or(Value::Null);
            let local_id = inst_i64(&d, "LocalID");
            let flags = inst_i64(&d, "Flags") as u32;
            let mut ids = Vec::new();
            let entries: Vec<Value> = block_instances(decoded, "List")
                .iter()
                .filter_map(|e| {
                    let id = inst_str(e, "ID");
                    if id.is_empty() || is_zero_uuid(&id) {
                        return None;
                    }
                    ids.push(id.clone());
                    Some(json!({ "id": id, "time": inst_i64(e, "Time") }))
                })
                .collect();
            let list = state.access_lists.entry((local_id, flags)).or_default();
            for e in entries {
                if !list.iter().any(|x| x.get("id") == e.get("id")) {
                    list.push(e);
                }
            }
            actions.push(Action::emit(
                "parcel-access",
                json!({ "localId": local_id, "flags": flags, "entries": state.access_lists[&(local_id, flags)].clone() }),
            ));
            if !ids.is_empty() {
                actions.push(Action::ResolveNames(ids));
            }
        }

        // Who owns how many prims on the parcel (the Objects tab's owner list).
        "ParcelObjectOwnersReply" => {
            let mut ids = Vec::new();
            let owners: Vec<Value> = block_instances(decoded, "Data")
                .iter()
                .filter_map(|o| {
                    let id = inst_str(o, "OwnerID");
                    if id.is_empty() || is_zero_uuid(&id) {
                        return None;
                    }
                    ids.push(id.clone());
                    Some(json!({
                        "id": id,
                        "isGroup": o.get("IsGroupOwned").and_then(|v| v.as_bool()).unwrap_or(false),
                        "count": inst_i64(o, "Count"),
                        "online": o.get("OnlineStatus").and_then(|v| v.as_bool()).unwrap_or(false),
                    }))
                })
                .collect();
            actions.push(Action::emit("parcel-object-owners", json!({ "owners": owners })));
            if !ids.is_empty() {
                actions.push(Action::ResolveNames(ids));
            }
        }

        // Map region blocks: region names plus per-tile agent counts.
        "MapBlockReply" => {
            let mut out = Vec::new();
            for d in block_instances(decoded, "Data") {
                out.push(json!({
                    "gridX": inst_i64(d, "X"),
                    "gridY": inst_i64(d, "Y"),
                    "name": inst_text(d, "Name"),
                    "access": inst_i64(d, "Access"),
                    "regionFlags": inst_i64(d, "RegionFlags"),
                    "agents": inst_i64(d, "Agents"),
                }));
            }
            if !out.is_empty() {
                // Diagnostic for stale or wrong map region names after a teleport:
                // log the grid coords and names the sim actually returned, so we can
                // tell whether the block coords or the names are the ones that are off.
                crate::dlog!(
                    "MapBlockReply: {} region(s), sample=[{}]",
                    out.len(),
                    out.iter().take(5).map(|b| format!("({},{})='{}' acc={}",
                        b["gridX"].as_i64().unwrap_or(-1), b["gridY"].as_i64().unwrap_or(-1),
                        b["name"].as_str().unwrap_or(""), b["access"].as_i64().unwrap_or(-1)))
                        .collect::<Vec<_>>().join(", ")
                );
                for b in &out {
                    if b["agents"].as_i64().unwrap_or(0) > 0 {
                        actions.push(Action::emit(
                            "map-agents",
                            json!({ "gridX": b["gridX"], "gridY": b["gridY"], "agents": b["agents"] }),
                        ));
                    }
                }
                actions.push(Action::emit("map-blocks", json!(out)));
            }
        }

        // Per-region live agent counts, from the map's periodic refresh. ItemType 6
        // is MAP_ITEM_AGENT_LOCATIONS; each Data block is a cluster at global X/Y
        // holding `Extra` agents. Sum them per region (gridX = X/256) and emit
        // map-agents in the same shape MapBlockReply uses.
        "MapItemReply" => {
            if as_i64(field(decoded, "RequestData", "ItemType")) == 6 {
                let mut counts: HashMap<(i64, i64), i64> = HashMap::new();
                for d in block_instances(decoded, "Data") {
                    let x = inst_i64(d, "X");
                    let y = inst_i64(d, "Y");
                    if x == 0 && y == 0 {
                        continue;
                    }
                    let extra = inst_i64(d, "Extra");
                    *counts.entry((x / 256, y / 256)).or_insert(0) += if extra > 0 { extra } else { 1 };
                }
                for ((gx, gy), agents) in counts {
                    actions.push(Action::emit(
                        "map-agents",
                        json!({ "gridX": gx, "gridY": gy, "agents": agents }),
                    ));
                }
            }
        }

        // A script dialog prompt. We surface it for the user and NEVER auto-answer it.
        "ScriptDialog" => {
            let object_id = inst_str(block0(decoded, "Data").unwrap_or(&Value::Null), "ObjectID");
            let object_name = field_text(decoded, "Data", "ObjectName").unwrap_or_default();
            let message = field_text(decoded, "Data", "Message").unwrap_or_default();
            let owner_first = field_text(decoded, "Data", "FirstName").unwrap_or_default();
            let owner_last = field_text(decoded, "Data", "LastName").unwrap_or_default();
            let owner_id = inst_str(block0(decoded, "OwnerData").unwrap_or(&Value::Null), "OwnerID");
            if state.is_muted(&object_id) || state.is_muted(&owner_id) {
                return actions;
            }
            let is_group = owner_first.trim().is_empty() && !owner_last.trim().is_empty();
            let owner_name = resident_name(&owner_first, &owner_last);
            let channel = inst_i64(block0(decoded, "Data").unwrap_or(&Value::Null), "ChatChannel");
            let buttons: Vec<String> = block_instances(decoded, "Buttons")
                .iter()
                .map(|b| inst_text(b, "ButtonLabel"))
                .filter(|s| !s.is_empty())
                .collect();
            // llTextBox() arrives as a ScriptDialog whose single button label is a
            // sentinel, so render it as a free-text input rather than a literal button.
            const TEXTBOX_MAGIC_TOKEN: &str = "!!llTextBox!!";
            let is_text_box = buttons.len() == 1 && buttons[0] == TEXTBOX_MAGIC_TOKEN;
            let buttons = if is_text_box { Vec::new() } else { buttons };
            let (name, unnamed) = name_or_stand_in(object_name, object_default_name);
            if !owner_id.is_empty() && !is_zero_uuid(&owner_id) && !is_group {
                actions.push(Action::ResolveNames(vec![owner_id.clone()]));
            }
            let silent = message.trim().is_empty();
            let mut payload = json!({
                "kind": "script-dialog", "fromId": object_id, "fromName": name,
                "text": message.clone(),
                "type": "script", "source": "script", "channel": channel,
                "dialog": {
                    "objectId": object_id, "objectName": name,
                    "ownerId": if is_zero_uuid(&owner_id) { String::new() } else { owner_id },
                    "ownerName": owner_name, "isGroup": is_group,
                    "message": message, "chatChannel": channel, "buttons": buttons,
                    "isTextBox": is_text_box, "resolved": false, "response": "",
                }
            });
            if silent {
                UiText::new("events.noMessage", json!({})).fields(&mut payload, "text");
            }
            mark_stand_in(&mut payload, &unnamed, &["fromName", "dialog.objectName"]);
            actions.push(Action::emit("event", payload));
        }

        // A script permission request. We surface it for the user and NEVER auto-answer it.
        "ScriptQuestion" => {
            let d = block0(decoded, "Data").cloned().unwrap_or(Value::Null);
            let task_id = inst_str(&d, "TaskID");
            let item_id = inst_str(&d, "ItemID");
            if task_id.is_empty() || item_id.is_empty() || state.is_muted(&task_id) {
                return actions;
            }
            // The card asks for what it can name, and so that is all it can
            // grant. A request for nothing known is not shown at all.
            let questions = grantable_script_permissions(inst_i64(&d, "Questions")) as u32;
            if questions == 0 {
                return actions;
            }
            // A script that keeps asking gets one card, not one per request.
            if state.is_duplicate_im(&format!("script-question\0{task_id}\0{item_id}\0{questions}")) {
                return actions;
            }
            let (name, unnamed) = name_or_stand_in(inst_text(&d, "ObjectName"), object_default_name);
            let (lines, caution) = describe_script_permissions(questions);
            // The card lists the permissions from `lines`, each a keyed line;
            // `text` is the headline the event list and previews show.
            let lines: Vec<Value> = lines.iter().map(UiText::value).collect();
            let mut payload = json!({
                "kind": "script-permission", "fromId": task_id, "fromName": name,
                "type": "script", "source": "script", "channel": 0,
                "permission": {
                    "taskId": task_id, "itemId": item_id, "objectName": name,
                    "objectOwner": inst_text(&d, "ObjectOwner"), "questions": questions,
                    "lines": lines, "hasCaution": caution, "resolved": false, "response": "",
                }
            });
            UiText::new("events.permissionRequest", json!({})).fields(&mut payload, "text");
            mark_stand_in(&mut payload, &unnamed, &["fromName", "permission.objectName"]);
            actions.push(Action::emit("event", payload));
        }

        // An object wants to open a URL, so we surface it as an interactive prompt.
        "LoadURL" => {
            let d = block0(decoded, "Data").cloned().unwrap_or(Value::Null);
            let url = inst_text(&d, "URL");
            if url.trim().is_empty() {
                return actions;
            }
            let owner_id = inst_str(&d, "OwnerID");
            let wire_name = inst_text(&d, "ObjectName");
            if state.is_muted(&inst_str(&d, "ObjectID"))
                || state.is_muted(&owner_id)
                || state.is_muted_name(&wire_name)
            {
                return actions;
            }
            let (object_name, unnamed) = name_or_stand_in(wire_name, object_default_name);
            let message = inst_text(&d, "Message");
            // A group that owns the object is named as a group: looked up
            // among residents it has no name, and the card would wait for
            // one for good.
            let owner_is_group = d.get("OwnerIsGroup").and_then(|v| v.as_bool()).unwrap_or(false);
            let has_owner = !owner_id.is_empty() && !is_zero_uuid(&owner_id);
            let owner_name = if owner_is_group {
                let name = group_name_of(state, &owner_id);
                if name.is_empty() && has_owner {
                    actions.push(Action::send(
                        "UUIDGroupNameRequest",
                        json!({ "UUIDNameBlock": [{ "ID": &owner_id }] }),
                        false,
                    ));
                }
                name
            } else {
                if has_owner {
                    actions.push(Action::ResolveNames(vec![owner_id.clone()]));
                }
                state.cached_name(&owner_id).unwrap_or("").to_string()
            };
            let silent = message.trim().is_empty();
            let mut payload = json!({
                "kind": "interactive-prompt", "fromId": inst_str(&d, "ObjectID"),
                "fromName": object_name, "text": message.clone(), "type": "script", "source": "script", "channel": 0,
                "prompt": {
                    "type": "load-url", "objectName": object_name, "ownerId": owner_id,
                    "ownerName": owner_name, "ownerIsGroup": owner_is_group,
                    "message": message, "url": &url, "resolved": false, "response": "",
                }
            });
            if silent {
                UiText::new("events.openUrlPrompt", json!({ "url": url })).fields(&mut payload, "text");
            }
            mark_stand_in(&mut payload, &unnamed, &["fromName", "prompt.objectName"]);
            actions.push(Action::emit("event", payload));
        }

        // The group's active-title choices, which feed the title dropdown.
        "GroupTitlesReply" => {
            let group_id = inst_str(block0(decoded, "AgentData").unwrap_or(&Value::Null), "GroupID");
            if is_zero_uuid(&group_id) {
                return actions;
            }
            // Keep every title the agent may wear, blanks included - a group's
            // default/Everyone title is often empty, and the UI shows a "(no title)"
            // placeholder for those. Dropping the empties hid the default title from
            // the picker.
            let mut titles: Vec<Value> = block_instances(decoded, "GroupData")
                .iter()
                .map(|g| {
                    json!({
                        "title": inst_text(g, "Title"),
                        "roleId": inst_str(g, "RoleID"),
                        "selected": g.get("Selected").and_then(|v| v.as_bool()).unwrap_or(false),
                    })
                })
                .collect();
            // Sort alphabetically, case-insensitive, with the blank/default title first.
            titles.sort_by(|a, b| {
                let ta = a.get("title").and_then(|v| v.as_str()).unwrap_or("");
                let tb = b.get("title").and_then(|v| v.as_str()).unwrap_or("");
                (!ta.is_empty(), ta.to_lowercase()).cmp(&(!tb.is_empty(), tb.to_lowercase()))
            });
            actions.push(Action::emit(
                "group-titles",
                json!({
                    "groupId": group_id,
                    "requestId": inst_str(block0(decoded, "AgentData").unwrap_or(&Value::Null), "RequestID"),
                    "titles": titles,
                }),
            ));
        }

        // A page of a group's past notices, for the group profile's Notices
        // tab. The group server may answer one request with several pages
        // (the UI merges them by id), and says "no notices" with a single
        // all-zero NoticeID row, which is dropped here.
        "GroupNoticesListReply" => {
            let group_id = inst_str(block0(decoded, "AgentData").unwrap_or(&Value::Null), "GroupID");
            if is_zero_uuid(&group_id) {
                return actions;
            }
            let notices: Vec<Value> = block_instances(decoded, "Data")
                .iter()
                .filter(|d| !is_zero_uuid(&inst_str(d, "NoticeID")))
                .map(|d| {
                    json!({
                        "id": inst_str(d, "NoticeID").to_ascii_lowercase(),
                        // Seconds on the wire; the frontend works in milliseconds.
                        "timestamp": inst_i64(d, "Timestamp") * 1000,
                        "fromName": inst_text(d, "FromName"),
                        "subject": inst_text(d, "Subject"),
                        "hasAttachment": truthy(d.get("HasAttachment")),
                        "assetType": inst_i64(d, "AssetType"),
                    })
                })
                .collect();
            actions.push(Action::emit(
                "group-notices",
                json!({ "groupId": group_id.to_ascii_lowercase(), "notices": notices }),
            ));
        }

        // Results of joining or leaving a group.
        "JoinGroupReply" | "LeaveGroupReply" => {
            let g = block0(decoded, "GroupData").cloned().unwrap_or(Value::Null);
            let success = g.get("Success").and_then(|v| v.as_bool()).unwrap_or(false);
            actions.push(Action::emit(
                "group-action",
                json!({
                    "groupId": inst_str(&g, "GroupID"),
                    "action": if name == "JoinGroupReply" { "join" } else { "leave" },
                    "success": success,
                }),
            ));
            if success && !state.agent_id.is_empty() {
                actions.push(Action::send(
                    "AgentDataUpdateRequest",
                    json!({
                        "AgentData": [{ "AgentID": state.agent_id, "SessionID": state.session_uuid }],
                    }),
                    true,
                ));
            }
        }

        // Our own group membership (this also arrives via HTTP trusted-message).
        "AgentGroupDataUpdate" => {
            let agent = inst_str(block0(decoded, "AgentData").unwrap_or(&Value::Null), "AgentID");
            if !agent.is_empty() && !same_uuid(&agent, &state.agent_id) {
                return actions; // this update isn't about us
            }
            let incoming: Vec<Value> = block_instances(decoded, "GroupData")
                .iter()
                .filter_map(|g| {
                    let id = inst_str(g, "GroupID");
                    if is_zero_uuid(&id) {
                        return None;
                    }
                    Some(json!({
                        "id": id, "name": inst_text(g, "GroupName"),
                        "insigniaId": inst_str(g, "GroupInsigniaID"),
                        "powers": inst_str(g, "GroupPowers"),
                        "acceptNotices": g.get("AcceptNotices").and_then(|v| v.as_bool()).unwrap_or(false),
                        "contribution": inst_i64(g, "Contribution"),
                    }))
                })
                .collect();
            let groups = merge_group_data(state, incoming);
            actions.push(Action::emit("group-membership", json!({ "groups": groups })));
        }

        // Nearby objects. Tracked from login onward rather than when the tab opens: the
        // sim describes a region's contents on arrival and never again, so a list built
        // on demand would find nothing. Listening costs the sim nothing - it sends these
        // whether we read them or not - and only one region's worth is ever held.
        "ObjectUpdateCompressed" => {
            for inst in block_instances(decoded, "ObjectData") {
                let blob = match B64.decode(inst_str(inst, "Data")) {
                    Ok(b) => b,
                    Err(_) => continue,
                };
                if let Some((mut row, has_parent)) = crate::bridge::objects::decode_compressed(&blob) {
                    // UpdateFlags rides on the message block, not inside the blob.
                    row.flags = inst_i64(inst, "UpdateFlags") as u32;
                    let local_id = row.local_id;
                    state.objects.upsert_compressed(row, has_parent);
                    // What is worn names the inventory item it was put on from.
                    let item = crate::bridge::objects::compressed_name_values(&blob)
                        .and_then(|lines| crate::bridge::objects::attach_item_of(&lines));
                    state.objects.note_worn_item(local_id, item);
                } else if !blob.is_empty() {
                    crate::dlog!(
                        "ObjectUpdateCompressed: decode failed ({} bytes)",
                        blob.len()
                    );
                }
            }
        }

        // The uncompressed form. Rarer than the compressed one, but a linkset's root
        // often arrives this way - and it's the only place our OWN avatar is described.
        "ObjectUpdate" => {
            use crate::bridge::objects::{ObjectRow, PCODE_AVATAR, PCODE_PRIM};
            for inst in block_instances(decoded, "ObjectData") {
                let full_id = inst_str(inst, "FullID");
                // Our own avatar is one whatever the block calls it, and is
                // followed before anything else looks at it.
                let own = !state.agent_id.is_empty() && same_uuid(&full_id, &state.agent_id);
                let pcode = if own { PCODE_AVATAR } else { inst_i64(inst, "PCode") as u8 };
                if own {
                    actions.extend(track_self(state, inst));
                } else if pcode != PCODE_AVATAR && pcode != PCODE_PRIM {
                    continue;
                }
                let local_id = inst_i64(inst, "ID") as u32;
                let parent_id = inst_i64(inst, "ParentID") as u32;
                let flags = inst_i64(inst, "UpdateFlags") as u32;
                let click_action = inst_i64(inst, "ClickAction") as u8;
                let attachment_state = inst_i64(inst, "State") as u8;
                let blob = B64.decode(inst_str(inst, "ObjectData")).unwrap_or_default();
                if let Some(pos) = crate::bridge::objects::position_from_object_data(&blob) {
                    let rot = crate::bridge::objects::rotation_from_object_data(&blob)
                        .map(crate::bridge::objects::pack_rot)
                        .unwrap_or_default();
                    state.objects.upsert(ObjectRow {
                        local_id,
                        full_id: crate::bridge::objects::id_bytes(&full_id),
                        parent_id,
                        pcode,
                        pos,
                        rot,
                        flags,
                        click_action,
                        attachment_state,
                        ..Default::default()
                    });
                } else if pcode == PCODE_PRIM {
                    // A prim's update without a place still says what it is linked to.
                    state.objects.merge_partial(local_id, parent_id, flags, click_action, attachment_state);
                }
                // What is worn names the inventory item it was put on from.
                let item = crate::bridge::objects::attach_item_of(&inst_text(inst, "NameValue"));
                state.objects.note_worn_item(local_id, item);
            }
        }

        // Movement-only updates for objects we already know about (no parenting changes).
        "ImprovedTerseObjectUpdate" => {
            for inst in block_instances(decoded, "ObjectData") {
                let blob = match B64.decode(inst_str(inst, "Data")) {
                    Ok(b) => b,
                    Err(_) => continue,
                };
                if let Some((local_id, pos, rot)) = crate::bridge::objects::decode_terse_improved(&blob) {
                    state.objects.update_movement(local_id, pos, rot);
                    // A terse position is parent-frame but carries no parenting,
                    // so for OUR OWN avatar it's only trustworthy as a region
                    // position while we're verifiably standing. Across a sit
                    // boundary the row's parent can lag the sim by a packet,
                    // and a seat offset like (0,0,1) written into last_pos
                    // poisons everything anchored to it (parcel gating, list
                    // distances). Full self updates carry parent + position
                    // together and re-anchor us via track_self instead.
                    if state.objects.is_avatar_of(local_id, &state.agent_id)
                        && !state.sitting
                        && !state.sit_pending
                        && state.objects.parent_id_of(local_id) == Some(0)
                    {
                        actions.extend(sync_self_from_avatar_row(state));
                    }
                }
            }
        }

        // The sim's shorthand on region entry: "object N, checksum C"
        "ObjectUpdateCached" => {
            // EVERY id the sim lists, not a slice of them.
            const IDS_PER_REQUEST: usize = 200;
            let ids: Vec<u32> = block_instances(decoded, "ObjectData")
                .iter()
                .map(|inst| inst_i64(inst, "ID") as u32)
                .filter(|id| *id != 0)
                .collect();
            state.objects.note_cached_ids(ids.iter().copied());
            crate::dlog!(
                "ObjectUpdateCached: {} id(s), {} new",
                ids.len(),
                ids.iter().filter(|id| !state.objects.contains(**id)).count()
            );
            let unknown: Vec<u32> = ids.into_iter().filter(|id| !state.objects.contains(*id)).collect();
            if !unknown.is_empty() && !state.agent_id.is_empty() {
                for chunk in unknown.chunks(IDS_PER_REQUEST) {
                    let data: Vec<Value> = chunk
                        .iter()
                        .map(|id| json!({ "CacheMissType": 0, "ID": id }))
                        .collect();
                    actions.push(Action::send(
                        "RequestMultipleObjects",
                        json!({
                            "AgentData": [{ "AgentID": state.agent_id, "SessionID": state.session_uuid }],
                            "ObjectData": data,
                        }),
                        true,
                    ));
                }
            }
        }

        // Something was removed or moved out of range.
        "KillObject" => {
            let gone: Vec<u32> = block_instances(decoded, "ObjectData")
                .iter()
                .map(|inst| inst_i64(inst, "ID") as u32)
                .collect();
            state.objects.remove_all(&gone);
        }

        // What an object would like to be paid.
        "PayPriceReply" => {
            const PAY_PRICE_HIDE: i64 = -1;
            const PAY_PRICE_DEFAULT: i64 = -2;
            const MAX_PAY_BUTTONS: usize = 4;
            let d = block0(decoded, "ObjectData").cloned().unwrap_or(Value::Null);
            let raw = inst_i64(&d, "DefaultPayPrice");
            let hidden = raw == PAY_PRICE_HIDE;
            let suggested_default = if hidden || raw == PAY_PRICE_DEFAULT { 0 } else { raw.abs() };
            // The first four slots are the quick amounts; one that is not
            // above zero is a slot left empty.
            let buttons: Vec<i64> = block_instances(decoded, "ButtonData")
                .iter()
                .take(MAX_PAY_BUTTONS)
                .map(|b| inst_i64(b, "PayButton"))
                .filter(|v| *v > 0)
                .collect();
            actions.push(Action::emit(
                "pay-price",
                json!({
                    "id": inst_str(&d, "ObjectID"),
                    // 0 means "it didn't suggest one", not "free".
                    "defaultPrice": suggested_default,
                    "suggested": buttons,
                    // PAY_PRICE_HIDE takes away the amount box and nothing else:
                    // a vendor with a fixed price hides the box and keeps its
                    // quick amounts. Only with neither is there no way to pay.
                    "payable": !hidden || !buttons.is_empty(),
                    "allowCustom": !hidden,
                }),
            ));
        }

        // The fuller reply. It arrives for anything currently selected
        "ObjectProperties" => {
            let mut creators: Vec<String> = Vec::new();
            for d in block_instances(decoded, "ObjectData") {
                let id = inst_str(d, "ObjectID");
                if is_zero_uuid(&id) {
                    continue;
                }
                let creator = inst_str(d, "CreatorID");
                let owner = inst_str(d, "OwnerID");
                if !creator.is_empty() && !is_zero_uuid(&creator) && !creators.contains(&creator) {
                    creators.push(creator.clone());
                }
                state.objects.set_props(
                    &id,
                    &inst_text(d, "Name"),
                    &owner,
                    &creator,
                    inst_i64(d, "SalePrice"),
                    inst_i64(d, "SaleType") as u8,
                );
                actions.push(Action::emit(
                    "object-properties",
                    json!({
                        "id": id,
                        "creatorId": creator,
                        "ownerId": owner,
                        "groupId": inst_str(d, "GroupID"),
                        "lastOwnerId": inst_str(d, "LastOwnerID"),
                        "creationDate": creation_seconds(d),
                        "name": inst_text(d, "Name"),
                        "description": inst_text(d, "Description"),
                        "touchName": inst_text(d, "TouchName"),
                        "sitName": inst_text(d, "SitName"),
                        "ownerMask": inst_i64(d, "OwnerMask"),
                        "nextOwnerMask": inst_i64(d, "NextOwnerMask"),
                        "groupMask": inst_i64(d, "GroupMask"),
                        "everyoneMask": inst_i64(d, "EveryoneMask"),
                        "everyonePerms": crate::bridge::objects::perm_mask_text(inst_i64(d, "EveryoneMask")),
                        "baseMask": inst_i64(d, "BaseMask"),
                        "nextOwnerPerms": crate::bridge::objects::perm_mask_text(inst_i64(d, "NextOwnerMask")),
                        "salePrice": inst_i64(d, "SalePrice"),
                        "saleType": inst_i64(d, "SaleType"),
                        "source": "properties",
                    }),
                ));
            }
            if !creators.is_empty() {
                actions.push(Action::ResolveNames(creators));
            }
        }

        // The reply to our (throttled) name lookups.
        "ObjectPropertiesFamily" => {
            let d = block0(decoded, "ObjectData").cloned().unwrap_or(Value::Null);
            state.objects.set_props(
                &inst_str(&d, "ObjectID"),
                &inst_text(&d, "Name"),
                &inst_str(&d, "OwnerID"),
                "", // the Family reply has no creator; only a selection produces one
                inst_i64(&d, "SalePrice"),
                inst_i64(&d, "SaleType") as u8,
            );
            // The detail view wants more than the list does, so pass the whole reply
            // through as well; the UI matches it up by object id.
            actions.push(Action::emit(
                "object-properties",
                json!({
                    "id": inst_str(&d, "ObjectID"),
                    "name": inst_text(&d, "Name"),
                    "description": inst_text(&d, "Description"),
                    "ownerId": inst_str(&d, "OwnerID"),
                    "groupId": inst_str(&d, "GroupID"),
                    "lastOwnerId": inst_str(&d, "LastOwnerID"),
                    "ownerMask": inst_i64(&d, "OwnerMask"),
                    "nextOwnerMask": inst_i64(&d, "NextOwnerMask"),
                    "groupMask": inst_i64(&d, "GroupMask"),
                    "everyoneMask": inst_i64(&d, "EveryoneMask"),
                    "everyonePerms": crate::bridge::objects::perm_mask_text(inst_i64(&d, "EveryoneMask")),
                    "baseMask": inst_i64(&d, "BaseMask"),
                    "nextOwnerPerms": crate::bridge::objects::perm_mask_text(inst_i64(&d, "NextOwnerMask")),
                    "salePrice": inst_i64(&d, "SalePrice"),
                    "saleType": inst_i64(&d, "SaleType"),
                    "ownershipCost": inst_i64(&d, "OwnershipCost"),
                    "category": inst_i64(&d, "Category"),
                }),
            ));
        }

        // The sim approved our sit request. Complete the two-phase handshake by
        // sending AgentSit (only now - sending it up front races the approval),
        // and track the seat because a seated avatar can't teleport.
        "AvatarSitResponse" => {
            let obj = inst_str(block0(decoded, "SitObject").unwrap_or(&Value::Null), "ID");
            state.sit_pending = false;
            state.sitting = true;
            state.ground_sit = false;
            state.sit_object = obj.clone();
            actions.push(Action::send(
                "AgentSit",
                json!({ "AgentData": [{ "AgentID": state.agent_id, "SessionID": state.session_uuid }] }),
                true,
            ));
            actions.push(Action::emit(
                "sit-state",
                json!({ "sitting": true, "objectId": obj }),
            ));
        }

        // We've left a group, or been ejected from one. Mostly arrives over the
        // EventQueue these days (the UDP form is deprecated), so route_eq handles
        // it too.
        "AgentDropGroup" => {
            let ad = block0(decoded, "AgentData").cloned().unwrap_or(Value::Null);
            let agent = inst_str(&ad, "AgentID");
            if !agent.is_empty() && !same_uuid(&agent, &state.agent_id) {
                return actions; // not about us
            }
            let gid = inst_str(&ad, "GroupID");
            if is_zero_uuid(&gid) {
                return actions;
            }
            let groups = drop_group(state, &gid);
            actions.push(Action::emit("group-membership", json!({ "groups": groups })));
        }

        // An object asks to map or teleport somewhere, shown as an interactive prompt.
        "ScriptTeleportRequest" => {
            let d = block0(decoded, "Data").cloned().unwrap_or(Value::Null);
            let (object_name, unnamed) = name_or_stand_in(inst_text(&d, "ObjectName"), object_default_name);
            let (region, unnamed_region) = name_or_stand_in(inst_text(&d, "SimName"), region_default_name);
            let (px, py, pz) = vec3(d.get("SimPosition"));
            let (lx, ly, lz) = vec3(d.get("LookAt"));
            let flags = as_i64(field(decoded, "Options", "Flags"));
            let mut payload = json!({
                "kind": "interactive-prompt", "fromId": "", "fromName": object_name,
                "text": format!("{region} ({}, {}, {:.1})", px.round(), py.round(), pz),
                "type": "script", "source": "script", "channel": 0,
                "prompt": {
                    "type": "script-teleport", "objectName": object_name, "regionName": region,
                    "position": { "x": px, "y": py, "z": pz },
                    "lookAt": { "x": lx, "y": ly, "z": lz }, "flags": flags,
                    "resolved": false, "response": "",
                }
            });
            mark_stand_in(&mut payload, &unnamed, &["fromName", "prompt.objectName"]);
            if unnamed_region.is_some() {
                mark_stand_in(&mut payload, &unnamed_region, &["prompt.regionName"]);
                UiText::new(
                    "events.placeAtUnnamedRegion",
                    json!({ "x": px.round(), "y": py.round(), "z": format!("{pz:.1}") }),
                )
                .fields(&mut payload, "text");
            }
            actions.push(Action::emit("event", payload));
        }

        // Someone offers us a friendship via a calling card, shown as an interactive prompt.
        "OfferCallingCard" => {
            let source_id = inst_str(block0(decoded, "AgentData").unwrap_or(&Value::Null), "AgentID");
            let ab = block0(decoded, "AgentBlock").cloned().unwrap_or(Value::Null);
            let transaction_id = inst_str(&ab, "TransactionID");
            if is_zero_uuid(&transaction_id) || state.is_muted_text(&source_id) {
                return actions;
            }
            if !source_id.is_empty() && !is_zero_uuid(&source_id) {
                actions.push(Action::ResolveNames(vec![source_id.clone()]));
            }
            let known = state.cached_name(&source_id).unwrap_or("").to_string();
            let (from_name, unnamed) = name_or_stand_in(known, someone);
            let line = if unnamed.is_some() {
                UiText::new("friends.someoneOfferedCard", json!({}))
            } else {
                UiText::new("friends.offeredCard", json!({ "name": from_name }))
            };
            let mut payload = json!({
                "kind": "interactive-prompt", "fromId": source_id, "fromName": from_name,
                "type": "script", "source": "script", "channel": 0,
                "prompt": {
                    "type": "calling-card", "sourceId": source_id, "destId": inst_str(&ab, "DestID"),
                    "transactionId": transaction_id, "fromName": from_name, "resolved": false, "response": "",
                }
            });
            line.fields(&mut payload, "text");
            mark_stand_in(&mut payload, &unnamed, &["fromName", "prompt.fromName"]);
            actions.push(Action::emit("event", payload));
        }

        // The other side answered our friendship offer.
        "AcceptCallingCard" => actions.push(system_line(UiText::new("friends.cardAccepted", json!({})))),
        "DeclineCallingCard" => actions.push(system_line(UiText::new("friends.cardDeclined", json!({})))),

        // A region performance sample, roughly once a second. StatID 1 is the sim's
        // frame rate and 0 is the time dilation; the top bar shows the FPS.
        "SimStats" => {
            let mut fps = 0.0_f64;
            let mut dilation = 1.0_f64;
            for s in block_instances(decoded, "Stat") {
                match inst_i64(s, "StatID") {
                    0 => dilation = as_f64(s.get("StatValue")),
                    1 => fps = as_f64(s.get("StatValue")),
                    _ => {}
                }
            }
            actions.push(Action::emit(
                "stats",
                json!({ "fps": fps.round(), "timeDilation": dilation }),
            ));
        }

        // Friends coming online or going offline. The frontend owns the roster, so we
        // hand it just the changed ids and let it flip presence and re-render.
        "OnlineNotification" | "OfflineNotification" => {
            let online = name == "OnlineNotification";
            let ids: Vec<String> = block_instances(decoded, "AgentBlock")
                .iter()
                .map(|b| inst_str(b, "AgentID"))
                .filter(|id| !id.is_empty() && !is_zero_uuid(id))
                .collect();
            if !ids.is_empty() {
                actions.push(Action::emit(
                    if online { "buddy-online" } else { "buddy-offline" },
                    json!({ "ids": ids, "online": online }),
                ));
            }
        }

        // A friend removed us. There is no confirmation flow - the sim just says
        // the relationship is gone; the frontend drops them from its roster.
        "TerminateFriendship" => {
            let other = field(decoded, "ExBlock", "OtherID")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if !other.is_empty() && !is_zero_uuid(&other) {
                actions.push(Action::emit("buddy-removed", json!({ "id": other })));
            }
        }

        // The sim froze or unfroze the avatar.
        "ViewerFrozenMessage" => {
            let frozen = field(decoded, "FrozenData", "Data").and_then(|v| v.as_bool()).unwrap_or(false);
            actions.push(system_line(if frozen {
                UiText::new("session.frozen", json!({}))
            } else {
                UiText::new("session.unfrozen", json!({}))
            }));
        }

        // A teleport progress note, and whether the trip may still be called
        // off. A trip that was called off has no more to say.
        "TeleportProgress" => {
            if !state.tp_cancelled {
                let message = field_text(decoded, "Info", "Message").unwrap_or_default();
                let flags = as_i64(field(decoded, "Info", "TeleportFlags"));
                actions.push(Action::emit(
                    "teleport-progress",
                    json!({ "message": message.trim(), "canCancel": teleport_may_be_cancelled(flags) }),
                ));
            }
        }

        // A teleport failure, except "could not teleport closer" actually means we arrived.
        "TeleportFailed" => {
            state.teleport_over(); // this trip is over either way
            let reason = field_text(decoded, "Info", "Reason").unwrap_or_default();
            let reason = reason.trim();
            if reason.to_lowercase().contains("could not teleport closer") {
                actions.push(Action::emit("teleport-finish", json!({ "benign": true, "reason": reason })));
            } else {
                actions.push(Action::emit("teleport-failed", json!({ "reason": reason, "source": "udp" })));
            }
        }

        // The sim acknowledged a clean logout.
        "LogoutReply" => actions.push(Action::emit("disconnected", json!({}))),

        // The sim is forcing us to disconnect.
        "KickUser" => {
            let reason = field_text(decoded, "UserInfo", "Reason").unwrap_or_default();
            actions.push(Action::emit("session-lost", json!({ "reason": reason.trim() })));
        }
        "SystemKickUser" => {
            let hit = block_instances(decoded, "AgentInfo").iter().any(|a| {
                let id = inst_str(a, "AgentID");
                state.agent_id.is_empty() || same_uuid(&id, &state.agent_id)
            });
            if hit {
                let mut payload = json!({});
                UiText::new("session.kickedBySystem", json!({}))
                    .fields(&mut payload, "reason");
                actions.push(Action::emit("session-lost", payload));
            }
        }

        // A feature the sim won't allow, such as object entry being denied.
        "FeatureDisabled" => {
            let msg = field_text(decoded, "FailureInfo", "ErrorMessage").unwrap_or_default();
            if !msg.trim().is_empty() {
                actions.push(system_chat(msg.trim()));
            }
        }

        // The teleport has begun, confirmed by the sim, which also says
        // whether it may be called off. A start is a trip under way, whatever
        // was called off before it.
        "TeleportStart" => {
            let flags = as_i64(field(decoded, "Info", "TeleportFlags"));
            state.tp_cancelled = false;
            let mut started = json!({ "flags": flags, "canCancel": teleport_may_be_cancelled(flags) });
            if let Some(t) = state.tp_target.clone()
                && let (Some(dst), Some(obj)) = (started.as_object_mut(), t.as_object())
            {
                for (k, v) in obj {
                    dst.insert(k.clone(), v.clone());
                }
            }
            actions.push(Action::emit("teleport-started", started));
        }

        // A within-region teleport: it completes immediately, with no sim change.
        "TeleportLocal" => {
            state.teleport_over();
            let (px, py, pz) = vec3(field(decoded, "Info", "Position"));
            state.last_pos = Some([px, py, pz]);
            actions.extend(stand_up_on_arrival(state));
            let pos = json!({ "x": px, "y": py, "z": pz });
            actions.push(Action::emit(
                "position",
                json!({ "position": pos, "region": region_obj(state), "source": "teleport" }),
            ));
            actions.push(Action::emit(
                "teleport-finish",
                json!({ "regionName": state.region_name, "position": pos, "simIp": state.sim_ip, "simPort": state.sim_port }),
            ));
        }

        // A move to another simulator - TeleportFinish, CrossedRegion - and a
        // neighbour's EnableSimulator are not handled here: the circuit refuses
        // those three when they come by UDP (see `refused_over_udp`), and
        // `route_eq` has them.

        // The sim confirmed our placement on a (new) region.
        "AgentMovementComplete" => {
            let (px, py, pz) = vec3(field(decoded, "Data", "Position"));
            state.last_pos = Some([px, py, pz]);
            let handle = inst_str(block0(decoded, "Data").unwrap_or(&Value::Null), "RegionHandle");
            if let Some((gx, gy)) = wire_region_grid(&handle) {
                state.region_grid_x = gx;
                state.region_grid_y = gy;
            }
            actions.push(Action::emit(
                "position",
                json!({ "position": { "x": px, "y": py, "z": pz }, "region": region_obj(state), "source": "movement" }),
            ));
            actions.push(Action::InterestList360);
            // No standing up here: this also follows a region crossing, and
            // whoever rides a vehicle over the border is still sitting on it.
            // A teleport stands the avatar up where it finishes.
            // Belt and braces for the landing clip: the sim drops us slightly
            // above ground on arrival and plays land/soft-land, and if that
            // AvatarAnimation packet is lost our FINISH_ANIM reply never fires.
            actions.push(Action::FinishAnim { delay_ms: 2000 });
            // A little later, rez whatever Current Outfit attachments the sim
            // didn't restore by itself (the delay lets its own restore finish).
            actions.push(Action::RestoreOutfit { delay_ms: 8000 });
            // What was sent while the account was offline, once a login.
            actions.extend(state.offline_messages_on_arrival(offline_messages()));
            if !state.agent_id.is_empty() {
                actions.push(Action::send(
                    "MoneyBalanceRequest",
                    json!({
                        "AgentData": [{ "AgentID": state.agent_id, "SessionID": state.session_uuid }],
                        "MoneyData": [{ "TransactionID": "00000000-0000-0000-0000-000000000000" }],
                    }),
                    true,
                ));
                // Now that the sim has told us where we actually are, ask about the
                // parcel under our feet. Doing it here rather than leaving it to the
                // UI means the request always carries the real position: the
                // frontend can still be holding the login placeholder of 128,128,
                // which is the middle of the region and so the wrong parcel.
                let west = 4.0 * (px / 4.0).floor();
                let south = 4.0 * (py / 4.0).floor();
                actions.push(Action::send(
                    "ParcelPropertiesRequest",
                    json!({
                        "AgentData": [{ "AgentID": state.agent_id, "SessionID": state.session_uuid }],
                        "ParcelData": [{
                            "SequenceID": PARCEL_SEQ_OWN_REQUEST, "West": west, "South": south,
                            "East": west + 4.0, "North": south + 4.0, "SnapSelection": false,
                        }],
                    }),
                    true,
                ));
                actions.push(Action::send(
                    "AgentDataUpdateRequest",
                    json!({
                        "AgentData": [{ "AgentID": state.agent_id, "SessionID": state.session_uuid }],
                    }),
                    true,
                ));
            }
        }

        // The server's answer to our CreateInventoryItem. Only creations this
        // client asked for (tagged by callback id) are surfaced.
        "UpdateCreateInventoryItem" => {
            for item in block_instances(decoded, "InventoryData") {
                let callback = item.get("CallbackID").and_then(|v| v.as_i64()).unwrap_or(0);
                if callback != crate::bridge::scripts::SCRIPT_CREATE_CALLBACK {
                    continue;
                }
                // The same callback tags every item this client creates; the
                // item type says which editor asked.
                let event = if inst_i64(item, "Type") == crate::bridge::inventory::AT_NOTECARD {
                    "notecard-created"
                } else {
                    "script-created"
                };
                actions.push(Action::emit(
                    event,
                    json!({
                        "itemId": inst_str(item, "ItemID").to_ascii_lowercase(),
                        "assetId": inst_str(item, "AssetID").to_ascii_lowercase(),
                        "folderId": inst_str(item, "FolderID"),
                        "name": inst_text(item, "Name"),
                    }),
                ));
            }
        }

        // A group's profile.
        "GroupProfileReply" => {
            let g = block0(decoded, "GroupData").cloned().unwrap_or(Value::Null);
            let group_id = inst_str(&g, "GroupID");
            if is_zero_uuid(&group_id) {
                return actions;
            }
            actions.push(Action::emit(
                "group-profile",
                json!({
                    "groupId": group_id,
                    "name": inst_text(&g, "Name"),
                    "charter": inst_text(&g, "Charter"),
                    "showInList": g.get("ShowInList").and_then(|v| v.as_bool()).unwrap_or(false),
                    "memberTitle": inst_text(&g, "MemberTitle"),
                    "powersMask": inst_str(&g, "PowersMask"),
                    "insigniaId": inst_str(&g, "InsigniaID"),
                    "founderId": inst_str(&g, "FounderID"),
                    "membershipFee": inst_i64(&g, "MembershipFee"),
                    "openEnrollment": g.get("OpenEnrollment").and_then(|v| v.as_bool()).unwrap_or(false),
                    "money": inst_i64(&g, "Money"),
                    "memberCount": inst_i64(&g, "GroupMembershipCount"),
                    "rolesCount": inst_i64(&g, "GroupRolesCount"),
                    "allowPublish": g.get("AllowPublish").and_then(|v| v.as_bool()).unwrap_or(false),
                    "maturePublish": g.get("MaturePublish").and_then(|v| v.as_bool()).unwrap_or(false),
                }),
            ));
        }

        // The groups a resident belongs to, shown on their profile.
        "AvatarGroupsReply" => {
            let avatar_id = inst_str(block0(decoded, "AgentData").unwrap_or(&Value::Null), "AvatarID");
            let list_in_profile = block0(decoded, "NewGroupData")
                .and_then(|n| n.get("ListInProfile"))
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let groups: Vec<Value> = block_instances(decoded, "GroupData")
                .iter()
                .filter_map(|g| {
                    let id = inst_str(g, "GroupID");
                    let name = inst_text(g, "GroupName");
                    if is_zero_uuid(&id) || name.is_empty() {
                        return None;
                    }
                    Some(json!({
                        "id": id, "name": name, "title": inst_text(g, "GroupTitle"),
                        "insigniaId": inst_str(g, "GroupInsigniaID"), "powers": inst_str(g, "GroupPowers"),
                        "acceptNotices": g.get("AcceptNotices").and_then(|v| v.as_bool()).unwrap_or(false),
                        "listInProfile": list_in_profile,
                    }))
                })
                .collect();
            actions.push(Action::emit("avatar-groups", json!({ "avatarId": avatar_id, "groups": groups })));
        }

        // A resident's interests, for the profile tab. We decode the masks to labels here.
        "AvatarInterestsReply" => {
            // Each set bit becomes its keyed label (want_to_line / skill_line).
            let mask_labels = |mask: i64, line: fn(usize) -> Option<UiText>| -> Vec<Value> {
                let m = mask as u32;
                (0..32usize).filter(|bit| m & (1 << bit) != 0).filter_map(line).map(|l| l.value()).collect()
            };
            let avatar_id = inst_str(block0(decoded, "AgentData").unwrap_or(&Value::Null), "AvatarID");
            let want_mask = inst_i64(block0(decoded, "PropertiesData").unwrap_or(&Value::Null), "WantToMask");
            let skills_mask = inst_i64(block0(decoded, "PropertiesData").unwrap_or(&Value::Null), "SkillsMask");
            actions.push(Action::emit(
                "avatar-interests",
                json!({
                    "avatarId": avatar_id,
                    "wantToMask": want_mask, "wantTo": mask_labels(want_mask, want_to_line),
                    "wantToText": field_text(decoded, "PropertiesData", "WantToText").unwrap_or_default(),
                    "skillsMask": skills_mask, "skills": mask_labels(skills_mask, skill_line),
                    "skillsText": field_text(decoded, "PropertiesData", "SkillsText").unwrap_or_default(),
                    "languagesText": field_text(decoded, "PropertiesData", "LanguagesText").unwrap_or_default(),
                }),
            ));
        }

        // Our private notes about a resident.
        //
        // Suppressed only for residents whose notes the AgentProfile cap has
        // already delivered: there the cap is the authority, and this legacy
        // reply can arrive afterwards carrying an empty string, which would
        // blank them. Everywhere else - OpenSim, and Second Life replies that
        // simply carry no `notes` key - this is the only path notes travel, so
        // it has to emit even when empty. Otherwise the field never resolves
        // and sits on "Loading notes".
        "AvatarNotesReply" => {
            let target_id = inst_str(block0(decoded, "Data").unwrap_or(&Value::Null), "TargetID");
            if state.cap_notes.contains(&target_id.to_ascii_lowercase()) {
                crate::dlog!("notes: cap already answered for {} - ignoring legacy reply", target_id);
            } else {
                actions.push(Action::emit(
                    "avatar-notes",
                    json!({ "targetId": target_id, "notes": field_text(decoded, "Data", "Notes").unwrap_or_default() }),
                ));
            }
        }

        // A parcel-info lookup (about-land or a search result). It's kept separate from
        // the current-parcel `parcel` event so it never clobbers where you're standing.
        "ParcelInfoReply" => {
            let d = block0(decoded, "Data").cloned().unwrap_or(Value::Null);
            let area = {
                let a = inst_i64(&d, "ActualArea");
                if a > 0 { a } else { inst_i64(&d, "BillableArea") }
            };
            // Region-local coords, a snapshot image, and a SLURL/location string, so
            // the place-search detail can render a picture and a "Show on map" link.
            let gx = as_f64(d.get("GlobalX"));
            let gy = as_f64(d.get("GlobalY"));
            let gz = as_f64(d.get("GlobalZ"));
            let (grid_x, grid_y, lx, ly, lz) = global_to_grid(gx, gy, gz);
            let sim = inst_text(&d, "SimName");
            let snapshot = inst_str(&d, "SnapshotID");
            let image = if is_zero_uuid(&snapshot) {
                String::new()
            } else {
                format!("https://secondlife.com/app/image/{snapshot}/256")
            };
            let (slurl, location) = if sim.is_empty() {
                (String::new(), String::new())
            } else {
                (
                    format!("secondlife://{}/{}/{}/{}", sim.replace(' ', "%20"), lx, ly, lz),
                    format!("{} ({}, {}, {})", sim, lx, ly, lz),
                )
            };
            actions.push(Action::emit(
                "parcel-info",
                json!({
                    "parcelId": inst_str(&d, "ParcelID"), "ownerId": inst_str(&d, "OwnerID"),
                    "name": inst_text(&d, "Name"), "desc": inst_text(&d, "Desc"), "description": inst_text(&d, "Desc"), "area": area,
                    "infoFlags": inst_i64(&d, "Flags"),
                    "maturity": match inst_i64(&d, "Flags") {
                        f if f & 0x2 != 0 => "Adult",
                        f if f & 0x1 != 0 => "Moderate",
                        _ => "General",
                    },
                    "globalX": gx, "globalY": gy, "globalZ": gz,
                    "gridX": grid_x, "gridY": grid_y,
                    "x": lx, "y": ly, "z": lz,
                    "simName": sim, "location": location, "slurl": slurl,
                    "snapshotId": snapshot, "image": image,
                    "dwell": as_f64(d.get("Dwell")), "salePrice": inst_i64(&d, "SalePrice"),
                }),
            ));
        }

        // A resident's picks and classifieds lists, for the profile tabs.
        "AvatarPicksReply" => {
            let avatar_id = inst_str(block0(decoded, "AgentData").unwrap_or(&Value::Null), "TargetID");
            let picks: Vec<Value> = block_instances(decoded, "Data")
                .iter()
                .filter_map(|p| {
                    let id = inst_str(p, "PickID");
                    let name = inst_text(p, "PickName");
                    if is_zero_uuid(&id) { None } else { Some(json!({ "id": id, "name": name })) }
                })
                .collect();
            actions.push(Action::emit("avatar-picks", json!({ "avatarId": avatar_id, "picks": picks })));
        }
        "AvatarClassifiedReply" => {
            let avatar_id = inst_str(block0(decoded, "AgentData").unwrap_or(&Value::Null), "TargetID");
            let classifieds: Vec<Value> = block_instances(decoded, "Data")
                .iter()
                .filter_map(|c| {
                    let id = inst_str(c, "ClassifiedID");
                    let name = inst_text(c, "Name");
                    if is_zero_uuid(&id) { None } else { Some(json!({ "id": id, "name": name })) }
                })
                .collect();
            actions.push(Action::emit("avatar-classifieds", json!({ "avatarId": avatar_id, "classifieds": classifieds })));
        }

        // The detail of a single pick or classified.
        "PickInfoReply" => {
            let d = block0(decoded, "Data").cloned().unwrap_or(Value::Null);
            let (gx, gy, gz) = vec3(d.get("PosGlobal"));
            // Diagnostic for the pick-detail location row and its map/teleport buttons:
            // an empty SimName hides both (profileDetailLocation needs a region name),
            // and a zero PosGlobal means the pick has no location at all.
            crate::dlog!(
                "PickInfoReply: pick={} sim='{}' posGlobal=({:.0},{:.0},{:.0}) parcel={}",
                inst_str(&d, "PickID"), inst_text(&d, "SimName"), gx, gy, gz, inst_str(&d, "ParcelID")
            );
            let (grid_x, grid_y, lx, ly, lz) = global_to_grid(gx, gy, gz);
            actions.push(Action::emit(
                "pick-info",
                json!({
                    "pickId": inst_str(&d, "PickID"), "creatorId": inst_str(&d, "CreatorID"),
                    "topPick": d.get("TopPick").and_then(|v| v.as_bool()).unwrap_or(false),
                    "parcelId": inst_str(&d, "ParcelID"), "name": inst_text(&d, "Name"),
                    "desc": inst_text(&d, "Desc"), "description": inst_text(&d, "Desc"), "snapshotId": inst_str(&d, "SnapshotID"),
                    "simName": inst_text(&d, "SimName"), "location": inst_text(&d, "SimName"),
                    "posGlobal": { "x": gx, "y": gy, "z": gz },
                    "globalX": gx, "globalY": gy,
                    "gridX": grid_x, "gridY": grid_y, "x": lx, "y": ly, "z": lz,
                    "enabled": d.get("Enabled").and_then(|v| v.as_bool()).unwrap_or(true),
                }),
            ));
        }
        "ClassifiedInfoReply" => {
            let d = block0(decoded, "Data").cloned().unwrap_or(Value::Null);
            let (gx, gy, gz) = vec3(d.get("PosGlobal"));
            let (grid_x, grid_y, lx, ly, lz) = global_to_grid(gx, gy, gz);
            actions.push(Action::emit(
                "classified-info",
                json!({
                    "classifiedId": inst_str(&d, "ClassifiedID"), "creatorId": inst_str(&d, "CreatorID"),
                    "name": inst_text(&d, "Name"), "desc": inst_text(&d, "Desc"), "description": inst_text(&d, "Desc"),
                    "category": inst_i64(&d, "Category"), "parcelId": inst_str(&d, "ParcelID"),
                    "snapshotId": inst_str(&d, "SnapshotID"), "simName": inst_text(&d, "SimName"),
                    "parcelName": inst_text(&d, "ParcelName"), "location": inst_text(&d, "ParcelName"),
                    "posGlobal": { "x": gx, "y": gy, "z": gz },
                    "globalX": gx, "globalY": gy,
                    "gridX": grid_x, "gridY": grid_y, "x": lx, "y": ly, "z": lz,
                    "priceForListing": inst_i64(&d, "PriceForListing"),
                }),
            ));
        }

        // An avatar profile over the UDP path; the AgentProfile cap is a richer superset.
        "AvatarPropertiesReply" => {
            let avatar_id = inst_str(block0(decoded, "AgentData").unwrap_or(&Value::Null), "AvatarID");
            if avatar_id.is_empty() {
                return actions;
            }
            let pd = block0(decoded, "PropertiesData").cloned().unwrap_or(Value::Null);
            let raw = inst_i64(&pd, "Flags") as u32;
            let mut profile = json!({
                "avatarId": avatar_id,
                "imageId": inst_str(&pd, "ImageID"),
                "flImageId": inst_str(&pd, "FLImageID"),
                "partnerId": inst_str(&pd, "PartnerID"),
                "about": field_text(decoded, "PropertiesData", "AboutText").unwrap_or_default(),
                "flAbout": field_text(decoded, "PropertiesData", "FLAboutText").unwrap_or_default(),
                "bornOn": field_text(decoded, "PropertiesData", "BornOn").unwrap_or_default(),
                "profileUrl": field_text(decoded, "PropertiesData", "ProfileURL").unwrap_or_default(),
                "charterMember": field_text(decoded, "PropertiesData", "CharterMember").unwrap_or_default(),
                "flags": {
                    "raw": raw,
                    "allowPublish": raw & 0x1 != 0,
                    "identified": raw & 0x4 != 0,
                    "transacted": raw & 0x8 != 0,
                },
                "source": "udp",
            });
            // Online is tri-state, so only assert it when the bit is actually
            // set: a clear bit is "offline or not ours to know". The top-level
            // `online` is the same answer where the profile cap puts its own.
            if raw & 0x10 != 0 {
                profile["flags"]["online"] = json!(true);
                profile["online"] = json!(true);
            }
            actions.push(Action::emit("avatar-profile", profile));
        }

        // Directory search results, correlated back by queryId.
        "DirPeopleReply" => {
            let people: Vec<Value> = block_instances(decoded, "QueryReplies")
                .iter()
                .filter_map(|r| {
                    let id = inst_str(r, "AgentID");
                    if id.is_empty() || is_zero_uuid(&id) { return None; }
                    let first = inst_text(r, "FirstName");
                    let last = inst_text(r, "LastName");
                    let name = format!("{} {}", first, last).trim().to_string();
                    Some(json!({
                        "id": id,
                        "name": name.clone(),
                        "userName": name,
                        "firstName": first,
                        "lastName": last,
                        "group": inst_text(r, "Group"),
                        "online": r.get("Online").and_then(|v| v.as_bool()).unwrap_or(false),
                        "reputation": inst_i64(r, "Reputation"),
                    }))
                })
                .collect();
            let query_id = dir_accumulate(state, decoded, people.clone());
            actions.push(Action::emit(
                "dir-people-reply",
                json!({ "queryId": query_id, "people": people }),
            ));
        }
        "DirPlacesReply" => {
            let places: Vec<Value> = block_instances(decoded, "QueryReplies")
                .iter()
                .filter_map(|r| {
                    // Skip the sim's null-key placeholder row (same as in DirPeopleReply).
                    let pid = inst_str(r, "ParcelID");
                    if pid.is_empty() || is_zero_uuid(&pid) { return None; }
                    Some(json!({
                        "parcelId": pid,
                        "name": inst_text(r, "Name"),
                        "forSale": r.get("ForSale").and_then(|v| v.as_bool()).unwrap_or(false),
                        "auction": r.get("Auction").and_then(|v| v.as_bool()).unwrap_or(false),
                        "dwell": as_f64(r.get("Dwell")),
                    }))
                })
                .collect();
            let query_id = dir_accumulate(state, decoded, places.clone());
            actions.push(Action::emit(
                "dir-places-reply",
                json!({ "queryId": query_id, "places": places }),
            ));
        }
        "DirGroupsReply" => {
            let groups: Vec<Value> = block_instances(decoded, "QueryReplies")
                .iter()
                .filter_map(|r| {
                    // Skip the sim's null-key placeholder row (same as in DirPeopleReply).
                    let gid = inst_str(r, "GroupID");
                    if gid.is_empty() || is_zero_uuid(&gid) { return None; }
                    Some(json!({
                        "id": gid,
                        "name": inst_text(r, "GroupName"),
                        "members": inst_i64(r, "Members"),
                        "searchOrder": as_f64(r.get("SearchOrder")),
                    }))
                })
                .collect();
            let query_id = dir_accumulate(state, decoded, groups.clone());
            actions.push(Action::emit(
                "dir-groups-reply",
                json!({ "queryId": query_id, "groups": groups }),
            ));
        }
        // First contact with a region: record it, tell the UI, and ack exactly once.
        "RegionHandshake" => {
            if let Some(sim) = field_text(decoded, "RegionInfo", "SimName") && !sim.is_empty() {
                state.region_name = sim;
            }
            match field(decoded, "RegionInfo2", "RegionID").and_then(|v| v.as_str()) {
                Some(id) => state.region_id = id.to_string(),
                // The first word of a region that gives no id: the one held
                // is the id of the region left.
                None if !state.handshake_reply_sent => state.region_id.clear(),
                None => {}
            }
            // SimAccess (RegionInfo, U8) is PG=13, Mature=21, Adult=42.
            let access = as_i64(field(decoded, "RegionInfo", "SimAccess"));
            if access != 0 {
                state.region_access = access;
            }
            if let Some(product) = field_text(decoded, "RegionInfo3", "ProductName")
                && !product.is_empty()
            {
                state.region_product = product;
            }
            let flags_ext = block_instances(decoded, "RegionInfo4")
                .first()
                .map(|r| llsd_u64_str(r.get("RegionFlagsExtended")))
                .and_then(|s| s.parse::<u64>().ok());
            state.region_flags = flags_ext
                .unwrap_or_else(|| as_i64(field(decoded, "RegionInfo", "RegionFlags")) as u64);
            let mut region = region_obj(state);
            if let Value::Object(ref mut m) = region {
                m.insert("handshakeOnly".into(), json!(true));
            }
            actions.push(Action::emit("region", region));
            if !state.handshake_reply_sent {
                state.handshake_reply_sent = true;
                actions.push(Action::send(
                    "RegionHandshakeReply",
                    json!({
                        "AgentData": [{ "AgentID": state.agent_id, "SessionID": state.session_uuid }],
                        "RegionInfo": [{ "Flags": 6 }],
                    }),
                    true,
                ));
                // Every region decides its throttles for itself, so each one
                // is told ours as soon as it is ours (see throttle_bps).
                actions.push(Action::send(
                    "AgentThrottle",
                    build_agent_throttle(&state.agent_id, &state.session_uuid, state.circuit_code, data_saver()),
                    true,
                ));
                actions.extend(parcel_said_with_region(state));
            }
        }
        _ => {}
    }
    actions
}

/// A bucket that looks like a UUID or base64 blob isn't a human-readable title.
fn looks_uuid_or_b64(s: &str) -> bool {
    let t = s.trim();
    t.len() >= 16 && t.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '+' | '/' | '='))
}

/// The first non-empty string among several candidate keys (LLSD naming varies).
fn str_field(v: &Value, keys: &[&str]) -> String {
    for k in keys {
        if let Some(s) = v.get(k).and_then(|x| x.as_str()) && !s.is_empty() {
            return s.to_string();
        }
    }
    String::new()
}

/// Build the `parcel` event from an EventQueue-delivered ParcelProperties.
/// On current SL this comes through as `flavor=llsd`, so its shape differs from the
/// UDP block: text fields are native strings (not base64), and ParcelFlags is a
/// 4-byte big-endian LLSD binary rather than a decoded U32. The output mirrors the
/// UDP ParcelProperties handler, so the land UI gets identical fields either way.
fn parcel_from_eq(state: &mut SessionState, body: &Value) -> Option<Action> {
    let pd = body.get("ParcelData").and_then(|v| v.as_array()).and_then(|a| a.first())?;
    if inst_i64(pd, "RequestResult") == -1 {
        return None; // the sim has no parcel data here
    }
    // Same staleness gates as the UDP arm: out-of-order pushes and replies for
    // somewhere we no longer stand are what made the Land tab "blink".
    let seq = inst_i64(pd, "SequenceID");
    let aabb = Some((
        {
            let (x, y, z) = vec3(pd.get("AABBMin"));
            [x, y, z]
        },
        {
            let (x, y, z) = vec3(pd.get("AABBMax"));
            [x, y, z]
        },
    ));
    if !parcel_fresh(state, seq, aabb) {
        return None;
    }
    note_unknown_parcel_fields(pd);
    // The Media 2.0 fields live in a separate MediaData block, not in ParcelData.
    let media = body.get("MediaData").and_then(|v| v.as_array()).and_then(|a| a.first());
    // Link sharing and the obscure-MOAP bit have blocks of their own again.
    let link = body.get("MediaLinkSharing").and_then(|v| v.as_array()).and_then(|a| a.first());
    let ext = body.get("ParcelExtendedFlags").and_then(|v| v.as_array()).and_then(|a| a.first());
    let flags: u32 = match pd.get("ParcelFlags") {
        // An LLSD binary U32 in network (big-endian) byte order, just like SimIP.
        Some(Value::Array(a)) if a.len() >= 4 => {
            let b = |i: usize| a.get(i).and_then(|v| v.as_u64()).unwrap_or(0) as u32;
            (b(0) << 24) | (b(1) << 16) | (b(2) << 8) | b(3)
        }
        // Some sims (OpenSim) may send it as a plain integer instead.
        Some(v) => v.as_u64().unwrap_or(0) as u32,
        None => 0,
    };
    let has = |bit: u32| flags & bit != 0;
    let bonus = {
        let b = as_f64(pd.get("ParcelPrimBonus"));
        if b > 0.0 { b } else { 1.0 }
    };
    let used = inst_i64(pd, "OwnerPrims") + inst_i64(pd, "GroupPrims")
        + inst_i64(pd, "OtherPrims") + inst_i64(pd, "SelectedPrims");
    let capacity = (inst_i64(pd, "MaxPrims") as f64 * bonus).round() as i64;
    let owner_id = inst_str(pd, "OwnerID");
    let group_id = inst_str(pd, "GroupID");
    let snapshot = inst_str(pd, "SnapshotID");
    let (ux, uy, uz) = vec3(pd.get("UserLocation"));
    let (lx, ly, lz) = vec3(pd.get("UserLookAt"));
    let landing_heading = if lx == 0.0 && ly == 0.0 {
        0.0
    } else {
        (ly.atan2(lx).to_degrees() + 360.0) % 360.0
    };
    let access = if has(pflag::ACCESS_LIST) { 1 } else if has(pflag::ACCESS_GROUP) { 2 } else { 0 };
    let is_group_owned = truthy(pd.get("IsGroupOwned"));
    const GOVERNOR_LINDEN: &str = "3d6181b0-6a4b-97ef-18d8-722652995cf1";
    // GP_LAND_CHANGE_IDENTITY is the group power to edit a parcel's About Land.
    const GP_LAND_CHANGE_IDENTITY: u64 = 1 << 18;
    let can_edit = if owner_id.is_empty() || same_uuid(&owner_id, GOVERNOR_LINDEN) {
        false
    } else if is_group_owned {
        // Group land needs the actual land power, not just membership (see route()).
        state
            .group_powers
            .get(&owner_id.to_lowercase())
            .is_some_and(|p| p & GP_LAND_CHANGE_IDENTITY != 0)
    } else {
        same_uuid(&owner_id, &state.agent_id)
    };
    let snapshot_url = if is_zero_uuid(&snapshot) {
        String::new()
    } else {
        format!("https://secondlife.com/app/image/{snapshot}/256")
    };
    let payload = json!({
            "localId": inst_i64(pd, "LocalID"),
            "name": inst_str(pd, "Name"),
            "desc": inst_str(pd, "Desc"),
            "area": inst_i64(pd, "Area"),
            "primsUsed": used,
            "primsTotal": if capacity > 0 { capacity } else { inst_i64(pd, "MaxPrims") },
            "parcelPrimBonus": bonus,
            "ownerPrims": inst_i64(pd, "OwnerPrims"),
            "groupPrims": inst_i64(pd, "GroupPrims"),
            "otherPrims": inst_i64(pd, "OtherPrims"),
            "simWideTotalPrims": inst_i64(pd, "SimWideTotalPrims"),
            "simWideMaxPrims": inst_i64(pd, "SimWideMaxPrims"),
            "ownerId": owner_id,
            "ownerName": state.cached_name(&inst_str(pd, "OwnerID")).unwrap_or("").to_string(),
            "isGroupOwned": is_group_owned,
            "groupId": group_id,
            "groupName": group_name_of(state, &group_id),
            "parcelFlags": flags,
            "access": access,
            "pushRestricted": has(pflag::RESTRICT_PUSH),
            "allowBuild": has(pflag::CREATE_OBJECTS) || has(pflag::CREATE_GROUP_OBJ),
            "allowBuildEveryone": has(pflag::CREATE_OBJECTS),
            "allowBuildGroup": has(pflag::CREATE_GROUP_OBJ),
            "allowScripts": has(pflag::OTHER_SCRIPTS) || has(pflag::GROUP_SCRIPTS),
            "allowScriptsEveryone": has(pflag::OTHER_SCRIPTS),
            "allowScriptsGroup": has(pflag::GROUP_SCRIPTS),
            "allowFly": has(pflag::FLY),
            "allowTerraform": has(pflag::TERRAFORM),
            "safeEnvironment": !has(pflag::DAMAGE),
            "soundLocal": has(pflag::SOUND_LOCAL),
            "allowVoice": has(pflag::VOICE),
            "showInSearch": has(pflag::SHOW_DIR),
            "sellPasses": has(pflag::PASS_LIST),
            "allowObjectEntryAll": has(pflag::ALL_OBJECT_ENTRY),
            "allowObjectEntryGroup": has(pflag::GROUP_OBJECT_ENTRY),
            "allowDeedToGroup": has(pflag::ALLOW_DEED_TO_GROUP),
            "denyAnonymous": has(pflag::DENY_ANONYMOUS),
            "denyAgeUnverified": has(pflag::DENY_AGEUNVERIFIED),
            "useAccessGroup": has(pflag::ACCESS_GROUP),
            "useAccessList": has(pflag::ACCESS_LIST),
            "forSale": has(pflag::FOR_SALE),
            "sellWithObjects": has(pflag::SELL_PARCEL_OBJECTS),
            "auctionId": inst_i64(pd, "AuctionID"),
            "status": inst_i64(pd, "Status"),
            "musicUrl": inst_str(pd, "MusicURL"),
            "mediaUrl": inst_str(pd, "MediaURL"),
            "mediaId": inst_str(pd, "MediaID"),
            "mediaAutoScale": inst_i64(pd, "MediaAutoScale"),
            "mediaType": media.and_then(|m| m.get("MediaType")).and_then(|v| v.as_str()).unwrap_or("").to_string(),
            "mediaDesc": media.and_then(|m| m.get("MediaDesc")).and_then(|v| v.as_str()).unwrap_or("").to_string(),
            // This is the path Second Life actually uses, and the only one that
            // carries these at all. The capability save replaces the parcel
            // wholesale, so every one of them has to round-trip.
            "mediaWidth": as_i64(media.and_then(|m| m.get("MediaWidth"))),
            "mediaHeight": as_i64(media.and_then(|m| m.get("MediaHeight"))),
            "mediaLoop": as_i64(media.and_then(|m| m.get("MediaLoop"))),
            "mediaCurrentUrl": link.and_then(|m| m.get("MediaCurrentURL")).and_then(|v| v.as_str()).unwrap_or("").to_string(),
            "mediaAllowNavigate": truthy(link.and_then(|m| m.get("MediaAllowNavigate"))),
            "mediaPreventCameraZoom": truthy(link.and_then(|m| m.get("MediaPreventCameraZoom"))),
            "mediaUrlTimeout": as_f64(link.and_then(|m| m.get("MediaURLTimeout"))),
            "seeAvs": parcel_bool_or_allowed(pd.get("SeeAVs")),
            "anyAvSounds": parcel_bool_or_allowed(pd.get("AnyAVSounds")),
            "groupAvSounds": parcel_bool_or_allowed(pd.get("GroupAVSounds")),
            "obscureMoap": as_i64(ext.and_then(|m| m.get("Flags"))) != 0,
            "maturePublish": has(pflag::MATURE_PUBLISH),
            "voiceUseEstate": has(pflag::USE_ESTATE_VOICE_CHAN),
            // See the UDP arm: cap-only fields are greyed out without the cap.
            "canEditCapFields": state.caps.contains_key("ParcelPropertiesUpdate"),
            "salePrice": inst_i64(pd, "SalePrice"),
            "passPrice": inst_i64(pd, "PassPrice"),
            "passHours": as_f64(pd.get("PassHours")),
            "category": inst_i64(pd, "Category"),
            "authBuyerId": inst_str(pd, "AuthBuyerID"),
            "snapshotId": snapshot,
            "snapshotUrl": snapshot_url,
            "landingPoint": { "x": ux.round(), "y": uy.round(), "z": uz.round() },
            "landingHeading": landing_heading.round(),
            // Exact vectors for the save round-trip (see the UDP handler).
            "userLocation": { "x": ux, "y": uy, "z": uz },
            "userLookAt": { "x": lx, "y": ly, "z": lz },
            "landingType": inst_i64(pd, "LandingType"),
            "claimDate": inst_i64(pd, "ClaimDate"),
            "otherCleanTime": inst_i64(pd, "OtherCleanTime"),
            "regionId": state.parcel_region(),
            "canEdit": can_edit,
            "source": "eq",
            "stub": false,
    });
    emit_parcel_deduped(state, payload)
}

/// Route an EventQueue event (an LLSD body). On current SL a lot of messages come
/// through here instead of over UDP (`message.xml` `flavor=llsd`): the ChatterBox
/// chat-session family, plus teleport / region-cross (`TeleportFinish`,
/// `CrossedRegion`), which have to switch the circuit to the new sim - miss that
/// and the client stays pinned to the old sim, gets `DisableSimulator`, and is
/// stranded (no names/land/updates until relog). The LLSD field shapes differ from
/// the UDP decode (native values, IPADDR as a byte array, no base64), so we parse
/// them here rather than reuse `route`.
pub fn route_eq(state: &mut SessionState, name: &str, body: &Value) -> Vec<Action> {
    const ZERO: &str = "00000000-0000-0000-0000-000000000000";
    let mut actions = Vec::new();
    match name {
        "ChatterBoxInvitation" => {
            // A voice call rides the invitation as a "voice" block carrying the
            // ad-hoc channel's uri and credentials - possibly with no instant
            // message attached at all. Surface it; nothing joins by itself.
            if let Some(voice) = body.get("voice") {
                let v_session = body.get("session_id").and_then(|v| v.as_str()).unwrap_or("");
                let v_from = body.get("from_id").and_then(|v| v.as_str()).unwrap_or("");
                let uri = voice.get("channel_uri").and_then(|v| v.as_str()).unwrap_or("");
                // A chat the user closed does not ring either.
                let muted = state.is_muted_text(v_from)
                    || state.is_muted_text(v_session)
                    || state.chat_closed(v_session);
                // Our own outgoing call can echo back as an invitation; never
                // ring for ourselves.
                let self_echo = same_uuid(v_from, &state.agent_id);
                if !uri.is_empty() && !v_session.is_empty() && !muted && !self_echo {
                    actions.push(Action::emit(
                        "voice-call-invite",
                        json!({
                            "sessionId": v_session,
                            "sessionName": body.get("session_name").and_then(|v| v.as_str()).unwrap_or(""),
                            "fromId": v_from,
                            "fromName": body.get("from_name").and_then(|v| v.as_str()).unwrap_or(""),
                            // EMultiAgentChatSessionType; the UI mostly cares
                            // whether this is one person calling or a group.
                            "invitationType": voice.get("invitation_type").and_then(|v| v.as_i64()).unwrap_or(-1),
                            "channelUri": uri,
                            "credentials": voice.get("channel_credentials").and_then(|v| v.as_str()).unwrap_or(""),
                        }),
                    ));
                }
            }
            let im = body.get("instantmessage").or_else(|| body.get("instant_message"));
            let mp = match im.and_then(|v| v.get("message_params").or_else(|| v.get("messageParams"))) {
                Some(m) => m,
                None => return actions,
            };
            let from_id = str_field(mp, &["from_id", "fromId"]);
            let session_id = str_field(mp, &["id", "session_id", "sessionId"]);
            if from_id.is_empty()
                || session_id.is_empty()
                || same_uuid(&session_id, ZERO)
                || same_uuid(&from_id, &state.agent_id)
            {
                return actions;
            }
            // A chat the user closed stays closed: the grid invites us back
            // with a group's next message, and taking that up is how a closed
            // group chat used to reappear, unread count and all. No accept,
            // nothing shown, and the grid is told we are out again.
            if state.chat_closed(&session_id) {
                state.im_rosters.remove(&session_id);
                actions.push(state.refuse_closed_chat(&session_id));
                return actions;
            }
            // A blocked sender must not pull us into a conference: if the tab
            // isn't already open, ignore the invitation entirely; if it is,
            // keep the session but drop their text. A GROUP we belong to is
            // different (STORM-1731): whoever happens to speak first opens the
            // session, and refusing it over them would silence the whole group
            // for everyone else - so it is joined as usual, minus their line.
            // A blocked group itself still opens nothing.
            let from_name = str_field(mp, &["from_name", "fromName"]);
            let muted_session = state.is_muted_text(&session_id);
            let muted_sender =
                state.is_muted_text(&from_id) || muted_session || state.is_muted_name(&from_name);
            let our_group = state.groups.contains(&session_id.to_lowercase()) && !muted_session;
            if muted_sender && !our_group && !state.im_rosters.contains_key(&session_id) {
                return actions;
            }
            state.cache_name(&from_id, &from_name);
            let display = state.cached_name(&from_id).unwrap_or(&from_name).to_string();
            actions.push(Action::ResolveNames(vec![from_id.clone()]));

            // A private thread (a P2P call's invitation rides one) is not a
            // session to join: no accept, and its text lands in the person's
            // own IM tab like any other P2P message would.
            let p2p = is_p2p_session(state, &session_id, [from_id.as_str()]);
            if !p2p {
                actions.push(Action::AcceptChatSession { session_id: session_id.clone() });
            }

            // Group vs conference is decided by session-id membership.
            let stype = if state.groups.contains(&session_id.to_lowercase()) { "group" } else { "conference" };
            let text = str_field(mp, &["message"]);
            if !text.is_empty() && !muted_sender {
                // Suppress the copy UDP already delivered, and EventQueue replays
                // of this same invitation (an unacked poll re-sends its events).
                // A UDP echo already consumed our own record of the line, so it
                // is not re-noted here: the next UDP copy would be a resident
                // really repeating themselves, not an echo to swallow.
                let base = format!("{session_id}\0{from_id}\0{text}");
                let udp_echo = state.take_im(&format!("udp\0{base}"));
                let eq_replay = !udp_echo && state.is_duplicate_im(&format!("eq\0{base}"));
                if !udp_echo && !eq_replay {
                    let mut payload = json!({
                        "sessionId": session_id,
                        "participant": { "id": from_id, "name": display, "online": true },
                        "message": {
                            "imId": session_id, "fromId": from_id, "fromName": display,
                            "text": text, "outgoing": false, "emote": is_emote(&text),
                        },
                    });
                    if !from_name.trim().is_empty() {
                        payload["participant"]["userName"] = json!(from_name);
                    }
                    if !p2p {
                        payload["session"] = json!({ "id": session_id, "type": stype, "title": "" });
                    }
                    actions.push(Action::emit("im", payload));
                }
            }
        }
        "ForceCloseChatterBoxSession" => {
            let sid = str_field(body, &["session_id", "sessionId"]);
            // A chat the user already closed has nothing left to close, and
            // nothing to announce.
            if state.chat_closed(&sid) {
                state.im_rosters.remove(&sid);
                return actions;
            }
            if !sid.is_empty() {
                state.im_rosters.remove(&sid);
                let reason = str_field(body, &["reason"]);
                let silent = reason.is_empty();
                let mut payload = json!({ "sessionId": sid, "reason": reason });
                if silent {
                    UiText::new("im.sessionClosed", json!({})).fields(&mut payload, "reason");
                }
                actions.push(Action::emit("im-session-force-close", payload));
            }
        }

        // The grid's answer to something done in a chat session: a line sent
        // to it, a moderator's switch. Only a refusal is news, and it is told
        // in the conversation it happened in.
        "ChatterBoxSessionEventReply" => {
            let sid = str_field(body, &["session_id", "sessionId"]);
            let event = str_field(body, &["event"]);
            let error = str_field(body, &["error"]);
            let failed = match body.get("success").filter(|v| !v.is_null()) {
                Some(v) => !truthy(Some(v)),
                // Without a word on it, a named error is a refusal.
                None => !error.trim().is_empty(),
            };
            // A chat the user closed is no place to say anything.
            if failed && !sid.is_empty() && !state.chat_closed(&sid) {
                // The event queue repeats what was not acknowledged, and lines
                // refused one after another for one reason need saying once:
                // one notice of a kind per chat within the window.
                let key = format!("session-event\0{sid}\0{event}\0{error}");
                if !state.im_recent(&key) {
                    state.note_im(&key);
                    let mut payload = json!({ "sessionId": sid });
                    session_event_line(&event, &error).fields(&mut payload, "text");
                    actions.push(Action::emit("im-session-notice", payload));
                }
            }
        }

        // The reply to a session we asked the sim to start (a conference, or a
        // private thread's "start p2p voice" ahead of a call). A conference gets
        // the sim's own session id, distinct from the client temp id the UI
        // opened the tab under, so the UI rebinds that tab and the roster and
        // messages, which arrive under the real id, land in it. A P2P start
        // keeps its id; the reply only says the session now exists sim-side,
        // which a call on it needs (see voice.ts startP2PCall).
        "ChatterBoxSessionStartReply" => {
            let temp = str_field(body, &["temp_session_id", "tempSessionId"]);
            let sid = str_field(body, &["session_id", "sessionId"]);
            let success = body.get("success").and_then(|v| v.as_bool()).unwrap_or(!sid.is_empty());
            let real = if sid.is_empty() { temp.clone() } else { sid };
            if !temp.is_empty() {
                actions.push(Action::emit(
                    "im-session-remap",
                    json!({ "tempId": temp, "sessionId": real, "success": success }),
                ));
            }
            if !real.is_empty() {
                actions.push(Action::emit(
                    "im-session-started",
                    json!({ "sessionId": real, "tempId": temp, "success": success }),
                ));
            }
        }
        "ChatterBoxSessionAgentListUpdates" => {
            let sid = str_field(body, &["session_id", "sessionId"]);
            if sid.is_empty() {
                return actions;
            }
            // Members coming and going in a chat the user closed: a roster
            // event would open its tab again, so none is kept or sent.
            if state.chat_closed(&sid) {
                state.im_rosters.remove(&sid);
                return actions;
            }
            // The update is a per-agent DELTA (ENTER/LEAVE plus moderator/mute
            // changes), so merge it into the session's roster and emit the full
            // snapshot. Emitting just the delta would wipe everyone else, since the
            // UI replaces the participant list wholesale.
            let agent_id = state.agent_id.clone();
            let (snapshot, self_mod) = {
                let roster = state.im_rosters.entry(sid.clone()).or_default();
                // Prefer the rich `agent_updates` form, falling back to the legacy `updates`.
                if let Some(Value::Object(updates)) = body.get("agent_updates").or_else(|| body.get("updates")) {
                    for (aid, entry) in updates {
                        // There are two wire forms: a map { transition, info:{...} }, or
                        // the legacy bare string "ENTER"/"LEAVE".
                        let (transition, agent_info) = match entry {
                            Value::String(s) => (Some(s.as_str()), None),
                            _ => (entry.get("transition").and_then(|v| v.as_str()), entry.get("info")),
                        };
                        if transition == Some("LEAVE") {
                            roster.participants.remove(aid);
                            continue;
                        }
                        // Only ENTER brings someone in. An entry without it
                        // says something about a member - that a moderator
                        // muted them, say - and about nobody else: taken as an
                        // arrival it left people in the list who had gone, or
                        // had never come.
                        if transition != Some("ENTER") && !roster.participants.contains_key(aid) {
                            continue;
                        }
                        // A delta is per-field: only the changed keys are sent, so MERGE -
                        // overwrite is_moderator/muted only when the update actually carries
                        // them, otherwise keep the prior value. Blindly recomputing would
                        // reset an omitted field to false, dropping a MOD badge or hiding the
                        // local moderator's controls.
                        let prior = roster.participants.get(aid).copied().unwrap_or_default();
                        let has_mod = agent_info.is_some_and(|i| i.get("is_moderator").is_some());
                        let mutes = agent_info.and_then(|i| i.get("mutes"));
                        // LLSD bools sometimes arrive as 0/1 ints (OpenSim), so accept both.
                        let is_mod = if has_mod { truthy(agent_info.and_then(|i| i.get("is_moderator"))) } else { prior.moderator };
                        // Text and voice are muted apart, and a delta names
                        // only the one that changed: the other keeps its value.
                        let muted_now = |kind: &str, before: bool| match mutes.and_then(|m| m.get(kind)) {
                            Some(v) => truthy(Some(v)),
                            None => before,
                        };
                        let entry = RosterEntry {
                            moderator: is_mod,
                            text_muted: muted_now("text", prior.text_muted),
                            voice_muted: muted_now("voice", prior.voice_muted),
                        };
                        roster.participants.insert(aid.clone(), entry);
                        if same_uuid(aid, &agent_id) && has_mod {
                            roster.self_moderator = is_mod;
                        }
                    }
                }
                let snap: Vec<(String, RosterEntry)> =
                    roster.participants.iter().map(|(k, entry)| (k.clone(), *entry)).collect();
                (snap, roster.self_moderator)
            };
            // A private thread has no roster to show: the agents named (the ones
            // still in, and the ones this delta removed) give it away. Keep no
            // state for it, and tell the UI nothing - the tab is the person's.
            let named: Vec<&str> = snapshot
                .iter()
                .map(|(aid, _)| aid.as_str())
                .chain(
                    body.get("agent_updates")
                        .or_else(|| body.get("updates"))
                        .and_then(|u| u.as_object())
                        .into_iter()
                        .flat_map(|u| u.keys().map(String::as_str)),
                )
                .collect();
            if !state.groups.contains(&sid.to_lowercase()) && is_p2p_session(state, &sid, named) {
                state.im_rosters.remove(&sid);
                return actions;
            }
            let mut participants = Vec::new();
            let mut resolve = Vec::new();
            for (aid, entry) in &snapshot {
                let name = state.cached_name(aid).unwrap_or("").to_string();
                if name.is_empty() && !same_uuid(aid, &agent_id) {
                    resolve.push(aid.clone());
                }
                participants.push(json!({
                    "id": aid, "name": name, "online": true, "isModerator": entry.moderator,
                    "muted": entry.text_muted, "voiceMuted": entry.voice_muted,
                }));
            }
            let stype = if state.groups.contains(&sid.to_lowercase()) { "group" } else { "conference" };
            actions.push(Action::emit(
                "im-roster",
                json!({ "sessionId": sid, "type": stype, "title": "", "moderator": self_mod, "participants": participants }),
            ));
            if !resolve.is_empty() {
                actions.push(Action::ResolveNames(resolve));
            }
        }

        // A teleport to another region completes over the EventQueue (flavor=llsd),
        // not UDP. Switch the circuit to the new sim and refresh its caps (which also
        // restarts the EventQueue). The circuit moves only on a real sim change,
        // so a stray duplicate does not move it again.
        "TeleportFinish" => {
            let info = match body.get("Info").and_then(|v| v.as_array()).and_then(|a| a.first()) {
                Some(i) => i,
                None => return actions,
            };
            // An arrival that names another agent is not ours to follow.
            if names_another(info.get("AgentID"), &state.agent_id) {
                return actions;
            }
            let sim_ip = llsd_ip(info.get("SimIP"));
            let sim_port = info.get("SimPort").and_then(|v| v.as_u64()).unwrap_or(0) as u16;
            let seed = info.get("SeedCapability").and_then(|v| v.as_str()).unwrap_or("").to_string();
            if !sim_ip.is_empty() && (sim_ip != state.sim_ip || sim_port != state.sim_port) {
                state.enter_sim(&sim_ip, sim_port);
                actions.push(Action::Retarget {
                    sim_ip: sim_ip.clone(),
                    sim_port,
                    agent_id: state.agent_id.clone(),
                    session_uuid: state.session_uuid.clone(),
                    circuit_code: state.circuit_code,
                });
                if !seed.is_empty() {
                    actions.push(Action::RefreshCaps { seed_url: seed.clone(), sim_ip: sim_ip.clone() });
                }
            }
            // The destination's name only: the session still carries the
            // origin's at this point.
            let mut fin = json!({ "url": seed, "simIp": sim_ip, "simPort": sim_port });
            if let Some(name) = tp_target_region_name(state) {
                fin["regionName"] = json!(name);
            }
            // Consumed: the name must never outlive its own trip (a landmark
            // or lure arrival carries no target of its own to overwrite it).
            // An arrival is followed even when the trip was called off: the
            // avatar has been moved, and the next trip's notes are its own.
            state.teleport_over();
            // Nobody arrives by teleport still sitting on what they left.
            actions.extend(stand_up_on_arrival(state));
            // The old region's objects and neighbours are gone whatever the
            // body says about the destination: a missing RegionHandle must not
            // leave them haunting the new region.
            state.objects.clear();
            state.neighbour_sims.clear();
            state.reset_radar_tracking();
            if let Some((gx, gy)) = llsd_region_grid(info.get("RegionHandle")) {
                state.region_grid_x = gx;
                state.region_grid_y = gy;
                fin["gridX"] = json!(gx);
                fin["gridY"] = json!(gy);
                fin["region"] = json!({ "x": gx, "y": gy, "gridX": gx, "gridY": gy });
            }
            actions.push(Action::emit("teleport-finish", fin));
        }

        // Walking across a region border also comes in via the EventQueue.
        "CrossedRegion" => {
            // Nor is a crossing that names another agent, or another session.
            let who = body.get("AgentData").and_then(|v| v.as_array()).and_then(|a| a.first());
            if names_another(who.and_then(|w| w.get("AgentID")), &state.agent_id)
                || names_another(who.and_then(|w| w.get("SessionID")), &state.session_uuid)
            {
                return actions;
            }
            state.teleport_over(); // whatever was recorded, we're somewhere new now
            let rd = body.get("RegionData").and_then(|v| v.as_array()).and_then(|a| a.first());
            let sim_ip = rd.map(|r| llsd_ip(r.get("SimIP"))).unwrap_or_default();
            let sim_port = rd.and_then(|r| r.get("SimPort")).and_then(|v| v.as_u64()).unwrap_or(0) as u16;
            let seed = rd.and_then(|r| r.get("SeedCapability")).and_then(|v| v.as_str()).unwrap_or("").to_string();
            let (px, py, pz) = vec3(
                body.get("Info").and_then(|v| v.as_array()).and_then(|a| a.first()).and_then(|i| i.get("Position")),
            );
            if let Some((gx, gy)) = rd.and_then(|r| llsd_region_grid(r.get("RegionHandle"))) {
                state.region_grid_x = gx;
                state.region_grid_y = gy;
            }
            if !sim_ip.is_empty() && (sim_ip != state.sim_ip || sim_port != state.sim_port) {
                state.enter_sim(&sim_ip, sim_port);
                actions.push(Action::Retarget {
                    sim_ip: sim_ip.clone(),
                    sim_port,
                    agent_id: state.agent_id.clone(),
                    session_uuid: state.session_uuid.clone(),
                    circuit_code: state.circuit_code,
                });
                if !seed.is_empty() {
                    actions.push(Action::RefreshCaps { seed_url: seed, sim_ip });
                }
            }
            state.objects.clear();
            state.neighbour_sims.clear();
            state.reset_radar_tracking();
            state.last_pos = Some([px, py, pz]);
            actions.push(Action::InterestList360);
            actions.push(Action::emit(
                "position",
                json!({ "position": { "x": px, "y": py, "z": pz }, "region": region_obj(state), "source": "crossing" }),
            ));
        }

        // A neighbour sim announcing itself. No circuit is opened to it (a
        // client that draws no world needs none), but its grid position is
        // kept: once EstablishAgentCommunication brings its seed capability,
        // spatial voice can reach across that border.
        "EnableSimulator" => {
            if let Some(si) = body.get("SimulatorInfo").and_then(|v| v.as_array()).and_then(|a| a.first())
                && let Some((gx, gy)) = llsd_region_grid(si.get("Handle"))
            {
                note_neighbour_sim(state, &llsd_ip(si.get("IP")), inst_i64(si, "Port"), gx, gy);
            }
        }

        // The seed capability for a neighbour sim we saw in EnableSimulator:
        // the missing half for cross-border voice. Fetch that region's voice
        // caps (async - the circuit layer runs it).
        "EstablishAgentCommunication" => {
            let ip_port = body.get("sim-ip-and-port").and_then(|v| v.as_str()).unwrap_or("");
            let seed = body.get("seed-capability").and_then(|v| v.as_str()).unwrap_or("");
            if !ip_port.is_empty() && !seed.is_empty()
                && let Some(&(gx, gy)) = state.neighbour_sims.get(ip_port)
            {
                actions.push(Action::NeighbourVoiceCaps {
                    key: ip_port.to_string(),
                    grid_x: gx,
                    grid_y: gy,
                    seed_url: seed.to_string(),
                    sim_ip: ip_port.split(':').next().unwrap_or("").to_string(),
                });
            }
        }

        // A resident took another display name (or went back to none). The
        // body carries the record a name lookup returns, so the name shown
        // changes at once instead of staying as cached until the next lookup,
        // and nearby chat says who now goes by what.
        "DisplayNameUpdate" => {
            if let Some(agent) = body.get("agent") {
                let id = [body.get("agent_id"), agent.get("id")]
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v.as_str())
                    .map(str::trim)
                    .find(|s| !s.is_empty())
                    .unwrap_or("")
                    .to_string();
                let (display, user, label) = crate::bridge::caps::name_parts(agent);
                // The name they went by until now: the grid's word for it,
                // else the one shown here so far.
                let old = Some(str_field(body, &["old_display_name"]))
                    .filter(|sent| !sent.trim().is_empty())
                    .or_else(|| state.cached_name(&id).map(str::to_string))
                    .unwrap_or_default();
                if !id.is_empty() && !same_uuid(&id, ZERO) && state.set_name(&id, &label) {
                    actions.push(Action::emit(
                        "names-updated",
                        json!({ "names": [{ "id": id, "name": label, "displayName": display, "userName": user }] }),
                    ));
                    // A radar report held for this name goes out now.
                    actions.extend(state.radar_lines_for_resolved_names(radar_alerts()));
                    // Somebody blocked is not announced: the new name is
                    // their own words as much as their chat is.
                    if !state.is_muted_text(&id) {
                        actions.extend(now_known_as_line(&old, &user, &label));
                    }
                }
            }
        }

        // Parcel data arrives here (flavor=llsd), not as a UDP block.
        "ParcelProperties" => {
            if let Some(action) = parcel_from_eq(state, body) {
                actions.push(action);
            }
        }

        // The prim-owner census is UDP-deprecated on SL, so it lands here.
        "ParcelObjectOwnersReply" => {
            let mut ids = Vec::new();
            let owners: Vec<Value> = body
                .get("Data")
                .and_then(|v| v.as_array())
                .map(|rows| {
                    rows.iter()
                        .filter_map(|o| {
                            let id = str_field(o, &["OwnerID", "owner_id"]);
                            if id.is_empty() || is_zero_uuid(&id) {
                                return None;
                            }
                            ids.push(id.clone());
                            Some(json!({
                                "id": id,
                                "isGroup": truthy(o.get("IsGroupOwned")),
                                "count": as_i64(o.get("Count")),
                                "online": truthy(o.get("OnlineStatus")),
                            }))
                        })
                        .collect()
                })
                .unwrap_or_default();
            actions.push(Action::emit("parcel-object-owners", json!({ "owners": owners })));
            if !ids.is_empty() {
                actions.push(Action::ResolveNames(ids));
            }
        }

        // Our own group membership arrives here (flavor=llsd), not over UDP. This
        // caches the agent's group names (so group-owned parcels show a name rather
        // than a UUID) and fills in state.groups for parcel edit-gating.
        "AgentGroupDataUpdate" => {
            let agent = body
                .get("AgentData")
                .and_then(|v| v.as_array())
                .and_then(|a| a.first())
                .and_then(|a| a.get("AgentID"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if !agent.is_empty() && !same_uuid(agent, &state.agent_id) {
                return actions; // this update isn't about us
            }
            let incoming: Vec<Value> = body
                .get("GroupData")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|g| {
                            let id = g.get("GroupID").and_then(|v| v.as_str()).unwrap_or("").to_string();
                            if is_zero_uuid(&id) {
                                return None;
                            }
                            Some(json!({
                                "id": id,
                                "name": g.get("GroupName").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                                "insigniaId": g.get("GroupInsigniaID").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                                "powers": llsd_u64_str(g.get("GroupPowers")),
                                "acceptNotices": g.get("AcceptNotices").and_then(|v| v.as_bool()).unwrap_or(false),
                                "contribution": g.get("Contribution").and_then(|v| v.as_i64()).unwrap_or(0),
                            }))
                        })
                        .collect()
                })
                .unwrap_or_default();
            let groups = merge_group_data(state, incoming);
            actions.push(Action::emit("group-membership", json!({ "groups": groups })));
        }

        // Left or ejected from a group. This is the path that actually fires these
        // days, since the UDP AgentDropGroup is deprecated.
        "AgentDropGroup" => {
            let ad = body
                .get("AgentData")
                .and_then(|v| v.as_array())
                .and_then(|a| a.first())
                .cloned()
                .unwrap_or(Value::Null);
            let agent = ad.get("AgentID").and_then(|v| v.as_str()).unwrap_or("");
            if !agent.is_empty() && !same_uuid(agent, &state.agent_id) {
                return actions; // not about us
            }
            let gid = ad.get("GroupID").and_then(|v| v.as_str()).unwrap_or("").to_string();
            if is_zero_uuid(&gid) {
                return actions;
            }
            let groups = drop_group(state, &gid);
            actions.push(Action::emit("group-membership", json!({ "groups": groups })));
        }

        // A teleport failure also arrives via the EventQueue, so surface it to stop
        // the UI waiting (e.g. an invalid destination -> "invalid_tport").
        "TeleportFailed" => {
            state.teleport_over(); // this trip is over either way
            let reason = body
                .get("Info")
                .and_then(|v| v.as_array())
                .and_then(|a| a.first())
                .and_then(|i| i.get("Reason"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if reason.to_lowercase().contains("could not teleport closer") {
                actions.push(Action::emit("teleport-finish", json!({ "benign": true, "reason": reason })));
            } else {
                actions.push(Action::emit("teleport-failed", json!({ "reason": reason, "source": "eq" })));
            }
        }

        _ => {}
    }
    actions
}

/// ImprovedInstantMessage fan-out, split into its own fn to keep `route` readable.
fn route_im(state: &mut SessionState, decoded: &Value) -> Vec<Action> {
    let mut actions = Vec::new();
    let agent_data = block0(decoded, "AgentData").cloned().unwrap_or(Value::Null);
    let msg = block0(decoded, "MessageBlock").cloned().unwrap_or(Value::Null);

    let from_id = inst_str(&agent_data, "AgentID");
    let to_id = inst_str(&msg, "ToAgentID");
    let from_group = msg.get("FromGroup").and_then(|v| v.as_bool()).unwrap_or(false);
    let dialog = inst_i64(&msg, "Dialog");
    let im_id = inst_str(&msg, "ID");
    let offline = inst_i64(&msg, "Offline");
    let from_name = inst_text(&msg, "FromAgentName");
    let text = inst_text(&msg, "Message");
    let bucket = inst_text(&msg, "BinaryBucket");
    const ZERO: &str = "00000000-0000-0000-0000-000000000000";

    if from_id.is_empty() {
        return actions;
    }
    // A group notice (32 live, 37 answering our GroupNoticeRequest) carries
    // the group - or, on some grids, the notice's author, who may well be us -
    // in AgentID. It is never an echo of something we sent, so it skips the
    // self filter every other IM gets; the reference viewer never drops a
    // notice over its sender either. Without this, re-reading a notice we
    // posted ourselves timed out with "the group server did not answer".
    let is_group_notice = matches!(dialog, 32 | 37);
    // What an object sends - its message (19, or 31 as an alert) and an item
    // it hands over (9) - carries the object's OWNER in AgentID. For the
    // user's own vendor, rental box or security orb that owner is the user,
    // and such a line is no echo either.
    let object_im = matches!(dialog, 9 | 19 | 31);
    // A message box (1) and a link to follow (28) are the grid's own, whoever
    // AgentID names.
    let grid_box = matches!(dialog, 1 | 28);
    if !is_group_notice && !object_im && !grid_box && same_uuid(&from_id, &state.agent_id) {
        return actions;
    }
    let is_session = from_group || dialog == 15 || dialog == 16 || dialog == 17;
    if !to_id.is_empty() && !same_uuid(&to_id, &state.agent_id) && !same_uuid(&to_id, ZERO) && !is_session {
        return actions;
    }

    // Nothing unsolicited gets through from a blocked sender: messages, typing,
    // offers, invites. Replies to things WE sent (inventory 5/6, teleport 23/24,
    // friendship 39/40) still land - we asked for those. The ID field
    // names the object for an object IM (dialog 19, or 31 for its alert form)
    // and the group for session chat, so a blocked object or group is checked
    // there. AgentID is the owner for an object IM and the group for a group
    // invitation (3), so the sender check covers a blocked owner or group.
    // A name blocked as a name silences whatever is signed with it. And a
    // group invitation gives no id for the resident who sent it, only their
    // name: a blocked resident's is met by that.
    let is_reply_dialog = matches!(dialog, 5 | 6 | 23 | 24 | 39 | 40);
    if !is_reply_dialog
        && (state.is_muted_text(&from_id)
            || (matches!(dialog, 19 | 31) && state.is_muted(&im_id))
            || (is_session && state.is_muted_text(&im_id))
            || state.is_muted_name(&from_name)
            || (dialog == 3 && state.is_muted_account(&from_name)))
    {
        // A resident's offer (4) is in the inventory before its message is
        // here, so from a blocked sender it goes to Trash unseen. Nothing is
        // answered: an object's offer and a friendship offer leave nothing
        // behind, and stay without a reply like every other message.
        if dialog == 4 {
            let offered = offered_object_id(&inst_bytes(&msg, "BinaryBucket"));
            if let Some(object_id) = offered.filter(|id| !is_zero_uuid(id)) {
                actions.push(Action::DiscardOffer { object_id });
            }
        }
        return actions;
    }

    // A message kept while the account was offline carries the second it was
    // sent. The same stored message handed over a second time is dropped
    // here, so it is shown - and written to the chat log - once.
    let sent_at = inst_i64(&msg, "Timestamp");
    let stored = offline != 0 && sent_at > 0;
    if stored && state.offline_replay(&from_id, dialog, sent_at, &im_id, &text) {
        return actions;
    }

    // A notice's bucket is read before the name cache: its group id tells
    // whether AgentID is the group (the usual case) or the author. Filing the
    // author's name under the group's id would mislabel the group, and make
    // every later notice from it look like it came from the first author seen.
    let notice_bucket = if is_group_notice {
        Some(parse_group_notice_bucket(&inst_bytes(&msg, "BinaryBucket")))
    } else {
        None
    };
    let notice_from_group = notice_bucket
        .as_ref()
        .is_some_and(|(_, group, _)| is_zero_uuid(group) || same_uuid(group, &from_id));
    // FromAgentName is not AgentID's name for an object's IM (a task inventory
    // offer 9, a script's message 19, its alert form 31: the OBJECT is named,
    // the owner is AgentID) nor for a group invitation (3: the inviter is
    // named, the group is AgentID). Filing those under the id labelled the
    // owner with the object's name (or the group with the inviter's) for the
    // rest of the session, so they are shown as sent and neither cached nor
    // looked up as an avatar. The same goes for a packet the grid signs with
    // its own name under a resident's id.
    let grid_named = grid_signed(&from_name);
    let wire_named = notice_from_group || object_im || dialog == 3 || grid_named;
    // The grid speaking to the user, in no conversation: a message box, a
    // link to follow (its address rides in the bucket), or a plain IM from
    // nobody (AgentID null). It gets the system chat line, never an IM tab,
    // and the name on the packet is not filed under the id. A box that does
    // name a resident says whose it is.
    let from_nobody = is_zero_uuid(&from_id);
    if grid_box || (from_nobody && matches!(dialog, 0 | 21)) {
        let mut line = text.trim().to_string();
        if dialog == 28 && !bucket.trim().is_empty() {
            line = format!("{line} {}", bucket.trim()).trim().to_string();
        }
        if !line.is_empty() {
            let signer = from_name.trim();
            if !from_nobody && !signer.is_empty() && !same_uuid(&from_id, &state.agent_id) {
                line = format!("{signer}: {line}");
            }
            actions.push(system_chat(&line));
        }
        return actions;
    }
    // The grid's word about the conversation with a resident - that they are
    // not online and the message is kept for them - comes under that
    // resident's id: as dialog 21, or as a plain IM to the user signed with
    // the grid's own name. It is a notice in that conversation, not a line the
    // resident said: no unread count, no log line.
    if dialog == 21 || (dialog == 0 && !from_group && grid_named && same_uuid(&to_id, &state.agent_id)) {
        if !text.trim().is_empty() {
            actions.push(Action::emit(
                "im-session-notice",
                json!({ "sessionId": xor_session_id(&state.agent_id, &from_id), "text": text.trim() }),
            ));
        }
        return actions;
    }
    if !wire_named {
        state.cache_name(&from_id, &from_name);
    }
    let display = if wire_named {
        from_name.clone()
    } else {
        state.cached_name(&from_id).unwrap_or(&from_name).to_string()
    };

    // Typing pings, for non-session IMs.
    if (dialog == 41 || dialog == 42) && !is_session {
        actions.push(Action::emit(
            "im-typing",
            json!({
                "sessionId": xor_session_id(&state.agent_id, &from_id),
                "fromId": &from_id, "fromName": &display, "typing": dialog == 41,
            }),
        ));
        return actions;
    }

    match dialog {
        // A plain IM addressed to nobody (ToAgentID null) is a message to
        // everyone: an estate manager's "Message estate", which the sim fans
        // out to every agent in the estate. It belongs in nearby chat under
        // the sender's name, as a framed region-message line, and never
        // opens an IM tab.
        0 if !to_id.is_empty() && is_zero_uuid(&to_id) && !from_group => {
            if text.trim().is_empty() {
                return actions;
            }
            actions.push(Action::emit(
                "chat",
                json!({
                    "kind": "region-message", "scope": "estate",
                    "fromId": &from_id, "fromName": &display, "text": text.trim(),
                    "type": "normal", "source": "region", "ownerId": "", "channel": 0,
                    "outgoing": false, "emote": false,
                }),
            ));
            return actions;
        }
        24 => {
            actions.push(Action::emit("teleport-declined", json!({ "fromId": &from_id, "fromName": &display })));
            return actions;
        }
        23 => {
            actions.push(Action::emit("teleport-accepted", json!({ "fromId": &from_id, "fromName": &display })));
            return actions;
        }
        // An offer, or a summons (25: a lure sent by the grid's staff). Both
        // carry their lure and its destination the same way, and both are the
        // user's to answer; `godlike` says which it is, for the answer.
        22 | 25 => {
            actions.push(Action::emit(
                "teleport-offer",
                json!({
                    "fromId": &from_id, "fromName": &display,
                    "message": strip_slurl(&text), "lureId": &im_id,
                    "location": parse_lure_bucket(&bucket).unwrap_or(Value::Null),
                    "rawMessage": &text, "godlike": dialog == 25,
                }),
            ));
            return actions;
        }
        26 => {
            actions.push(Action::emit(
                "teleport-request",
                json!({ "fromId": &from_id, "fromName": &display, "message": text.trim(), "lureId": &im_id }),
            ));
            return actions;
        }
        // A group notice (32, or 37 when re-requested): "Subject|Body" in the
        // message text, the group id and an optional inventory attachment in
        // the binary bucket. It gets an Events-tab card of its own instead of
        // drowning in group chat.
        32 | 37 => {
            let (has_attachment, bucket_group, item_name) = notice_bucket.unwrap_or_default();
            // The sender's name rides in FromAgentName; the group is named by
            // the bucket (fall back to the from id, which most grids set to
            // the group). Only an AgentID that is not the group is an avatar
            // worth a name lookup.
            let group_id = if is_zero_uuid(&bucket_group) {
                from_id.clone()
            } else {
                bucket_group
            };
            if state.is_muted_text(&group_id) {
                return actions; // the group itself is blocked
            }
            // A notice names its author and, where AgentID is the group,
            // gives no id for them: a blocked resident's is met by name. One
            // the user asks to read (37) is theirs to read all the same.
            if dialog == 32 && state.is_muted_account(&from_name) {
                return actions;
            }
            let (subject, body) = split_notice_text(&text);
            // A notice we asked for by id (37 answers GroupNoticeRequest) is
            // read in the group profile's Notices tab, not pushed as an Events
            // card - and it skips the replay guard below, which would otherwise
            // swallow a re-read of a notice that also arrived live.
            if dialog == 37 {
                if !notice_from_group {
                    actions.push(Action::ResolveNames(vec![from_id.clone()]));
                }
                let mut payload = json!({
                    "noticeId": im_id.to_ascii_lowercase(),
                    "groupId": &group_id, "groupName": group_name_of(state, &group_id),
                    "fromId": &from_id, "fromName": &display,
                    "subject": subject, "text": body, "hasAttachment": has_attachment,
                });
                if has_attachment {
                    payload["attachment"] = json!({
                        "itemName": item_name, "fromId": &group_id, "transactionId": &im_id,
                    });
                }
                actions.push(Action::emit("group-notice-detail", payload));
                return actions;
            }
            // Notices can replay (online + offline delivery); one card is enough.
            if state.is_duplicate_im(&format!("group-notice\0{im_id}\0{text}")) {
                return actions;
            }
            if !notice_from_group {
                actions.push(Action::ResolveNames(vec![from_id.clone()]));
            }
            let mut payload = json!({
                "kind": "group-notice",
                "fromId": &from_id, "fromName": &display,
                "groupId": &group_id, "groupName": group_name_of(state, &group_id),
                "subject": subject, "text": body,
                "type": "group-notice", "source": "system", "channel": 0,
            });
            if has_attachment {
                // The accept/decline reply (dialog 33/34) is addressed to the
                // group id, carrying this IM's id as the transaction.
                payload["prompt"] = json!({
                    "type": "group-notice-attachment",
                    "fromId": &group_id, "fromName": &display,
                    "itemName": item_name,
                    "transactionId": &im_id, "resolved": false, "response": "",
                });
            }
            actions.push(Action::emit("event", payload));
            return actions;
        }

        // Inventory offered by a resident (4) or by an object's script (9).
        // These used to fall through to the plain-IM path, so the offer showed
        // up as a message with the location blob in it and no way to answer.
        // The IM ID is the transaction id the accept/decline reply must carry.
        4 | 9 => {
            let from_task = dialog == 9;
            let item = offer_item_name(&text);
            // A resident offer's bucket is binary: asset type (1 byte) then the
            // item's UUID - the item is already in our inventory, and a decline
            // is supposed to move it to Trash. Task offers only carry the type.
            let item_id = if from_task {
                String::new()
            } else {
                offered_object_id(&inst_bytes(&msg, "BinaryBucket")).unwrap_or_default()
            };
            let args = json!({ "name": &display, "item": &item });
            let line = match (from_task, item.is_empty()) {
                (true, false) => UiText::new("events.objectOfferedItem", args),
                (true, true) => UiText::new("events.objectOfferedSomething", args),
                (false, false) => UiText::new("events.offeredItem", args),
                (false, true) => UiText::new("events.offeredSomething", args),
            };
            // A task offer's AgentID is the object's owner, already labelled by
            // the object's name here: no avatar lookup for it.
            if !from_task {
                actions.push(Action::ResolveNames(vec![from_id.clone()]));
            }
            let mut payload = json!({
                "kind": "interactive-prompt", "fromId": &from_id, "fromName": &display,
                "type": "inventory-offer", "source": "system", "channel": 0,
                "prompt": {
                    "type": "inventory-offer", "fromId": &from_id, "fromName": &display,
                    "fromTask": from_task, "itemName": item, "itemId": item_id,
                    "transactionId": &im_id, "resolved": false, "response": "",
                }
            });
            line.fields(&mut payload, "text");
            actions.push(Action::emit("event", payload));
            return actions;
        }
        // The other party answered an inventory offer we sent.
        5 => {
            actions.push(system_line(UiText::new("events.offerAcceptedBy", json!({ "name": &display }))));
            return actions;
        }
        6 => {
            actions.push(system_line(UiText::new("events.offerDeclinedBy", json!({ "name": &display }))));
            return actions;
        }
        // Friendship offer (38): here the IM ID is the transaction id to accept or decline.
        38 => {
            actions.push(Action::ResolveNames(vec![from_id.clone()]));
            let mut payload = json!({
                "kind": "interactive-prompt", "fromId": &from_id, "fromName": &display,
                "text": &text,
                "type": "friendship", "source": "system", "channel": 0,
                "prompt": {
                    "type": "friendship-offer", "fromId": &from_id, "fromName": &display,
                    "transactionId": &im_id, "resolved": false, "response": "",
                }
            });
            if text.trim().is_empty() {
                UiText::new("friends.offeredFriendship", json!({ "name": &display }))
                    .fields(&mut payload, "text");
            }
            actions.push(Action::emit("event", payload));
            return actions;
        }
        // Friendship accepted (39) or declined (40). The roster is frontend-owned,
        // so an accept also hands over the new friend, and we ask the sim whether
        // they are online - the grid does not volunteer that on its own here.
        39 => {
            actions.push(Action::ResolveNames(vec![from_id.clone()]));
            actions.push(Action::emit("buddy-added", json!({ "id": &from_id, "name": &display })));
            if !state.agent_id.is_empty() {
                actions.push(Action::send(
                    "GenericMessage",
                    json!({
                        "AgentData": [{ "AgentID": state.agent_id, "SessionID": state.session_uuid, "TransactionID": ZERO }],
                        "MethodData": [{ "Method": B64.encode(b"requestonlinenotification\0"), "Invoice": ZERO }],
                        "ParamList": [{ "Parameter": B64.encode(format!("{from_id}\0").as_bytes()) }],
                    }),
                    true,
                ));
            }
            actions.push(system_line(UiText::new("friends.nowFriend", json!({ "name": &display }))));
            return actions;
        }
        40 => {
            actions.push(system_line(UiText::new("friends.offerDeclinedBy", json!({ "name": &display }))));
            return actions;
        }
        // A script's message (19) or alert (31): the object speaks, its owner
        // is AgentID and its own id rides in the ID field (a region without
        // that code leaves it null; the reference viewer then keys the line by
        // owner XOR session, as any unique non-owner id will do). It is shown
        // as object chat, the way ChatFromSimulator's object lines are - it
        // used to fall through to the P2P path and open an IM tab with the
        // owner, or a phantom group session for a group-owned object.
        19 | 31 => {
            if text.trim().is_empty() {
                return actions;
            }
            let object_id = if im_id.is_empty() || same_uuid(&im_id, ZERO) {
                xor_session_id(&from_id, &state.session_uuid)
            } else {
                im_id.clone()
            };
            actions.push(Action::emit(
                "chat",
                json!({
                    "fromId": object_id,
                    "fromName": &display,
                    "text": &text,
                    "type": "normal",
                    "source": "object",
                    "ownerId": &from_id,
                    "ownerIsGroup": from_group,
                    "channel": 0,
                    "outgoing": false,
                    "emote": is_emote(&text),
                    // 31 is the alert form (a modal in the reference viewer);
                    // the UI may set it apart, the payload is otherwise the same.
                    "alert": dialog == 31,
                }),
            ));
            return actions;
        }
        // A group invitation: the group is AgentID, the inviter is only named
        // in FromAgentName, and the bucket is exactly [S32 big-endian
        // membership fee][role uuid]. The accept/decline reply goes to the
        // group with this IM's id as the transaction. Like the reference
        // viewer (FIRE-20385) an invitation to a group we are already in is
        // dropped: there is nothing to answer.
        3 => {
            let raw_bucket = inst_bytes(&msg, "BinaryBucket");
            if raw_bucket.len() != 20 {
                return actions; // malformed: the reference viewer drops it too
            }
            // A blocked group was already dropped by the sender check above.
            if state.groups.contains(&from_id.to_lowercase()) {
                return actions;
            }
            // Online and offline delivery can both carry it; one card is enough.
            if state.is_duplicate_im(&format!("group-invite\0{im_id}")) {
                return actions;
            }
            let fee = i32::from_be_bytes([raw_bucket[0], raw_bucket[1], raw_bucket[2], raw_bucket[3]]) as i64;
            let mut role = [0u8; 16];
            role.copy_from_slice(&raw_bucket[4..20]);
            let role_id = crate::bridge::objects::id_string(&role);
            let group_name = group_name_of(state, &from_id);
            let message = text.trim().to_string();
            let mut payload = json!({
                "kind": "interactive-prompt", "fromId": &from_id, "fromName": &display,
                "groupId": &from_id, "groupName": &group_name,
                "text": &message,
                "type": "group-invitation", "source": "system", "channel": 0,
                "prompt": {
                    "type": "group-invitation", "groupId": &from_id, "groupName": &group_name,
                    "fromName": &display, "transactionId": im_id.to_ascii_lowercase(),
                    "fee": fee, "roleId": role_id, "message": &message,
                    "resolved": false, "response": "",
                }
            });
            if message.is_empty() {
                let line = UiText::new("groups.invitedBy", json!({ "name": &display }));
                line.fields(&mut payload, "text");
                line.fields(&mut payload["prompt"], "message");
            }
            actions.push(Action::emit("event", payload));
            return actions;
        }
        _ => {}
    }

    if text.trim().is_empty() {
        return actions;
    }

    let session_im_id = if !im_id.is_empty() && !same_uuid(&im_id, ZERO) { im_id.clone() } else { String::new() };
    // A session-flavoured IM whose id is really our private thread with the
    // sender (id = us XOR them) is a P2P line, not a conference.
    let is_session = is_session && (from_group || !is_p2p_session(state, &session_im_id, [from_id.as_str()]));
    // A line from a chat the user closed (see the EventQueue's
    // ChatterBoxInvitation, the usual way back in): dropped, and the grid is
    // told again that we have left.
    if is_session && state.chat_closed(&session_im_id) {
        actions.push(state.refuse_closed_chat(&session_im_id));
        return actions;
    }
    if is_session && !session_im_id.is_empty() {
        // A session line can arrive over both transports (the EventQueue's
        // ChatterBoxInvitation carries the first message, UDP the rest), so only
        // the cross-transport echo is suppressed. A repeat on the same transport
        // is a resident really saying the same thing twice - wire resends are
        // already filtered at the circuit by sequence number.
        let base = format!("{session_im_id}\0{from_id}\0{text}");
        let eq_first = state.take_im(&format!("eq\0{base}"));
        // Noted even when this copy is the echo: an unacked long-poll re-sent
        // after a connection drop replays the EventQueue copy AFTER this one,
        // and that replay is recognised by the UDP record it finds here.
        state.note_im(&format!("udp\0{base}"));
        if eq_first {
            return actions;
        }
    }

    // The packet names the sender by legacy name; the display label may differ.
    // Both ride along, so the UI can show one and file the log under the other.
    // (The key is only set when known: the UI merges it over what it has.)
    let mut participant = json!({ "id": &from_id, "name": &display });
    if !from_name.trim().is_empty() {
        participant["userName"] = json!(&from_name);
    }
    if offline == 0 {
        participant["online"] = json!(true);
    }
    let msg_im_id = if is_session && !session_im_id.is_empty() { &session_im_id } else { &im_id };
    let mut payload = json!({
        "participant": participant,
        "message": {
            "imId": msg_im_id, "fromId": &from_id, "fromName": &display,
            "text": &text, "outgoing": false, "emote": is_emote(&text),
        }
    });
    // A stored message is dated by when it was sent, not by when it was
    // fetched: that is the time the thread shows and the chat log records.
    if stored {
        payload["message"]["timestamp"] = json!(sent_at.saturating_mul(1000));
        payload["message"]["offline"] = json!(true);
    }

    if is_session && !session_im_id.is_empty() {
        let is_group = state.groups.contains(&session_im_id.to_lowercase()) || from_group;
        let stype = if is_group { "group" } else { "conference" };
        // No usable name in the bucket: an empty title, which the interface
        // fills with its "Group chat" / "Conference" stand-in in its own
        // language until the grid names the session.
        let title = if !bucket.trim().is_empty() && !looks_uuid_or_b64(&bucket) {
            bucket.clone()
        } else {
            String::new()
        };
        payload["sessionId"] = json!(&session_im_id);
        payload["session"] = json!({ "id": &session_im_id, "type": stype, "title": title });
    } else {
        payload["sessionId"] = json!(xor_session_id(&state.agent_id, &from_id));
        // The line stands in the private conversation from here on. A stored
        // copy of it that the conversation is already showing as history
        // gives way: the message names it, and the interface takes it out.
        let said_at = if stored { (sent_at as u64).saturating_mul(1000) } else { state.now_ms };
        if let Some(copy) = state.im_threads.said(&from_id, false, said_at, &text) {
            payload["message"]["supersedes"] = json!(copy);
        }
    }

    actions.push(Action::emit("im", payload));
    actions
}

#[cfg(test)]
#[path = "../tests/bridge/session.rs"]
mod tests;
