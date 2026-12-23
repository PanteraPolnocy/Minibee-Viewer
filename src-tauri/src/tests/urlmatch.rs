use super::*;

fn links(segs: &[Segment]) -> Vec<&Segment> {
    segs.iter()
        .filter(|s| matches!(s, Segment::Link { .. }))
        .collect()
}

#[test]
fn plain_text_has_no_links() {
    let segs = linkify("just some ordinary chat text");
    assert_eq!(links(&segs).len(), 0);
    assert_eq!(segs.len(), 1);
}

#[test]
fn bare_http_is_untrusted() {
    let segs = linkify("see http://www.example.org/page for details");
    let l = links(&segs);
    assert_eq!(l.len(), 1);
    match l[0] {
        Segment::Link { url, trusted, kind, bracketed, .. } => {
            assert_eq!(url, "http://www.example.org/page");
            assert!(!*trusted);
            assert_eq!(*kind, LinkKind::Http);
            assert!(!*bracketed);
        }
        _ => panic!(),
    }
}

#[test]
fn secondlife_domain_is_trusted() {
    let segs = linkify("https://community.secondlife.com/blog");
    match links(&segs)[0] {
        Segment::Link { trusted, .. } => assert!(*trusted),
        _ => panic!(),
    }
}

#[test]
fn bracket_label_masks_url() {
    let segs = linkify("click [http://www.example.org/x  Label text] now");
    let l = links(&segs);
    assert_eq!(l.len(), 1);
    match l[0] {
        Segment::Link { url, label, bracketed, .. } => {
            assert_eq!(url, "http://www.example.org/x");
            assert_eq!(label, "Label text");
            assert!(*bracketed);
        }
        _ => panic!(),
    }
}

#[test]
fn unterminated_bracket_stays_plain_but_url_still_links() {
    // "[http://x" with no closing ]: the bare-URL matcher still links the
    // URL, and the leading '[' is kept as text.
    let segs = linkify("[http://www.example.org/x");
    let l = links(&segs);
    assert_eq!(l.len(), 1);
    assert!(matches!(&segs[0], Segment::Text { text } if text == "["));
}

#[test]
fn slurl_gets_friendly_label() {
    let segs = linkify("come to secondlife://Natoma/128/64/25 now");
    match links(&segs)[0] {
        Segment::Link { label, trusted, kind, .. } => {
            assert_eq!(label, "Natoma (128, 64, 25)");
            assert!(*trusted);
            assert_eq!(*kind, LinkKind::Slurl);
        }
        _ => panic!(),
    }
}

#[test]
fn backslash_host_is_not_trusted() {
    // `http://evil.com\.secondlife.com/` really targets evil.com (WHATWG
    // normalizes '\' to '/'), so it must NOT be classified as a trusted domain.
    let segs = linkify("visit http://evil.com\\.secondlife.com/phish now");
    let l = links(&segs);
    assert_eq!(l.len(), 1);
    match l[0] {
        Segment::Link { trusted, .. } => assert!(!*trusted, "backslash host must be untrusted"),
        _ => panic!(),
    }
    // The userinfo variant mustn't be trusted either.
    let segs2 = linkify("http://evil.com\\@login.secondlife.com/");
    match links(&segs2)[0] {
        Segment::Link { trusted, .. } => assert!(!*trusted),
        _ => panic!(),
    }
}

#[test]
fn slurl_com_is_slurl_and_trusted() {
    // Legacy slurl.com map links count as in-world SLURLs, not untrusted HTTP.
    let segs = linkify("http://slurl.com/secondlife/Natoma/128/64/25");
    let l = links(&segs);
    assert_eq!(l.len(), 1);
    match l[0] {
        Segment::Link { kind, trusted, .. } => {
            assert_eq!(*kind, LinkKind::Slurl);
            assert!(*trusted);
        }
        _ => panic!(),
    }
}

