//! Shared application state that Tauri manages for us.

use std::collections::hash_map::RandomState;
use std::collections::HashMap;
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex};

use md5::{Digest, Md5};
use serde_json::{json, Value};

use crate::bridge::circuit::Session;
use crate::codec::template::{build_registry, Registry};

/// Holds the login payload we need for auto-reconnect. That payload includes
/// the account password, so it is never kept as plaintext in the process: it is
/// XOR-obfuscated with a keystream derived from a per-run random key, so a
/// casual memory dump / `strings` scan cannot recover the password. This is
/// obfuscation, not a defence against a determined reverse-engineer - any
/// in-process secret has to be recoverable by the process itself - but it keeps
/// the credential from lingering in cleartext for the app's lifetime.
pub struct SecretStore {
    key: Vec<u8>,
    blob: Mutex<Option<Vec<u8>>>,
}

impl SecretStore {
    pub fn new() -> Self {
        // Seed a 32-byte key from the OS-randomised hasher; RandomState pulls
        // per-process entropy from the platform RNG, so we need no extra crypto crates.
        let mut key = Vec::with_capacity(32);
        while key.len() < 32 {
            let n = RandomState::new().build_hasher().finish();
            key.extend_from_slice(&n.to_ne_bytes());
        }
        key.truncate(32);
        SecretStore { key, blob: Mutex::new(None) }
    }

    fn keystream(&self, len: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(len + 16);
        let mut counter: u64 = 0;
        while out.len() < len {
            let mut h = Md5::new();
            h.update(&self.key);
            h.update(counter.to_be_bytes());
            out.extend_from_slice(&h.finalize());
            counter += 1;
        }
        out.truncate(len);
        out
    }

    fn xor(&self, data: &[u8]) -> Vec<u8> {
        let ks = self.keystream(data.len());
        data.iter().zip(ks.iter()).map(|(b, k)| b ^ k).collect()
    }

    /// Stash the login payload (obfuscated) so we can reconnect later.
    pub fn stash(&self, payload: &Value) {
        let bytes = serde_json::to_vec(payload).unwrap_or_default();
        *self.blob.lock().unwrap() = Some(self.xor(&bytes));
    }

    /// Recover the stored login payload, if we have one.
    pub fn reveal(&self) -> Option<Value> {
        let guard = self.blob.lock().unwrap();
        let enc = guard.as_ref()?;
        serde_json::from_slice(&self.xor(enc)).ok()
    }

    /// Whether a login is stashed: none is before the first login, and none
    /// after an explicit logout.
    pub fn holds_login(&self) -> bool {
        self.blob.lock().unwrap().is_some()
    }

    /// Zero out and drop the stored credential; called on logout.
    pub fn clear(&self) {
        let mut guard = self.blob.lock().unwrap();
        if let Some(b) = guard.as_mut() {
            for x in b.iter_mut() {
                *x = 0;
            }
        }
        *guard = None;
    }
}

impl Default for SecretStore {
    fn default() -> Self {
        Self::new()
    }
}

