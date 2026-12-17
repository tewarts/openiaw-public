//! A simulated KWP2000 Marelli ECU (an IAW 5AM-style map) behind the `Port` trait, for the tests and the bench.
//! It answers fast init (one break, then StartCommunication) and 5-baud init (three low stretches: 0x33), the
//! start-up services, ReadDataByLocalIdentifier for the values in `iaw_core::kwp`, the identification, the
//! fault list, Clear faults and the actuator tests (InputOutputControlByLocalIdentifier). Values move a little with the clock so the screen shows life.

use iaw_core::kwp::{ECU, TESTER, checksum, parse};
use iaw_core::link::{Clock, Port};
use std::collections::VecDeque;
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// The outputs the simulated ECU will drive: every test local identifier IAWDiag uses.
pub const TEST_LIDS: [u8; 14] = [0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B, 0x0C, 0x0F, 0x11, 0x79];

pub const KB1: u8 = 0xEA;
pub const KB2: u8 = 0x8F;

pub struct KwpSimPort {
    clock: Arc<dyn Clock>,
    /// loops back what is sent, like a single-wire lead
    pub echo: bool,
    rx: VecDeque<u8>,
    inbox: Vec<u8>,
    lows: u32,
    low_since: f64,
    awake: bool,
    awaiting_kb2: bool,
    /// the sync and key bytes, sent once the tester listens (after the stop bit)
    sync_pending: bool,
    pub faults: Vec<(u8, u8, u8)>,
    pub requests: Vec<Vec<u8>>,
    engine: Arc<AtomicBool>,
    /// the outputs under the tester's control now
    outputs: Arc<std::sync::Mutex<Vec<u8>>>,
    /// never confirm a stop (a lost lead, for the tests)
    pub fail_stop: bool,
}

impl KwpSimPort {
    pub fn new(clock: Arc<dyn Clock>, echo: bool) -> Self {
        KwpSimPort {
            clock,
            echo,
            rx: VecDeque::new(),
            inbox: Vec::new(),
            lows: 0,
            low_since: 0.0,
            awake: false,
            awaiting_kb2: false,
            sync_pending: false,
            // P0115 present now, P0351 stored
            faults: vec![(0x01, 0x15, 0x62), (0x03, 0x51, 0x21)],
            requests: Vec::new(),
            engine: Arc::new(AtomicBool::new(true)),
            outputs: Arc::default(),
            fail_stop: false,
        }
    }

    /// The simulated engine runs while this is true (as it starts); a test needs it stopped.
    pub fn engine(&self) -> Arc<AtomicBool> {
        self.engine.clone()
    }

    /// Shares an engine switch made elsewhere (the program's simulator control).
    pub fn with_engine(mut self, engine: Arc<AtomicBool>) -> Self {
        self.engine = engine;
        self
    }

    /// The outputs under the tester's control now.
    pub fn outputs(&self) -> Arc<std::sync::Mutex<Vec<u8>>> {
        self.outputs.clone()
    }

    fn reply(&mut self, data: &[u8]) {
        let mut f = vec![0x80 | data.len() as u8, TESTER, ECU];
        f.extend_from_slice(data);
        f.push(checksum(&f));
        self.rx.extend(f);
    }

    fn value(&self, lid: u8) -> Option<Vec<u8>> {
        let t = self.clock.now();
        let w = |v: f64| {
            let v = v.round().clamp(0.0, 65535.0) as u16;
            Some(v.to_be_bytes().to_vec())
        };
        match lid {
            0x30 if !self.engine.load(Ordering::Relaxed) => w(0.0),
            0x30 => w(1150.0 + 40.0 * (t * 0.7).sin()),
            0x3A => w(1150.0),
            0x32 => w(28.0 + 40.0),
            0x33 => w(86.0 + 40.0),
            0x34 => w(32.0 + 4.0 * (t * 0.5).sin()),
            0x35 => w(120.0 + 15.0 * (t * 0.7).sin()),
            0x37 => w(310.0 + 20.0 * (t * 0.7).sin()),
            0x3C => w(138.0),
            0x3D => Some(vec![0xFE]),
            // mV, one byte: a narrow-band probe swinging rich and lean
            0x45 | 0x46 => Some(vec![(128.0 + 110.0 * (t * 2.0).sin()).clamp(0.0, 255.0) as u8]),
            0x47 | 0x48 => Some(vec![(-12i8) as u8]),
            0x49 | 0x4A => Some(vec![0x02]),
            0x53 => w(0.0),
            0x60 => w(1013.0),
            _ => None,
        }
    }

