use super::*;

#[test]
fn what_was_kept_of_the_regions_next_door_goes_with_the_session() {
    let (payload, ua) = crate::bridge::state::version_payload("Minibee-Viewer Test", 1, 2, 3, 456);
    let state = AppState::new(payload, ua);
    state.neighbour_voice.lock().unwrap().insert(
        "203.0.113.7:13001".into(),
        (1000, 1001, "https://sim.example/cap/provision".into(), "https://sim.example/cap/signal".into()),
    );
    *state.active_session.lock().unwrap() = Some("ended".into());

    assert!(detach_all_sessions(&state).is_empty());
    assert!(state.active_session.lock().unwrap().is_none());
    assert!(state.neighbour_voice.lock().unwrap().is_empty());
}

#[test]
fn a_session_is_not_resumed_once_the_user_has_logged_out() {
    assert!(resumed_after_logout(true, false));
    // A reconnect whose login is still stashed goes on, and a login made
    // by hand is no resuming, whatever is stashed.
    assert!(!resumed_after_logout(true, true));
    assert!(!resumed_after_logout(false, false));
    assert!(!resumed_after_logout(false, true));
}

#[test]
fn an_autoreturn_past_what_the_message_holds_arrives_as_its_largest_number() {
    const AGENT: &str = "11111111-1111-1111-1111-111111111111";
    const SESSION: &str = "22222222-2222-2222-2222-222222222222";
    let reg = crate::codec::template::build_registry();
    // The minutes as the grid reads them off the message.
    let arrives = |minutes: i64| {
        let request = autoreturn_request(AGENT, SESSION, 7, minutes);
        let packet = crate::codec::encode(&reg, "ParcelSetOtherCleanTime", &request, 1, 0).unwrap();
        let arrived = crate::codec::decode(&reg, &packet).unwrap();
        assert_eq!(arrived["blocks"]["AgentData"][0], json!({ "AgentID": AGENT, "SessionID": SESSION }));
        assert_eq!(arrived["blocks"]["ParcelData"][0]["LocalID"], 7);
        arrived["blocks"]["ParcelData"][0]["OtherCleanTime"].as_i64().unwrap()
    };
    assert_eq!((arrives(90), arrives(0), arrives(-5)), (90, 0, 0));
    let most = i32::MAX as i64;
    assert_eq!(arrives(most), most);
    // One more used to arrive as a negative number, and 2^32 as 0: off.
    assert_eq!((arrives(most + 1), arrives(1 << 32), arrives(i64::MAX)), (most, most, most));
}

#[test]
fn a_lure_is_followed_as_the_kind_it_is() {
    const AGENT: &str = "11111111-1111-1111-1111-111111111111";
    const SESSION: &str = "22222222-2222-2222-2222-222222222222";
    const LURE: &str = "33333333-3333-3333-3333-333333333333";
    let reg = crate::codec::template::build_registry();
    // The flags as the grid reads them off the message.
    let arrives = |godlike: bool| {
        let request = lure_request(AGENT, SESSION, LURE, godlike);
        let packet = crate::codec::encode(&reg, "TeleportLureRequest", &request, 1, 0).unwrap();
        let arrived = crate::codec::decode(&reg, &packet).unwrap();
        let info = &arrived["blocks"]["Info"][0];
        assert_eq!((&info["AgentID"], &info["SessionID"], &info["LureID"]), (&json!(AGENT), &json!(SESSION), &json!(LURE)));
        info["TeleportFlags"].as_u64().unwrap()
    };
    // An ordinary lure: bit 2 and nothing else.
    assert_eq!(arrives(false), 4);
    // A summons: bit 8, and bit 11 for a trip that cannot be cancelled.
    // It used to carry the ordinary lure's bit as well (2308).
    assert_eq!(arrives(true), 256 + 2048);
}

#[test]
fn a_parcel_command_acts_only_on_the_parcel_stood_on() {
    assert_eq!(parcel_is_stood_on(Some(7), 7), Ok(()));
    // A parcel walked off since, or one of another region with the form
    // still open.
    assert_eq!(parcel_is_stood_on(Some(8), 7), Err(land_data_stale()));
    // No parcel known: right after a teleport, before the place arrived
    // at has said which parcel this is. Nothing is sent on a guess.
    assert_eq!(parcel_is_stood_on(None, 7), Err(land_data_stale()));
    // No parcel named, whatever the engine holds.
    assert_eq!(parcel_is_stood_on(Some(0), 0), Err(land_data_stale()));
    assert_eq!(parcel_is_stood_on(Some(-1), -1), Err(land_data_stale()));
    assert_eq!(parcel_is_stood_on(None, 0), Err(land_data_stale()));
}

