//! The lead check (a port of the former Python version's adapter_test.py): is there an echo (a single-wire K-line lead) and
//! how long does the USB adapter take.
//!
//! It sends only 0x00, which every IAW ignores, at the IAW line speed with DTR and RTS off, so it is safe with the
//! lead plugged into a car: no byte with bit 7 set (an actuator test on a Fiat/Lancia ECU) is ever sent.

use crate::link::Port;
use std::time::{Duration, Instant};

pub const PROBE: u8 = 0x00;
pub const PROBES: usize = 8;
pub const LINE_BAUD: u32 = 7812;
pub const HIGH_LATENCY_MS: f64 = 12.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Pass,
    Info,
    Warn,
    Fail,
}

impl Level {
    pub fn tag(self) -> &'static str {
        match self {
            Level::Pass => "PASS",
            Level::Info => "INFO",
            Level::Warn => "WARN",
            Level::Fail => "FAIL",
        }
    }
}

pub type Line = (Level, String);

/// Runs the check on an open port. The port is left open; the caller closes it.
pub fn check(port: &mut dyn Port) -> Vec<Line> {
    if let Err(e) = port.set_baud(LINE_BAUD) {
        return vec![(Level::Fail, format!("The port refused {LINE_BAUD} baud: {e}"))];
    }
    let _ = port.purge();
    let mut times = Vec::new();
    let mut echoes = 0;
    for _ in 0..PROBES {
        // each probe on a quiet line, with time for a slow adapter: a late echo is not counted for the next probe
        let _ = port.purge();
        let t0 = Instant::now();
        if let Err(e) = port.write_bytes(&[PROBE]) {
            return vec![(Level::Fail, format!("Could not write to the port: {e}"))];
        }
        match port.read_byte(Duration::from_millis(300)) {
            Ok(Some(b)) if b == PROBE => {
                echoes += 1;
                times.push(t0.elapsed().as_secs_f64() * 1000.0);
            }
            Ok(_) => {}
            Err(e) => return vec![(Level::Fail, format!("Could not read from the port: {e}"))],
        }
    }
    report(echoes, &times)
}

/// The report for `echoes` of PROBES bytes echoed, taking `times` ms each.
pub fn report(echoes: usize, times: &[f64]) -> Vec<Line> {
    let mut out = Vec::new();
    if echoes == PROBES {
        let avg = times.iter().sum::<f64>() / times.len().max(1) as f64;
        let worst = times.iter().copied().fold(0.0, f64::max);
        out.push((Level::Pass, format!("Echo on all {PROBES} bytes: a single-wire K-line lead (the tool checks and skips the echo).")));
        if avg > HIGH_LATENCY_MS {
            out.push((
                Level::Warn,
                format!(
                    "Adapter round trip {avg:.1} ms average, {worst:.1} ms worst: set the FTDI latency timer to 1 ms (Device Manager, port settings, Advanced)."
                ),
            ));
        } else {
            out.push((Level::Pass, format!("Adapter round trip {avg:.1} ms average, {worst:.1} ms worst.")));
        }
    } else if echoes == 0 {
        out.push((
            Level::Info,
            "No echo: a two-wire lead (normal), or nothing on the line. With a single-wire K-line lead this means no 12 V at the adapter or the wrong port.".into(),
        ));
        out.push((Level::Info, "Latency cannot be measured without an echo; the session measures it from the ECU's replies.".into()));
    } else {
        out.push((Level::Warn, format!("Echo on only {echoes} of {PROBES} bytes: a loose connection or noise on the line.")));
    }
    out.push((Level::Info, format!("Sent {PROBES} x 0x{PROBE:02X} at {LINE_BAUD} baud (ignored by every IAW); no test byte was sent.")));
    out
}

