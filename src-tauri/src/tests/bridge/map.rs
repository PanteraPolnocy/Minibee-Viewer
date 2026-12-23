use super::*;

#[test]
fn region_name_extracted_from_jsonp() {
    assert_eq!(parse_region_cap_js("var region = 'Natoma';").as_deref(), Some("Natoma"));
    assert_eq!(parse_region_cap_js(r#"var region="Da Boom";"#).as_deref(), Some("Da Boom"));
    assert_eq!(parse_region_cap_js("no region here"), None);
}

#[test]
fn region_coords_parsed_and_error_rejected() {
    assert_eq!(parse_region_coords_cap_js(r#"{'x':1000,'y':1001}"#), Some((1000, 1001)));
    assert_eq!(parse_region_coords_cap_js(r#"{"error":true}"#), None);
    assert_eq!(parse_region_coords_cap_js("garbage"), None);
}

#[test]
fn destinations_above_the_setting_are_left_out() {
    let feed = json!([
        { "name": "Park", "maturity": "G" },
        { "name": "Club", "maturity": "m" },
        { "name": "Den", "maturity": "Adult" },
        { "name": "Unrated" }
    ]);
    let names = |v: &Value| -> Vec<String> {
        v.as_array().unwrap().iter().map(|d| d["name"].as_str().unwrap().to_string()).collect()
    };
    let (kept, dropped) = destinations_within(feed.clone(), Maturity::General);
    assert_eq!(names(&kept), ["Park", "Unrated"]);
    assert_eq!(dropped, 2);
    let (kept, dropped) = destinations_within(feed.clone(), Maturity::Moderate);
    assert_eq!(names(&kept), ["Park", "Club", "Unrated"]);
    assert_eq!(dropped, 1);
    let (kept, dropped) = destinations_within(feed.clone(), Maturity::Adult);
    assert_eq!(kept, feed);
    assert_eq!(dropped, 0);
    // Not a list: handed back untouched.
    let odd = json!({ "items": 3 });
    assert_eq!(destinations_within(odd.clone(), Maturity::General), (odd, 0));
}

#[test]
fn a_failed_lookup_keeps_its_fields_and_carries_the_key() {
    let v = failed(region_not_found(), json!({ "gridX": 1000, "gridY": 1001 }));
    // The words stay exactly as the frontend matches them; the key rides beside.
    assert_eq!(v["error"], "region not found");
    assert_eq!(v["errorKey"], "map.regionNotFound");
    assert_eq!(v["errorArgs"], json!({}));
    assert_eq!(v["gridX"], 1000);
    assert_eq!(v["gridY"], 1001);
}

#[test]
fn cap_coords_grid_index_branch() {
    // Small values come in as grid indices already.
    let g = cap_coords_to_grid(1000, 1001);
    assert_eq!((g.grid_x, g.grid_y), (1000, 1001));
}

#[test]
fn cap_coords_global_metres_branch() {
    // Large values are global metres, so divide by the region width.
    let g = cap_coords_to_grid(256000, 256256);
    assert_eq!((g.grid_x, g.grid_y), (1000, 1001));
}

#[test]
fn a_found_region_carries_both_kinds_of_coordinates() {
    let v = found_region("Da Boom", 1000, 1001, Some(13));
    assert_eq!(v["name"], "Da Boom");
    assert_eq!((v["gridX"].as_i64(), v["gridY"].as_i64()), (Some(1000), Some(1001)));
    assert_eq!((v["globalX"].as_i64(), v["globalY"].as_i64()), (Some(256000), Some(256256)));
    assert!(v.get("offline").is_none(), "a running region is not marked");
    assert!(v.get("error").is_none());
    // The map lists a region that is down with its own access code.
    assert_eq!(found_region("Da Boom", 1000, 1001, Some(254))["offline"], true);
    // The web lookups say nothing about a region's state.
    assert!(found_region("Da Boom", 1000, 1001, None).get("offline").is_none());
}

fn block(name: &str, x: i64, y: i64, access: i64) -> Value {
    json!({ "gridX": x, "gridY": y, "name": name, "access": access, "regionFlags": 0, "agents": 0 })
}

#[test]
fn the_sims_map_names_the_region_whatever_the_case() {
    let blocks = vec![block("Coral Reach", 1100, 1050, 13)];
    let found = MapNameAnswer::Found { name: "Coral Reach".into(), grid_x: 1100, grid_y: 1050, access: 13 };
    assert_eq!(map_name_answer("Coral Reach", &blocks), Some(found.clone()));
    assert_eq!(map_name_answer("  coral REACH ", &blocks), Some(found.clone()));
    // A name search answers with everything that begins that way, then
    // closes with an empty block; the exact name is the one that counts,
    // wherever in the batch it comes.
    let many = vec![
        block("Coral Reach Annex", 1102, 1050, 13),
        block("", 0, 0, 255),
        block("Coral Reach", 1100, 1050, 13),
    ];
    assert_eq!(map_name_answer("coral reach", &many), Some(found));
}

#[test]
fn the_closing_block_without_the_name_means_no_such_region() {
    assert_eq!(map_name_answer("Nowhere At All", &[block("", 0, 0, 255)]), Some(MapNameAnswer::NotFound));
    // Only longer names matched: still not this one.
    let near = vec![block("Coral Reach Annex", 1102, 1050, 13), block("", 0, 0, 255)];
    assert_eq!(map_name_answer("Coral Reach", &near), Some(MapNameAnswer::NotFound));
    // The mark is the same mark with the searched name written on it...
    assert_eq!(map_name_answer("Coral Reach", &[block("Coral Reach", 0, 0, 255)]), Some(MapNameAnswer::NotFound));
    // ...and wherever it is put: a block with no region behind it is never the region.
    assert_eq!(map_name_answer("Coral Reach", &[block("Coral Reach", 1100, 1050, 255)]), Some(MapNameAnswer::NotFound));
    assert_eq!(map_name_answer("Coral Reach", &[block("", 0, 0, 0)]), Some(MapNameAnswer::NotFound));
}

#[test]
fn blocks_about_something_else_leave_the_question_open() {
    // An area of the map arriving while the name is being looked up.
    let area = vec![block("Da Boom", 1000, 1000, 13), block("Ahern", 997, 1002, 13)];
    assert_eq!(map_name_answer("Coral Reach", &area), None);
    // The first half of an answer, before its closing block.
    assert_eq!(map_name_answer("Coral Reach", &[block("Coral Reach Annex", 1102, 1050, 13)]), None);
    assert_eq!(map_name_answer("Coral Reach", &[]), None);
    assert_eq!(map_name_answer("   ", &[block("", 0, 0, 255)]), None, "nothing was asked");
    // A nameless block somewhere on the map is not the closing mark.
    assert_eq!(map_name_answer("Coral Reach", &[block("", 1100, 1051, 13)]), None);
    // ...unless the region happens to be in that area.
    let lucky = vec![block("Da Boom", 1000, 1000, 13), block("Coral Reach", 1100, 1050, 13)];
    assert!(matches!(map_name_answer("Coral Reach", &lucky), Some(MapNameAnswer::Found { grid_x: 1100, .. })));
}

#[test]
fn the_closing_mark_is_not_drawn_as_a_tile() {
    let mut answer = json!([block("Coral Reach", 1100, 1050, 13), block("", 0, 0, 255)]);
    without_search_marks(&mut answer);
    assert_eq!(answer, json!([block("Coral Reach", 1100, 1050, 13)]));
    // The mark alone leaves nothing to draw.
    let mut none = json!([block("Coral Reach", 0, 0, 255)]);
    without_search_marks(&mut none);
    assert_eq!(none, json!([]));
    // An area of the map is handed on as it came.
    let area = json!([block("Da Boom", 1000, 1000, 13), block("Ahern", 997, 1002, 254)]);
    let mut same = area.clone();
    without_search_marks(&mut same);
    assert_eq!(same, area);
    // Not a list of blocks: left alone.
    let mut odd = json!({ "gridX": 0, "gridY": 0 });
    without_search_marks(&mut odd);
    assert_eq!(odd, json!({ "gridX": 0, "gridY": 0 }));
}

#[tokio::test]
async fn the_map_is_asked_again_before_a_region_is_said_not_to_exist() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let found = MapNameAnswer::Found { name: "Coral Reach".into(), grid_x: 1100, grid_y: 1050, access: 13 };
    // What the map says, ask after ask, and how often it was asked.
    async fn run(script: &[Option<MapNameAnswer>]) -> (Option<MapNameAnswer>, usize) {
        let asked = AtomicUsize::new(0);
        let answer = asked_again_before_no(|| async {
            let turn = asked.fetch_add(1, Ordering::SeqCst);
            script.get(turn).cloned().flatten()
        })
        .await;
        (answer, asked.load(Ordering::SeqCst))
    }
    // The region, or silence: taken as it comes.
    assert_eq!(run(&[Some(found.clone())]).await, (Some(found.clone()), 1));
    assert_eq!(run(&[None]).await, (None, 1));
    // "No such region" because the part of the answer naming it went
    // astray: the second answer is the one that counts.
    assert_eq!(run(&[Some(MapNameAnswer::NotFound), Some(found.clone())]).await, (Some(found), 2));
    // Said twice, it is the map's word - and it is not asked a third time.
    assert_eq!(
        run(&[Some(MapNameAnswer::NotFound), Some(MapNameAnswer::NotFound), None]).await,
        (Some(MapNameAnswer::NotFound), 2)
    );
    // Silence the second time leaves the first answer standing.
    assert_eq!(run(&[Some(MapNameAnswer::NotFound), None]).await, (Some(MapNameAnswer::NotFound), 2));
}

#[test]
fn a_region_that_is_down_is_found_and_said_to_be_down() {
    let answer = map_name_answer("Sleepy", &[block("Sleepy", 900, 900, 254)]).unwrap();
    let MapNameAnswer::Found { name, grid_x, grid_y, access } = answer else { panic!("found") };
    assert_eq!(found_region(&name, grid_x, grid_y, Some(access))["offline"], true);
}

#[test]
fn a_refusal_is_not_an_answer() {
    // What a lookup address that was retired answers every name with:
    // neither coordinates nor the service's own "no such region".
    let refusal = "Invalid Capability ID.";
    assert_eq!(parse_region_coords_cap_js(refusal), None);
    assert!(!says_no_such_region(refusal));
    assert_eq!(parse_region_cap_js(refusal), None);
    // The service's real "no such region".
    assert!(says_no_such_region("var coords = {'error' : true };"));
    assert_eq!(parse_region_coords_cap_js("var coords = {'error' : true };"), None);
    // And a real answer.
    assert!(!says_no_such_region("var coords = {'x' : 1100, 'y' : 1050 };"));
    assert_eq!(parse_region_coords_cap_js("var coords = {'x' : 1100, 'y' : 1050 };"), Some((1100, 1050)));
}

#[test]
fn every_web_lookup_is_asked_over_tls() {
    let by_position = region_name_lookup_urls(1000, 1001);
    let by_name = region_coords_lookup_urls("Da Boom");
    for url in by_position.iter().chain(by_name.iter()) {
        assert!(url.starts_with("https://"), "{url}");
    }
    // The question travels in the address itself, name escaped.
    assert!(by_position[1].ends_with("?var=region&grid_x=1000&grid_y=1001"), "{}", by_position[1]);
    assert!(by_name[1].ends_with("?var=coords&sim_name=Da%20Boom"), "{}", by_name[1]);
    // What the service answers a position with, and an empty one.
    assert_eq!(parse_region_cap_js("var region='Da Boom';").as_deref(), Some("Da Boom"));
    assert_eq!(parse_region_cap_js("var region = {'error' : true };"), None);
    assert!(says_no_such_region("var region = {'error' : true };"));
}

#[tokio::test]
async fn a_lookup_waits_for_the_maps_answer_and_for_nothing_else() {
    let lookups = RegionLookups::default();
    let sent = std::sync::atomic::AtomicUsize::new(0);
    let found = MapNameAnswer::Found { name: "Coral Reach".into(), grid_x: 1100, grid_y: 1050, access: 13 };
    let (answer, ()) = tokio::join!(
        lookups.ask("coral reach", Duration::from_secs(5), || async {
            sent.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }),
        async {
            tokio::time::sleep(Duration::from_millis(20)).await;
            // An area of the map the interface asked for meanwhile: not an answer.
            lookups.settle(&json!([block("Da Boom", 1000, 1000, 13)]));
            tokio::time::sleep(Duration::from_millis(20)).await;
            lookups.settle(&json!([block("Coral Reach", 1100, 1050, 13), block("", 0, 0, 255)]));
        }
    );
    assert_eq!(answer, Some(found));
    assert_eq!(sent.load(std::sync::atomic::Ordering::SeqCst), 1, "asked once");

    // The closing block without the name: there is no such region.
    let (answer, ()) = tokio::join!(
        lookups.ask("Nowhere At All", Duration::from_secs(5), || async {}),
        async {
            tokio::time::sleep(Duration::from_millis(20)).await;
            lookups.settle(&json!([block("", 0, 0, 255)]));
        }
    );
    assert_eq!(answer, Some(MapNameAnswer::NotFound));
}

#[tokio::test]
async fn a_silent_map_leaves_the_question_open() {
    let lookups = RegionLookups::default();
    let answer = lookups.ask("Coral Reach", Duration::from_millis(40), || async {}).await;
    assert_eq!(answer, None, "no answer is not \"no such region\"");
    // What arrives after the wait is over settles nothing and harms nothing...
    lookups.settle(&json!([block("", 0, 0, 255)]));
    lookups.settle(&json!("not blocks at all"));
    // ...and does not leak into the next lookup.
    let next = lookups.ask("Da Boom", Duration::from_millis(40), || async {}).await;
    assert_eq!(next, None);
}

#[tokio::test]
async fn lookups_take_turns() {
    // The reply names no request: with two in flight, the closing block of
    // one would read as "no such region" for the other.
    let lookups = RegionLookups::default();
    let order = std::sync::Mutex::new(Vec::new());
    let first = lookups.ask("Missing", Duration::from_secs(5), || async {
        order.lock().unwrap().push("asked: Missing");
    });
    let second = lookups.ask("Da Boom", Duration::from_secs(5), || async {
        order.lock().unwrap().push("asked: Da Boom");
    });
    let (a, b, ()) = tokio::join!(first, second, async {
        tokio::time::sleep(Duration::from_millis(30)).await;
        order.lock().unwrap().push("map: no such region");
        lookups.settle(&json!([block("", 0, 0, 255)]));
        tokio::time::sleep(Duration::from_millis(30)).await;
        order.lock().unwrap().push("map: Da Boom");
        lookups.settle(&json!([block("Da Boom", 1000, 1000, 13)]));
    });
    assert_eq!(a, Some(MapNameAnswer::NotFound));
    assert!(matches!(b, Some(MapNameAnswer::Found { grid_x: 1000, .. })), "{b:?}");
    assert_eq!(
        *order.lock().unwrap(),
        ["asked: Missing", "map: no such region", "asked: Da Boom", "map: Da Boom"],
        "the second question is not put before the first is answered"
    );
}

#[test]
fn a_tile_nobody_answered_for_is_not_an_empty_tile() {
    let named = tile_row(1000, 1001, Ok(Some("Da Boom".into())));
    assert_eq!((named["name"].as_str(), named["empty"].as_bool(), named["unknown"].as_bool()), (Some("Da Boom"), Some(false), Some(false)));
    // A service looked and found open water.
    let empty = tile_row(5, 6, Ok(None));
    assert_eq!((empty["name"].as_str(), empty["empty"].as_bool(), empty["unknown"].as_bool()), (Some(""), Some(true), Some(false)));
    // No service gave an answer: the map must not draw a hole for that.
    let unknown = tile_row(1000, 1001, Err(()));
    assert_eq!((unknown["name"].as_str(), unknown["empty"].as_bool(), unknown["unknown"].as_bool()), (Some(""), Some(false), Some(true)));
    assert_eq!((unknown["gridX"].as_i64(), unknown["gridY"].as_i64()), (Some(1000), Some(1001)));
}

#[test]
fn a_lookup_nobody_answered_is_not_a_missing_region() {
    let v = failed(region_lookup_failed("Coral Reach"), json!({ "name": "Coral Reach", "unavailable": true }));
    assert_eq!(v["errorKey"], "map.regionLookupFailed");
    assert_eq!(v["errorArgs"]["region"], "Coral Reach");
    assert_eq!(v["unavailable"], true);
    assert!(v["error"].as_str().unwrap().contains("Coral Reach"), "the words name the region");
    assert_ne!(v["errorKey"], failed(region_not_found(), json!({}))["errorKey"]);
}
