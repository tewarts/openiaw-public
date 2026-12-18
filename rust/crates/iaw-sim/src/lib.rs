//! A simulated Delta ECU behind the iaw-core `Port` trait: the link, session and poller talk to it exactly as to
//! a car.
//!
//! It speaks the real protocol: the key-on ID burst at 5000 baud (early IAW) or the ID by query (P8 Evo 2, no
//! burst), one reply byte per read command up to the variant's read limit, no reply to 0x00 or past the table.
//! Actuator tests run as the ROMs run them: the test byte is echoed, the test runs for its time and ends with the
//! ECU's 0xFF, or at once on a 0xFF from the tester; reads get no reply while a test runs; the P8 wants 0xAA first.
//!
//! Raw bytes come from the factory reference tables (`data/reference_tables.json`, built from the
//! golden vectors), never from the decoder run backwards. Faults come from the same raw limits the 16v ROM uses
//! plus faults injected by name; on the early IAW a fault stays set until key-off, as on the ROM; on the P8 a
//! fault held 2 s is confirmed and stored, with a counter.

mod bench;
pub mod kwp;
pub mod rom;

pub use bench::{BenchModel, DEFAULT_DRIVE_CYCLE, parse_drive_cycle};

use iaw_core::families::{Family, Variant};
use iaw_core::link::{Clock, Port};
use iaw_core::sanity::raw_limits;
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const REFERENCE_TABLES: &str = include_str!("../data/reference_tables.json");
/// What the 16v ROM measured in the ROM simulator.
pub const REPLY_DELAY_S: f64 = 0.004;
/// P8: a fault held this long is confirmed and stored.
pub const CONFIRM_AFTER_S: f64 = 2.0;
/// Reads with no factory table: their rest value.
const FIXED_RAW: [(&str, u32); 4] = [("co_trim", 170), ("lambda_correction", 128), ("lambda_factor", 8000), ("trimram", 128)];

#[derive(Deserialize)]
struct TableFile {
    families: HashMap<String, HashMap<String, TableSpec>>,
}

#[derive(Deserialize)]
struct TableSpec {
    bits: u32,
    samples: Vec<(i64, f64)>,
}

/// Physical value -> raw from the factory samples.
struct ReferenceTable {
    bits: u32,
    samples: Vec<(i64, f64)>,
    /// reciprocal channels (rpm): raw x value is constant
    k: Option<f64>,
}

impl ReferenceTable {
    fn new(spec: TableSpec) -> Self {
        let valid: Vec<_> = spec.samples.iter().filter(|(_, v)| *v > 0.0).collect();
        let products: Vec<f64> = valid.iter().map(|(r, v)| *r as f64 * v).collect();
        let (lo, hi) = products.iter().fold((f64::MAX, f64::MIN), |(a, b), &p| (a.min(p), b.max(p)));
        let reciprocal = !products.is_empty() && hi - lo < 0.01 * hi;
        // the factory output is truncated to whole units, so the half unit takes out the bias
        let k = reciprocal.then(|| valid.iter().map(|(r, v)| *r as f64 * (v + 0.5)).sum::<f64>() / valid.len() as f64);
        ReferenceTable { bits: spec.bits, samples: spec.samples, k }
    }

    fn raw(&self, value: f64) -> u32 {
        let top = (1u64 << self.bits) as f64 - 1.0;
        if let Some(k) = self.k {
            return if value <= 0.0 { 0 } else { (k / value).round().min(top) as u32 };
        }
        if self.samples.len() == 256 && self.bits == 8 {
            let best = self
                .samples
                .iter()
                // a clamped end of the table repeats one value over many raws: take the one nearest the middle,
                // which is still a valid reading, not the extreme raw the ECU treats as a sensor fault
                .min_by(|a, b| {
                    (a.1 - value).abs().total_cmp(&(b.1 - value).abs()).then((a.0 as i32 - 128).abs().cmp(&(b.0 as i32 - 128).abs()))
                })
                .unwrap();
            return best.0 as u32;
        }
        // value -> raw, monotonic for linear channels; the last raw for a repeated value wins
        let mut by_value: BTreeMap<i64, (f64, i64)> = BTreeMap::new();
        for &(r, v) in &self.samples {
            by_value.insert((v * 1e6).round() as i64, (v, r));
        }
        let pts: Vec<(f64, i64)> = by_value.into_values().collect();
        let i = pts.partition_point(|(v, _)| *v < value);
        if i == 0 {
            return pts[0].1.max(0) as u32;
        }
        if i >= pts.len() {
            return pts[pts.len() - 1].1.max(0) as u32;
        }
        let ((v0, r0), (v1, r1)) = (pts[i - 1], pts[i]);
        if v1 == v0 {
            return r0.max(0) as u32;
        }
        (r0 as f64 + (r1 - r0) as f64 * (value - v0) / (v1 - v0)).round().max(0.0) as u32
    }
}

