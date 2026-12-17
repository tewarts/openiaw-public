//! Named conversion formulas used by the family files. No expression strings: every formula is one of these
//! types with numeric parameters, so a family file can be validated before it is used.

use serde::Deserialize;
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, Deserialize, PartialEq)]
pub struct Line {
    pub a: f64,
    pub b: f64,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Round {
    Floor,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum Formula {
    /// a * raw + b, optionally floored
    Linear {
        a: f64,
        b: f64,
        #[serde(default)]
        round: Option<Round>,
    },
    /// k / raw (raw 0 -> 0, e.g. engine stopped)
    Reciprocal { k: f64 },
    /// `below` for raw < split, `above` otherwise
    Piecewise { split: f64, below: Line, above: Line },
    /// tables[table][raw] * scale
    Table { table: String, scale: f64 },
    /// the raw value unchanged
    Raw,
    /// (raw >> bit) & 1
    Bit { bit: u32 },
}

#[derive(Debug, Clone, Deserialize)]
pub struct LookupTable {
    pub unit: Option<String>,
    pub source: Option<String>,
    pub confidence: Option<String>,
    pub note: Option<String>,
    pub values: Vec<i64>,
}

pub type Tables = HashMap<String, LookupTable>;

impl Formula {
    /// `None` if the formula is usable with these tables, else a reason.
    pub fn problem(&self, tables: &Tables) -> Option<String> {
        match self {
            Formula::Table { table, .. } if !tables.contains_key(table) => Some(format!("unknown table {table:?}")),
            _ => None,
        }
    }

    pub fn evaluate(&self, raw: u32, tables: &Tables) -> f64 {
        let r = f64::from(raw);
        match self {
            Formula::Linear { a, b, round } => {
                let v = a * r + b;
                if round.is_some() { v.floor() } else { v }
            }
            Formula::Reciprocal { k } => {
                // 0 and 0xFFFF both mean no period measured: the engine is stopped
                if raw == 0 || raw == 0xFFFF { 0.0 } else { k / r }
            }
            Formula::Piecewise { split, below, above } => {
                let side = if r < *split { below } else { above };
                side.a * r + side.b
            }
            Formula::Table { table, scale } => {
                let values = &tables[table].values;
                values.get(raw as usize).copied().unwrap_or(0) as f64 * scale
            }
            Formula::Raw => r,
            Formula::Bit { bit } => f64::from((raw >> bit) & 1),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates() {
        let t = Tables::new();
        let lin: Formula = serde_json::from_str(r#"{"type":"linear","a":6.4161,"b":45,"round":"floor"}"#).unwrap();
        assert_eq!(lin.evaluate(100, &t), (641.61f64 + 45.0).floor());
        let rec: Formula = serde_json::from_str(r#"{"type":"reciprocal","k":30000000}"#).unwrap();
        assert_eq!(rec.evaluate(0, &t), 0.0);
        assert_eq!(rec.evaluate(30000, &t), 1000.0);
        let pw: Formula = serde_json::from_str(
            r#"{"type":"piecewise","split":170,"below":{"a":0.1848,"b":-1.41},"above":{"a":0.7058,"b":-90}}"#,
        )
        .unwrap();
        assert!((pw.evaluate(170, &t) - (0.7058 * 170.0 - 90.0)).abs() < 1e-9);
        let bit: Formula = serde_json::from_str(r#"{"type":"bit","bit":7}"#).unwrap();
        assert_eq!(bit.evaluate(0x80, &t), 1.0);
    }

    #[test]
    fn unknown_type_and_rounding_are_refused() {
        assert!(serde_json::from_str::<Formula>(r#"{"type":"expr","x":"a*b"}"#).is_err());
        assert!(serde_json::from_str::<Formula>(r#"{"type":"linear","a":1,"b":0,"round":"ceil"}"#).is_err());
        assert!(serde_json::from_str::<Formula>(r#"{"type":"linear","a":1}"#).is_err());
    }
}
