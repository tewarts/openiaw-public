//! The polling loop's one step, with no thread and no UI: the app's worker thread calls `poll_once` in a loop and
//! sends the snapshot to the window; the tests call it directly against the simulated ECU.
//!
//! A value with no valid reply for STALE_AFTER_S per refresh interval, or any value once the session is lost, is
//! stale and shown as --. Faults are read every FAULT_PERIOD_S and shown only once two reads agree.

use crate::faults::{Fault, FaultConfirmer, Registers, decode_faults, decode_status};
use crate::link::LinkError;
use crate::sanity::{self, Flag};
use crate::scheduler::ReadScheduler;
use crate::session::{Session, State};
use indexmap::IndexMap;
use std::collections::BTreeMap;

pub const STALE_AFTER_S: f64 = 1.5;
pub const FAULT_PERIOD_S: f64 = 1.0;
pub const COUNTER_PERIOD_S: f64 = 10.0;

#[derive(Debug, Clone)]
pub struct Reading {
    pub raw: u32,
    pub value: f64,
    pub at: f64,
    pub stale: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub time: f64,
    pub state: Option<State>,
    /// read name -> latest reading, in the family file's order
    pub values: IndexMap<String, Reading>,
    pub flags: BTreeMap<String, Flag>,
    pub faults: Vec<Fault>,
    pub status: Vec<String>,
    /// every fault view has had two matching reads
    pub faults_confirmed: bool,
    /// fault view -> confirmed registers (for the raw bytes on screen)
    pub fault_registers: Vec<(String, Registers)>,
    pub counters: BTreeMap<u8, u8>,
    pub exchanges: u64,
    pub timeouts: u64,
    pub mean_latency_ms: Option<f64>,
    /// seconds since the last timeout or bad echo (None: none yet)
    pub quiet_for_s: Option<f64>,
}

pub struct Poller {
    pub scheduler: ReadScheduler,
    /// how often the fault registers are read (FAULT_PERIOD_S; longer with the AFR tuning preset)
    pub fault_period_s: f64,
    /// the measured time of one cycle of the schedule's reads (a running average), for the polling choice's rates
    pub cycle_s: Option<f64>,
    values: IndexMap<String, (u32, f64, f64)>,
    confirmers: IndexMap<String, FaultConfirmer>,
    /// set from outside to end a cycle early (the user disconnected)
    pub stop: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// the last read of the active registers, unconfirmed: for the live status bits that share them
    live_active: Registers,
    counters: BTreeMap<u8, u8>,
    last_fault_t: f64,
    last_counter_t: f64,
}

impl Poller {
    pub fn new(session: &Session) -> Self {
        let reads = session.available_reads();
        let confirmers = session
            .family()
            .map(|f| {
                let masks = crate::faults::view_masks(&f.data.faults);
                f.data
                    .faults
                    .views
                    .keys()
                    .map(|v| {
                        let mask = masks.get(v).cloned().unwrap_or_default();
                        (v.clone(), FaultConfirmer::new(f.data.faults.confirm_reads, mask))
                    })
                    .collect()
            })
            .unwrap_or_default();
        Poller {
            scheduler: ReadScheduler::new(&reads),
            fault_period_s: FAULT_PERIOD_S,
            cycle_s: None,
            values: IndexMap::new(),
            confirmers,
            stop: None,
            live_active: Registers::new(),
            counters: BTreeMap::new(),
            last_fault_t: f64::NEG_INFINITY,
            last_counter_t: f64::NEG_INFINITY,
        }
    }

    /// A new schedule (a choice of reads): a read no longer polled has no value, rather than an old one.
    pub fn set_scheduler(&mut self, scheduler: ReadScheduler, fault_period_s: f64) {
        self.values.retain(|n, _| scheduler.polls(n));
        self.scheduler = scheduler;
        self.fault_period_s = fault_period_s;
    }

