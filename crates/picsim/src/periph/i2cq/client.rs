//! Client modes of the PIC18-Q41 I2C module (DS40002214G 36.4.1 p.622-642, registers 36.5): MODE 000 (four 7-bit addresses), 001 (two, masked),
//! 010 (two 10-bit addresses) and 011 (one, masked). The bus is driven by the `[[i2c_host]]` script, byte level: the edges have their times but
//! nothing is put on the pins. Not modelled: multi-host modes, bus time-out (a note when I2CxBTOC selects a clock), collisions, wake-up from Sleep.
//!
//! What happens on which SCL edge (Figures 36-9, 36-10, 36-13 to 36-22):
//! * 7th falling: RXBF = 1 holds SCL (CSTR) until RXB is read; with ABD = 1 also for a 10-bit low byte while the high byte is unread
//!   (I2CxCON0 note 6).
//! * 8th falling: a matching address sets SMA (not a 10-bit high byte with R/W = 0), R, ADRIF and goes to ADB0 / ADB1 or RXB (ABD = 1); a data
//!   byte goes to RXB, sets WRIF and D and counts. ADRIE / WRIE hold SCL until the program clears CSTR; TXBE = 1 with a count holds it until
//!   TXB is written. ACKT = 1 from here to the 9th rising edge.
//! * 9th rising: the acknowledge is ACKDT, or ACKCNT for data with a count of 0, and a NACK while TXWE, RXRE, TXU or RXO is set; of a byte the
//!   host read it goes to ACKSTAT (a NACK sets NACKIF).
//! * 9th falling: ACKTIF, CNTIF when the count is 0, NACKIF for a NACK of the module; ACKTIE holds SCL after an ACK; TXB moves into the shift
//!   register, the count goes down (after the look at it: Figure 36-13 sets CNTIF with the last byte, not when the count gets to 0) and D is set.
//! * Start: SCIF. Restart: RSCIF, SMA = 0. Stop: PCIF, SMA = 0.
//! * Every reason to hold SCL has to be answered (I2CxCON0 note 3); CSTR = 0 answers ADRIE, WRIE and ACKTIE only.
//!
//! Assumptions:
//! * `[A188]` SMA stays set after a NACK until the Stop or Restart (Figures 36-13, 36-16, 36-22, I2CxSTAT0; 36.4.1.3.1 step 12 has the NACK clear
//!   it), but the module takes and sends nothing more until then. ACKTIE does not hold SCL after a NACK (text and I2CxPIE note 2; Figure 36-15 does).
//! * `[A189]` I2CxRXIF stays until RXB is read or CLRBF, also after the Stop. I2CxTXIF needs SMA, TXBE and a count, as the text says, so it is also
//!   set while the client receives.
//! * `[A190]` ABD = 1 with RXB still full at an address: nothing holds SCL yet (SMA = 0), so the address is lost with RXO and a NACK.
//! * `[A191]` A byte lost by RXO still counts and sets WRIF. With CSD = 0 and a count of 0 an empty TXB sends FFh without TXU. ACNT loads the byte
//!   into I2CxCNTL (I2CxCNTH stays) and does not count it.
//! * `[A192]` 10 bits: the pair (ADR0/1 or ADR2/3) whose high byte matched has to match the low byte; the read after a Restart needs the same pair,
//!   and any other address forgets it. CNTIF is not set by the high byte with R/W = 0 (SMA is still 0).
//! * `[A193]` EN = 0 or another MODE drops the transfer, SCL and SMA; the script goes on with its next operation when the client is on again.

use super::super::mssp::{HostOp, I2cEv, I2cHost};
use super::I2cQ;
use crate::log::Log;
use crate::mem::DataMem;

/// Why SCL is held low.
const HOLD_RX: u8 = 1;
const HOLD_TX: u8 = 2;
const HOLD_SW: u8 = 4;

