//! The iaw-core `Port` with a ROM-simulated ECU behind it (the former Python version's sim/rom_port.py and the in-process
//! half of sim/rom_bridge.py).
//!
//! Bytes cross as waveforms (line.rs), so the line speed the tester picks matters the way it does on a car: listen
//! at 7812 for the 5000 baud burst and you get junk. Two ways to keep time:
//! - emulated (`RomPort::emulated`): the ECU only runs while the link waits, on the `RomClock`; for the tests, which
//!   then run far faster than real time and are exact;
//! - real time (`RomPort::real_time`): the ECU runs in step with the wall clock while the link waits, on the system
//!   clock; for the program's "Simulator: your EPROM" choice. The controls (`RomShared`) change the engine speed,
//!   the sensor inputs and the key, and pull the lead, while it runs.

use super::ecu::{E_CLOCK_HZ, EarlyIawEcu};
use super::line::UartRx;
use iaw_core::link::{Clock, Port};
use std::collections::VecDeque;
use std::io;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Stay at most this far behind the wall clock; past it the ECU drops the debt instead of chasing it.
const MAX_LAG_S: f64 = 0.25;
/// Real time: what the ECU runs when it has dropped a debt.
const SLICE_S: f64 = 0.002;
/// Line history kept behind the ECU's time, in cycles.
const KEEP_CYCLES: f64 = 20_000.0;

/// The ECU, the tester's receiver and what has crossed the wire.
pub struct RomState {
    pub ecu: EarlyIawEcu,
    rx: UartRx,
    baud: f64,
    received: VecDeque<u8>,
    echoes: VecDeque<(f64, u8)>,
    tx_busy_until: f64,
    /// a single-wire K-line lead loops every sent byte back
    pub echo: bool,
    /// every byte the tester sent
    pub written: Vec<u8>,
    /// bytes with bit 7 set that reached the ECU (actuator test bytes)
    pub test_bytes: Vec<u8>,
    pub framing_errors: u64,
    /// the ECU powers up on the tester's first read
    pub key_on_pending: bool,
    /// the lead is pulled: reads and writes fail, the ECU runs on
    pub broken: bool,
    /// real time: the lead is pulled until then, and nothing crosses either way
    pub cut_until: Option<Instant>,
    /// real time: (wall clock, ECU cycle) the two are matched at
    anchor: Option<(Instant, f64)>,
    /// ECU time dropped to stay in step with the wall clock
    pub behind_s: f64,
    /// the ECU stopped on an opcode the 6801 does not have
    pub crashed: Option<String>,
    /// record pin 8 for 100 ms after each key-on, as a logic analyser would
    pub capture_burst: bool,
    capturing: Option<(Vec<(f64, u8)>, f64)>,
    bridge_rx: Option<UartRx>,
    bridge_sci: Option<bool>,
    /// the last key-on's pin 8 record: (seconds from key-on, level) at each change
    pub captured: Option<Vec<(f64, u8)>>,
}

/// Pin 8 is recorded this long after key-on: the burst ends about 15 ms in.
const CAPTURE_CYCLES: f64 = 100_000.0;

pub type RomShared = Arc<Mutex<RomState>>;

impl RomState {
    pub fn new(ecu: EarlyIawEcu) -> Self {
        RomState {
            ecu,
            rx: UartRx::new(E_CLOCK_HZ / 9600.0),
            baud: 9600.0,
            received: VecDeque::new(),
            echoes: VecDeque::new(),
            tx_busy_until: 0.0,
            echo: false,
            written: Vec::new(),
            test_bytes: Vec::new(),
            framing_errors: 0,
            key_on_pending: false,
            broken: false,
            cut_until: None,
            anchor: None,
            behind_s: 0.0,
            crashed: None,
            capture_burst: false,
            capturing: None,
            captured: None,
            bridge_rx: None,
            bridge_sci: None,
        }
    }

    pub fn shared(self) -> RomShared {
        Arc::new(Mutex::new(self))
    }

    fn cut(&self) -> bool {
        self.cut_until.is_some_and(|t| Instant::now() < t)
    }

    pub fn key_on(&mut self) {
        self.ecu.power_on();
        let now = self.ecu.cycles() as f64;
        self.rx.cursor = now;
        if self.bridge_sci.is_some() {
            self.bridge_sci = Some(false);
            let mut rx = UartRx::new(E_CLOCK_HZ / 5000.0);
            rx.cursor = now;
            self.bridge_rx = Some(rx);
        }
        if self.capture_burst {
            self.capturing = Some((vec![(now, self.ecu.tx().level())], now + CAPTURE_CYCLES));
        }
    }

    /// Keeps pin 8's changes until CAPTURE_CYCLES after key-on (before the line history is pruned).
    fn record_capture(&mut self) {
        let Some((record, end)) = self.capturing.as_mut() else { return };
        let last = record.last().map_or(0.0, |r| r.0);
        let tx = &self.ecu.board.chip.tx;
        for (&t, &lv) in tx.times.iter().zip(&tx.levels) {
            if t > last {
                record.push((t, lv));
            }
        }
        if self.ecu.cycles() as f64 >= *end {
            let (record, _) = self.capturing.take().unwrap();
            let t0 = record[0].0;
            self.captured = Some(record.into_iter().map(|(t, l)| ((t - t0) / E_CLOCK_HZ, l)).collect());
        }
    }

