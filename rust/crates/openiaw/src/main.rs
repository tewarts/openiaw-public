// OpenIAW: the Weber-Marelli IAW diagnostic program for the Lancia Delta Integrale (Rust version).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod capture;
mod dashwin;
mod simwin;
mod winpos;
mod wideband;
mod tools;
mod cluster;
mod display;
mod eprom_view;
mod banks;
mod reference;
mod guides;
mod carprofile;
mod polling;
mod prefs;
mod scope;
mod rom_sim;
mod kwp_view;
mod recorder;
mod replay;
mod snapshot;
mod tiles;
mod worker;

use iaw_core::families::{Families, builtin_families};
use iaw_core::idframe::parse_frame;
use iaw_core::link::SerialLine;
use iaw_sim::BenchModel;
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use worker::{Command, Event, PortChoice};

slint::include_modules!();

/// The simulated ECUs offered at the top of the lead list: (label, ID frame).
const SIMULATORS: [(&str, &str); 3] = [
    ("Simulator: Delta Integrale 16v (90K-9B)", "55 B3 80 AD 08 3D"),
    ("Simulator: Delta Integrale 8v Kat (8JD-SJ)", "55 B3 80 AE 08 3E"),
    ("Simulator: Delta Integrale Evo 2 (PTP-CF)", "55 CD 85 08 13 C2"),
];

/// The list entry after the bench simulators: a real EPROM image on the emulator. The serial ports follow it.
const ROM_ENTRY: &str = "Simulator: your EPROM image, on the emulator (ROM)";
const ROM_INDEX: usize = SIMULATORS.len();
const FIRST_SERIAL: usize = SIMULATORS.len() + 1;

/// ui_settings.json: the lead or simulator last connected (by its name, so a port that moves is not picked).
const LAST_LEAD_KEY: &str = "rust_last_lead";
/// the wideband controller and its lead used last time
const WB_KIND_KEY: &str = "wideband_kind";
const WB_PORT_KEY: &str = "wideband_port";

/// The running connection, if any.
struct Connection {
    commands: Sender<Command>,
    cancel: Arc<AtomicBool>,
    /// the Abort button: stops a running actuator test with 0xFF
    abort: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// Where the main window was (see winpos).
const MAIN_POS_KEY: &str = "main_window_geometry";

struct State {
    families: Arc<Families>,
    /// the serial ports in the list, by name (after the simulators), and what is behind each
    serial_ports: Vec<String>,
    port_infos: Vec<iaw_core::link::PortInfo>,
    connection: Option<Connection>,
    /// a second ECU on its own lead (twin-ECU cars), read only
    second: Option<Connection>,
    sim_model: Arc<Mutex<BenchModel>>,
}

pub fn strings(items: impl IntoIterator<Item = String>) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(items.into_iter().map(SharedString::from).collect::<Vec<_>>()))
}

pub fn speed_text(speed: f64) -> String {
    if speed < 1.0 { format!("{speed}x") } else { format!("{speed:.0}x") }
}

/// How long the program waits on exit for a worker to stop a running test.
/// The longest stop: three 0xFF tries, each an echo and a reply at the P8's 1 s reply time, plus a read in progress.
pub const STOP_WAIT: std::time::Duration = std::time::Duration::from_secs(8);

thread_local! {
    /// The worker of a connection the user just ended: it still holds its port until it has sent its last byte.
    static RETIRING: std::cell::RefCell<Option<std::thread::JoinHandle<()>>> = const { std::cell::RefCell::new(None) };
}

/// The car profile's VIN, decoded under the field.
fn show_vin(app: &App, text: &str) {
    let lines: Vec<VinLine> = iaw_core::vin::decode(text)
        .into_iter()
        .map(|l| VinLine { label: l.label.into(), value: l.value.into(), warn: l.warn })
        .collect();
    app.set_vin_lines(slint::ModelRc::new(slint::VecModel::from(lines)));
}

/// Fills the lead list from a port scan, keeping the leads chosen in both lists by name.
fn fill_port_list(app: &App, st: &mut State, scan: Vec<iaw_core::link::PortInfo>) {
    let keep = |index: i32, st: &State| (index.max(0) as usize).checked_sub(FIRST_SERIAL).and_then(|i| st.serial_ports.get(i).cloned());
    let (first, second) = (keep(app.get_port_index(), st), keep(app.get_second_index(), st));
    let wb = st.serial_ports.get(app.get_wb_port().max(0) as usize).cloned().or_else(|| prefs::get_str(WB_PORT_KEY));
    st.serial_ports = scan.iter().map(|p| p.name.clone()).collect();
    app.set_wb_ports(strings(scan.iter().map(|p| p.label())));
    app.set_wb_port(wb.and_then(|n| st.serial_ports.iter().position(|p| *p == n)).map_or(0, |i| i as i32));
    let mut items: Vec<String> = SIMULATORS.iter().map(|(l, _)| l.to_string()).collect();
    items.push(ROM_ENTRY.into());
    items.extend(scan.iter().map(|p| p.label()));
    st.port_infos = scan;
    app.set_ports(strings(items));
    let place = |name: Option<String>, st: &State| {
        name.map(|n| st.serial_ports.iter().position(|p| *p == n).map_or(-1, |i| (i + FIRST_SERIAL) as i32))
    };
    if let Some(i) = place(first, st) {
        app.set_port_index(i);
    }
    if let Some(i) = place(second, st) {
        app.set_second_index(i);
    }
}

/// The wideband controller picked: index 0 is the simulated one (None).
fn wb_kind(index: i32) -> Option<iaw_core::wideband::Kind> {
    (index > 0).then(|| iaw_core::wideband::Kind::ALL.get(index as usize - 1).copied()).flatten()
}

/// The wideband's state on the Connect screen.
fn show_wideband(app: &App) {
    let (running, latest, text) = wideband::view();
    app.set_wb_running(running);
    app.set_wb_reading(wideband::reading_text(latest).into());
    if running || !text.is_empty() {
        app.set_wb_text(text.into());
    } else if app.get_wb_text().starts_with("Reading") {
        app.set_wb_text("".into());
    }
}

