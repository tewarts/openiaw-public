//! KWP2000 (ISO 14230) for the later Marelli ECUs: 59M, 5AM, 5SM (Ducati, Aprilia, Guzzi) and MIU1, MIU G3
//! (Guzzi Nevada, V7, V9 and the like). None of this applies to the Delta, whose ECUs speak the early
//! single-byte protocol in `link`.
//!
//! Source: the IAWDiag V0.52 audit (GuzziDiag-IAWDiag Suite report, "Serial and K-line layer" and "KWP2000
//! families"), checked against IAWDiag's own per-family read routines (each value's local identifier and whether
//! it is one byte or two). IAWDiag talks to these ECUs on real bikes; this driver follows it, with one change: it
//! sends AccessTimingParameters from the tester's address 0xF1, where IAWDiag sends it from 0x01. Whether the ECU
//! accepts it is not known (IAWDiag never reads the reply), so nothing here depends on it: requests keep the
//! default ISO 14230 timing (P4min 5 ms between the tester's bytes, P3min 55 ms between requests).
//!
//! - 10400 baud, 8N1. Wake-up by fast init (the line held low 25 ms, then high 25 ms, then StartCommunication) or
//!   by 5-baud init (address 0x33 sent at 5 baud, then the 0x55 sync byte and two key bytes back).
//! - Frames: format byte (0x80 + length with addresses, or the length alone without), target 0x10 (engine ECU)
//!   and source 0xF1 (tester) when addressed, the service bytes, then an 8-bit sum. IAWDiag addresses the
//!   start-up services and sends measurement reads without addresses; so does this driver.
//! - Reads, Clear faults (service 0x14) and IAWDiag's actuator tests (service 0x30, at the end of this file).
//!   Routines and the programming session (seed and key, flashing) are not here: the security algorithm is not
//!   sourced.

use crate::link::{Clock, Port};
use std::sync::Arc;
use std::time::Duration;

pub const BAUD: u32 = 10400;
pub const ECU: u8 = 0x10;
pub const TESTER: u8 = 0xF1;
/// IAWDiag waits up to 1 s for a reply and polls every 55 ms.
pub const REPLY_TIMEOUT: Duration = Duration::from_millis(1000);
pub const BYTE_TIMEOUT: Duration = Duration::from_millis(100);
pub const GAP_S: f64 = 0.055;
/// After "response pending" (7F xx 78) the ECU may take up to P3max for the real reply.
pub const PENDING_TIMEOUT: Duration = Duration::from_millis(5000);
/// P4min: the gap between the tester's bytes in a request (ISO 14230 default).
pub const P4_S: f64 = 0.005;
/// TesterPresent after this long with nothing sent (IAWDiag: 3 s).
pub const TESTER_PRESENT_S: f64 = 2.5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Init {
    /// 25 ms low, 25 ms high, StartCommunication
    Fast,
    /// address 0x33 at 5 baud
    Slow,
}

#[derive(Debug, thiserror::Error)]
pub enum KwpError {
    #[error("{0}")]
    Port(String),
    #[error("{0}")]
    Timeout(String),
    #[error("{0}")]
    Frame(String),
    #[error("the ECU refused service 0x{sid:02X}: {}", negative_text(*.code))]
    Negative { sid: u8, code: u8 },
}

impl From<std::io::Error> for KwpError {
    fn from(e: std::io::Error) -> Self {
        KwpError::Port(e.to_string())
    }
}

/// The ISO 14230-3 negative response codes these ECUs are likely to send.
pub fn negative_text(code: u8) -> String {
    let t = match code {
        0x10 => "general reject",
        0x11 => "service not supported",
        0x12 => "sub-function not supported or bad format",
        0x21 => "busy, repeat the request",
        0x22 => "conditions not correct",
        0x31 => "request out of range",
        0x33 => "security access denied",
        0x78 => "response pending",
        0x80 => "service not supported in this session",
        _ => "",
    };
    if t.is_empty() { format!("code 0x{code:02X}") } else { format!("{t} (0x{code:02X})") }
}

pub fn checksum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0u8, |a, b| a.wrapping_add(*b))
}

/// A request frame: with addresses (format 0x80 + length, target, source) or without (the length alone).
pub fn frame(addressed: bool, data: &[u8]) -> Vec<u8> {
    assert!(!data.is_empty() && data.len() < 64, "a KWP2000 frame holds 1-63 data bytes here");
    let mut f = if addressed { vec![0x80 | data.len() as u8, ECU, TESTER] } else { vec![data.len() as u8] };
    f.extend_from_slice(data);
    f.push(checksum(&f));
    f
}

/// Splits a received frame into its data bytes (service id first), checking the length and the sum.
pub fn parse(bytes: &[u8]) -> Result<Vec<u8>, KwpError> {
    let (len, start) = header_len(bytes).ok_or_else(|| KwpError::Frame("a reply too short to hold a header".into()))?;
    if bytes.len() != start + len + 1 {
        return Err(KwpError::Frame(format!("a reply of {} bytes where its header says {}", bytes.len(), start + len + 1)));
    }
    let sum = checksum(&bytes[..start + len]);
    if sum != bytes[start + len] {
        return Err(KwpError::Frame(format!("a reply whose checksum is 0x{:02X}, not 0x{sum:02X}", bytes[start + len])));
    }
    Ok(bytes[start..start + len].to_vec())
}

