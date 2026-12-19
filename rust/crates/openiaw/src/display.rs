//! Turns the worker's events into what the window shows: the live tiles and their trends, the dashboard, fault
//! rows and identity lines.

use crate::cluster::{self, BoostReference, NeedleMotion};
use crate::tiles::{self, Trend};
use crate::worker::Event;
use crate::{
    App, Check, Confirm, TestCard, DashLabel, DashLamp, DashNeedle, DashPeak, DashReading, DashShape, Fact, FaultRow, MainWindow, Tile, TileGroup,
    strings,
};
use iaw_core::actuator::{self, LINK_QUIET_S, MIN_BATTERY_V, Outcome};
use iaw_core::families::{Family, TestItem, builtin_families};
use iaw_core::poller::Snapshot;
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::time::Instant;

thread_local! {
    /// The connection whose events are shown; events from an older one (still stopping) are dropped.
    static CURRENT: Cell<u64> = const { Cell::new(0) };
    static NEXT: Cell<u64> = const { Cell::new(1) };
    static ON_STOPPED: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
    /// The family files, for names, units and confidence of each read.
    static FAMILIES: iaw_core::families::Families = builtin_families().expect("checked at start-up");
    static VIEW: RefCell<View> = RefCell::new(View::new());
}

/// What the screens keep between snapshots: the tiles' trends and models, the dashboard's needles and lamps.
struct View {
    epoch: Instant,
    // ---- tiles
    tile_names: Vec<String>,
    trends: HashMap<String, Trend>,
    groups: Rc<VecModel<TileGroup>>,
    group_models: Vec<Rc<VecModel<Tile>>>,
    // ---- dashboard
    boost_ref: BoostReference,
    needles: Vec<NeedleMotion>,
    needle_model: Rc<VecModel<DashNeedle>>,
    peaks: BTreeMap<&'static str, Option<f64>>,
    peak_model: Rc<VecModel<DashPeak>>,
    lamp_model: Rc<VecModel<DashLamp>>,
    lamp_glyphs: Vec<cluster::Glyph>,
    lamp_state: BTreeMap<&'static str, Option<bool>>,
    lamp_tips: BTreeMap<&'static str, String>,
    night: bool,
    // ---- actions that change the car
    family_id: String,
    tests: Vec<TestItem>,
    tests_allowed: bool,
    tests_supported: bool,
    test_running: bool,
    cylinders_need_clearing: bool,
    battery: Option<f64>,
    ecu_words: String,
}

/// The workshop manual's battery voltage with the key on: below it, tests still run but the battery wants a look.
const KEY_ON_BATTERY_V: f64 = 11.8;

impl View {
    fn new() -> Self {
        let specs = cluster::needle_specs();
        let needle_model = Rc::new(VecModel::from(
            specs
                .iter()
                .map(|(key, cx, cy, length, width)| DashNeedle {
                    cx: *cx as f32,
                    cy: *cy as f32,
                    length: *length as f32,
                    width: *width as f32,
                    angle: cluster::needle_angle(key, None) as f32,
                    stale: true,
                })
                .collect::<Vec<_>>(),
        ));
        let lamp_glyphs = cluster::LAMPS.iter().map(|l| cluster::glyph(l.1, l.3, l.4, l.5 / 13.0)).collect();
        let mut v = View {
            epoch: Instant::now(),
            tile_names: Vec::new(),
            trends: HashMap::new(),
            groups: Rc::new(VecModel::default()),
            group_models: Vec::new(),
            boost_ref: BoostReference::default(),
            needles: specs.iter().map(|s| NeedleMotion::new(s.0)).collect(),
            needle_model,
            peaks: [("boost", None), ("rpm", None)].into_iter().collect(),
            peak_model: Rc::new(VecModel::from(vec![DashPeak::default(); 2])),
            lamp_model: Rc::new(VecModel::default()),
            lamp_glyphs,
            lamp_state: cluster::LAMPS.iter().map(|l| (l.0, Some(false))).collect(),
            lamp_tips: cluster::LAMPS.iter().map(|l| (l.0, l.6.to_string())).collect(),
            night: false,
            family_id: String::new(),
            tests: Vec::new(),
            tests_allowed: false,
            tests_supported: false,
            test_running: false,
            cylinders_need_clearing: false,
            battery: None,
            ecu_words: String::new(),
        };
        v.paint_lamps();
        v
    }

    fn now(&self) -> f64 {
        self.epoch.elapsed().as_secs_f64()
    }

    /// A new connection, or none: tiles and peaks start again, the needles drop to their stops.
    fn reset(&mut self) {
        crate::scope::clear();
        self.tile_names.clear();
        self.trends.clear();
        self.groups.set_vec(Vec::new());
        self.group_models.clear();
        self.boost_ref = BoostReference::default();
        let now = self.now();
        for n in &mut self.needles {
            n.aim(None, now);
        }
        for p in self.peaks.values_mut() {
            *p = None;
        }
        self.paint_peaks();
        for v in self.lamp_state.values_mut() {
            *v = Some(false);
        }
        self.paint_lamps();
        self.family_id.clear();
        self.tests.clear();
        self.tests_allowed = false;
        self.tests_supported = false;
        self.test_running = false;
        self.cylinders_need_clearing = false;
        self.battery = None;
        self.ecu_words.clear();
    }

    /// A replay jumped: the trends and peaks start again from the new moment.
    fn restart_trends(&mut self) {
        crate::scope::clear();
        self.trends.clear();
        self.boost_ref = BoostReference::default();
        for p in self.peaks.values_mut() {
            *p = None;
        }
        self.paint_peaks();
    }

