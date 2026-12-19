//! The Live values tiles: how each read is shown (label, group, display unit, decimals), the sensor signal
//! voltage behind a reading, and the trend trace along the bottom of each tile.
//!
//! Ported from the former Python version's ui/units.py, data/sensor_volts.py and ui/cards.py. The family files keep the
//! ECU's own units (mmHg, degC); the screens show pressures in mbar, as the factory tester's later pages do.

use std::collections::VecDeque;

pub const MMHG_TO_MBAR: f64 = 1.33322;

/// read -> (label, group, decimals). Reads not listed (fault registers, status, raw registers) get no tile.
pub const READS: [(&str, &str, &str, usize); 19] = [
    ("rpm", "Engine speed", "Engine", 0),
    ("map", "Manifold pressure", "Engine", 0),
    ("map_3bar", "Manifold pressure (3 bar sensor)", "Engine", 0),
    ("throttle", "Throttle", "Engine", 1),
    ("advance", "Advance", "Engine", 1),
    ("injection_time", "Injection time", "Engine", 2),
    ("injection_phase", "Injection phase", "Engine", 0),
    ("vae", "Idle valve", "Engine", 0),
    ("overboost_command", "Overboost valve duty", "Engine", 0),
    ("lambda_correction", "Lambda correction", "Mixture", 0),
    ("lambda_factor", "Lambda factor", "Mixture", 3),
    ("lambda_closed_loop", "Lambda loop", "Mixture", 0),
    // from the wideband lead, not the ECU (wideband.rs)
    ("wideband_afr", "Wideband AFR", "Mixture", 1),
    ("wideband_lambda", "Wideband lambda", "Mixture", 2),
    ("coolant_temp", "Coolant", "Temperatures and electrical", 1),
    ("air_temp", "Air", "Temperatures and electrical", 1),
    ("battery", "Battery", "Temperatures and electrical", 1),
    ("co_trim", "CO trimmer", "Temperatures and electrical", 0),
    ("trimram", "TRIMRAM", "Temperatures and electrical", 0),
];
pub const GROUPS: [&str; 3] = ["Engine", "Mixture", "Temperatures and electrical"];

/// The reads polled every cycle: their trend covers a shorter time.
const FAST_READS: [&str; 5] = ["rpm", "map", "throttle", "advance", "injection_time"];
pub const FAST_TREND_S: f64 = 10.0;
pub const TREND_S: f64 = 20.0;
/// The trace never scales to less than this share of the read's usual range, so a one-count flicker stays flat.
const MIN_TREND_SPAN: f64 = 0.03;
/// The trace is drawn in a box this many units across and high; the window stretches it to the tile.
pub const TREND_BOX: (f64, f64) = (1000.0, 100.0);
const CURVE_STEP: f64 = 8.0;

fn info(read: &str) -> Option<&'static (&'static str, &'static str, &'static str, usize)> {
    READS.iter().find(|r| r.0 == read)
}

pub fn label(read: &str) -> String {
    match info(read) {
        Some(r) => r.1.to_string(),
        None => {
            let mut s = read.replace('_', " ");
            if let Some(first) = s.get_mut(0..1) {
                first.make_ascii_uppercase();
            }
            s
        }
    }
}

pub fn decimals(read: &str) -> usize {
    info(read).map(|r| r.3).unwrap_or(1)
}

pub fn group(read: &str) -> Option<&'static str> {
    info(read).map(|r| r.2)
}

/// (value, unit) in the unit the screens show, for a value in the family file's unit.
pub fn display_value(value: f64, family_unit: &str) -> (f64, &str) {
    match family_unit {
        "degC" => (value, "°C"),
        "mmHg" => (value * MMHG_TO_MBAR, "mbar"),
        "counts from centre" | "raw" | "factor" | "flag" => (value, ""),
        other => (value, other),
    }
}

/// (value text, unit text) for a read's value in the family file's unit.
pub fn display(read: &str, value: f64, family_unit: &str) -> (String, String) {
    let (v, unit) = display_value(value, family_unit);
    if family_unit == "flag" {
        return ((if v != 0.0 { "on" } else { "off" }).to_string(), String::new());
    }
    let decimals = info(read).map(|r| r.3).unwrap_or(1);
    let text = if family_unit == "counts from centre" {
        format!("{v:+.decimals$}")
    } else {
        format!("{v:.decimals$}")
    };
    (text, unit.to_string())
}

