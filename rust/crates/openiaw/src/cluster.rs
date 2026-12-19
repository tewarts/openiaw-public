//! The Dashboard: a copy of the Delta's instrument cluster, driven by the live values.
//!
//! Ported from the former Python version's ui/dash_model.py (what each dial and lamp shows) and ui/dash_window.py (where
//! things sit and how the needles move). Layout as on the car: throttle where the speedometer is (its odometer
//! windows show the session time and the throttle angle), boost top centre, volt, injection time and coolant
//! below, the rev counter on the right, a 2 x 3 grid of lamps either side of the boost gauge, and the check engine
//! light on the bottom edge.
//!
//! Everything is in design units (720 x 214, the cluster's own proportions); the window scales it. Every value
//! comes from the ECU's reads as the family file converts them; the only calculation of this module's own is
//! boost, the manifold pressure less the outside air pressure (the MAP reading with the engine stopped). A value
//! with no fresh reply drops its needle to the stop in grey, and a lamp whose input this ECU does not send is
//! "absent", never off.

use crate::tiles::display_value;
use iaw_core::families::Family;
use iaw_core::poller::Snapshot;
use iaw_core::session::State;
use std::collections::BTreeMap;
use std::f64::consts::PI;
use std::fmt::Write;

const ATMOSPHERE_MBAR: f64 = 1013.25;
const LOW_BATTERY_V: f64 = 11.8;
const COLD_COOLANT_C: f64 = 75.0;
const P8_FAMILY: &str = "iaw-p8-cd85";
const SYNC_STATUS: &str = "Synchronised (advance valid)";
const VAE_CLEAN_STATUS: &str = "VAE self-cleaning";

/// Needles travel at a steady speed to each new reading, over the time readings are taking to arrive.
const MIN_TRAVEL_S: f64 = 0.05;
const MAX_TRAVEL_S: f64 = 0.6;
const INTERVAL_EMA: f64 = 0.3;

/// What each dial's scale covers; a value outside it pins the needle at the end stop.
pub const GAUGES: [(&str, f64, f64); 6] = [
    ("throttle", 0.0, 90.0),
    ("boost", 0.0, 1.2),
    ("rpm", 0.0, 9000.0),
    ("battery", 9.0, 15.0),
    ("injection_time", 0.0, 12.0),
    ("coolant_temp", 50.0, 130.0),
];

fn gauge(key: &str) -> (f64, f64) {
    GAUGES.iter().find(|g| g.0 == key).map(|g| (g.1, g.2)).unwrap_or((0.0, 1.0))
}

// ---- colours: the cluster keeps its own black-and-yellow look ---------------------------------------------

/// Colour slots of the static drawing; the window picks the day or night value (ui/dash.slint, colour()).
/// Panel, Hub and HubEdge are used by the window directly.
#[allow(dead_code)]
#[derive(Clone, Copy)]
#[repr(i32)]
pub enum C {
    Ink = 0,
    Ring = 1,
    Red = 2,
    Orange = 3,
    Lens = 4,
    Bezel = 5,
    Face = 6,
    Drum = 7,
    DrumEdge = 8,
    Knob = 9,
    KnobEdge = 10,
    KnobCentre = 11,
    Panel = 12,
    Hub = 13,
    HubEdge = 14,
}

/// (day, night) lamp colours by name, as 0xRRGGBB.
struct Pal {
    glyph_off: u32,
    glyph_on: u32,
    glyph_absent: u32,
    lens: u32,
    engine_lens: u32,
    engine_glyph: u32,
}
const DAY: Pal = Pal {
    glyph_off: 0xa88d2a,
    glyph_on: 0x141414,
    glyph_absent: 0x4a4436,
    lens: 0x26272a,
    engine_lens: 0x5a2424,
    engine_glyph: 0xc9a0a0,
};
const NIGHT: Pal = Pal {
    glyph_off: 0x5e4f18,
    glyph_on: 0x0c0c0c,
    glyph_absent: 0x2c2920,
    lens: 0x18191a,
    engine_lens: 0x3a1818,
    engine_glyph: 0x6a4a4a,
};

fn dim(c: u32, f: f64) -> u32 {
    let ch = |s: u32| ((f64::from((c >> s) & 0xff) * f).round() as u32).min(255) << s;
    ch(16) | ch(8) | ch(0)
}

// ---- geometry -----------------------------------------------------------------------------------------------

