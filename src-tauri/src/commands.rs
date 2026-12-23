//! Tauri IPC command handlers: bridge helpers plus UDP circuit control.

use std::sync::Arc;
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::bridge::session::{Maturity, ParcelSnapshot};
use crate::bridge::state::{viewer_identity_for_product, AppState};
use crate::bridge::util::{normalize_sim_ip, vstr};
use crate::bridge::{circuit, login, map, proxy};
use crate::uitext::{ui_err, UiText};
use crate::urlmatch;

type Cmd = Result<Value, String>;

/// The rejection every command gives without a live session.
fn no_active_session() -> String {
    ui_err("err.noActiveSession", json!({}))
}

/// A circuit that has not finished its handshake yet.
fn session_not_ready() -> String {
    ui_err("err.sessionNotReady", json!({}))
}

fn no_object() -> String {
    ui_err("err.noObject", json!({}))
}

fn no_resident() -> String {
    ui_err("err.noResident", json!({}))
}

fn no_group() -> String {
    ui_err("err.noGroup", json!({}))
}

fn no_item() -> String {
    ui_err("err.noItem", json!({}))
}

fn no_parcel_selected() -> String {
    ui_err("err.noParcelSelected", json!({}))
}

/// The form's LocalID is not the parcel the circuit is standing on.
fn land_data_stale() -> String {
    ui_err("err.landDataStale", json!({}))
}

/// No ParcelProperties has landed yet.
fn no_parcel_data() -> String {
    ui_err("err.noParcelData", json!({}))
}

/// A parcel command acts on the parcel the avatar stands on and on no other.
/// An id the form took somewhere else stops here: a parcel walked off since,
/// one of the region just left, and any id at all while no parcel is known -
/// between a teleport and the first word about the place arrived at, a guess
/// would write onto whichever parcel has that number there.
fn parcel_is_stood_on(stood_on: Option<i64>, local_id: i64) -> Result<(), String> {
    if local_id > 0 && stood_on == Some(local_id) {
        Ok(())
    } else {
        Err(land_data_stale())
    }
}

/// What changes a parcel acts on the parcel the page showed and on no other:
/// the one held, by its number and by the region it was said with. A number
/// is a parcel's own within its region only, so a parcel of the region left
/// stops here even where one stood on now is numbered alike - and that while
/// a question about it was up, which can be long. The region is the one the
/// parcel held was said with, not the one the session is in: a region arrived
/// at has yet to name itself when its first parcel is told, the session still
/// holds the id of the region left, and the parcel is said with none.
fn parcel_is_the_one_meant(held: Option<&ParcelSnapshot>, region_id: &str, local_id: i64) -> Result<(), String> {
    let held = held
        .filter(|parcel| local_id > 0 && parcel.local_id == local_id)
        .ok_or_else(land_data_stale)?;
    if held.region_id.eq_ignore_ascii_case(region_id) {
        Ok(())
    } else {
        Err(ui_err("err.landDataOtherRegion", json!({})))
    }
}

fn gs(v: &Value, key: &str) -> String {
    match v.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

#[tauri::command]
pub async fn bridge_health(state: State<'_, Arc<AppState>>) -> Cmd {
    Ok(json!({
        "ok": true,
        "role": "native",
        "sessions": state.sessions.lock().unwrap().len(),
        "udp": true,
        "poll": { "ok": true },
        "viewer": state.version.clone(),
        // In a debug build the WebView keeps its context menu (Reload etc.);
        // release builds turn it off, and the frontend reads this flag to decide.
        "dev": cfg!(debug_assertions),
    }))
}

#[tauri::command]
pub async fn bridge_version(state: State<'_, Arc<AppState>>) -> Cmd {
    Ok(state.version.clone())
}

/// "About Minibee" metadata for the Bee -> About subtab. It comes from
/// tauri.conf.json (baked in with `include_str!`) plus Cargo package info, so
/// author/contact/catchphrase all share a single source of truth. Read lazily:
/// the frontend only invokes it the first time the About subtab is opened.
/// Async so the sysinfo/os_info probing runs on Tauri's thread pool, not the
/// main (UI) thread.
#[tauri::command]
pub async fn app_about() -> Cmd {
    let conf: Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap_or(Value::Null);
    let bundle = conf.get("bundle").cloned().unwrap_or(Value::Null);
    let field = |v: &Value, key: &str| v.get(key).and_then(|x| x.as_str()).unwrap_or("").to_string();
    let or = |value: String, fallback: &str| if value.is_empty() { fallback.to_string() } else { value };

    let name = or(field(&conf, "productName"), "Minibee Viewer").replace('-', " ");
    let channel_base = field(&conf, "productName");
    let homepage = field(&bundle, "homepage");
    let repo = if homepage.is_empty() {
        "https://github.com/PanteraPolnocy/Minibee-Viewer".to_string()
    } else {
        homepage.clone()
    };
    // LTO is enabled only for the release profile (see Cargo.toml).
    let is_release = env!("MINIBEE_PROFILE") == "release";

    // Cross-platform OS detection: name + version + edition, e.g. "Windows 11 (Pro)".
    let osi = os_info::get();
    let mut os_version = osi.os_type().to_string();
    let ver = osi.version().to_string();
    if !ver.is_empty() && !ver.eq_ignore_ascii_case("unknown") {
        os_version.push(' ');
        os_version.push_str(&ver);
    }
    if let Some(edition) = osi.edition() {
        os_version.push_str(&format!(" ({edition})"));
    }
    let (mem_total, mem_used, mem_proc) = mem_snapshot();
    let mut about = viewer_identity_for_product(&channel_base);
    let about_obj = about
        .as_object_mut()
        .ok_or_else(|| ui_err("err.aboutUnavailable", json!({})))?;
    about_obj.insert("name".into(), json!(name));
    // The bundle's own blurb, as tauri.conf.json has it (the store listing's
    // words; the About tab shows the keyed catchphrase instead).
    about_obj.insert("description".into(), json!(field(&bundle, "shortDescription")));
    about_obj.insert("author".into(), json!(or(field(&bundle, "publisher"), env!("CARGO_PKG_AUTHORS"))));
    about_obj.insert("homepage".into(), json!(homepage));
    // Contact is the author's in-world profile, not the repo: the About subtab
    // renders this as a link that opens the avatar profile inside the viewer.
    about_obj.insert(
        "contact".into(),
        json!({
            "agentId": "5e9cbbb8-1aef-4692-bfc4-a53f8c8fcbc9",
            "label": "Pantera Północy",
        }),
    );
    about_obj.insert(
        "support".into(),
        json!({
            "issues": format!("{repo}/issues"),
            "discussions": format!("{repo}/discussions"),
        }),
    );
    about_obj.insert("sourceUrl".into(), json!(repo));
    about_obj.insert(
        "build".into(),
        json!({
            "profile": env!("MINIBEE_PROFILE"),
            "optLevel": env!("MINIBEE_OPT_LEVEL"),
            "lto": is_release,
            "rustc": env!("MINIBEE_RUSTC"),
            "target": env!("MINIBEE_TARGET"),
            "host": env!("MINIBEE_HOST"),
            "buildEpoch": env!("MINIBEE_BUILD_EPOCH"),
            "debugAssertions": cfg!(debug_assertions),
        }),
    );
    about_obj.insert(
        "system".into(),
        json!({
            "os": std::env::consts::OS,
            "osVersion": os_version,
            "arch": std::env::consts::ARCH,
            "cpus": std::thread::available_parallelism().map(|n| n.get()).unwrap_or(0),
            "memTotal": mem_total,
            "memUsed": mem_used,
            "memProcess": mem_proc,
        }),
    );
    // The lines below carry their keys beside them (editionKey, ...), the way
    // the About subtab reads them.
    //
    // The Google Play build is a different binary (no L$ purchase); the About
    // subtab says so next to the name, and so does the Copy-all report.
    if crate::bridge::platform::play_store_build() {
        UiText::new("about.editionGooglePlay", json!({})).fields(&mut about, "edition");
    } else {
        about["edition"] = Value::Null;
    }
    // The same sentence sits on the login screen (index.html).
    UiText::new("about.disclaimer", json!({}))
    .fields(&mut about, "disclaimer");
    UiText::new("about.dedication", json!({ "name": "Panther Maurer" }))
        .fields(&mut about, "dedication");
    // The catchphrase is the bundle's longDescription (tauri.conf.json), the
    // same line as here; the key beside it is for its translation.
    UiText::new("about.catchphrase", json!({}))
        .fields(&mut about, "catchphrase");
    let bundled = field(&bundle, "longDescription");
    if !bundled.is_empty() {
        about["catchphrase"] = json!(bundled);
    }
    Ok(about)
}

/// Memory in bytes, returned as (total, used, minibee-process).
fn mem_snapshot() -> (u64, u64, u64) {
    let Ok(mut sys) = sysinfo::System::new() else {
        return (0, 0, 0);
    };
    sys.refresh_memory();
    let total = sys.total_memory();
    let used = sys.used_memory();
    let proc = sysinfo::get_current_pid()
        .ok()
        .map(|pid| {
            sys.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[pid]), true);
            sys.process(pid).map(|p| p.memory()).unwrap_or(0)
        })
        .unwrap_or(0);
    (total, used, proc)
}

/// What the balance says when tapped in an edition without the L$ purchase.
/// Deliberately says nothing about where else to buy: in the Google Play
/// edition, pointing at another way to pay for virtual currency is itself
/// against the store's payments policy.
fn buy_unavailable_notice() -> UiText {
    UiText::new("currency.buyUnavailableNotice", json!({}))
}

/// Which edition this binary is: the Google Play AAB reports playStore=true
/// and ships without the Buy L$ flow (Play policy: virtual currency must go
/// through the store's own billing). The frontend reads `canBuyCurrency` for
/// every Buy L$ entry point and shows `buyNotice` (with its key beside it) in
/// their place.
#[tauri::command]
pub fn app_distribution() -> Cmd {
    Ok(distribution(crate::bridge::platform::play_store_build()))
}

fn distribution(play: bool) -> Value {
    let mut out = json!({
        "ok": true,
        "playStore": play,
        "canBuyCurrency": !play,
        "buyNotice": Value::Null,
    });
    if play {
        buy_unavailable_notice().fields(&mut out, "buyNotice");
    }
    out
}

/// Markers in the bundled Markdown around text that must not reach the
/// Google Play edition (anything pointing at a way to buy L$ outside the
/// app). The Play build drops the marked spans, every other build drops just
/// the markers; on GitHub they are HTML comments, invisible either way.
const PLAY_SKIP_START: &str = "<!-- play:skip -->";
const PLAY_SKIP_END: &str = "<!-- /play:skip -->";

fn edition_text(text: &str) -> String {
    strip_play_blocks(text, crate::bridge::platform::play_store_build())
}

/// A span to cut, widened to whole lines when the markers sit alone on
/// theirs, so block markers leave no blank lines behind; inline markers cut
/// exactly the span.
fn whole_lines_if_alone(text: &str, start: usize, end: usize) -> (usize, usize) {
    let line_start = text[..start].rfind('\n').map(|i| i + 1).unwrap_or(0);
    let line_end = text[end..].find('\n').map(|i| end + i + 1).unwrap_or(text.len());
    let alone = text[line_start..start].trim().is_empty() && text[end..line_end].trim().is_empty();
    if alone { (line_start, line_end) } else { (start, end) }
}

