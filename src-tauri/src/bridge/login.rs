//! The `login_to_simulator` XML-RPC call: building it, parsing the response, and fetching seed capabilities.

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use md5::{Digest, Md5};
use reqwest::Url;
use serde_json::{json, Map, Value};
use tauri::{AppHandle, Emitter};

use crate::bridge::proxy;
use crate::bridge::state::AppState;
use crate::bridge::util::{
    llsd_cap_keys, llsd_cap_map, log_host, normalize_seed_url, normalize_sim_ip,
    seed_has_region_caps, trim_quotes, xml_escape,
};
use crate::uitext::{ui_err, UiText};

fn gs(p: &Value, key: &str) -> String {
    match p.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

fn not_empty(p: &Value, key: &str) -> bool {
    match p.get(key) {
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Number(_)) => true,
        Some(Value::Bool(b)) => *b,
        _ => false,
    }
}

fn md5_hex(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = Md5::new().chain_update(input.as_bytes()).finalize();
    let mut out = String::with_capacity(32);
    for b in digest {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn sl_login_passwd(p: &Value) -> String {
    format!("$1${}", md5_hex(&gs(p, "passwd")))
}

pub(crate) fn member_string(name: &str, value: &str) -> String {
    format!(
        "<member><name>{}</name><value><string>{}</string></value></member>",
        xml_escape(name),
        xml_escape(value)
    )
}
fn member_bool(name: &str, value: bool) -> String {
    format!(
        "<member><name>{}</name><value><boolean>{}</boolean></value></member>",
        name,
        if value { "1" } else { "0" }
    )
}
pub(crate) fn member_int(name: &str, value: i64) -> String {
    format!(
        "<member><name>{}</name><value><int>{}</int></value></member>",
        xml_escape(name),
        value
    )
}

/// The method a login is first called by. The server a login is handed on to
/// may want another (see `login_handover`).
const LOGIN_METHOD: &str = "login_to_simulator";

/// How often one login may be handed on - as often as an exchange follows
/// redirects - so that two servers which send it to each other end here.
const MAX_LOGIN_HANDOVERS: usize = 6;

/// The most of a login server's progress line that goes to the page, in
/// letters: a few lines on a phone.
const MAX_HANDOVER_WORDS: usize = 200;

pub fn build_login_xml(p: &Value, method: &str) -> String {
    let mut options = String::new();
    if let Some(arr) = p.get("options").and_then(|o| o.as_array()) {
        for opt in arr {
            if let Some(s) = opt.as_str() {
                options.push_str(&format!("<value><string>{}</string></value>", xml_escape(s)));
            }
        }
    }

    let mut members: Vec<String> = Vec::new();
    let has_username = not_empty(p, "username");
    if has_username {
        members.push(member_string("username", &gs(p, "username")));
    }
    if not_empty(p, "first") || !has_username {
        members.push(member_string("first", &gs(p, "first")));
    }
    if not_empty(p, "last") || !has_username {
        members.push(member_string("last", &gs(p, "last")));
    }
    members.push(member_string("passwd", &sl_login_passwd(p)));
    members.push(member_string("start", &{
        let s = gs(p, "start");
        if s.is_empty() { "last".to_string() } else { s }
    }));
    members.push(member_string("channel", &gs(p, "channel")));
    members.push(member_string("version", &gs(p, "version")));
    members.push(member_string("platform", &{
        let s = gs(p, "platform");
        if s.is_empty() { "Win".to_string() } else { s }
    }));
    // mac/id0 identify this machine to the login server. Derive them here from
    // hardware (see hwid) rather than trust the frontend, which can't reach it.
    let hw = crate::bridge::hwid::hwid();
    members.push(member_string("mac", &hw.mac));
    members.push(member_string("id0", &hw.id0));
    if not_empty(p, "host_id") {
        members.push(member_string("host_id", &gs(p, "host_id")));
    }
    if not_empty(p, "platform_version") {
        members.push(member_string("platform_version", &gs(p, "platform_version")));
    }
    if not_empty(p, "platform_string") {
        members.push(member_string("platform_string", &gs(p, "platform_string")));
    }
    if let Some(n) = p.get("address_size").and_then(|x| x.as_i64()) {
        members.push(member_int("address_size", n));
    }
    if not_empty(p, "extended_errors") {
        members.push(member_bool("extended_errors", true));
    }
    if let Some(n) = p.get("last_exec_event").and_then(|x| x.as_i64()) {
        members.push(member_int("last_exec_event", n));
    }
    if let Some(n) = p.get("last_exec_duration").and_then(|x| x.as_i64()) {
        members.push(member_int("last_exec_duration", n));
    }
    // Always sent (a null UUID when we don't know it) so the server can tie this
    // login to the prior session for last-exec accounting and stale-session cleanup.
    members.push(member_string("last_exec_session_id", &gs(p, "last_exec_session_id")));
    members.push(member_bool("agree_to_tos", p.get("agree_to_tos").and_then(|x| x.as_bool()).unwrap_or(false)));
    members.push(member_bool("read_critical", p.get("read_critical").and_then(|x| x.as_bool()).unwrap_or(false)));
    members.push(member_string("token", &gs(p, "token")));
    members.push(member_string("mfa_hash", &gs(p, "mfa_hash")));
    members.push(format!(
        "<member><name>options</name><value><array><data>{}</data></array></value></member>",
        options
    ));

    xmlrpc_call(method, &members.join(""))
}

/// One XML-RPC call carrying a single struct parameter.
pub(crate) fn xmlrpc_call(method: &str, members: &str) -> String {
    format!(
        "<?xml version=\"1.0\"?><methodCall><methodName>{method}</methodName><params><param><value><struct>{members}</struct></value></param></params></methodCall>"
    )
}

/// Cap on nesting depth: a maliciously deep XML-RPC login response mustn't be able
/// to overflow the stack in this recursion and take the app down. The login URL is
/// grid-configurable, so we don't fully trust the server.
const MAX_XMLRPC_DEPTH: u32 = 64;

fn xml_value_to_json(value: roxmltree::Node) -> Value {
    xml_value_to_json_at(value, 0)
}

fn xml_value_to_json_at(value: roxmltree::Node, depth: u32) -> Value {
    if depth >= MAX_XMLRPC_DEPTH {
        return Value::Null;
    }
    let child = value.children().find(|c| c.is_element());
    match child {
        None => Value::String(value.text().unwrap_or("").trim().to_string()),
        Some(el) => match el.tag_name().name() {
            "string" | "URI" | "uri" => Value::String(el.text().unwrap_or("").to_string()),
            "int" | "i4" => json!(el.text().and_then(|t| t.trim().parse::<i64>().ok()).unwrap_or(0)),
            "boolean" => {
                let t = el.text().unwrap_or("").trim().to_ascii_lowercase();
                json!(t == "1" || t == "true")
            }
            "double" => json!(el.text().and_then(|t| t.trim().parse::<f64>().ok()).unwrap_or(0.0)),
            "array" => {
                let mut out = Vec::new();
                if let Some(data) = el.children().find(|c| c.has_tag_name("data")) {
                    for v in data.children().filter(|c| c.has_tag_name("value")) {
                        out.push(xml_value_to_json_at(v, depth + 1));
                    }
                }
                Value::Array(out)
            }
            "struct" => {
                let mut map = Map::new();
                for member in el.children().filter(|c| c.has_tag_name("member")) {
                    let name = member
                        .children()
                        .find(|c| c.has_tag_name("name"))
                        .and_then(|n| n.text())
                        .unwrap_or("")
                        .to_string();
                    if let Some(v) = member.children().find(|c| c.has_tag_name("value")) {
                        map.insert(name, xml_value_to_json_at(v, depth + 1));
                    }
                }
                Value::Object(map)
            }
            _ => Value::String(el.text().unwrap_or("").to_string()),
        },
    }
}

fn map_str(m: &Map<String, Value>, k: &str) -> String {
    match m.get(k) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn map_i64(m: &Map<String, Value>, k: &str) -> i64 {
    match m.get(k) {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0),
        Some(Value::String(s)) => s.trim().parse().unwrap_or(0),
        _ => 0,
    }
}

/// Parse an SL vector string such as `[r0.5, r1, r0]` into its (x, y, z) parts.
fn parse_sl_vector(raw: &str) -> Option<(f64, f64, f64)> {
    let inner = raw.trim().trim_start_matches('[').trim_end_matches(']');
    let parts: Vec<f64> = inner
        .split(',')
        .filter_map(|p| p.trim().trim_start_matches('r').trim().parse::<f64>().ok())
        .collect();
    if parts.len() >= 3 {
        Some((parts[0], parts[1], parts[2]))
    } else {
        None
    }
}

/// Sort a login response into a category the UI understands: ok / tos / critical / mfa / error.
pub fn classify_login(login: &Map<String, Value>) -> Value {
    let ok = matches!(login.get("login"), Some(Value::Bool(true)))
        || matches!(login.get("login"), Some(Value::String(s)) if s == "true");
    if ok {
        return json!({ "ok": true });
    }
    let reason = login
        .get("reason")
        .and_then(|v| v.as_str())
        .or_else(|| login.get("status").and_then(|v| v.as_str()))
        .unwrap_or("")
        .to_lowercase();
    // The grid's own explanation, as it came; None when the reply has none.
    let message = login
        .get("message")
        .and_then(|v| v.as_str())
        .or_else(|| login.get("message_id").and_then(|v| v.as_str()))
        .map(str::to_string);
    let mfa_hash = login.get("mfa_hash").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let ml = message.as_deref().unwrap_or("").to_lowercase();
    let ty = if reason == "tos" {
        "tos"
    } else if reason == "critical" {
        "critical"
    } else if reason == "update" {
        // The viewer is too old, so the server wants a mandatory update rather than a plain error.
        "update"
    } else if reason == "mfa_challenge"
        || !mfa_hash.is_empty()
        || ml.contains("multifactor")
        || ml.contains("authenticator")
        || ml.contains("two-factor")
        || ml.contains("mfa")
    {
        "mfa"
    } else {
        "error"
    };
    let mut out = json!({ "ok": false, "type": ty, "reason": reason, "mfaHash": mfa_hash });
    match message {
        // The grid's words pass through untouched, with no key of ours.
        Some(m) => out["message"] = Value::String(m),
        // A refusal that says nothing gets our line, with its key beside it.
        None => UiText::new("login.failed", json!({})).fields(&mut out, "message"),
    }
    out
}

fn parse_buddies(login: &Map<String, Value>) -> Value {
    let list = login.get("buddy-list").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let out: Vec<Value> = list
        .iter()
        .map(|b| {
            let id = trim_quotes(b.get("buddy_id").or_else(|| b.get("id")).and_then(|v| v.as_str()).unwrap_or(""));
            let ri = |k: &str| b.get(k).and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))).unwrap_or(0);
            let online = matches!(b.get("online"), Some(Value::Bool(true)))
                || matches!(b.get("online"), Some(Value::String(s)) if s == "Y" || s == "true");
            json!({
                "id": id, "name": id, "displayName": "", "userName": "", "online": online,
                "rightsHas": ri("buddy_rights_has"), "rightsGiven": ri("buddy_rights_given")
            })
        })
        .collect();
    json!(out)
}

