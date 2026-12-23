//! HTTP consumers for the region capabilities. The seed-cap fetch itself lives
//! in login.rs; here we lean on the SSRF-guarded `proxy::exchange` and `codec::llsd`.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, State};

use crate::bridge::proxy;
use crate::bridge::state::AppState;
use crate::codec;
use crate::uitext::{ui_err, UiText};

type Cmd = Result<Value, String>;

/// The rejection every capability command gives without a live session.
fn no_active_session() -> String {
    ui_err("err.noActiveSession", json!({}))
}

/// The AgentProfile cap is missing: no extended profile, no notes save.
fn agent_profile_cap_unavailable() -> String {
    ui_err("err.agentProfileCapUnavailable", json!({}))
}

/// Capability URLs want a trailing slash before any query string or sub-path.
pub(crate) fn cap_endpoint(url: &str) -> String {
    let t = url.trim();
    if t.is_empty() || t.ends_with('/') {
        t.to_string()
    } else {
        format!("{t}/")
    }
}

fn field<'a>(row: &'a Value, key: &str) -> &'a str {
    row.get(key).and_then(|v| v.as_str()).unwrap_or("").trim()
}

/// Is `is_display_name_default` truthy? Depending on the sim, the cap sends it
/// as either a JSON bool or a 0/1 integer, so we accept both forms.
fn is_display_name_default(row: &Value) -> bool {
    match row.get("is_display_name_default") {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64().map(|i| i != 0).unwrap_or(false),
        Some(Value::String(s)) => s == "1" || s.eq_ignore_ascii_case("true"),
        _ => false,
    }
}

/// Break a GetDisplayNames agent row into `(display, username, label)`.
/// `display` is the non-default display name (empty when the resident never set
/// one), `username` is the login/legacy name, and `label` is the single string
/// we'd rather show (display if set, else username). The UI pairs display and
/// username to render "Display Name (username)"; the session name cache uses `label`.
pub(crate) fn name_parts(row: &Value) -> (String, String, String) {
    let first = {
        let f = field(row, "legacy_first_name");
        if f.is_empty() { field(row, "legacyFirstName") } else { f }
    };
    let last = {
        let l = field(row, "legacy_last_name");
        if l.is_empty() { field(row, "legacyLastName") } else { l }
    };
    let mut user = {
        let u = field(row, "username");
        if u.is_empty() { field(row, "user_name") } else { u }
    }
    .to_string();
    if user.is_empty() {
        user = if last.is_empty() || last.eq_ignore_ascii_case("Resident") {
            first.to_string()
        } else {
            format!("{first} {last}")
        };
    }
    let is_default = is_display_name_default(row);
    let display_raw = field(row, "display_name");
    let display = if !is_default && !display_raw.is_empty() {
        display_raw.to_string()
    } else {
        String::new()
    };
    let label = if display.is_empty() { user.clone() } else { display.clone() };
    (display, user, label)
}

/// The names one GetDisplayNames answer gives, a row for each as the page
/// takes them. An answer that is no success gives none, whatever it carries.
fn named_rows(status: u16, parsed: &Value) -> Vec<Value> {
    if !(200..300).contains(&status) {
        return Vec::new();
    }
    let agents = parsed.get("agents").and_then(|v| v.as_array());
    agents
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let id = row.get("id").or_else(|| row.get("agent_id")).and_then(|v| v.as_str()).unwrap_or("");
            let (display, user, label) = name_parts(row);
            (!id.is_empty() && !label.is_empty())
                .then(|| json!({ "id": id, "name": label, "displayName": display, "userName": user }))
        })
        .collect()
}

/// The ids asked about that no row names - listed as unknown, left out, or
/// part of a request that failed - in the order asked. The null id is nobody.
fn ids_without_a_name(ids: &[String], rows: &[Value]) -> Vec<String> {
    let named: std::collections::HashSet<String> = rows.iter().map(|r| field(r, "id").to_ascii_lowercase()).collect();
    ids.iter()
        .filter(|id| !crate::bridge::inventory::is_zero_uuid(id) && !named.contains(&id.to_ascii_lowercase()))
        .cloned()
        .collect()
}

