use super::*;

use crate::bridge::objects::{ObjectRow, ObjectTable, PCODE_AVATAR};

const HAT: &str = "a1000000-0000-0000-0000-000000000001";
const TAIL: &str = "a2000000-0000-0000-0000-000000000002";
const WINGS: &str = "a3000000-0000-0000-0000-000000000003";
const STRAY: &str = "a4000000-0000-0000-0000-000000000004";

fn outfit_of(items: &[&str]) -> Vec<Value> {
    items.iter().map(|id| json!({ "item_id": id, "type": AT_OBJECT, "name": "Thing" })).collect()
}

fn worn(items: &[&str], unknown: usize) -> Worn {
    Worn { items: items.iter().map(|id| id_bytes(id)).collect(), unknown }
}

/// The item ids `missing_objects` leaves of an outfit, in its order.
fn missing(outfit: &[Value], worn: &Worn) -> Vec<String> {
    let objects: Vec<&Value> = outfit.iter().collect();
    missing_objects(&objects, worn).iter().map(|it| item_str(it, "item_id")).collect()
}

#[test]
fn only_the_objects_of_the_outfit_that_are_not_worn_are_asked_for() {
    let outfit = outfit_of(&[HAT, TAIL, WINGS]);
    // All of it worn: nothing to ask for, whatever else is worn beside it.
    assert!(missing(&outfit, &worn(&[HAT, TAIL, WINGS], 0)).is_empty());
    assert!(missing(&outfit, &worn(&[STRAY, WINGS, TAIL, HAT], 0)).is_empty());
    // One piece not worn: that one alone. As many things worn as the outfit
    // has pieces is not the outfit worn.
    assert_eq!(missing(&outfit, &worn(&[HAT, WINGS, STRAY], 0)), [TAIL]);
    // Nothing worn: all of it, in the outfit's own order.
    assert_eq!(missing(&outfit, &worn(&[], 0)), [HAT, TAIL, WINGS]);
    // An id is the same id however its letters are written.
    assert_eq!(missing(&outfit_of(&[&HAT.to_uppercase(), TAIL]), &worn(&[HAT], 0)), [TAIL]);
    // An outfit of no objects asks for none.
    assert!(missing(&[], &worn(&[], 0)).is_empty());
    assert!(missing(&[], &worn(&[HAT], 2)).is_empty());
}

// A sim may say of an attachment no more than that it is there. It may be
// any piece of the outfit, so each such one answers for one piece that is
// missing; with a sim that names no item at all, that is a plain count.
#[test]
fn attachments_that_name_no_item_may_be_the_pieces_missing() {
    let outfit = outfit_of(&[HAT, TAIL, WINGS]);
    assert!(missing(&outfit, &worn(&[HAT], 2)).is_empty(), "two unknown for two missing");
    assert!(missing(&outfit, &worn(&[HAT], 5)).is_empty());
    assert_eq!(missing(&outfit, &worn(&[HAT], 1)), [TAIL, WINGS], "one unknown cannot be both");
    assert!(missing(&outfit, &worn(&[], 3)).is_empty(), "no item named: as many worn as the outfit has");
    assert_eq!(missing(&outfit, &worn(&[], 2)), [HAT, TAIL, WINGS], "no item named: fewer worn than the outfit has");
}

// The case this comparison is there for: a thing a script put on for a
// while, beside an outfit one piece short. Counted as a worn piece it made
// the number right and the missing piece was never asked for.
#[test]
fn a_thing_a_script_put_on_stands_in_for_no_piece_of_the_outfit() {
    let me = "aa000000-0000-0000-0000-000000000001";
    let mut t = ObjectTable::default();
    t.upsert(ObjectRow { local_id: 1, full_id: id_bytes(me), pcode: PCODE_AVATAR, ..Default::default() });
    for local_id in [10u32, 11, 12] {
        t.upsert(ObjectRow { local_id, full_id: [local_id as u8; 16], parent_id: 1, attachment_state: 6, ..Default::default() });
    }
    t.note_worn_item(10, Some(id_bytes(HAT)));
    t.note_worn_item(11, Some(id_bytes(TAIL)));
    t.note_worn_item(12, Some([12; 16]));
    let outfit = outfit_of(&[HAT, TAIL, WINGS]);
    assert_eq!(missing(&outfit, &t.worn_by(me)), [WINGS]);
    // With the wings on as well, nothing is left to ask for.
    t.upsert(ObjectRow { local_id: 13, full_id: [13; 16], parent_id: 1, attachment_state: 6, ..Default::default() });
    t.note_worn_item(13, Some(id_bytes(WINGS)));
    assert!(missing(&outfit, &t.worn_by(me)).is_empty());
}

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
