//! Fault and status decoding, driven by the layout in the family file.
//!
//! The early IAW and the P8 put different faults in the same bits, so the layout is never assumed: it comes from
//! the identified family. A fault set is shown only after `confirm_reads` consecutive reads agree, as the factory
//! tester does, because the ECU re-evaluates its range checks before every reply and a single read can catch a glitch.

use crate::families::FaultsSpec;
use indexmap::IndexMap;
use std::collections::{BTreeMap, HashMap};

#[derive(Debug, Clone, PartialEq)]
pub struct Fault {
    pub name: String,
    pub register: u8,
    pub bit: u8,
    /// active, confirmed or stored
    pub view: String,
    /// polarity words, when the layout gives a reason bit
    pub reason: Option<String>,
    pub help: String,
    pub confidence: String,
}

/// Registers read for one view, by register number.
pub type Registers = BTreeMap<u8, u8>;

fn has_all(required: &[String], features: &[String]) -> bool {
    required.iter().all(|r| features.contains(r))
}

/// `view_registers`: {"active": {0x0F: raw, ...}, "confirmed": {...}, "stored": {...}}.
///
/// For confirmed and stored views the same layout applies with the registers shifted by the view's offset from
/// the active set (P8: 0F->16, 0F->1D); reason bits are read from the same view as the fault.
pub fn decode_faults(cfg: &FaultsSpec, view_registers: &[(String, Registers)], features: &[String]) -> Vec<Fault> {
    let layout = cfg.active_layout();
    let active: Vec<u8> = cfg.views.get("active").map(|v| v.iter().map(|h| h.0).collect()).unwrap_or_default();
    let mut out = Vec::new();
    for (view, regs) in view_registers {
        let this: Vec<u8> = cfg.views.get(view).map(|v| v.iter().map(|h| h.0).collect()).unwrap_or_default();
        let shift: HashMap<u8, u8> = active.iter().copied().zip(this.iter().copied()).collect();
        for entry in layout.bits.iter().filter(|e| has_all(&e.requires, features)) {
            let Some(&reg) = shift.get(&entry.reg.0) else { continue };
            let Some(&value) = regs.get(&reg) else { continue };
            if (value >> entry.bit) & 1 == 0 {
                continue;
            }
            let reason = entry.reason.as_ref().and_then(|r| {
                let rreg = *shift.get(&r.reg.0)?;
                let rv = *regs.get(&rreg)?;
                let key = ((rv >> r.bit) & 1).to_string();
                r.words.as_ref().unwrap_or(&cfg.reason_polarity).get(&key).cloned()
            });
            out.push(Fault {
                name: entry.name.clone(),
                register: reg,
                bit: entry.bit,
                view: view.clone(),
                reason,
                help: entry.help.clone(),
                confidence: entry.sourced.confidence.clone().unwrap_or_default(),
            });
        }
    }
    out
}

/// Names of the live status bits that are set (status is not fault: shown on its own strip).
pub fn decode_status(cfg: &FaultsSpec, registers: &Registers, features: &[String]) -> Vec<String> {
    cfg.active_layout()
        .status_bits
        .iter()
        .filter(|e| has_all(&e.requires, features))
        .filter(|e| registers.get(&e.reg.0).is_some_and(|v| (v >> e.bit) & 1 == 1))
        .map(|e| e.name.clone())
        .collect()
}

/// Holds the last confirmed register set; a new set replaces it only when `needed` consecutive reads agree (the
/// family file's `confirm_reads`; the factory tester waits for several passes before it reports a bit).
/// Only the fault bits are compared: live status bits that share a register change from read to read.
#[derive(Debug, Clone)]
pub struct FaultConfirmer {
    needed: u32,
    /// register -> the bits that are faults (or their reasons); a register not here is compared whole
    mask: Registers,
    last: Option<Registers>,
    seen: u32,
    pub confirmed: Option<Registers>,
}

