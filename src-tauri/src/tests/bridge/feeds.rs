use super::*;

#[test]
fn html_becomes_readable_text() {
    let html = "<p>Hello <b>world</b>&nbsp;&amp; friends</p><p>Second &#8217;graph</p>";
    assert_eq!(html_to_text(html), "Hello world & friends\n\nSecond 'graph");
    assert!(!html_to_text("<script>alert(1)</script>ok").contains('<'));
}

#[test]
fn a_reference_is_read_once_and_stands_for_one_character() {
    assert_eq!(decode_entities("&lt;b&gt; &quot;a&quot; &amp; &apos;b&apos;&nbsp;c"), "<b> \"a\" & 'b' c");
    assert_eq!(decode_entities("&#65;&#x42;&#X43;&#39;"), "ABC'");
    // What a reference stands for is text, whatever it looks like.
    assert_eq!(decode_entities("a &amp;lt; b &amp;#60; c"), "a &lt; b &#60; c");
    assert_eq!(decode_entities("&#38;lt; &#x26;amp; &amp;amp;"), "&lt; &amp; &amp;");
    // A number that names no character leaves nothing, and what is no
    // reference at all stays as it was written.
    assert_eq!(decode_entities("a&#0;b&#xD800;c&#99999999999;d"), "abcd");
    assert_eq!(decode_entities("&#ff; &unknown; & &#; &#x;"), "&#ff; &unknown; & &#; &#x;");
}

#[test]
fn summary_breaks_on_a_word() {
    let s = summarize("one two three four five", 12);
    assert!(s.ends_with("..."));
    assert!(!s.contains("four"));
}

#[test]
fn parses_rss_items() {
    let xml = r#"<?xml version="1.0"?>
        <rss version="2.0" xmlns:dc="http://purl.org/dc/elements/1.1/"
             xmlns:content="http://purl.org/rss/1.0/modules/content/">
          <channel>
            <title>Feed</title>
            <item>
              <title>Grid maintenance</title>
              <link>https://example.com/a</link>
              <pubDate>Mon, 21 Jul 2026 10:00:00 +0000</pubDate>
              <dc:creator>Linden Lab</dc:creator>
              <category>Status</category>
              <content:encoded><![CDATA[<p>Rolling restarts <img src="https://img/x.png"> today.</p>]]></content:encoded>
            </item>
          </channel>
        </rss>"#;
    let items = parse_feed(xml).expect("parse");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["title"], "Grid maintenance");
    assert_eq!(items[0]["link"], "https://example.com/a");
    assert_eq!(items[0]["author"], "Linden Lab");
    assert_eq!(items[0]["categories"][0], "Status");
    assert_eq!(items[0]["image"], "https://img/x.png");
    assert!(items[0]["text"].as_str().unwrap().contains("Rolling restarts"));
    assert!(!items[0]["text"].as_str().unwrap().contains('<'));
}

#[test]
fn parses_atom_entries_and_rejects_unknown_feeds() {
    let xml = r#"<?xml version="1.0"?>
        <feed xmlns="http://www.w3.org/2005/Atom">
          <entry>
            <title>Hello</title>
            <link rel="alternate" href="https://example.com/b"/>
            <updated>2026-07-21T10:00:00Z</updated>
            <author><name>Someone</name></author>
            <summary>Plain summary</summary>
          </entry>
        </feed>"#;
    let items = parse_feed(xml).expect("parse");
    assert_eq!(items[0]["link"], "https://example.com/b");
    assert_eq!(items[0]["author"], "Someone");
    assert_eq!(items[0]["summary"], "Plain summary");
    assert!(feed_url("linden-news").is_some());
    assert!(feed_url("grid-status").is_some());
    assert!(feed_url("blogs").is_some());
    assert!(feed_url("../etc/passwd").is_none());
}

#[test]
fn a_broken_feed_reports_the_parse_failure_with_its_key() {
    let line = parse_feed("<rss><channel><item>").unwrap_err();
    assert_eq!(line.key, "feeds.parseFailed");
    assert!(line.text.starts_with("feed parse failed: "), "{}", line.text);
    let v = failed(line);
    assert_eq!(v["errorKey"], "feeds.parseFailed");
    assert!(v["error"].as_str().unwrap().starts_with("feed parse failed: "));
    assert!(v["errorArgs"]["error"].is_string());
}

/// The allowlist is the whole of the guard here - `bridge_feed` takes a name from the
/// frontend, never a URL - so it must stay a closed set of https hosts.
#[test]
fn every_allowed_feed_is_an_https_url_and_nothing_else_is() {
    for kind in ["linden-news", "grid-status", "blogs"] {
        let url = feed_url(kind).expect(kind);
        assert!(url.starts_with("https://"), "{kind} must be https");
    }
    for bogus in ["", "blogs/../..", "http://evil.example", "LINDEN-NEWS"] {
        assert!(feed_url(bogus).is_none(), "{bogus} must not resolve");
    }
}
