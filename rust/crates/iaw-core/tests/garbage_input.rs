//! Garbage in, no panic out: random and hostile input into everything that reads what a user or a lead hands it
//! (the wideband decoders, wideband logs, raw captures, recordings, VINs and the registry text the lead check reads).
//! Each must return an answer or an error, never panic or hang.

use iaw_core::capread;
use iaw_core::families::builtin_families;
use iaw_core::leadcheck::latency_from_reg;
use iaw_core::logfile::read_log;
use iaw_core::vin;
use iaw_core::wideband::{self, Decoder, Kind};

/// A small fixed random sequence (xorshift), so a failure repeats.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn byte(&mut self) -> u8 {
        self.next() as u8
    }
    fn bytes(&mut self, n: usize) -> Vec<u8> {
        (0..n).map(|_| self.byte()).collect()
    }
    /// text from a small alphabet that the readers care about, so it gets past their first checks
    fn text(&mut self, n: usize, alphabet: &[u8]) -> String {
        (0..n).map(|_| alphabet[(self.next() % alphabet.len() as u64) as usize] as char).collect()
    }
}

#[test]
fn wideband_decoders_take_random_bytes() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    for kind in Kind::ALL {
        let mut d = Decoder::new(kind);
        let mut got = 0usize;
        for round in 0..2000 {
            let n = (rng.next() % 300) as usize;
            let mut chunk = rng.bytes(n);
            // now and then a real packet in the noise
            if round % 7 == 0 {
                match kind {
                    Kind::Innovate => chunk.extend(wideband::innovate_packet(0, wideband::innovate_word(0.9), 147)),
                    Kind::Plx => chunk.extend(wideband::plx_frame(0.9)),
                    Kind::Aem => chunk.extend(b"\r\n12.9\r\n"),
                    Kind::Zeitronix => chunk.extend([0, 1, 2, 129]),
                }
            }
            for s in d.feed(&chunk) {
                got += 1;
                if let Some(l) = s.lambda {
                    assert!((0.4..=8.5).contains(&l), "{kind:?}: lambda {l} out of range");
                }
            }
        }
        assert!(got > 0, "{kind:?}: no reading came through the noise");
    }
}

#[test]
fn wideband_decoders_take_hostile_streams() {
    for kind in Kind::ALL {
        let mut d = Decoder::new(kind);
        // all 0xFF, all 0x00, every header byte and no end, one endless line
        d.feed(&[0xFF; 10_000]);
        d.feed(&[0x00; 10_000]);
        d.feed(&[0xB3, 0xFF].repeat(3000));
        d.feed(&[0x80; 5000]);
        d.feed(&b"9".repeat(100_000));
        // and it still reads afterwards
        let packet = match kind {
            Kind::Innovate => wideband::innovate_packet(0, wideband::innovate_word(1.0), 147),
            Kind::Plx => wideband::plx_frame(1.0),
            Kind::Aem => b"\r\n14.7\r\n".to_vec(),
            Kind::Zeitronix => vec![9, 0, 1, 2, 147],
        };
        let mut readings = d.feed(&packet);
        readings.extend(d.feed(&packet));
        assert!(!readings.is_empty(), "{kind:?}: did not recover");
    }
}

#[test]
fn wideband_logs_take_garbage() {
    let mut rng = Rng(42);
    let alphabet = b"RPMAFRmapLambdakPaBoostpsi0123456789.,;\"\n\r -";
    for _ in 0..3000 {
        let n = (rng.next() % 400) as usize;
        let _ = wideband::read_csv_log(&rng.text(n, alphabet));
    }
    for hostile in [
        "",
        "\u{feff}",
        "RPM,MAP,AFR",
        "RPM,MAP,AFR\n,,,\n",
        "RPM,MAP,AFR\nNaN,inf,-inf\n1e308,1e308,1e308\n",
        "\"RPM,MAP,AFR\n1,2,3",
        "# only comments\n# here",
        "RPM;Boost;Lambda\n3000;9999999;0,9\n",
    ] {
        if let Ok(got) = wideband::read_csv_log(hostile) {
            for p in got.points {
                assert!(p.rpm.is_finite() && p.mbar.is_finite() && p.afr.is_finite(), "{hostile:?}: {p:?}");
            }
        }
    }
    let _ = wideband::read_csv_log(&format!("RPM,MAP,AFR\n{}", "3000,1000,14.7\n".repeat(50_000)));
}

#[test]
fn capture_reader_takes_garbage() {
    let families = builtin_families().unwrap();
    let mut rng = Rng(7);
    let alphabet = b"0123456789ABCDEF ,#:\nsentrecvbreakpurgebaudevent=format1";
    let header = "# OpenIAW raw capture, format 1\n# port: COM2\n# protocol: IAW\ntime_ms,event,data\n";
    for _ in 0..2000 {
        let n = (rng.next() % 600) as usize;
        let body = rng.text(n, alphabet);
        let _ = capread::read(&body, Some(&families));
        let _ = capread::read(&format!("{header}{body}"), Some(&families));
        let _ = capread::read(&format!("{header}{body}"), None);
    }
    for hostile in [
        "",
        header,
        &format!("{header}0,sent,\n0,recv,ZZ\n-5,sent,00\n99999999999999999999,recv,FF\n"),
        &format!("{header}{}", "1,recv,55 B3 80 AD 08 3D\n".repeat(20_000)),
        &format!("{header}1,sent,{}\n", "00 ".repeat(100_000)),
    ] {
        let _ = capread::read(hostile, Some(&families));
    }
}

#[test]
fn recordings_take_garbage() {
    let mut rng = Rng(99);
    let alphabet = b"0123456789.,-\"\n\r#: abcdefgtime_sstateeventfaults";
    for _ in 0..2000 {
        let n = (rng.next() % 500) as usize;
        let text = format!("# marelli_iaw v5 log\n# started: x\ntime_s,state,event,faults,rpm,rpm_raw,rpm_t\n{}", rng.text(n, alphabet));
        let _ = read_log(std::io::Cursor::new(text));
    }
}

#[test]
fn vins_and_registry_text_take_garbage() {
    let mut rng = Rng(5);
    for _ in 0..3000 {
        let n = (rng.next() % 40) as usize;
        let s = String::from_utf8_lossy(&rng.bytes(n)).to_string();
        let _ = vin::decode(&s);
        let _ = vin::find_in(&s);
        let _ = latency_from_reg(&s, "COM3");
    }
    let _ = vin::decode("ZLA831AB000🚗🚗🚗🚗🚗🚗");
    let _ = latency_from_reg("    LatencyTimer    REG_DWORD    0xFFFFFFFFFFFF\n    PortName    REG_SZ    COM3", "COM3");
}
