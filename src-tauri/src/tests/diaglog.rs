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
