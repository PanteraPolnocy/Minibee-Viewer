//! LSL scripts: list the ones in the agent's inventory, download their source,
//! save/compile through the region caps, and serve the grid's LSL language
//! data to the editor.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde_json::{json, Map, Value};
use tauri::State;

use crate::bridge::inventory::{self, AT_LSL_TEXT};
use crate::bridge::proxy;
use crate::bridge::state::AppState;
use crate::bridge::util::vstr;
use crate::codec;
use crate::uitext::ui_err;

type Cmd = Result<Value, String>;

/// The rejection every script command gives without a live session.
fn no_active_session() -> String {
    ui_err("err.noActiveSession", json!({}))
}

/// An item id that is not a real, non-nil UUID.
fn not_an_inventory_item() -> String {
    ui_err("err.notAnInventoryItem", json!({}))
}

/// A source past `MAX_SOURCE_BYTES`.
fn script_too_large() -> String {
    ui_err("err.scriptTooLarge", json!({}))
}

/// The compiler enforces a much smaller source limit; this only stops a runaway
/// frontend from shipping megabytes at the sim.
const MAX_SOURCE_BYTES: usize = 512 * 1024;

/// A script item says which language it is written in with the low byte of
/// its inventory flags: 0 for LSL, 1 for Lua. Both kinds are the same asset
/// type, so nothing else tells them apart.
const SCRIPT_SUBTYPE_MASK: i64 = 0xff;
const SCRIPT_SUBTYPE_LUA: i64 = 1;

/// Whether a script item is written in Lua.
fn item_is_lua(item: &Value) -> bool {
    inventory::item_i64(item, "flags") & SCRIPT_SUBTYPE_MASK == SCRIPT_SUBTYPE_LUA
}

/// The machine a script item last ran on - "lsl2", "mono" or "luau" - or
/// nothing for one that was never compiled. The inventory carries it under
/// `script`, or under a `metadata` wrapper, depending on which service
/// answered.
fn item_runtime(item: &Value) -> String {
    let direct = item.get("script").and_then(|s| s.get("runtime"));
    let wrapped = item
        .get("metadata")
        .and_then(|m| m.get("script"))
        .and_then(|s| s.get("runtime"));
    direct
        .or(wrapped)
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
}

fn script_row(item: &Value) -> Option<Value> {
    if inventory::item_i64(item, "type") != AT_LSL_TEXT {
        return None;
    }
    let item_id = inventory::item_str(item, "item_id");
    if !inventory::is_uuid(&item_id) {
        return None;
    }
    Some(json!({
        "itemId": item_id.to_ascii_lowercase(),
        "assetId": inventory::item_str(item, "asset_id").to_ascii_lowercase(),
        "creatorId": inventory::item_creator(item).to_ascii_lowercase(),
        "lastOwnerId": inventory::item_last_owner(item).to_ascii_lowercase(),
        "name": inventory::item_str(item, "name"),
        // What a save has to compile it for (see compile_target).
        "lua": item_is_lua(item),
        "runtime": item_runtime(item),
    }))
}

/// Script rows for the UI: one per item, sorted by name.
pub fn script_rows(items: &[Value]) -> Vec<Value> {
    let mut seen = HashSet::new();
    let mut rows: Vec<Value> = items
        .iter()
        .filter_map(script_row)
        .filter(|r| seen.insert(r["itemId"].as_str().unwrap_or("").to_string()))
        .collect();
    rows.sort_by_cached_key(|r| r["name"].as_str().unwrap_or("").to_lowercase());
    rows
}

#[tauri::command]
pub async fn sl_scripts_list(state: State<'_, Arc<AppState>>) -> Cmd {
    let session = state.active().ok_or_else(no_active_session)?;
    let (agent, _) = session
        .agent_ids()
        .ok_or_else(|| ui_err("err.sessionNotReady", json!({})))?;
    let roots = state.script_folders.lock().unwrap().clone();
    if roots.is_empty() {
        return Ok(json!({ "ok": true, "scripts": [], "noFolder": true }));
    }
    if session.cap("FetchInventoryDescendents2").is_none() {
        return Err(ui_err("err.inventoryCapUnavailable", json!({})));
    }
    let items = inventory::collect_folder_items(state.inner(), &session, &roots, &agent).await;
    Ok(json!({ "ok": true, "scripts": script_rows(&items) }))
}