#[test]
fn a_parcel_is_changed_only_where_the_page_saw_it() {
    const HERE: &str = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";
    const LEFT: &str = "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb";
    let held = |region_id: &str, local_id: i64| ParcelSnapshot {
        region_id: region_id.into(),
        local_id,
        ..Default::default()
    };
    let other_region = || Err(ui_err("err.landDataOtherRegion", json!({})));
    let here = held(HERE, 7);
    assert_eq!(parcel_is_the_one_meant(Some(&here), HERE, 7), Ok(()));
    // An id is the same however it is spelt.
    assert_eq!(parcel_is_the_one_meant(Some(&here), &HERE.to_uppercase(), 7), Ok(()));
    // A parcel of the region left, numbered like the one stood on.
    assert_eq!(parcel_is_the_one_meant(Some(&here), LEFT, 7), other_region());
    // The region arrived at has yet to name itself, so its parcel is held
    // with no region: a form of the region left still names its own, and
    // what the page was shown of the new parcel names none either.
    let unnamed = held("", 7);
    assert_eq!(parcel_is_the_one_meant(Some(&unnamed), LEFT, 7), other_region());
    assert_eq!(parcel_is_the_one_meant(Some(&unnamed), "", 7), Ok(()));
    // No region named is no leave to change a parcel of a named one.
    assert_eq!(parcel_is_the_one_meant(Some(&here), "", 7), other_region());
    // A parcel walked off since, whatever the region.
    assert_eq!(parcel_is_the_one_meant(Some(&here), HERE, 8), Err(land_data_stale()));
    assert_eq!(parcel_is_the_one_meant(Some(&here), LEFT, 8), Err(land_data_stale()));
    // No parcel known: nothing is changed on a guess.
    assert_eq!(parcel_is_the_one_meant(None, HERE, 7), Err(land_data_stale()));
    assert_eq!(parcel_is_the_one_meant(None, "", 7), Err(land_data_stale()));
    // No parcel named, whatever is held.
    assert_eq!(parcel_is_the_one_meant(Some(&held(HERE, 0)), HERE, 0), Err(land_data_stale()));
    assert_eq!(parcel_is_the_one_meant(Some(&held(HERE, -1)), HERE, -1), Err(land_data_stale()));
}

#[test]
fn cargo_lock_parses_into_name_version_pairs() {
    let lock = "version = 4\n\n[[package]]\nname = \"serde\"\nversion = \"1.0.200\"\nsource = \"x\"\n\n[[package]]\nname = \"tokio\"\nversion = \"1.40.0\"\n";
    assert_eq!(
        parse_cargo_lock(lock),
        vec![("serde".into(), "1.0.200".into()), ("tokio".into(), "1.40.0".into())]
    );
    // The real embedded lock: plenty of crates, and never the app itself.
    let all = app_packages().unwrap();
    let rust = all["rust"].as_array().unwrap();
    assert!(rust.len() > 100, "a Tauri app pulls in hundreds of crates");
    assert!(rust.iter().any(|p| p["name"] == "tauri"));
    assert!(rust.iter().all(|p| p["name"] != "minibee-viewer"));
    let node = all["node"].as_array().unwrap();
    assert!(node.iter().any(|p| p["name"] == "typescript"));
    assert!(!all["templateVersion"].as_str().unwrap().is_empty());
}

#[tokio::test]
async fn a_parcel_stream_is_played_only_from_a_public_http_address() {
    async fn checked(url: &str) -> Value {
        bridge_check_stream_url(url.to_string()).await.unwrap()
    }
    // Addresses written out, so nothing here is looked up or connected to.
    for url in [
        "http://127.0.0.1/",
        "http://10.0.0.1/a",
        "http://192.168.0.5/a",
        "http://169.254.169.254/",
        "http://[::1]/",
        "http://[::ffff:10.0.0.1]/a",
        "http://localhost:8000/stream",
        "file:///etc/passwd",
        "ftp://8.8.8.8/a",
        // The same loopback address in the other ways a URL can spell it.
        "http://0x7f.1/",
        "http://2130706433/",
        "http://8.8.8.8@127.0.0.1/",
        // No absolute URL: a page would read these against its own address.
        "//10.0.0.1/a",
        "stream.mp3",
        "",
    ] {
        let answer = checked(url).await;
        assert_eq!(answer["allowed"], false, "{url}");
        assert!(answer.get("url").is_none(), "{url}");
        assert!(!answer["reason"].as_str().unwrap_or("").is_empty(), "{url}");
    }
    let answer = checked("https://8.8.8.8/stream").await;
    assert_eq!(answer["allowed"], true);
    assert_eq!(answer["url"], "https://8.8.8.8/stream");
    // The player gets the URL as it was read here, not as it was written.
    assert_eq!(checked("HTTP://8.8.8.8:80/a b").await["url"], "http://8.8.8.8/a%20b");
}

#[test]
fn inventory_offer_bucket_is_type_then_uuid() {
    let b = inventory_offer_bucket(10, "aa000000-0000-0000-0000-000000000001");
    assert_eq!(b.len(), 17);
    assert_eq!(b[0], 10); // LSL text
    assert_eq!(b[1], 0xAA);
    assert_eq!(b[16], 0x01);
    // Out-of-range types clamp into a byte instead of wrapping.
    assert_eq!(inventory_offer_bucket(300, "aa000000-0000-0000-0000-000000000001")[0], 255);
    assert_eq!(inventory_offer_bucket(-5, "aa000000-0000-0000-0000-000000000001")[0], 0);
}