/// Structured login data for the frontend - agent, region, buddies, sim, and so on -
/// so that none of the login parsing has to live in JS.
pub fn normalize_login(login: &Map<String, Value>) -> Value {
    let first = map_str(login, "first_name").replace('"', "");
    let last = map_str(login, "last_name").replace('"', "");
    let region_x = map_i64(login, "region_x");
    let region_y = map_i64(login, "region_y");
    let grid_x = region_x / 256;
    let grid_y = region_y / 256;
    let sim_name = map_str(login, "sim_name");
    // No name from the grid: the map's "Region x,y" stand-in, keyed so the
    // interface shows it in its own language (`region.nameKey`).
    let stand_in = sim_name.is_empty().then(|| {
        UiText::new("map.regionAt", json!({ "x": grid_x, "y": grid_y }))
    });
    let region_name = stand_in.as_ref().map(|l| l.text.clone()).unwrap_or(sim_name);
    let look_at = login
        .get("look_at")
        .and_then(|v| v.as_str())
        .and_then(parse_sl_vector)
        .unwrap_or((0.0, 1.0, 0.0));
    let sim_ip = normalize_sim_ip(login.get("sim_ip").unwrap_or(&Value::Null));
    let display_name = format!("{first} {last}").trim().to_string();

    let mut out = json!({
        "agent": { "id": trim_quotes(&map_str(login, "agent_id")), "first": first, "last": last, "displayName": display_name },
        "sessionId": trim_quotes(&map_str(login, "session_id")),
        "circuitCode": map_i64(login, "circuit_code"),
        "simIp": sim_ip,
        "simPort": map_i64(login, "sim_port"),
        "region": {
            "name": region_name,
            "globalX": grid_x * 256, "globalY": grid_y * 256,
            "x": grid_x, "y": grid_y, "id": ""
        },
        "seedCapability": map_str(login, "seed_capability"),
        "buddies": parse_buddies(login),
        "lookAt": { "x": look_at.0, "y": look_at.1, "z": look_at.2 },
        "spawnPosition": { "x": 128, "y": 128, "z": 25 },
        "message": map_str(login, "message"),
    });
    if let Some(line) = stand_in {
        line.fields(&mut out["region"], "name");
    }
    out
}