/// Ask the sim for an agent-inventory text asset over the transfer channel.
/// The text arrives as a `script-source` / `notecard-source` event once the
/// packets are assembled. One download at a time: a newer request replaces a
/// stalled older one.
pub(crate) async fn request_item_source(
    state: &State<'_, Arc<AppState>>,
    item_id: &str,
    asset_id: &str,
    asset_type: i64,
    notecard: bool,
) -> Cmd {
    let (s, agent, sess) = crate::commands::active_ids(state)?;
    let item_id = item_id.trim().to_ascii_lowercase();
    if !inventory::is_uuid(&item_id) || inventory::is_zero_uuid(&item_id) {
        return Err(not_an_inventory_item());
    }
    const CHANNEL_ASSET: i64 = 2; // LLTCT_ASSET
    const SOURCE_SIM_INV_ITEM: i64 = 3; // LLTST_SIM_INV_ITEM
    let transfer_id = crate::bridge::circuit::gen_id();
    // Params: agent, session, owner, task (null for agent inventory), item,
    // asset - six raw UUIDs - then the asset type as S32 LE.
    let mut params = Vec::with_capacity(100);
    for id in [&agent as &str, &sess, &agent, "", &item_id, asset_id] {
        params.extend_from_slice(&crate::commands::uuid_bytes(id));
    }
    params.extend_from_slice(&(asset_type as i32).to_le_bytes());
    s.begin_script_transfer(&transfer_id, &item_id, notecard);
    s.send_encoded(
        "TransferRequest",
        &json!({
            "TransferInfo": [{
                "TransferID": transfer_id,
                "ChannelType": CHANNEL_ASSET,
                "SourceType": SOURCE_SIM_INV_ITEM,
                "Priority": 101.0,
                "Params": B64.encode(&params),
            }],
        }),
        true,
    )
    .await;
    Ok(json!({ "ok": true }))
}

#[tauri::command]
pub async fn sl_script_source(state: State<'_, Arc<AppState>>, item_id: String, asset_id: String) -> Cmd {
    request_item_source(&state, &item_id, &asset_id, AT_LSL_TEXT, false).await
}

/// Tags our CreateInventoryItem so the UpdateCreateInventoryItem reply can be
/// told apart from item creations we didn't ask for.
pub const SCRIPT_CREATE_CALLBACK: i64 = 0x4D69_4265; // "MiBe"

/// An inventory-legal item name: trimmed, no control characters, cut to the
/// server's 63-byte limit.
fn clean_item_name(name: &str) -> Result<String, String> {
    let mut name: String = name.trim().chars().filter(|c| !c.is_control()).collect();
    if name.is_empty() {
        return Err(ui_err("err.nameRequired", json!({})));
    }
    while name.len() > 63 {
        name.pop();
    }
    Ok(name)
}

/// Create a new inventory item of `asset_type` in `folder`. The reply routes
/// back as a `script-created` / `notecard-created` event (by item type) once
/// UpdateCreateInventoryItem lands.
pub(crate) async fn create_inventory_item(
    state: &State<'_, Arc<AppState>>,
    name: &str,
    folder: &str,
    asset_type: i64,
) -> Cmd {
    let (s, agent, sess) = crate::commands::active_ids(state)?;
    let name = clean_item_name(name)?;
    // Next owner: move + transfer, the grid's usual default for new items.
    const NEXT_OWNER_DEFAULT: i64 = 0x0008_2000;
    s.send_encoded(
        "CreateInventoryItem",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "InventoryBlock": [{
                "CallbackID": SCRIPT_CREATE_CALLBACK,
                "FolderID": folder,
                "TransactionID": "00000000-0000-0000-0000-000000000000",
                "NextOwnerMask": NEXT_OWNER_DEFAULT,
                "Type": asset_type,
                "InvType": asset_type,
                "WearableType": 0,
                "Name": vstr(&name),
                "Description": vstr(""),
            }],
        }),
        true,
    )
    .await;
    Ok(json!({ "ok": true }))
}

