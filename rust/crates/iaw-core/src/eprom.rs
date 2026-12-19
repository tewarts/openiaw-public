//! The EPROM image inspector (a port of the former Python version's eprom/inspector.py): names the ECU from
//! its read table, shows the read table and the main maps with the axes read from the ROM itself. Everything it
//! reports is information about the file; it judges nothing.
//!
//! Map layouts are the ones checked against the decoded stock ROMs (Prograle Suite report, section 6 and the axis
//! corrections in section 7; research notes "16v map addresses"):
//!
//! - 16v (WH4W.08 90K-9B / 90M-9C, Evo 1): injection 16 x 16 at 0x3640, rpm axis 0x3600, MAP axis 0x3620;
//!   ignition 10 x 16 at 0x3860, rpm axis 0x3820, MAP axis 0x3840; rpm cuts at 0x3A6A
//! - 8v (WH4E.03 0A0-F6): injection 13 x 16 at 0x3A40, rpm 0x3A00, MAP 0x3A20; ignition 8 x 16 at 0x3C20,
//!   rpm 0x3BF0, MAP 0x3C10; rpm cuts at 0x3CB2 (the 8v ROM's rev limiter reads them with SUBD $FCB2 / $FCB4 at
//!   $CEEE, the same routine as the 16v's SUBD $FA6A / $FA6C at $D0DB)
//!
//! Axes are 16-bit words: rpm = 1,875,000 / raw, MAP = raw / 893 bar (16v) or raw / 1441 bar (8v). Ignition cells
//! are raw / 4 degrees, the same unit as the advance read 0x05. Injection cells are raw (unit not known).
//!
//! Cell order, traced in the 16v ROM (ecu16.asm): the injection lookup at $CD8B and the ignition lookup at $CF05
//! search each axis with $E978, which walks up the axis (rpm as the crank period, so 5990 rpm first) while counting
//! down from the entry count at $FA79-$FA7C, and $E9C6 reads the cells at that count. So the cells run against both
//! axes: row 0 is the highest MAP and column 0 the lowest rpm. The ECU interpolates in its own units (crank period
//! and raw MAP), and `locate` does the same.
//!
//! No checksum is checked. None is known for these ROMs (the P8 has an EPROM fault bit, 0x10 bit 2; on the early
//! IAW that bit is forced to 0, and whether either sums the ROM is a bench item).

use crate::families::{Families, Family, Variant};

pub const RPM_K: f64 = 1_875_000.0;
const STOCK_16V_MK1_FRAME: [u8; 6] = [0x55, 0xB3, 0x80, 0xAD, 0x08, 0x3D];
pub const SIZES: [usize; 4] = [8192, 16384, 32768, 65536];

