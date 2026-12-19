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
}