/// Create a new script in the Scripts folder. The server assigns the default
/// "Hello, Avatar!" source.
#[tauri::command]
pub async fn sl_script_create(state: State<'_, Arc<AppState>>, name: String) -> Cmd {
    let folder = state.script_folders.lock().unwrap().first().cloned().unwrap_or_default();
    if folder.is_empty() {
        return Err(ui_err("err.noScriptsFolder", json!({})));
    }
    create_inventory_item(&state, &name, &folder, AT_LSL_TEXT).await
}

/// Rename an inventory item over the AIS inventory cap (a PATCH of `name`).
#[tauri::command]
pub async fn sl_script_rename(state: State<'_, Arc<AppState>>, item_id: String, name: String) -> Cmd {
    let session = state.active().ok_or_else(no_active_session)?;
    let item_id = item_id.trim().to_ascii_lowercase();
    if !inventory::is_uuid(&item_id) || inventory::is_zero_uuid(&item_id) {
        return Err(not_an_inventory_item());
    }
    let name = clean_item_name(&name)?;
    let cap = session
        .cap("InventoryAPIv3")
        .ok_or_else(|| ui_err("err.inventoryUpdateCapUnavailable", json!({})))?;
    let url = format!("{}/item/{item_id}", cap.trim_end_matches('/'));
    let body = format!(
        "<?xml version=\"1.0\"?><llsd><map><key>name</key><string>{}</string></map></llsd>",
        inventory::xml_escape(&name)
    );
    let agent_session = session.agent_ids().map(|(_, s)| s).unwrap_or_default();
    let headers: Vec<(String, String)> = if agent_session.is_empty() {
        Vec::new()
    } else {
        vec![("X-SecondLife-Session-ID".to_string(), agent_session)]
    };
    let (pin, _) = proxy::simhost_pin(&url, "").await;
    let ex = proxy::exchange(&state.ua, "PATCH", &url, &body, "application/llsd+xml", &headers, pin, Duration::from_secs(30), true).await?;
    if !(200..300).contains(&ex.status) {
        crate::dlog!("scripts: rename HTTP {} body={:.200}", ex.status, ex.body);
        return Err(ui_err("err.renameFailedHttp", json!({ "status": ex.status })));
    }
    Ok(json!({ "ok": true, "name": name }))
}

/// One compiler message, split into parts the editor can jump to. The two
/// compilers word theirs differently: LSL says "(line, column) : severity :
/// text" counting from 0, Lua says "chunk:line: text" counting from 1 and
/// names no column. Both come out with a 0-based `line`, the LSL one with
/// its `column` as well; anything else is passed on as plain text.
pub fn parse_diagnostic(raw: &str) -> Value {
    let raw = raw.trim();
    let lsl = || {
        let rest = raw.strip_prefix('(')?;
        let (nums, tail) = rest.split_once(')')?;
        let (line, column) = nums.split_once(',')?;
        let line: i64 = line.trim().parse().ok()?;
        let column: i64 = column.trim().parse().ok()?;
        let text = tail.trim_start().strip_prefix(':').unwrap_or(tail).trim();
        Some(json!({ "line": line, "column": column, "text": text }))
    };
    let lua = || {
        // "chunk" is whatever precedes the first colon; the line number must
        // follow it directly, digits only, and close with a colon of its own.
        let (_chunk, rest) = raw.split_once(':')?;
        let (number, text) = rest.split_once(':')?;
        if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let line: i64 = number.parse().ok()?;
        Some(json!({ "line": (line - 1).max(0), "text": text.trim() }))
    };
    lsl().or_else(lua).unwrap_or_else(|| json!({ "text": raw }))
}