#[test]
fn people_query_dots_to_spaces() {
    assert_eq!(people_query("john.doe"), "john doe");
    assert_eq!(people_query("  Alice   Liddell "), "Alice Liddell");
    assert_eq!(people_query("first.last.resident"), "first last resident");
}

fn rows(n: usize) -> Vec<Value> {
    (0..n).map(|i| json!({ "id": i })).collect()
}

#[test]
fn dir_result_payload_within_one_page() {
    let p = dir_result_payload("q1", rows(37), 0, 0, None);
    assert_eq!(p["results"].as_array().unwrap().len(), 37);
    assert_eq!(p["hasMore"], false);
    assert_eq!(p["queryId"], "q1");
    assert_eq!(p["statusText"], "");
}

#[test]
fn dir_result_payload_trims_the_overflow_sentinel() {
    // The server sends 101 rows to say "another page exists"; the 101st is
    // a flag, not a result.
    let p = dir_result_payload("q1", rows(DIR_PAGE + 1), 0, 0, None);
    assert_eq!(p["results"].as_array().unwrap().len(), DIR_PAGE);
    assert_eq!(p["hasMore"], true);
    assert_eq!(p["nextStart"], DIR_PAGE as i64);
}

#[test]
fn dir_result_payload_advances_next_start_from_the_requested_page() {
    let p = dir_result_payload("q1", rows(DIR_PAGE + 1), 0, 200, None);
    assert_eq!(p["nextStart"], 300);
}

#[test]
fn dir_result_payload_empty_page() {
    let p = dir_result_payload("q1", rows(0), 0, 0, None);
    assert_eq!(p["results"].as_array().unwrap().len(), 0);
    assert_eq!(p["hasMore"], false);
}

#[test]
fn dir_wait_ends_on_a_full_page_on_silence_or_at_the_deadline() {
    let ms = Duration::from_millis;
    // No packet yet: wait, but only as long as the deadline.
    assert!(!dir_wait_over(None, 10_000, ms(120)));
    assert!(!dir_wait_over(None, 10_000, ms(7_999)));
    assert!(dir_wait_over(None, 10_000, ms(8_000)));
    // Rows still coming in: wait. Quiet for a while: that was all of it.
    assert!(!dir_wait_over(Some((30, 9_900)), 10_000, ms(500)));
    assert!(!dir_wait_over(Some((30, 9_301)), 10_000, ms(900)));
    assert!(dir_wait_over(Some((30, 9_300)), 10_000, ms(900)));
    // A full page (the overflow row included) needs no more waiting.
    assert!(!dir_wait_over(Some((DIR_PAGE, 10_000)), 10_000, ms(240)));
    assert!(dir_wait_over(Some((DIR_PAGE + 1, 10_000)), 10_000, ms(240)));
    // The system clock was set back an hour in the middle of the search:
    // silence can no longer be told, and the deadline still holds.
    assert!(!dir_wait_over(Some((30, 3_610_000)), 10_000, ms(7_999)));
    assert!(dir_wait_over(Some((30, 3_610_000)), 10_000, ms(8_000)));
}

#[test]
fn access_entry_expiry_keeps_an_existing_absolute_time() {
    // Re-saving a list must not extend anyone's ban.
    let e = json!({ "id": "x", "time": 1_700_000_000, "hours": 5.0 });
    assert_eq!(access_entry_expiry(&e, 1_800_000_000), 1_700_000_000);
}

#[test]
fn access_entry_expiry_turns_hours_into_absolute_time() {
    let e = json!({ "id": "x", "time": 0, "hours": 2.0 });
    assert_eq!(access_entry_expiry(&e, 1_000_000), 1_000_000 + 7200);
    // Fractional hours round down to whole seconds.
    let e = json!({ "id": "x", "hours": 0.5 });
    assert_eq!(access_entry_expiry(&e, 1_000_000), 1_000_000 + 1800);
}

#[test]
fn access_entry_expiry_defaults_to_permanent() {
    assert_eq!(access_entry_expiry(&json!({ "id": "x" }), 1_000_000), 0);
    assert_eq!(access_entry_expiry(&json!({ "id": "x", "time": 0 }), 1_000_000), 0);
    assert_eq!(access_entry_expiry(&json!({ "id": "x", "hours": 0.0 }), 1_000_000), 0);
    assert_eq!(access_entry_expiry(&json!({ "id": "x", "hours": -3.0 }), 1_000_000), 0);
    // A negative/zero absolute time means "no expiry", not "in the past".
    assert_eq!(access_entry_expiry(&json!({ "id": "x", "time": -5 }), 1_000_000), 0);
    // A broken clock must never manufacture a short ban out of "permanent".
    assert_eq!(access_entry_expiry(&json!({ "id": "x", "hours": 2.0 }), 0), 0);
}