/// Resolve agent display names through the GetDisplayNames cap and feed the
/// engine name cache (emits `names-updated`). Falls back to UDP when the cap is
/// missing, and for every id it gave no name for.
pub(crate) async fn resolve_display_names(
    app: &AppHandle,
    state: &Arc<AppState>,
    session: &Arc<crate::bridge::circuit::Session>,
    ids: &[String],
) -> Result<(), String> {
    if ids.is_empty() {
        return Ok(());
    }
    let cap = match session.cap("GetDisplayNames") {
        Some(u) => u,
        None => {
            session.request_uuid_names(ids).await;
            return Ok(());
        }
    };
    let base = cap_endpoint(&cap);
    let agent_session = session.agent_ids().map(|(_, s)| s).unwrap_or_default();
    let headers: Vec<(String, String)> = if agent_session.is_empty() {
        Vec::new()
    } else {
        vec![("X-SecondLife-Session-ID".to_string(), agent_session)]
    };

    let mut rich: Vec<Value> = Vec::new();
    for chunk in ids.chunks(40) {
        let query = chunk
            .iter()
            .map(|id| format!("ids={}", urlencoding::encode(id)))
            .collect::<Vec<_>>()
            .join("&");
        let sep = if base.contains('?') { "&" } else { "?" };
        let url = format!("{base}{sep}{query}");
        let (pin, _) = proxy::simhost_pin(&url, "").await;
        match proxy::exchange(
            &state.ua,
            "GET",
            &url,
            "",
            "application/llsd+xml",
            &headers,
            pin,
            Duration::from_secs(30),
            true,
        )
        .await
        {
            Ok(ex) => {
                let parsed = codec::llsd::parse(&ex.body, &ex.content_type).unwrap_or(Value::Null);
                let rows = named_rows(ex.status, &parsed);
                if rows.is_empty() {
                    crate::dlog!("GetDisplayNames: HTTP {} named nobody of {}", ex.status, chunk.len());
                }
                rich.extend(rows);
            }
            Err(e) => crate::dlog!("GetDisplayNames: chunk HTTP error, falling back to UDP: {}", e),
        }
    }
    let resolved: Vec<(String, String)> =
        rich.iter().map(|r| (field(r, "id").to_string(), field(r, "name").to_string())).collect();
    // The old lookup answers with a legacy name, which would take the place of
    // a display name held: it is for the ids nothing at all is known of.
    let unnamed = session.filter_names_needed(ids_without_a_name(ids, &rich));

    let sample: String = rich
        .iter()
        .take(3)
        .map(|r| {
            format!(
                "d='{}' u='{}'",
                r.get("displayName").and_then(|v| v.as_str()).unwrap_or(""),
                r.get("userName").and_then(|v| v.as_str()).unwrap_or("")
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    let changed = session.merge_names(&resolved);
    // Radar range reports held for one of these names (see
    // session::radar_range_reports) go out now, as chat lines.
    for line in session.take_radar_lines() {
        session.emit_live(app, "chat", line);
    }
    if !changed.is_empty() {
        let changed_ids: std::collections::HashSet<String> = changed
            .iter()
            .filter_map(|c| c.get("id").and_then(|v| v.as_str()).map(|s| s.to_string()))
            .collect();
        let names_out: Vec<Value> = rich
            .into_iter()
            .filter(|r| r.get("id").and_then(|v| v.as_str()).map_or(false, |id| changed_ids.contains(id)))
            .collect();
        if !names_out.is_empty() {
            let _ = app.emit("minibee-viewer://names-updated", json!({ "names": names_out }));
        }
    }
    if !unnamed.is_empty() {
        session.request_uuid_names(&unnamed).await;
    }
    crate::dlog!(
        "GetDisplayNames: requested={} resolved={} fellBackToUdp={} sample=[{}]",
        ids.len(),
        resolved.len(),
        unnamed.len(),
        sample
    );
    Ok(())
}

#[tauri::command]
pub async fn sl_resolve_display_names(app: AppHandle, state: State<'_, Arc<AppState>>, ids: Vec<String>) -> Cmd {
    let session = state.active().ok_or_else(no_active_session)?;
    resolve_display_names(&app, state.inner(), &session, &ids).await?;
    Ok(json!({ "ok": true, "requested": ids.len() }))
}

fn xml_text(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Read-only summary of a parcel's (or the region's, local_id <= 0)
/// environment through the ExtEnvironment cap.
#[tauri::command]
pub async fn sl_parcel_environment(state: State<'_, Arc<AppState>>, local_id: i64) -> Cmd {
    let session = state.active().ok_or_else(no_active_session)?;
    let cap = session
        .cap("ExtEnvironment")
        .ok_or_else(|| ui_err("err.environmentCapUnavailable", json!({})))?;
    let url = if local_id > 0 {
        format!("{}?parcelid={}", cap.trim_end_matches('/'), local_id)
    } else {
        cap
    };
    let (pin, _) = proxy::simhost_pin(&url, "").await;
    let ex = proxy::exchange(&state.ua, "GET", &url, "", "application/llsd+xml", &[], pin, Duration::from_secs(30), true).await?;
    if !(200..300).contains(&ex.status) {
        return Err(ui_err("err.environmentFetchFailedHttp", json!({ "status": ex.status })));
    }
    let parsed = codec::llsd::parse(&ex.body, &ex.content_type).unwrap_or(Value::Null);
    let env = parsed.get("environment").cloned().unwrap_or(Value::Null);
    let day_name = env
        .get("day_names")
        .and_then(|v| match v {
            Value::String(s) => Some(s.clone()),
            Value::Array(a) => a.iter().filter_map(|x| x.as_str()).find(|s| !s.is_empty()).map(String::from),
            _ => None,
        })
        .or_else(|| env.get("day_cycle").and_then(|d| d.get("name")).and_then(|v| v.as_str()).map(String::from))
        .unwrap_or_default();
    Ok(json!({
        "ok": true,
        // Absent means "uses the region default" per the cap's contract.
        "isDefault": env.get("is_default").and_then(|v| v.as_bool()).unwrap_or(true),
        "dayName": day_name,
        "dayLength": env.get("day_length").and_then(|v| v.as_i64()).unwrap_or(-1),
        "dayOffset": env.get("day_offset").and_then(|v| v.as_i64()).unwrap_or(-1),
        "trackAltitudes": env.get("track_altitudes").cloned().unwrap_or(json!([])),
        "envVersion": env.get("env_version").and_then(|v| v.as_i64()).unwrap_or(-2),
    }))
}

/// Resolve experience names for the Experiences tab through GetExperienceInfo.
/// Returns `{ names: { id: name } }`; unknown ids are simply absent.
#[tauri::command]
pub async fn sl_experience_names(state: State<'_, Arc<AppState>>, ids: Vec<String>) -> Cmd {
    let session = state.active().ok_or_else(no_active_session)?;
    let cap = session
        .cap("GetExperienceInfo")
        .ok_or_else(|| ui_err("err.experienceCapUnavailable", json!({})))?;
    let mut names = serde_json::Map::new();
    for chunk in ids.chunks(20) {
        let query = chunk
            .iter()
            .filter(|id| !id.is_empty())
            .map(|id| format!("public_id={}", urlencoding::encode(id)))
            .collect::<Vec<_>>()
            .join("&");
        if query.is_empty() {
            continue;
        }
        // The by-id lookup lives under the cap's `id/` sub-path; the bare cap
        // does not answer public_id queries.
        let url = format!("{}id/?page_size=20&{}", cap_endpoint(&cap), query);
        let (pin, _) = proxy::simhost_pin(&url, "").await;
        let ex = match proxy::exchange(&state.ua, "GET", &url, "", "application/llsd+xml", &[], pin, Duration::from_secs(30), true).await {
            Ok(e) if (200..300).contains(&e.status) => e,
            _ => continue,
        };
        let parsed = codec::llsd::parse(&ex.body, &ex.content_type).unwrap_or(Value::Null);
        if let Some(rows) = parsed.get("experience_keys").and_then(|v| v.as_array()) {
            for row in rows {
                let id = row.get("public_id").and_then(|v| v.as_str()).unwrap_or("");
                let name = row.get("name").and_then(|v| v.as_str()).unwrap_or("");
                if !id.is_empty() && !name.is_empty() {
                    names.insert(id.to_string(), json!(name));
                }
            }
        }
    }
    Ok(json!({ "ok": true, "names": names }))
}

/// Minimal LLSD-XML writer for the values a parcel save needs.
///
/// Only the shapes the ParcelPropertiesUpdate body actually uses. LLSD has no
/// unsigned 32-bit type, so a U32 travels as a 4-byte big-endian binary blob -
/// that is the only representation it has, and a sim reading
/// `parcel_flags` as anything else would misread every option on the parcel.
pub(crate) mod llsd_xml {
    use base64::engine::general_purpose::STANDARD as B64;
    use base64::Engine;

    pub fn string(v: &str) -> String {
        format!("<string>{}</string>", super::xml_text(v))
    }
    pub fn integer(v: i64) -> String {
        format!("<integer>{v}</integer>")
    }
    pub fn real(v: f64) -> String {
        // Non-finite values have no LLSD spelling; 0 is the safe stand-in.
        let n = if v.is_finite() { v } else { 0.0 };
        format!("<real>{n}</real>")
    }
    pub fn boolean(v: bool) -> String {
        format!("<boolean>{}</boolean>", if v { 1 } else { 0 })
    }
    pub fn uuid(v: &str) -> String {
        let id = v.trim();
        let id = if id.is_empty() { "00000000-0000-0000-0000-000000000000" } else { id };
        format!("<uuid>{}</uuid>", super::xml_text(id))
    }
    /// A U32 as LLSD carries one: 4 bytes, network order, base64.
    pub fn u32_binary(v: u32) -> String {
        format!(
            "<binary encoding=\"base64\">{}</binary>",
            B64.encode(v.to_be_bytes())
        )
    }
    pub fn vector3(v: [f64; 3]) -> String {
        format!("<array>{}{}{}</array>", real(v[0]), real(v[1]), real(v[2]))
    }
    /// Wrap `<key>value</key>` pairs into a complete LLSD document.
    pub fn map(pairs: &[(&str, String)]) -> String {
        let body: String = pairs
            .iter()
            .map(|(k, v)| format!("<key>{}</key>{}", super::xml_text(k), v))
            .collect();
        format!("<?xml version=\"1.0\"?><llsd><map>{body}</map></llsd>")
    }
}

/// Build the ParcelPropertiesUpdate capability body.
///
/// This mirrors `LLParcel::packMessage(LLSD&)` key for key, and it has to: the
/// capability replaces the parcel wholesale, so anything omitted or defaulted
/// here is a setting quietly wiped off the land. Everything is taken from the
/// parcel the sim last sent us (`p`), with the form's edits already folded in
/// by the caller - the same baseline discipline the UDP path uses.
///
/// `message_flags` is 0x01, which is what the sim expects here.
pub(crate) fn parcel_update_body(p: &Value, folded_flags: u32, landing: [f64; 3], look_at: [f64; 3]) -> String {
    let s = |k: &str| p.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let i = |k: &str| p.get(k).and_then(|v| v.as_i64()).unwrap_or(0);
    let f = |k: &str| p.get(k).and_then(|v| v.as_f64()).unwrap_or(0.0);
    let b = |k: &str| p.get(k).and_then(|v| v.as_bool()).unwrap_or(false);
    // The avatar visibility/sound trio defaults to allowed when absent.
    let b_allowed = |k: &str| p.get(k).and_then(|v| v.as_bool()).unwrap_or(true);

    llsd_xml::map(&[
        ("flags", llsd_xml::u32_binary(0x01)),
        ("local_id", llsd_xml::integer(i("localId"))),
        ("parcel_flags", llsd_xml::u32_binary(folded_flags)),
        ("sale_price", llsd_xml::integer(i("salePrice"))),
        ("name", llsd_xml::string(&s("name"))),
        ("description", llsd_xml::string(&s("desc"))),
        ("music_url", llsd_xml::string(&s("musicUrl"))),
        ("media_url", llsd_xml::string(&s("mediaUrl"))),
        ("media_desc", llsd_xml::string(&s("mediaDesc"))),
        ("media_type", llsd_xml::string(&s("mediaType"))),
        ("media_width", llsd_xml::integer(i("mediaWidth"))),
        ("media_height", llsd_xml::integer(i("mediaHeight"))),
        ("auto_scale", llsd_xml::integer(i("mediaAutoScale"))),
        ("media_loop", llsd_xml::integer(i("mediaLoop"))),
        ("media_current_url", llsd_xml::string(&s("mediaCurrentUrl"))),
        // Obsolete, but the sim still expects both keys in the body.
        ("obscure_media", llsd_xml::boolean(false)),
        ("obscure_music", llsd_xml::boolean(false)),
        ("media_id", llsd_xml::uuid(&s("mediaId"))),
        ("media_allow_navigate", llsd_xml::boolean(b("mediaAllowNavigate"))),
        ("media_prevent_camera_zoom", llsd_xml::boolean(b("mediaPreventCameraZoom"))),
        ("media_url_timeout", llsd_xml::real(f("mediaUrlTimeout"))),
        ("group_id", llsd_xml::uuid(&s("groupId"))),
        ("pass_price", llsd_xml::integer(i("passPrice"))),
        ("pass_hours", llsd_xml::real(f("passHours"))),
        ("category", llsd_xml::integer(i("category"))),
        ("auth_buyer_id", llsd_xml::uuid(&s("authBuyerId"))),
        ("snapshot_id", llsd_xml::uuid(&s("snapshotId"))),
        ("user_location", llsd_xml::vector3(landing)),
        ("user_look_at", llsd_xml::vector3(look_at)),
        ("landing_type", llsd_xml::integer(i("landingType"))),
        ("see_avs", llsd_xml::boolean(b_allowed("seeAvs"))),
        ("group_av_sounds", llsd_xml::boolean(b_allowed("groupAvSounds"))),
        ("any_av_sounds", llsd_xml::boolean(b_allowed("anyAvSounds"))),
        ("obscure_moap", llsd_xml::boolean(b("obscureMoap"))),
    ])
}

/// Save a parcel through the ParcelPropertiesUpdate capability.
///
/// Preferred over the UDP message because the UDP form physically cannot carry
/// see_avs / the avatar-sound pair / obscure_moap - they exist only in this
/// body. Callers fall back to UDP when a region offers no such capability.
pub(crate) async fn update_parcel_via_cap(
    state: &Arc<AppState>,
    session: &Arc<crate::bridge::circuit::Session>,
    body: &str,
) -> Result<(), String> {
    let cap = session.cap("ParcelPropertiesUpdate").ok_or_else(|| {
        ui_err("err.parcelUpdateCapUnavailable", json!({}))
    })?;
    let (pin, _) = proxy::simhost_pin(&cap, "").await;
    let ex = proxy::exchange(
        &state.ua,
        "POST",
        &cap,
        body,
        "application/llsd+xml",
        &[],
        pin,
        Duration::from_secs(30),
        true,
    )
    .await?;
    if (200..300).contains(&ex.status) {
        crate::dlog!("parcel: saved via ParcelPropertiesUpdate cap (HTTP {})", ex.status);
        Ok(())
    } else {
        crate::dlog!("parcel: cap save REFUSED: HTTP {} body={:.200}", ex.status, ex.body);
        Err(ui_err("err.parcelUpdateRefusedHttp", json!({ "status": ex.status })))
    }
}

/// The LLSD body for a notes save: a single-key map - the cap applies partial
/// updates, so only the field being changed is sent.
pub(crate) fn notes_put_body(notes: &str) -> String {
    format!(
        "<?xml version=\"1.0\"?><llsd><map><key>notes</key><string>{}</string></map></llsd>",
        xml_text(notes)
    )
}

/// Save the private notes about `target_id`: PUT <AgentProfile cap>/<target>
/// with `{"notes": ...}`. This is the only save path Second Life still
/// honours - the AvatarNotesUpdate UDP message is OpenSim-only legacy - and a
/// refused PUT must surface as an error, never as a fake "saved".
pub(crate) async fn save_avatar_notes(
    state: &Arc<AppState>,
    session: &Arc<crate::bridge::circuit::Session>,
    target_id: &str,
    notes: &str,
) -> Result<(), String> {
    let cap = session.cap("AgentProfile").ok_or_else(agent_profile_cap_unavailable)?;
    let url = format!("{}{}", cap_endpoint(&cap), target_id);
    let body = notes_put_body(notes);
    let (pin, _) = proxy::simhost_pin(&url, "").await;
    let ex = proxy::exchange(
        &state.ua,
        "PUT",
        &url,
        &body,
        "application/llsd+xml",
        &[],
        pin,
        Duration::from_secs(30),
        true,
    )
    .await?;
    if (200..300).contains(&ex.status) {
        crate::dlog!("notes: saved for {} via AgentProfile cap (HTTP {})", target_id, ex.status);
        Ok(())
    } else {
        crate::dlog!("notes: save for {} REFUSED: HTTP {} body={:.200}", target_id, ex.status, ex.body);
        Err(ui_err("err.notesUpdateRefusedHttp", json!({ "status": ex.status })))
    }
}

/// What a moderator takes away from, or gives back to, a participant of a
/// group chat: their text, or their voice. The two are separate switches on
/// the grid's side, and a request names one of them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Moderated {
    Text,
    Voice,
}

impl Moderated {
    /// The key the grid knows it by in `mute_info`.
    fn key(self) -> &'static str {
        match self {
            Moderated::Text => "text",
            Moderated::Voice => "voice",
        }
    }
}

/// A participant to moderate: who, which of their two channels, and whether
/// it is being muted (true) or allowed again (false).
pub(crate) type MuteUpdate<'a> = (&'a str, Moderated, bool);

