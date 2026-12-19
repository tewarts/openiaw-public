//! The Workshop screen (ports of the former Python version's ui/idle_wizard.py, ui/wiring_check.py and tabs/pinout.py):
//! the idle set-up and the wiring check, one step at a time with the live values that go with each step, and the
//! 35-pin reference with what the ECU reports on each pin. Nothing here sends anything to the ECU.

use crate::reference::{IdleStep, PinRow, WiringStep, reference};
use crate::{App, CheckLine2, LiveLine, MeasureLine, PinLine, StepLine, SummaryLine, TargetBar, strings, tiles};
use iaw_core::families::Family;
use iaw_core::poller::Snapshot;
use iaw_core::session::State;
use slint::{ModelRc, VecModel};
use std::cell::RefCell;
use std::collections::HashMap;

/// The early IAW's status bit 0x10 bit 3.
const THROTTLE_CLOSED_STATUS: &str = "Throttle closed (at or below learned idle)";
/// The band around a single figure (the manual's "about 900 rpm"): the manual gives no tolerance, this is the
/// program's, as in the former Python version.
const TOLERANCE: f64 = 25.0;
const RESULTS: [(&str, &str); 3] = [("ok", "As expected"), ("fault", "Out of range"), ("skip", "Not checked")];
const PIN_TABLES: [(&str, &str); 2] = [("delta", "Delta"), ("f40", "Ferrari F40")];

#[derive(Default)]
struct Guides {
    section: usize,
    idle: usize,
    idle_checks: HashMap<usize, Vec<bool>>,
    /// the base idle kept when leaving the bypass step
    recorded_rpm: Option<f64>,
    wiring: usize,
    /// step key -> (result, note)
    results: HashMap<String, (Option<usize>, String)>,
    copied: bool,
    pin_table: usize,
    pin_query: String,
    pin_selected: Option<String>,
}

thread_local! {
    static G: RefCell<Guides> = RefCell::new(Guides::default());
}

/// What the screens know of the engine now: the family, its frame and the latest snapshot.
type Now<'a> = Option<(&'a Family, Option<&'a str>, &'a Snapshot)>;

fn lost(snap: &Snapshot) -> bool {
    snap.state == Some(State::Lost)
}

fn fresh_rpm(now: Now) -> Option<f64> {
    let (_, _, snap) = now?;
    if lost(snap) {
        return None;
    }
    snap.values.get("rpm").filter(|r| !r.stale).map(|r| r.value)
}

fn has_status(fam: &Family, name: &str) -> bool {
    fam.data.faults.layouts.values().any(|l| l.status_bits.iter().any(|b| b.name == name))
}

/// The text for one live readout, or None when this ECU does not send it (ui/idle_wizard.py readout).
fn readout(name: &str, now: Now) -> Option<String> {
    let (fam, frame, snap) = now?;
    if name == "throttle_closed" {
        if !has_status(fam, THROTTLE_CLOSED_STATUS) {
            return None;
        }
        let fresh = snap.values.get("throttle").is_some_and(|r| !r.stale) && !lost(snap);
        if !fresh {
            return Some("--".into());
        }
        return Some(if snap.status.iter().any(|s| s == THROTTLE_CLOSED_STATUS) { "yes" } else { "no" }.into());
    }
    let r = snap.values.get(name)?;
    if r.stale || lost(snap) {
        return Some("--".into());
    }
    let unit = fam.data.reads.get(name).map(|s| s.unit.as_str()).unwrap_or("");
    let (text, unit) = tiles::display(name, r.value, unit);
    let mut shown = format!("{text} {unit}").trim().to_string();
    if let Some(v) = tiles::signal_volts(&fam.id, frame, name, r.raw) {
        shown.push_str(&format!("  ({v:.2} V at {})", tiles::pin(name).unwrap_or("the pin")));
    }
    Some(shown)
}

fn model<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(v))
}

pub fn pick_section(app: &App, section: usize) {
    G.with(|g| g.borrow_mut().section = section.min(2));
    refresh(app);
}

/// Redraws the Workshop screen from the latest snapshot (each snapshot while it shows, and on every click).
pub fn refresh(app: &App) {
    crate::display::with_last(|now| {
        G.with(|g| {
            let mut g = g.borrow_mut();
            app.set_workshop_section(g.section as i32);
            match g.section {
                0 => idle_page(&mut g, app, now),
                1 => wiring_page(&mut g, app, now),
                _ => pinout_page(&mut g, app, now),
            }
        })
    });
}

