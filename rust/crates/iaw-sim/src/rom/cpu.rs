//! MC6801/6803 CPU core with exact cycle counts and interrupts, for running whole early-IAW ROMs. Ported from the
//! Python version's sim/cpu6801.py: every instruction returns its 6801 cycle count (the ID burst is timed in
//! software, so the counts must be exact), interrupts and NMI are taken between instructions, WAI waits, DAA is
//! real, and the HD6303-only opcodes are refused because a 6801 ROM never uses them.

pub const VEC_SCI: u16 = 0xFFF0;
pub const VEC_TOF: u16 = 0xFFF2;
pub const VEC_OCF: u16 = 0xFFF4;
pub const VEC_ICF: u16 = 0xFFF6;
pub const VEC_SWI: u16 = 0xFFFA;
pub const VEC_NMI: u16 = 0xFFFC;
pub const VEC_RESET: u16 = 0xFFFE;

/// What the CPU sees: memory and I/O, with the cycle count at the access, and the highest pending IRQ vector.
pub trait Bus {
    fn read(&mut self, addr: u16, cycle: u64) -> u8;
    fn write(&mut self, addr: u16, value: u8, cycle: u64);
    /// An opcode or operand fetch: code never runs from I/O space.
    fn fetch(&self, addr: u16) -> u8;
    fn irq_vector(&self) -> Option<u16>;
}

#[derive(Debug, thiserror::Error)]
#[error("illegal opcode {op:02X} at {pc:04X}")]
pub struct IllegalOpcode {
    pub op: u8,
    pub pc: u16,
}

/// 6801 cycle counts (MC6801 data sheet). 0 marks an opcode the 6801 does not have.
pub static CYCLES: [u8; 256] = build_cycles();

const fn build_cycles() -> [u8; 256] {
    let mut c = [0u8; 256];
    let pairs: [(usize, u8); 36] = [
        (0x01, 2), (0x04, 3), (0x05, 3), (0x06, 2), (0x07, 2), (0x08, 3), (0x09, 3), (0x0A, 2), (0x0B, 2),
        (0x0C, 2), (0x0D, 2), (0x0E, 2), (0x0F, 2), (0x10, 2), (0x11, 2), (0x16, 2), (0x17, 2), (0x19, 2),
        (0x1B, 2), (0x30, 3), (0x31, 3), (0x32, 4), (0x33, 4), (0x34, 3), (0x35, 3), (0x36, 3), (0x37, 3),
        (0x38, 5), (0x39, 5), (0x3A, 3), (0x3B, 10), (0x3C, 4), (0x3D, 10), (0x3E, 9), (0x3F, 12), (0x01, 2),
    ];
    let mut i = 0;
    while i < pairs.len() {
        c[pairs[i].0] = pairs[i].1;
        i += 1;
    }
    let mut op = 0x20;
    while op < 0x30 {
        c[op] = 3;
        op += 1;
    }
    let rmw: [usize; 11] = [0x0, 0x3, 0x4, 0x6, 0x7, 0x8, 0x9, 0xA, 0xC, 0xD, 0xF];
    i = 0;
    while i < rmw.len() {
        c[0x40 + rmw[i]] = 2;
        c[0x50 + rmw[i]] = 2;
        c[0x60 + rmw[i]] = 6;
        c[0x70 + rmw[i]] = 6;
        i += 1;
    }
    c[0x6E] = 3;
    c[0x7E] = 3;
    // (base, 8-bit op, SUBD/ADDD/CPX, LDD/LDS/LDX, STS/STD/STX)
    let modes: [(usize, u8, u8, u8, u8); 4] = [(0x80, 2, 4, 3, 0), (0x90, 3, 5, 4, 4), (0xA0, 4, 6, 5, 5), (0xB0, 4, 6, 5, 5)];
    let acc_ops: [usize; 10] = [0x0, 0x1, 0x2, 0x4, 0x5, 0x6, 0x8, 0x9, 0xA, 0xB];
    let mut m = 0;
    while m < 4 {
        let (base, acc, w16, ldw, stw) = modes[m];
        i = 0;
        while i < acc_ops.len() {
            c[base + acc_ops[i]] = acc;
            c[base + 0x40 + acc_ops[i]] = acc;
            i += 1;
        }
        if base != 0x80 {
            c[base + 0x7] = acc;
            c[base + 0x47] = acc;
        }
        c[base + 0x3] = w16;
        c[base + 0x43] = w16;
        c[base + 0xC] = w16;
        c[base + 0x4C] = ldw;
        c[base + 0xE] = ldw;
        c[base + 0x4E] = ldw;
        if stw != 0 {
            c[base + 0xF] = stw;
            c[base + 0x4D] = stw;
            c[base + 0x4F] = stw;
        }
        m += 1;
    }
    c[0x8D] = 6;
    c[0x9D] = 5;
    c[0xAD] = 6;
    c[0xBD] = 6;
    c
}