/// Remove the play markers, and with `play` the text between them too. An
/// unclosed marker is dropped on its own and the text after it kept.
fn strip_play_blocks(text: &str, play: bool) -> String {
    let mut cuts: Vec<(usize, usize)> = Vec::new();
    let mut from = 0;
    while let Some(rel) = text[from..].find(PLAY_SKIP_START) {
        let start = from + rel;
        let after_start = start + PLAY_SKIP_START.len();
        match text[after_start..].find(PLAY_SKIP_END) {
            Some(rel_end) => {
                let end_marker = after_start + rel_end;
                let end = end_marker + PLAY_SKIP_END.len();
                if play {
                    cuts.push(whole_lines_if_alone(text, start, end));
                } else {
                    cuts.push(whole_lines_if_alone(text, start, after_start));
                    cuts.push(whole_lines_if_alone(text, end_marker, end));
                }
                from = end;
            }
            None => {
                cuts.push(whole_lines_if_alone(text, start, after_start));
                from = after_start;
            }
        }
    }
    if cuts.is_empty() {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut pos = 0;
    for (start, end) in cuts {
        if start > pos {
            out.push_str(&text[pos..start]);
        }
        pos = pos.max(end);
    }
    out.push_str(&text[pos..]);
    out
}

/// One "[[package]]" entry per crate: (name, version) pairs out of Cargo.lock.
fn parse_cargo_lock(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut name: Option<String> = None;
    for line in text.lines() {
        let line = line.trim();
        if line == "[[package]]" {
            name = None;
        } else if let Some(v) = line.strip_prefix("name = \"") {
            name = Some(v.trim_end_matches('"').to_string());
        } else if let Some(v) = line.strip_prefix("version = \"") {
            if let Some(n) = name.take() {
                out.push((n, v.trim_end_matches('"').to_string()));
            }
        }
    }
    out
}

/// What this build was compiled from, for the Packages tab: every Rust crate
/// baked into the binary (Cargo.lock) and the Node tools that build the
/// frontend and installers (package.json). Both files are embedded at compile
/// time, so the list always matches the running binary.
#[tauri::command]
pub fn app_packages() -> Cmd {
    let mut rust: Vec<(String, String)> = parse_cargo_lock(include_str!("../Cargo.lock"))
        .into_iter()
        .filter(|(name, _)| name != "minibee-viewer")
        .collect();
    rust.sort();
    let manifest: Value = serde_json::from_str(include_str!("../../package.json")).unwrap_or(Value::Null);
    let mut node: Vec<(String, String)> = Vec::new();
    for section in ["dependencies", "devDependencies"] {
        if let Some(map) = manifest.get(section).and_then(|v| v.as_object()) {
            for (name, ver) in map {
                let ver = ver.as_str().unwrap_or("").trim_start_matches(|c| c == '^' || c == '~');
                node.push((name.clone(), ver.to_string()));
            }
        }
    }
    node.sort();
    let rows = |list: Vec<(String, String)>| -> Vec<Value> {
        list.into_iter()
            .map(|(name, version)| json!({ "name": name, "version": version }))
            .collect()
    };
    Ok(json!({
        "ok": true,
        "rust": rows(rust),
        "node": rows(node),
        // The wire protocol itself: Linden Lab's message template, bundled
        // verbatim, credited alongside the packages.
        "templateVersion": crate::codec::template::template_version(),
    }))
}

/// Current system and Minibee memory (bytes) for the About tab's periodic refresh.
/// Async for the same reason as `app_about`: the process scan is not free.
#[tauri::command]
pub async fn app_memory() -> Cmd {
    let (total, used, proc) = mem_snapshot();
    Ok(json!({ "total": total, "used": used, "process": proc }))
}

/// Write the About-tab details (version, build, system) to the diagnostic log at
/// startup, so a shared log carries the same context even without opening the app.
pub fn log_about() {
    let (mem_total, _used, _proc) = mem_snapshot();
    let osi = os_info::get();
    let cpus = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(0);
    let identity = viewer_identity_for_product("Minibee-Viewer");
    let display = identity
        .get("displayVersion")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown");
    crate::dlog!(
        "about: Minibee Viewer {} [{}] lto={} opt={}",
        display,
        env!("MINIBEE_PROFILE"),
        env!("MINIBEE_PROFILE") == "release",
        env!("MINIBEE_OPT_LEVEL")
    );
    crate::dlog!(
        "about: compiler [{}] target {}",
        env!("MINIBEE_RUSTC"),
        env!("MINIBEE_TARGET")
    );
    crate::dlog!(
        "about: os {} {} arch {} cpus {} memTotal {}MB",
        osi.os_type(),
        osi.version(),
        std::env::consts::ARCH,
        cpus,
        mem_total / (1024 * 1024)
    );
}

/// Privacy policy text; Bee -> Privacy reads it lazily.
/// Bundled PRIVACY.md; Bee -> Privacy (after License).
#[tauri::command]
pub fn app_privacy() -> Cmd {
    Ok(json!({ "text": include_str!("../../PRIVACY.md") }))
}

/// The complete LICENSE text, baked in at build time; Bee -> License reads it lazily.
#[tauri::command]
pub fn app_license() -> Cmd {
    Ok(json!({ "text": include_str!("../../LICENSE") }))
}

/// The complete README text, baked in at build time; Bee -> README reads it
/// lazily. Trimmed to the edition (see `edition_text`).
#[tauri::command]
pub fn app_readme() -> Cmd {
    Ok(json!({ "text": edition_text(include_str!("../../README.md")) }))
}

/// The plain-language user guide, baked in at build time; Bee -> Help reads
/// it lazily. Trimmed to the edition (see `edition_text`).
#[tauri::command]
pub fn app_help() -> Cmd {
    Ok(json!({ "text": edition_text(include_str!("../../HELP.md")) }))
}

/// Turn window-close interception on or off. The frontend sets this true while a
/// session is live, so closing the window raises a logout confirmation, and false
/// otherwise (on the login screen) so the window just closes immediately.
#[tauri::command]
pub fn set_close_guard(state: State<'_, Arc<AppState>>, guard: bool) {
    state
        .close_guard
        .store(guard, std::sync::atomic::Ordering::SeqCst);
    if !guard {
        state
            .close_pending
            .store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

/// The user said no to the close confirmation.
#[tauri::command]
pub fn cancel_close(state: State<'_, Arc<AppState>>) {
    state
        .close_pending
        .store(false, std::sync::atomic::Ordering::SeqCst);
}

/// Quit the app once the user confirms the close in the logout dialog. It only
/// acts on a close the user genuinely initiated via the window control (which
/// arms `close_pending`); any other caller is ignored, so a malicious
/// in-world link cannot quit the viewer.
#[tauri::command]
pub fn confirm_close(window: tauri::Window, state: State<'_, Arc<AppState>>) {
    if state
        .close_pending
        .swap(false, std::sync::atomic::Ordering::SeqCst)
    {
        let _ = window.destroy();
    }
}

#[tauri::command]
pub async fn bridge_login(state: State<'_, Arc<AppState>>, payload: Value) -> Cmd {
    login::login(state.inner().clone(), payload).await
}

/// Auto-reconnect: replay the last successful login from the credentials the
/// core cached (obfuscated) at login time. It returns the same shape as
/// bridge_login, so the frontend reuses its normal session-start path. Errors
/// if nothing is cached (e.g. the user never logged in, or logged out), or if
/// the user logged out while the replay was in flight.
#[tauri::command]
pub async fn bridge_relogin(state: State<'_, Arc<AppState>>) -> Cmd {
    login::relogin(state.inner().clone()).await
}

#[tauri::command]
pub async fn bridge_destinations(state: State<'_, Arc<AppState>>, feed: String) -> Cmd {
    let f = feed.trim().to_ascii_lowercase();
    Ok(map::fetch_destinations_feed(state.inner(), &f).await)
}

#[tauri::command]
pub async fn bridge_feed(state: State<'_, Arc<AppState>>, feed: String) -> Cmd {
    let f = feed.trim().to_ascii_lowercase();
    Ok(crate::bridge::feeds::fetch(state.inner(), &f).await)
}

#[tauri::command]
pub async fn bridge_map_tile(
    state: State<'_, Arc<AppState>>,
    level: i64,
    x: i64,
    y: i64,
    server: Option<String>,
) -> Cmd {
    let level = level.clamp(1, 8);
    if !(0..=65535).contains(&x) || !(0..=65535).contains(&y) {
        return Err(ui_err("err.invalidTileCoordinates", json!({})));
    }
    let server = server.unwrap_or_else(|| "https://map.secondlife.com/".into());
    map::fetch_map_tile(state.inner(), level, x, y, &server).await
}

#[tauri::command]
pub async fn bridge_map_region(state: State<'_, Arc<AppState>>, x: i64, y: i64) -> Cmd {
    if !(0..=65535).contains(&x) || !(0..=65535).contains(&y) {
        return Err(ui_err("err.invalidGridCoordinates", json!({})));
    }
    Ok(map::fetch_region_by_grid(state.inner(), x, y).await)
}

#[tauri::command]
pub async fn bridge_map_regions(state: State<'_, Arc<AppState>>, tiles: String) -> Cmd {
    if tiles.trim().is_empty() {
        return Err(ui_err("err.tilesRequired", json!({})));
    }
    Ok(map::fetch_regions_by_grid_batch(state.inner(), &tiles).await)
}

#[tauri::command]
pub async fn bridge_region_by_name(state: State<'_, Arc<AppState>>, name: String) -> Cmd {
    if name.trim().is_empty() {
        return Err(ui_err("err.regionNameRequired", json!({})));
    }
    Ok(map::region_by_name(state.inner(), &name).await)
}

/// Break chat/IM text into link segments, each with a trust classification.
#[tauri::command]
pub async fn bridge_linkify(text: String) -> Cmd {
    Ok(json!({ "segments": urlmatch::linkify(&text) }))
}

#[tauri::command]
pub fn bridge_classify_url(url: String) -> Cmd {
    Ok(serde_json::to_value(urlmatch::classify_external_url(&url)).unwrap_or(Value::Null))
}

/// Whether the player may be given a parcel's stream URL, and that URL as it
/// was read here. Only http(s), and never a loopback, link-local or private
/// target, by address or by a name that resolves to one: the name is looked
/// up, the stream itself is not fetched. A parcel picks this URL, the user
/// does not, so there is no exception for a grid on the local network the way
/// there is for the login address. A refusal is an answer, not an error; its
/// reason is for the log.
///
/// This vets the address the player starts from. The webview follows a
/// server's redirects by itself, and those hops are not seen here.
#[tauri::command]
pub async fn bridge_check_stream_url(url: String) -> Cmd {
    // Text that is no absolute URL is refused outright: the guard lets it by
    // (an HTTP client could do nothing with it), but a page resolves
    // "//10.0.0.1/a" against its own address and fetches that.
    let Ok(parsed) = reqwest::Url::parse(&url) else {
        return Ok(json!({ "allowed": false, "reason": "not an absolute URL" }));
    };
    // The player is handed this reading back, so the address that was checked
    // and the address that is fetched are not left to two parsers to agree on.
    let read = parsed.to_string();
    Ok(match proxy::guard_url(&read).await {
        Ok(()) => json!({ "allowed": true, "url": read }),
        Err(reason) => json!({ "allowed": false, "reason": crate::uitext::plain(&reason) }),
    })
}

/// Append a line from the frontend to the shared diagnostic log (a no-op unless enabled).
#[tauri::command]
pub async fn bridge_log(source: Option<String>, message: String) -> Cmd {
    crate::diaglog::log(source.as_deref().unwrap_or("js"), &message);
    Ok(json!({ "ok": true }))
}

/// Report whether diagnostic logging is on, and where its file lives.
#[tauri::command]
pub async fn bridge_log_path() -> Cmd {
    Ok(json!({
        "enabled": crate::diaglog::is_enabled(),
        "path": crate::diaglog::path().to_string_lossy(),
    }))
}

// --- Outbound UI-action commands (engine path) ------------------------------
//
// Each one acts on the single active engine circuit and encodes exactly one SL
// message. Variable string fields are NUL-terminated then base64'd (`vstr`). The
// UI paints its own optimistic echo (e.g. an outgoing IM), so these only send.

const ZERO_UUID: &str = "00000000-0000-0000-0000-000000000000";

/// A trimmed, lowercased, non-null UUID, or an error naming what was missing
/// (see `missing` for the nouns).
fn require_uuid(raw: &str, what: &str) -> Result<String, String> {
    let id = raw.trim().to_ascii_lowercase();
    if !crate::bridge::inventory::is_uuid(&id) || crate::bridge::inventory::is_zero_uuid(&id) {
        return Err(missing(what));
    }
    Ok(id)
}

/// "No {what}" - each noun `require_uuid` is asked about spelled out in full,
/// so a translation can decline it.
fn missing(what: &str) -> String {
    match what {
        "group" => no_group(),
        "item" => no_item(),
        "invitation" => ui_err("err.noInvitation", json!({})),
        "trash folder" => ui_err("err.noTrashFolder", json!({})),
        _ => ui_err("err.noSuchThing", json!({ "what": what })),
    }
}

/// An L$ amount the wire can carry. MoneyData.Amount and the parcel prices are
/// S32 fields (Firestorm caps them the same way), and the encoder truncates
/// with `as i32`, so anything past i32::MAX would silently become a different
/// number. `min` is 1 for a payment and 0 for a price that may mean "not for sale".
fn linden_amount(amount: i64, min: i64) -> Result<i64, String> {
    if amount < min || amount > i32::MAX as i64 {
        return Err(ui_err("err.lindenAmountRange", json!({ "min": min, "max": i32::MAX })));
    }
    Ok(amount)
}

/// Take every circuit out of the shared state, so no command and no late emit
/// can reach them, and hand them back for the caller to close. The voice
/// endpoints of the regions next door were that session's own, and go with it.
fn detach_all_sessions(state: &AppState) -> Vec<Arc<circuit::Session>> {
    let old: Vec<Arc<circuit::Session>> = state.sessions.lock().unwrap().drain().map(|(_, s)| s).collect();
    *state.active_session.lock().unwrap() = None;
    state.neighbour_voice.lock().unwrap().clear();
    old
}

/// Whether a session about to start would resume one the user has ended. A
/// reconnect is a login the core replays from its stash, and nothing but an
/// explicit logout takes the stash away.
fn resumed_after_logout(resumed: bool, login_stashed: bool) -> bool {
    resumed && !login_stashed
}

/// The active engine circuit together with its (agent_id, session_uuid).
pub(crate) fn active_ids(
    state: &AppState,
) -> Result<(std::sync::Arc<crate::bridge::circuit::Session>, String, String), String> {
    let s = state.active().ok_or_else(no_active_session)?;
    let (a, sess) = s.agent_ids().ok_or_else(session_not_ready)?;
    Ok((s, a, sess))
}

/// The channel of the last line that named one ("/5 hello"): what "//" at
/// the start of a later line stands for.
static LAST_NAMED_CHANNEL: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

/// One line from the chat box, taken apart.
#[derive(Debug, PartialEq)]
struct ChatLine {
    text: String,
    channel: i64,
    /// The line named its channel itself.
    named: bool,
}

/// The refusal of a number no channel has.
fn chat_channel_range() -> String {
    ui_err("err.chatChannelRange", json!({ "min": i32::MIN, "max": i32::MAX }))
}

/// Take a line from the chat box apart: `/<channel> words` is said on that
/// channel, `//words` on the channel the last such line named, anything else
/// on `default_ch`. A number no channel can have is refused and never read
/// as another channel: what follows it was meant for a script, not for
/// everyone in range.
fn parse_chat_channel(msg: &str, default_ch: i64, last_ch: i64) -> Result<ChatLine, String> {
    if let Some(text) = msg.strip_prefix("//") {
        return Ok(ChatLine { text: text.to_string(), channel: last_ch, named: false });
    }
    if let Some(after) = msg.strip_prefix('/') {
        let sign = usize::from(after.starts_with('-'));
        let digits = after[sign..].bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 {
            let (number, text) = after.split_at(sign + digits);
            let channel = number.parse::<i32>().map_err(|_| chat_channel_range())?;
            return Ok(ChatLine { text: text.trim_start().to_string(), channel: channel.into(), named: true });
        }
    }
    if i32::try_from(default_ch).is_err() {
        return Err(chat_channel_range());
    }
    Ok(ChatLine { text: msg.to_string(), channel: default_ch, named: false })
}

/// The same with the memory "//" draws on: the channel a line names is the
/// one remembered from then on, and a line that is refused changes nothing.
fn chat_line(msg: &str, default_ch: i64, last: &std::sync::atomic::AtomicI64) -> Result<ChatLine, String> {
    use std::sync::atomic::Ordering::Relaxed;
    let line = parse_chat_channel(msg, default_ch, last.load(Relaxed))?;
    if line.named {
        last.store(line.channel, Relaxed);
    }
    Ok(line)
}

/// The longest text one chat line or instant message carries, in bytes. The
/// NUL that ends it on the wire is not counted.
const MAX_MESSAGE_BYTES: usize = 1023;

/// The front of `text` that fits in `max` bytes and ends between two
/// characters.
fn front_within(text: &str, max: usize) -> &str {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// `text` as the pieces it is sent in, none longer than `max` bytes. A piece
/// ends in front of a space where it can and between two characters where it
/// cannot, never inside one; put end to end the pieces are the text again.
/// An empty text is one empty piece: a message with nothing in it is still a
/// message.
fn message_pieces(text: &str, max: usize) -> Vec<&str> {
    let mut pieces = Vec::new();
    let mut rest = text;
    while rest.len() > max {
        let bytes = rest.as_bytes();
        let cut = match (1..=max).rev().find(|&i| bytes[i] == b' ') {
            Some(at_space) => at_space,
            None => match front_within(rest, max).len() {
                // A limit narrower than one character: that one goes out whole.
                0 => rest.chars().next().map_or(rest.len(), char::len_utf8),
                between => between,
            },
        };
        let (piece, tail) = rest.split_at(cut);
        pieces.push(piece);
        rest = tail;
    }
    if !rest.is_empty() || pieces.is_empty() {
        pieces.push(rest);
    }
    pieces
}

/// The longest label the answer to a dialog carries, in bytes: its field
/// holds 255, the NUL that ends it among them.
const MAX_LABEL_BYTES: usize = 254;

/// The answer to a script's dialog: the button pressed, or what was typed
/// into its text box, said on the dialog's channel. A label longer than its
/// field holds is cut off between two characters.
fn dialog_reply(agent: &str, sess: &str, object_id: &str, channel: i64, index: i64, label: &str) -> Value {
    json!({
        "AgentData": [{ "AgentID": agent, "SessionID": sess }],
        "Data": [{
            "ObjectID": object_id, "ChatChannel": channel, "ButtonIndex": index,
            "ButtonLabel": vstr(front_within(label, MAX_LABEL_BYTES)),
        }],
    })
}

/// What goes out for one line of nearby chat, message by message: a line
/// longer than one message holds is said in several. On a negative channel
/// the grid takes nothing a person says as chat, only as the answer to a
/// dialog, so there the line goes out as the answer to a dialog of the
/// speaker's own.
fn chat_messages(agent: &str, sess: &str, text: &str, channel: i64, chat_type: i64) -> Vec<(&'static str, Value)> {
    if channel < 0 {
        return message_pieces(text, MAX_LABEL_BYTES)
            .into_iter()
            .map(|piece| ("ScriptDialogReply", dialog_reply(agent, sess, agent, channel, 0, piece)))
            .collect();
    }
    message_pieces(text, MAX_MESSAGE_BYTES)
        .into_iter()
        .map(|piece| {
            (
                "ChatFromViewer",
                json!({
                    "AgentData": [{ "AgentID": agent, "SessionID": sess }],
                    "ChatData": [{ "Message": vstr(piece), "Type": chat_type, "Channel": channel }],
                }),
            )
        })
        .collect()
}

/// The texts one instant message goes out as. A line of conversation - to a
/// resident, or into a group or conference session - is sent in pieces when
/// it is longer than one message holds. Anything else is one message, and
/// what does not fit in it is left off.
fn im_texts(dialog: i64, text: &str) -> Vec<&str> {
    const IM_NOTHING_SPECIAL: i64 = 0;
    const IM_SESSION_SEND: i64 = 17;
    match dialog {
        IM_NOTHING_SPECIAL | IM_SESSION_SEND => message_pieces(text, MAX_MESSAGE_BYTES),
        _ => vec![front_within(text, MAX_MESSAGE_BYTES)],
    }
}

/// Build a region handle from grid indices (X in the high 32 bits, both in metres).
fn region_handle(grid_x: i64, grid_y: i64) -> u64 {
    ((grid_x.max(0) as u64 * 256) << 32) | (grid_y.max(0) as u64 * 256)
}

#[tauri::command]
pub async fn sl_chat_send(
    state: State<'_, Arc<AppState>>,
    message: String,
    channel: Option<i64>,
    chat_type: Option<i64>,
) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    let line = chat_line(&message, channel.unwrap_or(0), &LAST_NAMED_CHANNEL)?;
    for (name, body) in chat_messages(&agent, &sess, &line.text, line.channel, chat_type.unwrap_or(1)) {
        s.send_encoded(name, &body, true).await;
    }
    Ok(json!({ "ok": true }))
}

#[tauri::command]
pub async fn sl_im_send(
    state: State<'_, Arc<AppState>>,
    to_id: String,
    im_id: Option<String>,
    dialog: Option<i64>,
    text: String,
    from_group: Option<bool>,
) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    let dialog = dialog.unwrap_or(0);
    let id = im_id.unwrap_or_else(|| ZERO_UUID.to_string());
    let from_group = from_group.unwrap_or(false);
    let to_id = if to_id.is_empty() { ZERO_UUID.to_string() } else { to_id };
    // A plain message to a resident is a line of the private conversation
    // with them: the core keeps count of those (see `chathistory::Threads`),
    // one for each message the grid is handed, as the grid stores them.
    let to_resident = crate::bridge::inventory::is_uuid(&to_id) && !crate::bridge::inventory::is_zero_uuid(&to_id);
    let in_private = dialog == 0 && !from_group && to_resident;
    for piece in im_texts(dialog, &text) {
        if in_private {
            s.note_sent_im(&to_id, piece);
        }
        s.send_encoded(
            "ImprovedInstantMessage",
            &json!({
                "AgentData": [{ "AgentID": agent, "SessionID": sess }],
                "MessageBlock": [{
                    "FromGroup": from_group,
                    "ToAgentID": to_id,
                    "ParentEstateID": 0, "RegionID": ZERO_UUID, "Position": [0.0, 0.0, 0.0],
                    "Offline": 0, "Dialog": dialog, "ID": id, "Timestamp": 0,
                    "FromAgentName": vstr(""), "Message": vstr(piece), "BinaryBucket": vstr(""),
                }],
            }),
            true,
        )
        .await;
    }
    Ok(json!({ "ok": true }))
}

/// A dashless-hex-tolerant UUID to raw 16 bytes; zeros on anything malformed.
pub(crate) fn uuid_bytes(s: &str) -> Vec<u8> {
    let hex: String = s.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if hex.len() != 32 {
        return vec![0u8; 16];
    }
    (0..16)
        .map(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap_or(0))
        .collect()
}

/// The reply dialog for an inventory offer: the accept code is offer+1 and the
/// decline is offer+2 (4 -> 5/6 resident, 9 -> 10/11 object, 32 -> 33/34
/// group-notice attachment).
fn offer_response_dialog(group_notice: bool, task: bool, accept: bool) -> i64 {
    match (group_notice, task, accept) {
        (true, _, true) => 33,     // IM_GROUP_NOTICE_INVENTORY_ACCEPTED
        (true, _, false) => 34,    // IM_GROUP_NOTICE_INVENTORY_DECLINED
        (false, false, true) => 5, // IM_INVENTORY_ACCEPTED
        (false, false, false) => 6,
        (false, true, true) => 10, // IM_TASK_INVENTORY_ACCEPTED
        (false, true, false) => 11,
    }
}

/// Whether declining this offer leaves a copy behind that we have to file in
/// Trash ourselves. Only a resident's offer (IM_INVENTORY_OFFERED) works that
/// way: the server copies the item into our inventory before we see the
/// prompt. An object's offer and a group notice's attachment only get copied
/// on accept.
fn decline_leaves_a_copy(group_notice: bool, task: bool, accept: bool) -> bool {
    !accept && !task && !group_notice
}

/// Move an inventory object into `folder_id` over the AIS cap: a PATCH of
/// `parent_id`, the same call `sl_script_rename` makes for `name`. The offer
/// prompt does not say whether the thing offered is an item or a folder, so
/// an item PATCH that 404s is retried as a category.
async fn inventory_move(
    state: &AppState,
    session: &circuit::Session,
    object_id: &str,
    folder_id: &str,
) -> Result<(), String> {
    let cap = session.cap("InventoryAPIv3").ok_or_else(|| {
        ui_err("err.inventoryUpdateCapUnavailable", json!({}))
    })?;
    let body = format!(
        "<?xml version=\"1.0\"?><llsd><map><key>parent_id</key><uuid>{folder_id}</uuid></map></llsd>"
    );
    let agent_session = session.agent_ids().map(|(_, s)| s).unwrap_or_default();
    let headers: Vec<(String, String)> = if agent_session.is_empty() {
        Vec::new()
    } else {
        vec![("X-SecondLife-Session-ID".to_string(), agent_session)]
    };
    let base = cap.trim_end_matches('/');
    for kind in ["item", "category"] {
        let url = format!("{base}/{kind}/{object_id}");
        let (pin, _) = proxy::simhost_pin(&url, "").await;
        let ex = proxy::exchange(
            &state.ua,
            "PATCH",
            &url,
            &body,
            "application/llsd+xml",
            &headers,
            pin,
            Duration::from_secs(30),
            true,
        )
        .await?;
        if (200..300).contains(&ex.status) {
            return Ok(());
        }
        if ex.status != 404 {
            return Err(ui_err("err.inventoryMoveFailed", json!({ "status": ex.status })));
        }
    }
    Err(ui_err("err.inventoryMoveNotFound", json!({})))
}

/// Answer an inventory offer (from a resident, an object's script, or a group
/// notice's attachment). The reply is an ImprovedInstantMessage back to the
/// offerer - for group notices, to the group id. Accepting an object's or a
/// notice's item must name the folder to file it into (the binary bucket
/// carries its raw UUID); we use the inventory root from login. Declining a
/// resident's offer also files the copy the server already made into Trash
/// (see `decline_leaves_a_copy`), when the prompt told us the item id.
#[tauri::command]
pub async fn sl_inventory_offer_respond(
    state: State<'_, Arc<AppState>>,
    from_id: String,
    transaction_id: String,
    accept: bool,
    from_task: Option<bool>,
    kind: Option<String>,
    item_id: Option<String>,
) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    if from_id.is_empty() || from_id == ZERO_UUID {
        return Err(ui_err("err.noOfferer", json!({})));
    }
    let group_notice = kind.as_deref() == Some("group-notice");
    let task = from_task.unwrap_or(false);
    let dialog = offer_response_dialog(group_notice, task, accept);
    let bucket = if (task || group_notice) && accept {
        let root = state.inv_root.lock().unwrap().clone();
        if root.is_empty() {
            return Err(ui_err("err.noInventoryRoot", json!({})));
        }
        json!(B64.encode(uuid_bytes(&root)))
    } else {
        vstr("")
    };
    s.send_encoded(
        "ImprovedInstantMessage",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "MessageBlock": [{
                "FromGroup": false, "ToAgentID": from_id, "ParentEstateID": 0, "RegionID": ZERO_UUID,
                "Position": [0.0, 0.0, 0.0], "Offline": 0, "Dialog": dialog,
                "ID": transaction_id, "Timestamp": 0, "FromAgentName": vstr(""),
                "Message": vstr(""), "BinaryBucket": bucket,
            }],
        }),
        true,
    )
    .await;
    // Firestorm's LLDiscardAgentOffer: the declined copy goes to Trash on our
    // side, since the server never takes it back. Best effort, off the
    // command's own path - the decline has gone out, and a failed move must
    // not turn into a failed decline. Unknown Trash folder or item: skip.
    if decline_leaves_a_copy(group_notice, task, accept) {
        let trash = state.inv_trash.lock().unwrap().clone();
        let item = item_id.as_deref().and_then(|raw| require_uuid(raw, "item").ok());
        if let (Some(item), Ok(trash)) = (item, require_uuid(&trash, "trash folder")) {
            let state = state.inner().clone();
            let session = s.clone();
            tokio::spawn(async move {
                match inventory_move(&state, &session, &item, &trash).await {
                    Ok(()) => crate::dlog!("inventory: declined offer {item} moved to Trash"),
                    Err(e) => crate::dlog!(
                        "inventory: could not move declined offer {item} to Trash: {}",
                        crate::uitext::plain(&e)
                    ),
                }
            });
        }
    }
    Ok(json!({ "ok": true, "sent": true }))
}

/// IM_GROUP_INVITATION_ACCEPT (35) or IM_GROUP_INVITATION_DECLINE (36).
fn group_invitation_dialog(accept: bool) -> i64 {
    if accept { 35 } else { 36 }
}

/// Answer a group invitation. Mirrors Firestorm's `send_join_group_response`
/// (llviewermessage.cpp): an ImprovedInstantMessage to the GROUP id carrying
/// the invitation's transaction id, with the literal strings "name" and
/// "message" in FromAgentName/Message, the empty (single NUL) binary bucket,
/// IM_ONLINE, and our position - the sim keys entirely off the dialog and the
/// transaction id.
#[tauri::command]
pub async fn sl_group_invitation_respond(
    state: State<'_, Arc<AppState>>,
    group_id: String,
    transaction_id: String,
    accept: bool,
) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    let group = require_uuid(&group_id, "group")?;
    let tx = require_uuid(&transaction_id, "invitation")?;
    let pos = s.agent_position();
    s.send_encoded(
        "ImprovedInstantMessage",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "MessageBlock": [{
                "FromGroup": false, "ToAgentID": group, "ParentEstateID": 0, "RegionID": ZERO_UUID,
                "Position": [pos[0], pos[1], pos[2]], "Offline": 0,
                "Dialog": group_invitation_dialog(accept),
                "ID": tx, "Timestamp": 0, "FromAgentName": vstr("name"),
                "Message": vstr("message"), "BinaryBucket": vstr(""),
            }],
        }),
        true,
    )
    .await;
    Ok(json!({ "ok": true, "sent": true }))
}

/// The binary bucket of an inventory offer: the asset type (one byte) followed
/// by the item's raw UUID - the layout `LLGiveInventory` packs.
fn inventory_offer_bucket(asset_type: i64, item_id: &str) -> Vec<u8> {
    let mut bucket = vec![asset_type.clamp(0, 255) as u8];
    bucket.extend(uuid_bytes(item_id));
    bucket
}