/// Writes a recording as a .dif table: the time, then each read's value (with the wideband's), one row per data
/// row. Returns the rows written.
fn export_dif(source: &std::path::Path, out: &std::path::Path) -> Result<usize, String> {
    let file = std::fs::File::open(source).map_err(|e| e.to_string())?;
    let log = iaw_core::logfile::read_log(std::io::BufReader::new(file)).map_err(|e| e.to_string())?;
    let mut columns = vec!["time_s".to_string()];
    columns.extend(log.reads.iter().cloned());
    let rows: Vec<Vec<Option<f64>>> = log
        .data_rows()
        .map(|r| std::iter::once(Some(r.time_s)).chain(log.reads.iter().map(|n| r.values.get(n).map(|v| v.value))).collect())
        .collect();
    let title = format!("OpenIAW {}", log.get("variant").unwrap_or(""));
    prefs::write_atomic(out, &iaw_core::wideband::dif(title.trim(), &columns, &rows)).map_err(|e| e.to_string())?;
    Ok(rows.len())
}

/// The lead to start on: the first FTDI lead, else the first other USB adapter.
fn first_lead(infos: &[iaw_core::link::PortInfo]) -> Option<usize> {
    infos
        .iter()
        .position(|p| p.chip == iaw_core::link::Chip::Ftdi)
        .or_else(|| infos.iter().position(|p| p.chip.is_usb()))
}

/// Waits up to `limit` for a worker to end.
fn wait_for(t: &std::thread::JoinHandle<()>, limit: std::time::Duration) {
    let until = std::time::Instant::now() + limit;
    while !t.is_finished() && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// Runs a worker; if it panics, the window still hears that it stopped, so Connect works again.
fn run_guarded(
    choice: PortChoice,
    families: Arc<Families>,
    rx: std::sync::mpsc::Receiver<Command>,
    cancel: Arc<AtomicBool>,
    abort: Arc<AtomicBool>,
    post: worker::Post,
) {
    let p = post.clone();
    let run = std::panic::AssertUnwindSafe(move || worker::run(choice, families, rx, cancel, abort, post));
    if let Err(e) = std::panic::catch_unwind(run) {
        let what = e.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| e.downcast_ref::<String>().cloned());
        p(Event::Stopped { error: Some(format!("internal error, the connection was closed ({})", what.unwrap_or_default())) });
    }
}

/// Starts the worker for a lead, a simulator or a replay.
fn launch(w: &MainWindow, st: &mut State, choice: PortChoice) {
    // a quick reconnect to the same port waits for the last worker to let go of it
    if let Some(t) = RETIRING.with(|r| r.borrow_mut().take()) {
        wait_for(&t, STOP_WAIT);
    }
    let app = w.global::<App>();
    app.set_error_text("".into());
    app.set_connect_stage(1);
    let (tx, rx) = channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let abort = Arc::new(AtomicBool::new(false));
    let id = display::begin();
    let post_weak = w.as_weak();
    let post: worker::Post = Arc::new(move |event: Event| {
        let _ = post_weak.upgrade_in_event_loop(move |w| display::apply(&w, id, event));
    });
    let families = st.families.clone();
    let (c2, a2) = (cancel.clone(), abort.clone());
    let thread = std::thread::Builder::new()
        .name("iaw-worker".into())
        .spawn(move || run_guarded(choice, families, rx, c2, a2, post))
        .expect("start the worker thread");
    st.connection = Some(Connection { commands: tx, cancel, abort, thread: Some(thread) });
}

/// The second ECU's session: its events go to the Both ECUs screen only, and it is never sent a test.
fn launch_second(w: &MainWindow, st: &mut State, choice: PortChoice) {
    let (tx, rx) = channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let abort = Arc::new(AtomicBool::new(false));
    let id = banks::begin();
    let post_weak = w.as_weak();
    let post: worker::Post = Arc::new(move |event: Event| {
        let _ = post_weak.upgrade_in_event_loop(move |w| banks::apply(&w, id, event));
    });
    let families = st.families.clone();
    let (c2, a2) = (cancel.clone(), abort.clone());
    let thread = std::thread::Builder::new()
        .name("iaw-worker-2".into())
        .spawn(move || run_guarded(choice, families, rx, c2, a2, post))
        .expect("start the second worker thread");
    st.second = Some(Connection { commands: tx, cancel, abort, thread: Some(thread) });
}

/// The recordings in the recordings folder, newest first.
fn list_recordings() -> Vec<RecordingRow> {
    let Ok(dir) = std::fs::read_dir(recorder::folder()) else { return Vec::new() };
    let mut files: Vec<(std::time::SystemTime, std::path::PathBuf, u64)> = dir
        .flatten()
        .filter(|e| {
            let p = e.path();
            let ext = |x: &str| p.extension().is_some_and(|e| e.eq_ignore_ascii_case(x));
            ext("csv") || (ext("txt") && tools::is_capture(&p))
        })
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some((m.modified().ok()?, e.path(), m.len()))
        })
        .collect();
    files.sort_by_key(|f| std::cmp::Reverse(f.0));
    files
        .into_iter()
        .take(8)
        .map(|(_, path, len)| {
            let capture = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("txt"));
            let size = format!("{:.0} kB", (len as f64 / 1024.0).ceil());
            RecordingRow {
                name: path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default().into(),
                detail: if capture { format!("{size}, raw capture (bytes on the wire)") } else { size }.into(),
                path: path.display().to_string().into(),
                capture,
            }
        })
        .collect()
}

