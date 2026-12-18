//! Preferences kept between runs, in ui_settings.json (MARELLI_CONFIG_DIR, default ~/.marelli_iaw, the folder
//! earlier versions used). Other keys in the file are kept as they are. A file that cannot be read is never
//! written over: it is copied to ui_settings.json.bak first, and every write goes through a temporary file.

use serde_json::{Map, Value};

fn path() -> std::path::PathBuf {
    crate::carprofile::config_dir().join("ui_settings.json")
}

/// The settings, or None when the file is there but cannot be read as settings.
fn read() -> Option<Map<String, Value>> {
    let text = match std::fs::read_to_string(path()) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(Map::new()),
        Err(_) => return None,
    };
    serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')).ok().and_then(|v| v.as_object().cloned())
}

pub fn all() -> Map<String, Value> {
    read().unwrap_or_default()
}

/// Writes `text` to `path` through a temporary file in the same folder, so a crash never leaves half a file.
pub fn write_atomic(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

pub fn get(key: &str) -> Option<Value> {
    all().get(key).cloned()
}

pub fn get_str(key: &str) -> Option<String> {
    get(key).and_then(|v| v.as_str().map(str::to_string))
}

pub fn put(key: &str, value: Value) {
    // the screen self-checks never change the user's settings
    if crate::snapshot::running() {
        return;
    }
    let p = path();
    let mut s = match read() {
        Some(s) => s,
        None => {
            // a damaged file: keep a copy before starting a fresh one
            let _ = std::fs::copy(&p, p.with_extension("json.bak"));
            Map::new()
        }
    };
    s.insert(key.into(), value);
    let _ = write_atomic(&p, &serde_json::to_string_pretty(&Value::Object(s)).unwrap_or_default());
}

const TESTS_KEY: &str = "experimental_tests_enabled";

/// Whether the user has switched on the experimental actuator tests (off until they do). The screen self-checks
/// run them on a simulator, so they count as switched on (OPENIAW_SNAPSHOT_TESTS_OFF shows the switched-off screen).
pub fn tests_opted_in() -> bool {
    if crate::snapshot::running() {
        return std::env::var_os("OPENIAW_SNAPSHOT_TESTS_OFF").is_none();
    }
    get(TESTS_KEY).and_then(|v| v.as_bool()).unwrap_or(false)
}

pub fn set_tests_opted_in(on: bool) {
    put(TESTS_KEY, serde_json::Value::Bool(on));
}