/// Offer one of our inventory items to another resident (IM_INVENTORY_OFFERED,
/// dialog 4) - the same message the full viewer sends when you drag an item
/// onto someone. The text is the item's name and the IM id is a fresh
/// transaction id; the recipient's accept (5) or decline (6) comes back under
/// it and lands in chat as a system line.
#[tauri::command]
pub async fn sl_inventory_give(
    state: State<'_, Arc<AppState>>,
    to_id: String,
    item_id: String,
    asset_type: i64,
    name: String,
) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    let to = to_id.trim().to_ascii_lowercase();
    if to.is_empty() || to == ZERO_UUID {
        return Err(ui_err("err.noRecipient", json!({})));
    }
    if to == agent.to_ascii_lowercase() {
        return Err(ui_err("err.cannotOfferToYourself", json!({})));
    }
    let item = item_id.trim().to_ascii_lowercase();
    if !crate::bridge::inventory::is_uuid(&item) || crate::bridge::inventory::is_zero_uuid(&item) {
        return Err(no_item());
    }
    let tx = crate::bridge::circuit::gen_id();
    s.send_encoded(
        "ImprovedInstantMessage",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "MessageBlock": [{
                "FromGroup": false, "ToAgentID": to, "ParentEstateID": 0, "RegionID": ZERO_UUID,
                "Position": [0.0, 0.0, 0.0], "Offline": 0, "Dialog": 4,
                "ID": tx, "Timestamp": 0, "FromAgentName": vstr(""),
                "Message": vstr(name.trim()),
                "BinaryBucket": json!(B64.encode(inventory_offer_bucket(asset_type, &item))),
            }],
        }),
        true,
    )
    .await;
    Ok(json!({ "ok": true, "sent": true, "transactionId": tx }))
}

#[tauri::command]
pub async fn sl_send_typing(state: State<'_, Arc<AppState>>, to_id: String, typing: bool) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    s.send_encoded(
        "ImprovedInstantMessage",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "MessageBlock": [{
                "FromGroup": false, "ToAgentID": to_id, "ParentEstateID": 0, "RegionID": ZERO_UUID,
                "Position": [0.0, 0.0, 0.0], "Offline": 0, "Dialog": if typing { 41 } else { 42 },
                "ID": ZERO_UUID, "Timestamp": 0, "FromAgentName": vstr(""),
                "Message": vstr("typing"), "BinaryBucket": vstr(""),
            }],
        }),
        false,
    )
    .await;
    Ok(json!({ "ok": true }))
}

#[tauri::command]
pub async fn sl_group_join(state: State<'_, Arc<AppState>>, group_id: String) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    s.send_encoded(
        "JoinGroupRequest",
        &json!({ "AgentData": [{ "AgentID": agent, "SessionID": sess }], "GroupData": [{ "GroupID": group_id }] }),
        true,
    )
    .await;
    Ok(json!({ "ok": true }))
}

#[tauri::command]
pub async fn sl_group_leave(state: State<'_, Arc<AppState>>, group_id: String) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    s.send_encoded(
        "LeaveGroupRequest",
        &json!({ "AgentData": [{ "AgentID": agent, "SessionID": sess }], "GroupData": [{ "GroupID": group_id }] }),
        true,
    )
    .await;
    Ok(json!({ "ok": true }))
}

#[tauri::command]
pub async fn sl_group_activate(state: State<'_, Arc<AppState>>, group_id: String) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    let gid = if group_id.is_empty() { ZERO_UUID.to_string() } else { group_id };
    // Diagnostic for those intermittent "active group didn't change" reports: the
    // UI only reflects the change once the sim answers with AgentDataUpdate
    // (logged there too), so pairing these two lines shows if a reply went missing.
    crate::dlog!("ActivateGroup -> {}", gid);
    s.send_encoded(
        "ActivateGroup",
        &json!({ "AgentData": [{ "AgentID": agent, "SessionID": sess, "GroupID": gid }] }),
        true,
    )
    .await;
    Ok(json!({ "ok": true }))
}

#[tauri::command]
pub async fn sl_group_save_title(state: State<'_, Arc<AppState>>, group_id: String, role_id: String) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    // role_id may legitimately be the zero UUID (the default "Everyone" title), but
    // the group itself must be real.
    if group_id.is_empty() || group_id == ZERO_UUID {
        return Err(ui_err("err.noGroupForTitle", json!({})));
    }
    s.send_encoded(
        "GroupTitleUpdate",
        &json!({ "AgentData": [{ "AgentID": agent, "SessionID": sess, "GroupID": group_id, "TitleRoleID": role_id }] }),
        true,
    )
    .await;
    Ok(json!({ "ok": true }))
}

#[tauri::command]
pub async fn sl_request_avatar_properties(state: State<'_, Arc<AppState>>, avatar_id: String) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    // The sim answers back with the AvatarProperties, Interests, and Groups replies.
    s.send_encoded(
        "AvatarPropertiesRequest",
        &json!({ "AgentData": [{ "AgentID": agent, "SessionID": sess, "AvatarID": avatar_id }] }),
        true,
    )
    .await;
    Ok(json!({ "ok": true }))
}

#[tauri::command]
pub async fn sl_request_group_profile(state: State<'_, Arc<AppState>>, group_id: String) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    s.send_encoded(
        "GroupProfileRequest",
        &json!({ "AgentData": [{ "AgentID": agent, "SessionID": sess }], "GroupData": [{ "GroupID": group_id }] }),
        true,
    )
    .await;
    Ok(json!({ "ok": true }))
}

/// A legacy `GenericMessage` request carrying a param list of single strings.
async fn generic_message(s: &crate::bridge::circuit::Session, agent: &str, sess: &str, method: &str, params: &[String]) {
    let param_list: Vec<Value> = params.iter().map(|p| json!({ "Parameter": vstr(p) })).collect();
    s.send_encoded(
        "GenericMessage",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess, "TransactionID": ZERO_UUID }],
            "MethodData": [{ "Method": vstr(method), "Invoice": ZERO_UUID }],
            "ParamList": param_list,
        }),
        true,
    )
    .await;
}

#[tauri::command]
pub async fn sl_request_avatar_notes(state: State<'_, Arc<AppState>>, avatar_id: String) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    generic_message(&s, &agent, &sess, "avatarnotesrequest", &[avatar_id]).await;
    Ok(json!({ "ok": true }))
}

#[tauri::command]
pub async fn sl_request_avatar_picks(state: State<'_, Arc<AppState>>, avatar_id: String) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    generic_message(&s, &agent, &sess, "avatarpicksrequest", &[avatar_id]).await;
    Ok(json!({ "ok": true }))
}

#[tauri::command]
pub async fn sl_request_avatar_classifieds(state: State<'_, Arc<AppState>>, avatar_id: String) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    generic_message(&s, &agent, &sess, "avatarclassifiedsrequest", &[avatar_id]).await;
    Ok(json!({ "ok": true }))
}

#[tauri::command]
pub async fn sl_request_pick_info(state: State<'_, Arc<AppState>>, avatar_id: String, pick_id: String) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    generic_message(&s, &agent, &sess, "pickinforequest", &[avatar_id, pick_id]).await;
    Ok(json!({ "ok": true }))
}

#[tauri::command]
pub async fn sl_request_classified_info(state: State<'_, Arc<AppState>>, classified_id: String) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    s.send_encoded(
        "ClassifiedInfoRequest",
        &json!({ "AgentData": [{ "AgentID": agent, "SessionID": sess }], "Data": [{ "ClassifiedID": classified_id }] }),
        true,
    )
    .await;
    Ok(json!({ "ok": true }))
}

#[tauri::command]
pub async fn sl_request_parcel_info(state: State<'_, Arc<AppState>>, parcel_id: String) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    s.send_encoded(
        "ParcelInfoRequest",
        &json!({ "AgentData": [{ "AgentID": agent, "SessionID": sess }], "Data": [{ "ParcelID": parcel_id }] }),
        true,
    )
    .await;
    Ok(json!({ "ok": true }))
}

/// One directory page as the server sends it: at most 100 rows, plus a 101st
/// sentinel row whose only meaning is "another page exists".
const DIR_PAGE: usize = 100;

/// DirFindQuery / DirPlacesQuery flag bits.
const DFQ_PEOPLE: i64 = 1 << 0;
const DFQ_GROUPS: i64 = 1 << 4;
const DFQ_DWELL_SORT: i64 = 1 << 10;
const DFQ_INC_PG: i64 = 1 << 24;
const DFQ_INC_MATURE: i64 = 1 << 25;
const DFQ_INC_ADULT: i64 = 1 << 26;
/// Every maturity band: the mask a caller's bits are replaced under.
const DFQ_INC_ALL: i64 = DFQ_INC_PG | DFQ_INC_MATURE | DFQ_INC_ADULT;

/// The maturity bands a directory query asks for under the Settings choice:
/// General always, Moderate from "General and Moderate" up, Adult only at the
/// top. The dataserver intersects the request with what the account may see,
/// so asking is never more than a request.
fn maturity_flags(level: Maturity) -> i64 {
    let mut flags = DFQ_INC_PG;
    if level >= Maturity::Moderate {
        flags |= DFQ_INC_MATURE;
    }
    if level >= Maturity::Adult {
        flags |= DFQ_INC_ADULT;
    }
    flags
}

/// The flags a places query goes out with: the caller's (dwell sort by
/// default) with the maturity bits replaced by the allowed set, so no caller
/// can ask past the setting.
fn places_query_flags(requested: Option<i64>, level: Maturity) -> i64 {
    (requested.unwrap_or(DFQ_DWELL_SORT) & !DFQ_INC_ALL) | maturity_flags(level)
}

/// The Settings choice of maturity bands for directory searches and the
/// Destination Guide ("general", "moderate" or "adult"), told at startup and
/// on every change. An unknown value is refused rather than guessed.
#[tauri::command]
pub async fn sl_set_max_maturity(level: String) -> Cmd {
    let Some(parsed) = Maturity::parse(&level) else {
        return Err(ui_err("err.unknownMaturityLevel", json!({ "level": level })));
    };
    crate::bridge::session::set_max_maturity(parsed);
    Ok(json!({ "ok": true, "level": level }))
}

/// Wait for every reply packet of one directory query, then hand the batch back
/// as (rows, status). One query's answer arrives spread across several UDP
/// packets (~30 rows each) with no end marker, so "done" means: a full page
/// (overflow sentinel included), or no new packet for a while, or the deadline
/// for a sim that never answers at all.
async fn await_dir_results(s: &Arc<crate::bridge::circuit::Session>, query_id: &str) -> (Vec<Value>, u64) {
    const POLL_MS: u64 = 120;
    let wall = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    };
    let started = std::time::Instant::now();
    loop {
        tokio::time::sleep(Duration::from_millis(POLL_MS)).await;
        if dir_wait_over(s.dir_search_progress(query_id), wall(), started.elapsed()) {
            break;
        }
    }
    match s.take_dir_search(query_id) {
        Some(d) => (d.rows, d.status),
        None => (Vec::new(), 0),
    }
}

/// Whether `await_dir_results` has waited long enough. `progress` is the rows
/// so far and the wall time of the query's last packet, as the session stamps
/// it; `waited` comes from a clock that only runs forward, so a system clock
/// set back in the middle of a search cannot hold the answer past the deadline.
fn dir_wait_over(progress: Option<(usize, u64)>, wall_now: u64, waited: Duration) -> bool {
    const IDLE_MS: u64 = 700;
    const DEADLINE: Duration = Duration::from_millis(8_000);
    if let Some((rows, last_ms)) = progress {
        if rows > DIR_PAGE || wall_now.saturating_sub(last_ms) >= IDLE_MS {
            return true;
        }
    }
    waited >= DEADLINE
}

/// Trim the overflow sentinel off and shape the reply the search UI renders.
/// `note` is the line shown under the result count while maturity bands are
/// left out (see `maturity_hidden_line`); people searches have none. Both it
/// and `statusText` carry their keys beside them (noteKey, statusTextArgs, ...).
fn dir_result_payload(query_id: &str, mut rows: Vec<Value>, status: u64, start: i64, note: Option<UiText>) -> Value {
    let has_more = rows.len() > DIR_PAGE;
    rows.truncate(DIR_PAGE);
    let mut payload = json!({
        "ok": true,
        "queryId": query_id,
        "results": rows,
        "hasMore": has_more,
        "nextStart": start + DIR_PAGE as i64,
        "status": status,
        "statusText": "",
    });
    if let Some(line) = dir_status_line(status) {
        line.fields(&mut payload, "statusText");
    }
    if let Some(line) = note {
        line.fields(&mut payload, "note");
    }
    payload
}

/// Human-readable reason when the sim answers with a status instead of rows;
/// None when there is nothing to explain. The bit layout is shared by the
/// places/events/classifieds replies; DirPeopleReply carries no StatusData,
/// so 0 is the norm.
fn dir_status_line(status: u64) -> Option<UiText> {
    Some(if status & (1 << 0) != 0 {
        UiText::new("search.statusBannedWord", json!({}))
    } else if status & (1 << 1) != 0 {
        UiText::new("search.statusTooShort", json!({}))
    } else if status & (1 << 3) != 0 {
        UiText::new("search.statusDisabled", json!({}))
    } else {
        return None;
    })
}

#[tauri::command]
pub async fn sl_search_groups(state: State<'_, Arc<AppState>>, query: String, start: Option<i64>) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    let query_id = crate::bridge::circuit::gen_id();
    let start = start.unwrap_or(0);
    let level = crate::bridge::session::max_maturity();
    // The reply arrives as DirGroupsReply packets, collected by await_dir_results.
    s.send_encoded(
        "DirFindQuery",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "QueryData": [{ "QueryID": query_id, "QueryText": vstr(&query), "QueryFlags": DFQ_GROUPS | maturity_flags(level), "QueryStart": start }],
        }),
        true,
    )
    .await;
    let (rows, status) = await_dir_results(&s, &query_id).await;
    let note = crate::bridge::session::maturity_hidden_line(level, "groups");
    Ok(dir_result_payload(&query_id, rows, status, start, note))
}

#[tauri::command]
pub async fn sl_search_places(
    state: State<'_, Arc<AppState>>,
    query: String,
    category: Option<i64>,
    flags: Option<i64>,
    start: Option<i64>,
) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    let query_id = crate::bridge::circuit::gen_id();
    let start = start.unwrap_or(0);
    let level = crate::bridge::session::max_maturity();
    s.send_encoded(
        "DirPlacesQuery",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "QueryData": [{
                "QueryID": query_id, "QueryText": vstr(&query),
                "QueryFlags": places_query_flags(flags, level),
                "Category": category.unwrap_or(-1), "SimName": vstr(""), "QueryStart": start
            }],
        }),
        true,
    )
    .await;
    let (rows, status) = await_dir_results(&s, &query_id).await;
    let note = crate::bridge::session::maturity_hidden_line(level, "places");
    Ok(dir_result_payload(&query_id, rows, status, start, note))
}

/// Invite residents to a group. RoleID zero means the implicit Everyone role.
/// Fire-and-forget on the wire: the sim notifies the invitees and sends the
/// inviter nothing back, success or fail.
#[tauri::command]
pub async fn sl_group_invite(
    state: State<'_, Arc<AppState>>,
    group_id: String,
    invitee_ids: Vec<String>,
    role_id: Option<String>,
) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    if group_id.is_empty() || group_id == ZERO_UUID {
        return Err(no_group());
    }
    let role = role_id
        .filter(|r| !r.trim().is_empty())
        .unwrap_or_else(|| ZERO_UUID.to_string());
    let invites: Vec<Value> = invitee_ids
        .iter()
        .filter(|id| !id.is_empty() && id.as_str() != ZERO_UUID)
        .map(|id| json!({ "InviteeID": id, "RoleID": role }))
        .collect();
    if invites.is_empty() {
        return Err(ui_err("err.noInvitees", json!({})));
    }
    let count = invites.len();
    s.send_encoded(
        "InviteGroupRequest",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "GroupData": [{ "GroupID": group_id }],
            "InviteData": invites,
        }),
        true,
    )
    .await;
    Ok(json!({ "ok": true, "invited": count }))
}

#[tauri::command]
pub async fn sl_group_request_titles(state: State<'_, Arc<AppState>>, group_id: String) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    s.send_encoded(
        "GroupTitlesRequest",
        &json!({ "AgentData": [{ "AgentID": agent, "SessionID": sess, "GroupID": group_id, "RequestID": crate::bridge::circuit::gen_id() }] }),
        true,
    )
    .await;
    Ok(json!({ "ok": true }))
}

/// Ask the group server for a group's past notices. The list arrives as one
/// or more GroupNoticesListReply packets, each surfaced as `group-notices`;
/// the frontend merges them by notice id.
#[tauri::command]
pub async fn sl_group_notices_request(state: State<'_, Arc<AppState>>, group_id: String) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    if group_id.is_empty() || group_id == ZERO_UUID {
        return Err(no_group());
    }
    s.send_encoded(
        "GroupNoticesListRequest",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "Data": [{ "GroupID": group_id }],
        }),
        true,
    )
    .await;
    Ok(json!({ "ok": true }))
}

/// Ask for one notice's full text (and its attachment offer). The reply is an
/// IM with dialog 37 (IM_GROUP_NOTICE_REQUESTED), surfaced as `group-notice-detail`.
#[tauri::command]
pub async fn sl_group_notice_request(state: State<'_, Arc<AppState>>, notice_id: String) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    if notice_id.is_empty() || notice_id == ZERO_UUID {
        return Err(ui_err("err.noNotice", json!({})));
    }
    s.send_encoded(
        "GroupNoticeRequest",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "Data": [{ "GroupNoticeID": notice_id }],
        }),
        true,
    )
    .await;
    Ok(json!({ "ok": true }))
}

#[tauri::command]
pub async fn sl_pay(state: State<'_, Arc<AppState>>, dest_id: String, amount: i64, description: Option<String>) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    let amount = linden_amount(amount, 1)?;
    s.send_encoded(
        "MoneyTransferRequest",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "MoneyData": [{
                "SourceID": agent, "DestID": dest_id, "Flags": 0, "Amount": amount,
                "AggregatePermNextOwner": 0, "AggregatePermInventory": 0,
                "TransactionType": 5001, "Description": vstr(&description.unwrap_or_default()),
            }],
        }),
        true,
    )
    .await;
    Ok(json!({ "ok": true }))
}

/// Ask the sim for the current L$ balance; the answer arrives as `money-balance`.
#[tauri::command]
pub async fn sl_request_balance(state: State<'_, Arc<AppState>>) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    s.send_encoded(
        "MoneyBalanceRequest",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "MoneyData": [{ "TransactionID": ZERO_UUID }],
        }),
        true,
    )
    .await;
    Ok(json!({ "ok": true }))
}

// Agent control flags. STAND_UP and SIT_ON_GROUND are one-shot; FLY is a state
// the viewer keeps re-sending, which is why we track it.
use crate::bridge::session::AGENT_CONTROL_FLY; // 0x1 << 13
const AGENT_CONTROL_STAND_UP: u64 = 0x1 << 16; // 0x00010000
const AGENT_CONTROL_SIT_ON_GROUND: u64 = 0x1 << 17; // 0x00020000

