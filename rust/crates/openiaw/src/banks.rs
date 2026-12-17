//! A second ECU on its own lead, for the twin-ECU cars: the Ferrari F40 has two IAW 04F, one for each bank of
//! cylinders, and the 288 GTO two IAW 04. Each ECU has its own diagnostic plug, so each needs its own lead and
//! its own session. The second session is read only: no actuator tests, no recording, nothing but reads.
//!
//! The "Both ECUs" screen puts the two side by side, read by read, with the difference. Which bank each ECU
//! runs is set in the loom (pin 13), not sent by the ECU: on an F40 the user says which bank the first lead is
//! on, the columns are named by bank, and the three cross-bank checks (iaw_core::f40) run on the two.

use crate::worker::Event;
use crate::{App, BankRow, F40Check, MainWindow, tiles};
use iaw_core::f40::{self, Bank, BankReadings};
use iaw_core::families::Family;
use iaw_core::poller::Snapshot;
use iaw_core::session::State;
use indexmap::IndexMap;
use slint::{ComponentHandle, ModelRc, VecModel};
use std::cell::{Cell, RefCell};

#[derive(Default)]
struct Side {
    /// read -> (value in the screen's unit, unit text, family unit, fresh)
    values: IndexMap<String, (f64, String, String, bool)>,
    /// the fresh readings the F40 checks use
    readings: BankReadings,
}

#[derive(Default)]
struct Banks {
    first: Side,
    second: Side,
}

thread_local! {
    /// The second connection whose events are shown; events from an older one (still stopping) are dropped.
    static CURRENT: Cell<u64> = const { Cell::new(0) };
    static NEXT: Cell<u64> = const { Cell::new(1) };
    static BANKS: RefCell<Banks> = RefCell::new(Banks::default());
}

pub fn begin() -> u64 {
    let id = NEXT.with(|n| {
        let id = n.get();
        n.set(id + 1);
        id
    });
    CURRENT.with(|c| c.set(id));
    BANKS.with(|b| b.borrow_mut().second = Side::default());
    id
}

/// The second ECU's lead was closed by the user.
pub fn ended(app: &App) {
    CURRENT.with(|c| c.set(0));
    BANKS.with(|b| b.borrow_mut().second = Side::default());
    app.set_second_stage(0);
    app.set_second_text("".into());
    app.set_second_name("".into());
    if app.get_screen() == 7 {
        app.set_screen(0);
    }
    refresh(app);
}

pub fn apply(w: &MainWindow, id: u64, event: Event) {
    if CURRENT.with(|c| c.get()) != id {
        return;
    }
    let app = w.global::<App>();
    match event {
        Event::Stage { stage, message } => {
            app.set_second_stage(stage);
            app.set_second_unknown(stage == 3);
            app.set_second_text(
                if stage == 3 {
                    "The second ECU sent no identity it could be named from. Turn the ignition off and on to try again, or read it as an early IAW (the F40's IAW 04F reads as one): readings only.".to_string()
                } else {
                    message
                }
                .into(),
            );
        }
        Event::Identified { header, .. } => {
            app.set_second_stage(2);
            app.set_second_unknown(false);
            app.set_second_name(header.0.clone().into());
            app.set_second_text(format!("Connected to {}. Both are on the Both ECUs screen.", header.0).into());
        }
        Event::Snapshot { snap, family, frame, .. } => {
            let side = crate::display::with_families(|f| f.get(&family).map(|fam| side_from(&snap, fam, frame.as_deref())));
            if let Some(side) = side {
                BANKS.with(|b| b.borrow_mut().second = side);
                refresh(&app);
            }
        }
        Event::Stopped { error } => {
            CURRENT.with(|c| c.set(0));
            BANKS.with(|b| b.borrow_mut().second = Side::default());
            app.set_second_stage(0);
            app.set_second_name("".into());
            app.set_second_text(error.map(|e| format!("The second ECU's lead stopped: {e}")).unwrap_or_default().into());
            if app.get_screen() == 7 {
                app.set_screen(0);
            }
            refresh(&app);
        }
        // nothing else applies to the second ECU: it runs no tests and records nothing
        _ => {}
    }
}

/// The first ECU's latest snapshot (from the main display).
pub fn first(app: &App, snap: &Snapshot, fam: &Family, frame: Option<&str>) {
    let side = side_from(snap, fam, frame);
    BANKS.with(|b| b.borrow_mut().first = side);
    if app.get_second_stage() != 0 {
        refresh(app);
    }
}

