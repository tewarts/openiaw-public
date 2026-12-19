//! The phase 2 bench gate (the former Python version's bench/gate.py): every early-IAW test on a bench ECU, an abort, a
//! read timeout and a pulled lead behaving as they do on the simulator, and the key-on ID burst on pin 8 checked
//! from a logic-analyser capture. Every test byte goes through the test runner and its interlock; Ctrl+C during a
//! test aborts it with 0xFF. The report (Markdown and JSON) is written to bench_reports/.

use crate::{flag, opt};
use iaw_core::actuator::{LINK_QUIET_S, Outcome, TestRunner};
use iaw_core::burst::{NOMINAL_BAUD, decode_file};
use iaw_core::families::{Families, builtin_families};
use iaw_core::idframe::{frame_problem, hex_bytes};
use iaw_core::link::{Link, LinkError, SystemClock, open_port};
use iaw_core::session::{IdSource, Session, State};
use iaw_sim::rom::{RomPort, RomShared, RomState};
use serde::Serialize;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const ID_WINDOW_S: f64 = 10.0;
const ABORT_AT_S: f64 = 1.5;
const PULL_AT_S: f64 = 1.0;
/// The ROM bit-bangs exactly 5000 baud; 2 % covers an analyser's sample grid.
const BURST_BAUD_TOLERANCE: f64 = 0.02;
/// Test time against the family file, on a real ECU.
const BENCH_DURATION_TOLERANCE_S: f64 = 0.5;
const EARLY_FAMILY: &str = "iaw-early-b380";
/// Harmless with the ECU in a car and the engine off.
const CAR_TESTS: [&str; 3] = ["fuel_pump", "vae", "overboost"];

/// Ctrl+C: abort the running test with 0xFF.
static CANCEL: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Serialize)]
pub struct Step {
    pub id: String,
    pub title: String,
    /// pass, fail, skip, todo
    pub status: String,
    pub detail: String,
    pub data: serde_json::Map<String, serde_json::Value>,
}

impl Step {
    fn new(id: &str, title: &str) -> Self {
        Step { id: id.into(), title: title.into(), status: "todo".into(), detail: String::new(), data: Default::default() }
    }
    fn set(&mut self, key: &str, v: impl Into<serde_json::Value>) {
        self.data.insert(key.into(), v.into());
    }
}

/// The person at the bench (or the simulator in their place). Each method returns once the instruction is done.
pub trait Operator {
    fn automatic(&self) -> bool {
        false
    }
    fn in_car(&self) -> bool {
        false
    }
    fn target(&self) -> &'static str {
        "bench ECU"
    }
    /// Before anything is sent; false stops the gate.
    fn prepare(&mut self) -> bool {
        true
    }
    fn say(&mut self, text: &str) {
        println!("{text}");
    }
    fn wait(&mut self, text: &str) {
        print!("{text} [Enter] ");
        let _ = std::io::stdout().flush();
        let mut s = String::new();
        let _ = std::io::stdin().read_line(&mut s);
    }
    /// Some(true / false) as answered; None when it could not be seen.
    fn confirm(&mut self, question: &str) -> Option<bool> {
        loop {
            print!("{question} [y = yes, n = no, s = not seen] ");
            let _ = std::io::stdout().flush();
            let mut s = String::new();
            if std::io::stdin().read_line(&mut s).unwrap_or(0) == 0 {
                return None;
            }
            match s.trim().to_lowercase().as_str() {
                "y" => return Some(true),
                "n" => return Some(false),
                "s" => return None,
                _ => {}
            }
        }
    }
    fn key_off(&mut self) {
        self.wait(&format!(
            "Switch the ignition OFF and wait 5 s. Then press Enter and switch it ON within {ID_WINDOW_S:.0} s"
        ));
    }
    fn key_on_soon(&mut self) {
        self.say("Listening: switch the ignition ON now.");
    }
    fn pull_lead(&mut self, during_test: bool) {
        if during_test {
            self.say(">>> PULL the 3-pin diagnostic plug NOW (not the USB lead) <<<");
        } else {
            self.wait("Pull the 3-pin diagnostic plug (not the USB lead), then press Enter");
        }
    }
    fn replug_lead(&mut self) {
        self.wait("Plug the 3-pin diagnostic plug back in, then press Enter");
    }
    /// Simulator only: ECU time lost to a slow PC so far.
    fn behind_s(&self) -> Option<f64> {
        None
    }
}