#[derive(Debug, Clone, Default)]
pub struct Cpu {
    pub a: u8,
    pub b: u8,
    pub x: u16,
    pub sp: u16,
    pub pc: u16,
    pub c: u8,
    pub v: u8,
    pub z: u8,
    pub n: u8,
    pub h: u8,
    pub i: u8,
    pub cycles: u64,
    pub waiting: bool,
    pub nmi_pending: bool,
}

impl Cpu {
    pub fn new() -> Self {
        Cpu { sp: 0x00FF, i: 1, ..Default::default() }
    }

    fn rd<B: Bus>(&self, bus: &mut B, a: u16) -> u8 {
        bus.read(a, self.cycles)
    }
    fn wr<B: Bus>(&self, bus: &mut B, a: u16, v: u8) {
        bus.write(a, v, self.cycles);
    }
    fn rw<B: Bus>(&self, bus: &mut B, a: u16) -> u16 {
        (self.rd(bus, a) as u16) << 8 | self.rd(bus, a.wrapping_add(1)) as u16
    }
    fn ww<B: Bus>(&self, bus: &mut B, a: u16, v: u16) {
        self.wr(bus, a, (v >> 8) as u8);
        self.wr(bus, a.wrapping_add(1), v as u8);
    }
    fn fetch<B: Bus>(&mut self, bus: &B) -> u8 {
        let v = bus.fetch(self.pc);
        self.pc = self.pc.wrapping_add(1);
        v
    }
    fn fetchw<B: Bus>(&mut self, bus: &B) -> u16 {
        let hi = self.fetch(bus) as u16;
        hi << 8 | self.fetch(bus) as u16
    }
    fn push<B: Bus>(&mut self, bus: &mut B, v: u8) {
        self.wr(bus, self.sp, v);
        self.sp = self.sp.wrapping_sub(1);
    }
    fn pull<B: Bus>(&mut self, bus: &mut B) -> u8 {
        self.sp = self.sp.wrapping_add(1);
        self.rd(bus, self.sp)
    }
    fn pushw<B: Bus>(&mut self, bus: &mut B, v: u16) {
        self.push(bus, v as u8);
        self.push(bus, (v >> 8) as u8);
    }
    fn pullw<B: Bus>(&mut self, bus: &mut B) -> u16 {
        let h = self.pull(bus) as u16;
        h << 8 | self.pull(bus) as u16
    }

    pub fn d(&self) -> u16 {
        (self.a as u16) << 8 | self.b as u16
    }
    fn set_d(&mut self, v: u16) {
        self.a = (v >> 8) as u8;
        self.b = v as u8;
    }
    pub fn ccr(&self) -> u8 {
        0xC0 | self.h << 5 | self.i << 4 | self.n << 3 | self.z << 2 | self.v << 1 | self.c
    }
    fn set_ccr(&mut self, v: u8) {
        self.h = v >> 5 & 1;
        self.i = v >> 4 & 1;
        self.n = v >> 3 & 1;
        self.z = v >> 2 & 1;
        self.v = v >> 1 & 1;
        self.c = v & 1;
    }
    fn nz8(&mut self, r: u8) {
        self.n = r >> 7;
        self.z = (r == 0) as u8;
    }
    fn nz16(&mut self, r: u16) {
        self.n = (r >> 15) as u8;
        self.z = (r == 0) as u8;
    }

    // ---- reset and interrupts
    pub fn reset<B: Bus>(&mut self, bus: &mut B) {
        self.i = 1;
        self.waiting = false;
        self.nmi_pending = false;
        self.pc = self.rw(bus, VEC_RESET);
    }

