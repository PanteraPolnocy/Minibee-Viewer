use super::*;

#[test]
fn categories_resolve_to_labels() {
    assert_eq!(category_label(45).as_deref(), Some("Disturbing the peace > Repetitive spam"));
    assert_eq!(category_label(0), None);
    assert_eq!(category_label(999), None);
    // Every listed category is nonzero, uniquely coded and uniquely keyed.
    let mut seen = std::collections::HashSet::new();
    let mut keys = std::collections::HashSet::new();
    for (v, l) in abuse_categories() {
        assert!(v > 0 && !l.text.is_empty());
        assert!(seen.insert(v), "duplicate category code {v}");
        assert!(keys.insert(l.key.clone()), "duplicate category key {}", l.key);
    }
}

#[test]
fn picker_rows_carry_the_label_with_its_key() {
    let rows = sl_abuse_categories().unwrap();
    let first = &rows["categories"][0];
    assert_eq!(first["value"], 31);
    assert_eq!(first["label"], "Age > Age play");
    assert_eq!(first["labelKey"], "abuse.catAgePlay");
    assert_eq!(first["labelArgs"], json!({}));
    assert_eq!(rows["categories"].as_array().unwrap().len(), abuse_categories().len());
}

#[test]
fn report_lines_carry_the_expected_shape() {
    let (summary, details) = compose_report(
        "Natoma",
        "Natoma (12, 34, 25)",
        "Intolerance",
        "Bad Actor",
        "slurs in local chat",
        "Repeatedly, after being asked to stop.",
        "0.11.3.68",
    );
    assert_eq!(
        summary,
        " |Natoma| (Natoma (12, 34, 25)) [Intolerance]  {Bad Actor}  \"slurs in local chat\""
    );
    assert!(details.starts_with("V0.11.3.68\n\n"));
    assert!(details.contains("Abuser name: Bad Actor \n"));
    assert!(details.ends_with("Repeatedly, after being asked to stop."));
}

// The classic message went out with its texts as they stood: none ended
// in a NUL, the region's name was no bytes at all, and details of 8192
// bytes made a datagram longer than the buffer it is received into.
#[test]
fn the_classic_report_ends_its_texts_and_fits_a_datagram() {
    use base64::engine::general_purpose::STANDARD as B64;
    use base64::Engine;
    const ABUSER: &str = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
    let reg = crate::codec::template::build_registry();
    let on_the_wire = |summary: &str, details: &str| {
        let blocks = json!({
            "AgentData": [{ "AgentID": ABUSER, "SessionID": ABUSER }],
            "ReportData": [udp_report_data(61, [1.0, 2.0, 3.0], ABUSER, summary, details, "1.2.3.4")],
        });
        let pkt = crate::codec::encode(&reg, "UserReport", &blocks, 1, 0).expect("encode");
        let dec = crate::codec::decode(&reg, &pkt).expect("decode");
        (pkt.len(), dec["blocks"]["ReportData"][0].clone())
    };
    let text = |data: &Value, field: &str| B64.decode(data[field].as_str().expect(field)).expect(field);

    // A report as long as the cuts above let one get.
    let long = "x".repeat(MAX_DETAILS_BYTES);
    let (summary, details) = compose_report("R", "R (0, 0, 0)", "Intolerance", &"n".repeat(300), "s", &long, "1.2.3.4");
    assert_eq!((summary.len(), details.len()), (MAX_SUMMARY_BYTES, MAX_DETAILS_BYTES));
    let (bytes, data) = on_the_wire(&summary, &details);
    assert!(bytes < 4096, "{bytes} bytes");
    assert_eq!(text(&data, "AbuseRegionName"), b"\0");
    assert_eq!(data["AbuseRegionID"], ZERO);
    assert_eq!(text(&data, "Summary"), format!("{summary}\0").into_bytes());
    assert_eq!(text(&data, "VersionString"), b"1.2.3.4\0");
    let sent = text(&data, "Details");
    assert_eq!((sent.len(), sent.last()), (MAX_UDP_DETAILS_BYTES + 1, Some(&0)));
    assert!(details.as_bytes().starts_with(&sent[..MAX_UDP_DETAILS_BYTES]));
    assert_eq!(data["AbuserID"], ABUSER);
    assert_eq!((data["Category"].as_i64(), data["ReportType"].as_i64()), (Some(61), Some(REPORT_TYPE_COMPLAINT)));

    // Shorter details go out whole, and a cut never splits a letter.
    assert_eq!(text(&on_the_wire("s", "what happened").1, "Details"), b"what happened\0");
    let sent = text(&on_the_wire("s", &format!("a{}", "\u{17c}".repeat(2000))).1, "Details");
    assert_eq!(sent.len(), MAX_UDP_DETAILS_BYTES);
    assert!(std::str::from_utf8(&sent[..sent.len() - 1]).is_ok());
}

#[test]
fn overlong_fields_are_cut_on_char_boundaries() {
    let long = "ż".repeat(300);
    let (summary, details) = compose_report("R", "R (0, 0, 0)", "Intolerance", &long, &long, &long, "1.0");
    assert!(summary.len() <= MAX_SUMMARY_BYTES);
    assert!(details.len() <= MAX_DETAILS_BYTES);
    assert!(summary.chars().all(|c| c != '\u{FFFD}'));
}
