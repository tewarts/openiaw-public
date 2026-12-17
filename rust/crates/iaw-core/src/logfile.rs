//! Session recordings: the v5 data log the former Python version wrote, written and read in the same format, so
//! recordings made with it still replay.
//!
//! One CSV per recording, readable by any spreadsheet:
//!
//! ```text
//! # marelli_iaw v5 log                      comment lines first: the identity of the ECU and the session
//! # family: ...                             (key: value), so a log is never separated from what it came from
//! time_s,state,event,faults,<read>,<read>_raw,<read>_t,...
//! 0.000,identified,,,903.5,33204,0.000,...
//! ```
//!
//! - time_s is when the row was written, in seconds from the start of the recording.
//! - Every read has its own timestamp (`<read>_t`): reads come round at different rates, so a row mixes values of
//!   different ages. A value with no fresh reply is written blank, never repeated.
//! - The event column marks what is not data: the recording's start and stop, gaps in the engine data, and test
//!   requests and results.
//! - faults lists the faults shown at that moment as "Name (view)", "; " separated.

use std::collections::BTreeMap;
use std::io::{self, BufRead, Write};

pub const MAGIC: &str = "# marelli_iaw v5 log";
pub const FIXED: [&str; 4] = ["time_s", "state", "event", "faults"];

#[derive(Debug)]
pub struct LogFormatError(pub String);

impl std::fmt::Display for LogFormatError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LogFormatError {}

impl From<io::Error> for LogFormatError {
    fn from(e: io::Error) -> Self {
        LogFormatError(e.to_string())
    }
}

/// One value in a row: the decoded value, the raw reply and when it was read (seconds from the start).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LogValue {
    pub value: f64,
    pub raw: u32,
    pub t: f64,
}

/// A number as Python's `f"{x:.6g}"` writes it (six significant digits, no trailing zeros).
fn g6(x: f64) -> String {
    if x == 0.0 || !x.is_finite() {
        return if x.is_finite() { "0".into() } else { x.to_string() };
    }
    let exp = x.abs().log10().floor() as i32;
    if !(-4..6).contains(&exp) {
        let s = format!("{x:.5e}");
        let (m, e) = s.split_once('e').unwrap();
        let m = if m.contains('.') { m.trim_end_matches('0').trim_end_matches('.') } else { m };
        let e: i32 = e.parse().unwrap();
        return format!("{m}e{}{:02}", if e < 0 { '-' } else { '+' }, e.abs());
    }
    let decimals = (5 - exp).max(0) as usize;
    let s = format!("{x:.decimals$}");
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s }
}

fn csv_cell(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_string() }
}

/// Splits one CSV record (RFC 4180 quoting), reading more lines if a quoted cell holds a line break.
fn csv_record(first: &str, more: &mut dyn FnMut() -> Option<String>) -> Vec<String> {
    let mut cells = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    let mut line: Vec<char> = first.chars().collect();
    let mut i = 0;
    loop {
        if i >= line.len() {
            if quoted && let Some(next) = more() {
                cell.push('\n');
                line = next.chars().collect();
                i = 0;
                continue;
            }
            cells.push(cell);
            return cells;
        }
        let c = line[i];
        if quoted {
            if c == '"' {
                if line.get(i + 1) == Some(&'"') {
                    cell.push('"');
                    i += 1;
                } else {
                    quoted = false;
                }
            } else {
                cell.push(c);
            }
        } else if c == '"' {
            quoted = true;
        } else if c == ',' {
            cells.push(std::mem::take(&mut cell));
        } else {
            cell.push(c);
        }
        i += 1;
    }
}

pub struct LogWriter<W: Write> {
    out: W,
    pub reads: Vec<String>,
    pub rows: usize,
}

impl<W: Write> LogWriter<W> {
    /// `identity`: (key, value) header lines, family, variant, frame, id_source, state, baud, lead, definition_version and codric first; `started`: ISO 8601 local time;
    /// `units`: read -> unit, for the units line.
    pub fn new(
        mut out: W,
        started: &str,
        identity: &[(String, String)],
        reads: Vec<String>,
        units: &BTreeMap<String, String>,
    ) -> io::Result<Self> {
        writeln!(out, "{MAGIC}")?;
        writeln!(out, "# started: {started}")?;
        for (key, value) in identity {
            writeln!(out, "# {key}: {}", value.split_whitespace().collect::<Vec<_>>().join(" "))?;
        }
        let with_units: Vec<String> =
            reads.iter().filter_map(|n| units.get(n).filter(|u| !u.is_empty()).map(|u| format!("{n}={u}"))).collect();
        if !with_units.is_empty() {
            writeln!(out, "# units: {}", with_units.join(", "))?;
        }
        let mut header: Vec<String> = FIXED.iter().map(|s| s.to_string()).collect();
        for n in &reads {
            header.extend([n.clone(), format!("{n}_raw"), format!("{n}_t")]);
        }
        writeln!(out, "{}\r", header.join(","))?;
        Ok(LogWriter { out, reads, rows: 0 })
    }

