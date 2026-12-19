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
    save_window(w.window(), dir, name);
}

fn save_window(w: &slint::Window, dir: &std::path::Path, name: &str) {
    let path = dir.join(name);
    let result = (|| -> Result<(), String> {
        let shot = w.take_snapshot().map_err(|e| e.to_string())?;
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

/// `openiaw --snapshot <folder> <sim> simwin`: picks the simulator (its controls window opens), moves the engine speed
/// from that window, connects, runs a preset from it, and saves both windows on the way.
pub fn schedule_simwin(w: &MainWindow, dir: PathBuf, sim: i32) {
    let weak = w.as_weak();
    let step = Rc::new(std::cell::Cell::new(0u32));
    let timer = Rc::new(Timer::default());
    let t2 = timer.clone();
    timer.start(TimerMode::Repeated, Duration::from_millis(500), move || {
        let Some(w) = weak.upgrade() else { return };
        let app = w.global::<App>();
        let n = step.get();
        step.set(n + 1);
        let Some(sw) = crate::simwin::window() else { return };
        match n {
            1 => {
                app.set_port_index(sim);
                app.invoke_port_picked();
            }
            3 => {
                println!("snapshot: picked: window shown {}, live {}", sw.window().is_visible(), sw.get_live());
                save_window(sw.window(), &dir, "simwin-picked.png");
                sw.set_rpm(3300.0);
                sw.invoke_changed();
                println!("snapshot: window rpm 3300 -> App {}", app.get_sim_rpm());
                app.invoke_connect();
            }
            9 => {
                sw.invoke_preset(3);
                println!("snapshot: preset Full boost -> window rpm {}, throttle {}, live {}", sw.get_rpm(), sw.get_throttle(), sw.get_live());
            }
            12 => {
                app.set_screen(4);
                save_window(sw.window(), &dir, "simwin-live.png");
                save(&w, &dir, "simwin-dash.png");
                println!("snapshot: dash rpm text {}", app.get_dash_readings().iter().map(|r| format!("{}={}", r.label, r.value)).collect::<Vec<_>>().join(" "));
                app.invoke_disconnect();
            }
            13 => {
                println!("snapshot: after disconnect live {}", sw.get_live());
                app.set_port_index(FIRST_SERIAL_FOR_SNAPSHOT);
                app.invoke_port_picked();
                println!("snapshot: lead picked: window shown {}", sw.window().is_visible());
                t2.stop();
                let _ = slint::quit_event_loop();
            }
            _ => {}
        }
    });
    std::mem::forget(timer);
}

/// `openiaw --snapshot <folder> <sim> tools <capture file>`: the VIN decoder with a VIN typed in, then the capture
/// window reading `capture`, then a recording row for it.
pub fn schedule_tools(w: &MainWindow, dir: PathBuf, capture: PathBuf) {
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
            1 => app.invoke_vin_window_open(),
            2 => {
                let Some(v) = crate::tools::vin_window() else { return };
                v.set_vin("ZLA831AB000356821".into());
                v.invoke_edited("ZLA831AB000356821".into());
                println!("snapshot: vin lines {}", v.get_lines().row_count());
            }
            3 => {
                if let Some(v) = crate::tools::vin_window() {
                    save_window(v.window(), &dir, "vin-decoder.png");
                }
                app.invoke_replay(capture.display().to_string().into());
            }
            5 => {
                if let Some(c) = crate::tools::capture_window() {
                    println!("snapshot: capture rows {}, summary {:?}", c.get_rows().row_count(), c.get_summary().iter().collect::<Vec<_>>());
                    save_window(c.window(), &dir, "capture.png");
                }
                println!("snapshot: main still on screen {}, connected {}", w.window().is_visible(), app.get_connected());
                t2.stop();
                let _ = slint::quit_event_loop();
            }
            _ => {}
        }
    });
    std::mem::forget(timer);
}

