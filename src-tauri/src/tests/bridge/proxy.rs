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
