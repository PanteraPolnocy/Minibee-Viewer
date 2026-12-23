use super::*;

#[test]
fn rows_keep_scripts_only_sorted() {
    let items = vec![
        json!({ "item_id": "aa000000-0000-0000-0000-000000000001", "type": AT_LSL_TEXT, "asset_id": "BB000000-0000-0000-0000-000000000002", "name": "zeta", "permissions": { "creator_id": "CC000000-0000-0000-0000-000000000003", "last_owner_id": "DD000000-0000-0000-0000-000000000004" } }),
        json!({ "item_id": "aa000000-0000-0000-0000-000000000002", "type": AT_LSL_TEXT, "asset_id": "", "name": "Alpha" }),
        json!({ "item_id": "aa000000-0000-0000-0000-000000000002", "type": AT_LSL_TEXT, "asset_id": "", "name": "Alpha again" }),
        json!({ "item_id": "aa000000-0000-0000-0000-000000000003", "type": 3, "asset_id": "", "name": "a landmark" }),
        json!({ "item_id": "not-a-uuid", "type": AT_LSL_TEXT, "asset_id": "", "name": "broken" }),
    ];
    let rows = script_rows(&items);
    let names: Vec<&str> = rows.iter().map(|r| r["name"].as_str().unwrap()).collect();
    assert_eq!(names, vec!["Alpha", "zeta"]);
    assert_eq!(rows[1]["assetId"], "bb000000-0000-0000-0000-000000000002");
    assert_eq!(rows[1]["creatorId"], "cc000000-0000-0000-0000-000000000003");
    assert_eq!(rows[1]["lastOwnerId"], "dd000000-0000-0000-0000-000000000004");
}

#[test]
fn item_names_are_cleaned_and_capped() {
    assert_eq!(clean_item_name("  My Script  ").unwrap(), "My Script");
    assert_eq!(clean_item_name("a\tb\nc").unwrap(), "abc");
    let empty = clean_item_name("   ").unwrap_err();
    assert_eq!(crate::uitext::plain(&empty), "A name is required");
    assert_eq!(crate::uitext::UiText::decode(&empty).unwrap().key, "err.nameRequired");
    let long = "x".repeat(100);
    assert_eq!(clean_item_name(&long).unwrap().len(), 63);
    // Multi-byte characters get cut on a boundary, not mid-codepoint.
    let uni = "ż".repeat(40);
    let cleaned = clean_item_name(&uni).unwrap();
    assert!(cleaned.len() <= 63 && cleaned.chars().all(|c| c == 'ż'));
}

#[test]
fn diagnostics_split_position_from_text() {
    let d = parse_diagnostic("(24, 9) : ERROR : Syntax error");
    assert_eq!(d["line"], 24);
    assert_eq!(d["column"], 9);
    assert_eq!(d["text"], "ERROR : Syntax error");
    // No parsable position: the raw message survives untouched.
    let d = parse_diagnostic("Compile failed");
    assert_eq!(d["text"], "Compile failed");
    assert!(d.get("line").is_none());
}

#[test]
fn lua_diagnostics_count_lines_from_one_and_name_no_column() {
    let d = parse_diagnostic("script:12: Expected identifier when parsing expression, got '='");
    assert_eq!(d["line"], 11, "0-based for the editor, like the LSL ones");
    assert!(d.get("column").is_none(), "the Lua compiler names none, so none is made up");
    assert_eq!(d["text"], "Expected identifier when parsing expression, got '='");
    // The chunk can be empty or bracketed; the first line is line 0.
    assert_eq!(parse_diagnostic(":1: unexpected symbol")["line"], 0);
    assert_eq!(parse_diagnostic("[string \"main\"]:3: 'end' expected")["line"], 2);
    // A text that only looks a little like it is left alone...
    for raw in ["Compile failed: out of memory", "note: 12 warnings", "a:b: c", "::", "x:-3: y"] {
        let d = parse_diagnostic(raw);
        assert_eq!(d["text"], raw, "{raw}");
        assert!(d.get("line").is_none(), "{raw}");
    }
    // ...and an LSL message is never read as a Lua one.
    let d = parse_diagnostic("(3, 0) : ERROR : Name not defined within scope : x:7: y");
    assert_eq!(d["line"], 3);
    assert_eq!(d["column"], 0);
    // A line number too long to be one is not a number at all.
    assert!(parse_diagnostic("s:99999999999999999999999: x").get("line").is_none());
}