/// Build the LLSD body for a ChatSessionRequest (mirrors `chatSessionBodyXml` in sl-caps.js).
fn chat_session_body(method: &str, session_id: &str, params: &[String], mute: Option<MuteUpdate>) -> String {
    let mut inner = format!("<key>method</key><string>{}</string>", xml_text(method));
    if !session_id.is_empty() {
        inner += &format!("<key>session-id</key><uuid>{}</uuid>", xml_text(session_id));
    }
    if !params.is_empty() {
        let arr: String = params
            .iter()
            .filter(|p| !p.is_empty())
            .map(|p| format!("<uuid>{}</uuid>", xml_text(p)))
            .collect();
        inner += &format!("<key>params</key><array>{arr}</array>");
    } else if let Some((agent, what, muted)) = mute {
        inner += &format!(
            "<key>params</key><map><key>agent_id</key><uuid>{}</uuid><key>mute_info</key><map><key>{}</key><boolean>{}</boolean></map></map>",
            xml_text(agent),
            what.key(),
            if muted { "1" } else { "0" }
        );
    }
    format!("<?xml version=\"1.0\"?><llsd><map>{inner}</map></llsd>")
}

/// Ask the sim for a 360-degree interest list. Returns true when the cap was granted
/// and the POST succeeded.
pub(crate) async fn interest_list_360(state: &Arc<AppState>, session: &Arc<crate::bridge::circuit::Session>) -> bool {
    let url = match session.cap("InterestList") {
        Some(u) => u,
        None => {
            crate::dlog!(
                "InterestList cap NOT GRANTED - object updates stay culled to a camera frustum, \
                 so the nearby list will be incomplete (worst at altitude)"
            );
            return false;
        }
    };
    let body = "<?xml version=\"1.0\"?><llsd><map><key>mode</key><string>360</string></map></llsd>";
    let (pin, _) = proxy::simhost_pin(&url, "").await;
    match proxy::exchange(
        &state.ua,
        "POST",
        &url,
        body,
        "application/llsd+xml",
        &[],
        pin,
        Duration::from_secs(15),
        true,
    )
    .await
    {
        Ok(ex) if (200..300).contains(&ex.status) => {
            crate::dlog!("interest list set to 360 (HTTP {})", ex.status);
            true
        }
        Ok(ex) => {
            crate::dlog!(
                "InterestList POST refused: HTTP {} body={:.200} host={}",
                ex.status,
                ex.body,
                crate::bridge::util::log_host(&url)
            );
            false
        }
        Err(e) => {
            crate::dlog!("InterestList POST failed: {e} host={}", crate::bridge::util::log_host(&url));
            false
        }
    }
}

pub(crate) async fn chat_session_post(
    state: &Arc<AppState>,
    method: &str,
    session_id: &str,
    params: &[String],
    mute: Option<MuteUpdate<'_>>,
) -> Cmd {
    let session = state.active().ok_or_else(no_active_session)?;
    // POST to the bare cap URL. ChatSessionRequest is an opaque, sim-granted key
    // matched by exact path, so a trailing slash misroutes the request.
    let base = session.cap("ChatSessionRequest").ok_or_else(|| {
        ui_err("err.chatSessionCapUnavailable", json!({}))
    })?;
    let agent_session = session.agent_ids().map(|(_, s)| s).unwrap_or_default();
    let headers: Vec<(String, String)> = if agent_session.is_empty() {
        Vec::new()
    } else {
        vec![("X-SecondLife-Session-ID".to_string(), agent_session)]
    };
    let body = chat_session_body(method, session_id, params, mute);
    let (pin, _) = proxy::simhost_pin(&base, "").await;
    let ex = proxy::exchange(&state.ua, "POST", &base, &body, "application/llsd+xml", &headers, pin, Duration::from_secs(30), true).await?;
    Ok(codec::llsd::parse(&ex.body, &ex.content_type).unwrap_or(Value::Null))
}

#[tauri::command]
pub async fn sl_chat_session_accept(state: State<'_, Arc<AppState>>, session_id: String) -> Cmd {
    chat_session_post(state.inner(), "accept invitation", &session_id, &[], None).await
}

#[tauri::command]
pub async fn sl_chat_session_decline(state: State<'_, Arc<AppState>>, session_id: String) -> Cmd {
    chat_session_post(state.inner(), "decline invitation", &session_id, &[], None).await
}

