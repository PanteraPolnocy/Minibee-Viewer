use super::*;
use base64::engine::general_purpose::STANDARD as B64;

#[test]
fn an_object_id_is_a_uuid_or_refused() {
    assert!(object_id_fits_request("aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"));
    assert!(object_id_fits_request("AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE"));
    for bad in [
        "",
        "not-an-id",
        "00000000-0000-0000-0000-000000000000",
        "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee</uuid><uuid>x",
        "</uuid><key>verb</key><string>x</string>",
    ] {
        assert!(!object_id_fits_request(bad), "{bad}");
    }
}

const PLACE: &str = "<?xml version=\"1.0\"?><llsd><map><key>location</key><array><real>12.5</real><real>200</real><real>25</real></array>";

#[test]
fn a_place_is_named_by_the_region_id_a_landmark_gives() {
    let body = remote_parcel_body(1000, 1001, [12.5, 200.0, 25.0], Some(" aa000000-0000-0000-0000-000000000001 ")).unwrap();
    assert_eq!(body, format!("{PLACE}<key>region_id</key><uuid>aa000000-0000-0000-0000-000000000001</uuid></map></llsd>"));
    // What the grid reads back is a place and a region id.
    let back = codec::llsd::parse(&body, "application/llsd+xml").unwrap();
    assert_eq!(back["location"], json!([12.5, 200.0, 25.0]));
    assert_eq!(back["region_id"], "aa000000-0000-0000-0000-000000000001");
    assert!(back.get("region_handle").is_none());
}

#[test]
fn a_place_without_a_region_id_is_named_by_the_regions_handle() {
    // Region 1000, 1001: its corner lies at 256000, 256256 metres, the
    // first in the upper half of the handle, most significant byte first.
    let by_handle = format!("{PLACE}<key>region_handle</key><binary encoding=\"base64\">AAPoAAAD6QA=</binary></map></llsd>");
    for none in [None, Some(""), Some("  "), Some("00000000-0000-0000-0000-000000000000")] {
        let body = remote_parcel_body(1000, 1001, [12.5, 200.0, 25.0], none).unwrap();
        assert_eq!(body, by_handle, "{none:?}");
    }
    assert_eq!(
        B64.decode("AAPoAAAD6QA=").unwrap(),
        [0x00, 0x03, 0xE8, 0x00, 0x00, 0x03, 0xE9, 0x00],
        "256000 and 256256 in four bytes each"
    );
}

#[test]
fn a_grid_position_outside_any_grid_is_held_to_its_edges() {
    let handle = |x: i64, y: i64| {
        let body = remote_parcel_body(x, y, [1.0, 2.0, 3.0], None).unwrap();
        let b64 = body.split("<binary encoding=\"base64\">").nth(1).unwrap().split("</binary>").next().unwrap().to_string();
        u64::from_be_bytes(B64.decode(b64).unwrap().try_into().unwrap())
    };
    assert_eq!(handle(-5, -1), 0);
    assert_eq!(handle(0x00FF_FFFF, 1), 0xFFFF_FF00_0000_0100);
    // Past the last region the metres would spill out of their half.
    assert_eq!(handle(0x0100_0000, 0x0100_0000), 0xFFFF_FF00_FFFF_FF00);
    assert_eq!(handle(i64::MAX, i64::MIN), 0xFFFF_FF00_0000_0000);
}

#[test]
fn a_region_id_that_is_no_id_is_refused() {
    for bad in [
        "not-an-id",
        "aa000000-0000-0000-0000-000000000001</uuid><key>x</key><uuid>",
        "aa000000-0000-0000-0000-00000000000",
    ] {
        assert_eq!(
            remote_parcel_body(1000, 1001, [1.0, 2.0, 3.0], Some(bad)),
            Err(ui_err("err.invalidRegionId", json!({}))),
            "{bad}"
        );
    }
}

