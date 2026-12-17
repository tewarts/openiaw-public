//! A self-check for development: `openiaw --snapshot <folder>` connects to the simulated 16v, drives the engine
//! through a few settings and saves the Live values and Dashboard screens as PNG files, then quits. It lets the
//! screens be looked at without anyone at the keyboard.

use crate::{App, MainWindow};
use slint::{ComponentHandle, Model, Timer, TimerMode};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

thread_local! {
    static RUNNING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A self-check is driving the window: it leaves the user's preferences alone.
pub fn running() -> bool {
    RUNNING.with(|r| r.get())
}

pub fn set_running() {
    RUNNING.with(|r| r.set(true));
}

/// `openiaw --snapshot <folder> <sim> tests`: the actuator tests screen with the engine stopped, the confirmation
/// dialog, a test running and its result.
pub fn schedule_tests(w: &MainWindow, dir: PathBuf, sim: i32, test: String) {
    let app = w.global::<App>();
    app.set_port_index(sim);
    app.set_sim_rpm(0.0);
    app.invoke_sim_changed();
    app.invoke_connect();
    let weak = w.as_weak();
    let step = Rc::new(std::cell::Cell::new(0u32));
    let timer = Rc::new(Timer::default());
    let t2 = timer.clone();
    timer.start(TimerMode::Repeated, Duration::from_millis(500), move || {
        let Some(w) = weak.upgrade() else { return };
        let app = w.global::<App>();
        let n = step.get();
        step.set(n + 1);
        match n {
            8 => app.set_screen(5),
            14 => save(&w, &dir, "tests.png"),
            15 => app.invoke_test_requested(test.as_str().into()),
            16 => save(&w, &dir, "tests-confirm.png"),
            17 => {
                app.set_confirm_open(false);
                app.invoke_test_confirmed(test.as_str().into(), false);
            }
            21 => save(&w, &dir, "tests-running.png"),
            34 => {
                app.set_screen(5);
                save(&w, &dir, "tests-done.png");
                println!("snapshot: test status: {}", app.get_test_status());
                println!("snapshot: alert: {}", app.get_test_alert());
            }
            35 => {
                t2.stop();
                let _ = slint::quit_event_loop();
            }
            _ => {}
        }
    });
    std::mem::forget(timer);
}

/// `openiaw --snapshot <folder> <sim> record`: records the simulator for a few seconds (to <folder>), then replays
/// the recording, pauses, jumps back and plays at 4x, saving the screens on the way.
pub fn schedule_record(w: &MainWindow, dir: PathBuf, sim: i32) {
    // SAFETY: set before any other thread reads the environment
    unsafe { std::env::set_var("OPENIAW_RECORDINGS", &dir) };
    let app = w.global::<App>();
    app.set_port_index(sim);
    app.set_sim_rpm(2400.0);
    app.invoke_sim_changed();
    app.invoke_connect();
    let weak = w.as_weak();
    let step = Rc::new(std::cell::Cell::new(0u32));
    let timer = Rc::new(Timer::default());
    let t2 = timer.clone();
    timer.start(TimerMode::Repeated, Duration::from_millis(500), move || {
        let Some(w) = weak.upgrade() else { return };
        let app = w.global::<App>();
        let n = step.get();
        step.set(n + 1);
        match n {
            4 => app.invoke_record(),
            8 => {
                app.set_sim_rpm(5600.0);
                app.set_sim_throttle(80.0);
                app.invoke_sim_changed();
            }
            10 => save(&w, &dir, "rec-recording.png"),
            12 => app.invoke_test_confirmed("vae".into(), false), // refused: the engine turns; a mark on the timeline
            14 => {
                app.set_sim_coolant_fault(true);
                app.invoke_sim_changed();
            }
            20 => app.invoke_record(),
            22 => app.invoke_disconnect(),
            23 => {
                app.set_screen(0);
                save(&w, &dir, "rec-list.png");
            }
            24 => {
                let first = app.get_recordings().row_data(0);
                println!("snapshot: recordings: {}", app.get_recordings().row_count());
                if let Some(r) = first {
                    app.invoke_replay(r.path);
                }
            }
            28 => save(&w, &dir, "rec-replay-live.png"),
            30 => {
                app.set_screen(4);
            }
            33 => save(&w, &dir, "rec-replay-dash.png"),
            34 => {
                // Space, from the keyboard: pauses the replay
                let before = app.get_replay_paused();
                w.window().dispatch_event(slint::platform::WindowEvent::KeyPressed { text: " ".into() });
                w.window().dispatch_event(slint::platform::WindowEvent::KeyReleased { text: " ".into() });
                println!("snapshot: Space: paused {before} -> {}", app.get_replay_paused());
            }
            35 => {
                app.invoke_replay_seek(1.0);
                app.invoke_replay_speed(4);
            }
            36 => app.invoke_replay_play_pause(),
            38 => {
                app.set_screen(3);
            }
            40 => save(&w, &dir, "rec-replay-faults.png"),
            41 => app.set_screen(1),
            42 => save(&w, &dir, "rec-replay-identity.png"),
            46 => {
                app.set_screen(2);
                save(&w, &dir, "rec-replay-end.png");
                println!("snapshot: replay {} finished {}", app.get_replay_time(), app.get_replay_finished());
            }
            47 => {
                t2.stop();
                let _ = slint::quit_event_loop();
            }
            _ => {}
        }
    });
    std::mem::forget(timer);
}

/// `openiaw --snapshot <folder> <sim> workshop`: connects the simulator at idle and saves the Workshop screen's
/// guides and pinout.
pub fn schedule_workshop(w: &MainWindow, dir: PathBuf, sim: i32) {
    let weak = w.as_weak();
    let step = Rc::new(std::cell::Cell::new(0u32));
    let timer = Rc::new(Timer::default());
    let t2 = timer.clone();
    timer.start(TimerMode::Repeated, Duration::from_millis(500), move || {
        let Some(w) = weak.upgrade() else { return };
        let app = w.global::<App>();
        let n = step.get();
        step.set(n + 1);
        match n {
            1 => {
                app.set_port_index(sim);
                app.set_sim_rpm(910.0);
                app.invoke_sim_changed();
                app.invoke_connect();
            }
            7 => {
                app.set_screen(8);
                app.invoke_ws_pick_section(0);
            }
            8 => save(&w, &dir, "ws-idle-1.png"),
            9 => app.invoke_ws_go(2),
            10 => save(&w, &dir, "ws-idle-bypass.png"),
            11 => app.invoke_ws_go(3),
            12 => save(&w, &dir, "ws-idle-replug.png"),
            13 => {
                app.invoke_ws_pick_section(1);
                app.invoke_ws_go(2);
                app.invoke_ws_mark(0);
            }
            14 => save(&w, &dir, "ws-wiring.png"),
            15 => {
                app.invoke_ws_go(1);
                app.invoke_ws_mark(1);
                app.invoke_ws_note_edited("10.9 V".into());
                app.invoke_ws_go(16);
            }
            16 => save(&w, &dir, "ws-summary.png"),
            17 => {
                app.invoke_ws_pick_section(2);
                app.invoke_ws_pick_pin(3);
            }
            18 => save(&w, &dir, "ws-pinout.png"),
            19 => {
                t2.stop();
                let _ = slint::quit_event_loop();
            }
            _ => {}
        }
    });
    std::mem::forget(timer);
}

/// `openiaw --snapshot <folder> <sim> help`: connects the simulator and saves the "?" help for the pressure and
/// for the fuel pump test.
pub fn schedule_help(w: &MainWindow, dir: PathBuf, sim: i32) {
    let weak = w.as_weak();
    let step = Rc::new(std::cell::Cell::new(0u32));
    let timer = Rc::new(Timer::default());
    let t2 = timer.clone();
    timer.start(TimerMode::Repeated, Duration::from_millis(500), move || {
        let Some(w) = weak.upgrade() else { return };
        let app = w.global::<App>();
        let n = step.get();
        step.set(n + 1);
        match n {
            1 => {
                app.set_port_index(sim);
                app.invoke_connect();
            }
            7 => {
                app.set_screen(2);
                app.invoke_help_read("map".into());
            }
            9 => {
                save(&w, &dir, "help-read.png");
                println!("snapshot: {}", app.get_help_now());
                app.set_help_open(false);
                app.invoke_help_closed();
                app.set_screen(5);
                app.invoke_help_test("fuel_pump".into());
            }
            10 => save(&w, &dir, "help-test.png"),
            11 => {
                app.set_help_open(false);
                save(&w, &dir, "tests-marks.png");
                t2.stop();
                let _ = slint::quit_event_loop();
            }
            _ => {}
        }
    });
    std::mem::forget(timer);
}

/// `openiaw --snapshot <folder> <sim> both`: connects the simulator on both leads and saves the Both ECUs screen.
pub fn schedule_both(w: &MainWindow, dir: PathBuf, sim: i32) {
    let weak = w.as_weak();
    let step = Rc::new(std::cell::Cell::new(0u32));
    let timer = Rc::new(Timer::default());
    let t2 = timer.clone();
    timer.start(TimerMode::Repeated, Duration::from_millis(500), move || {
        let Some(w) = weak.upgrade() else { return };
        let app = w.global::<App>();
        let n = step.get();
        step.set(n + 1);
        match n {
            1 => {
                app.set_port_index(sim);
                app.set_sim_rpm(2500.0);
                app.invoke_sim_changed();
                app.invoke_connect();
            }
            2 => {
                app.set_second_index(sim);
                app.invoke_second_connect();
            }
            8 => {
                app.set_screen(0);
                save(&w, &dir, "both-connect.png");
            }
            9 => {
                app.set_screen(7);
                println!("snapshot: second stage {}, {} rows", app.get_second_stage(), slint::Model::row_count(&app.get_bank_rows()));
            }
            10 => save(&w, &dir, "both.png"),
            11 => {
                // an F40, the first lead on the left bank
                app.set_f40_mode(2);
                app.invoke_f40_mode_changed();
            }
            13 => {
                let checks: Vec<String> = app.get_f40_checks().iter().map(|c| format!("{} [{}] {}", c.name, c.level, c.text)).collect();
                println!("snapshot: F40 {} / {}: {}", app.get_bank_first_head(), app.get_bank_second_head(), checks.join(" | "));
                save(&w, &dir, "both-f40.png");
                app.invoke_second_disconnect();
            }
            14 => {
                println!("snapshot: after disconnect, stage {}, screen {}", app.get_second_stage(), app.get_screen());
                t2.stop();
                let _ = slint::quit_event_loop();
            }
            _ => {}
        }
    });
    std::mem::forget(timer);
}

/// `openiaw --snapshot <folder> <sim> eprom <image>`: opens the image on the EPROM screen, connects to the
/// simulator and saves the screen with the live cells outlined, for both maps.
pub fn schedule_eprom(w: &MainWindow, dir: PathBuf, sim: i32, image: PathBuf) {
    let app = w.global::<App>();
    let families = iaw_core::families::builtin_families().unwrap();
    crate::eprom_view::load(&app, &families, &image);
    app.set_screen(6);
    let weak = w.as_weak();
    let step = Rc::new(std::cell::Cell::new(0u32));
    let timer = Rc::new(Timer::default());
    let t2 = timer.clone();
    timer.start(TimerMode::Repeated, Duration::from_millis(500), move || {
        let Some(w) = weak.upgrade() else { return };
        let app = w.global::<App>();
        let n = step.get();
        step.set(n + 1);
        match n {
            1 => save(&w, &dir, "eprom.png"),
            2 => {
                app.set_port_index(sim);
                app.set_sim_rpm(3000.0);
                app.set_sim_throttle(30.0);
                app.invoke_sim_changed();
                app.invoke_connect();
            }
            8 => {
                app.set_screen(6);
                save(&w, &dir, "eprom-live.png");
                println!("snapshot: {}", app.get_eprom_live_text());
            }
            9 => app.invoke_eprom_pick_map(1),
            10 => save(&w, &dir, "eprom-ignition.png"),
            11 => {
                t2.stop();
                let _ = slint::quit_event_loop();
            }
            _ => {}
        }
    });
    std::mem::forget(timer);
}

pub fn schedule(w: &MainWindow, dir: PathBuf, sim: i32) {
    let app = w.global::<App>();
    app.set_port_index(sim);
    app.set_sim_rpm(3200.0);
    app.set_sim_throttle(35.0);
    app.invoke_sim_changed();
    app.invoke_connect();
    let weak = w.as_weak();
    let step = Rc::new(std::cell::Cell::new(0u32));
    let timer = Rc::new(Timer::default());
    let t2 = timer.clone();
    timer.start(TimerMode::Repeated, Duration::from_millis(500), move || {
        let Some(w) = weak.upgrade() else { return };
        let app = w.global::<App>();
        let n = step.get();
        step.set(n + 1);
        match n {
            8 => app.set_screen(2),
            13 => save(&w, &dir, "live.png"),
            14 => app.set_screen(4),
            17 => save(&w, &dir, "dash.png"),
            18 => {
                // a change of engine speed: the needles travel to it
                app.set_sim_rpm(6400.0);
                app.set_sim_throttle(80.0);
                app.invoke_sim_changed();
            }
            19 => save(&w, &dir, "dash-moving.png"),
            24 => save(&w, &dir, "dash-later.png"),
            25 => app.set_screen(2),
            27 => save(&w, &dir, "live-later.png"),
            28 => {
                app.set_dash_night(true);
                app.invoke_dash_night_changed();
                app.set_screen(4);
            }
            29 => save(&w, &dir, "dash-night.png"),
            30 => {
                t2.stop();
                let _ = slint::quit_event_loop();
            }
            _ => {}
        }
    });
    // keep the timer alive with the window
    std::mem::forget(timer);
}

fn save(w: &MainWindow, dir: &std::path::Path, name: &str) {
    let path = dir.join(name);
    let result = (|| -> Result<(), String> {
        let shot = w.window().take_snapshot().map_err(|e| e.to_string())?;
        let file = std::fs::File::create(&path).map_err(|e| e.to_string())?;
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), shot.width(), shot.height());
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header().map_err(|e| e.to_string())?;
        writer.write_image_data(shot.as_bytes()).map_err(|e| e.to_string())?;
        Ok(())
    })();
    match result {
        Ok(()) => eprintln!("snapshot: wrote {}", path.display()),
        Err(e) => eprintln!("snapshot: {name} failed: {e}"),
    }
}

