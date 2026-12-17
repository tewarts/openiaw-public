//! The Ferrari F40: two IAW 04F, one for each bank of cylinders, each on its own diagnostic plug (ECU pins 8 and
//! 27). The 04F is the same MC6803U4 ECU as the Integrale's 04 and 4W, with the same single-byte read commands
//! (v4.1 blueprint; no 04F ROM or F40 frame has been examined, so this is an assumption), so its readings come
//! from the early IAW family file.
//!
//! What is known, and where from:
//! - Which bank an ECU runs is set in the loom, not sent over the diagnostic line, so the bank of each lead is the
//!   user's say-so. The v4 pin table says pin 13 grounded on the right bank (cylinders 1-4), open on the left
//!   (5-8); that row has no source (RP Lab's published material does not give it), so it is unconfirmed.
//! - The bank-specific pins (RP Lab) are in the Workshop screen's F40 pinout.
//! - The two banks share the plenum, the throttle linkage and the coolant, so their readings should agree. The
//!   three cross-bank checks and their limits are rules of thumb from the earlier v4 program (the v4.1 blueprint
//!   credits the throttle limit to RP Lab, but it is not in RP Lab's published material). No factory or ECU
//!   source gives them, so they only ever warn.
//! - RP Lab tests per bank: injectors 1-4, ignition 1 and 2, boost valve, "aux device on pin 12". The v4.1
//!   blueprint allows 0x80-0x83 only, to be offered once the 04F's frame is confirmed; 0x84 and the bank-specific
//!   outputs have no confirmed opcode on the 04F.
//!
//! Not known: the 04F's ID frame. No F40 frame has been seen from a car (the v4 profiles' "55 B3 80 F4 01 04" and
//! "... F4 02 04" have no source), so an F40 ECU is never fully identified and never offered tests; it is read as
//! an early IAW, read only, and its frame is shown so it can be added to the family file once confirmed.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bank {
    /// pin 13 grounded: cylinders 1-4
    Right,
    /// pin 13 open: cylinders 5-8
    Left,
}

impl Bank {
    pub fn other(self) -> Bank {
        match self {
            Bank::Right => Bank::Left,
            Bank::Left => Bank::Right,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Bank::Right => "Right bank (cylinders 1-4)",
            Bank::Left => "Left bank (cylinders 5-8)",
        }
    }

    pub fn short(self) -> &'static str {
        match self {
            Bank::Right => "Right bank",
            Bank::Left => "Left bank",
        }
    }

    pub fn cylinders(self) -> [u8; 4] {
        match self {
            Bank::Right => [1, 2, 3, 4],
            Bank::Left => [5, 6, 7, 8],
        }
    }
}

pub const THROTTLE_SYNC_V: f64 = 0.15;
pub const PLENUM_MBAR: f64 = 45.0;
pub const THERMAL_C: f64 = 10.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Good,
    Warn,
    Fault,
    /// one bank or both have no fresh reading
    NoData,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Check {
    pub name: &'static str,
    pub level: Level,
    pub text: String,
    pub source: &'static str,
}

/// One bank's latest fresh readings, in the units the checks use; None where there is no fresh reading.
#[derive(Debug, Clone, Default)]
pub struct BankReadings {
    /// the throttle sensor's signal, volts (converter reading x 5 / 256, as tiles.rs reads it)
    pub throttle_v: Option<f64>,
    pub map_mbar: Option<f64>,
    pub coolant_c: Option<f64>,
    pub air_c: Option<f64>,
}