/// (data length, index of the first data byte) from the bytes received so far, once there are enough.
fn header_len(bytes: &[u8]) -> Option<(usize, usize)> {
    let fmt = *bytes.first()?;
    let addressed = fmt & 0xC0 != 0;
    let mut start = if addressed { 3 } else { 1 };
    let mut len = (fmt & 0x3F) as usize;
    if len == 0 {
        // the length is in its own byte after the header
        len = *bytes.get(start)? as usize;
        start += 1;
    }
    if bytes.len() < start {
        return None;
    }
    Some((len, start))
}

pub struct KwpLink {
    port: Box<dyn Port>,
    clock: Arc<dyn Clock>,
    /// the lead loops back what the PC sends (a single-wire KKL lead)
    pub echo: bool,
    pub key_bytes: Option<(u8, u8)>,
    pub requests: u64,
    pub timeouts: u64,
    last_tx: f64,
    init: Init,
}

impl KwpLink {
    /// Wakes the ECU and starts a diagnostic session: init, StartCommunication (fast init), AccessTimingParameters
    /// and StartDiagnosticSession 0x81, as IAWDiag does.
    pub fn connect(mut port: Box<dyn Port>, clock: Arc<dyn Clock>, init: Init) -> Result<KwpLink, KwpError> {
        port.set_baud(BAUD)?;
        let mut link =
            KwpLink { port, clock, echo: false, key_bytes: None, requests: 0, timeouts: 0, last_tx: 0.0, init };
        link.wake()?;
        Ok(link)
    }

    /// The wake-up and session start, again: after the ECU has dropped the session (an ignition cycle, a loose
    /// plug, P3max passed).
    pub fn wake(&mut self) -> Result<(), KwpError> {
        // the line must have been idle (high) for a while before a wake-up: W5, 300 ms
        self.clock.sleep(0.3);
        self.port.purge()?;
        self.echo = false;
        match self.init {
            Init::Fast => self.fast_init()?,
            Init::Slow => self.slow_init()?,
        }
        // Its reply is not needed: a refusal leaves the default timing, which this driver keeps to anyway.
        let _ = self.request(true, &[0x83, 0x03, 0x00, 0xFF, 0x00, 0xFF, 0x00]);
        let r = self.request(true, &[0x10, 0x81])?;
        if r.first() != Some(&0x50) {
            return Err(KwpError::Frame(format!("StartDiagnosticSession answered with {}", hex(&r))));
        }
        Ok(())
    }

    /// The request's bytes with P4min between them.
    fn send(&mut self, bytes: &[u8]) -> Result<(), KwpError> {
        for (i, b) in bytes.iter().enumerate() {
            if i > 0 {
                self.clock.sleep(P4_S);
            }
            self.port.write_bytes(&[*b])?;
        }
        Ok(())
    }

    fn fast_init(&mut self) -> Result<(), KwpError> {
        self.port.set_break(true)?;
        self.clock.sleep(0.025);
        self.port.set_break(false)?;
        self.clock.sleep(0.025);
        // an echoing lead hands the 25 ms low back as a 0x00 with a framing error: drop it
        self.port.purge()?;
        let request = frame(true, &[0x81]);
        self.send(&request)?;
        self.last_tx = self.clock.now();
        // the first reply tells whether the lead echoes: an echoing lead hands back the request first
        let first = self.receive_raw(REPLY_TIMEOUT)?;
        let reply = if first == request {
            self.echo = true;
            self.receive_raw(REPLY_TIMEOUT)?
        } else {
            first
        };
        let data = parse(&reply)?;
        if data.first() != Some(&0xC1) {
            return Err(KwpError::Frame(format!("StartCommunication answered with {}", hex(&data))));
        }
        if data.len() >= 3 {
            self.key_bytes = Some((data[1], data[2]));
        }
        Ok(())
    }