/// The id of the login inventory skeleton's folder with this `type_default`.
/// Empty when absent.
fn skeleton_folder_id(login: &Map<String, Value>, type_default: i64) -> String {
    login
        .get("inventory-skeleton")
        .and_then(|v| v.as_array())
        .and_then(|folders| {
            folders.iter().find(|f| {
                f.get("type_default").and_then(|t| t.as_i64()) == Some(type_default)
            })
        })
        .and_then(|f| f.get("folder_id").and_then(|v| v.as_str()))
        .unwrap_or("")
        .to_string()
}

/// The Current Outfit folder (FT_CURRENT_OUTFIT = 46). Empty when absent.
pub fn cof_folder_id(login: &Map<String, Value>) -> String {
    skeleton_folder_id(login, 46)
}

/// Where landmarks live: the Landmarks folder (FT_LANDMARK = 3) and the
/// Favorites bar (FT_FAVORITE = 23). Only the ones the skeleton has.
pub fn landmark_folder_ids(login: &Map<String, Value>) -> Vec<String> {
    [3, 23]
        .into_iter()
        .map(|ft| skeleton_folder_id(login, ft))
        .filter(|id| !id.is_empty())
        .collect()
}

/// The Scripts folder (FT_LSL_TEXT = 10). Empty when the skeleton lacks one.
pub fn script_folder_ids(login: &Map<String, Value>) -> Vec<String> {
    let id = skeleton_folder_id(login, 10);
    if id.is_empty() { Vec::new() } else { vec![id] }
}

/// The Notecards folder (FT_NOTECARD = 7). Empty when the skeleton lacks one.
pub fn notecard_folder_ids(login: &Map<String, Value>) -> Vec<String> {
    let id = skeleton_folder_id(login, 7);
    if id.is_empty() { Vec::new() } else { vec![id] }
}

/// The Trash folder (FT_TRASH = 14). Empty when the skeleton lacks one.
pub fn trash_folder_id(login: &Map<String, Value>) -> String {
    skeleton_folder_id(login, 14)
}