    fn enter<B: Bus>(&mut self, bus: &mut B, vector: u16) -> u64 {
        if !self.waiting {
            // WAI already stacked the registers
            self.pushw(bus, self.pc);
            self.pushw(bus, self.x);
            self.push(bus, self.a);
            self.push(bus, self.b);
            self.push(bus, self.ccr());
        }
        self.waiting = false;
        self.i = 1;
        self.pc = self.rw(bus, vector);
        12
    }

    fn service_interrupts<B: Bus>(&mut self, bus: &mut B) -> u64 {
        if self.nmi_pending {
            self.nmi_pending = false;
            return self.enter(bus, VEC_NMI);
        }
        if self.i == 0
            && let Some(vec) = bus.irq_vector()
        {
            return self.enter(bus, vec);
        }
        0
    }

    // ---- ALU
    fn add8(&mut self, a: u8, b: u8, c: u8) -> u8 {
        let r = a as u16 + b as u16 + c as u16;
        self.h = (((a & 0xF) + (b & 0xF) + c) >> 4) & 1;
        let r8 = r as u8;
        self.v = (((a ^ r8) & (b ^ r8) & 0x80) != 0) as u8;
        self.c = (r >> 8 & 1) as u8;
        self.nz8(r8);
        r8
    }
    fn sub8(&mut self, a: u8, b: u8, c: u8) -> u8 {
        let r = a as i16 - b as i16 - c as i16;
        let r8 = r as u8;
        self.v = (((a ^ b) & (a ^ r8) & 0x80) != 0) as u8;
        self.c = (r < 0) as u8;
        self.nz8(r8);
        r8
    }
    fn add16(&mut self, a: u16, b: u16) -> u16 {
        let r = a as u32 + b as u32;
        let r16 = r as u16;
        self.v = (((a ^ r16) & (b ^ r16) & 0x8000) != 0) as u8;
        self.c = (r >> 16 & 1) as u8;
        self.nz16(r16);
        r16
    }
    fn sub16(&mut self, a: u16, b: u16) -> u16 {
        let r = a as i32 - b as i32;
        let r16 = r as u16;
        self.v = (((a ^ b) & (a ^ r16) & 0x8000) != 0) as u8;
        self.c = (r < 0) as u8;
        self.nz16(r16);
        r16
    }
    fn ea<B: Bus>(&mut self, bus: &B, mode: u8) -> u16 {
        match mode {
            1 => self.fetch(bus) as u16,
            2 => self.x.wrapping_add(self.fetch(bus) as u16),
            _ => self.fetchw(bus),
        }
    }
    /// The read-modify-write group; None for TST (nothing written back).
    fn rmw(&mut self, op: u8, v: u8) -> Result<Option<u8>, IllegalOpcode> {
        let r = match op {
            0x0 => {
                let r = v.wrapping_neg();
                self.c = (r != 0) as u8;
                self.v = (r == 0x80) as u8;
                self.nz8(r);
                r
            }
            0x3 => {
                let r = !v;
                self.c = 1;
                self.v = 0;
                self.nz8(r);
                r
            }
            0x4 => {
                self.c = v & 1;
                let r = v >> 1;
                self.nz8(r);
                self.v = self.n ^ self.c;
                r
            }
            0x6 => {
                let r = (v >> 1) | (self.c << 7);
                self.c = v & 1;
                self.nz8(r);
                self.v = self.n ^ self.c;
                r
            }
            0x7 => {
                self.c = v & 1;
                let r = (v >> 1) | (v & 0x80);
                self.nz8(r);
                self.v = self.n ^ self.c;
                r
            }
            0x8 => {
                self.c = v >> 7;
                let r = v << 1;
                self.nz8(r);
                self.v = self.n ^ self.c;
                r
            }
            0x9 => {
                let r = (v << 1) | self.c;
                self.c = v >> 7;
                self.nz8(r);
                self.v = self.n ^ self.c;
                r
            }
            0xA => {
                let r = v.wrapping_sub(1);
                self.v = (v == 0x80) as u8;
                self.nz8(r);
                r
            }
            0xC => {
                let r = v.wrapping_add(1);
                self.v = (v == 0x7F) as u8;
                self.nz8(r);
                r
            }
            0xD => {
                self.nz8(v);
                self.v = 0;
                self.c = 0;
                return Ok(None);
            }
            0xF => {
                self.n = 0;
                self.z = 1;
                self.v = 0;
                self.c = 0;
                0
            }
            _ => return Err(IllegalOpcode { op, pc: self.pc }),
        };
        Ok(Some(r))
    }
    fn branch<B: Bus>(&mut self, bus: &B, op: u8) {
        let off = self.fetch(bus) as i8 as i16;
        let (c, z, n, v) = (self.c != 0, self.z != 0, self.n != 0, self.v != 0);
        let taken = match op {
            0x20 => true,
            0x21 => false,
            0x22 => !(c || z),
            0x23 => c || z,
            0x24 => !c,
            0x25 => c,
            0x26 => !z,
            0x27 => z,
            0x28 => !v,
            0x29 => v,
            0x2A => !n,
            0x2B => n,
            0x2C => !(n ^ v),
            0x2D => n ^ v,
            0x2E => !(z || (n ^ v)),
            _ => z || (n ^ v),
        };
        if taken {
            self.pc = self.pc.wrapping_add(off as u16);
        }
    }