    fn slow_init(&mut self) -> Result<(), KwpError> {
        // 0x33 at 5 baud, LSB first: start bit, 1 1 0 0 1 1 0 0, stop bit (200 ms a bit)
        for (low, ms) in [(true, 200), (false, 400), (true, 400), (false, 400), (true, 400), (false, 200)] {
            self.port.set_break(low)?;
            self.clock.sleep(ms as f64 / 1000.0);
        }
        self.port.purge()?;
        let sync = self.port.read_byte(Duration::from_millis(300))?;
        if sync != Some(0x55) {
            return Err(KwpError::Timeout(match sync {
                None => "no reply to the 5-baud wake-up (address 0x33)".into(),
                Some(b) => format!("the 5-baud wake-up was answered with 0x{b:02X}, not the 0x55 sync byte"),
            }));
        }
        let kb1 = self.port.read_byte(BYTE_TIMEOUT)?.ok_or_else(|| KwpError::Timeout("no first key byte".into()))?;
        let kb2 = self.port.read_byte(BYTE_TIMEOUT)?.ok_or_else(|| KwpError::Timeout("no second key byte".into()))?;
        self.key_bytes = Some((kb1, kb2));
        self.clock.sleep(0.030);
        self.port.write_bytes(&[!kb2])?;
        let mut answer = self.port.read_byte(BYTE_TIMEOUT)?;
        if answer == Some(!kb2) {
            self.echo = true;
            answer = self.port.read_byte(BYTE_TIMEOUT)?;
        }
        if answer != Some(!0x33u8) {
            return Err(KwpError::Frame(format!("the wake-up ended with {answer:02X?}, not 0xCC")));
        }
        self.last_tx = self.clock.now();
        Ok(())
    }

    /// One request and its positive reply's data (service id + 0x40 first). A negative reply is an error, except
    /// "response pending", which waits for the real one, and "busy", which is tried again.
    pub fn request(&mut self, addressed: bool, data: &[u8]) -> Result<Vec<u8>, KwpError> {
        let mut busy = 0;
        loop {
            let wait = GAP_S - (self.clock.now() - self.last_tx);
            if wait > 0.0 {
                self.clock.sleep(wait);
            }
            self.port.purge()?;
            let request = frame(addressed, data);
            self.send(&request)?;
            self.requests += 1;
            if self.echo {
                let echoed = self.receive_n(request.len(), BYTE_TIMEOUT * 2)?;
                if echoed != request {
                    return Err(KwpError::Frame(format!("the lead echoed {} for {}", hex(&echoed), hex(&request))));
                }
            }
            let mut pending = 0;
            let reply = loop {
                let r = match self.receive_raw(if pending > 0 { PENDING_TIMEOUT } else { REPLY_TIMEOUT }).and_then(|r| parse(&r)) {
                    Ok(r) => r,
                    Err(e) => {
                        self.timeouts += 1;
                        self.last_tx = self.clock.now();
                        return Err(e);
                    }
                };
                if r.len() >= 3 && r[0] == 0x7F && r[1] == data[0] && r[2] == 0x78 && pending < 20 {
                    pending += 1;
                    continue;
                }
                break r;
            };
            self.last_tx = self.clock.now();
            if reply.len() >= 3 && reply[0] == 0x7F {
                if reply[2] == 0x21 && busy < 3 {
                    busy += 1;
                    self.clock.sleep(0.1);
                    continue;
                }
                return Err(KwpError::Negative { sid: reply[1], code: reply[2] });
            }
            if reply.first() != Some(&(data[0].wrapping_add(0x40))) {
                return Err(KwpError::Frame(format!("a reply {} to service 0x{:02X}", hex(&reply), data[0])));
            }
            return Ok(reply);
        }
    }

    /// TesterPresent when nothing has been sent for a while, so the ECU keeps the session open.
    pub fn keep_alive(&mut self) -> Result<(), KwpError> {
        if self.clock.now() - self.last_tx >= TESTER_PRESENT_S {
            self.request(true, &[0x3E])?;
        }
        Ok(())
    }

    /// StopDiagnosticSession, then StopCommunication. Errors are ignored: the line is being let go.
    pub fn close(&mut self) {
        let _ = self.request(true, &[0x20]);
        let _ = self.request(true, &[0x82]);
    }

    pub fn clock(&self) -> &Arc<dyn Clock> {
        &self.clock
    }

    fn receive_n(&mut self, n: usize, timeout: Duration) -> Result<Vec<u8>, KwpError> {
        let mut out = Vec::with_capacity(n);
        while out.len() < n {
            match self.port.read_byte(if out.is_empty() { timeout } else { BYTE_TIMEOUT })? {
                Some(b) => out.push(b),
                None => break,
            }
        }
        Ok(out)
    }

    /// One whole frame, as received.
    fn receive_raw(&mut self, timeout: Duration) -> Result<Vec<u8>, KwpError> {
        let mut bytes = Vec::new();
        let first = self.port.read_byte(timeout)?.ok_or_else(|| KwpError::Timeout("no reply from the ECU".into()))?;
        bytes.push(first);
        loop {
            if let Some((len, start)) = header_len(&bytes) {
                if bytes.len() == start + len + 1 {
                    return Ok(bytes);
                }
            }
            match self.port.read_byte(BYTE_TIMEOUT)? {
                Some(b) => bytes.push(b),
                None => return Err(KwpError::Timeout(format!("a reply cut short after {}", hex(&bytes)))),
            }
            if bytes.len() > 300 {
                return Err(KwpError::Frame("a reply longer than any frame".into()));
            }
        }
    }
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(" ")
}

// ---- the families and their values ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Size {
    /// unsigned 16-bit, high byte first
    Word,
    Byte,
    SignedByte,
}

