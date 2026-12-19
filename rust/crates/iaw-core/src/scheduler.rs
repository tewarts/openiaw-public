//! The read scheduler: fast reads every cycle, medium every 4th, slow every 16th. Fault registers are read on
//! their own timer by the poller. A choice of reads (fewer, so each comes round more often) and the AFR tuning
//! preset are ports of the former Python version's core/scheduler.py.

use crate::families::ReadSpec;
use indexmap::IndexMap;

pub const FAST_READS: [&str; 5] = ["rpm", "map", "throttle", "advance", "injection_time"];
pub const MEDIUM_READS: [&str; 7] = [
    "vae",
    "overboost_command",
    "map_3bar",
    "lambda_correction",
    "lambda_factor",
    "lambda_closed_loop",
    "status_15",
];
pub const MEDIUM_EVERY: u64 = 4;
pub const SLOW_EVERY: u64 = 16;
pub const NOT_POLLED_ROLES: [&str; 2] = ["fault", "counter_base"];

/// Always polled, whatever is chosen: the test interlock and the low-battery warning need engine speed and the
/// battery, and the status registers feed the interlock and the dashboard's lamps.
pub const ALWAYS_POLLED: [&str; 2] = ["rpm", "battery"];
pub const ALWAYS_POLLED_ROLES: [&str; 1] = ["status"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    Fast,
    Medium,
    Slow,
}

/// AFR tuning: only what fuel tuning needs, for a wideband logged alongside, at the fastest rate the link allows.
/// Every cycle the load and what the ECU injects for it; every 4th the ECU's own lambda values; every 16th the
/// corrections that change slowly.
pub const AFR_TUNING: [(&str, Class); 12] = [
    ("rpm", Class::Fast),
    ("map", Class::Fast),
    ("map_3bar", Class::Fast),
    ("throttle", Class::Fast),
    ("injection_time", Class::Fast),
    ("lambda_correction", Class::Medium),
    ("lambda_factor", Class::Medium),
    ("lambda_closed_loop", Class::Medium),
    ("coolant_temp", Class::Slow),
    ("air_temp", Class::Slow),
    ("battery", Class::Slow),
    ("co_trim", Class::Slow),
];
/// With AFR tuning the fault registers are checked every 5 s rather than every second: more room for fuel.
pub const AFR_FAULT_PERIOD_S: f64 = 5.0;

fn exchanges_of(r: &ReadSpec) -> u32 {
    if r.bits == 16 { 3 } else { 1 } // 16-bit: hi, lo, hi again
}

fn polled(r: &ReadSpec) -> bool {
    !r.role.as_deref().is_some_and(|role| NOT_POLLED_ROLES.contains(&role))
}

fn always(name: &str, r: &ReadSpec) -> bool {
    ALWAYS_POLLED.contains(&name) || r.role.as_deref().is_some_and(|role| ALWAYS_POLLED_ROLES.contains(&role))
}

pub struct ReadScheduler {
    pub fast: Vec<String>,
    pub medium: Vec<String>,
    pub slow: Vec<String>,
    cycle: u64,
    exchanges: IndexMap<String, u32>,
    last_batch: f64,
}

impl ReadScheduler {
    pub fn new(reads: &IndexMap<String, ReadSpec>) -> Self {
        let mut s = ReadScheduler { fast: vec![], medium: vec![], slow: vec![], cycle: 0, exchanges: exchanges(reads), last_batch: 0.0 };
        for (name, r) in reads {
            if r.role.as_deref().is_some_and(|role| NOT_POLLED_ROLES.contains(&role)) {
                continue;
            }
            if FAST_READS.contains(&name.as_str()) {
                s.fast.push(name.clone());
            } else if MEDIUM_READS.contains(&name.as_str()) || r.role.as_deref() == Some("status") {
                s.medium.push(name.clone());
            } else {
                s.slow.push(name.clone());
            }
        }
        s
    }

    /// The reads to poll (`keep`, None: all); ALWAYS_POLLED and the status registers are polled regardless. The
    /// classes are re-balanced for the chosen set: the every-cycle class may cost as many exchanges as the default
    /// fast reads do on this ECU, the every-4th as many as the default medium reads, and the reads fill them in
    /// order of importance. `fixed`: reads that keep their default class and take no freed room.
    pub fn chosen(reads: &IndexMap<String, ReadSpec>, keep: Option<&[String]>, fixed: &[String]) -> Self {
        let available: IndexMap<&String, &ReadSpec> = reads.iter().filter(|(_, r)| polled(r)).collect();
        let ex = exchanges(reads);
        let budget = |names: &[&str]| names.iter().filter(|n| available.keys().any(|k| k.as_str() == **n)).map(|n| ex[*n]).sum::<u32>();
        let fast_budget = budget(&FAST_READS);
        let medium_budget = budget(&MEDIUM_READS);
        let chosen: Vec<&String> = available
            .iter()
            .filter(|(n, r)| keep.is_none_or(|k| k.iter().any(|x| x == **n)) || always(n, r))
            .map(|(n, _)| *n)
            .collect();
        let mut order: Vec<&String> = FAST_READS.iter().filter_map(|f| chosen.iter().find(|n| n.as_str() == *f).copied()).collect();
        order.extend(MEDIUM_READS.iter().filter_map(|m| chosen.iter().find(|n| n.as_str() == *m).copied()));
        order.extend(chosen.iter().filter(|n| !FAST_READS.contains(&n.as_str()) && !MEDIUM_READS.contains(&n.as_str())).copied());
        let mut s = ReadScheduler { fast: vec![], medium: vec![], slow: vec![], cycle: 0, exchanges: ex, last_batch: 0.0 };
        let (mut cost_fast, mut cost_medium) = (0, 0);
        for n in order {
            let c = s.exchanges[n.as_str()];
            if fixed.contains(n) {
                if FAST_READS.contains(&n.as_str()) {
                    s.fast.push(n.clone());
                    cost_fast += c;
                } else if MEDIUM_READS.contains(&n.as_str()) {
                    s.medium.push(n.clone());
                    cost_medium += c;
                } else {
                    s.slow.push(n.clone());
                }
            } else if cost_fast + c <= fast_budget {
                s.fast.push(n.clone());
                cost_fast += c;
            } else if cost_medium + c <= medium_budget {
                s.medium.push(n.clone());
                cost_medium += c;
            } else {
                s.slow.push(n.clone());
            }
        }
        s
    }