    // ---- execution
    /// Runs one instruction (or one interrupt entry, or one idle WAI cycle) and returns the cycles used.
    pub fn step<B: Bus>(&mut self, bus: &mut B) -> Result<u64, IllegalOpcode> {
        if self.nmi_pending || self.i == 0 {
            let taken = self.service_interrupts(bus);
            if taken > 0 {
                self.cycles += taken;
                return Ok(taken);
            }
        }
        if self.waiting {
            self.cycles += 1;
            return Ok(1);
        }
        let pc0 = self.pc;
        let op = self.fetch(bus);
        let cyc = CYCLES[op as usize] as u64;
        if cyc == 0 {
            return Err(IllegalOpcode { op, pc: pc0 });
        }
        self.cycles += cyc;
        let (hi, lo) = (op >> 4, op & 0xF);
        if hi >= 8 {
            self.memop(bus, op, hi, lo)?;
            return Ok(cyc);
        }
        if (0x20..=0x2F).contains(&op) {
            self.branch(bus, op);
            return Ok(cyc);
        }
        if hi == 4 || hi == 5 {
            let v = if hi == 4 { self.a } else { self.b };
            if let Some(r) = self.rmw(lo, v)? {
                if hi == 4 {
                    self.a = r;
                } else {
                    self.b = r;
                }
            }
            return Ok(cyc);
        }
        if hi == 6 || hi == 7 {
            let a = if hi == 6 { self.x.wrapping_add(self.fetch(bus) as u16) } else { self.fetchw(bus) };
            if lo == 0xE {
                self.pc = a;
                return Ok(cyc);
            }
            let v = self.rd(bus, a);
            if let Some(r) = self.rmw(lo, v)? {
                self.wr(bus, a, r);
            }
            return Ok(cyc);
        }
        self.inherent(bus, op, pc0)?;
        Ok(cyc)
    }