fn main() -> Result<(), slint::PlatformError> {
    let window = MainWindow::new()?;
    let app = window.global::<App>();
    display::install(&window);
    // the dashboard's needles travel between readings: a step about 60 times a second
    let needle_timer = slint::Timer::default();
    {
        let weak = window.as_weak();
        needle_timer.start(slint::TimerMode::Repeated, std::time::Duration::from_millis(16), move || {
            display::animate();
            if let Some(w) = weak.upgrade() {
                dashwin::sync(&w.global::<App>());
            }
        });
    }
    {
        let weak = window.as_weak();
        app.on_dash_night_changed(move || display::set_night(weak.unwrap().global::<App>().get_dash_night()));
    }
    app.on_dash_reset_peaks(display::reset_peaks);

    let families = match builtin_families() {
        Ok(f) => Arc::new(f),
        Err(e) => {
            // a family file that fails its checks could make the program send a wrong byte: refuse to read
            app.set_error_text(format!("The built-in family files failed their checks, so nothing can be read:\n{e}").into());
            return window.run();
        }
    };
    let state = Rc::new(RefCell::new(State {
        families: families.clone(),
        serial_ports: Vec::new(),
        port_infos: Vec::new(),
        connection: None,
        second: None,
        sim_model: Arc::new(Mutex::new(BenchModel::default())),
    }));

    let fill_ports = {
        let weak = window.as_weak();
        let state = state.clone();
        move || {
            let w = weak.unwrap();
            let app = w.global::<App>();
            fill_port_list(&app, &mut state.borrow_mut(), SerialLine::scan());
        }
    };
    fill_ports();
    // the second ECU's list starts on the first real lead, never on a simulator by default
    app.set_second_index(if state.borrow().serial_ports.is_empty() { -1 } else { FIRST_SERIAL as i32 });
    // the lead (or simulator) used last time
    if let Some(last) = prefs::get_str(LAST_LEAD_KEY) {
        let st = state.borrow();
        let index = SIMULATORS
            .iter()
            .position(|(l, _)| *l == last)
            .or_else(|| (last == ROM_ENTRY).then_some(ROM_INDEX))
            .or_else(|| st.serial_ports.iter().position(|p| *p == last).map(|i| i + FIRST_SERIAL));
        if let Some(i) = index {
            app.set_port_index(i as i32);
        } else if let Some(i) = first_lead(&st.port_infos) {
            // the last lead is not plugged in: a lead that is, FTDI first
            app.set_port_index((i + FIRST_SERIAL) as i32);
        }
    } else if let Some(i) = first_lead(&state.borrow().port_infos) {
        // a first run with a lead plugged in starts on it
        app.set_port_index((i + FIRST_SERIAL) as i32);
    }
    // ---- the wideband lead
    app.set_wb_kinds(strings(
        std::iter::once("Simulated controller, to try it out".to_string())
            .chain(iaw_core::wideband::Kind::ALL.iter().map(|k| format!("{}, {} baud", k.label(), k.baud()))),
    ));
    let wb_caution = |app: &App| {
        let kind = wb_kind(app.get_wb_kind());
        app.set_wb_caution(kind.and_then(|k| k.caution()).unwrap_or("").into());
    };
    if let Some(code) = prefs::get_str(WB_KIND_KEY) {
        let i = iaw_core::wideband::Kind::from_code(&code).and_then(|k| iaw_core::wideband::Kind::ALL.iter().position(|x| *x == k));
        app.set_wb_kind(i.map_or(0, |i| i as i32 + 1));
    }
    wb_caution(&app);
    {
        let weak = window.as_weak();
        app.on_wb_kind_changed(move || wb_caution(&weak.unwrap().global::<App>()));
    }
    {
        let weak = window.as_weak();
        let state = state.clone();
        app.on_wb_start(move || {
            let w = weak.unwrap();
            let app = w.global::<App>();
            let index = app.get_wb_kind();
            if index < 0 || index as usize > iaw_core::wideband::Kind::ALL.len() {
                app.set_wb_text("Pick the wideband controller first.".into());
                return;
            }
            let kind = wb_kind(index);
            if kind.is_none() && app.get_connected() && !app.get_simulated() && !app.get_replaying() {
                app.set_wb_text("The simulated controller is only for simulators and replays: its made-up AFR must never mix with a real car's readings.".into());
                return;
            }
            let st = state.borrow();
            let port = match kind {
                None => None,
                // no port picked (-1) is never "the first port"
                Some(_) => match usize::try_from(app.get_wb_port()).ok().and_then(|i| st.serial_ports.get(i)) {
                    None => {
                        app.set_wb_text("Pick the wideband's serial port first (plug in its lead, then press Refresh by the ECU's lead if it is not listed).".into());
                        return;
                    }
                    Some(p) => {
                        let ecu = (app.get_port_index().max(0) as usize).checked_sub(FIRST_SERIAL).and_then(|i| st.serial_ports.get(i));
                        let typed = app.get_other_port().trim().to_string();
                        if (typed.is_empty() && ecu == Some(p)) || typed.eq_ignore_ascii_case(p) {
                            app.set_wb_text(format!("{p} is the ECU's lead: the wideband needs a lead of its own.").into());
                            return;
                        }
                        Some(p.clone())
                    }
                },
            };
            prefs::put(WB_KIND_KEY, serde_json::Value::String(kind.map_or("simulated", |k| k.code()).into()));
            if let Some(p) = &port {
                prefs::put(WB_PORT_KEY, serde_json::Value::String(p.clone()));
            }
            wideband::start(kind, port);
            show_wideband(&app);
        });
    }
    {
        let weak = window.as_weak();
        app.on_wb_stop(move || {
            wideband::stop();
            show_wideband(&weak.unwrap().global::<App>());
        });
    }
    // the reading on the Connect screen, four times a second
    let wb_timer = slint::Timer::default();
    {
        let weak = window.as_weak();
        wb_timer.start(slint::TimerMode::Repeated, std::time::Duration::from_millis(250), move || {
            if let Some(w) = weak.upgrade() {
                show_wideband(&w.global::<App>());
            }
        });
    }

    // a lead plugged in or pulled out while nothing is connected is seen within two seconds
    let detect_timer = slint::Timer::default();
    {
        let weak = window.as_weak();
        let state = state.clone();
        detect_timer.start(slint::TimerMode::Repeated, std::time::Duration::from_secs(2), move || {
            let Some(w) = weak.upgrade() else { return };
            let app = w.global::<App>();
            if snapshot::running() || app.get_connect_stage() != 0 || app.get_lead_checking() {
                return;
            }
            let mut st = state.borrow_mut();
            if st.connection.is_some() || st.second.is_some() {
                return;
            }
            let scan = SerialLine::scan();
            let names: Vec<&String> = scan.iter().map(|p| &p.name).collect();
            if names == st.serial_ports.iter().collect::<Vec<_>>() {
                return;
            }
            let selected = (app.get_port_index().max(0) as usize).checked_sub(FIRST_SERIAL).and_then(|i| st.serial_ports.get(i).cloned());
            let added: Vec<iaw_core::link::PortInfo> =
                scan.iter().filter(|p| !st.serial_ports.contains(&p.name) && p.chip.is_usb()).cloned().collect();
            let gone = selected.as_ref().filter(|s| !names.contains(s)).cloned();
            fill_port_list(&app, &mut st, scan);
            let mut note = Vec::new();
            if let Some(g) = gone {
                note.push(format!("{g} was unplugged."));
            }
            if let Some(new) = added.iter().find(|p| p.chip == iaw_core::link::Chip::Ftdi).or(added.first()) {
                if let Some(i) = st.serial_ports.iter().position(|n| *n == new.name) {
                    app.set_port_index((i + FIRST_SERIAL) as i32);
                }
                note.push(format!("Lead found: {}. It is selected; press Check the lead to test it.", new.label()));
                simwin::hide();
                app.set_sim_picked(false);
            }
            if !note.is_empty() {
                app.set_lead_check_text(note.join(" ").into());
            }
        });
    }
    app.set_families(strings(families.values().map(|f| f.label().to_string())));
    let fill_variants = {
        let weak = window.as_weak();
        let families = families.clone();
        move |index: i32| {
            let w = weak.unwrap();
            let app = w.global::<App>();
            let mut items = vec!["Not sure (only readings every variant has)".to_string()];
            if let Some(f) = families.values().nth(index.max(0) as usize) {
                items.extend(f.variants.iter().map(|v| v.label.clone()));
            }
            app.set_variants(strings(items));
            app.set_variant_index(0);
        }
    };
    fill_variants(0);
    app.on_refresh_ports(fill_ports);
    app.on_family_changed(fill_variants);

    // ---- the simulator's sliders drive the bench model
    {
        let weak = window.as_weak();
        let state = state.clone();
        app.on_sim_changed(move || {
            let w = weak.unwrap();
            let app = w.global::<App>();
            let st = state.borrow();
            let mut m = st.sim_model.lock().unwrap();
            m.rpm = f64::from(app.get_sim_rpm());
            m.tps_deg = f64::from(app.get_sim_throttle());
            m.ect_c = f64::from(app.get_sim_coolant());
            m.iat_c = f64::from(app.get_sim_air());
            for (read, on) in [
                ("throttle", app.get_sim_short_throttle()),
                ("coolant_temp", app.get_sim_short_coolant()),
                ("map", app.get_sim_short_map()),
                ("air_temp", app.get_sim_short_air()),
            ] {
                if on {
                    m.shorted.insert(read.into(), true);
                } else {
                    m.shorted.remove(read);
                }
            }
            if app.get_sim_coolant_fault() {
                m.injected_faults.insert("Coolant temperature sensor".into());
            } else {
                m.injected_faults.remove("Coolant temperature sensor");
            }
        });
    }
    app.invoke_sim_changed();
    app.set_sim_drive_text(iaw_sim::DEFAULT_DRIVE_CYCLE.into());
    {
        // the former Python version's presets: (rpm, throttle deg, coolant degC)
        const PRESETS: [(f32, f32, f32); 4] = [(0.0, 0.8, 88.0), (850.0, 1.2, 91.0), (3000.0, 18.0, 88.0), (5800.0, 78.0, 92.0)];
        let weak = window.as_weak();
        let state = state.clone();
        app.on_sim_preset(move |i| {
            let w = weak.unwrap();
            let app = w.global::<App>();
            let Some(&(rpm, tps, ect)) = PRESETS.get(i.max(0) as usize) else { return };
            state.borrow().sim_model.lock().unwrap().drive_active = false;
            app.set_sim_drive_running(false);
            app.set_sim_drive_status("".into());
            app.set_sim_rpm(rpm);
            app.set_sim_throttle(tps);
            app.set_sim_coolant(ect);
            app.invoke_sim_changed();
        });
    }
    {
        let weak = window.as_weak();
        let state = state.clone();
        app.on_sim_drive_toggle(move || {
            let w = weak.unwrap();
            let app = w.global::<App>();
            let st = state.borrow();
            let mut m = st.sim_model.lock().unwrap();
            if m.drive_active {
                m.drive_active = false;
                // the sliders take over again where they are
                app.set_sim_drive_running(false);
                app.set_sim_drive_status("Stopped.".into());
                drop(m);
                drop(st);
                app.invoke_sim_changed();
                return;
            }
            match iaw_sim::parse_drive_cycle(&app.get_sim_drive_text()) {
                Ok(steps) => {
                    let n = steps.len();
                    m.start_drive_cycle(steps);
                    app.set_sim_drive_running(true);
                    app.set_sim_drive_status(format!("Running, {n} steps, looped.").into());
                }
                Err(e) => app.set_sim_drive_status(format!("Not run: {e}.").into()),
            }
        });
    }

    // ---- connect
    {
        let weak = window.as_weak();
        let state = state.clone();
        app.on_connect(move || {
            let w = weak.unwrap();
            let app = w.global::<App>();
            let mut st = state.borrow_mut();
            if st.connection.is_some() {
                return;
            }
            if app.get_lead_checking() {
                // the check holds the port: a Connect now would fail with "Access denied"
                app.set_error_text("Wait for the lead check to finish, then press Connect.".into());
                return;
            }
            let other = app.get_other_port().trim().to_string();
            if other.is_empty() && app.get_port_index() < 0 {
                app.set_error_text("Choose a lead or a simulator first.".into());
                return;
            }
            let index = app.get_port_index().max(0) as usize;
            let (choice, simulated, name) = if !other.is_empty() {
                // the ROM bridge (socket://) is an emulator, never a car
                (PortChoice::Named(other.clone()), other.starts_with("socket://"), other.clone())
            } else if index < SIMULATORS.len() {
                let (label, frame) = SIMULATORS[index];
                // a fresh engine for each connection: faults latched in the last one are gone, as at key-off
                let fresh = st.sim_model.lock().unwrap().restarted();
                st.sim_model = Arc::new(Mutex::new(fresh));
                let model = st.sim_model.clone();
                (PortChoice::Sim { frame: parse_frame(frame).unwrap(), model }, true, label.to_string())
            } else if index == ROM_INDEX {
                match rom_sim::start(&app) {
                    Ok(shared) => (PortChoice::Rom(shared), true, ROM_ENTRY.to_string()),
                    Err(e) => {
                        app.set_error_text(e.into());
                        return;
                    }
                }
            } else if let Some(p) = index.checked_sub(FIRST_SERIAL).and_then(|i| st.serial_ports.get(i)) {
                (PortChoice::Named(p.clone()), false, p.clone())
            } else {
                app.set_error_text("Choose a lead or a simulator first.".into());
                return;
            };
            // the wideband holds its own lead: a Connect on it would fail with "Access denied"
            if !simulated && wideband::port().is_some_and(|p| p.eq_ignore_ascii_case(&name)) {
                app.set_error_text(format!("{name} is the wideband's lead: stop the wideband, or pick the ECU's own lead.").into());
                return;
            }
            // made-up AFR must never go into a real car's readings or recordings
            if !simulated && wideband::running() && wideband::port().is_none() {
                wideband::stop();
                app.set_wb_text("The simulated wideband was stopped: a real car is being connected. Pick your controller to read a real one.".into());
            }
            app.set_simulated(simulated);
            app.set_sim_controls(simulated && index < SIMULATORS.len());
            if simulated && index < SIMULATORS.len() && other.is_empty() {
                simwin::open(&app, SIMULATORS[index].0);
            } else {
                simwin::hide();
            }
            app.set_rom_controls(index == ROM_INDEX && other.is_empty());
            app.set_replaying(false);
            app.set_connect_message(format!("Opening {name}...").into());
            app.set_status_text(format!("Connecting on {name}").into());
            if other.is_empty() && !snapshot::running() {
                prefs::put(LAST_LEAD_KEY, name.clone().into());
            }
            launch(&w, &mut st, choice);
        });
    }

    // ---- the Workshop screen
    {
        macro_rules! ws {
            ($set:ident, |$app:ident $(, $arg:ident)*| $body:expr) => {{
                let weak = window.as_weak();
                app.$set(move |$($arg),*| {
                    let w = weak.unwrap();
                    let $app = w.global::<App>();
                    $body
                });
            }};
        }
        ws!(on_polling_show, |a| polling::open(&a));
        ws!(on_polling_toggled, |a, i| polling::toggle(&a, i.max(0) as usize));
        ws!(on_polling_all, |a| polling::set_all(&a));
        ws!(on_polling_none, |a| polling::set_none(&a));
        ws!(on_polling_afr_preset, |a| polling::set_afr(&a));
        let state = state.clone();
        polling::set_sender(Box::new(move |choice| {
            if let Some(c) = &state.borrow().connection {
                let _ = c.commands.send(Command::SetPolling(choice));
            }
        }));
        ws!(on_ws_pick_section, |a, i| guides::pick_section(&a, i.max(0) as usize));
        ws!(on_ws_go, |a, i| guides::go(&a, i.max(0) as usize));
        ws!(on_ws_back, |a| guides::back(&a));
        ws!(on_ws_next, |a| guides::next(&a));
        ws!(on_ws_toggle_check, |a, i| guides::toggle_check(&a, i.max(0) as usize));
        ws!(on_ws_mark, |a, i| guides::mark(&a, i.max(0) as usize));
        ws!(on_ws_copy_summary, |a| guides::copy_summary(&a));
        ws!(on_ws_pick_pin_table, |a, i| guides::pick_pin_table(&a, i.max(0) as usize));
        ws!(on_ws_pin_query_edited, |a, t| guides::pin_query(&a, &t));
        ws!(on_ws_pick_pin, |a, i| guides::pick_pin(&a, i.max(0) as usize));
        app.on_ws_note_edited(|t| guides::note_edited(&t));
        guides::refresh(&app);
    }

    // ---- the car profile and Copy identity (the Identification screen)
    app.set_car_labels(strings(carprofile::FIELDS.iter().map(|f| f.1.to_string())));
    {
        let p = carprofile::load();
        app.set_car_values(strings(carprofile::FIELDS.iter().map(|(k, _)| p.get(*k).cloned().unwrap_or_default())));
        show_vin(&app, p.get("vin").map(String::as_str).unwrap_or(""));
    }
    {
        let weak = window.as_weak();
        app.on_car_edited(move |i, text| {
            let w = weak.unwrap();
            let app = w.global::<App>();
            let values = app.get_car_values();
            if (i as usize) < values.row_count() {
                if carprofile::FIELDS.get(i as usize).is_some_and(|f| f.0 == "vin") {
                    show_vin(&app, &text);
                }
                values.set_row_data(i as usize, text);
            }
        });
    }
    {
        let weak = window.as_weak();
        app.on_car_save(move || {
            let w = weak.unwrap();
            let app = w.global::<App>();
            let values: Vec<String> = app.get_car_values().iter().map(|s| s.to_string()).collect();
            let note = match carprofile::save(&carprofile::clean(&values)) {
                Ok(p) => format!("Saved to {}", p.display()),
                Err(e) => format!("Could not save: {e}"),
            };
            app.set_car_note(note.into());
        });
    }
    {
        let weak = window.as_weak();
        app.on_copy_identity(move || {
            let w = weak.unwrap();
            let app = w.global::<App>();
            let mut lines = vec!["OpenIAW identity".to_string()];
            lines.extend(app.get_identity().iter().map(|f| format!("{}: {}", f.label, f.value)));
            let values: Vec<String> = app.get_car_values().iter().map(|s| s.to_string()).collect();
            let car = carprofile::clean(&values);
            for (k, title) in carprofile::FIELDS {
                if let Some(v) = car.get(k) {
                    lines.push(format!("Car {}: {v}", title.to_lowercase()));
                }
            }
            for l in iaw_core::vin::decode(car.get("vin").map(String::as_str).unwrap_or("")) {
                lines.push(format!("VIN {}: {}", l.label.to_lowercase(), l.value));
            }
            let ok = arboard::Clipboard::new().and_then(|mut c| c.set_text(lines.join("\n"))).is_ok();
            app.set_car_note(if ok { "Identity copied to the clipboard" } else { "The clipboard could not be reached." }.into());
        });
    }

    // ---- the "?" help
    {
        let weak = window.as_weak();
        app.on_help_read(move |n| display::open_read_help(&weak.unwrap().global::<App>(), &n));
    }
    {
        let weak = window.as_weak();
        app.on_help_test(move |id| display::open_test_help(&weak.unwrap().global::<App>(), &id));
    }
    app.on_help_closed(display::help_closed);

    // ---- the lead check: sends only 0x00, on its own thread, before connecting
    {
        let weak = window.as_weak();
        let state = state.clone();
        app.on_check_lead(move || {
            let w = weak.unwrap();
            let app = w.global::<App>();
            let st = state.borrow();
            if st.connection.is_some() {
                return;
            }
            let other = app.get_other_port().trim().to_string();
            let index = app.get_port_index().max(0) as usize;
            let name = if !other.is_empty() {
                other
            } else if index <= ROM_INDEX {
                app.set_lead_check_text("[SIMULATED] No lead was checked: the simulator sends nothing and measures nothing. Choose a COM port to check the lead.".into());
                return;
            } else if let Some(p) = index.checked_sub(FIRST_SERIAL).and_then(|i| st.serial_ports.get(i)) {
                p.clone()
            } else {
                app.set_lead_check_text("Choose a lead first.".into());
                return;
            };
            let chip = st.port_infos.iter().find(|p| p.name.eq_ignore_ascii_case(&name)).map(|p| p.chip);
            app.set_lead_checking(true);
            app.set_lead_check_text(format!("Checking the lead on {name}...").into());
            let weak = weak.clone();
            std::thread::spawn(move || {
                let mut found = match chip {
                    Some(c) => {
                        let latency = (c == iaw_core::link::Chip::Ftdi).then(|| iaw_core::leadcheck::ftdi_latency_ms(&name)).flatten();
                        iaw_core::leadcheck::chip_lines(c, latency)
                    }
                    None if name.contains("://") => Vec::new(),
                    None => vec![(iaw_core::leadcheck::Level::Fail, format!("{name} is not connected to this PC: plug the lead in, or pick it from the list."))],
                };
                let blocked = found.iter().any(|(l, _)| *l == iaw_core::leadcheck::Level::Fail);
                if !blocked {
                    match iaw_core::link::open_port(&name) {
                        Err(e) => found.push((iaw_core::leadcheck::Level::Fail, format!("Could not open {name}: {e}. Another program may have it open."))),
                        Ok(mut port) => found.extend(iaw_core::leadcheck::check(port.as_mut())),
                    }
                }
                let lines: Vec<String> = found.into_iter().map(|(level, text)| format!("[{}] {text}", level.tag())).collect();
                let _ = weak.upgrade_in_event_loop(move |w| {
                    let app = w.global::<App>();
                    app.set_lead_checking(false);
                    app.set_lead_check_text(lines.join("\n").into());
                });
            });
        });
    }

    // ---- the KWP2000 screen
    scope::setup(&window);
    rom_sim::setup(&window);
    kwp_view::setup(&app);
    {
        let weak = window.as_weak();
        let state = state.clone();
        app.on_kwp_connect(move || {
            let w = weak.unwrap();
            let app = w.global::<App>();
            let st = state.borrow();
            // the leads the early-IAW sessions hold
            let mut busy = Vec::new();
            for (open, index) in [(st.connection.is_some(), app.get_port_index()), (st.second.is_some(), app.get_second_index())] {
                if open
                    && let Some(p) = (index.max(0) as usize).checked_sub(FIRST_SERIAL).and_then(|i| st.serial_ports.get(i))
                {
                    busy.push(p.clone());
                }
            }
            drop(st);
            kwp_view::connect(&w, &busy);
        });
    }
    app.on_kwp_disconnect(kwp_view::disconnect);
    {
        let weak = window.as_weak();
        app.on_kwp_refresh_ports(move || kwp_view::fill_ports(&weak.unwrap().global::<App>()));
    }
    {
        let weak = window.as_weak();
        app.on_kwp_clear_confirmed(move || kwp_view::clear_confirmed(&weak.unwrap().global::<App>()));
        let weak = window.as_weak();
        app.on_kwp_test_run(move |i| kwp_view::run_test(&weak.unwrap().global::<App>(), i));
        app.on_kwp_test_stop(kwp_view::stop_test);
        app.on_kwp_sim_engine_changed(kwp_view::sim_engine);
    }
    // ---- a second ECU, read only
    {
        let weak = window.as_weak();
        app.on_f40_mode_changed(move || banks::show_f40(&weak.unwrap().global::<App>()));
    }
    {
        let weak = window.as_weak();
        let state = state.clone();
        app.on_second_read_early(move || {
            let w = weak.unwrap();
            let app = w.global::<App>();
            if let Some(c) = &state.borrow().second {
                let _ = c.commands.send(Command::Skip { family: "iaw-early-b380".into(), variant: None });
                app.set_second_unknown(false);
                app.set_second_text("Reading it as an early IAW, read only...".into());
            }
        });
    }
    {
        let weak = window.as_weak();
        let state = state.clone();
        app.on_second_connect(move || {
            let w = weak.unwrap();
            let app = w.global::<App>();
            let mut st = state.borrow_mut();
            // a second lead that stopped by itself leaves its finished worker here
            if st.second.as_ref().is_some_and(|c| c.thread.as_ref().is_none_or(|t| t.is_finished())) {
                st.second = None;
            }
            if st.second.is_some() {
                return;
            }
            if app.get_second_index() < 0 {
                app.set_second_text("Choose the second ECU's lead first.".into());
                return;
            }
            let index = app.get_second_index() as usize;
            let (choice, name) = if index < SIMULATORS.len() {
                let (label, frame) = SIMULATORS[index];
                // its own engine, a little apart from the first, so the comparison has something to show
                let mut m = st.sim_model.lock().unwrap().restarted();
                m.rpm += 20.0;
                m.ect_c += 1.5;
                (PortChoice::Sim { frame: parse_frame(frame).unwrap(), model: Arc::new(Mutex::new(m)) }, label.to_string())
            } else if index == ROM_INDEX {
                app.set_second_text("The ROM simulator runs as the first ECU only. Pick a bench simulator or a lead.".into());
                return;
            } else if let Some(p) = index.checked_sub(FIRST_SERIAL).and_then(|i| st.serial_ports.get(i)) {
                if st.connection.is_some() && app.get_port_index() == app.get_second_index() && app.get_other_port().trim().is_empty() {
                    app.set_second_text("That lead is the first ECU's. Pick the other lead.".into());
                    return;
                }
                (PortChoice::Named(p.clone()), p.clone())
            } else {
                app.set_second_text("Choose a lead first.".into());
                return;
            };
            app.set_second_stage(1);
            app.set_second_text(format!("Opening {name}...").into());
            launch_second(&w, &mut st, choice);
        });
    }
    {
        let weak = window.as_weak();
        let state = state.clone();
        app.on_second_disconnect(move || {
            if let Some(c) = state.borrow_mut().second.take() {
                c.cancel.store(true, Ordering::Relaxed);
            }
            banks::ended(&weak.unwrap().global::<App>());
        });
    }

    // ---- the EPROM screen
    {
        let weak = window.as_weak();
        let families = families.clone();
        app.on_eprom_open(move || {
            let picked = rfd::FileDialog::new()
                .set_title("Open an EPROM image")
                .add_filter("EPROM image", &["bin", "rom"])
                .add_filter("Any file", &["*"])
                .pick_file();
            if let Some(p) = picked {
                eprom_view::load(&weak.unwrap().global::<App>(), &families, &p);
            }
        });
    }
    eprom_view::init_afr(&app);
    {
        let weak = window.as_weak();
        app.on_afr_add_file(move || {
            let picked = rfd::FileDialog::new()
                .set_title("Add a recording or a wideband log")
                .add_filter("Recording or wideband log", &["csv", "txt"])
                .add_filter("Any file", &["*"])
                .set_directory(recorder::folder())
                .pick_file();
            if let Some(p) = picked {
                let w = weak.unwrap();
                let app = w.global::<App>();
                let said = eprom_view::add_file(&app, &p);
                app.set_afr_text(format!("{said}\n\n{}", app.get_afr_text()).into());
            }
        });
    }
    {
        let weak = window.as_weak();
        app.on_afr_clear(move || eprom_view::clear_afr(&weak.unwrap().global::<App>()));
    }
    {
        let weak = window.as_weak();
        app.on_export_dif(move |path| {
            let w = weak.unwrap();
            let app = w.global::<App>();
            let source = std::path::PathBuf::from(path.as_str());
            let suggested = source.with_extension("dif");
            let picked = rfd::FileDialog::new()
                .set_title("Export the recording as a .dif table")
                .add_filter("DIF table (LogWorks, spreadsheets)", &["dif"])
                .set_directory(suggested.parent().unwrap_or(&recorder::folder()))
                .set_file_name(suggested.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default())
                .save_file();
            if let Some(out) = picked {
                let said = match export_dif(&source, &out) {
                    Ok(n) => format!("Exported {n} rows to {}.", out.display()),
                    Err(e) => format!("Could not export {}: {e}", source.display()),
                };
                app.set_connect_message(said.into());
            }
        });
    }
    {
        let weak = window.as_weak();
        app.on_eprom_pick_map(move |i| eprom_view::pick(&weak.unwrap().global::<App>(), i.max(0) as usize));
    }

    // ---- recording and replay
    app.set_replay_speeds(strings(iaw_core::logfile::SPEEDS.iter().map(|s| speed_text(*s))));
    let fill_recordings = {
        let weak = window.as_weak();
        move || {
            let w = weak.unwrap();
            let app = w.global::<App>();
            app.set_recordings_folder(recorder::folder().display().to_string().into());
            app.set_recordings(ModelRc::new(VecModel::from(list_recordings())));
        }
    };
    fill_recordings();
    display::set_on_log_stopped(Box::new(fill_recordings.clone()));
    {
        let weak = window.as_weak();
        let state = state.clone();
        let start_replay = move |path: std::path::PathBuf| {
            let w = weak.unwrap();
            let app = w.global::<App>();
            let mut st = state.borrow_mut();
            if st.connection.is_some() {
                return;
            }
            app.set_simulated(false);
            app.set_sim_controls(false);
            app.set_rom_controls(false);
            rom_sim::stopped();
            app.set_replaying(true);
            app.set_replay_paused(false);
            app.set_replay_finished(false);
            app.set_replay_speed_index(2);
            app.set_replay_event("".into());
            app.set_connect_message(format!("Reading {}...", path.display()).into());
            launch(&w, &mut st, PortChoice::Replay(path));
        };
        let start = start_replay.clone();
        let fams = families.clone();
        app.on_replay(move |path| {
            let path = std::path::PathBuf::from(path.as_str());
            if tools::is_capture(&path) {
                let _ = tools::open_capture(&path, &fams);
            } else {
                start(path);
            }
        });
        let fams = families.clone();
        let weak = window.as_weak();
        app.on_open_recording(move || {
            let picked = rfd::FileDialog::new()
                .set_title("Open a recording or a raw capture")
                .add_filter("OpenIAW recording or raw capture", &["csv", "txt"])
                .add_filter("Any file", &["*"])
                .set_directory(recorder::folder())
                .pick_file();
            let Some(p) = picked else { return };
            if tools::is_capture(&p) {
                let _ = tools::open_capture(&p, &fams);
            } else if let Some(w) = weak.upgrade().filter(|w| w.global::<App>().get_connected()) {
                w.global::<App>().set_error_text("Disconnect first to replay a recording (a raw capture can be read at any time).".into());
            } else {
                start_replay(p);
            }
        });
    }
    app.on_open_recordings_folder(|| {
        let dir = recorder::folder();
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::process::Command::new(std::env::var_os("SystemRoot").map(std::path::PathBuf::from).unwrap_or_else(|| "C:\\Windows".into()).join("explorer.exe")).arg(&dir).spawn();
    });
    {
        let weak = window.as_weak();
        let state = state.clone();
        app.on_record(move || {
            let w = weak.unwrap();
            let app = w.global::<App>();
            let st = state.borrow();
            let Some(c) = &st.connection else { return };
            let command = if app.get_recording() {
                Command::StopLog
            } else {
                let mut extra = carprofile::log_lines(&carprofile::clean(&app.get_car_values().iter().map(|s| s.to_string()).collect::<Vec<_>>()));
                if app.get_simulated() {
                    // a replay of this file says it was never a car
                    extra.push(("source".into(), "simulator".into()));
                }
                Command::StartLog(recorder::new_path(&app.get_header_title()), extra)
            };
            let _ = c.commands.send(command);
        });
    }
    {
        let weak = window.as_weak();
        let state = state.clone();
        app.on_replay_play_pause(move || {
            let w = weak.unwrap();
            let app = w.global::<App>();
            let pause = !(app.get_replay_paused() || app.get_replay_finished());
            app.set_replay_paused(pause);
            if let Some(c) = &state.borrow().connection {
                let _ = c.commands.send(Command::ReplayPause(pause));
            }
        });
    }
    {
        let state = state.clone();
        app.on_replay_seek(move |t| {
            if let Some(c) = &state.borrow().connection {
                let _ = c.commands.send(Command::ReplaySeek(f64::from(t)));
            }
        });
    }
    {
        let weak = window.as_weak();
        let state = state.clone();
        app.on_replay_speed(move |i| {
            let Some(&speed) = iaw_core::logfile::SPEEDS.get(i.max(0) as usize) else { return };
            weak.unwrap().global::<App>().set_replay_speed_index(i);
            if let Some(c) = &state.borrow().connection {
                let _ = c.commands.send(Command::ReplaySpeed(speed));
            }
        });
    }

    // ---- not identified: try again, or Skip ISO
    {
        let state = state.clone();
        app.on_retry(move || {
            if let Some(c) = &state.borrow().connection {
                let _ = c.commands.send(Command::Retry);
            }
        });
    }
    {
        let weak = window.as_weak();
        let state = state.clone();
        app.on_skip_iso(move || {
            let w = weak.unwrap();
            let app = w.global::<App>();
            let st = state.borrow();
            let Some(c) = &st.connection else { return };
            let Some(family) = st.families.keys().nth(app.get_family_index().max(0) as usize).cloned() else { return };
            let v = app.get_variant_index();
            let variant = if v <= 0 { None } else { Some((v - 1) as usize) };
            let _ = c.commands.send(Command::Skip { family, variant });
        });
    }
    {
        let weak = window.as_weak();
        let state = state.clone();
        let fill_recordings = fill_recordings.clone();
        app.on_disconnect(move || {
            if let Some(mut c) = state.borrow_mut().connection.take() {
                // cancel also stops a running test with 0xFF; if the stop is not confirmed the warning still shows
                c.cancel.store(true, Ordering::Relaxed);
                if let Some(t) = c.thread.take() {
                    RETIRING.with(|r| *r.borrow_mut() = Some(t));
                }
            }
            rom_sim::stopped();
            display::disconnected(&weak.unwrap(), None);
            // a recording stopped by the disconnect is already in the folder
            fill_recordings();
        });
    }
    // ---- raw capture
    app.set_raw_capture(capture::enabled());
    app.on_raw_capture_changed(capture::set_enabled);
    // ---- actions that change the car
    app.set_tests_opted_in(prefs::tests_opted_in());
    {
        let weak = window.as_weak();
        app.on_tests_opt_in(move |on| {
            prefs::set_tests_opted_in(on);
            weak.unwrap().global::<App>().set_tests_opted_in(prefs::tests_opted_in());
        });
    }
    {
        let weak = window.as_weak();
        app.on_test_requested(move |id| {
            let w = weak.unwrap();
            let app = w.global::<App>();
            // the experimental tests stay off until the user switches them on
            if !prefs::tests_opted_in() {
                return;
            }
            if display::confirm_for(&app, &id) {
                app.set_confirm_open(true);
            }
        });
    }
    {
        let state = state.clone();
        let weak = window.as_weak();
        app.on_test_confirmed(move |id, cylinders_cleared| {
            if !prefs::tests_opted_in() || weak.upgrade().is_none_or(|w| w.global::<App>().get_test_running()) {
                return;
            }
            if let Some(c) = &state.borrow().connection {
                let _ = c.commands.send(Command::RunTest { id: id.to_string(), cylinders_cleared });
            }
        });
    }
    {
        let state = state.clone();
        app.on_test_abort(move || {
            if let Some(c) = &state.borrow().connection {
                c.abort.store(true, Ordering::Relaxed);
            }
        });
    }
    // the worker stopping by itself (the lead pulled out) also ends the connection
    {
        let state = state.clone();
        display::set_on_stopped(Box::new(move || {
            state.borrow_mut().connection = None;
            rom_sim::stopped();
        }));
    }

    let mut args = std::env::args().skip(1);
    if args.next().as_deref() == Some("--snapshot") {
        snapshot::set_running();
        app.set_tests_opted_in(prefs::tests_opted_in());
        let dir = std::path::PathBuf::from(args.next().unwrap_or_else(|| ".".into()));
        let sim = args.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        match args.next() {
            Some(r) if r == "record" => snapshot::schedule_record(&window, dir, sim),
            Some(k) if k == "workshop" => snapshot::schedule_workshop(&window, dir, sim),
            Some(k) if k == "scope" => snapshot::schedule_scope(&window, dir, sim),
            Some(h) if h == "help" => snapshot::schedule_help(&window, dir, sim),
            Some(h) if h == "polling" => snapshot::schedule_polling(&window, dir, sim),
            Some(k) if k == "kwp" => snapshot::schedule_kwp(&window, dir, sim),
            Some(b) if b == "both" => snapshot::schedule_both(&window, dir, sim),
            Some(b) if b == "audit" => snapshot::schedule_audit(&window, dir, sim),
            Some(b) if b == "simwin" => snapshot::schedule_simwin(&window, dir, sim),
            Some(t) if t == "dashwin" => snapshot::schedule_dashwin(&window, dir, sim),
            Some(t) if t == "wideband" => snapshot::schedule_wideband(&window, dir, sim),
            Some(t) if t == "tools" => snapshot::schedule_tools(&window, dir, std::path::PathBuf::from(args.next().unwrap_or_default())),
            Some(r) if r == "rom" => snapshot::schedule_rom(&window, dir, std::path::PathBuf::from(args.next().unwrap_or_default())),
            Some(e) if e == "eprom" => {
                let image = std::path::PathBuf::from(args.next().unwrap_or_default());
                snapshot::schedule_eprom(&window, dir, sim, image)
            }
            Some(test) => snapshot::schedule_tests(&window, dir, sim, test),
            None => snapshot::schedule(&window, dir, sim),
        }
    }
    simwin::install(&window)?;
    dashwin::install(&window)?;
    app.on_dash_pop_out({
        let weak = window.as_weak();
        move || {
            if let Some(w) = weak.upgrade() {
                dashwin::open(&w.global::<App>());
            }
        }
    });
    winpos::restore(window.window(), MAIN_POS_KEY);
    {
        let weak = window.as_weak();
        let pick = move || {
            let Some(w) = weak.upgrade() else { return };
            let app = w.global::<App>();
            let index = app.get_port_index();
            let sim = index >= 0 && (index as usize) < SIMULATORS.len() && app.get_other_port().trim().is_empty();
            app.set_sim_picked(sim);
            if sim {
                simwin::open(&app, SIMULATORS[index as usize].0);
            } else if !app.get_sim_controls() {
                simwin::hide();
            }
        };
        app.on_port_picked(pick.clone());
        let weak = window.as_weak();
        app.on_sim_window_open(move || {
            let Some(w) = weak.upgrade() else { return };
            let app = w.global::<App>();
            let index = app.get_port_index().max(0) as usize;
            simwin::open(&app, SIMULATORS.get(index).map_or("Simulator", |s| s.0));
        });
        // the picked entry at start: the button shows for a simulator, but no window opens until asked or connected
        let index = app.get_port_index();
        app.set_sim_picked(index >= 0 && (index as usize) < SIMULATORS.len());
    }
    // closing the main window closes the simulator controls too, so the program ends
    app.on_vin_window_open(|| {
        let _ = tools::open_vin();
    });
    let main_weak = window.as_weak();
    window.window().on_close_requested(move || {
        if let Some(w) = main_weak.upgrade() {
            winpos::save(w.window(), MAIN_POS_KEY);
        }
        dashwin::close();
        simwin::hide();
        tools::hide_all();
        wideband::stop();
        slint::CloseRequestResponse::HideWindow
    });
    let result = window.run();
    // a KWP2000 output test is stopped with 30 LID 00 before the program ends
    kwp_view::shutdown(STOP_WAIT);
    if let Some(c) = state.borrow_mut().second.take() {
        c.cancel.store(true, Ordering::Relaxed);
    }
    if let Some(mut c) = state.borrow_mut().connection.take() {
        // a running test is stopped with 0xFF before the program ends: give the worker time to send it
        c.cancel.store(true, Ordering::Relaxed);
        if let Some(t) = c.thread.take() {
            wait_for(&t, STOP_WAIT);
        }
    }
    result
}
