//! The scope: the values the ECU sends over the last N seconds, one lane per trace, each lane with its own scale
//! written on it, so no trace is read against another's axis. Ported from the former Python version's ui/scope.py.
//!
//! A value with no fresh reply breaks the line (a dropout is a gap, never a straight line across it). Freeze holds
//! the view while samples keep coming in, and the step buttons move it through what is held. Pointing at the plot
//! shows every lane's value at that moment. The picked traces, their colours and the time window are kept in the
//! ui_settings.json, under the keys the former Python version used.

use std::collections::{BTreeMap, VecDeque};

use crate::tiles;

pub const TRACES_KEY: &str = "scope_traces";
pub const WINDOW_KEY: &str = "scope_window_s";
pub const SLOTS_KEY: &str = "scope_slots";
pub const DEFAULT_TRACES: [&str; 4] = ["rpm", "map", "throttle", "injection_time"];
pub const WINDOWS_S: [f64; 4] = [10.0, 30.0, 60.0, 120.0];
const MAX_SAMPLES: usize = 4000;
/// The validated 8-slot categorical palette; a trace keeps its slot while it is shown.
pub const SLOTS: usize = 8;
/// The plot box each lane's path is drawn in; the window stretches it.
pub const BOX: (f64, f64) = (1000.0, 100.0);

#[derive(Debug, Clone, PartialEq)]
pub struct Lane {
    pub read: String,
    pub label: String,
    pub value: String,
    pub unit: String,
    /// colour slot, or -1: more than eight picked, drawn in ink
    pub slot: i32,
    pub top: String,
    pub bottom: String,
    pub path: String,
}

pub struct Scope {
    samples: VecDeque<(f64, BTreeMap<String, Option<f64>>)>,
    units: BTreeMap<String, String>,
    /// every read seen this session, in the tiles' order
    pub available: Vec<String>,
    pub traces: Vec<String>,
    pub slots: BTreeMap<String, usize>,
    pub window_s: f64,
    /// the time at the right edge while frozen; None: the newest sample
    pub view_end: Option<f64>,
}

/// Slots for the picked traces: those already shown keep theirs, new ones take the lowest free slot.
pub fn assign_slots(traces: &[String], slots: &BTreeMap<String, usize>) -> BTreeMap<String, usize> {
    let mut kept: BTreeMap<String, usize> =
        slots.iter().filter(|(n, s)| traces.contains(n) && **s < SLOTS).map(|(n, s)| (n.clone(), *s)).collect();
    let mut free: Vec<usize> = (0..SLOTS).filter(|s| !kept.values().any(|k| k == s)).collect();
    for t in traces {
        if !kept.contains_key(t) && !free.is_empty() {
            kept.insert(t.clone(), free.remove(0));
        }
    }
    kept
}

/// A lane's scale: the read's usual range where it has one, else what is on screen with a margin.
pub fn lane_range(read: &str, values: impl Iterator<Item = f64>) -> (f64, f64) {
    if let Some(r) = tiles::usual_range(read) {
        return r;
    }
    let seen: Vec<f64> = values.collect();
    if seen.is_empty() {
        return (0.0, 1.0);
    }
    let lo = seen.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = seen.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let span = (hi - lo).max(hi.abs() * 0.05).max(1.0);
    (lo - span * 0.1, hi + span * 0.1)
}

fn number(read: &str, v: f64) -> String {
    let d = tiles::decimals(read);
    format!("{v:.d$}")
}

impl Scope {
    pub fn new(traces: Vec<String>, slots: BTreeMap<String, usize>, window_s: f64) -> Self {
        let slots = assign_slots(&traces, &slots);
        Scope {
            samples: VecDeque::new(),
            units: BTreeMap::new(),
            available: Vec::new(),
            traces,
            slots,
            window_s: if WINDOWS_S.contains(&window_s) { window_s } else { 30.0 },
            view_end: None,
        }
    }

    pub fn clear(&mut self) {
        self.samples.clear();
        self.available.clear();
        self.view_end = None;
    }

