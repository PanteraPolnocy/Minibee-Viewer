//! EventQueueGet long-poll (the engine path). We poll the region's EventQueue
//! capability and fan the resulting LLSD events out through the session engine:
//! chat sessions, and the teleports and region crossings that arrive nowhere
//! else.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tauri::AppHandle;
use tokio::task::JoinHandle;

use crate::bridge::circuit::Session;
use crate::bridge::proxy;
use crate::codec;
use crate::uitext::UiText;

/// The sim is supposed to hold a poll open for ~20-30s. If a "no events" signal
/// (timeout, 499, 5xx, or empty body) comes back sooner than that, we treat it as a
/// real error and back off instead of hammering the sim.
const MIN_HOLD_SECS: f64 = 10.0;
/// The backoff after an error grows as 1 + n*3 seconds. After 15 errors in a
/// row (~5 minutes) the queue counts as down, and the wait stops growing.
const MAX_ERRORS: u32 = 15;
/// The closing `done` post is a courtesy to a region we may already have left,
/// so it gets a short leash.
const DONE_TIMEOUT: Duration = Duration::from_secs(5);

/// What one request to the queue came to.
#[derive(Debug, PartialEq)]
enum Poll {
    /// An event reply.
    Events(Value),
    /// The sim's "no events". `answered` when the sim said so itself, not
    /// when a connection ran out after the full hold.
    Quiet { answered: bool },
    /// A failure: counted, and waited after.
    Failed,
    /// The queue is gone (404).
    Gone,
}

/// Judge one request: `answer` is the status, body and content type that came
/// back (None when the request itself failed), `held_full` whether that took
/// as long as the sim holds a poll open.
fn judge(answer: Option<(u16, &str, &str)>, held_full: bool) -> Poll {
    // What is "no events" after the full hold is a failure sooner than that.
    let quiet = |answered: bool| if held_full { Poll::Quiet { answered } } else { Poll::Failed };
    let Some((status, body, content_type)) = answer else {
        return quiet(false);
    };
    if status == 404 {
        return Poll::Gone;
    }
    if status == 499 || status >= 500 || body.trim().is_empty() {
        return quiet(true);
    }
    if !(200..300).contains(&status) {
        return Poll::Failed;
    }
    // A 2xx whose body is not an event reply (a proxy's HTML page, a bare
    // undef) is no zero-event tick either: it takes the same path, so a sim
    // that keeps answering that way is not asked again without a pause.
    let parsed = codec::llsd::parse(body, content_type).unwrap_or(Value::Null);
    if eq_reply_usable(&parsed) {
        Poll::Events(parsed)
    } else {
        quiet(true)
    }
}

/// What a failed poll leads to.
#[derive(Debug, PartialEq)]
enum AfterFailure {
    /// Wait, and ask again.
    Retry,
    /// The queue is down under a circuit that still answers: the user is
    /// told that live updates are out, and the queue is asked on.
    Down,
    /// The poll is a left region's, or a session's that is over: it ends
    /// without a word.
    End,
    /// The queue is down and the circuit silent as well: the session is lost.
    Lost,
}

/// Failures in a row mean the queue is down - whether that is worth telling
/// the user they are disconnected is another question. Most of what a session
/// needs runs over UDP: with the circuit still answering, a queue that is down
/// costs teleports, chat sessions and live updates, not the session, so that
/// is a banner and not a disconnect. A poll whose cap is no longer the
/// session's is a leftover from a region we've left, and a session that is no
/// longer the live one (logged out, replaced by a reconnect) has nothing to
/// tell the UI at all.
fn after_failure(errors: u32, current: bool, live: bool, circuit_alive: bool) -> AfterFailure {
    if errors < MAX_ERRORS {
        AfterFailure::Retry
    } else if !current || !live {
        AfterFailure::End
    } else if circuit_alive {
        AfterFailure::Down
    } else {
        AfterFailure::Lost
    }
}

/// The wait after a failure that `errors` others came before, without a good
/// poll between them.
fn pause_after(errors: u32) -> Duration {
    Duration::from_secs(1 + 3 * u64::from(errors.min(MAX_ERRORS - 1)))
}