#[test]
fn a_place_lookup_names_a_parcel_only_by_a_real_id() {
    let named = json!({ "parcel_id": "AA000000-0000-0000-0000-000000000009" });
    assert_eq!(
        remote_parcel_answer(&named),
        json!({ "ok": true, "parcelId": "AA000000-0000-0000-0000-000000000009" })
    );
    for none in [
        json!({ "parcel_id": "00000000-0000-0000-0000-000000000000" }),
        json!({ "parcel_id": "" }),
        json!({ "parcel_id": "not-an-id" }),
        json!({ "parcel_id": 7 }),
        json!({ "parcel": "AA000000-0000-0000-0000-000000000009" }),
        json!({}),
        Value::Null,
    ] {
        assert_eq!(remote_parcel_answer(&none), json!({ "ok": false }), "{none}");
    }
}

#[test]
fn chat_session_body_accept() {
    let b = chat_session_body("accept invitation", "abc", &[], None);
    assert!(b.contains("<string>accept invitation</string>"));
    assert!(b.contains("<uuid>abc</uuid>"));
}

#[test]
fn chat_session_body_conference_params() {
    let b = chat_session_body("start conference", "t1", &["a".into(), "b".into()], None);
    assert!(b.contains("<array><uuid>a</uuid><uuid>b</uuid></array>"));
}

#[test]
fn chat_session_body_mute() {
    let b = chat_session_body("mute update", "s", &[], Some(("agent1", Moderated::Text, true)));
    assert!(b.contains("<key>mute_info</key><map><key>text</key><boolean>1</boolean></map>"));
    assert!(b.contains("<key>agent_id</key><uuid>agent1</uuid>"));
}

#[test]
fn chat_session_body_moderates_voice_apart_from_text() {
    // Voice has a key of its own; muting it says nothing about text.
    let mute = chat_session_body("mute update", "s", &[], Some(("agent1", Moderated::Voice, true)));
    assert!(mute.contains("<key>mute_info</key><map><key>voice</key><boolean>1</boolean></map>"));
    assert!(!mute.contains("<key>text</key>"));
    let allow = chat_session_body("mute update", "s", &[], Some(("agent1", Moderated::Voice, false)));
    assert!(allow.contains("<key>voice</key><boolean>0</boolean>"));
    // What the grid reads back is the shape its moderation handler takes.
    let back = codec::llsd::parse(&mute, "application/llsd+xml").unwrap();
    assert_eq!(back["method"], "mute update");
    assert_eq!(back["params"]["mute_info"]["voice"], true);
}

#[test]
fn label_prefers_display_name() {
    let row = json!({
        "id": "x", "username": "ruth.resident", "display_name": "Ruthie",
        "is_display_name_default": false, "legacy_first_name": "Ruth", "legacy_last_name": "Resident"
    });
    assert_eq!(name_parts(&row).2,"Ruthie");
}

#[test]
fn label_falls_back_to_username_when_default() {
    let row = json!({
        "id": "x", "username": "bob.resident", "display_name": "Bob Resident",
        "is_display_name_default": true, "legacy_first_name": "Bob", "legacy_last_name": "Resident"
    });
    assert_eq!(name_parts(&row).2,"bob.resident");
}

#[test]
fn label_legacy_name_when_no_username() {
    let row = json!({ "id": "x", "legacy_first_name": "Alice", "legacy_last_name": "Wonder", "is_display_name_default": true });
    assert_eq!(name_parts(&row).2,"Alice Wonder");
}

