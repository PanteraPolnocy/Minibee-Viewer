//! Buying L$ through the grid's currency helper.
//!
//! The flow is the one the helper expects, two XML-RPC calls against its
//! `currency.php`: `getCurrencyQuote` prices an amount (and hands back a
//! `confirm` token), then `buyCurrency` carries that quote back to make the
//! purchase. The context these calls need - agent id, secure session id, and
//! the helper URL - is captured at login and never taken from the frontend.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Map, Value};
use tauri::State;

use crate::bridge::login::{member_int, member_string, parse_login_response, xmlrpc_call};
use crate::bridge::proxy;
use crate::bridge::state::AppState;
use crate::bridge::util::truthy;
use crate::uitext::{ui_err, UiText};

#[derive(Debug, Clone, Default)]
pub struct CurrencyContext {
    pub agent_id: String,
    pub secure_session_id: String,
    /// Helper base URL ("https://.../helpers/") of the grid logged into.
    pub helper_uri: String,
    /// Whether this session is on a Linden grid (agni/aditi).
    pub linden_grid: bool,
}

/// The per-grid currency helper. Both Linden grids have fixed helpers, and
/// nothing the login reply says can point buying elsewhere.
pub fn helper_uri_for(grid: &str, _login_helper: &str) -> String {
    match grid {
        "aditi" => "https://secondlife.aditi.lindenlab.com/helpers/".into(),
        _ => "https://secondlife.com/helpers/".into(),
    }
}

fn endpoint(helper: &str) -> String {
    match helper {
        "" => String::new(),
        h if h.ends_with('/') => format!("{h}currency.php"),
        h => format!("{h}/currency.php"),
    }
}

/// The parameters both calls share: who is asking, for how much, from which viewer.
fn base_members(state: &AppState, ctx: &CurrencyContext, amount: i64) -> String {
    let vi = |k: &str| state.version.get(k).and_then(|x| x.as_i64()).unwrap_or(0);
    let channel = state.version.get("channel").and_then(|x| x.as_str()).unwrap_or("");
    [
        member_string("agentId", &ctx.agent_id),
        member_string("secureSessionId", &ctx.secure_session_id),
        member_string("language", "en"),
        member_int("currencyBuy", amount),
        member_string("viewerChannel", channel),
        member_int("viewerMajorVersion", vi("major")),
        member_int("viewerMinorVersion", vi("minor")),
        member_int("viewerPatchVersion", vi("patch")),
        // A string on purpose: CI build numbers overflow XML-RPC's 32-bit int.
        member_string("viewerBuildVersion", &vi("build").to_string()),
    ]
    .join("")
}

async fn call(state: &AppState, url: &str, method: &str, members: &str) -> Result<Map<String, Value>, String> {
    let xml = xmlrpc_call(method, members);
    // Same path as the login endpoint: the helper is one of the grid's two
    // fixed hosts, and the guard still checks the address the name resolves to
    // and connects to exactly that one.
    let ex = proxy::exchange(&state.ua, "POST", url, &xml, "text/xml", &[], None, Duration::from_secs(60), true)
        .await
        .map_err(|e| {
            ui_err("err.currencyServiceError", json!({ "error": crate::uitext::plain(&e) }))
        })?;
    if !(200..300).contains(&ex.status) {
        return Err(ui_err("err.currencyServiceHttp", json!({ "status": ex.status })));
    }
    parse_login_response(&ex.body)
}