pub struct AppState {
    /// Shared client for destination and map lookups against fixed Linden hosts;
    /// this one follows redirects. Caller-supplied targets (login, map tiles)
    /// instead build a per-request, no-redirect client pinned to the guard-validated IP.
    pub http: reqwest::Client,
    /// The parsed message template, shared with the circuit reader tasks.
    pub registry: Arc<Registry>,
    /// Live UDP circuits, keyed by opaque session id.
    pub sessions: Mutex<HashMap<String, Arc<Session>>>,
    /// The engine circuit UI commands act on; there is only ever one active login.
    pub active_session: Mutex<Option<String>>,
    pub ua: String,
    pub version: Value,
    /// Obfuscated login payload for auto-reconnect. We fill it in on every
    /// successful login, regardless of the UI setting, so the user can turn
    /// auto-reconnect on mid-session and have it work; the setting only decides
    /// whether the cached payload is *used* on disconnect. Cleared on explicit logout.
    pub creds: SecretStore,
    /// Whether a window-close should be intercepted to confirm the logout first.
    /// The frontend sets this true while a session is live and false otherwise, so
    /// the login screen (and a close the user already confirmed) still closes immediately.
    pub close_guard: AtomicBool,
    /// Armed only when the user genuinely triggers the window's close control.
    /// `confirm_close` refuses to quit unless this is set, so no other code path
    /// (say, a malicious in-world link) can close the app.
    pub close_pending: AtomicBool,
    /// The Current Outfit folder id from the login inventory skeleton, kept so
    /// the outfit restore can re-rez attachments the sim didn't bring back.
    pub cof_folder: Mutex<String>,
    /// The inventory root folder id from login; accepting a task inventory
    /// offer has to name a folder to file the item into.
    pub inv_root: Mutex<String>,
    /// The Trash folder id from the login skeleton. A resident's inventory
    /// offer is copied into our inventory before we ever see the prompt, so a
    /// decline has to file that copy here itself.
    pub inv_trash: Mutex<String>,
    /// Bumped by every explicit logout. A reconnect records the value when it
    /// starts and, if it changed while the HTTP login was in flight, drops the
    /// reply instead of stashing credentials and handing the UI a session the
    /// user has just ended.
    pub logout_gen: AtomicU64,
    /// The folders landmarks are listed from (Landmarks, Favorites), from login.
    pub landmark_folders: Mutex<Vec<String>>,
    /// The folder scripts are listed from (Scripts), from login.
    pub script_folders: Mutex<Vec<String>>,
    /// The folder notecards are listed from (Notecards), from login.
    pub notecard_folders: Mutex<Vec<String>>,
    /// The grid this session logged into ("agni", "aditi", ...), for
    /// grid-derived infrastructure like the voice STUN servers.
    pub grid: Mutex<String>,
    /// Neighbour regions' voice endpoints, keyed "ip:port":
    /// (grid x, grid y, ProvisionVoiceAccountRequest url, VoiceSignalingRequest url).
    /// Filled as neighbours introduce themselves; cleared on region change.
    pub neighbour_voice: Mutex<std::collections::HashMap<String, (i64, i64, String, String)>>,
    /// The transformed LSL language data, cached per LSLSyntax cap URL.
    pub lsl_syntax: Mutex<Option<(String, serde_json::Value)>>,
    /// What the currency helper needs about this session, captured at login so
    /// money requests never take identity or endpoint from the frontend.
    pub currency: Mutex<Option<crate::bridge::currency::CurrencyContext>>,
    /// Message names the grid listed at login (`udp_blacklist`) as never valid
    /// over UDP; each circuit takes a copy when it opens.
    pub udp_blacklist: Mutex<std::collections::HashSet<String>>,
    /// The seed capability the last login reply named, with the simulator's
    /// address beside it. The session that login starts takes it over: the
    /// seed is what a region's capabilities are asked from, again if need be.
    pub login_seed: Mutex<Option<(String, String)>>,
}

/// Parse `major.minor.patch` from a three-part semver string.
pub fn cargo_semver_parts(version: &str) -> (u64, u64, u64) {
    let parts: Vec<&str> = version.split('.').collect();
    let parse = |i: usize| parts.get(i).and_then(|s| s.parse().ok()).unwrap_or(0);
    (parse(0), parse(1), parse(2))
}

/// Shared viewer identity for login, `bridge_version`, About, and updater UI.
pub fn viewer_identity_for_channel(channel: &str, major: u64, minor: u64, patch: u64, build: u64) -> Value {
    let semver = format!("{}.{}.{}", major, minor, patch);
    let login_version = format!("{}.{}.{}.{}", major, minor, patch, build);
    json!({
        "channel": channel,
        "semver": semver,
        "version": login_version,
        "loginBuild": build,
        "displayVersion": viewer_display_version(major, minor, patch, build, channel),
        "major": major,
        "minor": minor,
        "patch": patch,
        "build": build,
        "variant": channel_variant(channel),
    })
}

/// Viewer identity for this binary (`productName` base channel from config).
pub fn viewer_identity_for_product(channel_base: &str) -> Value {
    let (major, minor, patch) = cargo_semver_parts(env!("CARGO_PKG_VERSION"));
    let build = login_build_number(0);
    viewer_identity_for_channel(&viewer_channel(channel_base), major, minor, patch, build)
}

/// Short channel variant (`Release`, `Test`, etc.) from a full login channel name.
pub fn channel_variant(channel: &str) -> &str {
    channel.rsplit_once(' ').map(|(_, variant)| variant).unwrap_or(channel)
}

/// User-facing version label, e.g. `0.8.3 (12345) Release`.
pub fn viewer_display_version(major: u64, minor: u64, patch: u64, build: u64, channel: &str) -> String {
    format!(
        "{}.{}.{} ({}) {}",
        major,
        minor,
        patch,
        build,
        channel_variant(channel)
    )
}

/// Login channel name per Linden viewer-identifier conventions (`Name Release` / `Name Test`).
pub fn viewer_channel_variant(base: &str, test_build: bool) -> String {
    let base = base.trim();
    let base = if base.is_empty() { "Minibee-Viewer" } else { base };
    if test_build {
        format!("{base} Test")
    } else {
        format!("{base} Release")
    }
}

/// Login channel for this binary (`debug_assertions` -> Test, else Release).
pub fn viewer_channel(base: &str) -> String {
    viewer_channel_variant(base, cfg!(debug_assertions))
}

/// Fourth segment of the login `version` field (`major.minor.patch.build`).
/// Cargo.toml stays three-part; the build number is injected at compile time.
pub fn login_build_number(tauri_build: u64) -> u64 {
    if tauri_build > 0 {
        return tauri_build;
    }
    option_env!("MINIBEE_LOGIN_BUILD")
        .and_then(|s| s.parse().ok())
        .unwrap_or(0)
}