fn clear_guide(app: &App) {
    app.set_ws_paras(strings(Vec::<String>::new()));
    app.set_ws_checks(model(Vec::<CheckLine2>::new()));
    app.set_ws_live(model(Vec::<LiveLine>::new()));
    app.set_ws_target(TargetBar::default());
    app.set_ws_warn("".into());
    app.set_ws_measures(model(Vec::<MeasureLine>::new()));
    app.set_ws_wrong(strings(Vec::<String>::new()));
    app.set_ws_notes(strings(Vec::<String>::new()));
    app.set_ws_optional(false);
    app.set_ws_test_id("".into());
    app.set_ws_summary(false);
    app.set_ws_summary_lines(model(Vec::<SummaryLine>::new()));
}

// ---- the idle set-up ----------------------------------------------------------------------------------------

fn idle_steps() -> &'static [IdleStep] {
    &reference().idle_setup.steps
}

fn idle_page(g: &mut Guides, app: &App, now: Now) {
    clear_guide(app);
    let steps = idle_steps();
    let i = g.idle.min(steps.len() - 1);
    let step = &steps[i];
    app.set_ws_steps(model(
        steps
            .iter()
            .enumerate()
            .map(|(n, s)| StepLine {
                text: format!("{}. {}{}", n + 1, s.title, if s.optional { " (optional)" } else { "" }).into(),
                mark: "".into(),
                current: n == i,
            })
            .collect(),
    ));
    app.set_ws_title(format!("Step {} of {}: {}", i + 1, steps.len(), step.title).into());
    app.set_ws_paras(strings(step.text.clone()));
    let checks = g.idle_checks.entry(i).or_insert_with(|| vec![false; step.checks.len()]).clone();
    app.set_ws_checks(model(
        step.checks.iter().zip(&checks).map(|(t, d)| CheckLine2 { text: t.clone().into(), done: *d }).collect(),
    ));
    // the live readouts
    let mut rows: Vec<LiveLine> = Vec::new();
    for name in &step.live {
        if let Some(text) = readout(name, now) {
            let label = if name == "throttle_closed" { "Throttle closed (ECU)".to_string() } else { tiles::label(name) };
            let big = name == "rpm" && matches!(step.key.as_str(), "bypass" | "replug" | "anti_stall");
            rows.push(LiveLine { label: label.into(), value: text.into(), big });
        }
    }
    let rpm = fresh_rpm(now);
    if step.key == "replug" {
        let value = match g.recorded_rpm {
            None => "no speed kept (no fresh reading when you left step 3)".to_string(),
            Some(rec) => format!("{rec:.0} rpm{}", rpm.map(|n| format!(", now {:+.0} rpm from it", n - rec)).unwrap_or_default()),
        };
        rows.push(LiveLine { label: "At step 3".into(), value: value.into(), big: false });
    }
    if rows.is_empty() {
        rows.push(LiveLine {
            label: "Live values".into(),
            value: if now.is_none() { "connect to see them" } else { "none for this step on this ECU" }.into(),
            big: false,
        });
    }
    app.set_ws_live(model(rows));
    // the target bar
    if let Some(t) = &step.target {
        let target = if t.base_idle { g.recorded_rpm.map(|r| (r, r, "Base idle from step 3", false)) } else { t.low.zip(t.high).map(|(l, h)| (l, h, "Workshop manual", true)) };
        let bar = match target {
            None => TargetBar { shown: true, empty: "No base idle from step 3 to aim for yet".into(), ..Default::default() },
            Some((lo, hi, name, about)) => {
                let single = lo == hi;
                let band = if single { (lo - TOLERANCE, hi + TOLERANCE) } else { (lo, hi) };
                let label = if single {
                    format!("{name}: {}{lo:.0} rpm (±{TOLERANCE:.0})", if about { "about " } else { "" })
                } else {
                    format!("{name}: {lo:.0}-{hi:.0} rpm")
                };
                TargetBar {
                    shown: true,
                    centre: ((lo + hi) / 2.0) as f32,
                    lo: band.0 as f32,
                    hi: band.1 as f32,
                    label: label.into(),
                    has_rpm: rpm.is_some(),
                    rpm: rpm.unwrap_or(0.0) as f32,
                    on_target: rpm.is_some_and(|r| band.0 <= r && r <= band.1),
                    empty: "".into(),
                }
            }
        };
        app.set_ws_target(bar);
    }
    if step.engine_running && matches!(rpm, None | Some(0.0)) {
        app.set_ws_warn("This step is done with the engine running: start it and let it idle.".into());
    }
    app.set_ws_source(format!("Source: {}", step.source).into());
    app.set_ws_back_enabled(i > 0);
    app.set_ws_next_enabled(checks.iter().all(|d| *d));
    app.set_ws_next_text(if i == steps.len() - 1 { "Start again" } else { "Next" }.into());
}

