use super::*;
use serde_json::json;

// These assert the exact JSON the interface used to receive from the old
// `json!` literals. If a field is renamed or its casing slips, the wire
// shape changed and something on the other side just went blind.

#[test]
fn net_rate_serialises_to_the_documented_shape() {
    let v = payload(NetRate {
        in_bps: 1500,
        out_bps: 300,
        label: "down 1.5 KB/s".into(),
        level: 0.25,
        in_total: 120_000_000,
        out_total: 8_000_000,
        totals_label: "down 114.4 MB".into(),
        totals_label_key: "topbar.trafficTotals".into(),
        totals_label_args: json!({ "down": "114.4 MB" }),
    });
    assert_eq!(
        v,
        json!({
            "inBps": 1500, "outBps": 300, "label": "down 1.5 KB/s", "level": 0.25,
            "inTotal": 120_000_000, "outTotal": 8_000_000,
            "totalsLabel": "down 114.4 MB",
            "totalsLabelKey": "topbar.trafficTotals",
            "totalsLabelArgs": { "down": "114.4 MB" },
        })
    );
}

#[test]
fn sit_state_serialises_to_the_documented_shape() {
    let seated = payload(SitState { sitting: true, object_id: "abc".into(), error: None });
    assert_eq!(seated, json!({ "sitting": true, "objectId": "abc" }));
    assert_eq!(SitState::standing(), json!({ "sitting": false, "objectId": "" }));
}

#[test]
fn sit_state_carries_a_refusal_reason_only_when_there_is_one() {
    // A refused sit adds the field; the ordinary updates above must not,
    // or every stand would look like a failure to the interface.
    let refused = payload(SitState {
        sitting: false,
        object_id: String::new(),
        error: Some("Could not sit there.".into()),
    });
    assert_eq!(
        refused,
        json!({ "sitting": false, "objectId": "", "error": "Could not sit there." })
    );
}
