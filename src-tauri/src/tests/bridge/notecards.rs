use super::*;
use crate::bridge::session::notecard_text;

#[test]
fn rows_keep_notecards_only_sorted() {
    let items = vec![
        json!({ "item_id": "aa000000-0000-0000-0000-000000000001", "type": AT_NOTECARD, "asset_id": "", "name": "Beta", "permissions": { "creator_id": "CC000000-0000-0000-0000-000000000003" } }),
        json!({ "item_id": "aa000000-0000-0000-0000-000000000002", "type": 10, "asset_id": "", "name": "a script" }),
        json!({ "item_id": "aa000000-0000-0000-0000-000000000003", "type": AT_NOTECARD, "asset_id": "", "name": "alpha" }),
        json!({ "item_id": "aa000000-0000-0000-0000-000000000003", "type": AT_NOTECARD, "asset_id": "", "name": "alpha again" }),
    ];
    let rows = notecard_rows(&items);
    let names: Vec<&str> = rows.iter().map(|r| r["name"].as_str().unwrap()).collect();
    assert_eq!(names, vec!["alpha", "Beta"]);
    assert_eq!(rows[1]["creatorId"], "cc000000-0000-0000-0000-000000000003");
}

#[test]
fn wrap_roundtrips_through_the_parser() {
    for text in ["", "Hello, world!", "multi\nline\ntext with } braces {", "żółć / UTF-8 ✓"] {
        assert_eq!(notecard_text(wrap_notecard(text).as_bytes()), text, "text: {text:?}");
    }
    // The declared length is bytes, not chars.
    let wrapped = wrap_notecard("żż");
    assert!(wrapped.contains("Text length 4\n"), "got: {wrapped}");
}
