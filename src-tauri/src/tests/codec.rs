use super::*;

#[test]
fn zerocode_roundtrip() {
    let mut buf = vec![0x00, 0, 0, 0, 1, 0]; // the 6-byte header; encode adds the flag
    buf.extend_from_slice(&[0xFF, 0xFF, 0x00, 0x50]); // message id, with a zero byte in it on purpose
    buf.extend_from_slice(&[1, 0, 0, 0, 2, 9]); // body carrying a run of zeros
    let end = buf.len() - 1;
    let mut enc = zerocode_encode(&buf, 6, end);
    enc[0] |= FLAG_ZEROCODED;
    let dec = zerocode_expand(&enc);
    assert_eq!(dec, buf); // expand clears the flag, so we land back on the original
}

#[test]
fn zerocode_expand_wrap_form() {
    // 0x00, then another 0x00, then a count of 5, expands to 1 + 256 + 4 zeros.
    let mut pkt = vec![0x80u8, 0, 0, 0, 1, 0]; // header with the zerocoded flag set
    pkt.push(1); // a non-zero literal at offset 6 so the header stays untouched
    pkt.extend_from_slice(&[0x00, 0x00, 0x05]);
    let out = zerocode_expand(&pkt);
    // 6 header bytes + the literal 1 + (1 + 256 + 4) zeros
    assert_eq!(out.len(), 6 + 1 + 261);
    assert_eq!(&out[0..7], &[0x00, 0, 0, 0, 1, 0, 1]);
    assert!(out[7..].iter().all(|&b| b == 0));
}

#[test]
fn zerocode_expand_is_capped() {
    // A ~64KB all-zero zerocoded body must not amplify without bound.
    let mut pkt = vec![0x80u8, 0, 0, 0, 1, 0];
    pkt.extend(std::iter::repeat(0u8).take(64_000));
    let out = zerocode_expand(&pkt);
    assert!(out.len() <= 0x2000 + 256, "expanded {} bytes", out.len());
}

#[test]
fn non_finite_floats_decode_to_zero() {
    // NaN bits in an F32 field have to decode to 0.0, never JSON null.
    let nan = f32::NAN.to_le_bytes();
    let mut r = Reader::new(&nan, 0);
    assert_eq!(decode_field(FieldType::F32, &mut r).unwrap(), json!(0.0));
    // A Vec3 with even one non-finite component is zeroed whole.
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&1.0f32.to_le_bytes());
    bytes.extend_from_slice(&f32::INFINITY.to_le_bytes());
    bytes.extend_from_slice(&2.0f32.to_le_bytes());
    let mut r = Reader::new(&bytes, 0);
    assert_eq!(decode_field(FieldType::Vec3, &mut r).unwrap(), json!([0.0, 0.0, 0.0]));
}

#[test]
fn quat_packs_and_unpacks_round_trip() {
    // A quaternion with w<0 must round-trip through the packed 3-vector wire
    // form back to an equivalent rotation (w recovered as >=0, the vector negated).
    let mut out = Vec::new();
    // [x,y,z,w] with w<0, already normalized.
    let q = json!([0.2f64, 0.3, 0.4, -0.8406]);
    encode_field(FieldType::Quat, Some(&q), &mut out);
    assert_eq!(out.len(), 12); // three f32s go out on the wire
    let mut r = Reader::new(&out, 0);
    let back = decode_field(FieldType::Quat, &mut r).unwrap();
    let a = back.as_array().unwrap();
    assert_eq!(a.len(), 4);
    // w comes back non-negative, and the packed vector was negated because w<0.
    assert!(a[3].as_f64().unwrap() >= 0.0);
    assert!((a[0].as_f64().unwrap() - (-0.2)).abs() < 1e-3);
}

#[test]
fn varlen1_field_length_clamps_to_255() {
    // A Variable-1 field longer than 255 bytes must write a length byte that agrees
    // with the truncated payload rather than a wrapped length.
    let mut out = Vec::new();
    let v = json!(vec![7u8; 300]); // a byte array, so 300 raw bytes
    encode_field(FieldType::VarLen(1), Some(&v), &mut out);
    assert_eq!(out[0], 255); // the length prefix
    assert_eq!(out.len(), 1 + 255); // one prefix byte plus the truncated payload
}

#[test]
fn a_two_byte_length_is_cut_and_never_wraps() {
    // 70000 bytes went out whole behind a length of 4464: every field
    // after them was read from the middle of the text.
    let mut out = Vec::new();
    encode_field(FieldType::VarLen(2), Some(&json!(vec![7u8; 70_000])), &mut out);
    assert_eq!(&out[..2], &[0xFF, 0xFF]);
    assert_eq!(out.len(), 2 + 65_535);
    // What is written reads back whole, and a short text is not touched.
    let mut r = Reader::new(&out, 0);
    let back = decode_field(FieldType::VarLen(2), &mut r).unwrap();
    assert_eq!(B64.decode(back.as_str().unwrap()).unwrap().len(), 65_535);
    let mut short = Vec::new();
    encode_field(FieldType::VarLen(2), Some(&json!(vec![7u8; 300])), &mut short);
    assert_eq!((&short[..2], short.len()), (&[0x2C, 0x01][..], 302));
}

