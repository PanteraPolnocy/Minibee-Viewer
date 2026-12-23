//! The `login_to_simulator` XML-RPC call: building it, parsing the response, and fetching seed capabilities.

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use md5::{Digest, Md5};
use serde_json::{json, Map, Value};

use crate::bridge::proxy;
use crate::bridge::state::AppState;
use crate::bridge::util::{
    llsd_cap_keys, llsd_cap_map, normalize_seed_url, normalize_sim_ip, seed_has_region_caps,
    trim_quotes, xml_escape,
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

pub fn build_login_xml(p: &Value) -> String {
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

    xmlrpc_call("login_to_simulator", &members.join(""))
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn md5_known_vector() {
        assert_eq!(md5_hex("password"), "5f4dcc3b5aa765d61d8327deb882cf99");
    }

    #[test]
    fn cof_folder_id_finds_the_current_outfit() {
        let mut login = Map::new();
        login.insert(
            "inventory-skeleton".into(),
            json!([
                { "name": "My Inventory", "folder_id": "aa000000-0000-0000-0000-000000000001", "type_default": 8 },
                { "name": "Current Outfit", "folder_id": "bb000000-0000-0000-0000-000000000002", "type_default": 46 },
                { "name": "Landmarks", "folder_id": "cc000000-0000-0000-0000-000000000003", "type_default": 3 },
            ]),
        );
        assert_eq!(cof_folder_id(&login), "bb000000-0000-0000-0000-000000000002");
    }

    #[test]
    fn cof_folder_id_handles_missing_or_malformed_skeleton() {
        assert_eq!(cof_folder_id(&Map::new()), "");
        let mut login = Map::new();
        login.insert("inventory-skeleton".into(), json!("not an array"));
        assert_eq!(cof_folder_id(&login), "");
        let mut login = Map::new();
        login.insert(
            "inventory-skeleton".into(),
            json!([{ "name": "Landmarks", "folder_id": "cc000000-0000-0000-0000-000000000003", "type_default": 3 }]),
        );
        assert_eq!(cof_folder_id(&login), "", "no COF folder means no restore, not a crash");
    }

    #[test]
    fn landmark_folder_ids_take_landmarks_and_favorites_only() {
        let mut login = Map::new();
        login.insert(
            "inventory-skeleton".into(),
            json!([
                { "name": "My Inventory", "folder_id": "aa000000-0000-0000-0000-000000000001", "type_default": 8 },
                { "name": "Favorites", "folder_id": "ee000000-0000-0000-0000-000000000005", "type_default": 23 },
                { "name": "Landmarks", "folder_id": "cc000000-0000-0000-0000-000000000003", "type_default": 3 },
            ]),
        );
        assert_eq!(
            landmark_folder_ids(&login),
            vec!["cc000000-0000-0000-0000-000000000003", "ee000000-0000-0000-0000-000000000005"]
        );
        assert!(landmark_folder_ids(&Map::new()).is_empty());
    }

    #[test]
    fn script_folder_ids_take_the_scripts_folder_only() {
        let mut login = Map::new();
        login.insert(
            "inventory-skeleton".into(),
            json!([
                { "name": "My Inventory", "folder_id": "aa000000-0000-0000-0000-000000000001", "type_default": 8 },
                { "name": "Scripts", "folder_id": "dd000000-0000-0000-0000-000000000004", "type_default": 10 },
                { "name": "Notecards", "folder_id": "ee000000-0000-0000-0000-000000000007", "type_default": 7 },
            ]),
        );
        assert_eq!(script_folder_ids(&login), vec!["dd000000-0000-0000-0000-000000000004"]);
        assert!(script_folder_ids(&Map::new()).is_empty());
        assert_eq!(notecard_folder_ids(&login), vec!["ee000000-0000-0000-0000-000000000007"]);
        assert!(notecard_folder_ids(&Map::new()).is_empty());
    }

    #[test]
    fn every_cap_we_use_is_requested() {
        // Mirrors the list built in fetch_login_seed_caps.
        let mut requested = seed_bootstrap_cap_names();
        requested.extend_from_slice(&[
            "AgentState", "AvatarPickerSearch", "HomeLocation", "ReadOfflineMsgs", "UserInfo",
            "GetMetadata", "GetMesh", "GetMesh2", "GetTexture", "FetchInventory2",
            "FetchInventoryDescendents2", "InventoryAPIv3", "LibraryAPIv3", "ViewerAsset",
            "SimulatorFeatures", "GetObjectCost", "ObjectMedia",
            "ExtEnvironment", "RegionExperiences", "GetExperienceInfo",
            "UpdateScriptAgent", "LSLSyntax", "UpdateNotecardAgentInventory", "SendUserReport",
            "ProvisionVoiceAccountRequest", "VoiceSignalingRequest",
            "PersistentChatHistoryRequest",
        ]);
        let missing: Vec<&&str> =
            CAPS_WE_USE.iter().filter(|c| !requested.contains(c)).collect();
        assert!(missing.is_empty(), "caps used but never requested: {missing:?}");
    }

    #[test]
    fn the_fallback_cap_list_keeps_the_essentials() {
        let boot = seed_bootstrap_cap_names();
        for needed in ["EventQueueGet", "GetDisplayNames", "RemoteParcelRequest", "InterestList"] {
            assert!(boot.contains(&needed), "{needed} missing from the fallback list");
        }
    }

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn parse_username_variants() {
        assert_eq!(parse_username("Ruth Lee"), ("Ruth".into(), "Lee".into()));
        assert_eq!(parse_username("ruth.resident"), ("ruth".into(), "resident".into()));
        assert_eq!(parse_username("Ruth"), ("Ruth".into(), "Resident".into()));
        assert_eq!(parse_username("Bob Resident"), ("Bob".into(), "Resident".into()));
    }

    #[test]
    fn parse_sl_vector_reads_r_prefixed() {
        assert_eq!(parse_sl_vector("[r0.5, r1, r0]"), Some((0.5, 1.0, 0.0)));
        assert_eq!(parse_sl_vector("garbage"), None);
    }

    #[test]
    fn classify_login_cases() {
        let case = |v: Value| classify_login(&obj(v));
        assert_eq!(case(json!({ "login": true }))["ok"], true);
        assert_eq!(case(json!({ "login": false, "reason": "tos" }))["type"], "tos");
        assert_eq!(case(json!({ "login": false, "reason": "critical" }))["type"], "critical");
        assert_eq!(case(json!({ "login": false, "reason": "mfa_challenge" }))["type"], "mfa");
        assert_eq!(case(json!({ "login": false, "message": "Enter your authenticator code" }))["type"], "mfa");
        assert_eq!(case(json!({ "login": false, "reason": "key", "message": "bad login" }))["type"], "error");
        // The grid's own message passes through with no key of ours...
        let theirs = case(json!({ "login": false, "reason": "key", "message": "bad login" }));
        assert_eq!(theirs["message"], "bad login");
        assert!(theirs.get("messageKey").is_none());
        // ...and a reply that says nothing gets our line, keyed.
        let silent = case(json!({ "login": false, "reason": "key" }));
        assert_eq!(silent["message"], "Login failed.");
        assert_eq!(silent["messageKey"], "login.failed");
        assert_eq!(silent["messageArgs"], json!({}));
    }

    #[test]
    fn a_broken_login_reply_is_refused_with_a_keyed_error() {
        let err = parse_login_response("<not-xmlrpc").unwrap_err();
        assert_eq!(crate::uitext::plain(&err), "Invalid XML-RPC response");
        assert_eq!(UiText::decode(&err).unwrap().key, "err.invalidXmlrpcResponse");
        let no_struct = parse_login_response("<methodResponse><params></params></methodResponse>").unwrap_err();
        assert_eq!(UiText::decode(&no_struct).unwrap().key, "err.xmlrpcNoStruct");
    }

    #[test]
    fn normalize_login_maps_agent_region_buddies() {
        let m = obj(json!({
            "login": true, "agent_id": "\"11111111-1111-1111-1111-111111111111\"",
            "session_id": "22222222-2222-2222-2222-222222222222", "circuit_code": 12345,
            "sim_ip": "1.2.3.4", "sim_port": 13005, "first_name": "Ruth", "last_name": "Resident",
            "region_x": 256000, "region_y": 257024, "sim_name": "Natoma",
            "look_at": "[r0, r1, r0]",
            "buddy-list": [{ "buddy_id": "33333333-3333-3333-3333-333333333333", "buddy_rights_has": 1, "buddy_rights_given": 2 }],
        }));
        let n = normalize_login(&m);
        assert_eq!(n["agent"]["id"], "11111111-1111-1111-1111-111111111111");
        assert_eq!(n["agent"]["displayName"], "Ruth Resident");
        assert_eq!(n["circuitCode"], 12345);
        assert_eq!(n["simIp"], "1.2.3.4");
        assert_eq!(n["region"]["name"], "Natoma");
        assert_eq!(n["region"]["x"], 1000); // = 256000 / 256
        assert_eq!(n["region"]["y"], 1004); // = 257024 / 256
        assert_eq!(n["buddies"][0]["id"], "33333333-3333-3333-3333-333333333333");
        assert_eq!(n["buddies"][0]["rightsGiven"], 2);
        assert_eq!(n["lookAt"]["y"], 1.0);
    }

    #[test]
    fn password_is_salted_md5_of_full_password() {
        // "password" becomes "$1$" + md5("password").
        let p = json!({ "passwd": "password" });
        assert_eq!(sl_login_passwd(&p), "$1$5f4dcc3b5aa765d61d8327deb882cf99");
        let a = sl_login_passwd(&json!({ "passwd": "0123456789abcdefEXTRA" }));
        let b = sl_login_passwd(&json!({ "passwd": "0123456789abcdef" }));
        assert_ne!(a, b);
    }

    #[test]
    fn password_not_trimmed() {
        // Leading and trailing spaces are part of the password; trimming them would
        // hash something other than what the user actually set.
        let spaced = sl_login_passwd(&json!({ "passwd": " secret " }));
        let plain = sl_login_passwd(&json!({ "passwd": "secret" }));
        assert_ne!(spaced, plain);
    }

    #[test]
    fn long_passwords_hash_in_full() {
        // A password past the old 16-char SL cap must still hash in full, and hash
        // the same regardless of any passwdMax hint - the login server never trims.
        let pw = "0123456789abcdefghij"; // 20 characters
        let a = sl_login_passwd(&json!({ "passwd": pw, "passwdMax": 16 }));
        let b = sl_login_passwd(&json!({ "passwd": pw, "passwdMax": 255 }));
        assert_eq!(a, b);
        assert_ne!(a, sl_login_passwd(&json!({ "passwd": "0123456789abcdef" })));
    }

    #[test]
    fn build_login_xml_shapes_request() {
        let p = json!({
            "username": "resident",
            "passwd": "password",
            "channel": "Minibee",
            "version": "1.2.3",
            "agree_to_tos": true,
            "options": ["inventory-root", "buddy-list"]
        });
        let xml = build_login_xml(&p);
        assert!(xml.contains("<methodName>login_to_simulator</methodName>"));
        assert!(xml.contains("<name>username</name><value><string>resident</string>"));
        assert!(xml.contains("$1$5f4dcc3b5aa765d61d8327deb882cf99"));
        assert!(xml.contains("<name>agree_to_tos</name><value><boolean>1</boolean>"));
        assert!(xml.contains("<value><string>inventory-root</string></value>"));
        // When start isn't set, it should default to "last".
        assert!(xml.contains("<name>start</name><value><string>last</string>"));
    }

    #[test]
    fn parse_login_response_reads_scalars_and_nested() {
        let xml = r#"<?xml version="1.0"?><methodResponse><params><param><value><struct>
            <member><name>login</name><value><boolean>1</boolean></value></member>
            <member><name>sim_port</name><value><int>13005</int></value></member>
            <member><name>first_name</name><value><string>Test</string></value></member>
            <member><name>look_at</name><value><array><data>
                <value><string>r0</string></value><value><string>r1</string></value>
            </data></array></value></member>
        </struct></value></param></params></methodResponse>"#;
        let m = parse_login_response(xml).unwrap();
        assert_eq!(m.get("login"), Some(&json!(true)));
        assert_eq!(m.get("sim_port"), Some(&json!(13005)));
        assert_eq!(m.get("first_name"), Some(&json!("Test")));
        assert_eq!(m.get("look_at").unwrap().as_array().unwrap().len(), 2);
    }

    #[test]
    fn parse_login_response_rejects_bad_xml() {
        assert!(parse_login_response("<not-xmlrpc").is_err());
    }

    #[test]
    fn parse_login_response_refuses_a_dtd() {
        // XML-RPC has no use for a DTD; one in the reply is an entity bomb waiting to go off.
        let xml = r#"<?xml version="1.0"?><!DOCTYPE lol [<!ENTITY a "aaaa">]><methodResponse><params><param><value><struct>
            <member><name>login</name><value><string>&a;</string></value></member>
        </struct></value></param></params></methodResponse>"#;
        assert!(parse_login_response(xml).is_err());
    }

    #[test]
    fn trash_folder_id_finds_the_trash() {
        let mut login = Map::new();
        login.insert(
            "inventory-skeleton".into(),
            json!([
                { "name": "My Inventory", "folder_id": "aa000000-0000-0000-0000-000000000001", "type_default": 8 },
                { "name": "Trash", "folder_id": "ff000000-0000-0000-0000-00000000000e", "type_default": 14 },
            ]),
        );
        assert_eq!(trash_folder_id(&login), "ff000000-0000-0000-0000-00000000000e");
        assert_eq!(trash_folder_id(&Map::new()), "", "no Trash folder means no move, not a crash");
    }

    #[test]
    fn relogin_goes_back_to_last_and_drops_a_reply_after_logout() {
        // The typed start location (a region, "home") is for the first login only.
        let creds = relogin_credentials(json!({ "username": "ann.lee", "start": "uri:Natoma&128&128&25" }));
        assert_eq!(creds["start"], "last");
        assert_eq!(creds["username"], "ann.lee");
        // A fresh login records no generation and is never dropped.
        assert!(!logged_out_since(None, 5));
        // A reconnect is dropped only if a logout happened after it started.
        assert!(!logged_out_since(Some(3), 3));
        assert!(logged_out_since(Some(3), 4));
    }

    #[test]
    fn trim_login_keeps_whitelist_and_normalizes_seed() {
        let mut m = Map::new();
        m.insert("login".into(), json!(true));
        m.insert("sim_ip".into(), json!("8.8.8.8"));
        m.insert("secret_extra".into(), json!("should be dropped"));
        m.insert(
            "seed_capability".into(),
            json!("https://simhost-1234/abcdef.agni.secondlife.io:12043/cap/foo"),
        );
        let out = trim_login_for_client(&m);
        let obj = out.as_object().unwrap();
        assert!(obj.contains_key("login"));
        assert!(obj.contains_key("sim_ip"));
        assert!(!obj.contains_key("secret_extra"), "non-whitelisted keys dropped");
        assert_eq!(
            obj.get("seed_capability").unwrap().as_str().unwrap(),
            "https://simhost-1234abcdef.agni.secondlife.io:12043/cap/foo"
        );
        assert!(obj.contains_key("seed_capability_raw"));
    }

    #[test]
    fn trim_login_withholds_the_plaintext_mfa_hash() {
        let mut m = Map::new();
        m.insert("login".into(), json!(true));
        m.insert("mfa_hash".into(), json!("device-token"));
        let out = trim_login_for_client(&m);
        assert!(out.get("mfa_hash").is_none(), "the UI only ever gets the hash sealed");
    }

    #[test]
    fn udp_blacklist_is_read_from_the_login_reply() {
        let mut m = Map::new();
        assert!(udp_blacklist_names(&m).is_empty(), "a reply that names none");
        m.insert(
            "udp_blacklist".into(),
            json!("EnableSimulator,TeleportFinish, CrossedRegion ,,OpenCircuit"),
        );
        let names = udp_blacklist_names(&m);
        assert_eq!(names.len(), 4, "blank entries name nothing");
        assert!(names.contains("TeleportFinish") && names.contains("CrossedRegion"));
    }

    #[test]
    fn the_seed_is_read_from_the_login_reply_with_the_simulators_address() {
        let reply = |pairs: &[(&str, Value)]| -> Map<String, Value> {
            pairs.iter().map(|(key, value)| (key.to_string(), value.clone())).collect()
        };
        let seed = json!("https://sim.example:12043/cap/seed");
        assert_eq!(
            login_seed(&reply(&[("seed_capability", seed.clone()), ("sim_ip", json!("192.0.2.7"))])),
            Some(("https://sim.example:12043/cap/seed".to_string(), "192.0.2.7".to_string()))
        );
        // An address that is no text is taken as it is written; none is none.
        assert_eq!(
            login_seed(&reply(&[("seed_capability", seed.clone()), ("sim_ip", json!(7))])),
            Some(("https://sim.example:12043/cap/seed".to_string(), "7".to_string()))
        );
        assert_eq!(
            login_seed(&reply(&[("seed_capability", seed)])),
            Some(("https://sim.example:12043/cap/seed".to_string(), String::new()))
        );
        // A reply without a seed names none, whatever else it holds.
        for no_seed in [
            reply(&[]),
            reply(&[("sim_ip", json!("192.0.2.7"))]),
            reply(&[("seed_capability", json!("")), ("sim_ip", json!("192.0.2.7"))]),
            reply(&[("seed_capability", json!(7)), ("sim_ip", json!("192.0.2.7"))]),
            reply(&[("seed_capability", Value::Null)]),
        ] {
            assert_eq!(login_seed(&no_seed), None, "{no_seed:?}");
        }
    }

    #[tokio::test]
    async fn stored_mfa_opens_with_the_password_and_is_never_forwarded() {
        let sealed = crate::bridge::mfa::seal("hunter2", "device-token").unwrap();

        // Right password: the hash lands in mfaHash and the record itself goes.
        let mut good = json!({ "password": "hunter2", "mfaSealed": sealed, "mfaHash": "" });
        assert!(unseal_stored_mfa(&mut good).await);
        assert_eq!(good["mfaHash"], "device-token");
        assert!(good.get("mfaSealed").is_none());

        // A password the record was not sealed under (a typo, or changed since)
        // opens nothing: no hash goes out, and the record still goes.
        let mut wrong = json!({ "password": "changed", "mfaSealed": sealed });
        assert!(!unseal_stored_mfa(&mut wrong).await);
        assert!(wrong.get("mfaHash").is_none() && wrong.get("mfaSealed").is_none());

        // No record, or nothing to open it with: a plain login.
        let mut bare = json!({ "password": "hunter2" });
        assert!(!unseal_stored_mfa(&mut bare).await);
        let mut no_password = json!({ "password": "", "mfaSealed": sealed });
        assert!(!unseal_stored_mfa(&mut no_password).await);

        // Sealing for the client needs both halves; the result opens with the password.
        assert!(seal_mfa_for_client("hunter2", "").await.is_null());
        assert!(seal_mfa_for_client("", "device-token").await.is_null());
        let back = seal_mfa_for_client("hunter2", "device-token").await;
        assert_eq!(crate::bridge::mfa::open("hunter2", back.as_str().unwrap()).as_deref(), Some("device-token"));
    }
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

pub async fn login(state: Arc<AppState>, credentials: Value) -> Result<Value, String> {
    login_with(state, credentials, None).await
}

/// Auto-reconnect: replay the login the core stashed at login time. If the user
/// logs out while this HTTP login is still in flight, the reply is dropped -
/// nothing is stashed and an error comes back - so the UI never starts a
/// session the user has just ended. Errors when nothing is stashed.
pub async fn relogin(state: Arc<AppState>) -> Result<Value, String> {
    let generation = state.logout_gen.load(Ordering::SeqCst);
    let creds = state
        .creds
        .reveal()
        .ok_or_else(|| ui_err("err.noStoredSession", json!({})))?;
    login_with(state, relogin_credentials(creds), Some(generation)).await
}

async fn login_with(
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
    let xml = build_login_xml(&body);

    // The login server goes through the same guarded path as seed caps:
    // proxy::exchange checks the address the name resolves to, connects to
    // exactly that address, and re-guards every redirect hop - which closes the
    // redirect-to-internal and DNS-rebinding SSRF windows that a plain
    // redirect-following client would leave open.
    let ex = proxy::exchange(
        &state.ua,
        "POST",
        &url,
        &xml,
        "text/xml",
        &[],
        None,
        Duration::from_secs(90),
        true,
    )
    .await
    .map_err(|e| ui_err("err.loginHttpError", json!({ "error": crate::uitext::plain(&e) })))?;
    if !(200..300).contains(&ex.status) {
        return Err(ui_err("err.loginHttpStatus", json!({ "status": ex.status })));
    }
    let parsed = parse_login_response(&ex.body)?;

    let login_ok = matches!(parsed.get("login"), Some(Value::Bool(true)))
        || matches!(parsed.get("login"), Some(Value::String(s)) if s == "true");

    // A logout that landed while this reconnect was on the wire wins: the user
    // ended the session, so this reply must not restore the credential stash
    // or reach the UI as a session to start.
    let logged_out = || logged_out_since(logout_gen_at_start, state.logout_gen.load(Ordering::SeqCst));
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
