//! The viewer's persistent key-value store: one JSON file in the app data
//! directory, next to the chat logs. The webview works out of memory and
//! pushes snapshots here, so preferences survive webview storage wipes and
//! are shared by every instance on the machine.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::uitext::ui_err;

type Cmd = Result<Value, String>;

/// Settings are small; anything bigger than this is not settings.
const MAX_STORE_BYTES: usize = 1024 * 1024;

/// The app data directory could not be found or created.
fn no_data_directory() -> String {
    ui_err("err.noDataDirectory", json!({}))
}

fn store_path(app: &tauri::AppHandle) -> Option<PathBuf> {
    Some(crate::bridge::scripts::app_data_dir(app)?.join("settings.json"))
}

/// Read the store. No file yet is an empty store, and so is a file that holds
/// no JSON object: the frontend treats an empty object as "use defaults". A
/// file that is there and cannot be read is an error and never an empty
/// store, because what is saved next is laid over what was read.
pub fn read_store(path: &Path) -> Result<Value, String> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(json!({})),
        Err(e) => return Err(ui_err("err.settingsReadFailed", json!({ "error": e.to_string() }))),
    };
    Ok(match serde_json::from_slice::<Value>(&bytes) {
        Ok(v) if v.is_object() => v,
        _ => json!({}),
    })
}

/// Replace the store atomically: write a sibling temp file, then rename it
/// over the old one, so a crash mid-write never leaves half a settings file.
/// The temp file is this process's own: two instances saving at once into
/// one would have one of them put a half-written file in the store's place.
pub fn write_store(path: &Path, data: &Value) -> Result<(), String> {
    if !data.is_object() {
        return Err(ui_err("err.settingsNotAnObject", json!({})));
    }
    let text = serde_json::to_string_pretty(data)
        .map_err(|e| ui_err("err.badSettings", json!({ "error": e.to_string() })))?;
    if text.len() > MAX_STORE_BYTES {
        return Err(ui_err("err.settingsTooLarge", json!({})));
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| {
            ui_err("err.dataDirCreateFailed", json!({ "error": e.to_string() }))
        })?;
    }
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    let replaced = std::fs::write(&tmp, text)
        .map_err(|e| ui_err("err.settingsWriteFailed", json!({ "error": e.to_string() })))
        .and_then(|()| {
            std::fs::rename(&tmp, path)
                .map_err(|e| ui_err("err.settingsReplaceFailed", json!({ "error": e.to_string() })))
        });
    if replaced.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    replaced
}

/// What `settings_load` answers for the store at `path`.
fn load_reply(path: &Path) -> Cmd {
    Ok(json!({ "ok": true, "settings": read_store(path)?, "path": path.to_string_lossy() }))
}

/// The stored settings object, plus where it lives (shown in About).
#[tauri::command]
pub fn settings_load(app: tauri::AppHandle) -> Cmd {
    load_reply(&store_path(&app).ok_or_else(no_data_directory)?)
}

