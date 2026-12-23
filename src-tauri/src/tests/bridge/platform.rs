use super::*;

#[test]
fn windows_login_version_shortens() {
    assert_eq!(windows_login_version("10.0.26200"), "10.0");
    assert_eq!(windows_login_version("11"), "11.0");
}

#[test]
fn login_platform_is_populated() {
    let p = login_platform();
    assert!(!p.platform.is_empty());
    assert!(!p.platform_version.is_empty());
    assert!(!p.platform_string.is_empty());
}

#[test]
fn play_store_flag_is_android_only() {
    // Whatever the build environment says, a non-Android target is never
    // the Play edition.
    if !cfg!(target_os = "android") {
        assert!(!play_store_build());
    }
}

#[test]
fn address_size_matches_pointer_width() {
    let size = login_address_size();
    assert!(size == 32 || size == 64);
}