/// Where each read usually lies, for the trend's smallest span (the former Python version's scope ranges).
pub fn usual_range(read: &str) -> Option<(f64, f64)> {
    Some(match read {
        "rpm" => (0.0, 7000.0),
        "map" => (0.0, 2500.0),
        "map_3bar" => (0.0, 3000.0),
        "throttle" => (0.0, 90.0),
        "advance" => (-10.0, 50.0),
        "injection_time" => (0.0, 20.0),
        "injection_phase" => (0.0, 720.0),
        "vae" | "overboost_command" => (0.0, 100.0),
        "coolant_temp" => (-40.0, 130.0),
        "air_temp" => (-40.0, 100.0),
        "battery" => (8.0, 16.0),
        "co_trim" => (-128.0, 127.0),
        "lambda_factor" => (0.7, 1.3),
        "wideband_afr" => (10.0, 20.0),
        "wideband_lambda" => (0.68, 1.36),
        _ => return None,
    })
}

// ---- sensor signal voltage ----------------------------------------------------------------------------------
//
// The early IAW's analogue inputs go through an 8-bit converter, and for these reads the ECU sends that reading
// unchanged or, for the 16v's CO trimmer, inverted (255 - raw). Checked over the serial link on every ROM the
// Python version's simulator runs. volts = converter reading x 5 V / 256.

const EARLY: &str = "iaw-early-b380";
const DIRECT_EARLY: [&str; 5] = ["coolant_temp", "air_temp", "map", "map_3bar", "throttle"];
/// The CO trimmer differs by ECU, so only the checked ones: ID frame -> inverted?
const CO_TRIM_BY_FRAME: [(&str, bool); 5] = [
    ("55 B3 80 AD 08 3D", true),  // 16v 90K-9B
    ("55 B3 80 23 89 34", true),  // 16v 90M-9C
    ("55 B3 80 02 91 9B", true),  // Evo 1 16v 90P-9D
    ("55 B3 80 AE 08 3E", false), // 8v Kat 8JD-SJ
    ("55 B3 80 04 91 9D", false), // Evo 8v Kat 8PP-SU
];

/// Where the signal is measured, from the workshop manual.
pub fn pin(read: &str) -> Option<&'static str> {
    Some(match read {
        "coolant_temp" => "pin 29",
        "air_temp" => "pin 31",
        "map" => "pin 15",
        "map_3bar" => "pin 9",
        "throttle" => "pin 17",
        "co_trim" => "pin 2",
        _ => return None,
    })
}

/// The signal voltage the ECU measured, or None where it is not known for this ECU and read.
pub fn signal_volts(family_id: &str, frame: Option<&str>, read: &str, raw: u32) -> Option<f64> {
    if family_id != EARLY {
        return None;
    }
    let inverted = if read == "co_trim" {
        CO_TRIM_BY_FRAME.iter().find(|(f, _)| Some(*f) == frame)?.1
    } else if DIRECT_EARLY.contains(&read) {
        false
    } else {
        return None;
    };
    let reading = if inverted { 255u32.saturating_sub(raw) } else { raw };
    Some(f64::from(reading) * 5.0 / 256.0)
}

// ---- trend --------------------------------------------------------------------------------------------------

/// The value over the last few seconds; None marks a gap (no fresh reply).
pub struct Trend {
    name: String,
    span_s: f64,
    history: VecDeque<(f64, Option<f64>)>,
    end: f64,
}

impl Trend {
    pub fn new(name: &str) -> Self {
        let span_s = if FAST_READS.contains(&name) { FAST_TREND_S } else { TREND_S };
        Trend { name: name.to_string(), span_s, history: VecDeque::new(), end: 0.0 }
    }