#[test]
fn an_address_is_four_bytes_whatever_is_handed_in() {
    let wire = |v: Option<Value>| {
        let mut out = Vec::new();
        encode_field(FieldType::IpAddr, v.as_ref(), &mut out);
        out
    };
    assert_eq!(wire(Some(json!("10.1.2.3"))), [10, 1, 2, 3]);
    // "1.2.3" went out as three bytes and "" as one.
    for none in ["1.2.3", "", "a.b.c.d", "1.2.3.4.5", "1.2.3.256"] {
        assert_eq!(wire(Some(json!(none))), [0; 4], "{none:?}");
    }
    assert_eq!(wire(None), [0; 4]);
    assert_eq!(wire(Some(json!(7))), [0; 4]);
    let mut r = Reader::new(&[10, 1, 2, 3], 0);
    assert_eq!(decode_field(FieldType::IpAddr, &mut r).unwrap(), json!("10.1.2.3"));
}

#[test]
fn a_read_past_the_end_is_none_and_moves_nothing() {
    let bytes = [1u8, 2, 3];
    let mut r = Reader::new(&bytes, 1);
    assert_eq!(r.take(usize::MAX), None, "a length that cannot be added to a place");
    assert_eq!(r.take(3), None);
    assert_eq!(r.take(2), Some(&bytes[1..]));
    assert_eq!(r.take(1), None);
    assert_eq!(r.take(0), Some(&bytes[..0]));
    assert_eq!(Reader::new(&bytes, 4).take(0), None, "a reader set past the end");
}

