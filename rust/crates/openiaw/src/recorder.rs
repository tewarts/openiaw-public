//! Recording a session to a v5 log (iaw-core/src/logfile.rs), on the worker thread: a row for every poll, events
//! for the start and stop, for gaps in the engine data, and for test requests and results.

use iaw_core::idframe::hex_bytes;
use iaw_core::logfile::{LogValue, LogWriter};
use iaw_core::poller::Snapshot;
use iaw_core::session::{Session, State};
use iaw_core::wideband;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};

/// Rows between flushes to the disk (and status updates to the window).
const FLUSH_EVERY: usize = 20;

pub struct Recorder {
    writer: LogWriter<BufWriter<File>>,
    pub path: PathBuf,
    t0: f64,
    gap_since: Option<f64>,
}

/// The folder recordings go to: Documents\OpenIAW recordings (OPENIAW_RECORDINGS overrides it, for the self-check).
pub fn folder() -> PathBuf {
    if let Some(dir) = std::env::var_os("OPENIAW_RECORDINGS") {
        return PathBuf::from(dir);
    }
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from);
    let docs = home.map(|h| h.join("Documents")).filter(|d| d.is_dir());
    docs.unwrap_or_else(|| std::env::current_dir().unwrap_or_default()).join("OpenIAW recordings")
}

/// A new file name in the recordings folder: date, time and the ECU.
pub fn new_path(variant: &str) -> PathBuf {
    let now = chrono::Local::now();
    let ecu: String = variant
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == ' ' || c == '-' { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .take(5)
        .collect::<Vec<_>>()
        .join(" ");
    folder().join(format!("{} {ecu}.csv", now.format("%Y-%m-%d %H%M%S")))
}

/// The recording's header lines, with the keys and values every version has written.
pub fn identity(s: &Session) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut add = |k: &str, v: String| out.push((k.to_string(), v));
    if let Some(f) = s.family() {
        add("family", f.label().to_string());
    }
    add("variant", s.variant().map(|v| v.label.clone()).unwrap_or_else(|| "variant not identified".into()));
    if let Some(f) = &s.frame {
        add("frame", hex_bytes(f));
    }
    if let Some(src) = s.id_source {
        add("id_source", src.code().into());
    }
    add("state", s.state.code().into());
    if let Some(b) = s.link.baud {
        add("baud", format!("{b}"));
    }
    if let Some(e) = s.link.echo {
        add("lead", if e { "K-line (echo)" } else { "two-wire (no echo)" }.into());
    }
    if let Some(f) = s.family() {
        add("definition_version", f.data.version.to_string());
        add("family_id", f.id.clone());
    }
    if let Some(c) = s.variant().and_then(|v| v.spec.codric.clone()) {
        add("codric", c);
    }
    add("program", format!("OpenIAW {} (Rust)", env!("CARGO_PKG_VERSION")));
    out
}

impl Recorder {
    /// `extra`: more header lines after the ECU's (the car profile, as car.vin, car.engine, ...).
    pub fn start(path: &Path, s: &Session, extra: &[(String, String)]) -> Result<Recorder, String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("Could not make {}: {e}", dir.display()))?;
        }
        // never over an existing recording: two recordings in the same second, or two programs, get their own files
        // only a taken name is worth another try: any other error is the folder's, and is reported as it is
        let mut opened = None;
        let mut why = String::from("the name is taken");
        for n in 1..100 {
            let p = if n == 1 {
                path.to_path_buf()
            } else {
                path.with_file_name(format!("{} ({n}).csv", path.file_stem().unwrap_or_default().to_string_lossy()))
            };
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&p) {
                Ok(f) => {
                    opened = Some((f, p));
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => {
                    why = e.to_string();
                    break;
                }
            }
        }
        let (file, path) = opened.ok_or_else(|| format!("Could not write {}: {why}", path.display()))?;
        let path = path.as_path();
        let reads = s.available_reads();
        let mut units: BTreeMap<String, String> = reads.iter().map(|(n, r)| (n.clone(), r.unit.clone())).collect();
        let mut names: Vec<String> = reads.keys().cloned().collect();
        let mut header = [identity(s), extra.to_vec()].concat();
        // the wideband lead, when it is read: its columns, and what it is
        if crate::wideband::running() {
            for (name, unit) in [(wideband::AFR_READ, "AFR"), (wideband::LAMBDA_READ, "lambda")] {
                names.push(name.to_string());
                units.insert(name.to_string(), unit.to_string());
            }
            header.push(("wideband".to_string(), format!("{} (AFR = {} x lambda)", crate::wideband::label(), wideband::STOICH_PETROL)));
        }
        let started = chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false);
        // a column for every read the ECU has, polled now or not
        let writer = LogWriter::new(BufWriter::new(file), &started, &header, names, &units)
            .map_err(|e| format!("Could not write {}: {e}", path.display()))?;
        let mut r = Recorder { writer, path: path.to_path_buf(), t0: s.link.clock().now(), gap_since: None };
        r.event(s, "log started");
        Ok(r)
    }

    pub fn rows(&self) -> usize {
        self.writer.rows
    }

    pub fn event(&mut self, s: &Session, text: &str) {
        let t = s.link.clock().now() - self.t0;
        let _ = self.writer.event(t, s.state.code(), text);
        let _ = self.writer.flush();
    }

    /// One poll's row. Returns true when it is time to tell the window the row count.
    pub fn row(&mut self, s: &Session, snap: &Snapshot) -> std::io::Result<bool> {
        let now = s.link.clock().now();
        let t = now - self.t0;
        let state = s.state.code();
        let lost = s.state == State::Lost;
        let engine_fresh = snap.values.get("rpm").is_some_and(|r| !r.stale) && !lost;
        match (engine_fresh, self.gap_since) {
            (false, None) => {
                self.gap_since = Some(now);
                self.writer.event(t, state, &format!("data lost (session {state})"))?;
            }
            (true, Some(since)) => {
                self.writer.event(t, state, &format!("gap: no fresh engine data for {:.1} s", now - since))?;
                self.gap_since = None;
            }
            _ => {}
        }
        let values: BTreeMap<String, LogValue> = snap
            .values
            .iter()
            .filter(|(_, r)| !r.stale && !lost)
            .map(|(n, r)| (n.clone(), LogValue { value: r.value, raw: r.raw, t: r.at - self.t0 }))
            .collect();
        let faults: Vec<String> = snap.faults.iter().map(|f| format!("{} ({})", f.name, f.view)).collect();
        self.writer.row(t, state, &values, &faults)?;
        let due = self.writer.rows.is_multiple_of(FLUSH_EVERY);
        if due {
            self.writer.flush()?;
        }
        Ok(due)
    }

    pub fn stop(mut self, s: &Session) -> usize {
        self.event(s, "log stopped");
        self.writer.rows
    }
}
