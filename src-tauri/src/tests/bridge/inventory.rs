use super::*;
use serde_json::json;

fn link(item_type: i64, linked_id: &str, asset_id: &str) -> Value {
    let mut v = json!({ "item_id": "0f000000-0000-0000-0000-00000000000f", "type": item_type });
    if !linked_id.is_empty() {
        v["linked_id"] = json!(linked_id);
    }
    if !asset_id.is_empty() {
        v["asset_id"] = json!(asset_id);
    }
    v
}

#[test]
fn link_target_prefers_linked_id_then_asset_id() {
    let real = "aa000000-0000-0000-0000-000000000001";
    assert_eq!(link_target(&link(AT_LINK, real, "bb000000-0000-0000-0000-000000000002")), Some(real.to_string()));
    assert_eq!(link_target(&link(AT_LINK, "", real)), Some(real.to_string()));
}

#[test]
fn link_target_rejects_non_links_and_null_targets() {
    let real = "aa000000-0000-0000-0000-000000000001";
    // A plain object row is not a link.
    assert_eq!(link_target(&link(AT_OBJECT, real, real)), None);
    // A link to nothing.
    assert_eq!(link_target(&link(AT_LINK, "", "")), None);
    assert_eq!(link_target(&link(AT_LINK, "00000000-0000-0000-0000-000000000000", "")), None);
    // Type as a string still parses (LLSD integers sometimes arrive stringly).
    let mut v = link(0, real, "");
    v["type"] = json!("24");
    assert_eq!(link_target(&v), Some(real.to_string()));
}

#[test]
fn a_list_of_items_longer_than_one_request_is_asked_for_whole() {
    let owner = "aa000000-0000-0000-0000-000000000001";
    let ids: Vec<String> = (0..450).map(|n| format!("{n:08x}-0000-0000-0000-00000000000b")).collect();
    let bodies = fetch_items_bodies(owner, &ids);
    let asked = |body: &str| -> Vec<String> {
        let parsed = codec::llsd::parse(body, "application/llsd+xml").expect("a body the grid can read");
        assert_eq!(parsed["agent_id"], owner);
        parsed["items"]
            .as_array()
            .expect("items")
            .iter()
            .map(|row| {
                assert_eq!(row["owner_id"], owner);
                row["item_id"].as_str().expect("item id").to_string()
            })
            .collect()
    };
    let per_request: Vec<Vec<String>> = bodies.iter().map(|b| asked(b)).collect();
    assert_eq!(per_request.iter().map(Vec::len).collect::<Vec<_>>(), vec![200, 200, 50]);
    assert_eq!(per_request.concat(), ids, "every item once, in the order given");
    // No more requests than the list needs.
    assert_eq!(fetch_items_bodies(owner, &ids[..200]).len(), 1);
    assert_eq!(fetch_items_bodies(owner, &ids[..201]).len(), 2);
    assert_eq!(fetch_items_bodies(owner, &ids[..1]).len(), 1);
    assert!(fetch_items_bodies(owner, &[]).is_empty(), "nothing to ask for, nothing asked");
    // An id is data: it cannot close its tag.
    let odd = fetch_items_bodies(owner, &["</uuid><x>".to_string()]);
    assert!(odd[0].contains("&lt;/uuid&gt;&lt;x&gt;") && !odd[0].contains("<x>"));
}

#[test]
fn folder_id_accepts_every_spelling() {
    assert_eq!(folder_id(&json!({ "category_id": "a" })), "a");
    assert_eq!(folder_id(&json!({ "folder_id": "b" })), "b");
    assert_eq!(folder_id(&json!({ "cat_id": "c" })), "c");
    assert_eq!(folder_id(&json!({ "name": "Landmarks" })), "");
}

#[test]
fn uuid_shape_check() {
    assert!(is_uuid("aa000000-0000-0000-0000-000000000001"));
    assert!(is_uuid("AA000000-0000-0000-0000-000000000001"));
    assert!(!is_uuid("aa000000-0000-0000-0000-00000000000"));
    assert!(!is_uuid("aa000000-0000-0000-0000-00000000000g"));
    assert!(!is_uuid("<uuid>aa000000-0000-0000-0000-000000000001"));
    assert!(is_zero_uuid("00000000-0000-0000-0000-000000000000"));
    assert!(!is_zero_uuid("aa000000-0000-0000-0000-000000000001"));
}

#[test]
fn only_a_whole_id_that_is_not_the_null_one_names_an_object_in_a_request() {
    assert!(is_object_id("aa000000-0000-0000-0000-000000000001"));
    assert!(!is_object_id("00000000-0000-0000-0000-000000000000"));
    assert!(!is_object_id(""));
    assert!(!is_object_id("item"));
    // Nothing that could bend the address it is put into.
    assert!(!is_object_id("aa000000-0000-0000-0000-000000000001/../x"));
    assert!(!is_object_id("../000000-0000-0000-0000-000000000001"));
}