#[test]
fn offer_response_dialogs_map_to_offer_plus_one_and_two() {
    assert_eq!(offer_response_dialog(false, false, true), 5);
    assert_eq!(offer_response_dialog(false, false, false), 6);
    assert_eq!(offer_response_dialog(false, true, true), 10);
    assert_eq!(offer_response_dialog(false, true, false), 11);
    // Group-notice attachments win regardless of the task flag.
    assert_eq!(offer_response_dialog(true, false, true), 33);
    assert_eq!(offer_response_dialog(true, true, false), 34);
}

#[test]
fn linden_amounts_stay_inside_s32() {
    // Payments start at 1, prices at 0; both stop at what an S32 can hold.
    assert_eq!(linden_amount(1, 1), Ok(1));
    assert_eq!(linden_amount(i32::MAX as i64, 1), Ok(i32::MAX as i64));
    assert!(linden_amount(0, 1).is_err());
    assert!(linden_amount(-5, 1).is_err());
    assert_eq!(linden_amount(0, 0), Ok(0));
    assert!(linden_amount(-1, 0).is_err());
    // One past S32: the codec's `as i32` would have made this L$-2147483648.
    let past = linden_amount(i32::MAX as i64 + 1, 1).unwrap_err();
    assert_eq!(crate::uitext::plain(&past), "L$ amount must be between 1 and 2147483647");
    let line = UiText::decode(&past).unwrap();
    assert_eq!(line.key, "err.lindenAmountRange");
    assert_eq!(line.args, json!({ "min": 1, "max": i32::MAX }));
    assert!(linden_amount(i32::MAX as i64 + 1, 0).is_err());
    assert!(linden_amount(i64::MAX, 1).is_err());
    // The object-pay path takes the absolute value first; i64::MIN has none.
    assert!(linden_amount(i64::MIN.checked_abs().unwrap_or(i64::MAX), 1).is_err());
    assert_eq!(linden_amount((-25i64).checked_abs().unwrap_or(i64::MAX), 1), Ok(25));
}

/// The text of a Variable field as it was handed to the encoder.
fn sent_text(field: &Value) -> String {
    let bytes = B64.decode(field.as_str().unwrap()).unwrap();
    assert_eq!(bytes.last(), Some(&0), "the text ends in a NUL");
    String::from_utf8(bytes[..bytes.len() - 1].to_vec()).unwrap()
}

/// The cut `message_pieces` makes, written out byte by byte to hold it
/// against. For limits no narrower than a character.
fn pieces_by_hand(text: &str, max: usize) -> Vec<String> {
    let bytes = text.as_bytes();
    let (mut pos, mut out) = (0, Vec::new());
    while bytes.len() - pos > max {
        let mut n = max;
        while n > 0 && bytes[pos + n] != b' ' {
            n -= 1;
        }
        if n == 0 {
            n = max;
            while n > 0 && bytes[pos + n] & 0xC0 == 0x80 {
                n -= 1;
            }
        }
        assert!(n > 0);
        out.push(String::from_utf8(bytes[pos..pos + n].to_vec()).unwrap());
        pos += n;
    }
    if pos < bytes.len() || out.is_empty() {
        out.push(text[pos..].to_string());
    }
    out
}

#[test]
fn a_text_too_long_for_one_message_goes_out_in_pieces() {
    // What fits is one message, and so is nothing at all.
    assert_eq!(message_pieces("hello", 10), ["hello"]);
    assert_eq!(message_pieces("0123456789", 10), ["0123456789"]);
    assert_eq!(message_pieces("", 10), [""]);
    // One byte too many: the cut falls in front of the last space that
    // leaves the piece within the limit, and that space opens the next.
    assert_eq!(message_pieces("one two three", 10), ["one two", " three"]);
    assert_eq!(message_pieces("0123456789 ab", 10), ["0123456789", " ab"]);
    // The space a piece opens with is no place to cut it again.
    assert_eq!(message_pieces("a bcdefghijklm", 10), ["a", " bcdefghij", "klm"]);
    // No space in reach: between two characters, never inside one.
    assert_eq!(message_pieces("abcdefghijklmnopqrstuvwxyz", 10), ["abcdefghij", "klmnopqrst", "uvwxyz"]);
    assert_eq!(message_pieces(&"\u{105}".repeat(6), 5), ["\u{105}\u{105}"; 3]);
    assert_eq!(message_pieces(&"\u{1F600}".repeat(3), 6), ["\u{1F600}"; 3]);
    // A limit narrower than a character still ends: each goes out whole.
    assert_eq!(message_pieces("\u{105}\u{119}", 1), ["\u{105}", "\u{119}"]);
    assert_eq!(message_pieces("ab", 0), ["a", "b"]);

    // Texts of every shape, against the same cut written out by hand.
    let alphabet = ["a", "b", " ", "\u{105}", "\u{20AC}", "\u{1F600}"];
    let mut seed: u32 = 12345;
    let mut next = move || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 16) as usize
    };
    for _ in 0..4000 {
        let text: String = (0..next() % 48).map(|_| alphabet[next() % alphabet.len()]).collect();
        let max = 4 + next() % 9;
        let pieces = message_pieces(&text, max);
        assert_eq!(pieces, pieces_by_hand(&text, max), "{text:?} in pieces of {max}");
        assert_eq!(pieces.concat(), text);
        assert!(pieces.iter().all(|piece| piece.len() <= max), "{text:?} in pieces of {max}");
    }
}