#[test]
fn rows_say_what_language_and_machine_a_script_is() {
    let id = |n: u8| format!("aa000000-0000-0000-0000-0000000000{n:02}");
    let items = vec![
        // Flags carry more than the language; only the low byte counts.
        json!({ "item_id": id(1), "type": AT_LSL_TEXT, "name": "a lsl", "flags": 0x100 }),
        json!({ "item_id": id(2), "type": AT_LSL_TEXT, "name": "b lua", "flags": 0x101, "script": { "runtime": "luau" } }),
        json!({ "item_id": id(3), "type": AT_LSL_TEXT, "name": "c lsl on luau", "flags": 0, "metadata": { "script": { "runtime": "Luau" } } }),
        json!({ "item_id": id(4), "type": AT_LSL_TEXT, "name": "d old", "flags": "0", "script": { "runtime": "lsl2" } }),
        json!({ "item_id": id(5), "type": AT_LSL_TEXT, "name": "e bare" }),
    ];
    let rows = script_rows(&items);
    let facts: Vec<(bool, &str)> = rows
        .iter()
        .map(|r| (r["lua"].as_bool().unwrap(), r["runtime"].as_str().unwrap()))
        .collect();
    assert_eq!(facts, vec![(false, ""), (true, "luau"), (false, "luau"), (false, "lsl2"), (false, "")]);
}

#[test]
fn a_script_is_compiled_for_the_machine_it_belongs_on() {
    const LSL: &str = "default\n{\n    state_entry() { llSay(0, \"hi\"); }\n}\n";
    const LUA: &str = "function LLEvents.touch_start(n)\n    ll.Say(0, \"hi\")\nend\n";
    // A Lua script has one machine, whatever the Mono switch says.
    assert_eq!(compile_target(true, "luau", true, LUA), "luau");
    assert_eq!(compile_target(true, "", false, LUA), "luau");
    assert_eq!(compile_target(true, "mono", true, LSL), "luau", "the language is the item's, not the text's");
    // LSL already on Luau stays there.
    assert_eq!(compile_target(false, "luau", true, LSL), "lsl-luau");
    assert_eq!(compile_target(false, "luau", false, LSL), "lsl-luau");
    // LSL on the old machines follows the switch.
    assert_eq!(compile_target(false, "mono", true, LSL), "mono");
    assert_eq!(compile_target(false, "mono", false, LSL), "lsl2");
    assert_eq!(compile_target(false, "lsl2", true, LSL), "mono");
    assert_eq!(compile_target(false, "lsl2", false, LSL), "lsl2");
    // Never compiled: the text decides.
    assert_eq!(compile_target(false, "", true, LSL), "mono");
    assert_eq!(compile_target(false, "", false, LSL), "lsl2");
    assert_eq!(compile_target(false, "", true, LUA), "luau");
    assert_eq!(compile_target(false, "something new", true, LUA), "luau");
    assert_eq!(compile_target(false, "", true, ""), "luau", "nothing in it says LSL");
}

#[test]
fn the_default_state_is_what_marks_lsl() {
    assert!(has_default_state("default { }"));
    assert!(has_default_state("integer x;\ndefault\n\n\t{\n}"));
    assert!(has_default_state("default{state_entry(){}}"));
    assert!(has_default_state("// by default it idles\ndefault {}"), "an earlier mention does not hide the real one");
    assert!(!has_default_state(""));
    assert!(!has_default_state("local default = 3"));
    assert!(!has_default_state("defaults { }"), "the brace has to follow the word");
    assert!(!has_default_state("local t = { default = 1 }"));
}

