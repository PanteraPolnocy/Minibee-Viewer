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
    let xml = build_login_xml(&p, LOGIN_METHOD);
    assert!(xml.contains("<methodName>login_to_simulator</methodName>"));
    assert!(xml.contains("<name>username</name><value><string>resident</string>"));
    assert!(xml.contains("$1$5f4dcc3b5aa765d61d8327deb882cf99"));
    assert!(xml.contains("<name>agree_to_tos</name><value><boolean>1</boolean>"));
    assert!(xml.contains("<value><string>inventory-root</string></value>"));
    // When start isn't set, it should default to "last".
    assert!(xml.contains("<name>start</name><value><string>last</string>"));
    // Under another method the call is the same but for its name.
    assert_eq!(
        build_login_xml(&p, "login.next"),
        xml.replace("<methodName>login_to_simulator</methodName>", "<methodName>login.next</methodName>")
    );
}

/// A login server's reply, every member a text.
fn reply_xml(members: &[(&str, &str)]) -> String {
    let members: String = members.iter().map(|(name, value)| member_string(name, value)).collect();
    format!(
        "<?xml version=\"1.0\"?><methodResponse><params><param><value><struct>{members}</struct></value></param></params></methodResponse>"
    )
}

/// A reply that hands the login on: where to, by which method, and in which words.
fn handed_on_to(url: &str, method: &str, words: &str) -> Result<(u16, String), String> {
    Ok((200, reply_xml(&[("login", "indeterminate"), ("next_url", url), ("next_method", method), ("message", words)])))
}

fn answered(login: &str) -> Result<(u16, String), String> {
    Ok((200, reply_xml(&[("login", login), ("first_name", "Ann")])))
}

const FIRST_SERVER: &str = "https://login.example/cgi-bin/login.cgi";

/// A login run against stand-in servers: what each of them was asked, what
/// the page was told meanwhile, and how the login ended.
struct LoginRun {
    asked: Vec<(String, String)>,
    told: Vec<String>,
    end: Result<Map<String, Value>, String>,
}

/// Runs a login against servers that give `replies` in turn. The login counts
/// as called off once `ended_after` servers were asked.
async fn run_login(replies: Vec<Result<(u16, String), String>>, ended_after: Option<usize>) -> LoginRun {
    use std::cell::RefCell;
    let replies = RefCell::new(std::collections::VecDeque::from(replies));
    let asked = RefCell::new(Vec::new());
    let told = RefCell::new(Vec::new());
    let end = follow_login(
        FIRST_SERVER,
        &json!({ "first": "Ann", "last": "Lee", "passwd": "secret", "options": ["buddy-list"] }),
        |url: String, xml: String| {
            asked.borrow_mut().push((url, xml));
            let reply = replies.borrow_mut().pop_front().expect("a server left to ask");
            std::future::ready(reply.map(|(status, body)| proxy::ExchangeResult {
                status,
                body,
                content_type: String::new(),
            }))
        },
        |words: &str| told.borrow_mut().push(words.to_string()),
        || ended_after.is_some_and(|servers| asked.borrow().len() >= servers),
    )
    .await;
    LoginRun { asked: asked.into_inner(), told: told.into_inner(), end }
}

fn key_of(err: &str) -> String {
    UiText::decode(err).expect("a keyed error").key
}

#[test]
fn a_reply_hands_a_login_on_only_under_tls_and_a_method_xmlrpc_can_spell() {
    let reply = |pairs: &[(&str, Value)]| -> Map<String, Value> {
        pairs.iter().map(|(key, value)| (key.to_string(), value.clone())).collect()
    };
    let next = |login: Value, url: &str, method: &str| {
        login_handover(&reply(&[("login", login), ("next_url", json!(url)), ("next_method", json!(method))]))
    };
    let to = "https://login2.example/cgi-bin/login.cgi";
    assert_eq!(
        next(json!("indeterminate"), to, "login_to_simulator"),
        Some((to.to_string(), "login_to_simulator".to_string()))
    );
    // Any other answer is the login's own, whatever else it names.
    for login in [json!(true), json!("true"), json!(false), json!("false"), json!(""), json!("Indeterminate"), Value::Null] {
        assert_eq!(next(login.clone(), to, "login_to_simulator"), None, "{login:?}");
    }
    assert_eq!(login_handover(&reply(&[("next_url", json!(to)), ("next_method", json!("login_to_simulator"))])), None);
    // The password is not repeated in the clear, nor sent to no address at all.
    for url in ["http://login2.example/cgi-bin/login.cgi", "", "login2.example/cgi-bin/login.cgi", "ftp://login2.example/", "https://", "//login2.example/"] {
        assert_eq!(next(json!("indeterminate"), url, "login_to_simulator"), None, "{url:?}");
    }
    assert_eq!(
        login_handover(&reply(&[("login", json!("indeterminate")), ("next_method", json!("login_to_simulator"))])),
        None
    );
    assert_eq!(
        login_handover(&reply(&[("login", json!("indeterminate")), ("next_url", json!(7)), ("next_method", json!("login_to_simulator"))])),
        None
    );
    // The address goes on as it was read, not as it was written.
    assert_eq!(
        next(json!("indeterminate"), " HTTPS://Login2.Example/cgi-bin/login.cgi\n", "m"),
        Some((to.to_string(), "m".to_string()))
    );
    // A method is a name of letters, digits and _ . : / - and there has to be one.
    for method in ["login_to_simulator", "auth.login", "a:b/c_9", "L"] {
        assert!(next(json!("indeterminate"), to, method).is_some(), "{method:?}");
    }
    let long = "m".repeat(65);
    for method in ["", " ", "login to", "login<x>", "a&b", "login\n", "\u{142}ogin", long.as_str()] {
        assert_eq!(next(json!("indeterminate"), to, method), None, "{method:?}");
    }
    assert!(next(json!("indeterminate"), to, &"m".repeat(64)).is_some());
    assert_eq!(
        login_handover(&reply(&[("login", json!("indeterminate")), ("next_url", json!(to))])),
        None,
        "no method named"
    );
}

