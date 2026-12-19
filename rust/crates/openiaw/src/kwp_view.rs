//! The KWP2000 screen: the later Marelli ECUs (59M, 5AM, 5SM, MIU1, MIU G3), on their own lead and their own
//! session, apart from the early-IAW connection. It reads the identity, the values of the chosen family's map
//! and the fault list. Two things change the ECU, each behind its own confirmation: Clear faults, and the actuator
//! tests (iaw_core::kwp::run_test: engine stopped, a fixed run, the stop confirmed by the ECU).

use crate::{App, KwpFact, KwpFault, KwpRow, KwpTestRow, MainWindow, strings};
use iaw_core::kwp::{self, Init, KwpFamily, KwpLink};
use iaw_core::link::{Clock, Port, SerialLine, SystemClock, open_port};
use iaw_sim::kwp::KwpSimPort;
use slint::{ComponentHandle, ModelRc, VecModel, Weak};
use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::time::{Duration, Instant};

const SIMULATOR: &str = "Simulator: IAW 5AM-style ECU (KWP2000)";
const FAULTS_EVERY: Duration = Duration::from_secs(5);

enum Cmd {
    Clear,
    /// a test, and whether the user ticked that the cylinders are cleared
    Test(usize, bool),
}

/// An injector test ran and the cylinders are not confirmed cleared; kept for the whole run of the program.
static FUEL_IN_CYLINDERS: AtomicBool = AtomicBool::new(false);

struct Running {
    commands: Sender<Cmd>,
    cancel: Arc<AtomicBool>,
    stop_test: Arc<AtomicBool>,
    sim_engine: Arc<AtomicBool>,
}

