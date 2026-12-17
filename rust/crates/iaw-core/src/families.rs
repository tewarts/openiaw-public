//! Loads and validates the ECU family definition files (`iaw-core/families/*.json`, built into the program, so there
//! is one copy of every fact).
//!
//! Every ECU fact the tool uses (read commands, scalings, fault bits, test bytes, link timing, known ID frames)
//! lives in those files, each with a source and a confidence. This module refuses a file that would let the
//! tool send a wrong byte: a failing ID frame, a read past a variant's table, a test byte without bit 7, an
//! unknown formula, or an entry without a source.

use crate::formulas::{Formula, LookupTable, Tables};
use crate::idframe::{family_code, frame_problem, parse_frame};
use indexmap::IndexMap;
use serde::{Deserialize, Deserializer};
use std::collections::{BTreeMap, HashMap, HashSet};

pub const SCHEMA_VERSION: u32 = 1;
pub const CONFIDENCE: [&str; 5] = ["rom", "factory", "independent", "derived", "unverified"];

/// The family files built into the program.
pub const BUILTIN_FILES: [(&str, &str); 2] = [
    ("iaw_early_b380.json", include_str!("../families/iaw_early_b380.json")),
    ("iaw_p8_cd85.json", include_str!("../families/iaw_p8_cd85.json")),
];
pub const BUILTIN_TABLES: &str = include_str!("../families/tables.json");

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct FamilyFileError(pub String);

fn hex_u8(s: &str) -> Result<u8, String> {
    let t = s.trim_start_matches("0x").trim_start_matches("0X");
    u8::from_str_radix(t, 16).map_err(|_| format!("{s:?} is not a hex byte"))
}

/// A `"0x0F"` string in the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Hex(pub u8);

impl<'de> Deserialize<'de> for Hex {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        hex_u8(&s).map(Hex).map_err(serde::de::Error::custom)
    }
}

/// A read's `cmd`: one register, or two (high byte first) for a 16-bit value.
#[derive(Debug, Clone)]
pub struct Cmds(pub Vec<u8>);

