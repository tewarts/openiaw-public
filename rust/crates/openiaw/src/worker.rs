//! The worker thread: owns the port, identifies the ECU through the session and polls it. The window receives
//! events through `post` and never touches the port.

use iaw_core::actuator::{self, TestResult, TestRunner};
use iaw_core::families::{Families, TestItem};
use iaw_core::idframe::hex_bytes;
use iaw_core::link::{Clock, Link, LinkError, SystemClock, open_port};
use iaw_core::poller::{Poller, Snapshot};
use iaw_core::session::{Session, State};
use crate::recorder::Recorder;
use iaw_sim::{BenchModel, SimEcuPort};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The ID window for a real car: the user turns the key within this time.
const ID_WINDOW_S: f64 = 10.0;
/// Snapshots to the window at most this often.
const POST_EVERY: Duration = Duration::from_millis(100);

pub enum PortChoice {
    /// A simulated ECU with this ID frame, driven by the model.
    Sim { frame: Vec<u8>, model: Arc<Mutex<BenchModel>> },
    /// A real EPROM image on the emulator, in real time.
    Rom(iaw_sim::rom::RomShared),
    /// A serial port name, or socket://host:port
    Named(String),
    /// A recording played back: no port, nothing sent.
    Replay(PathBuf),
}

pub enum Command {
    Retry,
    /// Skip ISO: family id, and the variant's index (None: not sure)
    Skip { family: String, variant: Option<usize> },
    /// An actuator test the user confirmed; `cylinders_cleared`: they ticked that the cylinders were cleared.
    RunTest { id: String, cylinders_cleared: bool },
    /// Record to this file (a recording already running is stopped first).
    /// the file, and more header lines (the car profile)
    StartLog(PathBuf, Vec<(String, String)>),
    StopLog,
    ReplayPause(bool),
    ReplaySpeed(f64),
    ReplaySeek(f64),
    /// which values are polled
    SetPolling(crate::polling::Choice),
}

/// An injector test ran and the user has not yet confirmed the cylinders cleared, in any session of this run.
pub static CYLINDERS_UNCLEARED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub enum Event {
    /// stage: 1 listening, 3 not identified
    Stage { stage: i32, message: String },
    Identified { facts: Vec<(String, String, bool)>, header: (String, String) },
    Snapshot { snap: Snapshot, facts: Vec<(String, String, bool)>, family: String, features: Vec<String>, frame: Option<String> },
    /// The tests this ECU offers, whether this session may run them, and whether this family's sequence is built.
    Tests { offered: Vec<TestItem>, allowed: bool, supported: bool },
    TestStarted { label: String, duration: f64 },
    TestProgress { elapsed: f64, duration: f64 },
    TestDone { label: String, result: TestResult, cylinders_need_clearing: bool },
    /// A recording started, moved on (rows written so far) or stopped.
    LogStatus { recording: bool, path: String, rows: usize, error: Option<String> },
    /// A replay has read its log: its length, and when its events happened (marks on the timeline).
    ReplayLoaded { duration: f64, marks: Vec<f64> },
    ReplayPosition { time: f64, duration: f64, paused: bool, finished: bool },
    /// The replay jumped: trends start again.
    ReplaySeek,
    ReplayMark { time: f64, text: String },
    /// The schedule in use: the family, the reads it can poll, the choice and the measured cycle time.
    Polling { family: String, reads: indexmap::IndexMap<String, iaw_core::families::ReadSpec>, choice: crate::polling::Choice, cycle_s: Option<f64> },
    Stopped { error: Option<String> },
}

pub type Post = Arc<dyn Fn(Event) + Send + Sync>;

/// `abort`: set by the window's Abort button; the running test (if any) is stopped with 0xFF.
pub fn run(
    choice: PortChoice,
    families: Arc<Families>,
    commands: Receiver<Command>,
    cancel: Arc<AtomicBool>,
    abort: Arc<AtomicBool>,
    post: Post,
) {
    let result = match choice {
        PortChoice::Replay(path) => crate::replay::run(&path, &families, &commands, &cancel, &post),
        choice => session_loop(choice, families, &commands, &cancel, &abort, &post),
    };
    let error = result.err();
    post(Event::Stopped { error });
}

