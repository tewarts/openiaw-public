//! An early IAW ECU (family B3 80) running its own ROM: the MC6803U4 at 1 MHz plus the board around it, as the
//! 16v ROM addresses it. Ported from the former Python version's sim/iaw_early.py, whose notes give where each fact
//! comes from (the crank and sync sensor model was read from the 16v ROM's sequence table at $FF8C).
//!
//! ```text
//!     $0000-$001F  on-chip registers (chip.rs)
//!     $0040-$00FF  on-chip RAM
//!     $1800-$1FFF  external RAM
//!     $2000-$2007  injection/ignition driver set-up latches
//!     $4000-$4001  ADC result: bit 7 of $4000 = conversion done, $4001 = reading
//!     $4002-$4003  ADC control (writing $4003 starts channel cc); reading $4002 returns digital inputs
//!     $C000-$FFFF  16 KB EPROM
//! ```

use super::chip::Chip;
use super::cpu::{Bus, Cpu, IllegalOpcode};
use super::line::Line;

pub const E_CLOCK_HZ: f64 = 1_000_000.0;
const ADC_CONVERSION_CYCLES: u64 = 20;
/// Crank-pulley notches per revolution (workshop manual: "quattro tacche sulla puleggia").
const NOTCHES: u32 = 4;
/// The crank pin is low this long per notch.
const NOTCH_DEG: f64 = 10.0;
const SYNC_DEG: f64 = 10.0;
/// Sync falling edges, degrees into the 720: after notch 0 and after notch 2.
pub const SYNC_AT: [f64; 2] = [45.0, 225.0];
const CYCLE_DEG: f64 = 720.0;
pub const MAX_RPM: f64 = 8000.0;