impl<'de> Deserialize<'de> for Cmds {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum OneOrMany {
            One(Hex),
            Many(Vec<Hex>),
        }
        Ok(Cmds(match OneOrMany::deserialize(d)? {
            OneOrMany::One(h) => vec![h.0],
            OneOrMany::Many(v) => v.into_iter().map(|h| h.0).collect(),
        }))
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Sourced {
    pub source: Option<String>,
    pub confidence: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct IdQuery {
    pub iso: [Hex; 2],
    pub codric: Option<[Hex; 2]>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct IdSpec {
    pub baud: Option<f64>,
    pub fallback_baud: Option<f64>,
    pub query: Option<IdQuery>,
    pub note: Option<String>,
    #[serde(flatten)]
    pub sourced: Sourced,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LinkSpec {
    pub baud: f64,
    pub fallback_baud: Option<f64>,
    pub reply_timeout_ms: f64,
    pub retries: u32,
    pub gap_ms: f64,
    #[serde(flatten)]
    pub sourced: Sourced,
}

fn eight() -> u32 {
    8
}

#[derive(Debug, Clone, Deserialize)]
pub struct ReadSpec {
    pub cmd: Cmds,
    #[serde(default = "eight")]
    pub bits: u32,
    pub unit: String,
    pub formula: Formula,
    #[serde(default)]
    pub requires: Vec<String>,
    pub role: Option<String>,
    pub plausible_raw: Option<[u32; 2]>,
    pub golden: Option<String>,
    pub note: Option<String>,
    /// a second sensor the factory tester reads instead above a raw value (the 16v's 3 bar MAP)
    pub switch_to: Option<SwitchTo>,
    #[serde(flatten)]
    pub sourced: Sourced,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SwitchTo {
    pub read: String,
    pub above_raw: u32,
}

impl ReadSpec {
    pub fn cmds(&self) -> &[u8] {
        &self.cmd.0
    }
    pub fn confirmed(&self) -> bool {
        matches!(self.sourced.confidence.as_deref(), Some("rom" | "factory"))
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Reason {
    pub reg: Hex,
    pub bit: u8,
    pub words: Option<HashMap<String, String>>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct FaultBit {
    pub reg: Hex,
    pub bit: u8,
    pub name: String,
    #[serde(default)]
    pub requires: Vec<String>,
    pub reason: Option<Reason>,
    #[serde(default)]
    pub help: String,
    #[serde(flatten)]
    pub sourced: Sourced,
}

#[derive(Debug, Clone, Deserialize)]
pub struct StatusBit {
    pub reg: Hex,
    pub bit: u8,
    pub name: String,
    #[serde(default)]
    pub requires: Vec<String>,
    #[serde(flatten)]
    pub sourced: Sourced,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Layout {
    pub bits: Vec<FaultBit>,
    #[serde(default)]
    pub status_bits: Vec<StatusBit>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Counters {
    pub first: Hex,
    pub last: Hex,
}

#[derive(Debug, Clone, Deserialize)]
pub struct FaultsSpec {
    pub confirm_reads: u32,
    /// view (active, confirmed, stored) -> its registers, in the same order as the active set
    pub views: IndexMap<String, Vec<Hex>>,
    pub counters: Option<Counters>,
    pub clear_note: Option<String>,
    /// "1" / "0" -> words; also holds "source" and "confidence"
    #[serde(default)]
    pub reason_polarity: HashMap<String, String>,
    pub layouts: IndexMap<String, Layout>,
    pub layout: String,
}

impl FaultsSpec {
    pub fn active_layout(&self) -> &Layout {
        &self.layouts[&self.layout]
    }
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
pub struct TestItem {
    pub id: String,
    pub byte: Hex,
    pub label: String,
    /// missing only on disabled items (special routines not yet decoded)
    pub duration_s: Option<f64>,
    #[serde(default)]
    pub help: String,
    pub warning: Option<String>,
    pub kind: Option<String>,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// variant features the test needs
    #[serde(default)]
    pub requires: Vec<String>,
    pub note: Option<String>,
    #[serde(flatten)]
    pub sourced: Sourced,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TestsSpec {
    pub unlock: Option<String>,
    pub items: Vec<TestItem>,
    /// how a test ends: "ecu" (the ECU sends 0xFF) or "either" (the ECU's 0xFF, or the tester's once the time is up)
    #[serde(default = "end_by_ecu")]
    pub end_by: String,
    /// a status bit that is set while the engine turns (P8: 0x15 bit 2, synchronised)
    pub stopped_status: Option<StoppedStatus>,
    /// false: the ECU answers no reads while a test runs
    pub reads_during_test: Option<bool>,
    pub note: Option<String>,
}

fn end_by_ecu() -> String {
    "ecu".into()
}

#[derive(Debug, Clone, Deserialize)]
pub struct StoppedStatus {
    pub read: String,
    pub bit: u8,
    pub label: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct VariantSpec {
    pub frame: String,
    pub label: String,
    pub max_read_cmd: Option<Hex>,
    #[serde(default)]
    pub features: Vec<String>,
    pub codric: Option<String>,
    pub note: Option<String>,
    /// the decoded EPROM image this variant was checked against, and where its read table is in it ("0x2D65")
    pub rom: Option<String>,
    pub rom_read_table: Option<String>,
    /// reads whose formula differs on this ECU (the CO trimmer's centre, set per ECU in the factory tester)
    #[serde(default)]
    pub read_overrides: IndexMap<String, ReadOverride>,
    #[serde(flatten)]
    pub sourced: Sourced,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ReadOverride {
    pub formula: Formula,
    pub unit: Option<String>,
    pub note: Option<String>,
    #[serde(flatten)]
    pub sourced: Sourced,
}

#[derive(Debug, Clone, Deserialize)]
pub struct FamilyFile {
    pub schema: u32,
    pub family: String,
    pub label: String,
    pub protocol: String,
    pub version: String,
    pub family_code: String,
    pub max_read_cmd: Hex,
    pub id: IdSpec,
    pub link: LinkSpec,
    pub reads: IndexMap<String, ReadSpec>,
    pub faults: FaultsSpec,
    pub tests: TestsSpec,
    pub variants: Vec<VariantSpec>,
}

#[derive(Debug, Clone)]
pub struct Variant {
    pub frame: Vec<u8>,
    pub label: String,
    pub max_read_cmd: u8,
    pub features: Vec<String>,
    pub spec: VariantSpec,
}

impl Variant {
    pub fn has_all(&self, required: &[String]) -> bool {
        required.iter().all(|r| self.features.contains(r))
    }
}

#[derive(Debug, Clone)]
pub struct Family {
    pub id: String,
    pub data: FamilyFile,
    pub tables: Tables,
    pub variants: Vec<Variant>,
}

impl Family {
    pub fn label(&self) -> &str {
        &self.data.label
    }

    pub fn variant_for(&self, frame: &[u8]) -> Option<&Variant> {
        self.variants.iter().find(|v| v.frame == frame)
    }

    /// The reads this variant supports: every read whose required features it has.
    pub fn reads_for(&self, variant: &Variant) -> IndexMap<String, ReadSpec> {
        self.data
            .reads
            .iter()
            .filter(|(_, r)| variant.has_all(&r.requires))
            .map(|(n, r)| {
                let mut r = r.clone();
                if let Some(o) = variant.spec.read_overrides.get(n) {
                    r.formula = o.formula.clone();
                    r.unit = o.unit.clone().unwrap_or(r.unit);
                    r.note = o.note.clone().or(r.note);
                    r.sourced = o.sourced.clone();
                }
                (n.clone(), r)
            })
            .collect()
    }

    /// Variant unknown: only the reads every variant of the family has.
    pub fn common_reads(&self) -> IndexMap<String, ReadSpec> {
        let limit = self.variants.iter().map(|v| v.max_read_cmd).min().unwrap_or(0);
        self.data
            .reads
            .iter()
            .filter(|(_, r)| r.requires.is_empty() && r.cmds().iter().max().copied().unwrap_or(0) <= limit)
            // a read whose formula differs by ECU cannot be converted without knowing the ECU
            .filter(|(n, _)| !self.variants.iter().any(|v| v.spec.read_overrides.contains_key(*n)))
            .map(|(n, r)| (n.clone(), r.clone()))
            .collect()
    }
}

fn sourced(out: &mut Vec<String>, where_: &str, s: &Sourced) {
    if s.source.as_deref().unwrap_or("").is_empty() {
        out.push(format!("{where_}: no source"));
    }
    if !s.confidence.as_deref().is_some_and(|c| CONFIDENCE.contains(&c)) {
        out.push(format!("{where_}: confidence must be one of {CONFIDENCE:?}"));
    }
}

/// Everything wrong with a family file, empty when it is usable.
pub fn problems(fam: &FamilyFile, tables: &Tables) -> Vec<String> {
    let mut out = Vec::new();
    if fam.schema != SCHEMA_VERSION {
        out.push(format!("schema {}, expected {SCHEMA_VERSION}", fam.schema));
        return out;
    }
    sourced(&mut out, "id", &fam.id.sourced);
    sourced(&mut out, "link", &fam.link.sourced);
    for (name, r) in &fam.reads {
        let w = format!("read {name}");
        sourced(&mut out, &w, &r.sourced);
        if let Some(why) = r.formula.problem(tables) {
            out.push(format!("{w}: {why}"));
        }
        let cmds = r.cmds();
        if cmds.iter().any(|&c| c & 0x80 != 0 || c == 0) {
            out.push(format!("{w}: read commands must be 0x01-0x7F"));
        }
        if !(r.bits == 8 || r.bits == 16) || (r.bits == 16) != (cmds.len() == 2) || cmds.is_empty() || cmds.len() > 2 {
            out.push(format!("{w}: bits and command count disagree"));
        }
    }

    match fam.tests.unlock.as_deref() {
        None | Some("0xAA") => {}
        Some(u) => out.push(format!("tests: unlock must be null or 0xAA, not {u}")),
    }
    let mut seen = HashSet::new();
    for t in &fam.tests.items {
        let w = format!("test {}", t.id);
        sourced(&mut out, &w, &t.sourced);
        let b = t.byte.0;
        if b & 0x80 == 0 || b == 0xFF {
            out.push(format!("{w}: test byte 0x{b:02X} must have bit 7 set and not be 0xFF"));
        }
        if t.enabled && t.duration_s.is_none() {
            out.push(format!("{w}: an enabled test needs duration_s"));
        }
        if !seen.insert(b) {
            out.push(format!("{w}: byte 0x{b:02X} used twice"));
        }
    }

    let declared: HashSet<u8> = fam.reads.values().flat_map(|r| r.cmds().iter().copied()).collect();
    for (view, regs) in &fam.faults.views {
        for reg in regs {
            if !declared.contains(&reg.0) {
                out.push(format!("faults view {view}: register 0x{:02X} is not declared as a read", reg.0));
            }
        }
    }
    if !fam.faults.layouts.contains_key(&fam.faults.layout) {
        out.push(format!("faults: layout {:?} is not defined", fam.faults.layout));
    }
    for (layout_name, layout) in &fam.faults.layouts {
        for bit in &layout.bits {
            sourced(&mut out, &format!("fault {layout_name} {}", bit.name), &bit.sourced);
        }
    }

    for v in &fam.variants {
        let w = format!("variant {}", v.frame);
        sourced(&mut out, &w, &v.sourced);
        for (name, o) in &v.read_overrides {
            let wo = format!("{w}: override of {name}");
            sourced(&mut out, &wo, &o.sourced);
            if !fam.reads.contains_key(name) {
                out.push(format!("{wo}: no such read"));
            }
            if let Some(why) = o.formula.problem(tables) {
                out.push(format!("{wo}: {why}"));
            }
        }
        let frame = match parse_frame(&v.frame) {
            Ok(f) => f,
            Err(_) => {
                out.push(format!("{w}: not hex"));
                continue;
            }
        };
        if let Some(why) = frame_problem(&frame) {
            out.push(format!("{w}: {why}"));
        } else if family_code(&frame) != fam.family_code {
            out.push(format!("{w}: family code {} is not {}", family_code(&frame), fam.family_code));
        }
        let max_cmd = v.max_read_cmd.unwrap_or(fam.max_read_cmd).0;
        if let Some(c) = &fam.faults.counters {
            if c.last.0 > max_cmd {
                out.push(format!(
                    "{w}: fault counters end at 0x{:02X}, past the variant's table end 0x{max_cmd:02X}",
                    c.last.0
                ));
            }
        }
        for (name, r) in &fam.reads {
            let top = r.cmds().iter().max().copied().unwrap_or(0);
            if r.requires.iter().all(|f| v.features.contains(f)) && top > max_cmd {
                out.push(format!(
                    "{w}: read {name} uses 0x{top:02X}, past the variant's table end 0x{max_cmd:02X}"
                ));
            }
        }
    }
    out
}

pub fn load_family(name: &str, text: &str, tables: &Tables) -> Result<Family, FamilyFileError> {
    let data: FamilyFile =
        serde_json::from_str(text).map_err(|e| FamilyFileError(format!("{name}: {e}")))?;
    let p = problems(&data, tables);
    if !p.is_empty() {
        return Err(FamilyFileError(format!("{name}:\n  {}", p.join("\n  "))));
    }
    let variants = data
        .variants
        .iter()
        .map(|v| Variant {
            frame: parse_frame(&v.frame).expect("checked above"),
            label: v.label.clone(),
            max_read_cmd: v.max_read_cmd.unwrap_or(data.max_read_cmd).0,
            features: v.features.clone(),
            spec: v.clone(),
        })
        .collect();
    Ok(Family { id: data.family.clone(), tables: tables.clone(), variants, data })
}

pub fn load_tables(text: &str) -> Result<Tables, FamilyFileError> {
    let tables: HashMap<String, LookupTable> =
        serde_json::from_str(text).map_err(|e| FamilyFileError(format!("tables.json: {e}")))?;
    for (name, t) in &tables {
        if t.values.len() != 256 {
            return Err(FamilyFileError(format!("tables.json: {name} must have 256 values")));
        }
        if t.source.as_deref().unwrap_or("").is_empty() {
            return Err(FamilyFileError(format!("tables.json: {name} has no source")));
        }
    }
    Ok(tables)
}

/// Families by id, in file-name order.
pub type Families = BTreeMap<String, Family>;

fn assemble(tables_text: &str, files: &[(String, String)]) -> Result<Families, FamilyFileError> {
    let tables = load_tables(tables_text)?;
    let mut families = Families::new();
    for (name, text) in files {
        let fam = load_family(name, text, &tables)?;
        if families.contains_key(&fam.id) {
            return Err(FamilyFileError(format!("{name}: family {} defined twice", fam.id)));
        }
        families.insert(fam.id.clone(), fam);
    }
    let mut frames = HashSet::new();
    for v in families.values().flat_map(|f| &f.variants) {
        if !frames.insert(v.frame.clone()) {
            return Err(FamilyFileError("the same ID frame appears in two variants".into()));
        }
    }
    Ok(families)
}

/// The family files built into the program.
pub fn builtin_families() -> Result<Families, FamilyFileError> {
    let files: Vec<(String, String)> =
        BUILTIN_FILES.iter().map(|(n, t)| (n.to_string(), t.to_string())).collect();
    assemble(BUILTIN_TABLES, &files)
}

/// (family, variant) for a frame. A valid frame from a known family but an unknown code gives
/// (family, None): reads only, no tests. Anything else gives (None, None). There is no wildcard fallback.
pub fn identify<'a>(frame: &[u8], families: &'a Families) -> (Option<&'a Family>, Option<&'a Variant>) {
    if frame_problem(frame).is_some() {
        return (None, None);
    }
    let code = family_code(frame);
    for fam in families.values() {
        if code == fam.data.family_code {
            return (Some(fam), fam.variant_for(frame));
        }
    }
    (None, None)
}