pub const THROTTLE_DIAL: (f64, f64, f64) = (103.0, 104.0, 93.0);
pub const RPM_DIAL: (f64, f64, f64) = (627.0, 104.0, 92.0);
/// key, cx, cy, the three scale labels, unit, glyph
pub type SmallDial = (&'static str, f64, f64, [f64; 3], &'static str, &'static str);
pub const SMALL_DIALS: [SmallDial; 4] = [
    ("boost", 370.0, 54.0, [0.0, 0.6, 1.2], "bar", "turbo"),
    ("battery", 263.0, 156.0, [9.0, 12.0, 15.0], "volt", "battery"),
    ("injection_time", 370.0, 156.0, [0.0, 6.0, 12.0], "ms", "injector"),
    ("coolant_temp", 478.0, 156.0, [50.0, 90.0, 130.0], "°C", "temp"),
];
const SMALL_R: f64 = 44.0;
const SMALL_SWEEP: f64 = 55.0;

/// The point at angle a (degrees clockwise from 12 o'clock) on a circle.
fn pt(cx: f64, cy: f64, r: f64, a: f64) -> (f64, f64) {
    let a = a.to_radians();
    (cx + r * a.sin(), cy - r * a.cos())
}

fn throttle_angle(v: f64) -> f64 {
    -90.0 + v * 3.0 // 0 at 9 o'clock round to 90 at 6 o'clock, where the speedometer reads 0 to 240
}

fn rpm_angle(v: f64) -> f64 {
    90.0 + v / 1000.0 * 30.0 // 0 at 3 o'clock, clockwise to 9000 at 12, as the Veglia counter
}

fn small_angle(key: &str, v: f64) -> f64 {
    let (lo, hi) = gauge(key);
    -SMALL_SWEEP + (v - lo) / (hi - lo) * 2.0 * SMALL_SWEEP
}

/// Where the needle points for a value (None: the stop); values past the scale pin it at the end.
pub fn needle_angle(key: &str, v: Option<f64>) -> f64 {
    let (lo, hi) = gauge(key);
    let v = v.map_or(lo, |v| v.clamp(lo, hi));
    match key {
        "throttle" => throttle_angle(v),
        "rpm" => rpm_angle(v),
        _ => small_angle(key, v),
    }
}

/// The needles: key, pivot x, pivot y, length, width.
pub fn needle_specs() -> Vec<(&'static str, f64, f64, f64, f64)> {
    let mut v = vec![
        ("throttle", THROTTLE_DIAL.0, THROTTLE_DIAL.1, THROTTLE_DIAL.2 - 16.0, 3.4),
        ("rpm", RPM_DIAL.0, RPM_DIAL.1, RPM_DIAL.2 - 16.0, 3.4),
    ];
    for (key, cx, cy, ..) in SMALL_DIALS {
        v.push((key, cx, cy + 8.0, 32.0, 2.4));
    }
    v
}

/// A path: SVG commands in design units, stroked (width in design units) or filled.
pub struct Shape {
    pub commands: String,
    pub width: f64,
    pub colour: C,
    pub fill: bool,
}

/// A text in design units, centred on (x, y).
pub struct Label {
    pub x: f64,
    pub y: f64,
    pub text: String,
    pub size: f64,
    pub colour: C,
}

fn circle(out: &mut String, cx: f64, cy: f64, r: f64) {
    let _ = write!(out, "M {:.2} {:.2} A {r:.2} {r:.2} 0 1 1 {:.2} {:.2} A {r:.2} {r:.2} 0 1 1 {:.2} {:.2} Z ", cx - r, cy, cx + r, cy, cx - r, cy);
}

/// An arc clockwise from a0 to a1, degrees from 12 o'clock.
fn arc(out: &mut String, cx: f64, cy: f64, r: f64, a0: f64, a1: f64) {
    let (x0, y0) = pt(cx, cy, r, a0);
    let (x1, y1) = pt(cx, cy, r, a1);
    let large = i32::from(a1 - a0 > 180.0);
    let _ = write!(out, "M {x0:.2} {y0:.2} A {r:.2} {r:.2} 0 {large} 1 {x1:.2} {y1:.2} ");
}

fn polyline(out: &mut String, pts: &[f64], close: bool) {
    for (i, p) in pts.chunks(2).enumerate() {
        let _ = write!(out, "{} {:.2} {:.2} ", if i == 0 { "M" } else { "L" }, p[0], p[1]);
    }
    if close {
        out.push_str("Z ");
    }
}

fn rect(out: &mut String, x0: f64, y0: f64, x1: f64, y1: f64) {
    polyline(out, &[x0, y0, x1, y0, x1, y1, x0, y1], true);
}

fn push(shapes: &mut Vec<Shape>, colour: C, width: f64, fill: bool, f: impl FnOnce(&mut String)) {
    let mut commands = String::new();
    f(&mut commands);
    if !commands.trim().is_empty() {
        shapes.push(Shape { commands, width, colour, fill });
    }
}

fn ticks(s: &mut String, cx: f64, cy: f64, r: f64, angles: impl Iterator<Item = f64>, len: f64) {
    for a in angles {
        let (x0, y0) = pt(cx, cy, r, a);
        let (x1, y1) = pt(cx, cy, r - len, a);
        polyline(s, &[x0, y0, x1, y1], false);
    }
}

/// The parts of the cluster that never move, in drawing order.
pub fn static_drawing() -> (Vec<Shape>, Vec<Label>) {
    let mut shapes = Vec::new();
    let mut labels = Vec::new();
    // faces
    push(&mut shapes, C::Bezel, 0.0, true, |s| {
        circle(s, THROTTLE_DIAL.0, THROTTLE_DIAL.1, THROTTLE_DIAL.2 + 3.0);
        circle(s, RPM_DIAL.0, RPM_DIAL.1, RPM_DIAL.2 + 3.0);
        for d in SMALL_DIALS {
            circle(s, d.1, d.2, SMALL_R + 3.0);
        }
    });
    push(&mut shapes, C::Face, 0.0, true, |s| {
        circle(s, THROTTLE_DIAL.0, THROTTLE_DIAL.1, THROTTLE_DIAL.2);
        circle(s, RPM_DIAL.0, RPM_DIAL.1, RPM_DIAL.2);
        for d in SMALL_DIALS {
            circle(s, d.1, d.2, SMALL_R);
        }
    });

    // throttle (in the speedometer's place)
    let (tx, ty, tr) = THROTTLE_DIAL;
    push(&mut shapes, C::Ring, 4.0, false, |s| arc(s, tx, ty, tr - 1.0, -95.0, 40.0));
    push(&mut shapes, C::Ink, 2.2, false, |s| ticks(s, tx, ty, tr - 5.0, (0..=9).map(|i| throttle_angle(f64::from(i) * 10.0)), 11.0));
    push(&mut shapes, C::Ink, 1.3, false, |s| ticks(s, tx, ty, tr - 5.0, (0..9).map(|i| throttle_angle(f64::from(i) * 10.0 + 5.0)), 6.05));
    for v in (0..=90).step_by(10) {
        let (x, y) = pt(tx, ty, tr - 24.0, throttle_angle(f64::from(v)));
        labels.push(Label { x, y, text: v.to_string(), size: if v % 30 == 0 { 15.0 } else { 12.0 }, colour: C::Ink });
    }
    labels.push(Label { x: tx - 58.0, y: ty + 22.0, text: "deg".into(), size: 12.0, colour: C::Ink });
    labels.push(Label { x: tx, y: ty - 16.0, text: "session".into(), size: 11.0, colour: C::Ink });

    // rev counter
    let (rx, ry, rr) = RPM_DIAL;
    push(&mut shapes, C::Ink, 2.2, false, |s| ticks(s, rx, ry, rr - 5.0, (0..=9).map(|i| rpm_angle(f64::from(i) * 1000.0)), 11.0));
    push(&mut shapes, C::Ink, 1.3, false, |s| ticks(s, rx, ry, rr - 5.0, (0..6).map(|i| rpm_angle(f64::from(i) * 1000.0 + 500.0)), 6.05));
    push(&mut shapes, C::Orange, 1.3, false, |s| {
        ticks(s, rx, ry, rr - 5.0, (0..11).map(|i| rpm_angle(6500.0 + f64::from(i) * 250.0)), 6.05)
    });
    push(&mut shapes, C::Red, 7.0, false, |s| arc(s, rx, ry, rr - 7.0, 0.0, 22.0)); // the red block past 90, as printed on the dial
    for v in 0..10 {
        let (x, y) = pt(rx, ry, rr - 25.0, rpm_angle(f64::from(v) * 1000.0));
        labels.push(Label { x, y, text: (v * 10).to_string(), size: if v % 3 == 0 { 17.0 } else { 13.0 }, colour: C::Ink });
    }
    push(&mut shapes, C::Ink, 1.2, false, |s| rect(s, rx + 80.0, ry - 7.0, rx + 90.0, ry + 7.0));
    labels.push(Label { x: rx + 48.0, y: ry - 15.0, text: "RPM x 100".into(), size: 11.0, colour: C::Ink });
    labels.push(Label { x: rx, y: ry - 33.0, text: "OpenIAW".into(), size: 10.0, colour: C::Ink });

    // the small dials
    for (key, cx, cy, marks, unit, glyph_name) in SMALL_DIALS {
        let (lo, hi) = gauge(key);
        let (px, py, r) = (cx, cy + 8.0, 36.0);
        push(&mut shapes, C::Ring, 1.2, false, |s| arc(s, px, py, r + 1.0, -58.0, 58.0));
        let step = (hi - lo) / 10.0;
        let is_mark = |v: f64| marks.iter().any(|m| (v - m).abs() < 1e-6);
        let values: Vec<f64> = (0..=10).map(|i| lo + f64::from(i) * step).collect();
        push(&mut shapes, C::Ink, 2.2, false, |s| {
            ticks(s, px, py, r, values.iter().filter(|v| is_mark(**v)).map(|v| small_angle(key, *v)), 7.0)
        });
        push(&mut shapes, C::Ink, 1.3, false, |s| {
            ticks(s, px, py, r, values.iter().filter(|v| !is_mark(**v)).map(|v| small_angle(key, *v)), 3.85)
        });
        for m in marks {
            let (x, y) = pt(px, py, r - 15.0, small_angle(key, m));
            labels.push(Label { x, y, text: format!("{m}"), size: 12.0, colour: C::Ink });
        }
        labels.push(Label { x: cx + 20.0, y: cy + 27.0, text: unit.into(), size: 11.0, colour: C::Ink });
        let g = glyph(glyph_name, cx - 21.0, cy + 26.0, 1.25);
        push(&mut shapes, C::Ink, 1.5 * 1.25, false, |s| s.push_str(&g.stroke));
        push(&mut shapes, C::Ink, 0.0, true, |s| s.push_str(&g.fill));
    }

    // the indicator arrows: spare, unlit
    push(&mut shapes, C::Lens, 2.5, false, |s| polyline(s, &[175.0, 14.0, 170.0, 18.0, 175.0, 22.0, 170.0, 18.0, 182.0, 18.0], false));
    push(&mut shapes, C::Lens, 0.0, true, |s| polyline(s, &[548.0, 13.0, 557.0, 18.0, 548.0, 23.0], true));

    // the odometer drums and the trip-reset knob (it resets the peak markers)
    push(&mut shapes, C::Drum, 0.0, true, |s| {
        rect(s, tx - 32.0, ty - 38.0, tx + 32.0, ty - 23.0);
        rect(s, tx - 22.0, ty + 22.0, tx + 22.0, ty + 37.0);
    });
    push(&mut shapes, C::DrumEdge, 1.0, false, |s| {
        rect(s, tx - 32.0, ty - 38.0, tx + 32.0, ty - 23.0);
        rect(s, tx - 22.0, ty + 22.0, tx + 22.0, ty + 37.0);
    });
    push(&mut shapes, C::Knob, 0.0, true, |s| circle(s, tx - 30.0, ty + 70.0, 8.0));
    push(&mut shapes, C::KnobEdge, 1.5, false, |s| circle(s, tx - 30.0, ty + 70.0, 8.0));
    push(&mut shapes, C::KnobCentre, 0.0, true, |s| circle(s, tx - 30.0, ty + 70.0, 4.0));

    (shapes, labels)
}

// ---- lamp symbols -------------------------------------------------------------------------------------------

/// A symbol as path commands in design units: what is stroked, what is filled, and an optional text.
#[derive(Default, Clone)]
pub struct Glyph {
    pub stroke: String,
    pub fill: String,
    pub text: Option<(f64, f64, &'static str, f64)>,
}

/// Lamp symbols in the Lancia style, drawn on a +-7.5 unit square around (x, y), scaled by k.
pub fn glyph(name: &str, x: f64, y: f64, k: f64) -> Glyph {
    let mut g = Glyph::default();
    let p = |v: &[f64]| -> Vec<f64> { v.iter().enumerate().map(|(i, v)| if i % 2 == 0 { x + v * k } else { y + v * k }).collect() };
    let line = |g: &mut Glyph, v: &[f64]| polyline(&mut g.stroke, &p(v), false);
    let thermometer = |g: &mut Glyph, dx: f64, dy: f64, wave: bool| {
        polyline(&mut g.stroke, &p(&[dx, dy - 7.0, dx, dy + 2.0]), false);
        circle(&mut g.fill, x + dx * k, y + (dy + 4.0) * k, 2.6 * k);
        polyline(&mut g.stroke, &p(&[dx + 2.0, dy - 5.0, dx + 5.0, dy - 5.0]), false);
        polyline(&mut g.stroke, &p(&[dx + 2.0, dy - 2.0, dx + 5.0, dy - 2.0]), false);
        if wave {
            polyline(&mut g.stroke, &p(&[-7.0, 7.0, -5.0, 6.0, -3.0, 7.0, -1.0, 6.0, 1.0, 7.0, 3.0, 6.0, 5.0, 7.0, 7.0, 6.0]), false);
        }
    };
    let ring = |out: &mut String, cx: f64, cy: f64, r: f64| circle(out, x + cx * k, y + cy * k, r * k);
    let garc = |out: &mut String, cx: f64, cy: f64, r: f64, a0: f64, a1: f64| arc(out, x + cx * k, y + cy * k, r * k, a0, a1);
    match name {
        "turbo" => {
            let t = 0.72;
            let q = 27f64.sqrt();
            line(&mut g, &[-10.0 * t, -6.0 * t, 0.0, -6.0 * t]);
            garc(&mut g.stroke, 0.0, 0.0, 6.0 * t, 0.0, 120.0);
            line(&mut g, &[q * t, 3.0 * t, 10.0 * t, 3.0 * t]);
            line(&mut g, &[10.0 * t, 6.0 * t, 0.0, 6.0 * t]);
            garc(&mut g.stroke, 0.0, 0.0, 6.0 * t, 180.0, 300.0);
            line(&mut g, &[-q * t, -3.0 * t, -10.0 * t, -3.0 * t]);
            ring(&mut g.fill, 0.0, 0.0, 1.3 * t);
            for i in 0..8 {
                let a = f64::from(i) * PI / 4.0 + PI / 8.0;
                line(&mut g, &[a.cos() * 2.0 * t, a.sin() * 2.0 * t, a.cos() * 3.6 * t, a.sin() * 3.6 * t]);
            }
        }
        "battery" => {
            polyline(&mut g.stroke, &p(&[-7.0, -4.0, 7.0, -4.0, 7.0, 5.0, -7.0, 5.0]), true);
            line(&mut g, &[-5.0, -6.0, -2.0, -6.0]);
            line(&mut g, &[2.0, -6.0, 5.0, -6.0]);
            line(&mut g, &[-5.0, 0.5, -2.0, 0.5]);
            line(&mut g, &[2.0, 0.5, 5.0, 0.5]);
            line(&mut g, &[3.5, -1.0, 3.5, 2.0]);
        }
        "injector" => {
            polyline(&mut g.stroke, &p(&[-3.0, -7.0, 3.0, -7.0, 3.0, -3.0, 1.5, 3.0, -1.5, 3.0, -3.0, -3.0]), true);
            line(&mut g, &[0.0, 3.0, 0.0, 5.0]);
            line(&mut g, &[-3.0, 7.0, 0.0, 5.0, 3.0, 7.0]);
        }
        "temp" => thermometer(&mut g, 0.0, 0.0, true),
        "lambda" => g.text = Some((x, y, "λ", 15.0 * k)),
        "clean" => {
            garc(&mut g.stroke, 0.0, 0.0, 5.5, 40.0, 320.0);
            line(&mut g, &[-5.0, -6.5, -3.5, -3.5, -0.5, -4.7]);
        }
        "cold" => {
            thermometer(&mut g, -3.0, -1.0, false);
            line(&mut g, &[5.0, -7.0, 5.0, -1.0]);
            line(&mut g, &[2.4, -5.5, 7.6, -2.5]);
            line(&mut g, &[2.4, -2.5, 7.6, -5.5]);
        }
        "cut" => {
            line(&mut g, &[0.0, -7.0, -5.0, 2.0, -4.0, 5.5, 0.0, 7.0, 4.0, 5.5, 5.0, 2.0, 0.0, -7.0]);
            line(&mut g, &[-7.0, 7.0, 7.0, -7.0]);
        }
        "sync" => {
            ring(&mut g.stroke, 0.0, 0.0, 6.0);
            for a in [0.0f64, 90.0, 180.0, 270.0] {
                let (s, c) = a.to_radians().sin_cos();
                line(&mut g, &[6.0 * s, -6.0 * c, 3.2 * s, -3.2 * c]);
            }
        }
        "test" => {
            polyline(&mut g.stroke, &p(&[0.0, -7.0, 7.5, 6.0, -7.5, 6.0]), true);
            g.text = Some((x, y + 1.5 * k, "!", 10.0 * k));
        }
        "play" => {
            ring(&mut g.stroke, 0.0, 0.0, 7.0);
            polyline(&mut g.fill, &p(&[-2.0, -3.5, 3.5, 0.0, -2.0, 3.5]), true);
        }
        "lock" => {
            polyline(&mut g.stroke, &p(&[-5.0, -1.0, 5.0, -1.0, 5.0, 7.0, -5.0, 7.0]), true);
            line(&mut g, &[-3.0, -1.0, -3.0, -4.0]);
            garc(&mut g.stroke, 0.0, -4.0, 3.0, 270.0, 450.0);
            line(&mut g, &[3.0, -4.0, 3.0, -1.0]);
        }
        "rec" => {
            ring(&mut g.stroke, 0.0, 0.0, 7.0);
            ring(&mut g.fill, 0.0, 0.0, 3.5);
        }
        "memory" => {
            polyline(&mut g.stroke, &p(&[-5.0, -5.0, 5.0, -5.0, 5.0, 5.0, -5.0, 5.0]), true);
            for xx in [-3.0, 0.0, 3.0] {
                line(&mut g, &[xx, -7.0, xx, -5.0]);
                line(&mut g, &[xx, 5.0, xx, 7.0]);
            }
            g.text = Some((x, y, "!", 9.0 * k));
        }
        "engine" => polyline(
            &mut g.stroke,
            &p(&[
                -8.5, -2.0, -6.5, -2.0, -6.5, -4.0, -3.5, -4.0, -3.5, -6.0, 1.5, -6.0, 1.5, -4.0, 3.5, -4.0, 5.5, -2.0,
                7.5, -2.0, 7.5, -4.0, 8.5, -4.0, 8.5, 3.0, 7.5, 3.0, 7.5, 1.0, 5.5, 1.0, 3.5, 4.0, -5.5, 4.0, -6.5, 2.0,
                -8.5, 2.0,
            ]),
            true,
        ),
        "no_link" => {
            line(&mut g, &[-8.0, 0.0, -3.0, 0.0]);
            line(&mut g, &[3.0, 0.0, 8.0, 0.0]);
            line(&mut g, &[-3.0, -4.0, -3.0, 4.0]);
            line(&mut g, &[3.0, -4.0, 3.0, 4.0]);
            line(&mut g, &[-5.0, 7.0, 5.0, -7.0]);
        }
        _ => {}
    }
    g
}

/// The lamps in cluster order: key, glyph, lit colour, x, y, radius, tip.
pub const LAMPS: [(&str, &str, u32, f64, f64, f64, &str); 14] = [
    ("loop", "lambda", 0x5bc25f, 230.0, 20.0, 13.0, "Closed loop on the lambda probe"),
    ("clean", "clean", 0xe9b51f, 288.0, 20.0, 13.0, "Idle valve self-cleaning"),
    ("overboost", "turbo", 0xf07a1e, 230.0, 56.0, 13.0, "Overboost valve driven (duty above 0)"),
    ("cold", "cold", 0x4d9fe8, 288.0, 56.0, 13.0, "Coolant below 75 °C: the ECU does not check the lambda probe yet"),
    ("cut", "cut", 0xe9b51f, 230.0, 92.0, 13.0, "Fuel cut-off on the overrun (injection 0 ms with the engine running)"),
    ("sync", "sync", 0x5bc25f, 288.0, 92.0, 13.0, "Engine turning"),
    ("battery", "battery", 0xe0362c, 448.0, 20.0, 13.0, "Battery below 11.8 V"),
    ("test", "test", 0xf07a1e, 503.0, 20.0, 13.0, "Actuator test running"),
    ("replay", "play", 0x4d9fe8, 448.0, 56.0, 13.0, "Replaying a log: nothing is sent"),
    ("read_only", "lock", 0xe9b51f, 503.0, 56.0, 13.0, "Read-only session (Skip ISO)"),
    ("logging", "rec", 0xe0362c, 448.0, 92.0, 13.0, "Logging to a file"),
    ("stored", "memory", 0xe9b51f, 503.0, 92.0, 13.0, "Fault stored in the ECU's memory"),
    ("no_data", "no_link", 0xe9b51f, 196.0, 187.0, 10.0, "No fresh reply from the ECU"),
    ("check_engine", "engine", 0xff3b2b, 540.0, 183.0, 11.0, "Check engine (injection) light: a fault is active"),
];
const NOT_SENT: &str = ": not sent by this ECU";

/// A lamp's colours (lens, symbol) for its state: Some(true) lit, Some(false) off, None not sent by this ECU.
pub fn lamp_colours(key: &str, lit_colour: u32, on: Option<bool>, night: bool) -> (u32, u32) {
    let p = if night { &NIGHT } else { &DAY };
    let off_lens = if key == "check_engine" { p.engine_lens } else { p.lens };
    match on {
        Some(true) => (if night { dim(lit_colour, 0.6) } else { lit_colour }, p.glyph_on),
        Some(false) => (off_lens, if key == "check_engine" { p.engine_glyph } else { p.glyph_off }),
        None => (off_lens, p.glyph_absent),
    }
}

// ---- what the cluster shows ---------------------------------------------------------------------------------

/// The outside air pressure boost is measured from: the latest MAP reading with the engine stopped (rpm 0), kept
/// for the session. Until there is one, 1013 mbar is assumed.
#[derive(Default)]
pub struct BoostReference {
    pub mbar: Option<f64>,
}

impl BoostReference {
    pub fn value(&self) -> f64 {
        self.mbar.unwrap_or(ATMOSPHERE_MBAR)
    }
}

pub struct DashState {
    /// in the dial's unit; None: no fresh value
    pub gauges: BTreeMap<&'static str, Option<f64>>,
    /// None: this ECU does not send what the lamp needs
    pub lamps: BTreeMap<&'static str, Option<bool>>,
    pub tips: BTreeMap<&'static str, String>,
    /// (label, value text) for the line under the cluster
    pub strip: Vec<(String, String)>,
    pub throttle_text: String,
}

pub fn dash_state(snap: &Snapshot, family: &Family, boost_ref: &mut BoostReference) -> DashState {
    let lost = snap.state == Some(State::Lost);
    let reads = &family.data.reads;
    let unit = |name: &str| reads.get(name).map(|r| r.unit.as_str()).unwrap_or("");
    let fresh = |name: &str| -> Option<f64> {
        let r = snap.values.get(name)?;
        (!r.stale && !lost).then_some(r.value)
    };
    let shown = |name: &str| fresh(name).map(|v| display_value(v, unit(name)).0);

    let rpm = shown("rpm");
    let map_main = shown("map");
    if rpm == Some(0.0)
        && let Some(m) = map_main
    {
        boost_ref.mbar = Some(m);
    }
    // the manifold pressure from the second (3 bar) sensor where the family switches to it, as the factory tester
    let manifold = map_main.map(|main| {
        if let Some(sw) = reads.get("map").and_then(|r| r.switch_to.as_ref())
            && snap.values.get("map").is_some_and(|r| r.raw > sw.above_raw)
            && let Some(alt) = shown(&sw.read)
        {
            return alt;
        }
        main
    });
    let boost = manifold.map(|m| (m - boost_ref.value()) / 1000.0);
    let mut gauges = BTreeMap::new();
    for name in ["throttle", "rpm", "battery", "injection_time", "coolant_temp"] {
        gauges.insert(name, shown(name));
    }
    gauges.insert("boost", boost);

    let p8 = family.id == P8_FAMILY;
    let status = &snap.status;
    let mut lamps: BTreeMap<&'static str, Option<bool>> = BTreeMap::new();
    let mut lamp = |key: &'static str, needs: &[&str], test: &dyn Fn(&[f64]) -> bool| {
        if needs.iter().any(|n| !snap.values.contains_key(*n)) {
            lamps.insert(key, None);
            return;
        }
        let got: Vec<Option<f64>> = needs.iter().map(|n| shown(n)).collect();
        let on = got.iter().all(Option::is_some) && test(&got.iter().map(|g| g.unwrap()).collect::<Vec<_>>());
        lamps.insert(key, Some(on));
    };
    lamp("loop", &["lambda_closed_loop"], &|v| v[0] >= 1.0);
    if p8 {
        lamp("clean", &["status_15"], &|_| status.iter().any(|s| s == VAE_CLEAN_STATUS));
        lamp("sync", &["status_15"], &|_| status.iter().any(|s| s == SYNC_STATUS));
        lamp("cut", &["rpm", "injection_time"], &|v| v[0] > 0.0 && v[1] == 0.0);
    } else {
        lamp("clean", &["vae"], &|v| v[0] > 100.0);
        lamp("sync", &["rpm"], &|v| v[0] > 0.0);
    }
    lamp("overboost", &["overboost_command"], &|v| v[0] > 0.0);
    lamp("cold", &["coolant_temp"], &|v| v[0] < COLD_COOLANT_C);
    lamp("battery", &["battery"], &|v| v[0] < LOW_BATTERY_V);
    if !p8 {
        lamps.insert("cut", None); // only the Evo 2's notes say what 0 ms means
    }
    // test, replay and logging are lit by the screen, which knows what the program is doing
    lamps.insert("read_only", Some(snap.state == Some(State::ReadOnly)));
    let has_stored = family.data.faults.views.contains_key("stored");
    lamps.insert(
        "stored",
        has_stored.then(|| snap.faults_confirmed && snap.faults.iter().any(|f| f.view == "stored")),
    );
    lamps.insert("check_engine", Some(snap.faults_confirmed && snap.faults.iter().any(|f| f.view == "active")));
    lamps.insert("no_data", Some(lost || rpm.is_none()));

    let mut tips = BTreeMap::new();
    for (key, _, _, _, _, _, tip) in LAMPS {
        let mut t = if key == "sync" && p8 { "ECU synchronised: advance valid".to_string() } else { tip.to_string() };
        if lamps.get(key).copied().flatten().is_none() && lamps.contains_key(key) {
            t.push_str(NOT_SENT);
        }
        tips.insert(key, t);
    }

    let mut strip = Vec::new();
    strip.push((
        "Boost".to_string(),
        match boost {
            Some(b) => format!("{b:+.2} bar{}", if boost_ref.mbar.is_none() { " (1013 mbar outside assumed)" } else { "" }),
            None => "--".into(),
        },
    ));
    strip.push(("MAP".to_string(), manifold.map_or("--".into(), |m| format!("{m:.0} mbar"))));
    // the wideband lead's reading, when one is read (or was, in a replay)
    if snap.values.contains_key(iaw_core::wideband::AFR_READ) {
        let afr = snap.values.get(iaw_core::wideband::AFR_READ).filter(|r| !r.stale && !lost);
        strip.push((
            "Wideband".to_string(),
            afr.map_or("--".into(), |r| format!("{:.1} AFR (lambda {:.2})", r.value, r.value / iaw_core::wideband::STOICH_PETROL)),
        ));
    }
    for name in ["advance", "air_temp", "vae", "lambda_correction", "lambda_factor", "overboost_command"] {
        if !snap.values.contains_key(name) {
            continue;
        }
        let text = match fresh(name) {
            Some(v) => {
                let (t, u) = crate::tiles::display(name, v, unit(name));
                if u.is_empty() { t } else { format!("{t} {u}") }
            }
            None => "--".into(),
        };
        strip.push((crate::tiles::label(name), text));
    }
    let throttle_text = gauges["throttle"].map_or("--".into(), |t| format!("{t:.0}°"));
    DashState { gauges, lamps, tips, strip, throttle_text }
}

// ---- needle motion ------------------------------------------------------------------------------------------

/// One needle's travel: from where it is to the newest reading, over the time readings are taking to arrive. It
/// only ever moves towards a reading the ECU sent; it adds nothing past it.
pub struct NeedleMotion {
    pub key: &'static str,
    pub cur: f64,
    pub target: f64,
    start: f64,
    t0: f64,
    travel: f64,
    last_reading: Option<f64>,
    pub stale: bool,
}

impl NeedleMotion {
    pub fn new(key: &'static str) -> Self {
        let a = needle_angle(key, None);
        NeedleMotion { key, cur: a, target: a, start: a, t0: 0.0, travel: MIN_TRAVEL_S, last_reading: None, stale: true }
    }

    pub fn aim(&mut self, value: Option<f64>, now: f64) {
        self.stale = value.is_none();
        let angle = needle_angle(self.key, value);
        if angle == self.target {
            return;
        }
        if let Some(last) = self.last_reading {
            let gap = (now - last).clamp(MIN_TRAVEL_S, MAX_TRAVEL_S);
            self.travel += (gap - self.travel) * INTERVAL_EMA;
        }
        self.last_reading = Some(now);
        self.start = self.cur;
        self.target = angle;
        self.t0 = now;
    }

    /// Moves along the travel; true when the needle moved.
    pub fn step(&mut self, now: f64) -> bool {
        let frac = if self.travel > 0.0 { (now - self.t0) / self.travel } else { 1.0 };
        let pos = if frac >= 1.0 { self.target } else { self.start + (self.target - self.start) * frac.max(0.0) };
        let moved = pos != self.cur;
        self.cur = pos;
        moved
    }
}

/// Where a peak marker sits for a value, in design units.
pub fn peak_point(key: &str, v: f64) -> (f64, f64) {
    if key == "rpm" {
        let (cx, cy, r) = RPM_DIAL;
        return pt(cx, cy, r - 3.0, rpm_angle(v));
    }
    let d = SMALL_DIALS.iter().find(|d| d.0 == key).unwrap();
    pt(d.1, d.2 + 8.0, 37.5, small_angle(key, v))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn needle_angles_follow_the_dials() {
        assert_eq!(needle_angle("throttle", Some(0.0)), -90.0);
        assert_eq!(needle_angle("throttle", Some(90.0)), 180.0);
        assert_eq!(needle_angle("rpm", Some(0.0)), 90.0);
        assert_eq!(needle_angle("rpm", Some(9000.0)), 360.0);
        assert_eq!(needle_angle("rpm", Some(12000.0)), 360.0, "past the scale pins at the end");
        assert_eq!(needle_angle("boost", None), -SMALL_SWEEP, "no value: the stop");
        assert_eq!(needle_angle("coolant_temp", Some(130.0)), SMALL_SWEEP);
    }

    #[test]
    fn needle_travels_over_the_reading_interval() {
        let mut n = NeedleMotion::new("rpm");
        n.aim(Some(3000.0), 0.0);
        n.step(0.0);
        assert_eq!(n.cur, 90.0);
        n.step(1.0);
        assert_eq!(n.cur, 180.0, "arrives");
        n.aim(Some(6000.0), 1.3);
        n.step(1.3 + n.travel / 2.0);
        assert!((n.cur - 225.0).abs() < 1e-9, "half way at half the travel time");
        n.aim(None, 2.0);
        assert!(n.stale);
        n.step(5.0);
        assert_eq!(n.cur, 90.0, "a stale needle drops to the stop");
    }

    #[test]
    fn drawing_and_glyphs_are_paths() {
        let (shapes, labels) = static_drawing();
        assert!(shapes.iter().all(|s| s.commands.starts_with('M')));
        assert!(labels.iter().any(|l| l.text == "RPM x 100"));
        for (_, g, ..) in LAMPS {
            let gl = glyph(g, 100.0, 100.0, 1.0);
            assert!(!gl.stroke.is_empty() || !gl.fill.is_empty() || gl.text.is_some(), "{g} draws nothing");
        }
    }

    #[test]
    fn lamp_colours_by_state() {
        assert_eq!(lamp_colours("loop", 0x5bc25f, Some(true), false), (0x5bc25f, DAY.glyph_on));
        assert_eq!(lamp_colours("loop", 0x5bc25f, None, false).1, DAY.glyph_absent);
        assert_eq!(lamp_colours("check_engine", 0xff3b2b, Some(false), false).0, DAY.engine_lens);
    }
}