fn idle_go(g: &mut Guides, index: usize) {
    let steps = idle_steps();
    let bypass = steps.iter().position(|s| s.key == "bypass");
    if Some(g.idle) == bypass && index > g.idle {
        // the base idle, to compare with once the valve is back
        // the closure is needed: the function on its own is not general enough over the borrowed lifetimes
        #[allow(clippy::redundant_closure)]
        let rpm = crate::display::with_last(|now| fresh_rpm(now));
        g.recorded_rpm = rpm;
    }
    g.idle = index.min(steps.len() - 1);
}

// ---- the wiring check -----------------------------------------------------------------------------------------

fn wiring_steps() -> &'static [WiringStep] {
    &reference().wiring_check.steps
}

fn mark_of(r: Option<usize>) -> &'static str {
    match r {
        Some(0) => "√",
        Some(1) => "×",
        Some(2) => "–",
        _ => "",
    }
}

pub fn summary_text(results: &HashMap<String, (Option<usize>, String)>) -> String {
    let mut lines = vec![format!("Wiring and sensor check ({})", reference().wiring_check.source)];
    for (i, s) in wiring_steps().iter().enumerate() {
        let (r, note) = results.get(&s.key).cloned().unwrap_or((None, String::new()));
        let mut line = format!("{}. {}: {}", i + 1, s.title, r.map(|r| RESULTS[r].1).unwrap_or("not marked"));
        if !note.trim().is_empty() {
            line.push_str(&format!(" ({})", note.trim()));
        }
        lines.push(line);
    }
    lines.join("\n")
}

fn wiring_page(g: &mut Guides, app: &App, now: Now) {
    clear_guide(app);
    let steps = wiring_steps();
    let summary = steps.len();
    let i = g.wiring.min(summary);
    let mut lines: Vec<StepLine> = steps
        .iter()
        .enumerate()
        .map(|(n, s)| StepLine {
            text: format!("{}. {}{}", n + 1, s.title, if s.optional { " (if fitted)" } else { "" }).into(),
            mark: mark_of(g.results.get(&s.key).and_then(|r| r.0)).into(),
            current: n == i,
        })
        .collect();
    lines.push(StepLine { text: "Summary".into(), mark: "".into(), current: i == summary });
    app.set_ws_steps(model(lines));
    app.set_ws_back_enabled(i > 0);
    app.set_ws_next_enabled(true);
    app.set_ws_next_text(if i == summary { "" } else if i == summary - 1 { "Summary" } else { "Next" }.into());
    if i == summary {
        app.set_ws_title("Summary".into());
        app.set_ws_summary(true);
        let count = |k: usize| steps.iter().filter(|s| g.results.get(&s.key).and_then(|r| r.0) == Some(k)).count();
        let (ok, fault, skip) = (count(0), count(1), count(2));
        app.set_ws_summary_counts(
            format!("{fault} out of range, {ok} as expected, {skip} not checked, {} not marked.", steps.len() - ok - fault - skip).into(),
        );
        app.set_ws_summary_lines(model(
            steps
                .iter()
                .enumerate()
                .map(|(n, s)| {
                    let (r, note) = g.results.get(&s.key).cloned().unwrap_or((None, String::new()));
                    let mut text = format!("{}  {}. {}: {}", mark_of(r), n + 1, s.title, r.map(|r| RESULTS[r].1).unwrap_or("not marked"));
                    if !note.trim().is_empty() {
                        text.push_str(&format!(" ({})", note.trim()));
                    }
                    SummaryLine { text: text.into(), fault: r == Some(1) }
                })
                .collect(),
        ));
        app.set_ws_copied(if g.copied { "Copied: paste it into the job sheet." } else { "" }.into());
        app.set_ws_source("Source: Weber-Marelli workshop manual, IAW with distributor, pp. 1-12".into());
        return;
    }
    let step = &steps[i];
    app.set_ws_title(format!("Step {} of {}: {}", i + 1, steps.len(), step.title).into());
    app.set_ws_optional(step.optional);
    app.set_ws_measures(model(
        step.measures
            .iter()
            .map(|m| MeasureLine { place: m.place.clone().into(), meter: m.meter.clone().into(), when: m.when.clone().into(), expect: m.expect.clone().into() })
            .collect(),
    ));
    app.set_ws_wrong(strings(step.wrong.clone()));
    app.set_ws_notes(strings(step.notes.clone()));
    let rows: Vec<LiveLine> = step
        .live
        .iter()
        .filter_map(|n| readout(n, now).map(|t| LiveLine { label: tiles::label(n).into(), value: t.into(), big: false }))
        .collect();
    app.set_ws_live(model(rows));
    // the actuator test for this circuit, where this ECU has one
    let (offered, allowed) = crate::display::offered_tests();
    if let Some((id, label)) = step.tests.iter().find_map(|t| offered.iter().find(|(o, _)| o == t)) {
        app.set_ws_test_id(id.clone().into());
        app.set_ws_test_label(label.to_lowercase().into());
        app.set_ws_test_allowed(allowed);
    }
    let (r, note) = g.results.get(&step.key).cloned().unwrap_or((None, String::new()));
    app.set_ws_result(r.map(|r| r as i32).unwrap_or(-1));
    if app.get_ws_note().as_str() != note {
        app.set_ws_note(note.into());
    }
    app.set_ws_source(format!("Source: {}", step.source).into());
}