    /// One scheduler cycle, the fault registers when due, then a snapshot. Port errors (the lead pulled out) end
    /// the session and are returned; timeouts are absorbed into the Lost state.
    pub fn poll_once(&mut self, s: &mut Session) -> Result<Snapshot, LinkError> {
        let reads = s.available_reads();
        let clock = s.link.clock().clone();
        let t0 = clock.now();
        let mut batch = self.scheduler.next_batch();
        if s.state == State::Lost {
            // nothing is answering: one read a cycle finds out when it is back, without a long batch of timeouts
            batch.retain(|n| n == "rpm");
            batch.truncate(1);
        }
        let whole = batch.len();
        let mut answered = 0;
        for name in batch {
            if self.stop.as_ref().is_some_and(|s| s.load(std::sync::atomic::Ordering::Relaxed)) {
                break; // Disconnect: the port is let go of at once, not after the batch
            }
            let Some(spec) = reads.get(&name) else { continue };
            match s.read_spec(spec) {
                Ok((raw, value)) => {
                    self.values.insert(name, (raw, value, clock.now()));
                    answered += 1;
                }
                Err(LinkError::Port(e)) => return Err(LinkError::Port(e)),
                Err(_) => {}
            }
        }
        let now = clock.now();
        // only cycles the ECU answered in full: timeouts would make the link look slower than it is
        if whole > 0 && answered == whole {
            let took = now - t0;
            // the batch holds this cycle's medium and slow reads too: scale to an average cycle
            let cost: f64 = self.scheduler.exchanges_per_cycle();
            let this = self.scheduler.last_batch_exchanges();
            let average = if this > 0.0 { took * cost / this } else { took };
            self.cycle_s = Some(match self.cycle_s {
                None => average,
                Some(c) => c * 0.9 + average * 0.1,
            });
        }
        if now - self.last_fault_t >= self.fault_period_s {
            self.last_fault_t = now;
            self.read_faults(s, &reads)?;
        }
        let counters = s.family().and_then(|f| f.data.faults.counters.clone());
        if let Some(c) = counters {
            if s.state != State::Lost && now - self.last_counter_t >= COUNTER_PERIOD_S {
                self.last_counter_t = now;
                for reg in c.first.0..=c.last.0 {
                    match s.read_register(reg) {
                        Ok(v) => {
                            self.counters.insert(reg, v);
                        }
                        Err(LinkError::Port(e)) => return Err(LinkError::Port(e)),
                        Err(_) => break,
                    }
                }
            }
        }
        Ok(self.snapshot(s))
    }

    fn read_faults(&mut self, s: &mut Session, reads: &IndexMap<String, crate::families::ReadSpec>) -> Result<(), LinkError> {
        let Some(fam) = s.family() else { return Ok(()) };
        let supported: std::collections::HashSet<u8> = reads.values().flat_map(|r| r.cmds().iter().copied()).collect();
        let views: Vec<(String, Vec<u8>)> =
            fam.data.faults.views.iter().map(|(v, regs)| (v.clone(), regs.iter().map(|h| h.0).collect())).collect();
        for (view, regs) in views {
            let mut values = Registers::new();
            for reg in regs.into_iter().filter(|r| supported.contains(r)) {
                match s.read_register(reg) {
                    Ok(v) => {
                        values.insert(reg, v);
                    }
                    Err(LinkError::Port(e)) => return Err(LinkError::Port(e)),
                    Err(_) => return Ok(()),
                }
            }
            if !values.is_empty() {
                if view == "active" {
                    self.live_active = values.clone();
                }
                if let Some(c) = self.confirmers.get_mut(&view) {
                    c.offer(&values);
                }
            }
        }
        Ok(())
    }

    pub fn snapshot(&self, s: &Session) -> Snapshot {
        let now = s.link.clock().now();
        let lost = s.state == State::Lost;
        let mut values = IndexMap::new();
        let mut fresh = BTreeMap::new();
        for (name, &(raw, value, at)) in &self.values {
            let limit = STALE_AFTER_S * self.scheduler.every(name) as f64;
            let stale = lost || now - at > limit;
            if !stale {
                fresh.insert(name.clone(), (raw, value));
            }
            values.insert(name.clone(), Reading { raw, value, at, stale });
        }
        let mut snap = Snapshot {
            time: now,
            state: Some(s.state),
            values,
            counters: self.counters.clone(),
            exchanges: s.link.stats.exchanges,
            timeouts: s.link.stats.timeouts,
            mean_latency_ms: s.link.mean_latency_ms(),
            quiet_for_s: s.link.quiet_for_s(),
            ..Default::default()
        };
        let Some(fam) = s.family() else { return snap };
        let rpm = fresh.get("rpm").map(|&(_, v)| v);
        snap.flags = sanity::check(&fam.id, &fresh, rpm);
        let features = s.features();
        snap.fault_registers =
            self.confirmers.iter().filter_map(|(v, c)| c.confirmed.clone().map(|r| (v.clone(), r))).collect();
        // a lost link leaves the last faults on screen, but never as current and confirmed
        snap.faults_confirmed =
            !lost && !self.confirmers.is_empty() && self.confirmers.values().all(|c| c.confirmed.is_some());
        snap.faults = decode_faults(&fam.data.faults, &snap.fault_registers, &features);
        // status bits come from the live registers: the active fault view and any status read
        let mut live = Registers::new();
        if !lost {
            live.extend(&self.live_active);
        }
        for (name, r) in &fam.data.reads {
            if r.role.as_deref() == Some("status") {
                if let Some(&(raw, _)) = fresh.get(name) {
                    live.insert(r.cmds()[0], raw as u8);
                }
            }
        }
        snap.status = decode_status(&fam.data.faults, &live, &features);
        snap
    }
}