    /// The captured burst as a logic analyser's CSV export.
    pub fn captured_csv(&self) -> Option<String> {
        let rows = self.captured.as_ref()?;
        let mut out = String::from("; simulated pin 8 at key-on (OpenIAW ROM simulator)\nTime [s],pin8\n");
        for (t, l) in rows {
            out += &format!("{t:.7},{l}\n");
        }
        Some(out)
    }

    /// Real time: keeps the ECU running with the wall clock while nobody is reading (what it sends waits for the
    /// next read).
    pub fn keep_time(&mut self) {
        self.run_real_time();
        self.collect();
    }

    /// Real time, for a bridge: bytes from the tester onto the ECU's wire, now.
    pub fn from_tester(&mut self, data: &[u8]) {
        if self.cut() {
            return;
        }
        self.send(data);
    }

    /// Real time, for a bridge: runs the ECU up to the wall clock and returns what it sent, read at the speed the
    /// ECU sent it: the key-on burst is bit-banged at 5000 baud with the SCI transmitter off; once the ROM enables
    /// the transmitter, the SCI sends at its own rate. A byte bridge cannot carry the line speed, so it carries
    /// the bytes as the ECU meant them.
    pub fn pump(&mut self) -> Vec<u8> {
        self.run_real_time();
        let chip = &self.ecu.board.chip;
        let sci = chip.trcsr & super::chip::TE != 0;
        let mut out = Vec::new();
        if self.bridge_sci != Some(sci) {
            let mut cursor = self.ecu.cycles() as f64;
            if let Some(mut old) = self.bridge_rx.take() {
                let upto = if sci { chip.te_since } else { cursor };
                out.extend(old.poll(chip.tx_line(), upto).into_iter().map(|f| f.0)); // the old speed's frames first
                cursor = old.cursor;
            }
            let mut rx = UartRx::new(if sci { chip.sci_bit_cycles() } else { E_CLOCK_HZ / 5000.0 });
            rx.cursor = cursor;
            self.bridge_rx = Some(rx);
            self.bridge_sci = Some(sci);
        }
        let now = self.ecu.cycles() as f64;
        let rx = self.bridge_rx.as_mut().unwrap();
        out.extend(rx.poll(&self.ecu.board.chip.tx, now).into_iter().map(|f| f.0));
        // the tester's own bytes come back on a K-line lead
        while self.echoes.front().is_some_and(|e| e.0 <= now) {
            out.push(self.echoes.pop_front().unwrap().1);
        }
        if self.cut() { Vec::new() } else { out }
    }

    /// Key off; with no ignition the engine stops.
    pub fn key_off(&mut self) {
        self.ecu.power_off();
        self.ecu.set_rpm(0.0);
    }

    fn collect(&mut self) {
        if self.bridge_sci.is_some() {
            return; // a bridge reads the wire itself (pump)
        }
        let now = self.ecu.cycles() as f64;
        let cut = self.cut();
        for (byte, ok, _t) in self.rx.poll(self.ecu.tx(), now) {
            if cut {
                continue;
            }
            self.received.push_back(byte);
            if !ok {
                self.framing_errors += 1;
            }
        }
        while self.echoes.front().is_some_and(|e| e.0 <= now) {
            let (_, b) = self.echoes.pop_front().unwrap();
            self.received.push_back(b);
        }
    }

    /// Runs the ECU to `cycle`, collecting what it sends at least every two bit times.
    pub fn run_until(&mut self, cycle: f64) {
        let step = 200f64.max(2.0 * E_CLOCK_HZ / self.baud);
        while (self.ecu.cycles() as f64) < cycle && self.crashed.is_none() {
            let to = cycle.min(self.ecu.cycles() as f64 + step);
            if let Err(e) = self.ecu.run_until(to) {
                self.crashed = Some(e.to_string());
            }
            self.collect();
            self.record_capture();
        }
        let keep = self.ecu.cycles() as f64 - KEEP_CYCLES;
        let reader = match &self.bridge_rx {
            Some(b) if self.bridge_sci.is_some() => b.cursor,
            _ => self.rx.cursor,
        };
        if reader > keep {
            self.ecu.board.chip.tx.prune(keep);
            self.ecu.board.chip.rx.prune(keep);
        }
    }

    /// Real time: runs the ECU up to the wall clock. The ECU runs far faster than real time, so it catches up in
    /// one go after the thread has slept; only a debt past MAX_LAG_S (a stalled PC) is dropped.
    fn run_real_time(&mut self) {
        let now = self.ecu.cycles() as f64;
        let (t0, c0) = *self.anchor.get_or_insert((Instant::now(), now));
        let target = c0 + t0.elapsed().as_secs_f64() * E_CLOCK_HZ;
        if target - now > MAX_LAG_S * E_CLOCK_HZ {
            self.behind_s += (target - now) / E_CLOCK_HZ - SLICE_S;
            self.anchor = Some((Instant::now(), now + SLICE_S * E_CLOCK_HZ));
            self.run_until(now + SLICE_S * E_CLOCK_HZ);
        } else if target > now {
            self.run_until(target);
        }
    }

