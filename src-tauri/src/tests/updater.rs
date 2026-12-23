use serde_json::json;

use super::{format_check_error, UpdateCheckResponse};

#[test]
fn maps_404_to_prerelease_hint() {
    let msg = format_check_error("HTTP status client error (404 Not Found)");
    assert!(msg.text.contains("pre-release"));
    assert_eq!(msg.key, "updater.feedNotFound");
}

#[test]
fn empty_error_uses_default_message() {
    assert_eq!(format_check_error("").text, "Could not check for updates.");
    let detailed = format_check_error("boom");
    assert_eq!(detailed.text, "Could not check for updates: boom");
    assert_eq!(detailed.args["error"], "boom");
}

#[test]
fn a_failed_check_carries_the_key_beside_the_words() {
    let v = serde_json::to_value(UpdateCheckResponse::error(format_check_error(""))).unwrap();
    assert_eq!(v["status"], "error");
    assert_eq!(v["message"], "Could not check for updates.");
    assert_eq!(v["messageKey"], "updater.checkFailed");
    assert_eq!(v["messageArgs"], json!({}));
}
