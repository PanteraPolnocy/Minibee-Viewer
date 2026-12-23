//! Small shared helpers for the Second Life UDP/HTTP transport: normalising
//! addresses and UUIDs, rewriting seed-capability URLs, and parsing LLSD caps.

use std::collections::HashMap;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::{json, Value};

/// A Variable text field for the wire: NUL-terminated, pre-encoded as base64.
/// The codec decodes a plain string as base64 first, so a raw name such as
/// "Test" or "Door" (any base64-shaped word) used to go out as three junk
/// bytes - every text field must take this route.
pub fn vstr(s: &str) -> Value {
    json!(B64.encode(format!("{s}\0").as_bytes()))
}

/// Format 16 raw bytes as the canonical lowercase UUID string.
pub fn format_uuid_bytes(b: &[u8; 16]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(36);
    for (i, &byte) in b.iter().enumerate() {
        if matches!(i, 4 | 6 | 8 | 10) {
            s.push('-');
        }
        s.push(HEX[(byte >> 4) as usize] as char);
        s.push(HEX[(byte & 0x0f) as usize] as char);
    }
    s
}

/// Escape a string so it's safe inside XML text or attributes (the XML1
/// entities, plus both quote characters).
pub fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Format a 32-bit integer as a dotted IPv4 address.
pub fn long2ip(n: u32) -> String {
    format!(
        "{}.{}.{}.{}",
        (n >> 24) & 0xFF,
        (n >> 16) & 0xFF,
        (n >> 8) & 0xFF,
        n & 0xFF
    )
}

fn is_valid_ip(s: &str) -> bool {
    s.parse::<std::net::IpAddr>().is_ok()
}

/// Normalise a sim IP, which may arrive as an integer, a dotted string, a
/// numeric string, or a hostname.
pub fn normalize_sim_ip(value: &Value) -> String {
    match value {
        Value::Number(n) => {
            if let Some(u) = n.as_u64() {
                return long2ip((u & 0xFFFF_FFFF) as u32);
            }
            if let Some(i) = n.as_i64() {
                return long2ip((i as u64 & 0xFFFF_FFFF) as u32);
            }
            String::new()
        }
        Value::String(s) => normalize_sim_ip_str(s),
        _ => String::new(),
    }
}

pub fn normalize_sim_ip_str(raw: &str) -> String {
    let s = raw.trim_matches(|c| c == ' ' || c == '\t' || c == '"' || c == '\'');
    if s.is_empty() {
        return String::new();
    }
    if is_valid_ip(s) {
        return s.to_string();
    }
    if s.chars().all(|c| c.is_ascii_digit()) {
        if let Ok(u) = s.parse::<u64>() {
            return long2ip((u & 0xFFFF_FFFF) as u32);
        }
    }
    // Hostname: leave it unchanged. DNS gets resolved asynchronously at the
    // point of use (circuit::open via lookup_host); a blocking getaddrinfo
    // here would stall a Tokio worker thread.
    s.to_string()
}

fn hex_pair(hi: u8, lo: u8) -> Option<u8> {
    let hi = match hi {
        b'0'..=b'9' => hi - b'0',
        b'a'..=b'f' => hi - b'a' + 10,
        b'A'..=b'F' => hi - b'A' + 10,
        _ => return None,
    };
    let lo = match lo {
        b'0'..=b'9' => lo - b'0',
        b'a'..=b'f' => lo - b'a' + 10,
        b'A'..=b'F' => lo - b'A' + 10,
        _ => return None,
    };
    Some((hi << 4) | lo)
}

/// Convert a UUID string into its 16 raw bytes, or all zeros if it's malformed.
pub fn uuid_to_bytes(uuid: &str) -> [u8; 16] {
    let mut out = [0u8; 16];
    let mut slot = 0usize;
    let mut pending: Option<u8> = None;
    for b in uuid.bytes() {
        if !b.is_ascii_hexdigit() {
            continue;
        }
        match pending {
            None => pending = Some(b),
            Some(hi) => {
                if let Some(byte) = hex_pair(hi, b) {
                    if slot >= 16 {
                        return [0u8; 16];
                    }
                    out[slot] = byte;
                    slot += 1;
                } else {
                    return [0u8; 16];
                }
                pending = None;
            }
        }
    }
    if slot == 16 && pending.is_none() {
        out
    } else {
        [0u8; 16]
    }
}

static SEED_HAS_SCHEME: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)^[a-z][a-z0-9+.\-]*:").unwrap());
static SEED_SIMHOST_RAW: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)^(https?)://simhost-(\d+)/([0-9a-f]+)\.agni\.secondlife\.io(:\d+)?(/.*)?$")
        .unwrap()
});
static SEED_SIMHOST_PATH: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)^/([0-9a-f]+)\.agni\.secondlife\.io(:\d+)?(/cap/.*)$").unwrap()
});
static SIMHOST_HOST: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)^simhost-\d+$").unwrap());

