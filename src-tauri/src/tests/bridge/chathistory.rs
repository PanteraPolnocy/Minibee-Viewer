use super::*;

const ME: &str = "11111111-1111-1111-1111-111111111111";
const PEER: &str = "99999999-8888-7777-6666-555555555555";

/// 2026-11-24 10:00:00 UTC.
const T: u64 = 1_795_514_400_000;

fn message(id: &str, from: &str, text: &str) -> Value {
    json!({
        "conversation_id": conversation_id(ME, PEER), "msg_id": id, "from_id": from,
        "from_name": "Some One", "message": text, "dialog": 0, "created_at": "2026-11-24T10:00:00Z",
    })
}

fn page(messages: Vec<Value>) -> Value {
    json!({ "conversation_id": conversation_id(ME, PEER), "limit": 100, "messages": messages })
}

/// The rows of a page holding one message for each (sent at, from, text).
fn rows(messages: &[(u64, &str, &str)]) -> Vec<Row> {
    let list = messages.iter().map(|(at, from, text)| message(&id_at(*at, 0), from, text)).collect();
    parse_page(&page(list), ME, PEER).expect("a page")
}

fn texts(rows: &[Row]) -> Vec<&str> {
    rows.iter().map(|r| r.text.as_str()).collect()
}

#[test]
fn a_conversation_is_filed_under_both_ids_lower_first() {
    assert_eq!(conversation_id(ME, PEER), format!("{ME}_{PEER}"));
    assert_eq!(conversation_id(PEER, ME), format!("{ME}_{PEER}"));
    // However the ids were spelled on the way in.
    assert_eq!(conversation_id(&PEER.to_uppercase(), &format!(" {ME} ")), format!("{ME}_{PEER}"));
}

#[test]
fn a_message_id_gives_its_time_and_only_a_dated_one_does() {
    let (ticks, tail) = time_uuid(&id_at(T, 7)).expect("a version-1 id");
    assert_eq!((ticks - UUID_EPOCH_TICKS) / 10_000, T);
    assert_eq!(tail[1], 7);
    // A tail byte with its top bit set compares as negative, the way the
    // service orders two ids of the same tick.
    let (_, high_tail) = time_uuid("00000001-0000-1000-80ff-0123456789ab").unwrap();
    assert_eq!(high_tail[1], -1);
    // A random (version-4) id, a malformed one and an uppercase spelling date nothing.
    assert!(time_uuid("11111111-1111-4111-8111-111111111111").is_none());
    assert!(time_uuid("not-an-id").is_none());
    assert!(time_uuid(&id_at(T, 7).to_uppercase()).is_none());
    // Nor does one whose variant is not the standard layout.
    assert!(time_uuid("00000001-0000-1000-00ff-0123456789ab").is_none());
}

#[test]
fn a_page_comes_out_oldest_first_whatever_order_it_came_in() {
    // The service lists the newest first.
    let p = page(vec![
        message(&id_at(T + 3000, 0), PEER, "third"),
        message(&id_at(T + 2000, 0), ME, "second"),
        message(&id_at(T + 1000, 0), PEER, "first"),
    ]);
    let rows = parse_page(&p, ME, PEER).expect("a page");
    assert_eq!(texts(&rows), vec!["first", "second", "third"]);
    assert_eq!(rows[0].at_ms, T + 1000);
    assert_eq!(rows[1].from_id, ME);
    assert_eq!(rows[0].from_name, "Some One");
    // Which way round each went.
    assert_eq!(rows.iter().map(|r| r.outgoing).collect::<Vec<_>>(), vec![false, true, false]);
    // Two messages of the same tick keep the order of their tails.
    let same_tick = page(vec![message(&id_at(T, 2), PEER, "b"), message(&id_at(T, 1), PEER, "a")]);
    let rows = parse_page(&same_tick, ME, PEER).unwrap();
    assert_eq!(texts(&rows), vec!["a", "b"]);
}

#[test]
fn rows_that_do_not_hold_up_are_left_out_and_the_rest_stand() {
    let stranger = "22222222-2222-2222-2222-222222222222";
    let mut offer = message(&id_at(T + 5000, 0), PEER, "A notecard");
    offer["dialog"] = json!(4);
    let mut busy = message(&id_at(T + 6000, 0), PEER, "I am busy.");
    busy["dialog"] = json!(20);
    let mut elsewhere = message(&id_at(T + 7000, 0), PEER, "for another conversation");
    elsewhere["conversation_id"] = json!(conversation_id(ME, stranger));
    let mut unkinded = message(&id_at(T + 8000, 0), PEER, "no kind given");
    unkinded.as_object_mut().unwrap().remove("dialog");
    let p = page(vec![
        message(&id_at(T + 1000, 0), PEER, "kept"),
        message(&id_at(T + 1000, 0), PEER, "the same id again"),
        message("11111111-1111-4111-8111-111111111111", PEER, "undated id"),
        message(&id_at(T + 2000, 0), stranger, "from somebody else"),
        message(&id_at(T + 3000, 0), PEER, "   "),
        message(&id_at(T + 4000, 0), PEER, &"x".repeat(MAX_MESSAGE_CHARS + 1)),
        offer,
        busy,
        elsewhere,
        unkinded,
        json!("not a message"),
    ]);
    let rows = parse_page(&p, ME, PEER).expect("a page");
    assert_eq!(texts(&rows), vec!["kept", "I am busy.", "no kind given"]);
}

