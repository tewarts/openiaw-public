//! A raw capture of a real session with the simulated ECU, read back: every exchange is named in the car's terms.

use iaw_core::capread::{self, Dir, Protocol};
use iaw_core::capture::CapturePort;
use iaw_core::families::{Families, builtin_families};
use iaw_core::idframe::parse_frame;
use iaw_core::link::{Clock, Link, Port};
use iaw_core::poller::Poller;
use iaw_core::session::{Session, State};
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

#[test]
fn a_capture_of_the_16v_reads_back_with_names_and_values() {
    let families: Arc<Families> = Arc::new(builtin_families().unwrap());
    let frame = parse_frame("55 B3 80 AD 08 3D").unwrap();
    let fam = families.values().find(|f| f.variant_for(&frame).is_some()).unwrap();
    let variant = fam.variant_for(&frame).unwrap();
    let clock: Arc<dyn Clock> = Arc::new(FakeClock(Mutex::new(0.0)));
    let ecu = SimEcuPort::new(fam, variant, Arc::new(Mutex::new(BenchModel::default())), true, clock.clone());
    let dir = std::env::temp_dir().join(format!("openiaw-capread-{}", std::process::id()));
    let path = dir.join("capture.txt");
    let _ = std::fs::remove_file(&path);
    let port: Box<dyn Port> = Box::new(CapturePort::new(Box::new(ecu), &path, "COM9", &["connection IAW".into()]).map_err(|(e, _)| e).unwrap());
    let mut s = Session::new(Link::new(port, clock), families.clone());
    assert_eq!(s.connect(2.0, None, None).unwrap(), State::Identified);
    let mut p = Poller::new(&s);
    p.poll_once(&mut s).unwrap();
    drop(p);
    drop(s);

    let text = std::fs::read_to_string(&path).unwrap();
    if let Some(keep) = std::env::var_os("OPENIAW_KEEP_CAPTURE") {
        // a real capture for the capture window's screen check
        std::fs::write(keep, &text).unwrap();
    }
    let c = capread::read(&text, Some(&families)).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(c.protocol, Protocol::Iaw);
    assert_eq!(c.port, "COM9");
    assert!(c.summary.iter().any(|l| l.contains("echo")), "{:?}", c.summary);
    assert!(c.summary.iter().any(|l| l.contains("55 B3 80 AD 08 3D")), "{:?}", c.summary);
    let id = c.rows.iter().find(|r| r.meaning.starts_with("ID frame")).expect("the ID frame");
    assert!(id.meaning.contains(&fam.data.label), "{}", id.meaning);
    let reads = c.rows.iter().filter(|r| r.dir == Dir::Sent && r.meaning.starts_with("Read ")).count();
    let values = c.rows.iter().filter(|r| r.dir == Dir::Received && r.meaning.starts_with("Reply ") && r.meaning.contains(" = ")).count();
    assert!(reads >= 5, "{}", capread::to_text(&c));
    assert!(values >= 5, "{}", capread::to_text(&c));
    assert!(c.rows.iter().any(|r| r.meaning.contains("high byte the same again: rpm = ")), "{}", capread::to_text(&c));
    assert!(c.rows.iter().all(|r| !r.warn), "{}", capread::to_text(&c));
}
