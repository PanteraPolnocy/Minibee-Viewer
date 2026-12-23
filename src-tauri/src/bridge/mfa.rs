//! Sealing the MFA "remember this device" hash for storage on disk.
//!
//! After a successful authenticator check the grid hands back an `mfa_hash`;
//! presenting it on later logins skips the code prompt. It never sits on disk
//! in the clear: the record is sealed under the account password and opened
//! with the password typed at login. Being authenticated, it opens to nothing
//! under any other password, so a typo sends no hash at all and the grid's own
//! password check decides the outcome.
//!
//! Construction (encrypt-then-MAC from SHA-256 alone, so no extra crates):
//! PBKDF2-HMAC-SHA256 over the password and a fresh salt derives an encryption
//! key and a MAC key; the hash is XORed with an HMAC counter-mode keystream;
//! an HMAC tag over version, salt and ciphertext authenticates the record. A
//! wrong password, a stale format, or a tampered record fails the tag check
//! and opens to nothing - the caller then just asks for a code again.

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use sha2::{Digest, Sha256};

const VERSION: u8 = 1;
const SALT_LEN: usize = 16;
const TAG_LEN: usize = 32;
const KEY_LEN: usize = 32;
/// PBKDF2 rounds. The record is worthless without the password, so this only
/// has to make offline password guessing against the tag expensive.
const ITERATIONS: u32 = 200_000;
/// An mfa_hash is a short token; anything past this is not one of our records.
const MAX_SEALED_LEN: usize = 4096;

/// HMAC-SHA256 with the padded-key states prepared once, so the PBKDF2 loop
/// costs two compressions per round instead of re-padding the key each time.
struct HmacSha256 {
    inner: Sha256,
    outer: Sha256,
}

impl HmacSha256 {
    fn new(key: &[u8]) -> Self {
        let mut block = [0u8; 64];
        if key.len() > block.len() {
            block[..KEY_LEN].copy_from_slice(&Sha256::digest(key));
        } else {
            block[..key.len()].copy_from_slice(key);
        }
        let mut inner = Sha256::new();
        let mut outer = Sha256::new();
        inner.update(block.map(|b| b ^ 0x36));
        outer.update(block.map(|b| b ^ 0x5c));
        HmacSha256 { inner, outer }
    }

    fn mac(&self, parts: &[&[u8]]) -> [u8; 32] {
        let mut inner = self.inner.clone();
        for part in parts {
            inner.update(part);
        }
        let mut outer = self.outer.clone();
        outer.update(inner.finalize());
        outer.finalize().into()
    }
}

/// PBKDF2 (RFC 8018) with HMAC-SHA256 as the PRF, filling `out` in full.
fn pbkdf2_sha256(password: &[u8], salt: &[u8], iterations: u32, out: &mut [u8]) {
    let prf = HmacSha256::new(password);
    for (index, chunk) in out.chunks_mut(32).enumerate() {
        let block_number = (index as u32 + 1).to_be_bytes();
        let mut u = prf.mac(&[salt, &block_number]);
        let mut acc = u;
        for _ in 1..iterations {
            u = prf.mac(&[&u]);
            for (a, b) in acc.iter_mut().zip(u.iter()) {
                *a ^= b;
            }
        }
        chunk.copy_from_slice(&acc[..chunk.len()]);
    }
}

/// Encryption and MAC keys for one record: one PBKDF2 block of master key
/// (a second block would double the cost), expanded into the two subkeys.
fn derive_keys(password: &str, salt: &[u8]) -> (HmacSha256, HmacSha256) {
    let mut master = [0u8; KEY_LEN];
    pbkdf2_sha256(password.as_bytes(), salt, ITERATIONS, &mut master);
    let expand = HmacSha256::new(&master);
    let keys = (
        HmacSha256::new(&expand.mac(&[b"minibee-mfa-enc"])),
        HmacSha256::new(&expand.mac(&[b"minibee-mfa-mac"])),
    );
    master.fill(0);
    keys
}

/// XOR `data` with the HMAC counter-mode keystream, in place. Every record has
/// its own salt and therefore its own key, so the counter alone keeps blocks
/// distinct; the salt is mixed in as well so nothing depends on that argument.
fn apply_keystream(enc: &HmacSha256, salt: &[u8], data: &mut [u8]) {
    for (counter, chunk) in data.chunks_mut(32).enumerate() {
        let block = enc.mac(&[salt, &(counter as u32).to_be_bytes()]);
        for (d, k) in chunk.iter_mut().zip(block.iter()) {
            *d ^= k;
        }
    }
}

fn tag_for(mac: &HmacSha256, salt: &[u8], ciphertext: &[u8]) -> [u8; TAG_LEN] {
    mac.mac(&[&[VERSION], salt, ciphertext])
}

/// Constant-time equality, so a tag check leaks nothing through timing.
fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// A salt unique to this record, straight from the OS random source. `None`
/// if that source fails, which no caller should paper over with a weaker one.
fn fresh_salt() -> Option<[u8; SALT_LEN]> {
    let mut salt: [u8; SALT_LEN] = Default::default();
    getrandom::fill(&mut salt).ok()?;
    Some(salt)
}

/// Seal `hash` under `password`. Empty inputs have nothing to protect and
/// yield `None`; so does an unavailable random source (the record is then
/// simply not remembered, and the next login asks for a code).
pub fn seal(password: &str, hash: &str) -> Option<String> {
    if password.is_empty() || hash.is_empty() {
        return None;
    }
    let salt = fresh_salt()?;
    let (enc, mac) = derive_keys(password, &salt);
    let mut body = hash.as_bytes().to_vec();
    apply_keystream(&enc, &salt, &mut body);
    let tag = tag_for(&mac, &salt, &body);
    let mut record = Vec::with_capacity(1 + SALT_LEN + TAG_LEN + body.len());
    record.push(VERSION);
    record.extend_from_slice(&salt);
    record.extend_from_slice(&tag);
    record.extend_from_slice(&body);
    Some(B64.encode(record))
}

/// Recover the hash from a record sealed by [`seal`]. `None` for a wrong
/// password, a record in another format (the old plaintext store included),
/// or anything tampered with.
pub fn open(password: &str, sealed: &str) -> Option<String> {
    let sealed = sealed.trim();
    if password.is_empty() || sealed.is_empty() || sealed.len() > MAX_SEALED_LEN {
        return None;
    }
    let record = B64.decode(sealed).ok()?;
    if record.len() <= 1 + SALT_LEN + TAG_LEN || record[0] != VERSION {
        return None;
    }
    let salt = &record[1..1 + SALT_LEN];
    let tag = &record[1 + SALT_LEN..1 + SALT_LEN + TAG_LEN];
    let mut body = record[1 + SALT_LEN + TAG_LEN..].to_vec();
    let (enc, mac) = derive_keys(password, salt);
    if !ct_eq(&tag_for(&mac, salt, &body), tag) {
        return None;
    }
    apply_keystream(&enc, salt, &mut body);
    String::from_utf8(body).ok().filter(|s| !s.is_empty())
}

#[cfg(test)]
#[path = "../tests/bridge/mfa.rs"]
mod tests;