    fn inherent<B: Bus>(&mut self, bus: &mut B, op: u8, pc0: u16) -> Result<(), IllegalOpcode> {
        match op {
            0x01 => {}
            0x04 => {
                self.c = self.b & 1;
                let r = self.d() >> 1;
                self.set_d(r);
                self.nz16(r);
                self.v = self.c;
            }
            0x05 => {
                let r = (self.d() as u32) << 1;
                self.c = (r >> 16 & 1) as u8;
                let r = r as u16;
                self.set_d(r);
                self.nz16(r);
                self.v = self.n ^ self.c;
            }
            0x06 => self.set_ccr(self.a),
            0x07 => self.a = self.ccr(),
            0x08 => {
                self.x = self.x.wrapping_add(1);
                self.z = (self.x == 0) as u8;
            }
            0x09 => {
                self.x = self.x.wrapping_sub(1);
                self.z = (self.x == 0) as u8;
            }
            0x0A => self.v = 0,
            0x0B => self.v = 1,
            0x0C => self.c = 0,
            0x0D => self.c = 1,
            0x0E => self.i = 0,
            0x0F => self.i = 1,
            0x10 => self.a = self.sub8(self.a, self.b, 0),
            0x11 => {
                self.sub8(self.a, self.b, 0);
            }
            0x16 => {
                self.b = self.a;
                self.nz8(self.b);
                self.v = 0;
            }
            0x17 => {
                self.a = self.b;
                self.nz8(self.a);
                self.v = 0;
            }
            0x19 => {
                let a = self.a;
                let mut adj = 0u16;
                if self.h != 0 || (a & 0x0F) > 9 {
                    adj |= 0x06;
                }
                if self.c != 0 || a > 0x99 {
                    adj |= 0x60;
                }
                let r = a as u16 + adj;
                self.c = (self.c != 0 || r > 0xFF) as u8;
                self.a = r as u8;
                self.nz8(self.a);
            }
            0x1B => self.a = self.add8(self.a, self.b, 0),
            0x30 => self.x = self.sp.wrapping_add(1),
            0x31 => self.sp = self.sp.wrapping_add(1),
            0x32 => self.a = self.pull(bus),
            0x33 => self.b = self.pull(bus),
            0x34 => self.sp = self.sp.wrapping_sub(1),
            0x35 => self.sp = self.x.wrapping_sub(1),
            0x36 => self.push(bus, self.a),
            0x37 => self.push(bus, self.b),
            0x38 => self.x = self.pullw(bus),
            0x39 => self.pc = self.pullw(bus),
            0x3A => self.x = self.x.wrapping_add(self.b as u16),
            0x3B => {
                let ccr = self.pull(bus);
                self.set_ccr(ccr);
                self.b = self.pull(bus);
                self.a = self.pull(bus);
                self.x = self.pullw(bus);
                self.pc = self.pullw(bus);
            }
            0x3C => self.pushw(bus, self.x),
            0x3D => {
                let r = self.a as u16 * self.b as u16;
                self.set_d(r);
                self.c = (r >> 7 & 1) as u8;
            }
            0x3E => {
                self.pushw(bus, self.pc);
                self.pushw(bus, self.x);
                self.push(bus, self.a);
                self.push(bus, self.b);
                self.push(bus, self.ccr());
                self.waiting = true;
            }
            0x3F => {
                self.cycles -= 12;
                let c = self.enter(bus, VEC_SWI);
                self.cycles += c;
            }
            _ => return Err(IllegalOpcode { op, pc: pc0 }),
        }
        Ok(())
    }

