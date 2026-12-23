use super::*;

#[test]
fn parse_map_array_scalars() {
    let xml = r#"<?xml version="1.0"?><llsd><map>
            <key>id</key><integer>7</integer>
            <key>on</key><boolean>true</boolean>
            <key>name</key><string>Region &amp; Co</string>
            <key>events</key><array><string>a</string><string>b</string></array>
        </map></llsd>"#;
    let v = parse(xml, "application/llsd+xml").unwrap();
    assert_eq!(v["id"], 7);
    assert_eq!(v["on"], true);
    assert_eq!(v["name"], "Region & Co");
    assert_eq!(v["events"][1], "b");
}

#[test]
fn parse_binary_as_byte_array() {
    // base64 of the bytes [0,0,0,42]
    let b64 = B64.encode([0u8, 0, 0, 42]);
    let xml = format!(
        "<llsd><map><key>ParcelFlags</key><binary encoding=\"base64\">{}</binary></map></llsd>",
        b64
    );
    let v = parse(&xml, "application/llsd+xml").unwrap();
    assert_eq!(v["ParcelFlags"], json!([0, 0, 0, 42]));
}

#[test]
fn deep_nesting_is_rejected_not_overflow() {
    // A pathologically deep body has to be refused before roxmltree can build
    // (and blow the stack on) it - we want a clean Err, not a crash.
    let deep = format!("<llsd>{}{}</llsd>", "<array>".repeat(500), "</array>".repeat(500));
    assert!(parse(&deep, "application/llsd+xml").is_err());
    // And a normal, shallow body still parses fine.
    let ok = parse("<llsd><array><integer>1</integer></array></llsd>", "application/llsd+xml").unwrap();
    assert!(ok.is_array());
}

#[test]
fn json_passthrough() {
    let v = parse(r#"{"a":1,"b":[2,3]}"#, "application/json").unwrap();
    assert_eq!(v["a"], 1);
    assert_eq!(v["b"][1], 3);
}
