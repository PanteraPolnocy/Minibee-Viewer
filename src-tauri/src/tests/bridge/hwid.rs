use super::*;

#[test]
fn fold_matches_ll_algorithm() {
    // "ABCDEFG" wraps around: byte0 = 'A'+'G', bytes1..5 = 'B'..'F'.
    let f = fold6(b"ABCDEFG");
    assert_eq!(f[0], b'A'.wrapping_add(b'G'));
    assert_eq!(f[1], b'B');
    assert_eq!(f[5], b'F');
}

#[test]
fn fold_stops_at_nul() {
    assert_eq!(fold6(b"AB\0CD"), fold6(b"AB"));
}

#[test]
fn md5_is_lowercase_hex_32() {
    let h = hex_md5(b"");
    assert_eq!(h, "d41d8cd98f00b204e9800998ecf8427e");
    assert_eq!(h.len(), 32);
}

#[test]
fn hex_md5_matches_write_macro_reference() {
    fn reference(bytes: &[u8]) -> String {
        use std::fmt::Write;
        let digest = Md5::new().chain_update(bytes).finalize();
        let mut out = String::with_capacity(32);
        for b in digest {
            let _ = write!(out, "{b:02x}");
        }
        out
    }
    for input in [
        &b""[..],
        b"abc",
        b"hello",
        &[0u8, 0xff, 1, 2, 3, 4],
        b"fold6 test vector",
    ] {
        assert_eq!(hex_md5(input), reference(input), "input {:?}", input);
    }
}

#[test]
fn persisted_device_id_is_created_once_and_read_back() {
    let dir = std::env::temp_dir().join(format!(
        "minibee-hwid-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).unwrap();

    let first = persisted_device_id(&dir).expect("id in a writable dir");
    assert_eq!(first.len(), 32);
    assert!(first.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
    // The second call must read the stored id, not draw a new one.
    assert_eq!(persisted_device_id(&dir).as_deref(), Some(first.as_str()));
    assert_eq!(std::fs::read_to_string(dir.join("device-id")).unwrap(), first);

    // A damaged file is replaced instead of being trusted.
    std::fs::write(dir.join("device-id"), "not hex").unwrap();
    let replaced = persisted_device_id(&dir).unwrap();
    assert_ne!(replaced, first);
    assert_eq!(replaced.len(), 32);

    // An unwritable location yields None rather than a one-off value.
    assert!(persisted_device_id(&dir.join("missing").join("deeper")).is_none());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn hwid_is_stable_and_nonempty() {
    let a = hwid();
    let b = hwid();
    assert_eq!(a.mac, b.mac);
    assert_eq!(a.id0, b.id0);
    assert_eq!(a.mac.len(), 32);
    assert_eq!(a.id0.len(), 32);
}