#[test]
fn format_reindents_by_brace_depth() {
    let src = "default\n{\nstate_entry()\n{\nif (TRUE)\n{\nllOwnerSay(\"hi\");   \n}\n}\n}";
    let want = "default\n{\n    state_entry()\n    {\n        if (TRUE)\n        {\n            llOwnerSay(\"hi\");\n        }\n    }\n}";
    assert_eq!(format_lsl(src), want);
    // Leading closers un-indent their own line ("} else {").
    let src = "default {\ntouch_start(integer n) {\nif (n) {\n} else {\nllSay(0, \"x\");\n}\n}\n}";
    let out = format_lsl(src);
    assert!(out.contains("\n        } else {\n"), "got:\n{out}");
    // Idempotent: formatting twice changes nothing.
    assert_eq!(format_lsl(&out), out);
}

#[test]
fn format_caps_runaway_indentation() {
    // 200 unmatched openers must not indent 800 spaces deep (and a whole
    // file of them must not allocate quadratically).
    let src = "{\n".repeat(200) + "x;";
    let out = format_lsl(&src);
    let last = out.lines().last().unwrap();
    assert_eq!(last.len() - last.trim_start().len(), 32 * 4);
    assert!(out.len() < src.len() * 200);
}

#[test]
fn new_item_name_is_a_wire_text_field() {
    // "Test" is base64-shaped; sent raw, the codec would decode it into
    // three junk bytes. The field must be pre-encoded with its NUL.
    let expected = B64.encode(b"Test\0");
    assert_eq!(vstr("Test"), json!(expected));
    assert_eq!(B64.decode(vstr("Test").as_str().unwrap()).unwrap(), b"Test\0");
}

#[test]
fn format_leaves_strings_and_comments_alone() {
    // Braces inside strings and comments must not shift the indent.
    let src = "default\n{\nstate_entry()\n{\nllSay(0, \"}{}{\"); // }}}\n/* {{{\n   raw comment body\n*/\nllSay(0, \"ok\");\n}\n}";
    let out = format_lsl(src);
    assert!(out.contains("        llSay(0, \"}{}{\"); // }}}"), "got:\n{out}");
    // The block-comment body passes through untouched.
    assert!(out.contains("\n   raw comment body\n"), "got:\n{out}");
    assert!(out.contains("        llSay(0, \"ok\");"), "got:\n{out}");
    // A string spanning lines keeps its inner lines byte-for-byte.
    let src = "default\n{\nstate_entry()\n{\nllSay(0, \"line one\n  spaced line   \n\");\n}\n}";
    let out = format_lsl(src);
    assert!(out.contains("\n  spaced line   \n"), "got:\n{out}");
}

#[test]
fn syntax_transform_flattens_the_llsd_shape() {
    let long = "x".repeat(700);
    let doc = json!({
        "functions": {
            "llOwnerSay": {
                "return": "void",
                "arguments": [ { "msg": { "type": "string", "tooltip": " What to say. " } } ],
                "tooltip": long,
            },
        },
        "events": { "touch_start": { "arguments": [ { "total_number": { "type": "integer" } } ] } },
        "constants": { "TRUE": { "type": "integer", "value": "1" } },
        "types": { "integer": {}, "float": {} },
        "controls": { "if": {}, "for": {} },
    });
    let lang = transform_syntax(&doc);
    assert_eq!(lang["functions"][0]["name"], "llOwnerSay");
    assert_eq!(lang["functions"][0]["args"][0]["name"], "msg");
    assert_eq!(lang["functions"][0]["args"][0]["type"], "string");
    // Descriptions travel whole (the editor's panel scrolls) and trimmed;
    // arguments carry their own.
    assert_eq!(lang["functions"][0]["tooltip"], long);
    assert_eq!(lang["functions"][0]["args"][0]["tooltip"], "What to say.");
    assert_eq!(lang["events"][0]["name"], "touch_start");
    assert_eq!(lang["events"][0]["tooltip"], "");
    assert_eq!(lang["constants"][0]["value"], "1");
    assert_eq!(lang["types"], json!(["float", "integer"]));
    assert_eq!(lang["controls"], json!(["for", "if"]));
}
