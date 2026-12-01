//! Tauri IPC command handlers: bridge helpers plus UDP circuit control.

use std::sync::Arc;
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, State};

use crate::bridge::session::Maturity;
use crate::bridge::state::{viewer_identity_for_product, AppState};
use crate::bridge::util::{normalize_seed_url, normalize_sim_ip, trim_quotes};
use crate::bridge::{circuit, login, map, proxy};
use crate::codec;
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

fn is_eventqueue_poll(payload: &str) -> bool {
    payload.contains("<key>done</key>")
}

#[tauri::command]
pub async fn bridge_proxy(state: State<'_, Arc<AppState>>, params: Value) -> Cmd {
    let method = {
        let m = gs(&params, "method");
        if m.is_empty() { "POST".to_string() } else { m.to_ascii_uppercase() }
    };
    let raw_url = gs(&params, "url");
    if raw_url.is_empty() {
        return Err(ui_err("err.urlRequired", json!({})));
    }
    let url = normalize_seed_url(&raw_url);
    if let Some(reason) = proxy::egress_block_reason(&url) {
        return Err(ui_err("err.proxyTargetRefused", json!({ "reason": reason })));
    }
    let is_post = method == "POST";
    let payload = if is_post { gs(&params, "body") } else { String::new() };
    let content_type = {
        let c = gs(&params, "contentType");
        if c.is_empty() { "application/llsd+xml".to_string() } else { c }
    };
    let session_id = gs(&params, "sessionId");
    let pre_circuit = params.get("preCircuit").and_then(|v| v.as_bool()).unwrap_or(false);
    let explicit_port = params.get("udpListenPort").and_then(|v| v.as_u64()).unwrap_or(0) as u16;
    let sim_ip_param = gs(&params, "simIp");
    let pin_sim_ip = params.get("pinSimIp").map(|v| v != &Value::Bool(false)).unwrap_or(true);
    let agent_session_id = trim_quotes(&gs(&params, "agentSessionId"));
    let parse_llsd = params.get("parseLlsd").and_then(|v| v.as_bool()).unwrap_or(false);
    let timeout_sec = params
        .get("timeoutSec")
        .and_then(|v| v.as_u64())
        .map(|n| n.clamp(10, 95))
        .unwrap_or(45);

    // Pull the UDP listen port and sim IP from the circuit session when we have one.
    let session = if session_id.is_empty() { None } else { state.session(&session_id) };
    let udp_listen_port = if pre_circuit {
        0
    } else if explicit_port > 0 {
        explicit_port
    } else {
        session.as_ref().map(|s| s.local_port).unwrap_or(0)
    };
    let sim_ip = if !sim_ip_param.is_empty() {
        normalize_sim_ip(&json!(sim_ip_param))
    } else {
        session.as_ref().map(|s| s.sim_ip()).unwrap_or_default()
    };

    let mut headers: Vec<(String, String)> = Vec::new();
    if !agent_session_id.is_empty() {
        headers.push(("X-SecondLife-Session-ID".into(), agent_session_id.clone()));
    }
    if udp_listen_port > 0 {
        headers.push(("X-SecondLife-UDP-Listen-Port".into(), udp_listen_port.to_string()));
    }

    let (pin, pinned_ip) = proxy::simhost_pin(&url, if pin_sim_ip { &sim_ip } else { "" }).await;

    // EventQueueGet long-polls are single-flight per (url, agent session).
    // `lane` must outlive `_lane_guard` (the guard borrows lane), so declare it first.
    let lane;
    let _lane_guard;
    if is_eventqueue_poll(&payload) {
        let key = format!("{}|{}", normalize_seed_url(&url), agent_session_id);
        lane = state.eq_lane(&key).await;
        _lane_guard = lane.lock().await;
    }

    let exchange = proxy::exchange(
        &state.ua,
        &method,
        &url,
        &payload,
        &content_type,
        &headers,
        pin,
        Duration::from_secs(timeout_sec),
        true,
    )
    .await?;

    let mut out = json!({
        "status": exchange.status,
        "contentType": exchange.content_type,
        "body": exchange.body,
        "effectiveUrl": exchange.effective_url,
        "redirectCount": exchange.redirect_count,
        "requestBytes": if is_post { payload.len() } else { 0 },
        "responseBytes": exchange.body.len(),
        "udpListenPort": udp_listen_port,
        "simPinnedIp": pinned_ip,
    });
    // Optionally parse the LLSD response body in Rust so the caller (EventQueue,
    // caps) gets structured data without needing a second parse on the JS side.
    if parse_llsd {
        let parsed = codec::llsd::parse(&exchange.body, &exchange.content_type).unwrap_or(Value::Null);
        if let Value::Object(ref mut m) = out {
            m.insert("parsed".into(), parsed);
        }
    }
    Ok(out)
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

/// NUL-terminate a string and base64-encode it for a Variable field.
fn vstr(s: &str) -> Value {
    json!(B64.encode(format!("{s}\0").as_bytes()))
}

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
/// can reach them, and hand them back for the caller to close.
fn detach_all_sessions(state: &AppState) -> Vec<Arc<circuit::Session>> {
    let old: Vec<Arc<circuit::Session>> = state.sessions.lock().unwrap().drain().map(|(_, s)| s).collect();
    *state.active_session.lock().unwrap() = None;
    old
}

/// The active engine circuit together with its (agent_id, session_uuid).
pub(crate) fn active_ids(
    state: &AppState,
) -> Result<(std::sync::Arc<crate::bridge::circuit::Session>, String, String), String> {
    let s = state.active().ok_or_else(no_active_session)?;
    let (a, sess) = s.agent_ids().ok_or_else(session_not_ready)?;
    Ok((s, a, sess))
}

/// Parse a leading `/<channel> message` prefix (channel 0 if there isn't one).
fn parse_chat_channel(msg: &str, default_ch: i64) -> (String, i64) {
    if let Some(after) = msg.strip_prefix('/') {
        let bytes = after.as_bytes();
        let mut idx = if bytes.first() == Some(&b'-') { 1 } else { 0 };
        let start = idx;
        while idx < bytes.len() && bytes[idx].is_ascii_digit() {
            idx += 1;
        }
        if idx > start {
            let ch = after[..idx].parse().unwrap_or(default_ch);
            return (after[idx..].trim_start().to_string(), ch);
        }
    }
    (msg.to_string(), default_ch)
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
    let (text, ch) = parse_chat_channel(&message, channel.unwrap_or(0));
    s.send_encoded(
        "ChatFromViewer",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "ChatData": [{ "Message": vstr(&text), "Type": chat_type.unwrap_or(1), "Channel": ch }],
        }),
        true,
    )
    .await;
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
    // with them: the core keeps count of those (see `chathistory::Threads`).
    let to_resident = crate::bridge::inventory::is_uuid(&to_id) && !crate::bridge::inventory::is_zero_uuid(&to_id);
    if dialog == 0 && !from_group && to_resident {
        s.note_sent_im(&to_id, &text);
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
                "FromAgentName": vstr(""), "Message": vstr(&text), "BinaryBucket": vstr(""),
            }],
        }),
        true,
    )
    .await;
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
    const IDLE_MS: u64 = 700;
    const DEADLINE_MS: u64 = 8_000;
    let wall = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    };
    let started = wall();
    loop {
        tokio::time::sleep(std::time::Duration::from_millis(POLL_MS)).await;
        let now = wall();
        if let Some((rows, last_ms)) = s.dir_search_progress(query_id) {
            if rows > DIR_PAGE || now.saturating_sub(last_ms) >= IDLE_MS {
                break;
            }
        }
        if now.saturating_sub(started) >= DEADLINE_MS {
            break;
        }
    }
    match s.take_dir_search(query_id) {
        Some(d) => (d.rows, d.status),
        None => (Vec::new(), 0),
    }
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

