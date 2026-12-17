//! On-chip peripherals of the MC6801U4 / MC6803U4 used in the early IAW: ports 1 and 2, the extended timer
//! (free-running counter, output compares 1-3, input captures 1-2, overflow) and the SCI. Ported from the Python
//! version's sim/mc6801u4.py, whose module notes give the register map and why the TCR2/TSR bits sit where they
//! do (read from the 16v ROM's handlers, not a data sheet). The chip owns the two serial wires: `tx` (ECU to
//! tester, pin 8) and `rx` (tester to ECU).

use super::cpu::{VEC_ICF, VEC_OCF, VEC_SCI, VEC_TOF};
use super::line::{Line, UartRx};

// TSR bit positions; the TCR2 enables sit at the same bits
pub const ICF2: u8 = 0x80;
pub const ICF1: u8 = 0x40;
pub const OCF3: u8 = 0x20;
pub const OCF2: u8 = 0x10;
pub const OCF1: u8 = 0x08;
pub const TOF: u8 = 0x04;
const EICI1: u8 = ICF1;
// TRCSR bits
pub const RDRF: u8 = 0x80;
pub const ORFE: u8 = 0x40;
pub const TDRE: u8 = 0x20;
pub const RIE: u8 = 0x10;
pub const RE: u8 = 0x08;
pub const TIE: u8 = 0x04;
pub const TE: u8 = 0x02;

const SCI_DIVIDERS: [u32; 4] = [16, 128, 1024, 4096];
/// Port 2 bits 7-5 = 010: mode 2 (expanded, internal RAM).
const MODE_PINS: u8 = 0x40;

#[derive(Debug, Clone)]
pub struct Chip {
    pub tx: Line,
    pub rx: Line,
    ddr: [u8; 2],
    out: [u8; 2],
    /// bit 0: input capture 2 pin (sync sensor, idles high)
    pub port1_in: u8,
    /// bit 0: input capture 1 pin (crank sensor, idles high with the engine stopped)
    pub port2_in: u8,
    frc: u16,
    ocr: [u16; 3],
    icr: [u16; 2],
    flags: u8,
    enables: u8,
    tcr1: u8,
    tcsr_low: u8,
    armed: u8,
    countdown: i64,
    rmcr: u8,
    pub trcsr: u8,
    rdr: u8,
    tdr: Option<u8>,
    sci_armed: u8,
    /// Cycles between a capture pin's edge and the counter value at the time it is applied
    pub capture_lag: u16,
    /// cycle the SCI transmitter was last enabled
    pub te_since: f64,
    tx_busy_until: f64,
    rx_uart: Option<UartRx>,
    rx_bit: f64,
    regs: [u8; 0x20],
}

impl Chip {
    /// A chip just out of reset, keeping the wires.
    pub fn new(tx: Line, rx: Line) -> Self {
        let mut c = Chip {
            tx,
            rx,
            ddr: [0; 2],
            out: [0; 2],
            port1_in: 0xFF,
            port2_in: 0x01,
            frc: 0,
            ocr: [0xFFFF; 3],
            icr: [0; 2],
            flags: 0,
            enables: 0,
            tcr1: 0,
            tcsr_low: 0,
            armed: 0,
            countdown: 0,
            rmcr: 0,
            trcsr: TDRE,
            rdr: 0,
            tdr: None,
            sci_armed: 0,
            capture_lag: 0,
            te_since: 0.0,
            tx_busy_until: 0.0,
            rx_uart: None,
            rx_bit: 0.0,
            regs: [0; 0x20],
        };
        c.rearm_timer();
        c
    }

    pub fn tx_line(&self) -> &Line {
        &self.tx
    }

    pub fn sci_bit_cycles(&self) -> f64 {
        SCI_DIVIDERS[(self.rmcr & 3) as usize] as f64
    }

    fn txd_level(&self) -> u8 {
        if self.trcsr & TE != 0 {
            return 1;
        }
        if self.ddr[1] & 0x10 != 0 {
            return self.out[1] >> 4 & 1;
        }
        1
    }

    fn update_txd(&mut self, now: f64) {
        if self.trcsr & TE == 0 || now >= self.tx_busy_until {
            let level = self.txd_level();
            self.tx.drive(now, level);
        }
    }

    fn tcsr(&self) -> u8 {
        // the TCSR's capture flag and enable alias TSR/TCR2 bit 6, input capture 1
        let (f, e) = (self.flags, self.enables);
        (f & ICF1) << 1 | (f & OCF1) << 3 | (f & TOF) << 3 | (e & EICI1) >> 2 | (e & 0x08) | (e & 0x04) | self.tcsr_low
    }