#[test]
fn a_bracketed_link_is_a_slurl_only_by_how_it_begins() {
    for text in [
        "[https://maps.secondlife.com/secondlife/Natoma/1/2/3 Meet here]",
        "[http://slurl.com/secondlife/Natoma/1/2/3 Meet here]",
        "[secondlife://Natoma/128/64/25 Meet here]",
    ] {
        match links(&linkify(text))[0] {
            Segment::Link { kind, trusted, label, .. } => {
                assert_eq!(*kind, LinkKind::Slurl, "{text}");
                assert!(*trusted, "{text}");
                assert_eq!(label, "Meet here");
            }
            _ => panic!(),
        }
    }
    // The map hosts' words inside another site's URL are that site's: an
    // ordinary web link, which asks before it opens.
    for url in [
        "http://www.example.org/slurl.com/secondlife/Natoma/1/2/3",
        "http://www.example.org/?next=maps.secondlife.com/secondlife/Natoma/1/2/3",
        "http://maps.secondlife.com.example.org/secondlife/Natoma/1/2/3",
    ] {
        match links(&linkify(&format!("[{url} Meet here]")))[0] {
            Segment::Link { kind, trusted, url: found, .. } => {
                assert_eq!(*kind, LinkKind::Http, "{url}");
                assert!(!*trusted, "{url}");
                assert_eq!(found, url);
            }
            _ => panic!(),
        }
    }
}

#[test]
fn maps_secondlife_is_slurl_not_bare_http() {
    let segs = linkify("http://maps.secondlife.com/secondlife/Natoma/128/64/25");
    let l = links(&segs);
    assert_eq!(l.len(), 1);
    match l[0] {
        Segment::Link { kind, trusted, label, .. } => {
            assert_eq!(*kind, LinkKind::Slurl);
            assert!(*trusted);
            assert_eq!(label, "Natoma (128, 64, 25)");
        }
        _ => panic!(),
    }
}

#[test]
fn trailing_punctuation_trimmed() {
    let segs = linkify("go to http://example.com/path, ok?");
    match links(&segs)[0] {
        Segment::Link { url, .. } => assert_eq!(url, "http://example.com/path"),
        _ => panic!(),
    }
}

#[test]
fn balanced_paren_kept() {
    let segs = linkify("wiki http://en.wikipedia.org/wiki/Foo_(bar) end");
    match links(&segs)[0] {
        Segment::Link { url, .. } => {
            assert_eq!(url, "http://en.wikipedia.org/wiki/Foo_(bar)")
        }
        _ => panic!(),
    }
}

/// A closing parenthesis belongs to the address only when an opening one in
/// the address waits for it. They are counted: one opening parenthesis
/// anywhere used to keep every closing one at the end, the sentence's too.
#[test]
fn a_closing_parenthesis_stays_only_with_an_opening_one_of_its_own() {
    for (text, address) in [
        ("wiki (http://en.wikipedia.org/wiki/Foo_(bar)) done", "http://en.wikipedia.org/wiki/Foo_(bar)"),
        ("(http://example.com/a(b)c)", "http://example.com/a(b)c"),
        ("http://example.com/((a))", "http://example.com/((a))"),
        ("http://example.com/((a)))", "http://example.com/((a))"),
        // One that closes nothing further in is no reason to drop the last.
        ("http://example.com/a)b(c)", "http://example.com/a)b(c)"),
        ("http://example.com/x_(y))).", "http://example.com/x_(y)"),
        ("http://example.com/a(b).)", "http://example.com/a(b)"),
        ("http://example.com/a))", "http://example.com/a"),
        // An opening one left open stays where it is.
        ("http://example.com/a(b", "http://example.com/a(b"),
        ("http://example.com/a(", "http://example.com/a("),
        ("(secondlife://Burning%20Life%20(Hyper)/27/210/30)", "secondlife://Burning%20Life%20(Hyper)/27/210/30"),
    ] {
        match links(&linkify(text))[0] {
            Segment::Link { url, .. } => assert_eq!(url, address, "{text}"),
            _ => panic!(),
        }
    }
    // In brackets too, where the label hides the address.
    match links(&linkify("[http://example.com/Foo_(bar)) Label]"))[0] {
        Segment::Link { url, label, .. } => {
            assert_eq!(url, "http://example.com/Foo_(bar)");
            assert_eq!(label, "Label");
        }
        _ => panic!(),
    }
}

