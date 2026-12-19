//! One request/reply exchange on the IAW diagnostic line, done the way the ECU and the factory tester do it.
//!
//! - The ECU answers a read with exactly one byte and never echoes it. A single-wire K-line lead (KKL) loops every
//!   byte the PC sends back to the PC; a two-wire lead does not. The link detects which at connect and, with an
//!   echoing lead, checks the echo before reading the reply.
//! - Timeouts are errors, never data values (0x00, 0xFE and 0xFF are all legitimate readings).
//! - Reads only: a byte with bit 7 set starts an actuator test on Fiat/Lancia IAW ECUs, so `exchange` refuses it.
//!   There is no way to send one in this milestone.
//! - DTR and RTS are held off and no break is ever sent: an early IAW that sees its line held low before the first
//!   byte switches to pulse-code mode and stops talking.

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// FTDI chips divide 3 MHz: 7812 requests divisor 384 = exactly 7812.5 baud, 5000 divisor 600 = exactly 5000.
pub const FACTORY_BAUD: u32 = 7812;
pub const FALLBACK_BAUD: u32 = 7680;
/// High/low/high windows per 16-bit read (the first costs three exchanges, each further one two).
pub const WORD_WINDOWS: usize = 6;

/// Time, so the link, session and simulator can run on a fake clock in tests.
pub trait Clock: Send + Sync {
    /// Seconds since some fixed point.
    fn now(&self) -> f64;
    fn sleep(&self, seconds: f64);
}

pub struct SystemClock(Instant);

impl SystemClock {
    pub fn shared() -> Arc<dyn Clock> {
        Arc::new(SystemClock(Instant::now()))
    }
}

impl Clock for SystemClock {
    fn now(&self) -> f64 {
        self.0.elapsed().as_secs_f64()
    }
    fn sleep(&self, seconds: f64) {
        if seconds > 0.0 {
            std::thread::sleep(Duration::from_secs_f64(seconds));
        }
    }
}

/// The line to the ECU: a serial port, a TCP bridge or the simulator.
pub trait Port: Send {
    fn set_baud(&mut self, baud: u32) -> io::Result<()>;
    fn write_bytes(&mut self, data: &[u8]) -> io::Result<()>;
    /// One byte, waiting at most `timeout`; `None` when nothing came.
    fn read_byte(&mut self, timeout: Duration) -> io::Result<Option<u8>>;
    /// Drops whatever has been received and not read.
    fn purge(&mut self) -> io::Result<()>;
    /// Holds the line low (a break) or lets it go. Only the KWP2000 driver uses it, for its wake-up: the early
    /// IAW protocol never sends a break (see the top of this file).
    fn set_break(&mut self, _on: bool) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "this line cannot hold the K-line low"))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum LinkError {
    /// No valid reply after all retries.
    #[error("{0}")]
    Timeout(String),
    /// A 16-bit read whose value kept changing between its byte reads. The ECU answered every byte, so this is a
    /// missed reading, not trouble on the line: it never counts toward the Lost state.
    #[error("{0}")]
    WordUnsettled(String),
    /// The port cannot be used as asked (for example a refused baud rate).
    #[error("{0}")]
    Port(String),
    #[error("0x{0:02X} is not a read command (bit 7 bytes start actuator tests)")]
    NotARead(u8),
}

impl LinkError {
    pub fn is_timeout(&self) -> bool {
        matches!(self, LinkError::Timeout(_))
    }
}