#[derive(Debug, Clone, Copy)]
pub struct Value {
    pub lid: u8,
    pub label: &'static str,
    pub size: Size,
    /// shown = raw / divisor + offset
    pub divisor: f64,
    pub offset: f64,
    pub unit: &'static str,
    pub decimals: usize,
}

const fn v(lid: u8, label: &'static str, size: Size, divisor: f64, offset: f64, unit: &'static str, decimals: usize) -> Value {
    Value { lid, label, size, divisor, offset, unit, decimals }
}

use Size::{Byte, SignedByte, Word};

/// 59M, 5AM and 5SM share one map (IAWDiag; the audit's table).
pub const VALUES_5X: [Value; 17] = [
    v(0x30, "Engine speed", Word, 1.0, 0.0, "rpm", 0),
    v(0x3A, "Target idle speed", Word, 1.0, 0.0, "rpm", 0),
    v(0x32, "Air temperature", Word, 1.0, -40.0, "°C", 0),
    v(0x33, "Engine temperature", Word, 1.0, -40.0, "°C", 0),
    v(0x34, "Throttle", Word, 10.0, 0.0, "°", 1),
    v(0x35, "Ignition advance", Word, 10.0, 0.0, "°", 1),
    v(0x37, "Injection time", Word, 100.0, 0.0, "ms", 2),
    v(0x3C, "Battery", Word, 10.0, 0.0, "V", 1),
    v(0x3D, "CO trim", SignedByte, 1.0, 0.0, "", 0),
    v(0x45, "Lambda 1", Byte, 1.0, 0.0, "mV", 0),
    v(0x46, "Lambda 2", Byte, 1.0, 0.0, "mV", 0),
    v(0x47, "Lambda integrator 1", SignedByte, 10.0, 0.0, "%", 1),
    v(0x48, "Lambda integrator 2", SignedByte, 10.0, 0.0, "%", 1),
    v(0x49, "Lambda control state 1", Byte, 1.0, 0.0, "", 0),
    v(0x4A, "Lambda control state 2", Byte, 1.0, 0.0, "", 0),
    v(0x53, "Speed", Word, 1.0, 0.0, "", 0),
    v(0x60, "Air pressure", Word, 1.0, 0.0, "", 0),
];

/// MIU1 and MIU G3 (IAWDiag; the audit's table). Injection is w / 100 ms on the MIU1 and w / 500 on the MIU G3.
pub fn values_miu(g3: bool) -> Vec<Value> {
    let inj = if g3 { 500.0 } else { 100.0 };
    vec![
        v(0x30, "Engine speed", Word, 1.0, 0.0, "rpm", 0),
        v(0x3A, "Target idle speed", Word, 1.0, 0.0, "rpm", 0),
        v(0x31, "Intake pressure", Word, 1.0, 0.0, "", 0),
        v(0x32, "Air temperature", Word, 1.0, -40.0, "°C", 0),
        v(0x33, "Engine temperature", Word, 1.0, -40.0, "°C", 0),
        v(0x34, "Throttle", Word, 10.0, 0.0, "°", 1),
        v(0x35, "Programmed advance", Word, 10.0, 0.0, "°", 1),
        v(0x36, "Advance, right", Word, 10.0, 0.0, "°", 1),
        v(0x37, "Advance, left", Word, 10.0, 0.0, "°", 1),
        v(0x38, "Injection, right", Word, inj, 0.0, "ms", 2),
        v(0x39, "Injection, left", Word, inj, 0.0, "ms", 2),
        v(0x3C, "Battery", Word, 10.0, 0.0, "V", 1),
        v(0x53, "Rear speed", Word, 1.0, 0.0, "", 0),
        v(0x63, "Front speed", Word, 1.0, 0.0, "", 0),
        v(0x72, "Key-on count", Word, 1.0, 0.0, "", 0),
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KwpFamily {
    /// 59M, 5AM, 5SM
    Iaw5x,
    Miu1,
    MiuG3,
}

impl KwpFamily {
    pub const ALL: [KwpFamily; 3] = [KwpFamily::Iaw5x, KwpFamily::Miu1, KwpFamily::MiuG3];

    pub fn label(self) -> &'static str {
        match self {
            KwpFamily::Iaw5x => "IAW 59M, 5AM, 5SM (Ducati, Aprilia, Guzzi)",
            KwpFamily::Miu1 => "IAW MIU1 (Guzzi Nevada, V7, Breva)",
            KwpFamily::MiuG3 => "IAW MIU G3 (Guzzi V7, V9)",
        }
    }

    pub fn values(self) -> Vec<Value> {
        match self {
            KwpFamily::Iaw5x => VALUES_5X.to_vec(),
            KwpFamily::Miu1 => values_miu(false),
            KwpFamily::MiuG3 => values_miu(true),
        }
    }
}

/// A value from its ReadDataByLocalIdentifier reply (0x61, the identifier, then the data).
pub fn decode(value: &Value, reply: &[u8]) -> Option<(u32, f64)> {
    let size = match value.size {
        Word => 2,
        Byte | SignedByte => 1,
    };
    // a reply of another size means the map is wrong for this ECU: not shown as a value
    if reply.len() != 2 + size || reply[0] != 0x61 || reply[1] != value.lid {
        return None;
    }
    let (raw, n) = match value.size {
        Word => (u32::from(*reply.get(2)?) << 8 | u32::from(*reply.get(3)?), f64::from(u16::from_be_bytes([reply[2], reply[3]]))),
        Byte => (u32::from(reply[2]), f64::from(reply[2])),
        SignedByte => (u32::from(reply[2]), f64::from(reply[2] as i8)),
    };
    Some((raw, n / value.divisor + value.offset))
}

pub fn read_value(link: &mut KwpLink, value: &Value) -> Result<(u32, f64), KwpError> {
    let reply = link.request(false, &[0x21, value.lid])?;
    decode(value, &reply).ok_or_else(|| KwpError::Frame(format!("a reply {} to local identifier 0x{:02X}", hex(&reply), value.lid)))
}

/// ReadECUIdentification 0x80: the ECU's numbers, as text where they are printable and in hex where not.
pub fn read_identity(link: &mut KwpLink) -> Result<(Vec<u8>, String), KwpError> {
    let reply = link.request(true, &[0x1A, 0x80])?;
    let data = reply.get(2..).unwrap_or_default().to_vec();
    Ok((data.clone(), printable_runs(&data)))
}

fn printable_runs(data: &[u8]) -> String {
    let mut runs = Vec::new();
    let mut cur = String::new();
    for &b in data {
        if (0x20..0x7F).contains(&b) {
            cur.push(b as char);
        } else if !cur.trim().is_empty() {
            runs.push(cur.trim().to_string());
            cur.clear();
        } else {
            cur.clear();
        }
    }
    if !cur.trim().is_empty() {
        runs.push(cur.trim().to_string());
    }
    runs.join(" · ")
}

// ---- faults -----------------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct Dtc {
    /// P0105 and the like (SAE J2012)
    pub code: String,
    pub status: u8,
}