async fn send_agent_update(
    s: &Arc<crate::bridge::circuit::Session>,
    agent: &str,
    sess: &str,
    one_shot: u64,
) {
    let flags = one_shot | if s.is_flying() { AGENT_CONTROL_FLY } else { 0 };
    let repeats = if one_shot != 0 { 3 } else { 2 };
    for i in 0..repeats {
        if i > 0 {
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
        send_one_agent_update(s, agent, sess, flags).await;
    }
}

async fn send_one_agent_update(
    s: &Arc<crate::bridge::circuit::Session>,
    agent: &str,
    sess: &str,
    flags: u64,
) {
    let pos = s.last_position().unwrap_or([128.0, 128.0, 25.0]);
    let body = crate::bridge::session::build_agent_update(
        agent,
        sess,
        pos,
        flags,
        crate::bridge::session::interest_far(),
    );
    s.send_encoded("AgentUpdate", &body, true).await;
}

/// The data saver, as the Settings toggle sets it: a smaller interest radius
/// and a tighter sim-side throttle (see session::throttle_bps). Told at
/// startup and on every change, and applied to the live session at once: the
/// next AgentUpdate keepalive carries the new radius, and a fresh
/// AgentThrottle goes out now.
#[tauri::command]
pub async fn sl_set_data_saver(state: State<'_, Arc<AppState>>, enabled: bool) -> Cmd {
    crate::bridge::session::set_data_saver(enabled);
    let mut applied = false;
    if let Some(s) = state.active() {
        if let Some(body) = s.agent_throttle_body() {
            s.send_encoded("AgentThrottle", &body, true).await;
            applied = true;
        }
    }
    crate::dlog!("data saver {} (live session told: {})", if enabled { "on" } else { "off" }, applied);
    Ok(json!({ "ok": true, "dataSaver": enabled, "applied": applied }))
}

/// The Radar tab's proximity alerts, as the settings hold them: whether a
/// resident newly within `range` metres is reported in nearby chat (see
/// session::radar_range_reports). Told at startup and on every change.
#[tauri::command]
pub async fn sl_set_radar_alerts(enabled: bool, range: u32) -> Cmd {
    crate::bridge::session::set_radar_alerts(enabled, range);
    Ok(json!({ "ok": true, "enabled": enabled, "range": range.clamp(1, 1024) }))
}

/// What the interface has decided about messages, told at startup and on
/// every change: whether what was sent while the account was offline is
/// fetched at login (`offline_messages`, a switch of its own), and whether a
/// private conversation opens with the earlier messages the grid keeps
/// (`grid_history`, which follows the switch for keeping chat logs of
/// people). Turning the first on in the middle of a session fetches at once.
#[tauri::command]
pub async fn sl_set_message_options(
    state: State<'_, Arc<AppState>>,
    offline_messages: bool,
    grid_history: bool,
) -> Cmd {
    let fetched_before = crate::bridge::session::offline_messages();
    crate::bridge::session::set_message_options(offline_messages, grid_history);
    // Only the switch going on fetches here. The same call arrives when the
    // other setting changes, and a login's own fetch must be left to wait
    // for the block list.
    if offline_messages && !fetched_before {
        if let Some(s) = state.active() {
            s.request_offline_messages(true).await;
        }
    }
    Ok(json!({ "ok": true, "offlineMessages": offline_messages, "gridHistory": grid_history }))
}

/// The device's network changed (the Android shell reports a wifi/mobile
/// switch). Probes the live circuit so a dead one is reported in seconds
/// rather than after the watchdog's silence window; see
/// Session::probe_after_network_change.
#[tauri::command]
pub async fn sl_network_changed(app: AppHandle, state: State<'_, Arc<AppState>>) -> Cmd {
    let Some(s) = state.active() else {
        return Ok(json!({ "ok": false, "reason": "no session" }));
    };
    tokio::spawn(async move {
        s.probe_after_network_change(app).await;
    });
    Ok(json!({ "ok": true }))
}

/// Stand the avatar up. Harmless when we aren't sitting - the sim ignores it.
async fn send_stand_up(s: &Arc<crate::bridge::circuit::Session>, agent: &str, sess: &str) {
    send_agent_update(s, agent, sess, AGENT_CONTROL_STAND_UP).await;
    s.set_sitting(false);
    // The sim now plays the "standup" clip on us and waits for the viewer to
    // declare it finished; without this reply other viewers see the avatar
    // frozen mid-stand. The AvatarAnimation handler also triggers this, but
    // that packet is unreliable, so close the loop from here too.
    let me = s.clone();
    tokio::spawn(async move {
        me.finish_transient_anim(1200).await;
    });
}

/// A seated avatar can't be teleported, so stand up first and give the sim a
/// moment to actually do it before asking to move. Every teleport path calls
/// this, so it doesn't matter which button the user pressed.
pub(crate) async fn stand_before_teleport(s: &Arc<crate::bridge::circuit::Session>, agent: &str, sess: &str) {
    if !s.is_sitting() {
        return;
    }
    crate::dlog!("teleport: standing up first (we're seated)");
    send_stand_up(s, agent, sess).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
}

/// Stand the avatar up on request (Interactions -> avatar actions).
#[tauri::command]
pub async fn sl_stand_up(state: State<'_, Arc<AppState>>) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    send_stand_up(&s, &agent, &sess).await;
    Ok(json!({ "ok": true, "sitting": false, "flying": s.is_flying() }))
}

/// Sit on the ground. Flying and sitting are mutually exclusive.
#[tauri::command]
pub async fn sl_sit_ground(state: State<'_, Arc<AppState>>) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    // Coming out of flight first: tell the sim to stop flying, let it land us, and
    // only then ask to sit. Bundling both into one message meant the sit was often
    // ignored because we were still airborne.
    if s.is_flying() {
        s.set_flying(false);
        send_agent_update(&s, &agent, &sess, 0).await;
        tokio::time::sleep(Duration::from_millis(800)).await;
    }
    s.set_flying(false);
    send_agent_update(&s, &agent, &sess, AGENT_CONTROL_SIT_ON_GROUND).await;
    // The sim only sends AvatarSitResponse for sitting on an object, so record the
    // ground sit ourselves - teleports need to know we have to stand up first.
    s.set_sitting(true);
    Ok(json!({ "ok": true, "sitting": true, "flying": false }))
}

/// Start or stop flying. Sitting first? Stand up in the same breath, since the sim
/// won't fly a seated avatar.
#[tauri::command]
pub async fn sl_set_flying(state: State<'_, Arc<AppState>>, flying: bool) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    let one_shot = if flying && s.is_sitting() {
        s.set_sitting(false);
        AGENT_CONTROL_STAND_UP
    } else {
        0
    };
    s.set_flying(flying);
    send_agent_update(&s, &agent, &sess, one_shot).await;
    Ok(json!({ "ok": true, "sitting": s.is_sitting(), "flying": flying }))
}

/// Ask the sim for one object's properties (name, owner, permissions, sale price).
async fn request_object_props(
    s: &Arc<crate::bridge::circuit::Session>,
    agent: &str,
    sess: &str,
    object_id: &str,
) {
    s.send_encoded(
        "RequestObjectPropertiesFamily",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "ObjectData": [{ "RequestFlags": 0, "ObjectID": object_id }],
        }),
        true,
    )
    .await;
}

/// Ask the sim to describe objects we already know the ids of. Same call the
/// cached-update path uses, and the same 200-per-message ceiling.
async fn request_objects_again(
    s: &Arc<crate::bridge::circuit::Session>,
    agent: &str,
    sess: &str,
    ids: &[u32],
) {
    for chunk in ids.chunks(200) {
        let data: Vec<Value> =
            chunk.iter().map(|id| json!({ "CacheMissType": 0, "ID": id })).collect();
        s.send_encoded(
            "RequestMultipleObjects",
            &json!({
                "AgentData": [{ "AgentID": agent, "SessionID": sess }],
                "ObjectData": data,
            }),
            true,
        )
        .await;
    }
}

/// After switching to 360 interest, ask the sim again for anything we know about but
/// do not have rows for yet.
async fn refresh_object_requests(
    state: &Arc<AppState>,
    s: &Arc<crate::bridge::circuit::Session>,
    agent: &str,
    sess: &str,
) -> bool {
    let interest360 = crate::bridge::caps::interest_list_360(state, s).await;
    send_agent_update(s, agent, sess, 0).await;
    for round in 0..3 {
        let recover = if round == 0 { s.objects_to_recover(400) } else { Vec::new() };
        let mut refetch = s.objects_missing_from_cache_all();
        refetch.extend(s.missing_parent_object_ids());
        refetch.extend(recover);
        refetch.sort_unstable();
        refetch.dedup();
        if refetch.is_empty() {
            break;
        }
        crate::dlog!(
            "re-requesting {} object(s) from region cache (Load retry round {})",
            refetch.len(),
            round + 1
        );
        request_objects_again(s, agent, sess, &refetch).await;
        tokio::time::sleep(Duration::from_millis(1500)).await;
    }
    interest360
}

/// Ask the sim to describe a batch of objects by selecting them briefly.
///
/// ObjectSelect makes the sim send full ObjectProperties (with creator); we chunk
/// at 64 ids per message.
async fn request_object_batch(
    s: &Arc<crate::bridge::circuit::Session>,
    agent: &str,
    sess: &str,
    local_ids: &[u32],
) {
    for chunk in local_ids.chunks(64) {
        let data: Vec<Value> = chunk.iter().map(|id| json!({ "ObjectLocalID": id })).collect();
        let body = json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "ObjectData": data,
        });
        s.send_encoded("ObjectSelect", &body, true).await;
        s.send_encoded("ObjectDeselect", &body, true).await;
    }
}

/// Let the list know we want the objects. Tracking itself runs from login onward,
/// because the sim only describes a region when you arrive - this just says the tab
/// is open and the nearby list is worth answering.
#[tauri::command]
pub async fn sl_object_scan(state: State<'_, Arc<AppState>>, enable: bool) -> Cmd {
    let s = state.active().ok_or_else(no_active_session)?;
    s.set_object_scan(enable);
    if enable {
        let caps_state = state.inner().clone();
        let session = s.clone();
        let (_, agent, sess) = active_ids(&state)?;
        refresh_object_requests(&caps_state, &session, &agent, &sess).await;
    }
    crate::dlog!("object scan {}", if enable { "on" } else { "off" });
    Ok(json!({ "ok": true, "scanning": enable }))
}

/// Work through every in-range object that still has no properties, a batch of
/// ObjectSelect/Deselect at a time.
///
/// Each press of Load bumps `drain_gen`, so a new drain always replaces any stale one.
fn spawn_props_drain(
    s: Arc<crate::bridge::circuit::Session>,
    agent: String,
    sess: String,
    range: f32,
    drain_gen: u64,
) {
    /// Up to 200 objects a batch.
    const PROPS_PER_BATCH: usize = 200;
    /// Breathing room between select batches.
    const PROPS_GAP_MS: u64 = 250;
    /// A drain that is still going asks again about a row unanswered for this long.
    const PROPS_TIMEOUT_MS: u64 = 30_000;

    tokio::spawn(async move {
        let mut asked = 0usize;
        loop {
            if s.props_drain_stale(drain_gen) {
                return;
            }
            let ids = s.next_props_batch(range, PROPS_PER_BATCH, PROPS_TIMEOUT_MS);
            if ids.is_empty() {
                break;
            }
            asked += ids.len();
            request_object_batch(&s, &agent, &sess, &ids).await;
            tokio::time::sleep(Duration::from_millis(PROPS_GAP_MS)).await;
        }
        if asked > 0 {
            crate::dlog!("object properties: asked about {asked} object(s) within {range}m");
        }
    });
}

/// The nearby list: linkset roots within the chosen radius, with type filters applied
/// in the core. Pressing Load also kicks off the properties drain for anything still unnamed.
#[tauri::command]
pub async fn sl_nearby_objects(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    range: Option<f64>,
    include_attachments: Option<bool>,
    include_physical: Option<bool>,
) -> Cmd {
    // No gate on the scan flag. Reading a table we maintain anyway costs nothing, and a
    // flag that hadn't been set yet used to mean Load answered with an empty list and no
    // explanation.
    let (s, agent, sess) = active_ids(&state)?;
    // 128m is as far as the interest list reaches (session::INTEREST_FAR), so asking for
    // more than that would promise objects the sim never sends.
    let range = range.unwrap_or(32.0).clamp(8.0, 384.0) as f32;
    let filters = crate::bridge::objects::ListFilters {
        include_attachments: include_attachments.unwrap_or(false),
        include_physical: include_physical.unwrap_or(true),
    };
    let interest360 =
        refresh_object_requests(state.inner(), &s, &agent, &sess).await;
    // Pressing Load is also the retry: what the sim has left unanswered for this long
    // becomes askable again. The panel's own later looks come sooner than that, so
    // they ask about nothing a second time.
    const PROPS_RETRY_AFTER_MS: u64 = 6_000;
    s.allow_props_retry(PROPS_RETRY_AFTER_MS);
    let drain_gen = s.bump_props_drain();
    let (
        entries,
        resolve_ids,
        pending,
        tracked,
        cached,
        nearest,
        roots,
        unresolved,
        attachments_tracked,
        attachments_in_range,
        origin,
    ) = s.nearby_objects(range, filters);
    let names_needed = s.filter_names_needed(resolve_ids);
    if !names_needed.is_empty() {
        let app = app.clone();
        let core = state.inner().clone();
        let session = s.clone();
        tokio::spawn(async move {
            if let Err(e) = crate::bridge::caps::resolve_display_names(&app, &core, &session, &names_needed).await {
                crate::dlog!("nearby objects: owner name resolve failed: {}", e);
            }
        });
    }
    crate::dlog!(
        "nearby objects: {} list root(s) within {}m, {} awaiting properties, {} tracked, {} cached ids, {} roots, {} unresolved parents, {} attachment(s) in range ({} tracked), nearest={:.1}m, interest360={}",
        entries.len(),
        range,
        pending,
        tracked,
        cached,
        roots,
        unresolved,
        attachments_in_range,
        attachments_tracked,
        nearest,
        interest360
    );
    if pending > 0 {
        spawn_props_drain(s.clone(), agent, sess, range, drain_gen);
    }
    Ok(json!({
        "ok": true,
        "scanning": true,
        "entries": entries,
        "pending": pending,
        "tracked": tracked,
        "cached": cached,
        "nearest": nearest,
        "roots": roots,
        "unresolvedParents": unresolved,
        "attachmentsTracked": attachments_tracked,
        "attachmentsInRange": attachments_in_range,
        "interest360": interest360,
        // Where the distances were measured from, in the same region metres as each
        // row's position: the panel's view draws the rows around this point.
        "origin": { "x": origin[0], "y": origin[1], "z": origin[2] },
    }))
}

/// Full details for one object, fetched on demand when the user opens the detail
/// view. Never polled - the reply arrives as an `object-properties` event.
#[tauri::command]
pub async fn sl_object_details(state: State<'_, Arc<AppState>>, object_id: String) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    if object_id.is_empty() || object_id == ZERO_UUID {
        return Err(no_object());
    }
    request_object_props(&s, &agent, &sess, &object_id).await;
    Ok(json!({ "ok": true }))
}

/// Pay an object (not a resident). TRANS_PAY_OBJECT with the object name in the
/// description field.
#[tauri::command]
pub async fn sl_object_pay(
    state: State<'_, Arc<AppState>>,
    object_id: String,
    amount: i64,
    object_name: Option<String>,
) -> Cmd {
    const TRANS_PAY_OBJECT: i64 = 5008;
    let (s, agent, sess) = active_ids(&state)?;
    if object_id.is_empty() || object_id == ZERO_UUID {
        return Err(no_object());
    }
    // Zero amount is rejected; pay the absolute value (i64::MIN has none, and
    // is out of range anyway).
    let amount = linden_amount(amount.checked_abs().unwrap_or(i64::MAX), 1)?;
    crate::dlog!("paying object {} L${}", object_id, amount);
    s.send_encoded(
        "MoneyTransferRequest",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "MoneyData": [{
                "SourceID": agent, "DestID": object_id, "Flags": 0, "Amount": amount,
                "AggregatePermNextOwner": 0, "AggregatePermInventory": 0,
                "TransactionType": TRANS_PAY_OBJECT,
                "Description": vstr(&object_name.unwrap_or_default()),
            }],
        }),
        true,
    )
    .await;
    Ok(json!({ "ok": true, "amount": amount }))
}

/// Ask an object what it would like to be paid. The sim answers with PayPriceReply,
/// which carries a default price and up to four suggested amounts.
#[tauri::command]
pub async fn sl_request_pay_price(state: State<'_, Arc<AppState>>, object_id: String) -> Cmd {
    let (s, _agent, _sess) = active_ids(&state)?;
    if object_id.is_empty() || object_id == ZERO_UUID {
        return Err(no_object());
    }
    s.send_encoded(
        "RequestPayPrice",
        &json!({ "ObjectData": [{ "ObjectID": object_id }] }),
        true,
    )
    .await;
    Ok(json!({ "ok": true }))
}

/// Briefly select an object so the sim sends the full `ObjectProperties` reply, which
/// is the only place creator and creation date appear, then deselect immediately.
/// Detail view only - selecting every row of a list would be rude to the simhost.
#[tauri::command]
pub async fn sl_object_select(state: State<'_, Arc<AppState>>, local_id: u32) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    if local_id == 0 {
        return Err(no_object());
    }
    s.send_encoded(
        "ObjectSelect",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "ObjectData": [{ "ObjectLocalID": local_id }],
        }),
        true,
    )
    .await;
    s.send_encoded(
        "ObjectDeselect",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "ObjectData": [{ "ObjectLocalID": local_id }],
        }),
        true,
    )
    .await;
    Ok(json!({ "ok": true }))
}

/// Touch an object, as clicking it in-world would (grab then immediately let go).
#[tauri::command]
pub async fn sl_object_touch(state: State<'_, Arc<AppState>>, local_id: u32) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    // Send one SurfaceInfo block with default "no pick point" values (-1 UV/ST, face -1).
    let surface = json!([{
        "UVCoord": [-1.0, -1.0, 0.0],
        "STCoord": [-1.0, -1.0, 0.0],
        "FaceIndex": -1,
        "Position": [0.0, 0.0, 0.0],
        "Normal": [0.0, 0.0, 0.0],
        "Binormal": [0.0, 0.0, 0.0],
    }]);
    s.send_encoded(
        "ObjectGrab",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "ObjectData": [{ "LocalID": local_id, "GrabOffset": [0.0, 0.0, 0.0] }],
            "SurfaceInfo": surface,
        }),
        true,
    )
    .await;
    s.send_encoded(
        "ObjectDeGrab",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "ObjectData": [{ "LocalID": local_id }],
            "SurfaceInfo": surface,
        }),
        true,
    )
    .await;
    Ok(json!({ "ok": true }))
}

/// Sit on an object. This only *requests* the sit: the sim approves it with
/// AvatarSitResponse (whose handler then sends the completing AgentSit and
/// emits `sit-state {sitting:true}`) or refuses it with a named alert. A
/// refusal can also be silent, so a watchdog here reports the timeout - the UI
/// must not assume success from this command returning.
#[tauri::command]
pub async fn sl_object_sit(app: AppHandle, state: State<'_, Arc<AppState>>, object_id: String) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    if object_id.is_empty() || object_id == ZERO_UUID {
        return Err(no_object());
    }
    s.set_sit_pending(true);
    s.send_encoded(
        "AgentRequestSit",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "TargetObject": [{ "TargetID": object_id, "Offset": [0.0, 0.0, 0.0] }],
        }),
        true,
    )
    .await;
    // The silent-failure watchdog: if neither an approval nor a named refusal
    // arrives, stop the UI from claiming we're seated forever.
    let me = s.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(10)).await;
        if me.is_sit_pending() && !me.is_sitting() {
            me.set_sit_pending(false);
            let line = UiText::new("interact.sitNoResponse", json!({}));
            let mut verdict = crate::bridge::events::payload(crate::bridge::events::SitState {
                sitting: false,
                object_id: String::new(),
                error: Some(line.text.clone()),
            });
            // The key rides beside the struct's own `error` (errorKey, errorArgs).
            line.fields(&mut verdict, "error");
            let _ = app.emit("minibee-viewer://sit-state", verdict);
        }
    });
    Ok(json!({ "ok": true, "pending": true }))
}

/// Current sit/fly state, so the UI can show the right buttons after a tab switch.
#[tauri::command]
pub fn sl_avatar_state(state: State<'_, Arc<AppState>>) -> Cmd {
    let s = match state.active() {
        Some(s) => s,
        None => return Ok(json!({ "ok": false, "sitting": false, "flying": false })),
    };
    Ok(json!({ "ok": true, "sitting": s.is_sitting(), "flying": s.is_flying() }))
}

#[tauri::command]
pub async fn sl_teleport_to(
    state: State<'_, Arc<AppState>>,
    grid_x: i64,
    grid_y: i64,
    x: f64,
    y: f64,
    z: f64,
    region_name: Option<String>,
) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    stand_before_teleport(&s, &agent, &sess).await;
    // Free the tracked objects before we go, if this is a different region - they
    // belong to where we're standing now and would be dead weight in transit.
    s.clear_objects_for_teleport(grid_x, grid_y);
    // Remember the destination so the TeleportStart/TeleportFinish events can
    // carry it; the sim's own messages have no coordinates, and the session's
    // region_name still holds the ORIGIN region until the new handshake lands.
    let mut target = json!({ "gridX": grid_x, "gridY": grid_y, "x": x, "y": y, "z": z });
    if let Some(name) = region_name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
        target["regionName"] = json!(name);
    }
    s.set_tp_target(Some(target));
    let handle = region_handle(grid_x, grid_y);
    s.send_encoded(
        "TeleportLocationRequest",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "Info": [{ "RegionHandle": handle.to_string(), "Position": [x, y, z], "LookAt": [x + 1.0, y, z] }],
        }),
        true,
    )
    .await;
    // Echo the resolved target back so the caller (map selection) has the coords
    // instead of a bare {ok:true}.
    Ok(json!({ "ok": true, "gridX": grid_x, "gridY": grid_y, "x": x, "y": y, "z": z }))
}

#[tauri::command]
pub async fn sl_teleport_to_agent(state: State<'_, Arc<AppState>>, agent_id: String) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    let (grid_x, grid_y, region_name, pos) = s.resident_teleport_target(&agent_id).ok_or_else(|| {
        ui_err("err.noKnownPositionForResident", json!({}))
    })?;
    if grid_x == 0 && grid_y == 0 {
        return Err(ui_err("err.regionLocationUnknown", json!({})));
    }
    stand_before_teleport(&s, &agent, &sess).await;
    s.clear_objects_for_teleport(grid_x, grid_y);
    let mut target = json!({ "gridX": grid_x, "gridY": grid_y, "x": pos[0], "y": pos[1], "z": pos[2] });
    if !region_name.is_empty() {
        target["regionName"] = json!(region_name);
    }
    s.set_tp_target(Some(target));
    let handle = region_handle(grid_x, grid_y);
    s.send_encoded(
        "TeleportLocationRequest",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "Info": [{ "RegionHandle": handle.to_string(), "Position": [pos[0], pos[1], pos[2]], "LookAt": [pos[0] + 1.0, pos[1], pos[2]] }],
        }),
        true,
    )
    .await;
    Ok(json!({ "ok": true, "x": pos[0], "y": pos[1], "z": pos[2], "regionName": region_name }))
}