    pub fn read(&mut self, a: u16, now: f64) -> u8 {
        match a {
            0x02 => (self.out[0] & self.ddr[0]) | (self.port1_in & !self.ddr[0]),
            0x03 => {
                let rxd = self.rx.level_at(now);
                let pins = MODE_PINS | rxd << 3 | 0x10 | (self.port2_in & 0x07);
                (self.out[1] & self.ddr[1]) | (pins & !self.ddr[1])
            }
            0x00 | 0x01 => 0xFF, // DDRs are write-only on the 6801
            0x08 => {
                self.armed = self.flags;
                self.tcsr()
            }
            0x19 => {
                self.armed = self.flags;
                self.flags
            }
            0x09 | 0x15 => {
                if a == 0x09 && self.armed & TOF != 0 {
                    self.clear_flag(TOF);
                }
                (self.frc >> 8) as u8
            }
            0x0A | 0x16 => self.frc as u8,
            0x0B => (self.ocr[0] >> 8) as u8,
            0x0C => self.ocr[0] as u8,
            0x1A => (self.ocr[1] >> 8) as u8,
            0x1B => self.ocr[1] as u8,
            0x1C => (self.ocr[2] >> 8) as u8,
            0x1D => self.ocr[2] as u8,
            0x0D | 0x0E => {
                if a == 0x0D && self.armed & ICF1 != 0 {
                    self.clear_flag(ICF1);
                }
                if a == 0x0D { (self.icr[0] >> 8) as u8 } else { self.icr[0] as u8 }
            }
            0x1E | 0x1F => {
                if a == 0x1E && self.armed & ICF2 != 0 {
                    self.clear_flag(ICF2);
                }
                if a == 0x1E { (self.icr[1] >> 8) as u8 } else { self.icr[1] as u8 }
            }
            0x17 => self.tcr1,
            0x18 => self.enables,
            0x10 => self.rmcr,
            0x11 => {
                self.sci_armed = self.trcsr;
                self.trcsr
            }
            0x12 => {
                if self.sci_armed & (RDRF | ORFE) != 0 {
                    self.trcsr &= !(RDRF | ORFE);
                }
                self.rdr
            }
            _ => self.regs[a as usize & 0x1F],
        }
    }

    pub fn write(&mut self, a: u16, v: u8, now: f64) {
        self.regs[a as usize & 0x1F] = v;
        match a {
            0x00 | 0x01 => {
                self.ddr[a as usize] = v;
                if a == 1 {
                    self.update_txd(now);
                }
            }
            0x02 | 0x03 => {
                self.out[a as usize - 2] = v;
                if a == 3 {
                    self.update_txd(now);
                }
            }
            0x08 => {
                self.tcsr_low = v & 0x03;
                self.enables = (self.enables & !(EICI1 | 0x0C)) | (v & 0x10) << 2 | (v & 0x08) | (v & 0x04);
            }
            0x09 => {
                self.frc = 0xFFF8; // 6801: any write to the counter presets it
                self.rearm_timer();
            }
            0x0B | 0x0C | 0x1A | 0x1B | 0x1C | 0x1D => {
                let n = match a {
                    0x0B | 0x0C => 0,
                    0x1A | 0x1B => 1,
                    _ => 2,
                };
                if matches!(a, 0x0B | 0x1A | 0x1C) {
                    self.ocr[n] = (v as u16) << 8 | (self.ocr[n] & 0xFF);
                } else {
                    self.ocr[n] = (self.ocr[n] & 0xFF00) | v as u16;
                }
                // a write to either byte of the compare register clears its flag (data sheet, OCF)
                let flag = [OCF1, OCF2, OCF3][n];
                if self.armed & flag != 0 {
                    self.clear_flag(flag);
                }
                self.rearm_timer();
            }
            0x17 => self.tcr1 = v,
            0x18 => self.enables = v,
            0x10 => self.rmcr = v,
            0x11 => {
                if v & TE != 0 && self.trcsr & TE == 0 {
                    self.te_since = now;
                    // a preamble of nine ones goes out before the first byte
                    self.tx_busy_until = self.tx_busy_until.max(now + 9.0 * self.sci_bit_cycles());
                }
                // TE makes P24 an output and RE makes P23 an input; both stay so after the bit is cleared
                if v & TE != 0 {
                    self.ddr[1] |= 0x10;
                }
                if v & RE != 0 {
                    self.ddr[1] &= !0x08;
                }
                self.trcsr = (self.trcsr & 0xE0) | (v & 0x1F);
                if v & RE != 0 {
                    if self.rx_uart.is_none() || self.rx_bit != self.sci_bit_cycles() {
                        self.rx_bit = self.sci_bit_cycles();
                        let mut u = UartRx::new(self.rx_bit);
                        u.cursor = now;
                        self.rx_uart = Some(u);
                    }
                } else {
                    self.rx_uart = None;
                }
                self.update_txd(now);
            }
            0x13 => {
                self.tdr = Some(v);
                self.trcsr &= !TDRE;
                self.start_tx(now);
            }
            _ => {}
        }
    }

