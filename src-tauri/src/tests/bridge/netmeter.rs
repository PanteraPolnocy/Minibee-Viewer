use super::*;

#[test]
fn totals_accumulate_per_lane_and_overall() {
    let (i0, o0) = totals();
    let (u0, _) = lane_totals(Lane::Udp);
    let (_, h0) = lane_totals(Lane::Http);
    note_in(Lane::Udp, 1500);
    note_out(Lane::Http, 300);
    let (i1, o1) = totals();
    assert!(i1 >= i0 + 1500);
    assert!(o1 >= o0 + 300);
    assert!(lane_totals(Lane::Udp).0 >= u0 + 1500);
    assert!(lane_totals(Lane::Http).1 >= h0 + 300);
    // Other tests add to the counters in parallel, so only the growth
    // is checked - and the line always carries every part.
    let line = totals_line();
    let label = line.text.clone();
    assert_eq!(line.key, "topbar.trafficTotals");
    assert!(label.starts_with("\u{2193} "), "{label}");
    assert!(label.contains("(circuit \u{2193} ") && label.contains(", HTTP \u{2193} "), "{label}");
    assert!(line.args["httpUp"].is_string());
}

#[test]
fn format_rate_picks_the_readable_unit() {
    assert_eq!(format_rate(0), "0 B/s");
    assert_eq!(format_rate(1023), "1023 B/s");
    assert_eq!(format_rate(1024), "1.0 KB/s");
    assert_eq!(format_rate(154_000), "150.4 KB/s");
    assert_eq!(format_rate(1_048_576), "1.0 MB/s");
    assert_eq!(format_rate(5 * 1_048_576 + 524_288), "5.5 MB/s");
}

#[test]
fn format_bytes_picks_the_readable_unit() {
    assert_eq!(format_bytes(0), "0 B");
    assert_eq!(format_bytes(1023), "1023 B");
    assert_eq!(format_bytes(1024), "1.0 KB");
    assert_eq!(format_bytes(1_048_576), "1.0 MB");
    assert_eq!(format_bytes(120 * 1_048_576 + 419_430), "120.4 MB");
    assert_eq!(format_bytes(2 * 1_073_741_824), "2.00 GB");
    assert_eq!(format_bytes(2_254_857_830), "2.10 GB");
}

#[test]
fn rate_level_is_log_scaled_and_clamped() {
    assert_eq!(rate_level(0), 0.0);
    let idle = rate_level(1024); // ~1 KB/s: visible but low
    assert!(idle > 0.05 && idle < 0.2, "idle level {idle}");
    let busy = rate_level(100 * 1024); // ~100 KB/s: well up the bar
    assert!(busy > 0.6 && busy < 0.75, "busy level {busy}");
    assert_eq!(rate_level(1_048_576), 1.0); // ~1 MB/s pegs it
    assert_eq!(rate_level(u64::MAX), 1.0); // and it never overshoots
    // Monotonic: more traffic never shows a smaller bar.
    assert!(rate_level(2048) > rate_level(1024));
}
