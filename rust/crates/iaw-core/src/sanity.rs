//! Plausibility flags: a reading outside its sensor's range is flagged (a tinted row on screen), with the fault
//! the ECU should have set for it. A flag is not a fault: the ECU decides faults; this only says a value looks
//! wrong.
//!
//! Two kinds of limit:
//! - the ECU's own range checks, on the raw reading: early IAW from the 16v ROM (routine $EB5C): temperatures
//!   below 30 or above 215, MAP at or below 1 or at or above 253, throttle at or below 2 or at or above 253.
//!   Families without ROM limits use 32-220 for temperatures (the factory temperature table's valid span).
//! - physical ranges on the value: battery 8-16 V; idle valve 20-90 % with the engine running (over 100 % is
//!   the valve's self-cleaning cycle, not a fault).

use std::collections::BTreeMap;

pub const RUNNING_RPM: f64 = 400.0;

#[derive(Debug, Clone, Copy)]
pub struct RawLimit {
    /// flagged when raw <= low
    pub low: u32,
    /// flagged when raw >= high
    pub high: u32,
    /// the fault the ECU should set
    pub fault: &'static str,
    pub source: &'static str,
}

/// read -> limits on the raw byte, for a family.
pub fn raw_limits(family_id: &str) -> &'static [(&'static str, RawLimit)] {
    const EARLY: [(&str, RawLimit); 4] = [
        ("coolant_temp", RawLimit { low: 29, high: 216, fault: "Coolant temperature sensor", source: "16v ROM $EB5C" }),
        ("air_temp", RawLimit { low: 29, high: 216, fault: "Air temperature sensor", source: "16v ROM $EB5C" }),
        ("map", RawLimit { low: 1, high: 253, fault: "Pressure (MAP) sensor", source: "16v ROM $EB5C" }),
        ("throttle", RawLimit { low: 2, high: 253, fault: "Throttle sensor", source: "16v ROM $EB5C" }),
    ];
    const P8: [(&str, RawLimit); 2] = [
        (
            "coolant_temp",
            RawLimit { low: 31, high: 221, fault: "Coolant temperature sensor", source: "factory temperature table span (plan)" },
        ),
        (
            "air_temp",
            RawLimit { low: 31, high: 221, fault: "Air temperature sensor", source: "factory temperature table span (plan)" },
        ),
    ];
    match family_id {
        "iaw-early-b380" => &EARLY,
        "iaw-p8-cd85" => &P8,
        _ => &[],
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Flag {
    pub read: String,
    pub text: String,
    pub fault: Option<String>,
}

/// `values`: read -> (raw, value) of fresh readings. Returns the flagged ones by read name.
pub fn check(family_id: &str, values: &BTreeMap<String, (u32, f64)>, rpm: Option<f64>) -> BTreeMap<String, Flag> {
    let mut flags = BTreeMap::new();
    for (name, limit) in raw_limits(family_id) {
        if let Some(&(raw, _)) = values.get(*name) {
            if raw <= limit.low || raw >= limit.high {
                let side = if raw <= limit.low { "low" } else { "high" };
                flags.insert(
                    name.to_string(),
                    Flag {
                        read: name.to_string(),
                        text: format!("raw {raw} is at the {side} end, outside the sensor's range ({})", limit.source),
                        fault: Some(limit.fault.to_string()),
                    },
                );
            }
        }
    }
    if let Some(&(_, volts)) = values.get("battery") {
        if !(8.0..=16.0).contains(&volts) {
            flags.insert(
                "battery".into(),
                Flag {
                    read: "battery".into(),
                    text: format!("{volts:.1} V is outside 8-16 V: check the battery, charging and the ECU feed"),
                    fault: None,
                },
            );
        }
    }
    // the P8 shows its valve's self-cleaning cycle as status 0x15 bit 7, not as a duty over 100 %
    let self_cleaning = values.get("status_15").is_some_and(|&(raw, _)| raw & 0x80 != 0);
    if let (Some(&(_, duty)), Some(rpm)) = (values.get("vae"), rpm) {
        if rpm >= RUNNING_RPM && duty <= 100.0 && !self_cleaning && !(20.0..=90.0).contains(&duty) {
            flags.insert(
                "vae".into(),
                Flag {
                    read: "vae".into(),
                    text: format!(
                        "{duty:.0} % at {rpm:.0} rpm is outside 20-90 %: idle air (bypass screw, leaks) or the valve"
                    ),
                    fault: Some("Idle valve (VAE)".into()),
                },
            );
        }
    }
    flags
}