/// Collapse the split simhost seed-capability form back into its single-host form
/// (e.g. `https://simhost-N/HEX.agni.secondlife.io/...` -> `https://simhost-NHEX...`).
pub fn normalize_seed_url(url: &str) -> String {
    let mut url = url.trim().to_string();
    if url.is_empty() {
        return String::new();
    }
    if !SEED_HAS_SCHEME.is_match(&url) {
        url = format!("https://{}", url.trim_start_matches('/'));
    }

    // Parsed-URL branch: a `simhost-N` host with `/HEX.agni.secondlife.io.../cap/...`.
    if let Ok(parsed) = reqwest::Url::parse(&url) {
        if let Some(host) = parsed.host_str() {
            if SIMHOST_HOST.is_match(host) {
                let mut full_path = parsed.path().to_string();
                if let Some(q) = parsed.query() {
                    full_path.push('?');
                    full_path.push_str(q);
                }
                if let Some(f) = parsed.fragment() {
                    full_path.push('#');
                    full_path.push_str(f);
                }
                if let Some(caps) = SEED_SIMHOST_PATH.captures(&full_path) {
                    let hex = &caps[1];
                    let port = caps
                        .get(2)
                        .map(|m| m.as_str().to_string())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| parsed.port().map(|p| format!(":{p}")).unwrap_or_default());
                    let tail = &caps[3];
                    return format!("https://{host}{hex}.agni.secondlife.io{port}{tail}");
                }
            }
        }
    }

    // Raw-string branch: match the URL text directly.
    if let Some(caps) = SEED_SIMHOST_RAW.captures(&url) {
        let n = &caps[2];
        let hex = &caps[3];
        let port = caps.get(4).map(|m| m.as_str()).unwrap_or("");
        let tail = caps.get(5).map(|m| m.as_str()).unwrap_or("");
        return format!("https://simhost-{n}{hex}.agni.secondlife.io{port}{tail}");
    }

    url
}

/// An address as it may be written to the diagnostic log or shown in an
/// error: the host it leads to (with its port), and nothing after it. The
/// path of a capability address is what grants the capability, and both the
/// log and a screenshot of an error are things that get sent to other people.
pub fn log_host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.split(['/', '?', '#']).next().unwrap_or("")
}

static LLSD_CAP_MAP: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)<key>([^<]+)</key>\s*<(?:uri|string)>([^<]+)</(?:uri|string)>").unwrap()
});
static LLSD_CAP_KEYS: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)<key>([^<]+)</key>\s*<(?:uri|string)>").unwrap());

/// Build the LLSD `<array>` of capability names we send to the seed cap.
pub fn llsd_array_xml(names: &[&str]) -> String {
    let mut inner = String::new();
    for name in names {
        inner.push_str("<string>");
        inner.push_str(&xml_escape(name));
        inner.push_str("</string>");
    }
    format!("<llsd><array>{inner}</array></llsd>\n")
}

/// Pull the capability name-to-URL pairs out of an LLSD map response.
pub fn llsd_cap_map(body: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for caps in LLSD_CAP_MAP.captures_iter(body) {
        map.insert(caps[1].to_string(), caps[2].to_string());
    }
    map
}

/// List the capability keys found in an LLSD map, in the order they appear.
pub fn llsd_cap_keys(body: &str) -> Vec<String> {
    LLSD_CAP_KEYS
        .captures_iter(body)
        .map(|c| c[1].to_string())
        .collect()
}

/// A seed grant becomes usable as soon as it carries at least one region cap.
pub fn seed_has_region_caps(keys: &[String]) -> bool {
    keys.iter().any(|k| {
        k.eq_ignore_ascii_case("eventqueueget")
            || k.eq_ignore_ascii_case("getdisplaynames")
            || k.eq_ignore_ascii_case("remoteparcelrequest")
    })
}

/// Strip leading and trailing spaces, tabs, and any wrapping single or double quotes.
pub fn trim_quotes(s: &str) -> String {
    s.trim_matches(|c| c == ' ' || c == '\t' || c == '"' || c == '\'')
        .to_string()
}

/// LLSD/XML-RPC truthiness: servers spell a boolean as true, 1, or "true".
pub fn truthy(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64().map(|i| i != 0).unwrap_or(false),
        Some(Value::String(s)) => s == "1" || s.eq_ignore_ascii_case("true"),
        _ => false,
    }
}

