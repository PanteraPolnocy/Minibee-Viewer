use super::*;

/// How far a row is from `from`, by the place the table resolves for it.
fn list_distance(t: &ObjectTable, local_id: u32, from: [f32; 3]) -> f32 {
    t.region_pos(local_id).map(|pos| distance(from, pos)).unwrap_or(f32::MAX)
}

/// Build a compressed blob the way the sim would, so the decoder is exercised
/// against the real field order rather than its own assumptions.
fn compressed_blob(local_id: u32, pos: [f32; 3], owner: u8, special: u32, parent: u32) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend_from_slice(&[0x11; 16]); // FullID
    b.extend_from_slice(&local_id.to_le_bytes());
    b.push(PCODE_PRIM);
    b.push(0); // State
    b.extend_from_slice(&7u32.to_le_bytes()); // CRC
    b.push(3); // Material
    b.push(0); // ClickAction
    b.extend_from_slice(&[0u8; 12]); // Scale
    for v in pos {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b.extend_from_slice(&[0u8; 12]); // Rot
    b.extend_from_slice(&special.to_le_bytes());
    b.extend_from_slice(&[owner; 16]); // Owner
    if special & 0x80 != 0 {
        b.extend_from_slice(&[0u8; 12]); // Omega
    }
    if special & 0x20 != 0 {
        b.extend_from_slice(&parent.to_le_bytes());
    }
    b
}

#[test]
fn compressed_layout_matches_reference_offsets() {
    // State@21 CRC@22 Material@26 ClickAction@27 Scale@28 Pos@40 Rot@52 Special@64 Owner@68
    let blob = compressed_blob(1, [128.0, 235.0, 1020.0], 0xCD, 0, 0);
    assert_eq!(blob.len(), 84);
    let (row, has_parent) = decode_compressed(&blob).expect("decoded");
    assert!(!has_parent);
    assert_eq!(row.pos, [128.0, 235.0, 1020.0]);
    assert_eq!(row.click_action, 0);
    assert!(id_string(&row.owner_id).starts_with("cdcdcdcd-"));
}

#[test]
fn decodes_compressed_position_and_owner() {
    let blob = compressed_blob(4242, [10.0, 20.0, 30.0], 0xAB, 0, 0);
    let (row, _) = decode_compressed(&blob).expect("decoded");
    assert_eq!(row.local_id, 4242);
    assert_eq!(row.pos, [10.0, 20.0, 30.0]);
    assert_eq!(row.parent_id, 0);
    assert!(id_string(&row.owner_id).starts_with("abababab-"));
    assert_eq!(id_string(&row.full_id), "11111111-1111-1111-1111-111111111111");
}

#[test]
fn compressed_optional_fields_shift_the_parent_id() {
    // 0x80 adds angular velocity before the parent id, 0x20 says a parent follows.
    let blob = compressed_blob(7, [0.0, 0.0, 0.0], 1, 0x80 | 0x20, 99);
    let (row, has_parent) = decode_compressed(&blob).expect("decoded");
    assert!(has_parent);
    assert_eq!(row.parent_id, 99, "omega must be skipped before the parent id");
    // Without 0x80 the parent sits 12 bytes earlier.
    let blob2 = compressed_blob(8, [0.0, 0.0, 0.0], 1, 0x20, 55);
    assert_eq!(decode_compressed(&blob2).unwrap().0.parent_id, 55);
}

#[test]
fn ignores_non_prims_and_short_blobs() {
    let mut blob = compressed_blob(1, [0.0; 3], 1, 0, 0);
    blob[20] = 47; // avatar - stored for parenting, not listing
    let (row, _) = decode_compressed(&blob).expect("avatar row");
    assert_eq!(row.pcode, PCODE_AVATAR);
    assert!(!row.is_listable());
    blob[20] = 47;
    let mut t = ObjectTable::default();
    t.upsert(row);
    assert!(t.nearby([0.0; 3], 128.0).is_empty());
    blob[20] = 12; // grass
    assert!(decode_compressed(&blob).is_none());
    assert!(decode_compressed(&[0u8; 8]).is_none());
}

// A root's position arrives region-relative on the wire, so a root at
// (0,0,983) IS at the region corner - it must never be re-anchored onto
// some other root's position by a guess.
#[test]
fn a_root_near_the_region_corner_stays_at_the_corner() {
    let mut t = ObjectTable::default();
    t.upsert(ObjectRow {
        local_id: 10,
        parent_id: 0,
        pos: [128.0, 235.0, 37.0],
        ..Default::default()
    });
    t.upsert(ObjectRow {
        local_id: 11,
        parent_id: 0,
        pos: [0.0, 0.0, 983.0],
        ..Default::default()
    });
    assert_eq!(t.region_pos(11), Some([0.0, 0.0, 983.0]));
    // From a skybox near the region centre, the corner root is ~270m out
    // and the ground root ~983m below - neither is within 128m.
    let from = [128.0, 235.0, 1020.0];
    assert!(t.nearby(from, 128.0).is_empty());
}

#[test]
fn linkset_chain_places_the_matching_storey_next_to_the_avatar() {
    let mut t = ObjectTable::default();
    t.upsert(ObjectRow {
        local_id: 1,
        parent_id: 0,
        pos: [120.9, 229.3, 37.0],
        ..Default::default()
    });
    t.upsert(ObjectRow {
        local_id: 2,
        parent_id: 1,
        pos: [0.0, 0.0, 983.0],
        ..Default::default()
    });
    t.upsert(ObjectRow {
        local_id: 3,
        parent_id: 2,
        pos: [0.0, 0.0, 983.0],
        ..Default::default()
    });
    t.upsert(ObjectRow {
        local_id: 4,
        parent_id: 3,
        pos: [0.0, -0.4, -2.9],
        ..Default::default()
    });
    let from = [128.0, 235.0, 1020.0];
    let (_, _, _, nearest) = t.census(from);
    assert!(nearest < 16.0, "the middle storey resolves beside the avatar via the parent chain");
    assert!(!t.nearby(from, 128.0).is_empty());
}

#[test]
fn orphaned_linkset_child_without_parent_is_not_listed() {
    let mut t = ObjectTable::default();
    t.upsert(ObjectRow {
        local_id: 11,
        parent_id: 10,
        pcode: PCODE_PRIM,
        pos: [0.0, 0.0, 983.0],
        ..Default::default()
    });
    let from = [128.0, 235.0, 1020.0];
    let rows = t.nearby(from, 128.0);
    assert!(rows.is_empty(), "child without parent row cannot be placed");
}

#[test]
fn linkset_children_inherit_root_position() {
    let mut t = ObjectTable::default();
    t.upsert(ObjectRow {
        local_id: 1,
        parent_id: 0,
        pos: [132.0, 236.0, 2098.0],
        ..Default::default()
    });
    t.upsert(ObjectRow {
        local_id: 2,
        parent_id: 1,
        pos: [0.5, 0.0, 0.0],
        ..Default::default()
    });
    t.upsert(ObjectRow {
        local_id: 3,
        parent_id: 1,
        pos: [1.0, 0.5, 0.0],
        ..Default::default()
    });
    let from = [128.0, 235.0, 2099.0];
    let root_d = list_distance(&t, 1, from);
    let child_d = list_distance(&t, 2, from);
    assert!((root_d - 4.5).abs() < 2.0, "root distance {root_d}");
    assert!(
        (child_d - root_d).abs() < 2.0,
        "child should track root, root={root_d} child={child_d}"
    );
}

#[test]
fn full_update_position_follows_the_blob_length() {
    // Object form (60): the position leads.
    let mut obj = Vec::new();
    for v in [1.5f32, 2.5, 3.5] {
        obj.extend_from_slice(&v.to_le_bytes());
    }
    obj.extend_from_slice(&[0u8; 48]); // velocity, accel, rot, angular velocity
    assert_eq!(position_from_object_data(&obj), Some([1.5, 2.5, 3.5]));

    // Avatar form (76): a 16-byte collision plane comes FIRST. Reading it
    // as the position put every avatar at the region corner (0,0,1).
    let mut av = Vec::new();
    for v in [0.0f32, 0.0, 1.0, 20.0] {
        av.extend_from_slice(&v.to_le_bytes());
    }
    av.extend_from_slice(&obj);
    assert_eq!(av.len(), 76);
    assert_eq!(position_from_object_data(&av), Some([1.5, 2.5, 3.5]));

    // The extended-data forms (124/140) keep the same offsets.
    let mut av140 = av.clone();
    av140.resize(140, 0);
    assert_eq!(position_from_object_data(&av140), Some([1.5, 2.5, 3.5]));
    let mut obj124 = obj.clone();
    obj124.resize(124, 0);
    assert_eq!(position_from_object_data(&obj124), Some([1.5, 2.5, 3.5]));

    // Quantized object form (32): u16 midpoint decodes near the middle of
    // the [-128, 384] range; the avatar form (48) skips the plane first.
    let mut q = Vec::new();
    q.extend_from_slice(&0x8000u16.to_le_bytes()); // x ~ 128
    q.extend_from_slice(&0x8000u16.to_le_bytes()); // y ~ 128
    q.extend_from_slice(&0u16.to_le_bytes()); // z = 0
    q.resize(32, 0);
    let p = position_from_object_data(&q).expect("quantized object form");
    assert!((p[0] - 128.0).abs() < 0.5 && (p[1] - 128.0).abs() < 0.5);
    let mut q48 = vec![0u8; 16];
    q48.extend_from_slice(&q[..6]);
    q48.resize(48, 0);
    let p = position_from_object_data(&q48).expect("quantized avatar form");
    assert!((p[0] - 128.0).abs() < 0.5, "plane must be skipped, got x={}", p[0]);

    // Unknown lengths are refused rather than misread.
    assert!(position_from_object_data(&[0u8; 44]).is_none());
    assert!(position_from_object_data(&[0u8; 16]).is_none());
    assert!(position_from_object_data(&[]).is_none());
}

#[test]
fn ids_survive_the_round_trip_and_bad_input() {
    let text = "aabbccdd-1122-3344-5566-778899aabbcc";
    assert_eq!(id_string(&id_bytes(text)), text);
    // Uppercase and undashed forms parse to the same key, which is what makes
    // set_props match regardless of how the sim spelled the id.
    assert_eq!(id_bytes("AABBCCDD11223344 5566-778899AABBCC"), id_bytes(text));
    // Junk yields the null id rather than a panic or a wrong match.
    assert!(is_zero_id(&id_bytes("nonsense")));
    assert!(is_zero_id(&id_bytes("")));
}

