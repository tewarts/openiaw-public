//! Plays a recording back through the screens as if it were live: the same events the worker posts for a real
//! ECU, from the log's rows. It has no port and sends nothing; the tests stay off for the whole replay.
//!
//! The replay moves at its speed times real time, can be paused and sent anywhere (iaw-core's ReplayCursor), and
//! stays open at the end so it can be sent back.

use crate::worker::{Command, Event, Post};
use iaw_core::faults::Fault;
use iaw_core::families::{Families, Family, Variant};
use iaw_core::idframe::parse_frame;
use iaw_core::logfile::{Log, LogRow, ReplayCursor, read_log};
use iaw_core::poller::{Reading, Snapshot};
use iaw_core::session::State;
use indexmap::IndexMap;
use std::io::BufReader;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_millis(10);
const POST_EVERY: Duration = Duration::from_millis(50);

fn state_from_code(code: &str) -> Option<State> {
    Some(match code {
        "idle" => State::Idle,
        "listening" => State::Listening,
        "probe" => State::Probe,
        "identified" => State::Identified,
        "read_only" => State::ReadOnly,
        "unknown" => State::Unknown,
        "lost" => State::Lost,
        _ => return None,
    })
}

/// The family and variant a recording came from: by its family id or name, and by its ID frame or ECU name.
pub fn find_ecu<'a>(log: &Log, families: &'a Families) -> Option<(&'a Family, Option<&'a Variant>)> {
    let frame = log.get("frame").and_then(|f| parse_frame(f).ok());
    let fam = log
        .get("family_id")
        .and_then(|id| families.get(id))
        .or_else(|| log.get("family").and_then(|l| families.values().find(|f| f.label() == l)))
        .or_else(|| frame.as_ref().and_then(|fr| families.values().find(|f| f.variant_for(fr).is_some())))?;
    let variant = frame
        .as_ref()
        .and_then(|fr| fam.variant_for(fr))
        .or_else(|| log.get("variant").and_then(|l| fam.variants.iter().find(|v| v.label == l)));
    Some((fam, variant))
}

/// Builds snapshots from rows: a read missing from a row keeps its last value, shown as no fresh reply.
struct Rebuild {
    values: IndexMap<String, Reading>,
}

impl Rebuild {
    fn new(fam: &Family, log: &Log) -> Self {
        // the family file's order, as the live screens have it
        let mut names: Vec<&String> = fam.data.reads.keys().filter(|n| log.reads.contains(n)).collect();
        names.extend(log.reads.iter().filter(|n| !fam.data.reads.contains_key(*n)));
        Rebuild { values: names.into_iter().map(|n| (n.clone(), Reading { raw: 0, value: 0.0, at: 0.0, stale: true })).collect() }
    }

    fn reset(&mut self) {
        for r in self.values.values_mut() {
            *r = Reading { raw: 0, value: 0.0, at: 0.0, stale: true };
        }
    }

    fn take(&mut self, row: &LogRow) {
        for (name, r) in self.values.iter_mut() {
            match row.values.get(name) {
                Some(v) => *r = Reading { raw: v.raw, value: v.value, at: v.t, stale: false },
                None => r.stale = true,
            }
        }
    }

    /// A fault from its recorded "Name (view)": its register, bit and help from the family file where the name is
    /// found there.
    fn fault(fam: &Family, text: &str) -> Fault {
        let (name, view) = match text.rsplit_once(" (") {
            Some((n, v)) => (n.to_string(), v.trim_end_matches(')').to_string()),
            None => (text.to_string(), "active".to_string()),
        };
        let cfg = &fam.data.faults;
        let Some(entry) = cfg.active_layout().bits.iter().find(|b| b.name == name) else {
            return Fault { name, register: 0, bit: 0, view, reason: None, help: String::new(), confidence: "log".into() };
        };
        // the register in this view (the stored set mirrors the active one at its own addresses)
        let active: Vec<u8> = cfg.views.get("active").map(|v| v.iter().map(|h| h.0).collect()).unwrap_or_default();
        let this: Vec<u8> = cfg.views.get(&view).map(|v| v.iter().map(|h| h.0).collect()).unwrap_or_default();
        let register = active.iter().position(|&r| r == entry.reg.0).and_then(|i| this.get(i).copied()).unwrap_or(entry.reg.0);
        Fault {
            name,
            register,
            bit: entry.bit,
            view,
            reason: None,
            help: entry.help.clone(),
            confidence: entry.sourced.confidence.clone().unwrap_or_default(),
        }
    }

    fn snapshot(&self, fam: &Family, row: &LogRow) -> Snapshot {
        Snapshot {
            time: row.time_s,
            state: state_from_code(&row.state),
            values: self.values.clone(),
            faults: row.faults.iter().map(|text| Self::fault(fam, text)).collect(),
            faults_confirmed: true,
            ..Default::default()
        }
    }
}

