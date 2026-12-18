//! The EPROM inspector against the decoded stock ROMs (the former Python version's tests/test_eprom_inspector.py).
//! They run when MARELLI_ROM_DIR names the folder of decoded images; otherwise they pass without checking.

use iaw_core::eprom::Image;
use iaw_core::families::{Families, builtin_families};
use std::path::PathBuf;

fn rom_dir() -> Option<PathBuf> {
    std::env::var_os("MARELLI_ROM_DIR").map(PathBuf::from)
}

fn load(name: &str) -> Option<(Image, Families)> {
    let dir = rom_dir()?;
    Some((Image::load(&dir.join(name)).unwrap(), builtin_families().unwrap()))
}

#[test]
fn mk1_16v_variant_and_stock_read_table() {
    let Some((i, f)) = load("i16VMK1.bin") else { return };
    let labels: Vec<&str> = i.matches(&f).iter().map(|m| m.variant.label.as_str()).collect();
    assert_eq!(labels, ["Delta Integrale 16v, IAW 04W, WH4W.08 90K-9B"]);
    let rows = i.read_table(&f);
    assert_eq!(rows.len(), 24);
    assert!(rows.iter().all(|r| r.compared == "as stock 90K-9B"));
    assert_eq!((rows[4].cmd, rows[4].ptr, rows[4].reads.as_str()), (0x05, 0x4D, "advance"));
}

#[test]
fn axes_from_the_16v_rom() {
    let Some((i, _)) = load("i16VMK1.bin") else { return };
    let (inj, ign) = (i.map_view("Injection").unwrap(), i.map_view("Ignition").unwrap());
    assert_eq!((inj.rpm[0], inj.rpm[15]), (774, 5990));
    assert_eq!((inj.map_bar[0], inj.map_bar[15]), (1.982, 0.198));
    assert_eq!(ign.map_bar.len(), 10);
    assert_eq!((ign.rpm[0], ign.rpm[15], ign.map_bar[0]), (600, 5990, 2.101));
    assert_eq!(i.rpm_cuts(), [7296, 6996]);
}

#[test]
fn advance_is_raw_over_4() {
    let Some((i, _)) = load("i16VMK1.bin") else { return };
    let ign = i.map_view("Ignition").unwrap();
    assert_eq!(ign.value(0, 0), f64::from(i.bytes[0x3860]) / 4.0);
    let flat: Vec<f64> = (0..10).flat_map(|r| (0..16).map(move |c| (r, c))).map(|(r, c)| ign.value(r, c)).collect();
    assert_eq!(flat.iter().copied().fold(f64::INFINITY, f64::min), 5.0);
    assert_eq!(flat.iter().copied().fold(0.0, f64::max), 39.0);
}

#[test]
fn cells_follow_the_axes() {
    let Some((i, _)) = load("i16VMK1.bin") else { return };
    let (inj, ign) = (i.map_view("Injection").unwrap(), i.map_view("Ignition").unwrap());
    assert!((0..15).all(|r| inj.raw[r][5] > inj.raw[r + 1][5]));
    assert!(ign.raw[9][15] > ign.raw[9][0]);
}

#[test]
fn locate() {
    let Some((i, _)) = load("i16VMK1.bin") else { return };
    let ign = i.map_view("Ignition").unwrap();
    let (r, c, _, cf) = ign.locate(850.0, 350.0);
    assert_eq!((ign.rpm[c], ign.rpm[c + 1]), (700, 900));
    assert!(ign.map_bar[r] >= 0.35 && 0.35 > ign.map_bar[r + 1]);
    assert!((cf - 0.794).abs() < 0.0005, "linear in the crank period, as the ECU interpolates: {cf}");
    let (r, c, _, _) = ign.locate(9000.0, 3000.0);
    assert_eq!((r, c), (0, 14), "clamped to the last block");
}