#[test]
fn the_words_of_a_handover_are_the_servers_cut_to_a_few_lines() {
    let said = |message: Value| {
        let mut reply = Map::new();
        reply.insert("message".into(), message);
        handover_words(&reply)
    };
    assert_eq!(said(json!("  Logging you in elsewhere...\n")).as_deref(), Some("Logging you in elsewhere..."));
    assert_eq!(said(json!("")), None);
    assert_eq!(said(json!(" \n ")), None);
    assert_eq!(said(json!(7)), None);
    assert_eq!(handover_words(&Map::new()), None);
    // Cut by letters, never inside one.
    assert_eq!(MAX_HANDOVER_WORDS, 200);
    let long = "\u{17c}".repeat(MAX_HANDOVER_WORDS + 50);
    assert_eq!(said(json!(long)), Some("\u{17c}".repeat(MAX_HANDOVER_WORDS)));
}

#[tokio::test]
async fn a_login_answered_at_once_is_asked_once() {
    for login in ["true", "false"] {
        let run = run_login(vec![answered(login)], None).await;
        assert_eq!(run.asked.len(), 1);
        assert_eq!(run.asked[0].0, FIRST_SERVER);
        assert!(run.asked[0].1.contains("<methodName>login_to_simulator</methodName>"));
        assert!(run.told.is_empty());
        assert_eq!(run.end.unwrap().get("login"), Some(&json!(login)));
    }
}

#[tokio::test]
async fn a_login_handed_on_is_asked_where_and_how_the_grid_says() {
    let run = run_login(
        vec![
            handed_on_to("https://login2.example/cgi-bin/login.cgi", "login.second", "Trying the next server..."),
            handed_on_to("https://login3.example/go", "login_third", ""),
            answered("true"),
        ],
        None,
    )
    .await;
    let asked: Vec<&str> = run.asked.iter().map(|(url, _)| url.as_str()).collect();
    assert_eq!(asked, [FIRST_SERVER, "https://login2.example/cgi-bin/login.cgi", "https://login3.example/go"]);
    // The same login travels on: only the method it is called by changes.
    let first = &run.asked[0].1;
    assert!(first.contains("<methodName>login_to_simulator</methodName>") && first.contains("<name>passwd</name>"));
    assert_eq!(run.asked[1].1, first.replace("<methodName>login_to_simulator</methodName>", "<methodName>login.second</methodName>"));
    assert_eq!(run.asked[2].1, first.replace("<methodName>login_to_simulator</methodName>", "<methodName>login_third</methodName>"));
    // The page hears what a server said of it, and nothing from one that said nothing.
    assert_eq!(run.told, ["Trying the next server..."]);
    let reply = run.end.unwrap();
    assert_eq!(reply.get("login"), Some(&json!("true")));
    assert_eq!(reply.get("first_name"), Some(&json!("Ann")));
}