/// `openiaw --snapshot <folder> <sim> polling`: opens the Polling dialog, picks a few values, then AFR tuning.
pub fn schedule_polling(w: &MainWindow, dir: PathBuf, sim: i32) {
    let weak = w.as_weak();
    let step = Rc::new(std::cell::Cell::new(0u32));
    let timer = Rc::new(Timer::default());
    let t2 = timer.clone();
    timer.start(TimerMode::Repeated, Duration::from_millis(500), move || {
        let Some(w) = weak.upgrade() else { return };
        let app = w.global::<App>();
        let n = step.get();
        step.set(n + 1);
        let rows = |app: &App| {
            app.get_polling_rows().iter().map(|r| format!("{}={}{}", r.label, r.rate, if r.checked { "" } else { " (off)" })).collect::<Vec<_>>().join(", ")
        };
        match n {
            1 => {
                app.set_port_index(sim);
                app.invoke_connect();
            }
            7 => {
                app.set_screen(2);
                app.invoke_polling_show();
            }
            12 => {
                save(&w, &dir, "polling-all.png");
                println!("snapshot: all: {}", app.get_polling_cycle());
                app.invoke_polling_none();
            }
            13 => {
                // tick MAP and coolant back on
                let labels: Vec<String> = app.get_polling_rows().iter().map(|r| r.label.to_string()).collect();
                for (i, l) in labels.iter().enumerate() {
                    if l.starts_with("Manifold") || l.starts_with("Coolant") {
                        app.invoke_polling_toggled(i as i32);
                    }
                }
            }
            18 => {
                println!("snapshot: chosen: {} | {}", app.get_polling_cycle(), rows(&app));
                save(&w, &dir, "polling-chosen.png");
                app.invoke_polling_afr_preset();
            }
            22 => {
                println!("snapshot: afr: {} | {}", app.get_polling_cycle(), app.get_polling_note());
                save(&w, &dir, "polling-afr.png");
                app.set_polling_open(false);
            }
            26 => save(&w, &dir, "polling-live.png"),
            27 => {
                app.invoke_polling_all(); // leave the saved choice as everything
            }
            28 => {
                t2.stop();
                let _ = slint::quit_event_loop();
            }
            _ => {}
        }
    });
    std::mem::forget(timer);
}

