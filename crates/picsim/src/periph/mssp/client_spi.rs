//! SPI client modes of the MSSP, SSPM = 0100 (SS pin control) and 0101 (DS40002043F 28.2.2-28.2.5 p.446-450, SSPxSTAT, SSPxCON1, SSPxCON3 p.491-498;
//! DS40001412H 15.2.4-15.2.6 p.211-214; DS40002343F 31.2.2-31.2.5, the same module). The host is the `[[spi_host]]` script: it drives SCK, SDI and SS of
//! the module directly, with the clock polarity and edge the module is set to; those three pins, their PPS selections and TRIS are not looked at. SDO
//! is put on its pin on the PIC18 core.
//!
//! Sourced rules:
//! * Bits are shifted MSb first with the clock of the host. With the eighth the byte moves to SSPxBUF, BF and SSPxIF are set, at the last trailing edge
//!   for both values of CKE (Figures 28-7, 28-8). BF still set: SSPOV is set, SSPxBUF is updated only with BOEN = 1 (SSPxCON3 and its note).
//! * A write to SSPxBUF also loads the shift register. While a byte is shifting it is ignored and sets WCOL (28.2 p.444): from the first clock edge with
//!   CKE = 0, from the falling edge of SS with CKE = 1 (Figures 28-7, 28-8).
//! * Without a write the module sends the byte it received before (28.2.3 p.446).
//! * SSPM = 0100: SS high clears the bit counter, the clock is ignored and SDO floats; SS falling copies SSPxBUF into the shift register (28.2.4 p.447,
//!   Figure 28-6). SSPEN = 0 clears the bit counter too, and BF.
//! * The shift register needs no clock of the part: bytes arrive in Sleep and SSPxIF wakes it (28.2.5 p.450).
//!
//! Assumptions:
//! * `[A194]` The script runs only while SSPEN = 1 in one of the two modes, from its `at` on. Switching the module off drops the operation in flight, the rest
//!   waits for the next enable; the level of SS stays. `select` takes half a clock period, `release` one, with SS rising in its middle.
//! * `[A195]` With CKE = 0 a write is good again from SSPxIF on (28.2: a collision needs a byte in transmission; Figure 28-7 draws the detection active until
//!   SS rises), with CKE = 1 until the next clock edge.
//! * `[A196]` SSPOV does not keep a later byte out of SSPxBUF once BF is clear. SSPxIF is set for a byte that overflows. Enabling the module copies SSPxBUF into
//!   the shift register, as SS falling does.
//! * `[A197]` SDO changes one Fosc period after its clock edge.

use super::Mssp;
use crate::log::Log;
use std::collections::{BTreeSet, VecDeque};

/// One thing the external SPI host does (`[[spi_host]]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpiOp {
    /// SS low, SS high.
    Select,
    Release,
    /// The first `n` (1 to 8) bits of a byte, MSb first.
    Bits(u8, u8),
    /// Nothing for so many cycles.
    Wait(u64),
}

/// An external SPI host that talks to the MSSP in client mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpiHost {
    pub ops: VecDeque<SpiOp>,
    /// SCK period in instruction cycles.
    pub period: u64,
    /// The script does not start before this instruction cycle.
    pub at: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Ph {
    #[default]
    Op,
    SsHigh,
    /// The first and the second clock edge of the top bit of `.0`, `.1` bits to go.
    Lead(u8, u8),
    Trail(u8, u8),
}

#[derive(Clone, Default)]
pub(super) struct ClientSpi {
    pub host: Option<SpiHost>,
    ph: Ph,
    due: Option<u64>,
    armed: bool,
    /// The level the host gives SS.
    ss_low: bool,
    /// The shift register, the bits shifted and what they sent, the cycle of the first edge.
    sr: u8,
    count: u8,
    out: u8,
    start: u64,
    /// A write to SSPxBUF collides.
    shifting: bool,
}

impl ClientSpi {
    pub fn due(&self) -> Option<u64> {
        self.due
    }
    pub fn armed(&self) -> bool {
        self.armed
    }
    pub fn stop(&mut self) {
        *self = ClientSpi { host: self.host.take(), ss_low: self.ss_low, ..Default::default() };
    }
}

pub(super) fn mode(sspm: u8) -> bool {
    matches!(sspm, 4 | 5)
}

impl Mssp {
    /// A script that is replaced ends at once; the new one starts when the module is next enabled.
    pub fn set_spi_host(&mut self, h: Option<SpiHost>) {
        self.sc.stop();
        self.sc.host = h;
    }
    /// The host and the level it gives SS, for a peripheral block that replaces this one.
    pub fn move_spi_host(&mut self, old: &mut Mssp) {
        self.sc.host = old.sc.host.take();
        self.sc.ss_low = old.sc.ss_low;
    }
    /// The next clock edge of the host, which also comes in Sleep.
    pub fn spi_client_due(&self) -> Option<u64> {
        self.sc.due()
    }
    /// SPI client mode: SCK is an input.
    pub fn spi_client_on(&self, m: &[u8]) -> bool {
        self.en(m) && mode(m[self.con1] & 15)
    }
    /// SPI client mode with SS pin control and SS high: nothing drives SDO.
    pub fn sdo_floats(&self, m: &[u8]) -> bool {
        self.spi_client_on(m) && !self.selected(m)
    }

