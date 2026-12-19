//! Windows remember where they were: the main window and the dashboard window keep their position, size and
//! maximised state in the preferences, and a position is used again only if it is still on a screen (a second
//! monitor may have gone).

use serde_json::json;

/// Puts `window` back where it was, if it was saved and is still on a screen.
pub fn restore(window: &slint::Window, key: &str) {
    if crate::snapshot::running() {
        return;
    }
    let Some(v) = crate::prefs::get(key) else { return };
    let num = |k: &str| v.get(k).and_then(|n| n.as_i64());
    let (Some(x), Some(y), Some(w), Some(h)) = (num("x"), num("y"), num("w"), num("h")) else { return };
    if w < 200 || h < 150 || w > 20_000 || h > 20_000 {
        return;
    }
    let (x, y, w, h) = (x as i32, y as i32, w as u32, h as u32);
    // the title bar's middle must be on a screen, or the window could not be dragged back
    if !on_screen(x + w as i32 / 2, y + 12) {
        return;
    }
    window.set_size(slint::PhysicalSize::new(w, h));
    window.set_position(slint::PhysicalPosition::new(x, y));
    if v.get("maximized").and_then(|m| m.as_bool()) == Some(true) {
        window.set_maximized(true);
    }
}

/// Saves where `window` is.
pub fn save(window: &slint::Window, key: &str) {
    if crate::snapshot::running() || !window.is_visible() {
        return;
    }
    let maximized = window.is_maximized();
    if window.is_fullscreen() || window.is_minimized() {
        return;
    }
    let p = window.position();
    let s = window.size();
    // a maximised window keeps the size it had before, so un-maximising later still makes sense
    let keep = crate::prefs::get(key);
    let (p, s) = if maximized {
        match keep.as_ref().and_then(|v| Some((v.get("x")?.as_i64()?, v.get("y")?.as_i64()?, v.get("w")?.as_i64()?, v.get("h")?.as_i64()?))) {
            Some((x, y, w, h)) => (slint::PhysicalPosition::new(x as i32, y as i32), slint::PhysicalSize::new(w as u32, h as u32)),
            None => (p, s),
        }
    } else {
        (p, s)
    };
    crate::prefs::put(key, json!({"x": p.x, "y": p.y, "w": s.width, "h": s.height, "maximized": maximized}));
}

#[cfg(windows)]
fn on_screen(x: i32, y: i32) -> bool {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromPoint};
    // SAFETY: MonitorFromPoint only reads the point and returns a handle or null
    !unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONULL) }.is_null()
}

#[cfg(not(windows))]
fn on_screen(_x: i32, _y: i32) -> bool {
    true
}