impl Dtc {
    /// The storage state, bits 5 and 6 of the status (ISO 14230-3).
    pub fn state(&self) -> &'static str {
        match (self.status >> 5) & 0b11 {
            0b11 => "present now",
            0b10 => "intermittent",
            0b01 => "stored, not present now",
            _ => "not present",
        }
    }

    pub fn description(&self) -> &'static str {
        DTC_TEXT.iter().find(|(c, _)| *c == self.code).map(|(_, t)| *t).unwrap_or("")
    }
}

pub fn dtc_code(hi: u8, lo: u8) -> String {
    let letter = ['P', 'C', 'B', 'U'][(hi >> 6) as usize];
    format!("{letter}{}{:X}{:02X}", (hi >> 4) & 0b11, hi & 0x0F, lo)
}

/// ReadDiagnosticTroubleCodesByStatus 18 00 FF 00: a count, then two code bytes and a status byte for each.
pub fn read_dtcs(link: &mut KwpLink) -> Result<Vec<Dtc>, KwpError> {
    let reply = link.request(true, &[0x18, 0x00, 0xFF, 0x00])?;
    parse_dtcs(&reply)
}

pub fn parse_dtcs(reply: &[u8]) -> Result<Vec<Dtc>, KwpError> {
    let n = *reply.get(1).ok_or_else(|| KwpError::Frame("a fault reply with no count".into()))? as usize;
    let body = &reply[2..];
    if body.len() < n * 3 {
        return Err(KwpError::Frame(format!("a fault reply that counts {n} but holds {} bytes", body.len())));
    }
    Ok(body.chunks(3).take(n).map(|c| Dtc { code: dtc_code(c[0], c[1]), status: c[2] }).collect())
}

/// ClearDiagnosticInformation 14 FF 00. IAWDiag then tells the user to turn the ignition off and on.
pub fn clear_dtcs(link: &mut KwpLink) -> Result<(), KwpError> {
    link.request(true, &[0x14, 0xFF, 0x00]).map(|_| ())
}