    fn send(&mut self, data: &[u8]) {
        // a bridge cannot see the tool's line speed: its bytes reach the ECU at the SCI's own rate
        let bit = if self.bridge_sci.is_some() { self.ecu.board.chip.sci_bit_cycles() } else { E_CLOCK_HZ / self.baud };
        let mut t = (self.ecu.cycles() as f64).max(self.tx_busy_until);
        for &b in data {
            self.written.push(b);
            if b & 0x80 != 0 {
                self.test_bytes.push(b);
            }
            let end = self.ecu.rx_mut().send_frame(t, b, bit);
            if self.echo {
                self.echoes.push_back((end, b));
            }
            t = end;
        }
        self.tx_busy_until = t;
    }
}

pub struct RomPort {
    shared: RomShared,
    real_time: bool,
}

impl RomPort {
    /// The ECU runs only while the link waits, on `RomClock`.
    pub fn emulated(shared: RomShared) -> (Self, Arc<dyn Clock>) {
        let clock: Arc<dyn Clock> = Arc::new(RomClock(shared.clone()));
        (RomPort { shared, real_time: false }, clock)
    }

    /// The ECU runs in step with the wall clock; use the system clock.
    pub fn real_time(shared: RomShared) -> Self {
        RomPort { shared, real_time: true }
    }

    fn lock(&self) -> MutexGuard<'_, RomState> {
        self.shared.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn pulled() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "device disconnected")
}

impl Port for RomPort {
    fn set_baud(&mut self, baud: u32) -> io::Result<()> {
        let mut s = self.lock();
        s.baud = baud as f64;
        let mut rx = UartRx::new(E_CLOCK_HZ / baud as f64);
        rx.cursor = s.ecu.cycles() as f64;
        s.rx = rx;
        Ok(())
    }

    fn write_bytes(&mut self, data: &[u8]) -> io::Result<()> {
        let mut s = self.lock();
        if s.broken {
            return Err(pulled());
        }
        if s.cut() {
            return Ok(()); // sent into a pulled lead
        }
        s.send(data);
        Ok(())
    }

    fn read_byte(&mut self, timeout: Duration) -> io::Result<Option<u8>> {
        {
            let mut s = self.lock();
            if s.broken {
                if !self.real_time {
                    let to = s.ecu.cycles() as f64 + 0.01 * E_CLOCK_HZ;
                    s.run_until(to);
                }
                return Err(pulled());
            }
            if s.key_on_pending {
                s.key_on_pending = false;
                s.key_on();
            }
        }
        if self.real_time {
            let deadline = Instant::now() + timeout;
            loop {
                {
                    let mut s = self.lock();
                    s.run_real_time();
                    s.collect();
                    if let Some(b) = s.received.pop_front() {
                        return Ok(Some(b));
                    }
                    if let Some(e) = &s.crashed {
                        return Err(io::Error::other(format!("the simulated ECU stopped: {e}")));
                    }
                }
                if Instant::now() >= deadline {
                    return Ok(None);
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        let mut s = self.lock();
        let deadline = s.ecu.cycles() as f64 + timeout.as_secs_f64() * E_CLOCK_HZ;
        s.collect();
        let byte_time = 10.0 * E_CLOCK_HZ / s.baud;
        while s.received.is_empty() && (s.ecu.cycles() as f64) < deadline && s.crashed.is_none() {
            let to = deadline.min(s.ecu.cycles() as f64 + byte_time);
            s.run_until(to);
        }
        Ok(s.received.pop_front())
    }

    fn purge(&mut self) -> io::Result<()> {
        let mut s = self.lock();
        s.collect();
        s.received.clear();
        Ok(())
    }
}

/// Time on the simulated ECU: sleeping runs it.
pub struct RomClock(RomShared);

impl Clock for RomClock {
    fn now(&self) -> f64 {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).ecu.seconds()
    }
    fn sleep(&self, seconds: f64) {
        let mut s = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let to = s.ecu.cycles() as f64 + seconds * E_CLOCK_HZ;
        s.run_until(to);
    }
}

/// Real time: a thread that keeps the ECU running with the wall clock, so it runs on while the program is busy
/// elsewhere (as a real ECU does). It stops when `stop` is set or the state is dropped everywhere else.
pub fn keep_running(shared: &RomShared, stop: Arc<std::sync::atomic::AtomicBool>) {
    let weak = Arc::downgrade(shared);
    std::thread::spawn(move || {
        while !stop.load(std::sync::atomic::Ordering::Relaxed) {
            let Some(s) = weak.upgrade() else { return };
            s.lock().unwrap_or_else(|e| e.into_inner()).keep_time();
            drop(s);
            std::thread::sleep(Duration::from_millis(2));
        }
    });
}