/// Whether the source has LSL's `default {` in it anywhere - the one thing
/// every LSL script must contain and a Lua script has no reason to.
fn has_default_state(source: &str) -> bool {
    let mut rest = source;
    while let Some(at) = rest.find("default") {
        let after = &rest[at + "default".len()..];
        if after.trim_start().starts_with('{') {
            return true;
        }
        rest = after;
    }
    false
}

/// What a script is compiled for when it is saved: "lsl2" or "mono" (the two
/// LSL machines), "lsl-luau" (LSL on the Luau machine) or "luau" (Lua).
///
/// A Lua script has one machine. An LSL script already running on Luau stays
/// there; one on either of the old machines goes where the user's Mono
/// switch says (`mono`). A script that was never compiled, or whose
/// inventory entry does not say, is judged by its text: without a `default`
/// state it cannot be LSL.
///
/// Sent to the wrong compiler, a script comes back as a page of errors and
/// is stored uncompiled - which is why the language is asked of the
/// inventory instead of assuming LSL.
pub fn compile_target(lua: bool, runtime: &str, mono: bool, source: &str) -> &'static str {
    let lsl = if mono { "mono" } else { "lsl2" };
    if lua {
        return "luau";
    }
    match runtime {
        "luau" => "lsl-luau",
        "mono" | "lsl2" => lsl,
        _ if has_default_state(source) => lsl,
        _ => "luau",
    }
}