/// A full parcel as the sim describes it, for the save round-trip tests.
fn parcel_fixture() -> Value {
    json!({
        "localId": 42, "salePrice": 1500, "name": "Beach ", "desc": "nice & <cosy>",
        "musicUrl": "http://x/s.mp3", "mediaUrl": "http://x/v.mp4",
        "mediaDesc": "clip", "mediaType": "video/mp4",
        "mediaWidth": 640, "mediaHeight": 480, "mediaAutoScale": 1, "mediaLoop": 1,
        "mediaCurrentUrl": "http://x/now", "mediaId": "aaaaaaaa-0000-0000-0000-000000000001",
        "mediaAllowNavigate": true, "mediaPreventCameraZoom": false, "mediaUrlTimeout": 12.5,
        "groupId": "bbbbbbbb-0000-0000-0000-000000000002", "passPrice": 25, "passHours": 1.5,
        "category": 3, "authBuyerId": "", "snapshotId": "cccccccc-0000-0000-0000-000000000003",
        "landingType": 2,
        "seeAvs": false, "groupAvSounds": false, "anyAvSounds": false, "obscureMoap": true,
    })
}

#[test]
fn parcel_body_carries_every_expected_field() {
    let body = parcel_update_body(&parcel_fixture(), 0x8000_0001, [1.5, 2.5, 3.5], [1.0, 0.0, 0.0]);
    // Every key the ParcelPropertiesUpdate cap accepts, plus the message flags.
    for key in [
        "flags", "local_id", "parcel_flags", "sale_price", "name", "description",
        "music_url", "media_url", "media_desc", "media_type", "media_width",
        "media_height", "auto_scale", "media_loop", "media_current_url",
        "obscure_media", "obscure_music", "media_id", "media_allow_navigate",
        "media_prevent_camera_zoom", "media_url_timeout", "group_id", "pass_price",
        "pass_hours", "category", "auth_buyer_id", "snapshot_id", "user_location",
        "user_look_at", "landing_type", "see_avs", "group_av_sounds", "any_av_sounds",
        "obscure_moap",
    ] {
        assert!(body.contains(&format!("<key>{key}</key>")), "missing key: {key}");
    }
}

#[test]
fn parcel_body_packs_u32_flags_as_network_order_binary() {
    // LLSD has no U32; it travels as 4 big-endian bytes. Getting this
    // wrong would misread every option bit on the parcel.
    let body = parcel_update_body(&parcel_fixture(), 0x8000_0001, [0.0; 3], [0.0; 3]);
    // 0x80000001 -> 80 00 00 01
    assert!(body.contains("<binary encoding=\"base64\">gAAAAQ==</binary>"), "{body}");
    // message flags 0x01 -> 00 00 00 01
    assert!(body.contains("<binary encoding=\"base64\">AAAAAQ==</binary>"), "{body}");
}

#[test]
fn parcel_body_preserves_values_verbatim_and_escapes_xml() {
    let body = parcel_update_body(&parcel_fixture(), 0, [1.5, 2.5, 3.5], [1.0, 0.0, 0.0]);
    // A trailing space in the name must survive untouched.
    assert!(body.contains("<key>name</key><string>Beach </string>"), "{body}");
    // Markup in free text is escaped, never injected.
    assert!(body.contains("nice &amp; &lt;cosy&gt;"), "{body}");
    // Media settings the UI never shows still round-trip.
    assert!(body.contains("<key>media_width</key><integer>640</integer>"));
    assert!(body.contains("<key>media_loop</key><integer>1</integer>"));
    assert!(body.contains("<key>media_url_timeout</key><real>12.5</real>"));
    // An empty UUID becomes the null id, not an empty element.
    assert!(body.contains("<key>auth_buyer_id</key><uuid>00000000-0000-0000-0000-000000000000</uuid>"));
    // The landing vectors keep full precision.
    assert!(body.contains("<key>user_location</key><array><real>1.5</real><real>2.5</real><real>3.5</real></array>"));
}

#[test]
fn parcel_body_defaults_the_avatar_trio_to_allowed_when_absent() {
    // Sims that never sent SeeAVs/AnyAVSounds/GroupAVSounds leave them out;
    // saving must not read that silence as "deny".
    let body = parcel_update_body(&json!({ "localId": 1 }), 0, [0.0; 3], [0.0; 3]);
    assert!(body.contains("<key>see_avs</key><boolean>1</boolean>"), "{body}");
    assert!(body.contains("<key>any_av_sounds</key><boolean>1</boolean>"), "{body}");
    assert!(body.contains("<key>group_av_sounds</key><boolean>1</boolean>"), "{body}");
    // ...while the explicit false from the sim is honoured.
    let off = parcel_update_body(&parcel_fixture(), 0, [0.0; 3], [0.0; 3]);
    assert!(off.contains("<key>see_avs</key><boolean>0</boolean>"), "{off}");
    assert!(off.contains("<key>obscure_moap</key><boolean>1</boolean>"), "{off}");
}