#[test]
fn an_address_ends_behind_its_last_character_that_is_no_tail() {
    for (matched, address) in [
        ("http://x/a", "http://x/a"),
        ("http://x/a.,;:!?'\">]", "http://x/a"),
        ("http://x/caf\u{e9}).,", "http://x/caf\u{e9}"),
        ("http://x/(\u{e9})", "http://x/(\u{e9})"),
        ("http://x/a.b", "http://x/a.b"),
        (").,", ""),
        ("", ""),
    ] {
        assert_eq!(trim_trailing(matched), address, "{matched:?}");
    }
    // A tail of any length is cut in one pass over the address: with no
    // opening parenthesis anywhere, each closing one is looked at once.
    let long = format!("http://x/a{}", ")".repeat(400_000));
    let began = std::time::Instant::now();
    assert_eq!(trim_trailing(&long), "http://x/a");
    assert!(began.elapsed() < std::time::Duration::from_secs(1), "{:?}", began.elapsed());
}

#[test]
fn email_becomes_mailto() {
    let segs = linkify("mail me at bob@example.com please");
    match links(&segs)[0] {
        Segment::Link { url, label, kind, trusted, .. } => {
            assert_eq!(url, "mailto:bob@example.com");
            assert_eq!(label, "bob@example.com");
            assert_eq!(*kind, LinkKind::Email);
            assert!(!*trusted);
        }
        _ => panic!(),
    }
}

#[test]
fn multiple_links_and_text_ordered() {
    let segs = linkify("a http://x.com b secondlife://R/1/2/3 c");
    let kinds: Vec<_> = segs
        .iter()
        .map(|s| match s {
            Segment::Text { .. } => "t",
            Segment::Link { .. } => "l",
        })
        .collect();
    assert_eq!(kinds, vec!["t", "l", "t", "l", "t"]);
}

#[test]
fn classify_blocks_javascript_scheme() {
    let policy = classify_external_url("javascript:alert(1)");
    assert!(!policy.allowed);
}

#[test]
fn classify_trusted_linden_host() {
    let policy = classify_external_url("https://community.secondlife.com/blog");
    assert!(policy.allowed);
    assert!(policy.trusted);
}

#[test]
fn classify_untrusted_external_host() {
    let policy = classify_external_url("example.com");
    assert!(policy.allowed);
    assert!(!policy.trusted);
    assert!(policy.normalized.starts_with("https://example.com"));
}

#[test]
fn a_host_is_read_where_a_browser_reads_it() {
    for (url, host) in [
        ("https://secondlife.com/x", "secondlife.com"),
        ("https://user:pass@Community.SecondLife.com:8443/blog", "community.secondlife.com"),
        // Slashes a browser skips, or does without.
        ("https:secondlife.com/x", "secondlife.com"),
        ("https:///secondlife.com/x", "secondlife.com"),
        ("https:\\\\secondlife.com\\x", "secondlife.com"),
        // A trusted name further in is not where the address leads.
        ("https:evil.example/?next=https://secondlife.com/", "evil.example"),
        ("https://evil.example/?next=https://secondlife.com/", "evil.example"),
        ("https://evil.example?@secondlife.com/", "evil.example"),
        ("https://evil.example#@secondlife.com/", "evil.example"),
        ("https://secondlife.com@evil.example/", "evil.example"),
        ("https://secondlife.com:443@evil.example/", "evil.example"),
    ] {
        assert_eq!(host_of(url).as_deref(), Some(host), "{url}");
    }
    assert_eq!(host_of("https://"), None);
}

