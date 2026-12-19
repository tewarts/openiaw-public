//! Connect, identify, then read: the session decides which ECU it is talking to from what the ECU itself sends.
//!
//! States:
//! - Idle: port open, nothing started
//! - Listening: waiting for the key-on ID burst
//! - Probe: no burst: try ID-by-query on families that have it (P8: 0x30-0x35)
//! - Identified: valid frame, family and variant known
//! - ReadOnly: family known but not the variant, or a manual pick: reads only
//! - Unknown: nothing matched: no reads beyond a manual pick
//! - Lost: 3 consecutive failed reads; recovers on the next good one
//!
//! Actuator tests (a later milestone) will be allowed only in Identified. A wrong guess here is exactly how
//! IAW Scan 2 fires an Evo 2's overboost valve, so nothing is guessed.

use crate::families::{Families, Family, ReadSpec, Variant, identify};
use crate::idframe::frame_problem;
use crate::link::{FALLBACK_BAUD, Link, LinkError};
use indexmap::IndexMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

pub const LOST_AFTER: u32 = 3;
/// Good replies in a row that end the Lost state.
pub const RECOVER_AFTER: u32 = 3;
/// Bytes inside the burst arrive about 2 ms apart; the whole burst lasts about 18 ms.
const BYTE_GAP: Duration = Duration::from_millis(50);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Idle,
    Listening,
    Probe,
    Identified,
    ReadOnly,
    Unknown,
    Lost,
}

impl State {
    /// The name in recordings, as the former Python version writes it.
    pub fn code(self) -> &'static str {
        match self {
            State::Idle => "idle",
            State::Listening => "listening",
            State::Probe => "probe",
            State::Identified => "identified",
            State::ReadOnly => "read_only",
            State::Unknown => "unknown",
            State::Lost => "lost",
        }
    }

    pub fn words(self) -> &'static str {
        match self {
            State::Idle => "Not connected",
            State::Listening => "Listening for the ECU",
            State::Probe => "Asking the ECU for its identity",
            State::Identified => "Identified",
            State::ReadOnly => "Read only (ECU not fully identified)",
            State::Unknown => "ECU not identified",
            State::Lost => "Lost contact",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdSource {
    Burst,
    Query,
    Manual,
}

impl IdSource {
    /// The name in recordings, as the former Python version writes it.
    pub fn code(self) -> &'static str {
        match self {
            IdSource::Burst => "burst",
            IdSource::Query => "query",
            IdSource::Manual => "manual",
        }
    }

    pub fn words(self) -> &'static str {
        match self {
            IdSource::Burst => "key-on ID burst",
            IdSource::Query => "ID by query",
            IdSource::Manual => "picked by hand (Skip ISO)",
        }
    }
}

pub struct Session {
    pub link: Link,
    pub families: Arc<Families>,
    pub state: State,
    pub family_id: Option<String>,
    pub variant_index: Option<usize>,
    pub frame: Option<Vec<u8>>,
    pub id_source: Option<IdSource>,
    pub rejected_frames: Vec<Vec<u8>>,
    failures: u32,
    recovering: u32,
    resume_state: Option<State>,
}

impl Session {
    pub fn new(link: Link, families: Arc<Families>) -> Self {
        Session {
            link,
            families,
            state: State::Idle,
            family_id: None,
            variant_index: None,
            frame: None,
            id_source: None,
            rejected_frames: Vec::new(),
            failures: 0,
            recovering: 0,
            resume_state: None,
        }
    }

    pub fn family(&self) -> Option<&Family> {
        self.family_id.as_ref().and_then(|id| self.families.get(id))
    }

    pub fn variant(&self) -> Option<&Variant> {
        Some(&self.family()?.variants[self.variant_index?])
    }

    /// ID-burst speeds the families know, most likely first. The burst comes once per key-on, so a caller that
    /// misses it at one speed asks for the next key cycle and calls connect() with the next speed.
    pub fn id_bauds(&self) -> Vec<f64> {
        let mut out: Vec<f64> = Vec::new();
        for fam in self.families.values() {
            for b in [fam.data.id.baud, fam.data.id.fallback_baud].into_iter().flatten() {
                if !out.contains(&b) {
                    out.push(b);
                }
            }
        }
        out
    }

