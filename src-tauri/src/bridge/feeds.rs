//! RSS/Atom feeds for the News panel

use std::time::Duration;

use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::{json, Value};

use crate::bridge::proxy::{self, BodyError};
use crate::bridge::state::AppState;
use crate::uitext::UiText;

const MAX_ITEMS: usize = 40;
/// A feed is some hundreds of kilobytes. One that does not end is refused,
/// not read into memory until there is none left.
const MAX_FEED_BYTES: u64 = 8 * 1024 * 1024;

fn feed_url(kind: &str) -> Option<&'static str> {
    match kind {
        "linden-news" => Some("https://community.secondlife.com/rss/1-blog-rss.xml"),
        "grid-status" => Some("https://status.secondlifegrid.net/history.rss"),
        "blogs" => Some("https://www.inoreader.com/stream/user/1003852272/tag/Second%20Life%20Bloggers"),
        _ => None,
    }
}

static IMG_SRC: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"(?i)<img[^>]+src\s*=\s*["']([^"']+)["']"#).unwrap());

/// Character references read as what they stand for - in one pass, so that
/// what one of them stands for is not read as a reference again: "&amp;lt;"
/// is the text "&lt;", and was shown as "<".
fn decode_entities(s: &str) -> String {
    static REFERENCE: Lazy<Regex> =
        Lazy::new(|| Regex::new(r"&(?:#([0-9]+)|#[xX]([0-9A-Fa-f]+)|(nbsp|amp|lt|gt|quot|apos));").unwrap());
    let out = REFERENCE.replace_all(s, |c: &regex::Captures| {
        let code = match (c.get(1), c.get(2), c.get(3).map(|name| name.as_str())) {
            (Some(decimal), _, _) => decimal.as_str().parse::<u32>().ok(),
            (_, Some(hex), _) => u32::from_str_radix(hex.as_str(), 16).ok(),
            (_, _, Some("nbsp")) => Some(' ' as u32),
            (_, _, Some("amp")) => Some('&' as u32),
            (_, _, Some("lt")) => Some('<' as u32),
            (_, _, Some("gt")) => Some('>' as u32),
            (_, _, Some("quot")) => Some('"' as u32),
            _ => Some('\'' as u32),
        };
        // A number that names no character leaves nothing behind, and so
        // does the one for NUL.
        code.and_then(char::from_u32).filter(|c| *c != '\0').map(String::from).unwrap_or_default()
    });
    ascii_punct(out.into_owned())
}

fn ascii_punct(s: String) -> String {
    s.chars()
        .flat_map(|c| match c {
            '\u{2018}' | '\u{2019}' => vec!['\''],
            '\u{201C}' | '\u{201D}' => vec!['"'],
            '\u{2013}' | '\u{2014}' => vec!['-'],
            '\u{2026}' => vec!['.', '.', '.'],
            _ => vec![c],
        })
        .collect()
}

pub fn html_to_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    let mut tag = String::new();
    for ch in html.chars() {
        match ch {
            '<' => {
                in_tag = true;
                tag.clear();
            }
            '>' => {
                in_tag = false;
                let name = tag.trim_start_matches('/').trim().to_ascii_lowercase();
                let name = name.split_whitespace().next().unwrap_or("");
                // Block-level tags become line breaks; everything else just goes.
                if matches!(
                    name,
                    "p" | "br" | "div" | "li" | "tr" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6"
                        | "blockquote" | "ul" | "ol" | "table" | "section" | "article" | "hr"
                ) {
                    out.push('\n');
                }
            }
            _ if in_tag => tag.push(ch),
            _ => out.push(ch),
        }
    }
    let decoded = decode_entities(&out);
    let mut lines: Vec<String> = Vec::new();
    for line in decoded.lines() {
        let t = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if t.is_empty() {
            if matches!(lines.last().map(|l| l.is_empty()), Some(true) | None) {
                continue;
            }
            lines.push(String::new());
        } else {
            lines.push(t);
        }
    }
    while lines.last().map(|l| l.is_empty()).unwrap_or(false) {
        lines.pop();
    }
    lines.join("\n")
}

fn summarize(text: &str, limit: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= limit {
        return flat;
    }
    let mut cut: String = flat.chars().take(limit).collect();
    // Prefer to break on a word boundary rather than mid-word.
    if let Some(pos) = cut.rfind(' ') {
        cut.truncate(pos);
    }
    format!("{}...", cut.trim_end())
}

fn child_text(node: roxmltree::Node, name: &str) -> String {
    node.children()
        .find(|c| c.is_element() && c.tag_name().name() == name)
        .and_then(|c| c.text())
        .unwrap_or("")
        .trim()
        .to_string()
}