/// Leave a group chat or a conference: IM_SESSION_LEAVE over the circuit,
/// which is how the grid learns a participant is gone (the cap's "decline
/// invitation" only turns down a call). The roster kept for the session goes
/// with it. Whether the chat then stays closed is `sl_set_closed_chats`'
/// business; this only says goodbye.
#[tauri::command]
pub async fn sl_chat_session_leave(state: State<'_, Arc<AppState>>, session_id: String) -> Cmd {
    let (s, agent, sess) = crate::commands::active_ids(&state)?;
    let chat_id = session_id.trim().to_ascii_lowercase();
    // Only a session keyed by an id can be left; anything else has nobody to tell.
    if crate::bridge::session::normalize_closed_chats([chat_id.as_str()]).is_empty() {
        return Ok(json!({ "ok": false }));
    }
    s.forget_chat_roster(&chat_id);
    if let crate::bridge::session::Action::Send { name, blocks, reliable } =
        crate::bridge::session::leave_chat_session(&agent, &sess, &chat_id)
    {
        s.send_encoded(&name, &blocks, reliable).await;
    }
    Ok(json!({ "ok": true }))
}

/// The chat sessions that are to stay closed (the groups whose chat the user
/// closed or muted, which the interface remembers per account, plus the
/// conferences left during this login), told whole on every change; the
/// list a session starts with rides `sl_start_session`. See
/// `SessionState::closed_chats`.
#[tauri::command]
pub async fn sl_set_closed_chats(state: State<'_, Arc<AppState>>, ids: Vec<String>) -> Cmd {
    let closed = crate::bridge::session::normalize_closed_chats(ids);
    let count = closed.len();
    // No live session is not an error: the list rides the next session start.
    if let Some(s) = state.active() {
        s.set_closed_chats(closed);
    }
    Ok(json!({ "ok": true, "count": count }))
}

#[tauri::command]
pub async fn sl_chat_session_start_conference(
    state: State<'_, Arc<AppState>>,
    temp_session_id: String,
    agent_ids: Vec<String>,
) -> Cmd {
    chat_session_post(state.inner(), "start conference", &temp_session_id, &agent_ids, None).await
}

#[tauri::command]
pub async fn sl_chat_session_invite(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    agent_ids: Vec<String>,
) -> Cmd {
    chat_session_post(state.inner(), "invite", &session_id, &agent_ids, None).await
}

/// A moderator's switch over one participant of a group chat: `voice` picks
/// the participant's voice, anything else (or nothing) their text; `muted`
/// takes it away or gives it back. The grid answers with a roster update
/// that carries the new state to everyone's list.
#[tauri::command]
pub async fn sl_chat_session_moderate(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    agent_id: String,
    muted: bool,
    voice: Option<bool>,
) -> Cmd {
    let what = if voice.unwrap_or(false) { Moderated::Voice } else { Moderated::Text };
    chat_session_post(state.inner(), "mute update", &session_id, &[], Some((&agent_id, what, muted))).await
}

/// Whether an object id may be written into a request body: a UUID, and not
/// the nil one. The bodies are assembled as text, so anything else could carry
/// markup of its own into them.
fn object_id_fits_request(id: &str) -> bool {
    crate::bridge::inventory::is_uuid(id) && !crate::bridge::inventory::is_zero_uuid(id)
}

/// Extra detail for one object, gathered only when the user opens the detail view.
#[tauri::command]
pub async fn sl_object_extra(state: State<'_, Arc<AppState>>, object_id: String) -> Cmd {
    let session = state.active().ok_or_else(no_active_session)?;
    if !object_id_fits_request(&object_id) {
        return Err(ui_err("err.noObject", json!({})));
    }
    let mut out = json!({ "ok": true, "id": object_id });

    if let Some(cap) = session.cap("GetObjectCost") {
        let body = format!(
            "<?xml version=\"1.0\"?><llsd><map><key>object_ids</key><array><uuid>{object_id}</uuid></array></map></llsd>"
        );
        let (pin, _) = proxy::simhost_pin(&cap, "").await;
        if let Ok(ex) = proxy::exchange(
            &state.ua, "POST", &cap, &body, "application/llsd+xml", &[], pin,
            Duration::from_secs(20), true,
        )
        .await
        {
            let parsed = codec::llsd::parse(&ex.body, &ex.content_type).unwrap_or(Value::Null);
            if let Some(row) = parsed.get(&object_id).or_else(|| {
                // Some sims echo the id in a different case than we sent.
                parsed.as_object().and_then(|m| {
                    m.iter()
                        .find(|(k, _)| k.eq_ignore_ascii_case(&object_id))
                        .map(|(_, v)| v)
                })
            }) {
                let num = |k: &str| row.get(k).and_then(|v| v.as_f64());
                if let Some(o) = out.as_object_mut() {
                    if let Some(v) = num("linked_set_resource_cost") {
                        o.insert("landImpact".into(), json!(v.round()));
                    }
                    if let Some(v) = num("resource_cost") {
                        o.insert("objectCost".into(), json!(v.round()));
                    }
                    if let Some(v) = num("linked_set_physics_cost") {
                        o.insert("physicsCost".into(), json!((v * 10.0).round() / 10.0));
                    }
                }
            }
        }
    }

    if let Some(cap) = session.cap("ObjectMedia") {
        let body = format!(
            "<?xml version=\"1.0\"?><llsd><map><key>verb</key><string>GET</string><key>object_id</key><uuid>{object_id}</uuid></map></llsd>"
        );
        let (pin, _) = proxy::simhost_pin(&cap, "").await;
        if let Ok(ex) = proxy::exchange(
            &state.ua, "POST", &cap, &body, "application/llsd+xml", &[], pin,
            Duration::from_secs(20), true,
        )
        .await
        {
            let parsed = codec::llsd::parse(&ex.body, &ex.content_type).unwrap_or(Value::Null);
            let mut urls: Vec<String> = Vec::new();
            if let Some(faces) = parsed.get("object_media_data").and_then(|v| v.as_array()) {
                for (face, entry) in faces.iter().enumerate() {
                    for key in ["current_url", "home_url"] {
                        let url = entry.get(key).and_then(|v| v.as_str()).unwrap_or("").trim();
                        if url.is_empty() {
                            continue;
                        }
                        let label = format!("{face}|{url}");
                        if !urls.iter().any(|u| u.ends_with(url)) {
                            urls.push(label);
                        }
                        break;
                    }
                }
            }
            if let Some(o) = out.as_object_mut() {
                o.insert("media".into(), json!(urls));
            }
        }
    }
    Ok(out)
}

/// The body of a RemoteParcelRequest: a place in a region. A landmark knows
/// its region only by id; everything else names it by grid position, which
/// goes out as the region's handle - a 64-bit value, so as LLSD binary (a
/// 32-bit <integer> would overflow). A nil region id is none at all; one that
/// is no id is refused, for the body is assembled as text.
fn remote_parcel_body(grid_x: i64, grid_y: i64, pos: [f64; 3], region_id: Option<&str>) -> Result<String, String> {
    use crate::bridge::inventory::{is_uuid, is_zero_uuid};
    let region = match region_id.map(str::trim).filter(|r| !is_zero_uuid(r)) {
        Some(id) if is_uuid(id) => format!("<key>region_id</key><uuid>{id}</uuid>"),
        Some(_) => return Err(ui_err("err.invalidRegionId", json!({}))),
        None => {
            // A region's corner in metres fills one half of the handle, so a
            // position is held to what fits there.
            let metres = |grid: i64| (grid.clamp(0, 0x00FF_FFFF) as u64) * 256;
            let handle = (metres(grid_x) << 32) | metres(grid_y);
            let handle_b64 = base64::engine::general_purpose::STANDARD.encode(handle.to_be_bytes());
            format!("<key>region_handle</key><binary encoding=\"base64\">{handle_b64}</binary>")
        }
    };
    let [x, y, z] = pos;
    Ok(format!(
        "<?xml version=\"1.0\"?><llsd><map><key>location</key><array><real>{x}</real><real>{y}</real><real>{z}</real></array>{region}</map></llsd>"
    ))
}

/// What the page is told of a RemoteParcelRequest's answer: the parcel at the
/// place, or that none was named. The nil id is no parcel - nothing can be
/// asked about it.
fn remote_parcel_answer(answer: &Value) -> Value {
    use crate::bridge::inventory::{is_uuid, is_zero_uuid};
    match answer.get("parcel_id").and_then(|v| v.as_str()).filter(|id| is_uuid(id) && !is_zero_uuid(id)) {
        Some(parcel_id) => json!({ "ok": true, "parcelId": parcel_id }),
        None => json!({ "ok": false }),
    }
}