/// Build the version payload and user-agent string from Tauri package info.
pub fn version_payload(channel: &str, major: u64, minor: u64, patch: u64, build: u64) -> (Value, String) {
    let payload = viewer_identity_for_channel(channel, major, minor, patch, build);
    let ver_str = payload
        .get("version")
        .and_then(|v| v.as_str())
        .unwrap_or("0.0.0.0");
    let ua = format!("SecondLife/{} ({}; Minibee Viewer)", ver_str, channel);
    (payload, ua)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewer_display_version_formats_build_and_variant() {
        assert_eq!(
            viewer_display_version(0, 8, 3, 12345, "Minibee-Viewer Release"),
            "0.8.3 (12345) Release"
        );
        assert_eq!(
            viewer_display_version(1, 2, 3, 0, "Minibee-Viewer Test"),
            "1.2.3 (0) Test"
        );
    }

    #[test]
    fn viewer_channel_variants() {
        assert_eq!(viewer_channel_variant("Minibee-Viewer", false), "Minibee-Viewer Release");
        assert_eq!(viewer_channel_variant("Minibee-Viewer", true), "Minibee-Viewer Test");
        assert_eq!(viewer_channel_variant("", false), "Minibee-Viewer Release");
    }

    #[test]
    fn version_payload_always_four_part() {
        let (payload, ua) = version_payload("Minibee-Viewer", 1, 2, 3, 0);
        assert_eq!(payload["version"], "1.2.3.0");
        assert_eq!(payload["displayVersion"], "1.2.3 (0) Minibee-Viewer");
        assert_eq!(payload["channel"], "Minibee-Viewer");
        assert_eq!(payload["major"], 1);
        assert_eq!(payload["build"], 0);
        assert_eq!(ua, "SecondLife/1.2.3.0 (Minibee-Viewer; Minibee Viewer)");
    }

    #[test]
    fn secret_store_roundtrips_and_clears() {
        let store = SecretStore::new();
        assert!(store.reveal().is_none());
        assert!(!store.holds_login());
        let payload = json!({ "username": "ann.lee", "password": "s3cr3t!", "grid": "agni" });
        store.stash(&payload);
        assert!(store.holds_login());
        // The stored blob must never contain the raw plaintext password bytes.
        {
            let blob = store.blob.lock().unwrap();
            let enc = blob.as_ref().unwrap();
            let needle = b"s3cr3t!";
            let plaintext_present = enc.windows(needle.len()).any(|w| w == needle);
            assert!(!plaintext_present, "password stored in cleartext");
        }
        assert_eq!(store.reveal().unwrap(), payload);
        store.clear();
        assert!(store.reveal().is_none());
        assert!(!store.holds_login());
    }

    #[test]
    fn version_payload_with_build_metadata() {
        let (payload, ua) = version_payload("Minibee-Viewer", 1, 2, 3, 456);
        assert_eq!(payload["version"], "1.2.3.456");
        assert!(ua.contains("SecondLife/1.2.3.456"));
    }
}

impl AppState {
    pub fn new(version: Value, ua: String) -> Arc<Self> {
        let http = crate::bridge::http_client::builder()
            .user_agent(&ua)
            .gzip(true)
            .build()
            .expect("failed to build reqwest client");
        Arc::new(AppState {
            http,
            registry: Arc::new(build_registry()),
            sessions: Mutex::new(HashMap::new()),
            active_session: Mutex::new(None),
            ua,
            version,
            creds: SecretStore::new(),
            close_guard: AtomicBool::new(false),
            close_pending: AtomicBool::new(false),
            cof_folder: Mutex::new(String::new()),
            inv_root: Mutex::new(String::new()),
            inv_trash: Mutex::new(String::new()),
            logout_gen: AtomicU64::new(0),
            landmark_folders: Mutex::new(Vec::new()),
            script_folders: Mutex::new(Vec::new()),
            notecard_folders: Mutex::new(Vec::new()),
            grid: Mutex::new(String::new()),
            neighbour_voice: Mutex::new(std::collections::HashMap::new()),
            lsl_syntax: Mutex::new(None),
            currency: Mutex::new(None),
            udp_blacklist: Mutex::new(std::collections::HashSet::new()),
            login_seed: Mutex::new(None),
        })
    }

    pub fn session(&self, id: &str) -> Option<Arc<Session>> {
        self.sessions.lock().unwrap().get(id).cloned()
    }

    /// The engine circuit that UI commands operate on.
    pub fn active(&self) -> Option<Arc<Session>> {
        let id = self.active_session.lock().unwrap().clone()?;
        self.session(&id)
    }

    /// User-facing label, e.g. `0.8.3 (12345) Release`.
    pub fn display_version(&self) -> String {
        self.version
            .get("displayVersion")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    }
}