/// The stock 90K-9B read table (command 0x01 first): the RAM address each command answers from.
pub const STOCK_16V_READ_TABLE: [u16; 24] = [
    0x00B5, 0x00B6, 0x004B, 0x004C, 0x004D, 0x00D7, 0x0049, 0x004A, 0x0048, 0x005F, 0x0055, 0x0054, 0x0093, 0x0094,
    0x00CE, 0x00CF, 0x00D8, 0x00A7, 0x00A8, 0x00AF, 0x1821, 0x1819, 0x182F, 0x1830,
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MapSpec {
    pub name: &'static str,
    pub cells: usize,
    pub rows: usize,
    pub cols: usize,
    pub rpm_axis: usize,
    pub map_axis: usize,
    pub map_div: f64,
    pub cell_div: f64,
    pub unit: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layout {
    pub name: &'static str,
    pub maps: [MapSpec; 2],
    pub rpm_cuts: Option<usize>,
}

pub const LAYOUTS: [Layout; 2] = [
    Layout {
        name: "16v",
        maps: [
            MapSpec { name: "Injection", cells: 0x3640, rows: 16, cols: 16, rpm_axis: 0x3600, map_axis: 0x3620, map_div: 893.0, cell_div: 1.0, unit: "raw" },
            MapSpec { name: "Ignition", cells: 0x3860, rows: 10, cols: 16, rpm_axis: 0x3820, map_axis: 0x3840, map_div: 893.0, cell_div: 4.0, unit: "deg BTDC" },
        ],
        rpm_cuts: Some(0x3A6A),
    },
    Layout {
        name: "8v",
        maps: [
            MapSpec { name: "Injection", cells: 0x3A40, rows: 13, cols: 16, rpm_axis: 0x3A00, map_axis: 0x3A20, map_div: 1441.0, cell_div: 1.0, unit: "raw" },
            MapSpec { name: "Ignition", cells: 0x3C20, rows: 8, cols: 16, rpm_axis: 0x3BF0, map_axis: 0x3C10, map_div: 1441.0, cell_div: 4.0, unit: "deg BTDC" },
        ],
        rpm_cuts: Some(0x3CB2),
    },
];

/// One map in display order: row 0 is the highest MAP, column 0 the lowest rpm.
#[derive(Debug, Clone)]
pub struct MapView {
    pub spec: MapSpec,
    /// per column
    pub rpm: Vec<u32>,
    /// per row
    pub map_bar: Vec<f64>,
    /// [row][col]
    pub raw: Vec<Vec<u8>>,
    /// per column: the axis words (crank period, falling as rpm rises)
    pub period_raw: Vec<u16>,
    /// per row: the axis words (falling down the rows)
    pub map_raw: Vec<u16>,
}

impl MapView {
    pub fn value(&self, row: usize, col: usize) -> f64 {
        f64::from(self.raw[row][col]) / self.spec.cell_div
    }

    /// The cell the engine is in: (row, col, row_frac, col_frac); the 2 x 2 block from (row, col) brackets it. The
    /// fractions are the weights of row + 1 and col + 1, linear in the ROM's units as the ECU interpolates.
    pub fn locate(&self, rpm: f64, map_mbar: f64) -> (usize, usize, f64, f64) {
        let period = if rpm > 0.0 { RPM_K / rpm } else { f64::INFINITY };
        let raw_map = map_mbar / 1000.0 * self.spec.map_div;
        let mut col = 0;
        let cols = self.period_raw.len().saturating_sub(1);
        for (i, &p) in self.period_raw.iter().enumerate().take(cols) {
            if period <= f64::from(p) {
                col = i;
            }
        }
        let mut row = 0;
        let rows = self.map_raw.len().saturating_sub(1);
        for (j, &m) in self.map_raw.iter().enumerate().take(rows) {
            if raw_map <= f64::from(m) {
                row = j;
            }
        }
        let frac = |v: f64, a: u16, b: u16| {
            let (a, b) = (f64::from(a), f64::from(b));
            if a == b { 0.0 } else { ((a - v) / (a - b)).clamp(0.0, 1.0) }
        };
        let cf = if self.rpm.len() > 1 { frac(period, self.period_raw[col], self.period_raw[col + 1]) } else { 0.0 };
        let rf = if self.map_bar.len() > 1 { frac(raw_map, self.map_raw[row], self.map_raw[row + 1]) } else { 0.0 };
        (row, col, rf, cf)
    }

    /// The raw cell value the ECU would use here: bilinear over the 2 x 2 block (the ECU uses 8-bit weights).
    pub fn value_at(&self, rpm: f64, map_mbar: f64) -> f64 {
        let (r, c, rf, cf) = self.locate(rpm, map_mbar);
        let (r2, c2) = ((r + 1).min(self.spec.rows - 1), (c + 1).min(self.spec.cols - 1));
        let cell = |r: usize, c: usize| f64::from(self.raw[r][c]);
        let top = cell(r, c) + (cell(r, c2) - cell(r, c)) * cf;
        let bottom = cell(r2, c) + (cell(r2, c2) - cell(r2, c)) * cf;
        top + (bottom - top) * rf
    }
}

/// One row of the read table: command, RAM address, the reads it serves, compared with stock.
#[derive(Debug, Clone, PartialEq)]
pub struct TableRow {
    pub cmd: u8,
    pub ptr: u16,
    pub reads: String,
    pub compared: String,
}

/// A variant whose read table is in the image where that variant keeps it.
pub struct Match<'a> {
    pub family: &'a Family,
    pub variant: &'a Variant,
    pub table: Vec<u16>,
}

fn is_ram(w: u16) -> bool {
    w < 0x0100 || (0x1800..0x1900).contains(&w)
}

fn monotonic(v: &[u16]) -> bool {
    v.iter().all(|&x| x > 0 && x < 0xFFFF)
        && (v.windows(2).all(|p| p[0] > p[1]) || v.windows(2).all(|p| p[0] < p[1]))
}

fn hex_addr(text: &str) -> Option<usize> {
    usize::from_str_radix(text.trim_start_matches("0x"), 16).ok()
}

/// A loaded EPROM image.
pub struct Image {
    pub bytes: Vec<u8>,
    pub name: String,
    /// "; the image repeats, read as one 16 KB copy", or empty
    pub size_note: String,
}

impl Image {
    pub fn from_bytes(mut data: Vec<u8>, name: &str) -> Result<Image, String> {
        if !SIZES.contains(&data.len()) {
            return Err(format!("Not an EPROM image size ({} bytes); expected 8, 16, 32 or 64 KB.", data.len()));
        }
        let size = data.len();
        // an image burned twice into a bigger chip: the offsets below are those of the single image
        while data.len() > 16384 && data[..data.len() / 2] == data[data.len() / 2..] {
            data = data[data.len() / 2..].to_vec();
        }
        let size_note =
            if data.len() != size { format!("; the image repeats, read as one {} KB copy", data.len() / 1024) } else { String::new() };
        Ok(Image { bytes: data, name: name.into(), size_note })
    }

    pub fn load(path: &std::path::Path) -> Result<Image, String> {
        // the size first: a multi-gigabyte file is refused before it is read
        let len = std::fs::metadata(path).map_err(|e| format!("Could not read {}: {e}", path.display()))?.len();
        if len > 1 << 20 {
            return Err(format!("{} is {} KB: not an EPROM image size", path.display(), len / 1024));
        }
        let data = std::fs::read(path).map_err(|e| format!("Could not read {}: {e}", path.display()))?;
        let name = path.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
        Image::from_bytes(data, &name)
    }

    fn word(&self, a: usize) -> u16 {
        u16::from(self.bytes[a]) << 8 | u16::from(self.bytes[a + 1])
    }

    fn axis(&self, addr: usize, n: usize) -> Vec<u16> {
        (0..n).map(|i| self.word(addr + 2 * i)).collect()
    }

    // ---- identification and the read table

    fn early_read_table(&self, v: &Variant, off: usize) -> Option<Vec<u16>> {
        let n = usize::from(v.max_read_cmd);
        if off + 2 * (n + 1) > self.bytes.len() {
            return None;
        }
        let words = self.axis(off, n + 1);
        (words[..n].iter().all(|&w| is_ram(w)) && !is_ram(words[n])).then(|| words[..n].to_vec())
    }

    fn p8_read_table(&self, v: &Variant, off: usize) -> Option<Vec<u16>> {
        if off + 2 * 0x40 > self.bytes.len() || self.bytes.len() != 32768 {
            return None;
        }
        let words = self.axis(off, 0x40);
        let frame: Vec<u8> = words[0x2F..0x35]
            .iter()
            .map(|&w| if w >= 0x8000 { self.bytes[usize::from(w) - 0x8000] } else { 0 })
            .collect();
        (frame == v.frame).then_some(words)
    }

    /// Every ROM-checked variant whose read table is found where that variant keeps it.
    pub fn matches<'a>(&self, families: &'a Families) -> Vec<Match<'a>> {
        let mut found = Vec::new();
        for fam in families.values() {
            for v in &fam.variants {
                let Some(off) = v.spec.rom_read_table.as_deref().and_then(hex_addr) else { continue };
                let table =
                    if fam.id == "iaw-p8-cd85" { self.p8_read_table(v, off) } else { self.early_read_table(v, off) };
                if let Some(table) = table {
                    found.push(Match { family: fam, variant: v, table });
                }
            }
        }
        found
    }

    /// The first matching variant's read table, with the reads each command serves and how it compares with stock.
    pub fn read_table(&self, families: &Families) -> Vec<TableRow> {
        let found = self.matches(families);
        let Some(m) = found.first() else { return Vec::new() };
        let stock = m.variant.frame == STOCK_16V_MK1_FRAME;
        m.table
            .iter()
            .enumerate()
            .map(|(idx, &ptr)| {
                let cmd = (idx + 1) as u8;
                let names: Vec<&str> =
                    m.family.data.reads.iter().filter(|(_, r)| r.cmds().contains(&cmd)).map(|(n, _)| n.as_str()).collect();
                let compared = match STOCK_16V_READ_TABLE.get(idx) {
                    Some(&std) if stock && ptr == std => "as stock 90K-9B".to_string(),
                    Some(&std) if stock => format!("differs (stock ${std:04X})"),
                    _ => String::new(),
                };
                TableRow { cmd, ptr, reads: if names.is_empty() { "-".into() } else { names.join(", ") }, compared }
            })
            .collect()
    }

    // ---- maps

    /// The first known layout whose axes all read as proper axes in this file.
    pub fn layout(&self) -> Option<&'static Layout> {
        if self.bytes.len() != 16384 {
            return None;
        }
        LAYOUTS.iter().find(|lay| {
            lay.maps.iter().all(|m| monotonic(&self.axis(m.rpm_axis, m.cols)) && monotonic(&self.axis(m.map_axis, m.rows)))
        })
    }

    pub fn maps(&self) -> Vec<MapView> {
        let Some(lay) = self.layout() else { return Vec::new() };
        lay.maps
            .iter()
            .map(|m| {
                let periods: Vec<u16> = self.axis(m.rpm_axis, m.cols).into_iter().rev().collect();
                let maps: Vec<u16> = self.axis(m.map_axis, m.rows).into_iter().rev().collect();
                MapView {
                    spec: *m,
                    rpm: periods.iter().map(|&w| (RPM_K / f64::from(w)).round() as u32).collect(),
                    map_bar: maps.iter().map(|&w| (f64::from(w) / m.map_div * 1000.0).round() / 1000.0).collect(),
                    raw: (0..m.rows).map(|r| self.bytes[m.cells + r * m.cols..m.cells + (r + 1) * m.cols].to_vec()).collect(),
                    period_raw: periods,
                    map_raw: maps,
                }
            })
            .collect()
    }

    pub fn map_view(&self, name: &str) -> Option<MapView> {
        self.maps().into_iter().find(|v| v.spec.name == name)
    }

    pub fn rpm_cuts(&self) -> Vec<u32> {
        let Some(addr) = self.layout().and_then(|l| l.rpm_cuts) else { return Vec::new() };
        self.axis(addr, 2).into_iter().filter(|&w| w != 0).map(|w| (RPM_K / f64::from(w)).round() as u32).collect()
    }

    // ---- the information panel

    pub fn findings(&self, families: &Families) -> Vec<String> {
        let mut lines = vec![format!("File: {}, {} KB{}.", self.name, self.bytes.len() / 1024, self.size_note)];
        let found = self.matches(families);
        if found.is_empty() {
            lines.push("No known read table found: this is not one of the ROM-checked ECUs (or a modified one).".into());
        } else {
            for m in &found {
                lines.push(format!(
                    "Read table at 0x{:04X} ({} commands) is where {} keeps it.",
                    m.variant.spec.rom_read_table.as_deref().and_then(hex_addr).unwrap_or(0),
                    m.table.len(),
                    m.variant.label
                ));
            }
            if found.len() > 1 {
                lines.push("Those ECUs keep the read table in the same place, so the file alone cannot tell them apart.".into());
            }
            if found[0].variant.frame == STOCK_16V_MK1_FRAME {
                let diff: Vec<String> = self
                    .read_table(families)
                    .iter()
                    .filter(|r| r.compared.starts_with("differs"))
                    .map(|r| format!("0x{:02X}", r.cmd))
                    .collect();
                lines.push(if diff.is_empty() {
                    "Read table entries are all as on the stock 90K-9B.".into()
                } else {
                    format!("{} read-table entries differ from the stock 90K-9B: {}.", diff.len(), diff.join(", "))
                });
            }
        }
        match self.layout() {
            None => lines.push("No known map layout in this file, so no maps are shown.".into()),
            Some(lay) => {
                for view in self.maps() {
                    let s = view.spec;
                    let vals: Vec<f64> = (0..s.rows).flat_map(|r| (0..s.cols).map(move |c| (r, c))).map(|(r, c)| view.value(r, c)).collect();
                    let lo = vals.iter().copied().fold(f64::INFINITY, f64::min);
                    let hi = vals.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                    lines.push(format!(
                        "{} map {} x {} at 0x{:04X} ({} layout): rpm {}-{} (axis 0x{:04X}), MAP {:.2}-{:.2} bar (axis 0x{:04X}), cells {}-{} {}.",
                        s.name,
                        s.rows,
                        s.cols,
                        s.cells,
                        lay.name,
                        view.rpm[0],
                        view.rpm[view.rpm.len() - 1],
                        s.rpm_axis,
                        view.map_bar[view.map_bar.len() - 1],
                        view.map_bar[0],
                        s.map_axis,
                        g(lo),
                        g(hi),
                        s.unit
                    ));
                }
                let cuts = self.rpm_cuts();
                if !cuts.is_empty() {
                    lines.push(format!(
                        "Injection rpm cuts (0x{:04X}): {} rpm.",
                        lay.rpm_cuts.unwrap_or(0),
                        cuts.iter().map(|c| c.to_string()).collect::<Vec<_>>().join(" and ")
                    ));
                }
                lines.push(if lay.name == "16v" {
                    "Cell order (row 0 = highest MAP, column 0 = lowest rpm) as traced in the 16v ROM's lookup.".into()
                } else {
                    "Cell order (row 0 = highest MAP, column 0 = lowest rpm) taken from the 16v ROM's lookup; not traced in this ROM's code.".into()
                });
            }
        }
        lines.push("No checksum is checked: none is known for these ROMs.".into());
        lines
    }
}

/// A number with no trailing zeros, as Python's `:g` writes small values.
fn g(x: f64) -> String {
    let s = format!("{x:.4}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::families::builtin_families;

    #[test]
    fn a_blank_image_shows_no_maps_and_no_ecu() {
        let fams = builtin_families().unwrap();
        let i = Image::from_bytes(vec![0xFF; 16384], "blank.bin").unwrap();
        assert!(i.maps().is_empty());
        assert!(i.matches(&fams).is_empty());
        let text = i.findings(&fams).join("\n");
        assert!(text.contains("No known map layout"));
        assert!(text.contains("No known read table"));
        for word in ["PASS", "WARN", "ALERT", "safe", "knock", "lean", "Checksum Verified"] {
            assert!(!text.contains(word), "findings judge nothing: {word}");
        }
    }

    #[test]
    fn a_wrong_size_is_refused() {
        assert!(Image::from_bytes(vec![0; 1000], "x").is_err());
    }
}