    /// Waits for 0x55 then five more bytes at `baud`. Returns the frame only if it passes the frame check.
    pub fn listen_for_id(
        &mut self,
        baud: f64,
        window_s: f64,
        cancel: Option<&AtomicBool>,
    ) -> Result<Option<Vec<u8>>, LinkError> {
        self.state = State::Listening;
        self.link.set_baud(baud, None)?;
        self.link.purge()?;
        let clock = self.link.clock().clone();
        let deadline = clock.now() + window_s;
        while clock.now() < deadline {
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                return Ok(None);
            }
            if self.link.read_byte(Duration::from_millis(50))? != Some(0x55) {
                continue;
            }
            let mut frame = vec![0x55u8];
            loop {
                while frame.len() < 6 {
                    match self.link.read_byte(BYTE_GAP)? {
                        Some(b) => frame.push(b),
                        None => break,
                    }
                }
                if frame.len() == 6 && frame_problem(&frame).is_none() {
                    return Ok(Some(frame));
                }
                // a short or bad frame is shown to the user; a later 0x55 inside it may start the real one (a
                // noise byte that looked like a sync byte just before the burst)
                self.rejected_frames.push(frame.clone());
                match frame.iter().skip(1).position(|&b| b == 0x55) {
                    Some(k) if frame.len() == 6 => frame.drain(..=k),
                    _ => break,
                };
            }
        }
        Ok(None)
    }

    /// Key off -> connect -> key on. Listens for the burst at one ID speed, then probes by query.
    pub fn connect(&mut self, window_s: f64, id_baud: Option<f64>, cancel: Option<&AtomicBool>) -> Result<State, LinkError> {
        let baud = id_baud.or_else(|| self.id_bauds().first().copied()).unwrap_or(5000.0);
        let mut frame = self.listen_for_id(baud, window_s, cancel)?;
        if frame.is_some() {
            self.id_source = Some(IdSource::Burst);
        }
        self.switch_to_runtime_baud()?;
        self.link.detect_echo()?;
        if frame.is_none() {
            self.state = State::Probe;
            frame = self.probe_by_query()?;
            if frame.is_some() {
                self.id_source = Some(IdSource::Query);
            }
        }
        Ok(self.adopt(frame))
    }

    fn switch_to_runtime_baud(&mut self) -> Result<(), LinkError> {
        let (baud, fallback) = self
            .families
            .values()
            .next()
            .map(|f| (f.data.link.baud, f.data.link.fallback_baud))
            .unwrap_or((7812.5, None));
        self.link.set_baud(baud, Some(fallback.unwrap_or(f64::from(FALLBACK_BAUD))))?;
        Ok(())
    }

    /// Only families that hold their ID in readable registers are probed. The early IAW has none: past its read
    /// table it returns code bytes, which the frame check then rejects.
    fn probe_by_query(&mut self) -> Result<Option<Vec<u8>>, LinkError> {
        let queries: Vec<(u8, u8)> =
            self.families.values().filter_map(|f| f.data.id.query.as_ref().map(|q| (q.iso[0].0, q.iso[1].0))).collect();
        'families: for (first, last) in queries {
            let mut frame = Vec::new();
            for c in first..=last {
                match self.link.exchange(c, true) {
                    Ok(b) => frame.push(b),
                    Err(e) if e.is_timeout() => continue 'families,
                    Err(e) => return Err(e),
                }
            }
            if frame_problem(&frame).is_none() {
                return Ok(Some(frame));
            }
            self.rejected_frames.push(frame);
        }
        Ok(None)
    }

    fn adopt(&mut self, frame: Option<Vec<u8>>) -> State {
        self.frame = frame;
        let Some(frame) = &self.frame else {
            self.state = State::Unknown;
            return self.state;
        };
        let (fam, variant) = identify(frame, &self.families);
        self.family_id = fam.map(|f| f.id.clone());
        self.variant_index = match (fam, variant) {
            (Some(f), Some(v)) => f.variants.iter().position(|x| std::ptr::eq(x, v)),
            _ => None,
        };
        self.state = match (fam, variant) {
            (None, _) => State::Unknown,
            (Some(_), None) => State::ReadOnly,
            (Some(_), Some(_)) => State::Identified,
        };
        self.apply_link_timing();
        self.state
    }

    /// The family file's timing for this family: the P8 can take up to a second to answer.
    fn apply_link_timing(&mut self) {
        if let Some(l) = self.family().map(|f| f.data.link.clone()) {
            self.link.set_timing(l.reply_timeout_ms, l.retries, l.gap_ms);
        }
    }

    /// The factory tester's SKIP ISO: connect with the engine running, pick the ECU by hand. Reads only.
    pub fn manual_pick(&mut self, family_id: &str, variant_index: Option<usize>) -> Result<State, LinkError> {
        if !self.families.contains_key(family_id) {
            return Err(LinkError::Port(format!("unknown family {family_id:?}")));
        }
        self.family_id = Some(family_id.to_string());
        self.variant_index = variant_index;
        self.id_source = Some(IdSource::Manual);
        if self.link.baud.is_none() {
            self.switch_to_runtime_baud()?;
        }
        // the lead is checked again: the ignition may have been off when it was first probed
        self.link.detect_echo()?;
        self.apply_link_timing();
        self.state = State::ReadOnly;
        Ok(self.state)
    }

    pub fn features(&self) -> Vec<String> {
        self.variant().map(|v| v.features.clone()).unwrap_or_default()
    }

    pub fn available_reads(&self) -> IndexMap<String, ReadSpec> {
        match (self.family(), self.variant()) {
            (None, _) => IndexMap::new(),
            // a hand-picked variant may be the wrong one: its extra registers could be code bytes on this ECU
            (Some(f), Some(_)) if self.id_source == Some(IdSource::Manual) => f.common_reads(),
            (Some(f), Some(v)) => f.reads_for(v),
            (Some(f), None) => f.common_reads(),
        }
    }

    /// (raw, value) for one read. Counts toward Lost on a timeout.
    pub fn read_spec(&mut self, spec: &ReadSpec) -> Result<(u32, f64), LinkError> {
        if matches!(self.state, State::Idle | State::Listening | State::Probe | State::Unknown) {
            return Err(LinkError::Port(format!("no identified ECU ({})", self.state.words())));
        }
        let cmds = spec.cmds();
        let result = if spec.bits == 16 {
            self.link.read_word(cmds[0], cmds[1])
        } else {
            self.link.exchange(cmds[0], true).map(u32::from)
        };
        let raw = match result {
            Ok(raw) => raw,
            Err(e @ LinkError::Timeout(_)) => {
                self.note_failure();
                return Err(e);
            }
            Err(e) => return Err(e), // WordUnsettled: the ECU answered, a missed reading, not a step toward Lost
        };
        self.note_success();
        let tables = &self.family().expect("state implies a family").tables;
        Ok((raw, spec.formula.evaluate(raw, tables)))
    }

    /// A raw register read (fault and counter registers), with the same Lost accounting.
    pub fn read_register(&mut self, reg: u8) -> Result<u8, LinkError> {
        match self.link.exchange(reg, true) {
            Ok(v) => {
                self.note_success();
                Ok(v)
            }
            Err(e) => {
                if e.is_timeout() {
                    self.note_failure();
                }
                Err(e)
            }
        }
    }

    fn note_failure(&mut self) {
        self.failures += 1;
        self.recovering = 0;
        if self.failures >= LOST_AFTER && self.state != State::Lost {
            self.resume_state = Some(self.state);
            self.state = State::Lost;
        }
    }

    fn note_success(&mut self) {
        self.failures = 0;
        if self.state == State::Lost {
            // one good byte could be noise or the key-on burst: several in a row bring the session back
            self.recovering += 1;
            if self.recovering >= RECOVER_AFTER {
                self.recovering = 0;
                self.state = self.resume_state.take().unwrap_or(State::ReadOnly);
            }
        }
    }
}
