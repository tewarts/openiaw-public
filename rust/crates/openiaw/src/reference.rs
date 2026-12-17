//! The reference data (data/reference.json, first exported from the former Python version): the "?" help for each live value
//! and each test, the idle set-up and the wiring check guides (from the workshop manual), and the pinout tables.
//! Every expected value carries its source. How a number is calculated is not in the data: it is built here from
//! the connected ECU's own family file, so it is always the conversion actually used.

use crate::tiles;
use iaw_core::families::ReadSpec;
use iaw_core::formulas::{Formula, Tables};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::sync::OnceLock;

#[derive(Debug, Deserialize)]
pub struct Expect {
    pub condition: String,
    pub value: String,
    pub source: String,
}

#[derive(Debug, Deserialize)]
pub struct Help {
    pub what: String,
    pub expected: Vec<Expect>,
    pub notes: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct Target {
    #[serde(default)]
    pub base_idle: bool,
    pub low: Option<f64>,
    pub high: Option<f64>,
}

#[derive(Debug, Deserialize)]
pub struct IdleStep {
    pub key: String,
    pub title: String,
    pub text: Vec<String>,
    pub checks: Vec<String>,
    pub live: Vec<String>,
    pub source: String,
    pub optional: bool,
    pub engine_running: bool,
    pub target: Option<Target>,
}

#[derive(Debug, Deserialize)]
pub struct Measure {
    #[serde(rename = "where")]
    pub place: String,
    pub meter: String,
    pub when: String,
    pub expect: String,
}

#[derive(Debug, Deserialize)]
pub struct WiringStep {
    pub key: String,
    pub title: String,
    pub measures: Vec<Measure>,
    pub wrong: Vec<String>,
    pub notes: Vec<String>,
    pub live: Vec<String>,
    pub tests: Vec<String>,
    pub source: String,
    pub optional: bool,
}

#[derive(Debug, Deserialize)]
pub struct Guide<S> {
    pub source: String,
    pub steps: Vec<S>,
}

#[derive(Debug, Deserialize)]
pub struct PinRow {
    pub pin: String,
    pub part: String,
    pub spec: String,
    pub live: Option<String>,
    pub source: String,
}

#[derive(Debug, Deserialize)]
pub struct Pinout {
    pub title: String,
    pub rows: Vec<PinRow>,
}

#[derive(Debug, Deserialize)]
pub struct Reference {
    pub read_help: BTreeMap<String, Help>,
    pub test_help: BTreeMap<String, Help>,
    pub idle_setup: Guide<IdleStep>,
    pub wiring_check: Guide<WiringStep>,
    pub pinouts: BTreeMap<String, Pinout>,
    pub pin_reads: BTreeMap<String, Vec<String>>,
    pub pin_status: BTreeMap<String, String>,
}

pub fn reference() -> &'static Reference {
    static R: OnceLock<Reference> = OnceLock::new();
    R.get_or_init(|| serde_json::from_str(include_str!("../data/reference.json")).expect("data/reference.json is valid"))
}