/// IAWDiag's fault texts (its English INI; the ones it left in German are translated here).
pub const DTC_TEXT: [(&str, &str); 52] = [
    ("P0105", "Air pressure sensor, cylinder"),
    ("P0107", "Air pressure sensor"),
    ("P0110", "Intake air temperature sensor"),
    ("P0115", "Engine temperature sensor"),
    ("P0120", "Throttle position sensor"),
    ("P0121", "Front throttle position sensor"),
    ("P0122", "Throttle position sensor 2"),
    ("P0123", "Throttle position sensor 2"),
    ("P0124", "Front throttle position"),
    ("P0130", "Lambda sensor (left)"),
    ("P0135", "Lambda sensor heater (left)"),
    ("P0136", "Lambda sensor (right)"),
    ("P0141", "Lambda sensor heater (right)"),
    ("P0150", "Twist-grip sensor track A (blue)"),
    ("P0151", "Twist-grip sensor track B (blue)"),
    ("P0152", "Twist-grip sensor track C (white)"),
    ("P0153", "Twist-grip sensor track D (white)"),
    ("P0154", "Twist-grip position tracks A-B (blue)"),
    ("P0155", "Twist-grip position tracks C-D (white)"),
    ("P0156", "Twist-grip position not consistent"),
    ("P0160", "Self-learning of the front throttle's limp-home position"),
    ("P0161", "Self-learning of the throttle's return springs"),
    ("P0162", "Self-learning of the throttle's mechanical minimum position"),
    ("P0163", "Recovery conditions detected"),
    ("P0164", "Supply voltage during throttle self-learning"),
    ("P0167", "Throttle position"),
    ("P0169", "Starter switch (logic)"),
    ("P0170", "Starter switch (electrical)"),
    ("P0191", "Exhaust valve"),
    ("P0201", "Left injector"),
    ("P0202", "Right injector"),
    ("P0205", "Left injector"),
    ("P0210", "Air leak in the manifold"),
    ("P0215", "Manifold pressure estimate"),
    ("P0217", "Manifold pressure too low"),
    ("P0230", "Fuel pump relay"),
    ("P0336", "Engine speed sensor"),
    ("P0351", "Left ignition coil"),
    ("P0352", "Right ignition coil"),
    ("P0353", "Left ignition coil, side"),
    ("P0354", "Right ignition coil, side"),
    ("P0461", "Gear sensor"),
    ("P0510", "Rear wheel radius learning"),
    ("P0601", "EEPROM"),
    ("P0604", "RAM"),
    ("P0605", "ROM"),
    ("P0607", "A/D converter"),
    ("P0608", "Protection system reset, stage 2"),
    ("P0609", "Engine protection shut-down"),
    ("P0610", "Brake light relay"),
    ("P0611", "Stored data"),
    ("U1601", "CAN bus"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_communication_frame_matches_iawdiag() {
        assert_eq!(frame(true, &[0x81]), vec![0x81, 0x10, 0xF1, 0x81, 0x03]);
        assert_eq!(frame(false, &[0x21, 0x30]), vec![0x02, 0x21, 0x30, 0x53]);
    }

    #[test]
    fn parse_checks_length_and_sum() {
        let reply = [0x83, 0xF1, 0x10, 0xC1, 0xEA, 0x8F];
        let mut r = reply.to_vec();
        r.push(checksum(&reply));
        assert_eq!(parse(&r).unwrap(), vec![0xC1, 0xEA, 0x8F]);
        let last = r.len() - 1;
        r[last] ^= 1;
        assert!(parse(&r).is_err());
        assert_eq!(parse(&[0x04, 0x61, 0x30, 0x03, 0x84, 0x1C]).unwrap(), vec![0x61, 0x30, 0x03, 0x84]);
    }

    #[test]
    fn values_decode() {
        let rpm = VALUES_5X[0];
        assert_eq!(decode(&rpm, &[0x61, 0x30, 0x03, 0x84]), Some((900, 900.0)));
        let ect = VALUES_5X.iter().find(|v| v.lid == 0x33).unwrap();
        assert_eq!(decode(ect, &[0x61, 0x33, 0x00, 0x7D]).unwrap().1, 85.0);
        let co = VALUES_5X.iter().find(|v| v.lid == 0x3D).unwrap();
        assert_eq!(decode(co, &[0x61, 0x3D, 0xFE]).unwrap().1, -2.0);
        let g3 = values_miu(true);
        let inj = g3.iter().find(|v| v.lid == 0x38).unwrap();
        assert_eq!(decode(inj, &[0x61, 0x38, 0x03, 0xE8]).unwrap().1, 2.0);
        assert_eq!(decode(&rpm, &[0x61, 0x31, 0, 0]), None);
    }

    #[test]
    fn dtcs_decode() {
        assert_eq!(dtc_code(0x01, 0x05), "P0105");
        assert_eq!(dtc_code(0xD6, 0x01), "U1601");
        let d = parse_dtcs(&[0x58, 0x02, 0x01, 0x15, 0x62, 0x03, 0x51, 0x21]).unwrap();
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].code, "P0115");
        assert_eq!(d[0].state(), "present now");
        assert_eq!(d[0].description(), "Engine temperature sensor");
        assert_eq!(d[1].state(), "stored, not present now");
    }

    #[test]
    fn identity_text() {
        assert_eq!(printable_runs(b"\x01ABC 12\x00\x00XYZ"), "ABC 12 · XYZ");
    }
}

// ---- actuator tests -----------------------------------------------------------------------------------------------
//
// IAWDiag's actuator tests on these ECUs (its code, read back from the call sites): InputOutputControlByLocal-
// Identifier 30 LID 07 starts an output, 30 LID 00 stops it, inside the normal diagnostic session (10 81), with no
// security access. IAWDiag gives no run time: the user stops the test. OpenIAW runs each for a fixed time and stops
// it itself, and stops it at once if the engine turns or the user presses Stop. If the stop cannot be confirmed,
// the session ends when the tester goes quiet (ISO 14230: P3max, 5 s), and with it the ECU's control of the
// output returns to its own program; the user is told to switch the ignition off as well.

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KwpTest {
    pub lid: u8,
    pub label: &'static str,
    /// What the user should see or hear.
    pub watch: &'static str,
    /// How long OpenIAW holds it on.
    pub run_s: f64,
    /// Puts fuel into the cylinders.
    pub fuel: bool,
}