    /// One snapshot: the value read at time t (None: no fresh reply), the snapshot's time now.
    pub fn add(&mut self, t: f64, value: Option<f64>, now: f64) {
        let h = &mut self.history;
        if let Some(last) = h.back()
            && now < last.0 - 1.0
        {
            h.clear(); // time went back: start again
        }
        match value {
            None => {
                if matches!(h.back(), Some((_, Some(_)))) {
                    h.push_back((now, None)); // the line breaks here
                }
            }
            Some(v) => {
                if h.back().is_none_or(|last| t > last.0 + 1e-6) {
                    h.push_back((t, Some(v)));
                }
            }
        }
        self.end = now;
        while h.front().is_some_and(|f| f.0 < self.end - self.span_s) {
            h.pop_front();
        }
    }

    pub fn range(&self) -> (f64, f64) {
        let vals: Vec<f64> = self.history.iter().filter_map(|(_, v)| *v).collect();
        let (mut lo, mut hi) = if vals.is_empty() {
            (0.0, 1.0)
        } else {
            (vals.iter().copied().fold(f64::INFINITY, f64::min), vals.iter().copied().fold(f64::NEG_INFINITY, f64::max))
        };
        let floor = match usual_range(&self.name) {
            Some((a, b)) => (b - a) * MIN_TREND_SPAN,
            None => hi.abs().max(lo.abs()).max(1.0) * MIN_TREND_SPAN,
        };
        if hi - lo < floor {
            let mid = (hi + lo) / 2.0;
            lo = mid - floor / 2.0;
            hi = mid + floor / 2.0;
        }
        (lo, hi)
    }

    /// The trace as path commands in the TREND_BOX: one curve per unbroken run of readings.
    pub fn path(&self) -> String {
        let (w, h) = TREND_BOX;
        let (lo, hi) = self.range();
        let start = self.end - self.span_s;
        let mut runs: Vec<Vec<(f64, f64)>> = vec![Vec::new()];
        for &(t, v) in &self.history {
            let Some(v) = v else {
                runs.push(Vec::new());
                continue;
            };
            let x = ((t - start) / self.span_s * w).max(0.0);
            let run = runs.last_mut().unwrap();
            if run.last().is_some_and(|p| x <= p.0) {
                run.pop(); // the left edge holds older points: keep the newest
            }
            // 2 units inside the box at top and bottom, so the stroke is not clipped
            run.push((x, 2.0 + (h - 4.0) * (1.0 - (v - lo) / (hi - lo))));
        }
        let mut out = String::new();
        for run in runs.iter().filter(|r| !r.is_empty()) {
            let pts = monotone_curve(run, CURVE_STEP);
            out.push_str(&format!("M {:.1} {:.1} ", pts[0].0, pts[0].1));
            if pts.len() == 1 {
                out.push_str(&format!("L {:.1} {:.1} ", pts[0].0 + 2.0, pts[0].1)); // one reading: a dot
            }
            for p in &pts[1..] {
                out.push_str(&format!("L {:.1} {:.1} ", p.0, p.1));
            }
        }
        out.trim_end().to_string()
    }
}

