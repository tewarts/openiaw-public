//! The raw capture switch: when it is on, every real lead OpenIAW opens is wrapped so that every byte on the wire
//! goes to a text file in the recordings folder (see iaw_core::capture). Simulators are never captured.

use iaw_core::capture::CapturePort;
use iaw_core::link::Port;
use std::path::PathBuf;

const KEY: &str = "raw_capture";

pub fn enabled() -> bool {
    !crate::snapshot::running() && crate::prefs::get(KEY).and_then(|v| v.as_bool()).unwrap_or(false)
}

pub fn set_enabled(on: bool) {
    crate::prefs::put(KEY, serde_json::Value::Bool(on));
}

/// `port` wrapped for capture when the switch is on, with the file it writes to; else `port` as it is.
/// `what` names the connection in the file name ("IAW", "KWP2000", "second ECU").
pub fn wrap(port: Box<dyn Port>, port_name: &str, what: &str) -> (Box<dyn Port>, Option<PathBuf>) {
    if !enabled() {
        return (port, None);
    }
    let now = chrono::Local::now();
    let safe: String = port_name.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    let path = crate::recorder::folder().join(format!("{} capture {what} {safe}.txt", now.format("%Y-%m-%d %H%M%S")));
    let header = vec![
        format!("OpenIAW {}", env!("CARGO_PKG_VERSION")),
        format!("connection {what}"),
        format!("started {}", now.format("%Y-%m-%d %H:%M:%S")),
    ];
    match CapturePort::new(port, &path, port_name, &header) {
        Ok(c) => (Box::new(c), Some(path)),
        Err((_, port)) => (port, None),
    }
}