impl From<io::Error> for LinkError {
    fn from(e: io::Error) -> Self {
        LinkError::Port(e.to_string())
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct LinkStats {
    pub exchanges: u64,
    pub timeouts: u64,
    pub echo_errors: u64,
    pub word_reads: u64,
    pub word_retries: u64,
    pub word_resolved: u64,
    pub word_unsettled: u64,
}

pub struct Link {
    port: Box<dyn Port>,
    clock: Arc<dyn Clock>,
    pub reply_timeout: Duration,
    pub retries: u32,
    pub gap_s: f64,
    /// None until detect_echo has run
    pub echo: Option<bool>,
    pub baud: Option<f64>,
    pub stats: LinkStats,
    pub last_trouble_at: Option<f64>,
    latency_ms: VecDeque<f64>,
    /// exchanges in a row, with no echo expected, whose command came back followed by a second byte
    echo_hints: u8,
    /// exchanges in a row, with an echo expected, whose first byte was not the command
    echo_misses: u8,
}

/// Exchanges in a row that must look like a missed echo before the line is taken to echo.
const ECHO_HINTS: u8 = 2;
/// Missing echoes in a row before the echo is checked again (an adapter that stopped echoing, or a lead pulled out).
const ECHO_MISSES: u8 = 3;

impl Link {
    pub fn new(port: Box<dyn Port>, clock: Arc<dyn Clock>) -> Self {
        Link {
            port,
            clock,
            reply_timeout: Duration::from_millis(300),
            retries: 3,
            gap_s: 0.010,
            echo: None,
            baud: None,
            stats: LinkStats::default(),
            last_trouble_at: None,
            latency_ms: VecDeque::with_capacity(200),
            echo_hints: 0,
            echo_misses: 0,
        }
    }

    pub fn clock(&self) -> &Arc<dyn Clock> {
        &self.clock
    }

    /// Sets the line speed; 7812.5 is requested as 7812 (exact on FTDI). Returns the rate in use.
    pub fn set_baud(&mut self, baud: f64, fallback: Option<f64>) -> Result<f64, LinkError> {
        let wanted = baud as u32;
        match self.port.set_baud(wanted) {
            Ok(()) => {
                self.baud = Some(if wanted == FACTORY_BAUD { 7812.5 } else { f64::from(wanted) });
            }
            Err(e) => {
                let Some(fb) = fallback else {
                    return Err(LinkError::Port(format!("the adapter refused {baud} baud ({e})")));
                };
                self.port.set_baud(fb as u32)?;
                self.baud = Some(fb);
            }
        }
        Ok(self.baud.unwrap())
    }

    pub fn purge(&mut self) -> Result<(), LinkError> {
        Ok(self.port.purge()?)
    }

    /// Sends 0x00, which the ECU ignores, up to three times. An echoing (single K-line) lead returns it; a slow
    /// adapter is given the whole reply time, and two of three probes decide.
    pub fn detect_echo(&mut self) -> Result<bool, LinkError> {
        self.echo_hints = 0;
        self.echo_misses = 0;
        let mut yes = 0;
        for probe in 0..3 {
            self.purge()?;
            self.port.write_bytes(&[0x00])?;
            if self.port.read_byte(self.reply_timeout)? == Some(0x00) {
                yes += 1;
            }
            if yes >= 2 || probe + 1 - yes >= 2 {
                break;
            }
        }
        let echo = yes >= 2;
        self.echo = Some(echo);
        self.purge()?;
        Ok(echo)
    }

    /// The identified family's link timing (reply timeout, retries, gap after a reply).
    pub fn set_timing(&mut self, reply_timeout_ms: f64, retries: u32, gap_ms: f64) {
        if reply_timeout_ms.is_finite() && reply_timeout_ms > 0.0 {
            self.reply_timeout = Duration::from_secs_f64(reply_timeout_ms / 1000.0);
        }
        self.retries = retries.min(10);
        if gap_ms.is_finite() && gap_ms >= 0.0 {
            self.gap_s = gap_ms / 1000.0;
        }
    }

    /// Raw send, for the test runner only (actuator.rs): every other byte goes out through exchange().
    pub(crate) fn write_raw(&mut self, data: &[u8]) -> Result<(), LinkError> {
        Ok(self.port.write_bytes(data)?)
    }

    /// Raw receive with no request, used for the key-on ID burst.
    pub fn read_byte(&mut self, timeout: Duration) -> Result<Option<u8>, LinkError> {
        Ok(self.port.read_byte(timeout)?)
    }

    fn trouble(&mut self) {
        self.last_trouble_at = Some(self.clock.now());
    }

    /// One read command, one reply byte. `gap = false` skips the pause after the reply (read_word: the bytes of
    /// one value are read as close together as possible).
    pub fn exchange(&mut self, cmd: u8, gap: bool) -> Result<u8, LinkError> {
        if cmd == 0 || cmd >= 0x80 {
            return Err(LinkError::NotARead(cmd));
        }
        let Some(mut echo) = self.echo else {
            return Err(LinkError::Port("detect_echo() must run before the first exchange".into()));
        };
        for _ in 0..=self.retries {
            self.purge()?;
            let t0 = self.clock.now();
            self.port.write_bytes(&[cmd])?;
            if echo {
                if self.port.read_byte(self.reply_timeout)? != Some(cmd) {
                    self.stats.echo_errors += 1;
                    self.trouble();
                    self.echo_misses += 1;
                    if self.echo_misses >= ECHO_MISSES {
                        // the echo has stopped coming: probe the line again rather than fail every read
                        self.echo_misses = 0;
                        echo = self.detect_echo()?;
                    }
                    continue;
                }
                self.echo_misses = 0;
            }
            let Some(mut reply) = self.port.read_byte(self.reply_timeout)? else {
                self.stats.timeouts += 1;
                self.trouble();
                // a late reply must not be taken for the next command's: let it arrive, then the purge drops it
                let _ = self.port.read_byte(Duration::from_millis(100))?;
                continue;
            };
            if !echo && reply == cmd {
                // the command coming back may be an echo the probe missed: a second byte says so. One stray byte
                // is not enough to change how the line is read; two exchanges in a row are.
                if let Some(second) = self.port.read_byte(Duration::from_millis(100))? {
                    self.echo_hints += 1;
                    if self.echo_hints >= ECHO_HINTS {
                        self.echo_hints = 0;
                        self.echo = Some(true);
                    }
                    reply = second;
                } else {
                    self.echo_hints = 0;
                }
            } else if !echo {
                self.echo_hints = 0;
            }
            self.stats.exchanges += 1;
            if self.latency_ms.len() == 200 {
                self.latency_ms.pop_front();
            }
            self.latency_ms.push_back((self.clock.now() - t0) * 1000.0);
            if gap && self.gap_s > 0.0 {
                self.clock.sleep(self.gap_s);
            }
            return Ok(reply);
        }
        Err(LinkError::Timeout(format!("no reply to 0x{cmd:02X} after {} tries", self.retries + 1)))
    }

    /// 16-bit value, high byte first. The ECU does not latch the pair, and with the engine running it updates the
    /// rpm period every revolution or so. So the bytes are read with no pause between them, and the low byte is read
    /// between two high reads:
    ///
    /// - both high reads agree: the pair is exact;
    /// - they differ: the next window reuses the second high read, for up to WORD_WINDOWS windows;
    /// - still no agreement, but the last window's high reads differ by one: the value crossed a 256 boundary while
    ///   the low byte was read, and the low byte says which side it was on (a low byte under 0x80 sits just above
    ///   the boundary).
    pub fn read_word(&mut self, hi_cmd: u8, lo_cmd: u8) -> Result<u32, LinkError> {
        self.stats.word_reads += 1;
        let result = self.read_word_inner(hi_cmd, lo_cmd);
        if self.gap_s > 0.0 {
            self.clock.sleep(self.gap_s); // the usual pause after the reply, once per value
        }
        result
    }

    fn read_word_inner(&mut self, hi_cmd: u8, lo_cmd: u8) -> Result<u32, LinkError> {
        let mut hi = self.exchange(hi_cmd, false)?;
        let mut last = (0u8, 0u8, 0u8);
        for _ in 0..WORD_WINDOWS {
            let lo = self.exchange(lo_cmd, false)?;
            let hi2 = self.exchange(hi_cmd, false)?;
            if hi2 == hi {
                return Ok(u32::from(hi) << 8 | u32::from(lo));
            }
            self.stats.word_retries += 1;
            last = (hi, lo, hi2);
            hi = hi2;
        }
        let (hi1, lo, hi2) = last;
        if hi1.abs_diff(hi2) == 1 {
            self.stats.word_resolved += 1;
            let h = if lo < 0x80 { hi1.max(hi2) } else { hi1.min(hi2) };
            return Ok(u32::from(h) << 8 | u32::from(lo));
        }
        self.stats.word_unsettled += 1;
        Err(LinkError::WordUnsettled(format!(
            "0x{hi_cmd:02X}/0x{lo_cmd:02X} kept changing between reads (high byte 0x{hi1:02X} then 0x{hi2:02X})"
        )))
    }

    /// Idles the link (the scheduler's sample interval).
    pub fn wait(&self, seconds: f64) {
        self.clock.sleep(seconds);
    }

    /// Seconds since the last timeout or bad echo (None: none since the link opened).
    pub fn quiet_for_s(&self) -> Option<f64> {
        self.last_trouble_at.map(|t| self.clock.now() - t)
    }

    pub fn mean_latency_ms(&self) -> Option<f64> {
        if self.latency_ms.is_empty() {
            None
        } else {
            Some(self.latency_ms.iter().sum::<f64>() / self.latency_ms.len() as f64)
        }
    }
}

// ---- real lines ---------------------------------------------------------------------------------------------

/// A serial adapter (FTDI KKL lead or a two-wire interface), opened with DTR and RTS off.
pub struct SerialLine {
    port: Box<dyn serialport::SerialPort>,
}

impl SerialLine {
    pub fn open(name: &str) -> io::Result<Self> {
        let mut port = serialport::new(name, FACTORY_BAUD)
            .data_bits(serialport::DataBits::Eight)
            .parity(serialport::Parity::None)
            .stop_bits(serialport::StopBits::One)
            .flow_control(serialport::FlowControl::None)
            .timeout(Duration::from_millis(300))
            .open()?;
        // some leads power or key the line from DTR and RTS: both off at once
        port.write_data_terminal_ready(false)?;
        port.write_request_to_send(false)?;
        Ok(SerialLine { port })
    }

    /// The serial ports this computer has, for the Connect screen.
    pub fn available() -> Vec<String> {
        Self::scan().into_iter().map(|p| p.name).collect()
    }

    /// Every serial port, with what is behind it: FTDI leads first, then other USB adapters, then the rest.
    pub fn scan() -> Vec<PortInfo> {
        let mut found: Vec<PortInfo> = serialport::available_ports()
            .unwrap_or_default()
            .into_iter()
            .map(|p| match p.port_type {
                serialport::SerialPortType::UsbPort(u) => {
                    let product = u.product.clone().or(u.manufacturer.clone()).unwrap_or_default();
                    PortInfo { name: p.port_name, chip: Chip::from_vid(u.vid), product }
                }
                serialport::SerialPortType::BluetoothPort => PortInfo { name: p.port_name, chip: Chip::Bluetooth, product: String::new() },
                _ => PortInfo { name: p.port_name, chip: Chip::Other, product: String::new() },
            })
            .collect();
        found.sort_by_key(|p| (p.chip.rank(), port_number(&p.name), p.name.clone()));
        found
    }
}

/// What is behind a serial port, as Windows reports it.
#[derive(Debug, Clone, PartialEq)]
pub struct PortInfo {
    pub name: String,
    pub chip: Chip,
    /// the USB product name, where the adapter gives one
    pub product: String,
}

/// The USB-serial chip, from its USB vendor ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chip {
    /// 0x0403: the chip the lead in the user guide uses (the FT232R gives 7812.5 and 5000 baud exactly)
    Ftdi,
    /// 0x1A86 (CH340 and kin), 0x067B (Prolific PL2303), 0x10C4 (Silicon Labs CP210x), or another USB adapter
    OtherUsb(u16),
    Bluetooth,
    /// a built-in port, or one Windows says nothing about
    Other,
}

impl Chip {
    pub fn from_vid(vid: u16) -> Chip {
        if vid == 0x0403 { Chip::Ftdi } else { Chip::OtherUsb(vid) }
    }
    fn rank(self) -> u8 {
        match self {
            Chip::Ftdi => 0,
            Chip::OtherUsb(_) => 1,
            Chip::Other => 2,
            Chip::Bluetooth => 3,
        }
    }
    /// A few words for the port list.
    pub fn words(self) -> String {
        match self {
            Chip::Ftdi => "FTDI USB lead".into(),
            Chip::OtherUsb(0x1A86) => "CH340 USB adapter".into(),
            Chip::OtherUsb(0x067B) => "Prolific USB adapter".into(),
            Chip::OtherUsb(0x10C4) => "Silicon Labs USB adapter".into(),
            Chip::OtherUsb(v) => format!("USB adapter (vendor {v:04X})"),
            Chip::Bluetooth => "Bluetooth: not a lead".into(),
            Chip::Other => "built-in or unknown port".into(),
        }
    }
    /// Whether this is likely a diagnostic lead at all.
    pub fn is_usb(self) -> bool {
        matches!(self, Chip::Ftdi | Chip::OtherUsb(_))
    }
}

impl PortInfo {
    /// The port as the list shows it: "COM4 (FTDI USB lead)".
    pub fn label(&self) -> String {
        format!("{} ({})", self.name, self.chip.words())
    }
}

/// COM4 -> 4, for sorting COM10 after COM9.
fn port_number(name: &str) -> u32 {
    name.trim_start_matches(|c: char| !c.is_ascii_digit()).parse().unwrap_or(u32::MAX)
}

impl Port for SerialLine {
    fn set_baud(&mut self, baud: u32) -> io::Result<()> {
        self.port.set_baud_rate(baud).map_err(io::Error::from)
    }
    fn write_bytes(&mut self, data: &[u8]) -> io::Result<()> {
        self.port.write_all(data)?;
        self.port.flush()
    }
    fn read_byte(&mut self, timeout: Duration) -> io::Result<Option<u8>> {
        self.port.set_timeout(timeout).map_err(io::Error::from)?;
        let mut b = [0u8; 1];
        match self.port.read(&mut b) {
            Ok(1) => Ok(Some(b[0])),
            Ok(_) => Ok(None),
            Err(e) if e.kind() == io::ErrorKind::TimedOut => Ok(None),
            Err(e) => Err(e),
        }
    }
    fn purge(&mut self) -> io::Result<()> {
        self.port.clear(serialport::ClearBuffer::Input).map_err(io::Error::from)
    }
    fn set_break(&mut self, on: bool) -> io::Result<()> {
        if on { self.port.set_break() } else { self.port.clear_break() }.map_err(io::Error::from)
    }
}

/// The ROM simulator's TCP bridge, `iaw-bench rom-bridge` (`socket://host:port`): bytes as they are, the speed is not modelled.
pub struct TcpLine {
    stream: std::net::TcpStream,
}

impl TcpLine {
    pub fn open(address: &str) -> io::Result<Self> {
        let stream = std::net::TcpStream::connect(address)?;
        stream.set_nodelay(true)?;
        Ok(TcpLine { stream })
    }
}

impl Port for TcpLine {
    fn set_baud(&mut self, _baud: u32) -> io::Result<()> {
        Ok(())
    }
    fn write_bytes(&mut self, data: &[u8]) -> io::Result<()> {
        self.stream.write_all(data)
    }
    fn read_byte(&mut self, timeout: Duration) -> io::Result<Option<u8>> {
        self.stream.set_read_timeout(Some(timeout.max(Duration::from_millis(1))))?;
        let mut b = [0u8; 1];
        match self.stream.read(&mut b) {
            Ok(1) => Ok(Some(b[0])),
            Ok(_) => Err(io::Error::new(io::ErrorKind::ConnectionAborted, "the bridge closed the connection")),
            Err(e) if matches!(e.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock) => Ok(None),
            Err(e) => Err(e),
        }
    }
    fn purge(&mut self) -> io::Result<()> {
        self.stream.set_nonblocking(true)?;
        let mut buf = [0u8; 256];
        loop {
            match self.stream.read(&mut buf) {
                Ok(n) if n > 0 => continue,
                _ => break,
            }
        }
        self.stream.set_nonblocking(false)
    }
}

/// Opens a port by name: `socket://host:port` for the TCP bridge, anything else as a serial port.
pub fn open_port(name: &str) -> io::Result<Box<dyn Port>> {
    match name.strip_prefix("socket://") {
        Some(address) => Ok(Box::new(TcpLine::open(address)?)),
        None => Ok(Box::new(SerialLine::open(name)?)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// A fake clock: sleeping moves time on at once.
    pub struct FakeClock(Mutex<f64>);
    impl Clock for FakeClock {
        fn now(&self) -> f64 {
            *self.0.lock().unwrap()
        }
        fn sleep(&self, s: f64) {
            *self.0.lock().unwrap() += s.max(0.0);
        }
    }

    /// Replies from a script of register values; optionally echoes.
    struct Scripted {
        echo: bool,
        rx: VecDeque<u8>,
        answer: Box<dyn FnMut(u8) -> Option<u8> + Send>,
    }
    impl Port for Scripted {
        fn set_baud(&mut self, _b: u32) -> io::Result<()> {
            Ok(())
        }
        fn write_bytes(&mut self, data: &[u8]) -> io::Result<()> {
            for &b in data {
                if self.echo {
                    self.rx.push_back(b);
                }
                if b != 0
                    && let Some(r) = (self.answer)(b) {
                        self.rx.push_back(r);
                    }
            }
            Ok(())
        }
        fn read_byte(&mut self, _t: Duration) -> io::Result<Option<u8>> {
            Ok(self.rx.pop_front())
        }
        fn purge(&mut self) -> io::Result<()> {
            self.rx.clear();
            Ok(())
        }
    }

    fn link(echo: bool, answer: impl FnMut(u8) -> Option<u8> + Send + 'static) -> Link {
        let mut l = Link::new(
            Box::new(Scripted { echo, rx: VecDeque::new(), answer: Box::new(answer) }),
            Arc::new(FakeClock(Mutex::new(0.0))),
        );
        l.detect_echo().unwrap();
        l
    }

    #[test]
    fn echo_detected_and_skipped() {
        let mut l = link(true, |c| Some(c + 1));
        assert_eq!(l.echo, Some(true));
        assert_eq!(l.exchange(0x05, true).unwrap(), 0x06);
        let mut l = link(false, |c| Some(c + 1));
        assert_eq!(l.echo, Some(false));
        assert_eq!(l.exchange(0x05, true).unwrap(), 0x06);
    }

    #[test]
    fn test_bytes_are_refused() {
        let mut l = link(false, |_| Some(0));
        assert!(matches!(l.exchange(0x80, true), Err(LinkError::NotARead(0x80))));
        assert!(matches!(l.exchange(0xFF, true), Err(LinkError::NotARead(0xFF))));
        assert!(matches!(l.exchange(0x00, true), Err(LinkError::NotARead(0x00))));
    }

    #[test]
    fn timeout_after_retries() {
        let mut l = link(false, |_| None);
        assert!(l.exchange(0x05, true).unwrap_err().is_timeout());
        assert_eq!(l.stats.timeouts, 4);
    }

    #[test]
    fn word_settles_across_a_boundary() {
        // high byte alternates 0x12 / 0x13 every read: never agrees; low byte 0x05 says just above the boundary
        let mut n = 0u32;
        let mut l = link(false, move |c| {
            if c == 0x01 {
                n += 1;
                Some(if n % 2 == 1 { 0x12 } else { 0x13 })
            } else {
                Some(0x05)
            }
        });
        assert_eq!(l.read_word(0x01, 0x02).unwrap(), 0x1305);
        assert_eq!(l.stats.word_resolved, 1);
    }

    #[test]
    fn word_exact_when_high_reads_agree() {
        let mut l = link(false, |c| Some(if c == 0x01 { 0x75 } else { 0x30 }));
        assert_eq!(l.read_word(0x01, 0x02).unwrap(), 0x7530);
    }
}