#[tokio::test]
async fn a_handover_that_cannot_be_followed_is_the_logins_answer() {
    for (url, method) in [
        ("http://login2.example/cgi-bin/login.cgi", "login_to_simulator"),
        ("", "login_to_simulator"),
        ("https://login2.example/cgi-bin/login.cgi", ""),
        ("https://login2.example/cgi-bin/login.cgi", "login<to>"),
    ] {
        let run = run_login(vec![handed_on_to(url, method, "Trying the next server..."), answered("true")], None).await;
        assert_eq!(run.asked.len(), 1, "{url:?} {method:?}: nobody else is asked");
        assert!(run.told.is_empty(), "{url:?} {method:?}: and nothing is said of a handover");
        let reply = run.end.unwrap();
        assert_eq!(reply.get("login"), Some(&json!("indeterminate")));
        // It reads as a login refused, in the server's own words.
        let sorted = classify_login(&reply);
        assert_eq!(sorted["ok"], false);
        assert_eq!(sorted["type"], "error");
        assert_eq!(sorted["message"], "Trying the next server...");
    }
}

#[tokio::test]
async fn a_login_is_handed_on_no_more_often_than_an_exchange_is_redirected() {
    let round = (0..20)
        .map(|n| handed_on_to(&format!("https://login{n}.example/"), "login_to_simulator", "Once more..."))
        .collect();
    let run = run_login(round, None).await;
    assert_eq!(MAX_LOGIN_HANDOVERS, 6);
    assert_eq!(run.asked.len(), 1 + MAX_LOGIN_HANDOVERS);
    assert_eq!(run.asked.last().unwrap().0, "https://login5.example/");
    assert_eq!(run.told.len(), MAX_LOGIN_HANDOVERS, "the last handover is not taken, so not announced");
    assert_eq!(run.end.unwrap().get("login"), Some(&json!("indeterminate")));

    // As many handovers as that are all taken.
    let mut within: Vec<_> = (0..MAX_LOGIN_HANDOVERS)
        .map(|n| handed_on_to(&format!("https://login{n}.example/"), "login_to_simulator", ""))
        .collect();
    within.push(answered("true"));
    let run = run_login(within, None).await;
    assert_eq!(run.asked.len(), 1 + MAX_LOGIN_HANDOVERS);
    assert_eq!(run.end.unwrap().get("login"), Some(&json!("true")));
}

#[tokio::test]
async fn a_login_called_off_is_handed_on_no_further() {
    let servers = || {
        vec![
            handed_on_to("https://login2.example/", "login_to_simulator", "Trying the next server..."),
            handed_on_to("https://login3.example/", "login_to_simulator", "And the next..."),
            answered("true"),
        ]
    };
    // Called off while the first server was asked: the second never is.
    let run = run_login(servers(), Some(1)).await;
    assert_eq!(run.asked.len(), 1);
    assert!(run.told.is_empty(), "and the page hears of no handover");
    assert_eq!(key_of(&run.end.unwrap_err()), "err.loggedOutDuringReconnect");
    // Called off while the second was asked: the third never is.
    let run = run_login(servers(), Some(2)).await;
    assert_eq!(run.asked.len(), 2);
    assert_eq!(run.told, ["Trying the next server..."]);
    assert_eq!(key_of(&run.end.unwrap_err()), "err.loggedOutDuringReconnect");
    // A reply that hands nothing on is its caller's to judge.
    let run = run_login(vec![answered("true")], Some(1)).await;
    assert_eq!(run.end.unwrap().get("login"), Some(&json!("true")));
}

#[tokio::test]
async fn a_server_that_fails_ends_the_login_wherever_it_stands() {
    let on = || handed_on_to("https://login2.example/", "login_to_simulator", "Trying the next server...");
    for at_once in [true, false] {
        let before = || if at_once { Vec::new() } else { vec![on()] };
        let asked = if at_once { 1 } else { 2 };

        let mut servers = before();
        servers.push(Ok((503, String::new())));
        let run = run_login(servers, None).await;
        let err = run.end.unwrap_err();
        assert_eq!(key_of(&err), "err.loginHttpStatus");
        assert_eq!(crate::uitext::plain(&err), "Login HTTP status 503");
        assert_eq!(run.asked.len(), asked);

        for status in [199, 300] {
            let mut servers = before();
            servers.push(Ok((status, reply_xml(&[("login", "true")]))));
            assert_eq!(key_of(&run_login(servers, None).await.end.unwrap_err()), "err.loginHttpStatus", "{status}");
        }
        for status in [200, 299] {
            let mut servers = before();
            servers.push(Ok((status, reply_xml(&[("login", "true")]))));
            assert!(run_login(servers, None).await.end.is_ok(), "{status}");
        }

        let mut servers = before();
        servers.push(Err("no route".to_string()));
        let err = run_login(servers, None).await.end.unwrap_err();
        assert_eq!(key_of(&err), "err.loginHttpError");
        assert_eq!(crate::uitext::plain(&err), "Login HTTP error: no route");

        let mut servers = before();
        servers.push(Ok((200, "<not-xmlrpc".to_string())));
        assert_eq!(key_of(&run_login(servers, None).await.end.unwrap_err()), "err.invalidXmlrpcResponse");
    }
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
