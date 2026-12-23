use super::*;

const AGENT: &str = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";

#[test]
fn names_become_safe_filenames() {
    assert_eq!(sanitize_log_name("Pantera Polnocy"), "Pantera Polnocy");
    assert_eq!(sanitize_log_name("a/b\\c:d*e?f\"g<h>i|j"), "a_b_c_d_e_f_g_h_i_j");
    assert_eq!(sanitize_log_name("  ..hidden..  "), "hidden");
    assert_eq!(sanitize_log_name(""), "unnamed");
    assert_eq!(sanitize_log_name("..."), "unnamed");
    assert_eq!(sanitize_log_name("../../evil"), "_.._evil");
    assert_eq!(sanitize_log_name("con"), "_con");
    assert_eq!(sanitize_log_name("COM3"), "_COM3");
    assert_eq!(sanitize_log_name("Console"), "Console");
    assert!(sanitize_log_name(&"x".repeat(300)).len() <= 100);
    // Multi-byte names get cut on a char boundary.
    let cut = sanitize_log_name(&"ż".repeat(80));
    assert!(cut.len() <= 100 && cut.chars().all(|c| c == 'ż'));
}

#[test]
fn device_names_are_caught_with_an_extension_too() {
    assert_eq!(sanitize_log_name("NUL.x"), "_NUL.x");
    assert_eq!(sanitize_log_name("com1.x"), "_com1.x");
    assert_eq!(sanitize_log_name("CON .x"), "_CON .x");
    assert_eq!(sanitize_log_name("con.artist"), "_con.artist");
    assert_eq!(sanitize_log_name("CONIN$"), "_CONIN$");
    assert_eq!(sanitize_log_name("conout$.log"), "_conout$.log");
    assert_eq!(sanitize_log_name("COM\u{b9}"), "_COM\u{b9}");
    assert_eq!(sanitize_log_name("LPT0"), "_LPT0");
    // Longer words that only begin like a device are ordinary names.
    assert_eq!(sanitize_log_name("Console.log"), "Console.log");
    assert_eq!(sanitize_log_name("COM10"), "COM10");
    assert_eq!(sanitize_log_name("Common Room"), "Common Room");
    assert_eq!(sanitize_log_name("nullable.name"), "nullable.name");
    // Multi-byte names are judged without cutting into a character.
    assert_eq!(sanitize_log_name("żż"), "żż");
    assert_eq!(sanitize_log_name("CO\u{17c}1"), "CO\u{17c}1");
}

/// Everything a clean name promises, and that cleaning it again changes nothing.
fn assert_clean_and_stable(name: &str) {
    let edge = |c: char| c == '.' || c.is_whitespace();
    let clean = sanitize_log_name(name);
    assert_eq!(sanitize_log_name(&clean), clean, "cleaned again, {name:?} became another name");
    assert!(!clean.is_empty() && clean.len() <= 100, "{name:?} gave {clean:?}");
    assert!(!clean.starts_with(edge) && !clean.ends_with(edge), "{name:?} gave {clean:?}");
    assert!(!is_device_name(&clean), "{name:?} gave {clean:?}");
    assert!(!clean.chars().any(|c| "/\\:*?\"<>|".contains(c) || c.is_control()), "{name:?} gave {clean:?}");
}