    fn start_tx(&mut self, now: f64) {
        let Some(byte) = self.tdr else { return };
        if self.trcsr & TE == 0 {
            return;
        }
        let t = now.max(self.tx_busy_until);
        if t > now {
            return; // still shifting the previous byte; tick() starts this one
        }
        let bit = self.sci_bit_cycles();
        self.tx_busy_until = self.tx.send_frame(t, byte, bit);
        self.tdr = None;
        self.trcsr |= TDRE;
    }

    /// Every clear needs its own status read first.
    fn clear_flag(&mut self, flag: u8) {
        self.flags &= !flag;
        self.armed &= !flag;
    }

    fn rearm_timer(&mut self) {
        let f = self.frc as i64;
        // TOF is set when the counter holds all ones
        let mut c = ((0xFFFF - f - 1) & 0xFFFF) + 1;
        for o in self.ocr {
            c = c.min(((o as i64 - f - 1) & 0xFFFF) + 1);
        }
        self.countdown = c;
    }

    /// `cycles` have passed; `now` is the cycle count after them.
    pub fn tick(&mut self, cycles: u64, now: f64) {
        self.countdown -= cycles as i64;
        if self.countdown > 0 {
            self.frc = self.frc.wrapping_add(cycles as u16);
        } else {
            let old = self.frc as i64;
            for (n, flag) in [OCF1, OCF2, OCF3].into_iter().enumerate() {
                if ((self.ocr[n] as i64 - old - 1) & 0xFFFF) < cycles as i64 {
                    self.flags |= flag;
                }
            }
            if ((0xFFFF - old - 1) & 0xFFFF) < cycles as i64 {
                self.flags |= TOF;
            }
            self.frc = ((old + cycles as i64) & 0xFFFF) as u16;
            self.rearm_timer();
        }
        if self.tdr.is_some() && now >= self.tx_busy_until {
            self.start_tx(now);
        }
        if let Some(uart) = self.rx_uart.as_mut()
            && self.rx.times.last().is_some_and(|&t| t >= uart.cursor)
        {
            for (byte, ok, _t) in uart.poll(&self.rx, now) {
                if self.trcsr & (ORFE | RDRF) == ORFE {
                    continue; // after a framing error nothing more is received until the flag is cleared
                }
                if !ok || self.trcsr & RDRF != 0 {
                    self.trcsr |= ORFE; // framing error or overrun
                    if ok {
                        continue;
                    }
                }
                self.rdr = byte;
                if ok {
                    self.trcsr |= RDRF;
                }
            }
        }
    }

    fn capture(&mut self, n: usize) {
        // the edge came `capture_lag` cycles before the counter's current value
        self.icr[n] = self.frc.wrapping_sub(self.capture_lag);
        self.flags |= [ICF1, ICF2][n];
    }

    /// The capture 1 pin (port 2 bit 0, the crank sensor): captures on the edge IEDG1 picks (1 rising, 0 falling).
    pub fn set_capture1_pin(&mut self, level: u8) {
        let old = self.port2_in & 1;
        let level = (level != 0) as u8;
        self.port2_in = (self.port2_in & !1) | level;
        if old != level && (level == 1) == (self.tcsr_low & 0x02 != 0) {
            self.capture(0);
        }
    }

    /// The capture 2 pin (port 1 bit 0, the distributor's sync sensor): captures on the falling edge.
    pub fn set_capture2_pin(&mut self, level: u8) {
        let old = self.port1_in & 1;
        let level = (level != 0) as u8;
        self.port1_in = (self.port1_in & !1) | level;
        if old == 1 && level == 0 {
            self.capture(1);
        }
    }

    pub fn irq_vector(&self) -> Option<u16> {
        let pending = self.flags & self.enables & 0xDC; // OCF3 never interrupts
        if pending & (ICF1 | ICF2) != 0 {
            return Some(VEC_ICF);
        }
        if pending & (OCF1 | OCF2) != 0 {
            return Some(VEC_OCF);
        }
        if pending & TOF != 0 {
            return Some(VEC_TOF);
        }
        let t = self.trcsr;
        if (t & RIE != 0 && t & (RDRF | ORFE) != 0) || (t & TIE != 0 && t & TDRE != 0) {
            return Some(VEC_SCI);
        }
        None
    }
}
