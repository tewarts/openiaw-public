//! Raw capture: every byte sent and received on a line, with its time, written to a text file. It is for testers
//! on cars whose replies OpenIAW cannot yet read (the F40's ID frame, a KWP2000 ECU that will not identify), so
//! the bytes on the wire can be studied later.
//!
//! The file is plain text, one line an event:
//!
//! ```text
//! # OpenIAW raw capture, format 1
//! # port COM4
//! time_ms,event,data
//! 0.000,baud,5000
//! 2513.204,rx,55
//! 2515.311,rx,B3
//! 2517.402,rx,80
//! 2600.050,tx,01
//! 2601.902,rx,01
//! ```
//!
//! `time_ms` counts from when the capture started. Events: `tx` (bytes written), `rx` (one byte read, one line a
//! byte), `baud`, `purge`, `break_on`, `break_off`, `note`. The capture never changes what goes on the line,
//! and a write error to the file only stops the capture.

use crate::link::Port;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::Path;
use std::time::{Duration, Instant};

pub struct CapturePort {
    inner: Box<dyn Port>,
    out: Option<BufWriter<File>>,
    start: Instant,
    last_flush: Instant,
}

impl CapturePort {
    /// Wraps `inner`, writing to a new file at `path`. `port_name` and `header` go in the file's first lines.
    /// If the file cannot be made, the port comes back unwrapped with the error.
    pub fn new(inner: Box<dyn Port>, path: &Path, port_name: &str, header: &[String]) -> Result<Self, (io::Error, Box<dyn Port>)> {
        match open(path, port_name, header) {
            Ok(out) => {
                let now = Instant::now();
                Ok(CapturePort { inner, out: Some(out), start: now, last_flush: now })
            }
            Err(e) => Err((e, inner)),
        }
    }

    fn log(&mut self, event: &str, data: &str) {
        let Some(out) = self.out.as_mut() else { return };
        let t = self.start.elapsed().as_secs_f64() * 1000.0;
        let ok = writeln!(out, "{t:.3},{event},{data}").is_ok()
            && (self.last_flush.elapsed() < Duration::from_millis(500) || out.flush().is_ok());
        if self.last_flush.elapsed() >= Duration::from_millis(500) {
            self.last_flush = Instant::now();
        }
        if !ok {
            self.out = None;
        }
    }

    /// A line of the program's own, to mark a step (for example "listening for the ID burst").
    pub fn note(&mut self, text: &str) {
        self.log("note", &text.replace([',', '\r', '\n'], " "));
    }
}

fn open(path: &Path, port_name: &str, header: &[String]) -> io::Result<BufWriter<File>> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let file = std::fs::OpenOptions::new().write(true).create_new(true).open(path)?;
    let mut out = BufWriter::new(file);
    writeln!(out, "# OpenIAW raw capture, format 1")?;
    writeln!(out, "# port {port_name}")?;
    for h in header {
        writeln!(out, "# {}", h.replace(['\r', '\n'], " "))?;
    }
    writeln!(out, "time_ms,event,data")?;
    out.flush()?;
    Ok(out)
}

fn hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(" ")
}

impl Port for CapturePort {
    fn set_baud(&mut self, baud: u32) -> io::Result<()> {
        let r = self.inner.set_baud(baud);
        self.log("baud", &if r.is_ok() { baud.to_string() } else { format!("{baud} refused") });
        r
    }
    fn write_bytes(&mut self, data: &[u8]) -> io::Result<()> {
        self.log("tx", &hex(data));
        self.inner.write_bytes(data)
    }
    fn read_byte(&mut self, timeout: Duration) -> io::Result<Option<u8>> {
        let r = self.inner.read_byte(timeout);
        if let Ok(Some(b)) = r {
            self.log("rx", &hex(&[b]));
        }
        r
    }
    fn purge(&mut self) -> io::Result<()> {
        self.log("purge", "");
        self.inner.purge()
    }
    fn set_break(&mut self, on: bool) -> io::Result<()> {
        self.log(if on { "break_on" } else { "break_off" }, "");
        self.inner.set_break(on)
    }
}

impl Drop for CapturePort {
    fn drop(&mut self) {
        self.log("note", "capture ends");
        if let Some(out) = self.out.as_mut() {
            let _ = out.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    struct Echo(VecDeque<u8>);
    impl Port for Echo {
        fn set_baud(&mut self, _: u32) -> io::Result<()> {
            Ok(())
        }
        fn write_bytes(&mut self, d: &[u8]) -> io::Result<()> {
            self.0.extend(d);
            Ok(())
        }
        fn read_byte(&mut self, _: Duration) -> io::Result<Option<u8>> {
            Ok(self.0.pop_front())
        }
        fn purge(&mut self) -> io::Result<()> {
            self.0.clear();
            Ok(())
        }
    }

    #[test]
    fn every_byte_both_ways_is_written() {
        let dir = std::env::temp_dir().join(format!("openiaw-capture-{}", std::process::id()));
        let path = dir.join("c.txt");
        let _ = std::fs::remove_file(&path);
        {
            let Ok(mut p) = CapturePort::new(Box::new(Echo(VecDeque::new())), &path, "TEST", &["family x".into()]) else {
                panic!("capture file")
            };
            p.set_baud(5000).unwrap();
            p.write_bytes(&[0x01, 0xAB]).unwrap();
            assert_eq!(p.read_byte(Duration::ZERO).unwrap(), Some(0x01));
            assert_eq!(p.read_byte(Duration::ZERO).unwrap(), Some(0xAB));
            assert_eq!(p.read_byte(Duration::ZERO).unwrap(), None);
            p.note("a, step");
        }
        let text = std::fs::read_to_string(&path).unwrap();
        let events: Vec<String> = text.lines().filter(|l| !l.starts_with('#')).skip(1).map(|l| l.splitn(2, ',').nth(1).unwrap().to_string()).collect();
        assert_eq!(events, ["baud,5000", "tx,01 AB", "rx,01", "rx,AB", "note,a  step", "note,capture ends"]);
        assert!(text.starts_with("# OpenIAW raw capture, format 1\n# port TEST\n# family x\ntime_ms,event,data\n"));
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
    }
}
