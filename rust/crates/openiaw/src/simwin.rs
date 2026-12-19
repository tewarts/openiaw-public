//! The bench simulator's controls window (as in the former Python version): engine speed, throttle, temperatures,
//! presets, shorted sensors and the drive cycle, in a window beside the main one so they stay at hand on every
//! screen. The main window's App properties stay the one record of the values (the bench model reads them there);
//! this window shows a copy and sends every change back through App's own callbacks.

use crate::{App, MainWindow, SimWindow};
use slint::ComponentHandle;

thread_local! {
    static WIN: std::cell::RefCell<Option<SimWindow>> = const { std::cell::RefCell::new(None) };
}

/// Makes the window (hidden) and wires it to the main window.
pub fn install(main: &MainWindow) -> Result<(), slint::PlatformError> {
    let sw = SimWindow::new()?;
    {
        let main = main.as_weak();
        let me = sw.as_weak();
        sw.on_changed(move || {
            let (Some(m), Some(sw)) = (main.upgrade(), me.upgrade()) else { return };
            let app = m.global::<App>();
            app.set_sim_rpm(sw.get_rpm());
            app.set_sim_throttle(sw.get_throttle());
            app.set_sim_coolant(sw.get_coolant());
            app.set_sim_air(sw.get_air());
            app.set_sim_short_throttle(sw.get_short_throttle());
            app.set_sim_short_coolant(sw.get_short_coolant());
            app.set_sim_short_map(sw.get_short_map());
            app.set_sim_short_air(sw.get_short_air());
            app.set_sim_coolant_fault(sw.get_coolant_fault());
            app.invoke_sim_changed();
        });
    }
    {
        let main = main.as_weak();
        sw.on_preset(move |i| {
            let Some(m) = main.upgrade() else { return };
            let app = m.global::<App>();
            app.invoke_sim_preset(i);
            sync(&app);
        });
    }
    {
        let main = main.as_weak();
        let me = sw.as_weak();
        sw.on_drive_toggle(move || {
            let (Some(m), Some(sw)) = (main.upgrade(), me.upgrade()) else { return };
            let app = m.global::<App>();
            app.set_sim_drive_text(sw.get_drive_text());
            app.invoke_sim_drive_toggle();
            sync(&app);
        });
    }
    WIN.with(|w| *w.borrow_mut() = Some(sw));
    Ok(())
}

/// Copies App's simulator values into the window, with which simulator it is and whether it is connected.
pub fn sync(app: &App) {
    WIN.with(|w| {
        let Some(sw) = w.borrow().as_ref().map(|s| s.clone_strong()) else { return };
        sw.set_rpm(app.get_sim_rpm());
        sw.set_throttle(app.get_sim_throttle());
        sw.set_coolant(app.get_sim_coolant());
        sw.set_air(app.get_sim_air());
        sw.set_short_throttle(app.get_sim_short_throttle());
        sw.set_short_coolant(app.get_sim_short_coolant());
        sw.set_short_map(app.get_sim_short_map());
        sw.set_short_air(app.get_sim_short_air());
        sw.set_coolant_fault(app.get_sim_coolant_fault());
        sw.set_drive_text(app.get_sim_drive_text());
        sw.set_drive_running(app.get_sim_drive_running());
        sw.set_drive_status(app.get_sim_drive_status());
        sw.set_live(app.get_sim_controls());
    });
}

/// Opens the window for `which` simulator (its name in the list), or brings it forward.
pub fn open(app: &App, which: &str) {
    sync(app);
    WIN.with(|w| {
        if let Some(sw) = w.borrow().as_ref() {
            sw.set_which(which.into());
            let _ = sw.show();
        }
    });
}

/// Hides the window: a lead was picked instead, or the program is closing.
pub fn hide() {
    WIN.with(|w| {
        if let Some(sw) = w.borrow().as_ref() {
            let _ = sw.hide();
        }
    });
}

/// The window, for the screen self-checks.
pub fn window() -> Option<SimWindow> {
    WIN.with(|w| w.borrow().as_ref().map(|s| s.clone_strong()))
}