/// The login reply's `udp_blacklist`: the names, comma-separated, of messages
/// the grid only ever sends over the event queue. A circuit acts on none of
/// them when one arrives by UDP. Empty when the reply names none.
pub fn udp_blacklist_names(login: &Map<String, Value>) -> std::collections::HashSet<String> {
    map_str(login, "udp_blacklist")
        .split(',')
        .map(|name| trim_quotes(name))
        .filter(|name| !name.is_empty())
        .collect()
}

/// The agent's inventory root folder id from the login reply. Empty when absent.
pub fn inventory_root_id(login: &Map<String, Value>) -> String {
    login
        .get("inventory-root")
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
        .and_then(|f| f.get("folder_id").and_then(|v| v.as_str()))
        .unwrap_or("")
        .to_string()
}

pub fn parse_login_response(xml: &str) -> Result<Map<String, Value>, String> {
    // The login URL is grid-configurable, so screen for a nesting-bomb response
    // before roxmltree builds the tree (and could overflow the stack on it).
    if crate::codec::llsd::max_xml_nesting(xml) > MAX_XMLRPC_DEPTH as usize {
        return Err(ui_err("err.xmlrpcNestedTooDeeply", json!({})));
    }
    // XML-RPC never needs a DTD, and an inline one is how entity-expansion
    // bombs get in, so refuse to parse one at all rather than rely on the
    // library's default staying that way.
    let opts = roxmltree::ParsingOptions { allow_dtd: false, ..Default::default() };
    let doc = roxmltree::Document::parse_with_options(xml, opts)
        .map_err(|_| ui_err("err.invalidXmlrpcResponse", json!({})))?;
    let struct_node = doc
        .descendants()
        .find(|n| n.has_tag_name("struct"))
        .ok_or_else(|| ui_err("err.xmlrpcNoStruct", json!({})))?;
    let mut result = Map::new();
    for member in struct_node.children().filter(|c| c.has_tag_name("member")) {
        let name = member
            .children()
            .find(|c| c.has_tag_name("name"))
            .and_then(|n| n.text())
            .unwrap_or("")
            .to_string();
        if let Some(v) = member.children().find(|c| c.has_tag_name("value")) {
            result.insert(name, xml_value_to_json(v));
        }
    }
    Ok(result)
}

/// The login response fields the UI gets to see. `mfa_hash` is deliberately not
/// among them: the UI only ever receives it sealed (see `login`). Nor is
/// `secure_session_id`: it authorises L$ purchases, and only the core's own
/// currency calls use it.
fn trim_login_for_client(login: &Map<String, Value>) -> Value {
    const KEYS: &[&str] = &[
        "login", "reason", "status", "message", "message_id", "agent_id", "first_name",
        "last_name", "session_id", "circuit_code", "sim_ip", "sim_port",
        "seed_capability", "buddy-list", "region_x", "region_y", "sim_name", "look_at",
        "home_info", "home", "start_location", "agent_access",
        // Inventory skeleton: we need it to resolve folders (e.g. Landmarks). Nothing secret.
        "inventory-root", "inventory-skeleton", "inventory-lib-root", "inventory-lib-owner",
        "inventory-skel-lib",
    ];
    let mut out = Map::new();
    for k in KEYS {
        if let Some(v) = login.get(*k) {
            out.insert((*k).to_string(), v.clone());
        }
    }
    if let Some(seed) = out.get("seed_capability").and_then(|v| v.as_str()).map(|s| s.to_string()) {
        let raw = trim_quotes(&seed);
        let normalized = normalize_seed_url(&raw);
        if !normalized.is_empty() && normalized != raw {
            out.insert("seed_capability_raw".into(), json!(raw));
        }
        out.insert(
            "seed_capability".into(),
            json!(if normalized.is_empty() { raw } else { normalized }),
        );
    }
    Value::Object(out)
}

/// Caps we can't do without, and the fallback list for a grid that refuses the full one.
///
/// A seed grant only hands back the caps you ASK for, so anything missing here is a
/// feature that silently does nothing - there's no error, the lookup just comes back
/// empty. `InterestList` is the cautionary tale: without it the sim keeps culling object
/// updates to a camera frustum we don't have, which is barely noticeable standing on the
/// ground and leaves a skybox at altitude looking empty.
fn seed_bootstrap_cap_names() -> Vec<&'static str> {
    vec![
        "EventQueueGet", "GetDisplayNames", "AgentPreferences", "ChatSessionRequest",
        "RemoteParcelRequest", "LandResources", "ParcelPropertiesUpdate", "ViewerBenefits",
        "AgentProfile", "InterestList",
    ]
}

/// Every capability the core ever looks up by name. Kept beside the request lists so the
/// two can be checked against each other - see `every_cap_we_use_is_requested`.
#[cfg(test)]
const CAPS_WE_USE: &[&str] = &[
    "AgentProfile",
    "ChatSessionRequest",
    "EventQueueGet",
    "ExtEnvironment",
    "FetchInventory2",
    "FetchInventoryDescendents2",
    "GetDisplayNames",
    "GetExperienceInfo",
    "GetObjectCost",
    "InterestList",
    "InventoryAPIv3",
    "LSLSyntax",
    "ObjectMedia",
    "ParcelPropertiesUpdate",
    "PersistentChatHistoryRequest",
    "ProvisionVoiceAccountRequest",
    "RegionExperiences",
    "RemoteParcelRequest",
    "SendUserReport",
    "UpdateNotecardAgentInventory",
    "UpdateScriptAgent",
    "ViewerAsset",
    "VoiceSignalingRequest",
];