/// `openiaw --snapshot <folder> <sim> dashwin`: connects, opens the dashboard in its own window, and saves it with the
/// engine running; F4 and F2 move the main window between screens.
pub fn schedule_dashwin(w: &MainWindow, dir: PathBuf, sim: i32) {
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
            6 => {
                app.invoke_sim_preset(2);
                app.set_screen(4);
                app.invoke_dash_pop_out();
            }
            10 => {
                let Some(d) = crate::dashwin::window() else { return };
                println!("snapshot: dash window shown {}, needles {}, readings {}", d.window().is_visible(), d.get_needles().row_count(), d.get_readings().row_count());
                save_window(d.window(), &dir, "dash-window.png");
                d.set_night(true);
                d.invoke_night_changed();
                println!("snapshot: night from the window -> main {}", app.get_dash_night());
            }
            11 => {
                if let Some(d) = crate::dashwin::window() {
                    save_window(d.window(), &dir, "dash-window-night.png");
                }
                t2.stop();
                let _ = slint::quit_event_loop();
            }
            _ => {}
        }
    });
    std::mem::forget(timer);
}

/// `openiaw --snapshot <folder> <sim> wideband`: the simulated wideband beside a simulated ECU, recorded; the
/// Connect screen, the Live values, the dashboard and the measured AFR table, then the recording added to the
/// table again and exported as .dif.
pub fn schedule_wideband(w: &MainWindow, dir: PathBuf, sim: i32) {
    // SAFETY: set before any other thread reads the environment
    unsafe { std::env::set_var("OPENIAW_RECORDINGS", &dir) };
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
                app.set_wb_kind(0);
                app.invoke_wb_start();
                app.set_port_index(sim);
                app.set_sim_rpm(2400.0);
                app.invoke_sim_changed();
                app.invoke_connect();
            }
            3 => {
                println!("snapshot: wideband warming: running {} reading '{}' text '{}'", app.get_wb_running(), app.get_wb_reading(), app.get_wb_text());
            }
            9 => {
                println!("snapshot: wideband ready: reading '{}'", app.get_wb_reading());
                app.invoke_record();
            }
            10 => {
                app.set_screen(0);
                save(&w, &dir, "wb-connect.png");
            }
            12 => {
                app.set_sim_rpm(4800.0);
                app.set_sim_throttle(70.0);
                app.invoke_sim_changed();
            }
            16 => {
                app.set_screen(2);
                let groups = app.get_tile_groups();
                for g in groups.iter() {
                    let tiles: Vec<String> = g.tiles.iter().filter(|t| t.name.starts_with("wideband")).map(|t| format!("{}={} {} [{}]", t.name, t.value, t.unit, t.note)).collect();
                    if !tiles.is_empty() {
                        println!("snapshot: live tiles in {}: {}", g.title, tiles.join(", "));
                    }
                }
                save(&w, &dir, "wb-live.png");
            }
            17 => {
                app.set_screen(4);
                let r: Vec<String> = app.get_dash_readings().iter().map(|r| format!("{}: {}", r.label, r.value)).collect();
                println!("snapshot: dash readings: {}", r.join("; "));
                save(&w, &dir, "wb-dash.png");
            }
            18 => {
                app.set_screen(6);
                println!("snapshot: {}", app.get_afr_title());
                save(&w, &dir, "wb-afr-live.png");
            }
            19 => app.invoke_record(),
            20 => app.invoke_disconnect(),
            21 => {
                let rec = app.get_recordings().iter().find(|r| !r.capture);
                let Some(rec) = rec else {
                    println!("snapshot: no recording made");
                    return;
                };
                let path = PathBuf::from(rec.path.as_str());
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                let header = text.lines().find(|l| l.starts_with("time_s")).unwrap_or("");
                println!("snapshot: recording has wideband columns {}, header line '{}'", header.contains("wideband_afr"), text.lines().find(|l| l.starts_with("# wideband")).unwrap_or(""));
                crate::eprom_view::clear_afr(&app);
                println!("snapshot: add the recording: {}", crate::eprom_view::add_file(&app, &path));
                println!("snapshot: {}", app.get_afr_title());
                let out = dir.join("wb-export.dif");
                match crate::export_dif(&path, &out) {
                    Ok(rows) => println!("snapshot: dif rows {rows}, starts {:?}", std::fs::read_to_string(&out).unwrap_or_default().lines().take(5).collect::<Vec<_>>()),
                    Err(e) => println!("snapshot: dif failed: {e}"),
                }
                save(&w, &dir, "wb-afr-recording.png");
            }
            22 => {
                crate::wideband::stop();
                t2.stop();
                let _ = slint::quit_event_loop();
            }
            _ => {}
        }
    });
    std::mem::forget(timer);
}

