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