    fn memop<B: Bus>(&mut self, bus: &mut B, op: u8, hi: u8, lo: u8) -> Result<(), IllegalOpcode> {
        let mode = (hi - 8) & 3;
        let acc_b = hi >= 0xC;
        if lo == 0x3 || lo == 0xC || lo == 0xE {
            // 16-bit: SUBD/ADDD, CPX/LDD, LDS/LDX
            let v = if mode == 0 {
                self.fetchw(bus)
            } else {
                let a = self.ea(bus, mode);
                self.rw(bus, a)
            };
            if lo == 3 {
                let r = if acc_b { self.add16(self.d(), v) } else { self.sub16(self.d(), v) };
                self.set_d(r);
            } else if lo == 0xC {
                if acc_b {
                    self.set_d(v);
                    self.nz16(v);
                    self.v = 0;
                } else {
                    self.sub16(self.x, v);
                }
            } else {
                if acc_b {
                    self.x = v;
                } else {
                    self.sp = v;
                }
                self.nz16(v);
                self.v = 0;
            }
            return Ok(());
        }
        if lo == 0xD {
            if op == 0x8D {
                let off = self.fetch(bus) as i8 as i16;
                self.pushw(bus, self.pc);
                self.pc = self.pc.wrapping_add(off as u16);
                return Ok(());
            }
            let a = self.ea(bus, mode);
            if !acc_b {
                // JSR
                self.pushw(bus, self.pc);
                self.pc = a;
                return Ok(());
            }
            let v = self.d(); // STD
            self.ww(bus, a, v);
            self.nz16(v);
            self.v = 0;
            return Ok(());
        }
        if lo == 0xF {
            let a = self.ea(bus, mode);
            let v = if acc_b { self.x } else { self.sp };
            self.ww(bus, a, v);
            self.nz16(v);
            self.v = 0;
            return Ok(());
        }
        let v = if mode == 0 {
            self.fetch(bus)
        } else {
            let a = self.ea(bus, mode);
            if lo == 0x7 {
                let r = if acc_b { self.b } else { self.a };
                self.wr(bus, a, r);
                self.nz8(r);
                self.v = 0;
                return Ok(());
            }
            self.rd(bus, a)
        };
        let mut r = if acc_b { self.b } else { self.a };
        match lo {
            0x0 => r = self.sub8(r, v, 0),
            0x1 => {
                self.sub8(r, v, 0);
                return Ok(());
            }
            0x2 => r = self.sub8(r, v, self.c),
            0x4 => {
                r &= v;
                self.nz8(r);
                self.v = 0;
            }
            0x5 => {
                self.nz8(r & v);
                self.v = 0;
                return Ok(());
            }
            0x6 => {
                r = v;
                self.nz8(r);
                self.v = 0;
            }
            0x8 => {
                r ^= v;
                self.nz8(r);
                self.v = 0;
            }
            0x9 => r = self.add8(r, v, self.c),
            0xA => {
                r |= v;
                self.nz8(r);
                self.v = 0;
            }
            0xB => r = self.add8(r, v, 0),
            _ => return Err(IllegalOpcode { op, pc: self.pc.wrapping_sub(2) }),
        }
        if acc_b {
            self.b = r;
        } else {
            self.a = r;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Ram(Vec<u8>);
    impl Bus for Ram {
        fn read(&mut self, a: u16, _c: u64) -> u8 {
            self.0[a as usize]
        }
        fn write(&mut self, a: u16, v: u8, _c: u64) {
            self.0[a as usize] = v;
        }
        fn fetch(&self, a: u16) -> u8 {
            self.0[a as usize]
        }
        fn irq_vector(&self) -> Option<u16> {
            None
        }
    }

    #[test]
    fn cycle_counts() {
        // LDAA #1 (2), STAA $80 (3), LDD $80 (4), JSR $0100 (6) -> RTS (5), DEX (3), BNE (3), MUL (10)
        let prog = [0x86, 0x01, 0x97, 0x80, 0xDC, 0x80, 0xBD, 0x01, 0x00, 0x09, 0x26, 0x00, 0x3D];
        let mut ram = Ram(vec![0; 0x10000]);
        ram.0[0x2000..0x2000 + prog.len()].copy_from_slice(&prog);
        ram.0[0x0100] = 0x39;
        let mut cpu = Cpu::new();
        cpu.pc = 0x2000;
        cpu.x = 5;
        let got: Vec<u64> = (0..8).map(|_| cpu.step(&mut ram).unwrap()).collect();
        assert_eq!(got, [2, 3, 4, 6, 5, 3, 3, 10]);
    }

    #[test]
    fn flags_and_daa() {
        let mut cpu = Cpu::new();
        assert_eq!(cpu.add8(0x7F, 0x01, 0), 0x80);
        assert_eq!((cpu.v, cpu.n, cpu.c), (1, 1, 0));
        assert_eq!(cpu.sub8(0x00, 0x01, 0), 0xFF);
        assert_eq!(cpu.c, 1);
        // 0x19 + 0x28 = 0x41, DAA -> 0x47
        let mut ram = Ram(vec![0; 0x10000]);
        ram.0[0..3].copy_from_slice(&[0x8B, 0x28, 0x19]);
        cpu = Cpu::new();
        cpu.a = 0x19;
        cpu.step(&mut ram).unwrap();
        cpu.step(&mut ram).unwrap();
        assert_eq!(cpu.a, 0x47);
        // 0x45 + 0x45 = 0x8A with no half carry: DAA adds only 6 (data sheet DAA table)
        ram.0[0..3].copy_from_slice(&[0x8B, 0x45, 0x19]);
        cpu = Cpu::new();
        cpu.a = 0x45;
        cpu.step(&mut ram).unwrap();
        cpu.step(&mut ram).unwrap();
        assert_eq!((cpu.a, cpu.c), (0x90, 0));
        // 0x99 + 0x01 = 0x9A: DAA gives 0x00 with carry
        ram.0[0..3].copy_from_slice(&[0x8B, 0x01, 0x19]);
        cpu = Cpu::new();
        cpu.a = 0x99;
        cpu.step(&mut ram).unwrap();
        cpu.step(&mut ram).unwrap();
        assert_eq!((cpu.a, cpu.c), (0x00, 1));
        assert_eq!(CYCLES[0x18], 0, "HD6303 XGDX is refused");
    }
}