fn item_link(node: roxmltree::Node) -> String {
    let mut fallback = String::new();
    for c in node.children().filter(|c| c.is_element() && c.tag_name().name() == "link") {
        if let Some(t) = c.text() {
            let t = t.trim();
            if !t.is_empty() {
                return t.to_string();
            }
        }
        if let Some(href) = c.attribute("href") {
            let rel = c.attribute("rel").unwrap_or("alternate");
            if rel == "alternate" {
                return href.to_string();
            }
            if fallback.is_empty() {
                fallback = href.to_string();
            }
        }
    }
    fallback
}

fn item_image(node: roxmltree::Node, body_html: &str) -> String {
    for c in node.children().filter(|c| c.is_element()) {
        let name = c.tag_name().name();
        if matches!(name, "content" | "thumbnail") {
            if let Some(url) = c.attribute("url") {
                let ty = c.attribute("type").unwrap_or("image");
                if ty.starts_with("image") || name == "thumbnail" {
                    return url.to_string();
                }
            }
        }
        if name == "enclosure" {
            let ty = c.attribute("type").unwrap_or("");
            if ty.starts_with("image") {
                if let Some(url) = c.attribute("url") {
                    return url.to_string();
                }
            }
        }
    }
    IMG_SRC
        .captures(body_html)
        .and_then(|c| c.get(1))
        .map(|m| decode_entities(m.as_str()))
        .unwrap_or_default()
}

pub fn parse_feed(xml: &str) -> Result<Vec<Value>, UiText> {
    let doc = roxmltree::Document::parse(xml)
        .map_err(|e| UiText::new("feeds.parseFailed", json!({ "error": e.to_string() })))?;
    let root = doc.root_element();
    let items: Vec<roxmltree::Node> = root
        .descendants()
        .filter(|n| n.is_element() && matches!(n.tag_name().name(), "item" | "entry"))
        .collect();

    let mut out = Vec::new();
    for item in items.into_iter().take(MAX_ITEMS) {
        // Richest body first: content:encoded, then Atom content, then description.
        let body = ["encoded", "content", "description", "summary"]
            .iter()
            .map(|k| child_text(item, k))
            .find(|s| !s.is_empty())
            .unwrap_or_default();
        let text = html_to_text(&body);
        let categories: Vec<String> = item
            .children()
            .filter(|c| c.is_element() && c.tag_name().name() == "category")
            .filter_map(|c| c.text().map(|t| t.trim().to_string()))
            .filter(|t| !t.is_empty())
            .collect();
        let published = ["pubDate", "published", "updated", "date"]
            .iter()
            .map(|k| child_text(item, k))
            .find(|s| !s.is_empty())
            .unwrap_or_default();
        let author = ["creator", "author"]
            .iter()
            .map(|k| {
                let direct = child_text(item, k);
                if !direct.is_empty() {
                    return direct;
                }
                // Atom wraps the name in <author><name>...</name></author>.
                item.children()
                    .find(|c| c.is_element() && c.tag_name().name() == *k)
                    .map(|c| child_text(c, "name"))
                    .unwrap_or_default()
            })
            .find(|s| !s.is_empty())
            .unwrap_or_default();

        let title = decode_entities(&child_text(item, "title"));
        if title.is_empty() && text.is_empty() {
            continue;
        }
        out.push(json!({
            "title": title,
            "link": item_link(item),
            "published": published,
            "author": author,
            "categories": categories,
            "summary": summarize(&text, 260),
            "text": text,
            "image": item_image(item, &body),
        }));
    }
    Ok(out)
}

/// `{ error, errorKey, errorArgs }`: why a feed could not be shown.
fn failed(line: UiText) -> Value {
    let mut v = json!({});
    line.fields(&mut v, "error");
    v
}

fn fetch_failed(e: reqwest::Error) -> Value {
    failed(UiText::new("feeds.fetchFailed", json!({ "error": e.to_string() })))
}

pub async fn fetch(state: &AppState, kind: &str) -> Value {
    let url = match feed_url(kind) {
        Some(u) => u,
        None => return failed(UiText::new("feeds.unknownFeed", json!({}))),
    };
    let resp = state
        .http
        .get(url)
        .header("Accept", "application/rss+xml, application/atom+xml, application/xml, text/xml")
        .timeout(Duration::from_secs(25))
        .send()
        .await;
    let body = match resp {
        Ok(r) if r.status().is_success() => match proxy::read_text_capped(r, MAX_FEED_BYTES).await {
            Ok(t) => t,
            Err(BodyError::TooLarge(line)) => return failed(line),
            Err(BodyError::Transport(e)) => return fetch_failed(e),
        },
        Ok(r) => {
            return failed(UiText::new("feeds.fetchFailedHttp", json!({ "status": r.status().as_u16() })))
        }
        Err(e) => return fetch_failed(e),
    };
    match parse_feed(&body) {
        Ok(items) => {
            crate::dlog!("feed {}: {} item(s)", kind, items.len());
            json!({ "ok": true, "feed": kind, "items": items })
        }
        Err(line) => failed(line),
    }
}

#[cfg(test)]
mod tests {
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
}