#[test]
fn a_clean_name_stays_as_it_is_when_cleaned_again() {
    let long_device = format!("con.{}", "x".repeat(96));
    let cut_at_a_space = format!("{} tail", "a".repeat(99));
    let cut_at_a_dot = format!("{}.tail", "a".repeat(99));
    let device_after_the_cut = format!("NUL{}x", " ".repeat(97));
    // Letters of three bytes each with a space after every second one:
    // the cut at 100 bytes falls right behind a space.
    let wide_with_spaces = "\u{d55c}\u{ae00} ".repeat(20);
    for name in [
        "Team. .",
        "Wait. . .",
        ". . .x. . .",
        " . ",
        "a. .b",
        "\u{3000}wide\u{3000}",
        "con. .",
        "..con..",
        long_device.as_str(),
        cut_at_a_space.as_str(),
        cut_at_a_dot.as_str(),
        device_after_the_cut.as_str(),
        wide_with_spaces.as_str(),
    ] {
        assert_clean_and_stable(name);
    }
    assert_eq!(sanitize_log_name("Team. ."), "Team");
    assert_eq!(sanitize_log_name("Wait. . ."), "Wait");
    assert_eq!(sanitize_log_name(" . "), "unnamed");
    assert_eq!(sanitize_log_name("con. ."), "_con");
    assert_eq!(sanitize_log_name(&cut_at_a_space), "a".repeat(99));
    assert_eq!(sanitize_log_name(&cut_at_a_dot), "a".repeat(99));
    assert_eq!(sanitize_log_name(&device_after_the_cut), "_NUL");
    assert_eq!(sanitize_log_name(&long_device), format!("_con.{}", "x".repeat(95)));
    assert_eq!(sanitize_log_name(&wide_with_spaces).len(), 97, "the space the cut ended on is gone");
    // And a sweep over names put together from the awkward pieces.
    let pieces = [" ", ".", "a", "\u{17c}", "/", "CON", "\u{3000}", "\t", "_", "nul", "\u{1f41d}", "1"];
    let mut seed: u32 = 0x9e37_79b9;
    let mut next = || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 16) as usize
    };
    for _ in 0..4000 {
        let length = next() % 45;
        let name: String = (0..length).map(|_| pieces[next() % pieces.len()]).collect();
        assert_clean_and_stable(&name);
    }
}