/// Work through every in-range object that still has no properties, a batch at a time.
///
/// Phase 1: ObjectSelect/Deselect batches. Phase 2: RequestObjectPropertiesFamily
/// for anything still unnamed.
///
/// Each press of Load bumps `drain_gen`, so a new drain always replaces any stale one.
fn spawn_props_drain(
    s: Arc<crate::bridge::circuit::Session>,
    agent: String,
    sess: String,
    range: f32,
    drain_gen: u64,
) {
    /// Up to 200 ids per ObjectSelect message.
    const PROPS_PER_MESSAGE: usize = 200;
    /// Breathing room between select batches.
    const PROPS_GAP_MS: u64 = 250;
    /// Retry unanswered rows after this long.
    const PROPS_TIMEOUT_MS: u64 = 30_000;
    /// One family request per object; keep a short gap.
    const FAMILY_GAP_MS: u64 = 60;

    tokio::spawn(async move {
        let mut asked = 0usize;
        loop {
            if s.props_drain_stale(drain_gen) {
                return;
            }
            let ids = s.next_props_batch(range, PROPS_PER_MESSAGE, PROPS_TIMEOUT_MS);
            if ids.is_empty() {
                break;
            }
            asked += ids.len();
            request_object_batch(&s, &agent, &sess, &ids).await;
            tokio::time::sleep(Duration::from_millis(PROPS_GAP_MS)).await;
        }
        loop {
            if s.props_drain_stale(drain_gen) {
                return;
            }
            let uuids = s.next_props_family_batch(range, 8, PROPS_TIMEOUT_MS);
            if uuids.is_empty() {
                break;
            }
            for uuid in uuids {
                if s.props_drain_stale(drain_gen) {
                    return;
                }
                request_object_props(&s, &agent, &sess, &uuid).await;
                tokio::time::sleep(Duration::from_millis(FAMILY_GAP_MS)).await;
            }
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
    // Pressing Load is also the retry: anything the sim never answered about becomes
    // askable again.
    s.allow_props_retry();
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
    s.set_block_state(&agent_id, true);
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
    s.set_block_state(&agent_id, false);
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
            "ParcelData": [{ "SequenceID": -50000, "West": west, "South": south, "East": west + 4.0, "North": south + 4.0, "SnapSelection": false }],
        }),
        true,
    )
    .await;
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
    match s.parcel_snapshot() {
        Some(snap) if snap.local_id == local_id => {}
        _ => return Err(land_data_stale()),
    }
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
    match s.parcel_snapshot() {
        Some(snap) if snap.local_id == local_id => {}
        _ => return Err(land_data_stale()),
    }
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
    local_id: i64,
    return_type: u32,
    owner_ids: Vec<String>,
) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    if local_id <= 0 {
        return Err(no_parcel_selected());
    }
    match s.parcel_snapshot() {
        Some(snap) if snap.local_id == local_id => {}
        _ => return Err(land_data_stale()),
    }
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

