use super::*;

#[test]
fn stun_pools_per_grid() {
    assert_eq!(
        stun_servers("agni"),
        vec![
            "stun:stun1.agni.secondlife.io:3478",
            "stun:stun2.agni.secondlife.io:3478",
            "stun:stun3.agni.secondlife.io:3478",
        ]
    );
    assert_eq!(stun_servers("Aditi").len(), 2);
    assert!(stun_servers("").is_empty());
    assert!(stun_servers("my.grid").is_empty(), "unknown grids bring their own STUN");
}

#[test]
fn parcel_channel_follows_the_flags() {
    // No parcel data yet: estate channel.
    assert_eq!(parcel_channel(None), Ok(None));
    // Voice forbidden on the parcel: no session at all.
    let refused = parcel_channel(Some((7, 0))).unwrap_err();
    assert_eq!(crate::uitext::plain(&refused), "Voice is not allowed on this parcel");
    assert_eq!(crate::uitext::UiText::decode(&refused).unwrap().key, "err.voiceNotAllowedOnParcel");
    // Voice allowed, estate-wide channel opted in: estate.
    assert_eq!(parcel_channel(Some((7, PF_ALLOW_VOICE_CHAT | PF_USE_ESTATE_VOICE_CHAN))), Ok(None));
    // Voice allowed, estate channel opted out: the parcel's own channel.
    assert_eq!(parcel_channel(Some((7, PF_ALLOW_VOICE_CHAT))), Ok(Some(7)));
}

#[test]
fn provision_body_carries_offer_and_channel() {
    let body = provision_body("v=0\no=- 1 1 IN IP4 0.0.0.0\n<&>", Some(42));
    assert!(body.contains("<key>type</key><string>offer</string>"));
    assert!(body.contains("&lt;&amp;&gt;"), "SDP is XML-escaped");
    assert!(body.contains("<key>parcel_local_id</key><integer>42</integer>"));
    assert!(body.contains("<key>channel_type</key><string>local</string>"));
    assert!(body.contains("<key>voice_server_type</key><string>webrtc</string>"));
    // Estate-wide channel: no parcel key at all.
    assert!(!provision_body("sdp", None).contains("parcel_local_id"));
}

#[test]
fn adhoc_body_carries_channel_and_credentials() {
    let body = provision_body_adhoc("v=0\nsdp", "sl-channel-42", "s3cret&key");
    assert!(body.contains("<key>channel</key><string>sl-channel-42</string>"));
    assert!(body.contains("<key>credentials</key><string>s3cret&amp;key</string>"));
    assert!(body.contains("<key>channel_type</key><string>multiagent</string>"));
    assert!(body.contains("<key>voice_server_type</key><string>webrtc</string>"));
    assert!(!body.contains("parcel_local_id"));
}

#[test]
fn ice_body_lists_candidates_and_completion() {
    let cands = vec![json!({ "sdpMid": "0", "sdpMLineIndex": 0, "candidate": "candidate:1 1 udp 213 1.2.3.4 4444 typ host" })];
    let body = ice_body("sess-1", &cands, false);
    assert!(body.contains("<key>candidates</key><array><map>"));
    assert!(body.contains("candidate:1 1 udp 213 1.2.3.4 4444 typ host"));
    assert!(body.contains("<key>viewer_session</key><string>sess-1</string>"));
    assert!(!body.contains("completed"));
    // Completion-only marker uses the singular key, like the wire expects.
    let done = ice_body("sess-1", &[], true);
    assert!(done.contains("<key>candidate</key><map><key>completed</key><boolean>1</boolean></map>"));
    assert!(!done.contains("<key>candidates</key>"));
}