/// Save an agent-inventory script: UpdateScriptAgent hands back a one-shot
/// uploader URL, the source is posted there, and the sim compiles it as part
/// of accepting the upload.
///
/// `target` is the user's choice between the two LSL machines ("mono", the
/// default, or "lsl2"); `lua` and `runtime` are what the listing said about
/// the item (see `script_row`). Which compiler the save is for follows from
/// all three and the text - `compile_target` - and comes back as `target`.
#[tauri::command]
pub async fn sl_script_save(
    state: State<'_, Arc<AppState>>,
    item_id: String,
    text: String,
    target: Option<String>,
    lua: Option<bool>,
    runtime: Option<String>,
) -> Cmd {
    let session = state.active().ok_or_else(no_active_session)?;
    let item_id = item_id.trim().to_ascii_lowercase();
    if !inventory::is_uuid(&item_id) || inventory::is_zero_uuid(&item_id) {
        return Err(ui_err("err.notAScript", json!({})));
    }
    if text.len() > MAX_SOURCE_BYTES {
        return Err(script_too_large());
    }
    let mono = match target.as_deref() {
        None | Some("mono") => true,
        Some("lsl2") => false,
        Some(_) => return Err(ui_err("err.unknownScriptTarget", json!({}))),
    };
    let runtime = runtime.unwrap_or_default().trim().to_ascii_lowercase();
    let target = compile_target(lua.unwrap_or(false), &runtime, mono, &text);
    if session.cap("UpdateScriptAgent").is_none() {
        return Err(ui_err("err.scriptUploadCapUnavailable", json!({})));
    }
    let body = format!(
        "<?xml version=\"1.0\"?><llsd><map>\
         <key>item_id</key><uuid>{item_id}</uuid>\
         <key>target</key><string>{target}</string>\
         </map></llsd>"
    );
    let first = inventory::cap_post(state.inner(), &session, "UpdateScriptAgent", &body)
        .await
        .ok_or_else(|| ui_err("err.scriptUpdateRequestFailed", json!({})))?;
    let uploader = first.get("uploader").and_then(|v| v.as_str()).unwrap_or("");
    if uploader.is_empty() {
        // The sim's own explanation passes through as it came; only the
        // silence gets our words.
        let msg = first
            .get("message")
            .or_else(|| first.get("error"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        return Err(if msg.is_empty() {
            ui_err("err.simRefusedScriptUpdate", json!({}))
        } else {
            msg.to_string()
        });
    }
    let (pin, _) = proxy::simhost_pin(uploader, "").await;
    let ex = proxy::exchange(
        &state.ua,
        "POST",
        uploader,
        &text,
        "application/octet-stream",
        &[],
        pin,
        Duration::from_secs(60),
        true,
    )
    .await?;
    if !(200..300).contains(&ex.status) {
        return Err(ui_err("err.scriptUploadFailedHttp", json!({ "status": ex.status })));
    }
    let result = codec::llsd::parse(&ex.body, &ex.content_type).unwrap_or(Value::Null);
    let compiled = result.get("compiled").and_then(|v| v.as_bool()).unwrap_or(false);
    let uploaded = result.get("state").and_then(|v| v.as_str()).unwrap_or("") == "complete";
    let diagnostics: Vec<Value> = result
        .get("errors")
        .and_then(|v| v.as_array())
        .map(|errs| errs.iter().filter_map(|e| e.as_str()).map(parse_diagnostic).collect())
        .unwrap_or_default();
    Ok(json!({
        "ok": uploaded,
        "compiled": compiled,
        "diagnostics": diagnostics,
        "newAsset": result.get("new_asset").and_then(|v| v.as_str()).unwrap_or(""),
        // What it was compiled for, so the editor knows the script's machine
        // (and its language) from here on.
        "target": target,
    }))
}

/// The grid's description of a function, event or argument, whole: the editor
/// shows it in a scrollable panel under the signature, so nothing is cut.
fn tooltip_text(attrs: &Value) -> String {
    attrs.get("tooltip").and_then(|v| v.as_str()).unwrap_or("").trim().to_string()
}

/// Argument list out of the syntax file's shape: an array of one-key maps,
/// each `name -> { type, tooltip }`.
fn syntax_args(attrs: &Value) -> Vec<Value> {
    attrs
        .get("arguments")
        .and_then(|v| v.as_array())
        .map(|args| {
            args.iter()
                .filter_map(|a| {
                    let (name, info) = a.as_object()?.iter().next()?;
                    Some(json!({
                        "name": name,
                        "type": info.get("type").and_then(|v| v.as_str()).unwrap_or(""),
                        "tooltip": tooltip_text(info),
                    }))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn sorted_names(group: Option<&Map<String, Value>>) -> Vec<String> {
    let mut names: Vec<String> = group.map(|g| g.keys().cloned().collect()).unwrap_or_default();
    names.sort_unstable();
    names
}

/// Reshape the grid's LSLSyntax document into the flat lists the editor uses.
pub fn transform_syntax(doc: &Value) -> Value {
    let group = |key: &str| doc.get(key).and_then(|v| v.as_object());
    let functions: Vec<Value> = group("functions")
        .map(|g| {
            let mut rows: Vec<Value> = g
                .iter()
                .map(|(name, attrs)| {
                    json!({
                        "name": name,
                        "return": attrs.get("return").and_then(|v| v.as_str()).unwrap_or("void"),
                        "args": syntax_args(attrs),
                        "tooltip": tooltip_text(attrs),
                    })
                })
                .collect();
            rows.sort_by_cached_key(|r| r["name"].as_str().unwrap_or("").to_string());
            rows
        })
        .unwrap_or_default();
    let events: Vec<Value> = group("events")
        .map(|g| {
            let mut rows: Vec<Value> = g
                .iter()
                .map(|(name, attrs)| {
                    json!({ "name": name, "args": syntax_args(attrs), "tooltip": tooltip_text(attrs) })
                })
                .collect();
            rows.sort_by_cached_key(|r| r["name"].as_str().unwrap_or("").to_string());
            rows
        })
        .unwrap_or_default();
    let constants: Vec<Value> = group("constants")
        .map(|g| {
            let mut rows: Vec<Value> = g
                .iter()
                .map(|(name, attrs)| {
                    json!({
                        "name": name,
                        "type": attrs.get("type").and_then(|v| v.as_str()).unwrap_or(""),
                        "value": attrs.get("value").and_then(|v| v.as_str()).unwrap_or(""),
                    })
                })
                .collect();
            rows.sort_by_cached_key(|r| r["name"].as_str().unwrap_or("").to_string());
            rows
        })
        .unwrap_or_default();
    json!({
        "ok": true,
        "functions": functions,
        "events": events,
        "constants": constants,
        "types": sorted_names(group("types")),
        "controls": sorted_names(group("controls")),
    })
}

/// The types and flow keywords every LSL grid shares - just enough for the
/// editor to color code when the region has no LSLSyntax capability.
fn fallback_language() -> Value {
    json!({
        "ok": true,
        "fallback": true,
        "functions": [],
        "events": [],
        "constants": [],
        "types": ["float", "integer", "key", "list", "quaternion", "rotation", "string", "vector"],
        "controls": ["default", "do", "else", "for", "if", "jump", "return", "state", "while"],
    })
}

/// How the disk copy of the language data is laid out; bump when
/// `transform_syntax` changes shape so stale caches are refetched.
const SYNTAX_CACHE_VERSION: i64 = 2; // 2: whole tooltips, plus per-argument ones
const SYNTAX_CACHE_MAX_AGE: Duration = Duration::from_secs(7 * 24 * 3600);

/// The app's own data directory - not the OS cache, which the system (and
/// "clear cache" buttons) may wipe at will. Chat logs live under here too.
pub(crate) fn app_data_dir(app: &tauri::AppHandle) -> Option<std::path::PathBuf> {
    use tauri::Manager;
    let dir = app.path().app_data_dir().ok()?;
    std::fs::create_dir_all(&dir).ok()?;
    keep_private(&dir);
    Some(dir)
}

/// Close the data directory to the machine's other accounts. The settings in
/// it hold the remembered sign-in record (sealed, but something a password
/// can be tried against at leisure), and the chat logs hold what was said. A
/// new directory is otherwise made readable by everyone. Done once per run:
/// this is asked for with every log line.
#[cfg(unix)]
fn keep_private(dir: &std::path::Path) {
    static CLOSED: std::sync::Once = std::sync::Once::new();
    CLOSED.call_once(|| {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    });
}

/// Elsewhere the directory sits in the user's own profile, which the system
/// already keeps from other accounts.
#[cfg(not(unix))]
fn keep_private(_dir: &std::path::Path) {}

fn syntax_cache_path(app: &tauri::AppHandle) -> Option<std::path::PathBuf> {
    Some(app_data_dir(app)?.join("lsl-syntax.json"))
}

/// The cached language file, plus whether it is still fresh (under a week old).
fn read_syntax_cache(path: &std::path::Path) -> Option<(Value, bool)> {
    let meta = std::fs::metadata(path).ok()?;
    let fresh = meta
        .modified()
        .ok()
        .and_then(|m| m.elapsed().ok())
        .is_some_and(|age| age < SYNTAX_CACHE_MAX_AGE);
    let text = std::fs::read_to_string(path).ok()?;
    let doc: Value = serde_json::from_str(&text).ok()?;
    if doc.get("cacheVersion").and_then(|v| v.as_i64()) != Some(SYNTAX_CACHE_VERSION) {
        return None;
    }
    Some((doc, fresh))
}

/// The grid's LSL language data (functions, events, constants, types), from
/// the LSLSyntax capability. Cached in memory per cap URL and on disk for a
/// week - the file barely ever changes, and it is over a megabyte to fetch.
#[tauri::command]
pub async fn sl_lsl_language(app: tauri::AppHandle, state: State<'_, Arc<AppState>>) -> Cmd {
    let session = state.active().ok_or_else(no_active_session)?;
    let Some(cap) = session.cap("LSLSyntax") else {
        return Ok(fallback_language());
    };
    if let Some((url, cached)) = state.lsl_syntax.lock().unwrap().as_ref() {
        if *url == cap {
            return Ok(cached.clone());
        }
    }
    let cache_path = syntax_cache_path(&app);
    let disk = cache_path.as_deref().and_then(read_syntax_cache);
    if let Some((doc, true)) = &disk {
        *state.lsl_syntax.lock().unwrap() = Some((cap, doc.clone()));
        return Ok(doc.clone());
    }
    let (pin, _) = proxy::simhost_pin(&cap, "").await;
    let fetched = match proxy::exchange(&state.ua, "GET", &cap, "", "application/llsd+xml", &[], pin, Duration::from_secs(60), true).await {
        Ok(ex) if (200..300).contains(&ex.status) => codec::llsd::parse(&ex.body, &ex.content_type).ok(),
        Ok(ex) => {
            crate::dlog!("scripts: LSLSyntax HTTP {}", ex.status);
            None
        }
        Err(e) => {
            crate::dlog!("scripts: LSLSyntax fetch failed: {e}");
            None
        }
    };
    let lang = match fetched {
        Some(doc) => {
            let mut lang = transform_syntax(&doc);
            lang["cacheVersion"] = json!(SYNTAX_CACHE_VERSION);
            if let Some(path) = &cache_path {
                if let Ok(text) = serde_json::to_string(&lang) {
                    let _ = std::fs::write(path, text);
                }
            }
            lang
        }
        // A week-stale copy still beats bare types-and-keywords highlighting.
        None => match disk {
            Some((doc, _)) => doc,
            None => return Ok(fallback_language()),
        },
    };
    *state.lsl_syntax.lock().unwrap() = Some((cap, lang.clone()));
    Ok(lang)
}

/// Conservative LSL pretty-printer: re-indents each line to its brace depth
/// (4 spaces per level) and trims trailing whitespace. Nothing inside strings
/// or comments is touched, and multi-line strings / block-comment bodies pass
/// through byte-for-byte, so a format can never change what the code does.
pub fn format_lsl(src: &str) -> String {
    // Deeper nesting than this is not real code, it is a runaway brace count;
    // uncapped, a file of "{" lines produced gigabytes of indentation.
    const MAX_INDENT_LEVELS: i32 = 32;
    let mut out: Vec<String> = Vec::new();
    let mut depth: i32 = 0;
    let mut in_string = false;
    let mut in_block_comment = false;
    for line in src.split('\n') {
        let starts_in_code = !in_string && !in_block_comment;
        // Leading closers un-indent the line they sit on.
        let mut indent = depth;
        if starts_in_code {
            let mut rest = line.trim_start();
            while let Some(r) = rest.strip_prefix('}') {
                indent -= 1;
                rest = r.trim_start();
            }
        }
        // Scan the line to carry depth/string/comment state to the next one.
        let bytes = line.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            let b = bytes[i];
            if in_string {
                if b == b'\\' {
                    i += 1; // the escaped byte can't close the string
                } else if b == b'"' {
                    in_string = false;
                }
            } else if in_block_comment {
                if b == b'*' && bytes.get(i + 1) == Some(&b'/') {
                    in_block_comment = false;
                    i += 1;
                }
            } else {
                match b {
                    b'/' if bytes.get(i + 1) == Some(&b'/') => break, // line comment
                    b'/' if bytes.get(i + 1) == Some(&b'*') => {
                        in_block_comment = true;
                        i += 1;
                    }
                    b'"' => in_string = true,
                    b'{' => depth += 1,
                    b'}' => depth = (depth - 1).max(0),
                    _ => {}
                }
            }
            i += 1;
        }
        if !starts_in_code {
            // Inside a string or block comment: the line is content, not code.
            out.push(line.to_string());
            continue;
        }
        // A line that ends inside a string keeps its tail (trailing spaces there
        // are string content); a pure code line loses trailing whitespace.
        let content = if in_string { line.trim_start() } else { line.trim() };
        if content.is_empty() {
            out.push(String::new());
        } else {
            out.push(format!("{}{}", "    ".repeat(indent.clamp(0, MAX_INDENT_LEVELS) as usize), content));
        }
    }
    out.join("\n")
}

/// Re-indent an LSL source. Pure text work; no session needed.
#[tauri::command]
pub fn sl_lsl_format(text: String) -> Cmd {
    if text.len() > MAX_SOURCE_BYTES {
        return Err(script_too_large());
    }
    Ok(json!({ "ok": true, "text": format_lsl(&text) }))
}

#[cfg(test)]
#[path = "../tests/bridge/scripts.rs"]
mod tests;
