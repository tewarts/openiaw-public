//! The core against the simulated ECU, as the app runs it: connect, identify, poll, decode faults.

use iaw_core::families::{Families, builtin_families};
use iaw_core::idframe::parse_frame;
use iaw_core::link::{Clock, Link};
use iaw_core::poller::Poller;
use iaw_core::session::{IdSource, Session, State};
use iaw_sim::{BenchModel, SimEcuPort};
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

fn session(frame: &str, echo: bool) -> (Session, Arc<Mutex<BenchModel>>) {
    let families: Arc<Families> = Arc::new(builtin_families().unwrap());
    let frame = parse_frame(frame).unwrap();
    let fam = families.values().find(|f| f.variant_for(&frame).is_some()).unwrap();
    let variant = fam.variant_for(&frame).unwrap();
    let clock: Arc<dyn Clock> = Arc::new(FakeClock(Mutex::new(0.0)));
    let model = Arc::new(Mutex::new(BenchModel::default()));
    let port = SimEcuPort::new(fam, variant, model.clone(), echo, clock.clone());
    (Session::new(Link::new(Box::new(port), clock), families.clone()), model)
}

#[test]
fn integrale_16v_identifies_from_its_burst() {
    for echo in [false, true] {
        let (mut s, _) = session("55 B3 80 AD 08 3D", echo);
        assert_eq!(s.connect(2.0, None, None).unwrap(), State::Identified);
        assert_eq!(s.id_source, Some(IdSource::Burst));
        assert_eq!(s.link.echo, Some(echo));
        assert!(s.variant().unwrap().label.contains("90K-9B"));
    }
}

#[test]
fn evo2_identifies_by_query() {
    let (mut s, _) = session("55 CD 85 08 13 C2", false);
    assert_eq!(s.connect(0.3, None, None).unwrap(), State::Identified);
    assert_eq!(s.id_source, Some(IdSource::Query));
    assert_eq!(s.family().unwrap().id, "iaw-p8-cd85");
}

#[test]
fn live_values_follow_the_bench() {
    let (mut s, model) = session("55 B3 80 AD 08 3D", false);
    s.connect(2.0, None, None).unwrap();
    {
        let mut m = model.lock().unwrap();
        m.rpm = 3000.0;
        m.ect_c = 85.0;
    }
    let mut p = Poller::new(&s);
    let clock = s.link.clock().clone();
    let mut snap = p.poll_once(&mut s).unwrap();
    for _ in 0..16 {
        clock.sleep(0.25); // the fault registers are read once a second, and confirmed after three agreeing reads
        snap = p.poll_once(&mut s).unwrap();
    }
    let v = |n: &str| snap.values[n].value;
    assert!((v("rpm") - 3000.0).abs() < 15.0, "rpm {}", v("rpm"));
    assert!((v("coolant_temp") - 85.0).abs() < 2.0, "coolant {}", v("coolant_temp"));
    assert!((v("battery") - 13.85).abs() < 0.2, "battery {}", v("battery"));
    assert!(snap.values.values().all(|r| !r.stale));
    assert!(snap.faults_confirmed);
    assert!(snap.faults.is_empty(), "{:?}", snap.faults);
    assert!(snap.status.iter().any(|s| s.starts_with("ECU in diagnostic mode")));
}

#[test]
fn a_shorted_throttle_shows_after_three_reads_with_its_reason() {
    let (mut s, model) = session("55 B3 80 AD 08 3D", false);
    s.connect(2.0, None, None).unwrap();
    model.lock().unwrap().shorted.insert("throttle".into(), true);
    let mut p = Poller::new(&s);
    let first = p.poll_once(&mut s).unwrap();
    assert!(!first.faults_confirmed, "one read is never enough");
    let clock = s.link.clock().clone();
    clock.sleep(1.0);
    let second = p.poll_once(&mut s).unwrap();
    assert!(!second.faults_confirmed, "the factory tester waits for three passes");
    clock.sleep(1.0);
    let snap = p.poll_once(&mut s).unwrap();
    assert!(snap.faults_confirmed);
    let throttle = snap.faults.iter().find(|f| f.name == "Throttle sensor").expect("throttle fault");
    assert!(throttle.reason.as_deref().unwrap().contains("stuck low"));
    assert!(snap.flags.contains_key("throttle"));
}

#[test]
fn evo2_fault_held_two_seconds_is_stored() {
    let (mut s, model) = session("55 CD 85 08 13 C2", false);
    s.connect(0.3, None, None).unwrap();
    model.lock().unwrap().injected_faults.insert("Coolant temperature sensor".into());
    let mut p = Poller::new(&s);
    let clock = s.link.clock().clone();
    let mut snap = p.poll_once(&mut s).unwrap();
    for _ in 0..5 {
        clock.sleep(1.0);
        snap = p.poll_once(&mut s).unwrap();
    }
    let views: Vec<&str> =
        snap.faults.iter().filter(|f| f.name == "Coolant temperature sensor").map(|f| f.view.as_str()).collect();
    assert!(views.contains(&"active") && views.contains(&"stored"), "{views:?}");
}

#[test]
fn pulling_the_lead_goes_lost_then_recovers() {
    // an unknown ECU code in a known family: reads only
    let (mut s, _) = session("55 B3 80 08 07 97", false); // 8v: read table ends at 0x11
    s.connect(2.0, None, None).unwrap();
    assert_eq!(s.state, State::Identified);
    // past the 8v table the ECU does not answer: three timeouts make Lost
    let spec = s.family().unwrap().data.reads["map_3bar"].clone();
    for _ in 0..3 {
        assert!(s.read_spec(&spec).is_err());
    }
    assert_eq!(s.state, State::Lost);
    let battery = s.available_reads()["battery"].clone();
    // one good reply could be noise: it takes three in a row to come back
    for _ in 0..2 {
        s.read_spec(&battery).unwrap();
        assert_eq!(s.state, State::Lost);
    }
    s.read_spec(&battery).unwrap();
    assert_eq!(s.state, State::Identified);
}