thread_local! {
    static RUNNING: RefCell<Option<Running>> = const { RefCell::new(None) };
    static THREAD: RefCell<Option<std::thread::JoinHandle<()>>> = const { RefCell::new(None) };
    static PORTS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

pub fn setup(app: &App) {
    app.set_kwp_families(strings(KwpFamily::ALL.iter().map(|f| f.label().to_string())));
    app.set_kwp_test_running(-1);
    app.set_kwp_test_confirm(-1);
    app.set_kwp_sim_engine(true);
    fill_ports(app);
}

fn test_rows(family: KwpFamily) -> Vec<KwpTestRow> {
    family
        .tests()
        .iter()
        .map(|t| KwpTestRow {
            label: t.label.into(),
            lid: format!("30 {:02X} 07", t.lid).into(),
            watch: t.watch.into(),
            run: format!("{:.0} s", t.run_s).into(),
            fuel: t.fuel,
            spark: t.spark(),
        })
        .collect()
}

pub fn run_test(app: &App, index: i32) {
    app.set_kwp_test_confirm(-1);
    // the experimental tests stay off until the user switches them on
    if !crate::prefs::tests_opted_in() {
        return;
    }
    // one test at a time, and only one the screen offers
    if app.get_kwp_test_running() >= 0 || index < 0 || index as usize >= slint::Model::row_count(&app.get_kwp_tests()) {
        return;
    }
    RUNNING.with(|r| {
        if let Some(r) = r.borrow().as_ref() {
            r.stop_test.store(false, Ordering::Relaxed);
            let _ = r.commands.send(Cmd::Test(index as usize, app.get_kwp_cylinders_ticked()));
            app.set_kwp_cylinders_ticked(false);
            app.set_kwp_test_running(index);
            app.set_kwp_test_progress(0.0);
            app.set_kwp_test_note("Checking the engine is stopped...".into());
        }
    });
}

pub fn stop_test() {
    RUNNING.with(|r| {
        if let Some(r) = r.borrow().as_ref() {
            r.stop_test.store(true, Ordering::Relaxed);
        }
    });
}

pub fn sim_engine(on: bool) {
    RUNNING.with(|r| {
        if let Some(r) = r.borrow().as_ref() {
            r.sim_engine.store(on, Ordering::Relaxed);
        }
    });
}

pub fn fill_ports(app: &App) {
    let ports = SerialLine::available();
    let mut items = vec![SIMULATOR.to_string()];
    items.extend(ports.iter().cloned());
    PORTS.with(|p| *p.borrow_mut() = ports);
    app.set_kwp_ports(strings(items));
}

pub fn connect(w: &MainWindow, busy_ports: &[String]) {
    let app = w.global::<App>();
    if RUNNING.with(|r| r.borrow().is_some()) {
        return;
    }
    let index = app.get_kwp_port_index().max(0) as usize;
    let family = KwpFamily::ALL[(app.get_kwp_family_index().max(0) as usize).min(KwpFamily::ALL.len() - 1)];
    let init = if app.get_kwp_slow_init() { Init::Slow } else { Init::Fast };
    let port_name = if index == 0 { None } else { PORTS.with(|p| p.borrow().get(index - 1).cloned()) };
    if index > 0 && port_name.is_none() {
        app.set_kwp_status("Choose a lead first.".into());
        return;
    }
    if let Some(p) = &port_name
        && busy_ports.contains(p)
    {
        app.set_kwp_status("That lead is in use by the early-IAW connection. Disconnect it there first, or pick another lead.".into());
        return;
    }
    let (tx, rx) = channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let stop_test = Arc::new(AtomicBool::new(false));
    let engine = Arc::new(AtomicBool::new(app.get_kwp_sim_engine()));
    RUNNING.with(|r| {
        *r.borrow_mut() = Some(Running { commands: tx, cancel: cancel.clone(), stop_test: stop_test.clone(), sim_engine: engine.clone() })
    });
    app.set_kwp_tests(ModelRc::new(VecModel::from(test_rows(family))));
    app.set_kwp_test_running(-1);
    app.set_kwp_test_confirm(-1);
    app.set_kwp_test_note("".into());
    app.set_kwp_stage(1);
    app.set_kwp_cylinders_uncleared(FUEL_IN_CYLINDERS.load(Ordering::Relaxed));
    app.set_kwp_simulated(port_name.is_none());
    app.set_kwp_status(
        format!(
            "Waking the ECU on {} ({})...",
            port_name.as_deref().unwrap_or("the simulator"),
            if init == Init::Fast { "fast init" } else { "5-baud init, about 2 s" }
        )
        .into(),
    );
    app.set_kwp_faults(ModelRc::new(VecModel::from(Vec::<KwpFault>::new())));
    app.set_kwp_rows(ModelRc::new(VecModel::from(Vec::<KwpRow>::new())));
    app.set_kwp_facts(ModelRc::new(VecModel::from(Vec::<KwpFact>::new())));
    let weak = w.as_weak();
    let thread = std::thread::Builder::new()
        .name("kwp-worker".into())
        .spawn(move || {
            let result = run(&weak, port_name, family, init, &rx, &cancel, &stop_test, engine);
            let _ = weak.upgrade_in_event_loop(move |w| {
                RUNNING.with(|r| *r.borrow_mut() = None);
                let app = w.global::<App>();
                app.set_kwp_stage(0);
                app.set_kwp_confirm_clear(false);
                app.set_kwp_test_running(-1);
                app.set_kwp_test_confirm(-1);
                // the last ECU's values and identity do not stay on screen as if current
                app.set_kwp_rows(ModelRc::new(VecModel::from(Vec::<KwpRow>::new())));
                app.set_kwp_facts(ModelRc::new(VecModel::from(Vec::<KwpFact>::new())));
                app.set_kwp_fault_note("".into());
                app.set_kwp_status(
                    match result {
                        Ok(()) => "Disconnected.".to_string(),
                        Err(e) => format!("Stopped: {e}"),
                    }
                    .into(),
                );
            });
        })
        .expect("start the KWP2000 worker");
    THREAD.with(|t| *t.borrow_mut() = Some(thread));
}

/// The program is closing: a running output test is stopped (30 LID 00) and the worker given `limit` to end.
pub fn shutdown(limit: std::time::Duration) {
    RUNNING.with(|r| {
        if let Some(r) = r.borrow().as_ref() {
            r.stop_test.store(true, Ordering::Relaxed);
            r.cancel.store(true, Ordering::Relaxed);
        }
    });
    if let Some(t) = THREAD.with(|t| t.borrow_mut().take()) {
        let until = std::time::Instant::now() + limit;
        while !t.is_finished() && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
}

pub fn disconnect() {
    RUNNING.with(|r| {
        if let Some(r) = r.borrow().as_ref() {
            r.cancel.store(true, Ordering::Relaxed);
        }
    });
}

pub fn clear_confirmed(app: &App) {
    app.set_kwp_confirm_clear(false);
    RUNNING.with(|r| {
        if let Some(r) = r.borrow().as_ref() {
            let _ = r.commands.send(Cmd::Clear);
        }
    });
    app.set_kwp_fault_note("Clearing the fault memory...".into());
}

fn post(weak: &Weak<MainWindow>, f: impl FnOnce(&App) + Send + 'static) {
    let _ = weak.upgrade_in_event_loop(move |w| f(&w.global::<App>()));
}

// the worker's whole context, each piece used apart: a struct for them would only be unpacked again
#[allow(clippy::too_many_arguments)]
fn run(
    weak: &Weak<MainWindow>,
    port_name: Option<String>,
    family: KwpFamily,
    init: Init,
    commands: &Receiver<Cmd>,
    cancel: &AtomicBool,
    stop_test: &AtomicBool,
    sim_engine: Arc<AtomicBool>,
) -> Result<(), String> {
    let clock: Arc<dyn Clock> = SystemClock::shared();
    let port: Box<dyn Port> = match &port_name {
        None => Box::new(KwpSimPort::new(clock.clone(), false).with_engine(sim_engine)),
        Some(name) => crate::capture::wrap(open_port(name).map_err(|e| format!("{name} could not be opened: {e}"))?, name, "KWP2000").0,
    };
    let mut link = KwpLink::connect(port, clock, init).map_err(|e| format!("no session with the ECU: {e}"))?;
    let (raw_id, id_text) = kwp::read_identity(&mut link).unwrap_or_default();
    let mut facts = vec![
        fact("Lead", port_name.as_deref().unwrap_or("Simulator: nothing is sent to any ECU"), false),
        fact("Protocol", "KWP2000 (ISO 14230), 10400 baud", false),
        fact("Wake-up", if init == Init::Fast { "fast init" } else { "5-baud init (address 0x33)" }, false),
        fact("Value map", family.label(), false),
        fact("Lead echo", if link.echo { "single-wire lead (echoes)" } else { "two-wire lead (no echo)" }, false),
    ];
    if let Some((a, b)) = link.key_bytes {
        facts.push(fact("Key bytes", &format!("{a:02X} {b:02X}"), true));
    }
    facts.push(fact("ECU identification", if id_text.is_empty() { "not given" } else { &id_text }, false));
    if !raw_id.is_empty() {
        facts.push(fact("Identification bytes", &kwp::hex(&raw_id), true));
    }
    // some ECUs carry the bike's or car's VIN in their identification: shown when one is there, never asked for
    if let Some(vin) = iaw_core::vin::find_in(&id_text) {
        facts.push(fact("VIN in the identification", &vin, true));
        for l in iaw_core::vin::decode(&vin).into_iter().filter(|l| l.label != "Serial") {
            facts.push(fact(&format!("VIN {}", l.label.to_lowercase()), &l.value, false));
        }
    }
    post(weak, move |app| {
        app.set_kwp_stage(2);
        app.set_kwp_status("Connected. Reading the values and the fault memory.".into());
        app.set_kwp_facts(ModelRc::new(VecModel::from(facts)));
    });

    let values = family.values();
    let mut latest: Vec<Option<String>> = vec![None; values.len()];
    let mut last_faults: Option<Instant> = None;
    while !cancel.load(Ordering::Relaxed) {
        match commands.try_recv() {
            Ok(Cmd::Clear) => {
                let note = match kwp::clear_dtcs(&mut link) {
                    Ok(()) => "Fault memory cleared. Turn the ignition off and on to finish, as IAWDiag asks.".to_string(),
                    Err(e) => format!("The ECU did not clear its faults: {e}"),
                };
                post(weak, move |app| app.set_kwp_fault_note(note.into()));
                last_faults = None;
            }
            Ok(Cmd::Test(i, cleared)) => {
                if let Some(test) = family.tests().get(i).copied() {
                    if let Some(why) = kwp::spark_refusal(&test, FUEL_IN_CYLINDERS.load(Ordering::Relaxed), cleared) {
                        let note = kwp::KwpTestEnd::Refused(why).words(&test);
                        post(weak, move |app| {
                            app.set_kwp_test_running(-1);
                            app.set_kwp_test_note(note.into());
                        });
                        continue;
                    }
                    if test.spark() && cleared {
                        FUEL_IN_CYLINDERS.store(false, Ordering::Relaxed);
                    }
                    let weak2 = weak.clone();
                    let mut last = -1.0;
                    let end = kwp::run_test(&mut link, &test, &|| stop_test.load(Ordering::Relaxed) || cancel.load(Ordering::Relaxed), &mut |t| {
                        if t - last >= 0.2 || t >= test.run_s {
                            last = t;
                            let p = (t / test.run_s) as f32;
                            let note = format!("{} on: {t:.1} of {:.0} s. Watch for {}.", test.label, test.run_s, test.watch);
                            post(&weak2, move |app| {
                                app.set_kwp_test_progress(p);
                                app.set_kwp_test_note(note.into());
                            });
                        }
                    });
                    // anything but a refusal or the ECU's own no may have opened an injector
                    if test.fuel && !matches!(end, kwp::KwpTestEnd::Refused(_) | kwp::KwpTestEnd::Rejected(_)) {
                        FUEL_IN_CYLINDERS.store(true, Ordering::Relaxed);
                    }
                    let uncleared = FUEL_IN_CYLINDERS.load(Ordering::Relaxed);
                    let note = end.words(&test);
                    post(weak, move |app| {
                        app.set_kwp_test_running(-1);
                        app.set_kwp_test_note(note.into());
                        app.set_kwp_cylinders_uncleared(uncleared);
                    });
                }
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => break,
        }
        let mut answered = false;
        for (i, v) in values.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let r = kwp::read_value(&mut link, v);
            answered |= !matches!(r, Err(kwp::KwpError::Timeout(_)));
            latest[i] = match r {
                Ok((_, x)) => Some(format!("{x:.*}", v.decimals)),
                Err(kwp::KwpError::Negative { code, .. }) => Some(format!("not on this ECU ({})", kwp::negative_text(code))),
                Err(kwp::KwpError::Port(e)) => return Err(format!("the lead stopped working: {e}")),
                Err(_) => None,
            };
        }
        let rows: Vec<KwpRow> = values
            .iter()
            .zip(&latest)
            .map(|(v, x)| KwpRow {
                label: v.label.into(),
                value: x.clone().unwrap_or_else(|| "--".into()).into(),
                unit: v.unit.into(),
                lid: format!("0x{:02X}", v.lid).into(),
            })
            .collect();
        if !answered && !cancel.load(Ordering::Relaxed) {
            // the ECU has dropped the session (an ignition cycle after Clear faults, a loose plug): wake it again
            let rows: Vec<KwpRow> = Vec::new();
            post(weak, move |app| {
                app.set_kwp_rows(ModelRc::new(VecModel::from(rows)));
                app.set_kwp_status("No reply from the ECU: the session was lost. Waking it again (ignition on, lead plugged in)...".into());
            });
            latest.iter_mut().for_each(|x| *x = None);
            match link.wake() {
                Ok(()) => post(weak, |app| app.set_kwp_status("Connected again. Reading the values and the fault memory.".into())),
                Err(kwp::KwpError::Port(e)) => return Err(format!("the lead stopped working: {e}")),
                Err(e) => {
                    post(weak, move |app| app.set_kwp_status(format!("Lost: the ECU does not answer ({e}). Trying again; check the ignition and the lead, or Disconnect.").into()));
                    clock_sleep_cancelable(cancel, 2.0);
                }
            }
            last_faults = None;
            continue;
        }
        let stats = format!("{} requests, {} timeouts", link.requests, link.timeouts);
        post(weak, move |app| {
            app.set_kwp_rows(ModelRc::new(VecModel::from(rows)));
            app.set_kwp_stats(stats.into());
        });
        if last_faults.is_none_or(|t| t.elapsed() >= FAULTS_EVERY) {
            last_faults = Some(Instant::now());
            match kwp::read_dtcs(&mut link) {
                Ok(list) => {
                    let rows: Vec<KwpFault> = list
                        .iter()
                        .map(|d| KwpFault {
                            code: d.code.clone().into(),
                            description: if d.description().is_empty() { "No description in IAWDiag's list".into() } else { d.description().into() },
                            state: d.state().into(),
                            status: format!("status 0x{:02X}", d.status).into(),
                            present: (d.status >> 5) & 0b11 == 0b11,
                        })
                        .collect();
                    post(weak, move |app| app.set_kwp_faults(ModelRc::new(VecModel::from(rows))));
                }
                Err(kwp::KwpError::Port(e)) => return Err(format!("the lead stopped working: {e}")),
                Err(e) => post(weak, move |app| app.set_kwp_fault_note(format!("The fault list could not be read: {e}").into())),
            }
        }
        let _ = link.keep_alive();
    }
    link.close();
    Ok(())
}

fn fact(label: &str, value: &str, mono: bool) -> KwpFact {
    KwpFact { label: label.into(), value: value.into(), mono }
}

fn clock_sleep_cancelable(cancel: &AtomicBool, seconds: f64) {
    let until = Instant::now() + Duration::from_secs_f64(seconds);
    while Instant::now() < until && !cancel.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(50));
    }
}