#[tauri::command]
pub fn sl_current_slurl(state: State<'_, Arc<AppState>>) -> Cmd {
    let s = state.active().ok_or_else(no_active_session)?;
    let region = s.region_name();
    if region.is_empty() {
        return Err(ui_err("err.regionNameUnknown", json!({})));
    }
    let pos = s.last_position().unwrap_or([128.0, 128.0, 25.0]);
    let slurl = format!(
        "https://maps.secondlife.com/secondlife/{}/{}/{}/{}",
        urlencoding::encode(&region),
        pos[0].round() as i64,
        pos[1].round() as i64,
        pos[2].round() as i64
    );
    Ok(json!({ "ok": true, "slurl": slurl, "regionName": region }))
}

#[tauri::command]
pub async fn sl_teleport_home(state: State<'_, Arc<AppState>>) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    stand_before_teleport(&s, &agent, &sess).await;
    // A landmark teleport's destination isn't known here; make sure no
    // earlier trip's recorded target can label this arrival.
    s.set_tp_target(None);
    s.send_encoded(
        "TeleportLandmarkRequest",
        &json!({ "Info": [{ "AgentID": agent, "SessionID": sess, "LandmarkID": ZERO_UUID }] }),
        true,
    )
    .await;
    Ok(json!({ "ok": true }))
}

#[tauri::command]
pub async fn sl_teleport_cancel(state: State<'_, Arc<AppState>>) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    // A cancelled trip never reaches the arrival that would consume its
    // recorded destination, so drop it here.
    s.set_tp_target(None);
    s.send_encoded(
        "TeleportCancel",
        &json!({ "Info": [{ "AgentID": agent, "SessionID": sess }] }),
        true,
    )
    .await;
    Ok(json!({ "ok": true }))
}

#[tauri::command]
pub async fn sl_resolve_names(state: State<'_, Arc<AppState>>, ids: Vec<String>) -> Cmd {
    let (s, _a, _sess) = active_ids(&state)?;
    let blocks = json!({ "UUIDNameBlock": ids.iter().take(40).map(|id| json!({ "ID": id })).collect::<Vec<_>>() });
    s.send_encoded("UUIDNameRequest", &blocks, false).await;
    Ok(json!({ "ok": true }))
}

/// Ask the sim for the block list.
///
/// The reply doesn't come back inline: the sim writes a file, tells us its name in
/// `MuteListUpdate`, and we fetch it over Xfer - so the list arrives later, as a
/// `mute-list` event. A zero CRC is what says "send it, I have nothing cached".
#[tauri::command]
pub async fn sl_request_mute_list(state: State<'_, Arc<AppState>>) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    // An explicit refresh gets a fresh chance at the "cached copy" retry.
    s.arm_mute_retry();
    s.send_encoded(
        "MuteListRequest",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "MuteData": [{ "MuteCRC": 0 }],
        }),
        true,
    )
    .await;
    Ok(json!({ "ok": true }))
}

/// Block a resident, grid-wide. The sim owns the list, so this is a write to it rather
/// than something we keep to ourselves.
///
/// MuteType 1 is agent; flags 0 blocks everything.
#[tauri::command]
pub async fn sl_block_agent(
    state: State<'_, Arc<AppState>>,
    agent_id: String,
    name: Option<String>,
) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    if agent_id.is_empty() || agent_id == ZERO_UUID {
        return Err(no_resident());
    }
    if agent_id.eq_ignore_ascii_case(&agent) {
        return Err(ui_err("err.cannotBlockYourself", json!({})));
    }
    let label = name.unwrap_or_default();
    // Lindens can't be blocked - but only where Lindens exist, and judged by the
    // resolved account name when we have it, not whatever label the UI passed
    // (which can be a display name that merely ends in "Linden").
    let linden_grid = state.currency.lock().unwrap().as_ref().map_or(false, |c| c.linden_grid);
    let check = s.cached_name_of(&agent_id).unwrap_or_else(|| label.clone());
    if linden_grid && is_linden_name(&check) {
        return Err(ui_err("err.lindensCannotBeBlocked", json!({})));
    }
    s.send_encoded(
        "UpdateMuteListEntry",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "MuteData": [{
                "MuteID": agent_id,
                "MuteName": vstr(&label),
                "MuteType": 1,
                "MuteFlags": 0,
            }],
        }),
        true,
    )
    .await;
    s.note_block(&agent_id, &label);
    crate::dlog!("blocked {}", agent_id);
    Ok(json!({ "ok": true }))
}

/// Whether a login name belongs to Linden Lab staff (last name "Linden"),
/// spelled "First Linden" or "first.linden".
fn is_linden_name(name: &str) -> bool {
    name.trim()
        .rsplit_once([' ', '.'])
        .is_some_and(|(_, last)| last.eq_ignore_ascii_case("linden"))
}

#[tauri::command]
pub async fn sl_unblock_agent(
    state: State<'_, Arc<AppState>>,
    agent_id: String,
    name: Option<String>,
) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    if agent_id.is_empty() || agent_id == ZERO_UUID {
        return Err(no_resident());
    }
    s.send_encoded(
        "RemoveMuteListEntry",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "MuteData": [{ "MuteID": agent_id, "MuteName": vstr(&name.unwrap_or_default()) }],
        }),
        true,
    )
    .await;
    s.note_unblock(&agent_id);
    crate::dlog!("unblocked {}", agent_id);
    Ok(json!({ "ok": true }))
}

/// Ask the sim for group names by key.
///
/// Group membership only covers our own groups; other keys need a UUIDGroupNameRequest.
#[tauri::command]
pub async fn sl_resolve_group_names(state: State<'_, Arc<AppState>>, ids: Vec<String>) -> Cmd {
    let s = state.active().ok_or_else(no_active_session)?;
    if ids.is_empty() {
        return Ok(json!({ "ok": true }));
    }
    for chunk in ids.chunks(40) {
        let blocks = json!({
            "UUIDNameBlock": chunk.iter().map(|id| json!({ "ID": id })).collect::<Vec<_>>()
        });
        s.send_encoded("UUIDGroupNameRequest", &blocks, false).await;
    }
    Ok(json!({ "ok": true }))
}

#[tauri::command]
pub async fn sl_request_parcel(state: State<'_, Arc<AppState>>, x: Option<f64>, y: Option<f64>) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    let _ = (x, y);
    let (x, y) = match s.last_position() {
        Some(p) => (p[0], p[1]),
        None => {
            crate::dlog!("ParcelPropertiesRequest deferred - no authoritative position yet");
            return Ok(json!({ "ok": false, "deferred": true }));
        }
    };
    let west = 4.0 * (x / 4.0).floor();
    let south = 4.0 * (y / 4.0).floor();
    crate::dlog!("ParcelPropertiesRequest at ({:.0},{:.0})", x, y);
    s.send_encoded(
        "ParcelPropertiesRequest",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "ParcelData": [{
                "SequenceID": crate::bridge::session::PARCEL_SEQ_OWN_REQUEST,
                "West": west, "South": south, "East": west + 4.0, "North": south + 4.0, "SnapSelection": false,
            }],
        }),
        true,
    )
    .await;
    Ok(json!({ "ok": true }))
}

/// Ask the region for the own id and the traffic of the parcel stood on,
/// which its description leaves out. The answer comes as another `parcel`
/// event: the same description with `parcelId` and `dwell` in it. Where no
/// parcel is stood on nothing is asked.
#[tauri::command]
pub async fn sl_request_parcel_dwell(state: State<'_, Arc<AppState>>) -> Cmd {
    let s = state.active().ok_or_else(no_active_session)?;
    let Some(request) = s.parcel_dwell_request() else {
        return Ok(json!({ "ok": false }));
    };
    s.send_encoded("ParcelDwellRequest", &request, true).await;
    Ok(json!({ "ok": true }))
}

// --- About Land -------------------------------------------------------------

pub const PARCEL_LIST_ACCESS: u32 = 0x1;
pub const PARCEL_LIST_BAN: u32 = 0x2;
pub const PARCEL_LIST_ALLOW_EXPERIENCE: u32 = 0x8;
pub const PARCEL_LIST_BLOCK_EXPERIENCE: u32 = 0x10;

#[tauri::command]
pub async fn sl_request_covenant(state: State<'_, Arc<AppState>>) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    s.send_encoded(
        "EstateCovenantRequest",
        &json!({ "AgentData": [{ "AgentID": agent, "SessionID": sess }] }),
        true,
    )
    .await;
    Ok(json!({ "ok": true }))
}

#[tauri::command]
pub async fn sl_fetch_covenant_text(state: State<'_, Arc<AppState>>) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    const CHANNEL_ASSET: i64 = 2; // LLTCT_ASSET
    const SOURCE_SIM_ESTATE: i64 = 4; // LLTST_SIM_ESTATE
    const ET_COVENANT: i32 = 0;
    let transfer_id = crate::bridge::circuit::gen_id();
    // Params: raw agent id + session id + estate asset type (S32 LE).
    let mut params = Vec::with_capacity(36);
    params.extend_from_slice(&uuid_bytes(&agent));
    params.extend_from_slice(&uuid_bytes(&sess));
    params.extend_from_slice(&ET_COVENANT.to_le_bytes());
    s.begin_covenant_transfer(&transfer_id);
    s.send_encoded(
        "TransferRequest",
        &json!({
            "TransferInfo": [{
                "TransferID": transfer_id,
                "ChannelType": CHANNEL_ASSET,
                "SourceType": SOURCE_SIM_ESTATE,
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
pub async fn sl_request_parcel_access(state: State<'_, Arc<AppState>>, local_id: i64, flags: u32) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    if local_id <= 0 {
        return Err(no_parcel_selected());
    }
    let mut flags = flags;
    // Experience lists only exist where the region speaks experiences.
    if s.cap("RegionExperiences").is_none() {
        flags &= !(PARCEL_LIST_ALLOW_EXPERIENCE | PARCEL_LIST_BLOCK_EXPERIENCE);
    }
    if flags == 0 {
        return Ok(json!({ "ok": false, "unsupported": true }));
    }
    for bit in [
        PARCEL_LIST_ACCESS,
        PARCEL_LIST_BAN,
        PARCEL_LIST_ALLOW_EXPERIENCE,
        PARCEL_LIST_BLOCK_EXPERIENCE,
    ] {
        if flags & bit != 0 {
            s.clear_access_list(local_id, bit);
        }
    }
    s.send_encoded(
        "ParcelAccessListRequest",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "Data": [{ "SequenceID": 0, "Flags": flags, "LocalID": local_id }],
        }),
        true,
    )
    .await;
    Ok(json!({ "ok": true }))
}

fn access_entry_expiry(e: &Value, now: i64) -> i64 {
    match e.get("time").and_then(|v| v.as_i64()) {
        Some(t) if t > 0 => t,
        _ => {
            let hours = e.get("hours").and_then(|v| v.as_f64()).unwrap_or(0.0);
            if hours > 0.0 && now > 0 {
                now + (hours * 3600.0) as i64
            } else {
                0
            }
        }
    }
}

#[tauri::command]
pub async fn sl_update_parcel_access(
    state: State<'_, Arc<AppState>>,
    region_id: String,
    local_id: i64,
    flags: u32,
    entries: Vec<Value>,
) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    if local_id <= 0 {
        return Err(no_parcel_selected());
    }
    // Guard: only ever touch the parcel we're standing on (the UI can't ask
    // about anything else), so a stale LocalID can't rewrite a stranger's list.
    parcel_is_the_one_meant(s.parcel_snapshot().as_ref(), &region_id, local_id)?;
    // Exactly one list kind per update - the sim groups chunks by
    // TransactionID and applies the wholesale replacement per kind.
    if flags.count_ones() != 1 {
        return Err(ui_err("err.oneListAtATime", json!({})));
    }
    const CHUNK: usize = 48; // PARCEL_MAX_ENTRIES_PER_PACKET
    const MAX_ENTRIES: usize = 300; // PARCEL_MAX_ACCESS_LIST
    let rows: Vec<Value> = entries
        .iter()
        .filter_map(|e| {
            let id = gs(e, "id");
            if id.is_empty() || id == ZERO_UUID {
                return None;
            }
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            Some(json!({ "ID": id, "Time": access_entry_expiry(e, now), "Flags": 0 }))
        })
        .take(MAX_ENTRIES)
        .collect();
    let tx = crate::bridge::circuit::gen_id();
    if rows.is_empty() {
        // Clearing a list is one packet with Sections=0 and a single null
        // entry - an entirely empty List block is not what the sim expects.
        s.send_encoded(
            "ParcelAccessListUpdate",
            &json!({
                "AgentData": [{ "AgentID": agent, "SessionID": sess }],
                "Data": [{
                    "Flags": flags, "LocalID": local_id, "TransactionID": tx,
                    "SequenceID": 1, "Sections": 0,
                }],
                "List": [{ "ID": ZERO_UUID, "Time": 0, "Flags": 0 }],
            }),
            true,
        )
        .await;
        return Ok(json!({ "ok": true, "entries": 0 }));
    }
    let sections = rows.len().div_ceil(CHUNK) as i64;
    for (i, chunk) in rows.chunks(CHUNK).enumerate() {
        s.send_encoded(
            "ParcelAccessListUpdate",
            &json!({
                "AgentData": [{ "AgentID": agent, "SessionID": sess }],
                "Data": [{
                    "Flags": flags, "LocalID": local_id, "TransactionID": tx,
                    "SequenceID": (i + 1) as i64, "Sections": sections,
                }],
                "List": chunk,
            }),
            true,
        )
        .await;
    }
    Ok(json!({ "ok": true, "entries": rows.len() }))
}

#[tauri::command]
pub async fn sl_request_parcel_object_owners(state: State<'_, Arc<AppState>>, local_id: i64) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    if local_id <= 0 {
        return Err(no_parcel_selected());
    }
    // Same staleness guard as the other parcel commands: a LocalID from a
    // parcel we have since walked off would list another parcel's owners.
    parcel_is_stood_on(s.parcel_local_id(), local_id)?;
    s.send_encoded(
        "ParcelObjectOwnersRequest",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "ParcelData": [{ "LocalID": local_id }],
        }),
        true,
    )
    .await;
    Ok(json!({ "ok": true }))
}

/// Return objects on the current parcel. `return_type` uses the protocol's
/// RT_* bits; `owner_ids` narrows an RT_LIST return to specific owners.
#[tauri::command]
pub async fn sl_parcel_return_objects(
    state: State<'_, Arc<AppState>>,
    region_id: String,
    local_id: i64,
    return_type: u32,
    owner_ids: Vec<String>,
) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    if local_id <= 0 {
        return Err(no_parcel_selected());
    }
    parcel_is_the_one_meant(s.parcel_snapshot().as_ref(), &region_id, local_id)?;
    let mut owners: Vec<Value> = owner_ids
        .iter()
        .filter(|id| !id.is_empty() && id.as_str() != ZERO_UUID)
        .map(|id| json!({ "OwnerID": id }))
        .collect();
    // The message needs at least one block of each Variable kind to be
    // well-formed: a dummy null TaskID always, and a null OwnerID when the
    // return isn't narrowed to specific owners.
    if owners.is_empty() {
        owners.push(json!({ "OwnerID": ZERO_UUID }));
    }
    s.send_encoded(
        "ParcelReturnObjects",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "ParcelData": [{ "LocalID": local_id, "ReturnType": return_type }],
            "TaskIDs": [{ "TaskID": ZERO_UUID }],
            "OwnerIDs": owners,
        }),
        true,
    )
    .await;
    Ok(json!({ "ok": true }))
}

/// What sets a parcel's autoreturn. The minutes are held to what the field's
/// signed 32 bits carry: a number past their end used to wrap on the way out -
/// 4294967296 to 0, which switches autoreturn off.
fn autoreturn_request(agent: &str, sess: &str, local_id: i64, minutes: i64) -> Value {
    json!({
        "AgentData": [{ "AgentID": agent, "SessionID": sess }],
        "ParcelData": [{ "LocalID": local_id, "OtherCleanTime": minutes.clamp(0, i32::MAX as i64) }],
    })
}

/// Set the parcel's autoreturn (minutes; 0 disables).
#[tauri::command]
pub async fn sl_parcel_set_autoreturn(
    state: State<'_, Arc<AppState>>,
    region_id: String,
    local_id: i64,
    minutes: i64,
) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    if local_id <= 0 {
        return Err(no_parcel_selected());
    }
    // Autoreturn is a write: never apply it to whichever parcel now owns a
    // LocalID the form captured somewhere else.
    parcel_is_the_one_meant(s.parcel_snapshot().as_ref(), &region_id, local_id)?;
    s.send_encoded("ParcelSetOtherCleanTime", &autoreturn_request(&agent, &sess, local_id, minutes), true)
        .await;
    Ok(json!({ "ok": true }))
}

/// Buy the parcel on the terms the buyer agreed to: `price` and `area` are
/// the ones the question showed.
#[tauri::command]
pub async fn sl_parcel_buy(
    state: State<'_, Arc<AppState>>,
    region_id: String,
    local_id: i64,
    price: i64,
    area: i64,
) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    let snap = s
        .parcel_snapshot()
        .ok_or_else(no_parcel_data)?;
    parcel_is_the_one_meant(Some(&snap), &region_id, local_id)?;
    // The seller can change the price while the question is up, and the
    // snapshot follows the parcel. Terms that have moved on since stop here,
    // and the purchase names the agreed ones, which the grid holds against
    // its own in turn - what was agreed is what is paid, or nothing is.
    if snap.sale_price != price || snap.area != area {
        return Err(land_data_stale());
    }
    let has_auth_buyer = !snap.auth_buyer_id.is_empty() && snap.auth_buyer_id != ZERO_UUID;
    // For-sale means the flag AND a real price (or a named buyer); the flag
    // alone is not enough to let a purchase through.
    if !snap.for_sale || (snap.sale_price <= 0 && !has_auth_buyer) {
        return Err(ui_err("err.parcelNotForSale", json!({})));
    }
    if snap.owner_id.eq_ignore_ascii_case(&agent) {
        return Err(ui_err("err.alreadyOwnParcel", json!({})));
    }
    if has_auth_buyer && !snap.auth_buyer_id.eq_ignore_ascii_case(&agent) {
        return Err(ui_err("err.parcelReservedForOtherBuyer", json!({})));
    }
    s.send_encoded(
        "ParcelBuy",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "Data": [{
                "GroupID": ZERO_UUID, "IsGroupOwned": false,
                "RemoveContribution": false, "LocalID": snap.local_id, "Final": true,
            }],
            "ParcelData": [{ "Price": price, "Area": area }],
        }),
        true,
    )
    .await;
    Ok(json!({ "ok": true, "price": price, "area": area }))
}

/// Abandon (release) the parcel.
#[tauri::command]
pub async fn sl_parcel_release(state: State<'_, Arc<AppState>>, region_id: String, local_id: i64) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    parcel_is_the_one_meant(s.parcel_snapshot().as_ref(), &region_id, local_id)?;
    s.send_encoded(
        "ParcelRelease",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "Data": [{ "LocalID": local_id }],
        }),
        true,
    )
    .await;
    Ok(json!({ "ok": true }))
}

#[tauri::command]
pub async fn sl_parcel_deed_to_group(
    state: State<'_, Arc<AppState>>,
    region_id: String,
    local_id: i64,
    group_id: String,
) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    if group_id.is_empty() || group_id == ZERO_UUID {
        return Err(ui_err("err.noGroupSelected", json!({})));
    }
    parcel_is_the_one_meant(s.parcel_snapshot().as_ref(), &region_id, local_id)?;
    s.send_encoded(
        "ParcelDeedToGroup",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "Data": [{ "GroupID": group_id, "LocalID": local_id }],
        }),
        true,
    )
    .await;
    Ok(json!({ "ok": true }))
}

/// Buy a temporary access pass to the parcel (price/hours are the sim's).
/// `price` and `hours` are the ones the question showed.
#[tauri::command]
pub async fn sl_parcel_buy_pass(
    state: State<'_, Arc<AppState>>,
    region_id: String,
    local_id: i64,
    price: i64,
    hours: f64,
) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    let snap = s
        .parcel_snapshot()
        .ok_or_else(no_parcel_data)?;
    parcel_is_the_one_meant(Some(&snap), &region_id, local_id)?;
    // The message itself names no price, so the terms the buyer agreed to
    // are held against the parcel's own before it goes (see sl_parcel_buy).
    if snap.pass_price != price || (snap.pass_hours - hours).abs() > 1e-6 {
        return Err(land_data_stale());
    }
    if !snap.sell_passes {
        return Err(ui_err("err.parcelSellsNoPasses", json!({})));
    }
    if snap.owner_id.eq_ignore_ascii_case(&agent) {
        return Err(ui_err("err.ownParcel", json!({})));
    }
    s.send_encoded(
        "ParcelBuyPass",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "ParcelData": [{ "LocalID": local_id }],
        }),
        true,
    )
    .await;
    Ok(json!({ "ok": true, "price": snap.pass_price, "hours": snap.pass_hours }))
}