#[test]
fn the_list_never_shows_the_same_object_twice() {
    // Objects are keyed by local id, so repeated updates - which the sim sends
    // constantly for anything that moves - must refresh a row, never add one.
    let mut t = ObjectTable::default();
    let row = |pos: [f32; 3]| ObjectRow {
        local_id: 77,
        full_id: id_bytes("cc000000-0000-0000-0000-000000000003"),
        pos,
        ..Default::default()
    };
    t.upsert(row([1.0, 0.0, 0.0]));
    t.upsert(row([2.0, 0.0, 0.0]));
    t.upsert(row([3.0, 0.0, 0.0]));
    assert_eq!(t.rows.len(), 1, "repeat updates must not duplicate the row");
    let rows = t.nearby([0.0, 0.0, 0.0], 100.0);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].0.pos[0], 3.0, "the newest position wins");
}

#[test]
fn clearing_frees_everything_for_a_new_region() {
    let mut t = ObjectTable::default();
    for id in 1..=5u32 {
        t.upsert(ObjectRow { local_id: id, full_id: id_bytes(&format!("{id:032x}")), ..Default::default() });
    }
    assert_eq!(t.rows.len(), 5);
    t.clear();
    assert!(t.is_empty());
    assert!(t.nearby([0.0; 3], 100.0).is_empty());
    assert_eq!(t.cached_id_count(), 0);
    // And a cleared table reports every id as unknown again, so the cached-update
    // path will re-request them in the new region.
    assert!(!t.contains(3));
    // Nothing is left waiting to be re-requested either.
    assert!(t.take_dropped((0, 0), 100).is_empty());
}

#[test]
fn a_failed_teleport_can_ask_for_the_region_again() {
    let mut t = ObjectTable::default();
    for id in 1..=5u32 {
        t.upsert(ObjectRow { local_id: id, ..Default::default() });
    }
    t.clear_for_teleport((1000, 1000));
    assert!(t.is_empty(), "the rows themselves must go");

    // Still in the region we dropped them for: hand them back in batches, and only
    // once each, so repeated presses of Load work through the list.
    let first = t.take_dropped((1000, 1000), 3);
    assert_eq!(first.len(), 3);
    let rest = t.take_dropped((1000, 1000), 3);
    assert_eq!(rest.len(), 2);
    assert!(t.take_dropped((1000, 1000), 3).is_empty());
    let mut all: Vec<u32> = first.into_iter().chain(rest).collect();
    all.sort();
    assert_eq!(all, vec![1, 2, 3, 4, 5]);
}

#[test]
fn dropped_ids_are_never_used_in_another_region() {
    let mut t = ObjectTable::default();
    t.upsert(ObjectRow { local_id: 7, ..Default::default() });
    t.clear_for_teleport((1000, 1000));
    // The teleport worked. LocalIDs mean nothing here, so they must be forgotten
    // rather than asked about - another sim's object could share the number.
    assert!(t.take_dropped((1001, 1000), 100).is_empty());
    assert!(t.take_dropped((1000, 1000), 100).is_empty(), "and not come back");
}

#[test]
fn nearby_sorts_by_distance_and_includes_child_prims() {
    let mut t = ObjectTable::default();
    let mk = |id: u32, pos: [f32; 3], parent: u32| ObjectRow {
        local_id: id,
        full_id: id_bytes(&format!("{id:032x}")),
        parent_id: parent,
        pos,
        ..Default::default()
    };
    t.upsert(mk(1, [10.0, 0.0, 0.0], 0));
    t.upsert(mk(2, [2.0, 0.0, 0.0], 0));
    t.upsert(mk(3, [1.0, 0.0, 0.0], 2)); // child of 2 -> region pos [3, 0, 0]
    t.upsert(mk(4, [500.0, 0.0, 0.0], 0)); // out of range
    let rows = t.nearby([0.0, 0.0, 0.0], 100.0);
    assert_eq!(rows.len(), 3, "child prims count; distant objects are excluded");
    assert_eq!(rows[0].0.local_id, 2, "nearest first");
    assert_eq!(rows[1].0.local_id, 3, "child at parent offset");
    assert_eq!(rows[2].0.local_id, 1);
    assert!((rows[1].1[0] - 3.0).abs() < 0.01, "child uses region position");
}

#[test]
fn props_merge_onto_the_right_object_and_updates_keep_them() {
    let mut t = ObjectTable::default();
    t.upsert(ObjectRow {
        local_id: 5,
        full_id: id_bytes("aa000000-0000-0000-0000-000000000001"),
        pos: [1.0, 1.0, 1.0],
        ..Default::default()
    });
    t.set_props(
        "AA000000-0000-0000-0000-000000000001",
        "Chair",
        "bb000000-0000-0000-0000-000000000002",
        "cc000000-0000-0000-0000-000000000003",
        250,
        2,
    );
    // A later movement update must not wipe the name we just fetched.
    t.upsert(ObjectRow {
        local_id: 5,
        full_id: id_bytes("aa000000-0000-0000-0000-000000000001"),
        pos: [2.0, 1.0, 1.0],
        ..Default::default()
    });
    let rows = t.nearby([0.0, 0.0, 0.0], 100.0);
    assert_eq!(rows[0].0.name.as_deref(), Some("Chair"));
    assert_eq!(id_string(&rows[0].0.owner_id), "bb000000-0000-0000-0000-000000000002");
    assert_eq!(id_string(&rows[0].0.creator_id), "cc000000-0000-0000-0000-000000000003");
    assert_eq!(rows[0].0.pos[0], 2.0);
    assert!(t.take_needing_props([0.0; 3], 100.0, 10, 1000, 30_000).is_empty());
}

/// The drain has to cover everything in range and ask about each object once - it's
/// the "asked" marking that makes it terminate instead of re-requesting the same
/// batch until the replies land.
#[test]
fn the_drain_covers_everything_in_range_exactly_once() {
    let mut t = ObjectTable::default();
    for id in 1..=10u32 {
        t.upsert(ObjectRow {
            local_id: id,
            full_id: id_bytes(&format!("{id:032x}")),
            pos: [id as f32, 0.0, 0.0],
            ..Default::default()
        });
    }
    // Something well outside the radius must be left alone.
    t.upsert(ObjectRow { local_id: 99, pos: [400.0, 0.0, 0.0], ..Default::default() });

    let mut seen: Vec<u32> = Vec::new();
    loop {
        let batch = t.take_needing_props([0.0; 3], 64.0, 4, 1000, 30_000);
        if batch.is_empty() {
            break;
        }
        assert!(batch.len() <= 4, "batches stay bounded");
        seen.extend(batch);
    }
    seen.sort();
    assert_eq!(seen, (1..=10).collect::<Vec<u32>>(), "everything in range, nothing twice");
    assert!(!seen.contains(&99), "and nothing out of range");

    // Load presses again: the ones that never answered become askable once more.
    t.set_props(&format!("{:032x}", 3), "Lamp", "", "", 0, 0);
    t.allow_props_retry(7000, 6000);
    let retry = t.take_needing_props([0.0; 3], 64.0, 64, 7000, 30_000);
    assert_eq!(retry.len(), 9, "the one that answered isn't asked again");
    assert!(!retry.contains(&3));
}

// After a Load the panel looks again by itself, twice within seconds, and
// every look is also the retry. Each one released every question, so all
// that stood in range was asked about three times over.
#[test]
fn only_a_question_grown_old_is_asked_again() {
    let mut t = ObjectTable::default();
    for id in 1..=3u32 {
        t.upsert(ObjectRow {
            local_id: id,
            full_id: id_bytes(&format!("{id:032x}")),
            pos: [id as f32, 0.0, 0.0],
            ..Default::default()
        });
    }
    let ask = |t: &mut ObjectTable, now: u64| t.take_needing_props([0.0; 3], 64.0, 64, now, 30_000);
    assert_eq!(ask(&mut t, 10_000).len(), 3);
    t.set_props(&format!("{:032x}", 3), "Lamp", "", "", 0, 0);
    // A look a moment short of the age asks nothing twice.
    t.allow_props_retry(15_999, 6000);
    assert!(ask(&mut t, 15_999).is_empty());
    // At the age, what never answered is asked again and what answered is not.
    t.allow_props_retry(16_000, 6000);
    let mut again = ask(&mut t, 16_000);
    again.sort();
    assert_eq!(again, [1, 2]);
    // What is first seen in between was never asked, and is at once.
    t.upsert(ObjectRow { local_id: 4, pos: [4.0, 0.0, 0.0], ..Default::default() });
    t.allow_props_retry(16_001, 6000);
    assert_eq!(ask(&mut t, 16_001), [4]);
    // A clock set back releases nothing.
    t.allow_props_retry(1000, 6000);
    assert!(ask(&mut t, 16_002).is_empty());
}

/// A wider radius means more rows, not a truncated list.
#[test]
fn the_radius_decides_the_list_and_nothing_is_capped() {
    let mut t = ObjectTable::default();
    for id in 1..=200u32 {
        t.upsert(ObjectRow {
            local_id: id,
            pos: [(id as f32) * 0.5, 0.0, 0.0], // 0.5m apart, out to 100m
            ..Default::default()
        });
    }
    assert_eq!(t.nearby([0.0; 3], 16.0).len(), 32);
    assert_eq!(t.nearby([0.0; 3], 32.0).len(), 64);
    assert_eq!(t.nearby([0.0; 3], 128.0).len(), 200, "no ceiling on the result");
    assert_eq!(t.pending_props([0.0; 3], 32.0), 64);
}

/// The Family reply has no creator in it, so it must not blank one we already got
/// from a full properties reply.
#[test]
fn a_family_reply_does_not_erase_a_known_creator() {
    let mut t = ObjectTable::default();
    let id = "aa000000-0000-0000-0000-000000000009";
    t.upsert(ObjectRow { local_id: 9, full_id: id_bytes(id), ..Default::default() });
    t.set_props(id, "Bench", "", "cc000000-0000-0000-0000-000000000003", 0, 0);
    t.set_props(id, "Bench", "bb000000-0000-0000-0000-000000000002", "", 0, 0);
    let rows = t.nearby([0.0; 3], 100.0);
    assert_eq!(id_string(&rows[0].0.creator_id), "cc000000-0000-0000-0000-000000000003");
    assert_eq!(id_string(&rows[0].0.owner_id), "bb000000-0000-0000-0000-000000000002");
}

#[test]
fn skybox_linkset_child_resolves_at_altitude() {
    let mut t = ObjectTable::default();
    t.upsert(ObjectRow {
        local_id: 10,
        parent_id: 0,
        pos: [128.0, 235.0, 37.0],
        ..Default::default()
    });
    t.upsert(ObjectRow {
        local_id: 11,
        parent_id: 10,
        pos: [0.0, 0.0, 983.0],
        ..Default::default()
    });
    let from = [128.0, 235.0, 1020.0];
    let rows = t.nearby(from, 128.0);
    // The child resolves at altitude through the REAL parent chain; the
    // ground root itself is truthfully 983m below and out of range.
    assert_eq!(rows.len(), 1, "only the platform piece is within 128m");
    let (_, platform_pos) = rows.iter().find(|(r, _)| r.local_id == 11).expect("platform");
    assert!((platform_pos[2] - 1020.0).abs() < 0.1);
    let (_, _roots, _nr, nearest) = t.census(from);
    assert!(nearest < 5.0, "nearest prim should be under your feet, not 983m away");
}