/// The FTDI driver's latency timer for `port`, in ms, from the registry (read only), or None when it cannot be
/// read: not an FTDI lead, or Windows would not say.
pub fn ftdi_latency_ms(port: &str) -> Option<u32> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let reg = std::env::var_os("SystemRoot")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| "C:\\Windows".into())
            .join("System32")
            .join("reg.exe");
        let out = std::process::Command::new(reg)
            .args(["query", r"HKLM\SYSTEM\CurrentControlSet\Enum\FTDIBUS", "/s"])
            .creation_flags(0x0800_0000) // no console window
            .output()
            .ok()?;
        latency_from_reg(&String::from_utf8_lossy(&out.stdout), port)
    }
    #[cfg(not(windows))]
    {
        let _ = port;
        None
    }
}

/// The LatencyTimer value in the same registry key as PortName = `port`, in `reg query /s` output.
pub fn latency_from_reg(text: &str, port: &str) -> Option<u32> {
    let mut name: Option<String> = None;
    let mut latency: Option<u32> = None;
    let mut found = None;
    let mut close = |name: &Option<String>, latency: Option<u32>| {
        if name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(port)) && found.is_none() {
            found = latency;
        }
    };
    for line in text.lines() {
        if line.starts_with("HKEY_") {
            close(&name, latency);
            name = None;
            latency = None;
            continue;
        }
        let parts: Vec<&str> = line.split_whitespace().collect();
        match parts.as_slice() {
            ["PortName", "REG_SZ", v] => name = Some(v.to_string()),
            ["LatencyTimer", "REG_DWORD", v] => latency = u32::from_str_radix(v.trim_start_matches("0x"), 16).ok(),
            _ => {}
        }
    }
    close(&name, latency);
    found
}

/// Replies slower than this on average, with the engine stopped, mean the lead's latency timer is not 1 ms. An ECU
/// answers within about 5 ms with the engine stopped; with it running it answers later by itself (a real 16v: 17-29 ms
/// on a lead set to 1 ms), so the rule holds only while the engine is stopped.
pub const SLOW_LEAD_MS: f64 = 10.0;

/// Whether a session's lead is slow: enough exchanges to judge, the engine stopped, replies slower than SLOW_LEAD_MS.
pub fn slow_lead(mean_ms: Option<f64>, exchanges: u64, rpm: Option<f64>) -> bool {
    exchanges >= 50 && rpm.is_some_and(|r| r < 50.0) && mean_ms.is_some_and(|m| m > SLOW_LEAD_MS)
}

/// What to tell the user about a slow lead.
pub const SLOW_LEAD_TEXT: &str = "Slow lead: replies take more than 10 ms with the engine stopped, so its latency timer is not 1 ms. Every read takes about twice as long and engine-speed readings are missed. Set it to 1 ms: Device Manager > Ports (COM & LPT) > the lead > Properties > Port Settings > Advanced > Latency Timer, then reconnect.";

