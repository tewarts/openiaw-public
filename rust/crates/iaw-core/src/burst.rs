//! Decodes a logic-analyser capture of the ID burst on ECU pin 8 (through a divider or level shifter: the line
//! idles at the pull-up, 12 V). Ported from the former Python version's bench/burst_capture.py.
//!
//! Reads the CSV that PulseView (sigrok) and Saleae Logic export: a time column in seconds, then one or more
//! channel columns of 0/1. Rows may be every sample or only the transitions; comment lines (; or #) and a header
//! row are skipped. The bit time is measured from the capture itself, then the bytes are decoded as 8N1, LSB first.

use crate::idframe::{frame_problem, hex_bytes};

/// The early IAW bit-bangs its burst at 5000 baud.
pub const NOMINAL_BAUD: f64 = 5000.0;

#[derive(Debug, Clone)]
pub struct BurstCapture {
    pub bit_us: f64,
    pub data: Vec<u8>,
    pub framing_errors: usize,
    pub inverted: bool,
    pub notes: Vec<String>,
}

impl BurstCapture {
    pub fn baud(&self) -> f64 {
        1e6 / self.bit_us
    }

    /// The first six bytes from a 0x55, if any.
    pub fn frame(&self) -> Option<Vec<u8>> {
        let i = self.data.iter().position(|&b| b == 0x55)?;
        (self.data.len() >= i + 6).then(|| self.data[i..i + 6].to_vec())
    }

    pub fn summary(&self) -> String {
        let mut text = format!(
            "{:.0} baud ({:.1} µs per bit), {} bytes: {}",
            self.baud(),
            self.bit_us,
            self.data.len(),
            hex_bytes(&self.data)
        );
        if let Some(frame) = self.frame() {
            text += &match frame_problem(&frame) {
                None => format!("; ID frame {} passes the frame check", hex_bytes(&frame)),
                Some(p) => format!("; ID frame {} fails the frame check ({p})", hex_bytes(&frame)),
            };
        }
        if self.framing_errors > 0 {
            text += &format!("; {} framing error(s)", self.framing_errors);
        }
        text
    }
}

/// (time, level) at the start and at every change of level, from the CSV text; `channel` is the column (0 is time).
pub fn read_transitions(text: &str, channel: usize) -> Vec<(f64, u8)> {
    let mut out: Vec<(f64, u8)> = Vec::new();
    for line in text.lines() {
        let row: Vec<&str> = line.split(',').map(str::trim).collect();
        if row.is_empty() || row[0].starts_with(';') || row[0].starts_with('#') {
            continue;
        }
        let (Some(t), Some(level)) =
            (row[0].parse::<f64>().ok(), row.get(channel).and_then(|v| v.parse::<f64>().ok()))
        else {
            continue; // the header
        };
        if !t.is_finite() {
            continue; // "nan" and "inf" parse as numbers but are no time
        }
        let level = (level != 0.0) as u8;
        if out.last().is_none_or(|l| l.1 != level) {
            out.push((t, level));
        }
    }
    out
}

pub fn decode(transitions: &[(f64, u8)], nominal_baud: f64) -> Result<BurstCapture, String> {
    if transitions.len() < 3 {
        return Err("the capture has no activity on that channel".into());
    }
    let mut notes = Vec::new();
    let inverted = transitions[0].1 == 0;
    if inverted {
        notes.push("the line starts low: read as inverted (an inverting level shifter)".to_string());
    }
    let times: Vec<f64> = transitions.iter().map(|t| t.0).collect();
    let levels: Vec<u8> = transitions.iter().map(|t| t.1 ^ inverted as u8).collect();

    // the bit time: every run between edges is a whole number of bits; runs longer than 9 bits are idle gaps
    let nominal = 1.0 / nominal_baud;
    let mut per_bit: Vec<f64> = times
        .windows(2)
        .map(|w| w[1] - w[0])
        .filter(|&r| 0.5 * nominal < r && r < 9.5 * nominal)
        .map(|r| r / (r / nominal).round())
        .collect();
    per_bit.sort_by(f64::total_cmp);
    let bit = match per_bit.len() {
        0 => nominal,
        n if n % 2 == 1 => per_bit[n / 2],
        n => (per_bit[n / 2 - 1] + per_bit[n / 2]) / 2.0,
    };
    let level_at = |t: f64| -> u8 {
        let i = times.partition_point(|&x| x <= t);
        levels[i.saturating_sub(1)]
    };

    let mut data = Vec::new();
    let mut errors = 0;
    let mut i = 1;
    while i < times.len() {
        if levels[i] == 0 && levels[i - 1] == 1 {
            // a start bit
            let start = times[i];
            let mut byte = 0u8;
            for k in 0..8 {
                byte |= level_at(start + (1.5 + k as f64) * bit) << k;
            }
            if level_at(start + 9.5 * bit) != 1 {
                errors += 1;
            }
            data.push(byte);
            let end = start + 9.75 * bit; // on to after the middle of the stop bit
            let from = i;
            while i < times.len() && times[i] < end {
                i += 1;
            }
            if i == from {
                i += 1; // never decode the same start bit twice
            }
            continue;
        }
        i += 1;
    }
    Ok(BurstCapture { bit_us: bit * 1e6, data, framing_errors: errors, inverted, notes })
}

pub fn decode_file(path: &std::path::Path, channel: usize) -> Result<BurstCapture, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("could not read {}: {e}", path.display()))?;
    decode(&read_transitions(&String::from_utf8_lossy(&bytes), channel), NOMINAL_BAUD)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A burst as a logic analyser would export it, transitions only.
    fn capture(frame: &[u8], bit_s: f64, invert: bool) -> String {
        let mut rows = vec!["; test".to_string(), "Time [s],pin8".to_string()];
        let mut t = 0.0;
        let mut level = 1u8;
        let mut push = |t: f64, l: u8, rows: &mut Vec<String>| {
            if l != level || rows.len() == 2 {
                level = l;
                rows.push(format!("{t:.7},{}", l ^ invert as u8));
            }
        };
        push(0.0, 1, &mut rows);
        t += 0.002;
        for &b in frame {
            push(t, 0, &mut rows);
            for k in 0..8 {
                push(t + (k + 1) as f64 * bit_s, b >> k & 1, &mut rows);
            }
            push(t + 9.0 * bit_s, 1, &mut rows);
            t += 12.0 * bit_s;
        }
        rows.join("\n")
    }

    #[test]
    fn a_16v_burst_decodes_at_5000_baud_even_inverted() {
        let frame = [0x55, 0xB3, 0x80, 0xAD, 0x08, 0x3D];
        for invert in [false, true] {
            let cap = decode(&read_transitions(&capture(&frame, 0.0002, invert), 1), NOMINAL_BAUD).unwrap();
            assert_eq!(cap.frame().unwrap(), frame);
            assert!((cap.baud() - 5000.0).abs() < 1.0);
            assert_eq!(cap.framing_errors, 0);
            assert_eq!(cap.inverted, invert);
            assert!(cap.summary().contains("passes the frame check"), "{}", cap.summary());
        }
        assert!(decode(&[(0.0, 1)], NOMINAL_BAUD).is_err());
    }
}
