use super::*;

#[test]
fn agent_update_looks_from_where_we_are() {
    let body = build_agent_update("a", "s", [42.5, 200.0, 30.0], AGENT_CONTROL_FLY, INTEREST_FAR);
    let data = &body["AgentData"][0];
    assert_eq!(data["CameraCenter"], json!([42.5, 200.0, 30.0]));
    assert_eq!(data["Far"], json!(INTEREST_FAR));
    assert!(INTEREST_FAR > 0.0, "a zero draw distance asks the sim for nothing");
    assert_eq!(data["ControlFlags"], json!(AGENT_CONTROL_FLY));
    // The axes have to be a real frame or the sim can't work out where we're facing.
    assert_eq!(data["CameraAtAxis"], json!([1.0, 0.0, 0.0]));
    assert_eq!(data["CameraUpAxis"], json!([0.0, 0.0, 1.0]));
    // The data saver shrinks the radius the sim is asked to describe, and
    // the body carries whatever radius it is handed.
    assert!(INTEREST_FAR_SAVER > 0.0 && INTEREST_FAR_SAVER < INTEREST_FAR);
    let saver = build_agent_update("a", "s", [1.0, 2.0, 3.0], 0, INTEREST_FAR_SAVER);
    assert_eq!(saver["AgentData"][0]["Far"], json!(INTEREST_FAR_SAVER));
}

#[test]
fn agent_throttle_packs_seven_little_endian_rates() {
    for saver in [false, true] {
        let body = build_agent_throttle("a", "s", 4242, saver);
        let ad = &body["AgentData"][0];
        assert_eq!(ad["AgentID"], "a");
        assert_eq!(ad["SessionID"], "s");
        assert_eq!(ad["CircuitCode"], 4242);
        let th = &body["Throttle"][0];
        assert_eq!(th["GenCounter"], 0);
        // The Throttles field is a Variable blob: base64 here, bytes on the wire.
        let raw = B64.decode(th["Throttles"].as_str().unwrap()).unwrap();
        assert_eq!(raw.len(), 28, "seven F32s");
        let rates: Vec<f32> = raw.chunks(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        assert_eq!(rates, throttle_bps(saver).to_vec());
        // Every channel stays within the ceilings the sim enforces, or
        // it would be clamped.
        let ceilings = [150_000.0, 170_000.0, 34_000.0, 34_000.0, 446_000.0, 446_000.0, 220_000.0];
        for (rate, ceiling) in rates.iter().zip(ceilings) {
            assert!(*rate > 0.0 && *rate <= ceiling, "rate {rate} within {ceiling}");
        }
    }
    // The data saver only tightens: the object channel (index 4) drops,
    // nothing rises.
    let normal = throttle_bps(false);
    let saver = throttle_bps(true);
    assert!(saver[4] < normal[4]);
    for i in 0..7 {
        assert!(saver[i] <= normal[i]);
    }
}

#[test]
fn region_handshake_tells_the_region_our_throttle() {
    let mut st = SessionState {
        agent_id: "11111111-1111-1111-1111-111111111111".into(),
        session_uuid: "22222222-2222-2222-2222-222222222222".into(),
        circuit_code: 77,
        ..Default::default()
    };
    let pkt = json!({
        "name": "RegionHandshake",
        "blocks": {
            "RegionInfo": [{ "SimName": B64.encode(b"Natoma\0") }],
            "RegionInfo2": [{ "RegionID": "33333333-3333-3333-3333-333333333333" }],
        }
    });
    let actions = route(&mut st, &pkt);
    let throttle = actions
        .iter()
        .find_map(|a| match a {
            Action::Send { name, blocks, reliable } if name == "AgentThrottle" => Some((blocks, *reliable)),
            _ => None,
        })
        .expect("the handshake sends AgentThrottle");
    assert!(throttle.1, "reliable");
    assert_eq!(throttle.0["AgentData"][0]["CircuitCode"], 77);
    // Once per region, together with the handshake reply.
    let again = route(&mut st, &pkt);
    assert!(!again.iter().any(|a| matches!(a, Action::Send { name, .. } if name == "AgentThrottle")));
}

#[test]
fn emote_prefix_is_flagged_not_stripped() {
    assert!(is_emote("/me waves"));
    assert!(is_emote("/me's hat falls off"));
    assert!(!is_emote("/menu please"));
    assert!(!is_emote("me too"));
    assert!(!is_emote(""));
    // Nearby chat: the flag rides along, the text is untouched (logs keep the prefix).
    let mut st = SessionState::default();
    let a = route(&mut st, &chat_packet(1, 1, 1, "Ruth Resident", "44444444-4444-4444-4444-444444444444", "/me waves"));
    let p = emit_of(&a, "chat").expect("chat");
    assert_eq!(p["emote"], true);
    assert_eq!(p["text"], "/me waves");
    let a = route(&mut st, &chat_packet(1, 2, 1, "Ruth Resident", "44444444-4444-4444-4444-444444444444", "hello"));
    assert_eq!(emit_of(&a, "chat").unwrap()["emote"], false);
    // System lines are never emotes, whatever they start with.
    let a = route(&mut st, &chat_packet(0, 1, 1, "Second Life", "00000000-0000-0000-0000-000000000000", "/me ..."));
    assert_eq!(emit_of(&a, "chat").unwrap()["emote"], false);
}

#[test]
fn ping_is_answered_with_same_id() {
    let mut st = SessionState::default();
    let pkt = json!({ "name": "StartPingCheck", "blocks": { "PingID": [{ "PingID": 42, "OldestUnacked": 0 }] } });
    let actions = route(&mut st, &pkt);
    assert_eq!(
        actions,
        vec![Action::send("CompletePingCheck", json!({ "PingID": [{ "PingID": 42 }] }), false)]
    );
}

fn chat_packet(source_type: u64, chat_type: u64, audible: u64, from: &str, src_id: &str, msg: &str) -> Value {
    json!({
        "name": "ChatFromSimulator",
        "blocks": { "ChatData": [{
            "FromName": B64.encode(format!("{from}\0").as_bytes()),
            "SourceID": src_id,
            "OwnerID": "00000000-0000-0000-0000-000000000000",
            "SourceType": source_type,
            "ChatType": chat_type,
            "Audible": audible,
            "Message": B64.encode(format!("{msg}\0").as_bytes()),
        }] }
    })
}

#[test]
fn agent_chat_emits_chat_event() {
    let mut st = SessionState::default();
    let pkt = chat_packet(1, 1, 1, "Ruth Resident", "44444444-4444-4444-4444-444444444444", "hi there");
    let actions = route(&mut st, &pkt);
    assert_eq!(actions.len(), 1);
    if let Action::Emit { event, payload } = &actions[0] {
        assert_eq!(event, "chat");
        assert_eq!(payload["fromName"], "Ruth Resident");
        assert_eq!(payload["text"], "hi there");
        assert_eq!(payload["source"], "agent");
        assert_eq!(payload["type"], "normal");
    } else {
        panic!("expected chat emit");
    }
}

#[test]
fn own_chat_is_shown_outgoing_but_typing_and_inaudible_dropped() {
    let me = "44444444-4444-4444-4444-444444444444";
    let mut st = SessionState { agent_id: me.into(), ..Default::default() };
    // The sim's echo of our own channel-0 chat should render, flagged outgoing.
    let a = route(&mut st, &chat_packet(1, 1, 1, "Me", me, "hi all"));
    let p = emit_of(&a, "chat").expect("own chat should render");
    assert_eq!(p["outgoing"], true);
    assert_eq!(p["text"], "hi all");
    // Typing start (ChatType 4) is still dropped, even when it's from us.
    assert!(route(&mut st, &chat_packet(1, 4, 1, "Me", me, "")).is_empty());
    // Inaudible chat (255) is dropped, and so is the barely-audible fringe (0).
    assert!(route(&mut st, &chat_packet(1, 1, 255, "A", "55555555-5555-5555-5555-555555555555", "far")).is_empty());
    assert!(route(&mut st, &chat_packet(1, 1, 0, "A", "55555555-5555-5555-5555-555555555555", "fringe")).is_empty());
}

#[test]
fn object_chat_carries_owner() {
    let mut st = SessionState::default();
    let mut pkt = chat_packet(2, 1, 1, "Cube", "66666666-6666-6666-6666-666666666666", "click me");
    pkt["blocks"]["ChatData"][0]["OwnerID"] = json!("77777777-7777-7777-7777-777777777777");
    let actions = route(&mut st, &pkt);
    if let Action::Emit { payload, .. } = &actions[0] {
        assert_eq!(payload["source"], "object");
        assert_eq!(payload["ownerId"], "77777777-7777-7777-7777-777777777777");
    } else {
        panic!("expected emit");
    }
}

fn emit_of<'a>(actions: &'a [Action], event: &str) -> Option<&'a Value> {
    actions.iter().find_map(|a| match a {
        Action::Emit { event: e, payload } if e == event => Some(payload),
        _ => None,
    })
}

#[test]
fn every_cached_object_id_is_requested() {
    let mut st = SessionState { agent_id: "me".into(), session_uuid: "s".into(), ..Default::default() };
    let total = 512usize;
    let data: Vec<Value> = (1..=total as u32)
        .map(|id| json!({ "ID": id, "CRC": 0, "UpdateFlags": 0 }))
        .collect();
    let actions = route(&mut st, &json!({
        "name": "ObjectUpdateCached",
        "blocks": { "RegionData": [{ "RegionHandle": "0", "TimeDilation": 0 }], "ObjectData": data },
    }));

    let mut asked: Vec<u64> = Vec::new();
    for a in &actions {
        if let Action::Send { name, blocks, reliable } = a {
            assert_eq!(name, "RequestMultipleObjects");
            assert!(*reliable, "a dropped request is an object we never hear about again");
            let ids = blocks["ObjectData"].as_array().expect("ObjectData");
            assert!(ids.len() <= 200, "each message has to stay inside one datagram");
            for entry in ids {
                assert_eq!(entry["CacheMissType"], 0);
                asked.push(entry["ID"].as_u64().expect("ID"));
            }
        }
    }
    asked.sort();
    assert_eq!(asked.len(), total, "no id may be left out");
    assert_eq!(asked, (1..=total as u64).collect::<Vec<u64>>());

    // Ids we already hold aren't asked about twice.
    st.objects.upsert(crate::bridge::objects::ObjectRow { local_id: 7, ..Default::default() });
    let again = route(&mut st, &json!({
        "name": "ObjectUpdateCached",
        "blocks": { "ObjectData": [{ "ID": 7 }, { "ID": 8 }] },
    }));
    let sent: Vec<u64> = again
        .iter()
        .filter_map(|a| match a {
            Action::Send { blocks, .. } => Some(blocks["ObjectData"].clone()),
            _ => None,
        })
        .flat_map(|d| d.as_array().cloned().unwrap_or_default())
        .filter_map(|e| e["ID"].as_u64())
        .collect();
    assert_eq!(sent, vec![8]);
}

#[test]
fn a_kill_message_removes_every_object_it_names() {
    let mut st = SessionState::default();
    for (local_id, parent_id) in [(10u32, 0u32), (11, 10), (20, 0), (30, 0)] {
        st.objects.upsert(crate::bridge::objects::ObjectRow { local_id, parent_id, ..Default::default() });
    }
    route(
        &mut st,
        &json!({ "name": "KillObject", "blocks": { "ObjectData": [{ "ID": 10 }, { "ID": 20 }] } }),
    );
    assert!(!st.objects.contains(10) && !st.objects.contains(11), "a linkset goes with its root");
    assert!(!st.objects.contains(20));
    assert!(st.objects.contains(30));
}

const SELF_AGENT: &str = "aa000000-0000-0000-0000-000000000001";

/// A full ObjectUpdate blob in the avatar wire form (76 bytes): the 16-byte
/// collision plane comes FIRST - reading it as the position is the classic
/// everyone-stands-at-the-region-corner bug - and `pos` follows it.
fn self_blob(pos: [f32; 3]) -> String {
    let mut b = Vec::with_capacity(76);
    for v in [0.0f32, 0.0, 1.0, 20.0] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    for v in pos {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b.resize(76, 0);
    B64.encode(b)
}

fn self_update(agent: &str, parent: u32, pos: [f32; 3]) -> Value {
    json!({
        "name": "ObjectUpdate",
        "blocks": { "ObjectData": [{
            "ID": 99u32, "FullID": agent, "PCode": 47, "ParentID": parent,
            "ObjectData": self_blob(pos),
        }] },
    })
}

/// An ImprovedTerseObjectUpdate Data blob for an avatar: LocalID, State,
/// agent flag, the collision plane, then the (parent-frame) position.
fn terse_avatar_blob(local_id: u32, pos: [f32; 3]) -> String {
    let mut b = Vec::with_capacity(60);
    b.extend_from_slice(&local_id.to_le_bytes());
    b.push(0); // State
    b.push(1); // agent flag: a collision plane follows
    for v in [0.0f32, 0.0, 1.0, 2088.0] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    for v in pos {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b.resize(60, 0);
    B64.encode(b)
}

fn terse_update(local_id: u32, pos: [f32; 3]) -> Value {
    json!({
        "name": "ImprovedTerseObjectUpdate",
        "blocks": { "ObjectData": [{ "Data": terse_avatar_blob(local_id, pos) }] },
    })
}

/// A full ObjectUpdate for a prim, in the object form of the blob (60
/// bytes): position, velocity, acceleration, then `turn` - the x, y and
/// z the wire packs a rotation into.
fn prim_update(local_id: u32, parent: u32, pos: [f32; 3], turn: [f32; 3]) -> Value {
    let mut b = Vec::with_capacity(60);
    for v in pos.iter().chain([0.0f32; 6].iter()).chain(turn.iter()) {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b.resize(60, 0);
    json!({
        "name": "ObjectUpdate",
        "blocks": { "ObjectData": [{
            "ID": local_id, "FullID": format!("cc000000-0000-0000-0000-{local_id:012x}"),
            "PCode": 9, "ParentID": parent, "ObjectData": B64.encode(b),
        }] },
    })
}

/// An ImprovedTerseObjectUpdate for a prim: no collision plane, and the
/// rotation as four 16-bit steps after the velocity and the acceleration.
fn terse_prim_update(local_id: u32, pos: [f32; 3], rot: [f32; 4]) -> Value {
    let mut b = local_id.to_le_bytes().to_vec();
    b.extend_from_slice(&[0, 0]); // State, agent flag
    for v in pos {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b.extend_from_slice(&[0; 12]); // velocity, acceleration
    for c in rot {
        b.extend_from_slice(&((((c + 1.0) / 2.0) * 65535.0).round() as u16).to_le_bytes());
    }
    b.extend_from_slice(&[0; 6]); // angular velocity
    json!({
        "name": "ImprovedTerseObjectUpdate",
        "blocks": { "ObjectData": [{ "Data": B64.encode(b) }] },
    })
}

// Where we sit is said in the seat's frame, and a seat that is turned
// turns it: taken as it stood, it put us on the wrong side of a turned
// seat, and with us every distance measured from where we are.
#[test]
fn sitting_on_a_turned_seat_puts_us_where_the_turn_does() {
    let half = std::f32::consts::FRAC_1_SQRT_2;
    let near = |got: [f64; 3], want: [f64; 3]| got.iter().zip(want).all(|(g, w)| (g - w).abs() < 0.01);
    let mut st = SessionState { agent_id: SELF_AGENT.into(), ..Default::default() };
    // A quarter turn to the left: the seat's east is the region's north.
    route(&mut st, &prim_update(4242, 0, [100.0, 100.0, 2000.0], [0.0, 0.0, half]));
    let a = route(&mut st, &self_update(SELF_AGENT, 4242, [2.0, 0.0, 1.0]));
    let at = st.last_pos.expect("a position");
    assert!(near(at, [100.0, 102.0, 2001.0]), "{at:?}");
    assert!(emit_of(&a, "position").is_some());
    // Our row is read the same way by whoever asks where we are.
    let row = st.objects.agent_region_pos(SELF_AGENT).expect("our row");
    assert!(near(row.map(f64::from), [100.0, 102.0, 2001.0]), "{row:?}");
    // The seat swings half way round and says so in a movement update:
    // the next word about us is read against the new turn.
    route(&mut st, &terse_prim_update(4242, [100.0, 100.0, 2000.0], [0.0, 0.0, 1.0, 0.0]));
    route(&mut st, &self_update(SELF_AGENT, 4242, [2.0, 0.0, 1.0]));
    let at = st.last_pos.expect("a position");
    assert!(near(at, [98.0, 100.0, 2001.0]), "{at:?}");
}

#[test]
fn an_object_update_is_kept_by_what_it_describes() {
    let mut st = SessionState { agent_id: SELF_AGENT.into(), ..Default::default() };
    let block = |id: u32, full: &str, pcode: u8, parent: u32, data: String| {
        json!({ "name": "ObjectUpdate", "blocks": { "ObjectData": [{
            "ID": id, "FullID": full, "PCode": pcode, "ParentID": parent,
            "UpdateFlags": 128, "ClickAction": 1, "State": 0, "ObjectData": data,
        }] } })
    };
    let here = [64.0, 192.0, 20.0];
    // Ours is an avatar whatever the block calls it: never a thing in the list.
    route(&mut st, &block(99, SELF_AGENT, 9, 0, self_blob(here)));
    assert_eq!(st.objects.agent_local_id(SELF_AGENT), Some(99));
    assert!(st.objects.nearby(here, 96.0).is_empty());
    // Another resident is kept as one, a tree is not kept at all.
    route(&mut st, &block(77, OTHER, 47, 0, self_blob([60.0, 192.0, 20.0])));
    assert_eq!(st.objects.agent_local_id(OTHER), Some(77));
    route(&mut st, &block(55, "dd000000-0000-0000-0000-000000000055", 255, 0, self_blob(here)));
    assert!(!st.objects.contains(55));
    // A prim is listed, with what the block says of it.
    route(&mut st, &prim_update(10, 0, [65.0, 192.0, 20.0], [0.0; 3]));
    route(&mut st, &prim_update(11, 0, [66.0, 192.0, 20.0], [0.0; 3]));
    assert_eq!(st.objects.nearby(here, 96.0).len(), 2);
    // An update that gives a prim no place still says what it is linked
    // to and how it is clicked; one that gives a resident none says nothing.
    let prim = "cc000000-0000-0000-0000-00000000000b";
    route(&mut st, &block(11, prim, 9, 10, String::new()));
    assert_eq!(st.objects.parent_id_of(11), Some(10));
    let (entries, _) = st.objects.nearby_list_entries(here, 512.0, Default::default());
    assert_eq!(entries[0]["children"][0]["clickAction"], 1);
    assert_eq!(entries[0]["children"][0]["canTouch"], true);
    route(&mut st, &block(77, OTHER, 47, 10, String::new()));
    assert_eq!(st.objects.parent_id_of(77), Some(0));
    route(&mut st, &block(99, SELF_AGENT, 47, 10, String::new()));
    assert_eq!(st.objects.parent_id_of(99), Some(0));
}

/// An ObjectUpdateCompressed for a prim hung on `parent`. Its name-value
/// lines, when it has any, stand behind the parent and the count of extra
/// parameters; the object's own id is its local id sixteen times over.
fn compressed_worn_update(local_id: u32, parent: u32, lines: Option<&str>) -> Value {
    let mut b = vec![0u8; 84];
    b[..16].copy_from_slice(&[local_id as u8; 16]);
    b[16..20].copy_from_slice(&local_id.to_le_bytes());
    b[20] = 9; // a prim
    b[21] = 0x60; // State: where it is worn
    let special = 0x20u32 | if lines.is_some() { 0x100 } else { 0 };
    b[64..68].copy_from_slice(&special.to_le_bytes());
    b.extend_from_slice(&parent.to_le_bytes());
    b.push(0); // no extra parameters
    if let Some(lines) = lines {
        b.extend_from_slice(lines.as_bytes());
        b.push(0);
    }
    b.extend_from_slice(&[0x55; 23]); // the shape and the faces follow
    json!({
        "name": "ObjectUpdateCompressed",
        "blocks": { "ObjectData": [{ "Data": B64.encode(b), "UpdateFlags": 0 }] },
    })
}

// What is worn says in its update which inventory item it was put on from,
// in the full form of the update and in the compressed one. That is what an
// outfit is checked against once we have arrived.
#[test]
fn a_worn_object_names_its_inventory_item_in_either_form_of_update() {
    use crate::bridge::objects::{id_bytes, id_string, Worn};
    let mut st = SessionState { agent_id: SELF_AGENT.into(), ..Default::default() };
    route(&mut st, &self_update(SELF_AGENT, 0, [64.0, 64.0, 20.0]));
    let line = |item: &str| format!("AttachItemID STRING RW SV {item}");
    // The full form: prim `local_id` hung on us, its lines a field of the block.
    let full = |local_id: u32, lines: Option<&str>, data: Option<&str>| {
        let mut update = prim_update(local_id, 99, [0.0, 0.0, 0.1], [0.0; 3]);
        let block = &mut update["blocks"]["ObjectData"][0];
        block["State"] = json!(0x60);
        if let Some(lines) = lines {
            block["NameValue"] = json!(B64.encode(format!("{lines}\0")));
        }
        if let Some(data) = data {
            block["ObjectData"] = json!(data);
        }
        update
    };
    let own_id = |local_id: u32| format!("cc000000-0000-0000-0000-{local_id:012x}");
    let (hat, tail, belt) = (
        "a1000000-0000-0000-0000-000000000001",
        "a2000000-0000-0000-0000-000000000002",
        "a3000000-0000-0000-0000-000000000003",
    );
    let worn = |st: &SessionState, items: &[&str], unknown: usize| {
        assert_eq!(st.objects.worn_by(SELF_AGENT), Worn { items: items.iter().map(|i| id_bytes(i)).collect(), unknown });
    };

    route(&mut st, &full(10, Some(&line(hat)), None));
    route(&mut st, &compressed_worn_update(11, 99, Some(&line(tail))));
    worn(&st, &[hat, tail], 0);
    // A thing a script put on for a while names itself where the item
    // would stand: it is worn, and it is no item.
    route(&mut st, &full(12, Some(&line(&own_id(12))), None));
    route(&mut st, &compressed_worn_update(13, 99, Some(&line(&id_string(&[13; 16])))));
    worn(&st, &[hat, tail], 0);
    // What names nothing is worn all the same, as what is not known.
    route(&mut st, &full(14, None, None));
    route(&mut st, &compressed_worn_update(15, 99, None));
    route(&mut st, &compressed_worn_update(16, 99, Some("Title STRING RW SV Boss")));
    worn(&st, &[hat, tail], 3);
    // A later update that names nothing takes nothing away, in either form.
    route(&mut st, &full(10, None, None));
    route(&mut st, &compressed_worn_update(11, 99, None));
    worn(&st, &[hat, tail], 3);
    // An update that gives a prim no place still says what it came from.
    route(&mut st, &full(14, Some(&line(belt)), Some("")));
    worn(&st, &[hat, tail, belt], 2);
    // Taken off, it is worn no more.
    route(&mut st, &json!({ "name": "KillObject", "blocks": { "ObjectData": [{ "ID": 10 }] } }));
    worn(&st, &[tail, belt], 2);
}

#[test]
fn terse_self_update_moves_us_while_standing() {
    let mut st = SessionState { agent_id: SELF_AGENT.into(), ..Default::default() };
    route(&mut st, &self_update(SELF_AGENT, 0, [197.0, 171.0, 2088.0]));
    let a = route(&mut st, &terse_update(99, [199.0, 173.0, 2088.0]));
    assert_eq!(st.last_pos, Some([199.0, 173.0, 2088.0]));
    assert!(emit_of(&a, "position").is_some());
}

#[test]
fn terse_seat_offset_never_becomes_our_region_position() {
    // The sit race: a terse update carrying the seat-relative (0,0,1) can
    // be processed before the full update that records the parenting. It
    // must not be mistaken for standing at the region corner - that spot
    // poisons the parcel gate and every list distance until repaired.
    let mut st = SessionState { agent_id: SELF_AGENT.into(), ..Default::default() };
    route(&mut st, &self_update(SELF_AGENT, 0, [197.0, 171.0, 2088.0]));
    st.sit_pending = true; // the sit was requested; the sim is switching us
    let a = route(&mut st, &terse_update(99, [0.0, 0.0, 1.0]));
    assert!(emit_of(&a, "position").is_none());
    assert_eq!(
        st.last_pos,
        Some([197.0, 171.0, 2088.0]),
        "a seat offset must not become our position"
    );
}

#[test]
fn terse_while_seated_defers_to_the_seat_chain() {
    let mut st = SessionState { agent_id: SELF_AGENT.into(), ..Default::default() };
    st.objects.upsert(crate::bridge::objects::ObjectRow {
        local_id: 4242,
        pos: [100.0, 50.0, 2000.0],
        ..Default::default()
    });
    route(&mut st, &self_update(SELF_AGENT, 4242, [0.0, 0.0, 1.0]));
    assert_eq!(st.last_pos, Some([100.0, 50.0, 2001.0]), "track_self resolves via the seat");
    // A terse tick with a fresh seat-relative offset changes nothing:
    // while seated, the full updates and the radar own our position.
    let a = route(&mut st, &terse_update(99, [0.0, 0.0, 1.1]));
    assert!(emit_of(&a, "position").is_none());
    assert_eq!(st.last_pos, Some([100.0, 50.0, 2001.0]));
}

#[test]
fn another_residents_movement_is_never_ours() {
    let mut st = SessionState { agent_id: SELF_AGENT.into(), ..Default::default() };
    route(&mut st, &self_update(SELF_AGENT, 0, [197.0, 171.0, 2088.0]));
    st.objects.upsert(crate::bridge::objects::ObjectRow {
        local_id: 77,
        pcode: 47,
        full_id: crate::bridge::objects::id_bytes(OTHER),
        pos: [10.0, 10.0, 2088.0],
        ..Default::default()
    });
    // Our own row holds something that is not where we are: an offset
    // from a seat the engine has not been told about yet.
    st.objects.update_movement(99, [0.0, 0.0, 1.0], None);
    let a = route(&mut st, &terse_update(77, [12.0, 10.0, 2088.0]));
    assert!(emit_of(&a, "position").is_none());
    assert_eq!(st.last_pos, Some([197.0, 171.0, 2088.0]));
}

#[test]
fn our_own_object_update_says_where_we_are() {
    let mut st = SessionState { agent_id: SELF_AGENT.into(), ..Default::default() };
    let a = route(&mut st, &self_update(SELF_AGENT, 0, [64.0, 192.0, 2013.5]));
    assert_eq!(st.last_pos, Some([64.0, 192.0, 2013.5]));
    let pos = &emit_of(&a, "position").expect("position")["position"];
    assert_eq!(pos["z"], 2013.5);
    // Avatar row is tracked for sit/stand, but never listable as a nearby prim.
    assert!(
        st.objects.nearby([64.0, 192.0, 2013.5], 96.0).is_empty(),
        "our own avatar is not a nearby object"
    );
}

#[test]
fn sitting_position_is_relative_to_the_seat() {
    let mut st = SessionState { agent_id: SELF_AGENT.into(), ..Default::default() };
    st.objects.upsert(crate::bridge::objects::ObjectRow {
        local_id: 4242,
        pos: [100.0, 100.0, 2000.0],
        ..Default::default()
    });
    let a = route(&mut st, &self_update(SELF_AGENT, 4242, [0.5, -1.0, 0.75]));
    assert_eq!(st.last_pos, Some([100.5, 99.0, 2000.75]));
    assert!(st.sitting, "a parent means we're sitting on it");
    assert_eq!(emit_of(&a, "sit-state").expect("sit-state")["sitting"], true);

    // An untracked seat can't be resolved, so the last known position stands rather
    // than being overwritten with a bare offset.
    st.last_pos = Some([1.0, 2.0, 3.0]);
    route(&mut st, &self_update(SELF_AGENT, 777, [0.5, 0.5, 0.5]));
    assert_eq!(st.last_pos, Some([1.0, 2.0, 3.0]));
}

#[test]
fn losing_the_parent_means_we_stood_up() {
    let mut st = SessionState { agent_id: "me".into(), sitting: true, ..Default::default() };
    st.sit_object = "sofa".into();
    let a = route(&mut st, &self_update("me", 0, [10.0, 10.0, 25.0]));
    assert!(!st.sitting);
    assert!(st.sit_object.is_empty());
    assert_eq!(emit_of(&a, "sit-state").expect("sit-state")["sitting"], false);
}

#[test]
fn a_seat_on_the_ground_is_not_ended_by_word_of_the_avatar_that_names_no_seat() {
    // The sim has no message for a seat on the ground, and describes the
    // avatar there as it does one standing: without a parent. It does so
    // again whenever the avatar's tag changes - a group title, say - and
    // that used to be read as having stood up.
    let mut st = SessionState { agent_id: "me".into(), ..Default::default() };
    st.sit_on_ground();
    assert!(st.sitting && st.ground_sit);
    let a = route(&mut st, &self_update("me", 0, [10.0, 10.0, 25.0]));
    assert!(st.sitting, "still on the ground");
    assert!(emit_of(&a, "sit-state").is_none(), "and nothing new to say of it");
    // Standing up is our own doing, and ends it.
    st.stand();
    assert!(!st.sitting && !st.ground_sit);
    let a = route(&mut st, &self_update("me", 0, [10.0, 10.0, 25.0]));
    assert!(!st.sitting);
    assert!(emit_of(&a, "sit-state").is_none());
    // And standing up from an object leaves no seat named.
    let mut st = SessionState { sitting: true, sit_object: "sofa".into(), ..Default::default() };
    st.stand();
    assert!(!st.sitting && st.sit_object.is_empty());
}

#[test]
fn a_seat_on_an_object_takes_the_place_of_one_on_the_ground() {
    const SEAT: &str = "44444444-4444-4444-4444-444444444444";
    // Seated with the sim's approval: the ground is left, and losing
    // that seat later is standing up.
    let mut st = SessionState { agent_id: "me".into(), ..Default::default() };
    st.sit_on_ground();
    route(&mut st, &json!({ "name": "AvatarSitResponse", "blocks": { "SitObject": [{ "ID": SEAT }] } }));
    assert!(st.sitting && !st.ground_sit);
    assert_eq!(st.sit_object, SEAT);
    let a = route(&mut st, &self_update("me", 0, [10.0, 10.0, 25.0]));
    assert!(!st.sitting);
    assert_eq!(emit_of(&a, "sit-state").expect("sit-state")["sitting"], false);
    // Seated by a script, which only the avatar's parent tells of.
    let mut st = SessionState { agent_id: "me".into(), ..Default::default() };
    st.sit_on_ground();
    let a = route(&mut st, &self_update("me", 4242, [0.5, 0.0, 0.5]));
    assert!(st.sitting && !st.ground_sit);
    assert!(emit_of(&a, "sit-state").is_none(), "seated before and after");
    let a = route(&mut st, &self_update("me", 0, [10.0, 10.0, 25.0]));
    assert!(!st.sitting, "the parent gone, nothing holds the avatar down");
    assert_eq!(emit_of(&a, "sit-state").expect("sit-state")["sitting"], false);
}

#[test]
fn arriving_by_teleport_ends_a_seat_on_the_ground() {
    let mut st = SessionState { agent_id: "me".into(), ..Default::default() };
    st.sit_on_ground();
    let a = route(&mut st, &json!({
        "name": "TeleportLocal",
        "blocks": { "Info": [{
            "AgentID": "me", "LocationID": 1, "Position": [20.0, 30.0, 40.0],
            "LookAt": [0.0, 0.0, 0.0], "TeleportFlags": 0,
        }] },
    }));
    assert!(!st.sitting && !st.ground_sit);
    assert_eq!(emit_of(&a, "sit-state").expect("sit-state")["sitting"], false);
    // The avatar as the place arrived at describes it is one standing.
    let a = route(&mut st, &self_update("me", 0, [20.0, 30.0, 40.0]));
    assert!(!st.sitting);
    assert!(emit_of(&a, "sit-state").is_none());
}

#[test]
fn standing_after_sit_clears_parent_and_keeps_region_position() {
    let mut st = SessionState { agent_id: SELF_AGENT.into(), ..Default::default() };
    st.objects.upsert(crate::bridge::objects::ObjectRow {
        local_id: 4242,
        pos: [200.0, 171.0, 2088.0],
        ..Default::default()
    });
    route(&mut st, &self_update(SELF_AGENT, 4242, [1.0, 0.0, 0.5]));
    assert!(st.sitting);
    route(&mut st, &self_update(SELF_AGENT, 0, [201.0, 171.0, 2088.0]));
    assert!(!st.sitting);
    assert_eq!(st.last_pos, Some([201.0, 171.0, 2088.0]));
    let avatar_id = st.objects.agent_local_id(SELF_AGENT).expect("avatar row");
    assert_eq!(st.objects.parent_id_of(avatar_id), Some(0));
    let pos = st
        .objects
        .agent_region_pos(SELF_AGENT)
        .expect("avatar region pos");
    assert!(
        (pos[2] - 2088.0).abs() < 0.1,
        "stand-up must not double seat height, got z={}",
        pos[2]
    );
}

#[test]
fn a_teleport_stands_us_up() {
    let mut st = SessionState { agent_id: "me".into(), sitting: true, ..Default::default() };
    let a = route(&mut st, &json!({
        "name": "TeleportLocal",
        "blocks": { "Info": [{
            "AgentID": "me", "LocationID": 1, "Position": [20.0, 30.0, 40.0],
            "LookAt": [0.0, 0.0, 0.0], "TeleportFlags": 0,
        }] },
    }));
    assert!(!st.sitting, "arriving anywhere means we're on our feet");
    assert_eq!(emit_of(&a, "sit-state").expect("sit-state")["sitting"], false);
    // A teleport to another region finishes over the event queue.
    let mut st = SessionState { agent_id: "me".into(), sitting: true, sit_object: "sofa".into(), ..Default::default() };
    let a = route_eq(&mut st, "TeleportFinish", &json!({
        "Info": [{ "SimIP": [10, 0, 0, 2], "SimPort": 13001, "SeedCapability": "https://sim.example/cap/1", "RegionHandle": [0, 3, 232, 0, 0, 3, 232, 0] }]
    }));
    assert!(!st.sitting);
    assert!(st.sit_object.is_empty());
    assert_eq!(emit_of(&a, "sit-state").expect("sit-state")["sitting"], false);
    assert!(emit_of(&a, "teleport-finish").is_some());
}

#[test]
fn a_region_crossing_keeps_the_seat() {
    // Riding a vehicle over the border: the new region confirms the
    // arrival like any other, and the rider is still on the vehicle.
    let mut st = SessionState { agent_id: "me".into(), sitting: true, sit_object: "boat".into(), ..Default::default() };
    let a = route_eq(&mut st, "CrossedRegion", &json!({
        "RegionData": [{ "SimIP": [10, 0, 0, 3], "SimPort": 13002, "SeedCapability": "https://sim.example/cap/2", "RegionHandle": [0, 3, 233, 0, 0, 3, 232, 0] }],
        "Info": [{ "Position": [2.0, 100.0, 21.0], "LookAt": [1.0, 0.0, 0.0] }],
    }));
    assert!(emit_of(&a, "sit-state").is_none());
    let a = route(&mut st, &json!({
        "name": "AgentMovementComplete",
        "blocks": {
            "AgentData": [{ "AgentID": "me", "SessionID": "s" }],
            "Data": [{ "Position": [2.0, 100.0, 21.0], "LookAt": [1.0, 0.0, 0.0], "RegionHandle": "0", "Timestamp": 0 }],
        }
    }));
    assert!(st.sitting, "the arrival is no reason to be on one's feet");
    assert_eq!(st.sit_object, "boat");
    assert!(emit_of(&a, "sit-state").is_none());
    assert!(emit_of(&a, "position").is_some());
}

#[test]
fn mute_list_file_parses_to_its_entries() {
    let file = "\
1 11111111-1111-1111-1111-111111111111 Ruth Resident|0
2 22222222-2222-2222-2222-222222222222 Noisy Box|1
3 33333333-3333-3333-3333-333333333333 Some Group|0
1 44444444-4444-4444-4444-444444444444 Bob Linden|4
0 00000000-0000-0000-0000-000000000000 Legacy Name|0

";
    let entries = parse_mute_list(file);
    let row = |id: &str, name: &str, kind: i64, flags: i64| json!({ "id": id, "name": name, "type": kind, "flags": flags });
    assert_eq!(
        entries,
        vec![
            row("11111111-1111-1111-1111-111111111111", "Ruth Resident", 1, 0),
            row("22222222-2222-2222-2222-222222222222", "Noisy Box", 2, 1),
            row("33333333-3333-3333-3333-333333333333", "Some Group", 3, 0),
            row("44444444-4444-4444-4444-444444444444", "Bob Linden", 1, 4),
            row("", "Legacy Name", 0, 0),
        ],
        "every entry is listed, in the file's order, and one made by name has no id"
    );
    assert!(parse_mute_list("").is_empty());
    assert!(parse_mute_list("nonsense").is_empty());
}

/// An entry made by name is told from the others by its name alone: an id
/// written beside it is not its own, an id that is none makes any entry one
/// by name, the same name twice is one entry - the first, with what that
/// one lets through - and with no name there is nothing to show or to take
/// off.
#[test]
fn an_entry_made_by_name_is_listed_by_its_name_alone() {
    let text = format!(
        "0 88888888-8888-8888-8888-888888888888 Old Name|0\n\
         2 {NO_ID} Ghost Box|8\n\
         1 6666 Half An Id|2\n\
         0 {NO_ID} Old Name|4\n\
         2 {NO_ID} Ghost Box|1\n\
         0 {NO_ID} |0\n\
         0 {NO_ID}\n\
         4 99999999-9999-9999-9999-999999999999 |0\n\
         1 55555555-5555-5555-5555-555555555555 Old Name|0\n"
    );
    let row = |id: &str, name: &str, kind: i64, flags: i64| json!({ "id": id, "name": name, "type": kind, "flags": flags });
    assert_eq!(
        parse_mute_list(&text),
        vec![
            row("", "Old Name", 0, 0),
            row("", "Ghost Box", 0, 8),
            row("", "Half An Id", 0, 2),
            row("99999999-9999-9999-9999-999999999999", "", 4, 0),
            row("55555555-5555-5555-5555-555555555555", "Old Name", 1, 0),
        ]
    );
}

/// A file arrives a packet at a time: the first carries a big-endian size in front of
/// the payload, the last is flagged, and every packet has to be acknowledged or the
/// sim keeps resending it.
#[test]
fn an_xfer_is_reassembled_and_acknowledged() {
    let mut st = SessionState { agent_id: "me".into(), now_ms: 1, ..Default::default() };
    let id = 4242u64;
    st.xfers.insert(id, XferIn { kind: "mute-list".into(), ..Default::default() });

    let line = "1 55555555-5555-5555-5555-555555555555 Mute Me|0\n";
    let (head, tail) = line.as_bytes().split_at(10);
    let mut first = (line.len() as u32).to_be_bytes().to_vec();
    first.extend_from_slice(head);

    let packet = |id: u64, num: u32, data: &[u8]| {
        json!({
            "name": "SendXferPacket",
            "blocks": {
                "XferID": [{ "ID": id.to_string(), "Packet": num }],
                "DataPacket": [{ "Data": B64.encode(data) }],
            },
        })
    };
    let a = route(&mut st, &packet(id, 0, &first));
    assert!(
        a.iter().any(|x| matches!(x, Action::Send { name, .. } if name == "ConfirmXferPacket")),
        "every packet has to be confirmed"
    );
    assert_eq!(st.xfers[&id].data.len(), head.len(), "the size prefix isn't payload");

    // Last packet: high bit set.
    let a = route(&mut st, &packet(id, 1 | 0x8000_0000, tail));
    assert!(!st.xfers.contains_key(&id), "a finished transfer is dropped");
    let entries = emit_of(&a, "mute-list").expect("mute-list")["entries"].as_array().cloned().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["name"], "Mute Me");
}

#[test]
fn cached_mute_list_prompts_one_fresh_request() {
    let mut st = SessionState { agent_id: "me".into(), ..Default::default() };
    let pkt = json!({ "name": "UseCachedMuteList", "blocks": { "AgentData": [{ "AgentID": "me" }] } });
    let first = route(&mut st, &pkt);
    assert!(first.iter().any(|a| matches!(a, Action::Send { name, .. } if name == "MuteListRequest")));
    let second = route(&mut st, &pkt);
    assert!(second.is_empty(), "asking twice would never end");
}

#[test]
fn mute_filter_covers_every_type_held_by_an_id() {
    let text = "1 55555555-5555-5555-5555-555555555555 Rude Resident|0\n\
                2 66666666-6666-6666-6666-666666666666 Spammy Object|0\n\
                3 77777777-7777-7777-7777-777777777777 Loud Group|0\n\
                0 00000000-0000-0000-0000-000000000000 legacy name|\n\
                0 88888888-8888-8888-8888-888888888888 Old Name|0\n";
    assert_eq!(parse_mute_list(text).len(), 5, "the list shows them all");
    let ids = parse_mute_filters(text);
    assert_eq!(ids.len(), 3, "every real id filters, whatever its type");
    assert!(ids.contains_key("55555555-5555-5555-5555-555555555555"));
    assert!(ids.contains_key("66666666-6666-6666-6666-666666666666"));
    assert!(ids.contains_key("77777777-7777-7777-7777-777777777777"));
    assert!(
        !ids.contains_key("88888888-8888-8888-8888-888888888888"),
        "an entry made by name is held by its name: the id beside it blocks nothing"
    );
}

/// What an entry made by name blocks is its name, whatever id is written
/// beside it - so taking the name off the list frees all of it.
#[test]
fn an_id_beside_an_entry_made_by_name_blocks_nothing() {
    let beside = "88888888-8888-8888-8888-888888888888";
    let mut st = me_state();
    st.take_mute_list(&format!("0 {beside} Old Name|0\n"));
    assert!(st.is_muted_name("Old Name"));
    assert!(!st.is_muted(beside));
    assert!(!st.is_muted_account("Old Name"), "no account is held for it either");
    assert!(emit_of(&route(&mut st, &chat_packet(2, 1, 1, "New Name", beside, "hi")), "chat").is_some());
    assert!(route(&mut st, &chat_packet(2, 1, 1, "Old Name", beside, "hi")).is_empty());
    st.note_unblock_name("Old Name");
    assert!(emit_of(&route(&mut st, &chat_packet(2, 1, 1, "Old Name", beside, "hi")), "chat").is_some());
}

#[test]
fn a_name_taken_off_the_list_stays_off_through_a_fetch() {
    let file = format!("0 {NO_ID} Spam Cube|0\n0 {NO_ID} Spam Sign|0\n");
    let mut st = me_state();
    st.take_mute_list(&file);
    assert!(st.is_muted_name("Spam Cube"));
    // The name is held as the list has it, whatever stands around it.
    st.note_unblock_name(" Spam Cube ");
    assert!(!st.is_muted_name("Spam Cube"));
    assert!(st.is_muted_name("Spam Sign"), "the other names stay");
    // A list fetched now can be older than the removal.
    st.take_mute_list(&file);
    assert!(!st.is_muted_name("Spam Cube"));
    assert!(st.is_muted_name("Spam Sign"));
}

#[test]
fn the_fetched_block_list_is_shown_whole_and_names_are_asked_for_residents_alone() {
    let object = "66666666-6666-6666-6666-666666666666";
    let group = "77777777-7777-7777-7777-777777777777";
    let mut st = me_state();
    st.xfers.insert(4250, XferIn { kind: "mute-list".into(), ..Default::default() });
    let file = format!(
        "1 {OTHER} Ruth Resident|0\n2 {object} Ruth Resident|0\n3 {group} Loud Group|0\n0 {NO_ID} Spam Cube|0\n"
    );
    let a = route(&mut st, &mute_list_packet(4250, &file));
    let entries = emit_of(&a, "mute-list").expect("mute-list")["entries"].as_array().cloned().unwrap();
    let shown: Vec<(String, i64)> =
        entries.iter().map(|entry| (inst_str(entry, "id"), inst_i64(entry, "type"))).collect();
    assert_eq!(
        shown,
        vec![(OTHER.to_string(), 1), (object.to_string(), 2), (group.to_string(), 3), (String::new(), 0)]
    );
    let asked: Vec<&Vec<String>> = a
        .iter()
        .filter_map(|x| match x {
            Action::ResolveNames(ids) => Some(ids),
            _ => None,
        })
        .collect();
    assert_eq!(asked, vec![&vec![OTHER.to_string()]], "an object, a group and a name are nobody to look up");
    // And only a resident's entry names an account: unblocked, the object
    // that bears their name leaves none behind.
    assert!(st.is_muted_account("ruth.resident"));
    st.note_unblock(OTHER);
    assert!(!st.is_muted_account("ruth.resident"));
    assert!(st.is_muted(object));
}

#[test]
fn a_block_list_of_no_residents_asks_no_names() {
    let mut st = me_state();
    st.xfers.insert(4251, XferIn { kind: "mute-list".into(), ..Default::default() });
    let file = format!("2 66666666-6666-6666-6666-666666666666 Noisy Box|0\n0 {NO_ID} Spam Cube|0\n");
    let a = route(&mut st, &mute_list_packet(4251, &file));
    assert_eq!(emit_of(&a, "mute-list").expect("mute-list")["entries"].as_array().unwrap().len(), 2);
    assert!(!a.iter().any(|x| matches!(x, Action::ResolveNames(_))));
}

#[test]
fn blocks_made_during_a_list_fetch_survive_the_fetch() {
    let mut st = me_state();
    // A block sent while the (older) list file is in flight must not be
    // undone when that file lands.
    st.note_block(OTHER, "Ruth Resident");
    st.take_mute_list("");
    assert!(st.is_muted_text(OTHER));
    // Same for an unblock racing a file that still carries the entry.
    st.note_unblock(OTHER);
    st.take_mute_list(&format!("1 {OTHER} Ruth Resident|0\n"));
    assert!(!st.is_muted(OTHER));
}

fn mute_row(id: &str, name: &str, kind: i64, flags: i64) -> Value {
    json!({ "id": id, "name": name, "type": kind, "flags": flags })
}

/// The rows a fetched list is shown by are the list as this session has left
/// it. The sim's file can be the one from before a write: a list asked for
/// right after a block came back without the new row, and one asked for
/// right after an unblock brought the old row back.
#[test]
fn a_fetched_list_is_shown_as_this_session_has_left_it() {
    let object = "6666bbbb-6666-6666-6666-666666666666";
    let group = "77777777-7777-7777-7777-777777777777";
    let fresh = "3333aaaa-3333-3333-3333-333333333333";
    // An id counts the same in capitals, in the file as in what is asked.
    let stale = format!(
        "1 {OTHER} Ruth Resident|0\n2 {} Noisy Box|0\n3 {group} Loud Group|0\n\
         0 {NO_ID} Spam Cube|0\n0 {NO_ID} Spam Sign|0\n",
        object.to_uppercase()
    );
    let mut st = me_state();
    // Blocked in capitals and with blanks around the name, as a caller may.
    st.note_block(&fresh.to_uppercase(), " Bob Resident ");
    st.note_unblock(object);
    st.note_unblock_name("Spam Cube");
    st.xfers.insert(4260, XferIn { kind: "mute-list".into(), ..Default::default() });
    let a = route(&mut st, &mute_list_packet(4260, &stale));
    let entries = emit_of(&a, "mute-list").expect("mute-list")["entries"].as_array().cloned().unwrap();
    assert_eq!(
        entries,
        vec![
            mute_row(OTHER, "Ruth Resident", 1, 0),
            mute_row(group, "Loud Group", 3, 0),
            mute_row("", "Spam Sign", 0, 0),
            mute_row(fresh, "Bob Resident", 1, 0),
        ],
        "what was taken off is not shown, what was blocked is - a resident, under the name it was sent with"
    );
    // The new row's name is asked for with the others'.
    let asked: Vec<&Vec<String>> = a
        .iter()
        .filter_map(|x| match x {
            Action::ResolveNames(ids) => Some(ids),
            _ => None,
        })
        .collect();
    assert_eq!(asked, vec![&vec![OTHER.to_string(), fresh.to_string()]]);
    // The filter says the same as the rows.
    assert!(st.is_muted_text(fresh) && !st.is_muted(object) && !st.is_muted_name("Spam Cube"));
    assert!(st.is_muted(group) && st.is_muted_name("Spam Sign"));
}

#[test]
fn a_block_the_grid_has_filed_is_listed_once_and_the_last_write_counts() {
    let file = format!("1 {OTHER} Ruth Resident|0\n");
    let mut st = me_state();
    st.note_block(OTHER, "ruth.resident");
    assert_eq!(st.take_mute_list(""), vec![mute_row(OTHER, "ruth.resident", 1, 0)], "not filed yet");
    assert_eq!(
        st.take_mute_list(&file),
        vec![mute_row(OTHER, "Ruth Resident", 1, 0)],
        "filed: one row, as the file has it"
    );
    // A block made here is a whole one, whatever an older entry let through.
    assert_eq!(
        st.take_mute_list(&format!("1 {OTHER} Ruth Resident|1\n")),
        vec![mute_row(OTHER, "Ruth Resident", 1, 0)]
    );
    assert!(st.is_muted_text(OTHER));
    // Blocked and then taken off: gone, whichever file comes.
    st.note_unblock(OTHER);
    assert!(st.take_mute_list(&file).is_empty());
    assert!(st.take_mute_list("").is_empty());
    // Taken off and then blocked again: there, whichever file comes.
    st.note_block(OTHER, "");
    assert_eq!(st.take_mute_list(""), vec![mute_row(OTHER, "", 1, 0)], "sent with no name");
    assert_eq!(st.take_mute_list(&file), vec![mute_row(OTHER, "Ruth Resident", 1, 0)]);
    // An id the file writes in capitals is the same id: one row, the file's.
    let lettered = "abcdef00-0000-0000-0000-000000000000";
    let mut st = me_state();
    st.note_block(lettered, "ruth.resident");
    assert_eq!(
        st.take_mute_list(&format!("1 {} Ruth Resident|0\n", lettered.to_uppercase())),
        vec![mute_row(&lettered.to_uppercase(), "Ruth Resident", 1, 0)]
    );
    // Several blocks the file does not have come in the order of their ids,
    // behind what the file has.
    let mut st = me_state();
    let made = ["7", "2", "f", "0", "a", "5", "c", "9"]
        .map(|n| format!("{n}0000000-0000-0000-0000-000000000000"));
    for id in &made {
        st.note_block(id, "Somebody");
    }
    let rows = st.take_mute_list(&file);
    let ids: Vec<String> = rows.iter().map(|entry| inst_str(entry, "id")).collect();
    let mut sorted = made.to_vec();
    sorted.sort();
    assert_eq!(ids, [vec![OTHER.to_string()], sorted].concat());
}

/// A name and an id are two things on the list: taking one off takes no row
/// of the other along, even where they share a name.
#[test]
fn a_name_taken_off_takes_no_row_with_an_id_along_and_an_id_no_name() {
    let object = "66666666-6666-6666-6666-666666666666";
    let file = format!("0 {NO_ID} Spam Cube|0\n2 {object} Spam Cube|0\n");
    let mut st = me_state();
    st.note_unblock_name("Spam Cube");
    assert_eq!(st.take_mute_list(&file), vec![mute_row(object, "Spam Cube", 2, 0)]);
    let mut st = me_state();
    st.note_unblock(object);
    assert_eq!(st.take_mute_list(&file), vec![mute_row("", "Spam Cube", 0, 0)]);
    // An entry made by name with an id written beside it is a name: a block
    // or an unblock of that id is not about it.
    let beside = format!("0 {object} Old Name|0\n");
    let mut st = me_state();
    st.note_unblock(object);
    assert_eq!(st.take_mute_list(&beside), vec![mute_row("", "Old Name", 0, 0)]);
    st.note_block(object, "Noisy Box");
    assert_eq!(
        st.take_mute_list(&beside),
        vec![mute_row("", "Old Name", 0, 0), mute_row(object, "Noisy Box", 1, 0)]
    );
}

#[test]
fn mute_flags_exempt_text_but_not_prompts() {
    // A voice-only mute made in a full viewer (flags bit 1 = text exempt)
    // must NOT silence text here, while a full mute (flags 0) must.
    let text = "1 55555555-5555-5555-5555-555555555555 Voice Only|1\n";
    let mut st = me_state();
    st.muted = parse_mute_filters(text);
    assert!(st.is_muted("55555555-5555-5555-5555-555555555555"), "still a mute entry");
    assert!(!st.is_muted_text("55555555-5555-5555-5555-555555555555"), "text is exempt");
    let a = route(&mut st, &chat_packet(1, 1, 1, "Voice Only", "55555555-5555-5555-5555-555555555555", "hi"));
    assert!(emit_of(&a, "chat").is_some(), "text-exempt entries keep chatting");
}

#[test]
fn chat_from_blocked_agents_and_their_objects_is_dropped() {
    let mut st = me_state();
    st.muted.insert(OTHER.into(), 0);
    assert!(route(&mut st, &chat_packet(1, 1, 1, "Ruth Resident", OTHER, "unheard")).is_empty());
    // Their objects are silent too, whether muted by object id or by owner.
    let mut pkt = chat_packet(2, 1, 1, "Cube", "66666666-6666-6666-6666-666666666666", "buy now");
    pkt["blocks"]["ChatData"][0]["OwnerID"] = json!(OTHER);
    assert!(route(&mut st, &pkt).is_empty());
    // Everyone else still comes through.
    let ok = route(&mut st, &chat_packet(1, 1, 1, "Ann", "33333333-3333-3333-3333-333333333333", "hello"));
    assert!(emit_of(&ok, "chat").is_some());
}

#[test]
fn ims_and_offers_from_blocked_senders_are_dropped_but_replies_pass() {
    let mut st = me_state();
    st.muted.insert(OTHER.into(), 0);
    let zero = "00000000-0000-0000-0000-000000000000";
    let tx = "33333333-3333-3333-3333-333333333333";
    assert!(route(&mut st, &im_packet(0, OTHER, ME, false, zero, "hello", "")).is_empty(), "plain IM");
    assert!(route(&mut st, &im_packet(41, OTHER, ME, false, "0", "", "")).is_empty(), "typing ping");
    assert!(route(&mut st, &im_packet(22, OTHER, ME, false, tx, "Join me", "1|1|1|1|1|1|1|1|M")).is_empty(), "teleport offer");
    assert!(route(&mut st, &im_packet(38, OTHER, ME, false, tx, "", "")).is_empty(), "friendship offer");
    assert!(route(&mut st, &im_packet(4, OTHER, ME, false, tx, "Blue Hat", "")).is_empty(), "inventory offer");
    // A friendship card offer is an offer too.
    let card = json!({
        "name": "OfferCallingCard",
        "blocks": {
            "AgentData": [{ "AgentID": OTHER, "SessionID": "s" }],
            "AgentBlock": [{ "DestID": ME, "TransactionID": tx }],
        }
    });
    assert!(route(&mut st, &card).is_empty(), "calling card offer");
    // Answers to things WE initiated still land.
    let a = route(&mut st, &im_packet(23, OTHER, ME, false, tx, "", ""));
    assert!(emit_of(&a, "teleport-accepted").is_some(), "their reply to our offer");
}

/// A resident's offer with the bucket the grid gives it: the asset type, then
/// the id of the copy that is in the inventory already.
fn item_offer_packet(from: &str, tx: &str, object: [u8; 16]) -> Value {
    let mut bucket = vec![6u8];
    bucket.extend_from_slice(&object);
    let mut pkt = im_packet(4, from, ME, false, tx, "Blue Hat", "");
    pkt["blocks"]["MessageBlock"][0]["BinaryBucket"] = json!(B64.encode(bucket));
    pkt
}

#[test]
fn what_a_blocked_resident_hands_over_goes_to_trash_and_nobody_is_answered() {
    let tx = "33333333-3333-3333-3333-333333333333";
    let copy = "aa000000-0000-0000-0000-000000000001";
    let mut object = [0u8; 16];
    object[0] = 0xaa;
    object[15] = 1;
    let offer = |object: [u8; 16]| item_offer_packet(OTHER, tx, object);
    let filed = vec![Action::DiscardOffer { object_id: copy.to_string() }];

    // Nobody blocked: the offer is a card to answer, and it names the copy.
    let mut st = me_state();
    let a = route(&mut st, &offer(object));
    assert_eq!(emit_of(&a, "event").expect("the card")["prompt"]["itemId"], copy);
    assert!(!a.iter().any(|x| matches!(x, Action::DiscardOffer { .. })), "nothing is filed unasked");

    // Blocked: no card, no reply to anyone, and the copy is filed in Trash.
    st.muted.insert(OTHER.into(), 0);
    assert_eq!(route(&mut st, &offer(object)), filed);

    // A sender whose name is blocked as a name is met the same way.
    let mut st = me_state();
    st.take_mute_list(&format!("0 {NO_ID} Ruth Resident|0\n"));
    assert_eq!(route(&mut st, &offer(object)), filed);

    // An offer that names no object leaves nothing to file, and neither does
    // a bucket that is not the grid's: an id cut short, or a byte too many.
    let mut st = me_state();
    st.muted.insert(OTHER.into(), 0);
    assert!(route(&mut st, &offer([0u8; 16])).is_empty(), "the null id");
    let mut short = offer(object);
    short["blocks"]["MessageBlock"][0]["BinaryBucket"] = json!(B64.encode([6u8, 0xaa, 0, 0]));
    assert!(route(&mut st, &short).is_empty(), "a bucket cut short");
    let mut bucket = vec![6u8];
    bucket.extend_from_slice(&object);
    bucket.push(0);
    let mut long = offer(object);
    long["blocks"]["MessageBlock"][0]["BinaryBucket"] = json!(B64.encode(&bucket));
    assert!(route(&mut st, &long).is_empty(), "a bucket a byte too long");
    // Nor does such a bucket name a copy on the card of somebody not blocked.
    let a = route(&mut me_state(), &long);
    assert_eq!(emit_of(&a, "event").expect("the card")["prompt"]["itemId"], "");

    // What a blocked owner's object offers was never handed over, and a
    // friendship offer leaves nothing behind: both stay without an answer.
    let mut from_object = offer(object);
    from_object["blocks"]["MessageBlock"][0]["Dialog"] = json!(9);
    assert!(route(&mut st, &from_object).is_empty(), "an object's offer");
    assert!(route(&mut st, &im_packet(38, OTHER, ME, false, tx, "", "")).is_empty(), "a friendship offer");

    // An entry that spares text spares offers: the card comes as ever.
    let mut st = me_state();
    st.muted.insert(OTHER.into(), MUTE_FLAG_TEXT_EXEMPT);
    let a = route(&mut st, &offer(object));
    assert!(emit_of(&a, "event").is_some());
    assert!(!a.iter().any(|x| matches!(x, Action::DiscardOffer { .. })));
}

#[test]
fn object_im_is_dropped_when_the_object_id_is_blocked() {
    let mut st = me_state();
    // Dialog 19 carries the object's id in the ID field; the sender field
    // holds the owner. Blocking the object alone must be enough.
    let object_id = "66666666-6666-6666-6666-666666666666";
    st.muted.insert(object_id.into(), 0);
    assert!(route(&mut st, &im_packet(19, OTHER, ME, false, object_id, "spam", "")).is_empty());
    // The alert form carries the same ids, and the same block applies.
    assert!(route(&mut st, &im_packet(31, OTHER, ME, false, object_id, "spam", "")).is_empty());
}

// An object's IM names the OBJECT in FromAgentName ("Ruth Resident" in
// the fixture stands in for it) while AgentID is the owner. It used to be
// cached as the owner's name for the whole session and, for 19/31, to
// open an IM tab with the owner as if they had typed it.
#[test]
fn object_ims_are_object_chat_and_never_label_the_owner() {
    let mut st = me_state();
    let object_id = "66666666-6666-6666-6666-666666666666";
    let a = route(&mut st, &im_packet(19, OTHER, ME, false, object_id, "Rent is due", ""));
    assert!(emit_of(&a, "im").is_none(), "no IM tab for the owner");
    assert!(!a.iter().any(|x| matches!(x, Action::ResolveNames(_))), "the owner is not looked up by the object's name");
    let c = emit_of(&a, "chat").expect("object chat line");
    assert_eq!(c["source"], "object");
    assert_eq!(c["fromId"], object_id);
    assert_eq!(c["fromName"], "Ruth Resident");
    assert_eq!(c["ownerId"], OTHER);
    assert_eq!(c["channel"], 0);
    assert_eq!(c["alert"], false);
    assert!(st.cached_name(OTHER).is_none(), "the object's name must not stick to the owner");

    // The alert form is the same line, flagged.
    let a = route(&mut st, &im_packet(31, OTHER, ME, false, object_id, "Low on fuel", ""));
    let c = emit_of(&a, "chat").expect("alert line");
    assert_eq!(c["source"], "object");
    assert_eq!(c["alert"], true);
    assert_eq!(c["ownerId"], OTHER);

    // A group-owned object (FromGroup set) is still object chat, not a
    // phantom group session.
    let a = route(&mut st, &im_packet(19, OTHER, ME, true, object_id, "Group rental notice", ""));
    assert!(emit_of(&a, "im").is_none());
    assert_eq!(emit_of(&a, "chat").unwrap()["ownerIsGroup"], true);

    // A task inventory offer keeps its card but likewise leaves the owner unnamed.
    let a = route(&mut st, &im_packet(9, OTHER, ME, false, "33333333-3333-3333-3333-333333333333", "Blue Hat", ""));
    let e = emit_of(&a, "event").expect("offer card");
    assert_eq!(e["prompt"]["fromTask"], true);
    assert!(!a.iter().any(|x| matches!(x, Action::ResolveNames(_))));
    assert!(st.cached_name(OTHER).is_none());

    // An empty object IM is nothing to show.
    assert!(route(&mut st, &im_packet(19, OTHER, ME, false, object_id, "", "")).is_empty());
    // A blocked owner silences their objects, alert form included.
    st.muted.insert(OTHER.into(), 0);
    assert!(route(&mut st, &im_packet(19, OTHER, ME, false, object_id, "spam", "")).is_empty());
    assert!(route(&mut st, &im_packet(31, OTHER, ME, false, object_id, "spam", "")).is_empty());
}

// What the user's own objects send them - a vendor's sale notice, a rental
// box's reminder, an item handed over - names the user as the owner in
// AgentID. It is no echo of anything the user sent, and it used to be
// dropped as one.
#[test]
fn the_users_own_objects_reach_them() {
    let mut st = me_state();
    let object_id = "66666666-6666-6666-6666-666666666666";
    let a = route(&mut st, &im_packet(19, ME, ME, false, object_id, "Sold: Blue Hat for L$50", ""));
    let c = emit_of(&a, "chat").expect("the vendor's line");
    assert_eq!(c["source"], "object");
    assert_eq!(c["fromId"], object_id);
    assert_eq!(c["ownerId"], ME);
    assert_eq!(c["text"], "Sold: Blue Hat for L$50");
    let a = route(&mut st, &im_packet(31, ME, ME, false, object_id, "Rent runs out tomorrow", ""));
    assert_eq!(emit_of(&a, "chat").expect("the alert form")["alert"], true);
    let a = route(&mut st, &im_packet(9, ME, ME, false, "33333333-3333-3333-3333-333333333333", "Blue Hat", ""));
    assert_eq!(emit_of(&a, "event").expect("the offer card")["prompt"]["fromTask"], true);
    assert!(st.cached_name(ME).is_none(), "the object's name does not replace the user's");
    // Blocking the object still silences it.
    st.muted.insert(object_id.into(), 0);
    assert!(route(&mut st, &im_packet(19, ME, ME, false, object_id, "spam", "")).is_empty());
    // Anything else that names the user as its sender is an echo.
    for dialog in [0, 17, 22, 38, 41] {
        assert!(route(&mut st, &im_packet(dialog, ME, ME, false, object_id, "echo", "")).is_empty(), "dialog {dialog}");
    }
}

fn group_invite_packet(group: &str, tx: &str, text: &str, bucket: &[u8]) -> Value {
    let mut pkt = im_packet(3, group, ME, true, tx, text, "");
    pkt["blocks"]["MessageBlock"][0]["BinaryBucket"] = json!(B64.encode(bucket));
    pkt
}

#[test]
fn group_invitation_becomes_a_prompt_card() {
    let group = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";
    let tx = "33333333-3333-3333-3333-333333333333";
    // [S32 big-endian fee][role uuid]
    let mut bucket = 500i32.to_be_bytes().to_vec();
    bucket.extend_from_slice(&[0xAB; 16]);
    let mut st = me_state();
    let a = route(&mut st, &group_invite_packet(group, tx, "Come join us", &bucket));
    assert!(emit_of(&a, "im").is_none(), "not a plain IM any more");
    assert!(!a.iter().any(|x| matches!(x, Action::ResolveNames(_))), "the group is not an avatar to look up");
    let e = emit_of(&a, "event").expect("invitation card");
    assert_eq!(e["kind"], "interactive-prompt");
    assert_eq!(e["type"], "group-invitation");
    assert_eq!(e["source"], "system");
    assert_eq!(e["fromId"], group);
    assert_eq!(e["groupId"], group);
    assert_eq!(e["fromName"], "Ruth Resident");
    assert_eq!(e["text"], "Come join us");
    let p = &e["prompt"];
    assert_eq!(p["type"], "group-invitation");
    assert_eq!(p["groupId"], group);
    assert_eq!(p["fromName"], "Ruth Resident");
    assert_eq!(p["transactionId"], tx);
    assert_eq!(p["fee"], 500);
    assert_eq!(p["roleId"], "abababab-abab-abab-abab-abababababab");
    assert_eq!(p["message"], "Come join us");
    assert_eq!(p["resolved"], false);
    assert!(st.cached_name(group).is_none(), "the inviter's name must not label the group");

    // Online plus offline delivery replay the same invitation: one card.
    st.now_ms = 1500;
    assert!(route(&mut st, &group_invite_packet(group, tx, "Come join us", &bucket)).is_empty());

    // No message text gets a stock line naming the inviter.
    let mut st = me_state();
    let a = route(&mut st, &group_invite_packet(group, tx, "", &bucket));
    assert_eq!(emit_of(&a, "event").unwrap()["text"], "Ruth Resident has invited you to join a group.");

    // Already a member (FIRE-20385): nothing to answer.
    let mut st = me_state();
    st.groups.insert(group.to_string());
    assert!(route(&mut st, &group_invite_packet(group, tx, "Come join us", &bucket)).is_empty());

    // A malformed bucket is dropped, not guessed at.
    let mut st = me_state();
    assert!(route(&mut st, &group_invite_packet(group, tx, "Come join us", &bucket[..19])).is_empty());
    assert!(route(&mut st, &im_packet(3, group, ME, true, tx, "Come join us", "")).is_empty());

    // A blocked group invites nobody.
    let mut st = me_state();
    st.muted.insert(group.into(), 0);
    assert!(route(&mut st, &group_invite_packet(group, tx, "Come join us", &bucket)).is_empty());
}

#[test]
fn group_notice_from_blocked_group_is_dropped() {
    let mut st = me_state();
    st.muted.insert("aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa".into(), 0);
    let mut bucket = vec![0u8, 0u8];
    bucket.extend_from_slice(&[0xAA; 16]);
    let pkt = json!({
        "name": "ImprovedInstantMessage",
        "blocks": {
            "AgentData": [{ "AgentID": OTHER, "SessionID": "s" }],
            "MessageBlock": [{
                "FromGroup": true, "ToAgentID": ME, "Offline": 0, "Dialog": 32,
                "ID": "33333333-3333-3333-3333-333333333333", "Timestamp": 0,
                "FromAgentName": B64.encode(b"Pantera\0"),
                "Message": B64.encode(b"Meeting|Bring snacks.\0"),
                "BinaryBucket": B64.encode(&bucket),
            }]
        }
    });
    assert!(route(&mut st, &pkt).is_empty());
}

#[test]
fn chatterbox_invitation_from_blocked_sender_cannot_open_a_session() {
    let mut st = me_state();
    st.muted.insert(OTHER.into(), 0);
    let session = "55555555-5555-5555-5555-555555555555";
    let body = json!({ "instantmessage": { "message_params": {
        "from_id": OTHER, "id": session, "from_name": "Ruth", "message": "ping",
    } } });
    assert!(route_eq(&mut st, "ChatterBoxInvitation", &body).is_empty());
    // With the session already open, it stays open but their text is dropped.
    st.im_rosters.insert(session.into(), ImRoster::default());
    let a = route_eq(&mut st, "ChatterBoxInvitation", &body);
    assert!(emit_of(&a, "im").is_none());
    assert!(
        a.iter().any(|x| matches!(x, Action::AcceptChatSession { .. })),
        "an open session keeps its lifeline"
    );
}

// STORM-1731: a blocked resident speaking first in a group we belong to
// must not keep us out of the group session - everyone else's lines
// would be lost with theirs.
#[test]
fn blocked_sender_opening_our_group_session_still_enrolls_us() {
    let mut st = me_state();
    st.muted.insert(OTHER.into(), 0);
    let group = "55555555-5555-5555-5555-555555555555";
    st.groups.insert(group.to_string());
    let body = json!({ "instantmessage": { "message_params": {
        "from_id": OTHER, "id": group, "from_name": "Ruth", "message": "ping",
    } } });
    let a = route_eq(&mut st, "ChatterBoxInvitation", &body);
    assert!(
        a.iter().any(|x| matches!(x, Action::AcceptChatSession { session_id } if session_id == group)),
        "the group session is joined"
    );
    assert!(emit_of(&a, "im").is_none(), "but the blocked sender's line is dropped");
    // A blocked GROUP still opens nothing, member or not.
    let mut st = me_state();
    st.groups.insert(group.to_string());
    st.muted.insert(group.into(), 0);
    assert!(route_eq(&mut st, "ChatterBoxInvitation", &body).is_empty());
}

#[test]
fn block_list_fetch_fills_the_filter_set() {
    let mut st = me_state();
    st.now_ms = 1;
    let id = 4243u64;
    st.xfers.insert(id, XferIn { kind: "mute-list".into(), ..Default::default() });
    let line = "2 66666666-6666-6666-6666-666666666666 Spammy Object|0\n";
    let mut first = (line.len() as u32).to_be_bytes().to_vec();
    first.extend_from_slice(line.as_bytes());
    route(&mut st, &json!({
        "name": "SendXferPacket",
        "blocks": {
            "XferID": [{ "ID": id.to_string(), "Packet": 0x8000_0000u32 }],
            "DataPacket": [{ "Data": B64.encode(&first) }],
        },
    }));
    assert!(st.is_muted("66666666-6666-6666-6666-666666666666"));
    assert!(!st.is_muted("77777777-7777-7777-7777-777777777777"));
}

const NO_ID: &str = "00000000-0000-0000-0000-000000000000";

fn mute_list_packet(id: u64, text: &str) -> Value {
    let mut data = (text.len() as u32).to_be_bytes().to_vec();
    data.extend_from_slice(text.as_bytes());
    json!({
        "name": "SendXferPacket",
        "blocks": {
            "XferID": [{ "ID": id.to_string(), "Packet": 0x8000_0000u32 }],
            "DataPacket": [{ "Data": B64.encode(&data) }],
        },
    })
}

#[test]
fn names_blocked_as_names_are_read_from_the_list() {
    let text = format!(
        "0 {NO_ID} Spam Cube|0\n\
         2 {NO_ID} Ghost Box|0\n\
         0 88888888-8888-8888-8888-888888888888 Old Name|0\n\
         1 55555555-5555-5555-5555-555555555555 Rude Resident|0\n\
         2 66666666-6666-6666-6666-666666666666 Spammy Object|0\n\
         1 6666 Half An Id|0\n\
         0 {NO_ID} |0\n\
         0 {NO_ID}\n"
    );
    let expected: HashSet<String> =
        ["Spam Cube", "Ghost Box", "Old Name", "Half An Id"].iter().map(|s| s.to_string()).collect();
    assert_eq!(
        parse_mute_names(&text),
        expected,
        "an entry made by name and one whose id is none, and no entry without a name"
    );
}

#[test]
fn block_list_fetch_fills_the_names_and_the_accounts() {
    let mut st = me_state();
    st.now_ms = 1;
    st.xfers.insert(4244, XferIn { kind: "mute-list".into(), ..Default::default() });
    route(&mut st, &mute_list_packet(4244, &format!("0 {NO_ID} Spam Cube|0\n1 {OTHER} Ruth Resident|0\n")));
    assert!(st.is_muted_name("Spam Cube"));
    assert!(st.is_muted_account("ruth.resident"));
    // The next list is the whole truth about names: one gone from it speaks again.
    st.xfers.insert(4245, XferIn { kind: "mute-list".into(), ..Default::default() });
    route(&mut st, &mute_list_packet(4245, &format!("1 {OTHER} Ruth Resident|0\n")));
    assert!(!st.is_muted_name("Spam Cube"));
    assert!(st.is_muted_account("ruth.resident"));
}

#[test]
fn an_account_is_the_same_however_its_name_is_spelled() {
    for name in ["Ruth Resident", "ruth.resident", "Ruth", "ruth", "  RUTH   resident "] {
        assert_eq!(account_key(name), "ruth", "{name}");
    }
    assert_eq!(account_key("Bob Linden"), "bob.linden");
    assert_eq!(account_key("bob.linden"), "bob.linden");
    assert_eq!(account_key("Resident"), "resident", "a first name here, not a last one");
    assert_eq!(account_key(""), "");
}

#[test]
fn chat_under_a_name_blocked_as_a_name_is_dropped() {
    let cube = "66666666-6666-6666-6666-666666666666";
    let mut st = me_state();
    st.take_mute_list(&format!("0 {NO_ID} Spam Cube|0\n"));
    // Whatever id the object comes back under, and whoever owns it.
    assert!(route(&mut st, &chat_packet(2, 1, 1, "Spam Cube", cube, "buy now")).is_empty());
    assert!(route(&mut st, &chat_packet(2, 1, 1, "Spam Cube", "77777777-7777-7777-7777-777777777777", "buy now")).is_empty());
    // A resident speaking under that very name is unheard too.
    assert!(route(&mut st, &chat_packet(1, 1, 1, "Spam Cube", OTHER, "hello")).is_empty());
    // Spaces around the name on the packet do not hide it.
    assert!(route(&mut st, &chat_packet(2, 1, 1, " Spam Cube ", cube, "buy now")).is_empty());
    // Letter for letter: another spelling is another name.
    assert!(emit_of(&route(&mut st, &chat_packet(2, 1, 1, "spam cube", cube, "hi")), "chat").is_some());
    // What the user says is never unheard, whatever they are called.
    let a = route(&mut st, &chat_packet(1, 1, 1, "Spam Cube", ME, "testing"));
    assert_eq!(emit_of(&a, "chat").expect("the user's own line")["outgoing"], true);
    // An entry without a name does not silence what nobody named.
    st.take_mute_list(&format!("0 {NO_ID} |0\n"));
    assert!(emit_of(&route(&mut st, &chat_packet(2, 1, 1, "", cube, "hi")), "chat").is_some());
}

#[test]
fn messages_and_offers_under_a_name_blocked_as_a_name_are_dropped() {
    let cube = "66666666-6666-6666-6666-666666666666";
    let tx = "33333333-3333-3333-3333-333333333333";
    let named = |packet: Value| im_signed(packet, "Spam Cube");
    let mut st = me_state();
    st.take_mute_list(&format!("0 {NO_ID} Spam Cube|0\n"));
    assert!(route(&mut st, &named(im_packet(19, OTHER, ME, false, cube, "spam", ""))).is_empty(), "an object's message");
    assert!(route(&mut st, &named(im_packet(31, OTHER, ME, false, cube, "spam", ""))).is_empty(), "its alert form");
    assert!(route(&mut st, &named(im_packet(9, OTHER, ME, false, tx, "Blue Hat", ""))).is_empty(), "an item it hands over");
    assert!(route(&mut st, &named(im_packet(0, OTHER, ME, false, NO_ID, "hello", ""))).is_empty(), "a resident's message");
    // The user's own object under that name is unheard too.
    assert!(route(&mut st, &named(im_packet(19, ME, ME, false, cube, "sold", ""))).is_empty());
    // An answer to something the user sent still lands.
    let a = route(&mut st, &named(im_packet(23, OTHER, ME, false, tx, "", "")));
    assert!(emit_of(&a, "teleport-accepted").is_some());
    // Any other name comes through.
    let a = route(&mut st, &im_signed(im_packet(19, OTHER, ME, false, cube, "Rent is due", ""), "Rental Box"));
    assert!(emit_of(&a, "chat").is_some());
}

#[test]
fn a_session_line_under_a_name_blocked_as_a_name_is_dropped() {
    let mut st = me_state();
    st.take_mute_list(&format!("0 {NO_ID} Ruth|0\n"));
    let session = "55555555-5555-5555-5555-555555555555";
    let body = json!({ "instantmessage": { "message_params": {
        "from_id": OTHER, "id": session, "from_name": "Ruth", "message": "ping",
    } } });
    // Nobody blocked by name pulls the user into a conference.
    assert!(route_eq(&mut st, "ChatterBoxInvitation", &body).is_empty());
    // In a session already open their line is dropped and the session kept.
    st.im_rosters.insert(session.into(), ImRoster::default());
    let a = route_eq(&mut st, "ChatterBoxInvitation", &body);
    assert!(emit_of(&a, "im").is_none());
    assert!(a.iter().any(|x| matches!(x, Action::AcceptChatSession { .. })));
}

#[test]
fn a_url_card_from_an_object_blocked_by_name_is_dropped() {
    let load_url = |name: &str| {
        json!({
            "name": "LoadURL",
            "blocks": { "Data": [{
                "ObjectName": B64.encode(format!("{name}\0").as_bytes()),
                "ObjectID": "d0000000-0000-0000-0000-000000000001",
                "OwnerID": OTHER, "OwnerIsGroup": false,
                "Message": B64.encode(b"Visit us\0"), "URL": B64.encode(b"https://example.com\0"),
            }] }
        })
    };
    let mut st = me_state();
    st.take_mute_list(&format!("0 {NO_ID} Spam Sign|0\n"));
    assert!(route(&mut st, &load_url("Spam Sign")).is_empty());
    assert!(emit_of(&route(&mut st, &load_url("Sign")), "event").is_some());
}

// The grid names the resident who sent a group invitation and gives no id
// for them (AgentID is the group), so their block is met by their name.
#[test]
fn a_group_invitation_from_a_blocked_resident_is_dropped() {
    let group = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";
    let mut bucket = 0i32.to_be_bytes().to_vec();
    bucket.extend_from_slice(&[0xAB; 16]);
    let invite = |from: &str| {
        im_signed(group_invite_packet(group, "33333333-3333-3333-3333-333333333333", "Come join us", &bucket), from)
    };
    let listed = |entry: &str| {
        let mut st = me_state();
        st.take_mute_list(&format!("1 {OTHER} {entry}\n"));
        st
    };
    let shown = |st: &mut SessionState, from: &str| emit_of(&route(st, &invite(from)), "event").is_some();
    // However the entry spells them, and however the grid does.
    for entry in ["Ruth Resident|0", "ruth.resident|0", "Ruth|0"] {
        for from in ["Ruth Resident", "ruth.resident", "ruth", "Ruth"] {
            assert!(route(&mut listed(entry), &invite(from)).is_empty(), "{entry} / {from}");
        }
    }
    assert!(route(&mut listed("Bob Linden|0"), &invite("bob.linden")).is_empty());
    // Another account's invitation is still a card.
    assert!(shown(&mut listed("Bob Linden|0"), "bob"));
    assert!(shown(&mut listed("Ruth Resident|0"), "Ann Resident"));
    // An entry that spares text spares the invitation.
    assert!(shown(&mut listed("Ruth Resident|1"), "Ruth Resident"));
    // Unblocked, they invite again; blocked in this session, they do not.
    let mut st = listed("Ruth Resident|0");
    st.note_unblock(OTHER);
    assert!(shown(&mut st, "Ruth Resident"));
    let mut st = me_state();
    st.note_block(OTHER, "ruth.resident");
    assert!(route(&mut st, &invite("Ruth Resident")).is_empty());
    // An entry without a name names nobody: a sender without one is no match.
    let mut st = me_state();
    st.note_block(OTHER, "");
    assert!(shown(&mut st, ""));
    // A resident the list names anew is known by that name alone,
    // however their id was spelled when the old one was kept.
    let lettered = "abcdef00-1111-2222-3333-444444444444";
    let mut st = me_state();
    st.note_block(&lettered.to_uppercase(), "ruth.resident");
    st.take_mute_list(&format!("1 {lettered} Ruthie Resident|0\n"));
    assert!(shown(&mut st, "Ruth Resident"));
    assert!(route(&mut st, &invite("ruthie")).is_empty());
}

#[test]
fn a_live_group_notice_written_by_a_blocked_resident_is_dropped() {
    let group = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";
    let notice = "66666666-6666-6666-6666-666666666666";
    let mut st = me_state();
    st.take_mute_list(&format!("1 {OTHER} Ruth Resident|0\n"));
    // AgentID is the group: only the name says who wrote it.
    assert!(route(&mut st, &notice_packet(32, group, notice, "Ruth Resident")).is_empty());
    // One the user asks to read is read all the same.
    let a = route(&mut st, &notice_packet(37, group, notice, "Ruth Resident"));
    assert!(emit_of(&a, "group-notice-detail").is_some());
    // Anybody else's notice is a card.
    let a = route(&mut st, &notice_packet(32, group, "77777777-7777-7777-7777-777777777777", "Ann Resident"));
    assert_eq!(emit_of(&a, "event").expect("card")["kind"], "group-notice");
}

#[test]
fn group_name_reply_is_surfaced() {
    let mut st = SessionState::default();
    let actions = route(&mut st, &json!({
        "name": "UUIDGroupNameReply",
        "blocks": { "UUIDNameBlock": [
            { "ID": "cccccccc-0000-0000-0000-000000000001", "GroupName": B64.encode(b"Beekeepers\0") },
            { "ID": "00000000-0000-0000-0000-000000000000", "GroupName": B64.encode(b"nobody\0") },
        ] },
    }));
    let groups = emit_of(&actions, "group-names").expect("group-names")["groups"]
        .as_array()
        .cloned()
        .unwrap();
    assert_eq!(groups.len(), 1, "the null key isn't a group");
    assert_eq!(groups[0]["name"], "Beekeepers");
    assert_eq!(groups[0]["id"], "cccccccc-0000-0000-0000-000000000001");
}

#[test]
fn money_balance_maps_fields() {
    let mut st = SessionState::default();
    let pkt = json!({
        "name": "MoneyBalanceReply",
        "blocks": {
            "MoneyData": [{ "MoneyBalance": 1234, "SquareMetersCredit": 10, "SquareMetersCommitted": 5, "Description": B64.encode(b"") }],
            "TransactionInfo": [{ "TransactionType": 5001 }],
        }
    });
    let a = route(&mut st, &pkt);
    let p = emit_of(&a, "money-balance").expect("money-balance");
    assert_eq!(p["balance"], 1234);
    assert_eq!(p["landCredit"], 10);
    assert_eq!(p["transactionType"], 5001);
}

#[test]
fn money_balance_repeats_keep_balance_but_not_the_card() {
    let mut st = SessionState::default();
    let pkt = |balance: i64| json!({
        "name": "MoneyBalanceReply",
        "blocks": {
            "MoneyData": [{
                "TransactionID": "77777777-7777-7777-7777-777777777777",
                "MoneyBalance": balance, "SquareMetersCredit": 0, "SquareMetersCommitted": 0,
                "Description": B64.encode(b"Ruth Resident paid you L$100\0"),
            }],
            "TransactionInfo": [{ "TransactionType": 5001 }],
        }
    });
    let a = route(&mut st, &pkt(1100));
    let first = emit_of(&a, "money-balance").unwrap();
    assert_eq!(first["description"], "Ruth Resident paid you L$100");
    assert_eq!(first["transactionId"], "77777777-7777-7777-7777-777777777777");
    // The sim repeats the reply for the same transaction: the fresher balance
    // still lands, the description does not become a second card.
    let b = route(&mut st, &pkt(1100));
    let again = emit_of(&b, "money-balance").unwrap();
    assert_eq!(again["balance"], 1100);
    assert_eq!(again["description"], "");
}

#[test]
fn agent_data_update_sets_name_and_active_group() {
    let mut st = SessionState::default();
    let pkt = json!({
        "name": "AgentDataUpdate",
        "blocks": { "AgentData": [{
            "AgentID": "88888888-8888-8888-8888-888888888888",
            "FirstName": B64.encode(b"Ruth\0"),
            "LastName": B64.encode(b"Resident\0"),
            "GroupTitle": B64.encode(b"Member\0"),
            "ActiveGroupID": "99999999-9999-9999-9999-999999999999",
            "GroupPowers": "0",
            "GroupName": B64.encode(b"Explorers\0"),
        }] }
    });
    let a = route(&mut st, &pkt);
    assert_eq!(emit_of(&a, "names-updated").unwrap()["names"][0]["name"], "Ruth");
    let g = emit_of(&a, "active-group").unwrap();
    assert_eq!(g["id"], "99999999-9999-9999-9999-999999999999");
    assert_eq!(g["title"], "Member");
    assert_eq!(g["name"], "Explorers");
    // Idempotent: feeding the same data again -> no active-group re-emit.
    let a2 = route(&mut st, &pkt);
    assert!(emit_of(&a2, "active-group").is_none());
}

#[test]
fn uuid_name_reply_caches_and_reports() {
    let mut st = SessionState::default();
    let pkt = json!({
        "name": "UUIDNameReply",
        "blocks": { "UUIDNameBlock": [
            { "ID": "aaaaaaaa-0000-0000-0000-000000000001", "FirstName": B64.encode(b"Alice\0"), "LastName": B64.encode(b"Wonder\0") },
            { "ID": "aaaaaaaa-0000-0000-0000-000000000002", "FirstName": B64.encode(b"Bob\0"), "LastName": B64.encode(b"Resident\0") },
        ] }
    });
    let a = route(&mut st, &pkt);
    let names = emit_of(&a, "names-updated").unwrap()["names"].as_array().unwrap().clone();
    assert_eq!(names.len(), 2);
    assert_eq!(names[0]["name"], "Alice Wonder");
    assert_eq!(names[1]["name"], "Bob");
    assert_eq!(st.cached_name("aaaaaaaa-0000-0000-0000-000000000002"), Some("Bob"));
}

#[test]
fn coarse_location_builds_radar_and_position() {
    let mut st = SessionState { agent_id: "me".into(), ..Default::default() };
    // index 0 is you, index 1 is another avatar.
    let pkt = json!({
        "name": "CoarseLocationUpdate",
        "blocks": {
            "Location": [ { "X": 128, "Y": 128, "Z": 6 }, { "X": 138, "Y": 128, "Z": 6 } ],
            "Index": [ { "You": 0, "Prey": -1 } ],
            "AgentData": [ { "AgentID": "me" }, { "AgentID": "bbbbbbbb-0000-0000-0000-000000000003" } ],
        }
    });
    let a = route(&mut st, &pkt);
    let pos = emit_of(&a, "position").unwrap();
    assert_eq!(pos["position"]["z"], 24.0); // 6 * 4 = 24
    let radar = emit_of(&a, "radar-update").unwrap().as_array().unwrap();
    assert_eq!(radar.len(), 1);
    assert_eq!(radar[0]["range"], 10.0);
    // An unknown name -> a resolve request gets queued.
    assert!(a.iter().any(|x| matches!(x, Action::ResolveNames(ids) if ids == &vec!["bbbbbbbb-0000-0000-0000-000000000003".to_string()])));
}

#[test]
fn coarse_unknown_z_does_not_poison_high_altitude() {
    let mut st = SessionState {
        agent_id: "me".into(),
        last_pos: Some([128.0, 235.0, 2099.0]),
        ..Default::default()
    };
    let pkt = json!({
        "name": "CoarseLocationUpdate",
        "blocks": {
            "Location": [ { "X": 128, "Y": 235, "Z": 255 } ],
            "Index": [ { "You": 0, "Prey": -1 } ],
            "AgentData": [ { "AgentID": "me" } ],
        }
    });
    let a = route(&mut st, &pkt);
    assert!(emit_of(&a, "position").is_none(), "unknown coarse Z should not move us");
    assert_eq!(st.last_pos, Some([128.0, 235.0, 2099.0]));
}

// --- radar range reports (nearby-chat alerts) ---

fn coarse_sweep(others: &[(&str, i64, i64)]) -> Value {
    let mut locs = vec![json!({ "X": 128, "Y": 128, "Z": 6 })];
    let mut agents = vec![json!({ "AgentID": "me" })];
    for (id, x, y) in others {
        locs.push(json!({ "X": x, "Y": y, "Z": 6 }));
        agents.push(json!({ "AgentID": id }));
    }
    json!({
        "name": "CoarseLocationUpdate",
        "blocks": { "Location": locs, "Index": [{ "You": 0, "Prey": -1 }], "AgentData": agents }
    })
}

fn radar_lines(actions: &[Action]) -> Vec<&Value> {
    actions
        .iter()
        .filter_map(|a| match a {
            Action::Emit { event, payload } if event == "chat" && payload["kind"] == "radar" => Some(payload),
            _ => None,
        })
        .collect()
}

#[test]
fn radar_newcomer_is_reported_in_nearby_chat_once_their_name_is_known() {
    const ANN: &str = "aaaaaaaa-0000-0000-0000-000000000001";
    const BOB: &str = "bbbbbbbb-0000-0000-0000-000000000002";
    const CID: &str = "cccccccc-0000-0000-0000-000000000003";
    let mut st = SessionState { agent_id: "me".into(), now_ms: 1000, ..Default::default() };
    // Ann is here when we arrive: recorded, never reported.
    let a = route(&mut st, &coarse_sweep(&[(ANN, 138, 128)]));
    assert!(radar_lines(&a).is_empty(), "the first sweep only records");
    assert!(st.radar_inside.contains(ANN));
    // Bob walks in at 20 m with no name cached yet: the report waits.
    st.now_ms = 2000;
    let a = route(&mut st, &coarse_sweep(&[(ANN, 138, 128), (BOB, 148, 128)]));
    assert!(radar_lines(&a).is_empty(), "no name, no line yet");
    assert_eq!(st.radar_pending.len(), 1);
    assert_eq!(st.radar_pending[0].id, BOB);
    // His name resolves (a UUIDNameReply) a little later: the line goes
    // out under it, dated with his arrival rather than with the reply.
    st.now_ms = 2500;
    let reply = json!({
        "name": "UUIDNameReply",
        "blocks": { "UUIDNameBlock": [{
            "ID": BOB, "FirstName": B64.encode(b"Bob\0"), "LastName": B64.encode(b"Builder\0"),
        }] }
    });
    let a = route(&mut st, &reply);
    let lines = radar_lines(&a);
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["fromId"], BOB);
    assert_eq!(lines[0]["fromName"], "Bob Builder");
    assert_eq!(lines[0]["text"], "entered radar range (20 m).");
    assert_eq!(lines[0]["source"], "system");
    assert_eq!(lines[0]["radar"]["event"], "enter");
    assert_eq!(lines[0]["radar"]["range"], 20.0);
    assert_eq!(lines[0]["timestamp"], 2000, "stamped with the arrival, not the report");
    assert!(st.radar_pending.is_empty());
    // Still there on the next sweep: nothing more to say.
    st.now_ms = 3000;
    let a = route(&mut st, &coarse_sweep(&[(ANN, 138, 128), (BOB, 150, 128)]));
    assert!(radar_lines(&a).is_empty());
    // A name already cached is reported at once, dated with this sweep.
    st.set_name(CID, "Cid Resident");
    let a = route(&mut st, &coarse_sweep(&[(ANN, 138, 128), (BOB, 150, 128), (CID, 128, 158)]));
    let lines = radar_lines(&a);
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["fromName"], "Cid Resident");
    assert_eq!(lines[0]["text"], "entered radar range (30 m).");
    assert_eq!(lines[0]["timestamp"], 3000);
    // Bob is gone from the sweep (left the region or logged out): a leave
    // line under his name, dated with this sweep, no distance to give.
    st.now_ms = 4000;
    let a = route(&mut st, &coarse_sweep(&[(ANN, 138, 128), (CID, 128, 158)]));
    let lines = radar_lines(&a);
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["fromId"], BOB);
    assert_eq!(lines[0]["fromName"], "Bob Builder");
    assert_eq!(lines[0]["text"], "left radar range.");
    assert_eq!(lines[0]["radar"]["event"], "leave");
    assert!(lines[0]["radar"]["range"].is_null());
    assert_eq!(lines[0]["timestamp"], 4000);
    assert!(!st.radar_inside.contains(BOB));
}

#[test]
fn radar_report_falls_back_to_a_profile_link_when_the_name_never_comes() {
    const BOB: &str = "bbbbbbbb-0000-0000-0000-000000000002";
    let mut st = SessionState { agent_id: "me".into(), now_ms: 1000, ..Default::default() };
    route(&mut st, &coarse_sweep(&[])); // an empty region still primes
    assert!(st.radar_primed);
    st.now_ms = 2000;
    assert!(radar_lines(&route(&mut st, &coarse_sweep(&[(BOB, 148, 128)]))).is_empty());
    // Two seconds on, still no name: still waiting.
    st.now_ms = 4000;
    assert!(radar_lines(&route(&mut st, &coarse_sweep(&[(BOB, 148, 128)]))).is_empty());
    // Past the wait the line goes out nameless; the UI links the profile.
    st.now_ms = 5000;
    let a = route(&mut st, &coarse_sweep(&[(BOB, 148, 128)]));
    let lines = radar_lines(&a);
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["fromId"], BOB);
    assert_eq!(lines[0]["fromName"], "");
    assert_eq!(lines[0]["timestamp"], 2000, "dated with the arrival, three seconds back");
    assert!(st.radar_pending.is_empty());
    // Someone who comes and goes before their name arrives was never
    // announced, so their leaving is not announced either.
    const DAN: &str = "dddddddd-0000-0000-0000-000000000005";
    st.now_ms = 6000;
    assert!(radar_lines(&route(&mut st, &coarse_sweep(&[(BOB, 148, 128), (DAN, 128, 148)]))).is_empty());
    assert_eq!(st.radar_pending.len(), 1);
    st.now_ms = 7000;
    assert!(radar_lines(&route(&mut st, &coarse_sweep(&[(BOB, 148, 128)]))).is_empty());
    assert!(st.radar_pending.is_empty());
}

#[test]
fn radar_reports_honour_the_toggle_and_hold_the_range_edge() {
    const BOB: &str = "bbbbbbbb-0000-0000-0000-000000000002";
    const FAR: &str = "ffffffff-0000-0000-0000-000000000004";
    let sweep = |range: f64| vec![json!({ "id": BOB, "range": range })];
    let mut st = SessionState { now_ms: 1000, ..Default::default() };
    st.set_name(BOB, "Bob Builder");
    assert!(radar_range_reports(&mut st, &sweep(50.0), true, 96.0).is_empty(), "first sweep primes");
    // Gone from the sweep altogether: a leave line, no distance to give.
    let a = radar_range_reports(&mut st, &[], true, 96.0);
    assert_eq!(radar_lines(&a).len(), 1);
    assert_eq!(radar_lines(&a)[0]["text"], "left radar range.");
    assert_eq!(radar_lines(&a)[0]["radar"]["event"], "leave");
    assert!(!st.radar_inside.contains(BOB));
    // Back, and gone, and back with the alerts off: the bookkeeping
    // continues, nothing is said either way.
    assert!(radar_range_reports(&mut st, &sweep(50.0), false, 96.0).is_empty());
    assert!(radar_range_reports(&mut st, &[], false, 96.0).is_empty());
    assert!(radar_range_reports(&mut st, &sweep(50.0), false, 96.0).is_empty());
    assert!(st.radar_inside.contains(BOB));
    // Switched on later: Bob was already inside, so still nothing.
    assert!(radar_range_reports(&mut st, &sweep(60.0), true, 96.0).is_empty());
    // Idling on the boundary (96 -> 100 -> 90) is neither a departure
    // nor a fresh arrival.
    assert!(radar_range_reports(&mut st, &sweep(100.0), true, 96.0).is_empty());
    assert!(st.radar_inside.contains(BOB), "within the slack he still counts as inside");
    assert!(radar_range_reports(&mut st, &sweep(90.0), true, 96.0).is_empty());
    // Well outside: a leave line with the distance; then back in: a
    // return worth a line.
    let a = radar_range_reports(&mut st, &sweep(110.0), true, 96.0);
    assert_eq!(radar_lines(&a).len(), 1);
    assert_eq!(radar_lines(&a)[0]["text"], "left radar range (110 m).");
    assert_eq!(radar_lines(&a)[0]["radar"]["range"], 110.0);
    assert!(!st.radar_inside.contains(BOB));
    let a = radar_range_reports(&mut st, &sweep(40.0), true, 96.0);
    assert_eq!(radar_lines(&a).len(), 1);
    assert_eq!(radar_lines(&a)[0]["text"], "entered radar range (40 m).");
    // Beyond the range from the start: never reported.
    st.set_name(FAR, "Far Away");
    let a = radar_range_reports(
        &mut st,
        &[json!({ "id": BOB, "range": 40.0 }), json!({ "id": FAR, "range": 120.0 })],
        true,
        96.0,
    );
    assert!(radar_lines(&a).is_empty());
    // A new region starts over: its first sweep records, no report.
    st.reset_radar_tracking();
    assert!(!st.radar_primed && st.radar_inside.is_empty());
    assert!(radar_range_reports(&mut st, &sweep(10.0), true, 96.0).is_empty());
    assert!(st.radar_primed);
}

const ME: &str = "11111111-1111-1111-1111-111111111111";
const OTHER: &str = "22222222-2222-2222-2222-222222222222";

#[test]
fn friendship_offer_emits_accept_prompt() {
    let mut st = me_state();
    let tx = "aaaaaaaa-1111-2222-3333-444444444444";
    // Dialog 38 with an empty message should still surface an accept/decline prompt.
    let a = route(&mut st, &im_packet(38, OTHER, ME, false, tx, "", ""));
    let e = emit_of(&a, "event").expect("friendship offer event");
    assert_eq!(e["prompt"]["type"], "friendship-offer");
    assert_eq!(e["prompt"]["transactionId"], tx);
}

#[test]
fn friendship_accepted_hands_the_frontend_the_new_friend() {
    let mut st = me_state();
    let a = route(&mut st, &im_packet(39, OTHER, ME, false, "00000000-0000-0000-0000-000000000000", "", ""));
    let added = emit_of(&a, "buddy-added").expect("buddy-added event");
    assert_eq!(added["id"], OTHER);
    // The sim does not volunteer the new friend's presence - we have to ask.
    let asked = a.iter().any(|x| matches!(x, Action::Send { name, blocks, reliable: true }
        if name == "GenericMessage"
            && blocks["MethodData"][0]["Method"] == B64.encode(b"requestonlinenotification\0")
            && blocks["ParamList"][0]["Parameter"] == B64.encode(format!("{OTHER}\0").as_bytes())));
    assert!(asked, "online status of the new friend has to be requested");
    assert!(emit_of(&a, "chat").is_some(), "the accept still shows as a system line");
}

#[test]
fn terminate_friendship_tells_the_frontend_who_left() {
    let mut st = me_state();
    let a = route(&mut st, &json!({
        "name": "TerminateFriendship",
        "blocks": {
            "AgentData": [{ "AgentID": ME }],
            "ExBlock": [{ "OtherID": OTHER }],
        }
    }));
    let removed = emit_of(&a, "buddy-removed").expect("buddy-removed event");
    assert_eq!(removed["id"], OTHER);
}

#[test]
fn agent_alert_message_is_surfaced() {
    let mut st = me_state();
    let a = route(&mut st, &json!({
        "name": "AgentAlertMessage",
        "blocks": { "AlertData": [{ "Message": B64.encode(b"You are not allowed on this land.\0") }] }
    }));
    let e = emit_of(&a, "chat").expect("agent alert should surface");
    assert_eq!(e["source"], "system");
    assert_eq!(e["text"], "You are not allowed on this land.");
}

fn im_packet(dialog: i64, from: &str, to: &str, from_group: bool, im_id: &str, text: &str, bucket: &str) -> Value {
    json!({
        "name": "ImprovedInstantMessage",
        "blocks": {
            "AgentData": [{ "AgentID": from, "SessionID": "00000000-0000-0000-0000-000000000000" }],
            "MessageBlock": [{
                "FromGroup": from_group, "ToAgentID": to, "Offline": 0, "Dialog": dialog,
                "ID": im_id, "Timestamp": 0,
                "FromAgentName": B64.encode(b"Ruth Resident\0"),
                "Message": B64.encode(format!("{text}\0").as_bytes()),
                "BinaryBucket": B64.encode(format!("{bucket}\0").as_bytes()),
            }]
        }
    })
}

fn me_state() -> SessionState {
    SessionState { agent_id: ME.into(), now_ms: 1000, ..Default::default() }
}

#[test]
fn p2p_im_emits_im_event() {
    let mut st = me_state();
    let pkt = im_packet(0, OTHER, ME, false, "00000000-0000-0000-0000-000000000000", "hello", "");
    let a = route(&mut st, &pkt);
    let p = emit_of(&a, "im").expect("im");
    assert_eq!(p["participant"]["id"], OTHER);
    // The packet's legacy name travels as the username even when the label
    // shown is a display name (the chat log is filed under the former).
    assert_eq!(p["participant"]["userName"], "Ruth Resident");
    assert_eq!(p["message"]["text"], "hello");
    assert_eq!(p["message"]["outgoing"], false);
    assert_eq!(p["sessionId"], xor_session_id(ME, OTHER));
    assert!(p.get("session").is_none());

    // A display name in the cache changes the label, not the username.
    let mut st = me_state();
    st.set_name(OTHER, "Pantera Polnocy");
    let a = route(&mut st, &im_packet(0, OTHER, ME, false, "00000000-0000-0000-0000-000000000000", "hi", ""));
    let p = emit_of(&a, "im").expect("im");
    assert_eq!(p["participant"]["name"], "Pantera Polnocy");
    assert_eq!(p["participant"]["userName"], "Ruth Resident");
}

/// A message the grid kept while the account was offline: the usual
/// packet, flagged, with the second it was sent.
fn stored_im(from: &str, sent_at: i64, text: &str) -> Value {
    let mut pkt = im_packet(0, from, ME, false, "00000000-0000-0000-0000-000000000000", text, "");
    pkt["blocks"]["MessageBlock"][0]["Offline"] = json!(1);
    pkt["blocks"]["MessageBlock"][0]["Timestamp"] = json!(sent_at);
    pkt
}

#[test]
fn a_stored_message_is_dated_by_when_it_was_sent_and_shown_once() {
    const THIRD: &str = "33333333-3333-3333-3333-333333333333";
    let mut st = me_state();
    let sent = 1_795_500_000i64;
    let a = route(&mut st, &stored_im(OTHER, sent, "are you there?"));
    let im = emit_of(&a, "im").expect("the stored message");
    assert_eq!(im["message"]["text"], "are you there?");
    assert_eq!(im["message"]["timestamp"], sent * 1000);
    assert_eq!(im["message"]["offline"], true);
    // A stored message says nothing about its sender being online now.
    assert!(im["participant"].get("online").is_none());

    // The same stored message handed over a second time is dropped: one
    // line in the thread, one line in the chat log.
    assert!(route(&mut st, &stored_im(OTHER, sent, "are you there?")).is_empty());
    assert!(route(&mut st, &stored_im(&OTHER.to_uppercase(), sent, "are you there?")).is_empty());
    // Sent a second later, by somebody else, or in other words, it is
    // another message.
    assert!(emit_of(&route(&mut st, &stored_im(OTHER, sent + 1, "are you there?")), "im").is_some());
    assert!(emit_of(&route(&mut st, &stored_im(THIRD, sent, "are you there?")), "im").is_some());
    assert!(emit_of(&route(&mut st, &stored_im(OTHER, sent, "hello?")), "im").is_some());

    // A live message carries no time of its own (the stamp is put on as
    // it goes out), and somebody saying the same thing twice is not a replay.
    let live = im_packet(0, OTHER, ME, false, "00000000-0000-0000-0000-000000000000", "ok", "");
    let first = route(&mut st, &live);
    let line = emit_of(&first, "im").expect("a live message");
    assert!(line["message"].get("timestamp").is_none());
    assert!(line["message"].get("offline").is_none());
    assert!(emit_of(&route(&mut st, &live), "im").is_some());
}

#[test]
fn a_private_line_stands_in_its_conversation_and_takes_its_stored_copy_out_of_the_history() {
    use crate::bridge::chathistory::stored_row;
    const NOBODY: &str = "00000000-0000-0000-0000-000000000000";
    const GROUP: &str = "44444444-4444-4444-4444-444444444444";
    // 2026-11-24 10:00:00 UTC.
    let now = 1_795_514_400_000u64;
    let shown = |rows: &[Value]| rows.iter().map(|r| r["text"].as_str().unwrap().to_string()).collect::<Vec<_>>();

    // Said before the history is asked for: the grid's copy of the line
    // is not handed back as history.
    let mut st = me_state();
    st.now_ms = now;
    let first = route(&mut st, &im_packet(0, OTHER, ME, false, NOBODY, "hello", ""));
    assert!(emit_of(&first, "im").expect("the line")["message"].get("supersedes").is_none());
    let handed = st
        .im_history_hand_over(
            ME,
            OTHER,
            vec![
                stored_row(now - 3_600_000, OTHER, false, "earlier"),
                stored_row(now + 300, OTHER, false, "hello"),
                stored_row(now + 900, OTHER, false, "one more thing"),
            ],
        )
        .expect("history");
    assert_eq!(shown(&handed), vec!["earlier", "one more thing"]);

    // The last of those was still on its way here. When it lands it
    // names its copy, for the interface to take out of the history.
    st.now_ms = now + 1500;
    let late = route(&mut st, &im_packet(0, OTHER, ME, false, NOBODY, "one more thing", ""));
    assert_eq!(emit_of(&late, "im").expect("the line")["message"]["supersedes"], handed[1]["id"]);
    // Said again, it is a new line and nothing more gives way.
    let again = route(&mut st, &im_packet(0, OTHER, ME, false, NOBODY, "one more thing", ""));
    assert!(emit_of(&again, "im").expect("the line")["message"].get("supersedes").is_none());
    // Nor do words of an hour ago said again now: "earlier" stays in the history.
    let old = route(&mut st, &im_packet(0, OTHER, ME, false, NOBODY, "earlier", ""));
    assert!(emit_of(&old, "im").expect("the line")["message"].get("supersedes").is_none());

    // A message kept while the account was offline is told from its
    // copy by the second it was sent, whenever it is delivered.
    let mut st = me_state();
    st.now_ms = now;
    let sent = (now / 1000) as i64 - 7200;
    let handed = st
        .im_history_hand_over(ME, OTHER, vec![stored_row(sent as u64 * 1000 + 400, OTHER, false, "are you there?")])
        .expect("history");
    assert_eq!(handed.len(), 1);
    let delivered = route(&mut st, &stored_im(OTHER, sent, "are you there?"));
    assert_eq!(emit_of(&delivered, "im").expect("the stored message")["message"]["supersedes"], handed[0]["id"]);

    // Delivered before the history is asked for, it is not in it at all.
    let mut st = me_state();
    st.now_ms = now;
    route(&mut st, &stored_im(OTHER, sent, "are you there?"));
    let handed = st
        .im_history_hand_over(ME, OTHER, vec![stored_row(sent as u64 * 1000 + 400, OTHER, false, "are you there?")])
        .expect("history");
    assert!(handed.is_empty());

    // A group's chat is no part of a private conversation: a member's
    // line there leaves the history of the conversation with them alone.
    let mut st = me_state();
    st.now_ms = now;
    st.groups.insert(GROUP.to_string());
    let line = route(&mut st, &im_packet(17, OTHER, ME, true, GROUP, "hello", "Some Group"));
    assert_eq!(emit_of(&line, "im").expect("the group line")["session"]["type"], "group");
    let handed = st
        .im_history_hand_over(ME, OTHER, vec![stored_row(now + 300, OTHER, false, "hello")])
        .expect("history");
    assert_eq!(handed.len(), 1);
}

#[test]
fn a_stored_message_from_a_blocked_sender_is_not_shown() {
    let mut st = me_state();
    st.muted.insert(OTHER.to_string(), 0);
    assert!(route(&mut st, &stored_im(OTHER, 1_795_500_000, "hello")).is_empty());
}

#[test]
fn stored_messages_are_asked_for_once_when_the_block_list_is_known() {
    let fresh = || SessionState { agent_id: ME.into(), session_uuid: "s".into(), now_ms: 1000, ..Default::default() };
    let asks = |action: &Option<Action>| {
        matches!(action, Some(Action::Send { name, reliable: true, .. }) if name == "RetrieveInstantMessages")
    };

    // Arrival first, the list later: the request waits for the list, and
    // the wait gets a deadline.
    let mut st = fresh();
    assert_eq!(
        st.offline_messages_on_arrival(true),
        Some(Action::OfflineMessagesDeadline { delay_ms: OFFLINE_BLOCK_LIST_WAIT_MS }),
    );
    // A second arrival (a teleport) sets no second deadline.
    assert_eq!(st.offline_messages_on_arrival(true), None);
    let request = st.offline_messages_on_block_list(true);
    assert!(asks(&request));
    if let Some(Action::Send { blocks, .. }) = &request {
        assert_eq!(blocks["AgentData"][0]["AgentID"], ME);
        assert_eq!(blocks["AgentData"][0]["SessionID"], "s");
    }
    // Once a login: neither the deadline passing, nor the list arriving
    // again, nor another region repeats it.
    assert_eq!(st.offline_messages_request(true, true), None);
    assert_eq!(st.offline_messages_on_block_list(true), None);
    assert_eq!(st.offline_messages_on_arrival(true), None);

    // The list first: the request goes out with the arrival.
    let mut st = fresh();
    assert_eq!(st.offline_messages_on_block_list(true), None, "the avatar is nowhere yet");
    assert!(asks(&st.offline_messages_on_arrival(true)));

    // The list never comes: its deadline stands in for it.
    let mut st = fresh();
    st.offline_messages_on_arrival(true);
    assert!(asks(&st.offline_messages_request(true, true)));

    // A deadline with the avatar still nowhere asks for nothing.
    let mut st = fresh();
    assert_eq!(st.offline_messages_request(true, true), None);

    // With the switch off nothing is asked for and nothing is used up:
    // turned on later in the session, the fetch still happens.
    let mut st = fresh();
    assert_eq!(st.offline_messages_on_arrival(false), None);
    assert_eq!(st.offline_messages_on_block_list(false), None);
    assert_eq!(st.offline_messages_request(false, true), None);
    assert!(asks(&st.offline_messages_request(true, true)));
}

#[test]
fn the_block_list_arriving_or_failing_releases_the_stored_messages() {
    let placed = || {
        let mut st = SessionState { agent_id: ME.into(), session_uuid: "s".into(), now_ms: 1000, ..Default::default() };
        st.offline.placed = true;
        st
    };
    let asked = |actions: &[Action]| {
        actions.iter().any(|a| matches!(a, Action::Send { name, .. } if name == "RetrieveInstantMessages"))
    };

    // The list's file comes in over the transfer channel.
    let mut st = placed();
    st.xfers.insert(7, XferIn { kind: "mute-list".into(), ..Default::default() });
    let mut data = vec![0u8, 0, 0, 0];
    data.extend_from_slice(b"1 22222222-2222-2222-2222-222222222222 Ruth Resident|0\n");
    let done = route(&mut st, &json!({
        "name": "SendXferPacket",
        "blocks": {
            "XferID": [{ "ID": "7", "Packet": 0x8000_0000u32 }],
            "DataPacket": [{ "Data": B64.encode(&data) }],
        },
    }));
    assert!(emit_of(&done, "mute-list").is_some());
    assert!(asked(&done));
    assert!(st.is_muted_text(OTHER), "the list is in force before the messages are asked for");

    // The sim refuses the file: the messages do not wait for it for ever.
    let mut st = placed();
    st.xfers.insert(7, XferIn { kind: "mute-list".into(), ..Default::default() });
    let aborted = route(&mut st, &json!({ "name": "AbortXfer", "blocks": { "XferID": [{ "ID": "7", "Result": -1 }] } }));
    assert!(asked(&aborted));

    // "Use your cached copy" twice over: there is no file, the list is
    // what this session already knows. The first such answer is still
    // followed by one more request, as before.
    let mut st = placed();
    let cached = json!({ "name": "UseCachedMuteList", "blocks": { "AgentData": [{ "AgentID": ME }] } });
    let first = route(&mut st, &cached);
    assert!(first.iter().any(|a| matches!(a, Action::Send { name, .. } if name == "MuteListRequest")));
    assert!(!asked(&first));
    assert!(asked(&route(&mut st, &cached)));
}

#[test]
fn a_moderators_voice_mute_is_kept_apart_from_the_text_one() {
    const GROUP: &str = "aaaaaaaa-0000-0000-0000-00000000000a";
    let mut st = me_state();
    st.groups.insert(GROUP.into());
    let update = |st: &mut SessionState, info: Value| {
        let a = route_eq(st, "ChatterBoxSessionAgentListUpdates", &json!({
            "session_id": GROUP,
            "agent_updates": { OTHER: { "transition": "ENTER", "info": info } },
        }));
        emit_of(&a, "im-roster").expect("a roster")["participants"][0].clone()
    };
    let joined = update(&mut st, json!({ "is_moderator": false }));
    assert_eq!((joined["muted"].clone(), joined["voiceMuted"].clone()), (json!(false), json!(false)));
    // Voice goes; text was not mentioned and stays as it was.
    let voiceless = update(&mut st, json!({ "mutes": { "voice": true } }));
    assert_eq!((voiceless["muted"].clone(), voiceless["voiceMuted"].clone()), (json!(false), json!(true)));
    // Text goes as well; this time voice is the one left out.
    let silenced = update(&mut st, json!({ "mutes": { "text": true } }));
    assert_eq!((silenced["muted"].clone(), silenced["voiceMuted"].clone()), (json!(true), json!(true)));
    // Voice is given back, as a 0 where a false would do.
    let heard = update(&mut st, json!({ "mutes": { "voice": 0 } }));
    assert_eq!((heard["muted"].clone(), heard["voiceMuted"].clone()), (json!(true), json!(false)));
}

#[test]
fn estate_message_to_everyone_is_nearby_chat_not_an_im() {
    const ZERO_ID: &str = "00000000-0000-0000-0000-000000000000";
    let mut st = me_state();
    // ToAgentID null: the sim fanning an estate manager's message out to
    // everyone. It belongs in nearby chat and must not open an IM tab
    // with the manager.
    let a = route(&mut st, &im_packet(0, OTHER, ZERO_ID, false, ZERO_ID, "Please be nice.", ""));
    assert!(emit_of(&a, "im").is_none(), "no IM tab for a message to everyone");
    let c = emit_of(&a, "chat").expect("a nearby chat line");
    assert_eq!(c["kind"], "region-message");
    assert_eq!(c["scope"], "estate");
    assert_eq!(c["source"], "region");
    assert_eq!(c["fromId"], OTHER);
    assert_eq!(c["fromName"], "Ruth Resident");
    assert_eq!(c["text"], "Please be nice.");
    assert_eq!(c["outgoing"], false);
    // An empty one says nothing at all.
    let a = route(&mut st, &im_packet(0, OTHER, ZERO_ID, false, ZERO_ID, "  ", ""));
    assert!(a.is_empty());
    // Addressed to us, the very same packet is still an ordinary IM.
    let a = route(&mut st, &im_packet(0, OTHER, ME, false, ZERO_ID, "Please be nice.", ""));
    assert!(emit_of(&a, "im").is_some());
    assert!(emit_of(&a, "chat").is_none());
}

#[test]
fn plain_im_from_nobody_is_a_system_line() {
    const ZERO_ID: &str = "00000000-0000-0000-0000-000000000000";
    let mut st = me_state();
    let a = route(&mut st, &im_packet(0, ZERO_ID, ME, false, ZERO_ID, "Your object was returned.", ""));
    assert!(emit_of(&a, "im").is_none(), "no IM tab under a null resident");
    let c = emit_of(&a, "chat").expect("system chat line");
    assert_eq!(c["source"], "system");
    assert_eq!(c["text"], "Your object was returned.");
    // The null id never enters the name cache under the packet's name.
    assert!(st.cached_name(ZERO_ID).is_none());
}

/// The same packet under another name in FromAgentName.
fn im_signed(mut packet: Value, name: &str) -> Value {
    packet["blocks"]["MessageBlock"][0]["FromAgentName"] = json!(B64.encode(format!("{name}\0").as_bytes()));
    packet
}

#[test]
fn a_message_box_is_a_system_line() {
    const ZERO_ID: &str = "00000000-0000-0000-0000-000000000000";
    let said = "Your object 'Bench' has been returned to your Lost and Found folder.";
    // From nobody, and under the user's own id: the grid's words as they are.
    for from in [ZERO_ID, ME] {
        let mut st = me_state();
        let a = route(&mut st, &im_signed(im_packet(1, from, ME, false, ZERO_ID, said, ""), "Second Life"));
        assert_eq!(a.len(), 1, "{from}: one line and nothing else");
        let c = emit_of(&a, "chat").expect("system chat line");
        assert_eq!(c["source"], "system", "{from}");
        assert_eq!(c["text"], said, "{from}");
        assert!(st.cached_name(from).is_none(), "{from}: the grid's name is no resident's");
    }
    // Under a resident's id the line says whose it is, and is still no IM.
    let mut st = me_state();
    let a = route(&mut st, &im_packet(1, OTHER, ME, false, ZERO_ID, " Mind the gap. ", ""));
    assert!(emit_of(&a, "im").is_none(), "no IM tab for a message box");
    assert_eq!(emit_of(&a, "chat").expect("line")["text"], "Ruth Resident: Mind the gap.");
    assert!(st.cached_name(OTHER).is_none());
    // Nothing said, nothing shown.
    assert!(route(&mut st, &im_packet(1, ZERO_ID, ME, false, ZERO_ID, "  ", "")).is_empty());
    // A blocked resident stays silent in a box as anywhere else.
    st.muted.insert(OTHER.into(), 0);
    assert!(route(&mut st, &im_packet(1, OTHER, ME, false, ZERO_ID, "Psst.", "")).is_empty());
}

#[test]
fn a_link_the_grid_points_to_is_a_system_line() {
    const ZERO_ID: &str = "00000000-0000-0000-0000-000000000000";
    let mut st = me_state();
    let a = route(&mut st, &im_packet(28, ZERO_ID, ME, false, ZERO_ID, "Please read the new terms.", "https://example.org/terms"));
    assert!(emit_of(&a, "im").is_none());
    let c = emit_of(&a, "chat").expect("system chat line");
    assert_eq!(c["source"], "system");
    assert_eq!(c["text"], "Please read the new terms. https://example.org/terms");
    // The address alone is still worth a line; nothing at all is not.
    let a = route(&mut st, &im_packet(28, ZERO_ID, ME, false, ZERO_ID, "", "https://example.org/"));
    assert_eq!(emit_of(&a, "chat").expect("line")["text"], "https://example.org/");
    assert!(route(&mut st, &im_packet(28, ZERO_ID, ME, false, ZERO_ID, "", "")).is_empty());
}

#[test]
fn the_grids_word_about_a_conversation_is_a_notice_in_it() {
    const ZERO_ID: &str = "00000000-0000-0000-0000-000000000000";
    let said = "User not online - message will be stored and delivered later.";
    let cases = [
        ("dialog 21", im_packet(21, OTHER, ME, false, ZERO_ID, said, "")),
        ("signed by the main grid", im_signed(im_packet(0, OTHER, ME, false, ZERO_ID, said, ""), "Second Life")),
        ("signed by another grid", im_signed(im_packet(0, OTHER, ME, false, ZERO_ID, said, ""), " System ")),
    ];
    for (what, packet) in cases {
        let mut st = me_state();
        let a = route(&mut st, &packet);
        assert_eq!(a.len(), 1, "{what}: the notice and nothing else");
        assert!(emit_of(&a, "im").is_none(), "{what}: the resident did not say it");
        let n = emit_of(&a, "im-session-notice").expect("notice");
        assert_eq!(n["sessionId"], xor_session_id(ME, OTHER), "{what}");
        assert_eq!(n["text"], said, "{what}");
        assert!(st.cached_name(OTHER).is_none(), "{what}: the grid's name is not the resident's");
    }
    // Dialog 21 from nobody belongs to no conversation: a system line.
    let mut st = me_state();
    let a = route(&mut st, &im_packet(21, ZERO_ID, ME, false, ZERO_ID, said, ""));
    assert!(emit_of(&a, "im-session-notice").is_none());
    assert_eq!(emit_of(&a, "chat").expect("line")["text"], said);
    // A resident's own plain IM is an IM as before, whatever it says.
    let a = route(&mut st, &im_packet(0, OTHER, ME, false, ZERO_ID, said, ""));
    assert!(emit_of(&a, "im").is_some());
    assert!(emit_of(&a, "im-session-notice").is_none());
    // And a name that only starts like the grid's is a resident's.
    let a = route(&mut st, &im_signed(im_packet(0, OTHER, ME, false, ZERO_ID, "hello", ""), "System Resident"));
    assert!(emit_of(&a, "im").is_some());
    // Signed by the grid but said to everyone, it is the framed line any
    // message to everyone gets, under the name it came with - and that
    // name is still not the resident's.
    let mut st = me_state();
    let a = route(&mut st, &im_signed(im_packet(0, OTHER, ZERO_ID, false, ZERO_ID, "Rolling restart in 5 minutes.", ""), "Second Life"));
    assert!(emit_of(&a, "im-session-notice").is_none());
    let c = emit_of(&a, "chat").expect("the framed line");
    assert_eq!(c["kind"], "region-message");
    assert_eq!(c["fromName"], "Second Life");
    assert!(st.cached_name(OTHER).is_none());
}

#[test]
fn im_emote_is_flagged_and_kept_verbatim() {
    let mut st = me_state();
    let a = route(&mut st, &im_packet(0, OTHER, ME, false, "00000000-0000-0000-0000-000000000000", "/me waves", ""));
    let p = emit_of(&a, "im").expect("im");
    assert_eq!(p["message"]["emote"], true);
    assert_eq!(p["message"]["text"], "/me waves");
    let a = route(&mut st, &im_packet(0, OTHER, ME, false, "00000000-0000-0000-0000-000000000000", "hello", ""));
    assert_eq!(emit_of(&a, "im").unwrap()["message"]["emote"], false);
}

#[test]
fn region_sourced_chat_is_a_framed_line_under_the_senders_name() {
    let mut st = SessionState::default();
    // SourceType 5 (CHAT_SOURCE_REGION): the sim signs a region message
    // with the manager's name.
    let a = route(&mut st, &chat_packet(5, 1, 1, "Coral Sharpshire", "55555555-5555-5555-5555-555555555555", "The Gateway is G rated."));
    let c = emit_of(&a, "chat").expect("chat");
    assert_eq!(c["kind"], "region-message");
    assert_eq!(c["scope"], "region");
    assert_eq!(c["source"], "region");
    assert_eq!(c["fromName"], "Coral Sharpshire");
    assert_eq!(c["text"], "The Gateway is G rated.");
    // A system-sourced line signed with a resident's name is the same
    // thing; one signed by the grid itself stays the plain system line.
    let a = route(&mut st, &chat_packet(0, 1, 1, "Coral Sharpshire", "55555555-5555-5555-5555-555555555555", "Hello all."));
    assert_eq!(emit_of(&a, "chat").unwrap()["kind"], "region-message");
    let a = route(&mut st, &chat_packet(0, 1, 1, "Second Life", "00000000-0000-0000-0000-000000000000", "Region restarting."));
    let c = emit_of(&a, "chat").unwrap();
    assert!(c.get("kind").is_none());
    assert_eq!(c["source"], "system");
    let a = route(&mut st, &chat_packet(0, 1, 1, "", "00000000-0000-0000-0000-000000000000", "Unsigned."));
    assert_eq!(emit_of(&a, "chat").unwrap()["source"], "system");
}

#[test]
fn im_typing_start_stop() {
    let mut st = me_state();
    let start = route(&mut st, &im_packet(41, OTHER, ME, false, "0", "", ""));
    assert_eq!(emit_of(&start, "im-typing").unwrap()["typing"], true);
    let stop = route(&mut st, &im_packet(42, OTHER, ME, false, "0", "", ""));
    assert_eq!(emit_of(&stop, "im-typing").unwrap()["typing"], false);
}

#[test]
fn teleport_offer_parses_bucket() {
    let mut st = me_state();
    let pkt = im_packet(22, OTHER, ME, false, "33333333-3333-3333-3333-333333333333",
        "Join me\nhttp://maps.secondlife.com/x", "256000|256512|128|64|25|129|64|25|M");
    let a = route(&mut st, &pkt);
    let p = emit_of(&a, "teleport-offer").unwrap();
    assert_eq!(p["message"], "Join me");
    assert_eq!(p["lureId"], "33333333-3333-3333-3333-333333333333");
    assert_eq!(p["location"]["gridX"], 1000.0);
    assert_eq!(p["location"]["regionAccess"], "Mature");
}

#[test]
fn a_summons_is_an_offer_marked_as_one() {
    const LURE: &str = "33333333-3333-3333-3333-333333333333";
    let arrives = |dialog: i64| {
        let mut st = me_state();
        route(&mut st, &im_packet(dialog, OTHER, ME, false, LURE, "Come here", "256000|256512|128|64|25|129|64|25|PG"))
    };
    // A summons (25) used to arrive as a line in an IM tab, its lure lost.
    let a = arrives(25);
    assert!(emit_of(&a, "im").is_none(), "an offer to answer, not a message");
    let summons = emit_of(&a, "teleport-offer").expect("a summons is an offer");
    assert_eq!(summons["godlike"], true);
    assert_eq!(summons["lureId"], LURE);
    assert_eq!(summons["fromId"], OTHER);
    assert_eq!(summons["message"], "Come here");
    assert_eq!(summons["location"]["gridX"], 1000.0);
    // An ordinary offer says that it is none.
    let a = arrives(22);
    let ordinary = emit_of(&a, "teleport-offer").expect("an offer");
    assert_eq!(ordinary["godlike"], false);
    assert_eq!(ordinary["lureId"], LURE);
    // Neither comes through from a blocked sender.
    for dialog in [22, 25] {
        let mut st = me_state();
        st.note_block(OTHER, "Ruth Resident");
        let a = route(&mut st, &im_packet(dialog, OTHER, ME, false, LURE, "Come here", ""));
        assert!(emit_of(&a, "teleport-offer").is_none() && emit_of(&a, "im").is_none(), "{dialog}");
    }
}

#[test]
fn inventory_offer_from_resident_prompts() {
    let mut st = me_state();
    let tx = "33333333-3333-3333-3333-333333333333";
    let a = route(&mut st, &im_packet(4, OTHER, ME, false, tx, "Blue Hat", ""));
    assert!(emit_of(&a, "im").is_none(), "an offer is a prompt, not a plain IM");
    let e = emit_of(&a, "event").expect("interactive prompt");
    assert_eq!(e["kind"], "interactive-prompt");
    assert_eq!(e["prompt"]["type"], "inventory-offer");
    assert_eq!(e["prompt"]["fromTask"], false);
    assert_eq!(e["prompt"]["itemName"], "Blue Hat");
    assert_eq!(e["prompt"]["transactionId"], tx);
    assert_eq!(e["prompt"]["resolved"], false);
}

#[test]
fn inventory_offer_from_object_strips_location_blob() {
    let mut st = me_state();
    let tx = "33333333-3333-3333-3333-333333333333";
    // Task offers arrive as "'Item'  ( http://slurl.com/... )" and the
    // location used to leak into the visible message.
    let a = route(&mut st, &im_packet(
        9, OTHER, ME, false, tx,
        "'Free Gift'  ( http://slurl.com/secondlife/Natoma/128/128/25 )", "",
    ));
    let e = emit_of(&a, "event").expect("interactive prompt");
    assert_eq!(e["prompt"]["type"], "inventory-offer");
    assert_eq!(e["prompt"]["fromTask"], true);
    assert_eq!(e["prompt"]["itemName"], "Free Gift");
    let text = e["text"].as_str().unwrap();
    assert!(!text.contains("slurl.com"), "the location blob must not leak: {text}");
}

#[test]
fn offer_item_name_variants() {
    assert_eq!(offer_item_name("Blue Hat"), "Blue Hat");
    assert_eq!(offer_item_name("'Free Gift'  ( http://slurl.com/secondlife/Natoma/128/128/25 )"), "Free Gift");
    assert_eq!(offer_item_name("'Free Gift'(http://slurl.com/secondlife/A/1/2/3)"), "Free Gift");
    assert_eq!(offer_item_name("Landmark thing\nhttp://maps.secondlife.com/x"), "Landmark thing");
    assert_eq!(offer_item_name("  'Quoted'  "), "Quoted");
    assert_eq!(offer_item_name(""), "");
}

#[test]
fn split_notice_text_variants() {
    assert_eq!(split_notice_text("Meeting tonight|Bring snacks."),
        ("Meeting tonight".into(), "Bring snacks.".into()));
    assert_eq!(split_notice_text("No subject separator here"),
        (String::new(), "No subject separator here".into()));
    assert_eq!(split_notice_text("Subject|Body|with|pipes"),
        ("Subject".into(), "Body|with|pipes".into()));
    assert_eq!(split_notice_text(""), (String::new(), String::new()));
}

#[test]
fn group_notice_bucket_parses_attachment_and_group() {
    let mut raw = vec![1u8, 6u8]; // has attachment, asset type object
    raw.extend_from_slice(&[0xAA; 16]);
    raw.extend_from_slice(b"Free Hat\0");
    let (has, group, item) = parse_group_notice_bucket(&raw);
    assert!(has);
    assert_eq!(group, "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa");
    assert_eq!(item, "Free Hat");
    // No attachment, no name.
    let mut raw2 = vec![0u8, 0u8];
    raw2.extend_from_slice(&[0xBB; 16]);
    let (has2, group2, item2) = parse_group_notice_bucket(&raw2);
    assert!(!has2);
    assert_eq!(group2, "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb");
    assert_eq!(item2, "");
    // Too short to mean anything.
    assert_eq!(parse_group_notice_bucket(&[1, 6]), (false, String::new(), String::new()));
}

#[test]
fn group_notice_becomes_event_card_with_attachment_prompt() {
    let mut st = me_state();
    let tx = "33333333-3333-3333-3333-333333333333";
    let mut bucket = vec![1u8, 6u8];
    bucket.extend_from_slice(&[0xAA; 16]);
    bucket.extend_from_slice(b"Free Hat\0");
    let pkt = json!({
        "name": "ImprovedInstantMessage",
        "blocks": {
            "AgentData": [{ "AgentID": OTHER, "SessionID": "s" }],
            "MessageBlock": [{
                "FromGroup": true, "ToAgentID": ME, "Offline": 0, "Dialog": 32,
                "ID": tx, "Timestamp": 0,
                "FromAgentName": B64.encode(b"Pantera\0"),
                "Message": B64.encode(b"Meeting|Bring snacks.\0"),
                "BinaryBucket": B64.encode(&bucket),
            }]
        }
    });
    let a = route(&mut st, &pkt);
    assert!(emit_of(&a, "im").is_none(), "a notice is an event card, not a group IM");
    let e = emit_of(&a, "event").expect("group-notice event");
    assert_eq!(e["kind"], "group-notice");
    assert_eq!(e["subject"], "Meeting");
    assert_eq!(e["text"], "Bring snacks.");
    assert_eq!(e["fromName"], "Pantera");
    assert_eq!(e["groupId"], "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa");
    assert_eq!(e["prompt"]["type"], "group-notice-attachment");
    assert_eq!(e["prompt"]["itemName"], "Free Hat");
    assert_eq!(e["prompt"]["transactionId"], tx);
    // The reply must go to the group, so that's the prompt's target.
    assert_eq!(e["prompt"]["fromId"], "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa");
    // A replay of the same notice (offline + online delivery) is dropped.
    assert!(route(&mut st, &pkt).is_empty(), "duplicate notice must not repeat");
}

#[test]
fn group_notice_without_attachment_has_no_prompt() {
    let mut st = me_state();
    let mut bucket = vec![0u8, 0u8];
    bucket.extend_from_slice(&[0xAA; 16]);
    let pkt = json!({
        "name": "ImprovedInstantMessage",
        "blocks": {
            "AgentData": [{ "AgentID": OTHER, "SessionID": "s" }],
            "MessageBlock": [{
                "FromGroup": true, "ToAgentID": ME, "Offline": 0, "Dialog": 32,
                "ID": "44444444-4444-4444-4444-444444444444", "Timestamp": 0,
                "FromAgentName": B64.encode(b"Pantera\0"),
                "Message": B64.encode(b"Just a note\0"),
                "BinaryBucket": B64.encode(&bucket),
            }]
        }
    });
    let a = route(&mut st, &pkt);
    let e = emit_of(&a, "event").expect("group-notice event");
    assert_eq!(e["subject"], "");
    assert_eq!(e["text"], "Just a note");
    assert!(e.get("prompt").is_none(), "no attachment, no Keep/Discard buttons");
}

#[test]
fn requested_group_notice_is_a_detail_not_an_event_card() {
    let mut st = me_state();
    let notice = "55555555-5555-5555-5555-555555555555";
    let mut bucket = vec![1u8, 6u8];
    bucket.extend_from_slice(&[0xAA; 16]);
    bucket.extend_from_slice(b"Free Hat\0");
    let pkt = json!({
        "name": "ImprovedInstantMessage",
        "blocks": {
            "AgentData": [{ "AgentID": OTHER, "SessionID": "s" }],
            "MessageBlock": [{
                "FromGroup": true, "ToAgentID": ME, "Offline": 0, "Dialog": 37,
                "ID": notice, "Timestamp": 0,
                "FromAgentName": B64.encode(b"Pantera\0"),
                "Message": B64.encode(b"Meeting|Bring snacks.\0"),
                "BinaryBucket": B64.encode(&bucket),
            }]
        }
    });
    let a = route(&mut st, &pkt);
    assert!(emit_of(&a, "event").is_none(), "a re-read notice must not add an Events card");
    assert!(emit_of(&a, "im").is_none());
    let d = emit_of(&a, "group-notice-detail").expect("group-notice-detail");
    assert_eq!(d["noticeId"], notice);
    assert_eq!(d["subject"], "Meeting");
    assert_eq!(d["text"], "Bring snacks.");
    assert_eq!(d["fromName"], "Pantera");
    assert_eq!(d["groupId"], "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa");
    assert_eq!(d["hasAttachment"], true);
    assert_eq!(d["attachment"]["itemName"], "Free Hat");
    assert_eq!(d["attachment"]["transactionId"], notice);
    assert_eq!(d["attachment"]["fromId"], "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa");
    // Reading the same notice twice works: the replay guard is for live
    // deliveries, not for something the user asked to see again.
    let again = route(&mut st, &pkt);
    assert!(emit_of(&again, "group-notice-detail").is_some(), "a second read must answer too");
}

fn notice_packet(dialog: i64, agent_id: &str, notice: &str, from_name: &str) -> Value {
    let mut bucket = vec![0u8, 0u8];
    bucket.extend_from_slice(&[0xAA; 16]);
    json!({
        "name": "ImprovedInstantMessage",
        "blocks": {
            "AgentData": [{ "AgentID": agent_id, "SessionID": "s" }],
            "MessageBlock": [{
                "FromGroup": true, "ToAgentID": ME, "Offline": 0, "Dialog": dialog,
                "ID": notice, "Timestamp": 0,
                "FromAgentName": B64.encode(format!("{from_name}\0").as_bytes()),
                "Message": B64.encode(b"Meeting|Bring snacks.\0"),
                "BinaryBucket": B64.encode(&bucket),
            }]
        }
    })
}

#[test]
fn requested_group_notice_authored_by_us_is_still_answered() {
    // Some grids put the notice's author in AgentID. A notice we posted
    // ourselves must not fall to the "ignore IMs from ourselves" filter -
    // that left the Notices tab waiting until it gave up.
    let mut st = me_state();
    let notice = "55555555-5555-5555-5555-555555555555";
    let a = route(&mut st, &notice_packet(37, ME, notice, "Pantera"));
    let d = emit_of(&a, "group-notice-detail").expect("group-notice-detail");
    assert_eq!(d["noticeId"], notice);
    assert_eq!(d["subject"], "Meeting");
    assert_eq!(d["fromName"], "Pantera");
    assert_eq!(d["groupId"], "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa");
}

#[test]
fn live_group_notice_authored_by_us_is_still_a_card() {
    let mut st = me_state();
    let a = route(&mut st, &notice_packet(32, ME, "66666666-6666-6666-6666-666666666666", "Pantera"));
    let e = emit_of(&a, "event").expect("group-notice event");
    assert_eq!(e["kind"], "group-notice");
    assert_eq!(e["fromName"], "Pantera");
}

#[test]
fn group_notice_sender_is_the_wire_name_when_agent_id_is_the_group() {
    // The usual shape: AgentID is the group itself. The author's name
    // must neither be cached under the group's id nor looked up as an
    // avatar, and a name already cached for that id must not replace the
    // author shown on the notice.
    let group = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";
    let mut st = me_state();
    let a = route(&mut st, &notice_packet(37, group, "77777777-7777-7777-7777-777777777777", "Pantera"));
    let d = emit_of(&a, "group-notice-detail").expect("group-notice-detail");
    assert_eq!(d["fromName"], "Pantera");
    assert_eq!(st.cached_name(group), None, "the author's name must not be filed under the group");
    assert!(
        !a.iter().any(|x| matches!(x, Action::ResolveNames(ids) if ids.iter().any(|i| i == group))),
        "a group id is not an avatar to resolve"
    );

    // With something already cached under the group's id, the notice still
    // names its author, not the cached label.
    let mut st = me_state();
    st.set_name(group, "Bee Keepers");
    let a = route(&mut st, &notice_packet(32, group, "88888888-8888-8888-8888-888888888888", "Ruth Resident"));
    let e = emit_of(&a, "event").expect("group-notice event");
    assert_eq!(e["fromName"], "Ruth Resident");
    assert_eq!(st.cached_name(group), Some("Bee Keepers"));
}

#[test]
fn group_notices_list_reply_emits_rows_and_drops_the_dummy() {
    let mut st = me_state();
    let group = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";
    let a = route(&mut st, &json!({
        "name": "GroupNoticesListReply",
        "blocks": {
            "AgentData": [{ "AgentID": ME, "GroupID": group }],
            "Data": [
                { "NoticeID": "11111111-1111-1111-1111-111111111111", "Timestamp": 1700000000, "FromName": B64.encode(b"Pantera Polnocy\0"), "Subject": B64.encode(b"Meeting\0"), "HasAttachment": true, "AssetType": 6 },
                { "NoticeID": "22222222-2222-2222-2222-222222222222", "Timestamp": 1700000100, "FromName": B64.encode(b"Ruth Resident\0"), "Subject": B64.encode(b"\0"), "HasAttachment": false, "AssetType": 0 },
            ]
        }
    }));
    let n = emit_of(&a, "group-notices").expect("group-notices");
    assert_eq!(n["groupId"], group);
    let rows = n["notices"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["id"], "11111111-1111-1111-1111-111111111111");
    assert_eq!(rows[0]["timestamp"], 1700000000000i64);
    assert_eq!(rows[0]["fromName"], "Pantera Polnocy");
    assert_eq!(rows[0]["subject"], "Meeting");
    assert_eq!(rows[0]["hasAttachment"], true);
    assert_eq!(rows[0]["assetType"], 6);
    assert_eq!(rows[1]["subject"], "");
    assert_eq!(rows[1]["hasAttachment"], false);

    // "No notices" is one all-zero row: an empty list, not a phantom notice.
    let empty = route(&mut st, &json!({
        "name": "GroupNoticesListReply",
        "blocks": {
            "AgentData": [{ "AgentID": ME, "GroupID": group }],
            "Data": [{ "NoticeID": "00000000-0000-0000-0000-000000000000", "Timestamp": 0, "FromName": B64.encode(b"\0"), "Subject": B64.encode(b"\0"), "HasAttachment": false, "AssetType": 0 }]
        }
    }));
    let n = emit_of(&empty, "group-notices").expect("group-notices");
    assert_eq!(n["notices"].as_array().unwrap().len(), 0);
}

#[test]
fn inventory_offer_replies_become_system_chat() {
    let mut st = me_state();
    let a = route(&mut st, &im_packet(5, OTHER, ME, false, "0", "", ""));
    let p = emit_of(&a, "chat").expect("accepted notice");
    assert!(p["text"].as_str().unwrap().contains("accepted"));
    let a = route(&mut st, &im_packet(6, OTHER, ME, false, "0", "", ""));
    let p = emit_of(&a, "chat").expect("declined notice");
    assert!(p["text"].as_str().unwrap().contains("declined"));
}

#[test]
fn repeated_p2p_im_is_never_deduped() {
    let mut st = me_state();
    let pkt = im_packet(0, OTHER, ME, false, "0", "ok", "");
    assert!(emit_of(&route(&mut st, &pkt), "im").is_some());
    st.now_ms = 1500;
    // Saying "ok" twice is two messages: wire resends are filtered at the
    // circuit, and plain IMs have no double-delivery path to dedup.
    assert!(emit_of(&route(&mut st, &pkt), "im").is_some());
}

#[test]
fn session_im_dedup_is_cross_transport_only() {
    let mut st = me_state();
    let sid = "44444444-4444-4444-4444-444444444444";
    let pkt = im_packet(17, OTHER, "00000000-0000-0000-0000-000000000000", true,
        sid, "hi group", "Explorers");
    // The EventQueue invitation delivers a session's first line...
    let body = json!({ "instantmessage": { "message_params": {
        "from_id": OTHER, "id": sid, "from_name": "Ruth Resident", "message": "hi group",
    } } });
    assert!(emit_of(&route_eq(&mut st, "ChatterBoxInvitation", &body), "im").is_some());
    // ...so the UDP copy of that same line is the double-delivery to drop.
    st.now_ms = 1500;
    assert!(emit_of(&route(&mut st, &pkt), "im").is_none());
    // A repeat on the same transport is someone really saying it again.
    st.now_ms = 3000;
    assert!(emit_of(&route(&mut st, &pkt), "im").is_some());
    st.now_ms = 3500;
    assert!(emit_of(&route(&mut st, &pkt), "im").is_some());
}

// An unacked EventQueue long-poll is re-sent after a connection drop, so a
// line can arrive EQ -> UDP echo -> EQ replay. The UDP echo used to consume
// the only record of the line and the replay posted it a second time.
#[test]
fn eq_replay_after_the_udp_echo_is_still_one_line() {
    let mut st = me_state();
    let sid = "44444444-4444-4444-4444-444444444444";
    let pkt = im_packet(17, OTHER, "00000000-0000-0000-0000-000000000000", true,
        sid, "hi group", "Explorers");
    let body = json!({ "instantmessage": { "message_params": {
        "from_id": OTHER, "id": sid, "from_name": "Ruth Resident", "message": "hi group",
    } } });
    assert!(emit_of(&route_eq(&mut st, "ChatterBoxInvitation", &body), "im").is_some());
    st.now_ms = 1500;
    assert!(emit_of(&route(&mut st, &pkt), "im").is_none(), "UDP echo");
    st.now_ms = 2000;
    assert!(emit_of(&route_eq(&mut st, "ChatterBoxInvitation", &body), "im").is_none(), "EQ replay");
    // A resident really saying it again afterwards is still a new line.
    st.now_ms = 2500;
    assert!(emit_of(&route(&mut st, &pkt), "im").is_some());
}

#[test]
fn group_session_im_has_session_descriptor() {
    let mut st = me_state();
    let pkt = im_packet(17, OTHER, "00000000-0000-0000-0000-000000000000", true,
        "44444444-4444-4444-4444-444444444444", "hi group", "Explorers");
    let a = route(&mut st, &pkt);
    let p = emit_of(&a, "im").unwrap();
    assert_eq!(p["sessionId"], "44444444-4444-4444-4444-444444444444");
    assert_eq!(p["session"]["type"], "group");
    assert_eq!(p["session"]["title"], "Explorers");
}

#[test]
fn script_dialog_emits_event_never_answers() {
    let mut st = SessionState::default();
    let pkt = json!({
        "name": "ScriptDialog",
        "blocks": {
            "Data": [{
                "ObjectID": "d0000000-0000-0000-0000-000000000001",
                "FirstName": B64.encode(b"Bob\0"), "LastName": B64.encode(b"Resident\0"),
                "ObjectName": B64.encode(b"Vendor\0"), "Message": B64.encode(b"Pick one\0"),
                "ChatChannel": -42, "ImageID": "00000000-0000-0000-0000-000000000000",
            }],
            "Buttons": [ { "ButtonLabel": B64.encode(b"Yes\0") }, { "ButtonLabel": B64.encode(b"No\0") } ],
            "OwnerData": [ { "OwnerID": "b0000000-0000-0000-0000-000000000002" } ],
        }
    });
    let a = route(&mut st, &pkt);
    let e = emit_of(&a, "event").expect("event");
    assert_eq!(e["kind"], "script-dialog");
    assert_eq!(e["dialog"]["buttons"][0], "Yes");
    assert_eq!(e["dialog"]["chatChannel"], -42);
    assert_eq!(e["dialog"]["resolved"], false);
    // No Send action here - the viewer never auto-replies.
    assert!(!a.iter().any(|x| matches!(x, Action::Send { .. })));
}

#[test]
fn script_question_decodes_permissions() {
    let mut st = SessionState::default();
    let pkt = json!({
        "name": "ScriptQuestion",
        "blocks": { "Data": [{
            "TaskID": "d0000000-0000-0000-0000-000000000001",
            "ItemID": "d0000000-0000-0000-0000-000000000003",
            "ObjectName": B64.encode(b"Gadget\0"), "ObjectOwner": B64.encode(b"Bob\0"),
            "Questions": 2, // the debit permission
        }] }
    });
    let a = route(&mut st, &pkt);
    let e = emit_of(&a, "event").unwrap();
    assert_eq!(e["kind"], "script-permission");
    assert_eq!(e["permission"]["hasCaution"], true);
    assert_eq!(e["permission"]["lines"][0]["text"], "Take Linden dollars (L$) from your account");
    assert_eq!(e["permission"]["lines"][0]["key"], "events.permDebit");
}

fn script_question(item: &str, questions: i64) -> Value {
    json!({
        "name": "ScriptQuestion",
        "blocks": { "Data": [{
            "TaskID": "d0000000-0000-0000-0000-000000000001", "ItemID": item,
            "ObjectName": B64.encode(b"Gadget\0"), "ObjectOwner": B64.encode(b"Bob\0"),
            "Questions": questions,
        }] }
    })
}

#[test]
fn a_permission_card_grants_only_what_it_lists() {
    let item = "d0000000-0000-0000-0000-000000000003";
    // Animate (16) and attach (32), with two bits nothing here has words for.
    let mut st = me_state();
    let a = route(&mut st, &script_question(item, 16 | 32 | (1 << 20) | (1 << 27)));
    let e = emit_of(&a, "event").expect("the card");
    assert_eq!(e["permission"]["questions"], 48, "what Allow sends back is what was listed");
    let keys: Vec<&str> = e["permission"]["lines"].as_array().unwrap().iter().filter_map(|l| l["key"].as_str()).collect();
    assert_eq!(keys, ["events.permAnimate", "events.permAttach"]);
    assert_eq!(e["permission"]["hasCaution"], false);
    // Nothing known asked: no card that could only grant the unknown.
    for unknown in [0, 1, 1 << 20, (1 << 20) | (1 << 30), -1i64 << 20] {
        let mut st = me_state();
        assert!(route(&mut st, &script_question(item, unknown)).is_empty(), "{unknown:#x}");
    }
    // The answer is cut the same way, whatever the page hands in.
    assert_eq!(grantable_script_permissions(48), 48);
    assert_eq!(grantable_script_permissions(48 | (1 << 20)), 48);
    assert_eq!(grantable_script_permissions(-1), i64::from(SCRIPT_PERMISSIONS_KNOWN));
    assert_eq!(grantable_script_permissions(0), 0);
}

#[test]
fn every_permission_with_words_can_be_granted_and_no_other() {
    let mut worded = 0u32;
    for shift in 0..32 {
        if script_permission_line(1 << shift).is_some() {
            worded |= 1 << shift;
        }
    }
    assert_eq!(worded, SCRIPT_PERMISSIONS_KNOWN);
    assert_eq!(SCRIPT_PERMISSION_CAUTION & !SCRIPT_PERMISSIONS_KNOWN, 0, "a caution is for something grantable");
    let (lines, caution) = describe_script_permissions(u32::MAX);
    assert_eq!(lines.len(), SCRIPT_PERMISSIONS_KNOWN.count_ones() as usize);
    assert!(caution);
}

#[test]
fn a_script_that_keeps_asking_gets_one_card() {
    let item = "d0000000-0000-0000-0000-000000000003";
    let mut st = me_state();
    assert!(emit_of(&route(&mut st, &script_question(item, 16)), "event").is_some());
    st.now_ms += 1000;
    assert!(route(&mut st, &script_question(item, 16)).is_empty(), "the same request a second later");
    // Something else asked, or another script asking, is a card of its own.
    assert!(emit_of(&route(&mut st, &script_question(item, 16 | 32)), "event").is_some());
    assert!(emit_of(&route(&mut st, &script_question("d0000000-0000-0000-0000-000000000004", 16)), "event").is_some());
    // So is the same script in a second copy of the object.
    let mut twin = script_question(item, 16);
    twin["blocks"]["Data"][0]["TaskID"] = json!("d0000000-0000-0000-0000-000000000002");
    assert!(emit_of(&route(&mut st, &twin), "event").is_some());
    assert!(route(&mut st, &twin).is_empty());
    // Asked again once it has been quiet for a while, it is shown again.
    st.now_ms += 60_000;
    assert!(emit_of(&route(&mut st, &script_question(item, 16)), "event").is_some());
}

#[test]
fn load_url_prompt() {
    let mut st = SessionState::default();
    let pkt = json!({
        "name": "LoadURL",
        "blocks": { "Data": [{
            "ObjectName": B64.encode(b"Sign\0"), "ObjectID": "d0000000-0000-0000-0000-000000000001",
            "OwnerID": "00000000-0000-0000-0000-000000000000", "OwnerIsGroup": false,
            "Message": B64.encode(b"Visit us\0"), "URL": B64.encode(b"https://example.com\0"),
        }] }
    });
    let e = route(&mut st, &pkt);
    let ev = emit_of(&e, "event").unwrap();
    assert_eq!(ev["prompt"]["type"], "load-url");
    assert_eq!(ev["prompt"]["url"], "https://example.com");
}

#[test]
fn a_url_prompt_names_the_group_that_owns_the_object() {
    let group = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";
    let load_url = |owner: &str, is_group: bool| {
        json!({
            "name": "LoadURL",
            "blocks": { "Data": [{
                "ObjectName": B64.encode(b"Sign\0"), "ObjectID": "d0000000-0000-0000-0000-000000000001",
                "OwnerID": owner, "OwnerIsGroup": is_group,
                "Message": B64.encode(b"Visit us\0"), "URL": B64.encode(b"https://example.com\0"),
            }] }
        })
    };
    // A group the user is in: its name is on the card, nothing is asked.
    let mut st = me_state();
    st.group_data.insert(group.into(), json!({ "id": group, "name": "Sign Makers" }));
    let a = route(&mut st, &load_url(group, true));
    let prompt = &emit_of(&a, "event").expect("card")["prompt"];
    assert_eq!(prompt["ownerIsGroup"], true);
    assert_eq!(prompt["ownerName"], "Sign Makers");
    assert_eq!(a.len(), 1, "nothing to look up");
    // Any other group: the grid is asked for the group's name, and the
    // group is never looked up as a resident.
    let mut st = me_state();
    let a = route(&mut st, &load_url(group, true));
    assert_eq!(emit_of(&a, "event").expect("card")["prompt"]["ownerName"], "");
    assert!(!a.iter().any(|x| matches!(x, Action::ResolveNames(_))));
    assert!(a.iter().any(|x| matches!(
        x,
        Action::Send { name, blocks, .. } if name == "UUIDGroupNameRequest" && blocks["UUIDNameBlock"][0]["ID"] == group
    )));
    // A resident who owns it is looked up as one.
    let a = route(&mut st, &load_url(OTHER, false));
    assert_eq!(emit_of(&a, "event").expect("card")["prompt"]["ownerIsGroup"], false);
    assert!(a.iter().any(|x| matches!(x, Action::ResolveNames(ids) if ids.len() == 1 && ids[0] == OTHER)));
    assert!(!a.iter().any(|x| matches!(x, Action::Send { .. })));
    // No owner named at all: the card, and nobody to ask about.
    for is_group in [false, true] {
        let a = route(&mut st, &load_url("00000000-0000-0000-0000-000000000000", is_group));
        assert!(emit_of(&a, "event").is_some());
        assert_eq!(a.len(), 1, "owner is a group: {is_group}");
    }
}

#[test]
fn group_titles_join_and_membership() {
    let mut st = SessionState { agent_id: "self".into(), ..Default::default() };
    let titles = route(&mut st, &json!({
        "name": "GroupTitlesReply",
        "blocks": {
            "AgentData": [{ "AgentID": "self", "GroupID": "g0000000-0000-0000-0000-000000000001", "RequestID": "r1" }],
            "GroupData": [
                { "Title": B64.encode(b"Zealot\0"), "RoleID": "z", "Selected": false },
                { "Title": B64.encode(b"Member\0"), "RoleID": "00000000-0000-0000-0000-000000000000", "Selected": true },
                { "Title": B64.encode(b"\0"), "RoleID": "x", "Selected": false },
            ]
        }
    }));
    let t = emit_of(&titles, "group-titles").unwrap();
    // Every title is kept (a blank one shows as "(no title)" in the UI) and
    // sorted alphabetically with the blank/default title first.
    assert_eq!(t["titles"].as_array().unwrap().len(), 3);
    assert_eq!(t["titles"][0]["title"], "");
    assert_eq!(t["titles"][1]["title"], "Member");
    assert_eq!(t["titles"][1]["selected"], true);
    assert_eq!(t["titles"][2]["title"], "Zealot");

    let join = route(&mut st, &json!({
        "name": "JoinGroupReply",
        "blocks": { "AgentData": [{ "AgentID": "self" }], "GroupData": [{ "GroupID": "g0000000-0000-0000-0000-000000000001", "Success": true }] }
    }));
    let j = emit_of(&join, "group-action").unwrap();
    assert_eq!(j["action"], "join");
    assert_eq!(j["success"], true);
    // A successful join must also re-request our group data, otherwise the
    // freshly joined group keeps offering its "Join" button.
    assert!(join.iter().any(|x| matches!(x, Action::Send { name, .. } if name == "AgentDataUpdateRequest")));

    let mem = route(&mut st, &json!({
        "name": "AgentGroupDataUpdate",
        "blocks": {
            "AgentData": [{ "AgentID": "self" }],
            "GroupData": [{ "GroupID": "g0000000-0000-0000-0000-000000000001", "GroupPowers": "0", "AcceptNotices": true, "GroupInsigniaID": "00000000-0000-0000-0000-000000000000", "Contribution": 0, "GroupName": B64.encode(b"Explorers\0") }]
        }
    }));
    let m = emit_of(&mem, "group-membership").unwrap();
    assert_eq!(m["groups"][0]["name"], "Explorers");
}

#[test]
fn eq_chatterbox_invitation_emits_session_im() {
    let mut st = me_state();
    let body = json!({
        "instantmessage": { "message_params": {
            "from_id": OTHER, "id": "55555555-5555-5555-5555-555555555555",
            "from_name": "Ruth Resident", "message": "hi group",
        } }
    });
    let a = route_eq(&mut st, "ChatterBoxInvitation", &body);
    let p = emit_of(&a, "im").expect("im");
    assert_eq!(p["sessionId"], "55555555-5555-5555-5555-555555555555");
    assert_eq!(p["session"]["type"], "conference");
    assert_eq!(p["message"]["text"], "hi group");
    // A duplicate within the window is suppressed.
    let a2 = route_eq(&mut st, "ChatterBoxInvitation", &body);
    assert!(emit_of(&a2, "im").is_none());
}

// Our private thread with OTHER: the P2P session id is the XOR of the two agent ids.
const P2P_WITH_OTHER: &str = "33333333-3333-3333-3333-333333333333";

#[test]
fn eq_chatterbox_invitation_for_private_thread_is_a_p2p_im() {
    let mut st = me_state();
    let body = json!({
        "voice": { "channel_uri": "sip:adhoc@example", "invitation_type": 2 },
        "session_id": P2P_WITH_OTHER, "from_id": OTHER,
        "instantmessage": { "message_params": {
            "from_id": OTHER, "id": P2P_WITH_OTHER, "from_name": "Ruth Resident", "message": "pick up",
        } }
    });
    let a = route_eq(&mut st, "ChatterBoxInvitation", &body);
    let p = emit_of(&a, "im").expect("im");
    assert_eq!(p["sessionId"], P2P_WITH_OTHER);
    assert!(p.get("session").is_none(), "a private thread carries no session block");
    assert_eq!(p["participant"]["id"], OTHER);
    assert!(
        !a.iter().any(|x| matches!(x, Action::AcceptChatSession { .. })),
        "nothing to join on a private thread"
    );
    assert!(emit_of(&a, "voice-call-invite").is_some(), "the ring still goes out");
}

#[test]
fn eq_roster_for_private_thread_is_not_a_conference() {
    let mut st = me_state();
    let a = route_eq(&mut st, "ChatterBoxSessionAgentListUpdates", &json!({
        "session_id": P2P_WITH_OTHER,
        "agent_updates": {
            ME: { "transition": "ENTER", "info": {} },
            OTHER: { "transition": "ENTER", "info": {} },
        }
    }));
    assert!(emit_of(&a, "im-roster").is_none(), "no roster event for a private thread");
    assert!(!st.im_rosters.contains_key(P2P_WITH_OTHER), "no roster state kept for it either");

    // The peer leaving still names them, so the LEAVE is recognised too.
    let a = route_eq(&mut st, "ChatterBoxSessionAgentListUpdates", &json!({
        "session_id": P2P_WITH_OTHER,
        "agent_updates": { OTHER: { "transition": "LEAVE" } }
    }));
    assert!(emit_of(&a, "im-roster").is_none());

    // A delta naming only ourselves: the id still XORs to someone we know.
    let mut st = me_state();
    st.cache_name(OTHER, "Ruth Resident");
    let a = route_eq(&mut st, "ChatterBoxSessionAgentListUpdates", &json!({
        "session_id": P2P_WITH_OTHER,
        "agent_updates": { ME: { "transition": "ENTER", "info": {} } }
    }));
    assert!(emit_of(&a, "im-roster").is_none());
}

#[test]
fn eq_session_start_reply_announces_the_session() {
    // "start p2p voice": the sim keeps the id we named and only confirms it.
    let mut st = me_state();
    let a = route_eq(&mut st, "ChatterBoxSessionStartReply", &json!({
        "temp_session_id": P2P_WITH_OTHER, "session_id": P2P_WITH_OTHER, "success": true,
    }));
    let s = emit_of(&a, "im-session-started").expect("start announced");
    assert_eq!(s["sessionId"], P2P_WITH_OTHER);
    assert_eq!(s["success"], true);
    assert!(emit_of(&a, "voice-call-ready").is_none(), "no channel rides the start reply");

    // A conference start: the sim's id replaces the client temp id, and both
    // the rebind and the announcement carry the real one.
    let a = route_eq(&mut st, "ChatterBoxSessionStartReply", &json!({
        "temp_session_id": "77777777-7777-7777-7777-777777777777",
        "session_id": "cccccccc-0000-0000-0000-000000000003", "success": true,
    }));
    let r = emit_of(&a, "im-session-remap").expect("rebind");
    assert_eq!(r["tempId"], "77777777-7777-7777-7777-777777777777");
    assert_eq!(r["sessionId"], "cccccccc-0000-0000-0000-000000000003");
    let s = emit_of(&a, "im-session-started").expect("start announced");
    assert_eq!(s["sessionId"], "cccccccc-0000-0000-0000-000000000003");
    assert_eq!(s["tempId"], "77777777-7777-7777-7777-777777777777");

    // A refused start still answers, so the caller can stop waiting.
    let a = route_eq(&mut st, "ChatterBoxSessionStartReply", &json!({
        "temp_session_id": P2P_WITH_OTHER, "success": false, "error": "generic",
    }));
    let s = emit_of(&a, "im-session-started").expect("failure announced");
    assert_eq!(s["sessionId"], P2P_WITH_OTHER);
    assert_eq!(s["success"], false);
}

#[test]
fn eq_roster_for_two_person_conference_is_still_a_conference() {
    let mut st = me_state();
    let a = route_eq(&mut st, "ChatterBoxSessionAgentListUpdates", &json!({
        "session_id": "cccccccc-0000-0000-0000-000000000003",
        "agent_updates": {
            ME: { "transition": "ENTER", "info": {} },
            OTHER: { "transition": "ENTER", "info": {} },
        }
    }));
    let r = emit_of(&a, "im-roster").expect("a real conference still gets its roster");
    assert_eq!(r["type"], "conference");
    assert_eq!(r["participants"].as_array().unwrap().len(), 2);
}

#[test]
fn udp_session_im_on_private_thread_id_stays_p2p() {
    let mut st = me_state();
    let a = route(&mut st, &im_packet(17, OTHER, ME, false, P2P_WITH_OTHER, "hello there", ""));
    let p = emit_of(&a, "im").expect("im");
    assert_eq!(p["sessionId"], P2P_WITH_OTHER);
    assert!(p.get("session").is_none());
}

#[test]
fn eq_force_close_and_roster() {
    let mut st = me_state();
    let close = route_eq(&mut st, "ForceCloseChatterBoxSession", &json!({ "session_id": "s1", "reason": "gone" }));
    assert_eq!(emit_of(&close, "im-session-force-close").unwrap()["reason"], "gone");
    let roster = route_eq(&mut st, "ChatterBoxSessionAgentListUpdates", &json!({
        "session_id": "s1",
        "updates": { "aaaaaaaa-0000-0000-0000-000000000009": { "transition": "ENTER", "info": { "is_moderator": true } } }
    }));
    let r = emit_of(&roster, "im-roster").unwrap();
    assert_eq!(r["participants"][0]["isModerator"], true);
}

const BUSY_GROUP: &str = "55555555-5555-5555-5555-555555555555";

fn session_event_reply(session: &str, event: &str, error: &str) -> Value {
    json!({ "session_id": session, "event": event, "error": error, "success": false })
}

fn session_notices(actions: &[Action]) -> Vec<&Value> {
    actions
        .iter()
        .filter_map(|a| match a {
            Action::Emit { event, payload } if event == "im-session-notice" => Some(payload),
            _ => None,
        })
        .collect()
}

/// What a refusal reads as, to a session that has heard none yet: the
/// key of its line and the whole notice.
fn refusal_told(event: &str, error: &str) -> (String, Value) {
    let mut st = me_state();
    let a = route_eq(&mut st, "ChatterBoxSessionEventReply", &session_event_reply(BUSY_GROUP, event, error));
    assert_eq!(a.len(), 1, "{event:?}/{error:?}: one event for the page, nothing for the grid");
    let notices = session_notices(&a);
    assert_eq!(notices.len(), 1, "{event:?}/{error:?}");
    assert_eq!(notices[0]["sessionId"], BUSY_GROUP);
    (notices[0]["textKey"].as_str().unwrap_or("").to_string(), notices[0].clone())
}

#[test]
fn eq_session_event_reply_tells_a_refusal_in_its_conversation() {
    // A line the grid did not pass on.
    let (key, n) = refusal_told("message", "muted");
    assert_eq!(key, "im.noticeMuted");
    assert_eq!(n["text"], "Your message was not sent: a moderator has turned off your text chat here.");
    assert_eq!(n["textArgs"], json!({}));
    assert_eq!(n.as_object().map(|o| o.len()), Some(4), "the conversation and the line, no more: {n}");
    assert_eq!(refusal_told("message", "muted_error").0, "im.noticeMuted");
    assert_eq!(refusal_told(" Message ", " MUTED ").0, "im.noticeMuted");
    let (key, n) = refusal_told("message", "generic");
    assert_eq!(key, "im.noticeNotDelivered");
    assert_eq!(n["text"], "A message you sent here may not have been delivered.");
    assert_eq!(refusal_told("message", "").0, "im.noticeNotDelivered");
    assert_eq!(refusal_told("message_session_event", "session_does_not_exist_error").0, "im.noticeNotDelivered");

    // A moderator's switch.
    for error in ["no_ability", "no_ability_error", "not_a_mod_error", "insufficient_perms_error", " Not_A_Mod_Error "] {
        let (key, n) = refusal_told("mute", error);
        assert_eq!(key, "im.noticeModerationRefused", "{error:?}");
        assert_eq!(n["text"], "Moderation failed: you do not have that ability here.");
    }
    let (key, n) = refusal_told("mute", "generic_request_error");
    assert_eq!(key, "im.noticeModerationFailed");
    assert_eq!(n["text"], "Moderation failed.");
    assert_eq!(refusal_told("mute", "").0, "im.noticeModerationFailed");
    // The reason belongs to what was asked: a switch does not fail for
    // being muted, and a line is not held back for want of an ability.
    assert_eq!(refusal_told("mute", "muted").0, "im.noticeModerationFailed");
    assert_eq!(refusal_told("message", "no_ability").0, "im.noticeNotDelivered");

    // Anything else is told by the grid's own two ids.
    let (key, n) = refusal_told("add", "generic");
    assert_eq!(key, "im.noticeProblem");
    assert_eq!(n["textArgs"], json!({ "event": "add", "error": "generic" }));
    assert_eq!(n["text"], "The grid reported a problem in this chat (add: generic).");
    let (key, n) = refusal_told("{error}<b>\n", "");
    assert_eq!(key, "im.noticeProblem");
    assert_eq!(n["textArgs"], json!({ "event": "errorb", "error": "?" }));
    assert_eq!(n["text"], "The grid reported a problem in this chat (errorb: ?).");
}

#[test]
fn eq_session_event_reply_is_silent_unless_something_was_refused() {
    let told = |body: Value| {
        let mut st = me_state();
        let a = route_eq(&mut st, "ChatterBoxSessionEventReply", &body);
        assert_eq!(a.len(), session_notices(&a).len(), "nothing but the notice: {body}");
        !a.is_empty()
    };
    // It went through: nothing to say, whatever else the reply holds.
    assert!(!told(json!({ "session_id": BUSY_GROUP, "event": "message", "success": true })));
    assert!(!told(json!({ "session_id": BUSY_GROUP, "event": "message", "error": "generic", "success": true })));
    assert!(!told(json!({ "session_id": BUSY_GROUP, "event": "mute", "error": "muted", "success": 1 })));
    assert!(!told(json!({ "session_id": BUSY_GROUP, "event": "mute", "error": "muted", "success": "true" })));
    // Refused, with a reason or without.
    assert!(told(json!({ "session_id": BUSY_GROUP, "event": "message", "error": "generic", "success": false })));
    assert!(told(json!({ "session_id": BUSY_GROUP, "event": "message", "success": false })));
    assert!(told(json!({ "session_id": BUSY_GROUP, "event": "message", "error": "muted", "success": 0 })));
    // No word on success: a named error is a refusal, none is not.
    assert!(told(json!({ "session_id": BUSY_GROUP, "event": "message", "error": "muted" })));
    assert!(told(json!({ "session_id": BUSY_GROUP, "event": "message", "error": "muted", "success": null })));
    assert!(!told(json!({ "session_id": BUSY_GROUP, "event": "message" })));
    assert!(!told(json!({ "session_id": BUSY_GROUP, "event": "message", "error": "  ", "success": null })));
    // No conversation named: nowhere to say it.
    assert!(!told(json!({ "event": "message", "error": "muted", "success": false })));
    assert!(!told(json!({ "session_id": "", "event": "message", "error": "muted", "success": false })));
    assert!(told(json!({ "sessionId": BUSY_GROUP, "event": "message", "error": "muted", "success": false })));

    // A chat the user closed is no place to say anything, and nothing is
    // kept of it: opened again, its next refusal is told.
    let mut st = closed_group_state();
    let body = session_event_reply(CLOSED_GROUP, "message", "muted");
    assert!(route_eq(&mut st, "ChatterBoxSessionEventReply", &body).is_empty());
    assert_eq!(session_notices(&route_eq(&mut st, "ChatterBoxSessionEventReply", &session_event_reply(BUSY_GROUP, "message", "muted"))).len(), 1);
    st.set_closed_chats(normalize_closed_chats(Vec::<String>::new()));
    assert_eq!(session_notices(&route_eq(&mut st, "ChatterBoxSessionEventReply", &body)).len(), 1);
}

#[test]
fn eq_session_event_reply_says_a_refusal_of_one_kind_once_at_a_time() {
    let mut st = me_state();
    let muted = session_event_reply(BUSY_GROUP, "message", "muted");
    let count = |st: &mut SessionState, body: &Value| session_notices(&route_eq(st, "ChatterBoxSessionEventReply", body)).len();
    assert_eq!(count(&mut st, &muted), 1);
    // The event queue repeating itself, and the next lines of a burst.
    assert_eq!(count(&mut st, &muted), 0);
    st.now_ms = 3000;
    assert_eq!(count(&mut st, &muted), 0);
    // Another reason, another thing asked, another conversation: each
    // is its own news.
    assert_eq!(count(&mut st, &session_event_reply(BUSY_GROUP, "message", "generic")), 1);
    assert_eq!(count(&mut st, &session_event_reply(BUSY_GROUP, "mute", "muted")), 1);
    assert_eq!(count(&mut st, &session_event_reply(CLOSED_GROUP, "message", "muted")), 1);
    // A reply that went through neither tells nor counts.
    st.now_ms = 4000;
    assert_eq!(count(&mut st, &json!({ "session_id": BUSY_GROUP, "event": "message", "error": "muted", "success": true })), 0);
    // The window runs from the notice that was shown, not from the last
    // one swallowed: somebody who keeps writing is told again.
    st.now_ms = 5999;
    assert_eq!(count(&mut st, &muted), 0);
    st.now_ms = 6000;
    assert_eq!(count(&mut st, &muted), 1);
    st.now_ms = 6001;
    assert_eq!(count(&mut st, &muted), 0);
}

#[test]
fn shown_id_keeps_what_is_fit_to_stand_in_a_line() {
    assert_eq!(shown_id("no_ability-2 x"), "no_ability-2 x");
    assert_eq!(shown_id("  generic\n"), "generic");
    assert_eq!(shown_id("<b>bold</b>"), "bboldb");
    // A placeholder of the line itself must not come through as one.
    assert_eq!(shown_id("{error}"), "error");
    assert_eq!(shown_id("za\u{17c}\u{f3}\u{142}\u{107}"), "za");
    assert_eq!(shown_id(""), "?");
    assert_eq!(shown_id(" \t "), "?");
    assert_eq!(shown_id("{}%$"), "?");
    assert_eq!(shown_id(&"x".repeat(80)), "x".repeat(32));
    assert_eq!(shown_id(&format!("{} tail", "x".repeat(31))), "x".repeat(31));
}

// A chat the user closed and wants kept closed. The grid has four ways
// back in - the invitation carrying a group's next message, a roster
// delta, a session line over UDP, a call - and none of them opens it.
const CLOSED_GROUP: &str = "99999999-aaaa-bbbb-cccc-000000000001";
const OUR_SESSION: &str = "abababab-0000-0000-0000-000000000001";

fn closed_group_state() -> SessionState {
    let mut st = me_state();
    st.session_uuid = OUR_SESSION.into();
    st.groups.insert(CLOSED_GROUP.into());
    st.groups.insert("44444444-4444-4444-4444-444444444444".into());
    // The interface may hand the id over in any case, padded or not.
    st.set_closed_chats(normalize_closed_chats([format!("  {}\n", CLOSED_GROUP.to_uppercase())]));
    st
}

fn closed_group_invitation(text: &str) -> Value {
    json!({ "instantmessage": { "message_params": {
        "from_id": OTHER, "id": CLOSED_GROUP, "from_name": "Ruth Resident", "message": text,
    } } })
}

/// The IM_SESSION_LEAVE among `actions`, if there is one.
fn leave_of(actions: &[Action]) -> Option<(&Value, bool)> {
    actions.iter().find_map(|a| match a {
        Action::Send { name, blocks, reliable }
            if name == "ImprovedInstantMessage" && blocks["MessageBlock"][0]["Dialog"] == 18 =>
        {
            Some((blocks, *reliable))
        }
        _ => None,
    })
}

#[test]
fn closed_chat_ids_are_normalized() {
    let ids = normalize_closed_chats([
        " 99999999-AAAA-BBBB-CCCC-000000000001 ",
        "99999999-aaaa-bbbb-cccc-000000000001",
        "00000000-0000-0000-0000-000000000000",
        "not an id",
        "",
    ]);
    assert_eq!(ids.len(), 1, "one id, however it was written; nothing else is a session");
    assert!(ids.contains(CLOSED_GROUP));
    assert!(normalize_closed_chats(Vec::<String>::new()).is_empty());

    let st = closed_group_state();
    assert!(st.chat_closed(CLOSED_GROUP));
    assert!(st.chat_closed(&CLOSED_GROUP.to_uppercase()), "the wire's case does not matter");
    assert!(!st.chat_closed("44444444-4444-4444-4444-444444444444"));
    assert!(!st.chat_closed(""));
    assert!(!me_state().chat_closed(CLOSED_GROUP), "nothing is closed until the user closes it");
}

#[test]
fn closed_chat_invitation_is_refused_with_a_leave() {
    let mut st = closed_group_state();
    let a = route_eq(&mut st, "ChatterBoxInvitation", &closed_group_invitation("anyone around?"));
    assert!(emit_of(&a, "im").is_none(), "the line that used to reopen the tab is not shown");
    assert!(
        !a.iter().any(|x| matches!(x, Action::AcceptChatSession { .. })),
        "accepting is what enrolled us again"
    );
    assert!(!a.iter().any(|x| matches!(x, Action::Emit { .. })), "nothing reaches the interface");
    assert_eq!(a.len(), 1, "the leave and nothing else");
    let (blocks, reliable) = leave_of(&a).expect("the grid is told we are out again");
    assert!(reliable);
    assert_eq!(blocks["AgentData"][0]["AgentID"], ME);
    assert_eq!(blocks["AgentData"][0]["SessionID"], OUR_SESSION);
    let mb = &blocks["MessageBlock"][0];
    assert_eq!(mb["ID"], CLOSED_GROUP, "the session being left");
    assert_eq!(mb["ToAgentID"], CLOSED_GROUP);
    assert_eq!(mb["FromGroup"], false);
    assert_eq!(mb["Offline"], 0);
    assert!(!st.im_rosters.contains_key(CLOSED_GROUP));

    // Every later message invites us again, and gets the same answer.
    st.now_ms = 60_000;
    let a = route_eq(&mut st, "ChatterBoxInvitation", &closed_group_invitation("hello?"));
    assert!(emit_of(&a, "im").is_none());
    assert!(leave_of(&a).is_some());

    // A group that was not closed is joined as before.
    let other = json!({ "instantmessage": { "message_params": {
        "from_id": OTHER, "id": "44444444-4444-4444-4444-444444444444",
        "from_name": "Ruth Resident", "message": "hi group",
    } } });
    let a = route_eq(&mut st, "ChatterBoxInvitation", &other);
    assert_eq!(emit_of(&a, "im").expect("im")["session"]["type"], "group");
    assert!(a.iter().any(|x| matches!(x, Action::AcceptChatSession { .. })));
    assert!(leave_of(&a).is_none());
}

#[test]
fn closed_chat_does_not_ring() {
    let mut st = closed_group_state();
    // A group call, with and without a message riding along.
    let mut body = closed_group_invitation("join the call");
    body["voice"] = json!({ "channel_uri": "sip:group@example", "invitation_type": 1 });
    body["session_id"] = json!(CLOSED_GROUP);
    body["from_id"] = json!(OTHER);
    let a = route_eq(&mut st, "ChatterBoxInvitation", &body);
    assert!(emit_of(&a, "voice-call-invite").is_none(), "no ring from a chat that was closed");
    assert!(emit_of(&a, "im").is_none());
    assert!(leave_of(&a).is_some());

    let bare = json!({
        "voice": { "channel_uri": "sip:group@example", "invitation_type": 1 },
        "session_id": CLOSED_GROUP, "from_id": OTHER,
    });
    assert!(route_eq(&mut st, "ChatterBoxInvitation", &bare).is_empty());
}

#[test]
fn closed_chat_keeps_no_roster_and_announces_no_force_close() {
    let mut st = closed_group_state();
    let roster = json!({
        "session_id": CLOSED_GROUP,
        "agent_updates": {
            ME: { "transition": "ENTER", "info": {} },
            OTHER: { "transition": "ENTER", "info": { "is_moderator": true } },
        }
    });
    let a = route_eq(&mut st, "ChatterBoxSessionAgentListUpdates", &roster);
    assert!(a.is_empty(), "a roster event would open the tab again");
    assert!(!st.im_rosters.contains_key(CLOSED_GROUP));

    let a = route_eq(&mut st, "ForceCloseChatterBoxSession", &json!({ "session_id": CLOSED_GROUP, "reason": "removed" }));
    assert!(a.is_empty(), "there is no open chat to close, and nothing to announce");
}

#[test]
fn closed_chat_drops_session_lines_over_udp() {
    let mut st = closed_group_state();
    let pkt = im_packet(17, OTHER, "00000000-0000-0000-0000-000000000000", true,
        CLOSED_GROUP, "still talking", "Explorers");
    let a = route(&mut st, &pkt);
    assert!(emit_of(&a, "im").is_none());
    let (blocks, _) = leave_of(&a).expect("a line got through, so the grid still has us in");
    assert_eq!(blocks["MessageBlock"][0]["ID"], CLOSED_GROUP);

    // The same resident's private message is another conversation altogether.
    let p2p = im_packet(0, OTHER, ME, false, "00000000-0000-0000-0000-000000000000", "psst", "");
    let a = route(&mut st, &p2p);
    assert_eq!(emit_of(&a, "im").expect("the private IM arrives")["message"]["text"], "psst");
    assert!(leave_of(&a).is_none());
}

#[test]
fn reopened_chat_is_joined_again() {
    let mut st = closed_group_state();
    assert!(emit_of(&route_eq(&mut st, "ChatterBoxInvitation", &closed_group_invitation("one")), "im").is_none());

    // The user opens the chat from the group: the id leaves the set before
    // the session is started, so its replies are no longer turned away.
    st.set_closed_chats(HashSet::new());
    st.now_ms = 5000;
    let a = route_eq(&mut st, "ChatterBoxInvitation", &closed_group_invitation("two"));
    let p = emit_of(&a, "im").expect("the chat is live again");
    assert_eq!(p["sessionId"], CLOSED_GROUP);
    assert_eq!(p["session"]["type"], "group");
    assert!(a.iter().any(|x| matches!(x, Action::AcceptChatSession { .. })));
    assert!(leave_of(&a).is_none());

    let roster = route_eq(&mut st, "ChatterBoxSessionAgentListUpdates", &json!({
        "session_id": CLOSED_GROUP,
        "agent_updates": { OTHER: { "transition": "ENTER", "info": {} } }
    }));
    assert!(emit_of(&roster, "im-roster").is_some(), "the roster is back too");

    st.now_ms = 9000;
    let pkt = im_packet(17, OTHER, "00000000-0000-0000-0000-000000000000", true,
        CLOSED_GROUP, "three", "Explorers");
    assert_eq!(emit_of(&route(&mut st, &pkt), "im").expect("im")["message"]["text"], "three");
}

#[test]
fn closing_a_chat_drops_the_roster_it_had() {
    let mut st = me_state();
    st.groups.insert(CLOSED_GROUP.into());
    route_eq(&mut st, "ChatterBoxSessionAgentListUpdates", &json!({
        "session_id": CLOSED_GROUP,
        "agent_updates": { OTHER: { "transition": "ENTER", "info": {} } }
    }));
    assert!(st.im_rosters.contains_key(CLOSED_GROUP));
    st.set_closed_chats(normalize_closed_chats([CLOSED_GROUP]));
    assert!(!st.im_rosters.contains_key(CLOSED_GROUP), "a reopened chat starts from a clean roster");
    assert!(st.chat_closed(CLOSED_GROUP));
}

#[test]
fn leaving_a_chat_names_the_session_in_both_fields() {
    let action = leave_chat_session(ME, OUR_SESSION, CLOSED_GROUP);
    let Action::Send { name, blocks, reliable } = action else { panic!("a packet to send") };
    assert_eq!(name, "ImprovedInstantMessage");
    assert!(reliable, "a lost leave would leave us enrolled");
    let mb = &blocks["MessageBlock"][0];
    assert_eq!(mb["Dialog"], 18);
    assert_eq!(mb["ID"], CLOSED_GROUP);
    assert_eq!(mb["ToAgentID"], CLOSED_GROUP);
    // Variable fields carry their terminator and nothing else.
    for field in ["FromAgentName", "Message", "BinaryBucket"] {
        assert_eq!(B64.decode(mb[field].as_str().unwrap()).unwrap(), vec![0u8], "{field}");
    }
}

#[test]
fn eq_teleport_finish_retargets_and_refreshes_caps() {
    let mut st = me_state();
    st.sim_ip = "54.71.12.247".into();
    st.sim_port = 13000;
    st.circuit_code = 42;
    // The real EventQueue body shape, taken from a live log: SimIP is a 4-byte
    // array, SimPort a number, and SeedCapability a native string.
    let body = json!({ "Info": [{
        "SimIP": [34, 220, 14, 80], "SimPort": 13003,
        "SeedCapability": "https://simhost-x.agni.secondlife.io:12043/cap/abc",
    }] });
    let a = route_eq(&mut st, "TeleportFinish", &body);
    assert!(a.iter().any(|x| matches!(x,
        Action::Retarget { sim_ip, sim_port, circuit_code, .. }
        if sim_ip == "34.220.14.80" && *sim_port == 13003 && *circuit_code == 42)),
        "expected a Retarget to the new sim");
    assert!(a.iter().any(|x| matches!(x,
        Action::RefreshCaps { seed_url, sim_ip }
        if seed_url.ends_with("/cap/abc") && sim_ip == "34.220.14.80")),
        "expected a RefreshCaps for the new region");
    assert_eq!(st.sim_ip, "34.220.14.80");
    assert_eq!(st.sim_port, 13003);
    let fin = emit_of(&a, "teleport-finish").unwrap();
    assert_eq!(fin["simIp"], "34.220.14.80");
    assert_eq!(fin["simPort"], 13003);
    assert_eq!(fin["url"], "https://simhost-x.agni.secondlife.io:12043/cap/abc");
}

// The old region's objects were only cleared when the body carried a
// RegionHandle; without one they haunted the nearby list in the new region.
#[test]
fn eq_teleport_finish_without_region_handle_still_clears_the_old_region() {
    let mut st = me_state();
    st.objects.upsert(crate::bridge::objects::ObjectRow { local_id: 7, ..Default::default() });
    st.neighbour_sims.insert("10.0.0.1:13000".into(), (1000, 1000));
    let body = json!({ "Info": [{
        "SimIP": [34, 220, 14, 80], "SimPort": 13003,
        "SeedCapability": "https://simhost-x.agni.secondlife.io:12043/cap/abc",
    }] });
    let a = route_eq(&mut st, "TeleportFinish", &body);
    assert!(emit_of(&a, "teleport-finish").is_some());
    assert!(st.objects.is_empty(), "the old region's objects are gone");
    assert!(st.neighbour_sims.is_empty(), "and so are its neighbours");
}

#[test]
fn eq_display_name_update_replaces_the_cached_name() {
    const RUTH: &str = "33333333-3333-3333-3333-333333333333";
    let mut st = me_state();
    st.set_name(RUTH, "Ruthie");
    let body = json!({
        "agent_id": RUTH,
        "old_display_name": "Ruthie",
        "agent": {
            "id": RUTH, "username": "ruth.resident", "display_name": "Ruth the Second",
            "is_display_name_default": false, "legacy_first_name": "Ruth", "legacy_last_name": "Resident",
        },
    });
    let a = route_eq(&mut st, "DisplayNameUpdate", &body);
    let names = emit_of(&a, "names-updated").expect("the interface hears about the new name");
    assert_eq!(names["names"][0]["id"], RUTH);
    assert_eq!(names["names"][0]["name"], "Ruth the Second");
    assert_eq!(names["names"][0]["displayName"], "Ruth the Second");
    assert_eq!(names["names"][0]["userName"], "ruth.resident");
    assert_eq!(st.cached_name(RUTH), Some("Ruth the Second"));

    // Back to no display name: the account name is what is shown again.
    let reset = json!({
        "agent_id": RUTH,
        "agent": {
            "id": RUTH, "username": "ruth.resident", "display_name": "ruth.resident",
            "is_display_name_default": true, "legacy_first_name": "Ruth", "legacy_last_name": "Resident",
        },
    });
    let a = route_eq(&mut st, "DisplayNameUpdate", &reset);
    let names = emit_of(&a, "names-updated").expect("a reset is a change too");
    assert_eq!(names["names"][0]["name"], "ruth.resident");
    assert_eq!(names["names"][0]["displayName"], "");
    assert_eq!(st.cached_name(RUTH), Some("ruth.resident"));

    // The same news twice is news once.
    assert!(emit_of(&route_eq(&mut st, "DisplayNameUpdate", &reset), "names-updated").is_none());
}

#[test]
fn eq_display_name_update_without_a_usable_record_changes_nothing() {
    const RUTH: &str = "33333333-3333-3333-3333-333333333333";
    let mut st = me_state();
    st.set_name(RUTH, "Ruthie");
    for body in [
        json!({ "agent_id": RUTH }),
        json!({ "agent_id": RUTH, "agent": "Ruth" }),
        json!({ "agent_id": RUTH, "agent": {} }),
        json!({ "agent": { "username": "ruth.resident", "display_name": "Nobody" } }),
        json!({ "agent_id": "00000000-0000-0000-0000-000000000000", "agent": { "username": "x.resident" } }),
        Value::Null,
    ] {
        assert!(route_eq(&mut st, "DisplayNameUpdate", &body).is_empty(), "nothing for {body}");
    }
    assert_eq!(st.cached_name(RUTH), Some("Ruthie"));
}

#[test]
fn eq_display_name_update_frees_a_radar_line_held_for_the_name() {
    const BOB: &str = "bbbbbbbb-0000-0000-0000-000000000002";
    let mut st = SessionState { agent_id: "me".into(), now_ms: 1000, ..Default::default() };
    route(&mut st, &coarse_sweep(&[])); // the first sweep only records
    st.now_ms = 2000;
    assert!(radar_lines(&route(&mut st, &coarse_sweep(&[(BOB, 148, 128)]))).is_empty(), "no name, no line yet");
    assert_eq!(st.radar_pending.len(), 1);
    // No usable agent_id beside the record: the record's own id serves.
    st.now_ms = 2500;
    let body = json!({
        "agent_id": Value::Null,
        "agent": { "id": BOB, "username": "bob.builder", "display_name": "Bob", "is_display_name_default": false },
    });
    let a = route_eq(&mut st, "DisplayNameUpdate", &body);
    assert_eq!(emit_of(&a, "names-updated").expect("the name is news")["names"][0]["id"], BOB);
    let lines = radar_lines(&a);
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["fromId"], BOB);
    assert_eq!(lines[0]["fromName"], "Bob");
    assert_eq!(lines[0]["timestamp"], 2000, "dated with the arrival");
    assert!(st.radar_pending.is_empty());
    assert!(now_known_as_lines(&a).is_empty(), "a name heard for the first time replaces none");
}

fn now_known_as_lines(actions: &[Action]) -> Vec<&Value> {
    actions
        .iter()
        .filter_map(|a| match a {
            Action::Emit { event, payload } if event == "chat" && payload["textKey"] == "chat.nowKnownAs" => Some(payload),
            _ => None,
        })
        .collect()
}

#[test]
fn eq_display_name_update_is_told_in_nearby_chat() {
    const RUTH: &str = "33333333-3333-3333-3333-333333333333";
    let mut st = me_state();
    st.set_name(RUTH, "Ruthie");
    let body = json!({
        "agent_id": RUTH,
        "old_display_name": "Ruthie",
        "agent": {
            "id": RUTH, "username": "ruth.resident", "display_name": "Ruth the Second",
            "is_display_name_default": false, "legacy_first_name": "Ruth", "legacy_last_name": "Resident",
        },
    });
    let a = route_eq(&mut st, "DisplayNameUpdate", &body);
    let lines = now_known_as_lines(&a);
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["text"], "Ruthie (ruth.resident) is now known as Ruth the Second.");
    assert_eq!(lines[0]["textArgs"], json!({ "oldName": "Ruthie (ruth.resident)", "newName": "Ruth the Second" }));
    assert_eq!(lines[0]["source"], "system", "a system line: kept out of the logs and the unread count");
    assert!(lines[0].get("kind").is_none());
    // The interface learns the new name before it reads the line.
    let at = |event: &str| {
        a.iter().position(|x| matches!(x, Action::Emit { event: e, .. } if e == event)).expect(event)
    };
    assert!(at("names-updated") < at("chat"));

    // The event queue repeats what was not acknowledged: told once.
    assert!(now_known_as_lines(&route_eq(&mut st, "DisplayNameUpdate", &body)).is_empty());

    // Back to no display name, and the grid sent no old one: the name
    // shown so far serves, and the account name is not said twice.
    let reset = json!({
        "agent_id": RUTH,
        "agent": { "id": RUTH, "username": "ruth.resident", "display_name": "ruth.resident", "is_display_name_default": true },
    });
    let a = route_eq(&mut st, "DisplayNameUpdate", &reset);
    let lines = now_known_as_lines(&a);
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["text"], "Ruth the Second is now known as ruth.resident.");
}

#[test]
fn eq_display_name_update_stays_out_of_chat_without_a_change_to_tell() {
    const RUTH: &str = "33333333-3333-3333-3333-333333333333";
    let record = json!({ "id": RUTH, "username": "ruth.resident", "display_name": "Ruth the Second", "is_display_name_default": false });

    // Nobody here knew another name, and the grid named none.
    let mut st = me_state();
    let a = route_eq(&mut st, "DisplayNameUpdate", &json!({ "agent_id": RUTH, "old_display_name": "  ", "agent": record }));
    assert!(emit_of(&a, "names-updated").is_some(), "the name itself is still news");
    assert!(now_known_as_lines(&a).is_empty());

    // The old name the grid sends is the new one.
    let mut st = me_state();
    st.set_name(RUTH, "ruth.resident");
    let a = route_eq(&mut st, "DisplayNameUpdate", &json!({ "agent_id": RUTH, "old_display_name": "Ruth the Second", "agent": record }));
    assert!(emit_of(&a, "names-updated").is_some());
    assert!(now_known_as_lines(&a).is_empty());

    // Somebody blocked: the name changes in the lists, chat stays quiet.
    let mut st = me_state();
    st.set_name(RUTH, "Ruthie");
    st.muted.insert(RUTH.into(), 0);
    let a = route_eq(&mut st, "DisplayNameUpdate", &json!({ "agent_id": RUTH, "old_display_name": "Ruthie", "agent": record }));
    assert!(emit_of(&a, "names-updated").is_some());
    assert!(now_known_as_lines(&a).is_empty());
    assert!(emit_of(&a, "chat").is_none());
}

#[test]
fn now_known_as_line_names_the_account_only_where_it_adds_something() {
    let text = |old: &str, user: &str, new: &str| {
        now_known_as_line(old, user, new).and_then(|a| match a {
            Action::Emit { payload, .. } => payload["text"].as_str().map(str::to_string),
            _ => None,
        })
    };
    assert_eq!(text("Ruthie", "ruth.resident", "Ruth II").as_deref(), Some("Ruthie (ruth.resident) is now known as Ruth II."));
    assert_eq!(text("Ruth.Resident", "ruth.resident", "Ruthie").as_deref(), Some("Ruth.Resident is now known as Ruthie."));
    assert_eq!(text("Ruthie", "ruth.resident", "ruth.resident").as_deref(), Some("Ruthie is now known as ruth.resident."));
    assert_eq!(text("Ruthie", "", "Ruth II").as_deref(), Some("Ruthie is now known as Ruth II."));
    assert_eq!(text(" Ruthie ", " ", " Ruth II ").as_deref(), Some("Ruthie is now known as Ruth II."));
    // A change of case alone is a change.
    assert_eq!(text("ruthie", "ruth.resident", "Ruthie").as_deref(), Some("ruthie (ruth.resident) is now known as Ruthie."));
    for (old, new) in [("", "Ruth II"), ("  ", "Ruth II"), ("Ruthie", ""), ("Ruthie", "Ruthie"), ("Ruthie", " Ruthie ")] {
        assert!(text(old, "ruth.resident", new).is_none(), "no line for {old:?} -> {new:?}");
    }
}

#[test]
fn eq_parcel_properties_parses_llsd() {
    let mut st = me_state();
    // Trimmed down from a real EventQueue ParcelProperties body.
    let body = json!({
        "ParcelData": [{
            "RequestResult": 0, "LocalID": 2, "Area": 9216, "MaxPrims": 2812,
            "OwnerPrims": 0, "GroupPrims": 46, "OtherPrims": 0, "SelectedPrims": 0,
            "ParcelPrimBonus": 1.5, "IsGroupOwned": true,
            "OwnerID": "8ca577e3-90e1-8865-db50-593b96c1a3ec",
            "GroupID": "8ca577e3-90e1-8865-db50-593b96c1a3ec",
            "Name": "Sandbox Mall", "Desc": "A sandbox.",
            "MusicURL": "http://example/stream.mp3",
            "ParcelFlags": [166, 36, 144, 75],
            "PassPrice": 10, "PassHours": 10.0, "Category": 7, "LandingType": 1,
            "SnapshotID": "00000000-0000-0000-0000-000000000000",
            "UserLocation": [128.0, 128.0, 25.0], "UserLookAt": [1.0, 0.0, 0.0]
        }]
    });
    let a = route_eq(&mut st, "ParcelProperties", &body);
    let p = emit_of(&a, "parcel").expect("parcel event");
    assert_eq!(p["name"], "Sandbox Mall");
    assert_eq!(p["area"], 9216);
    assert_eq!(p["musicUrl"], "http://example/stream.mp3");
    assert_eq!(p["primsUsed"], 46);
    assert_eq!(p["primsTotal"], (2812.0 * 1.5_f64).round() as i64);
    assert_eq!(p["isGroupOwned"], true);
    // ParcelFlags 0xA624904B (big-endian): build + scripts + fly + voice + search,
    // with the DAMAGE bit clear.
    assert_eq!(p["allowBuild"], true);
    assert_eq!(p["allowFly"], true);
    assert_eq!(p["allowVoice"], true);
    assert_eq!(p["showInSearch"], true);
    assert_eq!(p["safeEnvironment"], true);
}

#[test]
fn roster_merges_deltas_keeps_moderator_and_detects_group() {
    let mut st = me_state();
    st.groups.insert("gggggggg-0000-0000-0000-000000000001".into());
    // First delta: two members, and self is a moderator.
    route_eq(&mut st, "ChatterBoxSessionAgentListUpdates", &json!({
        "session_id": "gggggggg-0000-0000-0000-000000000001",
        "agent_updates": {
            ME: { "transition": "ENTER", "info": { "is_moderator": true } },
            OTHER: { "transition": "ENTER", "info": { "is_moderator": false, "mutes": { "text": 1 } } },
        }
    }));
    // Second delta: a single new joiner - it must NOT wipe out the first two.
    let r2 = route_eq(&mut st, "ChatterBoxSessionAgentListUpdates", &json!({
        "session_id": "gggggggg-0000-0000-0000-000000000001",
        "agent_updates": { "cccccccc-0000-0000-0000-000000000003": { "transition": "ENTER", "info": {} } }
    }));
    let r = emit_of(&r2, "im-roster").unwrap();
    assert_eq!(r["type"], "group"); // the session id is a joined group
    assert_eq!(r["moderator"], true); // the self moderator flag persists across deltas
    assert_eq!(r["participants"].as_array().unwrap().len(), 3);
    // OTHER's text-mute, sent as int 1, survives.
    let other = r["participants"].as_array().unwrap().iter().find(|p| p["id"] == OTHER).unwrap();
    assert_eq!(other["muted"], true);
    // A LEAVE removes only that one participant.
    let r3 = route_eq(&mut st, "ChatterBoxSessionAgentListUpdates", &json!({
        "session_id": "gggggggg-0000-0000-0000-000000000001",
        "agent_updates": { OTHER: { "transition": "LEAVE" } }
    }));
    let r = emit_of(&r3, "im-roster").unwrap();
    assert_eq!(r["participants"].as_array().unwrap().len(), 2);
}

#[test]
fn roster_partial_delta_preserves_omitted_fields() {
    let mut st = me_state();
    let sid = "ffffffff-0000-0000-0000-000000000001";
    // Self is a moderator, and a peer is a plain member.
    route_eq(&mut st, "ChatterBoxSessionAgentListUpdates", &json!({
        "session_id": sid,
        "agent_updates": {
            ME: { "transition": "ENTER", "info": { "is_moderator": true } },
            OTHER: { "transition": "ENTER", "info": { "is_moderator": false } },
        }
    }));
    // A later delta that mutes OTHER carries ONLY mutes (no is_moderator), so it
    // must not reset anyone's moderator flag, the local user's included.
    let r = route_eq(&mut st, "ChatterBoxSessionAgentListUpdates", &json!({
        "session_id": sid,
        "agent_updates": { OTHER: { "info": { "mutes": { "text": true } } } }
    }));
    let e = emit_of(&r, "im-roster").unwrap();
    assert_eq!(e["moderator"], true, "self moderator must persist");
    let other = e["participants"].as_array().unwrap().iter().find(|p| p["id"] == OTHER).unwrap();
    assert_eq!(other["muted"], true);
}

#[test]
fn a_word_about_someone_not_in_the_chat_adds_nobody() {
    let mut st = me_state();
    let sid = "ffffffff-0000-0000-0000-000000000002";
    let gone = "cccccccc-0000-0000-0000-000000000003";
    let stranger = "dddddddd-0000-0000-0000-000000000004";
    let ids = |actions: &[Action]| -> Vec<String> {
        let mut ids: Vec<String> = emit_of(actions, "im-roster").expect("roster")["participants"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["id"].as_str().unwrap().to_string())
            .collect();
        ids.sort();
        ids
    };
    let mut both = vec![ME.to_string(), OTHER.to_string()];
    both.sort();
    route_eq(&mut st, "ChatterBoxSessionAgentListUpdates", &json!({
        "session_id": sid,
        "agent_updates": {
            ME: { "transition": "ENTER", "info": {} },
            OTHER: { "transition": "ENTER", "info": {} },
            gone: { "transition": "ENTER", "info": {} },
        }
    }));
    route_eq(&mut st, "ChatterBoxSessionAgentListUpdates", &json!({
        "session_id": sid, "agent_updates": { gone: { "transition": "LEAVE" } }
    }));
    // A moderator's mute landing after its target left, a transition
    // nobody knows, and a word about someone who never came: nobody joins.
    let r = route_eq(&mut st, "ChatterBoxSessionAgentListUpdates", &json!({
        "session_id": sid,
        "agent_updates": {
            gone: { "info": { "mutes": { "text": true } } },
            stranger: { "transition": "PEEK", "info": { "is_moderator": true } },
        }
    }));
    assert_eq!(ids(&r), both);
    // ENTER brings one in, in the map form and as the bare word.
    let r = route_eq(&mut st, "ChatterBoxSessionAgentListUpdates", &json!({
        "session_id": sid, "updates": { gone: "ENTER" }
    }));
    assert_eq!(ids(&r).len(), 3);
    let r = route_eq(&mut st, "ChatterBoxSessionAgentListUpdates", &json!({
        "session_id": sid, "agent_updates": { stranger: { "transition": "ENTER", "info": {} } }
    }));
    assert_eq!(ids(&r).len(), 4);
}

#[test]
fn script_dialog_textbox_token_becomes_input() {
    let mut st = me_state();
    let pkt = json!({
        "name": "ScriptDialog",
        "blocks": {
            "Data": [{
                "ObjectID": "dddddddd-0000-0000-0000-000000000001", "FirstName": "", "LastName": "",
                "ObjectName": B64.encode(b"Box\0"), "Message": B64.encode(b"Type something\0"),
                "ChatChannel": -42, "ImageID": "00000000-0000-0000-0000-000000000000",
            }],
            "Buttons": [{ "ButtonLabel": B64.encode(b"!!llTextBox!!\0") }],
            "OwnerData": [{ "OwnerID": "00000000-0000-0000-0000-000000000000" }],
        }
    });
    let a = route(&mut st, &pkt);
    let e = emit_of(&a, "event").unwrap();
    assert_eq!(e["dialog"]["isTextBox"], true);
    assert_eq!(e["dialog"]["buttons"].as_array().unwrap().len(), 0);
}

#[test]
fn avatar_properties_reply_maps_profile_and_flags() {
    let mut st = SessionState::default();
    let pkt = json!({
        "name": "AvatarPropertiesReply",
        "blocks": {
            "AgentData": [{ "AgentID": "me", "AvatarID": "av1" }],
            "PropertiesData": [{
                "ImageID": "img", "FLImageID": "fl", "PartnerID": "00000000-0000-0000-0000-000000000000",
                "AboutText": B64.encode(b"hi\0"), "FLAboutText": B64.encode(b"\0"),
                "BornOn": B64.encode(b"2020-01-01\0"), "ProfileURL": B64.encode(b"\0"),
                "CharterMember": B64.encode(b"\0"), "Flags": 0x1 | 0x10,
            }]
        }
    });
    let a = route(&mut st, &pkt);
    let p = emit_of(&a, "avatar-profile").unwrap();
    assert_eq!(p["avatarId"], "av1");
    assert_eq!(p["about"], "hi");
    assert_eq!(p["flags"]["allowPublish"], true);
    assert_eq!(p["flags"]["online"], true);
    assert_eq!(p["online"], true);
    assert_eq!(p["flags"]["transacted"], false);
    // A clear online bit is not "offline": nothing is claimed either way.
    let mut pkt2 = pkt.clone();
    pkt2["blocks"]["PropertiesData"][0]["Flags"] = json!(0x1);
    let a = route(&mut st, &pkt2);
    let p = emit_of(&a, "avatar-profile").unwrap();
    assert!(p.get("online").is_none());
    assert!(p["flags"].get("online").is_none());
}

#[test]
fn parcel_info_picks_classifieds() {
    let mut st = SessionState::default();
    let info = route(&mut st, &json!({
        "name": "ParcelInfoReply",
        "blocks": { "AgentData": [{ "AgentID": "me" }], "Data": [{
            "ParcelID": "pc1", "OwnerID": "o1", "Name": B64.encode(b"Plot\0"), "Desc": B64.encode(b"d\0"),
            "ActualArea": 512, "BillableArea": 512, "Flags": 0, "GlobalX": 256000.0, "GlobalY": 257024.0, "GlobalZ": 25.0,
            "SimName": B64.encode(b"Natoma\0"), "SnapshotID": "00000000-0000-0000-0000-000000000000", "Dwell": 3.0, "SalePrice": 0, "AuctionID": 0
        }] }
    }));
    let pi = emit_of(&info, "parcel-info").unwrap();
    assert_eq!(pi["parcelId"], "pc1");
    assert_eq!(pi["area"], 512);
    assert_eq!(pi["simName"], "Natoma");

    let picks = route(&mut st, &json!({
        "name": "AvatarPicksReply",
        "blocks": { "AgentData": [{ "AgentID": "me", "TargetID": "av1" }],
            "Data": [{ "PickID": "pk1", "PickName": B64.encode(b"My Spot\0") }] }
    }));
    let pk = emit_of(&picks, "avatar-picks").unwrap();
    assert_eq!(pk["avatarId"], "av1");
    assert_eq!(pk["picks"][0]["name"], "My Spot");
}

#[test]
fn group_profile_reply_maps_fields() {
    let mut st = SessionState::default();
    let pkt = json!({
        "name": "GroupProfileReply",
        "blocks": { "GroupData": [{
            "GroupID": "g0000000-0000-0000-0000-000000000001", "Name": B64.encode(b"Explorers\0"),
            "Charter": B64.encode(b"We explore\0"), "ShowInList": true, "MemberTitle": B64.encode(b"Member\0"),
            "PowersMask": "0", "InsigniaID": "i0000000-0000-0000-0000-000000000001",
            "FounderID": "00000000-0000-0000-0000-000000000000", "MembershipFee": 0, "OpenEnrollment": true,
            "Money": 0, "GroupMembershipCount": 42, "GroupRolesCount": 3, "AllowPublish": false, "MaturePublish": false,
        }] }
    });
    let a = route(&mut st, &pkt);
    let p = emit_of(&a, "group-profile").expect("group-profile");
    assert_eq!(p["name"], "Explorers");
    assert_eq!(p["charter"], "We explore");
    assert_eq!(p["memberCount"], 42);
    assert_eq!(p["openEnrollment"], true);
}

#[test]
fn avatar_groups_and_interests() {
    let mut st = SessionState::default();
    let groups = route(&mut st, &json!({
        "name": "AvatarGroupsReply",
        "blocks": {
            "AgentData": [{ "AgentID": "me", "AvatarID": "av1" }],
            "GroupData": [{ "GroupID": "g1", "GroupName": B64.encode(b"Team\0"), "GroupTitle": B64.encode(b"Lead\0"), "GroupInsigniaID": "x", "GroupPowers": "0", "AcceptNotices": true }],
            "NewGroupData": [{ "ListInProfile": true }],
        }
    }));
    let g = emit_of(&groups, "avatar-groups").unwrap();
    assert_eq!(g["groups"][0]["name"], "Team");
    assert_eq!(g["groups"][0]["listInProfile"], true);

    // WantToMask 0x1|0x4 is Build + Meet; SkillsMask 0x10 is Scripting.
    let interests = route(&mut st, &json!({
        "name": "AvatarInterestsReply",
        "blocks": {
            "AgentData": [{ "AgentID": "me", "AvatarID": "av1" }],
            "PropertiesData": [{ "WantToMask": 5, "WantToText": B64.encode(b"stuff\0"), "SkillsMask": 16, "SkillsText": B64.encode(b"\0"), "LanguagesText": B64.encode(b"en\0") }],
        }
    }));
    let i = emit_of(&interests, "avatar-interests").unwrap();
    // Each label is a keyed line the profile renders in the UI language.
    let texts = |v: &Value| -> Vec<String> {
        v.as_array().unwrap().iter().map(|l| l["text"].as_str().unwrap().to_string()).collect()
    };
    assert_eq!(texts(&i["wantTo"]), vec!["Build", "Meet"]);
    assert_eq!(i["wantTo"][0]["key"], "profile.wantBuild");
    assert_eq!(texts(&i["skills"]), vec!["Scripting"]);
    assert_eq!(i["languagesText"], "en");
}

#[test]
fn dir_places_groups_and_picker() {
    let mut st = SessionState::default();
    let places = route(&mut st, &json!({
        "name": "DirPlacesReply",
        "blocks": { "AgentData": [{ "AgentID": "me" }], "QueryData": [{ "QueryID": "q1" }],
            "QueryReplies": [{ "ParcelID": "p1", "Name": B64.encode(b"Nice Spot\0"), "ForSale": false, "Auction": false, "Dwell": 12.5 }] }
    }));
    let p = emit_of(&places, "dir-places-reply").unwrap();
    assert_eq!(p["queryId"], "q1");
    assert_eq!(p["places"][0]["name"], "Nice Spot");
    assert_eq!(p["places"][0]["dwell"], 12.5);
}

#[test]
fn dir_people_reply_carries_query_and_results() {
    let mut st = SessionState::default();
    let pkt = json!({
        "name": "DirPeopleReply",
        "blocks": {
            "AgentData": [{ "AgentID": "me" }],
            "QueryData": [{ "QueryID": "q1" }],
            "QueryReplies": [
                { "AgentID": "p1", "FirstName": B64.encode(b"Ann\0"), "LastName": B64.encode(b"Lee\0"), "Group": B64.encode(b"\0"), "Online": true, "Reputation": 0 }
            ]
        }
    });
    let a = route(&mut st, &pkt);
    let p = emit_of(&a, "dir-people-reply").unwrap();
    assert_eq!(p["queryId"], "q1");
    assert_eq!(p["people"][0]["firstName"], "Ann");
    assert_eq!(p["people"][0]["name"], "Ann Lee"); // first + last, combined for the search UI
    assert_eq!(p["people"][0]["online"], true);
}

#[test]
fn sim_stats_reports_fps_and_dilation() {
    let mut st = SessionState::default();
    let a = route(&mut st, &json!({
        "name": "SimStats",
        "blocks": {
            "Region": [{ "RegionX": 0, "RegionY": 0, "RegionFlags": 0, "ObjectCapacity": 0 }],
            "Stat": [
                { "StatID": 0, "StatValue": 0.98 },
                { "StatID": 1, "StatValue": 44.6 },
                { "StatID": 2, "StatValue": 45.0 },
            ],
        }
    }));
    let s = emit_of(&a, "stats").unwrap();
    assert_eq!(s["fps"], 45.0); // from StatID 1, rounded
    assert_eq!(s["timeDilation"], 0.98); // from StatID 0
}

#[test]
fn online_offline_notifications_emit_presence() {
    let mut st = SessionState::default();
    let on = route(&mut st, &json!({
        "name": "OnlineNotification",
        "blocks": { "AgentBlock": [{ "AgentID": "b1" }, { "AgentID": "b2" }] }
    }));
    let e = emit_of(&on, "buddy-online").unwrap();
    assert_eq!(e["online"], true);
    assert_eq!(e["ids"], json!(["b1", "b2"]));

    let off = route(&mut st, &json!({
        "name": "OfflineNotification",
        "blocks": { "AgentBlock": [{ "AgentID": "b1" }] }
    }));
    let e = emit_of(&off, "buddy-offline").unwrap();
    assert_eq!(e["online"], false);
    assert_eq!(e["ids"], json!(["b1"]));
}

#[test]
fn crossed_region_requests_caps_refresh() {
    let mut st = SessionState {
        agent_id: "a".into(), session_uuid: "s".into(), circuit_code: 99,
        sim_ip: "1.1.1.1".into(), sim_port: 13000, ..Default::default()
    };
    let a = route_eq(&mut st, "CrossedRegion", &json!({
        "RegionData": [{ "SimIP": [2, 2, 2, 2], "SimPort": 13001, "SeedCapability": "https://new/seed" }],
        "Info": [{ "Position": [10.0, 20.0, 30.0], "LookAt": [1.0, 0.0, 0.0] }],
    }));
    let refresh = a.iter().find_map(|x| match x {
        Action::RefreshCaps { seed_url, .. } => Some(seed_url.clone()),
        _ => None,
    });
    assert_eq!(refresh.as_deref(), Some("https://new/seed"));
}

// A crossing told a second time finds the circuit already on that sim:
// moving it again would start the handshake there afresh.
#[test]
fn a_crossing_told_twice_moves_the_circuit_once() {
    let mut st = SessionState {
        agent_id: "a".into(), session_uuid: "s".into(), circuit_code: 99,
        sim_ip: "1.1.1.1".into(), sim_port: 13000, ..Default::default()
    };
    let crossing = json!({
        "RegionData": [{ "SimIP": [2, 2, 2, 2], "SimPort": 13001, "SeedCapability": "https://new/seed" }],
        "Info": [{ "Position": [10.0, 20.0, 30.0], "LookAt": [1.0, 0.0, 0.0] }],
    });
    let moves = |a: &[Action]| {
        a.iter().filter(|x| matches!(x, Action::Retarget { .. } | Action::RefreshCaps { .. })).count()
    };
    let first = route_eq(&mut st, "CrossedRegion", &crossing);
    assert_eq!(moves(&first), 2, "the circuit moves and the new region's capabilities are asked for");
    let again = route_eq(&mut st, "CrossedRegion", &crossing);
    assert_eq!(moves(&again), 0);
    assert_eq!(emit_of(&again, "position").expect("position")["source"], "crossing");
}

// A neighbour is known in two halves: its announcement says where on the
// grid it lies, and its seed capability follows by itself.
#[test]
fn a_neighbour_that_announced_itself_has_its_voice_capabilities_asked() {
    let announce = |ip: [u8; 4], port: i64, handle: [u8; 8]| {
        json!({ "SimulatorInfo": [{ "Handle": handle, "IP": ip, "Port": port }] })
    };
    const HERE: [u8; 8] = [0, 3, 232, 0, 0, 3, 232, 0];
    const EAST: [u8; 8] = [0, 3, 233, 0, 0, 3, 232, 0];
    const TWO_EAST: [u8; 8] = [0, 3, 234, 0, 0, 3, 232, 0];
    let mut st = SessionState { region_grid_x: 1000, region_grid_y: 1000, ..Default::default() };

    assert!(route_eq(&mut st, "EnableSimulator", &announce([10, 0, 0, 3], 13002, EAST)).is_empty());
    assert_eq!(st.neighbour_sims.get("10.0.0.3:13002"), Some(&(1001, 1000)));
    // The region stood in is no neighbour, nor is one two regions away,
    // nor one that names no address or no port.
    route_eq(&mut st, "EnableSimulator", &announce([10, 0, 0, 4], 13003, HERE));
    route_eq(&mut st, "EnableSimulator", &announce([10, 0, 0, 5], 13004, TWO_EAST));
    route_eq(&mut st, "EnableSimulator", &announce([10, 0, 0, 6], 0, EAST));
    route_eq(&mut st, "EnableSimulator", &json!({ "SimulatorInfo": [{ "Handle": EAST, "Port": 13005 }] }));
    assert_eq!(st.neighbour_sims.len(), 1);

    let a = route_eq(&mut st, "EstablishAgentCommunication", &json!({
        "agent-id": "me", "sim-ip-and-port": "10.0.0.3:13002", "seed-capability": "https://sim.example/cap/east",
    }));
    assert!(matches!(a.as_slice(),
        [Action::NeighbourVoiceCaps { key, grid_x: 1001, grid_y: 1000, seed_url, sim_ip }]
        if key == "10.0.0.3:13002" && seed_url == "https://sim.example/cap/east" && sim_ip == "10.0.0.3"));
    // A seed for a sim that never announced itself is nobody's, and an
    // announcement's other half must name both the sim and the seed.
    assert!(route_eq(&mut st, "EstablishAgentCommunication", &json!({
        "sim-ip-and-port": "10.0.0.9:13000", "seed-capability": "https://sim.example/cap/unknown",
    })).is_empty());
    assert!(route_eq(&mut st, "EstablishAgentCommunication", &json!({ "sim-ip-and-port": "10.0.0.3:13002" })).is_empty());

    // Before the own place on the grid is known, a sim is taken at its word.
    let mut early = SessionState::default();
    route_eq(&mut early, "EnableSimulator", &announce([10, 0, 0, 5], 13004, TWO_EAST));
    assert_eq!(early.neighbour_sims.get("10.0.0.5:13004"), Some(&(1002, 1000)));
}

#[test]
fn teleport_finish_same_sim_no_retarget() {
    let mut st = SessionState { sim_ip: "1.1.1.1".into(), sim_port: 13000, ..Default::default() };
    let body = json!({ "Info": [{ "SimIP": [1, 1, 1, 1], "SimPort": 13000, "SeedCapability": "https://seed/cap" }] });
    let a = route_eq(&mut st, "TeleportFinish", &body);
    assert!(!a.iter().any(|x| matches!(x, Action::Retarget { .. } | Action::RefreshCaps { .. })));
    assert!(emit_of(&a, "teleport-finish").is_some());
}

// A move to another simulator is followed only when it is ours: one that
// names another agent, or a crossing under another session, changes
// nothing at all.
#[test]
fn a_move_to_another_simulator_that_names_somebody_else_is_not_followed() {
    const ME: &str = "0a1b2c3d-1111-2222-3333-444455556666";
    const OTHER: &str = "0a1b2c3d-1111-2222-3333-444455556667";
    const SESSION: &str = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";
    const OTHER_SESSION: &str = "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb";
    const NOBODY: &str = "00000000-0000-0000-0000-000000000000";
    let fresh = || SessionState {
        agent_id: ME.into(), session_uuid: SESSION.into(), circuit_code: 99,
        sim_ip: "1.1.1.1".into(), sim_port: 13000,
        tp_target: Some(json!({ "regionName": "Aurora" })),
        ..Default::default()
    };
    let finish = |agent: &str| {
        json!({ "Info": [{
            "AgentID": agent, "SimIP": [2, 2, 2, 2], "SimPort": 13001, "SeedCapability": "https://seed/cap",
        }] })
    };
    let crossing = |agent: &str, session: &str| {
        json!({
            "AgentData": [{ "AgentID": agent, "SessionID": session }],
            "RegionData": [{ "SimIP": [2, 2, 2, 2], "SimPort": 13001, "SeedCapability": "https://new/seed" }],
            "Info": [{ "Position": [10.0, 20.0, 30.0], "LookAt": [1.0, 0.0, 0.0] }],
        })
    };
    let moved = |a: &[Action]| a.iter().any(|x| matches!(x, Action::Retarget { sim_port: 13001, .. }));

    let mut st = fresh();
    assert!(route_eq(&mut st, "TeleportFinish", &finish(OTHER)).is_empty());
    assert!(route_eq(&mut st, "CrossedRegion", &crossing(OTHER, SESSION)).is_empty());
    assert!(route_eq(&mut st, "CrossedRegion", &crossing(ME, OTHER_SESSION)).is_empty());
    assert_eq!((st.sim_ip.as_str(), st.sim_port), ("1.1.1.1", 13000));
    assert!(st.tp_target.is_some(), "the destination asked for is still waited for");

    // Our own is followed, in whatever letter case its ids come.
    assert!(moved(&route_eq(&mut fresh(), "TeleportFinish", &finish(&ME.to_uppercase()))));
    assert!(moved(&route_eq(&mut fresh(), "CrossedRegion", &crossing(&ME.to_uppercase(), &SESSION.to_uppercase()))));
    // So is one that names nobody: an id of all zeroes or one left out is
    // no other agent.
    assert!(moved(&route_eq(&mut fresh(), "TeleportFinish", &finish(NOBODY))));
    assert!(moved(&route_eq(&mut fresh(), "CrossedRegion", &crossing(NOBODY, NOBODY))));
    assert!(moved(&route_eq(&mut fresh(), "CrossedRegion", &json!({
        "RegionData": [{ "SimIP": [2, 2, 2, 2], "SimPort": 13001, "SeedCapability": "https://new/seed" }],
        "Info": [{ "Position": [10.0, 20.0, 30.0], "LookAt": [1.0, 0.0, 0.0] }],
    }))));
    // And with no id of our own there is nothing to hold one against.
    let mut nameless = SessionState { sim_ip: "1.1.1.1".into(), sim_port: 13000, ..Default::default() };
    assert!(moved(&route_eq(&mut nameless, "TeleportFinish", &finish(OTHER))));
    let mut nameless = SessionState { sim_ip: "1.1.1.1".into(), sim_port: 13000, ..Default::default() };
    assert!(moved(&route_eq(&mut nameless, "CrossedRegion", &crossing(OTHER, OTHER_SESSION))));
}

#[test]
fn movement_complete_emits_position() {
    let mut st = SessionState::default();
    let pkt = json!({
        "name": "AgentMovementComplete",
        "blocks": { "Data": [{ "Position": [10.0, 20.0, 30.0], "LookAt": [1.0, 0.0, 0.0], "RegionHandle": "1", "Timestamp": 0 }] }
    });
    let a = route(&mut st, &pkt);
    let p = emit_of(&a, "position").unwrap();
    assert_eq!(p["source"], "movement");
    assert_eq!(p["position"]["x"], 10.0);
}

#[test]
fn movement_complete_seeds_region_grid_from_handle() {
    // The login region's grid spot comes from nowhere else: the EventQueue
    // only names it on the FIRST teleport/crossing, so radar teleports and
    // map placement in the login region depend on this handle.
    let mut st = SessionState::default();
    let handle = ((1000u64 * 256) << 32) | (2000u64 * 256);
    let pkt = json!({
        "name": "AgentMovementComplete",
        "blocks": { "Data": [{ "Position": [10.0, 20.0, 30.0], "LookAt": [1.0, 0.0, 0.0], "RegionHandle": handle.to_string(), "Timestamp": 0 }] }
    });
    let a = route(&mut st, &pkt);
    assert_eq!(st.region_grid_x, 1000);
    assert_eq!(st.region_grid_y, 2000);
    let p = emit_of(&a, "position").unwrap();
    assert_eq!(p["region"]["gridX"], 1000);
    assert_eq!(p["region"]["gridY"], 2000);
    // Garbage handles must not fake a location (0 is "not yet known").
    assert_eq!(wire_region_grid("1"), None);
    assert_eq!(wire_region_grid(""), None);
    assert_eq!(wire_region_grid("junk"), None);
}

#[test]
fn movement_complete_requests_balance_and_agent_data() {
    // With an agent id set, arriving in-region asks the sim for the L$ balance
    // and the agent data (active group + title). The latter isn't pushed on
    // login, so we need it to show the active-group tag.
    let mut st = SessionState { agent_id: "me".into(), ..Default::default() };
    let pkt = json!({
        "name": "AgentMovementComplete",
        "blocks": { "Data": [{ "Position": [1.0, 2.0, 3.0], "LookAt": [1.0, 0.0, 0.0], "RegionHandle": "1", "Timestamp": 0 }] }
    });
    let a = route(&mut st, &pkt);
    assert!(a.iter().any(|x| matches!(x, Action::Send { name, .. } if name == "MoneyBalanceRequest")));
    assert!(a.iter().any(|x| matches!(x, Action::Send { name, .. } if name == "AgentDataUpdateRequest")));
    // The parcel is requested for where we actually landed, snapped to the
    // sim's 4m grid - not the region centre the login response suggests.
    let parcel_req = a.iter().find_map(|x| match x {
        Action::Send { name, blocks, .. } if name == "ParcelPropertiesRequest" => Some(blocks),
        _ => None,
    }).expect("parcel request");
    assert_eq!(parcel_req["ParcelData"][0]["West"], 0.0);
    assert_eq!(parcel_req["ParcelData"][0]["South"], 0.0);
    assert_eq!(parcel_req["ParcelData"][0]["East"], 4.0);
}

#[test]
fn teleport_failed_benign_vs_real() {
    let mut st = SessionState::default();
    let benign = route(&mut st, &json!({ "name": "TeleportFailed", "blocks": { "Info": [{ "AgentID": "x", "Reason": B64.encode(b"Could not teleport closer to destination\0") }] } }));
    assert!(emit_of(&benign, "teleport-finish").unwrap()["benign"].as_bool().unwrap());
    let real = route(&mut st, &json!({ "name": "TeleportFailed", "blocks": { "Info": [{ "AgentID": "x", "Reason": B64.encode(b"Region full\0") }] } }));
    assert_eq!(emit_of(&real, "teleport-failed").unwrap()["reason"], "Region full");
}

#[test]
fn a_recorded_destination_labels_only_its_own_teleport() {
    let mut st = SessionState { sim_ip: "1.1.1.1".into(), sim_port: 13000, ..Default::default() };
    // A map teleport recorded where we asked to go.
    st.tp_target = Some(json!({ "regionName": "Aurora", "gridX": 1000, "gridY": 2000 }));
    let body = |port: u16| json!({ "Info": [{ "SimIP": [2, 2, 2, 2], "SimPort": port, "SeedCapability": "" }] });
    let a = route_eq(&mut st, "TeleportFinish", &body(13001));
    let fin = emit_of(&a, "teleport-finish").expect("arrival");
    assert_eq!(fin["regionName"], "Aurora", "our own trip carries its name");
    assert!(st.tp_target.is_none(), "the destination is consumed by its arrival");
    // Teleporting HOME next records no target of its own: the previous
    // trip's name must not label the arrival (the map falls back to its
    // own region cache and the handshake supplies the real name).
    let a = route_eq(&mut st, "TeleportFinish", &body(13002));
    let fin = emit_of(&a, "teleport-finish").expect("home arrival");
    assert!(fin.get("regionName").is_none(), "a landmark arrival got a stale name: {fin}");
}

#[test]
fn a_failed_or_local_teleport_drops_the_recorded_destination() {
    let mut st = SessionState::default();
    st.tp_target = Some(json!({ "regionName": "Aurora" }));
    route(&mut st, &json!({ "name": "TeleportFailed", "blocks": { "Info": [{ "AgentID": "x", "Reason": B64.encode(b"Region full\0") }] } }));
    assert!(st.tp_target.is_none(), "a failed trip must not label the next one");
    st.tp_target = Some(json!({ "regionName": "Aurora" }));
    route(&mut st, &json!({ "name": "TeleportLocal", "blocks": { "Info": [{
        "AgentID": "x", "LocationID": 1, "Position": [20.0, 30.0, 40.0],
        "LookAt": [0.0, 0.0, 0.0], "TeleportFlags": 0,
    }] } }));
    assert!(st.tp_target.is_none());
}

#[test]
fn a_teleport_says_with_its_start_and_with_every_note_whether_it_may_be_called_off() {
    let start = |flags: u32| json!({ "name": "TeleportStart", "blocks": { "Info": [{ "TeleportFlags": flags }] } });
    let note = |flags: u32| json!({ "name": "TeleportProgress", "blocks": {
        "AgentData": [{ "AgentID": ME }],
        "Info": [{ "TeleportFlags": flags, "Message": B64.encode(b"resolving\0") }],
    } });
    let mut st = SessionState::default();
    // An ordinary trip is the traveller's to call off.
    assert_eq!(emit_of(&route(&mut st, &start(1 << 4)), "teleport-started").unwrap()["canCancel"], true);
    let a = route(&mut st, &note(1 << 4));
    let said = emit_of(&a, "teleport-progress").unwrap();
    assert_eq!((said["message"].as_str(), said["canCancel"].as_bool()), (Some("resolving"), Some(true)));
    // A summons, or being sent home, is not: the grid marks it with the
    // twelfth bit of its flags. Each note speaks for itself.
    let forced: u32 = (1 << 11) | (1 << 4);
    assert_eq!(emit_of(&route(&mut st, &start(forced)), "teleport-started").unwrap()["canCancel"], false);
    assert_eq!(emit_of(&route(&mut st, &note(forced)), "teleport-progress").unwrap()["canCancel"], false);
    assert_eq!(emit_of(&route(&mut st, &note(0)), "teleport-progress").unwrap()["canCancel"], true);
}

#[test]
fn a_teleport_called_off_says_no_more_until_another_begins_or_it_ends() {
    let start = json!({ "name": "TeleportStart", "blocks": { "Info": [{ "TeleportFlags": 0 }] } });
    let note = json!({ "name": "TeleportProgress", "blocks": {
        "Info": [{ "TeleportFlags": 0, "Message": B64.encode(b"resolving\0") }],
    } });
    let noted = |st: &mut SessionState| emit_of(&route(st, &note), "teleport-progress").is_some();
    let called_off = || {
        let mut st = SessionState { sim_ip: "1.1.1.1".into(), sim_port: 13000, ..Default::default() };
        st.teleport_requested(Some(json!({ "regionName": "Aurora" })));
        st.teleport_cancelled();
        st
    };

    // Called off: the destination recorded for it goes, and the notes the
    // sim still sends for it are not passed on, however many come.
    let mut st = called_off();
    assert!(st.tp_target.is_none());
    assert!(!noted(&mut st) && !noted(&mut st));

    // A start is a trip under way again, and its notes are heard.
    assert!(emit_of(&route(&mut st, &start), "teleport-started").is_some());
    assert!(noted(&mut st));

    // So are those of a trip asked for anew.
    let mut st = called_off();
    st.teleport_requested(None);
    assert!(noted(&mut st));

    // A trip the sim says has failed is over, by either road it says so.
    let mut st = called_off();
    route(&mut st, &json!({ "name": "TeleportFailed", "blocks": { "Info": [{ "AgentID": "x", "Reason": B64.encode(b"Region full\0") }] } }));
    assert!(noted(&mut st), "a failure over the circuit");
    let mut st = called_off();
    route_eq(&mut st, "TeleportFailed", &json!({ "Info": [{ "Reason": "Region full" }] }));
    assert!(noted(&mut st), "a failure over the event queue");

    // So is one that ended as a move within the region, and so is whatever
    // was under way once the avatar has walked into the next region.
    let mut st = called_off();
    route(&mut st, &json!({ "name": "TeleportLocal", "blocks": { "Info": [{
        "AgentID": "x", "LocationID": 1, "Position": [20.0, 30.0, 40.0],
        "LookAt": [0.0, 0.0, 0.0], "TeleportFlags": 0,
    }] } }));
    assert!(noted(&mut st), "a move within the region");
    let mut st = called_off();
    route_eq(&mut st, "CrossedRegion", &json!({
        "RegionData": [{ "SimIP": [2, 2, 2, 2], "SimPort": 13001, "SeedCapability": "https://new/seed" }],
        "Info": [{ "Position": [10.0, 20.0, 30.0], "LookAt": [1.0, 0.0, 0.0] }],
    }));
    assert!(noted(&mut st), "a walk into the next region");

    // An arrival that comes all the same - the sim had gone too far to stop -
    // is followed like any other: the circuit moves and the page is told.
    let mut st = called_off();
    let a = route_eq(&mut st, "TeleportFinish", &json!({ "Info": [{ "SimIP": [2, 2, 2, 2], "SimPort": 13001, "SeedCapability": "" }] }));
    assert!(a.iter().any(|x| matches!(x, Action::Retarget { .. })), "the circuit follows the avatar");
    assert!(emit_of(&a, "teleport-finish").is_some());
    assert!(noted(&mut st), "and the next trip's notes are its own");
}

#[test]
fn avatar_notes_reply_yields_only_once_the_cap_has_answered() {
    let pkt = json!({
        "name": "AvatarNotesReply",
        "blocks": {
            "AgentData": [{ "AgentID": "me" }],
            "Data": [{ "TargetID": OTHER, "Notes": B64.encode(b"\0") }],
        }
    });
    // Once the cap has actually delivered notes for this resident it is the
    // authority: the legacy reply can arrive afterwards carrying an empty
    // string, and applying it would blank what the cap gave us.
    let mut answered = SessionState::default();
    answered.caps.insert("AgentProfile".into(), "https://x/cap".into());
    answered.cap_notes.insert(OTHER.to_ascii_lowercase());
    assert!(
        emit_of(&route(&mut answered, &pkt), "avatar-notes").is_none(),
        "the legacy reply must not overwrite cap-sourced notes"
    );

    // The cap existing is NOT enough. Plenty of replies carry no `notes` key
    // at all, and suppressing on mere capability presence left the field
    // stuck on "Loading notes" forever - so this must still emit, empty
    // included, because it is the only answer the UI will ever get.
    let mut cap_but_silent = SessionState::default();
    cap_but_silent.caps.insert("AgentProfile".into(), "https://x/cap".into());
    let a = route(&mut cap_but_silent, &pkt);
    let e = emit_of(&a, "avatar-notes").expect("notes when the cap carried none");
    assert_eq!(e["targetId"], OTHER);
    assert_eq!(e["notes"], "", "an empty answer still has to resolve the field");

    // A different resident's cap delivery must not silence this one.
    let mut other_answered = SessionState::default();
    other_answered.caps.insert("AgentProfile".into(), "https://x/cap".into());
    other_answered.cap_notes.insert("11111111-2222-3333-4444-555555555555".into());
    assert!(
        emit_of(&route(&mut other_answered, &pkt), "avatar-notes").is_some(),
        "the suppression is per resident, not global"
    );

    // A capless grid (OpenSim) has no other source, so it still applies.
    let mut capless = SessionState::default();
    let real = json!({
        "name": "AvatarNotesReply",
        "blocks": {
            "AgentData": [{ "AgentID": "me" }],
            "Data": [{ "TargetID": OTHER, "Notes": B64.encode(b"remember the hat\0") }],
        }
    });
    let a = route(&mut capless, &real);
    let e = emit_of(&a, "avatar-notes").expect("notes on a capless grid");
    assert_eq!(e["targetId"], OTHER);
    assert_eq!(e["notes"], "remember the hat");
}

#[test]
fn kick_and_calling_card() {
    let mut st = SessionState { agent_id: "me".into(), ..Default::default() };
    let kick = route(&mut st, &json!({ "name": "KickUser", "blocks": { "TargetBlock": [{ "TargetIP": "0.0.0.0", "TargetPort": 0 }], "UserInfo": [{ "AgentID": "me", "SessionID": "s", "Reason": B64.encode(b"bye\0") }] } }));
    assert_eq!(emit_of(&kick, "session-lost").unwrap()["reason"], "bye");
    let cc = route(&mut st, &json!({ "name": "AcceptCallingCard", "blocks": { "AgentData": [{ "AgentID": "a", "SessionID": "s" }], "TransactionBlock": [{ "TransactionID": "t" }] } }));
    assert!(emit_of(&cc, "chat").unwrap()["text"].as_str().unwrap().contains("accepted"));
}

#[test]
fn parcel_properties_decodes_and_flags() {
    let mut st = SessionState { agent_id: "owner-1".into(), ..Default::default() };
    // Flags here: CREATE_OBJECTS(64) | ACCESS_GROUP(256) = 320.
    let pkt = json!({
        "name": "ParcelProperties",
        "blocks": { "ParcelData": [{
            "RequestResult": 0, "LocalID": 5, "OwnerID": "owner-1", "IsGroupOwned": false,
            "Area": 512, "ParcelFlags": 320, "SalePrice": 0,
            "Name": B64.encode(b"Sunny Lot\0"), "Desc": B64.encode(b"nice\0"),
            "MusicURL": B64.encode(b"http://x/s.mp3\0"), "MediaURL": B64.encode(b"\0"),
            "MediaID": "00000000-0000-0000-0000-000000000000",
            "GroupID": "00000000-0000-0000-0000-000000000000",
            "SnapshotID": "00000000-0000-0000-0000-000000000000",
            "AuthBuyerID": "00000000-0000-0000-0000-000000000000",
            "MaxPrims": 100, "ParcelPrimBonus": 1.0,
            "OwnerPrims": 3, "GroupPrims": 1, "OtherPrims": 0, "SelectedPrims": 0,
            "UserLocation": [10.0, 20.0, 30.0], "LandingType": 1,
            "PassPrice": 0, "PassHours": 0.0, "Category": 0, "MediaAutoScale": 0,
        }] }
    });
    let a = route(&mut st, &pkt);
    let p = emit_of(&a, "parcel").expect("parcel");
    assert_eq!(p["name"], "Sunny Lot");
    assert_eq!(p["area"], 512);
    assert_eq!(p["primsUsed"], 4);
    assert_eq!(p["primsTotal"], 100);
    assert_eq!(p["access"], 2); // group access
    assert_eq!(p["allowBuildEveryone"], true);
    assert_eq!(p["safeEnvironment"], true); // DAMAGE bit is clear
    assert_eq!(p["canEdit"], true); // we own it
    assert_eq!(p["landingPoint"]["x"], 10.0);
}

#[test]
fn parcel_event_round_trips_exact_landing_and_region() {
    // The save path re-sends UserLocation/UserLookAt verbatim; the parcel
    // event must therefore carry the EXACT vectors (the rounded
    // landingPoint is display-only) plus the region the data belongs to.
    let mut st = SessionState {
        agent_id: "owner-1".into(),
        region_id: "33333333-3333-3333-3333-333333333333".into(),
        handshake_reply_sent: true,
        ..Default::default()
    };
    let pkt = json!({
        "name": "ParcelProperties",
        "blocks": { "ParcelData": [{
            "RequestResult": 0, "LocalID": 5, "OwnerID": "owner-1", "IsGroupOwned": false,
            "Area": 512, "ParcelFlags": 0, "SalePrice": 0,
            "Name": B64.encode(b"Lot\0"), "Desc": B64.encode(b"\0"),
            "MusicURL": B64.encode(b"\0"), "MediaURL": B64.encode(b"\0"),
            "MediaID": "00000000-0000-0000-0000-000000000000",
            "GroupID": "00000000-0000-0000-0000-000000000000",
            "SnapshotID": "00000000-0000-0000-0000-000000000000",
            "AuthBuyerID": "00000000-0000-0000-0000-000000000000",
            "MaxPrims": 100, "ParcelPrimBonus": 1.0,
            "OwnerPrims": 0, "GroupPrims": 0, "OtherPrims": 0, "SelectedPrims": 0,
            "UserLocation": [10.5, 20.25, 30.75], "UserLookAt": [0.0, 0.0, 0.0],
            "LandingType": 1,
            "PassPrice": 0, "PassHours": 0.0, "Category": 0, "MediaAutoScale": 0,
        }] }
    });
    let a = route(&mut st, &pkt);
    let p = emit_of(&a, "parcel").expect("parcel");
    // Display fields round, wire fields don't.
    assert_eq!(p["landingPoint"]["x"], 11.0);
    assert_eq!(p["userLocation"]["x"], 10.5);
    assert_eq!(p["userLocation"]["y"], 20.25);
    assert_eq!(p["userLocation"]["z"], 30.75);
    // "No look-at set" must survive as exactly (0,0,0), not a made-up heading.
    assert_eq!(p["userLookAt"]["x"], 0.0);
    assert_eq!(p["userLookAt"]["y"], 0.0);
    assert_eq!(p["regionId"], "33333333-3333-3333-3333-333333333333");
}

fn minimal_parcel_pkt(seq: i64, local_id: i64, name: &str, aabb: Option<([f64; 3], [f64; 3])>) -> Value {
    let mut pd = json!({
        "RequestResult": 0, "SequenceID": seq, "LocalID": local_id,
        "OwnerID": "owner-1", "IsGroupOwned": false,
        "Area": 512, "ParcelFlags": 0, "SalePrice": 0,
        "Name": B64.encode(format!("{name}\0").as_bytes()), "Desc": B64.encode(b"\0"),
        "MusicURL": B64.encode(b"\0"), "MediaURL": B64.encode(b"\0"),
        "MediaID": "00000000-0000-0000-0000-000000000000",
        "GroupID": "00000000-0000-0000-0000-000000000000",
        "SnapshotID": "00000000-0000-0000-0000-000000000000",
        "AuthBuyerID": "00000000-0000-0000-0000-000000000000",
        "MaxPrims": 100, "ParcelPrimBonus": 1.0,
        "OwnerPrims": 0, "GroupPrims": 0, "OtherPrims": 0, "SelectedPrims": 0,
        "UserLocation": [0.0, 0.0, 0.0], "LandingType": 0,
        "PassPrice": 0, "PassHours": 0.0, "Category": 0, "MediaAutoScale": 0,
    });
    if let Some((min, max)) = aabb {
        pd["AABBMin"] = json!([min[0], min[1], min[2]]);
        pd["AABBMax"] = json!([max[0], max[1], max[2]]);
    }
    json!({ "name": "ParcelProperties", "blocks": { "ParcelData": [pd] } })
}

#[test]
fn fold_parcel_flags_new_option_bits() {
    // Terraform 1<<4, entry all 1<<27, entry group 1<<28, deed 1<<13,
    // deny-anon 1<<22, deny-unverified 1<<31, group access 1<<8,
    // access list 1<<9, ban list 1<<10.
    let folded = fold_parcel_flags(0, &json!({
        "allowTerraform": true, "allowObjectEntryAll": true, "allowObjectEntryGroup": true,
        "allowDeedToGroup": true, "denyAnonymous": true, "denyAgeUnverified": true,
        "useAccessGroup": true, "useAccessList": false,
    }));
    assert_ne!(folded & (1 << 4), 0);
    assert_ne!(folded & (1 << 27), 0);
    assert_ne!(folded & (1 << 28), 0);
    assert_ne!(folded & (1 << 13), 0);
    assert_ne!(folded & (1 << 22), 0);
    assert_ne!(folded & (1u32 << 31), 0);
    assert_ne!(folded & (1 << 8), 0);
    assert_eq!(folded & (1 << 9), 0, "public access clears the access-list bit");
    assert_ne!(folded & (1 << 10), 0, "an access save always forces the ban list on");
    // Bits the payload doesn't mention survive the fold untouched.
    let keep = fold_parcel_flags(1 << 17, &json!({ "allowTerraform": false }));
    assert_ne!(keep & (1 << 17), 0);
    assert_eq!(keep & (1 << 4), 0);
    assert_eq!(keep & (1 << 10), 0, "no access keys, no forced ban bit");
}

#[test]
fn parcel_snapshot_feeds_the_money_guards() {
    let mut st = SessionState {
        agent_id: "owner-1".into(),
        region_id: "33333333-3333-3333-3333-333333333333".into(),
        handshake_reply_sent: true,
        ..Default::default()
    };
    // PF_FOR_SALE (4) | PF_USE_PASS_LIST (2048)
    let mut pkt = minimal_parcel_pkt(0, 7, "Sale Lot", None);
    pkt["blocks"]["ParcelData"][0]["ParcelFlags"] = json!(4 + 2048);
    pkt["blocks"]["ParcelData"][0]["SalePrice"] = json!(1500);
    pkt["blocks"]["ParcelData"][0]["PassPrice"] = json!(25);
    route(&mut st, &pkt);
    let snap = st.parcel_snapshot.as_ref().expect("snapshot");
    assert_eq!(snap.local_id, 7);
    assert_eq!(snap.sale_price, 1500);
    assert_eq!(snap.area, 512);
    assert!(snap.for_sale);
    assert!(snap.sell_passes);
    assert_eq!(snap.pass_price, 25);
    assert_eq!(snap.region_id, "33333333-3333-3333-3333-333333333333");
    assert_eq!(snap.owner_id, "owner-1");
}

const PARCEL_OWN_ID: &str = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
const REGION_LEFT: &str = "33333333-3333-3333-3333-333333333333";
const REGION_HERE: &str = "44444444-4444-4444-4444-444444444444";

fn dwell_reply(local_id: i64, parcel_id: &str, dwell: f64) -> Value {
    json!({
        "name": "ParcelDwellReply",
        "blocks": {
            "AgentData": [{ "AgentID": "owner-1" }],
            "Data": [{ "LocalID": local_id, "ParcelID": parcel_id, "Dwell": dwell }],
        }
    })
}

fn handshake_of(region_id: &str) -> Value {
    json!({
        "name": "RegionHandshake",
        "blocks": {
            "RegionInfo": [{ "SimName": B64.encode(b"Natoma\0") }],
            "RegionInfo2": [{ "RegionID": region_id }],
        }
    })
}

/// The ways a session comes to another simulator, each from 1.1.1.1:13000
/// to 2.2.2.2:13001.
fn sim_changes() -> [(&'static str, fn(&mut SessionState) -> Vec<Action>); 2] {
    fn teleport_eq(st: &mut SessionState) -> Vec<Action> {
        route_eq(st, "TeleportFinish", &json!({
            "Info": [{ "SimIP": [2, 2, 2, 2], "SimPort": 13001, "SeedCapability": "https://seed/cap" }]
        }))
    }
    fn crossing_eq(st: &mut SessionState) -> Vec<Action> {
        route_eq(st, "CrossedRegion", &json!({
            "RegionData": [{ "SimIP": [2, 2, 2, 2], "SimPort": 13001, "SeedCapability": "https://new/seed" }],
            "Info": [{ "Position": [2.0, 100.0, 21.0], "LookAt": [1.0, 0.0, 0.0] }],
        }))
    }
    [
        ("a teleport told over the event queue", teleport_eq),
        ("a crossing told over the event queue", crossing_eq),
    ]
}

#[test]
fn a_parcels_own_id_and_traffic_are_said_with_the_parcel() {
    let mut st = SessionState { agent_id: "owner-1".into(), ..Default::default() };
    let first = route(&mut st, &minimal_parcel_pkt(1, 7, "Lot", None));
    let p = emit_of(&first, "parcel").expect("parcel");
    assert!(p.get("parcelId").is_none() && p.get("dwell").is_none(), "a description brings neither");

    // The answer says the parcel again, whole, with the two in it.
    let a = route(&mut st, &dwell_reply(7, PARCEL_OWN_ID, 123.5));
    let p = emit_of(&a, "parcel").expect("the parcel is said again");
    assert_eq!(p["localId"], 7);
    assert_eq!(p["name"], "Lot");
    assert_eq!(p["parcelId"], PARCEL_OWN_ID);
    assert_eq!(p["dwell"], 123.5);
    // The same answer once more says nothing new; another traffic does.
    assert!(emit_of(&route(&mut st, &dwell_reply(7, PARCEL_OWN_ID, 123.5)), "parcel").is_none());
    let a = route(&mut st, &dwell_reply(7, PARCEL_OWN_ID, 150.0));
    assert_eq!(emit_of(&a, "parcel").expect("parcel")["dwell"], 150.0);

    // What the region says of this parcel from here on still carries them,
    // by whichever way it is said.
    let again = route(&mut st, &minimal_parcel_pkt(2, 7, "Lot renamed", None));
    let p = emit_of(&again, "parcel").expect("parcel");
    assert_eq!(p["name"], "Lot renamed");
    assert_eq!(p["parcelId"], PARCEL_OWN_ID);
    assert_eq!(p["dwell"], 150.0);
    let eq = minimal_parcel_pkt(3, 7, "Lot once more", None);
    let p = match parcel_from_eq(&mut st, &eq["blocks"]) {
        Some(Action::Emit { payload, .. }) => payload,
        _ => panic!("the parcel over the event queue"),
    };
    assert_eq!(p["parcelId"], PARCEL_OWN_ID);
    assert_eq!(p["dwell"], 150.0);
}

#[test]
fn traffic_is_asked_for_the_parcel_stood_on() {
    let mut st = SessionState {
        agent_id: "owner-1".into(), session_uuid: "session-1".into(), circuit_code: 99,
        sim_ip: "1.1.1.1".into(), sim_port: 13000,
        ..Default::default()
    };
    assert!(parcel_dwell_request(&st).is_none(), "no parcel is stood on yet");
    route(&mut st, &minimal_parcel_pkt(1, 0, "Nowhere", None));
    assert!(parcel_dwell_request(&st).is_none(), "0 is land that is no parcel");
    route(&mut st, &minimal_parcel_pkt(2, 7, "Lot", None));
    assert_eq!(
        parcel_dwell_request(&st).expect("a parcel is stood on"),
        json!({
            "AgentData": [{ "AgentID": "owner-1", "SessionID": "session-1" }],
            "Data": [{ "LocalID": 7, "ParcelID": "00000000-0000-0000-0000-000000000000" }],
        })
    );
    // In another region there is none to ask about until that region
    // says which one is stood on.
    for (way, change) in sim_changes() {
        let mut there = st.clone();
        change(&mut there);
        assert!(parcel_dwell_request(&there).is_none(), "{way}");
    }
}

#[test]
fn traffic_is_taken_for_the_parcel_stood_on_only() {
    // No parcel is stood on yet: an answer is about nothing.
    let mut st = SessionState { agent_id: "owner-1".into(), ..Default::default() };
    assert!(route(&mut st, &dwell_reply(7, PARCEL_OWN_ID, 9.0)).is_empty());
    assert!(st.parcel_dwell.is_none());
    // An answer that names another parcel: the one walked off.
    route(&mut st, &minimal_parcel_pkt(1, 7, "Lot", None));
    assert!(route(&mut st, &dwell_reply(8, PARCEL_OWN_ID, 9.0)).is_empty());
    assert!(st.parcel_dwell.is_none());
    // 0 is no parcel at all, even where the region gives that number out.
    let mut st = SessionState { agent_id: "owner-1".into(), ..Default::default() };
    route(&mut st, &minimal_parcel_pkt(1, 0, "Nowhere", None));
    assert!(route(&mut st, &dwell_reply(0, PARCEL_OWN_ID, 9.0)).is_empty());
    assert!(st.parcel_dwell.is_none());
}

#[test]
fn a_parcel_without_an_id_of_its_own_is_shown_none() {
    let mut st = SessionState { agent_id: "owner-1".into(), ..Default::default() };
    route(&mut st, &minimal_parcel_pkt(1, 7, "Lot", None));
    let a = route(&mut st, &dwell_reply(7, "00000000-0000-0000-0000-000000000000", 4.0));
    let p = emit_of(&a, "parcel").expect("parcel");
    assert_eq!(p["parcelId"], "");
    assert_eq!(p["dwell"], 4.0);
}

#[test]
fn another_parcel_is_not_given_the_id_and_traffic_of_the_one_left() {
    let mut st = SessionState { agent_id: "owner-1".into(), ..Default::default() };
    route(&mut st, &minimal_parcel_pkt(1, 7, "Lot", None));
    route(&mut st, &dwell_reply(7, PARCEL_OWN_ID, 123.5));
    let next = route(&mut st, &minimal_parcel_pkt(2, 9, "Next door", None));
    let p = emit_of(&next, "parcel").expect("parcel");
    assert!(p.get("parcelId").is_none() && p.get("dwell").is_none(), "the neighbour has its own");
    // Coming back does not bring them back either: they are asked for anew.
    let back = route(&mut st, &minimal_parcel_pkt(3, 7, "Lot", None));
    let p = emit_of(&back, "parcel").expect("parcel");
    assert!(p.get("parcelId").is_none() && p.get("dwell").is_none(), "what was known may have changed");
}

#[test]
fn coming_to_another_simulator_forgets_the_parcel_left() {
    const LISTED_THERE: &str = "aaaaaaaa-0000-0000-0000-00000000000a";
    const LISTED_HERE: &str = "bbbbbbbb-0000-0000-0000-00000000000b";
    let listed = |id: &str| json!({
        "name": "ParcelAccessListReply",
        "blocks": {
            "Data": [{ "AgentID": "owner-1", "SequenceID": 0, "Flags": 1, "LocalID": 7 }],
            "List": [{ "ID": id, "Time": 0, "Flags": 1 }],
        }
    });
    let start = || SessionState {
        agent_id: "owner-1".into(), session_uuid: "s".into(), circuit_code: 99,
        sim_ip: "1.1.1.1".into(), sim_port: 13000,
        ..Default::default()
    };
    for (way, change) in sim_changes() {
        // The region left: its parcel 7 with id, traffic and a list, and
        // its numbering of what it says about parcels at 5.
        let mut st = start();
        route(&mut st, &handshake_of(REGION_LEFT));
        route(&mut st, &minimal_parcel_pkt(5, 7, "Lot", None));
        route(&mut st, &dwell_reply(7, PARCEL_OWN_ID, 123.5));
        route(&mut st, &listed(LISTED_THERE));

        let a = change(&mut st);
        assert!(a.iter().any(|x| matches!(x, Action::Retarget { .. })), "{way}: the circuit moves");
        assert_eq!((st.sim_ip.as_str(), st.sim_port), ("2.2.2.2", 13001), "{way}");
        assert!(st.parcel_snapshot.is_none(), "{way}: no parcel is stood on until the region says which");

        // The region arrived at numbers from the start, and its parcel 7
        // is not the one left: no region yet, no id, no traffic.
        let first = route(&mut st, &minimal_parcel_pkt(1, 7, "Lot", None));
        let p = emit_of(&first, "parcel").unwrap_or_else(|| panic!("{way}: the parcel arrived at"));
        assert_eq!(p["regionId"], "", "{way}: the region has yet to name itself");
        assert!(p.get("parcelId").is_none() && p.get("dwell").is_none(), "{way}: {p}");
        // Its list starts empty.
        let list = route(&mut st, &listed(LISTED_HERE));
        assert_eq!(
            emit_of(&list, "parcel-access").expect("list")["entries"],
            json!([{ "id": LISTED_HERE, "time": 0 }]),
            "{way}"
        );
        // And the region is answered when it names itself.
        let named = route(&mut st, &handshake_of(REGION_HERE));
        assert!(
            named.iter().any(|x| matches!(x, Action::Send { name, .. } if name == "RegionHandshakeReply")),
            "{way}: the region arrived at is answered"
        );

        // A region left before it had named itself: its parcel went out
        // without a region, and is not said again as one of the region
        // arrived at when that one names itself.
        let mut st = start();
        route(&mut st, &minimal_parcel_pkt(5, 7, "Lot", None));
        change(&mut st);
        let named = route(&mut st, &handshake_of(REGION_HERE));
        assert!(emit_of(&named, "parcel").is_none(), "{way}: the parcel left belongs to no other region");
        // A parcel there that reads like the one left is said all the same.
        let mut st = start();
        route(&mut st, &minimal_parcel_pkt(5, 7, "Lot", None));
        change(&mut st);
        let same = route(&mut st, &minimal_parcel_pkt(1, 7, "Lot", None));
        assert!(emit_of(&same, "parcel").is_some(), "{way}: nothing was said of this region's parcel yet");
    }
}

#[test]
fn a_parcel_is_given_its_region_once_the_region_has_named_itself() {
    // The id held is still that of the region left: a parcel described
    // now is given none, by either way it can be described.
    let mut st = SessionState {
        agent_id: "owner-1".into(),
        region_id: REGION_LEFT.into(),
        ..Default::default()
    };
    let eq = minimal_parcel_pkt(1, 7, "Lot", None);
    match parcel_from_eq(&mut st, &eq["blocks"]) {
        Some(Action::Emit { payload, .. }) => assert_eq!(payload["regionId"], ""),
        _ => panic!("the parcel over the event queue"),
    }
    let early = route(&mut st, &minimal_parcel_pkt(2, 7, "Lot renamed", None));
    assert_eq!(emit_of(&early, "parcel").expect("parcel")["regionId"], "");
    assert_eq!(st.parcel_snapshot.as_ref().expect("snapshot").region_id, "");
    route(&mut st, &dwell_reply(7, PARCEL_OWN_ID, 123.5));

    // The region names itself: the parcel is said again, as it was last
    // described, with the region.
    let named = route(&mut st, &handshake_of(REGION_HERE));
    let p = emit_of(&named, "parcel").expect("the parcel is said again");
    assert_eq!(p["regionId"], REGION_HERE);
    assert_eq!(p["localId"], 7);
    assert_eq!(p["name"], "Lot renamed");
    assert_eq!(p["parcelId"], PARCEL_OWN_ID);
    assert_eq!(st.parcel_snapshot.as_ref().expect("snapshot").region_id, REGION_HERE);

    // A parcel described from here on has the region at once, by either way.
    let later = route(&mut st, &minimal_parcel_pkt(3, 9, "Next door", None));
    assert_eq!(emit_of(&later, "parcel").expect("parcel")["regionId"], REGION_HERE);
    let eq = minimal_parcel_pkt(4, 11, "Across the road", None);
    match parcel_from_eq(&mut st, &eq["blocks"]) {
        Some(Action::Emit { payload, .. }) => assert_eq!(payload["regionId"], REGION_HERE),
        _ => panic!("the parcel over the event queue"),
    }
    // The region saying its name again does not say the parcel again.
    assert!(emit_of(&route(&mut st, &handshake_of(REGION_HERE)), "parcel").is_none());

    // Where no parcel has been described there is none to say.
    let mut st = SessionState { agent_id: "owner-1".into(), ..Default::default() };
    assert!(emit_of(&route(&mut st, &handshake_of(REGION_HERE)), "parcel").is_none());
}

#[test]
fn a_region_that_gives_no_id_is_not_taken_for_the_one_left() {
    let nameless = json!({
        "name": "RegionHandshake",
        "blocks": { "RegionInfo": [{ "SimName": B64.encode(b"Nowhere\0") }] }
    });
    let mut st = SessionState { agent_id: "owner-1".into(), region_id: REGION_LEFT.into(), ..Default::default() };
    let a = route(&mut st, &nameless);
    assert_eq!(st.region_id, "", "the id held was the region left's");
    assert_eq!(emit_of(&a, "region").expect("region")["id"], "");
    // Said again by a region whose id is known, the same words take nothing away.
    route(&mut st, &handshake_of(REGION_HERE));
    route(&mut st, &nameless);
    assert_eq!(st.region_id, REGION_HERE);
}

#[test]
fn a_parcel_names_its_group_by_either_way_it_is_described() {
    const GROUP: &str = "8ca577e3-90e1-8865-db50-593b96c1a3ec";
    let mut st = SessionState { agent_id: "owner-1".into(), ..Default::default() };
    st.group_data.insert(GROUP.into(), json!({ "id": GROUP, "name": "Bee Keepers" }));
    let mut pkt = minimal_parcel_pkt(1, 7, "Lot", None);
    pkt["blocks"]["ParcelData"][0]["GroupID"] = json!(GROUP);
    let a = route(&mut st, &pkt);
    assert_eq!(emit_of(&a, "parcel").expect("parcel")["groupName"], "Bee Keepers");
    let mut pkt = minimal_parcel_pkt(2, 9, "Next door", None);
    pkt["blocks"]["ParcelData"][0]["GroupID"] = json!(GROUP);
    match parcel_from_eq(&mut st, &pkt["blocks"]) {
        Some(Action::Emit { payload, .. }) => assert_eq!(payload["groupName"], "Bee Keepers"),
        _ => panic!("the parcel over the event queue"),
    }
    // A group that is not one of ours has no name here: the field is there, empty.
    let a = route(&mut st, &minimal_parcel_pkt(3, 11, "Elsewhere", None));
    assert_eq!(emit_of(&a, "parcel").expect("parcel")["groupName"], "");
}

#[test]
fn covenant_reply_and_text_assembly() {
    let mut st = SessionState::default();
    let a = route(&mut st, &json!({
        "name": "EstateCovenantReply",
        "blocks": { "Data": [{
            "CovenantID": "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
            "CovenantTimestamp": 1700000000i64,
            "EstateName": B64.encode(b"Bee Estate\0"),
            "EstateOwnerID": "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb",
        }] }
    }));
    let c = emit_of(&a, "covenant").expect("covenant event");
    assert_eq!(c["estateName"], "Bee Estate");
    assert_eq!(c["covenantId"], "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa");

    // The text arrives as transfer packets.
    st.covenant_xfer = Some(("77777777-7777-7777-7777-777777777777".into(), TransferParts::default()));
    let note = b"Linden text version 2\n{\nText length 8\nBe kind.}";
    let (head, tail) = note.split_at(20);
    let pkt = |n: i64, status: i64, data: &[u8]| json!({
        "name": "TransferPacket",
        "blocks": { "TransferData": [{
            "TransferID": "77777777-7777-7777-7777-777777777777",
            "ChannelType": 2, "Packet": n, "Status": status,
            "Data": B64.encode(data),
        }] }
    });
    assert!(route(&mut st, &pkt(0, 0, head)).is_empty());
    let done = route(&mut st, &pkt(1, 1, tail));
    let t = emit_of(&done, "covenant-text").expect("covenant text");
    assert_eq!(t["ok"], true);
    assert_eq!(t["text"], "Be kind.");
    assert!(st.covenant_xfer.is_none(), "transfer state cleared");

    // The packet that closes the transfer can come before a lost one
    // that is sent again: nothing is shown until that one is here too.
    st.covenant_xfer = Some(("77777777-7777-7777-7777-777777777777".into(), TransferParts::default()));
    assert!(route(&mut st, &pkt(1, 1, tail)).is_empty(), "half a covenant is not shown");
    assert!(st.covenant_xfer.is_some(), "the download goes on");
    let whole = route(&mut st, &pkt(0, 0, head));
    let t = emit_of(&whole, "covenant-text").expect("covenant text");
    assert_eq!(t["ok"], true);
    assert_eq!(t["text"], "Be kind.");
    assert!(st.covenant_xfer.is_none(), "transfer state cleared");

    // A refused transfer reports instead of hanging.
    st.covenant_xfer = Some(("88888888-8888-8888-8888-888888888888".into(), TransferParts::default()));
    let fail = route(&mut st, &json!({
        "name": "TransferInfo",
        "blocks": { "TransferInfo": [{
            "TransferID": "88888888-8888-8888-8888-888888888888",
            "ChannelType": 2, "TargetType": 0, "Status": -2, "Size": 0,
            "Params": B64.encode(b""),
        }] }
    }));
    let e = emit_of(&fail, "covenant-text").expect("failure event");
    assert_eq!(e["ok"], false);
}

#[test]
fn script_source_transfer_assembles_and_reports_failure() {
    let mut st = SessionState::default();
    let begin = |st: &mut SessionState, tid: &str| {
        st.script_xfer = Some(ScriptXfer {
            transfer_id: tid.into(),
            item_id: "aa000000-0000-0000-0000-000000000001".into(),
            ..Default::default()
        });
    };
    begin(&mut st, "99999999-9999-9999-9999-999999999999");
    let pkt = |n: i64, status: i64, data: &[u8]| json!({
        "name": "TransferPacket",
        "blocks": { "TransferData": [{
            "TransferID": "99999999-9999-9999-9999-999999999999",
            "ChannelType": 2, "Packet": n, "Status": status,
            "Data": B64.encode(data),
        }] }
    });
    assert!(route(&mut st, &pkt(0, 0, b"default { state_entry() ")).is_empty());
    let done = route(&mut st, &pkt(1, 1, b"{} }\0"));
    let e = emit_of(&done, "script-source").expect("script source");
    assert_eq!(e["ok"], true);
    assert_eq!(e["itemId"], "aa000000-0000-0000-0000-000000000001");
    assert_eq!(e["text"], "default { state_entry() {} }");
    assert!(st.script_xfer.is_none(), "transfer state cleared");

    // A refused transfer reports instead of hanging.
    begin(&mut st, "98999999-9999-9999-9999-999999999999");
    let fail = route(&mut st, &json!({
        "name": "TransferInfo",
        "blocks": { "TransferInfo": [{
            "TransferID": "98999999-9999-9999-9999-999999999999",
            "ChannelType": 2, "TargetType": 0, "Status": -2, "Size": 0,
            "Params": B64.encode(b""),
        }] }
    }));
    let e = emit_of(&fail, "script-source").expect("failure event");
    assert_eq!(e["ok"], false);
    assert_eq!(e["itemId"], "aa000000-0000-0000-0000-000000000001");
}

#[test]
fn the_packets_of_a_download_join_by_number() {
    use TransferStep::{Done, Failed, More};
    let text = |s: &str| s.as_bytes().to_vec();

    // In order.
    let mut parts = TransferParts::default();
    assert_eq!(parts.take(0, 0, text("one ")), More);
    assert_eq!(parts.take(1, 0, text("two ")), More);
    assert_eq!(parts.take(2, 1, text("three")), Done(text("one two three")));

    // The closing packet first, the rest in any order.
    let mut parts = TransferParts::default();
    assert_eq!(parts.take(3, 1, text("four")), More);
    assert_eq!(parts.take(1, 0, text("two ")), More);
    assert_eq!(parts.take(0, 0, text("one ")), More);
    assert_eq!(parts.take(2, 0, text("three ")), Done(text("one two three four")));

    // A single packet that opens and closes the transfer.
    assert_eq!(TransferParts::default().take(0, 1, text("all")), Done(text("all")));
    assert_eq!(TransferParts::default().take(0, 1, Vec::new()), Done(Vec::new()));

    // The copy of a packet already joined, or of one that waits, changes
    // nothing - whatever the copy carries.
    let mut parts = TransferParts::default();
    assert_eq!(parts.take(0, 0, text("one ")), More);
    assert_eq!(parts.take(0, 0, text("ONE ")), More);
    assert_eq!(parts.take(0, 1, text("ONE ")), More);
    assert_eq!(parts.take(2, 1, text("three")), More);
    assert_eq!(parts.take(2, 0, text("THREE")), More);
    assert_eq!(parts.take(-1, 0, text("before the start ")), More);
    assert_eq!(parts.take(1, 0, text("two ")), Done(text("one two three")));

    // The transfer ends with the packet that closes it: one numbered
    // past it is left out.
    let mut parts = TransferParts::default();
    assert_eq!(parts.take(5, 0, text("stray")), More);
    assert_eq!(parts.take(1, 1, text("two")), More);
    assert_eq!(parts.take(0, 0, text("one ")), Done(text("one two")));

    // Any status but "more follow" and "last" is the sim giving up,
    // whichever packet carries it.
    for status in [-3, -2, -1, 2, 3, 99] {
        let mut parts = TransferParts::default();
        assert_eq!(parts.take(0, 0, text("one ")), More);
        assert_eq!(parts.take(1, status, text("two")), Failed, "status {status}");
        assert_eq!(TransferParts::default().take(4, status, Vec::new()), Failed, "status {status}, ahead of its turn");
    }
}

#[test]
fn a_download_has_a_size_it_cannot_pass() {
    use TransferStep::{Done, Failed, More};
    let chunk = vec![b'x'; 1 << 10];

    // Exactly the cap is taken whole, in order or not.
    let mut parts = TransferParts::default();
    for n in 0..1023 {
        assert_eq!(parts.take(n, 0, chunk.clone()), More);
    }
    match parts.take(1023, 1, chunk.clone()) {
        Done(raw) => assert_eq!(raw.len(), TransferParts::MAX_BYTES),
        other => panic!("a download of exactly the cap is whole, got {other:?}"),
    }

    // One byte more is not, whether it is joined at once or waits.
    let mut parts = TransferParts::default();
    for n in 0..1024 {
        assert_eq!(parts.take(n, 0, chunk.clone()), More);
    }
    assert_eq!(parts.take(1024, 1, vec![b'x']), Failed);
    let mut parts = TransferParts::default();
    for n in 1..=1024 {
        assert_eq!(parts.take(n, 0, chunk.clone()), More);
    }
    assert_eq!(parts.take(2000, 0, vec![b'x']), Failed);

    // The copy of a packet is not counted twice.
    let mut parts = TransferParts::default();
    for _ in 0..3 {
        assert_eq!(parts.take(1, 0, vec![b'x'; TransferParts::MAX_BYTES / 2]), More);
    }
    assert_eq!(parts.take(0, 0, vec![b'x'; TransferParts::MAX_BYTES / 2]), More);

    // Empty packets ahead of their turn are bounded by their number.
    let mut parts = TransferParts::default();
    for n in 1..=TransferParts::MAX_HELD as i64 {
        assert_eq!(parts.take(n, 0, Vec::new()), More);
    }
    assert_eq!(parts.take(TransferParts::MAX_HELD as i64 + 1, 0, Vec::new()), Failed);
    // ...and the one whose turn it is still gets in.
    let mut parts = TransferParts::default();
    for n in 1..=TransferParts::MAX_HELD as i64 {
        assert_eq!(parts.take(n, 0, Vec::new()), More);
    }
    assert_eq!(parts.take(0, 0, Vec::new()), More);
    assert_eq!(parts.take(TransferParts::MAX_HELD as i64 + 1, 1, vec![b'!']), Done(vec![b'!']));
}

#[test]
fn a_download_the_sim_gives_up_is_reported() {
    const COVENANT: &str = "77777777-7777-7777-7777-777777777777";
    const SCRIPT: &str = "99999999-9999-9999-9999-999999999999";
    const ITEM: &str = "aa000000-0000-0000-0000-000000000001";
    const OTHER_TRANSFER: &str = "12121212-1212-1212-1212-121212121212";
    let both = |notecard: bool| {
        let mut st = SessionState::default();
        st.covenant_xfer = Some((COVENANT.into(), TransferParts::default()));
        st.script_xfer = Some(ScriptXfer {
            transfer_id: SCRIPT.into(),
            item_id: ITEM.into(),
            notecard,
            ..Default::default()
        });
        st
    };
    let pkt = |id: &str, n: i64, status: i64, data: &[u8]| json!({
        "name": "TransferPacket",
        "blocks": { "TransferData": [{
            "TransferID": id, "ChannelType": 2, "Packet": n, "Status": status,
            "Data": B64.encode(data),
        }] }
    });
    let info = |id: &str, status: i64| json!({
        "name": "TransferInfo",
        "blocks": { "TransferInfo": [{
            "TransferID": id, "ChannelType": 2, "TargetType": 0, "Status": status, "Size": 0,
            "Params": B64.encode(b""),
        }] }
    });
    let abort = |id: &str| json!({
        "name": "TransferAbort",
        "blocks": { "TransferInfo": [{ "TransferID": id, "ChannelType": 2 }] }
    });

    // A packet that says the sim gave up ends that download, and only it.
    for status in [-1, 2, 3] {
        let mut st = both(false);
        let failed = route(&mut st, &pkt(SCRIPT, 0, status, b""));
        let e = emit_of(&failed, "script-source").expect("failure event");
        assert_eq!(e["ok"], false, "status {status}");
        assert_eq!(e["itemId"], ITEM);
        assert_eq!(e["errorKey"], "scripts.downloadFailed");
        assert_eq!(failed.len(), 1);
        assert!(st.script_xfer.is_none(), "the download is forgotten");
        assert!(st.covenant_xfer.is_some(), "the other download goes on");
    }
    let mut st = both(true);
    let failed = route(&mut st, &pkt(SCRIPT, 3, -1, b""));
    let e = emit_of(&failed, "notecard-source").expect("failure event");
    assert_eq!((e["ok"].clone(), e["itemId"].clone()), (json!(false), json!(ITEM)));
    assert_eq!(e["errorKey"], "notecards.downloadFailed");
    let mut st = both(false);
    let failed = route(&mut st, &pkt(COVENANT, 0, -1, b""));
    let e = emit_of(&failed, "covenant-text").expect("failure event");
    assert_eq!(e["ok"], false);
    assert_eq!(e["errorKey"], "land.covenantDownloadFailed");
    assert!(st.covenant_xfer.is_none());
    assert!(st.script_xfer.is_some(), "the other download goes on");

    // The sim takes a download back.
    let mut st = both(false);
    let failed = route(&mut st, &abort(SCRIPT));
    let e = emit_of(&failed, "script-source").expect("failure event");
    assert_eq!((e["ok"].clone(), e["itemId"].clone()), (json!(false), json!(ITEM)));
    assert!(st.script_xfer.is_none() && st.covenant_xfer.is_some());
    let failed = route(&mut st, &abort(COVENANT));
    assert_eq!(emit_of(&failed, "covenant-text").expect("failure event")["ok"], false);
    assert!(st.covenant_xfer.is_none());
    assert!(route(&mut st, &abort(COVENANT)).is_empty(), "nothing left to take back");

    // The status of a transfer: 0 says the text is coming, any other
    // that it is not.
    for status in [-3, -2, -1, 1, 2, 3] {
        let mut st = both(true);
        let failed = route(&mut st, &info(SCRIPT, status));
        let e = emit_of(&failed, "notecard-source").expect("failure event");
        assert_eq!(e["ok"], false, "status {status}");
        assert!(st.script_xfer.is_none() && st.covenant_xfer.is_some());
        let failed = route(&mut st, &info(COVENANT, status));
        assert_eq!(emit_of(&failed, "covenant-text").expect("failure event")["ok"], false, "status {status}");
        assert!(st.covenant_xfer.is_none());
    }
    let mut st = both(false);
    assert!(route(&mut st, &info(SCRIPT, 0)).is_empty());
    assert!(route(&mut st, &info(COVENANT, 0)).is_empty());
    assert!(st.script_xfer.is_some() && st.covenant_xfer.is_some());

    // Word about a transfer nobody asked for touches neither download.
    assert!(route(&mut st, &info(OTHER_TRANSFER, -1)).is_empty());
    assert!(route(&mut st, &abort(OTHER_TRANSFER)).is_empty());
    assert!(route(&mut st, &pkt(OTHER_TRANSFER, 0, -1, b"")).is_empty());
    assert!(route(&mut st, &pkt(OTHER_TRANSFER, 0, 1, b"not ours")).is_empty());
    assert!(st.script_xfer.is_some() && st.covenant_xfer.is_some());
    let done = route(&mut st, &pkt(SCRIPT, 0, 1, b"default {}"));
    assert_eq!(emit_of(&done, "script-source").expect("script source")["text"], "default {}");
    let done = route(&mut st, &pkt(COVENANT, 0, 1, b"Be kind."));
    assert_eq!(emit_of(&done, "covenant-text").expect("covenant text")["text"], "Be kind.");
}

#[test]
fn notecard_text_unwraps_the_envelope() {
    assert_eq!(notecard_text(b"Linden text version 2\n{\nText length 5\nHello}"), "Hello");
    assert_eq!(notecard_text(b"plain covenant text"), "plain covenant text");
    assert_eq!(notecard_text(b""), "");
    // A length larger than the body must not panic.
    assert_eq!(notecard_text(b"Linden text version 2\n{\nText length 999\nabc"), "abc");
}

#[test]
fn notecard_transfer_unwraps_and_flags_embeds() {
    let mut st = SessionState::default();
    st.script_xfer = Some(ScriptXfer {
        transfer_id: "97999999-9999-9999-9999-999999999999".into(),
        item_id: "aa000000-0000-0000-0000-000000000002".into(),
        notecard: true,
        ..Default::default()
    });
    let body = b"Linden text version 2\n{\nLLEmbeddedItems version 1\n{\ncount 2\n}\nText length 5\nHello}\n";
    let done = route(&mut st, &json!({
        "name": "TransferPacket",
        "blocks": { "TransferData": [{
            "TransferID": "97999999-9999-9999-9999-999999999999",
            "ChannelType": 2, "Packet": 0, "Status": 1,
            "Data": B64.encode(body),
        }] }
    }));
    let e = emit_of(&done, "notecard-source").expect("notecard source");
    assert_eq!(e["ok"], true);
    assert_eq!(e["text"], "Hello");
    assert_eq!(e["hasEmbeds"], true);
    assert!(st.script_xfer.is_none());
}

#[test]
fn notecard_embedded_count_reads_the_header() {
    assert_eq!(notecard_embedded_count(b"Linden text version 2\n{\nLLEmbeddedItems version 1\n{\ncount 0\n}\nText length 2\nhi}\n"), 0);
    assert_eq!(notecard_embedded_count(b"Linden text version 2\n{\nLLEmbeddedItems version 1\n{\ncount 3\n}\nText length 2\nhi}\n"), 3);
    assert_eq!(notecard_embedded_count(b"plain text"), 0);
}

#[test]
fn access_list_replies_accumulate_per_kind() {
    let mut st = SessionState::default();
    let reply = |flags: u32, ids: &[&str]| json!({
        "name": "ParcelAccessListReply",
        "blocks": {
            "Data": [{ "AgentID": "me", "SequenceID": 0, "Flags": flags, "LocalID": 7 }],
            "List": ids.iter().map(|id| json!({ "ID": id, "Time": 0, "Flags": 0 })).collect::<Vec<_>>(),
        }
    });
    let a1 = route(&mut st, &reply(1, &["aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaa1"]));
    let p1 = emit_of(&a1, "parcel-access").unwrap();
    assert_eq!(p1["flags"], 1);
    assert_eq!(p1["entries"].as_array().unwrap().len(), 1);
    // A second page of the same list appends; a duplicate id does not.
    let a2 = route(&mut st, &reply(1, &[
        "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaa1",
        "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaa2",
    ]));
    let p2 = emit_of(&a2, "parcel-access").unwrap();
    assert_eq!(p2["entries"].as_array().unwrap().len(), 2);
    // The ban list accumulates separately.
    let a3 = route(&mut st, &reply(2, &["bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbb1"]));
    let p3 = emit_of(&a3, "parcel-access").unwrap();
    assert_eq!(p3["flags"], 2);
    assert_eq!(p3["entries"].as_array().unwrap().len(), 1);
}

#[test]
fn object_owners_reply_resolves_names_and_maps_fields() {
    let mut st = SessionState::default();
    let a = route(&mut st, &json!({
        "name": "ParcelObjectOwnersReply",
        "blocks": { "Data": [
            { "OwnerID": "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaa1", "IsGroupOwned": false, "Count": 12, "OnlineStatus": true },
            { "OwnerID": "00000000-0000-0000-0000-000000000000", "IsGroupOwned": false, "Count": 1, "OnlineStatus": false },
        ] }
    }));
    let p = emit_of(&a, "parcel-object-owners").expect("owners");
    let owners = p["owners"].as_array().unwrap();
    assert_eq!(owners.len(), 1, "the null-owner row is skipped");
    assert_eq!(owners[0]["count"], 12);
    assert!(a.iter().any(|x| matches!(x, Action::ResolveNames(_))));
}

#[test]
fn region_handshake_carries_product_and_covenant_clauses() {
    let mut st = SessionState {
        agent_id: "me".into(),
        session_uuid: "s".into(),
        ..Default::default()
    };
    let pkt = json!({
        "name": "RegionHandshake",
        "blocks": {
            "RegionInfo": [{ "SimName": B64.encode(b"Natoma\0"), "SimAccess": 21, "RegionFlags": 0 }],
            "RegionInfo2": [{ "RegionID": "33333333-3333-3333-3333-333333333333" }],
            "RegionInfo3": [{ "ProductName": B64.encode(b"Estate / Full Region\0"), "ColoName": B64.encode(b"\0"), "ProductSKU": B64.encode(b"\0"), "CPUClassID": 0, "CPURatio": 0 }],
            "RegionInfo4": [{ "RegionFlagsExtended": "128", "RegionProtocols": "0" }],
        }
    });
    let a = route(&mut st, &pkt);
    assert_eq!(st.region_product, "Estate / Full Region");
    let r = emit_of(&a, "region").expect("region");
    assert_eq!(r["productName"], "Estate / Full Region");
    // Bit 7 (128) = block land resell.
    assert_eq!(r["blockLandResell"], true);
    assert_eq!(r["allowParcelChanges"], false);
}

#[test]
fn parcel_out_of_order_pushes_are_dropped() {
    let mut st = SessionState { agent_id: "owner-1".into(), ..Default::default() };
    assert!(emit_of(&route(&mut st, &minimal_parcel_pkt(5, 1, "A", None)), "parcel").is_some());
    // A late push from before the one we already applied: stale, dropped.
    assert!(emit_of(&route(&mut st, &minimal_parcel_pkt(3, 2, "B", None)), "parcel").is_none());
    // The next one in order goes through.
    assert!(emit_of(&route(&mut st, &minimal_parcel_pkt(6, 3, "C", None)), "parcel").is_some());
}

#[test]
fn parcel_reply_for_somewhere_else_is_dropped() {
    // We stand at (200, 200); a reply describing a parcel spanning only the
    // region's other corner is an answer to a stale (placeholder) request.
    let mut st = SessionState { agent_id: "owner-1".into(), last_pos: Some([200.0, 200.0, 25.0]), ..Default::default() };
    let stale = minimal_parcel_pkt(-50000, 1, "Wrong", Some(([100.0, 100.0, 0.0], [160.0, 160.0, 0.0])));
    assert!(emit_of(&route(&mut st, &stale), "parcel").is_none());
    // The parcel we actually stand on is accepted.
    let right = minimal_parcel_pkt(-50000, 2, "Right", Some(([196.0, 196.0, 0.0], [256.0, 256.0, 0.0])));
    assert!(emit_of(&route(&mut st, &right), "parcel").is_some());
    // No AABB in the packet (or no known position) means no gating.
    let mut st2 = SessionState { agent_id: "owner-1".into(), ..Default::default() };
    assert!(emit_of(&route(&mut st2, &minimal_parcel_pkt(-50000, 3, "NoBox", None)), "parcel").is_some());
}

#[test]
fn a_parcel_the_agent_ran_into_is_not_where_it_stands() {
    // At a ban line the agent is within the pad around the parcel that
    // refuses it, and the sim describes that parcel under one of three
    // numbers of its own (a selected parcel has a fourth).
    let own = minimal_parcel_pkt(PARCEL_SEQ_OWN_REQUEST, 2, "Home", Some(([196.0, 196.0, 0.0], [256.0, 256.0, 0.0])));
    for seq in [-20000, -30000, -40000, -10000] {
        let mut st = SessionState { agent_id: "owner-1".into(), last_pos: Some([200.0, 200.0, 25.0]), ..Default::default() };
        assert!(emit_of(&route(&mut st, &own), "parcel").is_some());
        let stood_on = st.parcel_snapshot.clone();
        assert_eq!(stood_on.as_ref().map(|s| s.local_id), Some(2));
        let next_door = minimal_parcel_pkt(seq, 9, "No Entry", Some(([128.0, 196.0, 0.0], [196.0, 256.0, 0.0])));
        assert!(emit_of(&route(&mut st, &next_door), "parcel").is_none(), "seq {seq}");
        // Over the event queue the same holds.
        assert!(parcel_from_eq(&mut st, &next_door["blocks"]).is_none(), "seq {seq}, event queue");
        assert_eq!(st.parcel_snapshot, stood_on, "seq {seq}: Buy still acts on the parcel stood on");
    }
    // The answer to our own request for that very spot is taken as before.
    let mut st = SessionState { agent_id: "owner-1".into(), last_pos: Some([200.0, 200.0, 25.0]), ..Default::default() };
    let asked = minimal_parcel_pkt(PARCEL_SEQ_OWN_REQUEST, 9, "Next Door", Some(([128.0, 196.0, 0.0], [196.0, 256.0, 0.0])));
    assert!(emit_of(&route(&mut st, &asked), "parcel").is_some());
}

#[test]
fn identical_parcel_payloads_do_not_re_emit() {
    let mut st = SessionState { agent_id: "owner-1".into(), ..Default::default() };
    let pkt = minimal_parcel_pkt(0, 1, "Same", None);
    assert!(emit_of(&route(&mut st, &pkt), "parcel").is_some());
    assert!(emit_of(&route(&mut st, &pkt), "parcel").is_none(), "byte-identical repaint suppressed");
    // A real change (name) still comes through.
    let changed = minimal_parcel_pkt(0, 1, "Renamed", None);
    assert!(emit_of(&route(&mut st, &changed), "parcel").is_some());
}

#[test]
fn coarse_self_position_rejects_zero_and_wild_jumps() {
    let me = "11111111-1111-1111-1111-111111111111";
    let mk = |x: i64, y: i64| {
        json!({
            "name": "CoarseLocationUpdate",
            "blocks": {
                "Location": [{ "X": x, "Y": y, "Z": 10 }],
                "AgentData": [{ "AgentID": me }],
                "Index": { "You": 0, "Prey": -1 },
            }
        })
    };
    let mut st = SessionState { agent_id: me.into(), last_pos: Some([120.0, 120.0, 25.0]), ..Default::default() };
    // (0,0) is the sim's junk value around login/TP, never a real spot.
    assert!(emit_of(&route(&mut st, &mk(0, 0)), "position").is_none());
    assert_eq!(st.last_pos.unwrap()[0], 120.0, "position must be untouched");
    // A 200m coarse "jump" can't be genuine either.
    assert!(emit_of(&route(&mut st, &mk(20, 250)), "position").is_none());
    // A believable nearby move goes through.
    assert!(emit_of(&route(&mut st, &mk(125, 118)), "position").is_some());
    assert_eq!(st.last_pos.unwrap()[0], 125.0);
}

#[test]
fn coarse_repairs_a_poisoned_position_after_two_agreeing_ticks() {
    let me = "11111111-1111-1111-1111-111111111111";
    let mk = |x: i64, y: i64| {
        json!({
            "name": "CoarseLocationUpdate",
            "blocks": {
                "Location": [{ "X": x, "Y": y, "Z": 10 }],
                "AgentData": [{ "AgentID": me }],
                "Index": { "You": 0, "Prey": -1 },
            }
        })
    };
    // last_pos stuck near the region origin (a mis-framed update wrote a
    // seat offset). The radar is the only signal left that can re-anchor
    // a stationary avatar.
    let mut st = SessionState { agent_id: me.into(), last_pos: Some([0.0, 0.0, 1.0]), ..Default::default() };
    // The first far tick reads as noise...
    assert!(emit_of(&route(&mut st, &mk(197, 171)), "position").is_none());
    assert_eq!(st.last_pos.unwrap()[0], 0.0);
    // ...but the same spot twice running is the truth winning.
    assert!(emit_of(&route(&mut st, &mk(197, 171)), "position").is_some());
    assert_eq!(st.last_pos.unwrap()[0], 197.0);
    assert_eq!(st.last_pos.unwrap()[1], 171.0);
}

#[test]
fn coarse_repair_needs_agreement_not_two_random_glitches() {
    let me = "11111111-1111-1111-1111-111111111111";
    let mk = |x: i64, y: i64| {
        json!({
            "name": "CoarseLocationUpdate",
            "blocks": {
                "Location": [{ "X": x, "Y": y, "Z": 10 }],
                "AgentData": [{ "AgentID": me }],
                "Index": { "You": 0, "Prey": -1 },
            }
        })
    };
    let mut st = SessionState { agent_id: me.into(), last_pos: Some([120.0, 120.0, 25.0]), ..Default::default() };
    assert!(emit_of(&route(&mut st, &mk(20, 250)), "position").is_none());
    // A different far spot doesn't confirm the first one.
    assert!(emit_of(&route(&mut st, &mk(250, 20)), "position").is_none());
    assert_eq!(st.last_pos.unwrap()[0], 120.0, "two disagreeing glitches must not move us");
}

#[test]
fn parcel_group_owned_canedit_needs_land_power() {
    // A group-owned parcel, so the owner id is the group id.
    let group = "g0000000-0000-0000-0000-0000000000aa";
    let pkt = |st: &mut SessionState| {
        let p = json!({
            "name": "ParcelProperties",
            "blocks": { "ParcelData": [{
                "RequestResult": 0, "LocalID": 1, "OwnerID": group, "IsGroupOwned": true,
                "Area": 128, "ParcelFlags": 0, "MaxPrims": 100, "ParcelPrimBonus": 1.0,
                "OwnerPrims": 0, "GroupPrims": 0, "OtherPrims": 0, "SelectedPrims": 0,
                "Name": B64.encode(b"G\0"), "Desc": B64.encode(b"\0"),
                "MusicURL": B64.encode(b"\0"), "MediaURL": B64.encode(b"\0"),
                "MediaID": "00000000-0000-0000-0000-000000000000", "GroupID": group,
                "SnapshotID": "00000000-0000-0000-0000-000000000000",
                "AuthBuyerID": "00000000-0000-0000-0000-000000000000",
                "UserLocation": [0.0, 0.0, 0.0], "LandingType": 0,
                "PassPrice": 0, "PassHours": 0.0, "Category": 0, "MediaAutoScale": 0,
            }] }
        });
        route(st, &p)
    };
    // Not a member -> can't edit.
    let mut st = SessionState { agent_id: "me".into(), ..Default::default() };
    assert_eq!(emit_of(&pkt(&mut st), "parcel").unwrap()["canEdit"], false);
    // A member but WITHOUT the land power -> still can't edit (fields stay disabled).
    let mut st2 = SessionState { agent_id: "me".into(), ..Default::default() };
    st2.groups.insert(group.to_lowercase());
    st2.group_powers.insert(group.to_lowercase(), 0);
    assert_eq!(emit_of(&pkt(&mut st2), "parcel").unwrap()["canEdit"], false);
    // A member WITH GP_LAND_CHANGE_IDENTITY (1<<18) -> can edit.
    let mut st3 = SessionState { agent_id: "me".into(), ..Default::default() };
    st3.groups.insert(group.to_lowercase());
    st3.group_powers.insert(group.to_lowercase(), 1 << 18);
    assert_eq!(emit_of(&pkt(&mut st3), "parcel").unwrap()["canEdit"], true);
}

#[test]
fn global_to_grid_derives_region_and_local() {
    // Region corner (1000, 1001) with a 128,128 offset inside the region.
    assert_eq!(global_to_grid(256_128.0, 256_384.0, 25.0), (1000, 1001, 128, 128, 25));
    // No location -> grid 0,0, which the UI treats as "no location set".
    assert_eq!(global_to_grid(0.0, 0.0, 0.0), (0, 0, 0, 0, 0));
}

#[test]
fn pay_price_reply_follows_the_wire_sentinels() {
    let mut st = SessionState::default();
    let reply = |price: i64, buttons: Vec<i64>| {
        let blocks = json!({
            "ObjectData": [{ "ObjectID": "0b000000-0000-0000-0000-00000000000a", "DefaultPayPrice": price }],
            "ButtonData": buttons.iter().map(|b| json!({ "PayButton": b })).collect::<Vec<_>>(),
        });
        json!({ "name": "PayPriceReply", "blocks": blocks })
    };
    // PAY_PRICE_HIDE (-1) with no quick amount, or with every slot left
    // empty: there is no way to pay.
    for slots in [vec![], vec![-1, -1, -1, -1], vec![0, 0, 0, 0]] {
        let a = route(&mut st, &reply(-1, slots.clone()));
        let p = emit_of(&a, "pay-price").unwrap();
        assert_eq!(p["payable"], false, "{slots:?}");
        assert_eq!(p["allowCustom"], false, "{slots:?}");
        assert_eq!(p["suggested"], json!([]), "{slots:?}");
    }
    // A fixed-price vendor: the amount box hidden, one quick amount kept.
    // It is paid with that amount and no other.
    let a = route(&mut st, &reply(-1, vec![100, -1, -1, -1]));
    let p = emit_of(&a, "pay-price").unwrap();
    assert_eq!(p["payable"], true);
    assert_eq!(p["allowCustom"], false);
    assert_eq!(p["defaultPrice"], 0);
    assert_eq!(p["suggested"], json!([100]));

    // PAY_PRICE_DEFAULT (-2): payable, but it suggests nothing - this must NOT be
    // mistaken for "not payable", or tip jars become unusable.
    let b = route(&mut st, &reply(-2, vec![]));
    let p = emit_of(&b, "pay-price").unwrap();
    assert_eq!(p["payable"], true);
    assert_eq!(p["defaultPrice"], 0);
    assert_eq!(p["allowCustom"], true);

    // A negative non-sentinel is a real amount; take abs().
    let c = route(&mut st, &reply(-250, vec![]));
    assert_eq!(emit_of(&c, "pay-price").unwrap()["defaultPrice"], 250);

    // Quick amounts: the first four slots, the ones above zero.
    let d = route(&mut st, &reply(10, vec![5, 0, -3, 20, 30, 40, 50]));
    let p = emit_of(&d, "pay-price").unwrap();
    assert_eq!(p["defaultPrice"], 10);
    assert_eq!(p["suggested"], json!([5, 20]));
    let d = route(&mut st, &reply(10, vec![5, 15, 20, 30]));
    assert_eq!(emit_of(&d, "pay-price").unwrap()["suggested"], json!([5, 15, 20, 30]));
}

#[test]
fn avatar_sit_response_marks_us_seated() {
    // Teleports rely on this flag to know they must stand us up first.
    let mut st = SessionState::default();
    assert!(!st.sitting);
    let a = route(&mut st, &json!({
        "name": "AvatarSitResponse",
        "blocks": {
            "SitObject": [{ "ID": "0bbe1f2c-0000-0000-0000-0000000000ff" }],
            "SitTransform": [{
                "AutoPilot": false, "SitPosition": [0.0, 0.0, 0.5],
                "SitRotation": [0.0, 0.0, 0.0, 1.0],
                "CameraEyeOffset": [0.0, 0.0, 0.0], "CameraAtOffset": [0.0, 0.0, 0.0],
                "ForceMouselook": false,
            }]
        }
    }));
    assert!(st.sitting);
    assert_eq!(st.sit_object, "0bbe1f2c-0000-0000-0000-0000000000ff");
    let ev = emit_of(&a, "sit-state").unwrap();
    assert_eq!(ev["sitting"], true);
    assert_eq!(ev["objectId"], "0bbe1f2c-0000-0000-0000-0000000000ff");
}

#[test]
fn group_membership_accumulates_across_updates() {
    // The sim can describe our groups over several messages (and sends a
    // single-group update after a join). Each one must add to what we know,
    // never replace it, or groups vanish from the profile.
    let mut st = SessionState { agent_id: "me".into(), ..Default::default() };
    let update = |st: &mut SessionState, id: &str, name: &[u8], powers: &str| {
        route(st, &json!({
            "name": "AgentGroupDataUpdate",
            "blocks": {
                "AgentData": [{ "AgentID": "me" }],
                "GroupData": [{
                    "GroupID": id, "GroupName": B64.encode(name), "GroupPowers": powers,
                    "GroupInsigniaID": "00000000-0000-0000-0000-000000000000",
                    "AcceptNotices": true, "Contribution": 0,
                }]
            }
        }))
    };
    let a = update(&mut st, "g0000000-0000-0000-0000-00000000000b", b"Bees\0", "0");
    assert_eq!(emit_of(&a, "group-membership").unwrap()["groups"].as_array().unwrap().len(), 1);

    // A second, separate update must leave the first group in place.
    let b = update(&mut st, "g0000000-0000-0000-0000-00000000000a", b"Ants\0", "262144");
    let groups = emit_of(&b, "group-membership").unwrap()["groups"].clone();
    let list = groups.as_array().unwrap();
    assert_eq!(list.len(), 2, "earlier group was dropped");
    assert_eq!(list[0]["name"], "Ants"); // sorted by name
    assert_eq!(list[1]["name"], "Bees");
    // Membership + powers stay in sync for parcel edit-gating.
    assert_eq!(st.groups.len(), 2);
    assert_eq!(st.group_powers.get("g0000000-0000-0000-0000-00000000000a"), Some(&(1 << 18)));

    // Since membership accumulates, AgentDropGroup is what removes one again.
    let d = route(&mut st, &json!({
        "name": "AgentDropGroup",
        "blocks": { "AgentData": [{ "AgentID": "me", "GroupID": "g0000000-0000-0000-0000-00000000000a" }] }
    }));
    let left = emit_of(&d, "group-membership").unwrap()["groups"].clone();
    assert_eq!(left.as_array().unwrap().len(), 1);
    assert_eq!(left[0]["name"], "Bees");
    assert!(!st.groups.contains("g0000000-0000-0000-0000-00000000000a"));
    assert!(st.group_powers.get("g0000000-0000-0000-0000-00000000000a").is_none());
}

#[test]
fn fold_parcel_flags_toggles_managed_and_preserves_the_rest() {
    use super::pflag;
    // Baseline: an unmanaged bit (TERRAFORM) plus DAMAGE, both on.
    let baseline = pflag::TERRAFORM | pflag::DAMAGE;
    // An empty payload -> unchanged (no data loss on a no-op save).
    assert_eq!(fold_parcel_flags(baseline, &json!({})), baseline);
    // Turn on fly and build-everyone, and mark the parcel safe.
    let f = fold_parcel_flags(baseline, &json!({
        "allowFly": true, "allowBuildEveryone": true, "safeEnvironment": true
    }));
    assert!(f & pflag::FLY != 0);
    assert!(f & pflag::CREATE_OBJECTS != 0);
    assert_eq!(f & pflag::DAMAGE, 0);        // safeEnvironment clears DAMAGE
    assert!(f & pflag::TERRAFORM != 0);      // the unmanaged bit is preserved
    // safeEnvironment=false turns the DAMAGE bit back on.
    assert!(fold_parcel_flags(0, &json!({ "safeEnvironment": false })) & pflag::DAMAGE != 0);
    // A managed bit already in the baseline is cleared when its boolean is false.
    assert_eq!(fold_parcel_flags(pflag::FLY, &json!({ "allowFly": false })) & pflag::FLY, 0);
}

#[test]
fn parcel_no_data_is_dropped() {
    let mut st = SessionState::default();
    let pkt = json!({ "name": "ParcelProperties", "blocks": { "ParcelData": [{ "RequestResult": -1 }] } });
    assert!(route(&mut st, &pkt).is_empty());
}

#[test]
fn map_block_reply_emits_blocks_and_agents() {
    let mut st = SessionState::default();
    let pkt = json!({
        "name": "MapBlockReply",
        "blocks": {
            "AgentData": [{ "AgentID": "x", "Flags": 0 }],
            "Data": [
                { "X": 1000, "Y": 1001, "Name": B64.encode(b"Natoma\0"), "Access": 13, "RegionFlags": 0, "Agents": 3 },
                { "X": 1002, "Y": 1001, "Name": B64.encode(b"Empty\0"), "Access": 13, "RegionFlags": 0, "Agents": 0 },
            ]
        }
    });
    let a = route(&mut st, &pkt);
    let blocks = emit_of(&a, "map-blocks").unwrap().as_array().unwrap();
    assert_eq!(blocks.len(), 2);
    assert_eq!(blocks[0]["name"], "Natoma");
    let agents = emit_of(&a, "map-agents").unwrap();
    assert_eq!(agents["gridX"], 1000);
    assert_eq!(agents["agents"], 3);
}

#[test]
fn region_handshake_records_emits_and_acks_once() {
    let mut st = SessionState {
        agent_id: "11111111-1111-1111-1111-111111111111".into(),
        session_uuid: "22222222-2222-2222-2222-222222222222".into(),
        ..Default::default()
    };
    // SimName is a Variable field, so it's base64("Natoma\0").
    let sim = B64.encode(b"Natoma\0");
    let pkt = json!({
        "name": "RegionHandshake",
        "blocks": {
            "RegionInfo": [{ "SimName": sim }],
            "RegionInfo2": [{ "RegionID": "33333333-3333-3333-3333-333333333333" }],
        }
    });

    let actions = route(&mut st, &pkt);
    assert_eq!(st.region_name, "Natoma");
    assert_eq!(st.region_id, "33333333-3333-3333-3333-333333333333");
    assert!(matches!(actions[0], Action::Emit { .. }));
    assert!(matches!(actions[1], Action::Send { .. }));

    // A repeat handshake still re-emits region, but doesn't ack again.
    let again = route(&mut st, &pkt);
    assert_eq!(again.len(), 1);
    assert!(matches!(again[0], Action::Emit { .. }));
}

// --- directory search accumulation (the "32 results max" fix) ---

fn people_packet(query_id: &str, ids: &[&str]) -> Value {
    let rows: Vec<Value> = ids
        .iter()
        .map(|id| {
            json!({
                "AgentID": id,
                "FirstName": B64.encode(b"Ann\0"), "LastName": B64.encode(b"Lee\0"),
                "Group": B64.encode(b"\0"), "Online": false, "Reputation": 0
            })
        })
        .collect();
    json!({
        "name": "DirPeopleReply",
        "blocks": {
            "AgentData": [{ "AgentID": "me" }],
            "QueryData": [{ "QueryID": query_id }],
            "QueryReplies": rows,
        }
    })
}

#[test]
fn dir_search_accumulates_across_packets() {
    // One query's answer arrives split over several UDP packets; every row
    // must land in the same per-query accumulator.
    let mut st = SessionState { now_ms: 1_000, ..Default::default() };
    route(&mut st, &people_packet("q1", &["p1", "p2"]));
    route(&mut st, &people_packet("q1", &["p3"]));
    let acc = st.dir_searches.get("q1").expect("accumulator");
    assert_eq!(acc.rows.len(), 3);
    assert_eq!(acc.last_ms, 1_000);
    // A different query accumulates separately.
    route(&mut st, &people_packet("q2", &["p9"]));
    assert_eq!(st.dir_searches.get("q1").unwrap().rows.len(), 3);
    assert_eq!(st.dir_searches.get("q2").unwrap().rows.len(), 1);
}

#[test]
fn dir_search_skips_placeholder_rows_but_still_stamps_time() {
    // The sim pads empty results with a null-key row; it must not count.
    let mut st = SessionState { now_ms: 5_000, ..Default::default() };
    route(&mut st, &people_packet("q1", &["00000000-0000-0000-0000-000000000000"]));
    let acc = st.dir_searches.get("q1").expect("accumulator");
    assert_eq!(acc.rows.len(), 0);
    assert_eq!(acc.last_ms, 5_000, "idle detection needs the packet time even when empty");
}

#[test]
fn dir_search_records_status_bits() {
    let mut st = SessionState { now_ms: 1, ..Default::default() };
    let pkt = json!({
        "name": "DirPlacesReply",
        "blocks": {
            "AgentData": [{ "AgentID": "me" }],
            "QueryData": [{ "QueryID": "q1" }],
            "QueryReplies": [],
            "StatusData": [{ "Status": 4u64 }], // STATUS_SEARCH_PLACES_FOUNDNONE
        }
    });
    route(&mut st, &pkt);
    assert_eq!(st.dir_searches.get("q1").unwrap().status, 4);
}

#[test]
fn dir_search_caps_accumulated_rows() {
    let mut st = SessionState { now_ms: 1, ..Default::default() };
    let ids: Vec<String> = (0..120).map(|i| format!("{i:08}-0000-0000-0000-000000000001")).collect();
    let refs: Vec<&str> = ids.iter().map(|s| s.as_str()).collect();
    for _ in 0..12 {
        route(&mut st, &people_packet("q1", &refs));
    }
    assert_eq!(st.dir_searches.get("q1").unwrap().rows.len(), MAX_DIR_ROWS);
}

#[test]
fn dir_search_prunes_stale_queries() {
    let mut st = SessionState { now_ms: 1_000, ..Default::default() };
    route(&mut st, &people_packet("old", &["p1"]));
    // Half a minute later an unrelated query arrives; the abandoned one goes.
    st.now_ms = 32_000;
    route(&mut st, &people_packet("new", &["p2"]));
    assert!(st.dir_searches.get("old").is_none(), "stale accumulators must be dropped");
    assert!(st.dir_searches.get("new").is_some());
}

#[test]
fn dir_search_still_emits_per_packet_events() {
    // The accumulator is additive: the existing per-packet events stay.
    let mut st = SessionState::default();
    let a = route(&mut st, &people_packet("q1", &["p1"]));
    let p = emit_of(&a, "dir-people-reply").expect("event");
    assert_eq!(p["queryId"], "q1");
    assert_eq!(p["people"][0]["name"], "Ann Lee");
}

// --- transient animation handshake (the "about to land forever" fix) ---

fn anim_packet(sender: &str, anims: &[&str]) -> Value {
    let list: Vec<Value> = anims.iter().map(|a| json!({ "AnimID": a, "AnimSequenceID": 1 })).collect();
    json!({
        "name": "AvatarAnimation",
        "blocks": { "Sender": [{ "ID": sender }], "AnimationList": list }
    })
}

#[test]
fn own_transient_animation_requests_finish() {
    let me = "11111111-1111-1111-1111-111111111111";
    let mut st = SessionState { agent_id: me.into(), ..Default::default() };
    for anim in TRANSIENT_ANIMS {
        let actions = route(&mut st, &anim_packet(me, &[anim]));
        assert!(
            actions.iter().any(|a| matches!(a, Action::FinishAnim { .. })),
            "transient anim {anim} must schedule a FINISH_ANIM"
        );
    }
}

#[test]
fn own_stand_animation_needs_no_finish() {
    let me = "11111111-1111-1111-1111-111111111111";
    let mut st = SessionState { agent_id: me.into(), ..Default::default() };
    let actions = route(&mut st, &anim_packet(me, &[ANIM_AGENT_STAND]));
    assert!(actions.is_empty(), "stand is steady-state, nothing to finish");
}

#[test]
fn other_avatars_animations_are_ignored() {
    let mut st = SessionState { agent_id: "11111111-1111-1111-1111-111111111111".into(), ..Default::default() };
    let actions = route(
        &mut st,
        &anim_packet("22222222-2222-2222-2222-222222222222", &[TRANSIENT_ANIMS[0]]),
    );
    assert!(actions.is_empty(), "we only own our own animation state");
}

#[test]
fn transient_anim_id_match_is_case_insensitive() {
    let me = "11111111-1111-1111-1111-111111111111";
    let mut st = SessionState { agent_id: me.into(), ..Default::default() };
    let upper = TRANSIENT_ANIMS[0].to_ascii_uppercase();
    let actions = route(&mut st, &anim_packet(me, &[upper.as_str()]));
    assert!(actions.iter().any(|a| matches!(a, Action::FinishAnim { .. })));
}

#[test]
fn build_agent_animation_shapes_the_message() {
    let body = build_agent_animation("a", "s", ANIM_AGENT_STAND, true);
    assert_eq!(body["AgentData"][0]["AgentID"], "a");
    assert_eq!(body["AnimationList"][0]["AnimID"], ANIM_AGENT_STAND);
    assert_eq!(body["AnimationList"][0]["StartAnim"], true);
    assert!(body["PhysicalAvatarEventList"].as_array().unwrap().is_empty());
}

#[test]
fn arrival_schedules_finish_anim_and_outfit_restore() {
    let mut st = SessionState {
        agent_id: "11111111-1111-1111-1111-111111111111".into(),
        session_uuid: "22222222-2222-2222-2222-222222222222".into(),
        ..Default::default()
    };
    let pkt = json!({
        "name": "AgentMovementComplete",
        "blocks": {
            "AgentData": [{ "AgentID": st.agent_id, "SessionID": st.session_uuid }],
            "Data": [{ "Position": [128.0, 128.0, 25.0], "LookAt": [1.0, 0.0, 0.0], "RegionHandle": "0", "Timestamp": 0 }],
        }
    });
    let actions = route(&mut st, &pkt);
    assert!(actions.iter().any(|a| matches!(a, Action::FinishAnim { .. })),
        "the landing clip needs finishing even if its AvatarAnimation packet drops");
    assert!(actions.iter().any(|a| matches!(a, Action::RestoreOutfit { .. })),
        "arrival must schedule the outfit reconciliation");
}

// --- sit failure detection ---

#[test]
fn sit_failure_texts_cover_the_known_ids() {
    for id in [
        "CantSitNoRoom",
        "CantSitNoSuitableSurface",
        "SitFailCantMove",
        "SitFailNotAllowedOnLand",
        "SitFailNotSameRegion",
    ] {
        assert!(sit_failure_line(id).is_some(), "{id} must map to a friendly reason");
    }
    assert!(sit_failure_line("SomethingElse").is_none());
    assert!(sit_failure_line("").is_none());
}

fn alert_packet(alert_data: &str, info_id: &str) -> Value {
    let mut blocks = json!({
        "AlertData": [{ "Message": B64.encode(format!("{alert_data}\0").as_bytes()) }],
    });
    if !info_id.is_empty() {
        blocks["AlertInfo"] = json!([{
            "Message": B64.encode(format!("{info_id}\0").as_bytes()),
            "ExtraParams": B64.encode(b"\0"),
        }]);
    }
    json!({ "name": "AlertMessage", "blocks": blocks })
}

#[test]
fn sit_refusal_via_alert_info_clears_pending_and_reports() {
    let mut st = SessionState { sit_pending: true, ..Default::default() };
    let actions = route(&mut st, &alert_packet("", "CantSitNoRoom"));
    assert!(!st.sit_pending);
    let sit = emit_of(&actions, "sit-state").expect("sit-state");
    assert_eq!(sit["sitting"], false);
    assert!(sit["error"].as_str().unwrap().contains("No room"));
    let chat = emit_of(&actions, "chat").expect("chat line");
    assert!(chat["text"].as_str().unwrap().contains("No room"));
}

#[test]
fn sit_refusal_via_legacy_notify_prefix() {
    let mut st = SessionState { sit_pending: true, ..Default::default() };
    let actions = route(&mut st, &alert_packet("NOTIFY: SitFailNotAllowedOnLand", ""));
    assert!(!st.sit_pending);
    let sit = emit_of(&actions, "sit-state").expect("sit-state");
    assert_eq!(sit["sitting"], false);
    assert!(sit["error"].as_str().unwrap().contains("not allowed"));
}

#[test]
fn unrelated_alert_keeps_sit_pending_and_shows_raw_text() {
    let mut st = SessionState { sit_pending: true, ..Default::default() };
    let actions = route(&mut st, &alert_packet("Region restart in 5 minutes.", ""));
    assert!(st.sit_pending, "a generic alert is not a sit verdict");
    assert!(emit_of(&actions, "sit-state").is_none());
    let chat = emit_of(&actions, "chat").expect("chat line");
    assert_eq!(chat["text"], "Region restart in 5 minutes.");
}

#[test]
fn sit_refusal_without_pending_sit_only_chats() {
    // Someone else's script alert, or a stale refusal: no sit-state noise.
    let mut st = SessionState { sit_pending: false, ..Default::default() };
    let actions = route(&mut st, &alert_packet("", "CantSitNoRoom"));
    assert!(emit_of(&actions, "sit-state").is_none());
    assert!(emit_of(&actions, "chat").is_some(), "the friendly text still shows");
}

#[test]
fn a_sit_nobody_answered_is_reported_once_under_its_own_number() {
    let mut st = SessionState::default();
    let asked = st.begin_sit();
    assert!(st.sit_pending);
    let verdict = st.sit_timed_out(asked).expect("nothing came");
    assert_eq!(verdict["sitting"], false);
    assert_eq!(verdict["objectId"], "");
    assert_eq!(verdict["errorKey"], "interact.sitNoResponse");
    assert_eq!(verdict["error"], crate::uitext::english_line("interact.sitNoResponse", &json!({})));
    assert_eq!(verdict["errorArgs"], json!({}));
    assert!(!st.sit_pending, "the wait is over");
    assert_eq!(st.sit_timed_out(asked), None, "and it is said once");
}

#[test]
fn the_wait_for_one_sit_does_not_speak_for_the_next() {
    let mut st = SessionState::default();
    let first = st.begin_sit();
    let second = st.begin_sit();
    assert_ne!(first, second);
    // The first request's wait runs out while the second is still young:
    // it used to end the second's wait, and say that nothing had come.
    assert_eq!(st.sit_timed_out(first), None);
    assert!(st.sit_pending, "the second is still waited for");
    assert!(st.sit_timed_out(second).is_some());
    assert!(!st.sit_pending);
    // A number never handed out speaks for nothing.
    let third = st.begin_sit();
    assert_eq!(st.sit_timed_out(third + 1), None);
    assert_eq!(st.sit_timed_out(0), None);
    assert!(st.sit_pending);
}

#[test]
fn a_sit_that_was_answered_is_not_reported_as_unanswered() {
    const SEAT: &str = "44444444-4444-4444-4444-444444444444";
    // Approved.
    let mut st = me_state();
    let asked = st.begin_sit();
    route(&mut st, &json!({ "name": "AvatarSitResponse", "blocks": { "SitObject": [{ "ID": SEAT }] } }));
    assert!(st.sitting && !st.sit_pending);
    assert_eq!(st.sit_timed_out(asked), None);
    // Refused by name.
    let mut st = me_state();
    let asked = st.begin_sit();
    route(&mut st, &alert_packet("", "CantSitNoRoom"));
    assert!(!st.sit_pending);
    assert_eq!(st.sit_timed_out(asked), None);
}

#[test]
fn a_sit_asked_from_another_seat_leaves_that_seat_when_it_does_not_come_about() {
    const SEAT: &str = "44444444-4444-4444-4444-444444444444";
    let seated = || SessionState { sitting: true, sit_object: SEAT.into(), ..me_state() };
    // Unanswered. Only an avatar left standing used to be told, so from a
    // seat the wait never ended - and with it went on what a pending sit
    // holds back.
    let mut st = seated();
    let asked = st.begin_sit();
    let verdict = st.sit_timed_out(asked).expect("nothing came");
    assert_eq!((&verdict["sitting"], &verdict["objectId"]), (&json!(true), &json!(SEAT)));
    assert_eq!(verdict["errorKey"], "interact.sitNoResponse");
    assert!(st.sitting && !st.sit_pending);
    // Refused by name: the verdict used to say that the avatar stood.
    let mut st = seated();
    st.begin_sit();
    let actions = route(&mut st, &alert_packet("", "CantSitNoRoom"));
    let sit = emit_of(&actions, "sit-state").expect("sit-state");
    assert_eq!((&sit["sitting"], &sit["objectId"]), (&json!(true), &json!(SEAT)));
    assert_eq!(sit["errorKey"], "interact.sitNoRoom");
    assert!(st.sitting && !st.sit_pending);
    assert_eq!(st.sit_object, SEAT);
}

#[test]
fn sit_approval_completes_handshake_with_agent_sit() {
    let mut st = SessionState {
        agent_id: "11111111-1111-1111-1111-111111111111".into(),
        session_uuid: "22222222-2222-2222-2222-222222222222".into(),
        sit_pending: true,
        ..Default::default()
    };
    let actions = route(&mut st, &json!({
        "name": "AvatarSitResponse",
        "blocks": {
            "SitObject": [{ "ID": "33333333-3333-3333-3333-333333333333" }],
            "SitTransform": [{ "AutoPilot": false, "SitPosition": [0.0,0.0,0.0], "SitRotation": [0.0,0.0,0.0,1.0],
                "CameraEyeOffset": [0.0,0.0,0.0], "CameraAtOffset": [0.0,0.0,0.0], "ForceMouselook": false }],
        }
    }));
    assert!(st.sitting);
    assert!(!st.sit_pending);
    assert_eq!(st.sit_object, "33333333-3333-3333-3333-333333333333");
    let sent = actions.iter().find_map(|a| match a {
        Action::Send { name, blocks, reliable } if name == "AgentSit" => Some((blocks, reliable)),
        _ => None,
    });
    let (blocks, reliable) = sent.expect("AgentSit completes the two-phase sit");
    assert!(*reliable);
    assert_eq!(blocks["AgentData"][0]["AgentID"], st.agent_id);
    let sit = emit_of(&actions, "sit-state").expect("sit-state");
    assert_eq!(sit["sitting"], true);
}

#[test]
fn region_restart_alert_raises_its_own_event() {
    let mut st = SessionState { region_name: "Natoma".into(), ..Default::default() };
    let extra = "<?xml version=\"1.0\"?><llsd><map><key>MINUTES</key><integer>5</integer><key>NAME</key><string>Natoma</string></map></llsd>";
    let pkt = json!({
        "name": "AlertMessage",
        "blocks": {
            "AlertData": [{ "Message": B64.encode(b"\0") }],
            "AlertInfo": [{
                "Message": B64.encode(b"RegionRestartMinutes\0"),
                "ExtraParams": B64.encode(format!("{extra}\0").as_bytes()),
            }],
        }
    });
    let actions = route(&mut st, &pkt);
    let e = emit_of(&actions, "region-restart").expect("region-restart event");
    assert_eq!(e["seconds"], 300);
    assert_eq!(e["regionName"], "Natoma");
    let chat = emit_of(&actions, "chat").expect("chat record");
    assert!(chat["text"].as_str().unwrap().contains("restart"));
}

#[test]
fn region_restart_seconds_variant() {
    let mut st = SessionState { region_name: "Natoma".into(), ..Default::default() };
    let extra = "<?xml version=\"1.0\"?><llsd><map><key>SECONDS</key><integer>30</integer></map></llsd>";
    let pkt = json!({
        "name": "AlertMessage",
        "blocks": {
            "AlertData": [{ "Message": B64.encode(b"\0") }],
            "AlertInfo": [{
                "Message": B64.encode(b"RegionRestartSeconds\0"),
                "ExtraParams": B64.encode(format!("{extra}\0").as_bytes()),
            }],
        }
    });
    let actions = route(&mut st, &pkt);
    let e = emit_of(&actions, "region-restart").expect("region-restart event");
    assert_eq!(e["seconds"], 30);
    assert_eq!(e["regionName"], "Natoma", "falls back to the current region name");
}

#[test]
fn legacy_restart_text_raises_the_same_event() {
    let mut st = SessionState { region_name: "Wright Plaza".into(), ..Default::default() };
    let pkt = json!({
        "name": "AlertMessage",
        "blocks": { "AlertData": [{ "Message": B64.encode(b"/RESTART_X_MINUTES 5\0") }] }
    });
    let actions = route(&mut st, &pkt);
    let e = emit_of(&actions, "region-restart").expect("region-restart event");
    assert_eq!(e["seconds"], 300);
    assert_eq!(e["regionName"], "Wright Plaza", "legacy form carries no name; use the current region");
    let chat = emit_of(&actions, "chat").expect("chat record");
    assert!(chat["text"].as_str().unwrap().contains("restart"));

    let pkt = json!({
        "name": "AlertMessage",
        "blocks": { "AlertData": [{ "Message": B64.encode(b"/RESTART_X_SECONDS 30\0") }] }
    });
    let actions = route(&mut st, &pkt);
    assert_eq!(emit_of(&actions, "region-restart").expect("seconds variant")["seconds"], 30);
}

// --- mute list transfer ---

#[test]
fn mute_list_update_requests_xfer_from_cache_path() {
    let mut st = SessionState {
        agent_id: "11111111-1111-1111-1111-111111111111".into(),
        now_ms: 42,
        ..Default::default()
    };
    let actions = route(&mut st, &json!({
        "name": "MuteListUpdate",
        "blocks": { "MuteData": [{ "Filename": B64.encode(b"mute_agent.tmp\0") }] }
    }));
    let req = actions.iter().find_map(|a| match a {
        Action::Send { name, blocks, .. } if name == "RequestXfer" => Some(blocks),
        _ => None,
    });
    let blocks = req.expect("RequestXfer");
    // LL_PATH_CACHE. Anything else (this used to say 5) is silently
    // discarded by the sim's xfer manager and the list never arrives.
    assert_eq!(blocks["XferID"][0]["FilePath"], 4);
    assert_eq!(st.xfers.len(), 1, "the transfer must be tracked");
}

#[test]
fn abort_xfer_reports_mute_list_failure() {
    let mut st = SessionState::default();
    st.xfers.insert(7, XferIn { kind: "mute-list".into(), ..Default::default() });
    let actions = route(&mut st, &json!({
        "name": "AbortXfer",
        "blocks": { "XferID": [{ "ID": "7", "Result": -1 }] }
    }));
    assert!(st.xfers.is_empty(), "the aborted transfer must be dropped");
    let p = emit_of(&actions, "mute-list").expect("mute-list error event");
    assert_eq!(p["entries"], json!([]));
    assert!(p["error"].as_str().unwrap().contains("refused"));
}

#[test]
fn abort_xfer_for_unknown_transfer_is_silent() {
    let mut st = SessionState::default();
    let actions = route(&mut st, &json!({
        "name": "AbortXfer",
        "blocks": { "XferID": [{ "ID": "99", "Result": -1 }] }
    }));
    assert!(actions.is_empty());
}