/// Every source file of the core with its text, for the tests that read the
/// sources themselves.
#[cfg(test)]
pub(crate) fn core_sources() -> Vec<(std::path::PathBuf, String)> {
    fn walk(dir: &std::path::Path, out: &mut Vec<(std::path::PathBuf, String)>) {
        for entry in std::fs::read_dir(dir).expect("the sources") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                walk(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let text = std::fs::read_to_string(&path).expect("a source file");
                out.push((path, text));
            }
        }
    }
    let mut out = Vec::new();
    walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_for_the_wire_ends_in_a_nul_and_is_not_read_as_base64() {
        // "Test" is base64 for three bytes, and those are what a bare "Test" sent.
        assert_eq!(B64.decode(vstr("Test").as_str().unwrap()).unwrap(), b"Test\0");
        assert_eq!(B64.decode(vstr("").as_str().unwrap()).unwrap(), b"\0");
    }

    #[test]
    fn xml_escape_covers_entities() {
        assert_eq!(xml_escape("a<b>&\"'"), "a&lt;b&gt;&amp;&quot;&apos;");
    }

    #[test]
    fn long2ip_big_endian() {
        assert_eq!(long2ip(0x7F00_0001), "127.0.0.1");
        assert_eq!(long2ip(0xC0A8_0101), "192.168.1.1");
    }

    #[test]
    fn normalize_sim_ip_from_integer() {
        // 3232235777 is 0xC0A80101, i.e. 192.168.1.1
        assert_eq!(normalize_sim_ip(&json!(3232235777u64)), "192.168.1.1");
    }

    #[test]
    fn normalize_sim_ip_from_dotted_and_numeric_string() {
        assert_eq!(normalize_sim_ip(&json!("54.10.20.30")), "54.10.20.30");
        assert_eq!(normalize_sim_ip(&json!("2130706433")), "127.0.0.1");
        assert_eq!(normalize_sim_ip(&json!("  \"8.8.8.8\" ")), "8.8.8.8");
    }

    #[test]
    fn uuid_to_bytes_round_trips_and_rejects_bad() {
        let b = uuid_to_bytes("00112233-4455-6677-8899-aabbccddeeff");
        assert_eq!(b[0], 0x00);
        assert_eq!(b[1], 0x11);
        assert_eq!(b[15], 0xff);
        assert_eq!(uuid_to_bytes("not-a-uuid"), [0u8; 16]);
    }

    #[test]
    fn normalize_seed_url_collapses_split_simhost() {
        // Split form: a `simhost-<digits>` host with a `/<hex>.agni.secondlife.io.../cap/...` path.
        let input = "https://simhost-1234/abcdef.agni.secondlife.io:12043/cap/foo";
        assert_eq!(
            normalize_seed_url(input),
            "https://simhost-1234abcdef.agni.secondlife.io:12043/cap/foo"
        );
    }

    #[test]
    fn normalize_seed_url_passthrough_for_normal_urls() {
        let u = "https://simhost-1234.agni.secondlife.io:12043/cap/x";
        assert_eq!(normalize_seed_url(u), u);
    }

    #[test]
    fn normalize_seed_url_adds_scheme() {
        assert_eq!(normalize_seed_url("example.com/x"), "https://example.com/x");
    }

    #[test]
    fn log_host_keeps_where_and_drops_the_key() {
        assert_eq!(
            log_host("https://simhost-0123abcd.agni.secondlife.io:12043/cap/aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"),
            "simhost-0123abcd.agni.secondlife.io:12043"
        );
        assert_eq!(log_host("https://example.org/a/b?c=d#e"), "example.org");
        assert_eq!(log_host("https://example.org?key=secret"), "example.org");
        assert_eq!(log_host("example.org/x"), "example.org");
        assert_eq!(log_host("https://example.org"), "example.org");
        assert_eq!(log_host(""), "");
    }

    #[test]
    fn llsd_array_xml_wraps_names() {
        let xml = llsd_array_xml(&["EventQueueGet", "GetDisplayNames"]);
        assert!(xml.contains("<string>EventQueueGet</string>"));
        assert!(xml.contains("<string>GetDisplayNames</string>"));
        assert!(xml.starts_with("<llsd><array>"));
    }

    #[test]
    fn llsd_cap_map_and_keys_parse() {
        let body = "<llsd><map>\
            <key>EventQueueGet</key><uri>https://sim/cap/eq</uri>\
            <key>GetDisplayNames</key><string>https://sim/cap/dn</string>\
            </map></llsd>";
        let map = llsd_cap_map(body);
        assert_eq!(map.get("EventQueueGet").unwrap(), "https://sim/cap/eq");
        assert_eq!(map.get("GetDisplayNames").unwrap(), "https://sim/cap/dn");
        let keys = llsd_cap_keys(body);
        assert_eq!(keys, vec!["EventQueueGet", "GetDisplayNames"]);
    }

    #[test]
    fn seed_has_region_caps_detects_needles() {
        assert!(seed_has_region_caps(&["EventQueueGet".into(), "Foo".into()]));
        assert!(seed_has_region_caps(&["remoteparcelrequest".into()]));
        assert!(!seed_has_region_caps(&["Foo".into(), "Bar".into()]));
    }

    #[test]
    fn trim_quotes_strips_wrapping() {
        assert_eq!(trim_quotes("  '\"abc\"'  "), "abc");
    }
}