    fn paint_lamps(&mut self) {
        let rows: Vec<DashLamp> = cluster::LAMPS
            .iter()
            .zip(&self.lamp_glyphs)
            .map(|(l, g)| {
                let on = self.lamp_state.get(l.0).copied().flatten();
                let (lens, ink) = cluster::lamp_colours(l.0, l.2, on, self.night);
                let (text, tx, ty, tsize) = g.text.map(|(x, y, t, s)| (t, x, y, s)).unwrap_or(("", 0.0, 0.0, 0.0));
                DashLamp {
                    x: l.3 as f32,
                    y: l.4 as f32,
                    r: l.5 as f32,
                    stroke: g.stroke.clone().into(),
                    stroke_width: (1.5 * l.5 / 13.0) as f32,
                    fill: g.fill.clone().into(),
                    text: text.into(),
                    tx: tx as f32,
                    ty: ty as f32,
                    tsize: tsize as f32,
                    lens: rgb(lens),
                    ink: rgb(ink),
                    tip: self.lamp_tips.get(l.0).cloned().unwrap_or_default().into(),
                }
            })
            .collect();
        if self.lamp_model.row_count() == rows.len() {
            for (i, r) in rows.into_iter().enumerate() {
                if self.lamp_model.row_data(i).as_ref() != Some(&r) {
                    self.lamp_model.set_row_data(i, r);
                }
            }
        } else {
            self.lamp_model.set_vec(rows);
        }
    }

    fn paint_peaks(&self) {
        for (i, (key, v)) in self.peaks.iter().enumerate() {
            let row = match v {
                Some(v) => {
                    let (x, y) = cluster::peak_point(key, *v);
                    DashPeak { x: x as f32, y: y as f32, shown: true }
                }
                None => DashPeak::default(),
            };
            if self.peak_model.row_data(i).as_ref() != Some(&row) {
                self.peak_model.set_row_data(i, row);
            }
        }
    }

    /// Moves each needle along its travel (about 60 times a second).
    fn step(&mut self) {
        let now = self.now();
        for (i, n) in self.needles.iter_mut().enumerate() {
            let moved = n.step(now);
            let Some(mut row) = self.needle_model.row_data(i) else { continue };
            if moved || row.stale != n.stale {
                row.angle = n.cur as f32;
                row.stale = n.stale;
                self.needle_model.set_row_data(i, row);
            }
        }
    }
}