const fn t(lid: u8, label: &'static str, watch: &'static str, run_s: f64, fuel: bool) -> KwpTest {
    KwpTest { lid, label, watch, run_s, fuel }
}

pub const START: u8 = 0x07;
pub const STOP: u8 = 0x00;

impl KwpTest {
    /// Fires a coil: never with fuel left in the cylinders by an injector test.
    pub fn spark(&self) -> bool {
        matches!(self.lid, 0x02 | 0x03)
    }
}

/// The fuel-then-spark rule, as on the early IAW: after an injector test, a coil test needs the user's word that the
/// cylinders were cleared (cranked with the fuel pump fuse out).
pub fn spark_refusal(test: &KwpTest, fuel_in_cylinders: bool, cleared: bool) -> Option<String> {
    (test.spark() && fuel_in_cylinders && !cleared).then(|| {
        "an injector test put fuel into the cylinders: crank the engine with the fuel pump fuse out, then tick that the cylinders are cleared".to_string()
    })
}

/// Engine-speed reads that may fail in a row during a test before it is stopped: the engine-turned check is off.
pub const RPM_FAILURES: usize = 3;

impl KwpFamily {
    /// The outputs IAWDiag drives on this family. Left out on purpose: the Ducati service reset (0x20) and the
    /// self-learning reset (0x7E), which change what the ECU has stored rather than test an output.
    pub fn tests(self) -> Vec<KwpTest> {
        let mut v = vec![
            t(0x02, "Ignition, left coil", "the left coil clicking (a plug held to earth on its lead sparks)", 3.0, false),
            t(0x03, "Ignition, right coil", "the right coil clicking", 3.0, false),
        ];
        match self {
            KwpFamily::Iaw5x => {
                v.push(t(0x05, "Fuel pump", "the pump running (a hum under the tank)", 5.0, false));
                v.push(t(0x04, "Idle stepper (5AM, 5SM)", "the idle stepper buzzing", 3.0, false));
                v.push(t(0x08, "Injector 1", "injector 1 clicking", 1.0, true));
                v.push(t(0x09, "Injector 2", "injector 2 clicking", 1.0, true));
                v.push(t(0x0A, "Injector 3 (5AM)", "injector 3 clicking", 1.0, true));
                v.push(t(0x0B, "Injector 4 (5AM)", "injector 4 clicking", 1.0, true));
            }
            KwpFamily::Miu1 | KwpFamily::MiuG3 => {
                v.push(t(0x79, "Fuel pump", "the pump running (a hum under the tank)", 5.0, false));
                v.push(t(0x04, "Idle stepper", "the idle stepper buzzing", 3.0, false));
                v.push(t(0x06, "Rev counter", "the rev counter needle moving", 5.0, false));
                v.push(t(0x07, "Lambda heater, left", "the left probe's heater drawing current (it warms)", 5.0, false));
                v.push(t(0x0F, "Lambda heater, right", "the right probe's heater drawing current", 5.0, false));
                v.push(t(0x0C, "Headlight relay", "the headlight relay clicking", 3.0, false));
                v.push(t(0x11, "Warning lamp", "the warning lamp lit", 5.0, false));
                v.push(t(0x08, "Injector, left", "the left injector clicking", 1.0, true));
                v.push(t(0x09, "Injector, right", "the right injector clicking", 1.0, true));
            }
        }
        v
    }
}

/// 30 LID control: the ECU confirms with 70 LID.
pub fn io_control(link: &mut KwpLink, lid: u8, control: u8) -> Result<(), KwpError> {
    let reply = link.request(true, &[0x30, lid, control])?;
    if reply.first() == Some(&0x70) && reply.get(1) == Some(&lid) {
        Ok(())
    } else {
        Err(KwpError::Frame(format!("a reply {} to 30 {lid:02X} {control:02X}", hex(&reply))))
    }
}

/// Engine speed (local identifier 0x30 on every family here), for the engine-stopped interlock.
pub fn engine_rpm(link: &mut KwpLink) -> Result<f64, KwpError> {
    let reply = link.request(false, &[0x21, 0x30])?;
    match reply.as_slice() {
        [0x61, 0x30, hi, lo, ..] => Ok(f64::from(u16::from_be_bytes([*hi, *lo]))),
        _ => Err(KwpError::Frame(format!("a reply {} to the engine speed", hex(&reply)))),
    }
}

/// Fresh zero-rpm replies needed before a test.
pub const STOPPED_READS: usize = 3;

