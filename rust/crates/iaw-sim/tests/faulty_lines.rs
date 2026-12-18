//! What the core does on a bad line: a lead pulled out mid-read, the wrong COM port, a slow clone adapter, an
//! adapter that starts or stops echoing. The simulated ECU sits behind a line whose fault the test changes.

use iaw_core::families::{Families, builtin_families};
use iaw_core::idframe::parse_frame;
use iaw_core::link::{Clock, Link, LinkError, Port};
use iaw_core::poller::Poller;
use iaw_core::session::{Session, State};
use iaw_sim::{BenchModel, SimEcuPort};
use std::collections::VecDeque;
use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct FakeClock(Mutex<f64>);
impl Clock for FakeClock {
    fn now(&self) -> f64 {
        *self.0.lock().unwrap()
    }
    fn sleep(&self, s: f64) {
        *self.0.lock().unwrap() += s.max(0.0);
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Fault {
    /// the ECU on a good lead
    None,
    /// the USB lead pulled out: Windows fails every call
    Unplugged,
    /// a port with nothing on it (a Bluetooth COM port, a modem)
    Silent,
    /// a port with something else on it, sending bytes of its own (a GPS receiver)
    Chatter,
    /// a clone adapter that passes each byte on this late
    Slow(f64),
    /// an adapter that sends back every byte written, on top of the ECU's echo-less lead
    Echoes,
}

struct Line {
    ecu: SimEcuPort,
    fault: Arc<Mutex<Fault>>,
    clock: Arc<dyn Clock>,
    /// bytes on their way, with the time each can be read
    queue: VecDeque<(f64, u8)>,
    chatter: u8,
}

impl Line {
    fn fault(&self) -> Fault {
        *self.fault.lock().unwrap()
    }
    fn unplugged() -> io::Error {
        io::Error::new(io::ErrorKind::BrokenPipe, "the device does not recognize the command")
    }
}

impl Port for Line {
    fn set_baud(&mut self, baud: u32) -> io::Result<()> {
        match self.fault() {
            Fault::Unplugged => Err(Line::unplugged()),
            _ => self.ecu.set_baud(baud),
        }
    }
    fn write_bytes(&mut self, data: &[u8]) -> io::Result<()> {
        let now = self.clock.now();
        match self.fault() {
            Fault::None => self.ecu.write_bytes(data),
            Fault::Unplugged => Err(Line::unplugged()),
            Fault::Silent | Fault::Chatter => Ok(()),
            Fault::Slow(late) => {
                self.ecu.write_bytes(data)?;
                while let Some(b) = self.ecu.read_byte(Duration::ZERO)? {
                    self.queue.push_back((self.clock.now() + late, b));
                }
                Ok(())
            }
            Fault::Echoes => {
                self.queue.extend(data.iter().map(|&b| (now, b)));
                self.ecu.write_bytes(data)?;
                while let Some(b) = self.ecu.read_byte(Duration::ZERO)? {
                    self.queue.push_back((self.clock.now(), b));
                }
                Ok(())
            }
        }
    }
    fn read_byte(&mut self, timeout: Duration) -> io::Result<Option<u8>> {
        match self.fault() {
            Fault::Unplugged => return Err(Line::unplugged()),
            Fault::Chatter => {
                self.clock.sleep(0.002);
                self.chatter = self.chatter.wrapping_mul(29).wrapping_add(71);
                return Ok(Some(self.chatter));
            }
            _ => {}
        }
        if let Some(&(at, b)) = self.queue.front() {
            let wait = at - self.clock.now();
            if wait <= timeout.as_secs_f64() {
                self.clock.sleep(wait);
                self.queue.pop_front();
                return Ok(Some(b));
            }
            self.clock.sleep(timeout.as_secs_f64());
            return Ok(None);
        }
        match self.fault() {
            Fault::Silent => {
                self.clock.sleep(timeout.as_secs_f64());
                Ok(None)
            }
            _ => self.ecu.read_byte(timeout),
        }
    }
    fn purge(&mut self) -> io::Result<()> {
        if self.fault() == Fault::Unplugged {
            return Err(Line::unplugged());
        }
        // a slow adapter still holds what it has not passed on yet: only what has arrived is dropped
        let now = self.clock.now();
        self.queue.retain(|&(at, _)| at > now);
        self.ecu.purge()
    }
}

struct Bench {
    s: Session,
    fault: Arc<Mutex<Fault>>,
    clock: Arc<FakeClock>,
}

impl Bench {
    fn new(frame: &str, start: Fault) -> Bench {
        let families: Arc<Families> = Arc::new(builtin_families().unwrap());
        let frame = parse_frame(frame).unwrap();
        let fam = families.values().find(|f| f.variant_for(&frame).is_some()).unwrap();
        let variant = fam.variant_for(&frame).unwrap();
        let clock = Arc::new(FakeClock(Mutex::new(0.0)));
        let dyn_clock: Arc<dyn Clock> = clock.clone();
        let model = Arc::new(Mutex::new(BenchModel::default()));
        let ecu = SimEcuPort::new(fam, variant, model, false, dyn_clock.clone());
        let fault = Arc::new(Mutex::new(start));
        let line = Line { ecu, fault: fault.clone(), clock: dyn_clock.clone(), queue: VecDeque::new(), chatter: 0x5A };
        Bench { s: Session::new(Link::new(Box::new(line), dyn_clock), families), fault, clock }
    }
    fn set(&self, f: Fault) {
        *self.fault.lock().unwrap() = f;
    }
    fn now(&self) -> f64 {
        self.clock.now()
    }
}

const SIXTEEN_V: &str = "55 B3 80 AD 08 3D";

#[test]
fn a_lead_pulled_out_mid_read_is_an_error_not_a_hang_or_a_value() {
    let mut b = Bench::new(SIXTEEN_V, Fault::None);
    assert_eq!(b.s.connect(2.0, None, None).unwrap(), State::Identified);
    let mut p = Poller::new(&b.s);
    p.poll_once(&mut b.s).unwrap();
    b.set(Fault::Unplugged);
    let t0 = b.now();
    match p.poll_once(&mut b.s) {
        Err(LinkError::Port(e)) => assert!(e.contains("device"), "{e}"),
        other => panic!("expected a port error, got {other:?}"),
    }
    // the error comes at once: the worker ends the connection and says the lead stopped working
    assert!(b.now() - t0 < 0.1);
}

#[test]
fn a_lead_that_stops_answering_goes_lost_and_comes_back() {
    // some USB adapters keep the COM port open with nothing behind it: every read times out
    let mut b = Bench::new(SIXTEEN_V, Fault::None);
    b.s.connect(2.0, None, None).unwrap();
    let mut p = Poller::new(&b.s);
    p.poll_once(&mut b.s).unwrap();
    b.set(Fault::Silent);
    for _ in 0..3 {
        let _ = p.poll_once(&mut b.s);
    }
    assert_eq!(b.s.state, State::Lost);
    b.set(Fault::None);
    let mut back = false;
    for _ in 0..6 {
        let _ = p.poll_once(&mut b.s);
        back |= b.s.state == State::Identified;
    }
    assert!(back, "still {:?}", b.s.state);
    assert_eq!(b.s.link.echo, Some(false));
}

#[test]
fn the_wrong_com_port_finds_no_ecu_and_gives_up_in_time() {
    for fault in [Fault::Silent, Fault::Chatter] {
        let mut b = Bench::new(SIXTEEN_V, fault);
        let state = b.s.connect(2.0, None, None);
        assert!(
            !matches!(state, Ok(State::Identified | State::ReadOnly)),
            "{fault:?} identified an ECU: {state:?}"
        );
        // the whole attempt is bounded: the listen window, the echo probe and the query probe
        assert!(b.now() < 60.0, "{fault:?} took {} s", b.now());
    }
}

#[test]
fn a_slow_adapter_within_the_reply_time_reads_the_same_values() {
    let mut good = Bench::new(SIXTEEN_V, Fault::None);
    good.s.connect(2.0, None, None).unwrap();
    let battery = good.s.available_reads()["battery"].clone();
    let want = good.s.read_spec(&battery).unwrap();

    let mut slow = Bench::new(SIXTEEN_V, Fault::None);
    slow.s.connect(2.0, None, None).unwrap();
    slow.set(Fault::Slow(0.15));
    for _ in 0..5 {
        assert_eq!(slow.s.read_spec(&battery).unwrap(), want);
    }
    assert_eq!(slow.s.state, State::Identified);
}

#[test]
fn a_reply_slower_than_the_reply_time_is_never_taken_for_the_next_one() {
    let mut b = Bench::new(SIXTEEN_V, Fault::None);
    b.s.connect(2.0, None, None).unwrap();
    let reads = b.s.available_reads();
    let (battery, coolant) = (reads["battery"].clone(), reads["coolant_temp"].clone());
    let (want_b, want_c) = (b.s.read_spec(&battery).unwrap(), b.s.read_spec(&coolant).unwrap());
    assert_ne!(want_b.0, want_c.0, "pick two reads with different raw values");
    // late by more than the reply time, but less than the extra wait after a timeout
    b.set(Fault::Slow(0.35));
    for _ in 0..4 {
        for (spec, want) in [(&battery, want_b), (&coolant, want_c)] {
            if let Ok(got) = b.s.read_spec(spec) {
                assert_eq!(got, want, "a late reply was read as another command's");
            }
        }
    }
}

#[test]
fn an_adapter_that_starts_echoing_is_followed() {
    let mut b = Bench::new(SIXTEEN_V, Fault::None);
    b.s.connect(2.0, None, None).unwrap();
    assert_eq!(b.s.link.echo, Some(false));
    let battery = b.s.available_reads()["battery"].clone();
    let want = b.s.read_spec(&battery).unwrap();
    b.set(Fault::Echoes);
    for _ in 0..4 {
        assert_eq!(b.s.read_spec(&battery).unwrap(), want);
    }
    assert_eq!(b.s.link.echo, Some(true));
    // and when it stops, the echo is checked again instead of every read failing
    b.set(Fault::None);
    let mut ok = 0;
    for _ in 0..6 {
        if b.s.read_spec(&battery).is_ok_and(|v| v == want) {
            ok += 1;
        }
    }
    assert!(ok >= 4, "only {ok} of 6 reads after the echo stopped");
    assert_eq!(b.s.link.echo, Some(false));
    assert_ne!(b.s.state, State::Lost);
}