    fn handle(&mut self, data: &[u8]) {
        self.requests.push(data.to_vec());
        match data {
            [0x81] => self.reply(&[0xC1, KB1, KB2]),
            [0x83, ..] => self.reply(&[0xC3]),
            [0x10, 0x81] => self.reply(&[0x50, 0x81]),
            [0x3E] => self.reply(&[0x7E]),
            [0x1A, 0x80] => {
                let mut r = vec![0x5A, 0x80];
                r.extend_from_slice(b"IAW5AM HW 10 SW 2.1 SIMULATED");
                self.reply(&r);
            }
            [0x21, lid] => match self.value(*lid) {
                Some(v) => {
                    let mut r = vec![0x61, *lid];
                    r.extend(v);
                    // measurement reads come back without addresses, as they are asked
                    let mut f = vec![r.len() as u8];
                    f.extend_from_slice(&r);
                    f.push(checksum(&f));
                    self.rx.extend(f);
                }
                None => self.reply(&[0x7F, 0x21, 0x31]),
            },
            [0x18, 0x00, 0xFF, 0x00] => {
                let mut r = vec![0x58, self.faults.len() as u8];
                for (a, b, c) in &self.faults {
                    r.extend([*a, *b, *c]);
                }
                self.reply(&r);
            }
            [0x14, 0xFF, 0x00] => {
                self.faults.clear();
                // writing its memory takes a while: "response pending" first, as a real ECU may
                self.reply(&[0x7F, 0x14, 0x78]);
                self.reply(&[0x54, 0xFF, 0x00]);
            }
            // InputOutputControlByLocalIdentifier: 07 starts an output, 00 returns it to the ECU
            [0x30, lid, ctrl] if TEST_LIDS.contains(lid) && (*ctrl == 0x07 || *ctrl == 0x00) => {
                if *ctrl == 0x00 && self.fail_stop {
                    return; // a lost stop, for the tests
                }
                let mut out = self.outputs.lock().unwrap();
                out.retain(|l| l != lid);
                if *ctrl == 0x07 {
                    out.push(*lid);
                }
                drop(out);
                self.reply(&[0x70, *lid, *ctrl]);
            }
            [0x30, ..] => self.reply(&[0x7F, 0x30, 0x31]),
            [0x20] => self.reply(&[0x60]),
            [0x82] => {
                self.reply(&[0xC2]);
                self.awake = false;
            }
            [sid, ..] => self.reply(&[0x7F, *sid, 0x11]),
            [] => {}
        }
    }
}

impl Port for KwpSimPort {
    fn set_baud(&mut self, _baud: u32) -> io::Result<()> {
        Ok(())
    }

    fn set_break(&mut self, on: bool) -> io::Result<()> {
        if on {
            self.low_since = self.clock.now();
            self.awake = false;
            self.inbox.clear();
        } else if self.clock.now() - self.low_since < 0.1 {
            // an echoing lead reads the 25 ms low back as a 0x00 (with a framing error)
            if self.echo {
                self.rx.push_back(0x00);
            }
            self.lows = 0;
            self.awake = true; // fast init (25 ms low): StartCommunication comes next
        } else {
            // a 5-baud bit; the third low stretch of 0x33 ends at its stop bit: sync and key bytes
            self.lows += 1;
            if self.lows == 3 {
                self.lows = 0;
                self.sync_pending = true;
            }
        }
        Ok(())
    }

    fn write_bytes(&mut self, data: &[u8]) -> io::Result<()> {
        if self.echo {
            self.rx.extend(data);
        }
        if self.awaiting_kb2 {
            self.awaiting_kb2 = false;
            if data == [!KB2] {
                self.rx.push_back(!0x33);
                self.awake = true;
            }
            return Ok(());
        }
        if !self.awake {
            return Ok(());
        }
        self.inbox.extend_from_slice(data);
        if let Ok(d) = parse(&self.inbox) {
            self.inbox.clear();
            self.handle(&d);
        } else if self.inbox.len() > 70 {
            self.inbox.clear();
        }
        Ok(())
    }

