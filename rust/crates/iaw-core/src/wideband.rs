//! Wideband lambda controllers read on their own serial lead, beside the ECU: the serial formats of the common
//! controllers, a measured-AFR table by map cell, reading other programs' wideband logs, and a .dif export.
//!
//! Only formats published by their makers (or, where noted, read from working code) are decoded. The sources, from
//! GROUND_TRUTH.md:
//!
//! - Innovate (LC-1, LC-2, LM-2, MTX-L and the rest of the MTS chain): Innovate's Serial Protocol 2, 19200 8N1,
//!   16-bit words high byte first. Header word: bits 15, 13, 9 and 7 set, bit 12 set for a data packet, length in
//!   words in bits 8 and 6..0. A lambda channel is two words: function word (bits 14 and 9 set, function in bits
//!   12..10, AFR multiplier in bit 8 and bits 6..0) then lambda word (13 bits, in bits 13..8 and 6..0).
//!   lambda = (L + 500) / 1000 in normal operation; in "O2" (free air) and warm-up L / 10 is a percentage.
//!   (As decoded by ohhorob/pyMTS, which cites Innovate's SerialProtocol document.) The LM-1's older format is
//!   not read.
//! - AEM UEGO gauge and X-Series: 9600 8N1, one ASCII reading per line ending CR LF, in the gauge's display mode
//!   (AFR or lambda), e.g. "14.7" (AEM 30-0300 manual).
//! - PLX (SM-AFR and the iMFD chain): PLX application note PLXApp018, 19200 8N1. A frame is 0x80, then 5 bytes per
//!   sensor (address high, address low, instance, data high, data low; 6 bits each), then 0x40, every 100 ms.
//!   Wideband is address 0; lambda = (raw / 3.75 + 68) / 100.
//! - Zeitronix Zt-2 / Zt-3: 9600 8N1, packets starting 0, 1, 2 with the AFR in the next byte (forum and hobby code,
//!   not Zeitronix). The scale, AFR = byte / 10, is not confirmed by Zeitronix: compare with the gauge.
//! - 14Point7 Spartan 3: its live reading goes out on CAN, not on its serial lead (Spartan 3 v2 manual), so it is
//!   not read here; its analogue output is 0 V = lambda 0.68 to 5 V = 1.36.

use std::collections::BTreeMap;

/// The AFR shown is petrol's: 14.7 x lambda, whatever the controller's own display is set to.
pub const STOICH_PETROL: f64 = 14.7;
/// A reading older than this is not shown or recorded.
pub const FRESH_S: f64 = 1.0;
/// The columns a recording gets while a wideband is read.
pub const AFR_READ: &str = "wideband_afr";
pub const LAMBDA_READ: &str = "wideband_lambda";

pub fn is_wideband(read: &str) -> bool {
    read == AFR_READ || read == LAMBDA_READ
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Innovate,
    Aem,
    Plx,
    Zeitronix,
}

impl Kind {
    pub const ALL: [Kind; 4] = [Kind::Innovate, Kind::Aem, Kind::Plx, Kind::Zeitronix];