#[test]
fn a_line_from_the_chat_box_names_its_channel_or_goes_to_the_usual_one() {
    let said = |text: &str, channel: i64, named: bool| -> Result<ChatLine, String> {
        Ok(ChatLine { text: text.to_string(), channel, named })
    };
    // Plain chat, an emote, and anything else with no number behind the slash.
    assert_eq!(parse_chat_channel("hello there", 0, 9), said("hello there", 0, false));
    assert_eq!(parse_chat_channel("/me waves", 0, 9), said("/me waves", 0, false));
    assert_eq!(parse_chat_channel("/ 5 x", 0, 9), said("/ 5 x", 0, false));
    assert_eq!(parse_chat_channel("/-", 0, 9), said("/-", 0, false));
    assert_eq!(parse_chat_channel("/-x", 0, 9), said("/-x", 0, false));
    assert_eq!(parse_chat_channel("/+5 x", 0, 9), said("/+5 x", 0, false));
    assert_eq!(parse_chat_channel("", 0, 9), said("", 0, false));
    assert_eq!(parse_chat_channel("hello", 12, 9), said("hello", 12, false));
    // A number behind the slash is the channel, with a blank after it or without.
    assert_eq!(parse_chat_channel("/5 open", 0, 9), said("open", 5, true));
    assert_eq!(parse_chat_channel("/33foo", 0, 9), said("foo", 33, true));
    assert_eq!(parse_chat_channel("/5   open the door ", 0, 9), said("open the door ", 5, true));
    assert_eq!(parse_chat_channel("/5", 0, 9), said("", 5, true));
    assert_eq!(parse_chat_channel("/-77 open", 0, 9), said("open", -77, true));
    assert_eq!(parse_chat_channel("/007 x", 0, 9), said("x", 7, true));
    assert_eq!(parse_chat_channel("/0 hello", 3, 9), said("hello", 0, true));
    // Both ends of what a channel can be.
    assert_eq!(parse_chat_channel("/2147483647 x", 0, 9), said("x", i32::MAX as i64, true));
    assert_eq!(parse_chat_channel("/-2147483648 x", 0, 9), said("x", i32::MIN as i64, true));
    // Two slashes stand for the channel the last such line named.
    assert_eq!(parse_chat_channel("//close", 0, 9), said("close", 9, false));
    assert_eq!(parse_chat_channel("// close", 0, -4), said(" close", -4, false));
    assert_eq!(parse_chat_channel("//", 0, 9), said("", 9, false));
    assert_eq!(parse_chat_channel("//5 x", 0, 9), said("5 x", 9, false));
}

#[test]
fn a_number_no_channel_can_have_is_refused_and_never_said_elsewhere() {
    for line in [
        "/2147483648 secret",
        "/-2147483649 secret",
        "/4294967296 secret",
        "/99999999999999999999 secret",
        "/-99999999999999999999 secret",
    ] {
        let refused = parse_chat_channel(line, 0, 9).unwrap_err();
        let reason = UiText::decode(&refused).unwrap();
        assert_eq!(reason.key, "err.chatChannelRange", "{line}");
        assert_eq!(reason.args, json!({ "min": i32::MIN, "max": i32::MAX }), "{line}");
    }
    assert_eq!(
        crate::uitext::plain(&parse_chat_channel("/2147483648 secret", 0, 9).unwrap_err()),
        "Chat channel must be between -2147483648 and 2147483647"
    );
    // The channel a caller names for a line without a number is held to the same.
    assert!(parse_chat_channel("hello", i32::MAX as i64 + 1, 9).is_err());
    assert!(parse_chat_channel("hello", i32::MIN as i64 - 1, 9).is_err());
    assert!(parse_chat_channel("hello", i32::MAX as i64, 9).is_ok());
    assert!(parse_chat_channel("hello", i32::MIN as i64, 9).is_ok());
}

#[test]
fn two_slashes_repeat_the_channel_last_named() {
    let last = std::sync::atomic::AtomicI64::new(0);
    let on = |line: &str| chat_line(line, 0, &last).map(|line| (line.channel, line.text));
    let heard = |channel: i64, text: &str| Ok((channel, text.to_string()));
    // Before any line named a channel, that is nearby chat.
    assert_eq!(on("//hello"), heard(0, "hello"));
    assert_eq!(on("/5 open"), heard(5, "open"));
    assert_eq!(on("//close"), heard(5, "close"));
    // Plain chat in between changes nothing, and neither does a line that is refused.
    assert_eq!(on("good evening"), heard(0, "good evening"));
    assert!(on("/99999999999 x").is_err());
    assert_eq!(on("//again"), heard(5, "again"));
    assert_eq!(on("/-9 x"), heard(-9, "x"));
    assert_eq!(on("//y"), heard(-9, "y"));
    // Naming channel 0 is naming a channel too.
    assert_eq!(on("/0 z"), heard(0, "z"));
    assert_eq!(on("//w"), heard(0, "w"));
}