// ---- the pinout -------------------------------------------------------------------------------------------------

fn pin_live(row: &PinRow, now: Now) -> String {
    let Some(key) = &row.live else { return String::new() };
    let Some((fam, frame, snap)) = now else { return String::new() };
    let r = reference();
    if let Some(status) = r.pin_status.get(key) {
        if !has_status(fam, status) {
            return "not sent by this ECU".into();
        }
        if lost(snap) {
            return "--".into();
        }
        return format!("{status}: {}", if snap.status.iter().any(|s| s == status) { "yes" } else { "no" });
    }
    let Some(names) = r.pin_reads.get(key) else { return String::new() };
    let Some(name) = names.iter().find(|n| snap.values.contains_key(*n)) else { return "not sent by this ECU".into() };
    let v = &snap.values[name];
    if v.stale || lost(snap) {
        return "--".into();
    }
    let unit = fam.data.reads.get(name).map(|s| s.unit.as_str()).unwrap_or("");
    let (text, unit) = tiles::display(name, v.value, unit);
    let shown = format!("{text} {unit}").trim().to_string();
    match tiles::signal_volts(&fam.id, frame, name, v.raw) {
        Some(volts) => format!("{shown}, {volts:.2} V"),
        None => shown,
    }
}

fn pinout_page(g: &mut Guides, app: &App, now: Now) {
    let r = reference();
    let (key, _) = PIN_TABLES[g.pin_table.min(PIN_TABLES.len() - 1)];
    let table = &r.pinouts[key];
    app.set_ws_pin_tables(strings(PIN_TABLES.iter().map(|t| t.1.to_string())));
    app.set_ws_pin_table(g.pin_table as i32);
    app.set_ws_pin_title(table.title.clone().into());
    let q = g.pin_query.trim().to_lowercase();
    let rows: Vec<&PinRow> = table
        .rows
        .iter()
        .filter(|p| q.is_empty() || [&p.pin, &p.part, &p.spec].iter().any(|t| t.to_lowercase().contains(&q)))
        .collect();
    app.set_ws_pins(model(
        rows.iter()
            .map(|p| PinLine {
                pin: p.pin.trim_start_matches("Pin ").into(),
                part: p.part.clone().into(),
                spec: p.spec.clone().into(),
                live: pin_live(p, now).into(),
                source: p.source.clone().into(),
            })
            .collect(),
    ));
    match g.pin_selected.as_ref().and_then(|s| table.rows.iter().find(|p| &p.pin == s)) {
        None => {
            app.set_ws_pin_detail_title("Select a pin to read its row in full here.".into());
            app.set_ws_pin_detail("".into());
        }
        Some(p) => {
            app.set_ws_pin_detail_title(format!("{}: {}", p.pin, p.part).into());
            let mut lines = vec![format!("What to measure: {}", p.spec)];
            let live = pin_live(p, now);
            if !live.is_empty() {
                lines.push(format!("ECU reports: {live}"));
            }
            lines.push(format!("Source: {}", p.source));
            app.set_ws_pin_detail(lines.join("\n").into());
        }
    }
}

