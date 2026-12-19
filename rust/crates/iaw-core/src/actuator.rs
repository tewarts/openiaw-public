//! The actuator test runner: the only code in the program that may put a byte with bit 7 on the wire.
//!
//! A test byte makes an IAW ECU drive real hardware (fuel pump, injectors, coil, valves), so every test goes
//! through one sequence (the same as the former Python version's comms/test_runner.py):
//!
//! 1. Interlock. Refused, with nothing sent, unless:
//!    - the session is IDENTIFIED from the ECU's own ID frame;
//!    - the test exists and is enabled for this variant;
//!    - the cylinders were confirmed cleared after an injector test, before any ignition test;
//!    - the link has had no timeout or bad echo for LINK_QUIET_S;
//!    - 5 reads in a row return 0 rpm;
//!    - on families with a "stopped" status bit (P8: 0x15 bit 2, synchronised), that bit is clear;
//!    - the battery reads at least MIN_BATTERY_V.
//!
//!    Then the fault registers are read until two reads agree. If they cannot be read, the test is refused.
//! 2. Unlock where the family needs it (P8: 0xAA). Its echo is accepted or not, and recorded; any other reply
//!    stops the test.
//! 3. Send the test byte once, never retried (a repeat could start a second test), and expect the ECU's echo.
//! 4. Wait for the end of the test. Early IAW: the ECU sends 0xFF. P8 ("either"): the ECU's 0xFF is taken if it
//!    comes; once the test's time is up the runner sends 0xFF itself, as the factory tester's "AA nn FF" does.
//! 5. Every way out that may leave a test running (abort, timeout, missing or wrong echo, a port error) sends 0xFF.
//!
//! After a test the ECU confirmed as stopped, the faults are read again the same way and any new fault is
//! reported. Clearing faults (P8 0x86) also reports which confirmed and stored faults it removed.
//!
//! A `TestPermit` is the only key to `Link::send_test_byte`, and only this module can make one.

use crate::faults::{Registers, decode_faults};
use crate::families::{Family, TestItem};
use crate::link::{Link, LinkError};
use crate::session::{Session, State};
use std::collections::BTreeSet;
use std::time::Duration;

pub const INTERLOCK_READS: usize = 5;
pub const STOP_TRIES: usize = 3;
pub const DONE_MARGIN_S: f64 = 2.0;
pub const DONE_FACTOR: f64 = 1.25;
/// "either" families: how long past the test time to wait for the ECU's own 0xFF
pub const END_GRACE_S: f64 = 1.0;
pub const MIN_BATTERY_V: f64 = 11.0;
/// no timeout or bad echo on a read for this long before a test
pub const LINK_QUIET_S: f64 = 3.0;
/// fault snapshot: up to this many reads until two in a row agree
pub const FAULT_READ_ROUNDS: usize = 3;
pub const STOP_BYTE: u8 = 0xFF;

/// Lets `Link::send_test_byte` send the unlock byte, one test byte and 0xFF, until the runner drops it.
pub struct TestPermit {
    test_byte: u8,
    unlock: Option<u8>,
    _private: (),
}

impl TestPermit {
    fn new(test_byte: u8, unlock: Option<u8>) -> Self {
        TestPermit { test_byte, unlock, _private: () }
    }

    pub fn allows(&self, cmd: u8) -> bool {
        cmd == self.test_byte || cmd == STOP_BYTE || self.unlock == Some(cmd)
    }
}