pub struct SimEcuPort {
    family: Family,
    variant: Variant,
    pub model: Arc<Mutex<BenchModel>>,
    echo: bool,
    clock: Arc<dyn Clock>,
    reply_delay_s: f64,
    tables: HashMap<String, ReferenceTable>,
    reads: Vec<String>,
    /// command -> (read, byte: 0 high, 1 low, -1 the only one)
    by_cmd: HashMap<u8, (String, i8)>,
    p8: bool,
    baud: u32,
    rx: VecDeque<u8>,
    key_on_pending: bool,
    powered: bool,
    latched: BTreeMap<u8, u8>,
    since: HashMap<(u8, u8), f64>,
    confirmed: BTreeMap<u8, u8>,
    stored: BTreeMap<u8, u8>,
    counters: BTreeMap<u8, u8>,
    unlock: Option<u8>,
    unlocked: bool,
    test_durations: HashMap<u8, f64>,
    test_running: Option<u8>,
    test_until: f64,
}

impl SimEcuPort {
    pub fn new(family: &Family, variant: &Variant, model: Arc<Mutex<BenchModel>>, echo: bool, clock: Arc<dyn Clock>) -> Self {
        let mut file: TableFile = serde_json::from_str(REFERENCE_TABLES).expect("reference_tables.json");
        let tables = file
            .families
            .remove(&family.id)
            .unwrap_or_default()
            .into_iter()
            .map(|(n, t)| (n, ReferenceTable::new(t)))
            .collect();
        let reads = family.reads_for(variant);
        let mut by_cmd = HashMap::new();
        for (name, spec) in &reads {
            let cmds = spec.cmds();
            for (i, &c) in cmds.iter().enumerate() {
                by_cmd.insert(c, (name.clone(), if cmds.len() == 2 { i as i8 } else { -1 }));
            }
        }
        SimEcuPort {
            family: family.clone(),
            variant: variant.clone(),
            model,
            echo,
            clock,
            reply_delay_s: REPLY_DELAY_S,
            tables,
            reads: reads.keys().cloned().collect(),
            by_cmd,
            p8: family.data.faults.views.contains_key("confirmed"),
            baud: 7812,
            rx: VecDeque::new(),
            key_on_pending: true,
            powered: false,
            latched: BTreeMap::new(),
            since: HashMap::new(),
            confirmed: BTreeMap::new(),
            stored: BTreeMap::new(),
            counters: BTreeMap::new(),
            unlock: family.data.tests.unlock.as_deref().and_then(|u| u8::from_str_radix(u.trim_start_matches("0x"), 16).ok()),
            unlocked: false,
            test_durations: family
                .data
                .tests
                .items
                .iter()
                .filter(|t| t.enabled)
                .filter_map(|t| Some((t.byte.0, t.duration_s?)))
                .collect(),
            test_running: None,
            test_until: 0.0,
        }
    }

    // ---- tests ------------------------------------------------------------------------------------------------
    fn test_byte(&mut self, b: u8) {
        self.model.lock().unwrap().test_bytes.push(b);
        if b == 0xFF {
            if self.test_running.is_some() {
                self.end_test(false);
            }
            self.unlocked = false;
            self.rx.push_back(0xFF);
            return;
        }
        if self.unlock == Some(b) {
            self.unlocked = true; // no echo: the P8's answer to 0xAA is not known; the runner accepts either
            return;
        }
        if let Some(&d) = self.test_durations.get(&b)
            && self.test_running.is_none()
            && (self.unlock.is_none() || self.unlocked)
        {
            self.unlocked = false;
            self.test_running = Some(b);
            self.model.lock().unwrap().running_test = Some(b);
            self.test_until = self.clock.now() + d;
            self.rx.push_back(b);
            if b == 0x86 && self.p8 {
                self.confirmed.clear();
                self.stored.clear();
                self.counters.clear();
            }
        }
    }

