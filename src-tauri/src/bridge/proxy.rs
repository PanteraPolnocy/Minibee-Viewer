//! HTTP capability proxy. Redirects are handled by hand (the POST body survives
//! a 303, and redirects off-simhost are refused), with simhost IP pinning.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Mutex;
use std::time::Duration;

use once_cell::sync::Lazy;
use reqwest::redirect::Policy;
use reqwest::{Method, Url};
use serde_json::json;

use crate::bridge::util::{log_host, normalize_seed_url};
use crate::uitext::{ui_err, UiText};

/// Clients pooled by (user agent, DNS pin), most recently used last. Reusing a
/// client keeps its connection pool alive, so repeat calls to the same host -
/// the EventQueue long-poll above all - skip a fresh TCP+TLS handshake each
/// time. The pin is part of the key, so a cached client can still only connect
/// to the exact address that was validated for it; a different resolution is a
/// different key and gets its own client.
type ClientKey = (String, Option<(String, SocketAddr)>);
static CLIENT_CACHE: Lazy<Mutex<Vec<(ClientKey, reqwest::Client)>>> = Lazy::new(|| Mutex::new(Vec::new()));
const CLIENT_CACHE_CAP: usize = 8;

/// A pooled no-redirect client for this (user agent, pin) pair.
pub(crate) fn pooled_client(
    ua: &str,
    pin: &Option<(String, SocketAddr)>,
) -> Result<reqwest::Client, String> {
    let key: ClientKey = (ua.to_string(), pin.clone());
    let mut cache = CLIENT_CACHE.lock().unwrap();
    if let Some(idx) = cache.iter().position(|(k, _)| *k == key) {
        let entry = cache.remove(idx);
        let client = entry.1.clone();
        cache.push(entry);
        return Ok(client);
    }
    let mut builder = crate::bridge::http_client::builder()
        .user_agent(ua)
        .redirect(Policy::none())
        .gzip(true);
    if let Some((host, addr)) = pin {
        builder = builder.resolve(host, *addr);
    }
    let client = builder.build().map_err(|e| e.to_string())?;
    if cache.len() >= CLIENT_CACHE_CAP {
        cache.remove(0);
    }
    cache.push((key, client.clone()));
    Ok(client)
}

/// SSRF guard for a URL the core did not choose itself. Rejects loopback and private targets.
pub fn egress_block_reason(url: &str) -> Option<String> {
    let parsed = Url::parse(url).ok()?;
    match parsed.scheme() {
        "http" | "https" => {}
        other => return Some(format!("scheme not allowed: {other}")),
    }
    let host = parsed.host_str()?.to_ascii_lowercase();
    if host == "localhost" || host.ends_with(".localhost") {
        return Some("target resolves to localhost".into());
    }
    // `url` wraps IPv6 hosts in brackets when it serializes them, so strip those before parsing.
    let host_ip = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(&host);
    if let Ok(ip) = host_ip.parse::<IpAddr>() {
        if ip_is_private(&ip) {
            return Some(format!("target is a private/loopback address: {ip}"));
        }
    }
    None
}

/// The full SSRF guard: the literal check plus async DNS resolution.
pub async fn guard_url(url: &str) -> Result<(), String> {
    guard_url_pin(url).await.map(|_| ())
}

/// Like `guard_url`, but hands back the address it validated so the caller
pub async fn guard_url_pin(url: &str) -> Result<Option<(String, SocketAddr)>, String> {
    if let Some(reason) = egress_block_reason(url) {
        return Err(reason);
    }
    let parsed = match Url::parse(url) {
        Ok(u) => u,
        Err(_) => return Ok(None),
    };
    let host = match parsed.host_str() {
        Some(h) => h.to_string(),
        None => return Ok(None),
    };
    // IP literals were already taken care of by egress_block_reason.
    let stripped = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(&host);
    if stripped.parse::<IpAddr>().is_ok() {
        return Ok(None);
    }
    let port = parsed.port().unwrap_or_else(|| default_port(parsed.scheme()));
    // Fail closed: if the name won't resolve, we'd rather refuse than let the
    // fetch proceed against an address we never vetted.
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), port))
        .await
        .map_err(|e| {
            ui_err("err.targetHostUnresolved", json!({ "host": host, "error": e.to_string() }))
        })?
        .collect();
    if addrs.is_empty() {
        return Err(ui_err("err.targetHostNoAddresses", json!({ "host": host })));
    }
    if let Some(bad) = addrs.iter().find(|a| ip_is_private(&a.ip())) {
        return Err(ui_err("err.targetPrivateAddress", json!({ "ip": bad.ip().to_string() })));
    }
    let addr = addrs.iter().find(|a| a.is_ipv4()).or_else(|| addrs.first()).copied();
    Ok(addr.map(|a| (host, a)))
}