#[test]
fn an_address_is_trusted_by_the_host_it_leads_to() {
    for url in [
        "https://evil.example/login?next=https://secondlife.com/my/account",
        "https:evil.example/login?next=https://secondlife.com/my/account",
        "https:\\\\evil.example/?https://secondlife.com/",
        "https://secondlife.com@evil.example/",
        "https://evil.example\\@secondlife.com/",
        "https://secondlife.com.evil.example/",
    ] {
        assert!(!classify_external_url(url).trusted, "{url}");
    }
    for url in [
        "https://secondlife.com/redirect?to=https://evil.example/",
        "http://user:pass@community.secondlife.com:8080/blog",
        "HTTPS://Marketplace.SecondLife.com/",
        "secondlife.com/my/account",
    ] {
        let policy = classify_external_url(url);
        assert!(policy.allowed && policy.trusted, "{url}");
    }
}

#[test]
fn only_a_web_address_is_trusted_by_its_host() {
    // An in-world address needs no host to be trusted.
    for url in [
        "secondlife:///app/agent/00000000-0000-0000-0000-000000000001/about",
        "SecondLife://Natoma/128/64/25",
    ] {
        assert!(classify_external_url(url).trusted, "{url}");
    }
    for url in [
        "mailto:someone@secondlife.com",
        "mailto:someone@secondlife.com?cc=other@evil.example",
        "mailto:someone@evil.example?subject=https://secondlife.com/",
        "x-secondlife://secondlife.com/x",
        "secondlife:secondlife.com/x",
    ] {
        let policy = classify_external_url(url);
        assert!(policy.allowed, "{url}");
        assert!(!policy.trusted, "{url}");
    }
}

#[test]
fn an_address_goes_out_in_the_spelling_that_opens() {
    for (url, opened) in [
        ("HTTPS://Marketplace.SecondLife.com/Products?Q=Hat", "https://Marketplace.SecondLife.com/Products?Q=Hat"),
        ("Http://example.org/", "http://example.org/"),
        ("MailTo:Someone@Example.org", "mailto:Someone@Example.org"),
        ("SecondLife://Natoma/128/64/25", "secondlife://Natoma/128/64/25"),
        ("  https://example.org/a  ", "https://example.org/a"),
        ("example.org/page", "https://example.org/page"),
    ] {
        let policy = classify_external_url(url);
        assert!(policy.allowed, "{url}");
        assert_eq!(policy.normalized, opened, "{url}");
    }
    // Spelt in capitals, a scheme that is not opened is still not opened.
    assert!(!classify_external_url("JavaScript:alert(1)").allowed);
}

#[test]
fn a_web_address_without_its_two_slashes_is_not_opened() {
    for url in [
        "https:example.org/page",
        "https:/example.org/page",
        "http:example.org/page",
        "http:\\\\example.org\\page",
        "HTTPS:evil.example/login?next=https://secondlife.com/",
    ] {
        let policy = classify_external_url(url);
        assert!(!policy.allowed, "{url}");
        assert!(!policy.trusted, "{url}");
        assert_eq!(policy.normalized, "", "{url}");
    }
    // An address of another kind has no slashes to miss.
    for url in ["mailto:someone@example.org", "secondlife:app/agent"] {
        assert!(classify_external_url(url).allowed, "{url}");
    }
}