    fn selected(&self, m: &[u8]) -> bool {
        self.sc.ss_low || m[self.con1] & 15 == 5
    }
    fn cke(&self, m: &[u8]) -> bool {
        m[self.stat] & 0x40 != 0
    }
    fn sdo(&mut self, t: u64, level: bool) {
        self.wire_at(4 * t + 1, false, level); // [A197]
    }

    /// SSPxBUF into the shift register, no bits shifted: SS falling, or the module switched on.
    fn spi_begin(&mut self, m: &[u8], t: u64) {
        self.sc.sr = m[self.buf];
        self.sc.count = 0;
        self.sc.out = 0;
        self.sc.shifting = self.cke(m) && self.sc.ss_low;
        if self.cke(m) {
            self.sdo(t, self.sc.sr & 0x80 != 0);
        }
    }

    pub(super) fn spi_client_arm(&mut self, m: &[u8], now: u64) {
        if !self.sc.armed {
            self.spi_begin(m, now);
            if let Some(h) = &self.sc.host {
                self.sc.armed = true;
                self.sc.due = Some(h.at.max(now));
            }
        }
    }

    /// A write to SSPxBUF in client mode.
    pub(super) fn spi_client_write(&mut self, m: &mut [u8], v: u8, now: u64) {
        if self.sc.shifting {
            m[self.con1] |= 0x80; // WCOL
            return;
        }
        m[self.buf] = v;
        self.sc.sr = v;
        if self.cke(m) && self.selected(m) {
            self.sdo(now, v & 0x80 != 0);
        }
    }

    /// Everything the host does up to cycle `now`.
    pub fn spi_client_sync(&mut self, m: &mut [u8], now: u64, ev: &mut Vec<u64>, log: &mut Log<(u8, u64, u8)>, notes: &mut BTreeSet<String>) {
        if !self.spi_client_on(m) {
            return;
        }
        if self.sc.host.is_none() {
            notes.insert(format!("MSSP{} SPI client mode is modelled only with an [[spi_host]] stimulus (SCK, SDI and SS are not read from the pins); nothing clocks it", self.num));
        }
        if self.cke(m) && m[self.con1] & 15 == 5 {
            notes.insert(format!("MSSP{} SPI client mode with CKE = 1 needs SS pin control, SSPM = 0100 (DS40002043F 28.2.4 note 2); it runs without", self.num));
        }
        if m[self.stat] & 0x80 != 0 {
            notes.insert(format!("MSSP{} SMP must be 0 in SPI client mode (DS40002043F 28.2.4 note 3); ignored", self.num));
        }
        while let Some(t) = self.sc.due
            && t <= now
        {
            self.sc.due = None;
            self.spi_client_step(m, t, ev, log);
        }
    }

    fn spi_client_step(&mut self, m: &mut [u8], t: u64, ev: &mut Vec<u64>, log: &mut Log<(u8, u64, u8)>) {
        let Some(h) = self.sc.host.as_mut() else { return };
        let period = h.period.max(2);
        let half = period / 2;
        let (ph, d) = match self.sc.ph {
            Ph::Op => {
                let Some(op) = h.ops.pop_front() else { return };
                match op {
                    SpiOp::Select => {
                        let was = std::mem::replace(&mut self.sc.ss_low, true);
                        if !was && m[self.con1] & 15 == 4 {
                            self.spi_begin(m, t);
                        }
                        (Ph::Op, half)
                    }
                    SpiOp::Release => (Ph::SsHigh, half),
                    SpiOp::Bits(b, n) => (Ph::Lead(b, n), half),
                    SpiOp::Wait(n) => (Ph::Op, n),
                }
            }
            Ph::SsHigh => {
                self.sc.ss_low = false;
                if m[self.con1] & 15 == 4 {
                    self.sc.count = 0;
                    self.sc.out = 0;
                    self.sc.shifting = false;
                }
                (Ph::Op, period - half)
            }
            Ph::Lead(b, n) => {
                if self.selected(m) {
                    if self.sc.count == 0 {
                        self.sc.start = t;
                    }
                    self.sc.shifting = true;
                    self.sc.out = self.sc.out << 1 | self.sc.sr >> 7;
                    if !self.cke(m) {
                        self.sdo(t, self.sc.sr & 0x80 != 0);
                    }
                }
                (Ph::Trail(b, n), period - half)
            }
            Ph::Trail(b, n) => {
                if self.selected(m) {
                    self.sc.sr = self.sc.sr << 1 | b >> 7;
                    self.sc.count += 1;
                    if self.sc.count == 8 {
                        self.spi_client_byte(m, t, ev, log);
                    }
                    if self.cke(m) {
                        self.sdo(t, self.sc.sr & 0x80 != 0);
                    }
                }
                if n > 1 { (Ph::Lead(b << 1, n - 1), half) } else { (Ph::Op, 0) }
            }
        };
        self.sc.ph = ph;
        self.sc.due = Some(t.saturating_add(d));
    }

    /// The eighth bit is in.
    fn spi_client_byte(&mut self, m: &mut [u8], t: u64, ev: &mut Vec<u64>, log: &mut Log<(u8, u64, u8)>) {
        log.push((self.num, self.sc.start, self.sc.out));
        self.sc.count = 0;
        self.sc.out = 0;
        self.sc.shifting = false;
        let full = m[self.stat] & 1 != 0;
        if full {
            m[self.con1] |= 0x40; // SSPOV
        }
        if !full || m[self.con3] & 0x10 != 0 {
            m[self.buf] = self.sc.sr;
        }
        m[self.stat] |= 1;
        self.sspif.set_in(m);
        ev.push(t);
    }
}
