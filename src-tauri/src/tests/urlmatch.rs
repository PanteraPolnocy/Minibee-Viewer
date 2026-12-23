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