pub struct BenchOperator;
impl Operator for BenchOperator {}

/// The person at the car, with the ECU in place. Only the car-safe tests run.
pub struct CarOperator;
impl Operator for CarOperator {
    fn in_car(&self) -> bool {
        true
    }
    fn target(&self) -> &'static str {
        "car (ECU in place)"
    }
    fn prepare(&mut self) -> bool {
        self.say(
            "In-car gate: the ECU stays in the car and the engine stays off. It runs the fuel pump (30 s), the idle \
             valve and the overboost valve, an abort, a read timeout and a pulled lead. It never runs the injector \
             or ignition tests.",
        );
        for q in [
            "Is the engine off, in neutral with the handbrake on?",
            "Is the fuel system complete, with no leaks and no smell of fuel? (the pump will run)",
            "Is the battery charged (12 V or more), or on a charger?",
            "Is the lead in the 3-pin diagnostic socket, with 12 V on its OBD pin 16?",
        ] {
            if self.confirm(q) != Some(true) {
                self.say("Stopped before anything was sent. Fix that and run the gate again.");
                return false;
            }
        }
        true
    }
}

/// Drives the ROM simulator in place of a person: the ignition, the line cut, the pin 8 capture. It cannot see
/// the ECU's outputs, so every observation is "not seen" (the ROM tests check those).
pub struct SimulatorOperator {
    pub shared: RomShared,
    cut_until: Instant,
}

impl SimulatorOperator {
    pub fn new(shared: RomShared) -> Self {
        // the ECU runs on while the gate waits (a pulled lead, the link-quiet rule)
        iaw_sim::rom::keep_running(&shared, Arc::new(AtomicBool::new(false)));
        SimulatorOperator { shared, cut_until: Instant::now() }
    }
}

impl Operator for SimulatorOperator {
    fn automatic(&self) -> bool {
        true
    }
    fn target(&self) -> &'static str {
        "ROM simulator"
    }
    fn wait(&mut self, text: &str) {
        self.say(text);
    }
    fn confirm(&mut self, _q: &str) -> Option<bool> {
        None
    }
    fn key_off(&mut self) {
        self.shared.lock().unwrap().key_off();
        std::thread::sleep(Duration::from_secs(1));
    }
    fn key_on_soon(&mut self) {
        let shared = self.shared.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(500));
            shared.lock().unwrap().key_on();
        });
    }
    fn pull_lead(&mut self, during_test: bool) {
        // mid-test: longer than the runner's wait for the end of the test
        let secs = if during_test { 15.0 } else { 4.0 };
        self.cut_until = Instant::now() + Duration::from_secs_f64(secs);
        self.shared.lock().unwrap().cut_until = Some(self.cut_until);
        std::thread::sleep(Duration::from_millis(100));
    }
    fn replug_lead(&mut self) {
        let left = self.cut_until.saturating_duration_since(Instant::now());
        std::thread::sleep(left + Duration::from_millis(200));
    }
    fn behind_s(&self) -> Option<f64> {
        Some(self.shared.lock().unwrap().behind_s)
    }
}

pub struct BenchGate<'a> {
    open: Box<dyn FnMut() -> Result<Link, String> + 'a>,
    op: &'a mut dyn Operator,
    only_tests: Option<Vec<String>>,
    burst_capture: Box<dyn Fn() -> Option<PathBuf> + 'a>,
    families: Arc<Families>,
    pub steps: Vec<Step>,
    session: Option<Session>,
    runner: TestRunner,
    behind: f64,
}

