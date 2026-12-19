//! The family definition files: they load, every ID frame is valid, every scaling reproduces the factory tester's
//! golden vectors (tests/golden, from the factory tester cartridges), and identification never guesses.

use iaw_core::families::{builtin_families, identify, load_family, load_tables, BUILTIN_TABLES};
use iaw_core::idframe::{frame_problem, parse_frame};
use std::path::PathBuf;

fn golden_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden")
}

/// (raw, factory value, scale) for "fixture/channel".
fn golden_rows(reference: &str) -> Vec<(u32, f64, f64)> {
    let (fixture, channel) = reference.split_once('/').unwrap();
    let text = std::fs::read_to_string(golden_dir().join(format!("{fixture}.csv"))).unwrap();
    let mut lines = text.lines();
    let head: Vec<&str> = lines.next().unwrap().split(',').collect();
    let col = |n: &str| head.iter().position(|h| *h == n).unwrap();
    let (c, r, v, s) = (col("channel"), col("raw"), col("value"), col("scale"));
    lines
        .map(|l| l.split(',').collect::<Vec<_>>())
        .filter(|f| f[c] == channel)
        .map(|f| (f[r].parse().unwrap(), f[v].parse().unwrap(), f[s].parse().unwrap()))
        .collect()
}

#[test]
fn both_families_load() {
    let f = builtin_families().unwrap();
    assert_eq!(f.keys().cloned().collect::<Vec<_>>(), ["iaw-early-b380", "iaw-p8-cd85"]);
}

#[test]
fn scalings_reproduce_factory_golden_vectors() {
    let families = builtin_families().unwrap();
    let mut checked = 0;
    for fam in families.values() {
        for (name, read) in &fam.data.reads {
            let Some(golden) = &read.golden else { continue };
            let rows = golden_rows(golden);
            assert!(!rows.is_empty(), "{}/{name}: no rows for {golden}", fam.id);
            for (raw, factory, scale) in rows {
                if read.bits == 16 && raw > 0x7FFF {
                    continue; // the cartridge routines treat these as signed
                }
                if name == "rpm" && factory == 0.0 {
                    continue; // blanked by the cartridge above its display range
                }
                let ours = read.formula.evaluate(raw, &fam.tables);
                assert!(
                    (ours - factory).abs() <= 1.25 * scale + 1e-9,
                    "{}/{name} raw {raw}: ours {ours:.3}, factory {factory}",
                    fam.id
                );
            }
            checked += 1;
        }
    }
    assert!(checked >= 20, "only {checked} reads checked");
}

#[test]
fn identify_known_frames() {
    let families = builtin_families().unwrap();
    for fam in families.values() {
        for v in &fam.variants {
            let (f, var) = identify(&v.frame, &families);
            assert_eq!(f.unwrap().id, fam.id);
            assert_eq!(var.unwrap().label, v.label);
        }
    }
}

#[test]
fn unknown_code_in_known_family_is_family_only() {
    let families = builtin_families().unwrap();
    let mut frame = parse_frame("55 B3 80 AD 08 3D").unwrap();
    frame[3] = 0x86;
    frame[4] = 0x86;
    frame[5] = (frame[..5].iter().map(|&b| u32::from(b)).sum::<u32>() & 0x7F) as u8;
    if frame[5].count_ones().is_multiple_of(2) {
        frame[5] |= 0x80;
    }
    assert!(frame_problem(&frame).is_none());
    let (f, v) = identify(&frame, &families);
    assert_eq!(f.unwrap().id, "iaw-early-b380");
    assert!(v.is_none());
}

#[test]
fn no_wildcard_fallback() {
    let families = builtin_families().unwrap();
    for text in ["55 B3 80 08 06 9E", "55 B3 80 20 1C 38", "55 AA AA AA AA AA"] {
        let (f, v) = identify(&parse_frame(text).unwrap(), &families);
        assert!(f.is_none() && v.is_none(), "{text}");
    }
}

fn early_json() -> serde_json::Value {
    serde_json::from_str(iaw_core::families::BUILTIN_FILES[0].1).unwrap()
}

fn refused(edit: impl FnOnce(&mut serde_json::Value)) -> String {
    let tables = load_tables(BUILTIN_TABLES).unwrap();
    let mut v = early_json();
    edit(&mut v);
    load_family("edited.json", &v.to_string(), &tables).expect_err("should be refused").0
}

#[test]
fn unsafe_files_are_refused() {
    assert!(refused(|v| v["tests"]["items"][0]["byte"] = "0x10".into()).contains("bit 7"));
    assert!(refused(|v| v["tests"]["items"][1]["byte"] = "0x80".into()).contains("used twice"));
    assert!(refused(|v| v["reads"]["advance"]["cmd"] = "0x85".into()).contains("0x01-0x7F"));
    assert!(refused(|v| v["reads"]["advance"]["source"] = "".into()).contains("no source"));
    assert!(refused(|v| v["reads"]["advance"]["confidence"] = "guess".into()).contains("confidence"));
    assert!(refused(|v| v["variants"][0]["frame"] = "55 B3 80 20 1C 38".into()).contains("checksum"));
    assert!(refused(|v| v["variants"][6]["features"] = serde_json::json!(["second_map"])).contains("past the variant's table end"));
    assert!(refused(|v| v["reads"]["advance"]["formula"] = serde_json::json!({"type": "table", "table": "nope", "scale": 1})).contains("unknown table"));
    assert!(refused(|v| v["tests"]["unlock"] = "0x55".into()).contains("unlock"));
}

/// The F40's 04F has no confirmed ID frame: the unsourced ones from the v4 profiles must never identify, so an F40
/// is never offered tests.
#[test]
fn f40_frames_are_never_identified() {
    let families = builtin_families().unwrap();
    for text in ["55 B3 80 F4 01 04", "55 B3 80 F4 02 04"] {
        let frame = parse_frame(text).unwrap();
        assert!(identify(&frame, &families).1.is_none(), "{text} identified a variant");
    }
    for fam in families.values() {
        for v in &fam.variants {
            assert!(!v.label.contains("04F") && !v.label.contains("F40"), "{} is an F40 variant", v.label);
        }
    }
}

#[test]
fn co_trim_centre_is_per_ecu() {
    let families = builtin_families().unwrap();
    let fam = &families["iaw-early-b380"];
    let at = |frame: &str| {
        let bytes: Vec<u8> = frame.split(' ').map(|b| u8::from_str_radix(b, 16).unwrap()).collect();
        let v = fam.variant_for(&bytes).unwrap();
        fam.reads_for(v)["co_trim"].formula.evaluate(170, &fam.tables)
    };
    assert_eq!(at("55 B3 80 AD 08 3D"), 0.0, "16v 90K-9B: centre 170 (FLT M6-A)");
    assert_eq!(at("55 B3 80 08 07 97"), 0.0, "8v 0A0-F6: centre 170 (FLT M1-C)");
    assert_eq!(at("55 B3 80 85 86 13"), 42.0, "HF 4WD: centre 128 (FLT M1-C)");
    assert_eq!(at("55 B3 80 23 89 34"), 170.0, "centre unknown: raw");
    assert!(!fam.common_reads().contains_key("co_trim"), "unknown ECU: no CO trim");
}