#[test]
fn agent_region_pos_resolves_the_avatar_row() {
    let mut t = ObjectTable::default();
    let agent = "aa000000-0000-0000-0000-000000000001";
    t.upsert(ObjectRow {
        local_id: 42,
        full_id: id_bytes(agent),
        pcode: PCODE_AVATAR,
        pos: [128.0, 235.0, 2099.0],
        ..Default::default()
    });
    let pos = t.agent_region_pos(agent).expect("avatar pos");
    assert!((pos[2] - 2099.0).abs() < 0.1);
}

// A root's update position is region-relative on the wire and must be
// trusted verbatim - the two scenarios below used to be "corrected".
#[test]
fn sky_root_in_the_sw_quadrant_keeps_its_exact_position() {
    let mut t = ObjectTable::default();
    // A ground root that a re-anchoring guess would have latched onto.
    t.upsert(ObjectRow { local_id: 1, parent_id: 0, pos: [50.0, 50.0, 20.0], ..Default::default() });
    // A genuine platform root at (100,100,2000): x<128, y<128, z>64.
    t.upsert(ObjectRow { local_id: 2, parent_id: 0, pos: [100.0, 100.0, 2000.0], ..Default::default() });
    assert_eq!(t.region_pos(2), Some([100.0, 100.0, 2000.0]));
    // Standing right next to it, the distance is meters - not a re-anchor
    // to groundRoot.xy + offset.
    let eye = [102.0, 100.0, 2020.0];
    assert!(list_distance(&t, 2, eye) < 25.0, "got {}", list_distance(&t, 2, eye));
}

#[test]
fn ground_object_below_a_skybox_is_not_storey_snapped() {
    let mut t = ObjectTable::default();
    t.upsert(ObjectRow { local_id: 7, parent_id: 0, pos: [128.0, 128.0, 100.0], ..Default::default() });
    // Eye at 1080m, object 980m below - close to one "storey" of 983m,
    // which used to snap its Z onto the eye's altitude.
    let eye = [128.0, 128.0, 1080.0];
    let d = list_distance(&t, 7, eye);
    assert!((d - 980.0).abs() < 0.5, "true vertical distance, got {d}");
}

#[test]
fn kill_object_removes_the_whole_linkset_but_not_seated_avatars() {
    let mut t = ObjectTable::default();
    t.upsert(ObjectRow { local_id: 10, full_id: [0xAA; 16], parent_id: 0, ..Default::default() });
    t.upsert(ObjectRow { local_id: 11, full_id: [0xAB; 16], parent_id: 10, ..Default::default() });
    t.upsert(ObjectRow { local_id: 12, full_id: [0xAC; 16], parent_id: 11, ..Default::default() });
    // A visitor sitting on the couch is not part of the linkset.
    t.upsert(ObjectRow { local_id: 90, full_id: [0xEE; 16], parent_id: 10, pcode: PCODE_AVATAR, ..Default::default() });
    // An unrelated object stays.
    t.upsert(ObjectRow { local_id: 50, full_id: [0xDD; 16], parent_id: 0, ..Default::default() });
    t.remove_all(&[10]);
    assert!(t.rows.get(&10).is_none());
    assert!(t.rows.get(&11).is_none(), "child must go with its killed root");
    assert!(t.rows.get(&12).is_none(), "grandchild too");
    assert!(t.rows.get(&90).is_some(), "a seated avatar is not furniture");
    assert!(t.rows.get(&50).is_some());
}

#[test]
fn one_message_removes_every_linkset_it_names_and_nothing_else() {
    let mut t = ObjectTable::default();
    // Two linksets, one of them three levels deep, a seated visitor, a
    // bystander object and an avatar that leaves.
    t.upsert(ObjectRow { local_id: 10, parent_id: 0, ..Default::default() });
    t.upsert(ObjectRow { local_id: 11, parent_id: 10, ..Default::default() });
    t.upsert(ObjectRow { local_id: 12, parent_id: 11, ..Default::default() });
    t.upsert(ObjectRow { local_id: 13, parent_id: 12, ..Default::default() });
    t.upsert(ObjectRow { local_id: 20, parent_id: 0, ..Default::default() });
    t.upsert(ObjectRow { local_id: 21, parent_id: 20, ..Default::default() });
    t.upsert(ObjectRow { local_id: 90, parent_id: 10, pcode: PCODE_AVATAR, ..Default::default() });
    t.upsert(ObjectRow { local_id: 91, parent_id: 0, pcode: PCODE_AVATAR, ..Default::default() });
    t.upsert(ObjectRow { local_id: 50, parent_id: 0, ..Default::default() });
    t.upsert(ObjectRow { local_id: 51, parent_id: 50, ..Default::default() });
    // 77 was never described: only its id is remembered from the sim's shorthand.
    t.note_cached_ids([77]);
    t.remove_all(&[10, 20, 91, 77]);
    let mut left: Vec<u32> = t.rows.keys().copied().collect();
    left.sort_unstable();
    assert_eq!(left, vec![50, 51, 90], "the seated visitor and the bystander stay");
    for gone in [10, 11, 12, 13, 20, 21, 91, 77] {
        assert!(!t.cached_ids.contains(&gone), "{gone} is not asked for again");
    }
    assert!(t.cached_ids.contains(&50) && t.cached_ids.contains(&51));
    // Id 0 names no object. It is what every root has for a parent, so a
    // message naming it must not take the region's roots with it.
    t.remove_all(&[0]);
    assert_eq!(t.rows.len(), 3);
    t.remove_all(&[]);
    assert_eq!(t.rows.len(), 3);
    // Chains of links are followed to their ends, in whatever order the
    // table happens to hand its rows out.
    let mut roots: Vec<u32> = Vec::new();
    for chain in 0..40u32 {
        let root = 1000 + chain * 10;
        roots.push(root);
        t.upsert(ObjectRow { local_id: root, parent_id: 0, ..Default::default() });
        for link in 1..=3u32 {
            t.upsert(ObjectRow { local_id: root + link, parent_id: root + link - 1, ..Default::default() });
        }
    }
    assert_eq!(t.rows.len(), 163);
    t.remove_all(&roots);
    assert_eq!(t.rows.len(), 3, "every link of every chain went with its root");
}

#[test]
fn recycled_local_id_starts_clean_and_orphans_the_old_children() {
    let mut t = ObjectTable::default();
    // Old tenant: a couch root with a cushion child and fetched props.
    t.upsert(ObjectRow { local_id: 10, full_id: [0xAA; 16], parent_id: 0, ..Default::default() });
    t.set_props(&id_string(&[0xAA; 16]), "Old Couch", "", "", 0, 0);
    t.upsert(ObjectRow { local_id: 11, full_id: [0xAB; 16], parent_id: 10, ..Default::default() });
    // The sim recycles local id 10 for a completely different object.
    t.upsert(ObjectRow { local_id: 10, full_id: [0xBB; 16], parent_id: 0, ..Default::default() });
    let row = t.rows.get(&10).unwrap();
    assert_eq!(row.full_id, [0xBB; 16]);
    assert!(row.name.is_none(), "the newcomer must not wear the old tenant's name");
    assert!(!row.have_props, "props belong to the old object");
    assert!(
        t.rows.get(&11).is_none(),
        "the old tenant's children must not be grouped under the newcomer"
    );
    // Same full id, same local id: a normal update still merges (name kept).
    let mut t2 = ObjectTable::default();
    t2.upsert(ObjectRow { local_id: 20, full_id: [0xCC; 16], parent_id: 0, ..Default::default() });
    t2.set_props(&id_string(&[0xCC; 16]), "Kept", "", "", 0, 0);
    t2.upsert(ObjectRow { local_id: 20, full_id: [0xCC; 16], parent_id: 0, ..Default::default() });
    assert_eq!(t2.rows.get(&20).unwrap().name.as_deref(), Some("Kept"));
}

const WEARER: &str = "aa000000-0000-0000-0000-000000000001";
const BYSTANDER: &str = "bb000000-0000-0000-0000-000000000002";
const ITEM_HAT: [u8; 16] = [0xA1; 16];
const ITEM_TAIL: [u8; 16] = [0xA2; 16];
const ITEM_THEIRS: [u8; 16] = [0xA3; 16];

fn worn(items: &[[u8; 16]], unknown: usize) -> Worn {
    Worn { items: items.iter().copied().collect(), unknown }
}

/// Two avatars and what hangs off them: on the wearer a hat, a tail with a
/// child prim, and a third thing; on the bystander one thing; and a prim
/// that stands by itself.
fn dressed_table() -> ObjectTable {
    let mut t = ObjectTable::default();
    t.upsert(ObjectRow { local_id: 1, full_id: id_bytes(WEARER), pcode: PCODE_AVATAR, ..Default::default() });
    t.upsert(ObjectRow { local_id: 2, full_id: id_bytes(BYSTANDER), pcode: PCODE_AVATAR, ..Default::default() });
    for (local_id, parent_id) in [(10u32, 1u32), (11, 1), (12, 11), (13, 1), (20, 2), (30, 0)] {
        let full_id = [local_id as u8; 16];
        t.upsert(ObjectRow { local_id, full_id, parent_id, attachment_state: 6, ..Default::default() });
    }
    t
}

#[test]
fn what_an_avatar_wears_is_told_by_the_items_its_attachments_name() {
    let mut t = dressed_table();
    t.note_worn_item(10, Some(ITEM_HAT));
    t.note_worn_item(11, Some(ITEM_TAIL));
    t.note_worn_item(20, Some(ITEM_THEIRS));
    // A prim of the tail and a prim that stands by itself hang off nobody,
    // whatever they name.
    t.note_worn_item(12, Some([0xB1; 16]));
    t.note_worn_item(30, Some([0xB2; 16]));
    // The third thing on the wearer names nothing: it is worn, as what is not known.
    assert_eq!(t.worn_by(WEARER), worn(&[ITEM_HAT, ITEM_TAIL], 1));
    assert_eq!(t.worn_by(BYSTANDER), worn(&[ITEM_THEIRS], 0));
    // One update names it: nothing is left unknown.
    t.note_worn_item(13, Some([0xA4; 16]));
    assert_eq!(t.worn_by(WEARER), worn(&[ITEM_HAT, ITEM_TAIL, [0xA4; 16]], 0));
    // Nobody we hold a row for wears nothing we can tell.
    assert_eq!(t.worn_by("cc000000-0000-0000-0000-000000000003"), Worn::default());
    assert_eq!(t.worn_by(""), Worn::default());
    assert_eq!(ObjectTable::default().worn_by(WEARER), Worn::default());
}

