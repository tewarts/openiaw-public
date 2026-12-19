//! The dashboard in its own window (as in the former Python version): for a second screen, kept on top if asked,
//! full screen with F11. The main window's App properties stay the one record of the cluster; this window is given
//! the same models and texts each frame, so both show the same needles.

use crate::{App, DashWindow, MainWindow};
use slint::ComponentHandle;

const POS_KEY: &str = "dash_window_geometry";
const ON_TOP_KEY: &str = "dash_on_top";

thread_local! {
    static WIN: std::cell::RefCell<Option<DashWindow>> = const { std::cell::RefCell::new(None) };
}

pub fn install(main: &MainWindow) -> Result<(), slint::PlatformError> {
    let dw = DashWindow::new()?;
    dw.set_on_top(crate::prefs::get(ON_TOP_KEY).and_then(|v| v.as_bool()).unwrap_or(false));
    {
        let main = main.as_weak();
        let me = dw.as_weak();
        dw.on_night_changed(move || {
            let (Some(m), Some(d)) = (main.upgrade(), me.upgrade()) else { return };
            let app = m.global::<App>();
            app.set_dash_night(d.get_night());
            app.invoke_dash_night_changed();
        });
    }
    dw.on_reset_peaks(crate::display::reset_peaks);
    {
        let me = dw.as_weak();
        dw.on_on_top_changed(move || {
            if let Some(d) = me.upgrade() {
                crate::prefs::put(ON_TOP_KEY, serde_json::Value::Bool(d.get_on_top()));
            }
        });
    }
    dw.window().on_close_requested(|| {
        save();
        slint::CloseRequestResponse::HideWindow
    });
    WIN.with(|w| *w.borrow_mut() = Some(dw));
    Ok(())
}

/// Opens the window where it was last, or brings it forward.
pub fn open(app: &App) {
    sync(app);
    WIN.with(|w| {
        if let Some(d) = w.borrow().as_ref() {
            if !d.window().is_visible() {
                crate::winpos::restore(d.window(), POS_KEY);
            }
            let _ = d.show();
        }
    });
}

/// Gives the window the main window's cluster: once a frame, while it is open.
pub fn sync(app: &App) {
    WIN.with(|w| {
        let Some(d) = w.borrow().as_ref().map(|d| d.clone_strong()) else { return };
        if !d.window().is_visible() {
            return;
        }
        d.set_shapes(app.get_dash_shapes());
        d.set_labels(app.get_dash_labels());
        d.set_needles(app.get_dash_needles());
        d.set_lamps(app.get_dash_lamps());
        d.set_peaks(app.get_dash_peaks());
        d.set_readings(app.get_dash_readings());
        d.set_clock(app.get_session_time());
        d.set_throttle_text(app.get_dash_throttle());
        d.set_connected(app.get_connected());
        d.set_night(app.get_dash_night());
    });
}

/// Saves where the window is, if it is open.
pub fn save() {
    if let Some(d) = window() {
        crate::winpos::save(d.window(), POS_KEY);
    }
}

/// Saves and hides it (the program is closing).
pub fn close() {
    save();
    if let Some(d) = window() {
        let _ = d.hide();
    }
}

pub fn window() -> Option<DashWindow> {
    WIN.with(|w| w.borrow().as_ref().map(|d| d.clone_strong()))
}