#[test]
fn cap_endpoint_adds_slash() {
    assert_eq!(cap_endpoint("https://x/cap/a"), "https://x/cap/a/");
    assert_eq!(cap_endpoint("https://x/cap/a/"), "https://x/cap/a/");
}

#[test]
fn notes_put_body_is_single_key_and_escaped() {
    let body = notes_put_body("likes <cats> & \"dogs\"");
    assert_eq!(
        body,
        "<?xml version=\"1.0\"?><llsd><map><key>notes</key><string>likes &lt;cats&gt; &amp; \"dogs\"</string></map></llsd>"
    );
    assert!(notes_put_body("").contains("<string></string>"));
    let parsed = crate::codec::llsd::parse(&notes_put_body("hello"), "application/llsd+xml").unwrap();
    assert_eq!(parsed["notes"], "hello");
}

#[test]
fn name_parts_splits_display_and_username() {
    let row = json!({
        "id": "x", "username": "ruth.resident", "display_name": "Ruthie",
        "is_display_name_default": false, "legacy_first_name": "Ruth", "legacy_last_name": "Resident"
    });
    assert_eq!(name_parts(&row), ("Ruthie".into(), "ruth.resident".into(), "Ruthie".into()));
    // A default display name gives no display, so the label falls back to username.
    let row2 = json!({ "id": "y", "username": "bob.resident", "display_name": "Bob Resident", "is_display_name_default": true });
    assert_eq!(name_parts(&row2), (String::new(), "bob.resident".into(), "bob.resident".into()));
}

const RUTH: &str = "aaaaaaaa-0000-0000-0000-000000000001";
const BOB: &str = "aaaaaaaa-0000-0000-0000-000000000002";
const CAT: &str = "aaaaaaaa-0000-0000-0000-000000000003";
const DAN: &str = "aaaaaaaa-0000-0000-0000-000000000004";

fn names_answer() -> Value {
    json!({
        "agents": [
            { "id": RUTH, "username": "ruth.resident", "display_name": "Ruthie", "is_display_name_default": false },
            { "agent_id": BOB, "username": "bob.resident", "display_name": "Bob Resident", "is_display_name_default": true },
        ],
        "bad_ids": [CAT],
    })
}

#[test]
fn a_names_answer_gives_a_row_for_each_name_in_it() {
    assert_eq!(
        named_rows(200, &names_answer()),
        vec![
            json!({ "id": RUTH, "name": "Ruthie", "displayName": "Ruthie", "userName": "ruth.resident" }),
            json!({ "id": BOB, "name": "bob.resident", "displayName": "", "userName": "bob.resident" }),
        ]
    );
    // A row that names nobody, or gives nobody a name, is no row.
    let odd = json!({ "agents": [
        { "username": "nobody.resident" },
        { "id": CAT },
        { "id": CAT, "username": "  " },
        "not a row",
        { "id": RUTH, "username": "ruth.resident" },
    ] });
    assert_eq!(
        named_rows(299, &odd),
        vec![json!({ "id": RUTH, "name": "ruth.resident", "displayName": "", "userName": "ruth.resident" })]
    );
    for no_list in [Value::Null, json!([]), json!("agents"), json!({ "agents": RUTH }), json!({ "bad_ids": [RUTH] })] {
        assert!(named_rows(200, &no_list).is_empty(), "{no_list}");
    }
}