    fn read_byte(&mut self, timeout: Duration) -> io::Result<Option<u8>> {
        if self.sync_pending {
            self.sync_pending = false;
            self.rx.extend([0x55, KB1, KB2]);
            self.awaiting_kb2 = true;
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

#[cfg(test)]
mod tests {
    use super::*;
    use iaw_core::kwp::{Init, KwpFamily, KwpLink, read_dtcs, read_identity, read_value, clear_dtcs};
    use std::sync::Mutex;

    struct FakeClock(Mutex<f64>);
    impl Clock for FakeClock {
        fn now(&self) -> f64 {
            *self.0.lock().unwrap()
        }
        fn sleep(&self, s: f64) {
            *self.0.lock().unwrap() += s.max(0.0);
        }
    }

    fn session(init: Init, echo: bool) -> KwpLink {
        let clock: Arc<dyn Clock> = Arc::new(FakeClock(Mutex::new(0.0)));
        KwpLink::connect(Box::new(KwpSimPort::new(clock.clone(), echo)), clock, init).unwrap()
    }

    #[test]
    fn fast_and_slow_init_with_and_without_echo() {
        for init in [Init::Fast, Init::Slow] {
            for echo in [false, true] {
                let mut l = session(init, echo);
                assert_eq!(l.echo, echo, "{init:?}");
                assert_eq!(l.key_bytes, Some((KB1, KB2)));
                let rpm = read_value(&mut l, &KwpFamily::Iaw5x.values()[0]).unwrap();
                assert!((1100.0..1200.0).contains(&rpm.1), "{rpm:?}");
            }
        }
    }

    #[test]
    fn identity_values_and_faults() {
        let mut l = session(Init::Fast, false);
        assert!(read_identity(&mut l).unwrap().1.contains("IAW5AM"));
        for v in KwpFamily::Iaw5x.values() {
            read_value(&mut l, &v).unwrap();
        }
        let d = read_dtcs(&mut l).unwrap();
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].code, "P0115");
        clear_dtcs(&mut l).unwrap();
        assert!(read_dtcs(&mut l).unwrap().is_empty());
        // an identifier the ECU does not have is refused, not guessed
        let missing = KwpFamily::MiuG3.values().into_iter().find(|v| v.lid == 0x38).unwrap();
        assert!(matches!(read_value(&mut l, &missing), Err(iaw_core::kwp::KwpError::Negative { sid: 0x21, code: 0x31 })));
        l.close();
    }

    #[test]
    fn actuator_tests_run_stop_and_refuse() {
        use iaw_core::kwp::{KwpTestEnd, run_test};
        let clock: Arc<dyn Clock> = Arc::new(FakeClock(Mutex::new(0.0)));
        let sim = KwpSimPort::new(clock.clone(), false);
        let (engine, outputs) = (sim.engine(), sim.outputs());
        let mut l = KwpLink::connect(Box::new(sim), clock, Init::Fast).unwrap();
        let pump = KwpFamily::Iaw5x.tests().into_iter().find(|t| t.lid == 0x05).unwrap();
        // the engine is running: refused, nothing sent
        assert!(matches!(run_test(&mut l, &pump, &|| false, &mut |_| {}), KwpTestEnd::Refused(_)));
        assert!(!l_sent(&outputs));
        engine.store(false, Ordering::Relaxed);
        let mut seen_on = false;
        let mut last = 0.0;
        let end = run_test(&mut l, &pump, &|| false, &mut |t| {
            seen_on |= outputs.lock().unwrap().contains(&0x05);
            last = t;
        });
        assert_eq!(end, KwpTestEnd::Completed);
        assert!(seen_on && (last - pump.run_s).abs() < 1e-9);
        assert!(!l_sent(&outputs), "stopped at the end");
        // the engine starts mid-test: stopped at once
        let e2 = engine.clone();
        let end = run_test(&mut l, &pump, &|| false, &mut |t| {
            if t > 1.0 {
                e2.store(true, Ordering::Relaxed);
            }
        });
        assert_eq!(end, KwpTestEnd::EngineTurned);
        assert!(!l_sent(&outputs));
        // the user stops it
        engine.store(false, Ordering::Relaxed);
        assert_eq!(run_test(&mut l, &pump, &|| true, &mut |_| {}), KwpTestEnd::Stopped);
        // an output this ECU does not have: the ECU's refusal is reported
        let mut bogus = pump;
        bogus.lid = 0x55;
        assert!(matches!(run_test(&mut l, &bogus, &|| false, &mut |_| {}), KwpTestEnd::Rejected(_)));
    }

    #[test]
    fn a_stop_that_is_not_confirmed_says_ignition_off() {
        use iaw_core::kwp::{KwpTestEnd, run_test};
        let clock: Arc<dyn Clock> = Arc::new(FakeClock(Mutex::new(0.0)));
        let mut sim = KwpSimPort::new(clock.clone(), false);
        sim.engine().store(false, Ordering::Relaxed);
        sim.fail_stop = true;
        let mut l = KwpLink::connect(Box::new(sim), clock, Init::Fast).unwrap();
        let coil = KwpFamily::MiuG3.tests()[0];
        let end = run_test(&mut l, &coil, &|| false, &mut |_| {});
        assert!(matches!(end, KwpTestEnd::StopUnconfirmed(_)), "{end:?}");
        assert!(end.words(&coil).starts_with("SWITCH THE IGNITION OFF"));
    }

    fn l_sent(outputs: &Arc<Mutex<Vec<u8>>>) -> bool {
        !outputs.lock().unwrap().is_empty()
    }
}