/// RemoteParcelRequest: the id of the parcel at a place in a region. What that
/// parcel is called is another question, which the caller asks by the id.
#[tauri::command]
pub async fn sl_remote_parcel(
    state: State<'_, Arc<AppState>>,
    grid_x: i64,
    grid_y: i64,
    x: f64,
    y: f64,
    z: f64,
    region_id: Option<String>,
) -> Cmd {
    let session = state.active().ok_or_else(no_active_session)?;
    let cap = session.cap("RemoteParcelRequest").ok_or_else(|| {
        ui_err("err.remoteParcelCapUnavailable", json!({}))
    })?;
    let body = remote_parcel_body(grid_x, grid_y, [x, y, z], region_id.as_deref())?;
    let (pin, _) = proxy::simhost_pin(&cap, "").await;
    let ex = proxy::exchange(&state.ua, "POST", &cap, &body, "application/llsd+xml", &[], pin, Duration::from_secs(30), true).await?;
    let parsed = codec::llsd::parse(&ex.body, &ex.content_type).unwrap_or(Value::Null);
    Ok(remote_parcel_answer(&parsed))
}

fn cap_str(v: &Value, keys: &[&str]) -> String {
    for k in keys {
        if let Some(s) = v.get(k).and_then(|x| x.as_str()) {
            if !s.is_empty() {
                return s.to_string();
            }
        }
    }
    String::new()
}

/// Fetch a richer avatar profile through the AgentProfile HTTP cap - a superset
/// of the UDP AvatarProperties path. Emits `avatar-profile` with `source: "cap"`.
#[tauri::command]
pub async fn sl_fetch_agent_profile(app: AppHandle, state: State<'_, Arc<AppState>>, avatar_id: String) -> Cmd {
    let session = state.active().ok_or_else(no_active_session)?;
    let cap = match session.cap("AgentProfile") {
        Some(c) => c,
        None => {
            crate::dlog!("AgentProfile: cap NOT present -> extended profile unavailable for {}", avatar_id);
            return Err(agent_profile_cap_unavailable());
        }
    };
    let url = format!("{}{}", cap_endpoint(&cap), avatar_id);
    let (pin, _) = proxy::simhost_pin(&url, "").await;
    let ex = match proxy::exchange(&state.ua, "GET", &url, "", "application/llsd+xml", &[], pin, Duration::from_secs(30), true).await {
        Ok(e) => {
            crate::dlog!("AgentProfile {}: HTTP {} ({} bytes, ct={})", avatar_id, e.status, e.body.len(), e.content_type);
            e
        }
        Err(e) => {
            crate::dlog!("AgentProfile {}: request error: {}", avatar_id, e);
            return Err(e);
        }
    };
    // The cap replies in either JSON or LLSD, so try JSON first and fall back to LLSD-XML.
    let data: Value = serde_json::from_str(&ex.body).unwrap_or_else(|_| codec::llsd::parse(&ex.body, &ex.content_type).unwrap_or(Value::Null));
    if !data.is_object() {
        crate::dlog!("AgentProfile {}: body did not parse to an object", avatar_id);
        return Ok(json!({ "ok": false }));
    }
    let id = {
        let i = cap_str(&data, &["id", "agent_id"]);
        if i.is_empty() { avatar_id.clone() } else { i }
    };
    // A reply about somebody else must not be filed under the requested id -
    // notes especially, where a mixup could later overwrite the wrong person's
    // notes.
    if !id.eq_ignore_ascii_case(avatar_id.trim()) {
        crate::dlog!("AgentProfile {}: reply carries mismatched id {} - discarded", avatar_id, id);
        return Ok(json!({ "ok": false }));
    }
    let about = cap_str(&data, &["sl_about_text", "about_text", "about"]);
    // Log the cap's field names once so we can pin down the exact keys for
    // account status / caption, which vary across the profile cap versions.
    if let Some(obj) = data.as_object() {
        crate::dlog!(
            "AgentProfile {}: keys=[{}] aboutLen={}",
            id,
            obj.keys().cloned().collect::<Vec<_>>().join(","),
            about.len()
        );
    }
    let mut profile = json!({
        "avatarId": id,
        "hideAge": data.get("hide_age").and_then(|v| v.as_bool()).unwrap_or(false),
        // Sent even when empty, because empty is the answer: it means this
        // resident has no display name of their own and the username stands in.
        "displayName": if is_display_name_default(&data) { String::new() } else { cap_str(&data, &["display_name"]) },
        "source": "cap",
    });
    // Whether the resident is online, as far as the grid lets this account
    // know (a friend sharing their status, or anyone the grid will say it
    // about). A reply without the key means unknown, and stays absent here.
    if let Some(online) = data.get("online").and_then(|v| v.as_bool()) {
        profile["online"] = json!(online);
    }
    // Everything else is carried ONLY when the reply actually answered it.
    //
    // `cap_str` cannot tell an absent key from an empty one - both come back as
    // "" - and the profile cache merges an incoming reply over what it already
    // holds. So sending "" for a key this reply simply lacked erases whatever the
    // UDP path already supplied. That is how avatar and group pictures appeared
    // and then vanished a moment later: UDP delivered the image id, then this
    // slower HTTP reply overwrote it with nothing.
    //
    // Account status / caption field names vary between cap versions, so the
    // diagnostic above confirms the real keys; these candidates cover the
    // variants we know of.
    for (key, val) in [
        ("imageId", cap_str(&data, &["sl_image_id", "image_id"])),
        ("flImageId", cap_str(&data, &["fl_image_id"])),
        ("partnerId", cap_str(&data, &["partner_id"])),
        ("about", about.clone()),
        ("flAbout", cap_str(&data, &["fl_about_text", "fl_about"])),
        ("bornOn", cap_str(&data, &["member_since", "born_on"])),
        ("profileUrl", cap_str(&data, &["profile_url"])),
        ("userName", cap_str(&data, &["username", "user_name", "legacy_name"])),
        ("customerType", cap_str(&data, &["customer_type", "account_level", "account_type"])),
        ("caption", cap_str(&data, &["charter_member", "caption", "account_caption"])),
    ] {
        if !val.is_empty() {
            profile[key] = json!(val);
        }
    }
    // Only claim authority over the notes when the cap actually carried them;
    // otherwise the legacy AvatarNotesReply stays the path they arrive on.
    if let Some(n) = data.get("notes").and_then(|v| v.as_str()) {
        profile["notes"] = json!(n);
        session.mark_cap_notes(&id);
    } else {
        crate::dlog!("AgentProfile {}: no notes key - leaving notes to the legacy reply", id);
    }
    let _ = app.emit("minibee-viewer://avatar-profile", profile);
    if let Some(rows) = data.get("groups").and_then(|v| v.as_array()) {
        let groups: Vec<Value> = rows
            .iter()
            .filter_map(|g| {
                let gid = cap_str(g, &["group_id", "id"]);
                let name = cap_str(g, &["group_name", "name"]);
                if gid.is_empty() || name.is_empty() {
                    return None;
                }
                Some(json!({
                    "id": gid,
                    "name": name,
                    "insigniaId": cap_str(g, &["group_insignia", "insignia_id", "group_insignia_id"]),
                    "powers": cap_str(g, &["group_powers", "powers"]),
                    // The cap says whether it's hidden from the profile; assume
                    // visible when it doesn't mention it.
                    "listInProfile": g
                        .get("list_in_profile")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(true),
                }))
            })
            .collect();
        crate::dlog!("AgentProfile {}: {} group(s) from cap", id, groups.len());
        if !groups.is_empty() {
            let _ = app.emit(
                "minibee-viewer://avatar-groups",
                json!({ "avatarId": id, "groups": groups }),
            );
        }
    }
    Ok(json!({ "ok": true }))
}

/// Assess a region's capability health for the degraded-features banner. It's
/// pure (no I/O) so it can be unit-tested; `emit_caps_status` wraps it and does
/// the actual emit. Returns `(ok, title, detail)`, where `ok: true` means healthy
/// (clear the banner) and carries no lines.
///
/// `caps` is `None` when the seed / region cap fetch itself failed - a total
/// failure where nothing works - and `Some(map)` after a successful fetch, where
/// an individual cap may still be missing.
fn assess_caps(caps: Option<&std::collections::HashMap<String, String>>) -> (bool, Option<UiText>, Option<UiText>) {
    let has = |name: &str| caps.map_or(false, |m| m.get(name).map_or(false, |v| !v.trim().is_empty()));
    let cap_count = caps.map_or(0, |m| m.len());

    // Non-fatal caps: losing one degrades a specific feature rather than the whole
    // session, so the banner names it and can tell the user what won't work. Each
    // combination is spelled out in full, so a translation can phrase the list.
    let names_missing = !has("GetDisplayNames");
    let land_missing = !has("RemoteParcelRequest");

    if cap_count == 0 {
        (
            false,
            Some(UiText::new("caps.failedTitle", json!({}))),
            Some(UiText::new("caps.failedDetail", json!({}))),
        )
    } else if !has("EventQueueGet") {
        (
            false,
            Some(UiText::new("caps.noEventQueueTitle", json!({}))),
            Some(UiText::new("caps.noEventQueueDetail", json!({}))),
        )
    } else if names_missing || land_missing {
        let detail = match (names_missing, land_missing) {
            (true, true) => UiText::new("caps.minorNamesAndLand", json!({})),
            (true, false) => UiText::new("caps.minorNames", json!({})),
            _ => UiText::new("caps.minorLand", json!({})),
        };
        (
            false,
            Some(UiText::new("caps.title", json!({}))),
            Some(detail),
        )
    } else {
        (true, None, None)
    }
}