#[test]
fn an_answer_that_is_no_success_names_nobody() {
    for status in [0, 199, 300, 304, 404, 429, 500, 503] {
        assert!(named_rows(status, &names_answer()).is_empty(), "{status}");
    }
}

#[test]
fn every_id_left_without_a_name_is_one_to_ask_the_old_way() {
    let asked = |ids: &[&str]| ids.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let rows = named_rows(200, &names_answer());
    // Listed as unknown, or simply left out of the answer.
    assert_eq!(ids_without_a_name(&asked(&[RUTH, CAT, BOB, DAN]), &rows), asked(&[CAT, DAN]));
    // A request that failed named nobody: all of it is still to ask.
    assert_eq!(ids_without_a_name(&asked(&[RUTH, BOB]), &[]), asked(&[RUTH, BOB]));
    // The case an id is written in makes no other resident of it.
    let shouted = RUTH.to_ascii_uppercase();
    assert!(ids_without_a_name(&asked(&[shouted.as_str()]), &rows).is_empty());
    let loud = named_rows(200, &json!({ "agents": [{ "id": shouted, "username": "ruth.resident" }] }));
    assert!(ids_without_a_name(&asked(&[RUTH]), &loud).is_empty());
    // Nobody is behind the null id, or behind none at all.
    assert_eq!(
        ids_without_a_name(&asked(&["00000000-0000-0000-0000-000000000000", "", CAT]), &rows),
        asked(&[CAT])
    );
}

fn caps_from(pairs: &[(&str, &str)]) -> std::collections::HashMap<String, String> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

/// The English of an assessment line, or "" when there is none.
fn text(line: &Option<UiText>) -> String {
    line.as_ref().map(|l| l.text.clone()).unwrap_or_default()
}

fn key(line: &Option<UiText>) -> String {
    line.as_ref().map(|l| l.key.clone()).unwrap_or_default()
}

#[test]
fn assess_no_caps_is_total_failure() {
    let (ok, title, detail) = assess_caps(None);
    assert!(!ok);
    assert_eq!(text(&title), "Region features failed to load");
    assert_eq!(key(&title), "caps.failedTitle");
    assert_eq!(key(&detail), "caps.failedDetail");
    let empty = caps_from(&[]);
    assert_eq!(text(&assess_caps(Some(&empty)).1), "Region features failed to load");
}

#[test]
fn assess_missing_event_queue_warns() {
    let caps = caps_from(&[("GetDisplayNames", "http://x/n"), ("RemoteParcelRequest", "http://x/p")]);
    let (ok, title, detail) = assess_caps(Some(&caps));
    assert!(!ok);
    assert_eq!(text(&title), "Live updates unavailable");
    assert_eq!(key(&title), "caps.noEventQueueTitle");
    assert_eq!(key(&detail), "caps.noEventQueueDetail");
}

#[test]
fn assess_blank_event_queue_url_counts_as_missing() {
    // A cap key that's present but has an empty URL still isn't usable.
    let caps = caps_from(&[("EventQueueGet", "   "), ("GetDisplayNames", "http://x/n"), ("RemoteParcelRequest", "http://x/p")]);
    assert_eq!(text(&assess_caps(Some(&caps)).1), "Live updates unavailable");
}

#[test]
fn assess_minor_missing_is_named() {
    let caps = caps_from(&[("EventQueueGet", "http://x/eq"), ("RemoteParcelRequest", "http://x/p")]);
    let (ok, title, detail) = assess_caps(Some(&caps));
    assert!(!ok);
    assert_eq!(text(&title), "Some region features unavailable");
    assert_eq!(key(&title), "caps.title");
    assert!(text(&detail).contains("resident names"));
    assert!(!text(&detail).contains("land / parcel info"));
    assert_eq!(key(&detail), "caps.minorNames");
    // Each combination has a line of its own, so a translation can phrase it.
    let land_only = caps_from(&[("EventQueueGet", "http://x/eq"), ("GetDisplayNames", "http://x/n")]);
    assert_eq!(key(&assess_caps(Some(&land_only)).2), "caps.minorLand");
    let both = caps_from(&[("EventQueueGet", "http://x/eq")]);
    let (_, _, detail) = assess_caps(Some(&both));
    assert_eq!(key(&detail), "caps.minorNamesAndLand");
    assert!(text(&detail).contains("resident names") && text(&detail).contains("land / parcel info"));
}