/// The seed capability a login reply names, with the simulator's address
/// beside it (which the grid writes as a text, or not at all). None when the
/// reply names no seed.
fn login_seed(login: &Map<String, Value>) -> Option<(String, String)> {
    let seed = login.get("seed_capability").and_then(|v| v.as_str()).filter(|seed| !seed.is_empty())?;
    let sim_ip = match login.get("sim_ip") {
        Some(Value::String(ip)) => ip.clone(),
        Some(other) => other.to_string(),
        None => String::new(),
    };
    Some((seed.to_string(), sim_ip))
}

/// Re-fetch a region's capability map from its seed URL (we do this on teleport and
/// region cross). Returns the `name -> url` map, or None if the fetch failed or came
/// back with no usable region caps.
pub(crate) async fn fetch_region_caps(
    state: &AppState,
    seed_url: &str,
    sim_ip: &str,
    session_id: &str,
) -> Option<std::collections::HashMap<String, String>> {
    let res = fetch_login_seed_caps(state, seed_url, sim_ip, session_id).await;
    if res.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        return None;
    }
    let caps = res.get("caps")?.as_object()?;
    let map: std::collections::HashMap<String, String> = caps
        .iter()
        .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
        .collect();
    if map.is_empty() {
        None
    } else {
        Some(map)
    }
}

async fn fetch_login_seed_caps(
    state: &AppState,
    seed_url: &str,
    sim_ip: &str,
    session_id: &str,
) -> Value {
    let seed_url = normalize_seed_url(seed_url);
    if seed_url.is_empty() {
        let mut failed = json!({ "ok": false });
        UiText::new("login.noSeedCapUrl", json!({})).fields(&mut failed, "error");
        return failed;
    }
    let sim_ip = normalize_sim_ip(&json!(sim_ip));

    let mut full = seed_bootstrap_cap_names();
    full.extend_from_slice(&[
        "AgentState", "AvatarPickerSearch", "HomeLocation", "ReadOfflineMsgs", "UserInfo",
        "GetMetadata", "GetMesh", "GetMesh2", "GetTexture", "FetchInventory2",
        "FetchInventoryDescendents2", "InventoryAPIv3", "LibraryAPIv3", "ViewerAsset",
        "SimulatorFeatures", "GetObjectCost", "ObjectMedia",
        "ExtEnvironment", "RegionExperiences", "GetExperienceInfo",
        "UpdateScriptAgent", "LSLSyntax", "UpdateNotecardAgentInventory", "SendUserReport",
        "ProvisionVoiceAccountRequest", "VoiceSignalingRequest",
        "PersistentChatHistoryRequest",
    ]);
    // Ask for the FULL cap set first, in a single POST - the seed grant only hands
    // back the caps you request.
    let lists = [full, seed_bootstrap_cap_names()];

    let session_id = trim_quotes(session_id);
    let mut last_keys: Vec<String> = Vec::new();
    let mut last_status = 0u16;
    let mut last_body = String::new();

    for names in &lists {
        let payload = crate::bridge::util::llsd_array_xml(names);
        let mut headers = vec![
            ("Content-Type".to_string(), "application/llsd+xml".to_string()),
        ];
        if !session_id.is_empty() {
            headers.push(("X-SecondLife-Session-ID".to_string(), session_id.clone()));
        }
        let (pin, pinned_ip) = proxy::simhost_pin(&seed_url, &sim_ip).await;
        let exchange = match proxy::exchange(
            &state.ua,
            "POST",
            &seed_url,
            &payload,
            "application/llsd+xml",
            &headers,
            pin,
            Duration::from_secs(45),
            true,
        )
        .await
        {
            Ok(e) => e,
            Err(e) => {
                // One request erroring shouldn't sink the whole seed grant - fall
                // through to the next (smaller) list, and only fail if every one does.
                crate::dlog!("seed caps: request failed ({e})");
                last_body = String::new();
                last_keys.clear();
                continue;
            }
        };
        last_status = exchange.status;
        last_body = exchange.body.clone();
        last_keys = llsd_cap_keys(&last_body);
        if seed_has_region_caps(&last_keys) {
            return json!({
                "ok": true,
                "body": last_body,
                "caps": llsd_cap_map(&last_body),
                "contentType": if exchange.content_type.is_empty() { "application/llsd+xml".to_string() } else { exchange.content_type },
                "capKeys": last_keys,
                "status": last_status,
                "responseBytes": exchange.body.len(),
                "requestBytes": payload.len(),
                "simPinnedIp": pinned_ip,
            });
        }
    }

    let got = last_keys.iter().take(12).cloned().collect::<Vec<_>>().join(", ");
    let mut failed = json!({
        "ok": false,
        "body": last_body,
        "caps": llsd_cap_map(&last_body),
        "contentType": "application/llsd+xml",
        "capKeys": last_keys,
        "status": last_status,
        "simPinnedIp": sim_ip,
    });
    UiText::new("login.seedGrantMissingRegionCaps", json!({ "keys": got }))
    .fields(&mut failed, "error");
    failed
}