    fn end_test(&mut self, reply: bool) {
        self.test_running = None;
        self.model.lock().unwrap().running_test = None;
        if reply {
            self.rx.push_back(0xFF);
        }
    }

    fn key_on(&mut self) {
        self.powered = true;
        self.latched.clear();
        if self.family.data.id.query.is_none() {
            // early IAW: the burst, heard only at its own speed
            if self.baud == 5000 {
                self.rx.extend(self.variant.frame.iter().copied());
            } else {
                self.rx.push_back(0xF0);
            }
        }
    }

    fn raw_values(&self) -> HashMap<String, u32> {
        let mut model = self.model.lock().unwrap();
        let phys = model.values(self.clock.now());
        let mut out = HashMap::new();
        for name in &self.reads {
            if let (Some(t), Some(&v)) = (self.tables.get(name), phys.get(name.as_str())) {
                out.insert(name.clone(), t.raw(v));
            } else if let Some((_, raw)) = FIXED_RAW.iter().find(|(n, _)| n == name) {
                out.insert(name.clone(), *raw);
            }
        }
        for (name, low) in &model.shorted {
            if let Some(v) = out.get_mut(name) {
                *v = if *low { 0 } else { 255 };
            }
        }
        out
    }

    /// Active fault registers from the ROM's raw limits and the injected faults.
    fn faults(&mut self, raws: &HashMap<String, u32>) -> BTreeMap<u8, u8> {
        let cfg = &self.family.data.faults;
        let layout = cfg.active_layout();
        let mut regs: BTreeMap<u8, u8> = cfg.views["active"].iter().map(|h| (h.0, 0)).collect();
        let mut hits = Vec::new(); // (bit, stuck low?)
        for (read, limit) in raw_limits(&self.family.id) {
            if let Some(&raw) = raws.get(*read) {
                if raw <= limit.low || raw >= limit.high {
                    if let Some(b) = layout.bits.iter().find(|b| b.name == limit.fault) {
                        hits.push((b.clone(), raw <= limit.low));
                    }
                }
            }
        }
        let injected = self.model.lock().unwrap().injected_faults.clone();
        hits.extend(layout.bits.iter().filter(|b| injected.contains(&b.name)).map(|b| (b.clone(), true)));
        for (bit, low) in hits {
            *regs.entry(bit.reg.0).or_default() |= 1 << bit.bit;
            if let (Some(r), true) = (&bit.reason, low) {
                *regs.entry(r.reg.0).or_default() |= 1 << r.bit;
            }
        }
        if !self.p8 {
            for (reg, v) in &regs {
                *self.latched.entry(*reg).or_default() |= v;
            }
            return self.latched.clone();
        }
        self.p8_memory(&regs);
        regs
    }

    fn p8_memory(&mut self, active: &BTreeMap<u8, u8>) {
        let now = self.clock.now();
        let cfg = &self.family.data.faults;
        let first_counter = cfg.counters.as_ref().map(|c| c.first.0).unwrap_or(0x20);
        let views: Vec<(u8, u8, u8)> = (0..cfg.views["active"].len())
            .map(|i| (cfg.views["active"][i].0, cfg.views["confirmed"][i].0, cfg.views["stored"][i].0))
            .collect();
        for (i, (reg, creg, sreg)) in views.into_iter().enumerate() {
            for bit in 0..8u8 {
                if active.get(&reg).copied().unwrap_or(0) >> bit & 1 == 1 {
                    let started = *self.since.entry((reg, bit)).or_insert(now);
                    if now - started >= CONFIRM_AFTER_S && self.confirmed.get(&creg).copied().unwrap_or(0) >> bit & 1 == 0 {
                        *self.confirmed.entry(creg).or_default() |= 1 << bit;
                        *self.stored.entry(sreg).or_default() |= 1 << bit;
                        if i < 2 {
                            // counters: 0x0F bit 7 first, down to 0x10 bit 0
                            let c = first_counter + (i as u8) * 8 + (7 - bit);
                            let n = self.counters.entry(c).or_default();
                            *n = n.saturating_add(1);
                        }
                    }
                } else {
                    self.since.remove(&(reg, bit));
                    if let Some(v) = self.confirmed.get_mut(&creg) {
                        *v &= !(1 << bit);
                    }
                }
            }
        }
    }