fn open(choice: PortChoice, families: &Families, clock: Arc<dyn Clock>) -> Result<(Link, f64), String> {
    match choice {
        PortChoice::Sim { frame, model } => {
            let fam = families.values().find(|f| f.variant_for(&frame).is_some()).ok_or("no family for that frame")?;
            let variant = fam.variant_for(&frame).unwrap();
            // the early IAW sends its burst at once; the P8 has none here, so do not wait long for it
            let window = if fam.data.id.query.is_none() { 2.0 } else { 0.3 };
            let port = SimEcuPort::new(fam, variant, model, false, clock.clone());
            Ok((Link::new(Box::new(port), clock), window))
        }
        PortChoice::Rom(shared) => {
            let port = iaw_sim::rom::RomPort::real_time(shared);
            Ok((Link::new(Box::new(port), clock), 2.0))
        }
        PortChoice::Replay(_) => Err("a replay has no port".into()),
        PortChoice::Named(name) => {
            let port = open_port(&name).map_err(|e| {
                let hint = if e.to_string().to_lowercase().contains("denied") {
                    " Another program (a terminal, another tester, a second OpenIAW) may have it open."
                } else {
                    ""
                };
                format!("Could not open {name}: {e}.{hint}")
            })?;
            let (port, _) = crate::capture::wrap(port, &name, "IAW");
            Ok((Link::new(port, clock), ID_WINDOW_S))
        }
    }
}

fn session_loop(
    choice: PortChoice,
    families: Arc<Families>,
    commands: &Receiver<Command>,
    cancel_arc: &Arc<AtomicBool>,
    abort: &AtomicBool,
    post: &Post,
) -> Result<(), String> {
    let cancel: &AtomicBool = cancel_arc;
    let clock = SystemClock::shared();
    let (link, window) = open(choice, &families, clock)?;
    let mut s = Session::new(link, families);
    let bauds = s.id_bauds();
    let mut attempt = 0usize;
    loop {
        let baud = bauds.get(attempt % bauds.len().max(1)).copied().unwrap_or(5000.0);
        post(Event::Stage {
            stage: 1,
            message: format!("Listening for the ECU's identity at {baud} baud: turn the ignition on now."),
        });
        let state = s.connect(window, Some(baud), Some(cancel)).map_err(|e| e.to_string())?;
        if cancel.load(Ordering::Relaxed) {
            return Ok(());
        }
        if state != State::Unknown {
            break;
        }
        let rejected: Vec<String> = s.rejected_frames.iter().map(|f| hex_bytes(f)).collect();
        let mut message = format!("No valid identity at {baud} baud.");
        if !rejected.is_empty() {
            message += &format!(" Frames that failed the check: {}.", rejected.join(", "));
        }
        post(Event::Stage { stage: 3, message });
        // only Retry or Skip ISO moves on: anything else waits, rather than listening again unasked
        let picked = loop {
            match wait_command(commands, cancel) {
                None => return Ok(()),
                Some(Command::Retry) => {
                    attempt += 1;
                    s.rejected_frames.clear();
                    break false;
                }
                Some(Command::Skip { family, variant }) => {
                    s.manual_pick(&family, variant).map_err(|e| e.to_string())?;
                    break true;
                }
                Some(_) => {} // no ECU yet
            }
        };
        if picked {
            break;
        }
    }
    let started = Instant::now();
    post(Event::Identified { facts: facts(&s, started), header: header(&s) });

    let supported = s.family().is_some_and(actuator::tests_supported);
    post(Event::Tests { offered: actuator::offered(&s), allowed: s.state == State::Identified && supported, supported });
    // an injector test whose cylinders were not confirmed cleared counts across reconnects
    let mut runner = TestRunner { cylinders_need_clearing: CYLINDERS_UNCLEARED.load(Ordering::Relaxed) };
    let mut recorder: Option<Recorder> = None;

    let mut poller = Poller::new(&s);
    poller.stop = Some(cancel_arc.clone());
    // the values chosen for this family last time
    let family_id = s.family().map(|f| f.id.clone()).unwrap_or_default();
    let mut choice = if family_id.is_empty() { crate::polling::Choice::All } else { crate::polling::saved(&family_id) };
    let post_polling = |s: &Session, choice: &crate::polling::Choice, cycle_s: Option<f64>| {
        post(Event::Polling { family: family_id.clone(), reads: s.available_reads(), choice: choice.clone(), cycle_s });
    };
    if choice != crate::polling::Choice::All {
        let (sched, period) = crate::polling::scheduler_for(&s.available_reads(), &choice);
        poller.set_scheduler(sched, period);
    }
    post_polling(&s, &choice, None);
    let mut last_polling_post = Instant::now();
    let mut last_post = Instant::now() - POST_EVERY;
    let mut pending: std::collections::VecDeque<Command> = std::collections::VecDeque::new();
    while !cancel.load(Ordering::Relaxed) {
        pending.extend(commands.try_iter());
        while let Some(command) = pending.pop_front() {
            match command {
                Command::RunTest { id, cylinders_cleared } => {
                    run_test(&mut s, &mut runner, &id, cylinders_cleared, cancel, abort, &mut recorder, post);
                    // a test confirmed twice, or while this one ran, is not started afterwards: a test runs only
                    // on a confirmation given while no other test was queued or running
                    pending.extend(commands.try_iter());
                    pending.retain(|c| !matches!(c, Command::RunTest { .. }));
                }
                Command::StartLog(path, extra) => {
                    stop_log(&s, &mut recorder, post, None);
                    match Recorder::start(&path, &s, &extra) {
                        Ok(r) => {
                            post(Event::LogStatus { recording: true, path: r.path.display().to_string(), rows: r.rows(), error: None });
                            recorder = Some(r);
                        }
                        Err(e) => post(Event::LogStatus { recording: false, path: path.display().to_string(), rows: 0, error: Some(e) }),
                    }
                }
                Command::StopLog => stop_log(&s, &mut recorder, post, None),
                Command::SetPolling(c) => {
                    let (sched, period) = crate::polling::scheduler_for(&s.available_reads(), &c);
                    poller.set_scheduler(sched, period);
                    poller.cycle_s = None;
                    choice = c;
                    post_polling(&s, &choice, None);
                    last_polling_post = Instant::now();
                }
                _ => {}
            }
        }
        let mut snap = match poller.poll_once(&mut s) {
            Ok(snap) => snap,
            Err(LinkError::Port(e)) => {
                let why = format!("The lead stopped working (unplugged, or the adapter reset?): {e}. Plug it back in and press Connect.");
                stop_log(&s, &mut recorder, post, Some(&why));
                return Err(why);
            }
            Err(e) => {
                stop_log(&s, &mut recorder, post, Some(&e.to_string()));
                return Err(e.to_string());
            }
        };
        crate::wideband::merge(&mut snap, s.link.clock().now());
        if let Some(r) = &mut recorder {
            match r.row(&s, &snap) {
                Ok(true) => post(Event::LogStatus { recording: true, path: r.path.display().to_string(), rows: r.rows(), error: None }),
                Ok(false) => {}
                Err(e) => {
                    let path = r.path.display().to_string();
                    recorder = None;
                    post(Event::LogStatus { recording: false, path, rows: 0, error: Some(format!("The recording stopped: {e}")) });
                }
            }
        }
        if s.state == State::Lost {
            std::thread::sleep(Duration::from_millis(200)); // nothing answers: do not spin on timeouts
        }
        if last_polling_post.elapsed() >= Duration::from_secs(2) {
            last_polling_post = Instant::now();
            post_polling(&s, &choice, poller.cycle_s);
        }
        if last_post.elapsed() >= POST_EVERY {
            last_post = Instant::now();
            post(Event::Snapshot {
                snap,
                facts: facts(&s, started),
                family: s.family().map(|f| f.id.clone()).unwrap_or_default(),
                features: s.features(),
                frame: s.frame.as_ref().map(|f| hex_bytes(f)),
            });
        }
    }
    stop_log(&s, &mut recorder, post, None);
    Ok(())
}