// One list of lines for the two link grammars: this one, and the page's in
// src/js/core/sl-slurl.ts, whose tests read the same file. What either of
// them makes of a line has to be what the list says, so a change to one
// grammar that the other does not make is caught on whichever side made it.
#[test]
fn every_line_of_the_shared_list_is_read_as_the_list_says() {
    use serde_json::{json, Value};
    let list: Value = serde_json::from_str(include_str!("../../../test/link-samples.json")).unwrap();
    let samples = list["samples"].as_array().unwrap();
    assert!(samples.len() >= 90, "the list is there, whole");
    for sample in samples {
        let line = sample["line"].as_str().unwrap();
        let want = sample["segments"].as_array().unwrap();
        let got: Vec<Value> = linkify(line)
            .iter()
            .enumerate()
            .map(|(i, seg)| match seg {
                Segment::Text { text } => json!({ "text": text }),
                Segment::Link { url, label, trusted, kind, bracketed } => {
                    let mut link = json!({ "url": url, "kind": kind, "trusted": trusted, "bracketed": bracketed });
                    // A link the list gives no label is worded by the page
                    // from what it knows (a name for a profile), so its
                    // words are not the grammar's.
                    if want.get(i).is_some_and(|w| w.get("label").is_some()) {
                        link["label"] = json!(label);
                    }
                    link
                }
            })
            .collect();
        assert_eq!(&got, want, "{line:?}");
    }
}

// The page words a profile link from what it knows - a name - so the shared
// list holds no label for one. Here it reads as its address, as does every
// command link that names no place: nothing in it is taken for a region.
#[test]
fn a_command_link_is_worded_by_its_address() {
    for url in [
        "secondlife:///app/agent/11223344-5566-7788-99aa-bbccddeeff00/about",
        "secondlife://app/group/11223344-5566-7788-99aa-bbccddeeff00/about",
        "secondlife:///app/maptrackavatar/11223344-5566-7788-99aa-bbccddeeff00",
        "secondlife:///app/objectim/11223344-5566-7788-99aa-bbccddeeff00?name=Box",
        // A command is told by its whole name.
        "secondlife:///app/teleporter/Natoma/1/2/3",
        "secondlife:///app/tele/Natoma/1/2/3",
        "secondlife:///app/myregion/Natoma/1/2/3",
        // Numbers behind "app" are no place called by the first of them.
        "secondlife://app/128/128/25",
        // A command that names a place, and no place behind it.
        "secondlife:///app/teleport",
        "secondlife:///app/worldmap/",
        "secondlife://app",
    ] {
        match links(&linkify(&format!("see {url} now")))[0] {
            Segment::Link { url: found, label, kind, trusted, .. } => {
                assert_eq!(found, url);
                assert_eq!(label, url);
                assert_eq!(*kind, LinkKind::Slurl);
                assert!(*trusted);
            }
            _ => panic!(),
        }
    }
}

/// Three commands name a place - where to go, a region, what to show on the
/// map - and their links read as that place, like any other link to it. Read
/// as a region path, such a link was a region called "teleport".
#[test]
fn a_command_link_that_names_a_place_reads_as_the_place() {
    for (url, place) in [
        ("secondlife:///app/teleport/Natoma/1/2/3", "Natoma (1, 2, 3)"),
        ("secondlife:///app/region/Da%20Boom/128/128/0", "Da Boom (128, 128, 0)"),
        ("secondlife:///app/worldmap/Natoma/10/20/30", "Natoma (10, 20, 30)"),
        // However many slashes stand before "app", in either case.
        ("secondlife://app/teleport/Natoma/1/2/3", "Natoma (1, 2, 3)"),
        ("secondlife:////app/teleport/Natoma/1/2/3", "Natoma (1, 2, 3)"),
        ("secondlife:///app//teleport//Natoma/1/2/3", "Natoma (1, 2, 3)"),
        ("SecondLife:///App/Teleport/Natoma/1/2/3", "Natoma (1, 2, 3)"),
        ("SECONDLIFE://APP/WORLDMAP/Natoma/1/2/3", "Natoma (1, 2, 3)"),
        // A place is told as in any other link: x and y, or the region alone.
        ("secondlife:///app/teleport/Natoma", "Natoma"),
        ("secondlife:///app/teleport/Natoma/128", "Natoma"),
        ("secondlife:///app/teleport/Natoma/1/2", "Natoma (1, 2, 25)"),
        ("secondlife:///app/teleport/Ahern/50/50/50/?title=Hi", "Ahern (50, 50, 50)"),
        // What stands behind the command is the region, whatever it is called.
        ("secondlife:///app/teleport/app/1/2/3", "app (1, 2, 3)"),
        ("secondlife:///app/region/secondlife/1/2/3", "secondlife (1, 2, 3)"),
        ("secondlife:///app/teleport/teleport/1/2/3", "teleport (1, 2, 3)"),
    ] {
        match links(&linkify(&format!("see {url} now")))[0] {
            Segment::Link { url: found, label, kind, trusted, .. } => {
                assert_eq!(found, url);
                assert_eq!(label, place, "{url}");
                assert_eq!(*kind, LinkKind::Slurl);
                assert!(*trusted);
            }
            _ => panic!(),
        }
    }
    // A word in front of a region is skipped only where no command stands.
    assert_eq!(slurl_label("secondlife://secondlife/app/Natoma/1/2/3"), "Natoma (1, 2, 3)");
    assert_eq!(slurl_label("secondlife://apple/1/2/3"), "apple (1, 2, 3)");
}

