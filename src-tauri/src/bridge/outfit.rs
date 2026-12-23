//! Current Outfit restore: re-rez worn attachments the sim didn't bring back.
//!
//! In Second Life the viewer owns the outfit. On login the simulator restores
//! attachments by itself, but the restore is partial and timing-dependent; the
//! viewer is expected to reconcile against the Current Outfit folder (COF) and
//! rez whatever is missing.
//! Minibee has no inventory model, so this module does the minimal version of
//! that: read the COF's object links over the inventory caps and ask the sim
//! to attach each linked object that is not worn. What is worn is told by
//! the inventory item its update names, so an object a script put on for a
//! while stands in for none of the outfit. Where the sim names no items, the
//! count of what is worn is all there is to go by; asking again for
//! something already worn is safe - an inventory item can only be attached
//! once, so the sim treats it as a no-op/replace.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use crate::bridge::circuit::Session;
use crate::bridge::inventory::{fetch_folder, fetch_items, item_i64, item_str, link_target, AT_OBJECT};
use crate::bridge::objects::{id_bytes, Worn};
use crate::bridge::state::AppState;
use crate::bridge::util::vstr;

/// AttachmentPt high bit: "add" (keep the point's other attachments). With the
/// point byte 0 the sim uses the item's own stored attachment point.
const ATTACHMENT_ADD: u8 = 0x80;

/// One attachment per message, spaced out. Batched rez requests are known to
/// misbehave server-side, especially when replacing already-worn items.
const REZ_SPACING_MS: u64 = 300;

/// Build one RezMultipleAttachmentsFromInv for one inventory object,
/// FirstDetachAll=false and point "add" so nothing already worn is disturbed.
pub fn build_attach_message(agent: &str, sess: &str, compound_id: &str, item: &Value) -> Value {
    let perms = item.get("permissions").cloned().unwrap_or(Value::Null);
    let owner = {
        let o = item_str(&perms, "owner_id");
        if o.is_empty() { agent.to_string() } else { o }
    };
    json!({
        "AgentData": [{ "AgentID": agent, "SessionID": sess }],
        "HeaderData": [{
            "CompoundMsgID": compound_id,
            "TotalObjects": 1,
            "FirstDetachAll": false,
        }],
        "ObjectData": [{
            "ItemID": item_str(item, "item_id"),
            "OwnerID": owner,
            "AttachmentPt": ATTACHMENT_ADD,
            "ItemFlags": item_i64(item, "flags") as u64,
            "GroupMask": item_i64(&perms, "group_mask") as u64,
            "EveryoneMask": item_i64(&perms, "everyone_mask") as u64,
            "NextOwnerMask": item_i64(&perms, "next_owner_mask") as u64,
            "Name": vstr(&item_str(item, "name")),
            "Description": vstr(&item_str(item, "desc")),
        }],
    })
}

/// The outfit's objects that are not worn: those whose inventory item no
/// attachment names. An attachment that names no item may be any of them, so
/// with as many of those as there are objects left over, nothing is missing.
pub(crate) fn missing_objects<'a>(objects: &[&'a Value], worn: &Worn) -> Vec<&'a Value> {
    let missing: Vec<&Value> = objects
        .iter()
        .copied()
        .filter(|it| !worn.items.contains(&id_bytes(&item_str(it, "item_id"))))
        .collect();
    if missing.len() <= worn.unknown {
        return Vec::new();
    }
    missing
}

/// Re-rez Current Outfit attachments the sim didn't restore. Called a little
/// while after every region arrival (login and teleport); does nothing when
/// everything is already worn.
pub async fn restore(state: &Arc<AppState>, session: &Arc<Session>) {
    let cof = state.cof_folder.lock().unwrap().clone();
    if cof.is_empty() {
        crate::dlog!("outfit: no COF folder known, skipping restore");
        return;
    }
    let Some((agent, sess_uuid)) = session.agent_ids() else {
        return;
    };
    let Some((rows, _)) = fetch_folder(state, session, &cof, &agent, false).await else {
        crate::dlog!("outfit: COF fetch failed");
        return;
    };
    let linked: Vec<String> = rows.iter().filter_map(link_target).collect();
    if linked.is_empty() {
        crate::dlog!("outfit: COF has no links, nothing to restore");
        return;
    }
    let items = fetch_items(state, session, &agent, &linked).await;
    let objects: Vec<&Value> = items
        .iter()
        .filter(|it| item_i64(it, "type") == AT_OBJECT)
        .collect();
    let worn = session.own_worn();
    let missing = missing_objects(&objects, &worn);
    crate::dlog!(
        "outfit: COF has {} object link(s), {} not worn; sim shows {} item(s) on us and {} attachment(s) of no named item",
        objects.len(),
        missing.len(),
        worn.items.len(),
        worn.unknown
    );
    if missing.is_empty() {
        return; // everything already attached
    }
    for it in missing {
        let compound = crate::bridge::circuit::gen_id();
        let body = build_attach_message(&agent, &sess_uuid, &compound, it);
        session.send_encoded("RezMultipleAttachmentsFromInv", &body, true).await;
        tokio::time::sleep(Duration::from_millis(REZ_SPACING_MS)).await;
    }
    crate::dlog!("outfit: restore requests sent");
}

#[cfg(test)]
#[path = "../tests/bridge/outfit.rs"]
mod tests;
