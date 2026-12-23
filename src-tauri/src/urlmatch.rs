//! URL matching and trust classification for chat and IM.
//!
//! [`linkify`] breaks text into plain runs and [`Segment`] links, each carrying a
//! URL, label, trusted flag, and kind. The page keeps this grammar a second time
//! (`scanLinks` in sl-slurl.ts), for the lines it draws itself. The two are held
//! to each other by one list, `test/link-samples.json`: each side's tests read it
//! and compare what their grammar makes of every line with what the list says.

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
        .split(['/', '\\', '?', '#'])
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

/// Strip trailing punctuation that a URL shouldn't swallow, and a closing
/// parenthesis with no opening one of its own in the URL: that one closes a
/// bracket of the sentence around the link. The URL ends behind the last
/// character that is neither - found in one pass, however long the tail.
fn trim_trailing(url: &str) -> &str {
    let mut open = 0usize;
    let mut end = 0;
    for (at, c) in url.char_indices() {
        let kept = match c {
            '(' => {
                open += 1;
                true
            }
            ')' if open > 0 => {
                open -= 1;
                true
            }
            ')' | '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '"' | '>' | ']' => false,
            _ => true,
        };
        if kept {
            end = at + c.len_utf8();
        }
    }
    &url[..end]
}

/// The command links that name a place: where to go, a region, what to show
/// on the map. Each reads as the place it names; no other command is one.
const PLACE_COMMANDS: [&str; 3] = ["teleport", "region", "worldmap"];

/// Build a friendly label for a SLURL: `Region (x, y, z)` when it names a
/// place in the region, otherwise the region name, and failing that the raw
/// URL. The label says where the link leads, so a link without a height is
/// worded with the height it is taken to, 25.
fn slurl_label(url: &str) -> String {
    // Find the path that follows the scheme and host.
    let lower = url.to_ascii_lowercase();
    let (path, in_world) = if lower.starts_with("secondlife://") {
        (&url["secondlife://".len()..], true)
    } else if let Some(idx) = lower.find("/secondlife/") {
        (&url[idx + "/secondlife/".len()..], false)
    } else {
        return url.to_string();
    };

    let mut parts = path.split('/').filter(|p| !p.is_empty()).peekable();
    if in_world && parts.peek().is_some_and(|p| p.eq_ignore_ascii_case("app")) {
        // secondlife:///app/... is a command link. Behind "app" stands the
        // command, and behind one that names a place its region, with no
        // other word in between.
        let command = parts.nth(1).unwrap_or("");
        if !PLACE_COMMANDS.iter().any(|place| command.eq_ignore_ascii_case(place)) {
            return url.to_string();
        }
    } else {
        // Words a link may carry in front of its region.
        for lead in ["secondlife", "app", "secondlife"] {
            if parts.peek().is_some_and(|p| p.eq_ignore_ascii_case(lead)) {
                parts.next();
            }
        }
    }
    let Some(region) = parts.next() else {
        return url.to_string();
    };
    let region = decode_region(region);
    // The place is read by where its numbers stand: x and y have to be there.
    let x = parts.next().and_then(leading_int);
    let y = parts.next().and_then(leading_int);
    let z = parts.next().and_then(leading_int);
    match (x, y) {
        (Some(x), Some(y)) => format!("{region} ({x}, {y}, {})", z.unwrap_or(25)),
        _ => region,
    }
}

/// How many digits a number in a link may have. No place has one near that
/// long, and from the next digit on the page, which holds numbers another
/// way, would round what is read to the digit here.
const LINK_NUMBER_DIGITS: usize = 15;

/// A number as far as it is one: a sign if there is one, then the digits
/// the text leads with, whatever follows them ("128.5" is 128, and so is
/// "128?title=Home"). No digit there, or more than a number has, no number.
fn leading_int(text: &str) -> Option<i64> {
    let (negative, rest) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if digits > LINK_NUMBER_DIGITS {
        return None;
    }
    let value = rest[..digits].parse::<i64>().ok()?;
    Some(if negative { -value } else { value })
}

/// A region name as whoever wrote the link typed it: "+" and "%20" are
/// spaces. A name whose escapes do not add up - a stray "%", bytes that are
/// no UTF-8 - is left as written, escapes and all.
fn decode_region(part: &str) -> String {
    let plussed = part.replace('+', " ");
    percent_decode(&plussed).unwrap_or(plussed)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// The text with every escape in it decoded, or none when one of them is no
/// escape or the bytes they give are no text.
fn percent_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let high = hex_nibble(*bytes.get(i + 1)?)?;
            let low = hex_nibble(*bytes.get(i + 2)?)?;
            out.push((high << 4) | low);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Parse the input into an ordered run of text and link segments.
pub fn linkify(text: &str) -> Vec<Segment> {
    use once_cell::sync::Lazy;
    use regex::Regex;

    // The words of an address are matched in either case of the plain letters
    // and no further (`i-u`): to a pattern left to fold every letter, the long
    // s is an s, and "http" spelt with one would be taken for an address.
    //
    // `[ (secondlife://|http(s)://)URL  Label ]` becomes a masked label link.
    static BRACKET: Lazy<Regex> = Lazy::new(|| {
        Regex::new(r#"\[\s*((?i-u:secondlife://|https?://)[^\s\]]+)[ \t]+([^\]]*?)\s*\]"#).unwrap()
    });
    // SLURLs: either the secondlife:// scheme, or maps.secondlife.com / slurl.com
    // map links - both map hosts appear in the wild.
    static SLURL: Lazy<Regex> = Lazy::new(|| {
        Regex::new(
            r#"(?i-u:secondlife://|https?://(?:maps\.secondlife\.com|slurl\.com)/secondlife/)[^\s<>\]"]+"#,
        )
        .unwrap()
    });
    static HTTP: Lazy<Regex> = Lazy::new(|| Regex::new(r#"(?i-u:https?://)[^\s<>\]"]+"#).unwrap());
    // A mail address is plain letters throughout, and it starts and ends where
    // a plain letter or digit meets anything else - a letter of another
    // script beside it is no part of it.
    static EMAIL: Lazy<Regex> = Lazy::new(|| {
        Regex::new(r#"(?i-u)\b[a-z0-9._%+\-]+@[a-z0-9.\-]+\.[a-z]{2,}\b"#).unwrap()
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
#[path = "tests/urlmatch.rs"]
mod tests;