fn stop_log(s: &Session, recorder: &mut Option<Recorder>, post: &Post, why: Option<&str>) {
    if let Some(mut r) = recorder.take() {
        if let Some(why) = why {
            r.event(s, why);
        }
        let path = r.path.display().to_string();
        let rows = r.stop(s);
        post(Event::LogStatus { recording: false, path, rows, error: None });
    }
}

/// One actuator test, start to finish; reads stop while it runs (the ECU does not answer them).
// the session, the runner, the test and the three ways to report it, each used apart
#[allow(clippy::too_many_arguments)]
fn run_test(
    s: &mut Session,
    runner: &mut TestRunner,
    id: &str,
    cylinders_cleared: bool,
    cancel: &AtomicBool,
    abort: &AtomicBool,
    recorder: &mut Option<Recorder>,
    post: &Post,
) {
    let Some(item) = s.family().and_then(|f| f.data.tests.items.iter().find(|t| t.id == id).cloned()) else { return };
    if cylinders_cleared {
        runner.confirm_cylinders_cleared();
    }
    abort.store(false, Ordering::Relaxed);
    let duration = item.duration_s.unwrap_or(0.0);
    post(Event::TestStarted { label: item.label.clone(), duration });
    if let Some(r) = recorder {
        r.event(s, &format!("test requested: {} (0x{:02X})", item.label, item.byte.0));
    }
    let mut last = Instant::now();
    // closing the program or disconnecting stops a running test too
    let stop_now = || abort.load(Ordering::Relaxed) || cancel.load(Ordering::Relaxed);
    let result = runner.run(s, id, &stop_now, &mut |elapsed, duration| {
        if last.elapsed() >= POST_EVERY {
            last = Instant::now();
            post(Event::TestProgress { elapsed, duration });
        }
    });
    abort.store(false, Ordering::Relaxed);
    if let Some(r) = recorder {
        r.event(s, &format!("test {}: {}; {}", result.outcome.code(), item.label, result.detail));
    }
    CYLINDERS_UNCLEARED.store(runner.cylinders_need_clearing, Ordering::Relaxed);
    post(Event::TestDone { label: item.label, result, cylinders_need_clearing: runner.cylinders_need_clearing });
}