#[test]
fn an_answer_that_is_not_this_conversation_is_no_history() {
    let stranger = "22222222-2222-2222-2222-222222222222";
    // Another conversation's page, however good its rows.
    let mut other = page(vec![message(&id_at(T, 0), PEER, "hello")]);
    other["conversation_id"] = json!(conversation_id(ME, stranger));
    assert!(parse_page(&other, ME, PEER).is_none());
    // Not the shape of a page at all.
    assert!(parse_page(&json!({ "error": "nope" }), ME, PEER).is_none());
    assert!(parse_page(&json!({ "messages": "none" }), ME, PEER).is_none());
    assert!(parse_page(&json!([]), ME, PEER).is_none());
    // An empty page is a conversation with nothing kept: that is an answer.
    assert_eq!(parse_page(&page(vec![]), ME, PEER), Some(vec![]));
    // Only a page's worth is read, however much is sent.
    let many: Vec<Value> = (0..150u64).map(|i| message(&id_at(T + i, 0), PEER, "m")).collect();
    assert_eq!(parse_page(&page(many), ME, PEER).unwrap().len(), PAGE_ROWS);
}

#[test]
fn the_request_names_the_conversation_and_the_page_size() {
    let body = request_body(&conversation_id(ME, PEER));
    assert!(body.contains(&format!("<key>conversation_id</key><string>{ME}_{PEER}</string>")));
    assert!(body.contains("<key>limit</key><integer>100</integer>"));
    let back = codec::llsd::parse(&body, "application/llsd+xml").unwrap();
    assert_eq!(back["limit"], 100);
    assert_eq!(back["conversation_id"], format!("{ME}_{PEER}"));
}

#[test]
fn what_stands_in_the_conversation_is_not_shown_again_as_history() {
    const DAY: u64 = 24 * 60 * 60 * 1000;
    let mut threads = Threads::default();
    // This login so far: they said hello, this account answered, they said "ok".
    assert_eq!(threads.said(PEER, false, T + 1000, "hello"), None);
    assert_eq!(threads.said(PEER, true, T + 2000, "hi there"), None);
    assert_eq!(threads.said(PEER, false, T + 3000, "ok"), None);
    // The service has all three, and what came before them.
    let kept = threads.hand_over(
        PEER,
        rows(&[
            (T - DAY, PEER, "ok"),
            (T - DAY + 1000, ME, "see you tomorrow"),
            // Stored a moment after it was said, by the service's clock.
            (T + 1400, PEER, "hello"),
            (T + 2300, ME, "hi there"),
            (T + 3100, PEER, "ok"),
        ]),
    );
    // Yesterday's "ok" stays: today's line took its own copy, not that one.
    assert_eq!(texts(&kept), vec!["ok", "see you tomorrow"]);
    assert_eq!(kept[0].at_ms, T - DAY);
}

#[test]
fn a_line_takes_away_one_copy_and_only_one_the_same_way_round() {
    let mut threads = Threads::default();
    // "ok" said once by them in this login.
    threads.said(PEER, false, T, "ok");
    let kept = threads.hand_over(
        PEER,
        rows(&[
            (T - 120_000, PEER, "ok"),
            (T - 60_000, ME, "ok"),
            (T + 500, PEER, " ok "),
        ]),
    );
    // The copy nearest in time goes - blanks around it or not; the
    // earlier "ok" of theirs and this account's own stay.
    assert_eq!(kept.iter().map(|r| (r.at_ms, r.outgoing)).collect::<Vec<_>>(), vec![(T - 120_000, false), (T - 60_000, true)]);

    // A line with no copy near it in time takes nothing away: the page
    // simply does not reach it, or the service has not stored it yet.
    let mut threads = Threads::default();
    threads.said(PEER, false, T, "ok");
    let kept = threads.hand_over(PEER, rows(&[(T - STANDING_WINDOW_MS - 1000, PEER, "ok")]));
    assert_eq!(kept.len(), 1);

    // Two lines the same take two copies, the rest stay.
    let mut threads = Threads::default();
    threads.said(PEER, false, T, "ok");
    threads.said(PEER, false, T + 5000, "ok");
    let kept = threads.hand_over(
        PEER,
        rows(&[(T - 30_000, PEER, "ok"), (T + 100, PEER, "ok"), (T + 5100, PEER, "ok")]),
    );
    assert_eq!(kept.iter().map(|r| r.at_ms).collect::<Vec<_>>(), vec![T - 30_000]);

    // Another resident's conversation is another matter.
    let other = "22222222-2222-2222-2222-222222222222";
    let mut threads = Threads::default();
    threads.said(other, false, T, "ok");
    assert_eq!(threads.hand_over(PEER, rows(&[(T + 100, PEER, "ok")])).len(), 1);
}