/// Emit a capability-health status to the WebView so it can raise or clear the
/// degraded-features banner. We call this every time a region's caps are
/// (re)established - at login and on every region cross - which keeps the banner a
/// pure function of the latest assessment: a healthy result clears any stale
/// warning left over from an earlier region or a failed session. `title` and
/// `detail` carry their keys beside them (titleKey, detailArgs, ...); a healthy
/// status has both empty.
pub fn emit_caps_status(app: &AppHandle, caps: Option<&std::collections::HashMap<String, String>>, source: &str) {
    emit_assessment(app, caps, assess_caps(caps), source);
}

/// Hand one finished assessment of `caps` to the page.
fn emit_assessment(
    app: &AppHandle,
    caps: Option<&std::collections::HashMap<String, String>>,
    (ok, title, detail): (bool, Option<UiText>, Option<UiText>),
    source: &str,
) {
    let mut status = json!({
        "ok": ok,
        "capCount": caps.map_or(0, |m| m.len()),
        "eventQueue": caps.map_or(false, |m| m.get("EventQueueGet").map_or(false, |v| !v.trim().is_empty())),
        "title": "",
        "detail": "",
        "source": source,
    });
    if let Some(line) = title {
        line.fields(&mut status, "title");
    }
    if let Some(line) = detail {
        line.fields(&mut status, "detail");
    }
    let _ = app.emit("minibee-viewer://caps-status", status);
}

/// What a region's capabilities come to while its event queue does not
/// answer: the same set without the queue.
fn caps_with_the_queue_down(caps: &std::collections::HashMap<String, String>) -> std::collections::HashMap<String, String> {
    let mut left = caps.clone();
    left.remove("EventQueueGet");
    left
}

/// What the banner says of an event queue that does not answer, given the
/// capabilities left without it. A queue that is gone for good reads as a
/// region that never offered one; one that is still asked is said to be, so
/// nobody is sent to log in again over what may mend by itself.
fn assess_queue_down(
    left: &std::collections::HashMap<String, String>,
    asked_on: bool,
) -> (bool, Option<UiText>, Option<UiText>) {
    let (ok, title, detail) = assess_caps(Some(left));
    if !asked_on || left.is_empty() {
        return (ok, title, detail);
    }
    (ok, title, Some(UiText::new("caps.eventQueueDownDetail", json!({}))))
}