#[tauri::command]
pub async fn sl_reply_script_dialog(
    state: State<'_, Arc<AppState>>,
    object_id: String,
    chat_channel: i64,
    button_index: i64,
    button_label: String,
) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    let reply = dialog_reply(&agent, &sess, &object_id, chat_channel, button_index, &button_label);
    s.send_encoded("ScriptDialogReply", &reply, true).await;
    Ok(json!({ "ok": true }))
}

/// How long a logout keeps the circuit up for the sim's LogoutReply before
/// tearing it down regardless. Firestorm allows a few seconds as well; inside
/// this window the reliable LogoutRequest still gets its resend if the first
/// datagram was lost.
const LOGOUT_GRACE: Duration = Duration::from_secs(3);

/// What a logout says to the grid. Every circuit leaves the shared state at
/// once (no command or late emit can reach it), the ones beside the active
/// one are closed, and the active one sends its LogoutRequest. It is handed
/// back still open: its reply is the caller's to wait for.
async fn send_logout(state: &AppState) -> Result<Arc<circuit::Session>, String> {
    let (s, agent, sess) = active_ids(state)?;
    for other in detach_all_sessions(state) {
        if !Arc::ptr_eq(&other, &s) {
            other.close();
        }
    }
    s.send_encoded(
        "LogoutRequest",
        &json!({ "AgentData": [{ "AgentID": agent, "SessionID": sess }] }),
        true,
    )
    .await;
    Ok(s)
}

/// The end of a logout: the socket and tasks go away as soon as the sim's
/// reply lands, or after LOGOUT_GRACE at the latest.
async fn finish_logout(s: Arc<circuit::Session>) {
    let acked = s.wait_logout_ack(LOGOUT_GRACE).await;
    crate::dlog!("logout: closing circuit (LogoutReply {})", if acked { "received" } else { "not received" });
    s.close();
}

/// Log out: send LogoutRequest, then close the circuit. The UI is told
/// `disconnected` right away, exactly as the routed LogoutReply used to do a
/// moment later - the login screen appears as before, and the close guard is
/// released even on a sim that never answers.
#[tauri::command]
pub async fn sl_logout(app: AppHandle, state: State<'_, Arc<AppState>>) -> Cmd {
    // On an explicit logout, drop the cached reconnect credentials, and make
    // sure a reconnect whose HTTP login is still in flight cannot restore them.
    state.creds.clear();
    *state.currency.lock().unwrap() = None;
    state.logout_gen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let s = send_logout(&state).await?;
    let _ = app.emit("minibee-viewer://disconnected", json!({}));
    tokio::spawn(finish_logout(s));
    Ok(json!({ "ok": true }))
}

/// The app is going away - its window closed, or a restart into an update -
/// with a session still live: the grid is told, as a logout by hand tells it.
/// Without that the avatar stands in the region until the sim gives the
/// circuit up, and a login in that time is refused as one already there. The
/// way out waits for the sim's reply no longer than a logout does.
pub fn logout_on_exit(app: &AppHandle) {
    let Some(state) = app.try_state::<Arc<AppState>>() else { return };
    let state = state.inner().clone();
    tauri::async_runtime::block_on(async move {
        if let Ok(s) = send_logout(&state).await {
            finish_logout(s).await;
        }
    });
}

// Teleport flags used when accepting a lure.
const TP_VIA_LURE: u32 = 1 << 2;
const TP_VIA_GODLIKE_LURE: u32 = 1 << 8;
const TP_DISABLE_CANCEL: u32 = 1 << 11;

/// What follows a lure. A summons - a lure sent by the grid's staff - is
/// followed as one, and not as an ordinary lure besides: the two kinds are
/// told apart by their flag, and a summons cannot be cancelled on the way.
fn lure_request(agent: &str, sess: &str, lure_id: &str, godlike: bool) -> Value {
    let flags = if godlike { TP_VIA_GODLIKE_LURE | TP_DISABLE_CANCEL } else { TP_VIA_LURE };
    json!({ "Info": [{ "AgentID": agent, "SessionID": sess, "LureID": lure_id, "TeleportFlags": flags }] })
}

#[tauri::command]
pub async fn sl_accept_teleport_offer(state: State<'_, Arc<AppState>>, lure_id: String, godlike: Option<bool>) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    stand_before_teleport(&s, &agent, &sess).await;
    // A lure's destination is the inviter's secret until we arrive; an older
    // trip's recorded target must not label it.
    s.set_tp_target(None);
    s.send_encoded("TeleportLureRequest", &lure_request(&agent, &sess, &lure_id, godlike.unwrap_or(false)), true)
        .await;
    Ok(json!({ "ok": true }))
}

#[tauri::command]
pub async fn sl_decline_teleport_offer(state: State<'_, Arc<AppState>>, to_id: String, lure_id: String) -> Cmd {
    // Goes out as IM dialog 24 (IM_LURE_DECLINED).
    sl_im_send(state, to_id, Some(lure_id), Some(24), String::new(), Some(false)).await
}

#[tauri::command]
pub async fn sl_send_teleport_offer(state: State<'_, Arc<AppState>>, to_id: String, message: String) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    s.send_encoded(
        "StartLure",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "Info": [{ "LureType": 0, "Message": vstr(&message) }],
            "TargetData": [{ "TargetID": to_id }],
        }),
        true,
    )
    .await;
    Ok(json!({ "ok": true }))
}

#[tauri::command]
pub async fn sl_send_teleport_request(state: State<'_, Arc<AppState>>, to_id: String, message: String) -> Cmd {
    // Goes out as IM dialog 26 (IM_TELEPORT_REQUEST).
    sl_im_send(state, to_id, Some(ZERO_UUID.to_string()), Some(26), message, Some(false)).await
}

#[tauri::command]
pub async fn sl_offer_friendship(state: State<'_, Arc<AppState>>, to_id: String, message: String) -> Cmd {
    // A friendship offer goes out as IM dialog 38 (IM_FRIENDSHIP_OFFERED). The recipient
    // accepts or declines via AcceptFriendship/DeclineFriendship, keyed on the IM's ID.
    // The interface sends the line in its own language; this stand-in is
    // for a caller that sends none.
    let msg = if message.is_empty() {
        UiText::new("people.friendshipOfferMessage", json!({})).text
    } else {
        message
    };
    sl_im_send(state, to_id, Some(ZERO_UUID.to_string()), Some(38), msg, Some(false)).await
}

#[tauri::command]
pub async fn sl_accept_friendship(state: State<'_, Arc<AppState>>, transaction_id: String) -> Cmd {
    // Answer an inbound friendship offer (IM dialog 38); transaction_id is the
    // offer IM's ID. Leaving FolderData empty lets the sim file the calling card itself.
    let (s, agent, sess) = active_ids(&state)?;
    s.send_encoded(
        "AcceptFriendship",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "TransactionBlock": [{ "TransactionID": transaction_id }],
            "FolderData": [],
        }),
        true,
    )
    .await;
    Ok(json!({ "ok": true }))
}

#[tauri::command]
pub async fn sl_decline_friendship(state: State<'_, Arc<AppState>>, transaction_id: String) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    s.send_encoded(
        "DeclineFriendship",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "TransactionBlock": [{ "TransactionID": transaction_id }],
        }),
        true,
    )
    .await;
    Ok(json!({ "ok": true }))
}

#[tauri::command]
pub async fn sl_remove_friendship(state: State<'_, Arc<AppState>>, other_id: String) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    s.send_encoded(
        "TerminateFriendship",
        &json!({ "AgentData": [{ "AgentID": agent, "SessionID": sess }], "ExBlock": [{ "OtherID": other_id }] }),
        true,
    )
    .await;
    Ok(json!({ "ok": true }))
}

#[tauri::command]
pub async fn sl_accept_calling_card(state: State<'_, Arc<AppState>>, transaction_id: String) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    s.send_encoded(
        "AcceptCallingCard",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "TransactionBlock": [{ "TransactionID": transaction_id }],
            "FolderData": [],
        }),
        true,
    )
    .await;
    Ok(json!({ "ok": true }))
}

#[tauri::command]
pub async fn sl_decline_calling_card(state: State<'_, Arc<AppState>>, transaction_id: String) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    s.send_encoded(
        "DeclineCallingCard",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "TransactionBlock": [{ "TransactionID": transaction_id }],
        }),
        true,
    )
    .await;
    Ok(json!({ "ok": true }))
}

#[tauri::command]
pub async fn sl_request_map_area(state: State<'_, Arc<AppState>>, min_x: i64, min_y: i64, max_x: i64, max_y: i64) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    s.send_encoded(
        "MapBlockRequest",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess, "Flags": 2, "EstateID": 0, "Godlike": false }],
            "PositionData": [{ "MinX": min_x, "MaxX": max_x, "MinY": min_y, "MaxY": max_y }],
        }),
        false,
    )
    .await;
    Ok(json!({ "ok": true }))
}

#[tauri::command]
pub async fn sl_request_map_name(state: State<'_, Arc<AppState>>, name: String) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    s.send_encoded(
        "MapNameRequest",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess, "Flags": 2, "EstateID": 0, "Godlike": false }],
            "NameData": [{ "Name": vstr(&name) }],
        }),
        false,
    )
    .await;
    Ok(json!({ "ok": true }))
}

#[tauri::command]
pub async fn sl_request_map_agents(state: State<'_, Arc<AppState>>, grid_x: i64, grid_y: i64) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    s.send_encoded(
        "MapItemRequest",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess, "Flags": 2, "EstateID": 0, "Godlike": false }],
            "RequestData": [{ "ItemType": 6, "RegionHandle": region_handle(grid_x, grid_y).to_string() }],
        }),
        false,
    )
    .await;
    Ok(json!({ "ok": true }))
}

#[tauri::command]
pub async fn sl_reply_script_permission(state: State<'_, Arc<AppState>>, task_id: String, item_id: String, questions: i64) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    let questions = crate::bridge::session::grantable_script_permissions(questions);
    s.send_encoded(
        "ScriptAnswerYes",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "Data": [{ "TaskID": task_id, "ItemID": item_id, "Questions": questions }],
        }),
        true,
    )
    .await;
    Ok(json!({ "ok": true }))
}

/// Save the private notes about a resident. On Second Life the ONLY working
/// path is a PUT through the AgentProfile cap; the AvatarNotesUpdate message
/// is silently ignored there (it only still works on capless OpenSim grids),
/// so sending it and reporting success would lose the notes on relog.
#[tauri::command]
pub async fn sl_save_notes(state: State<'_, Arc<AppState>>, target_id: String, notes: String) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    if target_id.is_empty() || target_id == ZERO_UUID {
        return Err(ui_err("err.noNotesTarget", json!({})));
    }
    if s.cap("AgentProfile").is_some() {
        crate::bridge::caps::save_avatar_notes(state.inner(), &s, &target_id, &notes).await?;
        return Ok(json!({ "ok": true, "via": "cap" }));
    }
    // Capless grid (OpenSim): the legacy message is still the real save path there.
    s.send_encoded(
        "AvatarNotesUpdate",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "Data": [{ "TargetID": target_id, "Notes": vstr(&notes) }],
        }),
        true,
    )
    .await;
    Ok(json!({ "ok": true, "via": "udp" }))
}

#[tauri::command]
pub async fn sl_search_people(state: State<'_, Arc<AppState>>, query: String, flags: Option<i64>, start: Option<i64>) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    // People are typed in as usernames ("first.last"), but the directory matches on
    // the display "First Last", so we turn the dots into spaces before querying.
    let query = people_query(&query);
    let query_id = crate::bridge::circuit::gen_id();
    let start = start.unwrap_or(0);
    s.send_encoded(
        "DirFindQuery",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "QueryData": [{ "QueryID": query_id, "QueryText": vstr(&query), "QueryFlags": flags.unwrap_or(DFQ_PEOPLE), "QueryStart": start }],
        }),
        true,
    )
    .await;
    let (rows, status) = await_dir_results(&s, &query_id).await;
    Ok(dir_result_payload(&query_id, rows, status, start, None))
}