// An object a script puts on for a while comes from no inventory item, and
// the sim names the object itself where the item would stand. It is not a
// piece of anything kept in the inventory, and not an unknown one either.
#[test]
fn a_thing_put_on_for_a_while_is_no_item_and_no_unknown() {
    let mut t = dressed_table();
    t.note_worn_item(10, Some(ITEM_HAT));
    t.note_worn_item(11, Some([11; 16]));
    t.note_worn_item(13, Some([13; 16]));
    assert_eq!(t.worn_by(WEARER), worn(&[ITEM_HAT], 0));
}

#[test]
fn an_avatar_that_sits_wears_what_it_wore() {
    let mut t = dressed_table();
    t.note_worn_item(10, Some(ITEM_HAT));
    t.upsert(ObjectRow { local_id: 1, full_id: id_bytes(WEARER), pcode: PCODE_AVATAR, parent_id: 30, ..Default::default() });
    assert_eq!(t.worn_by(WEARER), worn(&[ITEM_HAT], 2));
}

// The item is the object's for as long as its row is: a later update that
// names none leaves it, one that names another replaces it, and it goes
// with the row - killed, cleared, or its local id handed to something else.
#[test]
fn a_worn_item_lasts_as_long_as_its_row() {
    let mut t = dressed_table();
    t.note_worn_item(10, Some(ITEM_HAT));
    t.note_worn_item(10, None);
    assert_eq!(t.worn_by(WEARER), worn(&[ITEM_HAT], 2), "an update that names nothing takes nothing away");
    t.note_worn_item(10, Some(ITEM_TAIL));
    assert_eq!(t.worn_by(WEARER), worn(&[ITEM_TAIL], 2), "a new item takes the old one's place");

    // Killed, and the local id given to something else the wearer puts on.
    let hat = |t: &mut ObjectTable, full_id: [u8; 16]| {
        t.upsert(ObjectRow { local_id: 10, full_id, parent_id: 1, attachment_state: 6, ..Default::default() });
    };
    t.remove_all(&[10]);
    hat(&mut t, [10; 16]);
    assert_eq!(t.worn_by(WEARER), worn(&[], 3), "a killed row takes its item with it");

    // The id recycled without a kill between: the newcomer wears no one's item.
    t.note_worn_item(10, Some(ITEM_HAT));
    hat(&mut t, [0xEE; 16]);
    assert_eq!(t.worn_by(WEARER), worn(&[], 3), "a newcomer under an old local id names nothing yet");

    // A linkset killed by its root: the prims under it are forgotten with it.
    t.note_worn_item(12, Some(ITEM_HAT));
    t.remove_all(&[11]);
    t.upsert(ObjectRow { local_id: 12, full_id: [12; 16], parent_id: 1, attachment_state: 6, ..Default::default() });
    assert_eq!(t.worn_by(WEARER), worn(&[], 3), "a prim killed with its root is forgotten too");

    // A root handed to a newcomer: what hung under the old one is forgotten.
    let mut t = dressed_table();
    t.note_worn_item(12, Some(ITEM_HAT));
    t.upsert(ObjectRow { local_id: 11, full_id: [0xEF; 16], parent_id: 1, attachment_state: 6, ..Default::default() });
    t.upsert(ObjectRow { local_id: 12, full_id: [12; 16], parent_id: 1, attachment_state: 6, ..Default::default() });
    assert_eq!(t.worn_by(WEARER), worn(&[], 4), "what hung under a recycled root is forgotten with it");

    // Everything forgotten, on the way out of a region or for good.
    for forget in [ObjectTable::clear as fn(&mut ObjectTable), |t: &mut ObjectTable| t.clear_for_teleport((1, 1))] {
        let mut t = dressed_table();
        t.note_worn_item(10, Some(ITEM_HAT));
        forget(&mut t);
        t.upsert(ObjectRow { local_id: 1, full_id: id_bytes(WEARER), pcode: PCODE_AVATAR, ..Default::default() });
        hat(&mut t, [10; 16]);
        assert_eq!(t.worn_by(WEARER), worn(&[], 1), "a table emptied keeps no item");
    }
}

// The item is noted beside the rows. One named for a local id the table
// holds no row for - a table that is full takes none - is not kept for
// whatever comes to that id later.
#[test]
fn an_item_named_for_no_row_is_not_kept() {
    let mut t = dressed_table();
    t.note_worn_item(40, Some(ITEM_HAT));
    t.upsert(ObjectRow { local_id: 40, full_id: [40; 16], parent_id: 1, attachment_state: 6, ..Default::default() });
    assert_eq!(t.worn_by(WEARER), worn(&[], 4));
}

const ITEM_TEXT: &str = "5b2e9a3c-1d4f-4e6a-8b7c-0123456789ab";

#[test]
fn the_item_a_worn_object_came_from_is_read_from_its_name_value_lines() {
    let item = Some(id_bytes(ITEM_TEXT));
    assert_eq!(attach_item_of(&format!("AttachItemID STRING RW SV {ITEM_TEXT}")), item);
    // Among other lines, with the line ends and blanks a sim may write, and
    // without the words a line may leave out.
    assert_eq!(attach_item_of(&format!("Title STRING RW SV Boss\r\nAttachItemID\tSTRING  RW SV  {ITEM_TEXT}\r\n")), item);
    assert_eq!(attach_item_of(&format!("AttachItemID STRING {ITEM_TEXT}\nFirstName STRING RW SV Ann")), item);
    assert_eq!(attach_item_of(&format!("AttachItemID STRING RW SV {}", ITEM_TEXT.to_uppercase())), item);
    // The last line under the name decides.
    let other = "0c0c0c0c-0c0c-0c0c-0c0c-0c0c0c0c0c0c";
    assert_eq!(attach_item_of(&format!("AttachItemID STRING RW SV {other}\nAttachItemID STRING RW SV {ITEM_TEXT}")), item);
    assert_eq!(
        attach_item_of(&format!("AttachItemID STRING RW SV {ITEM_TEXT}\nAttachItemID STRING RW SV {}", id_string(&[0; 16]))),
        None
    );
    // No such line, no id on it, an id that is none or no id at all: no item.
    for lines in [
        String::new(),
        "Title STRING RW SV Boss".to_string(),
        "AttachItemID".to_string(),
        "AttachItemID STRING RW SV".to_string(),
        "AttachItemID STRING RW SV 00000000-0000-0000-0000-000000000000".to_string(),
        "AttachItemID STRING RW SV 5b2e9a3c".to_string(),
        // Another name that only starts alike, and a line that only speaks of the name.
        format!("AttachItemIDs STRING RW SV {ITEM_TEXT}"),
        format!("Title STRING RW SV AttachItemID {ITEM_TEXT}"),
        format!("Title STRING RW SV x AttachItemID STRING RW SV {ITEM_TEXT}"),
    ] {
        assert_eq!(attach_item_of(&lines), None, "{lines:?}");
    }
}

// The two steps the walk through a compressed blob is made of: a block that
// leads with its own length has to lie inside the blob, and a text ends at
// its NUL and nowhere else.
#[test]
fn a_block_under_its_own_length_and_a_text_are_stepped_over_whole() {
    assert_eq!(past_sized(&[3, 0, 0, 0, 1, 2, 3], 0), Some(7), "a block may end where the blob does");
    assert_eq!(past_sized(&[9, 9, 2, 0, 0, 0, 1, 2, 3], 2), Some(8));
    assert_eq!(past_sized(&[0, 0, 0, 0], 0), Some(4), "a block of nothing is its length alone");
    assert_eq!(past_sized(&[4, 0, 0, 0, 1, 2, 3], 0), None, "one byte more than there is");
    assert_eq!(past_sized(&[0xFF, 0xFF, 0xFF, 0xFF, 1, 2, 3], 0), None);
    assert_eq!(past_sized(&[3, 0, 0], 0), None, "no room for the length");
    assert_eq!(past_sized(&[3, 0, 0, 0, 1, 2, 3], 9), None);

    assert_eq!(past_text(b"ab\0cd", 0), Some(3));
    assert_eq!(past_text(b"ab\0cd\0", 3), Some(6));
    assert_eq!(past_text(b"\0", 0), Some(1), "a text of nothing is its NUL alone");
    assert_eq!(past_text(b"ab\0cd", 3), None, "a text that never ends");
    assert_eq!(past_text(b"ab\0", 3), None);
    assert_eq!(past_text(b"ab\0", 9), None);
}

/// A compressed blob with everything `special` says it carries behind the
/// owner, laid out as the sim does, the name-value lines among it.
fn compressed_blob_with_lines(special: u32, lines: &[u8]) -> Vec<u8> {
    let sized = |data: &[u8]| {
        let mut out = (data.len() as i32).to_le_bytes().to_vec();
        out.extend_from_slice(data);
        out
    };
    let mut b = compressed_blob(1, [0.0; 3], 1, special, 77); // angular velocity and parent among it
    if special & 0x2 != 0 {
        b.push(9); // which tree
    } else if special & 0x1 != 0 {
        b.extend_from_slice(&7u32.to_le_bytes());
        b.extend_from_slice(&sized(&[0xEE; 7]));
    }
    if special & 0x4 != 0 {
        b.extend_from_slice(b"Hover\ntext\0");
        b.extend_from_slice(&[1, 2, 3, 4]); // its colour
    }
    if special & 0x200 != 0 {
        b.extend_from_slice(b"http://example.org/stream\0");
    }
    if special & 0x8 != 0 {
        b.extend_from_slice(&[0xAB; 86]); // particle system, in its fixed form
    }
    b.push(2); // extra parameters: each a kind, then a block under its size
    for (kind, len) in [(0x10u16, 16usize), (0x30, 3)] {
        b.extend_from_slice(&kind.to_le_bytes());
        b.extend_from_slice(&sized(&vec![0xCD; len]));
    }
    if special & 0x10 != 0 {
        b.extend_from_slice(&[0x77; 25]); // sound
    }
    if special & 0x100 != 0 {
        b.extend_from_slice(lines);
        b.push(0);
    }
    b.extend_from_slice(&[0x55; 23]); // the shape and the faces follow
    b
}