fn battery(s: &mut Session) -> Result<(u32, f64), LinkError> {
    let spec = s.family().and_then(|f| f.data.reads.get("battery")).cloned().ok_or(LinkError::Port("no battery read".into()))?;
    s.read_spec(&spec)
}

impl<'a> BenchGate<'a> {
    pub fn new(
        open: Box<dyn FnMut() -> Result<Link, String> + 'a>,
        op: &'a mut dyn Operator,
        only_tests: Option<Vec<String>>,
        burst_capture: Box<dyn Fn() -> Option<PathBuf> + 'a>,
    ) -> Self {
        let all = builtin_families().expect("built-in family files");
        let families: Families = all.into_iter().filter(|(id, _)| id == EARLY_FAMILY).collect();
        BenchGate {
            open,
            op,
            only_tests,
            burst_capture,
            families: Arc::new(families),
            steps: Vec::new(),
            session: None,
            runner: TestRunner::default(),
            behind: 0.0,
        }
    }

    fn tolerance(&self, d: f64) -> f64 {
        // on the simulator the ECU can fall behind the wall clock on a busy PC
        if self.op.automatic() { 0.25 * d + 1.0 } else { BENCH_DURATION_TOLERANCE_S }
    }

    pub fn run(&mut self) -> &[Step] {
        if !self.op.prepare() {
            let mut s = Step::new("prepare", "Car prepared for the gate");
            s.status = "fail".into();
            s.detail = "the checks before the gate were not all answered yes; nothing was sent".into();
            self.steps.push(s);
            return &self.steps;
        }
        // Ctrl+C stops the whole gate: the test running gets its 0xFF, and nothing after it starts
        let stopped = || CANCEL.load(Ordering::SeqCst);
        if self.identify() {
            if !stopped() {
                self.every_test();
            }
            if !stopped() {
                self.abort();
            }
            if !stopped() {
                self.read_timeout();
            }
            if !stopped() {
                self.pulled_lead(); // last: a pulled USB lead ends the session
            }
        } else {
            for (id, title) in [("tests", "Every early test"), ("abort", "Abort"), ("timeout", "Read timeout"), ("pulled_lead", "Pulled lead mid-test")] {
                let mut s = Step::new(id, title);
                s.status = "skip".into();
                s.detail = "needs an identified ECU".into();
                self.steps.push(s);
            }
        }
        if !stopped() {
            self.burst();
        }
        if stopped() {
            let mut s = Step::new("stopped", "Stopped by Ctrl+C");
            s.status = "fail".into();
            s.detail = "the operator stopped the gate; the steps after this point did not run".into();
            self.steps.push(s);
        }
        self.session = None;
        &self.steps
    }

    fn add(&mut self, mut step: Step) {
        if let Some(behind) = self.op.behind_s() {
            let lost = behind - self.behind;
            self.behind = behind;
            step.set("simulator_behind_s", (lost * 100.0).round() / 100.0);
            if step.status == "fail" && lost > 0.5 {
                step.detail += &format!(
                    " (the simulator fell {lost:.1} s behind real time during this step: a slow PC, not the ECU; run it again)"
                );
            }
        }
        self.op.say(&format!("[{}] {}: {}", step.status.to_uppercase(), step.title, step.detail));
        self.steps.push(step);
    }

    /// One test through the runner; `at` seconds in, `action` runs once. Ctrl+C aborts it (0xFF).
    fn run_test(&mut self, test_id: &str, at: Option<f64>, action: &mut dyn FnMut(&mut dyn Operator, &AtomicBool)) -> iaw_core::actuator::TestResult {
        // CANCEL is never cleared: a Ctrl+C before this test means it is not started (the runner sends nothing)
        let local = AtomicBool::new(false);
        let mut fired = false;
        let op = &mut *self.op;
        let s = self.session.as_mut().expect("identified");
        let mut progress = |t: f64, _d: f64| {
            if let Some(at) = at
                && !fired
                && t >= at
            {
                fired = true;
                action(op, &local);
            }
        };
        let cancel = || CANCEL.load(Ordering::SeqCst) || local.load(Ordering::SeqCst);
        self.runner.run(s, test_id, &cancel, &mut progress)
    }