impl Link {
    /// The only way a bit-7 byte reaches the ECU. Sends once, no retries: a repeated test byte could start a
    /// second test. Returns the ECU's reply (its echo of the test byte, or 0xFF); Timeout if none comes.
    pub fn send_test_byte(&mut self, cmd: u8, permit: &TestPermit) -> Result<u8, LinkError> {
        if !permit.allows(cmd) {
            return Err(LinkError::Port(format!("0x{cmd:02X}: no test permit for this byte")));
        }
        if cmd < 0x80 {
            return Err(LinkError::Port(format!("0x{cmd:02X} is not a test byte")));
        }
        let Some(echo) = self.echo else {
            return Err(LinkError::Port("detect_echo() must run before the first exchange".into()));
        };
        self.purge()?;
        self.write_raw(&[cmd])?;
        if echo && self.read_byte(self.reply_timeout)? != Some(cmd) {
            self.stats.echo_errors += 1;
            self.last_trouble_at = Some(self.clock().now());
            return Err(LinkError::Timeout(format!("the lead did not echo test byte 0x{cmd:02X}")));
        }
        match self.read_byte(self.reply_timeout)? {
            // not counted as link trouble: a P8 may not echo its 0xAA unlock
            None => {
                self.stats.timeouts += 1;
                Err(LinkError::Timeout(format!("no reply to test byte 0x{cmd:02X}")))
            }
            Some(b) => Ok(b),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Completed,
    Aborted,
    Refused,
    NoEcho,
    Timeout,
    PortLost,
}

impl Outcome {
    /// The name in recordings, as the former Python version writes it.
    pub fn code(self) -> &'static str {
        match self {
            Outcome::Completed => "completed",
            Outcome::Aborted => "aborted",
            Outcome::Refused => "refused",
            Outcome::NoEcho => "no_echo",
            Outcome::Timeout => "timeout",
            Outcome::PortLost => "port_lost",
        }
    }

    pub fn words(self) -> &'static str {
        match self {
            Outcome::Completed => "finished",
            Outcome::Aborted => "aborted",
            Outcome::Refused => "not sent",
            Outcome::NoEcho => "not confirmed by the ECU",
            Outcome::Timeout => "did not end in time",
            Outcome::PortLost => "interrupted: the serial port was lost",
        }
    }
}

#[derive(Debug, Clone)]
pub struct TestResult {
    pub test_id: String,
    pub outcome: Outcome,
    pub detail: String,
    pub byte: Option<u8>,
    pub duration_s: f64,
    /// from the test byte's echo to the end of the test (what the ECU times)
    pub run_s: Option<f64>,
    /// the unlock or the test byte went out: before that, nothing can be running
    pub sent: bool,
    /// the runner sent 0xFF
    pub stop_sent: bool,
    /// the ECU confirmed with 0xFF (its own end of test, or the reply to ours)
    pub stopped: bool,
    /// "ecu" or "tester" for a completed test
    pub ended_by: Option<&'static str>,
    pub unlock_echo: Option<bool>,
    pub faults_before: Registers,
    pub faults_after: Registers,
    /// "Name (view)" set after the test, not before
    pub new_faults: Vec<String>,
    pub faults_now: Vec<String>,
    /// fault clear: confirmed or stored faults no longer set, and those still set
    pub cleared: Vec<String>,
    pub remaining: Vec<String>,
}

impl TestResult {
    fn new(test_id: &str, outcome: Outcome, detail: impl Into<String>) -> Self {
        TestResult {
            test_id: test_id.into(),
            outcome,
            detail: detail.into(),
            byte: None,
            duration_s: 0.0,
            run_s: None,
            sent: false,
            stop_sent: false,
            stopped: false,
            ended_by: None,
            unlock_echo: None,
            faults_before: Registers::new(),
            faults_after: Registers::new(),
            new_faults: Vec::new(),
            faults_now: Vec::new(),
            cleared: Vec::new(),
            remaining: Vec::new(),
        }
    }

    pub fn ok(&self) -> bool {
        self.outcome == Outcome::Completed
    }

    /// The test may still be running: something was sent and the ECU never confirmed the stop.
    pub fn may_still_run(&self) -> bool {
        self.sent && !matches!(self.outcome, Outcome::Completed | Outcome::Refused) && !self.stopped
    }
}

/// The unlock byte, if the family needs one; Err for one this program does not implement.
pub fn unlock_byte(family: &Family) -> Result<Option<u8>, String> {
    match family.data.tests.unlock.as_deref() {
        None => Ok(None),
        Some("0xAA") => Ok(Some(0xAA)),
        Some(other) => Err(format!("the {} test unlock {other} is not implemented", family.label())),
    }
}

pub fn tests_supported(family: &Family) -> bool {
    unlock_byte(family).is_ok()
}

/// The tests a session's variant offers (enabled and with every feature they need).
pub fn offered(session: &Session) -> Vec<TestItem> {
    let (Some(fam), Some(var)) = (session.family(), session.variant()) else { return Vec::new() };
    fam.data
        .tests
        .items
        .iter()
        .filter(|t| t.enabled && t.requires.iter().all(|r| var.features.contains(r)))
        .cloned()
        .collect()
}

#[derive(Default)]
pub struct TestRunner {
    pub cylinders_need_clearing: bool,
}

impl TestRunner {
    pub fn confirm_cylinders_cleared(&mut self) {
        self.cylinders_need_clearing = false;
    }