const CNTIF: u8 = 0x80;
const ACKTIF: u8 = 0x40;
const WRIF: u8 = 0x10;
const ADRIF: u8 = 8;
const PCIF: u8 = 4;
const RSCIF: u8 = 2;
const SCIF: u8 = 1;
pub(super) const NACKIF: u8 = 0x10;

/// What the next byte of the host is. `Low`: the 10-bit pairs (bit 0 = ADR0/1, bit 1 = ADR2/3) whose high byte matched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Next {
    #[default]
    Data,
    Address,
    Low(u8),
    /// An address the module does not hear: it is not on its pins. [A201]
    Unheard,
}

/// How a byte the host wrote concerns the module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Somebody else's.
    Foreign { addr: bool },
    /// 10-bit high byte with R/W = 0.
    High,
    Address,
    /// `first`: the byte that loads the count (ACNT).
    Data { first: bool },
}

/// The next thing on the bus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Ph {
    #[default]
    Op,
    Restart,
    Stop,
    W7(u8),
    W8(u8),
    W9r(u8, Kind),
    W9f(u8, Kind, bool),
    R8 { b: u8, mine: bool, ack: bool },
    R9r { b: u8, mine: bool, ack: bool },
    R9f { b: u8, mine: bool, ack: bool },
}

#[derive(Clone, Default)]
pub(super) struct Client {
    pub host: Option<I2cHost>,
    ph: Ph,
    due: Option<u64>,
    /// SCL is held: the falling edge it is held from and when the next phase would have come.
    held: Option<(u64, u64)>,
    armed: bool,
    /// Between a Start that the module heard and the Stop.
    pub on_bus: bool,
    hold: u8,
    pub sma: bool,
    pub r: bool,
    pub d: bool,
    pub ackt: bool,
    pub rxo: bool,
    pub txu: bool,
    /// RXB was filled by the client: I2CxRXIF until it is read.
    pub rxif: bool,
    /// The module takes part in the data bytes of this transfer.
    taking: bool,
    next: Next,
    first: bool,
    /// 10 bits: the pairs that matched both bytes of the last address with R/W = 0.
    prior: u8,
    shift: u8,
}

impl Client {
    pub fn cstr(&self) -> bool {
        self.hold != 0
    }
    pub fn busy(&self) -> bool {
        self.due.is_some()
    }
    pub fn sleep(&mut self, d: u64) {
        if let Some(t) = &mut self.due {
            *t += d;
        }
        if let Some((from, plan)) = &mut self.held {
            *from += d;
            *plan += d;
        }
    }

    fn half(&self) -> u64 {
        self.host.as_ref().map_or(1, |h| h.period / 2).max(1)
    }
    fn period(&self) -> u64 {
        self.host.as_ref().map_or(2, |h| h.period).max(2)
    }

    /// The falling edge at `t` is done, `ph` comes `d` cycles later, unless SCL is held.
    fn after(&mut self, t: u64, d: u64, ph: Ph) {
        self.ph = ph;
        if self.hold != 0 {
            self.held = Some((t, t + d));
        } else {
            self.due = Some(t + d);
        }
    }

    /// A reason to hold SCL is gone. With none left SCL rises, at once if its low time is over: the rest moves by the time it was held longer.
    pub fn answer(&mut self, why: u8, now: u64) {
        self.hold &= !why;
        if self.hold == 0
            && let Some((from, plan)) = self.held.take()
        {
            self.due = Some(plan + now.saturating_sub(from + self.half()));
        }
    }
    pub fn rx_read(&mut self, now: u64) {
        self.rxif = false;
        self.answer(HOLD_RX, now);
    }
    pub fn tx_loaded(&mut self, now: u64) {
        self.answer(HOLD_TX, now);
    }
    pub fn cstr_cleared(&mut self, now: u64) {
        self.answer(HOLD_SW, now);
    }

