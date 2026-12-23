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