    fn find(s: &Session, test_id: &str) -> Option<TestItem> {
        s.family()?.data.tests.items.iter().find(|t| t.id == test_id).cloned()
    }

    /// Why a test may not run now (None if it may). Sends only read commands.
    pub fn refusal(&self, s: &mut Session, test_id: &str) -> Option<String> {
        if s.state != State::Identified {
            return Some(format!("the ECU is not positively identified ({}); tests stay off", s.state.words()));
        }
        let fam = s.family()?.clone();
        if let Err(e) = unlock_byte(&fam) {
            return Some(e);
        }
        let Some(item) = Self::find(s, test_id) else {
            return Some(format!("no test '{test_id}' for {}", fam.label()));
        };
        if !item.enabled {
            return Some(format!("'{}' is disabled: {}", item.label, item.note.as_deref().unwrap_or("not verified")));
        }
        let features = s.features();
        let missing: Vec<&String> = item.requires.iter().filter(|r| !features.contains(r)).collect();
        if !missing.is_empty() {
            let var = s.variant().map(|v| v.label.clone()).unwrap_or_default();
            return Some(format!(
                "'{}' needs {}, which {var} does not have",
                item.label,
                missing.iter().map(|m| m.as_str()).collect::<Vec<_>>().join(", ")
            ));
        }
        if item.duration_s.is_none() {
            return Some(format!("'{}' has no test time in the family file", item.label));
        }
        if item.id.starts_with("ignition") && self.cylinders_need_clearing {
            return Some("fuel may be in the cylinders after the injector test: confirm they are cleared first".into());
        }
        if let Some(quiet) = s.link.quiet_for_s()
            && quiet < LINK_QUIET_S
        {
            return Some(format!(
                "the link had a timeout or bad echo {quiet:.1} s ago; tests need {LINK_QUIET_S:.0} s without one (check the lead and try again)"
            ));
        }
        let reads = s.available_reads();
        let Some(rpm_spec) = reads.get("rpm").cloned() else {
            return Some("this ECU has no engine-speed read; the engine must be seen stopped".into());
        };
        for _ in 0..INTERLOCK_READS {
            match s.read_spec(&rpm_spec) {
                Err(e) => return Some(format!("no fresh engine-speed reading ({e}); the engine must be seen stopped")),
                Ok((raw, rpm)) if raw != 0 => {
                    return Some(format!("engine turning ({rpm:.0} rpm); tests run with the engine stopped only"));
                }
                Ok(_) => {}
            }
        }
        if let Some(stopped) = &fam.data.tests.stopped_status {
            let Some(spec) = reads.get(&stopped.read).cloned() else {
                return Some(format!("no {} read on this ECU; the engine must be seen stopped", stopped.read));
            };
            match s.read_spec(&spec) {
                Err(e) => return Some(format!("no fresh status reading ({e}); the engine must be seen stopped")),
                Ok((raw, _)) if raw >> stopped.bit & 1 == 1 => {
                    return Some(format!("the ECU reports {}; tests run with the engine stopped only", stopped.label));
                }
                Ok(_) => {}
            }
        }
        let Some(batt_spec) = reads.get("battery").cloned() else {
            return Some("this ECU has no battery read".into());
        };
        match s.read_spec(&batt_spec) {
            Err(e) => Some(format!("no fresh battery reading ({e})")),
            Ok((_, volts)) if volts < MIN_BATTERY_V => Some(format!(
                "battery at {volts:.1} V; tests need at least {MIN_BATTERY_V:.0} V (charge it or fit a charger)"
            )),
            Ok(_) => None,
        }
    }