    /// One snapshot at time t: read -> (display value, display unit), None for no fresh reply.
    pub fn add(&mut self, t: f64, values: Vec<(String, Option<(f64, String)>)>) {
        if self.samples.back().is_some_and(|last| t < last.0) {
            self.clear(); // a new replay, or a replay started over
        } else if self.samples.back().is_some_and(|last| t == last.0) {
            return;
        }
        let mut row = BTreeMap::new();
        for (read, v) in values {
            if !self.available.contains(&read) {
                self.available.push(read.clone());
                self.available.sort_by_key(|r| tiles::READS.iter().position(|x| x.0 == r).unwrap_or(usize::MAX));
            }
            row.insert(
                read.clone(),
                v.map(|(value, unit)| {
                    self.units.insert(read, unit);
                    value
                }),
            );
        }
        self.samples.push_back((t, row));
        while self.samples.len() > MAX_SAMPLES {
            self.samples.pop_front();
        }
    }

    pub fn newest(&self) -> Option<f64> {
        self.samples.back().map(|s| s.0)
    }

    fn end(&self) -> f64 {
        self.view_end.or(self.newest()).unwrap_or(0.0)
    }

    pub fn frozen(&self) -> bool {
        self.view_end.is_some()
    }

    pub fn freeze(&mut self) {
        self.view_end = self.newest();
    }

    pub fn unfreeze(&mut self) {
        self.view_end = None;
    }

    /// Moves a frozen view by `seconds` (negative: back), within what is held.
    pub fn step(&mut self, seconds: f64) {
        let (Some(first), Some(last)) = (self.samples.front().map(|s| s.0), self.newest()) else { return };
        let end = self.view_end.unwrap_or(last) + seconds;
        self.view_end = Some(end.clamp((first + self.window_s).min(last), last));
    }

    /// Picks or hides a trace; the others keep their colours.
    pub fn set_trace(&mut self, read: &str, on: bool) {
        if on && !self.traces.iter().any(|t| t == read) {
            self.traces.push(read.to_string());
            self.traces.sort_by_key(|r| tiles::READS.iter().position(|x| x.0 == r).unwrap_or(usize::MAX));
        } else if !on {
            self.traces.retain(|t| t != read);
        }
        self.slots = assign_slots(&self.traces, &self.slots);
    }

    /// The shown lanes: picked traces this session has seen.
    pub fn lanes(&self) -> Vec<Lane> {
        let end = self.end();
        let start = end - self.window_s;
        let (w, h) = BOX;
        let shown: Vec<&(f64, BTreeMap<String, Option<f64>>)> =
            self.samples.iter().filter(|s| s.0 >= start - 1e-9 && s.0 <= end + 1e-9).collect();
        self.traces
            .iter()
            .filter(|r| self.available.contains(r))
            .map(|read| {
                let points: Vec<(f64, Option<f64>)> =
                    shown.iter().map(|(t, row)| (*t, row.get(read).copied().flatten())).collect();
                let (lo, hi) = lane_range(read, points.iter().filter_map(|p| p.1));
                let mut path = String::new();
                let mut pen_down = false;
                for (t, v) in &points {
                    let Some(v) = v else {
                        pen_down = false;
                        continue;
                    };
                    let x = (t - start) / self.window_s * w;
                    let y = 2.0 + (h - 4.0) * (1.0 - ((v - lo) / (hi - lo)).clamp(0.0, 1.0));
                    path.push_str(&format!("{} {x:.1} {y:.1} ", if pen_down { "L" } else { "M" }));
                    pen_down = true;
                }
                let latest = points.last().and_then(|p| p.1);
                Lane {
                    read: read.clone(),
                    label: tiles::label(read),
                    value: latest.map_or("--".into(), |v| number(read, v)),
                    unit: self.units.get(read).cloned().unwrap_or_default(),
                    slot: self.slots.get(read).map_or(-1, |s| *s as i32),
                    top: number(read, hi),
                    bottom: number(read, lo),
                    path: path.trim_end().to_string(),
                }
            })
            .collect()
    }

    /// Every shown lane's value at a point across the plot (0 left, 1 right), and that moment's time from the
    /// view's right edge: the sample nearest that moment.
    pub fn at(&self, fraction: f64) -> (Vec<String>, f64) {
        let end = self.end();
        let t = end - self.window_s * (1.0 - fraction.clamp(0.0, 1.0));
        let nearest = self.samples.iter().min_by(|a, b| (a.0 - t).abs().total_cmp(&(b.0 - t).abs()));
        let values = self
            .traces
            .iter()
            .filter(|r| self.available.contains(r))
            .map(|read| match nearest.and_then(|s| s.1.get(read).copied().flatten()) {
                Some(v) => number(read, v),
                None => "--".into(),
            })
            .collect();
        (values, t - self.newest().unwrap_or(end))
    }