/// Normalize a people-search query: dots (the username form) become spaces and
/// runs of whitespace collapse down to one, so "john.doe" searches as "john doe".
fn people_query(raw: &str) -> String {
    raw.replace('.', " ").split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_kept_of_the_regions_next_door_goes_with_the_session() {
        let (payload, ua) = crate::bridge::state::version_payload("Minibee-Viewer Test", 1, 2, 3, 456);
        let state = AppState::new(payload, ua);
        state.neighbour_voice.lock().unwrap().insert(
            "203.0.113.7:13001".into(),
            (1000, 1001, "https://sim.example/cap/provision".into(), "https://sim.example/cap/signal".into()),
        );
        *state.active_session.lock().unwrap() = Some("ended".into());

        assert!(detach_all_sessions(&state).is_empty());
        assert!(state.active_session.lock().unwrap().is_none());
        assert!(state.neighbour_voice.lock().unwrap().is_empty());
    }

    #[test]
    fn a_session_is_not_resumed_once_the_user_has_logged_out() {
        assert!(resumed_after_logout(true, false));
        // A reconnect whose login is still stashed goes on, and a login made
        // by hand is no resuming, whatever is stashed.
        assert!(!resumed_after_logout(true, true));
        assert!(!resumed_after_logout(false, false));
        assert!(!resumed_after_logout(false, true));
    }

    #[test]
    fn an_autoreturn_past_what_the_message_holds_arrives_as_its_largest_number() {
        const AGENT: &str = "11111111-1111-1111-1111-111111111111";
        const SESSION: &str = "22222222-2222-2222-2222-222222222222";
        let reg = crate::codec::template::build_registry();
        // The minutes as the grid reads them off the message.
        let arrives = |minutes: i64| {
            let request = autoreturn_request(AGENT, SESSION, 7, minutes);
            let packet = crate::codec::encode(&reg, "ParcelSetOtherCleanTime", &request, 1, 0).unwrap();
            let arrived = crate::codec::decode(&reg, &packet).unwrap();
            assert_eq!(arrived["blocks"]["AgentData"][0], json!({ "AgentID": AGENT, "SessionID": SESSION }));
            assert_eq!(arrived["blocks"]["ParcelData"][0]["LocalID"], 7);
            arrived["blocks"]["ParcelData"][0]["OtherCleanTime"].as_i64().unwrap()
        };
        assert_eq!((arrives(90), arrives(0), arrives(-5)), (90, 0, 0));
        let most = i32::MAX as i64;
        assert_eq!(arrives(most), most);
        // One more used to arrive as a negative number, and 2^32 as 0: off.
        assert_eq!((arrives(most + 1), arrives(1 << 32), arrives(i64::MAX)), (most, most, most));
    }

    #[test]
    fn a_lure_is_followed_as_the_kind_it_is() {
        const AGENT: &str = "11111111-1111-1111-1111-111111111111";
        const SESSION: &str = "22222222-2222-2222-2222-222222222222";
        const LURE: &str = "33333333-3333-3333-3333-333333333333";
        let reg = crate::codec::template::build_registry();
        // The flags as the grid reads them off the message.
        let arrives = |godlike: bool| {
            let request = lure_request(AGENT, SESSION, LURE, godlike);
            let packet = crate::codec::encode(&reg, "TeleportLureRequest", &request, 1, 0).unwrap();
            let arrived = crate::codec::decode(&reg, &packet).unwrap();
            let info = &arrived["blocks"]["Info"][0];
            assert_eq!((&info["AgentID"], &info["SessionID"], &info["LureID"]), (&json!(AGENT), &json!(SESSION), &json!(LURE)));
            info["TeleportFlags"].as_u64().unwrap()
        };
        // An ordinary lure: bit 2 and nothing else.
        assert_eq!(arrives(false), 4);
        // A summons: bit 8, and bit 11 for a trip that cannot be cancelled.
        // It used to carry the ordinary lure's bit as well (2308).
        assert_eq!(arrives(true), 256 + 2048);
    }

    #[test]
    fn a_parcel_command_acts_only_on_the_parcel_stood_on() {
        assert_eq!(parcel_is_stood_on(Some(7), 7), Ok(()));
        // A parcel walked off since, or one of another region with the form
        // still open.
        assert_eq!(parcel_is_stood_on(Some(8), 7), Err(land_data_stale()));
        // No parcel known: right after a teleport, before the place arrived
        // at has said which parcel this is. Nothing is sent on a guess.
        assert_eq!(parcel_is_stood_on(None, 7), Err(land_data_stale()));
        // No parcel named, whatever the engine holds.
        assert_eq!(parcel_is_stood_on(Some(0), 0), Err(land_data_stale()));
        assert_eq!(parcel_is_stood_on(Some(-1), -1), Err(land_data_stale()));
        assert_eq!(parcel_is_stood_on(None, 0), Err(land_data_stale()));
    }

    #[test]
    fn a_parcel_is_changed_only_where_the_page_saw_it() {
        const HERE: &str = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";
        const LEFT: &str = "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb";
        let held = |region_id: &str, local_id: i64| ParcelSnapshot {
            region_id: region_id.into(),
            local_id,
            ..Default::default()
        };
        let other_region = || Err(ui_err("err.landDataOtherRegion", json!({})));
        let here = held(HERE, 7);
        assert_eq!(parcel_is_the_one_meant(Some(&here), HERE, 7), Ok(()));
        // An id is the same however it is spelt.
        assert_eq!(parcel_is_the_one_meant(Some(&here), &HERE.to_uppercase(), 7), Ok(()));
        // A parcel of the region left, numbered like the one stood on.
        assert_eq!(parcel_is_the_one_meant(Some(&here), LEFT, 7), other_region());
        // The region arrived at has yet to name itself, so its parcel is held
        // with no region: a form of the region left still names its own, and
        // what the page was shown of the new parcel names none either.
        let unnamed = held("", 7);
        assert_eq!(parcel_is_the_one_meant(Some(&unnamed), LEFT, 7), other_region());
        assert_eq!(parcel_is_the_one_meant(Some(&unnamed), "", 7), Ok(()));
        // No region named is no leave to change a parcel of a named one.
        assert_eq!(parcel_is_the_one_meant(Some(&here), "", 7), other_region());
        // A parcel walked off since, whatever the region.
        assert_eq!(parcel_is_the_one_meant(Some(&here), HERE, 8), Err(land_data_stale()));
        assert_eq!(parcel_is_the_one_meant(Some(&here), LEFT, 8), Err(land_data_stale()));
        // No parcel known: nothing is changed on a guess.
        assert_eq!(parcel_is_the_one_meant(None, HERE, 7), Err(land_data_stale()));
        assert_eq!(parcel_is_the_one_meant(None, "", 7), Err(land_data_stale()));
        // No parcel named, whatever is held.
        assert_eq!(parcel_is_the_one_meant(Some(&held(HERE, 0)), HERE, 0), Err(land_data_stale()));
        assert_eq!(parcel_is_the_one_meant(Some(&held(HERE, -1)), HERE, -1), Err(land_data_stale()));
    }

    #[test]
    fn cargo_lock_parses_into_name_version_pairs() {
        let lock = "version = 4\n\n[[package]]\nname = \"serde\"\nversion = \"1.0.200\"\nsource = \"x\"\n\n[[package]]\nname = \"tokio\"\nversion = \"1.40.0\"\n";
        assert_eq!(
            parse_cargo_lock(lock),
            vec![("serde".into(), "1.0.200".into()), ("tokio".into(), "1.40.0".into())]
        );
        // The real embedded lock: plenty of crates, and never the app itself.
        let all = app_packages().unwrap();
        let rust = all["rust"].as_array().unwrap();
        assert!(rust.len() > 100, "a Tauri app pulls in hundreds of crates");
        assert!(rust.iter().any(|p| p["name"] == "tauri"));
        assert!(rust.iter().all(|p| p["name"] != "minibee-viewer"));
        let node = all["node"].as_array().unwrap();
        assert!(node.iter().any(|p| p["name"] == "typescript"));
        assert!(!all["templateVersion"].as_str().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_parcel_stream_is_played_only_from_a_public_http_address() {
        async fn checked(url: &str) -> Value {
            bridge_check_stream_url(url.to_string()).await.unwrap()
        }
        // Addresses written out, so nothing here is looked up or connected to.
        for url in [
            "http://127.0.0.1/",
            "http://10.0.0.1/a",
            "http://192.168.0.5/a",
            "http://169.254.169.254/",
            "http://[::1]/",
            "http://[::ffff:10.0.0.1]/a",
            "http://localhost:8000/stream",
            "file:///etc/passwd",
            "ftp://8.8.8.8/a",
            // The same loopback address in the other ways a URL can spell it.
            "http://0x7f.1/",
            "http://2130706433/",
            "http://8.8.8.8@127.0.0.1/",
            // No absolute URL: a page would read these against its own address.
            "//10.0.0.1/a",
            "stream.mp3",
            "",
        ] {
            let answer = checked(url).await;
            assert_eq!(answer["allowed"], false, "{url}");
            assert!(answer.get("url").is_none(), "{url}");
            assert!(!answer["reason"].as_str().unwrap_or("").is_empty(), "{url}");
        }
        let answer = checked("https://8.8.8.8/stream").await;
        assert_eq!(answer["allowed"], true);
        assert_eq!(answer["url"], "https://8.8.8.8/stream");
        // The player gets the URL as it was read here, not as it was written.
        assert_eq!(checked("HTTP://8.8.8.8:80/a b").await["url"], "http://8.8.8.8/a%20b");
    }

    #[test]
    fn inventory_offer_bucket_is_type_then_uuid() {
        let b = inventory_offer_bucket(10, "aa000000-0000-0000-0000-000000000001");
        assert_eq!(b.len(), 17);
        assert_eq!(b[0], 10); // LSL text
        assert_eq!(b[1], 0xAA);
        assert_eq!(b[16], 0x01);
        // Out-of-range types clamp into a byte instead of wrapping.
        assert_eq!(inventory_offer_bucket(300, "aa000000-0000-0000-0000-000000000001")[0], 255);
        assert_eq!(inventory_offer_bucket(-5, "aa000000-0000-0000-0000-000000000001")[0], 0);
    }

    #[test]
    fn people_query_dots_to_spaces() {
        assert_eq!(people_query("john.doe"), "john doe");
        assert_eq!(people_query("  Alice   Liddell "), "Alice Liddell");
        assert_eq!(people_query("first.last.resident"), "first last resident");
    }

    fn rows(n: usize) -> Vec<Value> {
        (0..n).map(|i| json!({ "id": i })).collect()
    }

    #[test]
    fn dir_result_payload_within_one_page() {
        let p = dir_result_payload("q1", rows(37), 0, 0, None);
        assert_eq!(p["results"].as_array().unwrap().len(), 37);
        assert_eq!(p["hasMore"], false);
        assert_eq!(p["queryId"], "q1");
        assert_eq!(p["statusText"], "");
    }

    #[test]
    fn dir_result_payload_trims_the_overflow_sentinel() {
        // The server sends 101 rows to say "another page exists"; the 101st is
        // a flag, not a result.
        let p = dir_result_payload("q1", rows(DIR_PAGE + 1), 0, 0, None);
        assert_eq!(p["results"].as_array().unwrap().len(), DIR_PAGE);
        assert_eq!(p["hasMore"], true);
        assert_eq!(p["nextStart"], DIR_PAGE as i64);
    }

    #[test]
    fn dir_result_payload_advances_next_start_from_the_requested_page() {
        let p = dir_result_payload("q1", rows(DIR_PAGE + 1), 0, 200, None);
        assert_eq!(p["nextStart"], 300);
    }

    #[test]
    fn dir_result_payload_empty_page() {
        let p = dir_result_payload("q1", rows(0), 0, 0, None);
        assert_eq!(p["results"].as_array().unwrap().len(), 0);
        assert_eq!(p["hasMore"], false);
    }

    #[test]
    fn dir_wait_ends_on_a_full_page_on_silence_or_at_the_deadline() {
        let ms = Duration::from_millis;
        // No packet yet: wait, but only as long as the deadline.
        assert!(!dir_wait_over(None, 10_000, ms(120)));
        assert!(!dir_wait_over(None, 10_000, ms(7_999)));
        assert!(dir_wait_over(None, 10_000, ms(8_000)));
        // Rows still coming in: wait. Quiet for a while: that was all of it.
        assert!(!dir_wait_over(Some((30, 9_900)), 10_000, ms(500)));
        assert!(!dir_wait_over(Some((30, 9_301)), 10_000, ms(900)));
        assert!(dir_wait_over(Some((30, 9_300)), 10_000, ms(900)));
        // A full page (the overflow row included) needs no more waiting.
        assert!(!dir_wait_over(Some((DIR_PAGE, 10_000)), 10_000, ms(240)));
        assert!(dir_wait_over(Some((DIR_PAGE + 1, 10_000)), 10_000, ms(240)));
        // The system clock was set back an hour in the middle of the search:
        // silence can no longer be told, and the deadline still holds.
        assert!(!dir_wait_over(Some((30, 3_610_000)), 10_000, ms(7_999)));
        assert!(dir_wait_over(Some((30, 3_610_000)), 10_000, ms(8_000)));
    }

    #[test]
    fn access_entry_expiry_keeps_an_existing_absolute_time() {
        // Re-saving a list must not extend anyone's ban.
        let e = json!({ "id": "x", "time": 1_700_000_000, "hours": 5.0 });
        assert_eq!(access_entry_expiry(&e, 1_800_000_000), 1_700_000_000);
    }

    #[test]
    fn access_entry_expiry_turns_hours_into_absolute_time() {
        let e = json!({ "id": "x", "time": 0, "hours": 2.0 });
        assert_eq!(access_entry_expiry(&e, 1_000_000), 1_000_000 + 7200);
        // Fractional hours round down to whole seconds.
        let e = json!({ "id": "x", "hours": 0.5 });
        assert_eq!(access_entry_expiry(&e, 1_000_000), 1_000_000 + 1800);
    }

    #[test]
    fn access_entry_expiry_defaults_to_permanent() {
        assert_eq!(access_entry_expiry(&json!({ "id": "x" }), 1_000_000), 0);
        assert_eq!(access_entry_expiry(&json!({ "id": "x", "time": 0 }), 1_000_000), 0);
        assert_eq!(access_entry_expiry(&json!({ "id": "x", "hours": 0.0 }), 1_000_000), 0);
        assert_eq!(access_entry_expiry(&json!({ "id": "x", "hours": -3.0 }), 1_000_000), 0);
        // A negative/zero absolute time means "no expiry", not "in the past".
        assert_eq!(access_entry_expiry(&json!({ "id": "x", "time": -5 }), 1_000_000), 0);
        // A broken clock must never manufacture a short ban out of "permanent".
        assert_eq!(access_entry_expiry(&json!({ "id": "x", "hours": 2.0 }), 0), 0);
    }

    #[test]
    fn offer_response_dialogs_map_to_offer_plus_one_and_two() {
        assert_eq!(offer_response_dialog(false, false, true), 5);
        assert_eq!(offer_response_dialog(false, false, false), 6);
        assert_eq!(offer_response_dialog(false, true, true), 10);
        assert_eq!(offer_response_dialog(false, true, false), 11);
        // Group-notice attachments win regardless of the task flag.
        assert_eq!(offer_response_dialog(true, false, true), 33);
        assert_eq!(offer_response_dialog(true, true, false), 34);
    }

    #[test]
    fn linden_amounts_stay_inside_s32() {
        // Payments start at 1, prices at 0; both stop at what an S32 can hold.
        assert_eq!(linden_amount(1, 1), Ok(1));
        assert_eq!(linden_amount(i32::MAX as i64, 1), Ok(i32::MAX as i64));
        assert!(linden_amount(0, 1).is_err());
        assert!(linden_amount(-5, 1).is_err());
        assert_eq!(linden_amount(0, 0), Ok(0));
        assert!(linden_amount(-1, 0).is_err());
        // One past S32: the codec's `as i32` would have made this L$-2147483648.
        let past = linden_amount(i32::MAX as i64 + 1, 1).unwrap_err();
        assert_eq!(crate::uitext::plain(&past), "L$ amount must be between 1 and 2147483647");
        let line = UiText::decode(&past).unwrap();
        assert_eq!(line.key, "err.lindenAmountRange");
        assert_eq!(line.args, json!({ "min": 1, "max": i32::MAX }));
        assert!(linden_amount(i32::MAX as i64 + 1, 0).is_err());
        assert!(linden_amount(i64::MAX, 1).is_err());
        // The object-pay path takes the absolute value first; i64::MIN has none.
        assert!(linden_amount(i64::MIN.checked_abs().unwrap_or(i64::MAX), 1).is_err());
        assert_eq!(linden_amount((-25i64).checked_abs().unwrap_or(i64::MAX), 1), Ok(25));
    }

    /// The text of a Variable field as it was handed to the encoder.
    fn sent_text(field: &Value) -> String {
        let bytes = B64.decode(field.as_str().unwrap()).unwrap();
        assert_eq!(bytes.last(), Some(&0), "the text ends in a NUL");
        String::from_utf8(bytes[..bytes.len() - 1].to_vec()).unwrap()
    }

    /// The cut `message_pieces` makes, written out byte by byte to hold it
    /// against. For limits no narrower than a character.
    fn pieces_by_hand(text: &str, max: usize) -> Vec<String> {
        let bytes = text.as_bytes();
        let (mut pos, mut out) = (0, Vec::new());
        while bytes.len() - pos > max {
            let mut n = max;
            while n > 0 && bytes[pos + n] != b' ' {
                n -= 1;
            }
            if n == 0 {
                n = max;
                while n > 0 && bytes[pos + n] & 0xC0 == 0x80 {
                    n -= 1;
                }
            }
            assert!(n > 0);
            out.push(String::from_utf8(bytes[pos..pos + n].to_vec()).unwrap());
            pos += n;
        }
        if pos < bytes.len() || out.is_empty() {
            out.push(text[pos..].to_string());
        }
        out
    }

    #[test]
    fn a_text_too_long_for_one_message_goes_out_in_pieces() {
        // What fits is one message, and so is nothing at all.
        assert_eq!(message_pieces("hello", 10), ["hello"]);
        assert_eq!(message_pieces("0123456789", 10), ["0123456789"]);
        assert_eq!(message_pieces("", 10), [""]);
        // One byte too many: the cut falls in front of the last space that
        // leaves the piece within the limit, and that space opens the next.
        assert_eq!(message_pieces("one two three", 10), ["one two", " three"]);
        assert_eq!(message_pieces("0123456789 ab", 10), ["0123456789", " ab"]);
        // The space a piece opens with is no place to cut it again.
        assert_eq!(message_pieces("a bcdefghijklm", 10), ["a", " bcdefghij", "klm"]);
        // No space in reach: between two characters, never inside one.
        assert_eq!(message_pieces("abcdefghijklmnopqrstuvwxyz", 10), ["abcdefghij", "klmnopqrst", "uvwxyz"]);
        assert_eq!(message_pieces(&"\u{105}".repeat(6), 5), ["\u{105}\u{105}"; 3]);
        assert_eq!(message_pieces(&"\u{1F600}".repeat(3), 6), ["\u{1F600}"; 3]);
        // A limit narrower than a character still ends: each goes out whole.
        assert_eq!(message_pieces("\u{105}\u{119}", 1), ["\u{105}", "\u{119}"]);
        assert_eq!(message_pieces("ab", 0), ["a", "b"]);

        // Texts of every shape, against the same cut written out by hand.
        let alphabet = ["a", "b", " ", "\u{105}", "\u{20AC}", "\u{1F600}"];
        let mut seed: u32 = 12345;
        let mut next = move || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 16) as usize
        };
        for _ in 0..4000 {
            let text: String = (0..next() % 48).map(|_| alphabet[next() % alphabet.len()]).collect();
            let max = 4 + next() % 9;
            let pieces = message_pieces(&text, max);
            assert_eq!(pieces, pieces_by_hand(&text, max), "{text:?} in pieces of {max}");
            assert_eq!(pieces.concat(), text);
            assert!(pieces.iter().all(|piece| piece.len() <= max), "{text:?} in pieces of {max}");
        }
    }

    #[test]
    fn a_line_from_the_chat_box_names_its_channel_or_goes_to_the_usual_one() {
        let said = |text: &str, channel: i64, named: bool| -> Result<ChatLine, String> {
            Ok(ChatLine { text: text.to_string(), channel, named })
        };
        // Plain chat, an emote, and anything else with no number behind the slash.
        assert_eq!(parse_chat_channel("hello there", 0, 9), said("hello there", 0, false));
        assert_eq!(parse_chat_channel("/me waves", 0, 9), said("/me waves", 0, false));
        assert_eq!(parse_chat_channel("/ 5 x", 0, 9), said("/ 5 x", 0, false));
        assert_eq!(parse_chat_channel("/-", 0, 9), said("/-", 0, false));
        assert_eq!(parse_chat_channel("/-x", 0, 9), said("/-x", 0, false));
        assert_eq!(parse_chat_channel("/+5 x", 0, 9), said("/+5 x", 0, false));
        assert_eq!(parse_chat_channel("", 0, 9), said("", 0, false));
        assert_eq!(parse_chat_channel("hello", 12, 9), said("hello", 12, false));
        // A number behind the slash is the channel, with a blank after it or without.
        assert_eq!(parse_chat_channel("/5 open", 0, 9), said("open", 5, true));
        assert_eq!(parse_chat_channel("/33foo", 0, 9), said("foo", 33, true));
        assert_eq!(parse_chat_channel("/5   open the door ", 0, 9), said("open the door ", 5, true));
        assert_eq!(parse_chat_channel("/5", 0, 9), said("", 5, true));
        assert_eq!(parse_chat_channel("/-77 open", 0, 9), said("open", -77, true));
        assert_eq!(parse_chat_channel("/007 x", 0, 9), said("x", 7, true));
        assert_eq!(parse_chat_channel("/0 hello", 3, 9), said("hello", 0, true));
        // Both ends of what a channel can be.
        assert_eq!(parse_chat_channel("/2147483647 x", 0, 9), said("x", i32::MAX as i64, true));
        assert_eq!(parse_chat_channel("/-2147483648 x", 0, 9), said("x", i32::MIN as i64, true));
        // Two slashes stand for the channel the last such line named.
        assert_eq!(parse_chat_channel("//close", 0, 9), said("close", 9, false));
        assert_eq!(parse_chat_channel("// close", 0, -4), said(" close", -4, false));
        assert_eq!(parse_chat_channel("//", 0, 9), said("", 9, false));
        assert_eq!(parse_chat_channel("//5 x", 0, 9), said("5 x", 9, false));
    }

    #[test]
    fn a_number_no_channel_can_have_is_refused_and_never_said_elsewhere() {
        for line in [
            "/2147483648 secret",
            "/-2147483649 secret",
            "/4294967296 secret",
            "/99999999999999999999 secret",
            "/-99999999999999999999 secret",
        ] {
            let refused = parse_chat_channel(line, 0, 9).unwrap_err();
            let reason = UiText::decode(&refused).unwrap();
            assert_eq!(reason.key, "err.chatChannelRange", "{line}");
            assert_eq!(reason.args, json!({ "min": i32::MIN, "max": i32::MAX }), "{line}");
        }
        assert_eq!(
            crate::uitext::plain(&parse_chat_channel("/2147483648 secret", 0, 9).unwrap_err()),
            "Chat channel must be between -2147483648 and 2147483647"
        );
        // The channel a caller names for a line without a number is held to the same.
        assert!(parse_chat_channel("hello", i32::MAX as i64 + 1, 9).is_err());
        assert!(parse_chat_channel("hello", i32::MIN as i64 - 1, 9).is_err());
        assert!(parse_chat_channel("hello", i32::MAX as i64, 9).is_ok());
        assert!(parse_chat_channel("hello", i32::MIN as i64, 9).is_ok());
    }

    #[test]
    fn two_slashes_repeat_the_channel_last_named() {
        let last = std::sync::atomic::AtomicI64::new(0);
        let on = |line: &str| chat_line(line, 0, &last).map(|line| (line.channel, line.text));
        let heard = |channel: i64, text: &str| Ok((channel, text.to_string()));
        // Before any line named a channel, that is nearby chat.
        assert_eq!(on("//hello"), heard(0, "hello"));
        assert_eq!(on("/5 open"), heard(5, "open"));
        assert_eq!(on("//close"), heard(5, "close"));
        // Plain chat in between changes nothing, and neither does a line that is refused.
        assert_eq!(on("good evening"), heard(0, "good evening"));
        assert!(on("/99999999999 x").is_err());
        assert_eq!(on("//again"), heard(5, "again"));
        assert_eq!(on("/-9 x"), heard(-9, "x"));
        assert_eq!(on("//y"), heard(-9, "y"));
        // Naming channel 0 is naming a channel too.
        assert_eq!(on("/0 z"), heard(0, "z"));
        assert_eq!(on("//w"), heard(0, "w"));
    }

    #[test]
    fn a_long_line_of_chat_is_said_in_several_messages() {
        const AGENT: &str = "11111111-1111-1111-1111-111111111111";
        const SESSION: &str = "22222222-2222-2222-2222-222222222222";
        let line = "lorem ipsum ".repeat(250);
        let line = line.trim_end();
        let sent = chat_messages(AGENT, SESSION, line, 7, 2);
        assert_eq!(sent.len(), 3);
        let mut said = String::new();
        for (name, body) in &sent {
            assert_eq!(*name, "ChatFromViewer");
            assert_eq!(body["AgentData"], json!([{ "AgentID": AGENT, "SessionID": SESSION }]));
            let chat = &body["ChatData"][0];
            assert_eq!((chat["Channel"].as_i64(), chat["Type"].as_i64()), (Some(7), Some(2)));
            let piece = sent_text(&chat["Message"]);
            assert!(piece.len() <= 1023, "{} bytes in one message", piece.len());
            said.push_str(&piece);
        }
        assert_eq!(said, line);
        // A line that fits is one message, and so is one with nothing in it.
        let short = chat_messages(AGENT, SESSION, "hello", 0, 1);
        assert_eq!(short.len(), 1);
        assert_eq!(sent_text(&short[0].1["ChatData"][0]["Message"]), "hello");
        let nothing = chat_messages(AGENT, SESSION, "", 0, 1);
        assert_eq!(nothing.len(), 1);
        assert_eq!(sent_text(&nothing[0].1["ChatData"][0]["Message"]), "");
    }

    #[test]
    fn a_line_on_a_negative_channel_goes_out_as_the_answer_to_a_dialog_of_ones_own() {
        const AGENT: &str = "11111111-1111-1111-1111-111111111111";
        const SESSION: &str = "22222222-2222-2222-2222-222222222222";
        let sent = chat_messages(AGENT, SESSION, "open sesame", -77, 2);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, "ScriptDialogReply");
        assert_eq!(sent[0].1["AgentData"], json!([{ "AgentID": AGENT, "SessionID": SESSION }]));
        let data = &sent[0].1["Data"][0];
        assert_eq!(data["ObjectID"], AGENT);
        assert_eq!((data["ChatChannel"].as_i64(), data["ButtonIndex"].as_i64()), (Some(-77), Some(0)));
        assert_eq!(sent_text(&data["ButtonLabel"]), "open sesame");
        // Channel 0 and every channel above it is plain chat.
        for channel in [0, 1, 77] {
            assert_eq!(chat_messages(AGENT, SESSION, "open sesame", channel, 2)[0].0, "ChatFromViewer", "channel {channel}");
        }

        // A label holds less than a chat line does, so a long line takes
        // more answers - and each is handed to the grid whole, with the NUL
        // that ends it.
        let line = "lorem ipsum ".repeat(60);
        let line = line.trim_end();
        let sent = chat_messages(AGENT, SESSION, line, -1, 1);
        assert_eq!(sent.len(), 3);
        let reg = crate::codec::template::build_registry();
        let mut said = String::new();
        for (name, body) in &sent {
            assert_eq!(*name, "ScriptDialogReply");
            let label = &body["Data"][0]["ButtonLabel"];
            assert!(sent_text(label).len() <= 254, "{} bytes in one label", sent_text(label).len());
            let packet = crate::codec::encode(&reg, name, body, 1, 0).unwrap();
            let arrived = crate::codec::decode(&reg, &packet).unwrap();
            assert_eq!(&arrived["blocks"]["Data"][0]["ButtonLabel"], label);
            said.push_str(&sent_text(label));
        }
        assert_eq!(said, line);
    }

    #[test]
    fn the_answer_to_a_dialog_fits_the_label_it_travels_in() {
        const AGENT: &str = "11111111-1111-1111-1111-111111111111";
        const SESSION: &str = "22222222-2222-2222-2222-222222222222";
        const OBJECT: &str = "33333333-3333-3333-3333-333333333333";
        assert_eq!(
            dialog_reply(AGENT, SESSION, OBJECT, -1234, 3, "Yes"),
            json!({
                "AgentData": [{ "AgentID": AGENT, "SessionID": SESSION }],
                "Data": [{ "ObjectID": OBJECT, "ChatChannel": -1234, "ButtonIndex": 3, "ButtonLabel": vstr("Yes") }],
            })
        );
        // What was typed into a text box can be longer than the label holds:
        // it is cut where it still fits, between two characters.
        let label = |typed: &str| sent_text(&dialog_reply(AGENT, SESSION, OBJECT, 5, 0, typed)["Data"][0]["ButtonLabel"]);
        assert_eq!(label(&"x".repeat(254)), "x".repeat(254));
        assert_eq!(label(&"x".repeat(300)), "x".repeat(254));
        assert_eq!(label(&format!("{}{}", "x".repeat(253), "\u{105}".repeat(40))), "x".repeat(253));
        // The longest label arrives with the NUL that ends it.
        let reg = crate::codec::template::build_registry();
        let reply = dialog_reply(AGENT, SESSION, OBJECT, 5, 0, &"x".repeat(300));
        let packet = crate::codec::encode(&reg, "ScriptDialogReply", &reply, 1, 0).unwrap();
        let arrived = crate::codec::decode(&reg, &packet).unwrap();
        assert_eq!(arrived["blocks"]["Data"][0]["ButtonLabel"], vstr(&"x".repeat(254)));
    }

    #[test]
    fn a_long_instant_message_is_sent_in_pieces_and_anything_else_as_one() {
        let line = "lorem ipsum ".repeat(250);
        let line = line.trim_end();
        // A line to a resident, and one into a group or conference session.
        for dialog in [0, 17] {
            let pieces = im_texts(dialog, line);
            assert_eq!(pieces.len(), 3, "dialog {dialog}");
            assert_eq!(pieces.concat(), line);
            assert!(pieces.iter().all(|piece| piece.len() <= 1023));
        }
        // A teleport request or an offer of friendship carries one text, and
        // what does not fit in it is left off between two characters.
        let long = "\u{105}".repeat(600);
        for dialog in [26, 38] {
            assert_eq!(im_texts(dialog, &long), ["\u{105}".repeat(511)], "dialog {dialog}");
        }
        assert_eq!(im_texts(38, "be my friend"), ["be my friend"]);
        // A message with no text - a typing notice, say - is still one message.
        assert_eq!(im_texts(41, ""), [""]);
        assert_eq!(im_texts(0, ""), [""]);
    }

    #[test]
    fn require_uuid_normalizes_and_rejects_null() {
        assert_eq!(
            require_uuid("  AA000000-0000-0000-0000-000000000001 ", "group"),
            Ok("aa000000-0000-0000-0000-000000000001".to_string())
        );
        // Each noun is a line of its own, keyed, with the English still inside.
        let group = require_uuid("", "group").unwrap_err();
        assert_eq!(crate::uitext::plain(&group), "No group");
        assert_eq!(UiText::decode(&group).unwrap().key, "err.noGroup");
        let invitation = require_uuid(ZERO_UUID, "invitation").unwrap_err();
        assert_eq!(crate::uitext::plain(&invitation), "No invitation");
        assert_eq!(UiText::decode(&invitation).unwrap().key, "err.noInvitation");
        let item = require_uuid("not-a-uuid", "item").unwrap_err();
        assert_eq!(UiText::decode(&item).unwrap().key, "err.noItem");
        assert_eq!(UiText::decode(&require_uuid("", "trash folder").unwrap_err()).unwrap().key, "err.noTrashFolder");
        // A noun nobody spelled out still reads as English.
        assert_eq!(crate::uitext::plain(&require_uuid("", "thing").unwrap_err()), "No thing");
    }

    #[test]
    fn the_play_edition_reports_its_buy_notice_with_its_key() {
        let play = distribution(true);
        assert_eq!(play["playStore"], true);
        assert_eq!(play["canBuyCurrency"], false);
        assert!(play["buyNotice"].as_str().unwrap().starts_with("Buying Linden Dollars is not available"));
        assert_eq!(play["buyNoticeKey"], "currency.buyUnavailableNotice");
        assert_eq!(play["buyNoticeArgs"], json!({}));
        // Every other edition: no notice, and no key to translate.
        let other = distribution(false);
        assert_eq!(other["canBuyCurrency"], true);
        assert!(other["buyNotice"].is_null());
        assert!(other.get("buyNoticeKey").is_none());
    }

    #[test]
    fn group_invitation_dialogs() {
        assert_eq!(group_invitation_dialog(true), 35); // IM_GROUP_INVITATION_ACCEPT
        assert_eq!(group_invitation_dialog(false), 36); // IM_GROUP_INVITATION_DECLINE
        // Firestorm's send_join_group_response literals, NUL-terminated like every Variable string.
        assert_eq!(vstr("name"), json!(B64.encode(b"name\0")));
        assert_eq!(vstr("message"), json!(B64.encode(b"message\0")));
        assert_eq!(vstr(""), json!(B64.encode(b"\0"))); // EMPTY_BINARY_BUCKET, size 1
    }

    #[test]
    fn only_a_declined_resident_offer_leaves_a_copy_to_trash() {
        assert!(decline_leaves_a_copy(false, false, false));
        // Accepting files the item where it belongs; nothing to trash.
        assert!(!decline_leaves_a_copy(false, false, true));
        // Object offers and group-notice attachments are only copied on accept.
        assert!(!decline_leaves_a_copy(false, true, false));
        assert!(!decline_leaves_a_copy(true, false, false));
    }

    #[test]
    fn uuid_bytes_parses_and_rejects() {
        assert_eq!(
            uuid_bytes("00010203-0405-0607-0809-0a0b0c0d0e0f"),
            (0u8..16).collect::<Vec<u8>>()
        );
        assert_eq!(uuid_bytes(""), vec![0u8; 16]);
        assert_eq!(uuid_bytes("not-a-uuid"), vec![0u8; 16]);
        assert_eq!(uuid_bytes("00010203-0405-0607-0809"), vec![0u8; 16]);
    }

    #[test]
    fn dir_status_texts() {
        let banned = dir_status_line(1 << 0).unwrap();
        assert!(banned.text.contains("banned"));
        assert_eq!(banned.key, "search.statusBannedWord");
        assert!(dir_status_line(1 << 1).unwrap().text.contains("short"));
        assert!(dir_status_line(1 << 3).unwrap().text.contains("disabled"));
        // FOUNDNONE (1 << 2) is just an empty result, not an error message.
        assert!(dir_status_line(1 << 2).is_none());
        assert!(dir_status_line(0).is_none());
        // On the payload the line sits beside its key; without one the field is "".
        let p = dir_result_payload("q1", rows(0), 1 << 1, 0, None);
        assert_eq!(p["statusText"], "The search text is too short.");
        assert_eq!(p["statusTextKey"], "search.statusTooShort");
        assert_eq!(p["statusTextArgs"], json!({}));
        let quiet = dir_result_payload("q1", rows(0), 0, 0, None);
        assert_eq!(quiet["statusText"], "");
        assert!(quiet.get("statusTextKey").is_none());
    }

    #[test]
    fn search_query_flags_follow_the_maturity_setting() {
        assert_eq!(DFQ_INC_ALL, (1 << 24) | (1 << 25) | (1 << 26));
        assert_eq!(DFQ_PEOPLE, 1);
        assert_eq!(DFQ_GROUPS, 16);
        assert_eq!(DFQ_DWELL_SORT, 1 << 10);
        // General is always asked for; each step up adds one band.
        assert_eq!(maturity_flags(Maturity::General), DFQ_INC_PG);
        assert_eq!(maturity_flags(Maturity::Moderate), DFQ_INC_PG | DFQ_INC_MATURE);
        assert_eq!(maturity_flags(Maturity::Adult), DFQ_INC_ALL);
    }

    #[test]
    fn places_query_flags_cannot_ask_past_the_setting() {
        // No caller flags: dwell sort plus the allowed bands.
        assert_eq!(places_query_flags(None, Maturity::Moderate), DFQ_DWELL_SORT | DFQ_INC_PG | DFQ_INC_MATURE);
        // A caller asking for everything gets its maturity bits replaced,
        // the rest of its flags kept.
        let asked = DFQ_INC_ALL | DFQ_DWELL_SORT | (1 << 7);
        assert_eq!(places_query_flags(Some(asked), Maturity::General), DFQ_DWELL_SORT | (1 << 7) | DFQ_INC_PG);
        assert_eq!(places_query_flags(Some(asked), Maturity::Adult), asked);
    }

    #[test]
    fn dir_result_payload_carries_the_maturity_note_only_when_given() {
        let note = crate::bridge::session::maturity_hidden_line(Maturity::Moderate, "groups");
        let with = dir_result_payload("q1", Vec::new(), 0, 0, note);
        assert_eq!(with["note"], "Adult-rated groups are hidden (Bee -> Settings -> Search).");
        assert_eq!(with["noteKey"], "search.hiddenAdultGroups");
        assert_eq!(with["noteArgs"], json!({}));
        let without = dir_result_payload("q1", Vec::new(), 0, 0, None);
        assert!(without.get("note").is_none());
        assert!(without.get("noteKey").is_none());
    }

    #[test]
    fn play_markers_cut_whole_lines_in_the_play_edition_and_vanish_elsewhere() {
        let text = "Intro.\n\n<!-- play:skip -->\nBuy elsewhere.\n\n<!-- /play:skip -->\nOutro.\n";
        assert_eq!(strip_play_blocks(text, true), "Intro.\n\nOutro.\n");
        assert_eq!(strip_play_blocks(text, false), "Intro.\n\nBuy elsewhere.\n\nOutro.\n");
    }

    #[test]
    fn inline_play_markers_cut_exactly_the_span() {
        let text = "L$ balance<!-- play:skip --> (tap to buy)<!-- /play:skip -->, clock";
        assert_eq!(strip_play_blocks(text, true), "L$ balance, clock");
        assert_eq!(strip_play_blocks(text, false), "L$ balance (tap to buy), clock");
    }

    #[test]
    fn stray_or_absent_play_markers_lose_nothing_but_themselves() {
        assert_eq!(strip_play_blocks("plain text\n", true), "plain text\n");
        assert_eq!(strip_play_blocks("a <!-- play:skip --> b", true), "a  b");
        assert_eq!(strip_play_blocks("a <!-- play:skip --> b", false), "a  b");
    }

    #[test]
    fn bundled_docs_have_balanced_play_markers() {
        for doc in [include_str!("../../HELP.md"), include_str!("../../README.md")] {
            assert_eq!(doc.matches(PLAY_SKIP_START).count(), doc.matches(PLAY_SKIP_END).count());
            // Every Play-only pointer must be gone from the Play edition's
            // copy, and nothing else.
            let play = strip_play_blocks(doc, true);
            assert!(!play.contains("play:skip"));
            assert!(play.len() < doc.len());
            let other = strip_play_blocks(doc, false);
            assert!(!other.contains("play:skip"));
            assert!(other.len() > play.len());
        }
    }
}

