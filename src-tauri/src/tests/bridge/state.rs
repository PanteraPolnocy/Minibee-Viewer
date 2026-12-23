use super::*;

#[test]
fn viewer_display_version_formats_build_and_variant() {
    assert_eq!(
        viewer_display_version(0, 8, 3, 12345, "Minibee-Viewer Release"),
        "0.8.3 (12345) Release"
    );
    assert_eq!(
        viewer_display_version(1, 2, 3, 0, "Minibee-Viewer Test"),
        "1.2.3 (0) Test"
    );
}

#[test]
fn viewer_channel_variants() {
    assert_eq!(viewer_channel_variant("Minibee-Viewer", false), "Minibee-Viewer Release");
    assert_eq!(viewer_channel_variant("Minibee-Viewer", true), "Minibee-Viewer Test");
    assert_eq!(viewer_channel_variant("", false), "Minibee-Viewer Release");
}

#[test]
fn version_payload_always_four_part() {
    let (payload, ua) = version_payload("Minibee-Viewer", 1, 2, 3, 0);
    assert_eq!(payload["version"], "1.2.3.0");
    assert_eq!(payload["displayVersion"], "1.2.3 (0) Minibee-Viewer");
    assert_eq!(payload["channel"], "Minibee-Viewer");
    assert_eq!(payload["major"], 1);
    assert_eq!(payload["build"], 0);
    assert_eq!(ua, "SecondLife/1.2.3.0 (Minibee-Viewer; Minibee Viewer)");
}

#[test]
fn secret_store_roundtrips_and_clears() {
    let store = SecretStore::new();
    assert!(store.reveal().is_none());
    assert!(!store.holds_login());
    let payload = json!({ "username": "ann.lee", "password": "s3cr3t!", "grid": "agni" });
    store.stash(&payload);
    assert!(store.holds_login());
    // The stored blob must never contain the raw plaintext password bytes.
    {
        let blob = store.blob.lock().unwrap();
        let enc = blob.as_ref().unwrap();
        let needle = b"s3cr3t!";
        let plaintext_present = enc.windows(needle.len()).any(|w| w == needle);
        assert!(!plaintext_present, "password stored in cleartext");
    }
    assert_eq!(store.reveal().unwrap(), payload);
    store.clear();
    assert!(store.reveal().is_none());
    assert!(!store.holds_login());
}

#[test]
fn version_payload_with_build_metadata() {
    let (payload, ua) = version_payload("Minibee-Viewer", 1, 2, 3, 456);
    assert_eq!(payload["version"], "1.2.3.456");
    assert!(ua.contains("SecondLife/1.2.3.456"));
}
