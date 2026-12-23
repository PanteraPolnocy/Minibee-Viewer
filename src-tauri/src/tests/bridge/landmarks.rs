use super::*;

#[test]
fn parses_a_version_2_landmark() {
    let t = parse_landmark_asset(
        "Landmark version 2\nregion_id AA000000-0000-0000-0000-000000000001\nlocal_pos 12.5 200 25\n",
    )
    .expect("valid landmark");
    assert_eq!(t.region_id, "aa000000-0000-0000-0000-000000000001");
    assert_eq!((t.grid_x, t.grid_y), (None, None));
    assert_eq!((t.x, t.y, t.z), (12.5, 200.0, 25.0));
}

#[test]
fn parses_a_version_1_landmark_into_grid_and_local() {
    let t = parse_landmark_asset("Landmark version 1\nposition 256128 256384 25\n").expect("valid landmark");
    assert_eq!(t.region_id, "");
    assert_eq!((t.grid_x, t.grid_y), (Some(1000), Some(1001)));
    assert_eq!((t.x, t.y, t.z), (128.0, 128.0, 25.0));
}

#[test]
fn rejects_bad_landmarks() {
    assert_eq!(parse_landmark_asset(""), None);
    assert_eq!(parse_landmark_asset("Landmark version 3\nregion_id x\n"), None);
    assert_eq!(parse_landmark_asset("Landmark version 2\nregion_id not-a-uuid\nlocal_pos 1 2 3\n"), None);
    assert_eq!(
        parse_landmark_asset("Landmark version 2\nregion_id 00000000-0000-0000-0000-000000000000\nlocal_pos 1 2 3\n"),
        None
    );
    assert_eq!(parse_landmark_asset("Landmark version 2\nregion_id aa000000-0000-0000-0000-000000000001\nlocal_pos 1 2\n"), None);
}

#[test]
fn rows_keep_landmarks_only_deduped_and_sorted() {
    let items = vec![
        json!({ "item_id": "i1", "type": AT_LANDMARK, "asset_id": "BB000000-0000-0000-0000-000000000002", "name": "zeta" }),
        json!({ "item_id": "i2", "type": AT_LANDMARK, "asset_id": "aa000000-0000-0000-0000-000000000001", "name": "Alpha" }),
        // A favourite pointing at the same landmark as i2.
        json!({ "item_id": "i3", "type": AT_LANDMARK, "asset_id": "aa000000-0000-0000-0000-000000000001", "name": "Alpha" }),
        json!({ "item_id": "i4", "type": AT_LANDMARK, "asset_id": "00000000-0000-0000-0000-000000000000", "name": "broken" }),
        json!({ "item_id": "i5", "type": 6, "asset_id": "cc000000-0000-0000-0000-000000000003", "name": "a hat" }),
        json!({ "item_id": "i6", "type": "3", "asset_id": "dd000000-0000-0000-0000-000000000004", "name": "mid" }),
    ];
    let rows = landmark_rows(&items);
    let names: Vec<&str> = rows.iter().map(|r| r["name"].as_str().unwrap()).collect();
    assert_eq!(names, vec!["Alpha", "mid", "zeta"]);
    assert_eq!(rows[2]["assetId"], "bb000000-0000-0000-0000-000000000002");
}