impl Default for FaultConfirmer {
    fn default() -> Self {
        FaultConfirmer::new(2, Registers::new())
    }
}

impl FaultConfirmer {
    pub fn new(needed: u32, mask: Registers) -> Self {
        FaultConfirmer { needed: needed.max(2), mask, last: None, seen: 0, confirmed: None }
    }

    /// Offers one read of the view; true when the confirmed set changed.
    pub fn offer(&mut self, registers: &Registers) -> bool {
        let masked: Registers =
            registers.iter().map(|(&r, &v)| (r, self.mask.get(&r).map_or(v, |m| v & m))).collect();
        if self.last.as_ref() == Some(&masked) {
            self.seen += 1;
        } else {
            self.last = Some(masked.clone());
            self.seen = 1;
        }
        if self.seen >= self.needed && self.confirmed.as_ref() != Some(&masked) {
            self.confirmed = Some(masked);
            return true;
        }
        false
    }
}

/// For each view, register -> the bits the layout names (fault bits and their reason bits). The views list their
/// registers in the active view's order, so position i of a view masks like the active register at position i.
pub fn view_masks(spec: &crate::families::FaultsSpec) -> IndexMap<String, Registers> {
    let mut active = Registers::new();
    for b in &spec.active_layout().bits {
        *active.entry(b.reg.0).or_default() |= 1 << b.bit;
        if let Some(r) = &b.reason {
            *active.entry(r.reg.0).or_default() |= 1 << r.bit;
        }
    }
    let order: Vec<u8> = spec.views.get("active").map(|v| v.iter().map(|h| h.0).collect()).unwrap_or_default();
    spec.views
        .iter()
        .map(|(view, regs)| {
            let mask = regs
                .iter()
                .enumerate()
                .filter_map(|(i, h)| {
                    let a = if view == "active" { Some(h.0) } else { order.get(i).copied() };
                    a.and_then(|a| active.get(&a)).map(|&m| (h.0, m))
                })
                .collect();
            (view.clone(), mask)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::families::builtin_families;

    fn regs(pairs: &[(u8, u8)]) -> Registers {
        pairs.iter().copied().collect()
    }

    #[test]
    fn confirmer_needs_two_matching_reads() {
        let mut c = FaultConfirmer::default();
        assert!(!c.offer(&regs(&[(0x0F, 1)])));
        assert!(c.confirmed.is_none());
        assert!(c.offer(&regs(&[(0x0F, 1)])));
        assert!(!c.offer(&regs(&[(0x0F, 1)])));
        assert!(!c.offer(&regs(&[(0x0F, 0)])));
        assert_eq!(c.confirmed, Some(regs(&[(0x0F, 1)])));
    }

    #[test]
    fn early_iaw_throttle_stuck_low() {
        let fams = builtin_families().unwrap();
        let early = &fams["iaw-early-b380"];
        let features = early.variants[0].features.clone();
        let view = vec![("active".to_string(), regs(&[(0x0F, 0x80), (0x10, 0x01), (0x11, 0x08), (0x15, 0)]))];
        let f = decode_faults(&early.data.faults, &view, &features);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].name, "Throttle sensor");
        assert!(f[0].reason.as_deref().unwrap().contains("stuck low"));
        let status = decode_status(&early.data.faults, &view[0].1, &features);
        assert_eq!(status, vec!["ECU in diagnostic mode (always set)".to_string()]);
    }

    #[test]
    fn p8_stored_view_is_shifted() {
        let fams = builtin_families().unwrap();
        let p8 = &fams["iaw-p8-cd85"];
        // Mixture strength is 0x0F bit 1 with its own words on 0x11 bit 0; stored copies live at 0x1D / 0x1F
        let view = vec![("stored".to_string(), regs(&[(0x1D, 0x02), (0x1E, 0), (0x1F, 0x01)]))];
        let f = decode_faults(&p8.data.faults, &view, &[]);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].register, 0x1D);
        assert!(f[0].reason.as_deref().unwrap().starts_with("running lean"));
    }
}