/// Set the parcel's autoreturn (minutes; 0 disables).
#[tauri::command]
pub async fn sl_parcel_set_autoreturn(state: State<'_, Arc<AppState>>, local_id: i64, minutes: i64) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    if local_id <= 0 {
        return Err(no_parcel_selected());
    }
    // Autoreturn is a write: never apply it to whichever parcel now owns a
    // LocalID the form captured somewhere else.
    match s.parcel_snapshot() {
        Some(snap) if snap.local_id == local_id => {}
        _ => return Err(land_data_stale()),
    }
    s.send_encoded(
        "ParcelSetOtherCleanTime",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "ParcelData": [{ "LocalID": local_id, "OtherCleanTime": minutes.max(0) }],
        }),
        true,
    )
    .await;
    Ok(json!({ "ok": true }))
}

/// Buy the parcel on the terms the buyer agreed to: `price` and `area` are
/// the ones the question showed.
#[tauri::command]
pub async fn sl_parcel_buy(
    state: State<'_, Arc<AppState>>,
    local_id: i64,
    price: i64,
    area: i64,
) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    let snap = s
        .parcel_snapshot()
        .ok_or_else(no_parcel_data)?;
    if snap.local_id != local_id || local_id <= 0 {
        return Err(land_data_stale());
    }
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
pub async fn sl_parcel_release(state: State<'_, Arc<AppState>>, local_id: i64) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    match s.parcel_snapshot() {
        Some(snap) if snap.local_id == local_id && local_id > 0 => {}
        _ => return Err(land_data_stale()),
    }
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
pub async fn sl_parcel_deed_to_group(state: State<'_, Arc<AppState>>, local_id: i64, group_id: String) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    if group_id.is_empty() || group_id == ZERO_UUID {
        return Err(ui_err("err.noGroupSelected", json!({})));
    }
    match s.parcel_snapshot() {
        Some(snap) if snap.local_id == local_id && local_id > 0 => {}
        _ => return Err(land_data_stale()),
    }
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
    local_id: i64,
    price: i64,
    hours: f64,
) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    let snap = s
        .parcel_snapshot()
        .ok_or_else(no_parcel_data)?;
    if snap.local_id != local_id || local_id <= 0 {
        return Err(land_data_stale());
    }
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
    s.send_encoded(
        "ScriptDialogReply",
        &json!({
            "AgentData": [{ "AgentID": agent, "SessionID": sess }],
            "Data": [{ "ObjectID": object_id, "ChatChannel": chat_channel, "ButtonIndex": button_index, "ButtonLabel": vstr(&button_label) }],
        }),
        true,
    )
    .await;
    Ok(json!({ "ok": true }))
}