    /// The client listens from now on: the script starts, not before its `at`.
    pub fn arm(&mut self, now: u64) {
        if !self.armed
            && let Some(h) = &self.host
        {
            self.armed = true;
            self.due = Some(h.at.max(now));
        }
    }

    /// Is SCL between a Start and the 8th falling edge of the address (DS80000901 1.3.5)?
    pub fn in_address(&self) -> bool {
        self.next != Next::Data && self.armed && (self.due.is_some() || self.held.is_some())
    }

    /// `[A193]`
    pub fn off(&mut self) {
        *self = Client { host: self.host.take(), rxo: self.rxo, txu: self.txu, ..Default::default() };
    }
}

impl I2cQ {
    pub(super) fn client(&self, m: &DataMem) -> bool {
        self.en(m) && m.mem[self.con0] & 4 == 0
    }

    pub(super) fn client_sync(&mut self, m: &DataMem, now: u64, log: &mut Log<(u8, u64, I2cEv)>) {
        self.csd = m.mem[self.con1] & 1 != 0;
        while let Some(t) = self.cl.due
            && t <= now
        {
            self.cl.due = None;
            self.client_step(m, t, log);
        }
    }

    fn client_step(&mut self, m: &DataMem, t: u64, log: &mut Log<(u8, u64, I2cEv)>) {
        let (period, half) = (self.cl.period(), self.cl.half());
        let stretch = m.mem[self.con1] & 1 == 0; // CSD = 0
        let pie = m.mem[self.pie];
        match self.cl.ph {
            Ph::Op => {
                let Some(op) = self.cl.host.as_mut().and_then(|h| h.ops.pop_front()) else { return };
                match op {
                    HostOp::Start => {
                        self.check = true;
                        self.pirv |= if self.lines.joined { SCIF } else { 0 };
                        self.condition(t, I2cEv::Start, log);
                    }
                    HostOp::Restart => self.cl.after(t, half, Ph::Restart),
                    HostOp::Stop => self.cl.after(t, half, Ph::Stop),
                    HostOp::Write(b) => self.cl.after(t, 7 * period, Ph::W7(b)),
                    HostOp::Read(ack) => {
                        let mine = self.cl.taking && self.cl.r;
                        let b = if mine { self.cl.shift } else { 0xFF };
                        self.cl.after(t, 8 * period, Ph::R8 { b, mine, ack });
                    }
                }
            }
            Ph::Restart => {
                self.pirv |= if self.lines.joined { RSCIF } else { 0 };
                self.condition(t, I2cEv::Restart, log);
            }
            Ph::Stop => {
                self.pirv |= if self.lines.joined { PCIF } else { 0 };
                self.cl.sma = false;
                self.cl.taking = false;
                self.cl.next = Next::Data;
                self.cl.prior = 0;
                if std::mem::take(&mut self.cl.on_bus) || self.lines.joined {
                    self.free_from = Some(t);
                    self.free = false;
                }
                log.push((self.num, t, I2cEv::Stop));
                self.cl.after(t, half, Ph::Op);
            }
            Ph::W7(b) => {
                let ours = match self.cl.next {
                    Next::Data => self.cl.taking && !self.cl.r,
                    Next::Low(_) => m.mem[self.con2] & 0x10 != 0, // ABD = 1: the high byte is still in RXB
                    Next::Address | Next::Unheard => false,
                };
                if ours && self.rxbf && stretch {
                    self.cl.hold |= HOLD_RX;
                }
                self.cl.after(t, period, Ph::W8(b));
            }
            Ph::W8(b) => {
                let kind = self.received(m, b);
                self.cl.ackt = !matches!(kind, Kind::Foreign { .. });
                if stretch {
                    let held = match kind {
                        Kind::Address => pie & ADRIF != 0,
                        Kind::Data { .. } => pie & WRIF != 0,
                        Kind::High | Kind::Foreign { .. } => false,
                    };
                    if held {
                        self.cl.hold |= HOLD_SW;
                    }
                    if kind == Kind::Address && self.cl.r {
                        self.hold_for_data();
                    }
                }
                self.cl.after(t, half, Ph::W9r(b, kind));
            }
            Ph::W9r(b, kind) => {
                self.cl.ackt = false;
                let con1 = m.mem[self.con1];
                let ack = match kind {
                    Kind::Foreign { .. } => false,
                    _ if self.txwe || self.rxre || self.cl.txu || self.cl.rxo => false,
                    Kind::Data { first: false } if self.cnt_v == 0 => con1 & 0x80 == 0, // ACKCNT
                    _ => con1 & 0x40 == 0,                                             // ACKDT
                };
                self.cl.after(t, half, Ph::W9f(b, kind, ack));
            }
            Ph::W9f(b, kind, ack) => {
                let addr = !matches!(kind, Kind::Data { .. } | Kind::Foreign { addr: false });
                log.push((self.num, t, if addr { I2cEv::Addr(b, ack) } else { I2cEv::Write(b, ack) }));
                match kind {
                    Kind::Foreign { .. } => {}
                    Kind::High => {
                        if !ack {
                            self.errv |= NACKIF;
                            self.cl.next = Next::Data;
                        }
                    }
                    Kind::Address | Kind::Data { .. } => {
                        if !ack {
                            self.errv |= NACKIF;
                        }
                        self.ninth_edge(ack, kind == Kind::Address, stretch && pie & ACKTIF != 0);
                    }
                }
                self.cl.after(t, 0, Ph::Op);
            }
            Ph::R8 { b, mine, ack } => {
                self.cl.ackt = mine;
                if mine && stretch {
                    self.hold_for_data();
                }
                self.cl.after(t, half, Ph::R9r { b, mine, ack });
            }
            Ph::R9r { b, mine, ack } => {
                self.cl.ackt = false;
                if mine {
                    self.ackstat = !ack;
                    if !ack {
                        self.errv |= NACKIF;
                    }
                }
                self.cl.after(t, half, Ph::R9f { b, mine, ack });
            }
            Ph::R9f { b, mine, ack } => {
                log.push((self.num, t, I2cEv::Read(b, ack)));
                if mine {
                    self.ninth_edge(ack, false, stretch && pie & ACKTIF != 0);
                }
                self.cl.after(t, 0, Ph::Op);
            }
        }
    }