    fn identify(&mut self) -> bool {
        let mut step = Step::new("identify", "ECU identified from its own key-on ID frame");
        let link = match (self.open)() {
            Ok(l) => l,
            Err(e) => {
                step.status = "fail".into();
                step.detail = format!("cannot open the port: {e}");
                self.add(step);
                return false;
            }
        };
        let mut s = Session::new(link, self.families.clone());
        self.op.key_off();
        self.op.key_on_soon();
        let state = s.connect(ID_WINDOW_S, None, None).unwrap_or(State::Unknown);
        let frame = s.frame.as_deref().map(hex_bytes);
        let variant = s.variant().map(|v| v.label.clone());
        let lead = if s.link.echo == Some(true) { "K-line (echo)" } else { "two-wire (no echo)" };
        step.set("state", state.words());
        step.set("frame", frame.clone());
        step.set("variant", variant.clone());
        step.set("lead", lead);
        step.set("rejected", s.rejected_frames.iter().map(|f| hex_bytes(f)).collect::<Vec<_>>());
        let ok = state == State::Identified && s.id_source == Some(IdSource::Burst);
        if ok {
            step.status = "pass".into();
            step.detail = format!("{}: {} ({lead})", frame.unwrap_or_default(), variant.unwrap_or_default());
        } else {
            step.status = "fail".into();
            step.detail = match frame {
                None => format!("session {}; no valid ID frame at key-on", state.words()),
                Some(f) => format!("frame {f} is not a known early-IAW variant"),
            };
        }
        self.session = Some(s);
        self.add(step);
        ok
    }

    fn every_test(&mut self) {
        let s = self.session.as_mut().unwrap();
        let fam = s.family().unwrap().clone();
        let end_by = fam.data.tests.end_by.clone();
        let items: Vec<_> = fam
            .data
            .tests
            .items
            .iter()
            .filter(|t| t.kind.as_deref() != Some("clear_faults"))
            .filter(|t| self.only_tests.as_ref().is_none_or(|o| o.contains(&t.id)))
            .cloned()
            .collect();
        for item in items {
            let byte = format!("0x{:02X}", item.byte.0);
            let mut step = Step::new(&format!("test_{}", item.id), &format!("Test {byte} {}", item.label));
            if self.op.in_car() && !CAR_TESTS.contains(&item.id.as_str()) {
                step.status = "skip".into();
                step.detail = "not run in the car (fuel into the cylinders or sparks); the ROM simulator covers it".into();
                self.add(step);
                continue;
            }
            let s = self.session.as_mut().unwrap();
            let why = self.runner.refusal(s, &item.id);
            if why.as_deref().is_some_and(|w| w.contains("cylinders"))
                && (self.op.automatic()
                    || self.op.confirm("The injector test ran. Bench ECU with no engine: nothing to clear. Confirm and go on?") == Some(true))
            {
                self.runner.confirm_cylinders_cleared();
                step.set("cylinders", "confirmed cleared (bench ECU, no engine)");
            }
            let s = self.session.as_mut().unwrap();
            if let Some(why) = self.runner.refusal(s, &item.id)
                && (why.contains("disabled") || why.contains("needs"))
            {
                step.status = "skip".into();
                step.detail = why;
                self.add(step);
                continue;
            }
            let expected = item.duration_s.unwrap_or(0.0);
            self.op.say(&format!("Running {} ({expected} s)...", item.label));
            let res = self.run_test(&item.id, None, &mut |_, _| {});
            let tolerance = self.tolerance(expected);
            let seen = if res.outcome == Outcome::Completed {
                let what = if item.help.is_empty() { "the output".to_string() } else { item.help.clone() };
                self.op.confirm(&format!("Did you see {} work ({what})?", item.label.to_lowercase()))
            } else {
                None
            };
            let ran = res.run_s.unwrap_or(0.0);
            step.set("outcome", res.outcome.code());
            step.set("ended_by", res.ended_by);
            step.set("run_s", (ran * 100.0).round() / 100.0);
            step.set("expected_s", expected);
            step.set("new_faults", res.new_faults.clone());
            step.set("observed", seen);
            step.set("test_bytes", if res.stop_sent { format!("{byte}, FF") } else { byte.clone() });
            let mut problems = Vec::new();
            if res.outcome != Outcome::Completed {
                problems.push(format!("{}: {}", res.outcome.code(), res.detail));
            } else if end_by != "either" && res.ended_by != Some(end_by.as_str()) {
                problems.push(format!("ended by the {}, the family file says {end_by}", res.ended_by.unwrap_or("?")));
            }
            if res.outcome == Outcome::Completed && (ran - expected).abs() > tolerance {
                problems.push(format!("ran {ran:.2} s, the family file says {expected} s (±{tolerance:.1})"));
            }
            if seen == Some(false) {
                problems.push("the output was not seen working".into());
            }
            step.status = if problems.is_empty() { "pass" } else { "fail" }.into();
            step.detail = if problems.is_empty() {
                let mut d = format!("ran {ran:.2} s (family {expected} s), ended by the {}", res.ended_by.unwrap_or("?"));
                if !res.new_faults.is_empty() {
                    d += &format!("; faults set after it: {}", res.new_faults.join(", "));
                }
                d
            } else {
                problems.join("; ")
            };
            self.add(step);
        }
    }