#[test]
fn a_number_in_a_link_is_read_as_far_as_it_is_one() {
    for (text, number) in [
        ("128", Some(128)),
        ("0", Some(0)),
        ("007", Some(7)),
        ("+5", Some(5)),
        ("-5", Some(-5)),
        ("-0", Some(0)),
        ("128.9", Some(128)),
        ("12abc", Some(12)),
        ("25?title=Home", Some(25)),
        ("0x10", Some(0)),
        ("", None),
        ("abc", None),
        ("-", None),
        ("+", None),
        ("--5", None),
        ("+-5", None),
        (".5", None),
        (" 5", None),
        // Fifteen digits are a number, to the digit and with either sign.
        ("999999999999999", Some(999_999_999_999_999)),
        ("-999999999999999", Some(-999_999_999_999_999)),
        ("+999999999999999", Some(999_999_999_999_999)),
        ("000000000000128", Some(128)),
        ("123456789012345.9", Some(123_456_789_012_345)),
        // Sixteen and more are none, whatever they would add up to: more
        // than any place in a region, and more than the page reads exactly.
        ("1000000000000000", None),
        ("-1000000000000000", None),
        ("0000000000000128", None),
        ("9007199254740993", None),
        ("1234567890123456.9", None),
        ("9223372036854775807", None),
        ("9223372036854775808", None),
        ("123456789012345678901234567890", None),
    ] {
        assert_eq!(leading_int(text), number, "{text:?}");
    }
}

#[test]
fn a_region_name_is_decoded_whole_or_left_as_written() {
    for (written, read) in [
        ("Natoma", "Natoma"),
        ("Foo%20Bar", "Foo Bar"),
        ("Foo+Bar", "Foo Bar"),
        ("A%2BB", "A+B"),
        ("A%2fB", "A/B"),
        ("Caf%C3%A9", "Caf\u{e9}"),
        ("50%25%20off", "50% off"),
        // An escape that is none, wherever it stands: nothing is decoded,
        // and only the plus signs are read.
        ("A%20B%", "A%20B%"),
        ("A%20B%2", "A%20B%2"),
        ("A%20B%zz", "A%20B%zz"),
        ("A+B%", "A B%"),
        // Bytes that are no text: one of another code page, a long way
        // round to a slash, half of a pair, a byte that starts nothing.
        ("Caf%E9", "Caf%E9"),
        ("A%C0%AFB", "A%C0%AFB"),
        ("A%ED%A0%80B", "A%ED%A0%80B"),
        ("A%80B", "A%80B"),
        // A letter written out beside an escaped half of one.
        ("%C3\u{e9}", "%C3\u{e9}"),
        ("\u{e9}%A9", "\u{e9}%A9"),
    ] {
        assert_eq!(decode_region(written), read, "{written:?}");
    }
}