/// `openiaw --snapshot <folder> <sim> kwp`: the KWP2000 screen on its simulator, then Clear faults.
pub fn schedule_kwp(w: &MainWindow, dir: PathBuf, _sim: i32) {
    let weak = w.as_weak();
    let step = Rc::new(std::cell::Cell::new(0u32));
    let timer = Rc::new(Timer::default());
    let t2 = timer.clone();
    timer.start(TimerMode::Repeated, Duration::from_millis(500), move || {
        let Some(w) = weak.upgrade() else { return };
        let app = w.global::<App>();
        let n = step.get();
        step.set(n + 1);
        match n {
            1 => {
                app.set_screen(0);
                app.invoke_sim_drive_toggle();
            }
            2 => {
                save(&w, &dir, "kwp-connect-section.png");
                println!("snapshot: drive cycle: {}", app.get_sim_drive_status());
                app.invoke_sim_drive_toggle();
            }
            3 => {
                app.set_screen(9);
                app.set_kwp_port_index(0);
                app.invoke_kwp_connect();
            }
            12 => {
                println!("snapshot: kwp stage {}, {}, {} values, {} faults", app.get_kwp_stage(), app.get_kwp_status(), app.get_kwp_rows().row_count(), app.get_kwp_faults().row_count());
                save(&w, &dir, "kwp.png");
                app.set_kwp_confirm_clear(true);
            }
            13 => save(&w, &dir, "kwp-confirm.png"),
            14 => app.invoke_kwp_clear_confirmed(),
            26 => {
                println!("snapshot: after clear: {} faults, {}", app.get_kwp_faults().row_count(), app.get_kwp_fault_note());
                // the fuel pump with the simulated engine running: refused
                app.invoke_kwp_test_run(2);
            }
            28 => {
                println!("snapshot: engine running: {}", app.get_kwp_test_note());
                app.set_kwp_sim_engine(false);
                app.invoke_kwp_sim_engine_changed(false);
                app.set_kwp_test_confirm(2);
            }
            29 => save(&w, &dir, "kwp-test-confirm.png"),
            30 => app.invoke_kwp_test_run(2),
            35 => {
                save(&w, &dir, "kwp-test-running.png");
                println!("snapshot: running {}: {}", app.get_kwp_test_running(), app.get_kwp_test_note());
            }
            44 => {
                save(&w, &dir, "kwp-test-done.png");
                println!("snapshot: done {}: {}", app.get_kwp_test_running(), app.get_kwp_test_note());
                app.invoke_kwp_disconnect();
            }
            48 => {
                println!("snapshot: after disconnect: stage {}, {}", app.get_kwp_stage(), app.get_kwp_status());
                t2.stop();
                let _ = slint::quit_event_loop();
            }
            _ => {}
        }
    });
    std::mem::forget(timer);
}