fn wait_command(commands: &Receiver<Command>, cancel: &AtomicBool) -> Option<Command> {
    while !cancel.load(Ordering::Relaxed) {
        match commands.recv_timeout(Duration::from_millis(100)) {
            Ok(c) => return Some(c),
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return None,
        }
    }
    None
}

fn header(s: &Session) -> (String, String) {
    match (s.family(), s.variant()) {
        (_, Some(v)) => (v.label.clone(), s.family().unwrap().label().to_string()),
        (Some(f), None) => (f.label().to_string(), "Variant not known: readings every variant has".into()),
        _ => ("OpenIAW".into(), String::new()),
    }
}

/// The Identification screen's lines: label, value, and whether the value is a machine identifier (mono).
fn facts(s: &Session, started: Instant) -> Vec<(String, String, bool)> {
    let mut out = vec![("State".to_string(), s.state.words().to_string(), false)];
    let mut add = |l: &str, v: String, mono: bool| out.push((l.to_string(), v, mono));
    add("ID frame", s.frame.as_ref().map(|f| hex_bytes(f)).unwrap_or_else(|| "none received".into()), s.frame.is_some());
    if let Some(src) = s.id_source {
        add("Identified by", src.words().into(), false);
    }
    if let Some(f) = s.family() {
        add("Family", f.label().into(), false);
        add("Family file", format!("{} version {}", f.id, f.data.version), true);
    }
    match s.variant() {
        Some(v) => {
            add("ECU", v.label.clone(), false);
            if let Some(c) = &v.spec.codric {
                add("Part number", c.clone(), true);
            }
            add("Read table ends at", format!("0x{:02X}", v.max_read_cmd), true);
            add("Features", if v.features.is_empty() { "none".into() } else { v.features.join(", ") }, false);
            if let Some(n) = &v.spec.note {
                add("Note", n.clone(), false);
            }
            add(
                "Source",
                format!("{} ({})", v.spec.sourced.source.clone().unwrap_or_default(), v.spec.sourced.confidence.clone().unwrap_or_default()),
                false,
            );
        }
        None if s.family().is_some() => add("ECU", "not known: only the readings every variant has".into(), false),
        None => {}
    }
    if !s.rejected_frames.is_empty() {
        add("Rejected frames", s.rejected_frames.iter().map(|f| hex_bytes(f)).collect::<Vec<_>>().join(", "), true);
    }
    let l = &s.link;
    add("Line speed", l.baud.map(|b| format!("{b} baud")).unwrap_or_else(|| "--".into()), false);
    add(
        "Lead",
        match l.echo {
            Some(true) => "single K-line (echoes what it sends)".into(),
            Some(false) => "two-wire (no echo)".into(),
            None => "--".into(),
        },
        false,
    );
    add(
        "Exchanges",
        format!(
            "{} good, {} timeouts, {} echo errors, mean reply {}",
            l.stats.exchanges,
            l.stats.timeouts,
            l.stats.echo_errors,
            l.mean_latency_ms().map(|m| format!("{m:.1} ms")).unwrap_or_else(|| "--".into())
        ),
        false,
    );
    add(
        "16-bit reads",
        format!(
            "{} asked, {} re-read, {} settled at a byte boundary, {} given up",
            l.stats.word_reads, l.stats.word_retries, l.stats.word_resolved, l.stats.word_unsettled
        ),
        false,
    );
    let t = started.elapsed().as_secs();
    add("Connected for", format!("{}:{:02}", t / 60, t % 60), true);
    out
}