/// How long a logout keeps the circuit up for the sim's LogoutReply before
/// tearing it down regardless. Firestorm allows a few seconds as well; inside
/// this window the reliable LogoutRequest still gets its resend if the first
/// datagram was lost.
const LOGOUT_GRACE: Duration = Duration::from_secs(3);

/// Log out: send LogoutRequest, then close the circuit. The circuit leaves the
/// shared state at once (no command or late emit can reach it) and the UI is
/// told `disconnected` right away, exactly as the routed LogoutReply used to
/// do a moment later - the login screen appears as before, and the close guard
/// is released even on a sim that never answers. The socket and tasks go away
/// as soon as the reply lands, or after LOGOUT_GRACE at the latest.
#[tauri::command]
pub async fn sl_logout(app: AppHandle, state: State<'_, Arc<AppState>>) -> Cmd {
    // On an explicit logout, drop the cached reconnect credentials, and make
    // sure a reconnect whose HTTP login is still in flight cannot restore them.
    state.creds.clear();
    *state.currency.lock().unwrap() = None;
    state.logout_gen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let (s, agent, sess) = active_ids(&state)?;
    for other in detach_all_sessions(&state) {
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
    let _ = app.emit("minibee-viewer://disconnected", json!({}));
    tokio::spawn(async move {
        let acked = s.wait_logout_ack(LOGOUT_GRACE).await;
        crate::dlog!("logout: closing circuit (LogoutReply {})", if acked { "received" } else { "not received" });
        s.close();
    });
    Ok(json!({ "ok": true }))
}

// Teleport flags used when accepting a lure.
const TP_VIA_LURE: u32 = 1 << 2;
const TP_VIA_GODLIKE_LURE: u32 = 1 << 8;
const TP_DISABLE_CANCEL: u32 = 1 << 11;

#[tauri::command]
pub async fn sl_accept_teleport_offer(state: State<'_, Arc<AppState>>, lure_id: String, godlike: Option<bool>) -> Cmd {
    let (s, agent, sess) = active_ids(&state)?;
    let flags = if godlike.unwrap_or(false) {
        TP_VIA_LURE | TP_VIA_GODLIKE_LURE | TP_DISABLE_CANCEL
    } else {
        TP_VIA_LURE
    };
    stand_before_teleport(&s, &agent, &sess).await;
    // A lure's destination is the inviter's secret until we arrive; an older
    // trip's recorded target must not label it.
    s.set_tp_target(None);
    s.send_encoded(
        "TeleportLureRequest",
        &json!({ "Info": [{ "AgentID": agent, "SessionID": sess, "LureID": lure_id, "TeleportFlags": flags }] }),
        true,
    )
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
    fn parcel_region_guard_blocks_only_known_mismatches() {
        // Same region (case-insensitive) or unknown on either side: allowed.
        assert!(!parcel_region_mismatch("", ""));
        assert!(!parcel_region_mismatch("", "aaaa"));
        assert!(!parcel_region_mismatch("aaaa", ""));
        assert!(!parcel_region_mismatch("AAAA", "aaaa"));
        // A baseline from another region must be refused - LocalIDs collide.
        assert!(parcel_region_mismatch("aaaa", "bbbb"));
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

/// True when the parcel baseline was captured in a different region than the
/// one the circuit is on now. Unknown ids (either side) don't block: old
/// cached parcels have no regionId, and the guard must not break them.
fn parcel_region_mismatch(baseline_region: &str, current_region: &str) -> bool {
    !baseline_region.is_empty()
        && !current_region.is_empty()
        && !baseline_region.eq_ignore_ascii_case(current_region)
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
    // unrelated parcel that happens to share the id.
    if parcel_region_mismatch(&g("regionId"), &s.region_id()) {
        return Err(ui_err("err.landDataOtherRegion", json!({})));
    }
    // And within a region: the engine's own snapshot is the authority on which
    // parcel we are actually standing on. Walking onto a neighbouring parcel
    // with the form still open would otherwise write this form's values onto
    // whatever parcel the id now belongs to. The access-list save has always
    // checked this; a full parcel save is the one that can lose more.
    if let Some(snap) = s.parcel_snapshot() {
        if snap.local_id != gi("localId") {
            return Err(land_data_stale());
        }
    }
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

/// A session id no circuit in the shared state answers to.
fn unknown_circuit_session() -> String {
    ui_err("err.unknownCircuitSession", json!({}))
}

#[tauri::command]
pub async fn sl_open_circuit(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    sim_ip: String,
    sim_port: u16,
) -> Cmd {
    let ip = normalize_sim_ip(&json!(sim_ip));
    let (id, session, local_port) = circuit::open(app, state.registry.clone(), &ip, sim_port, None).await?;
    state.sessions.lock().unwrap().insert(id.clone(), session);
    Ok(json!({
        "sessionId": id,
        "localPort": local_port,
        "sim": format!("{}:{}", ip, sim_port),
    }))
}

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

    // Whatever circuit ran before - the session a relogin or auto-reconnect is
    // replacing - is finished with. Close it before opening the new one, so
    // its socket, listener and tasks go away instead of piling up, and its
    // watchdog cannot report "connection lost" into the new session ~100 s on.
    let old = detach_all_sessions(&state);
    if !old.is_empty() {
        crate::dlog!("session start: closing {} previous circuit(s)", old.len());
    }
    // A reconnect keeps its conversations on screen (`resumed`, said by the
    // interface, which alone knows it did): what the core knew of them goes
    // on to the new session. A fresh login starts with none.
    let resumed = params.get("resumed").and_then(|v| v.as_bool()).unwrap_or(false);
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

    // Request 360-degree interest at connect; we have no camera frustum to aim.
    let boot_state = state.inner().clone();
    let boot_session = session.clone();
    tokio::spawn(async move {
        crate::bridge::caps::interest_list_360(&boot_state, &boot_session).await;
    });

    Ok(json!({ "sessionId": id, "localPort": local_port, "sim": format!("{}:{}", sim_ip, sim_port) }))
}

#[tauri::command]
pub async fn sl_close_circuit(state: State<'_, Arc<AppState>>, session_id: String) -> Cmd {
    if let Some(s) = state.sessions.lock().unwrap().remove(&session_id) {
        s.close();
    }
    Ok(json!({ "ok": true }))
}

#[tauri::command]
pub async fn sl_retarget(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    sim_ip: String,
    sim_port: u16,
) -> Cmd {
    let ip = normalize_sim_ip(&json!(sim_ip));
    let session = state.session(&session_id).ok_or_else(unknown_circuit_session)?;
    let addr = format!("{}:{}", ip, sim_port)
        .parse()
        .map_err(|_| ui_err("err.invalidSimAddress", json!({})))?;
    session.retarget(addr);
    Ok(json!({
        "ok": true,
        "target": format!("{}:{}", ip, sim_port),
        "localPort": session.local_port,
    }))
}

#[tauri::command]
pub async fn sl_send(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    name: String,
    blocks: Value,
    reliable: Option<bool>,
) -> Cmd {
    let session = state.session(&session_id).ok_or_else(unknown_circuit_session)?;
    let (seq, sent) = session
        .send_message(&state.registry, &name, &blocks, reliable.unwrap_or(false))
        .await
        .ok_or_else(|| ui_err("err.unencodableMessage", json!({ "name": name })))?;
    Ok(json!({ "seq": seq, "bytesSent": sent }))
}

/// Send an already-framed, base64-encoded packet (straight from the frontend codec).
#[tauri::command]
pub async fn sl_send_raw(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    packet: String,
    sim_ip: Option<String>,
    sim_port: Option<u16>,
) -> Cmd {
    let session = state.session(&session_id).ok_or_else(unknown_circuit_session)?;
    let bytes = B64
        .decode(packet.as_bytes())
        .map_err(|_| ui_err("err.invalidBase64Packet", json!({})))?;
    if bytes.is_empty() {
        return Err(ui_err("err.emptyPacket", json!({})));
    }
    // Optional per-send target override, for a teleport handoff to another sim.
    let sent = if let (Some(ip), Some(port)) = (sim_ip, sim_port) {
        let ip = normalize_sim_ip(&json!(ip));
        match format!("{}:{}", ip, port).parse::<std::net::SocketAddr>() {
            Ok(addr) => session.udp.send_to(&bytes, addr).await.unwrap_or(0),
            Err(_) => session.send_bytes(&bytes).await,
        }
    } else {
        session.send_bytes(&bytes).await
    };
    Ok(json!({ "sent": sent > 0, "bytesSent": sent }))
}