    fn has_test(&self, id: &str) -> bool {
        self.session.as_ref().and_then(|s| s.family()).is_some_and(|f| f.data.tests.items.iter().any(|t| t.id == id))
    }

    fn abort(&mut self) {
        let mut step = Step::new("abort", &format!("Abort: fuel pump stopped with 0xFF after {ABORT_AT_S} s"));
        if !self.has_test("fuel_pump") {
            step.status = "skip".into();
            step.detail = "this ECU has no fuel pump test".into();
            return self.add(step);
        }
        let res = self.run_test("fuel_pump", Some(ABORT_AT_S), &mut |_, cancel| cancel.store(true, Ordering::SeqCst));
        let answers = battery(self.session.as_mut().unwrap()).is_ok();
        let seen = if res.outcome == Outcome::Aborted {
            self.op.confirm("Did the fuel pump relay switch off at once when the abort was sent?")
        } else {
            None
        };
        step.set("outcome", res.outcome.code());
        step.set("stop_sent", res.stop_sent);
        step.set("stopped", res.stopped);
        step.set("run_s", (res.run_s.unwrap_or(0.0) * 100.0).round() / 100.0);
        step.set("reads_answered_after", answers);
        step.set("observed", seen);
        let mut problems = Vec::new();
        if res.outcome != Outcome::Aborted {
            problems.push(format!("{}: {}", res.outcome.code(), res.detail));
        }
        if !(res.stop_sent && res.stopped) {
            problems.push("the ECU did not confirm the 0xFF stop".to_string());
        }
        if !answers {
            problems.push("no reply to a read after the abort".into());
        }
        if seen == Some(false) {
            problems.push("the pump was seen still running".into());
        }
        step.status = if problems.is_empty() { "pass" } else { "fail" }.into();
        step.detail = if problems.is_empty() { "0xFF sent and confirmed by the ECU; reads answered again".into() } else { problems.join("; ") };
        self.add(step);
    }