    /// A preset's reads, each in its class, with no re-balancing (AFR tuning). ALWAYS_POLLED and the status
    /// registers not named there are polled in their default class.
    pub fn preset(reads: &IndexMap<String, ReadSpec>, classes: &[(&str, Class)]) -> Self {
        let mut s = ReadScheduler { fast: vec![], medium: vec![], slow: vec![], cycle: 0, exchanges: exchanges(reads), last_batch: 0.0 };
        for (n, r) in reads.iter().filter(|(_, r)| polled(r)) {
            let class = match classes.iter().find(|(c, _)| *c == n.as_str()) {
                Some((_, c)) => *c,
                None if always(n, r) => {
                    if FAST_READS.contains(&n.as_str()) {
                        Class::Fast
                    } else if MEDIUM_READS.contains(&n.as_str()) {
                        Class::Medium
                    } else {
                        Class::Slow
                    }
                }
                None => continue,
            };
            match class {
                Class::Fast => s.fast.push(n.clone()),
                Class::Medium => s.medium.push(n.clone()),
                Class::Slow => s.slow.push(n.clone()),
            }
        }
        s
    }

    /// Average exchanges one cycle costs: fast reads every cycle, medium and slow ones spread out.
    pub fn exchanges_per_cycle(&self) -> f64 {
        let sum = |v: &[String]| v.iter().map(|n| f64::from(self.exchanges.get(n).copied().unwrap_or(1))).sum::<f64>();
        sum(&self.fast) + sum(&self.medium) / MEDIUM_EVERY as f64 + sum(&self.slow) / SLOW_EVERY as f64
    }

    pub fn next_batch(&mut self) -> Vec<String> {
        let mut batch = self.fast.clone();
        if self.cycle.is_multiple_of(MEDIUM_EVERY) {
            batch.extend(self.medium.iter().cloned());
        }
        if self.cycle.is_multiple_of(SLOW_EVERY) {
            batch.extend(self.slow.iter().cloned());
        }
        self.cycle += 1;
        self.last_batch = batch.iter().map(|n| f64::from(self.exchanges.get(n).copied().unwrap_or(1))).sum();
        batch
    }

    /// The exchanges the last batch cost.
    pub fn last_batch_exchanges(&self) -> f64 {
        self.last_batch
    }

    pub fn all_reads(&self) -> impl Iterator<Item = &String> {
        self.fast.iter().chain(&self.medium).chain(&self.slow)
    }

    pub fn polls(&self, name: &str) -> bool {
        self.all_reads().any(|n| n == name)
    }

    /// How many cycles apart a read comes round.
    pub fn every(&self, name: &str) -> u64 {
        if self.fast.iter().any(|n| n == name) {
            1
        } else if self.medium.iter().any(|n| n == name) {
            MEDIUM_EVERY
        } else {
            SLOW_EVERY
        }
    }
}

fn exchanges(reads: &IndexMap<String, ReadSpec>) -> IndexMap<String, u32> {
    reads.iter().map(|(n, r)| (n.clone(), exchanges_of(r))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every schedule, whatever the choice: rpm is in the fast tier, battery and the status reads are polled, each
    /// read sits in one tier only, fault registers are never polled here, and a cycle costs at least one exchange.
    #[test]
    fn schedules_keep_their_rules() {
        let families = crate::families::builtin_families().unwrap();
        for fam in families.values() {
            let reads = &fam.data.reads;
            let choices: Vec<Option<Vec<String>>> = vec![
                None,
                Some(vec![]),
                Some(vec!["map".into(), "coolant_temp".into()]),
                Some(reads.keys().take(3).cloned().collect()),
            ];
            let mut schedules: Vec<ReadScheduler> = choices.iter().map(|c| ReadScheduler::chosen(reads, c.as_deref(), &[])).collect();
            schedules.push(ReadScheduler::new(reads));
            schedules.push(ReadScheduler::preset(reads, &AFR_TUNING));
            for s in &schedules {
                assert!(s.fast.iter().any(|n| n == "rpm"), "{}: rpm not fast in {:?}", fam.id, s.fast);
                let all: Vec<&String> = s.fast.iter().chain(&s.medium).chain(&s.slow).collect();
                let unique: std::collections::HashSet<&&String> = all.iter().collect();
                assert_eq!(unique.len(), all.len(), "{}: a read in two tiers", fam.id);
                assert!(all.iter().any(|n| *n == "battery"), "{}: battery not polled", fam.id);
                for (name, r) in reads {
                    let role = r.role.as_deref().unwrap_or("");
                    if NOT_POLLED_ROLES.contains(&role) {
                        assert!(!all.contains(&name), "{}: {name} ({role}) is polled", fam.id);
                    }
                    if ALWAYS_POLLED_ROLES.contains(&role) {
                        assert!(all.contains(&name), "{}: status read {name} not polled", fam.id);
                    }
                }
                assert!(s.exchanges_per_cycle() >= 1.0);
            }
        }
    }
}
