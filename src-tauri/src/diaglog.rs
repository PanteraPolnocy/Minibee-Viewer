//! Diagnostic log, off by default. Turn it on with the `--enablelogfiles` CLI
//! flag or `MINIBEE_ENABLE_LOGFILES=1`. Once enabled, timestamped lines from
//! both Rust and the frontend (the latter via `bridge_log`) are gathered into a
//! single file; when it's off, every log call is a cheap no-op.

use std::fs::OpenOptions;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use once_cell::sync::Lazy;

static ENABLED: AtomicBool = AtomicBool::new(false);
static SINK: Lazy<Mutex<Option<std::fs::File>>> = Lazy::new(|| Mutex::new(None));

/// We keep our own subdirectory under the temp dir. On unix that can be a
/// directory every local user shares, so the folder has to be ours alone
/// before a line is written into it (see `claim_log_dir`): the log is then
/// not readable by anyone else, and nobody else can put a name of their own
/// choosing where a log file is about to be opened.
fn log_dir() -> std::path::PathBuf {
    std::env::temp_dir().join("minibee-viewer")
}

/// Make the log folder, and make sure it is this user's alone. In a shared
/// temp directory anyone may have made the folder first, or put a link there
/// in its place. So it has to be a real directory - not a link to one - whose
/// mode this process can set: only a directory's owner can do that, which is
/// how ownership is told. A folder that fails either test is left alone, and
/// no log is kept.
#[cfg(unix)]
fn claim_log_dir(dir: &std::path::Path) -> bool {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    if let Some(parent) = dir.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    // Made here and now, closed from the start: nobody was in it before us.
    if std::fs::DirBuilder::new().mode(0o700).create(dir).is_ok() {
        return true;
    }
    let real_dir = |d: &std::path::Path| std::fs::symlink_metadata(d).is_ok_and(|m| m.file_type().is_dir());
    real_dir(dir)
        && std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).is_ok()
        && real_dir(dir)
}

/// Elsewhere the temp directory is the user's own to begin with.
#[cfg(not(unix))]
fn claim_log_dir(dir: &std::path::Path) -> bool {
    std::fs::create_dir_all(dir).is_ok()
}

/// Full path to this instance's log file:
/// `<temp>/minibee-viewer/minibee-viewer-<pid>.log`. The pid keeps two
/// viewer instances from truncating each other's log.
pub fn path() -> std::path::PathBuf {
    log_dir().join(format!("minibee-viewer-{}.log", std::process::id()))
}

/// True when the user has asked for logging, whether via the flag or the env var.
pub fn wants_logging() -> bool {
    std::env::args().any(|a| a == "--enablelogfiles")
        || std::env::var("MINIBEE_ENABLE_LOGFILES")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false)
}

pub fn is_enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// Called once at startup to decide whether we're logging; if so, truncate the
/// file and open it.
pub fn init() {
    if !wants_logging() {
        return;
    }
    let dir = log_dir();
    if !claim_log_dir(&dir) {
        eprintln!("minibee-viewer: {} is not this user's own folder; no log is kept", dir.display());
        return;
    }
    // Ended instances leave their pid-named logs behind; sweep the stale ones
    // so the folder doesn't grow forever.
    if let Ok(entries) = std::fs::read_dir(&dir) {
        let cutoff = SystemTime::now() - std::time::Duration::from_secs(3 * 24 * 3600);
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with("minibee-viewer") || !name.ends_with(".log") {
                continue;
            }
            let stale = entry
                .metadata()
                .and_then(|m| m.modified())
                .map(|t| t < cutoff)
                .unwrap_or(false);
            if stale {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    // What an earlier run left under this pid goes first (removing a name never
    // follows a link), and the file then has to be new: a name that is there
    // all the same is refused, not opened.
    let file_path = path();
    let _ = std::fs::remove_file(&file_path);
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&file_path)
        .ok();
    if file.is_some() {
        if let Ok(mut guard) = SINK.lock() {
            *guard = file;
        }
        ENABLED.store(true, Ordering::Relaxed);
        log("rust", "diaglog started");
    }
}

fn millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// Append a single line in the form `<unix_ms> [<source>] <msg>`. Does nothing
/// unless logging is enabled.
pub fn log(source: &str, msg: &str) {
    if !is_enabled() {
        return;
    }
    if let Ok(mut guard) = SINK.lock() {
        if let Some(file) = guard.as_mut() {
            let _ = writeln!(file, "{} [{}] {}", millis(), source, msg);
            let _ = file.flush();
        }
    }
}

#[macro_export]
macro_rules! dlog {
    ($($arg:tt)*) => {
        if $crate::diaglog::is_enabled() {
            $crate::diaglog::log("rust", &format!($($arg)*));
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_by_default_is_noop() {
        // With no init() call we stay disabled, so this must neither panic nor write.
        assert!(!is_enabled());
        log("test", "should be dropped");
    }

    #[test]
    fn path_is_named_per_instance() {
        let expected = format!("minibee-viewer-{}.log", std::process::id());
        assert!(path().to_string_lossy().ends_with(&expected));
    }

    #[cfg(unix)]
    #[test]
    fn the_log_folder_must_be_a_real_directory_of_ours() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let base = std::env::temp_dir().join(format!("minibee-diaglog-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        // Made fresh: ours, and closed to everyone else.
        let fresh = base.join("fresh");
        assert!(claim_log_dir(&fresh));
        assert_eq!(mode(&fresh), 0o700);
        // Already there and ours, but open to others: closed again.
        let open = base.join("open");
        std::fs::create_dir(&open).unwrap();
        std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(claim_log_dir(&open));
        assert_eq!(mode(&open), 0o700);
        // A link is not a directory of ours, wherever it leads - and what it
        // leads to is left as it was.
        let target = base.join("target");
        std::fs::create_dir(&target).unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).unwrap();
        let link = base.join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(!claim_log_dir(&link));
        assert_eq!(mode(&target), 0o755);
        // Nor is a plain file.
        let file = base.join("file");
        std::fs::write(&file, b"x").unwrap();
        assert!(!claim_log_dir(&file));
        let _ = std::fs::remove_dir_all(&base);
    }
}
