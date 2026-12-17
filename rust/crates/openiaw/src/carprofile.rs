//! The car profile: free text about the car (VIN, engine, chip, ...), kept between sessions and written into every
//! recording as car.* header lines, in car_profile.json in MARELLI_CONFIG_DIR (default ~/.marelli_iaw, the folder
//! earlier versions used, so an existing profile is kept).

use std::collections::BTreeMap;
use std::path::PathBuf;

/// (key, title), in the order the file and recordings have always used.
pub const FIELDS: [(&str, &str); 6] = [
    ("vin", "VIN / chassis number"),
    ("engine", "Engine and spec"),
    ("chip", "Chip / ECU notes"),
    ("injectors", "Injectors"),
    ("map_sensor", "MAP sensor fitted"),
    ("notes", "Notes"),
];

pub fn config_dir() -> PathBuf {
    match std::env::var_os("MARELLI_CONFIG_DIR") {
        Some(d) if !d.is_empty() => PathBuf::from(d),
        _ => std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from)
            .unwrap_or_default()
            .join(".marelli_iaw"),
    }
}

pub fn path() -> PathBuf {
    config_dir().join("car_profile.json")
}

pub fn load() -> BTreeMap<String, String> {
    std::fs::read_to_string(path())
        .ok()
        .and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok())
        .unwrap_or_default()
}

/// Keeps only the filled-in fields, trimmed.
pub fn clean(values: &[String]) -> BTreeMap<String, String> {
    FIELDS
        .iter()
        .zip(values)
        .filter(|(_, v)| !v.trim().is_empty())
        .map(|((k, _), v)| (k.to_string(), v.trim().to_string()))
        .collect()
}

pub fn save(profile: &BTreeMap<String, String>) -> Result<PathBuf, String> {
    let p = path();
    crate::prefs::write_atomic(&p, &serde_json::to_string_pretty(profile).unwrap()).map_err(|e| e.to_string())?;
    Ok(p)
}

/// The recording's car.* header lines, each value on one line.
pub fn log_lines(profile: &BTreeMap<String, String>) -> Vec<(String, String)> {
    FIELDS
        .iter()
        .filter_map(|(k, _)| profile.get(*k).map(|v| (format!("car.{k}"), v.split_whitespace().collect::<Vec<_>>().join(" "))))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_filled_fields_and_one_line_values() {
        let p = clean(&["ZLA831".into(), "  ".into(), "90K-9B\nstock".into(), "".into(), "".into(), "".into()]);
        assert_eq!(p.len(), 2);
        assert_eq!(log_lines(&p), vec![("car.vin".into(), "ZLA831".into()), ("car.chip".into(), "90K-9B stock".into())]);
    }
}
