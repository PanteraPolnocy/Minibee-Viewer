//! URL matching and trust classification for chat and IM.
//!
//! [`linkify`] breaks text into plain runs and [`Segment`] links, each carrying a
//! URL, label, trusted flag, and kind. This is the canonical grammar; the WebView
//! mirrors it so both sides stay in sync.

use serde::Serialize;

/// Hosts we trust, so opening them skips the external-link warning.
const TRUSTED_SUFFIXES: &[&str] = &[
    "secondlife.com",
    "secondlife.io",
    "secondlifegrid.net",
    "secondlife-status.statuspage.io",
    "lindenlab.com",
    "tilia-inc.com",
    "phoenixviewer.com",
    "firestormviewer.org",
    "slurl.com", // legacy in-world map host; we treat it as an in-world SLURL
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LinkKind {
    Slurl,
    Http,
    Email,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Segment {
    /// A stretch of literal text; the renderer still has to HTML-escape it.
    Text { text: String },
    /// A link we recognised.
    Link {
        /// The real URL we act on and show in the tooltip.
        url: String,
        /// What we show: a bracket label, a friendly SLURL label, or the url.
        label: String,
        /// True for Linden/known hosts, false for an arbitrary external URL.
        trusted: bool,
        /// The matcher that produced this link.
        kind: LinkKind,
        /// True when it came from `[url Label]` bracket syntax.
        bracketed: bool,
    },
}

struct Raw {
    start: usize,
    end: usize,
    url: String,
    label: Option<String>,
    kind: LinkKind,
    bracketed: bool,
    /// When two matches share a start offset, the lower number wins.
    priority: u8,
}

fn host_of(url: &str) -> Option<String> {
    // The address proper starts after the scheme's colon, past the slashes and
    // backslashes a browser skips there. A "://" further in is part of what
    // the address carries - a query that names another site, for one.
    let after_scheme = url.split_once(':')?.1.trim_start_matches(['/', '\\']);
    // The host ends at the first authority delimiter, and backslash has to count
    // too: the WHATWG URL parser normalizes '\' to '/' in http(s) URLs, so a link
    // like `http://evil.com\.secondlife.com/` really targets evil.com. Leaving '\'
    // in the host would let that phishing URL read as a trusted domain.
    let host = after_scheme
        .split(|c| c == '/' || c == '\\' || c == '?' || c == '#')
        .next()
        .unwrap_or("");
    let host = host.split('@').next_back().unwrap_or(host); // drop any userinfo
    let host = host.split(':').next().unwrap_or(host); // drop the port
    if host.is_empty() {
        None
    } else {
        Some(host.to_ascii_lowercase())
    }
}

fn host_trusted(host: &str) -> bool {
    TRUSTED_SUFFIXES.iter().any(|suffix| {
        host == *suffix
            || host.len() > suffix.len()
                && host.as_bytes()[host.len() - suffix.len() - 1] == b'.'
                && host.ends_with(suffix)
    })
}

/// Whether a lowercased URL is a SLURL by the way it begins: the
/// secondlife:// scheme, or a map link on one of the two map hosts. Only the
/// beginning counts - the same words further inside a URL (a path, a query)
/// are somebody else's address.
fn starts_as_slurl(lower: &str) -> bool {
    if lower.starts_with("secondlife://") {
        return true;
    }
    ["http://", "https://"].iter().any(|scheme| {
        lower.strip_prefix(scheme).is_some_and(|rest| {
            rest.starts_with("maps.secondlife.com/secondlife/")
                || rest.starts_with("slurl.com/secondlife/")
        })
    })
}

/// Strip trailing punctuation that a URL shouldn't swallow.
fn trim_trailing(url: &str) -> &str {
    let mut end = url.len();
    let bytes = url.as_bytes();
    while end > 0 {
        let c = bytes[end - 1] as char;
        let drop = match c {
            '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '"' | '>' => true,
            ')' => !url[..end].contains('('),
            ']' => true,
            _ => false,
        };
        if drop {
            end -= 1;
        } else {
            break;
        }
    }
    &url[..end]
}

/// Build a friendly label for a SLURL: `Region (x, y, z)` when the coordinates
/// are present, otherwise the region name, and failing that the raw URL.
fn slurl_label(url: &str) -> String {
    // Find the path that follows the scheme and host.
    let lower = url.to_ascii_lowercase();
    let path = if let Some(rest) = lower.strip_prefix("secondlife://") {
        // e.g. secondlife://Region/x/y/z  or  secondlife:///app/...
        let orig = &url["secondlife://".len()..];
        if rest.starts_with("/app/") || rest.starts_with("app/") {
            return url.to_string();
        }
        orig.to_string()
    } else if let Some(idx) = lower.find("/secondlife/") {
        url[idx + "/secondlife/".len()..].to_string()
    } else {
        return url.to_string();
    };

    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        return url.to_string();
    }
    let region = percent_decode(&parts[0].replace('+', " "));
    let nums: Vec<i64> = parts[1..]
        .iter()
        .take(3)
        .filter_map(|p| p.parse::<i64>().ok())
        .collect();
    match nums.len() {
        // Don't make up a Z the URL never carried: two-coord SLURLs render as (x, y).
        n if n >= 3 => format!("{region} ({}, {}, {})", nums[0], nums[1], nums[2]),
        2 => format!("{region} ({}, {})", nums[0], nums[1]),
        _ => region,
    }
}

/// Just enough percent-decoding for SLURL region names. These feed labels only,
/// so it isn't security sensitive.
fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2])) {
                out.push((h << 4) | l);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

/// Parse the input into an ordered run of text and link segments.
pub fn linkify(text: &str) -> Vec<Segment> {
    use once_cell::sync::Lazy;
    use regex::Regex;

    // `[ (secondlife://|http(s)://)URL  Label ]` becomes a masked label link.
    static BRACKET: Lazy<Regex> = Lazy::new(|| {
        Regex::new(r#"(?i)\[\s*((?:secondlife://|https?://)[^\s\]]+)[ \t]+([^\]]*?)\s*\]"#).unwrap()
    });
    // SLURLs: either the secondlife:// scheme, or maps.secondlife.com / slurl.com
    // map links - both map hosts appear in the wild.
    static SLURL: Lazy<Regex> = Lazy::new(|| {
        Regex::new(
            r#"(?i)(?:secondlife://[^\s<>\]"]+|https?://(?:maps\.secondlife\.com|slurl\.com)/secondlife/[^\s<>\]"]+)"#,
        )
        .unwrap()
    });
    static HTTP: Lazy<Regex> = Lazy::new(|| Regex::new(r#"(?i)https?://[^\s<>\]"]+"#).unwrap());
    static EMAIL: Lazy<Regex> = Lazy::new(|| {
        Regex::new(r#"(?i)\b[a-z0-9._%+\-]+@[a-z0-9.\-]+\.[a-z]{2,}\b"#).unwrap()
    });

    let mut raws: Vec<Raw> = Vec::with_capacity(8);

    for m in BRACKET.captures_iter(text) {
        let whole = m.get(0).unwrap();
        let url = trim_trailing(m.get(1).unwrap().as_str()).to_string();
        let label = m.get(2).map(|l| l.as_str().trim().to_string());
        let kind = if starts_as_slurl(&url.to_ascii_lowercase()) {
            LinkKind::Slurl
        } else {
            LinkKind::Http
        };
        raws.push(Raw {
            start: whole.start(),
            end: whole.end(),
            url,
            label: label.filter(|l| !l.is_empty()),
            kind,
            bracketed: true,
            priority: 0,
        });
    }
    for m in SLURL.find_iter(text) {
        let trimmed = trim_trailing(m.as_str());
        raws.push(Raw {
            start: m.start(),
            end: m.start() + trimmed.len(),
            url: trimmed.to_string(),
            label: None,
            kind: LinkKind::Slurl,
            bracketed: false,
            priority: 1,
        });
    }
    for m in HTTP.find_iter(text) {
        let trimmed = trim_trailing(m.as_str());
        raws.push(Raw {
            start: m.start(),
            end: m.start() + trimmed.len(),
            url: trimmed.to_string(),
            label: None,
            kind: LinkKind::Http,
            bracketed: false,
            priority: 2,
        });
    }
    for m in EMAIL.find_iter(text) {
        raws.push(Raw {
            start: m.start(),
            end: m.end(),
            url: format!("mailto:{}", m.as_str()),
            label: Some(m.as_str().to_string()),
            kind: LinkKind::Email,
            bracketed: false,
            priority: 3,
        });
    }

    // Earliest match wins, and ties go to the higher-priority matcher.
    raws.sort_by(|a, b| a.start.cmp(&b.start).then(a.priority.cmp(&b.priority)));

    let mut segments: Vec<Segment> = Vec::new();
    let mut cursor = 0usize;
    for raw in raws {
        if raw.start < cursor || raw.end <= raw.start {
            continue; // overlaps a link we've already accepted
        }
        if raw.start > cursor {
            segments.push(Segment::Text {
                text: text[cursor..raw.start].to_string(),
            });
        }
        let trusted = match raw.kind {
            LinkKind::Slurl => {
                // secondlife:// is in-world so always trusted; maps links get checked by host.
                raw.url.to_ascii_lowercase().starts_with("secondlife://")
                    || host_of(&raw.url).map(|h| host_trusted(&h)).unwrap_or(false)
            }
            LinkKind::Http => host_of(&raw.url).map(|h| host_trusted(&h)).unwrap_or(false),
            LinkKind::Email => false,
        };
        let label = raw.label.unwrap_or_else(|| match raw.kind {
            LinkKind::Slurl => slurl_label(&raw.url),
            _ => raw.url.clone(),
        });
        segments.push(Segment::Link {
            url: raw.url,
            label,
            trusted,
            kind: raw.kind,
            bracketed: raw.bracketed,
        });
        cursor = raw.end;
    }
    if cursor < text.len() {
        segments.push(Segment::Text {
            text: text[cursor..].to_string(),
        });
    }
    segments
}

/// Policy for opening a user-supplied external URL (e.g. in-world LoadURL).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExternalUrlPolicy {
    pub allowed: bool,
    pub trusted: bool,
    pub normalized: String,
}

const ALLOWED_EXTERNAL_SCHEMES: &[&str] = &["http", "https", "mailto", "secondlife", "x-secondlife"];

fn normalize_external_url(url: &str) -> Option<String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return None;
    }
    let with_scheme = if trimmed.contains("://") {
        trimmed.to_string()
    } else if let Some((scheme, _)) = trimmed.split_once(':') {
        if !scheme.is_empty()
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        {
            trimmed.to_string()
        } else {
            format!("https://{trimmed}")
        }
    } else {
        format!("https://{trimmed}")
    };
    let (scheme, rest) = with_scheme.split_once(':')?;
    // The scheme goes out in small letters, the only spelling the opener
    // takes. A web address goes on with two slashes: a browser would read one
    // without them too, but nothing here would open it.
    let scheme = scheme.to_ascii_lowercase();
    let web = matches!(scheme.as_str(), "http" | "https");
    if !ALLOWED_EXTERNAL_SCHEMES.contains(&scheme.as_str()) || web && !rest.starts_with("//") {
        return None;
    }
    Some(format!("{scheme}:{rest}"))
}

/// Classify whether an external URL may be opened and whether it is trusted.
pub fn classify_external_url(url: &str) -> ExternalUrlPolicy {
    let Some(normalized) = normalize_external_url(url) else {
        return ExternalUrlPolicy {
            allowed: false,
            trusted: false,
            normalized: String::new(),
        };
    };
    // Only a web address is trusted by its host: where a mail address leads
    // is not told by one host in it.
    let web = normalized.starts_with("http:") || normalized.starts_with("https:");
    let trusted = normalized.starts_with("secondlife://")
        || web && host_of(&normalized).is_some_and(|host| host_trusted(&host));
    ExternalUrlPolicy {
        allowed: true,
        trusted,
        normalized,
    }
}

#[cfg(test)]
mod tests {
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
}