#[test]
fn a_long_line_of_chat_is_said_in_several_messages() {
    const AGENT: &str = "11111111-1111-1111-1111-111111111111";
    const SESSION: &str = "22222222-2222-2222-2222-222222222222";
    let line = "lorem ipsum ".repeat(250);
    let line = line.trim_end();
    let sent = chat_messages(AGENT, SESSION, line, 7, 2);
    assert_eq!(sent.len(), 3);
    let mut said = String::new();
    for (name, body) in &sent {
        assert_eq!(*name, "ChatFromViewer");
        assert_eq!(body["AgentData"], json!([{ "AgentID": AGENT, "SessionID": SESSION }]));
        let chat = &body["ChatData"][0];
        assert_eq!((chat["Channel"].as_i64(), chat["Type"].as_i64()), (Some(7), Some(2)));
        let piece = sent_text(&chat["Message"]);
        assert!(piece.len() <= 1023, "{} bytes in one message", piece.len());
        said.push_str(&piece);
    }
    assert_eq!(said, line);
    // A line that fits is one message, and so is one with nothing in it.
    let short = chat_messages(AGENT, SESSION, "hello", 0, 1);
    assert_eq!(short.len(), 1);
    assert_eq!(sent_text(&short[0].1["ChatData"][0]["Message"]), "hello");
    let nothing = chat_messages(AGENT, SESSION, "", 0, 1);
    assert_eq!(nothing.len(), 1);
    assert_eq!(sent_text(&nothing[0].1["ChatData"][0]["Message"]), "");
}

#[test]
fn a_line_on_a_negative_channel_goes_out_as_the_answer_to_a_dialog_of_ones_own() {
    const AGENT: &str = "11111111-1111-1111-1111-111111111111";
    const SESSION: &str = "22222222-2222-2222-2222-222222222222";
    let sent = chat_messages(AGENT, SESSION, "open sesame", -77, 2);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].0, "ScriptDialogReply");
    assert_eq!(sent[0].1["AgentData"], json!([{ "AgentID": AGENT, "SessionID": SESSION }]));
    let data = &sent[0].1["Data"][0];
    assert_eq!(data["ObjectID"], AGENT);
    assert_eq!((data["ChatChannel"].as_i64(), data["ButtonIndex"].as_i64()), (Some(-77), Some(0)));
    assert_eq!(sent_text(&data["ButtonLabel"]), "open sesame");
    // Channel 0 and every channel above it is plain chat.
    for channel in [0, 1, 77] {
        assert_eq!(chat_messages(AGENT, SESSION, "open sesame", channel, 2)[0].0, "ChatFromViewer", "channel {channel}");
    }

    // A label holds less than a chat line does, so a long line takes
    // more answers - and each is handed to the grid whole, with the NUL
    // that ends it.
    let line = "lorem ipsum ".repeat(60);
    let line = line.trim_end();
    let sent = chat_messages(AGENT, SESSION, line, -1, 1);
    assert_eq!(sent.len(), 3);
    let reg = crate::codec::template::build_registry();
    let mut said = String::new();
    for (name, body) in &sent {
        assert_eq!(*name, "ScriptDialogReply");
        let label = &body["Data"][0]["ButtonLabel"];
        assert!(sent_text(label).len() <= 254, "{} bytes in one label", sent_text(label).len());
        let packet = crate::codec::encode(&reg, name, body, 1, 0).unwrap();
        let arrived = crate::codec::decode(&reg, &packet).unwrap();
        assert_eq!(&arrived["blocks"]["Data"][0]["ButtonLabel"], label);
        said.push_str(&sent_text(label));
    }
    assert_eq!(said, line);
}

#[test]
fn the_answer_to_a_dialog_fits_the_label_it_travels_in() {
    const AGENT: &str = "11111111-1111-1111-1111-111111111111";
    const SESSION: &str = "22222222-2222-2222-2222-222222222222";
    const OBJECT: &str = "33333333-3333-3333-3333-333333333333";
    assert_eq!(
        dialog_reply(AGENT, SESSION, OBJECT, -1234, 3, "Yes"),
        json!({
            "AgentData": [{ "AgentID": AGENT, "SessionID": SESSION }],
            "Data": [{ "ObjectID": OBJECT, "ChatChannel": -1234, "ButtonIndex": 3, "ButtonLabel": vstr("Yes") }],
        })
    );
    // What was typed into a text box can be longer than the label holds:
    // it is cut where it still fits, between two characters.
    let label = |typed: &str| sent_text(&dialog_reply(AGENT, SESSION, OBJECT, 5, 0, typed)["Data"][0]["ButtonLabel"]);
    assert_eq!(label(&"x".repeat(254)), "x".repeat(254));
    assert_eq!(label(&"x".repeat(300)), "x".repeat(254));
    assert_eq!(label(&format!("{}{}", "x".repeat(253), "\u{105}".repeat(40))), "x".repeat(253));
    // The longest label arrives with the NUL that ends it.
    let reg = crate::codec::template::build_registry();
    let reply = dialog_reply(AGENT, SESSION, OBJECT, 5, 0, &"x".repeat(300));
    let packet = crate::codec::encode(&reg, "ScriptDialogReply", &reply, 1, 0).unwrap();
    let arrived = crate::codec::decode(&reg, &packet).unwrap();
    assert_eq!(arrived["blocks"]["Data"][0]["ButtonLabel"], vstr(&"x".repeat(254)));
}