    /// Runs one test. `cancel` is polled about every 0.1 s while the test runs; `progress` gets (elapsed, duration).
    pub fn run(
        &mut self,
        s: &mut Session,
        test_id: &str,
        cancel: &dyn Fn() -> bool,
        progress: &mut dyn FnMut(f64, f64),
    ) -> TestResult {
        if let Some(why) = self.refusal(s, test_id) {
            return TestResult::new(test_id, Outcome::Refused, why);
        }
        let fam = s.family().expect("refusal checks the family").clone();
        let item = Self::find(s, test_id).expect("refusal checks the test");
        let byte = item.byte.0;
        let unlock = unlock_byte(&fam).expect("refusal checks the unlock");
        let either = fam.data.tests.end_by == "either";
        let duration = item.duration_s.expect("refusal checks the time");
        let is_clear = item.kind.as_deref() == Some("clear_faults");
        let permit = TestPermit::new(byte, unlock);
        let mut result = TestResult::new(test_id, Outcome::Completed, "");
        result.byte = Some(byte);
        let clock = s.link.clock().clone();
        let t0 = clock.now();
        let mut sent = false;
        let mut t_run: Option<f64> = None;

        let body = (|| -> Result<(), LinkError> {
            match self.fault_snapshot(s) {
                Ok(regs) => result.faults_before = regs,
                Err(e) => {
                    result.outcome = Outcome::Refused;
                    result.detail = format!("could not read the faults before the test ({e}); nothing sent");
                    return Ok(());
                }
            }
            if cancel() {
                result.outcome = Outcome::Aborted;
                result.detail = "stopped by the user before anything was sent".into();
                return Ok(());
            }
            if let Some(u) = unlock {
                sent = true; // an unlock may already arm the ECU: every way out from here sends 0xFF
                match s.link.send_test_byte(u, &permit) {
                    Ok(reply) => {
                        result.unlock_echo = Some(true);
                        if reply != u {
                            stop(s, &permit, &mut result, Outcome::NoEcho, format!("ECU answered 0x{reply:02X} to the unlock 0x{u:02X}"));
                            return Ok(());
                        }
                    }
                    Err(LinkError::Timeout(_)) => result.unlock_echo = Some(false), // accepted, recorded
                    Err(e) => return Err(e),
                }
            }
            if cancel() {
                if sent {
                    stop(s, &permit, &mut result, Outcome::Aborted, "stopped by the user after the unlock".into());
                } else {
                    result.outcome = Outcome::Aborted;
                    result.detail = "stopped by the user before anything was sent".into();
                }
                return Ok(());
            }
            sent = true;
            match s.link.send_test_byte(byte, &permit) {
                Err(LinkError::Timeout(e)) => {
                    stop(s, &permit, &mut result, Outcome::NoEcho, format!("no echo of 0x{byte:02X} ({e})"));
                    return Ok(());
                }
                Err(e) => return Err(e),
                Ok(reply) if reply != byte => {
                    stop(s, &permit, &mut result, Outcome::NoEcho, format!("ECU answered 0x{reply:02X}, not the echo of 0x{byte:02X}"));
                    return Ok(());
                }
                Ok(_) => {}
            }
            let start = clock.now();
            t_run = Some(start);
            let deadline = start + duration * DONE_FACTOR + DONE_MARGIN_S;
            let tester_end = either.then_some(start + duration + END_GRACE_S);
            loop {
                let elapsed = clock.now() - start;
                if cancel() {
                    stop(s, &permit, &mut result, Outcome::Aborted, format!("stopped by the user after {elapsed:.1} s"));
                    return Ok(());
                }
                if let Some(end) = tester_end
                    && clock.now() >= end
                {
                    stop(s, &permit, &mut result, Outcome::Completed, "ended by the tester's 0xFF after the test time".into());
                    if result.stopped {
                        result.ended_by = Some("tester");
                    } else {
                        result.outcome = Outcome::Timeout;
                    }
                    return Ok(());
                }
                if clock.now() >= deadline {
                    stop(s, &permit, &mut result, Outcome::Timeout, format!("no end-of-test 0xFF within {:.0} s", deadline - start));
                    return Ok(());
                }
                let b = s.link.read_byte(Duration::from_millis(100))?;
                progress((clock.now() - start).min(duration), duration);
                match b {
                    Some(STOP_BYTE) => {
                        result.run_s = Some(clock.now() - start);
                        result.stopped = true;
                        result.ended_by = Some("ecu");
                        result.detail = "the ECU ended the test".into();
                        return Ok(());
                    }
                    Some(other) => {
                        stop(s, &permit, &mut result, Outcome::NoEcho, format!("unexpected byte 0x{other:02X} during the test"));
                        return Ok(());
                    }
                    None => {}
                }
            }
        })();
        if let Err(e) = body {
            // the port went away, or another link failure mid-test: the stop still goes out if anything was sent
            if sent {
                stop(s, &permit, &mut result, Outcome::PortLost, format!("serial port error: {e}"));
            } else {
                result.outcome = Outcome::PortLost;
                result.detail = format!("serial port error: {e}");
            }
        }
        // the permit is given up here: nothing after this line can send a test byte (it is a marker, with no Drop)
        #[allow(clippy::drop_non_drop)]
        drop(permit);
        result.sent = sent;
        result.duration_s = clock.now() - t0;
        if result.run_s.is_none()
            && let Some(t) = t_run
        {
            result.run_s = Some(clock.now() - t);
        }
        // the test byte went out: even with no clean echo the injectors may have run
        if item.id.starts_with("injector") && sent {
            self.cylinders_need_clearing = true;
        }
        if !result.faults_before.is_empty() && result.stopped {
            self.report_faults(s, &fam, &mut result, is_clear);
        }
        result
    }

