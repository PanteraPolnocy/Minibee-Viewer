use super::*;

fn words() -> HashMap<String, Value> {
    let mut m = HashMap::new();
    m.insert("friends.offered".to_string(), json!("{name} offered a friendship card."));
    m.insert(
        "im.members".to_string(),
        json!({ "one": "{count} member", "other": "{count} members" }),
    );
    m
}

#[test]
fn fill_replaces_named_placeholders_and_leaves_the_rest() {
    let args = json!({ "name": "Ruth", "metres": 12, "gone": null });
    assert_eq!(fill("{name} is {metres} m away", &args), "Ruth is 12 m away");
    assert_eq!(fill("{name} {unknown} {gone}", &args), "Ruth {unknown} {gone}");
    assert_eq!(fill("a { b } c {} d {", &args), "a { b } c {} d {");
    assert_eq!(fill("no placeholders", &json!(null)), "no placeholders");
}

#[test]
fn a_line_is_looked_up_by_key_with_english_plural_rules() {
    let w = words();
    assert_eq!(line_from(&w, "friends.offered", &json!({ "name": "Bob" })), "Bob offered a friendship card.");
    assert_eq!(line_from(&w, "im.members", &json!({ "count": 1 })), "1 member");
    assert_eq!(line_from(&w, "im.members", &json!({ "count": 0 })), "0 members");
    assert_eq!(line_from(&w, "im.members", &json!({ "count": 5 })), "5 members");
    assert_eq!(line_from(&w, "im.members", &json!({})), "{count} members");
    // a key nobody defined shows itself
    assert_eq!(line_from(&w, "nope.missing", &json!({})), "nope.missing");
}

#[test]
fn the_bundled_english_is_there() {
    assert!(english().len() > 100, "src/lang/en.json did not parse or is nearly empty");
    assert_eq!(english_line("common.cancel", &json!({})), "Cancel");
    assert_eq!(UiText::new("nope.missing", json!({})).text, "nope.missing");
}

#[test]
fn a_line_carries_key_text_and_args_in_every_shape() {
    let line = UiText { key: "friends.offered".into(), text: "Bob offered a friendship card.".into(), args: json!({ "name": "Bob" }) };
    let v = line.value();
    assert_eq!(v["key"], "friends.offered");
    assert_eq!(v["text"], "Bob offered a friendship card.");
    assert_eq!(v["args"]["name"], "Bob");

    let mut payload = json!({ "kind": "system" });
    line.fields(&mut payload, "text");
    assert_eq!(payload["text"], "Bob offered a friendship card.");
    assert_eq!(payload["textKey"], "friends.offered");
    assert_eq!(payload["textArgs"]["name"], "Bob");
    assert_eq!(payload["kind"], "system");

    let err = line.err();
    assert!(err.starts_with('{'));
    assert_eq!(UiText::decode(&err), Some(line.clone()));
    assert_eq!(plain(&err), "Bob offered a friendship card.");
    assert_eq!(plain("plain words"), "plain words");
    assert!(UiText::decode("plain words").is_none());
}

#[test]
fn non_object_args_count_as_none() {
    let line = UiText::new("common.cancel", Value::Null);
    assert_eq!(line.args, json!({}));
    assert_eq!(ui_err("common.cancel", json!([1, 2])), line.err());
    assert_eq!(ui_text("common.cancel", json!(7))["args"], json!({}));
}
