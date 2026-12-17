//! The ROM simulator: a real early-IAW EPROM image running on an MC6801U4 emulator, behind the same `Port` the
//! program talks to a car through. Ported from the former Python version's sim/cpu6801.py, sim/mc6801u4.py,
//! sim/serial_line.py, sim/iaw_early.py, sim/rom_port.py and sim/rom_session.py.
//!
//! The emulator models the early IAW (MC6803U4, 16 KB EPROM); the P8 (68HC11, 32 KB) is not emulated. ROMs stay
//! out of the repository: the tests find them through MARELLI_ROM_DIR.

pub mod chip;
pub mod cpu;
pub mod ecu;
pub mod line;
pub mod port;

pub use ecu::{E_CLOCK_HZ, EarlyIawEcu, sensor_edges};
pub use port::{RomClock, RomPort, RomShared, RomState, keep_running};

use iaw_core::eprom::Image;
use iaw_core::families::Families;

pub const EMULATED_FAMILY: &str = "iaw-early-b380";
/// The ROMs seen to send their own ID burst on the emulator (16v Mk1, Mk2, Evo 1; 8v Kat 8JD-SJ and Evo 8v Kat
/// 8PP-SU). The non-cat 8v and HF 4WD images send none yet, so they are not offered.
pub const EMULATED_FRAMES: [[u8; 6]; 5] = [
    [0x55, 0xB3, 0x80, 0xAD, 0x08, 0x3D],
    [0x55, 0xB3, 0x80, 0x23, 0x89, 0x34],
    [0x55, 0xB3, 0x80, 0x02, 0x91, 0x9B],
    [0x55, 0xB3, 0x80, 0xAE, 0x08, 0x3E],
    [0x55, 0xB3, 0x80, 0x04, 0x91, 0x9D],
];
/// Key on, engine off, as in the ROM tests: coolant (about 74 degC) and battery (12.5 V); the rest stay at 0x80.
pub const KOEO_ADC: [(usize, u8); 2] = [(0, 52), (4, 200)];
/// The 16v ROM's ADC channels and the read that reports each.
pub const ADC_CHANNELS: [(usize, &str, &str); 7] = [
    (0, "Coolant", "coolant_temp"),
    (2, "MAP", "map"),
    (3, "Air", "air_temp"),
    (4, "Battery", "battery"),
    (5, "Throttle", "throttle"),
    (8, "MAP 3 bar", "map_3bar"),
    (10, "CO trimmer", "co_trim"),
];

/// Which ECU an image is, if the emulator can run it: (the ID frame it will send, a sentence saying which ECU it
/// is), or why it cannot be simulated.
pub fn check_rom(bytes: &[u8], families: &Families) -> Result<(Vec<u8>, String), String> {
    let image = Image::from_bytes(bytes.to_vec(), "")?;
    let found = image.matches(families);
    let early: Vec<_> = found.iter().filter(|m| m.family.id == EMULATED_FAMILY).collect();
    if early.is_empty() {
        return Err(match found.first() {
            Some(m) => format!("{}: the emulator runs the early IAW (MC6803U4) only; this ECU is not emulated.", m.variant.label),
            None => "Not a ROM-checked early IAW image (no known read table), so it cannot be simulated.".into(),
        });
    }
    if image.bytes.len() != 0x4000 {
        return Err("The emulator runs 16 KB early-IAW images.".into());
    }
    let running: Vec<_> = early.iter().filter(|m| EMULATED_FRAMES.iter().any(|f| f[..] == m.variant.frame[..])).collect();
    let Some(first) = running.first() else {
        return Err(format!("{}: this ROM does not yet start on the emulator (no ID burst), so it cannot be simulated.", early[0].variant.label));
    };
    let alike: Vec<&str> = running.iter().map(|m| m.variant.label.as_str()).collect();
    Ok((first.variant.frame.clone(), format!("Simulated ECU: {}. It sends its own ID frame at key-on.", alike.join(" / "))))
}

/// A ROM image from MARELLI_ROM_DIR, for the tests.
pub fn test_rom(name: &str) -> Option<Vec<u8>> {
    let dir = std::env::var_os("MARELLI_ROM_DIR")?;
    let path = std::path::Path::new(&dir).join(name);
    // with the folder named, a missing image is a failure, not a silent skip
    Some(std::fs::read(&path).unwrap_or_else(|e| panic!("MARELLI_ROM_DIR is set but {} cannot be read: {e}", path.display())))
}