pub fn first_gone(app: &App) {
    BANKS.with(|b| b.borrow_mut().first = Side::default());
    refresh(app);
}

fn side_from(snap: &Snapshot, fam: &Family, frame: Option<&str>) -> Side {
    let lost = snap.state == Some(State::Lost);
    let mut side = Side::default();
    let fresh = |n: &str| snap.values.get(n).filter(|r| !r.stale && !lost);
    let shown = |n: &str| {
        fresh(n).map(|r| tiles::display_value(r.value, &fam.data.reads.get(n).map(|s| s.unit.clone()).unwrap_or_default()).0)
    };
    side.readings = BankReadings {
        throttle_v: fresh("throttle").and_then(|r| tiles::signal_volts(&fam.id, frame, "throttle", r.raw)),
        map_mbar: shown("map"),
        coolant_c: shown("coolant_temp"),
        air_c: shown("air_temp"),
    };
    for (name, r) in &snap.values {
        // only the reads that have a tile: fault registers and raw status bytes are not compared
        if tiles::group(name).is_none() {
            continue;
        }
        let unit = fam.data.reads.get(name).map(|s| s.unit.clone()).unwrap_or_default();
        let (v, shown_unit) = tiles::display_value(r.value, &unit);
        side.values.insert(name.clone(), (v, shown_unit.to_string(), unit, !r.stale && !lost));
    }
    side
}

fn refresh(app: &App) {
    let rows = BANKS.with(|b| {
        let b = b.borrow();
        let mut names: Vec<&String> = b.first.values.keys().collect();
        for n in b.second.values.keys() {
            if !names.contains(&n) {
                names.push(n);
            }
        }
        // in the order of the live tiles
        names.sort_by_key(|n| tiles::READS.iter().position(|r| r.0 == n.as_str()).unwrap_or(usize::MAX));
        names
            .into_iter()
            .map(|n| {
                let text = |s: &Side| match s.values.get(n) {
                    None => "not read".to_string(),
                    Some((_, _, _, false)) => "no fresh reading".to_string(),
                    Some((v, _, fu, true)) => tiles::display(n, raw_of(*v, fu), fu).0,
                };
                let unit = b.first.values.get(n).or(b.second.values.get(n)).map(|x| x.1.clone()).unwrap_or_default();
                let diff = match (b.first.values.get(n), b.second.values.get(n)) {
                    (Some((a, _, fu, true)), Some((c, _, _, true))) if fu != "flag" => {
                        let decimals = tiles::decimals(n);
                        format!("{:+.decimals$}", c - a)
                    }
                    _ => String::new(),
                };
                BankRow { label: tiles::label(n).into(), first: text(&b.first).into(), second: text(&b.second).into(), diff: diff.into(), unit: unit.into() }
            })
            .collect::<Vec<_>>()
    });
    app.set_bank_rows(ModelRc::new(VecModel::from(rows)));
    show_f40(app);
}

/// The F40's bank of the first lead, from the Connect screen (None: not an F40).
pub fn first_bank(app: &App) -> Option<Bank> {
    match app.get_f40_mode() {
        1 => Some(Bank::Right),
        2 => Some(Bank::Left),
        _ => None,
    }
}

/// The column names and, on an F40, the cross-bank checks.
pub fn show_f40(app: &App) {
    let bank = first_bank(app);
    let (first, second) = match bank {
        Some(b) => (b.name().to_string(), b.other().name().to_string()),
        None => ("First lead".to_string(), "Second lead".to_string()),
    };
    app.set_bank_first_head(first.into());
    app.set_bank_second_head(second.into());
    let checks = match bank {
        None => Vec::new(),
        Some(b) => BANKS.with(|banks| {
            let banks = banks.borrow();
            let (right, left) = if b == Bank::Right { (&banks.first, &banks.second) } else { (&banks.second, &banks.first) };
            f40::checks(&right.readings, &left.readings)
                .into_iter()
                .map(|c| F40Check {
                    name: c.name.into(),
                    level: match c.level {
                        f40::Level::Good => 0,
                        f40::Level::Warn => 1,
                        f40::Level::Fault => 2,
                        f40::Level::NoData => 3,
                    },
                    text: c.text.into(),
                    source: c.source.into(),
                })
                .collect()
        }),
    };
    app.set_f40_checks(ModelRc::new(VecModel::from(checks)));
}

/// back to the family file's unit, for tiles::display (only mmHg is converted on screen)
fn raw_of(shown: f64, family_unit: &str) -> f64 {
    if family_unit == "mmHg" { shown / tiles::MMHG_TO_MBAR } else { shown }
}