/// (degree, pin, level) for one 720 degree cycle, in order. Pin 0 = crank (capture 1), 1 = sync (capture 2).
pub fn sensor_edges(sync_at: &[f64]) -> Vec<(f64, u8, u8)> {
    let step = 360.0 / NOTCHES as f64;
    let mut out = Vec::new();
    for k in 0..(CYCLE_DEG / step) as u32 {
        out.push((k as f64 * step, 0, 0));
        out.push((k as f64 * step + NOTCH_DEG, 0, 1));
    }
    for &a in sync_at {
        out.push((a, 1, 0));
        out.push((a + SYNC_DEG, 1, 1));
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    out
}

/// The board the CPU sees: memory, the chip and the external I/O.
pub struct Board {
    pub mem: Vec<u8>,
    pub chip: Chip,
    pub adc: [u8; 16],
    pub digital_in: u8,
    pub driver_latches: [u8; 8],
    adc_ctrl: [u8; 2],
    adc_channel: usize,
    adc_done_at: u64,
}

impl Bus for Board {
    fn read(&mut self, a: u16, cycle: u64) -> u8 {
        match a {
            0x0000..=0x001F => self.chip.read(a, cycle as f64),
            0x2000..=0x2007 => self.driver_latches[(a - 0x2000) as usize],
            0x4000 => {
                if cycle >= self.adc_done_at {
                    0x80
                } else {
                    0
                }
            }
            0x4001 => self.adc[self.adc_channel],
            0x4002 => self.digital_in,
            0x4003 => self.adc_ctrl[1],
            _ => self.mem[a as usize],
        }
    }

    fn write(&mut self, a: u16, v: u8, cycle: u64) {
        match a {
            0x0000..=0x001F => self.chip.write(a, v, cycle as f64),
            0x2000..=0x2007 => self.driver_latches[(a - 0x2000) as usize] = v,
            0x4000 | 0x4001 => {}
            0x4002 | 0x4003 => {
                self.adc_ctrl[(a - 0x4002) as usize] = v;
                if a == 0x4003 {
                    self.adc_channel = (v & 0x0F) as usize;
                    self.adc_done_at = cycle + ADC_CONVERSION_CYCLES;
                }
            }
            0xC000..=0xFFFF => {} // the EPROM
            _ => self.mem[a as usize] = v,
        }
    }

    fn fetch(&self, a: u16) -> u8 {
        self.mem[a as usize]
    }

    fn irq_vector(&self) -> Option<u16> {
        self.chip.irq_vector()
    }
}

pub struct EarlyIawEcu {
    pub rom: Vec<u8>,
    pub cpu: Cpu,
    pub board: Board,
    pub powered: bool,
    pub rpm: f64,
    next_edge: Option<f64>,
    /// one 720 degree cycle of both sensors
    pub edges: Vec<(f64, u8, u8)>,
    edge_i: usize,
}

impl EarlyIawEcu {
    pub fn new(rom: &[u8]) -> Result<Self, String> {
        if rom.len() != 0x4000 {
            return Err(format!("expected a 16 KB early-IAW EPROM, got {} bytes", rom.len()));
        }
        Ok(EarlyIawEcu {
            rom: rom.to_vec(),
            cpu: Cpu::new(),
            board: Board {
                mem: vec![0; 0x10000],
                chip: Chip::new(Line::default(), Line::default()),
                adc: [0x80; 16],
                digital_in: 0,
                driver_latches: [0; 8],
                adc_ctrl: [0; 2],
                adc_channel: 0,
                adc_done_at: 0,
            },
            powered: false,
            rpm: 0.0,
            next_edge: None,
            edges: sensor_edges(&SYNC_AT),
            edge_i: 0,
        })
    }

    pub fn tx(&self) -> &Line {
        &self.board.chip.tx
    }

    pub fn rx_mut(&mut self) -> &mut Line {
        &mut self.board.chip.rx
    }

    pub fn cycles(&self) -> u64 {
        self.cpu.cycles
    }

    pub fn seconds(&self) -> f64 {
        self.cpu.cycles as f64 / E_CLOCK_HZ
    }

    /// Key on: RAM cleared, the EPROM mapped, a fresh chip, the CPU at the reset vector.
    pub fn power_on(&mut self) {
        let now = self.cpu.cycles as f64;
        self.board.mem[..0xC000].fill(0);
        self.board.mem[0xC000..].copy_from_slice(&self.rom);
        let tx = std::mem::take(&mut self.board.chip.tx);
        let rx = std::mem::take(&mut self.board.chip.rx);
        self.board.chip = Chip::new(tx, rx);
        self.board.chip.tx.drive(now, 1);
        self.cpu.reset(&mut self.board);
        self.powered = true;
    }

    pub fn power_off(&mut self) {
        self.powered = false;
        let now = self.cpu.cycles as f64;
        self.board.chip.tx.drive(now, 1);
    }

    /// Engine speed on the crank and sync sensors; 0 stops the engine. From a standstill the next edge comes 80
    /// degrees on.
    pub fn set_rpm(&mut self, rpm: f64) {
        self.rpm = rpm.clamp(0.0, MAX_RPM);
        if self.rpm == 0.0 {
            self.next_edge = None;
            self.board.chip.set_capture1_pin(1);
            self.board.chip.set_capture2_pin(1);
        } else if self.next_edge.is_none() {
            self.next_edge = Some(self.cpu.cycles as f64 + self.deg_cycles(360.0 / NOTCHES as f64 - NOTCH_DEG));
        }
    }

    fn deg_cycles(&self, deg: f64) -> f64 {
        deg * E_CLOCK_HZ * 60.0 / (self.rpm * 360.0)
    }

    fn sensor_edge(&mut self) {
        let (deg, pin, level) = self.edges[self.edge_i];
        // the edge fell inside the instruction just run: the capture keeps the counter value at the edge
        let late = self.next_edge.map_or(0.0, |e| self.cpu.cycles as f64 - e);
        self.board.chip.capture_lag = late.clamp(0.0, 64.0) as u16;
        if pin == 0 {
            self.board.chip.set_capture1_pin(level);
        } else {
            self.board.chip.set_capture2_pin(level);
        }
        self.board.chip.capture_lag = 0;
        self.edge_i = (self.edge_i + 1) % self.edges.len();
        let gap = (self.edges[self.edge_i].0 - deg).rem_euclid(CYCLE_DEG);
        let step = self.deg_cycles(gap);
        if let Some(e) = self.next_edge.as_mut() {
            *e += step;
        }
    }

    pub fn run_cycles(&mut self, n: u64) -> Result<(), IllegalOpcode> {
        let end = self.cpu.cycles + n;
        if !self.powered {
            self.cpu.cycles = end;
            if let Some(e) = self.next_edge
                && e < end as f64
            {
                self.next_edge = Some(end as f64); // the engine keeps its phase
            }
            return Ok(());
        }
        while self.cpu.cycles < end {
            let edge = self.next_edge;
            let stop = match edge {
                Some(e) if e <= end as f64 => e,
                _ => end as f64,
            };
            while (self.cpu.cycles as f64) < stop {
                let c = self.cpu.step(&mut self.board)?;
                let now = self.cpu.cycles as f64;
                self.board.chip.tick(c, now);
            }
            if let Some(e) = edge
                && self.cpu.cycles as f64 >= e
                && self.next_edge.is_some()
            {
                self.sensor_edge();
            }
        }
        Ok(())
    }

    pub fn run_until(&mut self, cycle: f64) -> Result<(), IllegalOpcode> {
        if cycle > self.cpu.cycles as f64 {
            self.run_cycles((cycle - self.cpu.cycles as f64) as u64 + 1)?;
        }
        Ok(())
    }

    pub fn ram(&self, addr: u16) -> u8 {
        self.board.mem[addr as usize]
    }
}