    pub fn code(self) -> &'static str {
        match self {
            Kind::Innovate => "innovate",
            Kind::Aem => "aem",
            Kind::Plx => "plx",
            Kind::Zeitronix => "zeitronix",
        }
    }

    pub fn from_code(code: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.code() == code)
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Innovate => "Innovate (LC-1, LC-2, LM-2, MTX-L)",
            Kind::Aem => "AEM UEGO gauge or X-Series",
            Kind::Plx => "PLX SM-AFR (iMFD)",
            Kind::Zeitronix => "Zeitronix Zt-2 / Zt-3",
        }
    }

    pub fn baud(self) -> u32 {
        match self {
            Kind::Innovate | Kind::Plx => 19200,
            Kind::Aem | Kind::Zeitronix => 9600,
        }
    }

    /// What to know before trusting it, or None.
    pub fn caution(self) -> Option<&'static str> {
        match self {
            Kind::Zeitronix => Some("The Zeitronix scale (AFR = byte / 10) is not published by Zeitronix: compare with its own gauge first."),
            Kind::Aem => Some("Set the gauge to show AFR for petrol (14.7) or lambda: the lead sends what the gauge shows."),
            Kind::Plx => Some("PLX sends 3.3 V logic: use PLX's own USB lead or a 3.3 V USB serial lead."),
            Kind::Innovate => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Status {
    /// lambda is valid
    Ready,
    /// heating: percent of working temperature where the controller sends it
    Warming(Option<f64>),
    /// in free air (Innovate "O2" mode): oxygen percent
    FreeAir(f64),
    Calibrating,
    NeedsCalibration,
    /// the controller reports a fault (heater or sensor)
    Fault,
}

impl Status {
    pub fn words(self) -> String {
        match self {
            Status::Ready => "sensor ready".into(),
            Status::Warming(Some(p)) => format!("sensor warming up ({p:.0}%)"),
            Status::Warming(None) => "sensor warming up".into(),
            Status::FreeAir(o2) => format!("sensor in free air ({o2:.1}% oxygen)"),
            Status::Calibrating => "calibrating in free air".into(),
            Status::NeedsCalibration => "the controller asks for a free-air calibration".into(),
            Status::Fault => "the controller reports a sensor or heater fault".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sample {
    /// None unless the status is Ready
    pub lambda: Option<f64>,
    /// the controller's raw value (lambda word, PLX data, AFR byte, or the AEM reading x 100)
    pub raw: u32,
    pub status: Status,
}

impl Sample {
    pub fn afr(&self) -> Option<f64> {
        self.lambda.map(|l| l * STOICH_PETROL)
    }
}

/// Lambda readings outside this are not believed (a lost byte or a bad line).
const LAMBDA_RANGE: (f64, f64) = (0.4, 8.5);

fn ready(lambda: f64, raw: u32) -> Option<Sample> {
    (LAMBDA_RANGE.0..=LAMBDA_RANGE.1).contains(&lambda).then_some(Sample { lambda: Some(lambda), raw, status: Status::Ready })
}

/// Turns the bytes from the lead into readings. Bytes may arrive in any pieces.
pub struct Decoder {
    pub kind: Kind,
    buf: Vec<u8>,
    /// bytes thrown away looking for the start of a packet
    pub skipped: u64,
}

const MAX_BUF: usize = 4096;

impl Decoder {
    pub fn new(kind: Kind) -> Self {
        Decoder { kind, buf: Vec::new(), skipped: 0 }
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Sample> {
        self.buf.extend_from_slice(bytes);
        let out = match self.kind {
            Kind::Innovate => self.innovate(),
            Kind::Aem => self.aem(),
            Kind::Plx => self.plx(),
            Kind::Zeitronix => self.zeitronix(),
        };
        if self.buf.len() > MAX_BUF {
            let drop = self.buf.len() - MAX_BUF / 2;
            self.skipped += drop as u64;
            self.buf.drain(..drop);
        }
        out
    }

    fn drop_front(&mut self, n: usize) {
        self.skipped += n as u64;
        self.buf.drain(..n);
    }

    fn innovate(&mut self) -> Vec<Sample> {
        let mut out = Vec::new();
        loop {
            // a header is the only place bytes with bit 7 set appear: every data byte has it clear
            let Some(at) = self.buf.windows(2).position(|w| w[0] & 0xA2 == 0xA2 && w[1] & 0x80 == 0x80) else {
                let keep = usize::from(self.buf.last().is_some_and(|b| b & 0xA2 == 0xA2));
                let n = self.buf.len() - keep;
                self.drop_front(n);
                return out;
            };
            self.drop_front(at);
            let header = u16::from_be_bytes([self.buf[0], self.buf[1]]);
            let words = usize::from(((header >> 1) & 0x80) | (header & 0x7F));
            let size = 2 + 2 * words;
            if self.buf.len() < size {
                return out;
            }
            let body: Vec<u16> = self.buf[2..size].chunks(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
            let data = header & 0x1000 != 0;
            if body.iter().any(|w| w & 0x8080 != 0) {
                // a byte with bit 7 set inside: this was not a header after all
                self.drop_front(1);
                continue;
            }
            self.buf.drain(..size);
            if data && let Some(s) = innovate_lambda(&body) {
                out.push(s);
            }
        }
    }

    fn aem(&mut self) -> Vec<Sample> {
        let mut out = Vec::new();
        while let Some(end) = self.buf.iter().position(|&b| b == b'\n' || b == b'\r') {
            let line: Vec<u8> = self.buf.drain(..=end).collect();
            let text = String::from_utf8_lossy(&line);
            let text = text.trim();
            if text.is_empty() {
                continue;
            }
            match text.parse::<f64>() {
                // the gauge sends what it shows: lambda reads below 4, AFR above
                Ok(v) if v.is_finite() => {
                    let lambda = if v < 4.0 { v } else { v / STOICH_PETROL };
                    if let Some(s) = ready(lambda, (v * 100.0).round().max(0.0) as u32) {
                        out.push(s);
                    }
                }
                _ => self.skipped += line.len() as u64,
            }
        }
        if self.buf.len() > 32 {
            let n = self.buf.len();
            self.drop_front(n);
        }
        out
    }

    fn plx(&mut self) -> Vec<Sample> {
        let mut out = Vec::new();
        loop {
            let Some(start) = self.buf.iter().position(|&b| b == 0x80) else {
                let n = self.buf.len();
                self.drop_front(n);
                return out;
            };
            self.drop_front(start);
            let Some(len) = self.buf[1..].iter().position(|&b| b & 0xC0 != 0) else { return out };
            let stop = 1 + len;
            if self.buf[stop] != 0x40 || len % 5 != 0 {
                self.drop_front(1);
                continue;
            }
            let frame: Vec<u8> = self.buf.drain(..=stop).collect();
            for s in frame[1..stop].chunks(5) {
                let addr = (u16::from(s[0]) << 6) | u16::from(s[1]);
                let raw = (u32::from(s[3]) << 6) | u32::from(s[4]);
                // the first wideband on the chain
                if addr == 0 && s[2] == 0 {
                    if let Some(sample) = ready((f64::from(raw) / 3.75 + 68.0) / 100.0, raw) {
                        out.push(sample);
                    }
                    break;
                }
            }
        }
    }

    fn zeitronix(&mut self) -> Vec<Sample> {
        let mut out = Vec::new();
        loop {
            let Some(at) = self.buf.windows(3).position(|w| w == [0, 1, 2]) else {
                let keep = self.buf.len().min(2);
                let n = self.buf.len() - keep;
                self.drop_front(n);
                return out;
            };
            self.drop_front(at);
            if self.buf.len() < 4 {
                return out;
            }
            let raw = self.buf[3];
            self.buf.drain(..4);
            if let Some(s) = ready(f64::from(raw) / 10.0 / STOICH_PETROL, u32::from(raw)) {
                out.push(s);
            }
        }
    }
}

/// The first lambda channel in an Innovate data packet's words.
fn innovate_lambda(body: &[u16]) -> Option<Sample> {
    let i = body.windows(2).position(|w| w[0] & 0x4200 == 0x4200)?;
    let (f, l) = (body[i], body[i + 1]);
    let function = (f >> 10) & 0x7;
    let value = u32::from(((l >> 8) & 0x3F) << 7 | (l & 0x7F));
    let status = match function {
        0 => return ready((f64::from(value) + 500.0) / 1000.0, value),
        1 => Status::FreeAir(f64::from(value) / 10.0),
        2 | 5 => Status::Calibrating,
        3 => Status::NeedsCalibration,
        4 => Status::Warming(Some(f64::from(value) / 10.0)),
        6 => Status::Fault,
        _ => return None,
    };
    Some(Sample { lambda: None, raw: value, status })
}

// ---- what the controllers send, for the simulator and the tests -------------------------------------------

/// An Innovate data packet with one lambda channel. `function`: 0 normal, 1 free air, 4 warming, 6 error.
pub fn innovate_packet(function: u16, lambda_word: u16, afr_multiplier: u16) -> Vec<u8> {
    let header: u16 = 0xA280 | 0x1000 | 2;
    let f = 0x4200 | (function & 7) << 10 | (afr_multiplier >> 7 & 1) << 8 | (afr_multiplier & 0x7F);
    let l = (lambda_word >> 7 & 0x3F) << 8 | (lambda_word & 0x7F);
    [header, f, l].iter().flat_map(|w| w.to_be_bytes()).collect()
}

/// The Innovate lambda word for a lambda value (normal operation).
pub fn innovate_word(lambda: f64) -> u16 {
    ((lambda * 1000.0 - 500.0).round().clamp(0.0, 8191.0)) as u16
}

/// A PLX frame with one wideband: the PLX raw value for lambda.
pub fn plx_frame(lambda: f64) -> Vec<u8> {
    let raw = (((lambda * 100.0) - 68.0) * 3.75).round().clamp(0.0, 4095.0) as u16;
    vec![0x80, 0, 0, 0, (raw >> 6) as u8, (raw & 0x3F) as u8, 0x40]
}

// ---- measured AFR by map cell ---------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Cell {
    pub n: u32,
    pub sum: f64,
    pub min: f64,
    pub max: f64,
}

impl Cell {
    pub fn add(&mut self, afr: f64) {
        if self.n == 0 {
            self.min = afr;
            self.max = afr;
        }
        self.n += 1;
        self.sum += afr;
        self.min = self.min.min(afr);
        self.max = self.max.max(afr);
    }

    pub fn mean(&self) -> Option<f64> {
        (self.n > 0).then(|| self.sum / f64::from(self.n))
    }
}

/// AFR samples gathered by map cell (row, column), as the map shows them.
#[derive(Debug, Clone, Default)]
pub struct AfrTable {
    pub cells: BTreeMap<(usize, usize), Cell>,
}

impl AfrTable {
    pub fn add(&mut self, row: usize, col: usize, afr: f64) {
        self.cells.entry((row, col)).or_default().add(afr);
    }

    pub fn samples(&self) -> u32 {
        self.cells.values().map(|c| c.n).sum()
    }

    pub fn get(&self, row: usize, col: usize) -> Option<&Cell> {
        self.cells.get(&(row, col))
    }
}

/// A plain grid for when no EPROM image gives the map's own axes: rpm columns (rising) and pressure rows in
/// mbar (falling, as the maps show them).
pub fn plain_axes() -> (Vec<f64>, Vec<f64>) {
    let rpm = (0..14).map(|i| 750.0 + 500.0 * f64::from(i)).collect();
    let mbar = (0..10).map(|i| 2500.0 - 250.0 * f64::from(i)).collect();
    (rpm, mbar)
}

/// The nearest index on a rising (or falling) axis.
pub fn nearest(axis: &[f64], x: f64) -> usize {
    axis.iter()
        .enumerate()
        .min_by(|a, b| (a.1 - x).abs().total_cmp(&(b.1 - x).abs()))
        .map_or(0, |(i, _)| i)
}

// ---- other programs' wideband logs ------------------------------------------------------------------------------

/// One moment of a wideband log: engine speed, manifold pressure (mbar absolute) and AFR (petrol).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub rpm: f64,
    pub mbar: f64,
    pub afr: f64,
}

/// What was read from a log, and how its columns were taken.
#[derive(Debug, Clone, Default)]
pub struct Imported {
    pub points: Vec<Point>,
    pub notes: Vec<String>,
    pub skipped: usize,
}

fn split_csv(line: &str, sep: char) -> Vec<String> {
    let mut cells = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    for c in line.chars() {
        match c {
            '"' => quoted = !quoted,
            c if c == sep && !quoted => cells.push(std::mem::take(&mut cell)),
            c => cell.push(c),
        }
    }
    cells.push(cell);
    cells.into_iter().map(|c| c.trim().to_string()).collect()
}

fn median(mut v: Vec<f64>) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    v.sort_by(f64::total_cmp);
    Some(v[v.len() / 2])
}

/// Reads a wideband log saved as CSV (by Zeitronix's or Innovate's software, or a spreadsheet) with engine speed,
/// manifold pressure or boost, and AFR or lambda columns. The pressure's unit is taken from its column name
/// (mbar, kPa, bar, psi, mmHg, inHg); with none, from its size.
pub fn read_csv_log(text: &str) -> Result<Imported, String> {
    let mut lines = text.lines().map(|l| l.trim_start_matches('\u{feff}')).filter(|l| !l.trim().is_empty());
    let (header, sep) = loop {
        let line = lines.next().ok_or("No column names found: is this a CSV wideband log?")?;
        if line.starts_with('#') {
            continue;
        }
        let sep = if line.matches(';').count() > line.matches(',').count() { ';' } else { ',' };
        break (split_csv(line, sep), sep);
    };
    let lower: Vec<String> = header.iter().map(|h| h.to_lowercase()).collect();
    let find = |want: &dyn Fn(&str) -> bool| lower.iter().position(|h| want(h));
    let rpm = find(&|h| h.contains("rpm") || h.contains("engine speed")).ok_or("No engine speed (RPM) column.")?;
    // a target, a correction or a second sensor's error is never the measured mixture
    let not_measured = |h: &str| ["target", "correction", "factor", "error", "trim", "cmd", "command"].iter().any(|w| h.contains(w));
    let afr_col = find(&|h| (h.contains("afr") || h.contains("a/f") || h.contains("air/fuel") || h.contains("air fuel")) && !not_measured(h));
    let lambda_col = find(&|h| h.contains("lambda") && !not_measured(h));
    let (mix, is_lambda) = match (afr_col, lambda_col) {
        (Some(c), _) => (c, false),
        (None, Some(c)) => (c, true),
        _ => return Err("No AFR or lambda column.".into()),
    };
    // the manifold's pressure: a MAP or boost column first, a plain "pressure" only if there is none (and never fuel
    // or oil pressure)
    let press = find(&|h| (h.contains("map") && !h.contains("cell")) || h.contains("manifold") || h.contains("boost"))
        .or_else(|| find(&|h| h.contains("pressure") && !h.contains("fuel") && !h.contains("oil")))
        .ok_or("No manifold pressure or boost column.")?;
    let pname = lower[press].clone();
    let gauge = pname.contains("boost");
    let rows: Vec<Vec<String>> = lines.filter(|l| !l.starts_with('#')).map(|l| split_csv(l, sep)).collect();
    let num = |row: &Vec<String>, i: usize| row.get(i).and_then(|c| c.replace(',', ".").parse::<f64>().ok()).filter(|v| v.is_finite());
    let pressures: Vec<f64> = rows.iter().filter_map(|r| num(r, press)).collect();
    let (scale, offset, unit): (f64, f64, &str) = if pname.contains("mbar") {
        (1.0, 0.0, "mbar")
    } else if pname.contains("kpa") {
        (10.0, 0.0, "kPa")
    } else if pname.contains("psi") {
        (68.9476, 0.0, "psi")
    } else if pname.contains("inhg") || pname.contains("in hg") {
        (33.8639, 0.0, "inHg")
    } else if pname.contains("mmhg") {
        (1.33322, 0.0, "mmHg")
    } else if pname.contains("bar") {
        (1000.0, 0.0, "bar")
    } else {
        match median(pressures) {
            Some(m) if gauge && m.abs() < 5.0 => (1000.0, 0.0, "bar (from its size)"),
            Some(m) if gauge && m.abs() < 60.0 => (68.9476, 0.0, "psi (from its size)"),
            Some(m) if m < 5.0 => (1000.0, 0.0, "bar (from its size)"),
            Some(m) if m < 400.0 => (10.0, 0.0, "kPa (from its size)"),
            _ => (1.0, 0.0, "mbar (from its size)"),
        }
    };
    // boost is above the outside air: the outside air is taken as 1013 mbar
    let offset = if gauge { 1013.0 } else { offset };
    let mut out = Imported::default();
    out.notes.push(format!(
        "Columns used: engine speed \"{}\", {} \"{}\" in {unit}{}, {} \"{}\".",
        header[rpm],
        if gauge { "boost" } else { "pressure" },
        header[press],
        if gauge { " above 1013 mbar outside" } else { "" },
        if is_lambda { "lambda" } else { "AFR" },
        header[mix]
    ));
    for row in &rows {
        match (num(row, rpm), num(row, press), num(row, mix)) {
            (Some(r), Some(p), Some(m)) if r >= 0.0 => {
                let afr = if is_lambda { m * STOICH_PETROL } else { m };
                if (LAMBDA_RANGE.0 * STOICH_PETROL..=LAMBDA_RANGE.1 * STOICH_PETROL).contains(&afr) {
                    out.points.push(Point { rpm: r, mbar: p * scale + offset, afr });
                } else {
                    out.skipped += 1;
                }
            }
            _ => out.skipped += 1,
        }
    }
    if out.points.is_empty() {
        return Err(format!("No rows with engine speed, pressure and AFR together ({} rows read).", rows.len()));
    }
    Ok(out)
}

// ---- .dif export ------------------------------------------------------------------------------------------------

/// A table in DIF (Data Interchange Format), the format LogWorks exports and spreadsheets open: a row of column
/// names, then rows of numbers (None: an empty cell).
pub fn dif(title: &str, columns: &[String], rows: &[Vec<Option<f64>>]) -> String {
    let quote = |s: &str| format!("\"{}\"", s.replace('"', "'"));
    let mut out = String::new();
    let mut put = |s: String| {
        out.push_str(&s);
        out.push_str("\r\n");
    };
    put("TABLE".into());
    put("0,1".into());
    put(quote(title));
    put("VECTORS".into());
    put(format!("0,{}", columns.len()));
    put("\"\"".into());
    put("TUPLES".into());
    put(format!("0,{}", rows.len() + 1));
    put("\"\"".into());
    put("DATA".into());
    put("0,0".into());
    put("\"\"".into());
    put("-1,0".into());
    put("BOT".into());
    for c in columns {
        put("1,0".into());
        put(quote(c));
    }
    for row in rows {
        put("-1,0".into());
        put("BOT".into());
        for v in row {
            match v {
                Some(v) => {
                    put(format!("0,{v}"));
                    put("V".into());
                }
                None => {
                    put("1,0".into());
                    put("\"\"".into());
                }
            }
        }
    }
    put("-1,0".into());
    put("EOD".into());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn innovate_packets_in_pieces() {
        let mut d = Decoder::new(Kind::Innovate);
        let mut bytes = vec![0x12, 0x34]; // the tail of a packet the lead started in the middle of
        bytes.extend(innovate_packet(0, innovate_word(1.0), 147));
        bytes.extend(innovate_packet(4, 523, 147)); // warming up, 52.3%
        bytes.extend(innovate_packet(0, innovate_word(0.82), 147));
        let mut got = Vec::new();
        for piece in bytes.chunks(3) {
            got.extend(d.feed(piece));
        }
        assert_eq!(got.len(), 3);
        assert_eq!(got[0].lambda, Some(1.0));
        assert!((got[0].afr().unwrap() - 14.7).abs() < 1e-9);
        assert_eq!(got[1].status, Status::Warming(Some(52.3)));
        assert_eq!(got[1].lambda, None);
        assert_eq!(got[2].lambda, Some(0.82));
    }

    #[test]
    fn innovate_word_layout() {
        // header 0xB282: bits 15, 13, 12 (data), 9 and 7, length 2; function word 0x4313 (multiplier 147 = 0x93)
        let p = innovate_packet(0, 500, 147);
        assert_eq!(p, vec![0xB2, 0x82, 0x43, 0x13, 0x03, 0x74]);
        let mut d = Decoder::new(Kind::Innovate);
        assert_eq!(d.feed(&p)[0].lambda, Some(1.0));
    }

    #[test]
    fn aem_lines_in_afr_or_lambda() {
        let mut d = Decoder::new(Kind::Aem);
        let got = d.feed(b"14.7\r\n13.");
        assert_eq!(got.len(), 1);
        assert!((got[0].lambda.unwrap() - 1.0).abs() < 1e-9);
        let got = d.feed(b"2\r\n0.85\r\njunk\r\n");
        assert_eq!(got.len(), 2);
        assert!((got[0].afr().unwrap() - 13.2).abs() < 1e-9);
        assert_eq!(got[1].lambda, Some(0.85));
    }

    #[test]
    fn plx_frames_from_the_application_note() {
        let mut d = Decoder::new(Kind::Plx);
        // the note's own example: one SM-AFR sending 10, then two widebands and an EGT
        let got = d.feed(&[0x80, 0x00, 0x00, 0x00, 0x00, 0x0A, 0x40]);
        assert!((got[0].lambda.unwrap() - (10.0 / 3.75 + 68.0) / 100.0).abs() < 1e-12);
        let frame = [0x80, 0, 0, 0, 0, 4, 0, 0, 1, 0, 5, 0, 1, 0, 0, 0x0F, 0x40];
        let got = d.feed(&frame[..9]);
        assert!(got.is_empty());
        let got = d.feed(&frame[9..]);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].raw, 4);
        // lambda 1.00 is raw 120, which the note's own petrol formula makes 14.706
        let got = d.feed(&plx_frame(1.0));
        assert_eq!(got[0].raw, 120);
        assert!(((120.0 / 2.55 + 100.0) / 10.0 - got[0].afr().unwrap()).abs() < 0.01);
    }

    #[test]
    fn zeitronix_afr_byte() {
        let mut d = Decoder::new(Kind::Zeitronix);
        let mut bytes = vec![9, 9, 0, 1, 2, 147];
        bytes.extend([0u8; 10]);
        bytes.extend([0, 1, 2, 125]);
        let got = d.feed(&bytes);
        assert_eq!(got.len(), 2);
        assert!((got[0].afr().unwrap() - 14.7).abs() < 1e-9);
        assert!((got[1].afr().unwrap() - 12.5).abs() < 1e-9);
    }

    #[test]
    fn csv_logs_from_other_programs() {
        let zeit = "Time,RPM,Boost (psi),AFR,EGT\n0.1,3000,5.0,12.0,700\n0.2,3100,5.5,11.8,710\n0.3,x,1,1,1\n";
        let got = read_csv_log(zeit).unwrap();
        assert_eq!(got.points.len(), 2);
        assert_eq!(got.skipped, 1);
        assert!((got.points[0].mbar - (5.0 * 68.9476 + 1013.0)).abs() < 1e-9);
        let lw = "\"Time (sec)\";\"RPM\";\"MAP kPa\";\"Lambda\"\n1;900;35;1,00\n";
        // a semicolon file with decimal commas (1,00) and the pressure in kPa
        let got = read_csv_log(lw).unwrap();
        assert_eq!(got.points[0], Point { rpm: 900.0, mbar: 350.0, afr: 14.7 });
        assert!(read_csv_log("a,b\n1,2\n").is_err());
        // the measured AFR and the manifold, not the target or the fuel pressure beside them
        let mixed = "RPM,Fuel pressure,Target AFR,MAP (mbar),AFR\n3000,3000,12.0,1500,13.1\n";
        let got = read_csv_log(mixed).unwrap();
        assert_eq!(got.points[0], Point { rpm: 3000.0, mbar: 1500.0, afr: 13.1 });
    }

    #[test]
    fn afr_table_and_axes() {
        let mut t = AfrTable::default();
        t.add(1, 2, 12.0);
        t.add(1, 2, 13.0);
        assert_eq!(t.get(1, 2).unwrap().mean(), Some(12.5));
        assert_eq!(t.samples(), 2);
        let (rpm, mbar) = plain_axes();
        assert_eq!(nearest(&rpm, 900.0), 0);
        assert_eq!(nearest(&mbar, 1000.0), 6);
    }

    #[test]
    fn dif_table() {
        let d = dif("OpenIAW", &["time_s".into(), "rpm".into()], &[vec![Some(0.5), None]]);
        assert!(d.starts_with("TABLE\r\n0,1\r\n\"OpenIAW\"\r\nVECTORS\r\n0,2\r\n"));
        assert!(d.contains("TUPLES\r\n0,2\r\n"));
        assert!(d.contains("0,0.5\r\nV\r\n1,0\r\n\"\"\r\n"));
        assert!(d.ends_with("-1,0\r\nEOD\r\n"));
    }
}