fn facts(log: &Log, file: &str) -> Vec<(String, String, bool)> {
    let mut out = vec![
        ("State".to_string(), "Replay: nothing is sent to any ECU".to_string(), false),
        ("Recording".to_string(), file.to_string(), false),
    ];
    if log.get("source") == Some("simulator") {
        out.push(("Source".to_string(), "SIMULATED: recorded from a simulator, not a car".to_string(), false));
    }
    if log.ends_abruptly {
        out.push(("Ends".to_string(), "abruptly: the last row was cut short (power or disk lost) and is left out".to_string(), false));
    }
    for (k, v) in &log.identity {
        // the car profile, as the Identification screen names its fields
        if let Some(field) = k.strip_prefix("car.") {
            let title = crate::carprofile::FIELDS.iter().find(|f| f.0 == field).map(|f| f.1.to_lowercase()).unwrap_or_else(|| field.replace('_', " "));
            out.push((format!("Car {title}"), v.clone(), false));
            continue;
        }
        let label = match k.as_str() {
            "started" => "Recorded",
            "family" => "Family",
            "variant" => "ECU",
            "frame" => "ID frame",
            "id_source" => "Identified by",
            "state" => "State when recorded",
            "baud" => "Line speed",
            "lead" => "Lead",
            "definition_version" => "Family file version",
            "codric" => "Part number",
            "program" => "Recorded with",
            "units" | "family_id" => continue,
            other => other,
        };
        out.push((label.to_string(), v.clone(), matches!(k.as_str(), "frame" | "codric")));
    }
    out.push(("Rows".into(), format!("{} ({} events)", log.data_rows().count(), log.events().count()), false));
    out
}

pub fn run(path: &Path, families: &Families, commands: &Receiver<Command>, cancel: &AtomicBool, post: &Post) -> Result<(), String> {
    let file = path.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
    let log = std::fs::File::open(path)
        .map_err(|e| e.to_string())
        .and_then(|f| read_log(BufReader::new(f)).map_err(|e| e.to_string()))
        .map_err(|e| format!("Could not replay {file}: {e}"))?;
    let (fam, variant) = find_ecu(&log, families).ok_or_else(|| {
        format!("Could not replay {file}: it comes from an ECU family this program does not have ({})", log.get("family").unwrap_or("none named"))
    })?;
    let facts = facts(&log, &file);
    let title = variant.map(|v| v.label.clone()).unwrap_or_else(|| fam.label().to_string());
    post(Event::Identified { facts: facts.clone(), header: (title, format!("Replay of {file}: nothing is sent to any ECU")) });
    post(Event::Tests { offered: Vec::new(), allowed: false, supported: false });
    post(Event::ReplayLoaded {
        duration: log.duration_s(),
        // the recording's own start and stop are its ends: the marks are what happened in between
        marks: log.events().filter(|r| !r.event.starts_with("log ")).map(|r| r.time_s).collect(),
    });
    let frame = log.get("frame").map(String::from);
    let features = variant.map(|v| v.features.clone()).unwrap_or_default();
    let mut cursor = ReplayCursor::new(&log);
    let mut rebuild = Rebuild::new(fam, &log);
    let mut last = Instant::now();
    let mut last_post = Instant::now() - POST_EVERY;
    let mut pending: Option<usize> = None;
    while !cancel.load(Ordering::Relaxed) {
        let mut jumped = false;
        while let Ok(c) = commands.try_recv() {
            match c {
                Command::ReplayPause(p) => {
                    // play at the end starts again from the beginning
                    if !p && cursor.finished() {
                        cursor.seek(0.0);
                        rebuild.reset();
                        jumped = true;
                    }
                    cursor.paused = p;
                }
                Command::ReplaySpeed(s) => cursor.speed = s.max(0.01),
                Command::ReplaySeek(t) => {
                    cursor.seek(t);
                    rebuild.reset();
                    jumped = true;
                }
                _ => {} // nothing to record and no tests in a replay
            }
        }
        if jumped {
            post(Event::ReplaySeek);
            last_post = Instant::now() - POST_EVERY;
        }
        let now = Instant::now();
        let passed = cursor.advance((now - last).as_secs_f64());
        last = now;
        for i in passed {
            let row = &log.rows[i];
            if row.event.is_empty() {
                rebuild.take(row);
                pending = Some(i);
            } else {
                post(Event::ReplayEvent { time: row.time_s, text: row.event.clone() });
            }
        }
        if last_post.elapsed() >= POST_EVERY {
            last_post = Instant::now();
            if let Some(i) = pending.take() {
                post(Event::Snapshot {
                    snap: rebuild.snapshot(fam, &log.rows[i]),
                    facts: facts.clone(),
                    family: fam.id.clone(),
                    features: features.clone(),
                    frame: frame.clone(),
                });
            }
            let finished = cursor.finished();
            post(Event::ReplayPosition {
                time: cursor.position_s,
                duration: cursor.duration_s,
                paused: cursor.paused || finished,
                finished,
            });
        }
        std::thread::sleep(TICK);
    }
    Ok(())
}