fn ip_is_private(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.octets()[0] == 0
                // carrier-grade NAT (100.64.0.0/10)
                || (v4.octets()[0] == 100 && (64..=127).contains(&v4.octets()[1]))
        }
        IpAddr::V6(v6) => {
            let seg = v6.segments();
            // 6to4 (2002::/16) tucks an IPv4 address into bits 16-48.
            if seg[0] == 0x2002 {
                let v4 = Ipv4Addr::from((((seg[1] as u32) << 16) | seg[2] as u32).to_be_bytes());
                if ip_is_private(&IpAddr::V4(v4)) {
                    return true;
                }
            }
            // Teredo (2001:0000::/32) hides the client IPv4 in the last 32 bits,
            // bitwise-inverted; a tunnel to an internal client has to be refused.
            if seg[0] == 0x2001 && seg[1] == 0x0000 {
                let client = !(((seg[6] as u32) << 16) | seg[7] as u32);
                if ip_is_private(&IpAddr::V4(Ipv4Addr::from(client.to_be_bytes()))) {
                    return true;
                }
            }
            // The NAT64 well-known prefix (64:ff9b::/96) carries an IPv4 in the last
            // 32 bits; on a network with a NAT64 gateway, that could actually reach it.
            if seg[0] == 0x0064 && seg[1] == 0xff9b && seg[2..6].iter().all(|&s| s == 0) {
                let v4 = Ipv4Addr::from((((seg[6] as u32) << 16) | seg[7] as u32).to_be_bytes());
                if ip_is_private(&IpAddr::V4(v4)) {
                    return true;
                }
            }
            v6.is_loopback()
                || v6.is_unspecified()
                // unique-local range, fc00::/7
                || (seg[0] & 0xfe00) == 0xfc00
                // link-local range, fe80::/10
                || (seg[0] & 0xffc0) == 0xfe80
                // IPv4-mapped or -compatible: check the v4 embedded inside
                || v6.to_ipv4().map(|m| ip_is_private(&IpAddr::V4(m))).unwrap_or(false)
        }
    }
}

pub struct ExchangeResult {
    pub status: u16,
    pub body: String,
    pub content_type: String,
}

/// Ceiling on a response body. A login reply carrying a big inventory
/// skeleton runs to several MB, so this is generous, but nothing legitimate
/// comes anywhere near it - and without a cap a misbehaving or hostile server
/// could have us buffer without bound.
pub(crate) const MAX_RESPONSE_BYTES: u64 = 64 * 1024 * 1024;

/// Whether a declared Content-Length fits under the cap (none declared: fine,
/// the streamed check below still applies).
fn declared_length_ok(content_length: Option<u64>, cap: u64) -> bool {
    content_length.map_or(true, |len| len <= cap)
}

/// Whether appending `chunk` bytes to `so_far` stays under the cap.
fn chunk_fits(so_far: usize, chunk: usize, cap: u64) -> bool {
    (so_far as u64).saturating_add(chunk as u64) <= cap
}

/// Why a body was not read whole.
pub(crate) enum BodyError {
    /// It is longer than the cap: the line that says so.
    TooLarge(UiText),
    /// The connection failed part way.
    Transport(reqwest::Error),
}

