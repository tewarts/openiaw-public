//! The actuator test runner against the simulated ECU: the interlock, the byte sequence on the wire, the ways a
//! test ends, and the faults read before and after.

use iaw_core::actuator::{Outcome, TestRunner};
use iaw_core::families::{Families, builtin_families};
use iaw_core::idframe::parse_frame;
use iaw_core::link::{Clock, Link};
use iaw_core::poller::Poller;
use iaw_core::session::{Session, State};
use iaw_sim::{BenchModel, SimEcuPort};
use std::cell::Cell;
use std::sync::{Arc, Mutex};

struct FakeClock(Mutex<f64>);
impl Clock for FakeClock {
    fn now(&self) -> f64 {
        *self.0.lock().unwrap()
    }
    fn sleep(&self, s: f64) {
        *self.0.lock().unwrap() += s.max(0.0);
    }
}

const V16: &str = "55 B3 80 AD 08 3D";
const EVO2: &str = "55 CD 85 08 13 C2";

fn session(frame: &str, echo: bool) -> (Session, Arc<Mutex<BenchModel>>) {
    let families: Arc<Families> = Arc::new(builtin_families().unwrap());
    let frame = parse_frame(frame).unwrap();
    let fam = families.values().find(|f| f.variant_for(&frame).is_some()).unwrap();
    let variant = fam.variant_for(&frame).unwrap();
    let clock: Arc<dyn Clock> = Arc::new(FakeClock(Mutex::new(0.0)));
    let model = Arc::new(Mutex::new(BenchModel::default()));
    let port = SimEcuPort::new(fam, variant, model.clone(), echo, clock.clone());
    let mut s = Session::new(Link::new(Box::new(port), clock), families.clone());
    s.connect(2.0, None, None).unwrap();
    assert_eq!(s.state, State::Identified);
    (s, model)
}

fn run(runner: &mut TestRunner, s: &mut Session, id: &str) -> iaw_core::actuator::TestResult {
    runner.run(s, id, &|| false, &mut |_, _| {})
}

#[test]
fn fuel_pump_runs_and_the_ecu_ends_it() {
    for echo in [false, true] {
        let (mut s, model) = session(V16, echo);
        let mut runner = TestRunner::default();
        let r = run(&mut runner, &mut s, "fuel_pump");
        assert_eq!(r.outcome, Outcome::Completed, "{}", r.detail);
        assert!(r.stopped);
        assert_eq!(r.ended_by, Some("ecu"));
        assert!(!r.stop_sent, "a test the ECU ended needs no 0xFF from us");
        assert!((r.run_s.unwrap() - 30.06).abs() < 0.2, "{:?}", r.run_s);
        assert_eq!(model.lock().unwrap().test_bytes, vec![0x80], "the test byte goes out once");
        assert_eq!(model.lock().unwrap().running_test, None);
    }
}

#[test]
fn evo2_unlocks_with_aa_and_the_ecus_ff_ends_it() {
    let (mut s, model) = session(EVO2, false);
    let mut runner = TestRunner::default();
    let r = run(&mut runner, &mut s, "vae");
    assert_eq!(r.outcome, Outcome::Completed, "{}", r.detail);
    assert_eq!(r.unlock_echo, Some(false), "the simulated P8 does not echo 0xAA");
    assert_eq!(model.lock().unwrap().test_bytes, vec![0xAA, 0x83]);
}

#[test]
fn engine_turning_is_refused_with_nothing_sent() {
    let (mut s, model) = session(V16, false);
    model.lock().unwrap().rpm = 850.0;
    let r = run(&mut TestRunner::default(), &mut s, "fuel_pump");
    assert_eq!(r.outcome, Outcome::Refused);
    assert!(r.detail.contains("engine turning"), "{}", r.detail);
    assert!(model.lock().unwrap().test_bytes.is_empty());
}

#[test]
fn low_battery_is_refused() {
    let (mut s, model) = session(V16, false);
    model.lock().unwrap().batt_v = 10.4;
    let r = run(&mut TestRunner::default(), &mut s, "ignition");
    assert_eq!(r.outcome, Outcome::Refused);
    assert!(r.detail.contains("battery"), "{}", r.detail);
    assert!(model.lock().unwrap().test_bytes.is_empty());
}