#[test]
fn a_long_instant_message_is_sent_in_pieces_and_anything_else_as_one() {
    let line = "lorem ipsum ".repeat(250);
    let line = line.trim_end();
    // A line to a resident, and one into a group or conference session.
    for dialog in [0, 17] {
        let pieces = im_texts(dialog, line);
        assert_eq!(pieces.len(), 3, "dialog {dialog}");
        assert_eq!(pieces.concat(), line);
        assert!(pieces.iter().all(|piece| piece.len() <= 1023));
    }
    // A teleport request or an offer of friendship carries one text, and
    // what does not fit in it is left off between two characters.
    let long = "\u{105}".repeat(600);
    for dialog in [26, 38] {
        assert_eq!(im_texts(dialog, &long), ["\u{105}".repeat(511)], "dialog {dialog}");
    }
    assert_eq!(im_texts(38, "be my friend"), ["be my friend"]);
    // A message with no text - a typing notice, say - is still one message.
    assert_eq!(im_texts(41, ""), [""]);
    assert_eq!(im_texts(0, ""), [""]);
}

#[test]
fn require_uuid_normalizes_and_rejects_null() {
    assert_eq!(
        require_uuid("  AA000000-0000-0000-0000-000000000001 ", "group"),
        Ok("aa000000-0000-0000-0000-000000000001".to_string())
    );
    // Each noun is a line of its own, keyed, with the English still inside.
    let group = require_uuid("", "group").unwrap_err();
    assert_eq!(crate::uitext::plain(&group), "No group");
    assert_eq!(UiText::decode(&group).unwrap().key, "err.noGroup");
    let invitation = require_uuid(ZERO_UUID, "invitation").unwrap_err();
    assert_eq!(crate::uitext::plain(&invitation), "No invitation");
    assert_eq!(UiText::decode(&invitation).unwrap().key, "err.noInvitation");
    let item = require_uuid("not-a-uuid", "item").unwrap_err();
    assert_eq!(UiText::decode(&item).unwrap().key, "err.noItem");
    assert_eq!(UiText::decode(&require_uuid("", "trash folder").unwrap_err()).unwrap().key, "err.noTrashFolder");
    // A noun nobody spelled out still reads as English.
    assert_eq!(crate::uitext::plain(&require_uuid("", "thing").unwrap_err()), "No thing");
}

#[test]
fn the_play_edition_reports_its_buy_notice_with_its_key() {
    let play = distribution(true);
    assert_eq!(play["playStore"], true);
    assert_eq!(play["canBuyCurrency"], false);
    assert!(play["buyNotice"].as_str().unwrap().starts_with("Buying Linden Dollars is not available"));
    assert_eq!(play["buyNoticeKey"], "currency.buyUnavailableNotice");
    assert_eq!(play["buyNoticeArgs"], json!({}));
    // Every other edition: no notice, and no key to translate.
    let other = distribution(false);
    assert_eq!(other["canBuyCurrency"], true);
    assert!(other["buyNotice"].is_null());
    assert!(other.get("buyNoticeKey").is_none());
}

#[test]
fn group_invitation_dialogs() {
    assert_eq!(group_invitation_dialog(true), 35); // IM_GROUP_INVITATION_ACCEPT
    assert_eq!(group_invitation_dialog(false), 36); // IM_GROUP_INVITATION_DECLINE
    // Firestorm's send_join_group_response literals, NUL-terminated like every Variable string.
    assert_eq!(vstr("name"), json!(B64.encode(b"name\0")));
    assert_eq!(vstr("message"), json!(B64.encode(b"message\0")));
    assert_eq!(vstr(""), json!(B64.encode(b"\0"))); // EMPTY_BINARY_BUCKET, size 1
}

#[test]
fn only_a_declined_resident_offer_leaves_a_copy_to_trash() {
    assert!(decline_leaves_a_copy(false, false, false));
    // Accepting files the item where it belongs; nothing to trash.
    assert!(!decline_leaves_a_copy(false, false, true));
    // Object offers and group-notice attachments are only copied on accept.
    assert!(!decline_leaves_a_copy(false, true, false));
    assert!(!decline_leaves_a_copy(true, false, false));
}

#[test]
fn uuid_bytes_parses_and_rejects() {
    assert_eq!(
        uuid_bytes("00010203-0405-0607-0809-0a0b0c0d0e0f"),
        (0u8..16).collect::<Vec<u8>>()
    );
    assert_eq!(uuid_bytes(""), vec![0u8; 16]);
    assert_eq!(uuid_bytes("not-a-uuid"), vec![0u8; 16]);
    assert_eq!(uuid_bytes("00010203-0405-0607-0809"), vec![0u8; 16]);
}