/// Tell the page that the region's event queue is down, and whether it is
/// still being asked.
pub fn emit_event_queue_down(app: &AppHandle, caps: &std::collections::HashMap<String, String>, asked_on: bool) {
    let left = caps_with_the_queue_down(caps);
    emit_assessment(app, Some(&left), assess_queue_down(&left, asked_on), "eventqueue");
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::engine::general_purpose::STANDARD as B64;

    #[test]
    fn an_object_id_is_a_uuid_or_refused() {
        assert!(object_id_fits_request("aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"));
        assert!(object_id_fits_request("AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE"));
        for bad in [
            "",
            "not-an-id",
            "00000000-0000-0000-0000-000000000000",
            "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee</uuid><uuid>x",
            "</uuid><key>verb</key><string>x</string>",
        ] {
            assert!(!object_id_fits_request(bad), "{bad}");
        }
    }

    const PLACE: &str = "<?xml version=\"1.0\"?><llsd><map><key>location</key><array><real>12.5</real><real>200</real><real>25</real></array>";

    #[test]
    fn a_place_is_named_by_the_region_id_a_landmark_gives() {
        let body = remote_parcel_body(1000, 1001, [12.5, 200.0, 25.0], Some(" aa000000-0000-0000-0000-000000000001 ")).unwrap();
        assert_eq!(body, format!("{PLACE}<key>region_id</key><uuid>aa000000-0000-0000-0000-000000000001</uuid></map></llsd>"));
        // What the grid reads back is a place and a region id.
        let back = codec::llsd::parse(&body, "application/llsd+xml").unwrap();
        assert_eq!(back["location"], json!([12.5, 200.0, 25.0]));
        assert_eq!(back["region_id"], "aa000000-0000-0000-0000-000000000001");
        assert!(back.get("region_handle").is_none());
    }

    #[test]
    fn a_place_without_a_region_id_is_named_by_the_regions_handle() {
        // Region 1000, 1001: its corner lies at 256000, 256256 metres, the
        // first in the upper half of the handle, most significant byte first.
        let by_handle = format!("{PLACE}<key>region_handle</key><binary encoding=\"base64\">AAPoAAAD6QA=</binary></map></llsd>");
        for none in [None, Some(""), Some("  "), Some("00000000-0000-0000-0000-000000000000")] {
            let body = remote_parcel_body(1000, 1001, [12.5, 200.0, 25.0], none).unwrap();
            assert_eq!(body, by_handle, "{none:?}");
        }
        assert_eq!(
            B64.decode("AAPoAAAD6QA=").unwrap(),
            [0x00, 0x03, 0xE8, 0x00, 0x00, 0x03, 0xE9, 0x00],
            "256000 and 256256 in four bytes each"
        );
    }

    #[test]
    fn a_grid_position_outside_any_grid_is_held_to_its_edges() {
        let handle = |x: i64, y: i64| {
            let body = remote_parcel_body(x, y, [1.0, 2.0, 3.0], None).unwrap();
            let b64 = body.split("<binary encoding=\"base64\">").nth(1).unwrap().split("</binary>").next().unwrap().to_string();
            u64::from_be_bytes(B64.decode(b64).unwrap().try_into().unwrap())
        };
        assert_eq!(handle(-5, -1), 0);
        assert_eq!(handle(0x00FF_FFFF, 1), 0xFFFF_FF00_0000_0100);
        // Past the last region the metres would spill out of their half.
        assert_eq!(handle(0x0100_0000, 0x0100_0000), 0xFFFF_FF00_FFFF_FF00);
        assert_eq!(handle(i64::MAX, i64::MIN), 0xFFFF_FF00_0000_0000);
    }

    #[test]
    fn a_region_id_that_is_no_id_is_refused() {
        for bad in [
            "not-an-id",
            "aa000000-0000-0000-0000-000000000001</uuid><key>x</key><uuid>",
            "aa000000-0000-0000-0000-00000000000",
        ] {
            assert_eq!(
                remote_parcel_body(1000, 1001, [1.0, 2.0, 3.0], Some(bad)),
                Err(ui_err("err.invalidRegionId", json!({}))),
                "{bad}"
            );
        }
    }

    #[test]
    fn a_place_lookup_names_a_parcel_only_by_a_real_id() {
        let named = json!({ "parcel_id": "AA000000-0000-0000-0000-000000000009" });
        assert_eq!(
            remote_parcel_answer(&named),
            json!({ "ok": true, "parcelId": "AA000000-0000-0000-0000-000000000009" })
        );
        for none in [
            json!({ "parcel_id": "00000000-0000-0000-0000-000000000000" }),
            json!({ "parcel_id": "" }),
            json!({ "parcel_id": "not-an-id" }),
            json!({ "parcel_id": 7 }),
            json!({ "parcel": "AA000000-0000-0000-0000-000000000009" }),
            json!({}),
            Value::Null,
        ] {
            assert_eq!(remote_parcel_answer(&none), json!({ "ok": false }), "{none}");
        }
    }

    #[test]
    fn chat_session_body_accept() {
        let b = chat_session_body("accept invitation", "abc", &[], None);
        assert!(b.contains("<string>accept invitation</string>"));
        assert!(b.contains("<uuid>abc</uuid>"));
    }

    #[test]
    fn chat_session_body_conference_params() {
        let b = chat_session_body("start conference", "t1", &["a".into(), "b".into()], None);
        assert!(b.contains("<array><uuid>a</uuid><uuid>b</uuid></array>"));
    }

    #[test]
    fn chat_session_body_mute() {
        let b = chat_session_body("mute update", "s", &[], Some(("agent1", Moderated::Text, true)));
        assert!(b.contains("<key>mute_info</key><map><key>text</key><boolean>1</boolean></map>"));
        assert!(b.contains("<key>agent_id</key><uuid>agent1</uuid>"));
    }

    #[test]
    fn chat_session_body_moderates_voice_apart_from_text() {
        // Voice has a key of its own; muting it says nothing about text.
        let mute = chat_session_body("mute update", "s", &[], Some(("agent1", Moderated::Voice, true)));
        assert!(mute.contains("<key>mute_info</key><map><key>voice</key><boolean>1</boolean></map>"));
        assert!(!mute.contains("<key>text</key>"));
        let allow = chat_session_body("mute update", "s", &[], Some(("agent1", Moderated::Voice, false)));
        assert!(allow.contains("<key>voice</key><boolean>0</boolean>"));
        // What the grid reads back is the shape its moderation handler takes.
        let back = codec::llsd::parse(&mute, "application/llsd+xml").unwrap();
        assert_eq!(back["method"], "mute update");
        assert_eq!(back["params"]["mute_info"]["voice"], true);
    }

    #[test]
    fn label_prefers_display_name() {
        let row = json!({
            "id": "x", "username": "ruth.resident", "display_name": "Ruthie",
            "is_display_name_default": false, "legacy_first_name": "Ruth", "legacy_last_name": "Resident"
        });
        assert_eq!(name_parts(&row).2,"Ruthie");
    }

    #[test]
    fn label_falls_back_to_username_when_default() {
        let row = json!({
            "id": "x", "username": "bob.resident", "display_name": "Bob Resident",
            "is_display_name_default": true, "legacy_first_name": "Bob", "legacy_last_name": "Resident"
        });
        assert_eq!(name_parts(&row).2,"bob.resident");
    }

    #[test]
    fn label_legacy_name_when_no_username() {
        let row = json!({ "id": "x", "legacy_first_name": "Alice", "legacy_last_name": "Wonder", "is_display_name_default": true });
        assert_eq!(name_parts(&row).2,"Alice Wonder");
    }

    /// A full parcel as the sim describes it, for the save round-trip tests.
    fn parcel_fixture() -> Value {
        json!({
            "localId": 42, "salePrice": 1500, "name": "Beach ", "desc": "nice & <cosy>",
            "musicUrl": "http://x/s.mp3", "mediaUrl": "http://x/v.mp4",
            "mediaDesc": "clip", "mediaType": "video/mp4",
            "mediaWidth": 640, "mediaHeight": 480, "mediaAutoScale": 1, "mediaLoop": 1,
            "mediaCurrentUrl": "http://x/now", "mediaId": "aaaaaaaa-0000-0000-0000-000000000001",
            "mediaAllowNavigate": true, "mediaPreventCameraZoom": false, "mediaUrlTimeout": 12.5,
            "groupId": "bbbbbbbb-0000-0000-0000-000000000002", "passPrice": 25, "passHours": 1.5,
            "category": 3, "authBuyerId": "", "snapshotId": "cccccccc-0000-0000-0000-000000000003",
            "landingType": 2,
            "seeAvs": false, "groupAvSounds": false, "anyAvSounds": false, "obscureMoap": true,
        })
    }

    #[test]
    fn parcel_body_carries_every_expected_field() {
        let body = parcel_update_body(&parcel_fixture(), 0x8000_0001, [1.5, 2.5, 3.5], [1.0, 0.0, 0.0]);
        // Every key the ParcelPropertiesUpdate cap accepts, plus the message flags.
        for key in [
            "flags", "local_id", "parcel_flags", "sale_price", "name", "description",
            "music_url", "media_url", "media_desc", "media_type", "media_width",
            "media_height", "auto_scale", "media_loop", "media_current_url",
            "obscure_media", "obscure_music", "media_id", "media_allow_navigate",
            "media_prevent_camera_zoom", "media_url_timeout", "group_id", "pass_price",
            "pass_hours", "category", "auth_buyer_id", "snapshot_id", "user_location",
            "user_look_at", "landing_type", "see_avs", "group_av_sounds", "any_av_sounds",
            "obscure_moap",
        ] {
            assert!(body.contains(&format!("<key>{key}</key>")), "missing key: {key}");
        }
    }

    #[test]
    fn parcel_body_packs_u32_flags_as_network_order_binary() {
        // LLSD has no U32; it travels as 4 big-endian bytes. Getting this
        // wrong would misread every option bit on the parcel.
        let body = parcel_update_body(&parcel_fixture(), 0x8000_0001, [0.0; 3], [0.0; 3]);
        // 0x80000001 -> 80 00 00 01
        assert!(body.contains("<binary encoding=\"base64\">gAAAAQ==</binary>"), "{body}");
        // message flags 0x01 -> 00 00 00 01
        assert!(body.contains("<binary encoding=\"base64\">AAAAAQ==</binary>"), "{body}");
    }

    #[test]
    fn parcel_body_preserves_values_verbatim_and_escapes_xml() {
        let body = parcel_update_body(&parcel_fixture(), 0, [1.5, 2.5, 3.5], [1.0, 0.0, 0.0]);
        // A trailing space in the name must survive untouched.
        assert!(body.contains("<key>name</key><string>Beach </string>"), "{body}");
        // Markup in free text is escaped, never injected.
        assert!(body.contains("nice &amp; &lt;cosy&gt;"), "{body}");
        // Media settings the UI never shows still round-trip.
        assert!(body.contains("<key>media_width</key><integer>640</integer>"));
        assert!(body.contains("<key>media_loop</key><integer>1</integer>"));
        assert!(body.contains("<key>media_url_timeout</key><real>12.5</real>"));
        // An empty UUID becomes the null id, not an empty element.
        assert!(body.contains("<key>auth_buyer_id</key><uuid>00000000-0000-0000-0000-000000000000</uuid>"));
        // The landing vectors keep full precision.
        assert!(body.contains("<key>user_location</key><array><real>1.5</real><real>2.5</real><real>3.5</real></array>"));
    }

    #[test]
    fn parcel_body_defaults_the_avatar_trio_to_allowed_when_absent() {
        // Sims that never sent SeeAVs/AnyAVSounds/GroupAVSounds leave them out;
        // saving must not read that silence as "deny".
        let body = parcel_update_body(&json!({ "localId": 1 }), 0, [0.0; 3], [0.0; 3]);
        assert!(body.contains("<key>see_avs</key><boolean>1</boolean>"), "{body}");
        assert!(body.contains("<key>any_av_sounds</key><boolean>1</boolean>"), "{body}");
        assert!(body.contains("<key>group_av_sounds</key><boolean>1</boolean>"), "{body}");
        // ...while the explicit false from the sim is honoured.
        let off = parcel_update_body(&parcel_fixture(), 0, [0.0; 3], [0.0; 3]);
        assert!(off.contains("<key>see_avs</key><boolean>0</boolean>"), "{off}");
        assert!(off.contains("<key>obscure_moap</key><boolean>1</boolean>"), "{off}");
    }

    #[test]
    fn cap_endpoint_adds_slash() {
        assert_eq!(cap_endpoint("https://x/cap/a"), "https://x/cap/a/");
        assert_eq!(cap_endpoint("https://x/cap/a/"), "https://x/cap/a/");
    }

    #[test]
    fn notes_put_body_is_single_key_and_escaped() {
        let body = notes_put_body("likes <cats> & \"dogs\"");
        assert_eq!(
            body,
            "<?xml version=\"1.0\"?><llsd><map><key>notes</key><string>likes &lt;cats&gt; &amp; \"dogs\"</string></map></llsd>"
        );
        assert!(notes_put_body("").contains("<string></string>"));
        let parsed = crate::codec::llsd::parse(&notes_put_body("hello"), "application/llsd+xml").unwrap();
        assert_eq!(parsed["notes"], "hello");
    }

    #[test]
    fn name_parts_splits_display_and_username() {
        let row = json!({
            "id": "x", "username": "ruth.resident", "display_name": "Ruthie",
            "is_display_name_default": false, "legacy_first_name": "Ruth", "legacy_last_name": "Resident"
        });
        assert_eq!(name_parts(&row), ("Ruthie".into(), "ruth.resident".into(), "Ruthie".into()));
        // A default display name gives no display, so the label falls back to username.
        let row2 = json!({ "id": "y", "username": "bob.resident", "display_name": "Bob Resident", "is_display_name_default": true });
        assert_eq!(name_parts(&row2), (String::new(), "bob.resident".into(), "bob.resident".into()));
    }

    const RUTH: &str = "aaaaaaaa-0000-0000-0000-000000000001";
    const BOB: &str = "aaaaaaaa-0000-0000-0000-000000000002";
    const CAT: &str = "aaaaaaaa-0000-0000-0000-000000000003";
    const DAN: &str = "aaaaaaaa-0000-0000-0000-000000000004";

    fn names_answer() -> Value {
        json!({
            "agents": [
                { "id": RUTH, "username": "ruth.resident", "display_name": "Ruthie", "is_display_name_default": false },
                { "agent_id": BOB, "username": "bob.resident", "display_name": "Bob Resident", "is_display_name_default": true },
            ],
            "bad_ids": [CAT],
        })
    }

    #[test]
    fn a_names_answer_gives_a_row_for_each_name_in_it() {
        assert_eq!(
            named_rows(200, &names_answer()),
            vec![
                json!({ "id": RUTH, "name": "Ruthie", "displayName": "Ruthie", "userName": "ruth.resident" }),
                json!({ "id": BOB, "name": "bob.resident", "displayName": "", "userName": "bob.resident" }),
            ]
        );
        // A row that names nobody, or gives nobody a name, is no row.
        let odd = json!({ "agents": [
            { "username": "nobody.resident" },
            { "id": CAT },
            { "id": CAT, "username": "  " },
            "not a row",
            { "id": RUTH, "username": "ruth.resident" },
        ] });
        assert_eq!(
            named_rows(299, &odd),
            vec![json!({ "id": RUTH, "name": "ruth.resident", "displayName": "", "userName": "ruth.resident" })]
        );
        for no_list in [Value::Null, json!([]), json!("agents"), json!({ "agents": RUTH }), json!({ "bad_ids": [RUTH] })] {
            assert!(named_rows(200, &no_list).is_empty(), "{no_list}");
        }
    }

    #[test]
    fn an_answer_that_is_no_success_names_nobody() {
        for status in [0, 199, 300, 304, 404, 429, 500, 503] {
            assert!(named_rows(status, &names_answer()).is_empty(), "{status}");
        }
    }

    #[test]
    fn every_id_left_without_a_name_is_one_to_ask_the_old_way() {
        let asked = |ids: &[&str]| ids.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let rows = named_rows(200, &names_answer());
        // Listed as unknown, or simply left out of the answer.
        assert_eq!(ids_without_a_name(&asked(&[RUTH, CAT, BOB, DAN]), &rows), asked(&[CAT, DAN]));
        // A request that failed named nobody: all of it is still to ask.
        assert_eq!(ids_without_a_name(&asked(&[RUTH, BOB]), &[]), asked(&[RUTH, BOB]));
        // The case an id is written in makes no other resident of it.
        let shouted = RUTH.to_ascii_uppercase();
        assert!(ids_without_a_name(&asked(&[shouted.as_str()]), &rows).is_empty());
        let loud = named_rows(200, &json!({ "agents": [{ "id": shouted, "username": "ruth.resident" }] }));
        assert!(ids_without_a_name(&asked(&[RUTH]), &loud).is_empty());
        // Nobody is behind the null id, or behind none at all.
        assert_eq!(
            ids_without_a_name(&asked(&["00000000-0000-0000-0000-000000000000", "", CAT]), &rows),
            asked(&[CAT])
        );
    }

    fn caps_from(pairs: &[(&str, &str)]) -> std::collections::HashMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    /// The English of an assessment line, or "" when there is none.
    fn text(line: &Option<UiText>) -> String {
        line.as_ref().map(|l| l.text.clone()).unwrap_or_default()
    }

    fn key(line: &Option<UiText>) -> String {
        line.as_ref().map(|l| l.key.clone()).unwrap_or_default()
    }

    #[test]
    fn assess_no_caps_is_total_failure() {
        let (ok, title, detail) = assess_caps(None);
        assert!(!ok);
        assert_eq!(text(&title), "Region features failed to load");
        assert_eq!(key(&title), "caps.failedTitle");
        assert_eq!(key(&detail), "caps.failedDetail");
        let empty = caps_from(&[]);
        assert_eq!(text(&assess_caps(Some(&empty)).1), "Region features failed to load");
    }

    #[test]
    fn assess_missing_event_queue_warns() {
        let caps = caps_from(&[("GetDisplayNames", "http://x/n"), ("RemoteParcelRequest", "http://x/p")]);
        let (ok, title, detail) = assess_caps(Some(&caps));
        assert!(!ok);
        assert_eq!(text(&title), "Live updates unavailable");
        assert_eq!(key(&title), "caps.noEventQueueTitle");
        assert_eq!(key(&detail), "caps.noEventQueueDetail");
    }

    #[test]
    fn assess_blank_event_queue_url_counts_as_missing() {
        // A cap key that's present but has an empty URL still isn't usable.
        let caps = caps_from(&[("EventQueueGet", "   "), ("GetDisplayNames", "http://x/n"), ("RemoteParcelRequest", "http://x/p")]);
        assert_eq!(text(&assess_caps(Some(&caps)).1), "Live updates unavailable");
    }

    #[test]
    fn assess_minor_missing_is_named() {
        let caps = caps_from(&[("EventQueueGet", "http://x/eq"), ("RemoteParcelRequest", "http://x/p")]);
        let (ok, title, detail) = assess_caps(Some(&caps));
        assert!(!ok);
        assert_eq!(text(&title), "Some region features unavailable");
        assert_eq!(key(&title), "caps.title");
        assert!(text(&detail).contains("resident names"));
        assert!(!text(&detail).contains("land / parcel info"));
        assert_eq!(key(&detail), "caps.minorNames");
        // Each combination has a line of its own, so a translation can phrase it.
        let land_only = caps_from(&[("EventQueueGet", "http://x/eq"), ("GetDisplayNames", "http://x/n")]);
        assert_eq!(key(&assess_caps(Some(&land_only)).2), "caps.minorLand");
        let both = caps_from(&[("EventQueueGet", "http://x/eq")]);
        let (_, _, detail) = assess_caps(Some(&both));
        assert_eq!(key(&detail), "caps.minorNamesAndLand");
        assert!(text(&detail).contains("resident names") && text(&detail).contains("land / parcel info"));
    }

    #[test]
    fn a_queue_that_is_down_reads_as_a_region_without_one() {
        let healthy = caps_from(&[
            ("EventQueueGet", "http://x/eq"),
            ("GetDisplayNames", "http://x/n"),
            ("RemoteParcelRequest", "http://x/p"),
        ]);
        let down = caps_with_the_queue_down(&healthy);
        assert_eq!(down, caps_from(&[("GetDisplayNames", "http://x/n"), ("RemoteParcelRequest", "http://x/p")]));
        let (ok, title, detail) = assess_caps(Some(&down));
        assert!(!ok);
        assert_eq!(key(&title), "caps.noEventQueueTitle");
        assert_eq!(key(&detail), "caps.noEventQueueDetail");
        // What the session holds is left as it was: the queue may answer again.
        assert!(assess_caps(Some(&healthy)).0);
        // Live updates are what is named, whatever else the region lacks.
        let poor = caps_from(&[("EventQueueGet", "http://x/eq"), ("GetDisplayNames", "http://x/n")]);
        assert_eq!(key(&assess_caps(Some(&caps_with_the_queue_down(&poor))).1), "caps.noEventQueueTitle");
        // A queue that is gone for good is that very assessment.
        let (ok, title, detail) = assess_queue_down(&down, false);
        assert!(!ok);
        assert_eq!(key(&title), "caps.noEventQueueTitle");
        assert_eq!(key(&detail), "caps.noEventQueueDetail");
    }

    #[test]
    fn a_queue_still_asked_is_not_said_to_need_a_new_login() {
        let healthy = caps_from(&[
            ("EventQueueGet", "http://x/eq"),
            ("GetDisplayNames", "http://x/n"),
            ("RemoteParcelRequest", "http://x/p"),
        ]);
        let left = caps_with_the_queue_down(&healthy);
        let (ok, title, detail) = assess_queue_down(&left, true);
        assert!(!ok);
        assert_eq!(key(&title), "caps.noEventQueueTitle");
        assert_eq!(key(&detail), "caps.eventQueueDownDetail");
        // The line says that it is asked on, and does not make a new login the
        // only way out, as the line for a queue that is gone does.
        assert!(text(&detail).contains("keeps trying"));
        assert!(!text(&detail).contains("until you relog"));
        assert!(text(&assess_queue_down(&left, false).2).contains("until you relog"));
        // Whatever else the region lacks, the queue is what is named.
        let poor = caps_with_the_queue_down(&caps_from(&[("EventQueueGet", "http://x/eq"), ("GetDisplayNames", "http://x/n")]));
        let (_, title, detail) = assess_queue_down(&poor, true);
        assert_eq!(key(&title), "caps.noEventQueueTitle");
        assert_eq!(key(&detail), "caps.eventQueueDownDetail");
        // A region whose only capability was the queue has none left: that is
        // the total failure, asked on or not.
        let alone = caps_with_the_queue_down(&caps_from(&[("EventQueueGet", "http://x/eq")]));
        let (ok, title, detail) = assess_queue_down(&alone, true);
        assert!(!ok);
        assert_eq!(key(&title), "caps.failedTitle");
        assert_eq!(key(&detail), "caps.failedDetail");
    }

    #[test]
    fn assess_full_caps_is_healthy() {
        let caps = caps_from(&[
            ("EventQueueGet", "http://x/eq"),
            ("GetDisplayNames", "http://x/n"),
            ("RemoteParcelRequest", "http://x/p"),
        ]);
        let (ok, title, detail) = assess_caps(Some(&caps));
        assert!(ok);
        assert!(title.is_none());
        assert!(detail.is_none());
    }
}
