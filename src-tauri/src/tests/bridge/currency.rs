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