#[test]
fn the_name_value_lines_are_found_behind_whatever_a_compressed_blob_carries() {
    let lines = format!("AttachItemID STRING RW SV {ITEM_TEXT}");
    // Every mix of the parts that may stand before the lines.
    let parts = [0x80u32, 0x20, 0x2, 0x1, 0x4, 0x200, 0x8, 0x10, 0x400];
    for mix in 0u32..(1 << parts.len()) {
        let special = parts.iter().enumerate().filter(|(i, _)| mix & (1 << i) != 0).fold(0, |all, (_, bit)| all | bit);
        let with = compressed_blob_with_lines(special | 0x100, lines.as_bytes());
        assert_eq!(compressed_name_values(&with).as_deref(), Some(lines.as_str()), "special {special:#x}");
        assert_eq!(compressed_name_values(&with).and_then(|l| attach_item_of(&l)), Some(id_bytes(ITEM_TEXT)));
        // A blob that says it has none has none, whatever lies where they
        // would be: the same bytes, with only the word for it taken back.
        let mut without = with.clone();
        without[64..68].copy_from_slice(&special.to_le_bytes());
        assert_eq!(compressed_name_values(&without), None, "special {special:#x}");
    }
    // Lines of nothing are still lines.
    assert_eq!(compressed_name_values(&compressed_blob_with_lines(0x100, b"")).as_deref(), Some(""));
    // A letter that is no text does not hide the line beside it.
    let mut odd = b"Title STRING RW SV \xff\n".to_vec();
    odd.extend_from_slice(lines.as_bytes());
    let blob = compressed_blob_with_lines(0x100 | 0x4, &odd);
    assert_eq!(compressed_name_values(&blob).and_then(|l| attach_item_of(&l)), Some(id_bytes(ITEM_TEXT)));
}

#[test]
fn a_compressed_blob_that_does_not_add_up_gives_no_lines() {
    let lines = format!("AttachItemID STRING RW SV {ITEM_TEXT}");
    let special = 0x100 | 0x80 | 0x20 | 0x1 | 0x4 | 0x200 | 0x8 | 0x10;
    let blob = compressed_blob_with_lines(special, lines.as_bytes());
    assert!(compressed_name_values(&blob).is_some());
    // Cut short anywhere before the end of the lines: none, and no panic.
    let end = blob.len() - 23;
    for cut in 0..end {
        assert_eq!(compressed_name_values(&blob[..cut]), None, "cut at {cut} of {end}");
    }
    assert!(compressed_name_values(&blob[..end]).is_some());
    // A block that claims more than the blob holds, or less than nothing.
    let scratch = 84 + 12 + 4 + 4; // owner's end, angular velocity, parent, the first size
    for claim in [-1i32, i32::MAX, (blob.len() as i32)] {
        let mut bad = blob.clone();
        bad[scratch..scratch + 4].copy_from_slice(&claim.to_le_bytes());
        assert_eq!(compressed_name_values(&bad), None, "claim {claim}");
    }
    // More parameters than there are.
    let plain = compressed_blob_with_lines(0x100, lines.as_bytes());
    let mut bad = plain.clone();
    bad[84] = 200;
    assert_eq!(compressed_name_values(&bad), None);
    // Lines that never end.
    let open = &plain[..plain.len() - 24];
    assert_eq!(compressed_name_values(open), None);
}

#[test]
fn upsert_clears_avatar_parent_on_stand() {
    let mut t = ObjectTable::default();
    let agent = "aa000000-0000-0000-0000-000000000001";
    t.upsert(ObjectRow {
        local_id: 1,
        full_id: id_bytes(agent),
        pcode: PCODE_AVATAR,
        parent_id: 500,
        pos: [0.0, 0.0, 0.5],
        ..Default::default()
    });
    t.upsert(ObjectRow {
        local_id: 1,
        full_id: id_bytes(agent),
        pcode: PCODE_AVATAR,
        parent_id: 0,
        pos: [201.0, 171.0, 2088.0],
        ..Default::default()
    });
    let row = t.rows.get(&1).unwrap();
    assert_eq!(row.parent_id, 0);
    let pos = t.agent_region_pos(agent).expect("avatar pos");
    assert!((pos[2] - 2088.0).abs() < 0.1, "must not double-add seat offset, got {}", pos[2]);
}

#[test]
fn attachments_list_without_pulling_in_sit_target() {
    let mut t = ObjectTable::default();
    t.upsert(ObjectRow {
        local_id: 100,
        pcode: PCODE_AVATAR,
        full_id: id_bytes("aa000000-0000-0000-0000-000000000001"),
        parent_id: 0,
        pos: [200.0, 171.0, 2088.0],
        ..Default::default()
    });
    t.upsert(ObjectRow {
        local_id: 500,
        parent_id: 0,
        pos: [400.0, 400.0, 2088.0],
        ..Default::default()
    });
    t.upsert(ObjectRow {
        local_id: 200,
        parent_id: 100,
        attachment_state: 0x31,
        pos: [0.1, 0.0, 0.0],
        ..Default::default()
    });
    assert!(t.is_attachment(200));
    assert_eq!(t.root_local_id(200), 200);
    assert!(t.is_in_attachment(200));
    let from = [201.0, 171.0, 2088.5];
    let list = t.nearby_for_list(from, 48.0);
    assert!(
        !list.iter().any(|(r, _)| r.local_id == 500),
        "sit target must not appear via attachment ancestor walk"
    );
    assert!(
        list.iter().any(|(r, _)| r.local_id == 200),
        "attachment should be listable when in range"
    );
    let pos = t.region_pos(200).expect("attachment region position");
    assert!((pos[0] - 200.1).abs() < 0.2, "attachment x, got {}", pos[0]);
}

#[test]
fn something_worn_out_of_range_is_not_listed() {
    let mut t = ObjectTable::default();
    let far = "aa000000-0000-0000-0000-000000000001";
    let near = "bb000000-0000-0000-0000-000000000002";
    // A resident 100 m away wearing a two-prim attachment, and a second
    // attachment of theirs whose link to the avatar was never learnt.
    t.upsert(ObjectRow { local_id: 100, pcode: PCODE_AVATAR, full_id: id_bytes(far), pos: [150.0, 50.0, 25.0], ..Default::default() });
    t.upsert(ObjectRow { local_id: 101, parent_id: 100, attachment_state: 0x31, pos: [0.0, 0.0, 0.5], ..Default::default() });
    t.upsert(ObjectRow { local_id: 102, parent_id: 101, pos: [0.0, 0.0, 0.1], ..Default::default() });
    t.upsert(ObjectRow { local_id: 103, owner_id: id_bytes(far), attachment_state: 0x31, pos: [0.0, 0.0, 1.0], ..Default::default() });
    // A resident one metre away, wearing one thing.
    t.upsert(ObjectRow { local_id: 200, pcode: PCODE_AVATAR, full_id: id_bytes(near), pos: [51.0, 50.0, 25.0], ..Default::default() });
    t.upsert(ObjectRow { local_id: 201, parent_id: 200, attachment_state: 0x31, pos: [0.0, 0.0, 0.5], ..Default::default() });
    let from = [50.0, 50.0, 25.0];
    let listed = |range: f32| {
        let mut ids: Vec<u32> = t.nearby_for_list(from, range).iter().map(|(r, _)| r.local_id).collect();
        ids.sort_unstable();
        ids
    };
    assert_eq!(listed(10.0), vec![201], "the range holds for what is worn as for anything else");
    assert_eq!(listed(150.0), vec![101, 102, 103, 201]);
    let all = ListFilters { include_attachments: true, include_physical: true };
    let (entries, _) = t.nearby_list_entries(from, 10.0, all);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["localId"], 201);
}

#[test]
fn other_avatar_attachment_uses_coarse_radar_when_avatar_row_missing() {
    let mut t = ObjectTable::default();
    let other = id_bytes("bb000000-0000-0000-0000-000000000002");
    t.note_coarse_agent(
        "bb000000-0000-0000-0000-000000000002",
        [100.0, 100.0, 25.0],
    );
    t.upsert(ObjectRow {
        local_id: 201,
        owner_id: other,
        attachment_state: 0x31,
        pos: [0.0, 0.0, 1.0],
        ..Default::default()
    });
    let from = [100.5, 100.0, 25.0];
    let list = t.nearby_for_list(from, 8.0);
    assert!(
        list.iter().any(|(r, _)| r.local_id == 201),
        "attachment should list via coarse wearer position"
    );
}

#[test]
fn other_avatar_attachment_anchors_via_owner_when_parent_unlinked() {
    let mut t = ObjectTable::default();
    let other = id_bytes("bb000000-0000-0000-0000-000000000002");
    t.upsert(ObjectRow {
        local_id: 50,
        full_id: other,
        pcode: PCODE_AVATAR,
        parent_id: 0,
        pos: [100.0, 100.0, 25.0],
        ..Default::default()
    });
    t.upsert(ObjectRow {
        local_id: 201,
        owner_id: other,
        attachment_state: 0x31,
        pos: [0.0, 0.0, 1.0],
        ..Default::default()
    });
    assert!(t.is_attachment(201));
    assert_eq!(t.attachment_anchor_avatar(201), Some(50));
    let pos = t.region_pos(201).expect("attachment position");
    assert!((pos[2] - 26.0).abs() < 0.1, "expected ~26m, got {}", pos[2]);
    let from = [100.5, 100.0, 25.0];
    let list = t.nearby_for_list(from, 8.0);
    assert!(
        list.iter().any(|(r, _)| r.local_id == 201),
        "other resident attachment should list when avatar is in range"
    );
}

#[test]
fn the_type_filters_hide_whole_linksets() {
    let mut t = ObjectTable::default();
    // A plain linkset, one whose child alone is physical, a physical
    // single prim, and a two-prim attachment on a resident.
    t.upsert(ObjectRow { local_id: 1, pos: [1.0, 0.0, 0.0], ..Default::default() });
    t.upsert(ObjectRow { local_id: 2, parent_id: 1, pos: [0.1, 0.0, 0.0], ..Default::default() });
    t.upsert(ObjectRow { local_id: 10, pos: [2.0, 0.0, 0.0], ..Default::default() });
    t.upsert(ObjectRow { local_id: 11, parent_id: 10, flags: FLAGS_USE_PHYSICS, pos: [0.1, 0.0, 0.0], ..Default::default() });
    t.upsert(ObjectRow { local_id: 20, flags: FLAGS_USE_PHYSICS, pos: [3.0, 0.0, 0.0], ..Default::default() });
    t.upsert(ObjectRow { local_id: 100, pcode: PCODE_AVATAR, full_id: [0xAA; 16], pos: [4.0, 0.0, 0.0], ..Default::default() });
    t.upsert(ObjectRow { local_id: 101, parent_id: 100, attachment_state: 0x31, flags: FLAGS_USE_PHYSICS, ..Default::default() });
    t.upsert(ObjectRow { local_id: 102, parent_id: 101, pos: [0.0, 0.0, 0.1], ..Default::default() });
    let roots = |include_attachments: bool, include_physical: bool| {
        let (entries, _) =
            t.nearby_list_entries([0.0; 3], 64.0, ListFilters { include_attachments, include_physical });
        entries.iter().map(|e| e["localId"].as_u64().unwrap()).collect::<Vec<u64>>()
    };
    assert_eq!(roots(true, true), vec![1, 10, 20, 101], "nearest first, nothing hidden");
    assert_eq!(roots(false, true), vec![1, 10, 20], "what is worn goes as a whole");
    assert_eq!(roots(true, false), vec![1], "one physical prim hides its linkset, worn or not");
    assert_eq!(roots(false, false), vec![1]);
    let defaults = ListFilters::default();
    assert_eq!(roots(defaults.include_attachments, defaults.include_physical), vec![1, 10, 20]);
    // A linkset that is listed still brings its children.
    let (entries, _) = t.nearby_list_entries([0.0; 3], 64.0, ListFilters::default());
    assert_eq!(entries[0]["children"][0]["localId"], 2);
    assert_eq!(entries[1]["children"][0]["localId"], 11);
}