    /// Start or Restart: every client listens for its address.
    fn condition(&mut self, t: u64, e: I2cEv, log: &mut Log<(u8, u64, I2cEv)>) {
        self.cl.sma = false;
        self.cl.taking = false;
        self.cl.next = if self.lines.joined { Next::Address } else { Next::Unheard };
        if self.lines.joined {
            self.cl.on_bus = true;
            self.free_from = None;
        }
        log.push((self.num, t, e));
        self.cl.after(t, self.cl.half(), Ph::Op);
    }

    /// Nothing to send at an 8th falling edge.
    fn hold_for_data(&mut self) {
        if self.txbe && self.cnt_v != 0 {
            self.cl.hold |= HOLD_TX;
        }
    }

    /// The 9th falling edge of a byte the module took part in.
    fn ninth_edge(&mut self, ack: bool, address: bool, hold: bool) {
        self.pirv |= ACKTIF;
        if self.cnt_v == 0 {
            self.pirv |= CNTIF;
        }
        if !ack {
            self.cl.taking = false; // [A188]
            return;
        }
        if hold {
            self.cl.hold |= HOLD_SW;
        }
        if self.cl.r {
            self.load_shift(address);
        }
    }

    /// TXB into the shift register. `first` = the byte after the address.
    fn load_shift(&mut self, first: bool) {
        self.cl.d = true;
        if self.txbe {
            self.cl.shift = 0xFF;
            if self.csd {
                self.cl.txu = true;
                self.errv |= NACKIF;
                self.txb = 0xFF;
            }
            return;
        }
        self.cl.shift = self.txb;
        self.txbe = true;
        self.count(first, self.txb);
    }