/// A smooth curve through the points (x rising), a point about every `step` along x. A monotone cubic
/// (Fritsch-Carlson): between two points it never goes above or below both, so it shows no value that was not read.
pub fn monotone_curve(pts: &[(f64, f64)], step: f64) -> Vec<(f64, f64)> {
    let n = pts.len();
    if n < 3 {
        return pts.to_vec();
    }
    let xs: Vec<f64> = pts.iter().map(|p| p.0).collect();
    let ys: Vec<f64> = pts.iter().map(|p| p.1).collect();
    let d: Vec<f64> = (0..n - 1).map(|i| (ys[i + 1] - ys[i]) / (xs[i + 1] - xs[i])).collect();
    let mut m = vec![0.0; n];
    m[0] = d[0];
    m[n - 1] = d[n - 2];
    for i in 1..n - 1 {
        m[i] = if d[i - 1] * d[i] <= 0.0 { 0.0 } else { (d[i - 1] + d[i]) / 2.0 };
    }
    for i in 0..n - 1 {
        if d[i] == 0.0 {
            m[i] = 0.0;
            m[i + 1] = 0.0;
            continue;
        }
        let (a, b) = (m[i] / d[i], m[i + 1] / d[i]);
        let s = a * a + b * b;
        if s > 9.0 {
            let k = 3.0 / s.sqrt();
            m[i] = k * a * d[i];
            m[i + 1] = k * b * d[i];
        }
    }
    let mut out = vec![pts[0]];
    for i in 0..n - 1 {
        let h = xs[i + 1] - xs[i];
        // a damaged recording can give an endless gap: never more than 400 points between two readings
        let steps = if h.is_finite() && step > 0.0 { ((h / step) as usize).clamp(1, 400) } else { 1 };
        for j in 1..=steps {
            let u = j as f64 / steps as f64;
            let h00 = 2.0 * u.powi(3) - 3.0 * u.powi(2) + 1.0;
            let h10 = u.powi(3) - 2.0 * u.powi(2) + u;
            let h01 = -2.0 * u.powi(3) + 3.0 * u.powi(2);
            let h11 = u.powi(3) - u.powi(2);
            out.push((xs[i] + u * h, h00 * ys[i] + h10 * h * m[i] + h01 * ys[i + 1] + h11 * h * m[i + 1]));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_units_and_decimals() {
        assert_eq!(display("map", 760.0, "mmHg"), ("1013".to_string(), "mbar".to_string()));
        assert_eq!(display("coolant_temp", 88.04, "degC"), ("88.0".to_string(), "°C".to_string()));
        assert_eq!(display("trimram", 3.0, "counts from centre"), ("+3".to_string(), String::new()));
        assert_eq!(display("injection_time", 2.345, "ms").0, "2.35");
        assert_eq!(group("lambda_factor"), Some("Mixture"));
        assert_eq!(label("status_15"), "Status 15");
        assert_eq!(display("lambda_closed_loop", 1.0, "flag"), ("on".to_string(), String::new()));
    }

    #[test]
    fn signal_volts_only_where_checked() {
        let v = signal_volts(EARLY, Some("55 B3 80 AD 08 3D"), "map", 111).unwrap();
        assert!((v - 2.168).abs() < 0.001, "atmospheric MAP is about 2.17 V");
        assert_eq!(signal_volts(EARLY, Some("55 B3 80 AD 08 3D"), "co_trim", 255), Some(0.0));
        assert_eq!(signal_volts(EARLY, Some("55 B3 80 AE 08 3E"), "co_trim", 0), Some(0.0));
        assert_eq!(signal_volts(EARLY, Some("55 B3 80 FF FF FF"), "co_trim", 0), None);
        assert_eq!(signal_volts("iaw-p8-cd85", None, "map", 111), None);
        assert_eq!(signal_volts(EARLY, None, "battery", 111), None);
    }

    #[test]
    fn curve_never_overshoots() {
        let pts = [(0.0, 0.0), (10.0, 10.0), (20.0, 10.0), (30.0, 0.0), (40.0, 5.0)];
        let c = monotone_curve(&pts, 1.0);
        for w in pts.windows(2) {
            let (lo, hi) = (w[0].1.min(w[1].1), w[0].1.max(w[1].1));
            for p in c.iter().filter(|p| p.0 >= w[0].0 && p.0 <= w[1].0) {
                assert!(p.1 >= lo - 1e-9 && p.1 <= hi + 1e-9, "{p:?} outside {lo}..{hi}");
            }
        }
        assert_eq!(*c.last().unwrap(), (40.0, 5.0));
    }

    #[test]
    fn trend_breaks_at_a_gap_and_forgets_old_values() {
        let mut t = Trend::new("rpm");
        for i in 0..5 {
            t.add(f64::from(i), Some(800.0 + f64::from(i)), f64::from(i));
        }
        t.add(5.0, None, 5.0);
        t.add(6.0, Some(900.0), 6.0);
        assert_eq!(t.path().matches('M').count(), 2, "a gap splits the trace");
        t.add(30.0, Some(900.0), 30.0);
        assert_eq!(t.history.len(), 1, "only the last 10 s are kept for a fast read");
        let (lo, hi) = t.range();
        assert!((hi - lo - 210.0).abs() < 1e-9, "a flat trace keeps 3% of the usual range");
    }
}