const LOGIN_OPTIONS: &[&str] = &[
    "inventory-root", "inventory-skeleton", "inventory-lib-root", "inventory-lib-owner",
    "inventory-skel-lib", "initial-outfit", "gestures", "display_names", "event_categories",
    "event_notifications", "classified_categories", "adult_compliant", "buddy-list",
    "newuser-config", "ui-config", "advanced-mode", "login-flags", "map-server-url",
    "global-textures", "max-agent-groups", "voice-config", "tutorial_setting",
];

/// Minibee talks to Second Life only: the beta grid by name, the main grid
/// for anything else.
fn grid_login_url(grid: &str) -> &'static str {
    match grid {
        "aditi" => "https://login.aditi.lindenlab.com/cgi-bin/login.cgi",
        _ => "https://login.agni.lindenlab.com/cgi-bin/login.cgi",
    }
}

/// Split a username into first/last, treating a space, dot, or underscore as the
/// separator. Deliberately lenient, to match the legacy viewer forms "First Last",
/// "first.last", and "first_last"; a lone name gets "Resident" as the last name.
fn parse_username(raw: &str) -> (String, String) {
    let t = raw.trim();
    if let Some(i) = t.find([' ', '.', '_']) {
        let first = t[..i].trim().to_string();
        let last = t[i + 1..].trim();
        (first, if last.is_empty() { "Resident".into() } else { last.to_string() })
    } else {
        (t.to_string(), "Resident".to_string())
    }
}

/// Assemble the full login payload from the UI credentials plus native version/hwid,
/// so that none of the payload construction has to happen in JS.
fn assemble_login_body(state: &AppState, cred: &Value) -> Value {
    let cs = |k: &str| cred.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let cb = |k: &str| cred.get(k).and_then(|v| v.as_bool()).unwrap_or(false);
    // The endpoint follows from the grid alone: nothing the caller sends can
    // aim a login, and the credentials it carries, anywhere else.
    let url = grid_login_url(&cs("grid"));
    let (first, last) = parse_username(&cs("username"));
    let channel = state.version.get("channel").and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_else(|| crate::bridge::state::viewer_channel("Minibee-Viewer"));
    let version = state.version.get("version").and_then(|v| v.as_str()).unwrap_or("0.0.0");
    let start = {
        let s = cs("start");
        if s.is_empty() { "last".to_string() } else { s }
    };
    let platform = crate::bridge::platform::login_platform();
    let mut body = json!({
        "url": url,
        "passwd": cs("password"),
        "start": start,
        "channel": channel,
        "version": version,
        "platform": platform.platform,
        "platform_version": platform.platform_version,
        "platform_string": platform.platform_string,
        "address_size": crate::bridge::platform::login_address_size(),
        "extended_errors": true,
        "last_exec_event": 0,
        "last_exec_duration": 0,
        "agree_to_tos": cb("agreeToTos"),
        "read_critical": cb("readCritical"),
        "token": cs("token"),
        "mfa_hash": cs("mfaHash"),
        "options": LOGIN_OPTIONS,
    });
    body["first"] = json!(first);
    body["last"] = json!(last);
    body
}

/// Unseal the remembered MFA record (`mfaSealed`) into `mfaHash` with the
/// password being submitted. The record is authenticated, so a password it was
/// not sealed under opens to nothing and no hash is sent - the grid then answers
/// exactly as it would with no record at all (a key error, or an MFA challenge).
/// The record never travels further than this - not into the login body, not
/// into the reconnect stash. Returns whether a hash was recovered.
async fn unseal_stored_mfa(credentials: &mut Value) -> bool {
    let sealed = gs(credentials, "mfaSealed");
    let password = gs(credentials, "password");
    if let Some(m) = credentials.as_object_mut() {
        m.remove("mfaSealed");
    }
    if sealed.is_empty() || password.is_empty() {
        return false;
    }
    // The KDF is deliberately slow; keep it off the async workers.
    let opened = tokio::task::spawn_blocking(move || crate::bridge::mfa::open(&password, &sealed))
        .await
        .ok()
        .flatten();
    match (opened, credentials.as_object_mut()) {
        (Some(hash), Some(m)) => {
            m.insert("mfaHash".into(), json!(hash));
            true
        }
        _ => {
            crate::dlog!("login: the stored MFA record did not open with this password; logging in without it");
            false
        }
    }
}

/// Seal a fresh `mfa_hash` from the grid under the password it was earned with,
/// for the UI to keep on disk. Nothing to seal (no hash, or an account-type login
/// with no password) gives `Value::Null`.
async fn seal_mfa_for_client(password: &str, mfa_hash: &str) -> Value {
    if password.is_empty() || mfa_hash.is_empty() {
        return Value::Null;
    }
    let (password, hash) = (password.to_string(), mfa_hash.to_string());
    match tokio::task::spawn_blocking(move || crate::bridge::mfa::seal(&password, &hash)).await {
        Ok(Some(sealed)) => Value::String(sealed),
        _ => Value::Null,
    }
}

/// The stashed login, re-aimed at "last": a reconnect should put the user back
/// where they were, not at the start location they typed at first login.
fn relogin_credentials(mut creds: Value) -> Value {
    if let Some(m) = creds.as_object_mut() {
        m.insert("start".into(), json!("last"));
    }
    creds
}