/// What the poll task and its owner (the session) share: the last ack the sim
/// gave us, and whether the poll is still worth saying goodbye to.
struct Shared {
    ack: Mutex<Option<i64>>,
    /// Cleared by the task when it ends on its own (404, gave up), so the
    /// session does not post a `done` for a queue that already told us it's gone.
    alive: AtomicBool,
}

/// One EventQueue poll as the session sees it: enough to send the closing
/// `done: true` request when the poll is replaced or the session closes.
pub struct EqPoll {
    ua: String,
    cap_url: String,
    agent_session_id: String,
    shared: Arc<Shared>,
}

impl EqPoll {
    /// Whether this poll is still asking the queue at `cap_url`.
    pub(crate) fn polls(&self, cap_url: &str) -> bool {
        self.cap_url == cap_url && self.shared.alive.load(Ordering::SeqCst)
    }
}

/// A 2xx reply we can act on: an LLSD map carrying `events` and/or an `id`.
fn eq_reply_usable(parsed: &Value) -> bool {
    match parsed.as_object() {
        Some(m) => ["events", "Events", "id", "ID"].iter().any(|k| m.contains_key(*k)),
        None => false,
    }
}

fn session_headers(agent_session_id: &str) -> Vec<(String, String)> {
    if agent_session_id.is_empty() {
        Vec::new()
    } else {
        vec![("X-SecondLife-Session-ID".to_string(), agent_session_id.to_string())]
    }
}

/// Start the EventQueue long-poll against `cap_url` and install it on the
/// session, replacing (and saying `done` to) whichever poll ran before.
pub fn start(app: AppHandle, session: Arc<Session>, ua: String, cap_url: String, agent_session_id: String) {
    // A poll that is on this very queue already stays: to replace it would be
    // to say `done` to the queue the new poll then asks.
    if session.polls_event_queue(&cap_url) {
        crate::dlog!("eventqueue: already polling {}", crate::bridge::util::log_host(&cap_url));
        return;
    }
    let shared = Arc::new(Shared { ack: Mutex::new(None), alive: AtomicBool::new(true) });
    let poll = EqPoll {
        ua: ua.clone(),
        cap_url: cap_url.clone(),
        agent_session_id: agent_session_id.clone(),
        shared: shared.clone(),
    };
    let handle = spawn(app, session.clone(), ua, cap_url, agent_session_id, shared);
    session.set_eq_task(handle, poll);
}

/// Claim the sign-off for a poll: the ack to send if it was still alive, None
/// when it already ended on its own or was signed off before.
fn claim_sign_off(shared: &Shared) -> Option<Option<i64>> {
    if !shared.alive.swap(false, Ordering::SeqCst) {
        return None;
    }
    Some(*shared.ack.lock().unwrap())
}

/// Tell the sim we are leaving this queue: one last request with `done: true`
/// and the latest ack, the way the classic viewer's poll signed off. Fire and
/// forget - the region may already be behind us - and a no-op for a poll that
/// ended by itself. Skipped quietly when there is no runtime to spawn on.
pub fn send_done(poll: EqPoll) {
    let Some(ack) = claim_sign_off(&poll.shared) else {
        return;
    };
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    rt.spawn(async move {
        crate::dlog!("eventqueue: signing off (done) on {}", crate::bridge::util::log_host(&poll.cap_url));
        let (pin, _) = proxy::simhost_pin(&poll.cap_url, "").await;
        let _ = proxy::exchange(
            &poll.ua,
            "POST",
            &poll.cap_url,
            &request_body(ack, true),
            "application/llsd+xml",
            &session_headers(&poll.agent_session_id),
            pin,
            DONE_TIMEOUT,
            true,
        )
        .await;
    });
}

/// The queue answers again: the banner goes back to what the region's
/// capabilities say.
fn say_queue_up(app: &AppHandle, session: &Session) {
    if session.is_live(app) {
        crate::bridge::caps::emit_caps_status(app, Some(&session.caps_map()), "eventqueue");
    }
}