/// Why a test may not start now, if it may not.
pub fn test_refusal(link: &mut KwpLink) -> Option<String> {
    for _ in 0..STOPPED_READS {
        match engine_rpm(link) {
            Ok(r) if r > 0.0 => return Some(format!("the engine is turning ({r:.0} rpm): tests run with the engine stopped and the ignition on")),
            Ok(_) => {}
            Err(e) => return Some(format!("the engine speed could not be read ({e}), so the engine is not known to be stopped")),
        }
    }
    None
}

#[derive(Debug, Clone, PartialEq)]
pub enum KwpTestEnd {
    /// Ran its time and the ECU confirmed the stop.
    Completed,
    /// The user stopped it, and the ECU confirmed the stop.
    Stopped,
    /// The engine turned during the test; stopped.
    EngineTurned,
    Refused(String),
    /// The ECU refused to start it (a negative reply).
    Rejected(String),
    /// The stop was not confirmed: the user must switch the ignition off.
    StopUnconfirmed(String),
    /// The engine speed could not be read during the test, so it was stopped.
    NoRpm,
}

impl KwpTestEnd {
    pub fn words(&self, test: &KwpTest) -> String {
        match self {
            KwpTestEnd::Completed => format!("{} ran {:.0} s and the ECU confirmed the stop. Did you notice {}?", test.label, test.run_s, test.watch),
            KwpTestEnd::Stopped => format!("{} stopped; the ECU confirmed the stop.", test.label),
            KwpTestEnd::EngineTurned => format!("{} stopped: the engine turned.", test.label),
            KwpTestEnd::Refused(why) => format!("{} not started: {why}.", test.label),
            KwpTestEnd::Rejected(why) => format!("The ECU would not run {}: {why}.", test.label),
            KwpTestEnd::NoRpm => format!(
                "{} stopped early: the engine speed could not be read, so a turning engine would not have been seen.",
                test.label
            ),
            KwpTestEnd::StopUnconfirmed(why) => format!(
                "SWITCH THE IGNITION OFF NOW. The ECU did not confirm the stop of {} ({why}). With the tester quiet its session ends within 5 s and the output returns to the ECU's own program, but switching off makes sure.",
                test.label
            ),
        }
    }
}

/// Runs one test: the interlock, 30 LID 07, the run (reading the engine speed, which also keeps the session
/// open), then 30 LID 00. `stop` is polled; `progress` gets the seconds run.
pub fn run_test(link: &mut KwpLink, test: &KwpTest, stop: &dyn Fn() -> bool, progress: &mut dyn FnMut(f64)) -> KwpTestEnd {
    if let Some(why) = test_refusal(link) {
        return KwpTestEnd::Refused(why);
    }
    match io_control(link, test.lid, START) {
        Ok(()) => {}
        Err(KwpError::Negative { code, .. }) => return KwpTestEnd::Rejected(negative_text(code)),
        Err(e) => {
            // the start may have reached the ECU: stop it anyway
            return match io_control(link, test.lid, STOP) {
                Ok(()) => KwpTestEnd::Rejected(format!("no clear answer to the start ({e}); a stop was sent and confirmed")),
                Err(e2) => KwpTestEnd::StopUnconfirmed(format!("no clear answer to the start ({e}) or the stop ({e2})")),
            };
        }
    }
    let clock = link.clock().clone();
    let t0 = clock.now();
    let mut end = KwpTestEnd::Completed;
    let mut failures = 0;
    loop {
        let ran = clock.now() - t0;
        progress(ran.min(test.run_s));
        if ran >= test.run_s {
            break;
        }
        if stop() {
            end = KwpTestEnd::Stopped;
            break;
        }
        match engine_rpm(link) {
            Ok(r) if r > 0.0 => {
                end = KwpTestEnd::EngineTurned;
                break;
            }
            Ok(_) => failures = 0,
            Err(_) => {
                failures += 1;
                if failures >= RPM_FAILURES {
                    end = KwpTestEnd::NoRpm;
                    break;
                }
            }
        }
        clock.sleep(0.1);
    }
    if io_control(link, test.lid, STOP).is_ok() {
        return end;
    }
    clock.sleep(0.1);
    match io_control(link, test.lid, STOP) {
        Ok(()) => end,
        Err(e) => KwpTestEnd::StopUnconfirmed(e.to_string()),
    }
}

#[cfg(test)]
mod spark_tests {
    use super::*;

    #[test]
    fn a_coil_waits_for_cleared_cylinders_after_an_injector() {
        let tests = KwpFamily::Iaw5x.tests();
        let coil = tests.iter().find(|t| t.spark()).unwrap();
        let pump = tests.iter().find(|t| t.lid == 0x05).unwrap();
        assert!(spark_refusal(coil, false, false).is_none(), "no injector test: the coil runs");
        assert!(spark_refusal(coil, true, false).is_some(), "fuel in the cylinders: refused");
        assert!(spark_refusal(coil, true, true).is_none(), "cylinders cleared: it runs");
        assert!(spark_refusal(pump, true, false).is_none(), "only coils are held back");
        assert!(tests.iter().filter(|t| t.fuel).all(|t| !t.spark()));
    }
}
