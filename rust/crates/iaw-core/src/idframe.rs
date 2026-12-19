//! The 6-byte ID frame an IAW ECU sends at key-on: 0x55 sync, two family bytes, two code bytes, a checksum.
//!
//! Rule (holds for every factory and tool-listed frame that is not a typo): bytes 2-6 carry odd parity in
//! bit 7 over bits 0-6, and the low 7 bits of byte 6 equal the sum of bytes 1-5 modulo 128.

/// `"55 B3 80 AD 08 3D"` or `"55B380AD083D"` -> bytes.
pub fn parse_frame(text: &str) -> Result<Vec<u8>, String> {
    let hex: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    if !hex.is_ascii() || !hex.len().is_multiple_of(2) {
        return Err(format!("{text:?} is not hex"));
    }
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).map_err(|_| format!("{text:?} is not hex")))
        .collect()
}

/// `None` if the frame is valid, else a short reason.
pub fn frame_problem(frame: &[u8]) -> Option<String> {
    if frame.len() != 6 {
        return Some(format!("length {}, expected 6", frame.len()));
    }
    if frame[0] != 0x55 {
        return Some(format!("sync byte 0x{:02X}, expected 0x55", frame[0]));
    }
    for (i, &b) in frame.iter().enumerate().skip(1) {
        if ((b & 0x7F).count_ones() + u32::from(b >> 7)) % 2 != 1 {
            return Some(format!("byte {} (0x{b:02X}) fails odd parity", i + 1));
        }
    }
    let expected = frame[..5].iter().map(|&b| u32::from(b)).sum::<u32>() as u8 & 0x7F;
    if frame[5] & 0x7F != expected {
        return Some(format!("checksum 0x{:02X}, expected 0x{expected:02X}", frame[5] & 0x7F));
    }
    None
}

/// Bytes 2-3 as `"B3 80"`.
pub fn family_code(frame: &[u8]) -> String {
    format!("{:02X} {:02X}", frame[1], frame[2])
}

/// `"55 B3 80 AD 08 3D"`.
pub fn hex_bytes(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_frames_pass() {
        for f in ["55 B3 80 AD 08 3D", "55 CD 85 08 13 C2", "55 B3 80 02 91 9B"] {
            assert_eq!(frame_problem(&parse_frame(f).unwrap()), None, "{f}");
        }
    }

    #[test]
    fn typo_frame_fails() {
        // the forzavx / LanciaTrek FAQ typo for the 8v Kat 8PI-SS
        assert!(frame_problem(&parse_frame("55 B3 80 20 1C 38").unwrap()).is_some());
        assert!(frame_problem(&parse_frame("55 B3 80 08 06 9E").unwrap()).is_some());
        assert!(frame_problem(&[0x55, 0xB3]).is_some());
    }

    #[test]
    fn family_code_and_hex() {
        let f = parse_frame("55B380AD083D").unwrap();
        assert_eq!(family_code(&f), "B3 80");
        assert_eq!(hex_bytes(&f), "55 B3 80 AD 08 3D");
    }
}