/// Spawn the EventQueue long-poll. Each request holds for up to 90s. The poll
/// ends by itself when its queue is gone (404), when it keeps failing for a
/// region the session has left or for a session that is over, and when the
/// circuit has gone silent as well. A queue that keeps failing under a
/// circuit that answers is asked on: nothing else brings a teleport's or a
/// region crossing's answer, and the banner it raised goes when the queue
/// answers again.
fn spawn(
    app: AppHandle,
    session: Arc<Session>,
    ua: String,
    cap_url: String,
    agent_session_id: String,
    shared: Arc<Shared>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        crate::dlog!("eventqueue: started");
        let mut ack: Option<i64> = None;
        let mut errors = 0u32;
        // Whether this poll has the banner up for a queue that is down.
        let mut down = false;
        let headers = session_headers(&agent_session_id);

        loop {
            let (pin, _) = proxy::simhost_pin(&cap_url, "").await;
            let started = Instant::now();
            let result = proxy::exchange(
                &ua,
                "POST",
                &cap_url,
                &request_body(ack, false),
                "application/llsd+xml",
                &headers,
                pin,
                Duration::from_secs(90),
                true,
            )
            .await;
            let held_full = started.elapsed().as_secs_f64() >= MIN_HOLD_SECS;
            let answer = result.as_ref().ok().map(|ex| (ex.status, ex.body.as_str(), ex.content_type.as_str()));

            let parsed = match judge(answer, held_full) {
                Poll::Events(parsed) => parsed,
                Poll::Quiet { answered } => {
                    errors = 0;
                    if answered && down {
                        down = false;
                        say_queue_up(&app, &session);
                    }
                    continue;
                }
                // A 404 is normally benign: the region changed and the sim
                // cancelled the old poll, which ends here without a word. In
                // case it was the queue the session runs on that expired, the
                // region's capabilities are asked again - a bounded number of
                // times - and the queue they name is polled anew. When that
                // cannot be done, the user is told that live updates are out.
                Poll::Gone => {
                    crate::dlog!("eventqueue: 404 (cap gone) on {}", crate::bridge::util::log_host(&cap_url));
                    // The queue is gone; there is nobody left to say `done` to.
                    shared.alive.store(false, Ordering::SeqCst);
                    if !session.is_current_eq(&cap_url) {
                        crate::dlog!("eventqueue: 404 on a queue the session has left - stopping quietly");
                    } else if session.recover_eq(&app) {
                        crate::dlog!("eventqueue: 404 - the region's capabilities are asked again");
                    } else if session.is_live(&app) {
                        crate::dlog!("eventqueue: 404 and nothing left to try - live updates are out");
                        crate::bridge::caps::emit_event_queue_down(&app, &session.caps_map(), false);
                    }
                    break;
                }
                Poll::Failed => {
                    crate::dlog!(
                        "eventqueue: poll failed (status {}), {errors} failure(s) before it",
                        answer.map_or(0, |(status, _, _)| status)
                    );
                    let current = session.is_current_eq(&cap_url);
                    match after_failure(errors, current, session.is_live(&app), session.circuit_alive()) {
                        AfterFailure::Retry => {}
                        AfterFailure::Down => {
                            if !down {
                                down = true;
                                crate::dlog!("eventqueue: down under a live circuit - degraded, not lost; asking on");
                                crate::bridge::caps::emit_event_queue_down(&app, &session.caps_map(), true);
                            }
                        }
                        AfterFailure::End => {
                            crate::dlog!("eventqueue: gave up on a queue that is no longer the live session's");
                            break;
                        }
                        AfterFailure::Lost => {
                            crate::dlog!("eventqueue: gave up and the circuit is silent -> session-lost");
                            let mut lost = json!({});
                            UiText::new("session.lostConnection", json!({})).fields(&mut lost, "reason");
                            session.emit_live(&app, "session-lost", lost);
                            break;
                        }
                    }
                    tokio::time::sleep(pause_after(errors)).await;
                    errors += 1;
                    continue;
                }
            };
            errors = 0;
            session.note_eq_healthy();
            if down {
                down = false;
                say_queue_up(&app, &session);
            }

            if let Some(id) = parsed.get("id").or_else(|| parsed.get("ID")).and_then(|v| v.as_i64()) {
                ack = Some(id);
                *shared.ack.lock().unwrap() = ack;
            }
            let events = parsed
                .get("events")
                .or_else(|| parsed.get("Events"))
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            crate::dlog!("eventqueue: poll ok, {} event(s)", events.len());
            for ev in events {
                let name = ev
                    .get("message")
                    .or_else(|| ev.get("Message"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let body = ev.get("body").or_else(|| ev.get("Body")).cloned().unwrap_or(Value::Null);
                if !name.is_empty() {
                    session.handle_eq_event(&app, &name, &body).await;
                }
            }
        }
        // This poll ended on its own; the session must not post a `done` for it later.
        shared.alive.store(false, Ordering::SeqCst);
        crate::dlog!("eventqueue: stopped");
    })
}