/// A port of the 16v ROM's lookup ($E978 axis search, $E9C6 cell read; injection at $CD8B, ignition at $CF05)
/// gives the same value as the inspector everywhere on the map.
#[test]
fn cell_order_matches_the_roms_own_lookup() {
    let Some((i, _)) = load("i16VMK1.bin") else { return };
    let b = &i.bytes;
    let w = |a: usize| i64::from(b[a]) << 8 | i64::from(b[a + 1]);
    let axis_search = |value: i64, axis: usize, count: i64| -> (i64, i64) {
        if value <= w(axis) {
            return (0, count);
        }
        let (mut i, mut count) = (0usize, count);
        loop {
            count -= 1;
            if count < 0 {
                return (0, 0);
            }
            i += 1;
            if value > w(axis + 2 * i) {
                continue;
            }
            if value == w(axis + 2 * i) {
                return (0, count);
            }
            let (lo, hi) = (w(axis + 2 * i - 2), w(axis + 2 * i));
            return ((((value - lo) << 8) / (hi - lo)).min(255), count + 1);
        }
    };
    let rom_value = |cells: usize, rpm_axis: usize, map_axis: usize, rpm_count: usize, map_count: usize, rpm: f64, mbar: f64| {
        let (fm, cm) = axis_search((mbar / 1000.0 * 893.0).round() as i64, map_axis, i64::from(b[map_count]));
        let (fr, cr) = axis_search((1_875_000.0 / rpm).round() as i64, rpm_axis, i64::from(b[rpm_count]));
        let x = (cells as i64 - 0x11 + ((cm << 4) & 0xFF) + cr) as usize;
        let (fr, fm) = (fr as f64, fm as f64);
        let row1 = f64::from(b[x + 1]) + (f64::from(b[x]) - f64::from(b[x + 1])) * fr / 256.0;
        let row2 = f64::from(b[x + 0x11]) + (f64::from(b[x + 0x10]) - f64::from(b[x + 0x11])) * fr / 256.0;
        row2 + (row1 - row2) * fm / 256.0
    };
    for (name, cells, axes, counts) in
        [("Injection", 0x3640, (0x3600, 0x3620), (0x3A79, 0x3A7B)), ("Ignition", 0x3860, (0x3820, 0x3840), (0x3A7A, 0x3A7C))]
    {
        let view = i.map_view(name).unwrap();
        for rpm in (650..5990).step_by(173) {
            for mbar in (210..1980).step_by(97) {
                let (ours, rom) = (
                    view.value_at(f64::from(rpm), f64::from(mbar)),
                    rom_value(cells, axes.0, axes.1, counts.0, counts.1, f64::from(rpm), f64::from(mbar)),
                );
                assert!((ours - rom).abs() <= 1.5, "{name} at {rpm} rpm, {mbar} mbar: {ours} against the ROM's {rom}");
            }
        }
    }
}

#[test]
fn mk2_and_evo1_share_the_read_table_place() {
    for rom in ["i16VMK2.bin", "i16VEVO.bin"] {
        let Some((i, f)) = load(rom) else { return };
        assert_eq!(i.matches(&f).len(), 2, "{rom}");
        assert!(i.findings(&f).join("\n").contains("cannot tell them apart"));
        assert_eq!(i.read_table(&f)[0].compared, "", "no stock table on file to compare with");
        assert!(i.map_view("Ignition").is_some());
    }
}

#[test]
fn layout_8v() {
    let Some((i, _)) = load("i8V.bin") else { return };
    let (inj, ign) = (i.map_view("Injection").unwrap(), i.map_view("Ignition").unwrap());
    assert_eq!((inj.map_bar.len(), ign.map_bar.len()), (13, 8));
    assert_eq!((inj.rpm[0], inj.rpm[15]), (800, 5990));
    // the same two cuts as the 16v, the other way round (the 8v's rev limiter at $CEEE)
    assert_eq!(i.rpm_cuts(), [6996, 7296]);
}

#[test]
fn unknown_layouts_show_no_maps() {
    for rom in ["i8VKATMK1.bin", "i8VEVOKAT.bin", "i8VHF4WD.bin", "i16VEVOKATMK1.bin"] {
        let Some((i, f)) = load(rom) else { return };
        assert!(i.maps().is_empty(), "{rom}");
        assert_eq!(i.matches(&f).len(), 1, "{rom}: the read table still names the ECU");
    }
}

#[test]
fn p8_named_by_the_frame_its_read_table_points_at() {
    for (rom, label) in [("i16VEVOKATMK1.bin", "PTP-CF"), ("i16VEVOKATMK2.bin", "(late)")] {
        let Some((i, f)) = load(rom) else { return };
        let m = i.matches(&f);
        assert_eq!(m.len(), 1);
        assert!(m[0].variant.label.contains(label));
        assert_eq!(m[0].table.len(), 0x40);
    }
}

#[test]
fn doubled_image() {
    let Some(dir) = rom_dir() else { return };
    let data = std::fs::read(dir.join("i16VMK1.bin")).unwrap();
    let i = Image::from_bytes([data.clone(), data].concat(), "doubled.bin").unwrap();
    assert_eq!(i.bytes.len(), 16384);
    let f = builtin_families().unwrap();
    assert_eq!(i.matches(&f).len(), 1);
    assert!(i.findings(&f)[0].contains("repeats"));
}