    /// Every fault-view register this ECU answers (active; on the P8 also confirmed and stored).
    fn fault_registers(s: &Session) -> Vec<u8> {
        let supported: BTreeSet<u8> = s.available_reads().values().flat_map(|r| r.cmds().to_vec()).collect();
        let Some(fam) = s.family() else { return Vec::new() };
        fam.data.faults.views.values().flatten().map(|h| h.0).filter(|r| supported.contains(r)).collect()
    }

    /// Reads the fault registers until two reads in a row agree (the factory tester's confirmation), at most
    /// FAULT_READ_ROUNDS times; returns the last read if they never do.
    fn fault_snapshot(&self, s: &mut Session) -> Result<Registers, LinkError> {
        let regs = Self::fault_registers(s);
        let mut last: Option<Registers> = None;
        for _ in 0..FAULT_READ_ROUNDS {
            let mut now = Registers::new();
            for &r in &regs {
                now.insert(r, s.link.exchange(r, true)?);
            }
            if last.as_ref() == Some(&now) {
                return Ok(now);
            }
            last = Some(now);
        }
        Ok(last.unwrap_or_default())
    }

    fn named(fam: &Family, features: &[String], regs: &Registers, views: Option<&[&str]>) -> BTreeSet<String> {
        let cfg = &fam.data.faults;
        let by_view: Vec<(String, Registers)> = cfg
            .views
            .iter()
            .filter(|(v, _)| views.is_none_or(|vs| vs.contains(&v.as_str())))
            .map(|(v, rs)| (v.clone(), rs.iter().filter_map(|h| regs.get(&h.0).map(|x| (h.0, *x))).collect()))
            .collect();
        decode_faults(cfg, &by_view, features).into_iter().map(|f| format!("{} ({})", f.name, f.view)).collect()
    }

    fn report_faults(&self, s: &mut Session, fam: &Family, result: &mut TestResult, is_clear: bool) {
        match self.fault_snapshot(s) {
            Ok(regs) => result.faults_after = regs,
            Err(e) => {
                result.detail.push_str(&format!("; the faults could not be re-read after the test ({e})"));
                return;
            }
        }
        let features = s.features();
        let before = Self::named(fam, &features, &result.faults_before, None);
        let after = Self::named(fam, &features, &result.faults_after, None);
        result.faults_now = after.iter().cloned().collect();
        result.new_faults = after.difference(&before).cloned().collect();
        if is_clear {
            let stored: &[&str] = &["confirmed", "stored"];
            let was = Self::named(fam, &features, &result.faults_before, Some(stored));
            let now = Self::named(fam, &features, &result.faults_after, Some(stored));
            result.cleared = was.difference(&now).cloned().collect();
            result.remaining = now.iter().cloned().collect();
            if result.ok() {
                if was.is_empty() {
                    result.detail.push_str("; no stored faults before the clear");
                } else if !now.is_empty() {
                    result.detail.push_str(&format!(
                        "; {} cleared, {} still stored (fault still present?)",
                        result.cleared.len(),
                        now.len()
                    ));
                } else {
                    result.detail.push_str(&format!("; all {} stored faults cleared", was.len()));
                }
            }
        } else if !result.new_faults.is_empty() {
            result.detail.push_str(&format!("; new faults after the test: {}", result.new_faults.join(", ")));
        }
    }
}

/// Sends 0xFF until the ECU confirms with 0xFF (at most STOP_TRIES times).
fn stop(s: &mut Session, permit: &TestPermit, result: &mut TestResult, outcome: Outcome, detail: String) {
    result.outcome = outcome;
    result.detail = detail;
    for _ in 0..STOP_TRIES {
        result.stop_sent = true;
        if let Ok(STOP_BYTE) = s.link.send_test_byte(STOP_BYTE, permit) {
            result.stopped = true;
            break;
        }
    }
    if !result.stopped {
        result.detail.push_str("; the ECU did not confirm the stop: switch the ignition off");
    }
}