    /// A data row: `values` holds only the reads with a fresh value.
    pub fn row(&mut self, time_s: f64, state: &str, values: &BTreeMap<String, LogValue>, faults: &[String]) -> io::Result<()> {
        let mut cells = vec![format!("{time_s:.3}"), csv_cell(state), String::new(), csv_cell(&faults.join("; "))];
        for n in &self.reads {
            match values.get(n) {
                Some(v) => cells.extend([g6(v.value), v.raw.to_string(), format!("{:.3}", v.t)]),
                None => cells.extend([String::new(), String::new(), String::new()]),
            }
        }
        writeln!(self.out, "{}\r", cells.join(","))?;
        self.rows += 1;
        Ok(())
    }

    pub fn event(&mut self, time_s: f64, state: &str, text: &str) -> io::Result<()> {
        let mut cells = vec![format!("{time_s:.3}"), csv_cell(state), csv_cell(text), String::new()];
        cells.extend(std::iter::repeat_n(String::new(), 3 * self.reads.len()));
        writeln!(self.out, "{}\r", cells.join(","))?;
        self.rows += 1;
        Ok(())
    }

    pub fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

#[derive(Debug, Clone, Default)]
pub struct LogRow {
    pub time_s: f64,
    pub state: String,
    pub event: String,
    pub faults: Vec<String>,
    /// only the values the row holds
    pub values: BTreeMap<String, LogValue>,
}

#[derive(Debug, Clone, Default)]
pub struct Log {
    /// header lines in file order, "started" included
    pub identity: Vec<(String, String)>,
    pub reads: Vec<String>,
    pub rows: Vec<LogRow>,
    /// the last row was cut short (power lost or disk full while recording) and is left out
    pub ends_abruptly: bool,
}

impl Log {
    pub fn get(&self, key: &str) -> Option<&str> {
        self.identity.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    pub fn duration_s(&self) -> f64 {
        self.rows.last().map_or(0.0, |r| r.time_s.max(0.0))
    }

    pub fn data_rows(&self) -> impl Iterator<Item = &LogRow> {
        self.rows.iter().filter(|r| r.event.is_empty())
    }

    pub fn events(&self) -> impl Iterator<Item = &LogRow> {
        self.rows.iter().filter(|r| !r.event.is_empty())
    }
}

pub fn read_log(input: impl BufRead) -> Result<Log, LogFormatError> {
    let mut lines = input.lines();
    let failed: std::rc::Rc<std::cell::RefCell<Option<String>>> = Default::default();
    let failed_in = failed.clone();
    // a read error ends the lines, and is reported below rather than taken as the end of the file
    let mut next = move || -> Option<String> {
        match lines.next()? {
            Ok(l) => Some(l.trim_end_matches(['\r', '\0']).to_string()),
            Err(e) => {
                *failed_in.borrow_mut() = Some(e.to_string());
                None
            }
        }
    };
    let first = next().unwrap_or_default();
    if first.trim_start_matches('\u{feff}') != MAGIC {
        return Err(LogFormatError("not an OpenIAW recording (the first line is not the v5 log header)".into()));
    }
    let mut log = Log::default();
    let mut line = next().unwrap_or_default();
    while let Some(rest) = line.strip_prefix('#') {
        let (key, value) = rest.split_once(':').unwrap_or((rest, ""));
        log.identity.push((key.trim().to_string(), value.trim().to_string()));
        line = next().ok_or_else(|| LogFormatError("the recording ends before its column names".into()))?;
    }
    let header = csv_record(&line, &mut next);
    if header.len() < FIXED.len() || header[..FIXED.len()] != FIXED {
        return Err(LogFormatError(format!("unexpected columns {:?}", &header[..header.len().min(4)])));
    }
    log.reads = header[FIXED.len()..].iter().step_by(3).cloned().collect();
    let number = |text: &str, what: &str| -> Result<f64, String> {
        match text.parse::<f64>() {
            Ok(v) if v.is_finite() => Ok(v),
            _ => Err(format!("{what} is not a number")),
        }
    };
    let mut n = 0usize;
    let mut pending: Option<(usize, String)> = None;
    while let Some(line) = next() {
        n += 1;
        if line.is_empty() {
            continue;
        }
        if let Some((row, e)) = pending.take() {
            // a bad row with more after it: the file is damaged, not just cut short
            return Err(LogFormatError(format!("row {row}: {e}")));
        }
        let cells = csv_record(&line, &mut next);
        let cell = |i: usize| cells.get(i).map(String::as_str).unwrap_or("");
        let parsed = (|| -> Result<LogRow, String> {
            let time_s = number(&cells[0], "the time")?;
            if time_s < 0.0 || log.rows.last().is_some_and(|r| time_s < r.time_s) {
                return Err("the time goes backwards".into());
            }
            let mut row = LogRow {
                time_s,
                state: cell(1).into(),
                event: cell(2).into(),
                faults: cell(3).split("; ").filter(|s| !s.is_empty()).map(String::from).collect(),
                values: BTreeMap::new(),
            };
            for (i, name) in log.reads.iter().enumerate() {
                let at = FIXED.len() + 3 * i;
                if cell(at).is_empty() {
                    continue;
                }
                let value = number(cell(at), name)?;
                let raw = number(cell(at + 1), &format!("{name}_raw"))? as u32;
                let t = number(cell(at + 2), &format!("{name}_t"))?;
                row.values.insert(name.clone(), LogValue { value, raw, t });
            }
            Ok(row)
        })();
        match parsed {
            Ok(row) => log.rows.push(row),
            Err(e) => pending = Some((n, e)),
        }
    }
    if let Some(e) = failed.borrow_mut().take() {
        return Err(LogFormatError(format!("reading stopped after row {n}: {e}")));
    }
    // only the last row is bad: the recording was cut short there
    log.ends_abruptly = pending.is_some();
    Ok(log)
}

/// Replay speeds.
pub const SPEEDS: [f64; 7] = [0.25, 0.5, 1.0, 2.0, 4.0, 8.0, 16.0];

/// Where a replay is in its log: moves at `speed` times real time, can be paused and sent anywhere.
pub struct ReplayCursor {
    times: Vec<f64>,
    is_event: Vec<bool>,
    index: usize,
    pub position_s: f64,
    pub duration_s: f64,
    pub speed: f64,
    pub paused: bool,
}

impl ReplayCursor {
    pub fn new(log: &Log) -> Self {
        ReplayCursor {
            times: log.rows.iter().map(|r| r.time_s).collect(),
            is_event: log.rows.iter().map(|r| !r.event.is_empty()).collect(),
            index: 0,
            position_s: 0.0,
            duration_s: log.duration_s(),
            speed: 1.0,
            paused: false,
        }
    }

