//! Bench engine model for the simulator: physical values only (rpm, mmHg, degrees, volts, %), driven by the
//! sliders. The simulated ECU turns them into the ECU's raw bytes with the factory reference tables; nothing here
//! knows a command number or an encoding.

use std::collections::{BTreeMap, BTreeSet};

pub const BARO_MMHG: f64 = 760.0;

#[derive(Debug, Clone)]
pub struct BenchModel {
    pub rpm: f64,
    pub tps_deg: f64,
    pub ect_c: f64,
    pub iat_c: f64,
    pub batt_v: f64,
    /// fault names forced on, e.g. "Throttle sensor"
    pub injected_faults: BTreeSet<String>,
    /// read -> true for a sensor shorted to ground, false for open circuit
    pub shorted: BTreeMap<String, bool>,
    /// what the simulated ECU is driving now: the test byte of the actuator test it runs
    pub running_test: Option<u8>,
    /// every bit-7 byte the ECU has received (unlock, test and stop bytes), oldest first
    pub test_bytes: Vec<u8>,
    /// a drive-cycle script (the former Python version's .rbt): (duration ms, rpm from, rpm to) steps, looped
    pub drive_cycle: Vec<(f64, f64, f64)>,
    pub drive_active: bool,
    pub drive_step: usize,
    drive_elapsed_ms: f64,
    last: Option<f64>,
    phase: f64,
}

/// The former Python version's default drive cycle.
pub const DEFAULT_DRIVE_CYCLE: &str = "# duration_ms|rpm_from|rpm_to\n2000|850|850\n3000|850|4500\n2500|4500|6200\n2500|6200|900\n";

/// Lines "duration_ms|rpm_from|rpm_to"; # and ; start comments. None when a line does not read, with its number.
pub fn parse_drive_cycle(text: &str) -> Result<Vec<(f64, f64, f64)>, String> {
    let mut steps = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        let parts: Vec<f64> = line.split('|').map(|p| p.trim().parse::<f64>()).collect::<Result<_, _>>().map_err(|_| format!("line {} does not read as duration_ms|rpm_from|rpm_to", i + 1))?;
        match parts[..] {
            // 10 ms or more a step: a shorter one could never be stepped through
            [d, a, b] if (10.0..=3_600_000.0).contains(&d) && a >= 0.0 && b >= 0.0 => steps.push((d, a, b)),
            _ => return Err(format!("line {} does not read as duration_ms|rpm_from|rpm_to", i + 1)),
        }
    }
    if steps.is_empty() {
        return Err("the script has no steps".into());
    }
    Ok(steps)
}

impl Default for BenchModel {
    fn default() -> Self {
        BenchModel {
            rpm: 0.0,
            tps_deg: 0.8,
            ect_c: 88.0,
            iat_c: 28.0,
            batt_v: 12.6,
            injected_faults: BTreeSet::new(),
            shorted: BTreeMap::new(),
            running_test: None,
            test_bytes: Vec::new(),
            drive_cycle: Vec::new(),
            drive_active: false,
            drive_step: 0,
            drive_elapsed_ms: 0.0,
            last: None,
            phase: 0.0,
        }
    }
}

impl BenchModel {
    /// The same settings and injected faults, with no history: a fresh key-on.
    pub fn restarted(&self) -> Self {
        BenchModel { last: None, phase: 0.0, running_test: None, test_bytes: Vec::new(), ..self.clone() }
    }

    /// Starts a drive cycle from its first step.
    pub fn start_drive_cycle(&mut self, steps: Vec<(f64, f64, f64)>) {
        self.drive_cycle = steps;
        self.drive_step = 0;
        self.drive_elapsed_ms = 0.0;
        self.drive_active = true;
    }

    /// Physical values by family read name, in the family files' units, at clock time `now`.
    pub fn values(&mut self, now: f64) -> BTreeMap<&'static str, f64> {
        let dt = self.last.map_or(0.0, |l| (now - l).max(0.0));
        self.last = Some(now);
        self.phase += dt * 3.5;
        if self.drive_active && !self.drive_cycle.is_empty() {
            // rpm ramps across each step, the throttle follows it
            // whole loops of the script are skipped at once, so a long pause never spins here
            let total: f64 = self.drive_cycle.iter().map(|s| s.0).sum();
            self.drive_elapsed_ms = (self.drive_elapsed_ms + dt * 1000.0) % (total * 2.0).max(1.0);
            while self.drive_elapsed_ms >= self.drive_cycle[self.drive_step].0 {
                self.drive_elapsed_ms -= self.drive_cycle[self.drive_step].0;
                self.drive_step = (self.drive_step + 1) % self.drive_cycle.len();
            }
            let (d, r1, r2) = self.drive_cycle[self.drive_step];
            self.rpm = r1 + (r2 - r1) * (self.drive_elapsed_ms / d);
            self.tps_deg = ((self.rpm - 800.0) / 75.0).clamp(0.8, 85.0);
        }
        let running = self.rpm >= 50.0;
        let tps = (self.tps_deg / 85.0).clamp(0.0, 1.0);
        let (map, batt, inj, advance, vae, overboost) = if running {
            // a closed throttle pulls the manifold to about 320 mmHg at idle; boost builds above 2400 rpm
            let breathing = BARO_MMHG * (0.35 + 0.65 * tps.sqrt());
            let boost = ((self.rpm - 2400.0) / 4000.0).max(0.0) * tps.powf(1.3) * 1090.0;
            let map = (breathing + boost).clamp(210.0, 1880.0);
            (
                map,
                13.85 + 0.05 * self.phase.sin(),
                1.2 + (map / 760.0) * 3.8,
                (12.0 + (self.rpm / 1000.0) * 4.5 - (map - 760.0) * 0.011).clamp(0.0, 40.0),
                (72.0 - (self.ect_c - 20.0) * 0.45).clamp(20.0, 90.0),
                ((map - 830.0) * 0.12).clamp(0.0, 100.0),
            )
        } else {
            (BARO_MMHG, self.batt_v, 0.0, 10.0, 0.0, 0.0)
        };
        BTreeMap::from([
            ("rpm", if running { self.rpm } else { 0.0 }),
            ("map", map),
            ("map_3bar", map),
            ("throttle", self.tps_deg),
            ("coolant_temp", self.ect_c),
            ("air_temp", self.iat_c),
            ("battery", batt),
            ("injection_time", inj),
            ("advance", advance),
            ("vae", vae),
            ("overboost_command", overboost),
            ("injection_phase", 360.0),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drive_cycle_ramps_and_loops() {
        let mut m = BenchModel::default();
        m.start_drive_cycle(parse_drive_cycle(DEFAULT_DRIVE_CYCLE).unwrap());
        m.values(0.0);
        assert_eq!(m.values(1.0)["rpm"], 850.0);
        let mid = m.values(3.5)["rpm"]; // 1.5 s into the 850 -> 4500 step
        assert!((mid - 2675.0).abs() < 1.0, "{mid}");
        m.values(10.0 + 0.5);
        assert_eq!(m.drive_step, 0, "loops back to the first step");
        assert!(parse_drive_cycle("100|1").is_err());
    }
}