/// True when an explicit logout happened between `started_at` (the logout
/// generation a reconnect recorded before its HTTP login) and `now`.
fn logged_out_since(started_at: Option<u64>, now: u64) -> bool {
    matches!(started_at, Some(g) if g != now)
}

/// Where a login server sends a login it does not answer itself: its reply
/// says "indeterminate" and names the address to ask next and the method to
/// call there. None for every other reply - and for a handover that cannot be
/// followed: the login carries the account's password, so it goes on only
/// under TLS, and only by a name XML-RPC can spell.
fn login_handover(reply: &Map<String, Value>) -> Option<(String, String)> {
    let said = |key: &str| reply.get(key).and_then(Value::as_str).unwrap_or("");
    if said("login") != "indeterminate" {
        return None;
    }
    let url = Url::parse(said("next_url")).ok().filter(|url| url.scheme() == "https")?;
    let method = said("next_method");
    is_xmlrpc_method(method).then(|| (url.into(), method.to_string()))
}

/// A method name as XML-RPC spells one: letters, digits, and `_ . : /`.
fn is_xmlrpc_method(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'/'))
}

/// What a login server says of a handover, for the page to show while it
/// waits: the reply's message, cut to a few lines. None when it says nothing.
fn handover_words(reply: &Map<String, Value>) -> Option<String> {
    let words = reply.get("message").and_then(Value::as_str)?.trim();
    (!words.is_empty()).then(|| words.chars().take(MAX_HANDOVER_WORDS).collect())
}

/// One login, asked wherever the grid's login servers hand it on to, and the
/// reply that ends it. `post` sends a call to an address, `handed_on` hears
/// what a server says of a handover, and `ended` says whether the login has
/// been called off meanwhile (see `logged_out_since`). A handover that cannot
/// be followed, or one too many, is the login's reply as it stands: no login,
/// in the server's own words.
async fn follow_login<Posted>(
    url: &str,
    body: &Value,
    post: impl Fn(String, String) -> Posted,
    handed_on: impl Fn(&str),
    ended: impl Fn() -> bool,
) -> Result<Map<String, Value>, String>
where
    Posted: Future<Output = Result<proxy::ExchangeResult, String>>,
{
    let mut url = url.to_string();
    let mut method = LOGIN_METHOD.to_string();
    let mut handovers = 0;
    loop {
        let ex = post(url.clone(), build_login_xml(body, &method))
            .await
            .map_err(|e| ui_err("err.loginHttpError", json!({ "error": crate::uitext::plain(&e) })))?;
        if !(200..300).contains(&ex.status) {
            return Err(ui_err("err.loginHttpStatus", json!({ "status": ex.status })));
        }
        let reply = parse_login_response(&ex.body)?;
        let next = if handovers < MAX_LOGIN_HANDOVERS { login_handover(&reply) } else { None };
        let Some((next_url, next_method)) = next else {
            return Ok(reply);
        };
        // The password goes no further for a login its user has ended.
        if ended() {
            return Err(ui_err("err.loggedOutDuringReconnect", json!({})));
        }
        if let Some(words) = handover_words(&reply) {
            handed_on(&words);
        }
        crate::dlog!("login: handed on to {} as {}", log_host(&next_url), next_method);
        handovers += 1;
        url = next_url;
        method = next_method;
    }
}

pub async fn login(app: &AppHandle, state: Arc<AppState>, credentials: Value) -> Result<Value, String> {
    login_with(app, state, credentials, None).await
}

/// Auto-reconnect: replay the login the core stashed at login time. If the user
/// logs out while this HTTP login is still in flight, the reply is dropped -
/// nothing is stashed and an error comes back - so the UI never starts a
/// session the user has just ended. Errors when nothing is stashed.
pub async fn relogin(app: &AppHandle, state: Arc<AppState>) -> Result<Value, String> {
    let generation = state.logout_gen.load(Ordering::SeqCst);
    let creds = state
        .creds
        .reveal()
        .ok_or_else(|| ui_err("err.noStoredSession", json!({})))?;
    login_with(app, state, relogin_credentials(creds), Some(generation)).await
}