#[tauri::command]
pub async fn sl_update_parcel(state: State<'_, Arc<AppState>>, parcel: Value) -> Cmd {
    // The UI passes the fully-merged parcel fields (it's the side holding current
    // parcel state); Rust just encodes the ParcelPropertiesUpdate.
    let (s, agent, sess) = active_ids(&state)?;
    let g = |k: &str| gs(&parcel, k);
    let gi = |k: &str| parcel.get(k).and_then(|v| v.as_i64()).unwrap_or(0);
    let uuid_or_zero = |k: &str| {
        let v = g(k);
        if v.is_empty() { ZERO_UUID.to_string() } else { v }
    };
    // Never send an update for a parcel we don't actually have (LocalID 0) - that
    // would be a bogus ParcelPropertiesUpdate against whatever parcel 0 happens to be.
    if gi("localId") <= 0 {
        return Err(no_parcel_selected());
    }
    // A LocalID is only unique within its region. A baseline captured before a
    // teleport must not be applied in the new region - it would overwrite an
    // unrelated parcel that happens to share the id. And within a region: the
    // engine's own snapshot is the authority on which parcel we are actually
    // standing on. Walking onto a neighbouring parcel with the form still open
    // would otherwise write this form's values onto whatever parcel the id
    // now belongs to.
    parcel_is_the_one_meant(s.parcel_snapshot().as_ref(), &g("regionId"), gi("localId"))?;
    // Fold the edited checkbox booleans back onto the parcel's CURRENT flags. The UI
    // sends `parcelFlags` (the loaded baseline) plus the booleans; recomputing here
    // preserves the bits the form doesn't expose. Without this, a save would send 0
    // and clear every flag (build/scripts/fly/search/... ) - genuine data loss.
    let baseline = parcel.get("parcelFlags").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    let folded_flags = crate::bridge::session::fold_parcel_flags(baseline, &parcel);
    // Both prices ride S32 fields; 0 is a legitimate "not for sale" / "no pass".
    let sale_price = linden_amount(gi("salePrice"), 0)
        .map_err(|e| ui_err("err.salePriceInvalid", json!({ "error": crate::uitext::plain(&e) })))?;
    let pass_price = linden_amount(gi("passPrice"), 0)
        .map_err(|e| ui_err("err.passPriceInvalid", json!({ "error": crate::uitext::plain(&e) })))?;
    // Landing point: round-trip the EXACT UserLocation/UserLookAt vectors the
    // sim gave us (the parcel event carries them since 0.9.0). The old path
    // rebuilt them from the rounded display values (whole metres, whole
    // degrees), which drifted the landing point by up to half a metre on every
    // save and turned "no look-at set" (0,0,0) into a fabricated direction.
    let exact_vec = |k: &str| {
        parcel.get(k).map(|o| {
            json!([
                o.get("x").and_then(|x| x.as_f64()).unwrap_or(0.0),
                o.get("y").and_then(|x| x.as_f64()).unwrap_or(0.0),
                o.get("z").and_then(|x| x.as_f64()).unwrap_or(0.0)
            ])
        })
    };
    let landing_vec = exact_vec("userLocation")
        .or_else(|| exact_vec("landingPoint"))
        .unwrap_or_else(|| json!([0.0, 0.0, 0.0]));
    let look_vec = exact_vec("userLookAt").unwrap_or_else(|| {
        // A pre-0.9.0 cached parcel only carries the derived heading.
        let heading = parcel.get("landingHeading").and_then(|v| v.as_f64()).unwrap_or(0.0).to_radians();
        json!([heading.cos(), heading.sin(), 0.0])
    });
    // Which wire to use.
    //
    // A viewer shipped in lockstep with the server's own parcel definition can
    // always prefer the capability, because its full-replace body is guaranteed
    // to mention every field that exists. Minibee does
    // not have that guarantee. If Linden Lab adds a parcel setting tomorrow,
    // this build cannot echo it back, and a capability save - being a
    // wholesale replace - would reset it to default every single time.
    //
    // The ordinary message carries only the fields it defines and leaves the
    // rest alone, which makes it the safer default for a viewer that updates
    // on its own schedule. So it is used unless the edit genuinely needs the
    // capability: see_avs and the avatar-sound pair exist nowhere else.
    let needs_cap = parcel.get("useCapSave").and_then(|v| v.as_bool()).unwrap_or(false);
    if needs_cap && s.cap("ParcelPropertiesUpdate").is_some() {
        let as_arr = |v: &Value| -> [f64; 3] {
            let a = v.as_array();
            let g = |i: usize| a.and_then(|x| x.get(i)).and_then(|n| n.as_f64()).unwrap_or(0.0);
            [g(0), g(1), g(2)]
        };
        let body = crate::bridge::caps::parcel_update_body(
            &parcel,
            folded_flags,
            as_arr(&landing_vec),
            as_arr(&look_vec),
        );
        crate::bridge::caps::update_parcel_via_cap(state.inner(), &s, &body).await?;
        return Ok(json!({ "ok": true, "via": "cap" }));
    }
    s.send_encoded(
        "ParcelPropertiesUpdate",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "ParcelData": [{
                "LocalID": gi("localId"), "Flags": 0x01,
                "ParcelFlags": folded_flags,
                "SalePrice": sale_price,
                "Name": vstr(&g("name")), "Desc": vstr(&g("desc")),
                "MusicURL": vstr(&g("musicUrl")), "MediaURL": vstr(&g("mediaUrl")),
                "MediaID": uuid_or_zero("mediaId"), "MediaAutoScale": gi("mediaAutoScale"),
                "GroupID": uuid_or_zero("groupId"), "PassPrice": pass_price,
                "PassHours": parcel.get("passHours").and_then(|v| v.as_f64()).unwrap_or(0.0),
                "Category": gi("category"), "AuthBuyerID": uuid_or_zero("authBuyerId"),
                "SnapshotID": uuid_or_zero("snapshotId"),
                "UserLocation": landing_vec, "UserLookAt": look_vec, "LandingType": gi("landingType"),
            }],
        }),
        true,
    )
    .await;
    Ok(json!({ "ok": true, "via": "udp" }))
}

// --- Circuit commands -------------------------------------------------------

/// Open a circuit running the native session engine and bring it up
/// (UseCircuitCode + CompleteAgentMovement). Inbound packets are decoded and
/// routed to UI events entirely in Rust. `connected` (optional) is echoed to the
/// UI once the circuit is open.
#[tauri::command]
pub async fn sl_start_session(app: AppHandle, state: State<'_, Arc<AppState>>, params: Value) -> Cmd {
    let sim_ip = normalize_sim_ip(&json!(gs(&params, "simIp")));
    let sim_port = params.get("simPort").and_then(|v| v.as_u64()).unwrap_or(0) as u16;
    let agent_id = gs(&params, "agentId");
    let session_uuid = gs(&params, "sessionId");
    let circuit_code = params.get("circuitCode").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    if agent_id.is_empty() || session_uuid.is_empty() || circuit_code == 0 {
        return Err(ui_err("err.sessionParamsRequired", json!({})));
    }

    let caps_map: std::collections::HashMap<String, String> = params
        .get("caps")
        .and_then(|v| v.as_object())
        .map(|m| {
            m.iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                .collect()
        })
        .unwrap_or_default();

    // The chats this account keeps closed, known before the first packet: a
    // group's waiting chatter arrives right behind the login, and must not
    // slip in ahead of a list sent afterwards.
    let closed_chats = crate::bridge::session::normalize_closed_chats(
        params
            .get("closedChats")
            .and_then(|v| v.as_array())
            .map(|list| list.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>())
            .unwrap_or_default(),
    );

    // The seed the login reply named is this start's, whatever becomes of it.
    let login_seed = state.login_seed.lock().unwrap().take();

    // A reconnect keeps its conversations on screen (`resumed`, said by the
    // interface, which alone knows it did): what the core knew of them goes
    // on to the new session. A fresh login starts with none.
    let resumed = params.get("resumed").and_then(|v| v.as_bool()).unwrap_or(false);
    // A reconnect is a login the core replayed from its stash, and an explicit
    // logout empties that: with none held, the user has ended the session this
    // one would resume, and it is not started.
    if resumed_after_logout(resumed, state.creds.holds_login()) {
        crate::dlog!("session start: logged out since the reconnect began - not starting");
        return Err(ui_err("err.loggedOutDuringReconnect", json!({})));
    }

    // Whatever circuit ran before - the session a relogin or auto-reconnect is
    // replacing - is finished with. Close it before opening the new one, so
    // its socket and tasks go away instead of piling up, and its
    // watchdog cannot report "connection lost" into the new session ~100 s on.
    let old = detach_all_sessions(&state);
    if !old.is_empty() {
        crate::dlog!("session start: closing {} previous circuit(s)", old.len());
    }
    let im_memory = if resumed {
        old.iter().find_map(|s| s.take_im_memory(&agent_id)).unwrap_or_default()
    } else {
        Default::default()
    };
    for s in old {
        s.close();
    }

    // Copied out first: a lock taken inside the call below would be held
    // across its await.
    let udp_banned = state.udp_blacklist.lock().unwrap().clone();
    let (id, session, local_port) = circuit::open(
        app.clone(),
        state.registry.clone(),
        &sim_ip,
        sim_port,
        Some(circuit::EngineInit {
            agent_id: agent_id.clone(),
            session_uuid: session_uuid.clone(),
            sim_ip: sim_ip.clone(),
            sim_port,
            circuit_code,
            caps: caps_map.clone(),
            closed_chats,
            im_memory,
            udp_banned,
        }),
    )
    .await?;
    state.sessions.lock().unwrap().insert(id.clone(), session.clone());
    *state.active_session.lock().unwrap() = Some(id.clone());

    session.start_handshake(&agent_id, &session_uuid, circuit_code).await;

    // Start the EventQueue long-poll if we know the region's cap. It's stored as the
    // replaceable EQ task so a later region cross can swap it out.
    let eq_url = gs(&params, "eventQueueCapUrl");
    let cap_count = params.get("caps").and_then(|v| v.as_object()).map(|m| m.len()).unwrap_or(0);
    crate::dlog!(
        "session start: sim={}:{} caps={} eventQueue={}",
        sim_ip,
        sim_port,
        cap_count,
        if eq_url.is_empty() { "MISSING" } else { "starting" }
    );
    if !eq_url.is_empty() {
        crate::bridge::eventqueue::start(
            app.clone(),
            session.clone(),
            state.ua.clone(),
            eq_url,
            session_uuid.clone(),
        );
    }

    if let Some(connected) = params.get("connected") {
        let mut connected = connected.clone();
        if let Some(p) = session.last_position() {
            if let Some(obj) = connected.as_object_mut() {
                obj.insert(
                    "position".into(),
                    json!({ "x": p[0], "y": p[1], "z": p[2] }),
                );
            }
        }
        let _ = app.emit("minibee-viewer://connected", connected);
    }

    // Raise (or clear) the degraded-features banner based on the caps the
    // session is actually running with. An empty set means the seed-cap fetch
    // failed and the login only *looks* clean - exactly the silent cascade this
    // banner exists to surface.
    crate::bridge::caps::emit_caps_status(&app, Some(&caps_map), "connect");

    // The session holds the region's seed for an event queue that goes away.
    // A login that came without any capabilities has it asked again at once:
    // a region can be slow to hand them out, and a session without them
    // gets no teleport's answer.
    if let Some((seed_url, seed_ip)) = login_seed {
        if caps_map.is_empty() {
            session.refresh_caps(&app, seed_url, seed_ip);
        } else {
            session.note_seed(&seed_url, &seed_ip);
        }
    }

    // Request 360-degree interest at connect; we have no camera frustum to aim.
    let boot_state = state.inner().clone();
    let boot_session = session.clone();
    tokio::spawn(async move {
        crate::bridge::caps::interest_list_360(&boot_state, &boot_session).await;
    });

    Ok(json!({ "sessionId": id, "localPort": local_port, "sim": format!("{}:{}", sim_ip, sim_port) }))
}