// A region can hold tens of thousands of prims, and the list is built
// with the engine held: every packet waits for it. One walk of the table
// settles the type of every linkset; a walk of its own for each linkset
// is what this guards against.
#[test]
fn a_full_region_is_listed_in_one_walk_not_one_for_each_linkset() {
    let mut t = ObjectTable::default();
    const LINKSETS: u32 = 6000;
    for n in 0..LINKSETS {
        let root = n * 4 + 1;
        let at = [(n % 100) as f32, (n / 100) as f32, 20.0];
        t.upsert(ObjectRow { local_id: root, pos: at, ..Default::default() });
        for child in 1..4u32 {
            t.upsert(ObjectRow { local_id: root + child, parent_id: root, pos: [0.1, 0.0, 0.0], ..Default::default() });
        }
    }
    let started = std::time::Instant::now();
    let (entries, _) = t.nearby_list_entries([50.0, 30.0, 20.0], 512.0, ListFilters::default());
    let took = started.elapsed();
    assert_eq!(entries.len(), LINKSETS as usize);
    assert!(took < std::time::Duration::from_secs(5), "listing took {took:?}");
}

#[test]
fn a_row_is_a_residents_avatar_only_by_its_own_id() {
    let mut t = ObjectTable::default();
    let me = "aa000000-0000-0000-0000-000000000001";
    let other = "bb000000-0000-0000-0000-000000000002";
    t.upsert(ObjectRow { local_id: 5, pcode: PCODE_AVATAR, full_id: id_bytes(me), ..Default::default() });
    t.upsert(ObjectRow { local_id: 6, full_id: id_bytes(me), ..Default::default() });
    t.upsert(ObjectRow { local_id: 7, pcode: PCODE_AVATAR, full_id: id_bytes(other), ..Default::default() });
    t.upsert(ObjectRow { local_id: 8, pcode: PCODE_AVATAR, ..Default::default() });
    assert!(t.is_avatar_of(5, me));
    assert!(t.is_avatar_of(5, &me.to_uppercase()));
    assert!(!t.is_avatar_of(6, me), "a prim is nobody's avatar");
    assert!(!t.is_avatar_of(7, me));
    assert!(t.is_avatar_of(7, other));
    assert!(!t.is_avatar_of(99, me), "no such row");
    // An avatar row with no id yet is nobody's, and so is a session with none.
    assert!(!t.is_avatar_of(8, ""));
    assert!(!t.is_avatar_of(8, "00000000-0000-0000-0000-000000000000"));
    assert!(!t.is_avatar_of(5, ""));
}

#[test]
fn temporary_flag_surfaces_in_row_json() {
    let row = ObjectRow {
        flags: FLAGS_TEMPORARY_ON_REZ | FLAGS_USE_PHYSICS,
        ..Default::default()
    };
    let json = row_json(&row, [0.0; 3], 1, 0.0, false);
    assert_eq!(json["temporary"], true);
    assert_eq!(json["physical"], true);
}

#[test]
fn list_distance_matches_true_3d_offset() {
    let mut t = ObjectTable::default();
    t.upsert(ObjectRow {
        local_id: 1,
        parent_id: 0,
        pos: [123.0, 235.0, 2003.0],
        ..Default::default()
    });
    let from = [128.0, 235.0, 2098.0];
    let d = list_distance(&t, 1, from);
    let expected = distance(from, [123.0, 235.0, 2003.0]);
    assert!((d - expected).abs() < 0.1, "got {d}, want {expected}");
    assert!(d > 90.0, "must include vertical separation, got {d}");
}

#[test]
fn terse_improved_blob_decodes_position() {
    let mut blob = Vec::new();
    blob.extend_from_slice(&42u32.to_le_bytes());
    blob.push(0); // state
    blob.push(0); // not agent
    blob.extend_from_slice(&128.0f32.to_le_bytes());
    blob.extend_from_slice(&235.0f32.to_le_bytes());
    blob.extend_from_slice(&1020.0f32.to_le_bytes());
    let (id, pos, rot) = decode_terse_improved(&blob).expect("decode");
    assert_eq!(id, 42);
    assert!((pos[2] - 1020.0).abs() < 0.01);
    assert_eq!(rot, None, "a blob that ends at the position says nothing of the turn");
}

#[test]
fn missing_parent_ids_lists_roots_we_still_need() {
    let mut t = ObjectTable::default();
    t.upsert(ObjectRow { local_id: 11, parent_id: 10, ..Default::default() });
    assert_eq!(t.missing_parent_ids(), vec![10]);
    t.upsert(ObjectRow { local_id: 10, parent_id: 0, ..Default::default() });
    assert!(t.missing_parent_ids().is_empty());
}

#[test]
fn cached_ids_survive_until_clear_and_drive_refetch() {
    let mut t = ObjectTable::default();
    t.note_cached_ids([1, 2, 3]);
    t.upsert(ObjectRow { local_id: 2, ..Default::default() });
    assert_eq!(t.cached_id_count(), 3);
    let missing = t.ids_missing_rows_all();
    assert_eq!(missing.len(), 2);
    assert!(missing.contains(&1));
    assert!(missing.contains(&3));
    t.clear();
    assert_eq!(t.cached_id_count(), 0);
    assert!(t.ids_missing_rows_all().is_empty());
}

#[test]
fn coarse_radar_never_overwrites_a_precise_avatar_row() {
    let mut t = ObjectTable::default();
    let other = "bb000000-0000-0000-0000-000000000002";
    t.upsert(ObjectRow {
        local_id: 60,
        full_id: id_bytes(other),
        pcode: PCODE_AVATAR,
        parent_id: 0,
        pos: [128.34, 235.67, 25.1],
        ..Default::default()
    });
    // A radar packet quantized to whole meters (and a wildly wrong Z, as
    // happens when the sim reports "unknown") must stay in its own map.
    t.note_coarse_agent(other, [128.0, 235.0, 2000.0]);
    let pos = t.resident_region_pos(other).expect("resident pos");
    assert!((pos[2] - 25.1).abs() < 0.01, "the precise row wins, got z={}", pos[2]);
}

#[test]
fn kill_object_prunes_cached_ids_so_load_stops_asking() {
    let mut t = ObjectTable::default();
    t.note_cached_ids([10, 11, 20]);
    t.upsert(ObjectRow { local_id: 10, parent_id: 0, ..Default::default() });
    t.upsert(ObjectRow { local_id: 11, parent_id: 10, ..Default::default() });
    // KillObject on the root: the whole linkset leaves the cached set too,
    // or every later Load would re-request the dead ids forever.
    t.remove_all(&[10]);
    let missing = t.ids_missing_rows_all();
    assert_eq!(missing, vec![20], "only the never-seen id is still worth asking about");
}

#[test]
fn perm_mask_text_decodes_common_bits() {
    assert_eq!(perm_mask_text(0), "none");
    assert_eq!(
        perm_mask_text(PERM_MODIFY | PERM_COPY | PERM_TRANSFER),
        "modify, copy, transfer"
    );
    assert_eq!(perm_mask_text(PERM_COPY), "copy");
}

/// Touch and Pay follow the sim's FLAGS_HANDLE_TOUCH / FLAGS_TAKES_MONEY bits.
#[test]
fn row_actions_follow_the_sims_flags() {
    let plain = ObjectRow::default();
    assert!(!plain.can_touch(), "a prim with no touch handler must not offer Touch");
    assert!(!plain.can_pay(), "and must not offer Pay");

    let touchy = ObjectRow { flags: FLAGS_HANDLE_TOUCH, ..Default::default() };
    assert!(touchy.can_touch());
    assert!(!touchy.can_pay(), "handling touch says nothing about taking money");

    let till = ObjectRow { flags: FLAGS_TAKES_MONEY | FLAGS_SCRIPTED, ..Default::default() };
    assert!(till.can_pay());

    // A pay click action is set by the same script that would take the money.
    let paybox = ObjectRow { click_action: CLICK_ACTION_PAY, ..Default::default() };
    assert!(paybox.can_pay());
}

/// Click action sits between Material and Scale in the compressed blob; reading it
/// from the wrong offset would silently mislabel every row.
#[test]
fn compressed_blob_carries_the_click_action() {
    let mut blob = compressed_blob(7, [1.0, 2.0, 3.0], 0xcd, 0, 0);
    blob[21 + 6] = CLICK_ACTION_PAY;
    assert_eq!(decode_compressed(&blob).unwrap().0.click_action, CLICK_ACTION_PAY);
}

// Local ids are recycled by the sim, so a stale parent link can close a
// cycle. The position walks used to recurse on parent_id with no cap and
// overflowed the stack - an abort of the whole app, not a caught panic.
#[test]
fn parent_cycle_yields_no_position_instead_of_overflowing() {
    let mut t = ObjectTable::default();
    t.upsert(ObjectRow { local_id: 1, parent_id: 2, pos: [1.0, 0.0, 0.0], ..Default::default() });
    t.upsert(ObjectRow { local_id: 2, parent_id: 1, pos: [0.0, 1.0, 0.0], ..Default::default() });
    assert_eq!(t.frame_to_region(1, [0.0; 3]), None);
    assert_eq!(t.frame_to_region(2, [0.0; 3]), None);
    assert_eq!(t.region_pos(1), None);
    // Marking one of them an attachment routes through the anchor walk too.
    t.rows.get_mut(&1).unwrap().attachment_state = 5;
    assert_eq!(t.region_pos(1), None);
    assert_eq!(t.region_pos(2), None);
    // A well-formed chain still sums its offsets up to the root.
    t.upsert(ObjectRow { local_id: 10, parent_id: 0, pos: [10.0, 20.0, 30.0], ..Default::default() });
    t.upsert(ObjectRow { local_id: 11, parent_id: 10, pos: [1.0, 2.0, 3.0], ..Default::default() });
    assert_eq!(t.frame_to_region(11, [0.0; 3]), Some([11.0, 22.0, 33.0]));
    assert_eq!(t.frame_to_region(11, [0.5, 0.0, -1.0]), Some([11.5, 22.0, 32.0]));
    // A chain as long as the cap allows still ends at its root; one row
    // more and there is no telling where it ends.
    let mut deep = ObjectTable::default();
    for id in 1..=(PARENT_CHAIN_CAP as u32 + 1) {
        deep.upsert(ObjectRow { local_id: id, parent_id: id - 1, pos: [1.0, 0.0, 0.0], ..Default::default() });
    }
    let cap = PARENT_CHAIN_CAP as u32;
    assert_eq!(deep.frame_to_region(cap, [0.0; 3]), Some([cap as f32, 0.0, 0.0]));
    assert_eq!(deep.frame_to_region(cap + 1, [0.0; 3]), None);
    assert_eq!(deep.region_pos(cap), Some([cap as f32, 0.0, 0.0]));
}

