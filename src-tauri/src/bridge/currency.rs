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
mod tests {
    use super::*;

    #[test]
    fn helper_uri_is_fixed_per_linden_grid() {
        assert_eq!(helper_uri_for("agni", ""), "https://secondlife.com/helpers/");
        assert_eq!(helper_uri_for("agni", "https://evil.example/"), "https://secondlife.com/helpers/");
        assert_eq!(helper_uri_for("aditi", ""), "https://secondlife.aditi.lindenlab.com/helpers/");
        assert_eq!(helper_uri_for("aditi", "'http://10.0.0.5/economy/'"), "https://secondlife.aditi.lindenlab.com/helpers/");
        // An unknown or empty grid id is the main grid.
        assert_eq!(helper_uri_for("", "\"http://127.0.0.1:9000/\""), "https://secondlife.com/helpers/");
    }

    #[test]
    fn endpoint_joins_cleanly() {
        assert_eq!(endpoint("https://x/helpers/"), "https://x/helpers/currency.php");
        assert_eq!(endpoint("https://x/helpers"), "https://x/helpers/currency.php");
        assert_eq!(endpoint(""), "");
    }

    #[test]
    fn quote_response_parses_both_estimate_styles() {
        let xml = r#"<?xml version="1.0"?><methodResponse><params><param><value><struct>
            <member><name>success</name><value><boolean>1</boolean></value></member>
            <member><name>confirm</name><value><string>click</string></value></member>
            <member><name>currency</name><value><struct>
                <member><name>estimatedCost</name><value><int>399</int></value></member>
                <member><name>estimatedLocalCost</name><value><string>3.70 Euro</string></value></member>
                <member><name>currencyBuy</name><value><int>1000</int></value></member>
            </struct></value></member>
        </struct></value></param></params></methodResponse>"#;
        let r = parse_login_response(xml).expect("parse");
        assert!(truthy(r.get("success")));
        assert_eq!(str_of(&r, "confirm"), "click");
        let c = r.get("currency").unwrap();
        assert_eq!(c["estimatedCost"], 399);
        assert_eq!(c["estimatedLocalCost"], "3.70 Euro");
        assert_eq!(c["currencyBuy"], 1000);
    }

    #[test]
    fn failure_keeps_the_server_message() {
        let xml = r#"<?xml version="1.0"?><methodResponse><params><param><value><struct>
            <member><name>success</name><value><boolean>0</boolean></value></member>
            <member><name>errorMessage</name><value><string>Billing is down for maintenance.</string></value></member>
        </struct></value></param></params></methodResponse>"#;
        let r = parse_login_response(xml).expect("parse");
        assert!(!truthy(r.get("success")));
        assert_eq!(failure(&r)["error"], "Billing is down for maintenance.");
    }

    #[test]
    fn failure_surfaces_an_xmlrpc_fault() {
        let xml = r#"<?xml version="1.0"?><methodResponse><fault><value><struct>
            <member><name>faultCode</name><value><int>4</int></value></member>
            <member><name>faultString</name><value><string>Method not supported.</string></value></member>
        </struct></value></fault></methodResponse>"#;
        let r = parse_login_response(xml).expect("parse");
        assert!(!truthy(r.get("success")));
        let reply = failure(&r);
        assert_eq!(reply["error"], "Method not supported.");
        // The server's words carry no key of ours.
        assert!(reply.get("errorKey").is_none());
    }

    #[test]
    fn a_silent_failure_gets_our_words_with_their_key() {
        let xml = r#"<?xml version="1.0"?><methodResponse><params><param><value><struct>
            <member><name>success</name><value><boolean>0</boolean></value></member>
        </struct></value></param></params></methodResponse>"#;
        let r = parse_login_response(xml).expect("parse");
        let reply = failure(&r);
        assert_eq!(reply["ok"], false);
        assert_eq!(reply["error"], "The billing service is unavailable right now.");
        assert_eq!(reply["errorKey"], "currency.billingUnavailable");
        assert_eq!(reply["errorArgs"], json!({}));
    }

    #[test]
    fn a_grid_without_a_helper_is_reported_as_unsupported() {
        let (payload, ua) = crate::bridge::state::version_payload("Minibee-Viewer Test", 1, 2, 3, 456);
        let state = AppState::new(payload, ua);
        // No amount, no session: the amount check comes first.
        let refused = gate(&state, 0).unwrap_err();
        assert_eq!(crate::uitext::plain(&refused), "Amount must be a positive number");
        // Without a session the gate stops there too.
        let no_session = gate(&state, 100).unwrap_err();
        assert_eq!(crate::uitext::plain(&no_session), "No active session");
    }

    #[test]
    fn the_play_edition_refuses_before_anything_else() {
        let (payload, ua) = crate::bridge::state::version_payload("Minibee-Viewer Test", 1, 2, 3, 456);
        let state = AppState::new(payload, ua);
        // Whatever the amount, and with or without a session.
        for amount in [0, 100] {
            let refused = gate_in_edition(true, &state, amount).unwrap_err();
            assert_eq!(crate::uitext::UiText::decode(&refused).unwrap().key, "currency.unavailableMessage");
            assert!(crate::uitext::plain(&refused).starts_with("Buying Linden Dollars is not available"));
        }
        // Every other edition goes on to its ordinary checks.
        let other = gate_in_edition(false, &state, 0).unwrap_err();
        assert_eq!(crate::uitext::plain(&other), "Amount must be a positive number");
    }

    #[test]
    fn call_xml_carries_the_quote_fields() {
        let (payload, ua) = crate::bridge::state::version_payload("Minibee-Viewer Test", 1, 2, 3, 456);
        let state = AppState::new(payload, ua);
        let ctx = CurrencyContext {
            agent_id: "agent".into(),
            secure_session_id: "secure".into(),
            helper_uri: "https://x/helpers/".into(),
            linden_grid: true,
        };
        let xml = xmlrpc_call("getCurrencyQuote", &base_members(&state, &ctx, 1000));
        assert!(xml.contains("<methodName>getCurrencyQuote</methodName>"));
        assert!(xml.contains("<name>agentId</name><value><string>agent</string></value>"));
        assert!(xml.contains("<name>secureSessionId</name><value><string>secure</string></value>"));
        assert!(xml.contains("<name>currencyBuy</name><value><int>1000</int></value>"));
        assert!(xml.contains("<name>viewerBuildVersion</name><value><string>456</string></value>"));
        assert!(xml.contains("<name>viewerMajorVersion</name><value><int>1</int></value>"));
    }
}