    fn status(&self, raws: &HashMap<String, u32>) -> BTreeMap<u8, u8> {
        if self.p8 {
            let synced = self.model.lock().unwrap().rpm >= 50.0;
            return [(0x15, if synced { 0x04 } else { 0x00 })].into();
        }
        let mut status = 0x01; // "ECU in diagnostic mode": always set on the 16v ROM
        // at or below the learned idle, or wide open (above raw 210), as the 16v ROM sets it
        let throttle = raws.get("throttle").copied().unwrap_or(255);
        if throttle <= 12 || throttle > 210 {
            status |= 0x08;
        }
        if raws.get("map").copied().unwrap_or(255) < 0x30 {
            status |= 0x10;
        }
        [(0x10, status)].into()
    }

    fn register(&mut self, cmd: u8) -> Option<u8> {
        if let Some(q) = &self.family.data.id.query {
            let (first, last) = (q.iso[0].0, q.iso[1].0);
            if (first..=last).contains(&cmd) {
                return Some(self.variant.frame[(cmd - first) as usize]);
            }
            if let (Some([cf, cl]), Some(codric)) = (&q.codric, &self.variant.spec.codric) {
                if (cf.0..=cl.0).contains(&cmd) {
                    return Some(codric.as_bytes().get((cmd - cf.0) as usize).copied().unwrap_or(0x20));
                }
            }
        }
        if cmd > self.variant.max_read_cmd {
            return None; // past the read table
        }
        let raws = self.raw_values();
        let regs = self.faults(&raws);
        let status = self.status(&raws);
        match (status.get(&cmd), regs.get(&cmd)) {
            (Some(s), Some(r)) => return Some(s | r),
            (Some(s), None) => return Some(*s),
            (None, Some(r)) => return Some(*r),
            _ => {}
        }
        for memory in [&self.confirmed, &self.stored, &self.counters] {
            if let Some(v) = memory.get(&cmd) {
                return Some(*v);
            }
        }
        let Some((name, part)) = self.by_cmd.get(&cmd) else { return Some(0) };
        let raw = raws.get(name).copied().unwrap_or(0);
        Some(if *part == 0 { (raw >> 8 & 0xFF) as u8 } else { (raw & 0xFF) as u8 })
    }
}

impl Port for SimEcuPort {
    fn set_baud(&mut self, baud: u32) -> io::Result<()> {
        self.baud = baud;
        Ok(())
    }

    fn write_bytes(&mut self, data: &[u8]) -> io::Result<()> {
        for &b in data {
            if self.echo {
                self.rx.push_back(b);
            }
            if !self.powered {
                continue;
            }
            if b & 0x80 != 0 {
                self.test_byte(b);
                continue;
            }
            if b == 0x00 || self.test_running.is_some() {
                continue; // 0x00 is ignored; reads are not answered during a test
            }
            if let Some(raw) = self.register(b) {
                self.clock.sleep(self.reply_delay_s);
                self.rx.push_back(raw);
            }
        }
        Ok(())
    }

    fn read_byte(&mut self, timeout: Duration) -> io::Result<Option<u8>> {
        if self.key_on_pending {
            self.key_on_pending = false;
            self.key_on();
        }
        if self.rx.is_empty() && self.test_running.is_some() {
            let wait = self.test_until - self.clock.now();
            if wait <= timeout.as_secs_f64() {
                self.clock.sleep(wait.max(0.0));
                self.end_test(true);
            }
        }
        match self.rx.pop_front() {
            Some(b) => Ok(Some(b)),
            None => {
                self.clock.sleep(timeout.as_secs_f64());
                Ok(None)
            }
        }
    }

    fn purge(&mut self) -> io::Result<()> {
        self.rx.clear();
        Ok(())
    }
}