#[test]
fn a_log_the_list_shows_is_read_and_deleted_under_the_name_shown() {
    let base = std::env::temp_dir().join(format!("minibee-loglisted-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let logs = base.join(AGENT).join("logs");
    let dir = logs.join("groups");
    std::fs::create_dir_all(&dir).unwrap();
    // Written by an older build for a group called "Team. .", beside the
    // log of a group called "Team".
    std::fs::write(dir.join("Team..txt"), "[old] from the dotted one\n").unwrap();
    std::fs::write(dir.join("Team.txt"), "[t] from the plain one\n").unwrap();
    let shown: Vec<String> = list_logs(&base).into_iter().map(|row| row.2).collect();
    assert_eq!(shown, vec!["Team", "Team."]);
    let text = |name: &str| -> Vec<String> {
        let page = read_page(&base, AGENT, "groups", name, "", Want::Newest, 20).unwrap();
        page.lines.into_iter().map(|(_, line)| line).collect()
    };
    assert_eq!(text("Team."), vec!["[old] from the dotted one"]);
    assert_eq!(text("Team"), vec!["[t] from the plain one"]);
    // Deleting the one shown deletes that one, and only that one.
    assert_eq!(delete_logs(&base, AGENT, "groups", Some("Team.")).unwrap(), 1);
    assert!(!dir.join("Team..txt").exists());
    assert!(dir.join("Team.txt").is_file());
    // A name that is no file name of the folder finds nothing in it, and
    // nothing outside it.
    std::fs::write(logs.join("outside.txt"), "x\n").unwrap();
    assert!(text("../outside").is_empty());
    assert_eq!(delete_logs(&base, AGENT, "groups", Some("../outside")).unwrap(), 0);
    assert!(logs.join("outside.txt").is_file());
    // A folder that carries such a name is no log: it is neither read
    // nor deleted as one.
    std::fs::create_dir_all(dir.join("Odd..txt")).unwrap();
    assert!(text("Odd.").is_empty());
    assert_eq!(delete_logs(&base, AGENT, "groups", Some("Odd.")).unwrap(), 0);
    assert!(dir.join("Odd..txt").is_dir());
    // Reading what is not there makes no folder for it, and neither
    // does deleting it.
    let nobody = read_page(&base, AGENT, "avatars", "Nobody", "", Want::Newest, 20).unwrap();
    assert!(nobody.lines.is_empty());
    assert!(!logs.join("avatars").exists());
    assert_eq!(delete_logs(&base, AGENT, "avatars", Some("Nobody")).unwrap(), 0);
    assert!(!logs.join("avatars").exists());
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn only_real_uuids_name_account_folders() {
    assert_eq!(canonical_uuid(AGENT).as_deref(), Some(AGENT));
    assert_eq!(
        canonical_uuid("AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE").as_deref(),
        Some(AGENT),
    );
    assert_eq!(canonical_uuid(""), None);
    assert_eq!(canonical_uuid("not-a-uuid"), None);
    assert_eq!(canonical_uuid("00000000-0000-0000-0000-000000000000"), None);
    assert_eq!(canonical_uuid("../../../../../../etc/passwd/aaaaaaaa"), None);
    assert_eq!(canonical_uuid("aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeeg"), None);
    assert_eq!(canonical_uuid("aaaaaaaa/bbbb-cccc-dddd-eeeeeeeeeeee"), None);
}

#[test]
fn traversal_names_stay_inside_the_log_dir() {
    let base = std::env::temp_dir().join(format!("minibee-logtrav-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    append_line(&base, AGENT, "avatars", "../../evil", "x").unwrap();
    assert!(base.join(AGENT).join("logs").join("avatars").join("_.._evil.txt").is_file());
    assert!(!base.join("evil.txt").exists());
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn append_and_usage_work_on_disk() {
    let base = std::env::temp_dir().join(format!("minibee-logtest-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    append_line(&base, AGENT, "avatars", "Some One", "[2026-09-01 12:00] Some One: hi\nthere").unwrap();
    append_line(&base, AGENT, "avatars", "Some One", "[2026-09-01 12:01] Me: hello").unwrap();
    append_line(&base, AGENT, "groups", "Bee Lovers", "[2026-09-01 12:02] Some One: buzz").unwrap();
    // An unknown kind or a non-account agent is refused, not written somewhere surprising.
    let bad_kind = append_line(&base, AGENT, "..", "x", "y").unwrap_err();
    assert_eq!(crate::uitext::plain(&bad_kind), "Bad log target");
    let bad_agent = append_line(&base, "", "avatars", "x", "y").unwrap_err();
    assert_eq!(crate::uitext::plain(&bad_agent), "Bad log account");
    assert_eq!(crate::uitext::UiText::decode(&bad_agent).unwrap().key, "err.badLogAccount");
    assert!(append_line(&base, "../escape/aaaa-bbbb-cccc-dddd-ee", "avatars", "x", "y").is_err());
    let text = std::fs::read_to_string(base.join(AGENT).join("logs/avatars/Some One.txt")).unwrap();
    assert_eq!(text.lines().count(), 2, "embedded newline flattened: {text}");
    let (bytes, files) = usage(&base);
    assert_eq!(files, 2);
    assert!(bytes > 0);
    // The manager sees both files, deletes one by name, then a whole kind.
    let rows = list_logs(&base);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0], (AGENT.into(), "avatars".into(), "Some One".into(), text.len() as u64));
    assert_eq!(delete_logs(&base, AGENT, "avatars", Some("Some One")).unwrap(), 1);
    assert_eq!(delete_logs(&base, AGENT, "groups", None).unwrap(), 1);
    assert!(delete_logs(&base, AGENT, "..", None).is_err());
    assert!(delete_logs(&base, "not-an-account", "avatars", None).is_err());
    assert_eq!(usage(&base).1, 0);
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn lines_written_at_the_same_moment_stay_whole() {
    let base = std::env::temp_dir().join(format!("minibee-logburst-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    // A burst of messages for one conversation, each written by a thread
    // of its own, the way the commands run on the pool.
    let writers: Vec<_> = (0..8)
        .map(|w| {
            let base = base.clone();
            std::thread::spawn(move || {
                for i in 0..25 {
                    let line = format!("[t] writer {w} line {i} {}", "x".repeat(200));
                    append_line(&base, AGENT, "avatars", "Some One", &line).unwrap();
                }
            })
        })
        .collect();
    for writer in writers {
        writer.join().unwrap();
    }
    let text = std::fs::read_to_string(base.join(AGENT).join("logs/avatars/Some One.txt")).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 200);
    let tail = "x".repeat(200);
    let mut seen = std::collections::HashSet::new();
    for line in &lines {
        assert!(line.starts_with("[t] writer ") && line.ends_with(&tail), "a line ran into another: {line}");
        assert!(seen.insert(*line), "a line was written twice: {line}");
    }
    // Each writer's own lines are in the order it wrote them.
    for w in 0..8 {
        let own: Vec<&&str> = lines.iter().filter(|l| l.starts_with(&format!("[t] writer {w} "))).collect();
        let order: Vec<String> = (0..25).map(|i| format!("[t] writer {w} line {i} {tail}")).collect();
        assert_eq!(own.iter().map(|l| l.to_string()).collect::<Vec<_>>(), order);
    }
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn tail_returns_the_last_lines_oldest_first() {
    let base = std::env::temp_dir().join(format!("minibee-logtail-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    for i in 1..=15 {
        append_line(&base, AGENT, "avatars", "Some One", &format!("[t] line {i}")).unwrap();
    }
    let tail = read_tail(&base, AGENT, "avatars", "Some One", 10).unwrap();
    assert_eq!(tail.len(), 10);
    assert_eq!(tail[0], "[t] line 6");
    assert_eq!(tail[9], "[t] line 15");
    // A conversation without a file has no history, quietly, and reading
    // never plants directories.
    assert!(read_tail(&base, AGENT, "avatars", "Nobody", 10).unwrap().is_empty());
    assert!(read_tail(&base, AGENT, "groups", "No Such Group", 10).unwrap().is_empty());
    assert!(!base.join(AGENT).join("logs").join("groups").exists());
    // History written by an older build in the shared folder still shows.
    let legacy_dir = base.join("logs").join("avatars");
    std::fs::create_dir_all(&legacy_dir).unwrap();
    std::fs::write(legacy_dir.join("Old Friend.txt"), "[old] hello\n[old] again\n").unwrap();
    assert_eq!(
        read_tail(&base, AGENT, "avatars", "Old Friend", 10).unwrap(),
        vec!["[old] hello", "[old] again"],
    );
    // Reads carry the same account and kind checks as writes.
    assert!(read_tail(&base, "", "avatars", "x", 5).is_err());
    assert!(read_tail(&base, AGENT, "..", "x", 5).unwrap().is_empty());
    let _ = std::fs::remove_dir_all(&base);
}

/// A page as the places of its lines, which is what the tests compare.
fn places(page: &LogPage) -> Vec<u64> {
    page.lines.iter().map(|(place, _)| *place).collect()
}

#[test]
fn lines_are_read_whole_across_buffer_edges_and_cut_at_the_cap() {
    // A four-byte buffer: every line here crosses at least one refill.
    let data: &[u8] = b"abcdefghij\nxy\n\nz";
    let mut reader = BufReader::with_capacity(4, data);
    let mut buf = Vec::new();
    let mut seen = Vec::new();
    while read_capped_line(&mut reader, &mut buf, 6).unwrap() {
        seen.push(String::from_utf8(buf.clone()).unwrap());
    }
    // The long line keeps its first six bytes, the rest of it is skipped
    // (not read as a line of its own), and a last line without a line
    // break still counts.
    assert_eq!(seen, vec!["abcdef", "xy", "", "z"]);
    assert!(!read_capped_line(&mut reader, &mut buf, 6).unwrap());
}

#[test]
fn pages_are_cut_from_the_end() {
    let base = std::env::temp_dir().join(format!("minibee-logpages-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    for i in 1..=45 {
        append_line(&base, AGENT, "avatars", "Some One", &format!("[t] line {i}")).unwrap();
    }
    let read = |want| read_page(&base, AGENT, "avatars", "Some One", "", want, 20).unwrap();
    // A log opens on its newest page, and that page is a full one.
    let newest = read(Want::Newest);
    assert_eq!((newest.page, newest.pages, newest.matched, newest.total), (3, 3, 45, 45));
    assert_eq!(places(&newest), (26..=45).collect::<Vec<u64>>());
    assert_eq!(newest.lines[0].1, "[t] line 26");
    assert_eq!(newest.lines[19].1, "[t] line 45");
    assert_eq!(places(&read(Want::Page(2))), (6..=25).collect::<Vec<u64>>());
    // The oldest page is the one that comes up short.
    assert_eq!(places(&read(Want::Page(1))), (1..=5).collect::<Vec<u64>>());
    // A page number out of range lands on the nearest end.
    assert_eq!(read(Want::Page(0)).page, 1);
    assert_eq!(read(Want::Page(99)).page, 3);
    // A found line opens on the page it stands on.
    assert_eq!(read(Want::Around(1)).page, 1);
    assert_eq!(read(Want::Around(5)).page, 1);
    assert_eq!(read(Want::Around(6)).page, 2);
    assert_eq!(read(Want::Around(25)).page, 2);
    assert_eq!(read(Want::Around(26)).page, 3);
    assert_eq!(read(Want::Around(45)).page, 3);
    assert_eq!(read(Want::Around(0)).page, 1);
    assert_eq!(read(Want::Around(999)).page, 3, "past the last line: the last page");
    // A count that divides evenly leaves no short page.
    let even = read_page(&base, AGENT, "avatars", "Some One", "", Want::Page(1), 15).unwrap();
    assert_eq!((even.pages, places(&even)), (3, (1..=15).collect::<Vec<u64>>()));
    // One page holds a log shorter than a page.
    let all = read_page(&base, AGENT, "avatars", "Some One", "", Want::Newest, 200).unwrap();
    assert_eq!((all.page, all.pages, all.lines.len()), (1, 1, 45));
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn search_finds_lines_and_keeps_their_places() {
    let base = std::env::temp_dir().join(format!("minibee-logsearch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    for i in 1..=30 {
        let word = match i % 3 {
            0 if i % 2 == 0 => "HONEY",
            0 => "honey",
            _ => "wax",
        };
        append_line(&base, AGENT, "groups", "Bee Lovers", &format!("[t] {i} {word}")).unwrap();
    }
    append_line(&base, AGENT, "groups", "Bee Lovers", "[t] 31 Żółw idzie").unwrap();
    let read = |query, want| read_page(&base, AGENT, "groups", "Bee Lovers", query, want, 4).unwrap();
    // Ten lines hold the word, whatever its case; they come four to a
    // page, newest page first, each under its place in the whole file.
    let hits = read("Honey", Want::Newest);
    assert_eq!((hits.page, hits.pages, hits.matched, hits.total), (3, 3, 10, 31));
    assert_eq!(places(&hits), vec![21, 24, 27, 30]);
    assert_eq!(hits.lines[3].1, "[t] 30 HONEY");
    assert_eq!(places(&read("honey", Want::Page(1))), vec![3, 6]);
    // Opened around a line, the search lands on the first hit at or after it.
    assert_eq!(places(&read("honey", Want::Around(10))), vec![9, 12, 15, 18]);
    // Case folding is not ASCII-only, and spaces around the phrase are not part of it.
    assert_eq!(places(&read("  żÓŁW ", Want::Newest)), vec![31]);
    // Nothing found is not an error: no page, and the file's size still told.
    let none = read("propolis", Want::Newest);
    assert_eq!((none.page, none.pages, none.matched, none.total), (0, 0, 0, 31));
    assert!(none.lines.is_empty());
    // A phrase of spaces searches for nothing.
    assert_eq!(read("   ", Want::Newest).matched, 31);
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn the_reader_takes_a_file_as_it_finds_it() {
    let base = std::env::temp_dir().join(format!("minibee-logread-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let read = |agent, kind, name| read_page(&base, agent, kind, name, "", Want::Newest, 50);
    // A log that is not there reads as empty, and reading plants nothing.
    assert_eq!(read(AGENT, "avatars", "Nobody").unwrap(), LogPage::default());
    assert!(!base.join(AGENT).exists());
    // The same account and kind checks as everywhere else.
    assert_eq!(crate::uitext::plain(&read("not-an-account", "avatars", "x").unwrap_err()), "Bad log account");
    assert_eq!(crate::uitext::plain(&read(AGENT, "..", "x").unwrap_err()), "Bad log target");
    // A shared file from before accounts is read under the empty account
    // only: the list says where a file is, and the reader looks nowhere else.
    let legacy_dir = base.join("logs").join("avatars");
    std::fs::create_dir_all(&legacy_dir).unwrap();
    std::fs::write(legacy_dir.join("Old Friend.txt"), "[old] hello\n[old] again\n").unwrap();
    assert_eq!(places(&read("", "avatars", "Old Friend").unwrap()), vec![1, 2]);
    assert!(read(AGENT, "avatars", "Old Friend").unwrap().lines.is_empty());
    // Blank lines are not lines, Windows line ends are not text, and a
    // last line without a line break is still read.
    std::fs::write(legacy_dir.join("Mixed.txt"), "one\r\n\r\n   \r\ntwo\r\nthree").unwrap();
    let mixed = read("", "avatars", "Mixed").unwrap();
    assert_eq!(
        mixed.lines,
        vec![(1, "one".to_string()), (2, "two".to_string()), (3, "three".to_string())],
    );
    // Something that is not a log: bytes that are not text, and one
    // endless line. Neither stops the reader, and the endless line is cut.
    let mut junk = vec![0xff, 0xfe, b'o', b'k', b'\n'];
    junk.extend(vec![b'x'; MAX_STORED_LINE_BYTES * 3]);
    junk.extend_from_slice(b"\nlast\n");
    std::fs::write(legacy_dir.join("Junk.txt"), &junk).unwrap();
    let odd = read("", "avatars", "Junk").unwrap();
    assert_eq!(odd.total, 3);
    assert!(odd.lines[0].1.ends_with("ok"));
    assert_eq!(odd.lines[1].1.len(), MAX_STORED_LINE_BYTES);
    assert_eq!(odd.lines[2].1, "last");
    // The longest line the app itself can write comes back whole.
    let longest = "\n".repeat(MAX_LINE_BYTES);
    append_line(&base, AGENT, "local", "chat", &longest).unwrap();
    let whole = read(AGENT, "local", "chat").unwrap();
    assert_eq!(whole.lines[0].1.chars().count(), MAX_LINE_BYTES);
    assert!(whole.lines[0].1.chars().all(|c| c == '¦'));
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn legacy_shared_logs_stay_visible_and_deletable() {
    let base = std::env::temp_dir().join(format!("minibee-loglegacy-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    // A file written by an older build, before per-account folders.
    let legacy_dir = base.join("logs").join("avatars");
    std::fs::create_dir_all(&legacy_dir).unwrap();
    std::fs::write(legacy_dir.join("Old Friend.txt"), "[old] line\n").unwrap();
    append_line(&base, AGENT, "avatars", "New Friend", "[new] line").unwrap();
    let rows = list_logs(&base);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].0, "", "legacy rows carry an empty account");
    assert_eq!(rows[0].2, "Old Friend");
    assert_eq!(rows[1].0, AGENT);
    assert_eq!(usage(&base).1, 2);
    assert_eq!(delete_logs(&base, "", "avatars", Some("Old Friend")).unwrap(), 1);
    assert_eq!(usage(&base).1, 1);
    let _ = std::fs::remove_dir_all(&base);
}