/// Replace the stored settings object.
#[tauri::command]
pub fn settings_save(app: tauri::AppHandle, settings: Value) -> Cmd {
    let path = store_path(&app).ok_or_else(no_data_directory)?;
    write_store(&path, &settings)?;
    Ok(json!({ "ok": true }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::uitext::{plain, UiText};

    /// An empty directory of one test's own.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("minibee-settings-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn key_of(err: &str) -> String {
        UiText::decode(err).unwrap().key
    }

    fn names_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn temp_of(path: &Path, process: u32) -> PathBuf {
        path.with_extension(format!("json.{process}.tmp"))
    }

    #[test]
    fn store_roundtrips_and_survives_junk() {
        // The store's own directory is not there yet either.
        let dir = scratch("roundtrip").join("data");
        let path = dir.join("settings.json");

        assert_eq!(read_store(&path), Ok(json!({})), "missing file reads as empty");

        let data = json!({ "minibee-settings": { "theme": "light" }, "minibee-voice-peers": {} });
        write_store(&path, &data).unwrap();
        assert_eq!(read_store(&path), Ok(data));

        // Overwrites are whole-file replacements.
        let smaller = json!({ "minibee-settings": { "theme": "dark" } });
        write_store(&path, &smaller).unwrap();
        assert_eq!(read_store(&path), Ok(smaller));

        std::fs::write(&path, "{ not json").unwrap();
        assert_eq!(read_store(&path), Ok(json!({})), "corrupt file reads as empty");
        std::fs::write(&path, [0xff, 0xfe, 0x00]).unwrap();
        assert_eq!(read_store(&path), Ok(json!({})), "and so does one that is no text at all");
        std::fs::write(&path, "[1, 2, 3]").unwrap();
        assert_eq!(read_store(&path), Ok(json!({})), "and one that holds no object");

        let not_object = write_store(&path, &json!([1, 2, 3])).unwrap_err();
        assert_eq!(plain(&not_object), "Settings must be an object", "only an object is a store");
        assert_eq!(key_of(&not_object), "err.settingsNotAnObject");
        let big = json!({ "blob": "x".repeat(MAX_STORE_BYTES) });
        let too_big = write_store(&path, &big).unwrap_err();
        assert_eq!(plain(&too_big), "Settings too large", "oversized stores are refused");

        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn a_store_that_is_there_and_cannot_be_read_is_not_an_empty_one() {
        // A directory in the store's place stands for a file that is there and
        // cannot be read: reading one fails on every system.
        let dir = scratch("unreadable");
        let path = dir.join("settings.json");
        std::fs::create_dir_all(&path).unwrap();

        let refused = read_store(&path).unwrap_err();
        assert_eq!(key_of(&refused), "err.settingsReadFailed");
        let said = plain(&refused);
        assert!(said.starts_with("Could not read settings: ") && said.len() > "Could not read settings: ".len(), "{said}");
        assert_eq!(load_reply(&path), Err(refused), "and the page is told so, not handed an empty store");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_page_is_answered_with_the_store_and_where_it_lives() {
        let dir = scratch("reply");
        let path = dir.join("settings.json");
        let place = path.to_string_lossy().into_owned();

        assert_eq!(load_reply(&path), Ok(json!({ "ok": true, "settings": {}, "path": place })));
        write_store(&path, &json!({ "theme": "dark" })).unwrap();
        assert_eq!(load_reply(&path), Ok(json!({ "ok": true, "settings": { "theme": "dark" }, "path": place })));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_save_goes_through_a_temp_file_of_this_process_alone() {
        let dir = scratch("temp");
        let path = dir.join("settings.json");
        // Temp files that are not ours: another instance's, and one that names no process.
        let theirs = temp_of(&path, std::process::id().wrapping_add(1));
        let nobodys = path.with_extension("json.tmp");
        std::fs::write(&theirs, "theirs").unwrap();
        std::fs::write(&nobodys, "nobody's").unwrap();

        write_store(&path, &json!({ "theme": "dark" })).unwrap();
        assert_eq!(read_store(&path), Ok(json!({ "theme": "dark" })));
        assert_eq!(std::fs::read_to_string(&theirs).unwrap(), "theirs");
        assert_eq!(std::fs::read_to_string(&nobodys).unwrap(), "nobody's");
        assert_eq!(names_in(&dir).len(), 3, "none of our own is left behind: {:?}", names_in(&dir));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_save_that_fails_says_where_and_leaves_no_temp_file() {
        // A directory that holds something cannot be replaced by a file.
        let dir = scratch("blocked");
        let path = dir.join("settings.json");
        std::fs::create_dir_all(path.join("in-the-way")).unwrap();
        let refused = write_store(&path, &json!({ "theme": "dark" })).unwrap_err();
        assert_eq!(key_of(&refused), "err.settingsReplaceFailed");
        assert_eq!(names_in(&dir), ["settings.json"], "the temp file is cleared away");

        // And a temp file that cannot be written is said to be that.
        let other = dir.join("other.json");
        std::fs::create_dir_all(temp_of(&other, std::process::id())).unwrap();
        let refused = write_store(&other, &json!({ "theme": "dark" })).unwrap_err();
        assert_eq!(key_of(&refused), "err.settingsWriteFailed");
        assert!(!other.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