    fn read_timeout(&mut self) {
        let mut step = Step::new("timeout", "Read timeout with the lead pulled, then the link-quiet rule");
        self.op.pull_lead(false);
        let s = self.session.as_mut().unwrap();
        let timed_out = matches!(battery(s), Err(e) if e.is_timeout());
        let refusal = self.runner.refusal(s, "vae").unwrap_or_default();
        self.op.replug_lead();
        std::thread::sleep(Duration::from_secs_f64(LINK_QUIET_S + 0.5));
        let s = self.session.as_mut().unwrap();
        let back = battery(s).is_ok();
        let after = self.runner.refusal(s, "vae");
        step.set("timed_out", timed_out);
        step.set("refusal_while_pulled", refusal.clone());
        step.set("reads_back", back);
        step.set("refusal_after", after.clone());
        let mut problems = Vec::new();
        if !timed_out {
            problems.push("the read was answered with the lead pulled".to_string());
        }
        if !refusal.contains("timeout or bad echo") && !refusal.contains("no fresh") {
            problems.push(format!("tests were not refused right after the timeout ({})", if refusal.is_empty() { "allowed" } else { &refusal }));
        }
        if !back {
            problems.push("no reply after the lead was plugged back in".into());
        }
        if let Some(a) = &after {
            problems.push(format!("tests still refused {:.1} s later: {a}", LINK_QUIET_S + 0.5));
        }
        step.status = if problems.is_empty() { "pass" } else { "fail" }.into();
        step.detail = if problems.is_empty() {
            format!("read timed out, tests refused ({refusal}); after re-plugging reads answer and tests are allowed again")
        } else {
            problems.join("; ")
        };
        self.add(step);
    }