// The nearby list walked up the parents with no cap of its own. A cycle
// that still had a place to be listed at - a worn attachment, put where
// its wearer is - sent it round for ever, with the engine locked.
#[test]
fn parent_cycle_cannot_hang_the_nearby_list() {
    let mut t = ObjectTable::default();
    let wearer = "cc000000-0000-0000-0000-000000000003";
    let here = [100.0, 100.0, 25.0];
    t.note_coarse_agent(wearer, here);
    t.upsert(ObjectRow {
        local_id: 1,
        parent_id: 2,
        attachment_state: 5,
        owner_id: id_bytes(wearer),
        pos: [0.1, 0.0, 0.0],
        ..Default::default()
    });
    t.upsert(ObjectRow { local_id: 2, parent_id: 1, ..Default::default() });
    let listed = t.nearby_for_list(here, 64.0);
    assert!(listed.iter().any(|(row, _)| row.local_id == 1), "the attachment is still listed");
    // A prim that is its own parent is the shortest cycle there is.
    t.upsert(ObjectRow {
        local_id: 3,
        parent_id: 3,
        attachment_state: 5,
        owner_id: id_bytes(wearer),
        ..Default::default()
    });
    assert!(t.nearby_for_list(here, 64.0).iter().any(|(row, _)| row.local_id == 3));
}

// A NaN or an infinity is no position: it is refused where the bytes are
// read, so none reaches a distance, and the lists sort by a total order.
#[test]
fn non_finite_vectors_are_not_positions() {
    let mut data = vec![0u8; 60];
    data[0..4].copy_from_slice(&f32::NAN.to_le_bytes());
    assert_eq!(position_from_object_data(&data), None);
    data[0..4].copy_from_slice(&f32::INFINITY.to_le_bytes());
    assert_eq!(position_from_object_data(&data), None);
    data[0..4].copy_from_slice(&1.5f32.to_le_bytes());
    assert_eq!(position_from_object_data(&data), Some([1.5, 0.0, 0.0]));
}

#[test]
fn compressed_movement_preserves_attachment_parent_link() {
    let mut t = ObjectTable::default();
    t.upsert(ObjectRow {
        local_id: 100,
        pcode: PCODE_AVATAR,
        full_id: id_bytes("aa000000-0000-0000-0000-000000000001"),
        parent_id: 0,
        pos: [200.0, 171.0, 2088.0],
        ..Default::default()
    });
    let (row, true_parent) = decode_compressed(&compressed_blob(
        200,
        [0.1, 0.0, 0.0],
        0xaa,
        0x20,
        100,
    ))
    .expect("attachment with parent");
    assert!(true_parent);
    t.upsert_compressed(row, true_parent);
    let (move_only, false_parent) = decode_compressed(&compressed_blob(
        200,
        [0.2, 0.0, 0.0],
        0xaa,
        0,
        0,
    ))
    .expect("movement without parent field");
    assert!(!false_parent);
    t.upsert_compressed(move_only, false_parent);
    let stored = t.rows.get(&200).expect("attachment row");
    assert_eq!(stored.parent_id, 100, "parent link must survive movement-only updates");
    assert!(t.is_attachment(200));
    let from = [200.1, 171.0, 2088.5];
    assert!(
        t.nearby_for_list(from, 8.0)
            .iter()
            .any(|(r, _)| r.local_id == 200),
        "attachment should stay listable after parent-preserving upsert"
    );
}

const HALF: f32 = std::f32::consts::FRAC_1_SQRT_2;
/// A quarter turn to the left about the vertical: what faced east faces north.
const QUARTER_Z: [f32; 4] = [0.0, 0.0, HALF, HALF];

fn near(got: [f32; 3], want: [f32; 3]) -> bool {
    got.iter().zip(want).all(|(g, w)| (g - w).abs() < 0.01)
}

