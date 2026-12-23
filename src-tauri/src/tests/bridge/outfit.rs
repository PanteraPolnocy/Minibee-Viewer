use super::*;

#[test]
fn attach_message_is_one_additive_item() {
    let item = json!({
        "item_id": "aa000000-0000-0000-0000-000000000001",
        "name": "Hat",
        "desc": "A hat",
        "type": AT_OBJECT,
        "flags": 3,
        "permissions": {
            "owner_id": "bb000000-0000-0000-0000-000000000002",
            "group_mask": 1234, "everyone_mask": 0, "next_owner_mask": 581632
        }
    });
    let body = build_attach_message("agent", "sess", "cid", &item);
    assert_eq!(body["HeaderData"][0]["TotalObjects"], 1);
    // FirstDetachAll=true would strip whatever the sim already restored -
    // the exact opposite of a gap-filling re-rez.
    assert_eq!(body["HeaderData"][0]["FirstDetachAll"], false);
    let obj = &body["ObjectData"][0];
    assert_eq!(obj["ItemID"], "aa000000-0000-0000-0000-000000000001");
    assert_eq!(obj["OwnerID"], "bb000000-0000-0000-0000-000000000002");
    // Point 0 (the item's stored point) plus the ADD bit.
    assert_eq!(obj["AttachmentPt"], ATTACHMENT_ADD);
    assert_eq!(obj["ItemFlags"], 3);
    assert_eq!(obj["NextOwnerMask"], 581632);
    // Variable fields ride as NUL-terminated base64.
    assert_eq!(obj["Name"], vstr("Hat"));
}

#[test]
fn attach_message_owner_falls_back_to_agent() {
    let item = json!({ "item_id": "aa000000-0000-0000-0000-000000000001", "type": AT_OBJECT });
    let body = build_attach_message("agent", "sess", "cid", &item);
    assert_eq!(body["ObjectData"][0]["OwnerID"], "agent");
}

#[test]
fn attach_message_encodes_in_the_registry() {
    // The whole point is that this hits the wire: encode it for real.
    let reg = crate::codec::template::build_registry();
    let item = json!({
        "item_id": "aa000000-0000-0000-0000-000000000001",
        "name": "Hat", "desc": "", "type": AT_OBJECT, "flags": 0,
        "permissions": { "owner_id": "bb000000-0000-0000-0000-000000000002" }
    });
    let body = build_attach_message(
        "cc000000-0000-0000-0000-000000000003",
        "dd000000-0000-0000-0000-000000000004",
        "ee000000-0000-0000-0000-000000000005",
        &item,
    );
    let pkt = crate::codec::encode(&reg, "RezMultipleAttachmentsFromInv", &body, 1, 0);
    assert!(pkt.is_some(), "RezMultipleAttachmentsFromInv must encode");
}