    /// A data byte `b` was moved: count it, or load the count from it (ACNT, first byte).
    pub(super) fn count(&mut self, first: bool, b: u8) {
        if first && self.acnt {
            self.cnt_v = self.cnt_v & 0xFF00 | u16::from(b);
        } else {
            self.cnt_v = self.cnt_v.saturating_sub(1);
        }
    }

    /// The 8th falling edge of a byte the host sent.
    fn received(&mut self, m: &DataMem, b: u8) -> Kind {
        let (mode, abd) = (m.mem[self.con0] & 7, m.mem[self.con2] & 0x10 != 0);
        let reg = |i: usize| m.mem[self.adr[i]];
        let ten = mode & 2 != 0;
        let read = b & 1 != 0;
        match std::mem::take(&mut self.cl.next) {
            Next::Data => {
                if !self.cl.taking || self.cl.r {
                    return Kind::Foreign { addr: false };
                }
                self.cl.d = true;
                self.pirv |= WRIF;
                let first = std::mem::take(&mut self.cl.first);
                self.load_rx(b);
                self.count(first, b);
                Kind::Data { first: first && self.acnt }
            }
            Next::Unheard => Kind::Foreign { addr: true },
            Next::Address if ten => {
                let hits = if mode == 2 { u8::from((b ^ reg(1)) & 0xFE == 0) | u8::from((b ^ reg(3)) & 0xFE == 0) << 1 } else { u8::from((b ^ reg(1)) & reg(3) & 0xFE == 0) };
                let hits = if read { hits & self.cl.prior } else { hits };
                self.cl.prior = if read { hits } else { 0 };
                if hits == 0 {
                    return Kind::Foreign { addr: true };
                }
                self.cl.r = read;
                self.address(abd, 1, b);
                if read {
                    self.selected();
                    Kind::Address
                } else {
                    self.cl.next = Next::Low(hits);
                    Kind::High
                }
            }
            Next::Address => {
                let hit = match mode {
                    _ if b == 0 && m.mem[self.con2] & 0x40 != 0 => true, // general call
                    0 => (0..4).any(|i| (b ^ reg(i)) & 0xFE == 0),
                    _ => (b ^ reg(0)) & reg(1) & 0xFE == 0 || (b ^ reg(2)) & reg(3) & 0xFE == 0,
                };
                if !hit {
                    return Kind::Foreign { addr: true };
                }
                self.cl.r = read;
                self.address(abd, 0, b);
                self.selected();
                Kind::Address
            }
            Next::Low(pairs) => {
                let hits = pairs & if mode == 2 { u8::from(b == reg(0)) | u8::from(b == reg(2)) << 1 } else { u8::from((b ^ reg(0)) & reg(2) == 0) };
                if hits == 0 {
                    return Kind::Foreign { addr: true };
                }
                self.cl.prior = hits;
                self.address(abd, 0, b);
                self.selected();
                Kind::Address
            }
        }
    }

    fn selected(&mut self) {
        self.cl.sma = true;
        self.cl.taking = true;
        self.cl.first = true;
    }

    /// A matching address byte: ADRIF, D = 0 and the byte in ADB0 / ADB1 (`publish` writes them) or RXB.
    fn address(&mut self, abd: bool, buf: usize, b: u8) {
        self.cl.d = false;
        self.pirv |= ADRIF;
        if abd {
            self.load_rx(b); // [A190]
        } else {
            self.adb_v[buf] = Some(b);
        }
    }

    fn load_rx(&mut self, b: u8) {
        if self.rxbf {
            self.cl.rxo = true;
            self.errv |= NACKIF;
        } else {
            self.rxb = b;
            self.rxbf = true;
            self.cl.rxif = true;
        }
    }
}