    fn pulled_lead(&mut self) {
        let mut step = Step::new("pulled_lead", &format!("Pulled lead {PULL_AT_S} s into the overboost test"));
        let refusal = if self.has_test("overboost") {
            self.runner.refusal(self.session.as_mut().unwrap(), "overboost")
        } else {
            Some("no overboost test".into())
        };
        if let Some(why) = refusal {
            step.status = "skip".into();
            step.detail = why;
            return self.add(step);
        }
        let started = Instant::now();
        let res = self.run_test("overboost", Some(PULL_AT_S), &mut |op, _| op.pull_lead(true));
        self.op.replug_lead();
        let duration = self
            .session
            .as_ref()
            .and_then(|s| s.family())
            .and_then(|f| f.data.tests.items.iter().find(|t| t.id == "overboost"))
            .and_then(|t| t.duration_s)
            .unwrap_or(5.0);
        let test_end = started + Duration::from_secs_f64(duration + 2.0);
        std::thread::sleep(test_end.saturating_duration_since(Instant::now()));
        let mut answers = false;
        if res.outcome != Outcome::PortLost {
            for _ in 0..3 {
                if battery(self.session.as_mut().unwrap()).is_ok() {
                    answers = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        }
        let seen = self.op.confirm("Did the boost valve stop clicking by itself about 5 s after the test started?");
        step.set("outcome", res.outcome.code());
        step.set("stop_sent", res.stop_sent);
        step.set("stopped", res.stopped);
        step.set("detail", res.detail.clone());
        step.set("reads_answered_after", answers);
        step.set("observed", seen);
        let mut problems = Vec::new();
        match res.outcome {
            Outcome::PortLost => problems.push("the USB side was pulled (the port went away); repeat pulling the 3-pin plug instead".to_string()),
            Outcome::Completed => problems.push("the test ran to its end: the lead was not pulled in time".into()),
            Outcome::Timeout => {}
            o => problems.push(format!("{}: {}", o.code(), res.detail)),
        }
        if res.stopped {
            problems.push("the stop was confirmed although the lead was out".into());
        }
        if res.outcome == Outcome::Timeout && !res.detail.contains("ignition off") {
            problems.push("the runner did not tell the user to switch the ignition off".into());
        }
        if res.outcome == Outcome::Timeout && !answers {
            problems.push("no reply after re-plugging: the ECU did not end the test by itself".into());
        }
        if seen == Some(false) {
            problems.push("the boost valve was seen still working".into());
        }
        step.status = if problems.is_empty() { "pass" } else { "fail" }.into();
        step.detail = if problems.is_empty() {
            "no end-of-test seen, 0xFF unconfirmed, the user told to switch the ignition off; after re-plugging the ECU \
             answers reads (it ended the test on its own timer)"
                .into()
        } else {
            problems.join("; ")
        };
        self.add(step);
    }

    fn burst(&mut self) {
        let mut step = Step::new("burst", "Pin 8 ID burst on the logic analyser");
        let path = (self.burst_capture)().filter(|p| p.is_file());
        let Some(path) = path else {
            let how = "scope pin 8 (through a divider: it idles at 12 V) at key-on, export the capture as CSV and run \
                       the gate with --burst-capture";
            if self.op.in_car() {
                step.status = "skip".into();
                step.detail = format!("no capture (optional in the car); to add one, {how}");
            } else {
                step.detail = how.into();
            }
            return self.add(step);
        };
        let cap = match decode_file(&path, 1) {
            Ok(c) => c,
            Err(e) => {
                step.status = "fail".into();
                step.detail = format!("could not read the capture: {e}");
                return self.add(step);
            }
        };
        let frame = cap.frame();
        let identified = self.session.as_ref().and_then(|s| s.frame.clone());
        step.set("file", path.display().to_string());
        step.set("baud", (cap.baud() * 10.0).round() / 10.0);
        step.set("bytes", hex_bytes(&cap.data));
        step.set("framing_errors", cap.framing_errors);
        step.set("notes", cap.notes.clone());
        let mut problems = Vec::new();
        if (cap.baud() - NOMINAL_BAUD).abs() > NOMINAL_BAUD * BURST_BAUD_TOLERANCE {
            problems.push(format!("{:.0} baud, not {NOMINAL_BAUD}", cap.baud()));
        }
        match &frame {
            None => problems.push("no 0x55 followed by five bytes".into()),
            Some(f) => {
                if let Some(p) = frame_problem(f) {
                    problems.push(format!("frame {} fails the frame check ({p})", hex_bytes(f)));
                } else if let Some(id) = &identified
                    && id != f
                {
                    problems.push(format!("frame {} differs from the one the tool read ({})", hex_bytes(f), hex_bytes(id)));
                }
            }
        }
        if cap.framing_errors > 0 {
            problems.push(format!("{} framing error(s)", cap.framing_errors));
        }
        step.status = if problems.is_empty() { "pass" } else { "fail" }.into();
        step.detail = if problems.is_empty() { cap.summary() } else { problems.join("; ") };
        self.add(step);
    }
}

pub fn verdict(steps: &[Step], op: &dyn Operator) -> String {
    if steps.iter().any(|s| s.status == "fail") {
        return "FAIL".into();
    }
    if op.automatic() {
        return "REHEARSAL PASSED (simulator: the gate itself needs the bench ECU)".into();
    }
    if steps.iter().any(|s| s.status == "todo") {
        return "INCOMPLETE".into();
    }
    if steps.iter().filter_map(|s| s.data.get("observed")).any(|o| o.is_null()) {
        return "PASSED, with outputs not seen (repeat those steps watching the outputs)".into();
    }
    "PASSED".into()
}

pub fn write_report(steps: &[Step], op: &dyn Operator, target: &str, out_dir: &Path) -> std::io::Result<PathBuf> {
    let now = chrono::Local::now();
    let stamp = now.format("%Y%m%d-%H%M%S").to_string();
    std::fs::create_dir_all(out_dir)?;
    let base = out_dir.join(format!("bench_gate_{stamp}"));
    let result = verdict(steps, op);
    let data = serde_json::json!({"when": stamp, "target": target, "runs_on": op.target(), "verdict": result, "steps": steps});
    std::fs::write(base.with_extension("json"), serde_json::to_string_pretty(&data).unwrap_or_default())?;
    let mut lines = vec![
        format!("# Bench gate, {}", now.format("%Y-%m-%d %H:%M")),
        String::new(),
        format!("Target: {target} ({}). Verdict: **{result}**", op.target()),
        String::new(),
        "| Step | Result | Detail |".into(),
        "| --- | --- | --- |".into(),
    ];
    for s in steps {
        lines.push(format!("| {} | {} | {} |", s.title, s.status.to_uppercase(), s.detail.replace('|', "/")));
    }
    let md = base.with_extension("md");
    std::fs::write(&md, lines.join("\n") + "\n")?;
    Ok(md)
}

pub fn main(args: &[String]) -> ExitCode {
    let car = flag(args, "--car");
    let port = opt(args, "--port");
    let rom = opt(args, "--rom");
    if port.is_some() == rom.is_some() {
        eprintln!("give --port NAME (a bench ECU or, with --car, a car) or --rom IMAGE (a rehearsal on the simulator)");
        return ExitCode::from(2);
    }
    if car && port.is_none() {
        eprintln!("--car needs --port");
        return ExitCode::from(2);
    }
    let tests = opt(args, "--tests").map(|t| t.split(',').map(str::to_string).collect());
    let out = PathBuf::from(opt(args, "--out").unwrap_or_else(|| "bench_reports".into()));
    let capture = opt(args, "--burst-capture").map(PathBuf::from);
    let _ = ctrlc::set_handler(|| CANCEL.store(true, Ordering::SeqCst));

    let (steps, verdict_text, report) = if rom.is_some() {
        let ecu = match crate::bridge::load_ecu(args) {
            Ok(e) => e,
            Err(e) => {
                eprintln!("{e}");
                return ExitCode::from(2);
            }
        };
        let mut st = RomState::new(ecu);
        st.capture_burst = true;
        let shared = st.shared();
        let tmp = std::env::temp_dir().join(format!("openiaw-pin8-{}.csv", std::process::id()));
        let mut op = SimulatorOperator::new(shared.clone());
        let target = Path::new(rom.as_deref().unwrap()).file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
        let s2 = shared.clone();
        let tmp2 = tmp.clone();
        let user_capture = capture.clone();
        let mut gate = BenchGate::new(
            Box::new(move || Ok(Link::new(Box::new(RomPort::real_time(s2.clone())), SystemClock::shared()))),
            &mut op,
            tests,
            Box::new(move || {
                if user_capture.is_some() {
                    return user_capture.clone();
                }
                let csv = shared.lock().unwrap().captured_csv()?;
                std::fs::write(&tmp2, csv).ok()?;
                Some(tmp2.clone())
            }),
        );
        let steps = gate.run().to_vec();
        drop(gate);
        let v = verdict(&steps, &op);
        let r = write_report(&steps, &op, &target, &out);
        let _ = std::fs::remove_file(&tmp);
        (steps, v, r)
    } else {
        let name = port.unwrap();
        let mut bench = BenchOperator;
        let mut in_car = CarOperator;
        let op: &mut dyn Operator = if car { &mut in_car } else { &mut bench };
        let n2 = name.clone();
        let cap2 = capture.clone();
        let mut gate = BenchGate::new(
            Box::new(move || open_port(&n2).map(|p| Link::new(p, SystemClock::shared())).map_err(|e| e.to_string())),
            op,
            tests,
            Box::new(move || cap2.clone()),
        );
        let steps = gate.run().to_vec();
        drop(gate);
        let op: &dyn Operator = if car { &in_car } else { &bench };
        let v = verdict(&steps, op);
        let r = write_report(&steps, op, &name, &out);
        (steps, v, r)
    };
    let written = match report {
        Ok(p) => {
            println!("\n{verdict_text}\nReport: {}", p.display());
            true
        }
        Err(e) => {
            eprintln!("\n{verdict_text}\nThe report could not be written: {e}");
            false
        }
    };
    // no report means no evidence: that is never a pass
    if !written || steps.iter().any(|s| s.status == "fail") { ExitCode::from(1) } else { ExitCode::SUCCESS }
}