/// The check's lines about the chip behind the port and, for an FTDI lead, its latency timer.
pub fn chip_lines(chip: crate::link::Chip, latency_ms: Option<u32>) -> Vec<Line> {
    use crate::link::Chip;
    let mut out = Vec::new();
    match chip {
        Chip::Ftdi => {
            out.push((Level::Pass, "An FTDI USB lead: the kind the user guide asks for (exact 7812.5 and 5000 baud).".into()));
            match latency_ms {
                Some(1) => out.push((Level::Pass, "Its latency timer is 1 ms, as it should be.".into())),
                Some(ms) => out.push((
                    Level::Warn,
                    format!("Its latency timer is {ms} ms: set it to 1 ms (Device Manager > Ports > the lead > Properties > Port Settings > Advanced). At {ms} ms each read takes far longer and engine-speed readings are missed."),
                )),
                None => out.push((Level::Info, "Its latency timer could not be read: check it is 1 ms in Device Manager.".into())),
            }
        }
        Chip::OtherUsb(_) => out.push((
            Level::Warn,
            format!("A {}, not FTDI. It may work; the lead the user guide asks for is FTDI, whose speeds match the ECU's exactly.", chip.words()),
        )),
        Chip::Bluetooth => out.push((Level::Fail, "A Bluetooth port, not a lead: pick the lead's COM port.".into())),
        Chip::Other => out.push((Level::Warn, "Windows does not say this is a USB lead: is it the right port?".into())),
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;

    struct Fake {
        echo_every: usize,
        sent: Vec<u8>,
        pending: Option<u8>,
    }
    impl Port for Fake {
        fn set_baud(&mut self, _: u32) -> io::Result<()> {
            Ok(())
        }
        fn write_bytes(&mut self, data: &[u8]) -> io::Result<()> {
            self.sent.extend_from_slice(data);
            if self.echo_every > 0 && self.sent.len().is_multiple_of(self.echo_every) {
                self.pending = Some(data[0]);
            }
            Ok(())
        }
        fn read_byte(&mut self, _: Duration) -> io::Result<Option<u8>> {
            Ok(self.pending.take())
        }
        fn purge(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn sends_only_zero_bytes() {
        for every in [0, 1, 2] {
            let mut p = Fake { echo_every: every, sent: vec![], pending: None };
            let lines = check(&mut p);
            assert_eq!(p.sent, vec![0u8; PROBES], "only 0x00, never a byte with bit 7 set");
            let first = lines[0].0;
            match every {
                1 => assert_eq!(first, Level::Pass),
                0 => assert_eq!(first, Level::Info),
                _ => assert_eq!(first, Level::Warn),
            }
        }
    }

    #[test]
    fn slow_adapter_is_warned() {
        let lines = report(PROBES, &[16.0; PROBES]);
        assert_eq!(lines[1].0, Level::Warn);
        assert!(lines[1].1.contains("latency timer"));
        let lines = report(PROBES, &[2.0; PROBES]);
        assert_eq!(lines[1].0, Level::Pass);
    }

    #[test]
    fn latency_is_read_from_the_registry_listing() {
        let text = "\r\nHKEY_LOCAL_MACHINE\\SYSTEM\\CurrentControlSet\\Enum\\FTDIBUS\\VID_0403+PID_6001+A1\\0000\\Device Parameters\r\n    PortName    REG_SZ    COM3\r\n    LatencyTimer    REG_DWORD    0x10\r\n\r\nHKEY_LOCAL_MACHINE\\SYSTEM\\CurrentControlSet\\Enum\\FTDIBUS\\VID_0403+PID_6001+B2\\0000\\Device Parameters\r\n    LatencyTimer    REG_DWORD    0x1\r\n    PortName    REG_SZ    COM4\r\n";
        assert_eq!(latency_from_reg(text, "COM3"), Some(16));
        assert_eq!(latency_from_reg(text, "com4"), Some(1));
        assert_eq!(latency_from_reg(text, "COM5"), None);
    }

    #[test]
    fn chip_lines_say_what_to_do() {
        use crate::link::Chip;
        assert_eq!(chip_lines(Chip::Ftdi, Some(16))[1].0, Level::Warn);
        assert_eq!(chip_lines(Chip::Ftdi, Some(1))[1].0, Level::Pass);
        assert_eq!(chip_lines(Chip::OtherUsb(0x1A86), None)[0].0, Level::Warn);
        assert_eq!(chip_lines(Chip::Bluetooth, None)[0].0, Level::Fail);
    }

    #[test]
    fn a_slow_lead_is_judged_only_with_the_engine_stopped() {
        assert!(slow_lead(Some(16.0), 200, Some(0.0)));
        assert!(!slow_lead(Some(5.0), 200, Some(0.0)), "a lead set to 1 ms");
        assert!(!slow_lead(Some(22.0), 200, Some(1060.0)), "a running engine answers late by itself");
        assert!(!slow_lead(Some(16.0), 10, Some(0.0)), "too few exchanges to judge");
        assert!(!slow_lead(Some(16.0), 200, None), "no engine speed: cannot tell");
    }
}