    /// The time axis under the lanes: left, middle and right labels.
    pub fn axis(&self) -> [String; 3] {
        let back = self.newest().map_or(0.0, |n| n - self.end());
        let label = |s: f64| {
            let s = s + back;
            if s.abs() < 0.05 { "now".to_string() } else { format!("-{s:.0} s") }
        };
        [label(self.window_s), label(self.window_s / 2.0), label(0.0)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(s: &mut Scope, t: f64, rpm: Option<f64>) {
        s.add(t, vec![("rpm".into(), rpm.map(|v| (v, "rpm".into()))), ("map".into(), Some((1000.0, "mbar".into())))]);
    }

    #[test]
    fn slots_are_kept_and_the_lowest_free_one_is_taken() {
        let traces: Vec<String> = ["rpm", "map", "throttle"].iter().map(|s| s.to_string()).collect();
        let old = BTreeMap::from([("map".to_string(), 0usize), ("advance".to_string(), 1)]);
        let s = assign_slots(&traces, &old);
        assert_eq!(s["map"], 0);
        assert_eq!(s["rpm"], 1);
        assert_eq!(s["throttle"], 2);
    }

    #[test]
    fn a_dropout_breaks_the_line_and_freeze_steps_back() {
        let mut s = Scope::new(vec!["rpm".into(), "map".into()], BTreeMap::new(), 10.0);
        for i in 0..40 {
            feed(&mut s, i as f64 * 0.5, if (10..12).contains(&i) { None } else { Some(1000.0 + i as f64 * 10.0) });
        }
        let lanes = s.lanes();
        assert_eq!(lanes.len(), 2);
        assert_eq!(lanes[0].read, "rpm");
        assert_eq!(lanes[0].value, "1390");
        assert_eq!(lanes[0].top, "7000");
        assert_eq!(lanes[0].path.matches('M').count(), 1, "the gap is out of the 10 s window");
        s.freeze();
        s.step(-5.0);
        assert_eq!(s.view_end, Some(14.5));
        s.step(-100.0);
        assert_eq!(s.view_end, Some(10.0), "no further back than a full window");
        assert_eq!(s.lanes()[0].path.matches('M').count(), 2, "the gap breaks the line");
        assert!(s.axis()[2].starts_with('-'));
        let (values, back) = s.at(1.0);
        assert_eq!(values[1], "1000");
        assert!((back + 9.5).abs() < 1e-9);
        s.set_trace("rpm", false);
        assert_eq!(s.lanes().len(), 1);
        assert_eq!(s.slots["map"], 1, "map keeps its colour");
    }
}

// ---- the window's side ------------------------------------------------------------------------------------

use crate::{App, MainWindow, ScopeLane, ScopeTrace};
use iaw_core::families::Family;
use iaw_core::poller::Snapshot;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::cell::RefCell;

thread_local! {
    static SCOPE: RefCell<Scope> = RefCell::new(load());
}

fn load() -> Scope {
    let traces = crate::prefs::get(TRACES_KEY)
        .and_then(|v| v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect::<Vec<_>>()))
        .unwrap_or_else(|| DEFAULT_TRACES.iter().map(|s| s.to_string()).collect());
    let slots = crate::prefs::get(SLOTS_KEY)
        .and_then(|v| {
            v.as_object().map(|o| o.iter().filter_map(|(k, v)| v.as_u64().map(|s| (k.clone(), s as usize))).collect())
        })
        .unwrap_or_default();
    let window = crate::prefs::get(WINDOW_KEY).and_then(|v| v.as_f64()).unwrap_or(30.0);
    Scope::new(traces, slots, window)
}

fn save(s: &Scope) {
    if crate::snapshot::running() {
        return;
    }
    crate::prefs::put(TRACES_KEY, s.traces.clone().into());
    crate::prefs::put(SLOTS_KEY, serde_json::to_value(&s.slots).unwrap_or_default());
    crate::prefs::put(WINDOW_KEY, s.window_s.into());
}

/// A new connection or a replay jump: the scope starts again.
pub fn clear() {
    SCOPE.with(|s| s.borrow_mut().clear());
}

/// One snapshot in; the lanes are redrawn when the scope is on screen.
pub fn feed(app: &App, snap: &Snapshot, fam: &Family) {
    let lost = snap.state == Some(iaw_core::session::State::Lost);
    let values = tiles::READS
        .iter()
        .filter(|r| snap.values.contains_key(r.0) && fam.data.reads.contains_key(r.0))
        .map(|r| {
            let reading = &snap.values[r.0];
            let fresh = !reading.stale && !lost;
            let v = fresh.then(|| {
                let (v, unit) = tiles::display_value(reading.value, &fam.data.reads[r.0].unit);
                (v, unit.to_string())
            });
            (r.0.to_string(), v)
        })
        .collect();
    SCOPE.with(|s| s.borrow_mut().add(snap.time, values));
    if app.get_screen() == 2 && app.get_live_view() == 1 {
        paint(app);
    }
}

fn paint(app: &App) {
    SCOPE.with(|s| {
        let s = s.borrow();
        let lanes: Vec<ScopeLane> = s
            .lanes()
            .into_iter()
            .map(|l| ScopeLane {
                read: l.read.into(),
                label: l.label.into(),
                value: l.value.into(),
                unit: l.unit.into(),
                slot: l.slot,
                top: l.top.into(),
                bottom: l.bottom.into(),
                path: l.path.into(),
            })
            .collect();
        app.set_scope_lanes(ModelRc::new(VecModel::from(lanes)));
        let traces: Vec<ScopeTrace> = s
            .available
            .iter()
            .map(|r| ScopeTrace { read: r.into(), label: tiles::label(r).into(), on: s.traces.contains(r) })
            .collect();
        app.set_scope_traces(ModelRc::new(VecModel::from(traces)));
        let axis: Vec<SharedString> = s.axis().into_iter().map(Into::into).collect();
        app.set_scope_axis(ModelRc::new(VecModel::from(axis)));
        app.set_scope_frozen(s.frozen());
        app.set_scope_window_index(WINDOWS_S.iter().position(|w| *w == s.window_s).unwrap_or(1) as i32);
    });
}

pub fn setup(window: &MainWindow) {
    let app = window.global::<App>();
    paint(&app);
    let handler = |f: fn(&mut Scope)| {
        let weak = window.as_weak();
        move || {
            let w = weak.unwrap();
            SCOPE.with(|s| f(&mut s.borrow_mut()));
            paint(&w.global::<App>());
        }
    };
    app.on_live_view_changed(handler(|_| {}));
    app.on_scope_freeze_toggled(handler(|s| if s.frozen() { s.unfreeze() } else { s.freeze() }));
    let weak = window.as_weak();
    app.on_scope_window_chosen(move |i| {
        let w = weak.unwrap();
        SCOPE.with(|s| {
            let mut s = s.borrow_mut();
            s.window_s = WINDOWS_S[(i.max(0) as usize).min(WINDOWS_S.len() - 1)];
            save(&s);
        });
        paint(&w.global::<App>());
    });
    let weak = window.as_weak();
    app.on_scope_step(move |d| {
        let w = weak.unwrap();
        SCOPE.with(|s| s.borrow_mut().step(f64::from(d)));
        paint(&w.global::<App>());
    });
    let weak = window.as_weak();
    app.on_scope_trace_toggled(move |read, on| {
        let w = weak.unwrap();
        SCOPE.with(|s| {
            let mut s = s.borrow_mut();
            s.set_trace(&read, on);
            save(&s);
        });
        paint(&w.global::<App>());
    });
    let weak = window.as_weak();
    app.on_scope_hover(move |f| {
        let w = weak.unwrap();
        let app = w.global::<App>();
        if f < 0.0 {
            app.set_scope_hover_values(ModelRc::default());
            app.set_scope_hover_time("".into());
            return;
        }
        let (values, back) = SCOPE.with(|s| s.borrow().at(f64::from(f)));
        let values: Vec<SharedString> = values.into_iter().map(Into::into).collect();
        app.set_scope_hover_values(ModelRc::new(VecModel::from(values)));
        app.set_scope_hover_time(if back.abs() < 0.05 { "now".into() } else { format!("{back:.1} s").into() });
    });
}
