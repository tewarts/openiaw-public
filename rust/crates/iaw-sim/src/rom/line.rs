//! A serial wire as a list of level changes in CPU cycles, with a UART sender and receiver (the former Python version's
//! sim/serial_line.py).
//!
//! The ECU puts bytes on its TX wire in two ways: bit by bit from port 2 for the 5000 baud ID burst, and from the
//! SCI at 7812.5 baud. Modelling the wire rather than bytes means a receiver at the wrong speed gets what a real
//! adapter would get (framing errors and wrong bytes), not a clean frame.

#[derive(Debug, Clone)]
pub struct Line {
    pub times: Vec<f64>,
    pub levels: Vec<u8>,
    initial: u8,
}

impl Default for Line {
    fn default() -> Self {
        Line { times: Vec::new(), levels: Vec::new(), initial: 1 }
    }
}

impl Line {
    pub fn level_at(&self, t: f64) -> u8 {
        let i = self.times.partition_point(|&x| x <= t);
        if i > 0 { self.levels[i - 1] } else { self.initial }
    }

    pub fn level(&self) -> u8 {
        *self.levels.last().unwrap_or(&self.initial)
    }

    pub fn drive(&mut self, t: f64, level: u8) {
        if level == self.level() {
            return;
        }
        let t = match self.times.last() {
            Some(&last) if t < last => last,
            _ => t,
        };
        self.times.push(t);
        self.levels.push(level);
    }

    /// Start bit, 8 data bits LSB first, one stop bit. Returns the time the frame ends.
    pub fn send_frame(&mut self, t: f64, byte: u8, bit: f64) -> f64 {
        self.drive(t, 0);
        for i in 0..8 {
            self.drive(t + (i + 1) as f64 * bit, byte >> i & 1);
        }
        self.drive(t + 9.0 * bit, 1);
        t + 10.0 * bit
    }

    pub fn next_fall(&self, after: f64) -> Option<f64> {
        let mut i = self.times.partition_point(|&x| x < after);
        while i < self.times.len() {
            let before = if i == 0 { self.initial } else { self.levels[i - 1] };
            if self.levels[i] == 0 && before == 1 {
                return Some(self.times[i]);
            }
            i += 1;
        }
        None
    }

    /// Forgets changes before `before`, keeping the level at that time.
    pub fn prune(&mut self, before: f64) {
        let i = self.times.partition_point(|&x| x < before);
        if i > 1 {
            self.initial = self.levels[i - 2];
            self.times.drain(..i - 1);
            self.levels.drain(..i - 1);
        }
    }
}

/// Samples a Line the way a UART does: waits for a falling edge, then reads each bit at its centre.
#[derive(Debug, Clone)]
pub struct UartRx {
    pub bit: f64,
    pub cursor: f64,
}

impl UartRx {
    pub fn new(bit: f64) -> Self {
        UartRx { bit, cursor: 0.0 }
    }

    /// Frames complete by `now`: (byte, framing ok, time of the stop-bit sample).
    pub fn poll(&mut self, line: &Line, now: f64) -> Vec<(u8, bool, f64)> {
        let mut out = Vec::new();
        loop {
            let Some(start) = line.next_fall(self.cursor) else {
                self.cursor = self.cursor.max(now - self.bit);
                return out;
            };
            let stop_t = start + 9.5 * self.bit;
            if stop_t > now {
                self.cursor = start;
                return out;
            }
            if line.level_at(start + 0.5 * self.bit) != 0 {
                // a glitch, not a start bit
                self.cursor = start + 0.5 * self.bit;
                continue;
            }
            let mut byte = 0u8;
            for i in 0..8 {
                byte |= line.level_at(start + (i as f64 + 1.5) * self.bit) << i;
            }
            let ok = line.level_at(stop_t) == 1;
            out.push((byte, ok, stop_t));
            self.cursor = stop_t;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_round_trips_and_the_wrong_speed_does_not() {
        let mut line = Line::default();
        let end = line.send_frame(100.0, 0x55, 200.0);
        line.send_frame(end, 0xB3, 200.0);
        let mut rx = UartRx::new(200.0);
        let got: Vec<u8> = rx.poll(&line, 10_000.0).iter().map(|f| f.0).collect();
        assert_eq!(got, [0x55, 0xB3]);
        let mut wrong = UartRx::new(128.0);
        let got: Vec<u8> = wrong.poll(&line, 10_000.0).iter().map(|f| f.0).collect();
        assert_ne!(got, [0x55, 0xB3]);
    }
}