/// The scope on the Live values screen: lanes filling, a dropout, freeze and step back, the pointer readout.
pub fn schedule_scope(w: &MainWindow, dir: PathBuf, sim: i32) {
    let app = w.global::<App>();
    app.set_port_index(sim);
    app.set_sim_rpm(900.0);
    app.set_sim_throttle(2.0);
    app.invoke_sim_changed();
    app.invoke_sim_drive_toggle();
    app.invoke_connect();
    let weak = w.as_weak();
    let step = Rc::new(std::cell::Cell::new(0u32));
    let timer = Rc::new(Timer::default());
    let t2 = timer.clone();
    timer.start(TimerMode::Repeated, Duration::from_millis(500), move || {
        let Some(w) = weak.upgrade() else { return };
        let app = w.global::<App>();
        let n = step.get();
        step.set(n + 1);
        match n {
            4 => {
                app.set_screen(2);
                app.set_live_view(1);
                app.invoke_live_view_changed();
            }
            26 => save(&w, &dir, "scope.png"),
            27 => {
                app.invoke_scope_freeze_toggled();
                app.invoke_scope_step(-1.0);
                app.invoke_scope_hover(0.5);
            }
            28 => {
                save(&w, &dir, "scope-frozen.png");
                println!("snapshot: frozen {} lanes {} hover {:?}", app.get_scope_frozen(), app.get_scope_lanes().row_count(), app.get_scope_hover_time());
            }
            29 => {
                app.invoke_scope_hover(-1.0);
                app.invoke_scope_freeze_toggled();
                app.invoke_scope_window_chosen(0);
            }
            31 => save(&w, &dir, "scope-10s.png"),
            32 => {
                t2.stop();
                let _ = w.hide();
                let _ = slint::quit_event_loop();
            }
            _ => {}
        }
    });
    std::mem::forget(timer);
}