/// Read a string member the way login does: numbers stringify rather than vanish.
fn str_of(m: &Map<String, Value>, k: &str) -> String {
    match m.get(k) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// Everything a currency command needs up front, or the reply that ends it early.
fn gate(state: &AppState, amount: i64) -> Result<Result<(CurrencyContext, String), Value>, String> {
    gate_in_edition(crate::bridge::platform::play_store_build(), state, amount)
}

/// `gate` for a named edition. The Google Play edition ships without the Buy
/// L$ flow: the interface hides every way in, and the core refuses the quote
/// and the purchase themselves, so nothing that reaches these commands some
/// other way can make one either.
fn gate_in_edition(
    play: bool,
    state: &AppState,
    amount: i64,
) -> Result<Result<(CurrencyContext, String), Value>, String> {
    if play {
        return Err(ui_err("currency.unavailableMessage", json!({})));
    }
    if amount <= 0 {
        return Err(ui_err("err.amountNotPositive", json!({})));
    }
    state.active().ok_or_else(|| ui_err("err.noActiveSession", json!({})))?;
    let ctx = state
        .currency
        .lock()
        .unwrap()
        .clone()
        .ok_or_else(|| ui_err("err.noCurrencySession", json!({})))?;
    let url = endpoint(&ctx.helper_uri);
    if url.is_empty() {
        let mut reply = json!({ "ok": false, "unsupported": true });
        UiText::new("currency.unsupportedOnGrid", json!({}))
            .fields(&mut reply, "error");
        return Ok(Err(reply));
    }
    Ok(Ok((ctx, url)))
}

fn failure(r: &Map<String, Value>) -> Value {
    // A refusal carries errorMessage; a protocol-level fault carries faultString.
    // Either passes through as the server wrote it; only silence gets our words.
    let msg = match str_of(r, "errorMessage") {
        m if m.is_empty() => str_of(r, "faultString"),
        m => m,
    };
    let mut reply = json!({ "ok": false });
    if msg.is_empty() {
        UiText::new("currency.billingUnavailable", json!({}))
            .fields(&mut reply, "error");
    } else {
        reply["error"] = Value::String(msg);
    }
    reply
}

/// Price `amount` L$. Returns the estimate plus the confirm token a purchase
/// must echo; `{ ok: false, unsupported: true }` on grids with no helper.
#[tauri::command]
pub async fn sl_currency_quote(state: State<'_, Arc<AppState>>, amount: i64) -> Result<Value, String> {
    let (ctx, url) = match gate(&state, amount)? {
        Ok(ready) => ready,
        Err(reply) => return Ok(reply),
    };
    let r = call(&state, &url, "getCurrencyQuote", &base_members(&state, &ctx, amount)).await?;
    if !truthy(r.get("success")) {
        return Ok(failure(&r));
    }
    let currency = r.get("currency").cloned().unwrap_or_else(|| json!({}));
    let usd_cents = currency.get("estimatedCost").and_then(|v| v.as_i64());
    let local_cost = currency.get("estimatedLocalCost").and_then(|v| v.as_str()).map(str::to_string);
    // Old-style helpers price in US cents; newer ones send a local-currency string.
    let estimate = match (&local_cost, usd_cents) {
        (Some(l), _) if !l.is_empty() => l.clone(),
        (_, Some(c)) => format!("US$ {:.2}", c as f64 / 100.0),
        _ => String::new(),
    };
    Ok(json!({
        "ok": true,
        // The helper may round or clamp the amount; its figure is the one bought.
        "amount": currency.get("currencyBuy").and_then(|v| v.as_i64()).unwrap_or(amount),
        "estimate": estimate,
        "usdCents": usd_cents,
        "localCost": local_cost,
        "confirm": str_of(&r, "confirm"),
    }))
}

/// Buy `amount` L$, echoing the estimate and confirm token from the quote.
#[tauri::command]
pub async fn sl_currency_buy(
    state: State<'_, Arc<AppState>>,
    amount: i64,
    confirm: String,
    usd_cents: Option<i64>,
    local_cost: Option<String>,
    password: Option<String>,
) -> Result<Value, String> {
    let (ctx, url) = match gate(&state, amount)? {
        Ok(ready) => ready,
        Err(reply) => return Ok(reply),
    };
    let mut members = base_members(&state, &ctx, amount);
    members.push_str(&member_string("confirm", &confirm));
    if let Some(c) = usd_cents {
        members.push_str(&member_int("estimatedCost", c));
    }
    if let Some(l) = local_cost.filter(|l| !l.is_empty()) {
        members.push_str(&member_string("estimatedLocalCost", &l));
    }
    if let Some(p) = password.filter(|p| !p.is_empty()) {
        members.push_str(&member_string("password", &p));
    }
    let r = call(&state, &url, "buyCurrency", &members).await?;
    if !truthy(r.get("success")) {
        return Ok(failure(&r));
    }
    crate::dlog!("currency: bought L${amount}");
    Ok(json!({ "ok": true }))
}

#[cfg(test)]
#[path = "../tests/bridge/currency.rs"]
mod tests;