fn rgb(c: u32) -> slint::Color {
    slint::Color::from_rgb_u8((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

/// Hands the window its models once, at start-up, and draws the cluster's static parts.
pub fn install(w: &MainWindow) {
    let app = w.global::<App>();
    let (shapes, labels) = cluster::static_drawing();
    app.set_dash_shapes(ModelRc::new(VecModel::from(
        shapes
            .into_iter()
            .map(|s| DashShape { commands: s.commands.into(), width: s.width as f32, colour: s.colour as i32, fill: s.fill })
            .collect::<Vec<_>>(),
    )));
    app.set_dash_labels(ModelRc::new(VecModel::from(
        labels
            .into_iter()
            .map(|l| DashLabel { x: l.x as f32, y: l.y as f32, text: l.text.into(), size: l.size as f32, colour: l.colour as i32 })
            .collect::<Vec<_>>(),
    )));
    VIEW.with(|v| {
        let v = v.borrow();
        app.set_tile_groups(ModelRc::from(v.groups.clone()));
        app.set_dash_needles(ModelRc::from(v.needle_model.clone()));
        app.set_dash_lamps(ModelRc::from(v.lamp_model.clone()));
        app.set_dash_peaks(ModelRc::from(v.peak_model.clone()));
    });
}

pub fn animate() {
    VIEW.with(|v| v.borrow_mut().step());
}

pub fn set_night(night: bool) {
    VIEW.with(|v| {
        let mut v = v.borrow_mut();
        v.night = night;
        v.paint_lamps();
    });
}

pub fn reset_peaks() {
    VIEW.with(|v| {
        let mut v = v.borrow_mut();
        for p in v.peaks.values_mut() {
            *p = None;
        }
        v.paint_peaks();
    });
}

/// The latest snapshot of the first ECU, with its family and frame (None: no session).
pub fn with_last<R>(f: impl FnOnce(Option<(&Family, Option<&str>, &Snapshot)>) -> R) -> R {
    LAST.with(|l| {
        let l = l.borrow();
        match l.as_ref() {
            None => f(None),
            Some((family, frame, snap)) => FAMILIES.with(|fs| match fs.get(family) {
                Some(fam) => f(Some((fam, frame.as_deref(), snap))),
                None => f(None),
            }),
        }
    })
}

/// The tests this session offers, (id, label), and whether they may run now.
pub fn offered_tests() -> (Vec<(String, String)>, bool) {
    VIEW.with(|v| {
        let v = v.borrow();
        (v.tests.iter().map(|t| (t.id.clone(), t.label.clone())).collect(), v.tests_allowed && !v.test_running)
    })
}

pub fn with_families<R>(f: impl FnOnce(&iaw_core::families::Families) -> R) -> R {
    FAMILIES.with(f)
}

pub fn begin() -> u64 {
    let id = NEXT.with(|n| {
        let id = n.get();
        n.set(id + 1);
        id
    });
    CURRENT.with(|c| c.set(id));
    VIEW.with(|v| v.borrow_mut().reset());
    id
}

thread_local! {
    static ON_LOG_STOPPED: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
}

/// Called when a recording ends (the Connect screen lists the recordings again).
pub fn set_on_log_stopped(f: Box<dyn Fn()>) {
    ON_LOG_STOPPED.with(|s| *s.borrow_mut() = Some(f));
}

fn clock_text(t: f64) -> String {
    let t = t.max(0.0) as u64;
    if t >= 3600 { format!("{}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60) } else { format!("{:02}:{:02}", t / 60, t % 60) }
}

pub fn set_on_stopped(f: Box<dyn Fn()>) {
    ON_STOPPED.with(|s| *s.borrow_mut() = Some(f));
}

fn facts_model(facts: Vec<(String, String, bool)>) -> ModelRc<Fact> {
    ModelRc::new(VecModel::from(
        facts.into_iter().map(|(l, v, m)| Fact { label: l.into(), value: v.into(), mono: m }).collect::<Vec<_>>(),
    ))
}

/// The detail of a test result as a sentence: its first letter in capitals.
fn sentence(text: &str) -> String {
    let mut c = text.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

pub fn apply(w: &MainWindow, id: u64, event: Event) {
    let app = w.global::<App>();
    if CURRENT.with(|c| c.get()) != id {
        // the end of a connection that was closed: a test it stopped, and a recording it saved, still get their
        // last word, unless a new connection is already up
        match &event {
            Event::TestDone { label, result, .. } if result.may_still_run() => {
                app.set_test_status_warn(true);
                app.set_test_status(format!("{label}: {}. {}", result.outcome.words(), sentence(&result.detail)).into());
                app.set_test_alert(true);
                app.set_screen(5);
            }
            Event::TestDone { label, result, .. } if !app.get_connected() => {
                app.set_test_status_warn(!result.stopped && result.sent);
                app.set_test_status(format!("Last result: {label}, {}. {}", result.outcome.words(), sentence(&result.detail)).into());
            }
            Event::LogStatus { recording: false, path, rows, .. } if !app.get_connected() => {
                let file = std::path::Path::new(path).file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
                app.set_recording(false);
                app.set_record_text(format!("Saved {file}, {rows} row{}", if *rows == 1 { "" } else { "s" }).into());
                // the recordings list shows the file at its full size
                ON_LOG_STOPPED.with(|s| {
                    if let Some(f) = &*s.borrow() {
                        f();
                    }
                });
            }
            _ => {}
        }
        return;
    }
    match event {
        Event::Stage { stage, message } => {
            app.set_connect_stage(stage);
            app.set_connect_message(message.into());
            app.set_status_text(if stage == 3 { "ECU not identified" } else { "Listening for the ECU" }.into());
        }
        Event::Tests { offered, allowed, supported } => {
            VIEW.with(|v| {
                let mut v = v.borrow_mut();
                v.tests = offered;
                v.tests_allowed = allowed;
                v.tests_supported = supported;
                v.cylinders_need_clearing = crate::worker::CYLINDERS_UNCLEARED.load(std::sync::atomic::Ordering::Relaxed);
                show_tests(&v, &app);
            });
        }
        Event::TestStarted { label, duration } => {
            VIEW.with(|v| {
                let mut v = v.borrow_mut();
                v.test_running = true;
                show_tests(&v, &app);
            });
            app.set_test_running(true);
            app.set_test_progress(0.0);
            app.set_test_status_warn(false);
            app.set_test_status(format!("Checking the interlock, then running: {label} (about {duration:.0} s)").into());
        }
        Event::TestProgress { elapsed, duration } => {
            app.set_test_progress(if duration > 0.0 { (elapsed / duration) as f32 } else { 0.0 });
            app.set_test_status(format!("Running: {elapsed:.1} of {duration:.0} s. Abort stops it at once.").into());
        }
        Event::TestDone { label, result, cylinders_need_clearing } => {
            VIEW.with(|v| {
                let mut v = v.borrow_mut();
                v.test_running = false;
                v.cylinders_need_clearing = cylinders_need_clearing;
                show_tests(&v, &app);
            });
            app.set_test_running(false);
            if result.outcome == Outcome::Refused {
                app.set_test_progress(0.0);
            } else if result.ok() {
                app.set_test_progress(1.0);
            }
            let mut line = format!("Last result: {label}, {}. {}", result.outcome.words(), sentence(&result.detail));
            if !matches!(result.outcome, Outcome::Refused | Outcome::Completed) && result.stopped {
                line.push_str(". 0xFF confirmed by the ECU");
            }
            if !result.remaining.is_empty() {
                line.push_str(&format!(". Still stored: {}", result.remaining.join(", ")));
            }
            if cylinders_need_clearing {
                line.push_str(". Clear the cylinders before any ignition test");
            }
            line.push('.');
            let fine = result.ok() || (result.outcome == Outcome::Aborted && (result.stopped || !result.sent));
            app.set_test_status_warn(!fine);
            app.set_test_status(line.into());
            if result.may_still_run() {
                app.set_test_alert(true);
                app.set_screen(5);
            }
        }
        Event::LogStatus { recording, path, rows, error } => {
            let file = std::path::Path::new(&path).file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or(path);
            app.set_recording(recording);
            let rows = if rows == 1 { "1 row".to_string() } else { format!("{rows} rows") };
            app.set_record_text(if recording { format!("Recording {file}, {rows}") } else { format!("Saved {file}, {rows}") }.into());
            if let Some(e) = error {
                app.set_error_text(e.into());
            }
            if !recording {
                ON_LOG_STOPPED.with(|s| {
                    if let Some(f) = &*s.borrow() {
                        f();
                    }
                });
            }
        }
        Event::ReplayLoaded { duration, marks } => {
            app.set_replay_duration(duration as f32);
            app.set_replay_marks(ModelRc::new(VecModel::from(
                marks.iter().map(|m| if duration > 0.0 { (m / duration) as f32 } else { 0.0 }).collect::<Vec<f32>>(),
            )));
            app.set_replay_position(0.0);
        }
        Event::ReplayPosition { time, duration, paused, finished } => {
            app.set_replay_position(time as f32);
            app.set_replay_duration(duration as f32);
            app.set_replay_paused(paused);
            app.set_replay_finished(finished);
            app.set_replay_time(format!("{} / {}", clock_text(time), clock_text(duration)).into());
        }
        Event::ReplaySeek => {
            VIEW.with(|v| v.borrow_mut().restart_trends());
            app.set_replay_event("".into());
        }
        Event::ReplayMark { time, text } => {
            app.set_replay_event(format!("{}  {text}", clock_text(time)).into());
        }
        Event::Identified { facts, header } => {
            app.set_connected(true);
            app.set_connect_stage(2);
            app.set_connect_message("Connected. Readings are on the Live values screen.".into());
            app.set_header_title(header.0.into());
            app.set_header_sub(header.1.into());
            app.set_identity(facts_model(facts));
            app.set_screen(2);
        }
        Event::Polling { family, reads, choice, cycle_s } => {
            crate::polling::update(&app, family, reads, choice, cycle_s);
        }
        Event::Snapshot { snap, facts, family, features, frame } => {
            app.set_identity(facts_model(facts));
            show_snapshot(&app, &snap, &family, &features, frame.as_deref());
        }
        Event::Stopped { error } => {
            CURRENT.with(|c| c.set(0));
            ON_STOPPED.with(|s| {
                if let Some(f) = &*s.borrow() {
                    f();
                }
            });
            disconnected(w, error);
        }
    }
}

pub fn disconnected(w: &MainWindow, error: Option<String>) {
    CURRENT.with(|c| c.set(0));
    let app = w.global::<App>();
    // nothing from the last ECU stays on screen as if current
    app.set_sim_controls(false);
    app.set_lead_warning("".into());
    crate::simwin::sync(&app);
    app.set_rom_controls(false);
    app.set_identity(facts_model(Vec::new()));
    app.set_connected(false);
    app.set_connect_stage(0);
    app.set_connect_message("".into());
    app.set_status_text("Not connected".into());
    app.set_session_time("".into());
    app.set_header_title("OpenIAW".into());
    app.set_header_sub("Weber-Marelli IAW diagnostics".into());
    VIEW.with(|v| v.borrow_mut().reset());
    app.set_plausibility("".into());
    app.set_dash_readings(ModelRc::new(VecModel::from(Vec::<DashReading>::new())));
    app.set_dash_throttle("--".into());
    app.set_test_cards(ModelRc::new(VecModel::from(Vec::<TestCard>::new())));
    app.set_test_checks(ModelRc::new(VecModel::from(Vec::<Check>::new())));
    app.set_tests_info("The tests appear once the ECU has identified itself.".into());
    app.set_tests_allowed(false);
    app.set_interlock_summary("".into());
    app.set_interlock_ready(false);
    // the connection failed in the middle of a test (the lead pulled out, an internal error): no result will come,
    // and the test may still be running
    if app.get_test_running() && error.is_some() {
        app.set_test_status_warn(true);
        app.set_test_status(
            "The connection ended in the middle of a test, so its stop could not be sent or confirmed. Switch the ignition off."
                .into(),
        );
        app.set_test_alert(true);
    }
    app.set_test_running(false);
    app.set_test_progress(0.0);
    app.set_confirm_open(false);
    crate::eprom_view::live(&app, None);
    crate::banks::first_gone(&app);
    crate::polling::ended(&app);
    LAST.with(|l| *l.borrow_mut() = None);
    app.set_recording(false);
    app.set_replaying(false);
    app.set_simulated(false);
    app.set_replay_event("".into());
    app.set_faults(ModelRc::new(VecModel::from(Vec::<FaultRow>::new())));
    app.set_status_bits(strings([]));
    app.set_faults_confirmed(false);
    app.set_fault_raw("".into());
    app.set_fault_note("".into());
    if let Some(e) = error {
        app.set_error_text(e.into());
        app.set_screen(0);
    }
}

fn show_snapshot(app: &App, snap: &Snapshot, family_id: &str, _features: &[String], frame: Option<&str>) {
    FAMILIES.with(|families| {
        let Some(fam) = families.get(family_id) else { return };
        let state = snap.state.map(|s| s.words()).unwrap_or("");
        if app.get_replaying() {
            app.set_status_text(format!("Recorded as: {state}").into());
        } else {
        app.set_status_text(
            format!(
                "{state}. {} exchanges, {} timeouts{}",
                snap.exchanges,
                snap.timeouts,
                snap.mean_latency_ms.map(|m| format!(", replies in {m:.1} ms")).unwrap_or_default()
            )
            .into(),
        );
        }
        let rpm = snap.values.get("rpm").filter(|r| !r.stale).map(|r| r.value);
        let slow = !app.get_simulated() && !app.get_replaying() && iaw_core::leadcheck::slow_lead(snap.mean_latency_ms, snap.exchanges, rpm);
        if slow {
            app.set_lead_warning(iaw_core::leadcheck::SLOW_LEAD_TEXT.into());
        } else if rpm.is_some_and(|r| r < 50.0) && snap.exchanges >= 50 {
            // judged again with the engine stopped and found fine (a lead changed or reconnected)
            app.set_lead_warning("".into());
        }
        let t = snap.time as u64;
        app.set_session_time(format!("{:02}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60).into());

        VIEW.with(|v| {
            let mut v = v.borrow_mut();
            show_tiles(&mut v, app, snap, fam, frame);
            crate::scope::feed(app, snap, fam);
            show_dash(&mut v, app, snap, fam);
            v.family_id = fam.id.clone();
            v.ecu_words = format!("On the {}", app.get_header_title());
            show_interlock(&mut v, app, snap, fam);
        });
        crate::banks::first(app, snap, fam, frame);
        LAST.with(|l| *l.borrow_mut() = Some((fam.id.clone(), frame.map(str::to_string), snap.clone())));
        update_read_help(app);
        if app.get_screen() == 8 {
            crate::guides::refresh(app);
        }

        // the EPROM screen outlines the cells the engine is in
        let lost = snap.state == Some(iaw_core::session::State::Lost);
        let fresh = |n: &str| snap.values.get(n).filter(|r| !r.stale && !lost).map(|r| (r.value, fam.data.reads.get(n).map(|s| s.unit.clone())));
        // read 0x06, the pressure the former Python version places on the map too
        let pressure = fresh("map");
        let now = match (fresh("rpm"), pressure) {
            (Some((rpm, _)), Some((p, unit))) => Some((rpm, tiles::display_value(p, unit.as_deref().unwrap_or("")).0)),
            _ => None,
        };
        crate::eprom_view::live(app, now);
        // and the measured AFR table takes each new wideband reading into the cell the engine is in
        if let (Some((rpm, mbar)), Some(r)) = (now, snap.values.get(iaw_core::wideband::AFR_READ))
            && rpm > 0.0
            && !r.stale
            && !lost
            && !app.get_replaying()
        {
            crate::eprom_view::add_live_afr(app, rpm, mbar, r.value, r.at);
        }

        let faults: Vec<FaultRow> = snap
            .faults
            .iter()
            .map(|f| FaultRow {
                name: f.name.clone().into(),
                state: if f.view == "stored" { 1 } else { 0 },
                view: match f.view.as_str() {
                    "active" => "current",
                    "confirmed" => "current, confirmed by the ECU",
                    "stored" => "stored",
                    other => other,
                }
                .into(),
                reason: f.reason.clone().unwrap_or_default().into(),
                help: f.help.clone().into(),
                code: if f.confidence == "log" { String::new() } else { format!("0x{:02X} bit {}", f.register, f.bit) }.into(),
                confirmed: matches!(f.confidence.as_str(), "rom" | "factory"),
            })
            .collect();
        let current = snap.faults.iter().filter(|f| f.view == "active").count();
        let stored = snap.faults.iter().filter(|f| f.view == "stored").count();
        app.set_current_count(current as i32);
        app.set_stored_count(stored as i32);
        app.set_faults(ModelRc::new(VecModel::from(faults)));
        app.set_faults_confirmed(snap.faults_confirmed);
        app.set_has_stored_view(fam.data.faults.views.contains_key("stored"));
        app.set_status_bits(ModelRc::new(VecModel::from(
            snap.status.iter().map(|s| SharedString::from(s.as_str())).collect::<Vec<_>>(),
        )));
        app.set_fault_note(fam.data.faults.clear_note.clone().unwrap_or_default().into());
        let raw: Vec<String> = snap
            .fault_registers
            .iter()
            .map(|(view, regs)| {
                format!("{view}: {}", regs.iter().map(|(r, v)| format!("{r:02X}={v:02X}")).collect::<Vec<_>>().join(" "))
            })
            .collect();
        app.set_fault_raw(if raw.is_empty() { String::new() } else { format!("Registers  {}", raw.join("   ")) }.into());
    });
}

/// The Live values tiles: every read with a tile that this session has polled, grouped, with its trend.
fn show_tiles(v: &mut View, app: &App, snap: &Snapshot, fam: &Family, frame: Option<&str>) {
    let lost = snap.state == Some(iaw_core::session::State::Lost);
    let replaying = app.get_replaying();
    let names: Vec<String> = tiles::READS
        .iter()
        .map(|r| r.0.to_string())
        .filter(|n| snap.values.contains_key(n) && (fam.data.reads.contains_key(n) || iaw_core::wideband::is_wideband(n)))
        .collect();
    let tile_for = |v: &mut View, name: &str| -> Tile {
        // the wideband's reads are not the ECU's: they have no spec in the family file
        let spec = fam.data.reads.get(name);
        let unit = spec.map_or(if name == iaw_core::wideband::AFR_READ { "AFR" } else { "" }, |s| s.unit.as_str());
        let reading = &snap.values[name];
        let fresh = !reading.stale && !lost;
        let trend = v.trends.entry(name.to_string()).or_insert_with(|| Trend::new(name));
        trend.add(
            reading.at,
            fresh.then(|| tiles::display_value(reading.value, unit).0),
            snap.time,
        );
        let mut t = Tile {
            name: name.into(),
            title: tiles::label(name).into(),
            confirmed: spec.is_none_or(|s| s.confirmed()),
            trend: trend.path().into(),
            ..Default::default()
        };
        if !fresh {
            t.value = "--".into();
            t.note = match spec {
                None if !lost && !replaying => crate::wideband::status_note().unwrap_or_else(|| "no fresh reading from the wideband".into()),
                None => "no fresh reading from the wideband".into(),
                _ => "no fresh reply".into(),
            }
            .into();
            t.kind = 1;
            return t;
        }
        let (text, unit) = tiles::display(name, reading.value, unit);
        t.value = text.into();
        t.unit = unit.into();
        if let Some(volts) = tiles::signal_volts(&fam.id, frame, name, reading.raw) {
            t.volts = format!("{volts:.2} V signal ({})", tiles::pin(name).unwrap_or("")).into();
        }
        if snap.flags.contains_key(name) {
            t.note = "past the ECU's fault limit".into();
            t.kind = 2;
        }
        t
    };
    if names != v.tile_names {
        v.tile_names = names.clone();
        v.group_models.clear();
        let mut groups = Vec::new();
        for g in tiles::GROUPS {
            let in_group: Vec<&String> = names.iter().filter(|n| tiles::group(n) == Some(g)).collect();
            if in_group.is_empty() {
                continue;
            }
            let model = Rc::new(VecModel::from(in_group.iter().map(|n| tile_for(v, n)).collect::<Vec<_>>()));
            groups.push(TileGroup { title: g.into(), tiles: ModelRc::from(model.clone()) });
            v.group_models.push(model);
        }
        v.groups.set_vec(groups);
    } else {
        let mut gi = 0;
        for g in tiles::GROUPS {
            let in_group: Vec<String> = names.iter().filter(|n| tiles::group(n) == Some(g)).cloned().collect();
            if in_group.is_empty() {
                continue;
            }
            for (i, n) in in_group.iter().enumerate() {
                let t = tile_for(v, n);
                let model = v.group_models[gi].clone();
                if model.row_data(i).as_ref() != Some(&t) {
                    model.set_row_data(i, t);
                }
            }
            gi += 1;
        }
    }
    let details: Vec<String> = snap
        .flags
        .iter()
        .filter(|(n, _)| v.tile_names.contains(n))
        .map(|(n, f)| {
            let mut s = format!("{}: {}", tiles::label(n), f.text);
            if let Some(fault) = &f.fault {
                s.push_str(&format!(", which should set '{fault}'"));
            }
            s
        })
        .collect();
    app.set_plausibility(if details.is_empty() { String::new() } else { format!("Plausibility: {}", details.join("; ")) }.into());
}

/// The dashboard: aim the needles, light the lamps, move the peak markers, fill the line under the cluster.
fn show_dash(v: &mut View, app: &App, snap: &Snapshot, fam: &Family) {
    let mut state = cluster::dash_state(snap, fam, &mut v.boost_ref);
    // what this program is doing, which the snapshot does not know
    state.lamps.insert("test", Some(v.test_running));
    state.lamps.insert("replay", Some(app.get_replaying()));
    state.lamps.insert("logging", Some(app.get_recording()));
    let now = v.now();
    for n in &mut v.needles {
        n.aim(state.gauges.get(n.key).copied().flatten(), now);
    }
    let mut peaks_moved = false;
    for (key, peak) in v.peaks.iter_mut() {
        if let Some(Some(val)) = state.gauges.get(key) {
            let (lo, hi) = cluster::GAUGES.iter().find(|g| g.0 == *key).map(|g| (g.1, g.2)).unwrap();
            let c = val.clamp(lo, hi);
            if peak.is_none_or(|p| c > p) {
                *peak = Some(c);
                peaks_moved = true;
            }
        }
    }
    if peaks_moved {
        v.paint_peaks();
    }
    if state.lamps != v.lamp_state || state.tips != v.lamp_tips {
        v.lamp_state = state.lamps;
        v.lamp_tips = state.tips;
        v.paint_lamps();
    }
    app.set_dash_throttle(state.throttle_text.into());
    app.set_dash_readings(ModelRc::new(VecModel::from(
        state.strip.into_iter().map(|(label, value)| DashReading { label: label.into(), value: value.into() }).collect::<Vec<_>>(),
    )));
}

// ---- actions that change the car ----------------------------------------------------------------------------

fn show_tests(v: &View, app: &App) {
    let cards: Vec<TestCard> = v
        .tests
        .iter()
        .map(|t| {
            let blocked = t.id.starts_with("ignition") && v.cylinders_need_clearing;
            TestCard {
                id: t.id.clone().into(),
                label: t.label.clone().into(),
                duration: t.duration_s.map(|d| format!("about {d:.0} s")).unwrap_or_default().into(),
                text: if blocked {
                    "Clear the cylinders first: you will be asked to confirm that they are.".into()
                } else {
                    t.warning.clone().filter(|w| !w.is_empty()).unwrap_or_else(|| t.help.clone()).into()
                },
                confirmed: matches!(t.sourced.confidence.as_deref(), Some("rom" | "factory")),
                button: if t.kind.as_deref() == Some("clear_faults") { "Clear" } else { "Run" }.into(),
                blocked,
            }
        })
        .collect();
    app.set_test_cards(ModelRc::new(VecModel::from(cards)));
    app.set_tests_allowed(v.tests_allowed);
    app.set_tests_info(
        if app.get_replaying() {
            "A replay: nothing is sent to any ECU, so the tests stay off."
        } else if !v.tests_supported {
            "This family's test sequence is not built yet: readings only."
        } else if !v.tests_allowed {
            "Tests are off: the ECU is not positively identified. Turn the key off and on again so it sends its identity, then connect."
        } else {
            ""
        }
        .into(),
    );
}

/// The checklist beside the tests: the interlock as it stands, from the live values.
fn show_interlock(v: &mut View, app: &App, snap: &Snapshot, fam: &Family) {
    let lost = snap.state == Some(iaw_core::session::State::Lost);
    let fresh = |name: &str| snap.values.get(name).filter(|r| !r.stale && !lost).map(|r| r.value);
    let mut checks: Vec<(String, i32)> = Vec::new();
    if !crate::prefs::tests_opted_in() {
        checks.push(("Experimental tests switched off (see above)".into(), 2));
    }
    if app.get_replaying() {
        checks.push(("A replay: nothing is sent to any ECU".into(), 2));
    } else if v.tests_allowed && snap.state == Some(iaw_core::session::State::Identified) {
        checks.push(("Identified from its own ID frame".into(), 0));
    } else {
        checks.push((format!("Not positively identified ({})", snap.state.map(|s| s.words()).unwrap_or("not connected")), 2));
    }
    match fresh("rpm") {
        None => checks.push(("Engine speed unknown: no fresh reading".into(), 2)),
        Some(r) if r > 0.0 => checks.push((format!("Engine turning, {r:.0} rpm"), 2)),
        Some(_) => checks.push(("Engine stopped (5 reads of 0 rpm when you start)".into(), 0)),
    }
    if fam.data.tests.stopped_status.is_some() {
        let synced = snap.status.iter().any(|s| s.to_lowercase().starts_with("synchronised"));
        checks.push((
            if synced { "ECU reports the engine synchronised" } else { "ECU not synchronised" }.into(),
            if synced { 2 } else { 0 },
        ));
    }
    v.battery = fresh("battery");
    match v.battery {
        None => checks.push((format!("Battery: no fresh reading. Tests need {MIN_BATTERY_V:.0} V or more."), 2)),
        Some(b) if b < MIN_BATTERY_V => checks.push((
            format!("Battery too low: {b:.1} V. Tests need {MIN_BATTERY_V:.0} V or more: the fuel pump and coil tests misbehave below it."),
            2,
        )),
        Some(b) if b < KEY_ON_BATTERY_V => checks.push((
            format!("Battery {b:.1} V: enough for tests, but below the {KEY_ON_BATTERY_V} V the workshop manual expects with the key on."),
            1,
        )),
        Some(b) => checks.push((format!("Battery {b:.1} V"), 0)),
    }
    match snap.quiet_for_s {
        Some(q) if q < LINK_QUIET_S => checks.push((format!("Link trouble {q:.0} s ago (needs {LINK_QUIET_S:.0} s quiet)"), 2)),
        _ => checks.push((format!("Link quiet for {LINK_QUIET_S:.0} s"), 0)),
    }
    if v.cylinders_need_clearing {
        checks.push(("Cylinders not cleared after the injector test (ignition only)".into(), 1));
    }
    let blocking = checks.iter().find(|c| c.1 == 2).map(|c| c.0.clone());
    app.set_interlock_ready(blocking.is_none());
    app.set_interlock_summary(
        match blocking {
            None => "Ready: every check passes.".to_string(),
            Some(b) => {
                let mut b = b.trim_end_matches('.').to_string();
                if let Some(first) = b.get_mut(0..1) {
                    first.make_ascii_lowercase();
                }
                format!("Tests are refused now: {b}.")
            }
        }
        .into(),
    );
    let rows: Vec<Check> = checks.into_iter().map(|(text, kind)| Check { text: text.into(), kind }).collect();
    let model = app.get_test_checks();
    let same = model.row_count() == rows.len() && rows.iter().enumerate().all(|(i, r)| model.row_data(i).as_ref() == Some(r));
    if !same {
        app.set_test_checks(ModelRc::new(VecModel::from(rows)));
    }
}

/// Fills the confirmation dialog for a test the user asked for (rule 3), or None if there is no such test.
pub fn confirm_for(app: &App, id: &str) -> bool {
    VIEW.with(|v| {
        let v = v.borrow();
        // one test at a time, from any screen
        if v.test_running || !v.tests_allowed {
            return false;
        }
        let Some(t) = v.tests.iter().find(|t| t.id == id) else { return false };
        let fam = FAMILIES.with(|f| f.get(&v.family_id).cloned());
        let Some(fam) = fam else { return false };
        let duration = t.duration_s.unwrap_or(0.0);
        let clear = t.kind.as_deref() == Some("clear_faults");
        let unlock = actuator::unlock_byte(&fam).ok().flatten();
        let mut bytes = String::new();
        if let Some(u) = unlock {
            bytes.push_str(&format!("{u:02X} (unlock), then "));
        }
        bytes.push_str(&format!("{:02X}: sent once, never repeated", t.byte.0));
        let ending = format!(
            "{} Abort, a timeout or a bad echo send FF at once.",
            if fam.data.tests.end_by == "either" {
                "With FF: the ECU's own, or this program's once the test time is up."
            } else {
                "The ECU sends FF when the test time is up."
            }
        );
        let what = if clear {
            "Erases the faults stored in the ECU's memory. The faults are read before and after, and the result says what was removed.".to_string()
        } else if t.help.is_empty() {
            format!("Drives this part for about {duration:.0} s.")
        } else {
            format!("{}. Runs for about {duration:.0} s.", t.help.trim_end_matches('.'))
        };
        let undo = if clear {
            "No. The stored faults are gone for good; a fault that is still there comes back as soon as the ECU sees it again."
        } else {
            "It stops by itself at the end of the test time, and Abort stops it at once. Nothing is stored in the ECU."
        };
        let confirm = Confirm {
            id: t.id.clone().into(),
            title: t.label.clone().into(),
            ecu: v.ecu_words.clone().into(),
            what: what.into(),
            undo: undo.into(),
            preconditions: "Engine stopped, ignition on. The checks beside the tests are run again before anything is sent.".into(),
            battery: match v.battery {
                Some(b) => format!("{b:.1} V (tests need {MIN_BATTERY_V:.0} V or more)"),
                None => "no fresh reading: the test will be refused".into(),
            }
            .into(),
            warning: t.warning.clone().unwrap_or_default().into(),
            bytes: bytes.into(),
            ending: ending.into(),
            needs_cylinders: t.id.starts_with("ignition") && v.cylinders_need_clearing,
            recording: if app.get_recording() {
                "Yes: the request and the result are written to the recording."
            } else {
                "Not recording. Press Record first to keep the request and result in a file."
            }
            .into(),
        };
        app.set_confirm(confirm);
        true
    })
}

// ---- the "?" help ---------------------------------------------------------------------------------------------

thread_local! {
    /// The read whose help is open, with the family and frame it is worked through for.
    static HELP_READ: RefCell<Option<String>> = const { RefCell::new(None) };
    static LAST: RefCell<Option<(String, Option<String>, Snapshot)>> = const { RefCell::new(None) };
}

fn page(title: &str, help: Option<&crate::reference::Help>, lines_title: &str, lines: Vec<String>) -> crate::HelpPage {
    crate::HelpPage {
        title: title.into(),
        what: help.map(|h| h.what.clone()).unwrap_or_default().into(),
        expected: ModelRc::new(VecModel::from(
            help.map(|h| {
                h.expected
                    .iter()
                    .map(|e| crate::HelpExpect { condition: e.condition.clone().into(), value: e.value.clone().into(), source: e.source.clone().into() })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default(),
        )),
        notes: strings(help.map(|h| h.notes.clone()).unwrap_or_default()),
        lines_title: lines_title.into(),
        lines: strings(lines),
    }
}

/// The "?" on a live value's tile.
pub fn open_read_help(app: &App, name: &str) {
    let help = crate::reference::reference().read_help.get(name);
    let last = LAST.with(|l| l.borrow().as_ref().map(|(f, fr, _)| (f.clone(), fr.clone())));
    let lines = match &last {
        _ if iaw_core::wideband::is_wideband(name) => vec![
            format!(
                "Not from the ECU: read from the wideband controller on its own lead ({}). Lambda is as the controller sends it; AFR = {} x lambda (petrol), whatever the controller's own display is set to.",
                if crate::wideband::running() { crate::wideband::label() } else { "not running now".into() },
                iaw_core::wideband::STOICH_PETROL
            ),
            "The formats read, and where each comes from, are in GROUND_TRUTH.md under Wideband controllers.".to_string(),
        ],
        None => vec!["Connect to see how this ECU's definition file turns the reply into the value.".to_string()],
        Some((family, frame)) => FAMILIES.with(|fs| {
            let Some(fam) = fs.get(family) else { return vec![] };
            match fam.data.reads.get(name) {
                None => vec!["This ECU does not send this value.".to_string()],
                Some(spec) => {
                    let mut l = crate::reference::calculation(spec, name, &fam.tables);
                    if tiles::signal_volts(family, frame.as_deref(), name, 0).is_some() {
                        l.push(format!(
                            "Sensor signal at {}: the ECU's converter reading x 5 V / 256. Compare it with a meter on the pin: a large difference points to the wiring or the ground, not the sensor.",
                            tiles::pin(name).unwrap_or("the sensor pin")
                        ));
                    }
                    l
                }
            }
        }),
    };
    let lines_title = if iaw_core::wideband::is_wideband(name) {
        "Where the number comes from"
    } else {
        "How the number is calculated (this ECU's definition file)"
    };
    app.set_help_page(page(&tiles::label(name), help, lines_title, lines));
    HELP_READ.with(|h| *h.borrow_mut() = Some(name.to_string()));
    update_read_help(app);
    app.set_help_open(true);
}

pub fn help_closed() {
    HELP_READ.with(|h| *h.borrow_mut() = None);
}

/// The latest raw value worked through, while a value's help is open.
fn update_read_help(app: &App) {
    let Some(name) = HELP_READ.with(|h| h.borrow().clone()) else { return };
    let text = LAST.with(|l| {
        let l = l.borrow();
        let Some((family, frame, snap)) = l.as_ref() else { return String::new() };
        FAMILIES.with(|fs| {
            let Some(fam) = fs.get(family) else { return String::new() };
            let Some(spec) = fam.data.reads.get(&name) else { return String::new() };
            let lost = snap.state == Some(iaw_core::session::State::Lost);
            let raw = snap.values.get(&name).filter(|r| !r.stale && !lost).map(|r| r.raw);
            let mut t = format!("Now: {}", crate::reference::worked(spec, &fam.tables, raw));
            if let Some(v) = raw.and_then(|r| tiles::signal_volts(family, frame.as_deref(), &name, r)) {
                t.push_str(&format!("  (signal {v:.2} V)"));
            }
            t
        })
    });
    if app.get_help_now().as_str() != text {
        app.set_help_now(text.into());
    }
}

/// The "?" on a test card.
pub fn open_test_help(app: &App, id: &str) {
    let help = crate::reference::reference().test_help.get(id);
    let found = VIEW.with(|v| {
        let v = v.borrow();
        let t = v.tests.iter().find(|t| t.id == id).cloned()?;
        let fam = FAMILIES.with(|f| f.get(&v.family_id).cloned())?;
        Some((t, fam))
    });
    let Some((t, fam)) = found else { return };
    let cfg = &fam.data.tests;
    let byte = format!("0x{:02X}", t.byte.0);
    let mut lines = Vec::new();
    match &cfg.unlock {
        Some(u) => lines.push(format!("The program sends {u} (the unlock), then {byte}; the ECU echoes each byte back.")),
        None => lines.push(format!("The program sends {byte} and the ECU echoes it back; no unlock is needed.")),
    }
    let duration = t.duration_s.unwrap_or(0.0);
    lines.push(match cfg.end_by.as_str() {
        "ecu" => format!("The ECU runs the test for about {duration:.1} s and ends it by sending 0xFF itself."),
        "either" => format!("The test runs for about {duration:.0} s. The program waits for the ECU's own 0xFF and, as the factory tester does, sends 0xFF itself once the time is up."),
        _ => format!("The test runs for about {duration:.0} s."),
    });
    if cfg.reads_during_test == Some(false) {
        lines.push("The ECU answers no reads while the test runs, so the live values pause until it ends.".into());
    }
    lines.push("Abort, a timeout, a missing echo and closing the program all send 0xFF, which stops the test.".into());
    let mut checks = vec![
        "the ECU identified from its own ID frame".to_string(),
        "engine stopped (5 reads of 0 rpm in a row)".to_string(),
        format!("battery at {MIN_BATTERY_V:.0} V or more"),
        format!("no link trouble for {LINK_QUIET_S:.0} s"),
        "the faults read twice alike (kept to compare with afterwards)".to_string(),
    ];
    if let Some(s) = &cfg.stopped_status {
        checks.insert(2, format!("the ECU not reporting {}", s.label));
    }
    if t.id.starts_with("ignition") {
        checks.push("after an injector test, you confirm the cylinders are cleared".into());
    }
    lines.push(format!("Checked by the runner before anything is sent: {}.", checks.join("; ")));
    if let Some(n) = &t.note {
        lines.push(format!("{n}."));
    }
    lines.push(format!(
        "Source: {} (confidence: {}).",
        t.sourced.source.as_deref().unwrap_or("not given"),
        t.sourced.confidence.as_deref().unwrap_or("?")
    ));
    HELP_READ.with(|h| *h.borrow_mut() = None);
    app.set_help_now("".into());
    app.set_help_page(page(&t.label, help, "How the test is sent (this ECU's definition file)", lines));
    app.set_help_open(true);
}