fn floats(values: &[f32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// Four numbers of -1..1 as the 16-bit steps a movement update sends.
fn steps(q: [f32; 4]) -> Vec<u8> {
    q.iter().flat_map(|c| ((((c + 1.0) / 2.0) * 65535.0).round() as u16).to_le_bytes()).collect()
}

#[test]
fn a_kept_rotation_turns_a_vector_as_its_quaternion_does() {
    let east = [1.0, 0.0, 0.0];
    let north = [0.0, 1.0, 0.0];
    let up = [0.0, 0.0, 1.0];
    let turned = |q: [f32; 4], v: [f32; 3]| rotate(pack_rot(q), v);
    assert!(near(turned(QUARTER_Z, east), north));
    assert!(near(turned(QUARTER_Z, north), [-1.0, 0.0, 0.0]));
    assert!(near(turned(QUARTER_Z, up), up));
    assert!(near(turned([HALF, 0.0, 0.0, HALF], north), up), "a quarter turn about east");
    assert!(near(turned([0.0, HALF, 0.0, HALF], up), east), "a quarter turn about north");
    // An axis of its own, a third of a turn: east to north to up to east.
    assert!(near(turned([0.5, 0.5, 0.5, 0.5], east), north));
    assert!(near(turned([0.5, 0.5, 0.5, 0.5], [3.0, -2.0, 7.0]), [7.0, 3.0, -2.0]));
    // The same turn said with a negative w, and with numbers of another length.
    assert!(near(turned([0.0, 0.0, -HALF, -HALF], east), north));
    assert!(near(turned([0.0, 0.0, 3.0, 3.0], east), north));
    assert!(near(turned([0.0, 0.0, HALF, -HALF], east), [0.0, -1.0, 0.0]), "a quarter turn the other way");
    // Half a turn has no w left at all.
    assert!(near(turned([0.0, 0.0, 1.0, 0.0], [1.0, 2.0, 3.0]), [-1.0, -2.0, 3.0]));
    // About an axis between two others, the steps kept come out a hair
    // over one in length: still half a turn, east and north changing places.
    assert!(near(turned([HALF, HALF, 0.0, 0.0], [1.0, 2.0, 3.0]), [2.0, 1.0, -3.0]));
    // Each number is kept as the step nearest to it.
    assert_eq!(pack_rot(QUARTER_Z), [0, 0, 23170]);
    // No turn is kept as three zeros and leaves a vector as it was, to the bit.
    assert_eq!(pack_rot([0.0, 0.0, 0.0, 1.0]), [0; 3]);
    assert_eq!(rotate([0; 3], [1.5, -2.25, 1020.125]), [1.5, -2.25, 1020.125]);
    // What is no rotation is no turn.
    assert_eq!(pack_rot([0.0; 4]), [0; 3]);
    assert_eq!(pack_rot([f32::NAN, 0.0, 0.0, 1.0]), [0; 3]);
    assert_eq!(pack_rot([0.0, f32::INFINITY, 0.0, 1.0]), [0; 3]);
}

#[test]
fn a_full_update_keeps_its_rotation_after_the_acceleration() {
    // Position, velocity, acceleration, rotation, angular velocity: every
    // number its own, so a read from the wrong place is a wrong answer.
    let object = floats(&[1.0, 2.0, 3.0, 0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.0, 0.0, HALF, 0.7, 0.8, 0.9]);
    assert_eq!(object.len(), 60);
    let quarter = |data: &[u8]| {
        let q = rotation_from_object_data(data).expect("a rotation");
        near([q[0], q[1], q[2]], [0.0, 0.0, HALF]) && (q[3] - HALF).abs() < 0.01
    };
    assert!(quarter(&object));
    let mut avatar = floats(&[0.0, 0.0, 1.0, 20.0]);
    avatar.extend_from_slice(&object);
    assert!(quarter(&avatar), "the collision plane comes first");
    let (mut object124, mut avatar140) = (object.clone(), avatar.clone());
    object124.resize(124, 0);
    avatar140.resize(140, 0);
    assert!(quarter(&object124) && quarter(&avatar140));
    // The 16-bit forms: three steps each of position, velocity and
    // acceleration, then four of rotation.
    let mut short = vec![0x11u8; 18];
    short.extend_from_slice(&steps(QUARTER_Z));
    short.resize(32, 0x22);
    assert!(quarter(&short));
    let mut short_avatar = vec![0x33u8; 16];
    short_avatar.extend_from_slice(&short);
    assert!(quarter(&short_avatar));
    // A length that is no form has no rotation either.
    assert_eq!(rotation_from_object_data(&[0u8; 44]), None);
    // Three numbers a hair over one in length - the sender's rounding -
    // leave a w of nothing, not one that is no number.
    let over = floats(&[1.0, 2.0, 3.0, 0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.0, 0.0, 1.0000001, 0.7, 0.8, 0.9]);
    assert_eq!(rotation_from_object_data(&over).expect("a rotation")[3], 0.0);
}

#[test]
fn a_compressed_update_keeps_its_rotation_after_the_position() {
    let mut blob = compressed_blob(7, [1.0, 2.0, 3.0], 0xcd, 0, 0);
    blob[28..40].copy_from_slice(&floats(&[0.5, 0.25, 0.125])); // Scale
    blob[52..64].copy_from_slice(&floats(&[0.0, 0.0, HALF]));
    let (row, _) = decode_compressed(&blob).expect("decoded");
    assert_eq!(row.rot, pack_rot(QUARTER_Z));
    // A rotation that is no number is no turn, and the object is kept.
    blob[52..56].copy_from_slice(&f32::NAN.to_le_bytes());
    let (row, _) = decode_compressed(&blob).expect("still an object");
    assert_eq!((row.rot, row.pos), ([0; 3], [1.0, 2.0, 3.0]));
}

/// An ImprovedTerseObjectUpdate blob: `plane` says an avatar's form.
fn terse_blob(local_id: u32, plane: bool, pos: [f32; 3], rot: [f32; 4]) -> Vec<u8> {
    let mut b = local_id.to_le_bytes().to_vec();
    b.push(0); // State
    b.push(plane as u8);
    if plane {
        b.extend_from_slice(&floats(&[0.0, 0.0, 1.0, 20.0]));
    }
    b.extend_from_slice(&floats(&pos));
    b.extend_from_slice(&[0x11; 12]); // velocity, acceleration
    b.extend_from_slice(&steps(rot));
    b.extend_from_slice(&[0x22; 6]); // angular velocity
    b
}

#[test]
fn a_movement_update_keeps_its_rotation_after_the_acceleration() {
    let turned = |rot: Option<[i16; 3]>| rotate(rot.expect("a rotation"), [1.0, 0.0, 0.0]);
    let object = terse_blob(42, false, [128.0, 235.0, 1020.0], QUARTER_Z);
    assert_eq!(object.len(), 44);
    let (id, pos, rot) = decode_terse_improved(&object).expect("an object's form");
    assert_eq!((id, pos), (42, [128.0, 235.0, 1020.0]));
    assert!(near(turned(rot), [0.0, 1.0, 0.0]));
    let avatar = terse_blob(43, true, [1.0, 2.0, 3.0], [0.0, 0.0, HALF, -HALF]);
    assert_eq!(avatar.len(), 60);
    let (id, pos, rot) = decode_terse_improved(&avatar).expect("an avatar's form");
    assert_eq!((id, pos), (43, [1.0, 2.0, 3.0]));
    assert!(near(turned(rot), [0.0, -1.0, 0.0]), "the collision plane comes first, and w may be negative");
    // Cut anywhere inside the rotation, the place still counts and the turn does not.
    let (_, pos, rot) = decode_terse_improved(&object[..37]).expect("a place");
    assert_eq!((pos, rot), ([128.0, 235.0, 1020.0], None));
    // One that ends with its rotation says it.
    let (_, _, rot) = decode_terse_improved(&object[..38]).expect("a place");
    assert!(near(turned(rot), [0.0, 1.0, 0.0]));
    // Each of the four steps is its own number: a quarter turn about east takes north up.
    let about_east = terse_blob(44, false, [1.0, 2.0, 3.0], [HALF, 0.0, 0.0, HALF]);
    let (_, _, rot) = decode_terse_improved(&about_east).expect("an object's form");
    assert!(near(rotate(rot.expect("a rotation"), [0.0, 1.0, 0.0]), [0.0, 0.0, 1.0]));
}

// A child's place is given in its root's frame: a root that is turned
// turns it too. Added on as it stood, something ten metres from the root
// of a linkset turned half way round was listed twenty metres from where
// it is.
#[test]
fn what_hangs_on_a_turned_root_is_where_the_turn_puts_it() {
    let mut t = ObjectTable::default();
    let quarter = pack_rot(QUARTER_Z);
    t.upsert(ObjectRow { local_id: 1, pos: [100.0, 100.0, 20.0], rot: quarter, ..Default::default() });
    t.upsert(ObjectRow { local_id: 2, parent_id: 1, pos: [10.0, 0.0, 0.0], rot: quarter, ..Default::default() });
    t.upsert(ObjectRow { local_id: 3, parent_id: 2, pos: [1.0, 0.0, 0.5], ..Default::default() });
    // The root stands where it says, however it is turned.
    assert_eq!(t.region_pos(1), Some([100.0, 100.0, 20.0]));
    assert!(near(t.region_pos(2).unwrap(), [100.0, 110.0, 20.0]));
    // Each level turns what hangs below it: the child's own turn moves
    // the grandchild, not the child.
    assert!(near(t.region_pos(3).unwrap(), [99.0, 110.0, 20.5]));
    // The list measures to the same places.
    let (entries, _) = t.nearby_list_entries([100.0, 110.0, 20.0], 5.0, ListFilters::default());
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["children"][0]["localId"], 2);
    assert_eq!(entries[0]["children"][0]["distance"], 0.0);
}

#[test]
fn a_seated_resident_is_where_the_seat_puts_them() {
    let mut t = ObjectTable::default();
    let rider = "bb000000-0000-0000-0000-000000000002";
    t.upsert(ObjectRow { local_id: 1, pos: [100.0, 100.0, 20.0], rot: pack_rot(QUARTER_Z), ..Default::default() });
    t.upsert(ObjectRow {
        local_id: 9,
        pcode: PCODE_AVATAR,
        full_id: id_bytes(rider),
        parent_id: 1,
        pos: [2.0, 0.0, 1.0],
        // How the rider is turned on the seat does not move them.
        rot: pack_rot([HALF, 0.0, 0.0, HALF]),
        ..Default::default()
    });
    assert!(near(t.agent_region_pos(rider).unwrap(), [100.0, 102.0, 21.0]));
    assert!(near(t.resident_region_pos(rider).unwrap(), [100.0, 102.0, 21.0]));
    // The same for a place given in the seat's frame, before the rider has a row.
    assert!(near(t.frame_to_region(1, [2.0, 0.0, 1.0]).unwrap(), [100.0, 102.0, 21.0]));
    // What the rider wears is put where the rider is, as far from them as it says...
    t.upsert(ObjectRow {
        local_id: 20,
        parent_id: 9,
        attachment_state: 0x31,
        pos: [0.0, 0.0, 0.5],
        rot: pack_rot(QUARTER_Z),
        ..Default::default()
    });
    t.upsert(ObjectRow { local_id: 21, parent_id: 20, pos: [0.2, 0.0, 0.0], ..Default::default() });
    assert!(near(t.region_pos(20).unwrap(), [100.0, 102.0, 21.5]));
    // ...and its links hang on it as it is turned.
    assert!(near(t.region_pos(21).unwrap(), [100.0, 102.2, 21.5]));
    // The seat turns half way round: everybody on it goes with it.
    t.update_movement(1, [100.0, 100.0, 20.0], Some(pack_rot([0.0, 0.0, 1.0, 0.0])));
    assert!(near(t.agent_region_pos(rider).unwrap(), [98.0, 100.0, 21.0]));
    // A movement update too short to say how the seat is turned leaves the turn be.
    t.update_movement(1, [50.0, 100.0, 20.0], None);
    assert!(near(t.agent_region_pos(rider).unwrap(), [48.0, 100.0, 21.0]));
    // A full update says it anew.
    t.upsert(ObjectRow { local_id: 1, pos: [50.0, 100.0, 20.0], ..Default::default() });
    assert!(near(t.agent_region_pos(rider).unwrap(), [52.0, 100.0, 21.0]));
}

// A resident's row says where on the seat they sit. With the seat not
// held that is no place in the region, and what they wore was listed
// near the region's corner.
#[test]
fn what_is_worn_on_a_seat_not_held_is_not_put_at_the_corner() {
    let mut t = ObjectTable::default();
    let wearer = "bb000000-0000-0000-0000-000000000002";
    t.upsert(ObjectRow {
        local_id: 9,
        pcode: PCODE_AVATAR,
        full_id: id_bytes(wearer),
        parent_id: 77,
        pos: [0.5, 0.0, 1.0],
        ..Default::default()
    });
    // One worn thing hangs on the wearer's row, the other is known as
    // theirs by its owner alone.
    t.upsert(ObjectRow { local_id: 20, parent_id: 9, pos: [0.0, 0.0, 0.5], ..Default::default() });
    t.upsert(ObjectRow {
        local_id: 30,
        attachment_state: 0x31,
        owner_id: id_bytes(wearer),
        pos: [0.0, 0.25, 0.0],
        ..Default::default()
    });
    assert_eq!((t.region_pos(20), t.region_pos(30)), (None, None));
    assert_eq!(t.region_pos_for_list(30), None);
    // The radar knows roughly where the wearer is.
    t.note_coarse_agent(wearer, [100.0, 102.0, 21.0]);
    assert_eq!(t.region_pos(20), Some([100.0, 102.0, 21.5]));
    assert_eq!(t.region_pos(30), Some([100.0, 102.25, 21.0]));
    // The seat arrives, and the row is exact again.
    t.upsert(ObjectRow { local_id: 77, pos: [50.0, 60.0, 20.0], ..Default::default() });
    assert_eq!(t.region_pos(20), Some([50.5, 60.0, 21.5]));
    // Somebody the table holds no row of is where the radar says, too.
    let other = "dd000000-0000-0000-0000-000000000004";
    t.upsert(ObjectRow {
        local_id: 40,
        attachment_state: 0x31,
        owner_id: id_bytes(other),
        pos: [0.0, 0.0, 1.0],
        ..Default::default()
    });
    assert_eq!(t.region_pos(40), None);
    t.note_coarse_agent(other, [10.0, 20.0, 30.0]);
    assert_eq!(t.region_pos(40), Some([10.0, 20.0, 31.0]));
}

// Every update says where its object is worn, and a zero says nowhere.
// Kept only when it was not a zero, the mark outlived the wearing:
// something taken off and left on the ground stayed worn, was left out
// of the list with the attachments and had no place of its own.
#[test]
fn what_is_dropped_from_where_it_was_worn_is_on_the_ground() {
    let mut t = ObjectTable::default();
    let wearer = "cc000000-0000-0000-0000-000000000003";
    t.upsert(ObjectRow {
        local_id: 9,
        full_id: id_bytes(wearer),
        pcode: PCODE_AVATAR,
        pos: [100.0, 100.0, 21.0],
        ..Default::default()
    });
    let worn = ObjectRow { local_id: 20, full_id: [0xA1; 16], parent_id: 9, attachment_state: 0x31, pos: [0.0, 0.0, 0.5], ..Default::default() };
    t.upsert(worn);
    assert!(t.is_attachment(20));
    assert_eq!(t.region_pos(20), Some([100.0, 100.0, 21.5]));
    // Dropped: no parent, no attachment point, a place of its own.
    t.upsert(ObjectRow { local_id: 20, full_id: [0xA1; 16], pos: [50.0, 60.0, 20.0], ..Default::default() });
    assert!(!t.is_attachment(20));
    assert_eq!(t.region_pos(20), Some([50.0, 60.0, 20.0]));
    let (entries, _) = t.nearby_list_entries([50.0, 60.0, 20.0], 5.0, ListFilters::default());
    assert_eq!(entries.len(), 1, "listed with what stands on the ground");
    // An update with no place to read says the same of its object.
    t.upsert(ObjectRow { local_id: 30, attachment_state: 0x31, owner_id: id_bytes(wearer), ..Default::default() });
    assert!(t.is_attachment(30));
    t.merge_partial(30, 0, 0, 0, 0);
    assert!(!t.is_attachment(30));
}

// A full region is a hundred thousand rows: what a row weighs is what
// the table weighs.
#[test]
fn a_row_has_not_grown() {
    let size = std::mem::size_of::<ObjectRow>();
    assert!(size <= 112, "{size} bytes");
}
