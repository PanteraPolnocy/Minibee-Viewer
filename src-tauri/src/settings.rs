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
#[path = "tests/settings.rs"]
mod tests;