    pub fn finished(&self) -> bool {
        self.index >= self.times.len()
    }

    /// Moves on by `dt` seconds of real time; returns the indexes of the rows passed, in order.
    pub fn advance(&mut self, dt: f64) -> std::ops::Range<usize> {
        if !self.paused {
            self.position_s = (self.position_s + dt * self.speed).min(self.duration_s);
        }
        let start = self.index;
        while self.index < self.times.len() && self.times[self.index] <= self.position_s {
            self.index += 1;
        }
        start..self.index
    }

    /// Sends the replay to `time_s`. The next advance starts at the last data row at or before it, so the screens
    /// show that moment at once.
    pub fn seek(&mut self, time_s: f64) {
        // min/max, not clamp: a damaged log must never panic here
        self.position_s = time_s.max(0.0).min(self.duration_s.max(0.0));
        let mut i = self.times.partition_point(|&t| t <= self.position_s).saturating_sub(1);
        while i > 0 && self.is_event[i] {
            i -= 1;
        }
        self.index = i;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_as_python_writes_them() {
        assert_eq!(g6(903.5), "903.5");
        assert_eq!(g6(12.600000001), "12.6");
        assert_eq!(g6(0.0), "0");
        assert_eq!(g6(-3.25), "-3.25");
        assert_eq!(g6(1234567.0), "1.23457e+06");
        assert_eq!(g6(0.00001234), "1.234e-05");
        assert_eq!(g6(100000.0), "100000");
        assert_eq!(g6(0.1), "0.1");
    }

    fn sample() -> Vec<u8> {
        let mut out = Vec::new();
        let ident = vec![("family".to_string(), "Weber-Marelli IAW early".to_string()), ("frame".into(), "55 B3 80 AD 08 3D".into())];
        let units = BTreeMap::from([("rpm".to_string(), "rpm".to_string()), ("battery".to_string(), "V".to_string())]);
        let mut w = LogWriter::new(&mut out, "2026-12-16T15:00:00-08:00", &ident, vec!["rpm".into(), "battery".into()], &units).unwrap();
        w.event(0.0, "identified", "log started").unwrap();
        let v = BTreeMap::from([("rpm".to_string(), LogValue { value: 903.5, raw: 33204, t: 0.08 })]);
        w.row(0.1, "identified", &v, &["Coolant sensor (active)".into(), "Throttle, idle (stored)".into()]).unwrap();
        w.event(2.0, "identified", "test aborted: Fuel pump; stopped by the user, after \"2.0 s\"").unwrap();
        out
    }

    #[test]
    fn a_recording_reads_back() {
        let text = sample();
        let s = String::from_utf8(text.clone()).unwrap();
        assert!(s.starts_with("# marelli_iaw v5 log\n# started: 2026-12-16T15:00:00-08:00\n# family: Weber-Marelli IAW early\n"));
        assert!(s.contains("# units: rpm=rpm, battery=V\ntime_s,state,event,faults,rpm,rpm_raw,rpm_t,battery,battery_raw,battery_t\r\n"));
        assert!(s.contains("0.100,identified,,\"Coolant sensor (active); Throttle, idle (stored)\",903.5,33204,0.080,,,\r\n"));
        let log = read_log(&text[..]).unwrap();
        assert_eq!(log.get("frame"), Some("55 B3 80 AD 08 3D"));
        assert_eq!(log.reads, ["rpm", "battery"]);
        assert_eq!(log.rows.len(), 3);
        assert_eq!(log.rows[1].faults, ["Coolant sensor (active)", "Throttle, idle (stored)"]);
        assert_eq!(log.rows[1].values["rpm"], LogValue { value: 903.5, raw: 33204, t: 0.08 });
        assert!(!log.rows[1].values.contains_key("battery"));
        assert_eq!(log.rows[2].event, "test aborted: Fuel pump; stopped by the user, after \"2.0 s\"");
        assert_eq!(log.data_rows().count(), 1);
        assert_eq!(log.duration_s(), 2.0);
    }

    /// The same recording as the former Python version's LogWriter writes it, byte for byte.
    #[test]
    fn the_same_bytes_as_the_python_version() {
        let python = "# marelli_iaw v5 log\n# started: 2026-12-16T15:00:00-08:00\n# family: Weber-Marelli IAW early\n# frame: 55 B3 80 AD 08 3D\n# units: rpm=rpm, battery=V\ntime_s,state,event,faults,rpm,rpm_raw,rpm_t,battery,battery_raw,battery_t\r\n0.000,identified,log started,,,,,,,\r\n0.100,identified,,\"Coolant sensor (active); Throttle, idle (stored)\",903.5,33204,0.080,,,\r\n2.000,identified,\"test aborted: Fuel pump; stopped by the user, after \"\"2.0 s\"\"\",,,,,,,\r\n";
        assert_eq!(String::from_utf8(sample()).unwrap(), python);
    }

    #[test]
    fn anything_else_is_refused() {
        assert!(read_log(&b"time_s,state\r\n"[..]).is_err());
    }

    #[test]
    fn the_cursor_moves_pauses_and_seeks() {
        let log = read_log(&sample()[..]).unwrap();
        let mut c = ReplayCursor::new(&log);
        assert_eq!(c.advance(0.05), 0..1); // the start event
        assert_eq!(c.advance(0.05), 1..2);
        c.paused = true;
        assert_eq!(c.advance(5.0), 2..2);
        c.paused = false;
        c.speed = 16.0;
        assert_eq!(c.advance(1.0), 2..3);
        assert!(c.finished());
        assert_eq!(c.position_s, 2.0);
        c.seek(1.5); // back to the data row before it
        assert_eq!(c.advance(0.0), 1..2);
    }
}