impl BodyError {
    /// As the text of a command's error.
    pub(crate) fn into_err(self) -> String {
        match self {
            BodyError::TooLarge(line) => line.err(),
            BodyError::Transport(e) => e.to_string(),
        }
    }
}

/// Read the whole body, but stop (with an error) past `cap` bytes. The
/// Content-Length precheck catches the honest case up front; the streamed
/// count catches chunked/compressed replies that declare nothing.
pub(crate) async fn read_body_capped(mut resp: reqwest::Response, cap: u64) -> Result<Vec<u8>, BodyError> {
    let declared = resp.content_length();
    if !declared_length_ok(declared, cap) {
        let args = json!({ "bytes": declared.unwrap_or(0), "limit": cap });
        return Err(BodyError::TooLarge(UiText::new("err.responseTooLargeDeclared", args)));
    }
    // Preallocate from the declared size, but never let a header alone make
    // us reserve tens of MB for a body that may never come.
    let mut out = Vec::with_capacity(declared.unwrap_or(0).min(1 << 20) as usize);
    while let Some(chunk) = resp.chunk().await.map_err(BodyError::Transport)? {
        if !chunk_fits(out.len(), chunk.len(), cap) {
            return Err(BodyError::TooLarge(UiText::new("err.responseTooLargeStreamed", json!({ "limit": cap }))));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

/// Bytes as text. Those that are UTF-8 already become the text as they stand,
/// with no second copy of them; what is not UTF-8 is replaced.
fn text_of(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

/// The body as text, under the same cap. What is not UTF-8 in it is replaced.
pub(crate) async fn read_text_capped(resp: reqwest::Response, cap: u64) -> Result<String, BodyError> {
    Ok(text_of(read_body_capped(resp, cap).await?))
}

fn is_simhost(host: &str) -> bool {
    let h = host.to_ascii_lowercase();
    // Has to be a genuine Linden simhost, not just anything that starts with
    // "simhost-" (a malicious redirect could spoof that, e.g. simhost-evil.attacker.com).
    h.starts_with("simhost-") && h.ends_with(".secondlife.io")
}

fn default_port(scheme: &str) -> u16 {
    if scheme.eq_ignore_ascii_case("http") {
        80
    } else {
        443
    }
}

/// Pin a URL to the IP we already validated, closing the DNS-rebinding window.
pub(crate) async fn resolve_public_pin(url: &str) -> Option<(String, SocketAddr)> {
    let parsed = Url::parse(url).ok()?;
    let host = parsed.host_str()?.to_string();
    let stripped = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(&host);
    if stripped.parse::<IpAddr>().is_ok() {
        return None;
    }
    let port = parsed.port().unwrap_or_else(|| default_port(parsed.scheme()));
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host(format!("{host}:{port}")).await.ok()?.collect();
    for a in addrs {
        if !ip_is_private(&a.ip()) {
            return Some((host, a));
        }
    }
    None
}

/// Work out the simhost pin for cap requests. Returns (pin, pinned IP).
pub async fn simhost_pin(url: &str, sim_ip: &str) -> (Option<(String, SocketAddr)>, String) {
    let parsed = match Url::parse(url) {
        Ok(u) => u,
        Err(_) => return (None, String::new()),
    };
    let host = match parsed.host_str() {
        Some(h) => h.to_string(),
        None => return (None, String::new()),
    };
    if !is_simhost(&host) {
        return (None, String::new());
    }
    let port = parsed.port().unwrap_or_else(|| default_port(parsed.scheme()));
    // sim_ip comes from the remote side (login / TeleportFinish / CrossedRegion), so
    // never pin to it when it points at a private/loopback address - otherwise the
    // guard validates the public DNS while the connection is quietly rerouted
    // internally (SSRF). The DNS fallback below follows the same rule.
    if !sim_ip.is_empty() {
        if let Ok(addr) = format!("{}:{}", sim_ip, port).parse::<SocketAddr>() {
            if !ip_is_private(&addr.ip()) {
                return (Some((host, addr)), sim_ip.to_string());
            }
        }
    }
    if let Ok(addrs) = tokio::net::lookup_host(format!("{}:{}", host, port)).await {
        if let Some(addr) = addrs.filter(|a| a.is_ipv4()).find(|a| !ip_is_private(&a.ip())) {
            let ip = addr.ip().to_string();
            return (Some((host, addr)), ip);
        }
    }
    (None, String::new())
}

/// Cap request that follows redirects by hand (POST preserved, off-simhost refused).
#[allow(clippy::too_many_arguments)]
pub async fn exchange(
    ua: &str,
    method: &str,
    url: &str,
    payload: &str,
    content_type: &str,
    headers: &[(String, String)],
    pin: Option<(String, SocketAddr)>,
    timeout: Duration,
    guard_initial: bool,
) -> Result<ExchangeResult, String> {
    let method_upper = method.to_ascii_uppercase();
    let has_body = matches!(method_upper.as_str(), "POST" | "PUT" | "PATCH");
    let mut cur_url = url.to_string();
    let mut redirects = 0u32;

    // Guard the initial target (resolves DNS and rejects private hosts) and keep
    // the address the guard validated; the redirect hops are guarded and repinned
    // further down. Every caller asks for the guard today. `guard_initial` may
    // only ever be false for an endpoint the user names themselves, such as a
    // grid on their own network - never for one a server or the interface
    // supplies.
    let guard_pin = if guard_initial {
        guard_url_pin(&cur_url).await?
    } else {
        if let Some(reason) = egress_block_reason(&cur_url) {
            // Even for the login endpoint, still refuse non-http(s) schemes.
            if reason.contains("scheme") {
                return Err(reason);
            }
        }
        resolve_public_pin(&cur_url).await
    };

    // Pin the validated address so we connect to the IP we actually checked, not a
    // possibly-rebound re-resolution at connect time. A simhost pin wins if it's set.
    let mut pinned = pin.or(guard_pin);
    let mut client = pooled_client(ua, &pinned)?;

    // A single wall-clock deadline covers the whole redirect chain (up to 6 hops), so
    // a slow chain can't tie up the EventQueue lane for ~6x the timeout.
    let deadline = std::time::Instant::now() + timeout;

    loop {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            return Err(ui_err("err.proxyTimeout", json!({})));
        }
        let m = Method::from_bytes(method_upper.as_bytes()).unwrap_or(Method::GET);
        let mut req = client.request(m, &cur_url).timeout(remaining);
        req = req.header("Accept", "application/llsd+xml, application/xml");
        for (k, v) in headers {
            req = req.header(k.as_str(), v.as_str());
        }
        if has_body {
            req = req.header("Content-Type", content_type).body(payload.to_string());
        }

        // The error's own words spell out the whole address. For a capability
        // that is its key, and these words reach the screen and the log - so
        // they name the host and no more.
        let resp = req.send().await.map_err(|e| {
            let error = format!("{} ({})", e.without_url(), log_host(&cur_url));
            ui_err("err.proxyHttpError", json!({ "error": error }))
        })?;
        let status = resp.status();
        let ctype = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();

        if status.is_redirection() && redirects < 6 {
            let location = resp
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .map(|s| s.to_string());
            if let Some(loc) = location {
                let orig_host = Url::parse(&cur_url).ok().and_then(|u| u.host_str().map(|h| h.to_string()));
                let next_abs = resolve_location(&cur_url, &loc);
                // What went out under TLS - a login body, a session header - is
                // never repeated in the clear, whichever host asks for it.
                if leaves_tls(&cur_url, &next_abs) {
                    return Err(ui_err(
                        "err.proxyHttpError",
                        json!({ "error": "redirect from https to a plain connection refused" }),
                    ));
                }
                let next_host = Url::parse(&next_abs).ok().and_then(|u| u.host_str().map(|h| h.to_string()));
                if let (Some(o), Some(n)) = (&orig_host, &next_host) {
                    // Keep simhost traffic on simhosts: a sim must never redirect its
                    // cap/EventQueue calls off to some other host. Non-simhost origins
                    // (login servers, general caps) are free to follow cross-host public
                    // redirects - each hop is still SSRF-guarded by guard_url below.
                    if is_simhost(o) && !o.eq_ignore_ascii_case(n) && !is_simhost(n) {
                        return Err(ui_err("err.simhostRedirectLeftSim", json!({ "from": o, "to": n })));
                    }
                }
                // Re-run the SSRF guard on the redirect target (this resolves
                // DNS), so a 3xx can't bounce us onto an internal or metadata
                // host - and REPIN the client to the address the guard just
                // validated: the previous host's pin doesn't cover this one,
                // and an unpinned connect would re-resolve, reopening the
                // rebinding window mid-chain. A same-host hop keeps the pin
                // already in force rather than trusting a fresh lookup.
                let hop_pin = guard_url_pin(&next_abs).await?;
                let same_pinned_host = match (&pinned, &next_host) {
                    (Some((h, _)), Some(n)) => h.eq_ignore_ascii_case(n),
                    _ => false,
                };
                if !same_pinned_host {
                    pinned = hop_pin;
                    client = pooled_client(ua, &pinned)?;
                }
                cur_url = next_abs;
                redirects += 1;
                continue;
            }
        }

        let bytes = read_body_capped(resp, MAX_RESPONSE_BYTES).await.map_err(BodyError::into_err)?;
        crate::bridge::netmeter::note_in(crate::bridge::netmeter::Lane::Http, bytes.len());
        if has_body {
            crate::bridge::netmeter::note_out(crate::bridge::netmeter::Lane::Http, payload.len());
        }
        return Ok(ExchangeResult {
            status: status.as_u16(),
            body: text_of(bytes),
            content_type: ctype,
        });
    }
}

/// Whether following a redirect from `from` to `to` would take a request that
/// went out under TLS onto anything else. A target that cannot be read as a
/// URL counts as leaving too.
fn leaves_tls(from: &str, to: &str) -> bool {
    let https = |url: &str| Url::parse(url).is_ok_and(|u| u.scheme() == "https");
    https(from) && !https(to)
}

fn resolve_location(base: &str, location: &str) -> String {
    if Url::parse(location).is_ok() {
        return normalize_seed_url(location);
    }
    if let Ok(base_url) = Url::parse(base) {
        if let Ok(joined) = base_url.join(location) {
            return joined.to_string();
        }
    }
    location.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_pool_reuses_hits_and_stays_capped() {
        // Unique UAs so this test never collides with other tests' entries.
        let pin = Some(("simhost-t.agni.secondlife.io".to_string(), "10.0.0.1:12043".parse().unwrap()));
        // Fill well past the cap; every call must still succeed.
        for i in 0..(CLIENT_CACHE_CAP + 4) {
            pooled_client(&format!("pool-test-ua-{i}"), &pin).unwrap();
        }
        assert!(CLIENT_CACHE.lock().unwrap().len() <= CLIENT_CACHE_CAP);
        // A repeat of the newest key is a hit: the cache must not grow.
        let len_before = CLIENT_CACHE.lock().unwrap().len();
        pooled_client(&format!("pool-test-ua-{}", CLIENT_CACHE_CAP + 3), &pin).unwrap();
        assert_eq!(CLIENT_CACHE.lock().unwrap().len(), len_before);
        // A different pin for the same UA is a different client.
        pooled_client(&format!("pool-test-ua-{}", CLIENT_CACHE_CAP + 3), &None).unwrap();
        assert!(CLIENT_CACHE.lock().unwrap().len() <= CLIENT_CACHE_CAP);
    }

    #[test]
    fn allows_public_sl_and_opensim_hosts() {
        assert!(egress_block_reason("https://simhost-01234.agni.secondlife.io:12043/cap/x").is_none());
        assert!(egress_block_reason("https://maps.secondlife.com/foo").is_none());
        assert!(egress_block_reason("http://login.osgrid.org:80/cap").is_none());
        assert!(egress_block_reason("https://8.8.8.8/cap").is_none());
    }

    #[test]
    fn blocks_loopback_and_private() {
        assert!(egress_block_reason("http://127.0.0.1:8794/proxy").is_some());
        assert!(egress_block_reason("http://localhost/x").is_some());
        assert!(egress_block_reason("http://192.168.1.10/x").is_some());
        assert!(egress_block_reason("http://10.0.0.5/x").is_some());
        assert!(egress_block_reason("http://169.254.1.1/x").is_some());
        assert!(egress_block_reason("http://[::1]/x").is_some());
        assert!(egress_block_reason("http://[fd00::1]/x").is_some());
    }

    #[test]
    fn blocks_ipv6_tunnels_wrapping_private_v4() {
        // 6to4 (2002::/16) that embeds 10.0.0.1 -> 2002:0a00:0001::
        assert!(egress_block_reason("http://[2002:0a00:0001::]/x").is_some());
        // 6to4 that embeds a public v4 (8.8.8.8 -> 2002:0808:0808::) stays allowed.
        assert!(egress_block_reason("http://[2002:0808:0808::]/x").is_none());
        // Teredo (2001:0000::/32) carrying client v4 = 192.168.0.1. The client field
        // is the inverted last 32 bits: ~0xC0A80001 = 0x3F57FFFE.
        assert!(egress_block_reason("http://[2001:0000:4136:e378:8000:63bf:3f57:fffe]/x").is_some());
    }

    #[test]
    fn blocks_non_http_schemes() {
        assert!(egress_block_reason("file:///etc/passwd").is_some());
        assert!(egress_block_reason("ftp://example.com/x").is_some());
    }

    #[test]
    fn response_cap_checks_declared_length_and_streamed_total() {
        // A skeleton-sized login reply fits; an absurd declaration does not.
        assert!(declared_length_ok(Some(8 * 1024 * 1024), MAX_RESPONSE_BYTES));
        assert!(declared_length_ok(None, MAX_RESPONSE_BYTES));
        assert!(!declared_length_ok(Some(MAX_RESPONSE_BYTES + 1), MAX_RESPONSE_BYTES));
        // The streamed count trips exactly past the cap, and never overflows.
        assert!(chunk_fits(0, 100, 100));
        assert!(!chunk_fits(1, 100, 100));
        assert!(!chunk_fits(usize::MAX, usize::MAX, MAX_RESPONSE_BYTES));
    }

    /// One canned answer, as a server on a loopback port sends it.
    async fn served(answer: &'static [u8]) -> reqwest::Response {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            // The whole request is taken first: a socket closed with part of
            // it unread can reset the connection under the answer.
            let (mut request, mut part) = (Vec::new(), [0u8; 512]);
            while !request.ends_with(b"\r\n\r\n") {
                match socket.read(&mut part).await {
                    Ok(n) if n > 0 => request.extend_from_slice(&part[..n]),
                    _ => break,
                }
            }
            let _ = socket.write_all(answer).await;
            let _ = socket.shutdown().await;
        });
        let client = crate::bridge::http_client::builder().no_proxy().build().unwrap();
        client.get(url).timeout(Duration::from_secs(20)).send().await.unwrap()
    }

    fn refused<T>(read: Result<T, BodyError>) -> UiText {
        match read {
            Err(BodyError::TooLarge(line)) => line,
            Err(BodyError::Transport(e)) => panic!("the connection failed: {e}"),
            Ok(_) => panic!("a body past the cap was read"),
        }
    }

    #[tokio::test]
    async fn a_body_is_read_whole_up_to_the_cap_and_no_further() {
        const DECLARED: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\na feed";
        const CHUNKED: &[u8] =
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n6\r\na feed\r\n0\r\n\r\n";
        for answer in [DECLARED, CHUNKED] {
            let whole = read_body_capped(served(answer).await, 6).await;
            assert_eq!(whole.ok().as_deref(), Some(&b"a feed"[..]));
        }
        // A byte too many, said up front: refused before any of it is read.
        assert_eq!(
            refused(read_body_capped(served(DECLARED).await, 5).await),
            UiText::new("err.responseTooLargeDeclared", json!({ "bytes": 6, "limit": 5 }))
        );
        // Not said up front: refused when what arrives passes the cap.
        assert_eq!(
            refused(read_body_capped(served(CHUNKED).await, 5).await),
            UiText::new("err.responseTooLargeStreamed", json!({ "limit": 5 }))
        );
    }

    #[tokio::test]
    async fn a_text_keeps_to_the_cap_and_what_is_not_utf8_in_it_is_replaced() {
        const ANSWER: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\na\xffb";
        assert_eq!(read_text_capped(served(ANSWER).await, 3).await.ok().as_deref(), Some("a\u{fffd}b"));
        assert_eq!(refused(read_text_capped(served(ANSWER).await, 2).await).key, "err.responseTooLargeDeclared");
    }

    // An answer can run to megabytes, and nearly all of them are UTF-8: those
    // are handed on in the buffer they were read into.
    #[test]
    fn text_is_the_bytes_themselves_when_they_are_utf8() {
        let bytes = "za\u{17c}\u{f3}\u{142}\u{107} g\u{119}\u{15b}l\u{105} ja\u{17a}\u{144}".as_bytes().to_vec();
        let read_into = bytes.as_ptr();
        let text = text_of(bytes);
        assert_eq!(text, "za\u{17c}\u{f3}\u{142}\u{107} g\u{119}\u{15b}l\u{105} ja\u{17a}\u{144}");
        assert_eq!(text.as_ptr(), read_into, "the same buffer, not a copy of it");
        // What is not UTF-8 is replaced and the rest kept, wherever it stands.
        assert_eq!(text_of(b"a\xffb".to_vec()), "a\u{fffd}b");
        assert_eq!(text_of(b"\xff".to_vec()), "\u{fffd}");
        assert_eq!(text_of(b"ab\xe2\x82".to_vec()), "ab\u{fffd}", "a character cut short at the end");
        assert_eq!(text_of(Vec::new()), "");
    }

    /// A read of the HTTP library's own takes whatever the other end cares to
    /// send, so the capped reader is the only place a body is read.
    #[test]
    fn no_answer_is_read_past_the_capped_reader_anywhere_in_the_core() {
        let uncapped =
            regex::Regex::new(r"\.(?:text|text_with_charset|bytes|json|chunk)(?:::<[^()]*>)?\([^()]*\)\s*\.await").unwrap();
        let mut reads = Vec::new();
        for (path, text) in crate::bridge::util::core_sources() {
            let found = uncapped.find_iter(&text).count();
            if found > 0 {
                reads.push((path.file_name().unwrap().to_string_lossy().into_owned(), found));
            }
        }
        assert_eq!(reads, [("proxy.rs".to_string(), 1)], "files that read a body, and how often");
    }

    #[test]
    fn a_redirect_may_not_leave_tls() {
        let login = "https://login.agni.lindenlab.com/cgi-bin/login.cgi";
        assert!(leaves_tls(login, "http://login.agni.lindenlab.com/cgi-bin/login.cgi"));
        assert!(leaves_tls(login, "http://elsewhere.example/"));
        assert!(leaves_tls(login, "ftp://login.agni.lindenlab.com/x"));
        assert!(leaves_tls(login, "not a url"));
        assert!(!leaves_tls(login, "https://elsewhere.example/next"));
        assert!(!leaves_tls(login, "HTTPS://login.agni.lindenlab.com/again"));
        // A request that was plain to begin with has nothing to lose.
        assert!(!leaves_tls("http://sim.example:9000/cap", "http://sim.example:9000/cap/2"));
        assert!(!leaves_tls("http://sim.example:9000/cap", "https://sim.example/cap"));
    }

    #[test]
    fn is_simhost_requires_linden_domain() {
        assert!(is_simhost("simhost-08de0e0b.agni.secondlife.io"));
        // Anything that merely starts with the prefix is a spoof attempt, so reject it.
        assert!(!is_simhost("simhost-evil.attacker.com"));
        assert!(!is_simhost("simhost-1234.example.org"));
        assert!(!is_simhost("maps.secondlife.com"));
    }
}