fn pin_rows_shown(g: &Guides) -> Vec<String> {
    let (key, _) = PIN_TABLES[g.pin_table.min(PIN_TABLES.len() - 1)];
    let q = g.pin_query.trim().to_lowercase();
    reference().pinouts[key]
        .rows
        .iter()
        .filter(|p| q.is_empty() || [&p.pin, &p.part, &p.spec].iter().any(|t| t.to_lowercase().contains(&q)))
        .map(|p| p.pin.clone())
        .collect()
}

// ---- the screen's callbacks ---------------------------------------------------------------------------------

pub fn go(app: &App, index: usize) {
    G.with(|g| {
        let mut g = g.borrow_mut();
        match g.section {
            0 => idle_go(&mut g, index),
            _ => {
                g.wiring = index.min(wiring_steps().len());
                g.copied = false;
            }
        }
    });
    refresh(app);
}

pub fn back(app: &App) {
    let i = G.with(|g| {
        let g = g.borrow();
        if g.section == 0 { g.idle } else { g.wiring }
    });
    if i > 0 {
        go(app, i - 1);
    }
}

pub fn next(app: &App) {
    let (section, i) = G.with(|g| {
        let g = g.borrow();
        (g.section, if g.section == 0 { g.idle } else { g.wiring })
    });
    if section == 0 && i + 1 == idle_steps().len() {
        // the last step: start again from the top, keeping nothing
        G.with(|g| {
            let mut g = g.borrow_mut();
            g.idle = 0;
            g.idle_checks.clear();
            g.recorded_rpm = None;
        });
        refresh(app);
        return;
    }
    go(app, i + 1);
}

pub fn toggle_check(app: &App, n: usize) {
    G.with(|g| {
        let mut g = g.borrow_mut();
        let i = g.idle;
        if let Some(c) = g.idle_checks.get_mut(&i).and_then(|v| v.get_mut(n)) {
            *c = !*c;
        }
    });
    refresh(app);
}

pub fn mark(app: &App, result: usize) {
    G.with(|g| {
        let mut g = g.borrow_mut();
        let Some(step) = wiring_steps().get(g.wiring) else { return };
        let entry = g.results.entry(step.key.clone()).or_insert((None, String::new()));
        entry.0 = if entry.0 == Some(result) { None } else { Some(result) };
    });
    refresh(app);
}

pub fn note_edited(text: &str) {
    G.with(|g| {
        let mut g = g.borrow_mut();
        let Some(step) = wiring_steps().get(g.wiring) else { return };
        g.results.entry(step.key.clone()).or_insert((None, String::new())).1 = text.to_string();
    });
}

pub fn copy_summary(app: &App) {
    let text = G.with(|g| summary_text(&g.borrow().results));
    let ok = arboard::Clipboard::new().and_then(|mut c| c.set_text(text)).is_ok();
    G.with(|g| g.borrow_mut().copied = ok);
    refresh(app);
    if !ok {
        app.set_ws_copied("The clipboard could not be reached.".into());
    }
}

pub fn pick_pin_table(app: &App, i: usize) {
    G.with(|g| {
        let mut g = g.borrow_mut();
        g.pin_table = i.min(PIN_TABLES.len() - 1);
        g.pin_selected = None;
    });
    refresh(app);
}

pub fn pin_query(app: &App, q: &str) {
    G.with(|g| g.borrow_mut().pin_query = q.to_string());
    refresh(app);
}

pub fn pick_pin(app: &App, i: usize) {
    G.with(|g| {
        let mut g = g.borrow_mut();
        g.pin_selected = pin_rows_shown(&g).get(i).cloned();
    });
    refresh(app);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_reads_as_in_python() {
        let mut r = HashMap::new();
        r.insert("grounds".to_string(), (Some(0), String::new()));
        r.insert("supply".to_string(), (Some(1), " 10.9 V ".to_string()));
        let text = summary_text(&r);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[1], "1. ECU grounds: As expected");
        assert_eq!(lines[2], "2. Supply and main relay: Out of range (10.9 V)");
        assert!(lines[3].ends_with(": not marked"));
        assert_eq!(lines.len(), wiring_steps().len() + 1);
    }
}