#[test]
fn a_queue_that_is_down_reads_as_a_region_without_one() {
    let healthy = caps_from(&[
        ("EventQueueGet", "http://x/eq"),
        ("GetDisplayNames", "http://x/n"),
        ("RemoteParcelRequest", "http://x/p"),
    ]);
    let down = caps_with_the_queue_down(&healthy);
    assert_eq!(down, caps_from(&[("GetDisplayNames", "http://x/n"), ("RemoteParcelRequest", "http://x/p")]));
    let (ok, title, detail) = assess_caps(Some(&down));
    assert!(!ok);
    assert_eq!(key(&title), "caps.noEventQueueTitle");
    assert_eq!(key(&detail), "caps.noEventQueueDetail");
    // What the session holds is left as it was: the queue may answer again.
    assert!(assess_caps(Some(&healthy)).0);
    // Live updates are what is named, whatever else the region lacks.
    let poor = caps_from(&[("EventQueueGet", "http://x/eq"), ("GetDisplayNames", "http://x/n")]);
    assert_eq!(key(&assess_caps(Some(&caps_with_the_queue_down(&poor))).1), "caps.noEventQueueTitle");
    // A queue that is gone for good is that very assessment.
    let (ok, title, detail) = assess_queue_down(&down, false);
    assert!(!ok);
    assert_eq!(key(&title), "caps.noEventQueueTitle");
    assert_eq!(key(&detail), "caps.noEventQueueDetail");
}

#[test]
fn a_queue_still_asked_is_not_said_to_need_a_new_login() {
    let healthy = caps_from(&[
        ("EventQueueGet", "http://x/eq"),
        ("GetDisplayNames", "http://x/n"),
        ("RemoteParcelRequest", "http://x/p"),
    ]);
    let left = caps_with_the_queue_down(&healthy);
    let (ok, title, detail) = assess_queue_down(&left, true);
    assert!(!ok);
    assert_eq!(key(&title), "caps.noEventQueueTitle");
    assert_eq!(key(&detail), "caps.eventQueueDownDetail");
    // The line says that it is asked on, and does not make a new login the
    // only way out, as the line for a queue that is gone does.
    assert!(text(&detail).contains("keeps trying"));
    assert!(!text(&detail).contains("until you relog"));
    assert!(text(&assess_queue_down(&left, false).2).contains("until you relog"));
    // Whatever else the region lacks, the queue is what is named.
    let poor = caps_with_the_queue_down(&caps_from(&[("EventQueueGet", "http://x/eq"), ("GetDisplayNames", "http://x/n")]));
    let (_, title, detail) = assess_queue_down(&poor, true);
    assert_eq!(key(&title), "caps.noEventQueueTitle");
    assert_eq!(key(&detail), "caps.eventQueueDownDetail");
    // A region whose only capability was the queue has none left: that is
    // the total failure, asked on or not.
    let alone = caps_with_the_queue_down(&caps_from(&[("EventQueueGet", "http://x/eq")]));
    let (ok, title, detail) = assess_queue_down(&alone, true);
    assert!(!ok);
    assert_eq!(key(&title), "caps.failedTitle");
    assert_eq!(key(&detail), "caps.failedDetail");
}

#[test]
fn assess_full_caps_is_healthy() {
    let caps = caps_from(&[
        ("EventQueueGet", "http://x/eq"),
        ("GetDisplayNames", "http://x/n"),
        ("RemoteParcelRequest", "http://x/p"),
    ]);
    let (ok, title, detail) = assess_caps(Some(&caps));
    assert!(ok);
    assert!(title.is_none());
    assert!(detail.is_none());
}
