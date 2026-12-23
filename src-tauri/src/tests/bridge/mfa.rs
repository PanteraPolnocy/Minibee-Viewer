use super::*;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn hmac_matches_rfc_4231() {
    // Test case 2: key "Jefe", data "what do ya want for nothing?".
    let mac = HmacSha256::new(b"Jefe").mac(&[b"what do ya want for nothing?"]);
    assert_eq!(hex(&mac), "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
    // Test case 6: a key longer than the block size is hashed first.
    let long_key = [0xaau8; 131];
    let mac = HmacSha256::new(&long_key).mac(&[b"Test Using Larger Than Block-Size Key - Hash Key First"]);
    assert_eq!(hex(&mac), "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54");
    // Splitting the message across parts must not change the result.
    let a = HmacSha256::new(b"k").mac(&[b"hello ", b"world"]);
    let b = HmacSha256::new(b"k").mac(&[b"hello world"]);
    assert_eq!(a, b);
}

#[test]
fn pbkdf2_matches_rfc_7914_vectors() {
    // P = "passwd", S = "salt", c = 1, dkLen = 64.
    let mut out = [0u8; 64];
    pbkdf2_sha256(b"passwd", b"salt", 1, &mut out);
    assert_eq!(
        hex(&out),
        "55ac046e56e3089fec1691c22544b605f94185216dde0465e68b9d57c20dacbc\
         49ca9cccf179b645991664b39d77ef317c71b845b1e30bd509112041d3a19783"
    );
    // P = "Password", S = "NaCl", c = 80000, dkLen = 64.
    pbkdf2_sha256(b"Password", b"NaCl", 80000, &mut out);
    assert_eq!(
        hex(&out),
        "4ddcd8f60b98be21830cee5ef22701f9641a4418d04c0414aeff08876b34ab56\
         a1d425a1225833549adb841b51c9b3176a272bdebba1d078478f62b397f33c8d"
    );
}

#[test]
fn seal_roundtrips_and_hides_the_hash() {
    let hash = "F7lS2yDj9kz0Q3mA1bC4dE5fG6hH7iJ8";
    let sealed = seal("correct horse", hash).expect("sealed");
    assert!(!sealed.contains(hash), "the hash must not appear in the record");
    assert_eq!(open("correct horse", &sealed).as_deref(), Some(hash));
    // Every seal gets its own salt, so the same input never repeats on disk.
    assert_ne!(seal("correct horse", hash).unwrap(), sealed);
}

#[test]
fn open_rejects_wrong_password_and_damage() {
    let sealed = seal("right", "the-hash").unwrap();
    assert_eq!(open("wrong", &sealed), None);
    assert_eq!(open("", &sealed), None);
    assert_eq!(open("right", ""), None);
    // Flip one ciphertext bit: the tag no longer matches.
    let mut record = B64.decode(&sealed).unwrap();
    let last = record.len() - 1;
    record[last] ^= 0x01;
    assert_eq!(open("right", &B64.encode(&record)), None);
    // A record from another version is not ours.
    let mut record = B64.decode(&sealed).unwrap();
    record[0] = VERSION + 1;
    assert_eq!(open("right", &B64.encode(&record)), None);
    // The old store kept the hash in the clear; that is not a record either.
    assert_eq!(open("right", "the-hash"), None);
    assert_eq!(open("right", "bm90IGEgcmVjb3Jk"), None);
    assert_eq!(open("right", &"A".repeat(MAX_SEALED_LEN + 4)), None);
}

#[test]
fn seal_needs_something_to_protect() {
    assert_eq!(seal("", "hash"), None);
    assert_eq!(seal("pw", ""), None);
}

#[test]
fn salts_come_from_the_os_and_differ() {
    let a = fresh_salt().expect("os random source");
    let b = fresh_salt().expect("os random source");
    assert_ne!(a, [0u8; SALT_LEN]);
    assert_ne!(a, b);
}

#[test]
fn unicode_passwords_and_long_hashes_survive() {
    let hash = "x".repeat(300);
    let sealed = seal("pässwörd 密码", &hash).unwrap();
    assert_eq!(open("pässwörd 密码", &sealed).as_deref(), Some(hash.as_str()));
    assert_eq!(open("pässwörd 密碼", &sealed), None);
}