/// The first entry after the simulators and the ROM simulator.
const FIRST_SERIAL_FOR_SNAPSHOT: i32 = 4;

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

/// One step of the hostile click-through: a name, the half-seconds to wait after it, and what it does.
type AuditStep = (&'static str, u32, Box<dyn Fn(&App)>);

fn audit_state(app: &App) -> String {
    format!(
        "screen {} | connected {} stage {} | wb {} '{}' '{}' | status '{}' | connect '{}' | error '{}' | tests opted {} allowed {} running {} | test '{}' | interlock '{}' | confirm {} | rec {} '{}' | replay {} | second {} '{}' | kwp {} '{}' test {} | help {} | polling-open {}",
        app.get_screen(),
        app.get_connected(),
        app.get_connect_stage(),
        app.get_wb_running(),
        app.get_wb_reading(),
        app.get_wb_text(),
        app.get_status_text(),
        app.get_connect_message(),
        app.get_error_text(),
        app.get_tests_opted_in(),
        app.get_tests_allowed(),
        app.get_test_running(),
        app.get_test_status(),
        app.get_interlock_summary(),
        app.get_confirm_open(),
        app.get_recording(),
        app.get_record_text(),
        app.get_replaying(),
        app.get_second_stage(),
        app.get_second_text(),
        app.get_kwp_stage(),
        app.get_kwp_status(),
        app.get_kwp_test_running(),
        app.get_help_open(),
        app.get_polling_open(),
    )
    .replace('\n', " / ")
}

/// `openiaw --snapshot <folder> <sim> audit`: a hostile click-through. It presses buttons in the wrong order, twice,
/// with out-of-range values and in the middle of other actions, on every screen, and saves a screenshot and the
/// app's state after each step to <folder> (audit.log). Settings and recordings must be pointed at a scratch folder
/// (MARELLI_CONFIG_DIR, OPENIAW_RECORDINGS) by whoever runs it.
pub fn schedule_audit(w: &MainWindow, dir: PathBuf, sim: i32) {
    use std::io::Write;
    let log_path = dir.join("audit.log");
    let log = Rc::new(std::cell::RefCell::new(std::fs::File::create(&log_path).expect("audit.log")));
    {
        let p = log_path.clone();
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if let Ok(mut f) = std::fs::OpenOptions::new().append(true).open(&p) {
                let _ = writeln!(f, "PANIC: {info}");
            }
            previous(info);
        }));
    }
    let s = |name: &'static str, wait: u32, f: Box<dyn Fn(&App)>| -> AuditStep { (name, wait, f) };
    let mut steps: Vec<AuditStep> = Vec::new();
    // ---- A: nothing connected
    for n in 0..10 {
        steps.push(s(["a-screen0", "a-screen1", "a-screen2", "a-screen3", "a-screen4", "a-screen5", "a-screen6", "a-screen7", "a-screen8", "a-screen9"][n], 1, Box::new(move |a| a.set_screen(n as i32))));
    }
    steps.push(s("a-test-without-connection", 1, Box::new(|a| {
        a.set_screen(5);
        a.invoke_test_requested("fuel_pump".into());
    })));
    steps.push(s("a-test-confirmed-without-request", 2, Box::new(|a| a.invoke_test_confirmed("fuel_pump".into(), false))));
    steps.push(s("a-abort-nothing", 1, Box::new(|a| a.invoke_test_abort())));
    steps.push(s("a-replay-missing-file", 2, Box::new(|a| {
        a.set_screen(0);
        a.invoke_replay("C:/no/such/recording.csv".into());
    })));
    steps.push(s("a-replay-controls-idle", 1, Box::new(|a| {
        a.invoke_replay_seek(1e9);
        a.invoke_replay_seek(-5.0);
        a.invoke_replay_speed(-1);
        a.invoke_replay_speed(99);
        a.invoke_replay_play_pause();
    })));
    steps.push(s("a-record-idle", 1, Box::new(|a| a.invoke_record())));
    steps.push(s("a-second-idle", 1, Box::new(|a| {
        a.invoke_second_disconnect();
        a.invoke_second_read_early();
        a.invoke_f40_mode_changed();
    })));
    steps.push(s("a-kwp-idle", 1, Box::new(|a| {
        a.set_screen(9);
        a.invoke_kwp_disconnect();
        a.invoke_kwp_test_run(-1);
        a.invoke_kwp_test_run(5);
        a.invoke_kwp_test_stop();
        a.invoke_kwp_clear_confirmed();
    })));
    steps.push(s("a-workshop-out-of-range", 1, Box::new(|a| {
        a.set_screen(8);
        a.invoke_ws_go(-1);
        a.invoke_ws_go(999);
        a.invoke_ws_back();
        for _ in 0..20 {
            a.invoke_ws_next();
        }
        a.invoke_ws_toggle_check(999);
        a.invoke_ws_mark(7);
        a.invoke_ws_note_edited("x".repeat(5000).into());
    })));
    steps.push(s("a-workshop-sections", 1, Box::new(|a| {
        a.invoke_ws_pick_section(-1);
        a.invoke_ws_pick_section(9);
        a.invoke_ws_pick_section(2);
        a.invoke_ws_pick_pin_table(99);
        a.invoke_ws_pick_pin(9999);
        a.invoke_ws_pin_query_edited("%$#\u{1F600}'\"; drop".into());
    })));
    steps.push(s("a-eprom-no-image", 1, Box::new(|a| {
        a.set_screen(6);
        a.invoke_eprom_pick_map(-1);
        a.invoke_eprom_pick_map(99);
    })));
    steps.push(s("a-bad-indexes", 1, Box::new(|a| {
        a.set_screen(0);
        a.invoke_sim_preset(-1);
        a.invoke_sim_preset(99);
        a.invoke_family_changed(-1);
        a.invoke_family_changed(999);
        a.invoke_retry();
        a.invoke_skip_iso();
    })));
    steps.push(s("a-car-profile-junk", 1, Box::new(|a| {
        a.set_screen(1);
        a.invoke_car_edited(-1, "x".into());
        a.invoke_car_edited(999, "x".into());
        a.invoke_car_edited(0, "\u{0}\n\r,\"".repeat(500).into());
    })));
    steps.push(s("a-help-unknown", 1, Box::new(|a| {
        a.invoke_help_read("no_such_value".into());
        a.invoke_help_test("no_such_test".into());
    })));
    steps.push(s("a-help-closed", 1, Box::new(|a| {
        a.set_help_open(false);
        a.invoke_help_closed();
    })));
    steps.push(s("a-scope-idle", 1, Box::new(|a| {
        a.set_screen(2);
        a.set_live_view(1);
        a.invoke_live_view_changed();
        a.invoke_scope_window_chosen(-1);
        a.invoke_scope_window_chosen(99);
        a.invoke_scope_step(-5.0);
        a.invoke_scope_hover(-1.0);
        a.invoke_scope_hover(2.0);
        a.invoke_scope_trace_toggled("no_such_value".into(), true);
        a.invoke_scope_freeze_toggled();
    })));
    steps.push(s("a-polling-idle", 1, Box::new(|a| {
        a.invoke_polling_show();
        a.invoke_polling_toggled(-1);
        a.invoke_polling_toggled(999);
        a.invoke_polling_none();
        a.invoke_polling_afr_preset();
    })));
    steps.push(s("a-dash-idle", 1, Box::new(|a| {
        a.set_polling_open(false);
        a.set_screen(4);
        a.invoke_dash_reset_peaks();
        a.invoke_dash_night_changed();
    })));
    steps.push(s("a-port-out-of-range", 3, Box::new(|a| {
        a.set_screen(0);
        a.set_port_index(99);
        a.invoke_connect();
    })));
    steps.push(s("a-port-negative", 3, Box::new(|a| {
        a.invoke_disconnect();
        a.set_port_index(-1);
        a.invoke_connect();
    })));
    steps.push(s("a-second-without-first", 3, Box::new(move |a| {
        a.invoke_disconnect();
        a.set_second_index(sim);
        a.invoke_second_connect();
    })));
    // ---- B: connecting, and actions in the middle of other actions
    steps.push(s("b-connect-twice", 2, Box::new(move |a| {
        a.invoke_second_disconnect();
        a.set_port_index(sim);
        a.set_sim_rpm(0.0);
        a.invoke_sim_changed();
        a.invoke_connect();
        a.invoke_connect();
    })));
    steps.push(s("b-cancel-while-listening", 2, Box::new(|a| a.invoke_disconnect())));
    steps.push(s("b-connect-again", 10, Box::new(|a| a.invoke_connect())));
    steps.push(s("b-family-changed-while-connected", 4, Box::new(|a| {
        a.invoke_family_changed(1);
        a.invoke_sim_preset(2);
    })));
    steps.push(s("b-polling-none-live", 4, Box::new(|a| {
        a.set_screen(2);
        a.set_live_view(0);
        a.invoke_live_view_changed();
        a.invoke_polling_show();
        a.invoke_polling_none();
        a.set_polling_open(false);
    })));
    steps.push(s("b-polling-none-dash", 2, Box::new(|a| a.set_screen(4))));
    steps.push(s("b-polling-all", 3, Box::new(|a| {
        a.invoke_polling_all();
        a.set_screen(2);
    })));
    steps.push(s("b-tests-opted-out", 2, Box::new(|a| {
        a.invoke_tests_opt_in(false);
        // a self-check keeps the tests on whatever is saved: switch them off as the screen would show it
        a.set_tests_opted_in(false);
        a.set_screen(5);
        a.invoke_test_requested("fuel_pump".into());
    })));
    steps.push(s("b-tests-opted-out-confirm-bypass", 3, Box::new(|a| {
        a.set_confirm_open(false);
        a.invoke_test_confirmed("fuel_pump".into(), false);
    })));
    steps.push(s("b-engine-running-request", 4, Box::new(|a| {
        a.invoke_tests_opt_in(true);
        a.set_tests_opted_in(true);
        a.set_screen(0);
        a.set_sim_rpm(3000.0);
        a.invoke_sim_changed();
    })));
    steps.push(s("b-engine-running-tests-screen", 1, Box::new(|a| {
        a.set_screen(5);
        a.invoke_test_requested("fuel_pump".into());
    })));
    steps.push(s("b-engine-running-confirm-bypass", 3, Box::new(|a| {
        a.set_confirm_open(false);
        a.invoke_test_confirmed("fuel_pump".into(), false);
    })));
    steps.push(s("b-unknown-test", 2, Box::new(|a| {
        a.set_sim_rpm(0.0);
        a.invoke_sim_changed();
        a.invoke_test_requested("no_such_test".into());
        a.invoke_test_confirmed("no_such_test".into(), false);
    })));
    steps.push(s("b-test-request", 3, Box::new(|a| a.invoke_test_requested("fuel_pump".into()))));
    steps.push(s("b-test-confirm-twice", 2, Box::new(|a| {
        a.set_confirm_open(false);
        a.invoke_test_confirmed("fuel_pump".into(), false);
        a.invoke_test_confirmed("fuel_pump".into(), false);
    })));
    steps.push(s("b-second-test-while-running", 2, Box::new(|a| {
        a.invoke_test_requested("injectors".into());
        a.set_confirm_open(false);
        a.invoke_test_confirmed("injectors".into(), false);
    })));
    steps.push(s("b-engine-starts-mid-test", 3, Box::new(|a| {
        a.set_sim_rpm(2500.0);
        a.invoke_sim_changed();
    })));
    steps.push(s("b-disconnect-mid-test", 4, Box::new(|a| {
        a.set_sim_rpm(0.0);
        a.invoke_sim_changed();
        a.invoke_test_requested("fuel_pump".into());
        a.set_confirm_open(false);
        a.invoke_test_confirmed("fuel_pump".into(), false);
        a.invoke_disconnect();
    })));
    steps.push(s("b-screens-after-disconnect-5", 1, Box::new(|a| a.set_screen(5))));
    steps.push(s("b-screens-after-disconnect-2", 1, Box::new(|a| a.set_screen(2))));
    steps.push(s("b-screens-after-disconnect-3", 1, Box::new(|a| a.set_screen(3))));
    steps.push(s("b-reconnect-and-record", 12, Box::new(|a| {
        a.set_screen(0);
        a.invoke_connect();
    })));
    steps.push(s("b-record", 6, Box::new(|a| {
        a.invoke_record();
        a.set_sim_rpm(3000.0);
        a.invoke_sim_changed();
    })));
    steps.push(s("b-disconnect-while-recording", 3, Box::new(|a| {
        a.invoke_disconnect();
        a.set_screen(0);
    })));
    steps.push(s("b-replay-it", 4, Box::new(|a| {
        let first = a.get_recordings().row_data(0);
        if let Some(r) = first {
            a.invoke_replay(r.path.clone());
        }
    })));
    steps.push(s("b-connect-during-replay", 3, Box::new(|a| a.invoke_connect())));
    steps.push(s("b-record-and-test-during-replay", 3, Box::new(|a| {
        a.invoke_record();
        a.set_screen(5);
        a.invoke_test_requested("fuel_pump".into());
        a.set_confirm_open(false);
        a.invoke_test_confirmed("fuel_pump".into(), false);
    })));
    steps.push(s("b-replay-seek-junk", 2, Box::new(|a| {
        a.set_screen(2);
        a.invoke_replay_seek(-5.0);
        a.invoke_replay_seek(1e9);
        a.invoke_replay_speed(99);
        a.invoke_replay_speed(-3);
    })));
    steps.push(s("b-replay-stop", 3, Box::new(|a| {
        a.invoke_disconnect();
        a.set_screen(0);
    })));
    // ---- C: a second ECU and KWP2000 at the same time as the first lead
    steps.push(s("c-connect-for-second", 10, Box::new(|a| {
        a.set_sim_rpm(2000.0);
        a.invoke_sim_changed();
        a.invoke_connect();
    })));
    steps.push(s("c-second-same-port", 6, Box::new(move |a| {
        a.set_second_index(sim);
        a.invoke_second_connect();
        a.invoke_second_connect();
    })));
    steps.push(s("c-both-screen", 1, Box::new(|a| a.set_screen(7))));
    steps.push(s("c-first-disconnects-second-stays", 3, Box::new(|a| a.invoke_disconnect())));
    steps.push(s("c-second-disconnect", 2, Box::new(|a| a.invoke_second_disconnect())));
    steps.push(s("c-kwp-connect-twice", 8, Box::new(|a| {
        a.set_screen(9);
        a.set_kwp_port_index(0);
        a.invoke_kwp_connect();
        a.invoke_kwp_connect();
    })));
    steps.push(s("c-iaw-connect-while-kwp", 6, Box::new(|a| {
        a.invoke_connect();
    })));
    steps.push(s("c-kwp-screen-again", 1, Box::new(|a| a.set_screen(9))));
    steps.push(s("c-kwp-test-bad-index", 2, Box::new(|a| {
        a.invoke_kwp_test_run(-1);
        a.invoke_kwp_test_run(999);
    })));
    steps.push(s("c-kwp-test-then-disconnect", 3, Box::new(|a| {
        a.invoke_kwp_test_run(0);
        a.invoke_kwp_disconnect();
    })));
    steps.push(s("c-all-off", 3, Box::new(|a| {
        a.invoke_disconnect();
        a.invoke_kwp_disconnect();
        a.set_screen(0);
    })));
    // ---- E: what came after 0.1.4: the wideband, the measured AFR table, the dashboard window and the F-keys
    let key = |w: &slint::Weak<MainWindow>, k: slint::SharedString| {
        if let Some(w) = w.upgrade() {
            w.window().dispatch_event(slint::platform::WindowEvent::KeyPressed { text: k.clone() });
            w.window().dispatch_event(slint::platform::WindowEvent::KeyReleased { text: k });
        }
    };
    let ww = w.as_weak();
    steps.push(s("e-fkeys", 1, Box::new(move |a| {
        a.set_screen(0);
        for k in [slint::platform::Key::F2, slint::platform::Key::F4, slint::platform::Key::F8, slint::platform::Key::F9, slint::platform::Key::F6] {
            key(&ww, k.into());
        }
    })));
    let ww = w.as_weak();
    steps.push(s("e-fkey-behind-help", 1, Box::new(move |a| {
        a.set_help_open(true);
        key(&ww, slint::platform::Key::F3.into());
    })));
    steps.push(s("e-fkey-behind-help-closed", 1, Box::new(|a| a.set_help_open(false))));
    steps.push(s("e-wb-stop-idle", 1, Box::new(|a| {
        a.set_screen(0);
        a.invoke_wb_stop();
        a.invoke_wb_stop();
    })));
    steps.push(s("e-wb-kind-out-of-range", 1, Box::new(|a| {
        a.set_wb_kind(99);
        a.invoke_wb_kind_changed();
        a.set_wb_kind(-4);
        a.invoke_wb_kind_changed();
        a.set_wb_port(999);
        a.invoke_wb_start();
    })));
    steps.push(s("e-wb-real-kind-bad-port", 2, Box::new(|a| {
        a.set_wb_kind(1);
        a.set_wb_port(-1);
        a.invoke_wb_start();
    })));
    steps.push(s("e-wb-start-twice", 8, Box::new(|a| {
        a.set_wb_kind(0);
        a.invoke_wb_kind_changed();
        a.invoke_wb_start();
        a.invoke_wb_start();
    })));
    steps.push(s("e-wb-connect-sim", 8, Box::new(|a| {
        a.set_port_index(0);
        a.set_other_port("".into());
        a.set_sim_rpm(3000.0);
        a.invoke_sim_changed();
        a.invoke_connect();
    })));
    steps.push(s("e-wb-live", 2, Box::new(|a| a.set_screen(2))));
    steps.push(s("e-wb-afr-live", 2, Box::new(|a| a.set_screen(6))));
    steps.push(s("e-afr-clear-twice", 2, Box::new(|a| {
        a.invoke_afr_clear();
        a.invoke_afr_clear();
    })));
    steps.push(s("e-dash-window-open-twice", 3, Box::new(|a| {
        a.set_screen(4);
        crate::dashwin::open(a);
        crate::dashwin::open(a);
    })));
    steps.push(s("e-dash-window-close", 1, Box::new(|_| crate::dashwin::close())));
    steps.push(s("e-wb-stop-while-connected", 3, Box::new(|a| {
        a.set_screen(2);
        a.invoke_wb_stop();
    })));
    steps.push(s("e-wb-restart-quickly", 6, Box::new(|a| {
        a.invoke_wb_start();
        a.invoke_wb_stop();
        a.invoke_wb_start();
    })));
    steps.push(s("e-disconnect-wb-stays", 3, Box::new(|a| {
        a.invoke_disconnect();
        a.set_screen(0);
    })));
    steps.push(s("e-wb-stop-end", 2, Box::new(|a| a.invoke_wb_stop())));
    // ---- D: small and large windows
    for (name, scr) in [("d-small-connect", 0), ("d-small-live", 2), ("d-small-tests", 5), ("d-small-workshop", 8), ("d-small-kwp", 9), ("d-small-both", 7)] {
        steps.push(s(name, 2, Box::new(move |a| a.set_screen(scr))));
    }
    let total = steps.len();
    let weak = w.as_weak();
    let at = Rc::new(std::cell::Cell::new(0usize));
    let wait = Rc::new(std::cell::Cell::new(2u32));
    let timer = Rc::new(Timer::default());
    let t2 = timer.clone();
    let steps = Rc::new(steps);
    timer.start(TimerMode::Repeated, Duration::from_millis(500), move || {
        let Some(w) = weak.upgrade() else { return };
        let app = w.global::<App>();
        if wait.get() > 0 {
            wait.set(wait.get() - 1);
            return;
        }
        let i = at.get();
        // the previous step's result
        if i > 0 {
            let name = steps[i - 1].0;
            save(&w, &dir, &format!("{:02}-{name}.png", i - 1));
            let _ = writeln!(log.borrow_mut(), "{:02} {name}: {}", i - 1, audit_state(&app));
        }
        if i == total {
            let _ = writeln!(log.borrow_mut(), "audit: done, {total} steps");
            t2.stop();
            let _ = slint::quit_event_loop();
            return;
        }
        let (name, n, f) = &steps[i];
        if name.starts_with("d-") && !name.starts_with("d-small-connect") {
        } else if *name == "d-small-connect" {
            w.window().set_size(slint::LogicalSize::new(900.0, 620.0));
        }
        f(&app);
        wait.set(*n);
        at.set(i + 1);
    });
    std::mem::forget(timer);
}