#[test]
fn a_message_arriving_after_its_stored_copy_was_shown_names_that_copy() {
    let mut threads = Threads::default();
    let shown = threads.hand_over(
        PEER,
        rows(&[(T - 3_600_000, PEER, "ok"), (T, PEER, "are you there?"), (T + 1000, ME, "ok")]),
    );
    assert_eq!(shown.len(), 3);
    let stored_copy = shown[1].id.clone();

    // The message itself comes in a moment later (it was on its way, or
    // was kept while the account was offline and is delivered now).
    assert_eq!(threads.said(PEER, false, T + 2000, "are you there?"), Some(stored_copy));
    // Once: said again, it is a new line and nothing more gives way.
    assert_eq!(threads.said(PEER, false, T + 4000, "are you there?"), None);
    // The same words much later are somebody saying them again, not the
    // copy of an hour ago turning up.
    assert_eq!(threads.said(PEER, false, T, "ok"), None);
    // What this account writes is in no page fetched before it was written.
    assert_eq!(threads.said(PEER, true, T + 1500, "ok"), None);
    // An empty line is no line.
    assert_eq!(threads.said(PEER, false, T, "   "), None);
}

#[test]
fn history_is_asked_for_once_a_login_and_a_failure_waits_before_the_next_try() {
    let mut threads = Threads::default();
    assert_eq!(threads.begin(PEER, T), Ok(()));
    // Still out, or just failed: not again yet.
    assert_eq!(threads.begin(PEER, T + 1000), Err("wait"));
    assert_eq!(threads.begin(&PEER.to_uppercase(), T + RETRY_AFTER_MS - 1), Err("wait"));
    // Another conversation is not held up by this one.
    assert_eq!(threads.begin("22222222-2222-2222-2222-222222222222", T + 1000), Ok(()));
    // Later it may be tried again.
    assert_eq!(threads.begin(PEER, T + RETRY_AFTER_MS), Ok(()));
    // Handed over - even an empty page - it is done for this login.
    assert!(threads.hand_over(PEER, Vec::new()).is_empty());
    assert_eq!(threads.begin(PEER, T + 10 * RETRY_AFTER_MS), Err("done"));
}

#[test]
fn only_so_much_is_remembered() {
    let mut threads = Threads::default();
    for i in 0..(LINES_PER_THREAD as u64 + 10) {
        threads.said(PEER, false, T + i, &format!("line {i}"));
    }
    assert_eq!(threads.by_peer[PEER].lines.len(), LINES_PER_THREAD);
    assert_eq!(threads.by_peer[PEER].lines.front().unwrap().text, "line 10");

    // Past the limit on conversations, the one quiet for longest goes.
    let mut threads = Threads::default();
    for i in 0..MAX_THREADS as u64 {
        threads.said(&format!("00000000-0000-0000-0000-{i:012x}"), false, T + i, "hi");
    }
    assert_eq!(threads.by_peer.len(), MAX_THREADS);
    threads.said(PEER, false, T + MAX_THREADS as u64, "hi");
    assert_eq!(threads.by_peer.len(), MAX_THREADS);
    assert!(!threads.by_peer.contains_key("00000000-0000-0000-0000-000000000000"));
    assert!(threads.by_peer.contains_key(PEER));
}

#[test]
fn the_session_hands_history_over_under_the_names_it_knows() {
    let mut st = SessionState { agent_id: ME.into(), ..Default::default() };
    st.set_name(PEER, "Ruth Resident");
    assert_eq!(st.im_history_begin(PEER, T), Ok(()));
    st.im_threads.said(PEER, false, T + 1000, "hello");
    let handed = st
        .im_history_hand_over(ME, PEER, rows(&[(T - 5000, ME, "anyone?"), (T - 4000, PEER, "yes"), (T + 1200, PEER, "hello")]))
        .expect("history");
    assert_eq!(handed.len(), 2);
    // This account's own name is not in the cache: the service's stands.
    assert_eq!(handed[0]["fromName"], "Some One");
    assert_eq!(handed[0]["outgoing"], true);
    assert_eq!(handed[0]["timestamp"], T - 5000);
    assert_eq!(handed[1]["fromName"], "Ruth Resident");
    assert_eq!(handed[1]["text"], "yes");
    assert_eq!(handed[1]["id"], id_at(T - 4000, 0));

    // A page that was asked for by another account is nobody's here.
    let mut st = SessionState { agent_id: ME.into(), ..Default::default() };
    assert_eq!(st.im_history_hand_over(PEER, ME, Vec::new()), Err("no-session"));

    // Nothing is asked about a blocked resident, and a page that arrives
    // after the block is not shown.
    let mut st = SessionState { agent_id: ME.into(), ..Default::default() };
    st.note_block(PEER, "");
    assert_eq!(st.im_history_begin(PEER, T), Err("blocked"));
    assert_eq!(st.im_history_hand_over(ME, PEER, rows(&[(T, PEER, "hello")])), Err("blocked"));
}