async fn login_with(
    app: &AppHandle,
    state: Arc<AppState>,
    mut credentials: Value,
    logout_gen_at_start: Option<u64>,
) -> Result<Value, String> {
    let stored_mfa_used = unseal_stored_mfa(&mut credentials).await;
    let body = assemble_login_body(&state, &credentials);
    let url = body
        .get("url")
        .and_then(|u| u.as_str())
        .ok_or_else(|| ui_err("err.urlRequired", json!({})))?
        .to_string();

    // A logout that landed while this reconnect was on the wire wins: the user
    // ended the session, so this reply must not restore the credential stash
    // or reach the UI as a session to start.
    let logged_out = || logged_out_since(logout_gen_at_start, state.logout_gen.load(Ordering::SeqCst));

    // The login server goes through the same guarded path as seed caps:
    // proxy::exchange checks the address the name resolves to, connects to
    // exactly that address, and re-guards every redirect hop - which closes the
    // redirect-to-internal and DNS-rebinding SSRF windows that a plain
    // redirect-following client would leave open. An address the login is
    // handed on to is asked the same way.
    let ua = state.ua.as_str();
    let post = |url: String, xml: String| async move {
        proxy::exchange(ua, "POST", &url, &xml, "text/xml", &[], None, Duration::from_secs(90), true).await
    };
    // What a server says of a handover is the page's to show while it waits.
    let handed_on = |words: &str| {
        let _ = app.emit("minibee-viewer://login-progress", json!({ "message": words }));
    };
    let parsed = follow_login(&url, &body, post, handed_on, &logged_out).await?;

    let login_ok = matches!(parsed.get("login"), Some(Value::Bool(true)))
        || matches!(parsed.get("login"), Some(Value::String(s)) if s == "true");

    if login_ok && logged_out() {
        crate::dlog!("relogin: logged out while the login was in flight - dropping the reply");
        return Err(ui_err("err.loggedOutDuringReconnect", json!({})));
    }

    // Stash the login payload for auto-reconnect (SecretStore keeps it obfuscated
    // in memory). Reuse the persistent MFA hash from the response and pre-accept
    // TOS/critical so a replay can log back in without a fresh interactive
    // challenge. Only the Rust core ever holds this - the JS side never keeps the
    // password after the initial submit.
    if login_ok {
        let mut relogin = credentials.clone();
        if let Value::Object(ref mut m) = relogin {
            m.insert("token".into(), json!(""));
            m.insert("agreeToTos".into(), json!(true));
            m.insert("readCritical".into(), json!(true));
            if let Some(hash) = parsed.get("mfa_hash").cloned() {
                m.insert("mfaHash".into(), hash);
            }
        }
        state.creds.stash(&relogin);
    }

    if login_ok {
        // Remember the Current Outfit folder so the post-arrival outfit restore
        // knows where the worn-attachment links live.
        let cof = cof_folder_id(&parsed);
        if !cof.is_empty() {
            crate::dlog!("login: current outfit folder {cof}");
        }
        *state.cof_folder.lock().unwrap() = cof;
        *state.inv_root.lock().unwrap() = inventory_root_id(&parsed);
        *state.inv_trash.lock().unwrap() = trash_folder_id(&parsed);
        *state.landmark_folders.lock().unwrap() = landmark_folder_ids(&parsed);
        *state.script_folders.lock().unwrap() = script_folder_ids(&parsed);
        *state.notecard_folders.lock().unwrap() = notecard_folder_ids(&parsed);
        let grid = credentials.get("grid").and_then(|v| v.as_str()).unwrap_or("");
        *state.grid.lock().unwrap() = grid.to_ascii_lowercase();
        *state.currency.lock().unwrap() = Some(crate::bridge::currency::CurrencyContext {
            agent_id: trim_quotes(&map_str(&parsed, "agent_id")),
            secure_session_id: trim_quotes(&map_str(&parsed, "secure_session_id")),
            helper_uri: crate::bridge::currency::helper_uri_for(grid, &map_str(&parsed, "helper_uri")),
            linden_grid: true, // Second Life only - Agni or Aditi
        });
        *state.udp_blacklist.lock().unwrap() = udp_blacklist_names(&parsed);
    }

    let seed = if login_ok { login_seed(&parsed) } else { None };
    let seed_caps = match &seed {
        Some((seed_url, sim_ip)) => {
            let session_id = parsed.get("session_id").and_then(|v| v.as_str()).unwrap_or("");
            fetch_login_seed_caps(&state, seed_url, sim_ip, session_id).await
        }
        None => json!({ "ok": false }),
    };

    // The grid's "remember this device" hash goes back to the UI sealed under
    // the password only; the plaintext stays in the core (reconnect stash).
    let mfa_sealed = if login_ok {
        seal_mfa_for_client(&gs(&credentials, "password"), &map_str(&parsed, "mfa_hash")).await
    } else {
        Value::Null
    };

    crate::dlog!(
        "login ok={} seedCaps ok={} keys={} status={} err={} mfa stored={} sealed={}",
        login_ok,
        seed_caps.get("ok").and_then(|v| v.as_bool()).unwrap_or(false),
        seed_caps.get("capKeys").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0),
        seed_caps.get("status").and_then(|v| v.as_u64()).unwrap_or(0),
        seed_caps.get("error").and_then(|v| v.as_str()).unwrap_or(""),
        stored_mfa_used,
        !mfa_sealed.is_null()
    );

    // The region's capabilities took their time as well, and a logout that
    // landed meanwhile wins just the same.
    if login_ok && logged_out() {
        crate::dlog!("relogin: logged out while the region's capabilities were fetched - dropping the reply");
        return Err(ui_err("err.loggedOutDuringReconnect", json!({})));
    }

    // The session this login starts takes the seed over: it asks it again
    // itself when the answer above brought no capabilities, and when its
    // event queue goes away. A login that failed leaves none behind.
    *state.login_seed.lock().unwrap() = seed;

    Ok(json!({
        "login": trim_login_for_client(&parsed),
        "classified": classify_login(&parsed),
        "parsed": if login_ok { normalize_login(&parsed) } else { Value::Null },
        "circuit": Value::Null,
        "seedCaps": seed_caps,
        "mfaSealed": mfa_sealed,
        "mfaStoredUsed": stored_mfa_used,
    }))
}

#[cfg(test)]
#[path = "../tests/bridge/login.rs"]
mod tests;