fn request_body(ack: Option<i64>, done: bool) -> String {
    let done = if done { 1 } else { 0 };
    match ack {
        Some(a) => format!("<llsd><map><key>ack</key><integer>{a}</integer><key>done</key><boolean>{done}</boolean></map></llsd>"),
        None => format!("<llsd><map><key>ack</key><undef /><key>done</key><boolean>{done}</boolean></map></llsd>"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn request_body_shapes() {
        assert!(request_body(None, false).contains("<undef"));
        assert!(request_body(None, false).contains("<boolean>0</boolean>"));
        assert!(request_body(Some(7), false).contains("<integer>7</integer>"));
        // The sign-off keeps the last ack and flips done.
        let bye = request_body(Some(7), true);
        assert!(bye.contains("<integer>7</integer>"));
        assert!(bye.contains("<boolean>1</boolean>"));
    }

    #[test]
    fn only_an_event_reply_counts_as_usable() {
        assert!(eq_reply_usable(&json!({ "id": 3, "events": [] })));
        assert!(eq_reply_usable(&json!({ "id": 3 })));
        assert!(eq_reply_usable(&json!({ "Events": [] })));
        // Not LLSD at all, an undef, or a map with nothing we know: a failed poll.
        assert!(!eq_reply_usable(&Value::Null));
        assert!(!eq_reply_usable(&json!("<html>gateway</html>")));
        assert!(!eq_reply_usable(&json!({})));
        assert!(!eq_reply_usable(&json!({ "error": "nope" })));
    }

    #[test]
    fn a_poll_signs_off_once_and_only_while_alive() {
        let shared = Shared { ack: Mutex::new(Some(9)), alive: AtomicBool::new(true) };
        // The first sign-off claims the poll and its last ack; a second finds it gone.
        assert_eq!(claim_sign_off(&shared), Some(Some(9)));
        assert_eq!(claim_sign_off(&shared), None);
        // A poll that ended on its own (404, gave up) has nobody to say done to.
        let ended = Shared { ack: Mutex::new(Some(2)), alive: AtomicBool::new(false) };
        assert_eq!(claim_sign_off(&ended), None);
        // A poll that never got an id signs off with no ack.
        let fresh = Shared { ack: Mutex::new(None), alive: AtomicBool::new(true) };
        assert_eq!(claim_sign_off(&fresh), Some(None));
    }

    const XML: &str = "application/llsd+xml";
    const EVENTS: &str = "<llsd><map><key>id</key><integer>3</integer><key>events</key><array /></map></llsd>";

    #[test]
    fn a_poll_is_judged_by_what_came_back_and_by_how_long_it_took() {
        for held_full in [false, true] {
            // An event reply is one, however soon it comes.
            let Poll::Events(reply) = judge(Some((200, EVENTS, XML)), held_full) else {
                panic!("an event reply");
            };
            assert_eq!(reply["id"], 3);
            assert_eq!(reply["events"], json!([]));
            // A queue that is gone is gone, whatever its answer carries.
            assert_eq!(judge(Some((404, "Not Found", "text/plain")), held_full), Poll::Gone);
            assert_eq!(judge(Some((404, "", "")), held_full), Poll::Gone);
            assert_eq!(judge(Some((404, EVENTS, XML)), held_full), Poll::Gone);
            // A refusal is a failure whenever it comes, and whatever it carries.
            assert_eq!(judge(Some((403, "Forbidden", "text/plain")), held_full), Poll::Failed);
            assert_eq!(judge(Some((302, "moved", "text/plain")), held_full), Poll::Failed);
            assert_eq!(judge(Some((199, EVENTS, XML)), held_full), Poll::Failed);
            assert_eq!(judge(Some((300, EVENTS, XML)), held_full), Poll::Failed);
        }
        // The sim's ways of saying "no events" - if the poll was held as long
        // as the sim holds one. Sooner than that they are failures.
        let no_events = [
            (499, "", ""),
            (499, EVENTS, XML),
            (500, "oops", "text/plain"),
            (502, "<html>bad gateway</html>", "text/html"),
            (503, EVENTS, XML),
            (504, "", ""),
            (200, "", XML),
            (200, "  \r\n", XML),
            (299, "", XML),
            // An answer with nothing in it, whatever its status.
            (403, "", ""),
            // A 2xx that is no event reply goes the same way.
            (200, "<html>gateway</html>", "text/html"),
            (200, "<llsd><undef /></llsd>", XML),
            (200, "<llsd><map><key>error</key><string>nope</string></map></llsd>", XML),
        ];
        for answer in no_events {
            assert_eq!(judge(Some(answer), true), Poll::Quiet { answered: true }, "{answer:?} after the hold");
            assert_eq!(judge(Some(answer), false), Poll::Failed, "{answer:?} at once");
        }
        // A request that ran out after the hold is "no events" too, but
        // nobody answered it; one that failed sooner is a failure.
        assert_eq!(judge(None, true), Poll::Quiet { answered: false });
        assert_eq!(judge(None, false), Poll::Failed);
        // The last of the 2xx is still one.
        assert!(matches!(judge(Some((299, EVENTS, XML)), false), Poll::Events(_)));
    }

    #[test]
    fn a_failing_poll_waits_longer_each_time_and_then_no_longer() {
        let waits: Vec<u64> = (0..MAX_ERRORS).map(|errors| pause_after(errors).as_secs()).collect();
        assert_eq!(waits[..4], [1, 4, 7, 10]);
        assert_eq!(waits[MAX_ERRORS as usize - 1], 43);
        // About five minutes of failures before the queue counts as down.
        assert_eq!(waits.iter().sum::<u64>(), 330);
        // From there on the wait stays where it was.
        assert_eq!(pause_after(MAX_ERRORS).as_secs(), 43);
        assert_eq!(pause_after(u32::MAX).as_secs(), 43);
    }

    #[test]
    fn a_queue_that_keeps_failing_is_down_and_the_session_lost_only_with_a_silent_circuit() {
        // Up to the last of the counted failures the poll is only tried again,
        // whatever else is the case.
        for errors in [0, 1, MAX_ERRORS - 1] {
            for (current, live, alive) in [(true, true, true), (false, false, false), (true, true, false)] {
                assert_eq!(after_failure(errors, current, live, alive), AfterFailure::Retry);
            }
        }
        for errors in [MAX_ERRORS, MAX_ERRORS + 1] {
            // The session's own queue under a circuit that answers: down, and asked on.
            assert_eq!(after_failure(errors, true, true, true), AfterFailure::Down);
            // With the circuit silent as well, the session is lost.
            assert_eq!(after_failure(errors, true, true, false), AfterFailure::Lost);
            // A left region's queue, or one of a session that is over, ends
            // without a word - whatever the circuit does.
            for alive in [true, false] {
                assert_eq!(after_failure(errors, false, true, alive), AfterFailure::End);
                assert_eq!(after_failure(errors, true, false, alive), AfterFailure::End);
                assert_eq!(after_failure(errors, false, false, alive), AfterFailure::End);
            }
        }
    }

    #[test]
    fn a_poll_asks_its_own_queue_for_as_long_as_it_is_alive() {
        let poll = |alive: bool| EqPoll {
            ua: String::new(),
            cap_url: "https://sim.example/cap/queue".into(),
            agent_session_id: String::new(),
            shared: Arc::new(Shared { ack: Mutex::new(None), alive: AtomicBool::new(alive) }),
        };
        let running = poll(true);
        assert!(running.polls("https://sim.example/cap/queue"));
        assert!(!running.polls("https://sim.example/cap/another"));
        // Signed off, or ended by itself: it asks nothing any more.
        assert!(claim_sign_off(&running.shared).is_some());
        assert!(!running.polls("https://sim.example/cap/queue"));
        assert!(!poll(false).polls("https://sim.example/cap/queue"));
    }
}