#[test]
fn a_hand_picked_ecu_gets_no_tests() {
    let families: Arc<Families> = Arc::new(builtin_families().unwrap());
    let (mut s, model) = session(V16, false);
    s.manual_pick("iaw-early-b380", Some(0)).unwrap();
    assert_ne!(s.state, State::Identified);
    let r = run(&mut TestRunner::default(), &mut s, "fuel_pump");
    assert_eq!(r.outcome, Outcome::Refused);
    assert!(r.detail.contains("not positively identified"), "{}", r.detail);
    assert!(model.lock().unwrap().test_bytes.is_empty());
    drop(families);
}

#[test]
fn disabled_and_unknown_tests_are_refused() {
    let (mut s, model) = session(EVO2, false);
    let r = run(&mut TestRunner::default(), &mut s, "co_adjustment");
    assert_eq!(r.outcome, Outcome::Refused);
    assert!(r.detail.contains("disabled"), "{}", r.detail);
    let r = run(&mut TestRunner::default(), &mut s, "launch_missiles");
    assert_eq!(r.outcome, Outcome::Refused);
    assert!(model.lock().unwrap().test_bytes.is_empty());
}

#[test]
fn ignition_after_injectors_waits_for_the_cylinders() {
    let (mut s, model) = session(V16, false);
    let mut runner = TestRunner::default();
    assert!(run(&mut runner, &mut s, "injectors").ok());
    assert!(runner.cylinders_need_clearing);
    let r = run(&mut runner, &mut s, "ignition");
    assert_eq!(r.outcome, Outcome::Refused);
    assert!(r.detail.contains("cylinders"), "{}", r.detail);
    runner.confirm_cylinders_cleared();
    assert!(run(&mut runner, &mut s, "ignition").ok());
    assert_eq!(model.lock().unwrap().test_bytes, vec![0x81, 0x82]);
}

#[test]
fn abort_sends_ff_and_the_ecu_confirms() {
    let (mut s, model) = session(V16, false);
    let polls = Cell::new(0);
    let r = TestRunner::default().run(
        &mut s,
        "fuel_pump",
        &|| {
            polls.set(polls.get() + 1);
            polls.get() > 20
        },
        &mut |_, _| {},
    );
    assert_eq!(r.outcome, Outcome::Aborted);
    assert!(r.stop_sent && r.stopped);
    assert_eq!(model.lock().unwrap().test_bytes, vec![0x80, 0xFF]);
    assert_eq!(model.lock().unwrap().running_test, None);
}

#[test]
fn evo2_clear_reports_what_it_removed() {
    let (mut s, model) = session(EVO2, false);
    model.lock().unwrap().injected_faults.insert("Coolant temperature sensor".into());
    let mut p = Poller::new(&s);
    let clock = s.link.clock().clone();
    for _ in 0..4 {
        p.poll_once(&mut s).unwrap();
        clock.sleep(1.0);
    }
    model.lock().unwrap().injected_faults.clear();
    for _ in 0..2 {
        p.poll_once(&mut s).unwrap();
        clock.sleep(1.0);
    }
    let r = run(&mut TestRunner::default(), &mut s, "clear_faults");
    assert_eq!(r.outcome, Outcome::Completed, "{}", r.detail);
    assert!(r.cleared.iter().any(|f| f.starts_with("Coolant temperature sensor")), "{:?}", r.cleared);
    assert!(r.remaining.is_empty(), "{:?}", r.remaining);
    assert!(r.detail.contains("stored faults cleared"), "{}", r.detail);
}

#[test]
fn progress_reports_the_test_time() {
    let (mut s, _) = session(V16, false);
    let mut last = (0.0, 0.0);
    TestRunner::default().run(&mut s, "vae", &|| false, &mut |e, d| last = (e, d));
    assert!((last.1 - 4.96).abs() < 1e-9);
    assert!(last.0 > 4.0 && last.0 <= 4.96, "{last:?}");
}

#[test]
fn abort_before_anything_is_sent_raises_no_ignition_warning() {
    let (mut s, model) = session(V16, false);
    let r = TestRunner::default().run(&mut s, "fuel_pump", &|| true, &mut |_, _| {});
    assert_eq!(r.outcome, Outcome::Aborted);
    assert!(!r.sent, "{}", r.detail);
    assert!(!r.may_still_run(), "nothing was sent, so nothing can still be running");
    assert!(model.lock().unwrap().test_bytes.is_empty());
}