/// Every message the core sends is named where it is sent, and a name the
/// template does not hold is a message that never leaves, without a word.
/// The sends are read from the sources themselves: a list kept by hand
/// beside them had stopped at a part of them.
#[test]
fn every_message_sent_anywhere_in_the_core_is_in_the_template() {
    let sent = regex::Regex::new(r#"(?:send_encoded|Action::send|\bsend|\bencode)\(\s*(?:&[\w.]+,\s*)?"(\w+)"\s*,"#).unwrap();
    let mut names = std::collections::BTreeSet::new();
    for (_, text) in crate::bridge::util::core_sources() {
        names.extend(sent.captures_iter(&text).map(|found| found[1].to_string()));
    }
    let reg = template::build_registry();
    let missing: Vec<&String> = names.iter().filter(|name| reg.by_name(name).is_none()).collect();
    assert!(missing.is_empty(), "sent, and not in the template: {missing:?}");
    assert!(names.len() >= 70, "the walk found {} messages", names.len());
}

#[test]
fn the_request_for_stored_messages_goes_on_the_wire_as_the_session_builds_it() {
    use crate::bridge::session::{Action, SessionState};
    let reg = template::build_registry();
    let mut st = SessionState {
        agent_id: "11111111-1111-1111-1111-111111111111".into(),
        session_uuid: "22222222-2222-2222-2222-222222222222".into(),
        ..Default::default()
    };
    st.offline.placed = true;
    let Some(Action::Send { name, blocks, reliable }) = st.offline_messages_request(true, true) else {
        panic!("the request for the messages kept while offline");
    };
    assert!(reliable, "a request that is lost is not made again this login");
    let pkt = encode(&reg, &name, &blocks, 1, FLAG_RELIABLE).expect("encode");
    let dec = decode(&reg, &pkt).expect("decode");
    assert_eq!(dec["name"], "RetrieveInstantMessages");
    assert_eq!(dec["blocks"]["AgentData"][0]["AgentID"], "11111111-1111-1111-1111-111111111111");
    assert_eq!(dec["blocks"]["AgentData"][0]["SessionID"], "22222222-2222-2222-2222-222222222222");
}

#[test]
fn a_parcels_traffic_is_asked_and_answered_on_the_wire_as_the_session_has_it() {
    use crate::bridge::session::{parcel_dwell_request, route, Action, SessionState};
    const AGENT: &str = "11111111-1111-1111-1111-111111111111";
    const SESSION: &str = "22222222-2222-2222-2222-222222222222";
    const PARCEL: &str = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
    const NO_ID: &str = "00000000-0000-0000-0000-000000000000";
    let reg = template::build_registry();
    let off_the_wire = |name: &str, blocks: Value| {
        let pkt = encode(&reg, name, &blocks, 2, 0).expect("encode");
        decode(&reg, &pkt).expect("decode")
    };
    let mut st = SessionState { agent_id: AGENT.into(), session_uuid: SESSION.into(), ..Default::default() };
    route(&mut st, &off_the_wire("ParcelProperties", json!({
        "ParcelData": [{ "SequenceID": 1, "LocalID": 7, "OwnerID": AGENT }],
    })));

    // The question names the parcel stood on by its number and leaves
    // the id to the simulator.
    let request = parcel_dwell_request(&st).expect("a parcel is stood on");
    let pkt = encode(&reg, "ParcelDwellRequest", &request, 1, FLAG_RELIABLE).expect("encode");
    let dec = decode(&reg, &pkt).expect("decode");
    assert_eq!(dec["name"], "ParcelDwellRequest");
    assert_eq!(dec["blocks"]["AgentData"][0]["AgentID"], AGENT);
    assert_eq!(dec["blocks"]["AgentData"][0]["SessionID"], SESSION);
    assert_eq!(dec["blocks"]["Data"][0]["LocalID"], 7);
    assert_eq!(dec["blocks"]["Data"][0]["ParcelID"], NO_ID);

    // The answer, read off the wire, lands in the description of that
    // parcel.
    let actions = route(&mut st, &off_the_wire("ParcelDwellReply", json!({
        "AgentData": [{ "AgentID": AGENT }],
        "Data": [{ "LocalID": 7, "ParcelID": PARCEL, "Dwell": 123.5 }],
    })));
    let parcel = actions
        .iter()
        .find_map(|a| match a {
            Action::Emit { event, payload } if event == "parcel" => Some(payload),
            _ => None,
        })
        .expect("the parcel is said again");
    assert_eq!(parcel["localId"], 7);
    assert_eq!(parcel["parcelId"], PARCEL);
    assert_eq!(parcel["dwell"], 123.5);
}

#[test]
fn invite_group_request_roundtrips_multiple_invitees() {
    let reg = template::build_registry();
    let zero = "00000000-0000-0000-0000-000000000000";
    let blocks = json!({
        "AgentData": [{ "AgentID": "11111111-1111-1111-1111-111111111111", "SessionID": "22222222-2222-2222-2222-222222222222" }],
        "GroupData": [{ "GroupID": "33333333-3333-3333-3333-333333333333" }],
        "InviteData": [
            { "InviteeID": "44444444-4444-4444-4444-444444444444", "RoleID": zero },
            { "InviteeID": "55555555-5555-5555-5555-555555555555", "RoleID": zero },
        ],
    });
    let pkt = encode(&reg, "InviteGroupRequest", &blocks, 1, 0).expect("encode");
    let dec = decode(&reg, &pkt).expect("decode");
    assert_eq!(dec["name"], "InviteGroupRequest");
    let invites = dec["blocks"]["InviteData"].as_array().expect("InviteData");
    assert_eq!(invites.len(), 2, "InviteData is Variable: one row per invitee");
    assert_eq!(invites[0]["InviteeID"], "44444444-4444-4444-4444-444444444444");
    assert_eq!(invites[1]["RoleID"], zero, "zero RoleID = the implicit Everyone role");
}

#[test]
fn agent_animation_roundtrips_with_empty_physical_events() {
    let reg = template::build_registry();
    let blocks = crate::bridge::session::build_agent_animation(
        "11111111-1111-1111-1111-111111111111",
        "22222222-2222-2222-2222-222222222222",
        crate::bridge::session::ANIM_AGENT_STAND,
        true,
    );
    let pkt = encode(&reg, "AgentAnimation", &blocks, 1, 0).expect("encode");
    let dec = decode(&reg, &pkt).expect("decode");
    assert_eq!(dec["name"], "AgentAnimation");
    assert_eq!(
        dec["blocks"]["AnimationList"][0]["AnimID"],
        crate::bridge::session::ANIM_AGENT_STAND
    );
    assert_eq!(dec["blocks"]["AnimationList"][0]["StartAnim"], true);
}

#[test]
fn parcel_update_field_names_roundtrip() {
    // Guards the ParcelData field names that sl_update_parcel depends on.
    let reg = template::build_registry();
    let blocks = json!({
        "AgentData": [{ "AgentID": "11111111-1111-1111-1111-111111111111", "SessionID": "22222222-2222-2222-2222-222222222222" }],
        "ParcelData": [{
            "LocalID": 7, "Flags": 1, "ParcelFlags": 320, "SalePrice": 0,
            "Name": B64.encode(b"Lot\0"), "Desc": B64.encode(b"\0"),
            "MusicURL": B64.encode(b"\0"), "MediaURL": B64.encode(b"\0"),
            "MediaID": "00000000-0000-0000-0000-000000000000", "MediaAutoScale": 0,
            "GroupID": "00000000-0000-0000-0000-000000000000", "PassPrice": 0, "PassHours": 0.0,
            "Category": 0, "AuthBuyerID": "00000000-0000-0000-0000-000000000000",
            "SnapshotID": "00000000-0000-0000-0000-000000000000",
            "UserLocation": [1.0, 2.0, 3.0], "UserLookAt": [0.0, 0.0, 0.0], "LandingType": 1,
        }]
    });
    let pkt = encode(&reg, "ParcelPropertiesUpdate", &blocks, 1, 0).expect("encode");
    let dec = decode(&reg, &pkt).expect("decode");
    assert_eq!(dec["name"], "ParcelPropertiesUpdate");
    assert_eq!(dec["blocks"]["ParcelData"][0]["LocalID"], 7);
    assert_eq!(dec["blocks"]["ParcelData"][0]["ParcelFlags"], 320);
    assert_eq!(dec["blocks"]["ParcelData"][0]["LandingType"], 1);
}

#[test]
fn teleport_location_request_roundtrips() {
    let reg = template::build_registry();
    let blocks = json!({
        "AgentData": [{ "AgentID": "11111111-1111-1111-1111-111111111111", "SessionID": "22222222-2222-2222-2222-222222222222" }],
        "Info": [{ "RegionHandle": "1099511628032", "Position": [128.0, 64.0, 25.0], "LookAt": [129.0, 64.0, 25.0] }],
    });
    let pkt = encode(&reg, "TeleportLocationRequest", &blocks, 1, 0).expect("encode");
    let dec = decode(&reg, &pkt).expect("decode");
    assert_eq!(dec["blocks"]["Info"][0]["RegionHandle"], "1099511628032");
    assert_eq!(dec["blocks"]["Info"][0]["Position"][0], 128.0);
}

#[test]
fn encode_decode_chat_from_viewer() {
    let reg = template::build_registry();
    // ChatFromViewer layout: AgentData { AgentID, SessionID }, ChatData { Message(Var2), Type(U8), Channel(S32) }
    let blocks = json!({
        "AgentData": [{
            "AgentID": "11111111-1111-1111-1111-111111111111",
            "SessionID": "22222222-2222-2222-2222-222222222222"
        }],
        "ChatData": [{
            "Message": B64.encode(b"hello\0"),
            "Type": 1,
            "Channel": 0
        }]
    });
    let packet = encode(&reg, "ChatFromViewer", &blocks, 7, FLAG_RELIABLE).expect("encode");
    assert_eq!(packet[0] & FLAG_ZEROCODED, FLAG_ZEROCODED); // the template marks this one zerocoded
    let decoded = decode(&reg, &packet).expect("decode");
    assert_eq!(decoded["name"], "ChatFromViewer");
    assert_eq!(decoded["seq"], 7);
    let msg_b64 = decoded["blocks"]["ChatData"][0]["Message"].as_str().unwrap();
    assert_eq!(B64.decode(msg_b64).unwrap(), b"hello\0");
    assert_eq!(decoded["blocks"]["ChatData"][0]["Channel"], 0);
}

#[test]
fn object_grab_carries_a_surface_info_block() {
    let reg = template::build_registry();
    let surface = json!([{
        "UVCoord": [-1.0, -1.0, 0.0],
        "STCoord": [-1.0, -1.0, 0.0],
        "FaceIndex": -1,
        "Position": [0.0, 0.0, 0.0],
        "Normal": [0.0, 0.0, 0.0],
        "Binormal": [0.0, 0.0, 0.0],
    }]);
    let blocks = json!({
        "AgentData": [{
            "AgentID": "11111111-1111-1111-1111-111111111111",
            "SessionID": "22222222-2222-2222-2222-222222222222",
        }],
        "ObjectData": [{ "LocalID": 987654, "GrabOffset": [0.0, 0.0, 0.0] }],
        "SurfaceInfo": surface,
    });
    for name in ["ObjectGrab", "ObjectDeGrab"] {
        let packet = encode(&reg, name, &blocks, 3, FLAG_RELIABLE).expect("encode");
        let decoded = decode(&reg, &packet).expect("decode");
        assert_eq!(decoded["name"], name);
        let si = &decoded["blocks"]["SurfaceInfo"];
        assert_eq!(si.as_array().map(|a| a.len()), Some(1), "{name} needs exactly one SurfaceInfo");
        assert_eq!(si[0]["FaceIndex"], -1, "a touch with no click point has no face");
        assert_eq!(si[0]["UVCoord"][0], -1.0);
    }
    // ObjectGrab addresses the object by LocalID, not by key - a mismatch here is
    // why a touch would reach nothing at all.
    let packet = encode(&reg, "ObjectGrab", &blocks, 3, FLAG_RELIABLE).expect("encode");
    let decoded = decode(&reg, &packet).expect("decode");
    assert_eq!(decoded["blocks"]["ObjectData"][0]["LocalID"], 987654);
}