/// No thousands separator and no trailing zeros, as the Python help writes numbers.
pub fn num(x: f64) -> String {
    let s = format!("{x:.6}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.to_string() }
}

fn sentence(text: &str) -> String {
    let t = text.trim();
    if t.ends_with(['.', '!', '?']) { t.to_string() } else { format!("{t}.") }
}

fn signed(b: f64) -> String {
    format!("{} {}", if b >= 0.0 { "+" } else { "-" }, num(b.abs()))
}

/// The display unit and factor for a family unit (tiles::display_value's conversion).
fn display_unit(unit: &str) -> (String, f64) {
    let (v, u) = tiles::display_value(1.0, unit);
    (u.to_string(), v)
}

/// How the family file turns the reply into the shown value, in words (a port of ui/read_help.py calculation).
pub fn calculation(spec: &ReadSpec, name: &str, tables: &Tables) -> Vec<String> {
    let cmds = spec.cmds();
    let mut lines = Vec::new();
    if spec.bits == 16 && cmds.len() >= 2 {
        lines.push(format!(
            "The ECU sends two bytes: the high byte for command 0x{:02X} and the low byte for 0x{:02X}. raw = high x 256 + low.",
            cmds[0], cmds[1]
        ));
    } else {
        lines.push(format!("The ECU sends one byte for command 0x{:02X}: raw, 0-255.", cmds.first().copied().unwrap_or(0)));
    }
    let unit = &spec.unit;
    match &spec.formula {
        Formula::Linear { a, b, round } => {
            let scaled = if *a == 1.0 { "raw".to_string() } else { format!("{} x raw", num(*a)) };
            let mut text = if *b != 0.0 { format!("value = {scaled} {}", signed(*b)) } else { format!("value = {scaled}") };
            if round.is_some() {
                text.push_str(", rounded down");
            }
            lines.push(format!("{text} ({unit})."));
        }
        Formula::Reciprocal { k } => {
            let extra = if name == "rpm" { " raw is the time for half a crankshaft revolution in microseconds." } else { "" };
            lines.push(format!("value = {} / raw ({unit}); raw 0 means stopped.{extra}", num(*k)));
        }
        Formula::Piecewise { split, below, above } => {
            lines.push(format!(
                "Below raw {}: value = {} x raw {}; from raw {}: value = {} x raw {} ({unit}).",
                num(*split),
                num(below.a),
                signed(below.b),
                num(*split),
                num(above.a),
                signed(above.b)
            ));
        }
        Formula::Table { table, scale } => {
            lines.push(format!("Looked up in the factory table '{table}' (one entry per raw value), times {} ({unit}).", num(*scale)));
            if let Some(note) = tables.get(table).and_then(|t| t.note.as_deref()) {
                lines.push(sentence(note));
            }
        }
        Formula::Bit { bit } => lines.push(format!("value = bit {bit} of the byte (1 = set).")),
        Formula::Raw => lines.push("Shown as the raw byte, unconverted.".into()),
    }
    let (disp, factor) = display_unit(unit);
    if factor != 1.0 {
        lines.push(format!("Shown in {disp}: {unit} x {}.", num(factor)));
    }
    if unit == "counts from centre" {
        lines.push("Shown signed: + above the centre, - below it.".into());
    }
    if let Some(sw) = &spec.switch_to {
        lines.push(format!("Above raw {} the factory tester shows '{}' instead.", sw.above_raw, tiles::label(&sw.read)));
    }
    if let Some(note) = &spec.note {
        lines.push(sentence(note));
    }
    lines.push(format!(
        "Source: {} (confidence: {}).",
        spec.sourced.source.as_deref().unwrap_or("not given"),
        spec.sourced.confidence.as_deref().unwrap_or("?")
    ));
    lines
}

/// The calculation on one raw value: "raw 116 -> 789 mmHg -> 1052 mbar".
pub fn worked(spec: &ReadSpec, tables: &Tables, raw: Option<u32>) -> String {
    let Some(raw) = raw else { return "No fresh reply from the ECU.".into() };
    let value = spec.formula.evaluate(raw, tables);
    let unit = &spec.unit;
    let (disp, factor) = display_unit(unit);
    let mut text = format!("raw {raw}");
    if spec.bits == 16 {
        text.push_str(&format!(" (high {}, low {})", raw >> 8, raw & 0xFF));
    }
    text.push_str(&format!(" -> {} {unit}", num((value * 1e4).round() / 1e4)));
    if factor != 1.0 {
        text.push_str(&format!(" -> {} {disp}", num((value * factor * 10.0).round() / 10.0)));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_loads_and_numbers_read_as_in_python() {
        let r = reference();
        assert!(r.read_help.contains_key("rpm"));
        assert!(r.test_help.contains_key("fuel_pump"));
        assert_eq!(r.idle_setup.steps.first().map(|s| s.key.as_str()), Some("throttle_pot"));
        assert!(r.pinouts["delta"].rows.len() >= 30);
        assert_eq!(num(1.33322), "1.33322");
        assert_eq!(num(1052.0), "1052");
        assert_eq!(num(-0.0), "0");
    }

    #[test]
    fn calculation_names_the_real_conversion() {
        let families = iaw_core::families::builtin_families().unwrap();
        let fam = families.get("iaw-early-b380").unwrap();
        let spec = &fam.data.reads["map"];
        let lines = calculation(spec, "map", &fam.tables);
        assert!(lines.iter().any(|l| l.contains("Shown in mbar: mmHg x 1.33322.")), "{lines:?}");
        let w = worked(spec, &fam.tables, Some(116));
        assert!(w.starts_with("raw 116 -> ") && w.ends_with(" mbar"), "{w}");
    }
}