/// The three cross-bank checks.
pub fn checks(right: &BankReadings, left: &BankReadings) -> Vec<Check> {
    let mut out = Vec::new();
    out.push(match (right.throttle_v, left.throttle_v) {
        (Some(a), Some(b)) => {
            let d = (a - b).abs();
            Check {
                name: "Throttle sync",
                level: if d > THROTTLE_SYNC_V { Level::Warn } else { Level::Good },
                text: format!(
                    "Throttle signals {a:.2} V and {b:.2} V: {d:.2} V apart ({}; at most {THROTTLE_SYNC_V:.2} V). Far apart means the linkage between the two throttle bodies needs setting.",
                    if d > THROTTLE_SYNC_V { "out of step" } else { "in step" }
                ),
                source: "rule of thumb from the v4 program, not from a factory or ECU source",
            }
        }
        _ => no_data("Throttle sync", "rule of thumb from the v4 program, not from a factory or ECU source"),
    });
    out.push(match (right.map_mbar, left.map_mbar) {
        (Some(a), Some(b)) => {
            let d = (a - b).abs();
            Check {
                name: "Plenum",
                level: if d > PLENUM_MBAR { Level::Warn } else { Level::Good },
                text: format!(
                    "Manifold pressure {a:.0} and {b:.0} mbar: {d:.0} mbar apart (at most {PLENUM_MBAR:.0}). The banks share the plenum, so a wide gap points at a sensor, its pipe or a leak."
                ),
                source: "rule of thumb from the v4 program, not from a factory or ECU source",
            }
        }
        _ => no_data("Plenum", "rule of thumb from the v4 program, not from a factory or ECU source"),
    });
    let pairs = [("coolant", right.coolant_c, left.coolant_c), ("air", right.air_c, left.air_c)];
    let known: Vec<(&str, f64, f64)> = pairs.iter().filter_map(|(n, a, b)| Some((*n, (*a)?, (*b)?))).collect();
    out.push(if known.is_empty() {
        no_data("Thermal", "rule of thumb from the v4 program, not from a factory or ECU source")
    } else {
        let worst = known.iter().map(|(_, a, b)| (a - b).abs()).fold(0.0, f64::max);
        let parts: Vec<String> = known.iter().map(|(n, a, b)| format!("{n} {a:.0} and {b:.0} °C")).collect();
        Check {
            name: "Thermal",
            level: if worst > THERMAL_C { Level::Warn } else { Level::Good },
            text: format!(
                "{}: at most {worst:.0} °C apart (limit {THERMAL_C:.0}). The banks share the coolant and the intake air, so a wide gap points at one sensor or its wiring.",
                capitalise(&parts.join(", "))
            ),
            source: "rule of thumb from the v4 program, not from a factory or ECU source",
        }
    });
    out
}

fn no_data(name: &'static str, source: &'static str) -> Check {
    Check { name, level: Level::NoData, text: "Needs a fresh reading from both banks.".into(), source }
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bank(t: f64, map: f64, ect: f64) -> BankReadings {
        BankReadings { throttle_v: Some(t), map_mbar: Some(map), coolant_c: Some(ect), air_c: Some(30.0) }
    }

    #[test]
    fn checks_use_the_blueprint_limits() {
        let c = checks(&bank(0.50, 400.0, 85.0), &bank(0.60, 430.0, 88.0));
        assert!(c.iter().all(|c| c.level == Level::Good), "{c:?}");
        let c = checks(&bank(0.50, 400.0, 85.0), &bank(0.70, 460.0, 97.0));
        assert_eq!(c[0].level, Level::Warn);
        assert_eq!(c[1].level, Level::Warn);
        assert_eq!(c[2].level, Level::Warn);
        assert!(c[2].text.starts_with("Coolant 85 and 97 °C"), "{}", c[2].text);
    }

    #[test]
    fn a_missing_reading_is_no_data() {
        let c = checks(&BankReadings::default(), &bank(0.5, 400.0, 85.0));
        assert!(c.iter().all(|c| c.level == Level::NoData));
    }

    #[test]
    fn banks_are_opposite() {
        assert_eq!(Bank::Right.other(), Bank::Left);
        assert_eq!(Bank::Left.cylinders(), [5, 6, 7, 8]);
    }
}