#[test]
fn dir_status_texts() {
    let banned = dir_status_line(1 << 0).unwrap();
    assert!(banned.text.contains("banned"));
    assert_eq!(banned.key, "search.statusBannedWord");
    assert!(dir_status_line(1 << 1).unwrap().text.contains("short"));
    assert!(dir_status_line(1 << 3).unwrap().text.contains("disabled"));
    // FOUNDNONE (1 << 2) is just an empty result, not an error message.
    assert!(dir_status_line(1 << 2).is_none());
    assert!(dir_status_line(0).is_none());
    // On the payload the line sits beside its key; without one the field is "".
    let p = dir_result_payload("q1", rows(0), 1 << 1, 0, None);
    assert_eq!(p["statusText"], "The search text is too short.");
    assert_eq!(p["statusTextKey"], "search.statusTooShort");
    assert_eq!(p["statusTextArgs"], json!({}));
    let quiet = dir_result_payload("q1", rows(0), 0, 0, None);
    assert_eq!(quiet["statusText"], "");
    assert!(quiet.get("statusTextKey").is_none());
}

#[test]
fn search_query_flags_follow_the_maturity_setting() {
    assert_eq!(DFQ_INC_ALL, (1 << 24) | (1 << 25) | (1 << 26));
    assert_eq!(DFQ_PEOPLE, 1);
    assert_eq!(DFQ_GROUPS, 16);
    assert_eq!(DFQ_DWELL_SORT, 1 << 10);
    // General is always asked for; each step up adds one band.
    assert_eq!(maturity_flags(Maturity::General), DFQ_INC_PG);
    assert_eq!(maturity_flags(Maturity::Moderate), DFQ_INC_PG | DFQ_INC_MATURE);
    assert_eq!(maturity_flags(Maturity::Adult), DFQ_INC_ALL);
}

#[test]
fn places_query_flags_cannot_ask_past_the_setting() {
    // No caller flags: dwell sort plus the allowed bands.
    assert_eq!(places_query_flags(None, Maturity::Moderate), DFQ_DWELL_SORT | DFQ_INC_PG | DFQ_INC_MATURE);
    // A caller asking for everything gets its maturity bits replaced,
    // the rest of its flags kept.
    let asked = DFQ_INC_ALL | DFQ_DWELL_SORT | (1 << 7);
    assert_eq!(places_query_flags(Some(asked), Maturity::General), DFQ_DWELL_SORT | (1 << 7) | DFQ_INC_PG);
    assert_eq!(places_query_flags(Some(asked), Maturity::Adult), asked);
}

#[test]
fn dir_result_payload_carries_the_maturity_note_only_when_given() {
    let note = crate::bridge::session::maturity_hidden_line(Maturity::Moderate, "groups");
    let with = dir_result_payload("q1", Vec::new(), 0, 0, note);
    assert_eq!(with["note"], "Adult-rated groups are hidden (Bee -> Settings -> Search).");
    assert_eq!(with["noteKey"], "search.hiddenAdultGroups");
    assert_eq!(with["noteArgs"], json!({}));
    let without = dir_result_payload("q1", Vec::new(), 0, 0, None);
    assert!(without.get("note").is_none());
    assert!(without.get("noteKey").is_none());
}

#[test]
fn play_markers_cut_whole_lines_in_the_play_edition_and_vanish_elsewhere() {
    let text = "Intro.\n\n<!-- play:skip -->\nBuy elsewhere.\n\n<!-- /play:skip -->\nOutro.\n";
    assert_eq!(strip_play_blocks(text, true), "Intro.\n\nOutro.\n");
    assert_eq!(strip_play_blocks(text, false), "Intro.\n\nBuy elsewhere.\n\nOutro.\n");
}

#[test]
fn inline_play_markers_cut_exactly_the_span() {
    let text = "L$ balance<!-- play:skip --> (tap to buy)<!-- /play:skip -->, clock";
    assert_eq!(strip_play_blocks(text, true), "L$ balance, clock");
    assert_eq!(strip_play_blocks(text, false), "L$ balance (tap to buy), clock");
}

#[test]
fn stray_or_absent_play_markers_lose_nothing_but_themselves() {
    assert_eq!(strip_play_blocks("plain text\n", true), "plain text\n");
    assert_eq!(strip_play_blocks("a <!-- play:skip --> b", true), "a  b");
    assert_eq!(strip_play_blocks("a <!-- play:skip --> b", false), "a  b");
}

#[test]
fn bundled_docs_have_balanced_play_markers() {
    for doc in [include_str!("../../../HELP.md"), include_str!("../../../README.md")] {
        assert_eq!(doc.matches(PLAY_SKIP_START).count(), doc.matches(PLAY_SKIP_END).count());
        // Every Play-only pointer must be gone from the Play edition's
        // copy, and nothing else.
        let play = strip_play_blocks(doc, true);
        assert!(!play.contains("play:skip"));
        assert!(play.len() < doc.len());
        let other = strip_play_blocks(doc, false);
        assert!(!other.contains("play:skip"));
        assert!(other.len() > play.len());
    }
}