/// `openiaw --snapshot <folder> 0 rom <image>`: the ROM simulator: the EPROM picker, the connection to the real
/// ROM on the emulator, its controls, and the live values as the engine speed and coolant reading change.
pub fn schedule_rom(w: &MainWindow, dir: PathBuf, image: PathBuf) {
    let app = w.global::<App>();
    app.set_port_index(crate::ROM_INDEX as i32);
    app.set_rom_path(image.display().to_string().into());
    let weak = w.as_weak();
    let step = Rc::new(std::cell::Cell::new(0u32));
    let timer = Rc::new(Timer::default());
    let t2 = timer.clone();
    timer.start(TimerMode::Repeated, Duration::from_millis(500), move || {
        let Some(w) = weak.upgrade() else { return };
        let app = w.global::<App>();
        let n = step.get();
        step.set(n + 1);
        match n {
            1 => {
                app.invoke_rom_choose_checked();
                save(&w, &dir, "rom-connect.png");
                println!("snapshot: check {}", app.get_rom_check_text());
                app.invoke_connect();
            }
            12 => {
                println!("snapshot: status {} | {}", app.get_status_text(), app.get_rom_status());
                app.set_rom_rpm(900.0);
                app.invoke_rom_rpm_changed();
                app.invoke_rom_adc_changed(0, 30.0);
            }
            19 => app.set_screen(0),
            20 => save(&w, &dir, "rom-controls.png"),
            21 => app.set_screen(2),
            28 => {
                save(&w, &dir, "rom-live.png");
                println!("snapshot: status {} | {}", app.get_status_text(), app.get_rom_status());
            }
            29 => {
                t2.stop();
                let _ = w.hide();
                let _ = slint::quit_event_loop();
            }
            _ => {}
        }
    });
    std::mem::forget(timer);
}
