//! I2C module of the PIC18-Q41 (DS40002214G ch.36 p.603-660). This file has the host mode with 7-bit addressing (I2CxCON0 MODE = 100);
//! the client modes are in `i2cq/client.rs`. The host with 10-bit addressing, the multi-host modes, bus time-out, bus collisions and clock
//! stretching by a client are not modelled (a note is logged for the modes). The outside world of the host is the `[[i2c]]` clients of the stimulus file (as for the Q10 MSSP); the bytes and
//! conditions the host puts on the bus go to the same log. The bus has pull-ups and no other host. PPS, TRIS and the pins
//! are not modelled. I2CxCLK other than FOSC/4 logs a note and runs as FOSC/4.
//!
//! Sourced rules (register bits checked against the register summary p.695):
//! * One SCL period is (BAUD + 1) prescaled clocks times 5, or times 4 with FME = 1 (36.4.2.2); I2CxCLK = FOSC/4 is one
//!   clock per instruction cycle.
//! * Flags (36.3.14.2 p.619-621): I2CxTXIF = I2CxCNT != 0 and TXBE = 1 and MMA = 1; I2CxRXIF = RXBF and MMA; I2CxIF = any
//!   I2CxPIR flag with its I2CxPIE bit; I2CxEIF = any I2CxERR flag with its enable. CNTIF is set after the 9th falling
//!   edge when the count reaches zero; PCIF on a Stop, RSCIF on a Restart, SCIF on a Start. NACKIF is set on a NACK
//!   while MMA = 1 and by TXWE, RXRE, TXU, RXO. Flags are cleared by software; I2CxRXB read clears RXBF; CLRBF empties
//!   both buffers.
//! * ABD = 0 (36.3.8 p.612, 36.4.2 p.643, 36.4.2.3 p.648, 36.4.2.7 p.652-656): the address comes from I2CxADB1, a write to TXB is always
//!   data, and software sets S, which waits for BFRE and issues the Start, or the Restart at the pause for one. ABD = 1: the address
//!   comes from TXB, whose write sets S; software writes to S are ignored. S is 0 again once the condition is out.
//! * The count (36.3.12 p.616, 36.5.11 p.684, Figure 36-37): at the 9th falling edge, that of the address too, I2CxCNT = 0 sets CNTIF
//!   and ends the transfer (Stop, or MDR with RSEN = 1); otherwise the byte in TXB moves on and the count goes down.
//! * ACNT = 1 (36.3.12.1 p.617): the first byte after the address, either way, goes to I2CxCNTL as well. A count of 0 at the 9th edge of
//!   the address sets CNTIF but does not end the transfer, and the host answers the first byte it receives with ACKDT.
//!
//! Assumptions `[A#]`, not in the data sheet (ported from `scripts/picsim.py` of the Basic compiler, numbers continue
//! after A50):
//! * `[A51]` Writing I2CxTXB with TXBE = 1 clears TXBE at once. With ABD = 1 the first TXB write starts the transfer after
//!   the bus free time (BFRE); the address moves into the shift register one SCL period after the Start (TXBE = 1 again,
//!   MMA = 1 and SCIF at the Start).
//! * `[A52]` At the 8th falling edge of a transmitted byte, if TXBE = 1 and I2CxCNT != 0 the host sets MDR and stretches SCL
//!   until TXB is written; otherwise it goes on to the 9th clock.
//! * `[A53]` With a count but nothing in TXB at the 9th falling edge (the count was written after the 8th) the host sets MDR and waits
//!   for TXB, as at the 8th.
//! * `[A54]` On a NACK from the client: RSEN = 0 sends the Stop by itself, RSEN = 1 sets MDR and waits. NACKIF is set.
//! * `[A55]` At the MDR pause for a Restart I2CxCNT may be written; a write to TXB (ABD = 1) or S = 1 (ABD = 0) issues the Restart
//!   and the next address is sent. RSCIF is set one SCL period after the Restart begins, the address
//!   moves to the shift register two periods after.
//! * `[A56]` Host receive: the byte goes to RXB, RXBF = 1 and the count decrements at the 8th edge; if RXBF is still 1 at the
//!   7th edge of the next byte the host sets MDR and stretches until RXB is read; the 9th clock sends ACKDT while the count
//!   is not zero and ACKCNT when it is, then CNTIF is set and the Stop follows (RSEN = 0) or MDR is set (RSEN = 1).
//!   A NACK before the count ends is a Stop. The host's own NACK sets NACKIF (worst case for a driver).
//! * `[A57]` P = 1 while MMA = 1 ends the transfer with a Stop within one SCL period and clears MDR.
//! * `[A58]` EN = 0 resets the state machine (MMA = 0, MDR = 0, TXBE = 1, RXBF = 0, count kept). On EN = 1 SCIF and PCIF may
//!   be set (errata), modelled as set 3 cycles after the enable. BFRE becomes 1 eight prescaled clocks after the enable
//!   or a Stop.
//! * `[A59]` A TXB write while TXBE = 0 sets TXWE and NACKIF and is dropped; a read of RXB with RXBF = 0 sets RXRE and
//!   NACKIF and gives the old byte.
//! * `[A60]` A TXB write with EN = 0 or in a mode that is not modelled only fills TXB.
//! * `[A198]` S = 1 while a Stop goes out is kept: the Start follows after the bus free time (a P written then does not drop it). With
//!   ABD = 1 a byte written to TXB meanwhile stays there and starts nothing (36.5.1 has the write set S only with MMA = 0 or at a pause;
//!   it may be data that comes late after a NACK); a note is logged. S = 1 at any other time while the host runs, but for the pause
//!   for a Restart, does nothing and is not kept (a note is logged). A Start that S asked for is not taken back by S = 0 or CLRBF. A byte that was not sent (address refused, count 0) stays in TXB. The first byte loaded into
//!   I2CxCNTL (ACNT) leaves I2CxCNTH alone and is not counted, as for the client (`[A191]`). With ACNT = 1 and neither a count nor a
//!   byte in TXB at the 9th edge of the address nothing holds SCL (MDR needs a count), so the transfer ends (a note is logged).

use crate::log::Log;
use super::mssp::{I2cClient, I2cEv, I2cHost};
use super::{addr, Flag};
use crate::mem::DataMem;
use devdesc::Device;
use std::collections::BTreeSet;

mod client;
use client::Client;

pub const CON0: u8 = 0;
pub const CON1: u8 = 1;
pub const STAT0: u8 = 2;
pub const STAT1: u8 = 3;
pub const PIR: u8 = 4;
pub const ERR: u8 = 5;
pub const CNTL: u8 = 6;
pub const CNTH: u8 = 7;
pub const TXB: u8 = 8;
pub const RXB: u8 = 9;
pub const HOOKS: u8 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ev {
    Spurious,
    TryStart,
    LoadAddress,
    RestartFlag,
    Tx8,
    Tx9,
    Rx7,
    Rx8,
    Rx9,
    StopDone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum St {
    Idle,
    StartPending,
    Starting,
    Restarting,
    Tx,
    /// SCL held after the 8th edge until TXB is written.
    StallTx,
    /// The same after the 9th.
    StallLoad,
    PauseRestart,
    Rx,
    StallRx,
    Stopping,
}

#[derive(Clone)]
pub struct I2cQ {
    pub num: u8,
    con0: usize,
    con1: usize,
    con2: usize,
    stat0: usize,
    stat1: usize,
    pir: usize,
    pie: usize,
    err: usize,
    cnt: [usize; 2],
    txb_a: usize,
    rxb_a: usize,
    baud: usize,
    clk: usize,
    btoc: Option<usize>,
    adr: [usize; 4],
    adb: [usize; 2],
    rxif: Flag,
    txif: Flag,
    i2cif: Flag,
    eif: Flag,
    pub i2c: Vec<I2cClient>,
    q: Vec<(u64, u64, Ev)>,
    seq: u64,
    st: St,
    // hardware owned bits
    s: bool,
    mdr: bool,
    mma: bool,
    ackstat: bool,
    p: bool,
    txbe: bool,
    rxbf: bool,
    txwe: bool,
    rxre: bool,
    cnt_v: u16,
    txb: u8,
    rxb: u8,
    pirv: u8,
    errv: u8,
    shift: u8,
    is_addr: bool,
    /// The byte after the address is next: it loads the count with ACNT = 1.
    first: bool,
    rw: bool,
    bfre_at: Option<u64>,
    /// TXB was written with ABD = 0 while the host was idle: when to say that no Start came of it.
    unstarted: Option<u64>,
    sel: Option<(usize, bool)>,
    expect_addr: bool,
    read_idx: Option<u64>,
    /// The client modes.
    cl: Client,
    /// CSD (for the client) and ACNT as of the last look.
    csd: bool,
    acnt: bool,
    /// An address the client received, on its way into I2CxADB0 / I2CxADB1.
    adb_v: [Option<u8>; 2],
}

impl I2cQ {
    /// The external host that drives the client modes. A script that is replaced ends at once; the new one starts when the client is next enabled.
    pub fn set_host(&mut self, h: Option<I2cHost>) {
        self.cl.off();
        self.cl.host = h;
    }
    pub fn take_host(&mut self) -> Option<I2cHost> {
        self.cl.host.take()
    }

    /// Something is under way that `sync` must follow cycle by cycle (`Periph::tick` does not skip a sync meanwhile).
    pub fn busy(&self) -> bool {
        !self.q.is_empty() || self.bfre_at.is_some() || self.cl.busy()
    }

    /// The next thing `sync` has to do while the module is not `busy`.
    pub fn next_due(&self) -> Option<u64> {
        self.unstarted
    }

    pub fn find(dev: &Device, n: u8) -> Option<(I2cQ, [usize; 10])> {
        let a = |s: &str| addr(dev, &format!("I2C{n}{s}"));
        let s = I2cQ {
            num: n,
            con0: a("CON0")?,
            con1: a("CON1")?,
            con2: a("CON2")?,
            stat0: a("STAT0")?,
            stat1: a("STAT1")?,
            pir: a("PIR")?,
            pie: a("PIE")?,
            err: a("ERR")?,
            cnt: [a("CNTL")?, a("CNTH")?],
            txb_a: a("TXB")?,
            rxb_a: a("RXB")?,
            baud: a("BAUD")?,
            clk: a("CLK")?,
            btoc: a("BTOC"),
            adr: [a("ADR0")?, a("ADR1")?, a("ADR2")?, a("ADR3")?],
            adb: [a("ADB0")?, a("ADB1")?],
            rxif: Flag::find(dev, &format!("I2C{n}RXIF"))?,
            txif: Flag::find(dev, &format!("I2C{n}TXIF"))?,
            i2cif: Flag::find(dev, &format!("I2C{n}IF"))?,
            eif: Flag::find(dev, &format!("I2C{n}EIF"))?,
            i2c: Vec::new(),
            q: Vec::new(),
            seq: 0,
            st: St::Idle,
            s: false,
            mdr: false,
            mma: false,
            ackstat: false,
            p: false,
            txbe: true,
            rxbf: false,
            txwe: false,
            rxre: false,
            cnt_v: 0,
            txb: 0,
            rxb: 0,
            pirv: 0,
            errv: 0,
            shift: 0,
            is_addr: false,
            first: false,
            rw: false,
            bfre_at: None,
            unstarted: None,
            sel: None,
            expect_addr: false,
            read_idx: None,
            cl: Client::default(),
            csd: false,
            acnt: false,
            adb_v: [None; 2],
        };
        let regs = [s.con0, s.con1, s.stat0, s.stat1, s.pir, s.err, s.cnt[0], s.cnt[1], s.txb_a, s.rxb_a];
        Some((s, regs))
    }

    /// The registers the model reads from their stored bytes.
    pub fn regs(&self) -> impl Iterator<Item = usize> + '_ {
        [self.con2, self.pie, self.baud, self.clk].into_iter().chain(self.btoc).chain(self.adr).chain(self.adb)
    }

    fn en(&self, m: &DataMem) -> bool {
        m.mem[self.con0] & 0x80 != 0
    }
    fn host(&self, m: &DataMem) -> bool {
        self.en(m) && m.mem[self.con0] & 7 == 4
    }
    /// Address buffer disable: the address goes through TXB.
    fn abd(&self, m: &DataMem) -> bool {
        m.mem[self.con2] & 0x10 != 0
    }
    fn rsen(&self, m: &DataMem) -> bool {
        m.mem[self.con0] & 0x40 != 0
    }
    /// One SCL period in instruction cycles.
    fn t(&self, m: &DataMem) -> u64 {
        (if m.mem[self.con2] & 0x20 != 0 { 4 } else { 5 }) * (u64::from(m.mem[self.baud]) + 1)
    }
    fn pre(&self, m: &DataMem) -> u64 {
        u64::from(m.mem[self.baud]) + 1
    }
    fn sched(&mut self, at: u64, e: Ev) {
        self.seq += 1;
        let i = self.q.partition_point(|&(t, s, _)| (t, s) <= (at, self.seq));
        self.q.insert(i, (at, self.seq, e));
    }
    fn abort(&mut self) {
        self.q.clear();
    }

    /// Hardware owned bits and derived flags into the registers.
    fn publish(&mut self, m: &mut DataMem, now: u64) {
        let bfre = self.en(m) && !self.mma && self.bfre_at.is_some_and(|b| now >= b);
        let c0 = m.mem[self.con0] & 0xC7 | u8::from(self.s) << 5 | u8::from(self.mdr) << 3;
        let c = &self.cl;
        m.mem[self.con0] = c0 | u8::from(c.cstr()) << 4;
        m.mem[self.con1] = m.mem[self.con1] & 0xC1
            | u8::from(self.ackstat) << 5
            | u8::from(c.ackt) << 4
            | u8::from(self.p) << 3
            | u8::from(c.rxo) << 2
            | u8::from(c.txu) << 1;
        // R is the request of the last matching received address; what the host sends does not show in it (36.5.4 note 1)
        m.mem[self.stat0] = u8::from(bfre) << 7 | u8::from(c.sma) << 6 | u8::from(self.mma) << 5 | u8::from(c.r) << 4 | u8::from(c.d) << 3;
        for (v, a) in self.adb_v.iter_mut().zip(self.adb) {
            if let Some(v) = v.take() {
                m.mem[a] = v;
            }
        }
        m.mem[self.stat1] = u8::from(self.txwe) << 7 | u8::from(self.txbe) << 5 | u8::from(self.rxre) << 3 | u8::from(self.rxbf);
        m.mem[self.pir] = self.pirv;
        m.mem[self.err] = m.mem[self.err] & 7 | self.errv;
        m.mem[self.cnt[0]] = self.cnt_v as u8;
        m.mem[self.cnt[1]] = (self.cnt_v >> 8) as u8;
        m.mem[self.txb_a] = self.txb;
        m.mem[self.rxb_a] = self.rxb;
        let on = |f: Flag, v: bool, m: &mut DataMem| if v { f.set(m) } else { f.clear(m) };
        on(self.rxif, self.rxbf && (self.mma || self.cl.rxif), m);
        on(self.txif, (self.mma || self.cl.sma) && self.txbe && self.cnt_v != 0, m);
        on(self.i2cif, self.pirv & m.mem[self.pie] != 0, m);
        on(self.eif, (self.errv >> 4) & m.mem[self.err] & 7 != 0, m);
    }

    /// The part slept for `d` cycles with the module's clock stopped: everything in flight is `d` cycles later.
    pub fn shift(&mut self, d: u64) {
        for e in &mut self.q {
            e.0 += d;
        }
        for t in [&mut self.bfre_at, &mut self.unstarted].into_iter().flatten() {
            *t += d;
        }
        self.cl.sleep(d);
    }

    fn reset(&mut self) {
        self.cl.off();
        self.abort();
        self.st = St::Idle;
        self.s = false;
        self.mdr = false;
        self.mma = false;
        self.p = false;
        self.txbe = true;
        self.rxbf = false;
        self.bfre_at = None;
        self.unstarted = None;
        self.sel = None;
        self.expect_addr = false;
        self.read_idx = None;
    }

    pub fn sync(&mut self, m: &mut DataMem, now: u64, ev: &mut Vec<u64>, i2c_log: &mut Log<(u8, u64, I2cEv)>, notes: &mut BTreeSet<String>) {
        if self.en(m) {
            let mode = m.mem[self.con0] & 7;
            if mode > 4 {
                notes.insert(format!("I2C{} MODE = {mode:03b} (host with 10-bit addressing, multi-host) is not modelled", self.num));
            } else if mode < 4 {
                if self.cl.host.is_none() {
                    notes.insert(format!("I2C{} client modes need an [[i2c_host]] stimulus (byte level, no pin waveforms); nothing drives the bus", self.num));
                }
            } else if m.mem[self.clk] & 0x1F != 0 {
                notes.insert(format!("I2C{} I2CxCLK other than FOSC/4 is not modelled; it runs as FOSC/4", self.num));
            }
            if self.btoc.is_some_and(|a| m.mem[a] & 7 != 0) {
                notes.insert(format!("I2C{} bus time-out (I2CxBTOC) is not modelled", self.num));
            }
            if self.unstarted.is_some_and(|t| t <= now) {
                self.unstarted = None;
                let n = self.num;
                notes.insert(format!("I2C{n}: I2C{n}TXB was written in host mode with ABD = 0 and no Start followed: the address belongs in I2C{n}ADB1 then, and S = 1 in I2C{n}CON0 starts (with ABD = 1 the write to I2C{n}TXB does)"));
            }
        }
        self.acnt = m.mem[self.con2] & 0x80 != 0;
        let before = (self.pirv, self.errv, self.rxbf, self.txbe, self.mma, self.cnt_v, self.cl.sma);
        while let Some(&(t, _, e)) = self.q.first() {
            if t > now {
                break;
            }
            self.q.remove(0);
            self.step(m, t, e, i2c_log, notes);
        }
        if self.client(m) {
            self.client_sync(m, now, i2c_log);
        }
        self.publish(m, now);
        if before != (self.pirv, self.errv, self.rxbf, self.txbe, self.mma, self.cnt_v, self.cl.sma) {
            ev.push(now);
        }
    }

    fn step(&mut self, m: &mut DataMem, t: u64, e: Ev, log: &mut Log<(u8, u64, I2cEv)>, notes: &mut BTreeSet<String>) {
        let tt = self.t(m);
        match e {
            Ev::Spurious => self.pirv |= 0x05, // SCIF, PCIF
            Ev::TryStart => {
                if self.st != St::StartPending {
                    return;
                }
                self.mma = true;
                self.pirv |= 1;
                self.expect_addr = true;
                self.sel = None;
                log.push((self.num, t, I2cEv::Start));
                self.st = St::Starting;
                self.is_addr = true;
                self.sched(t + tt, Ev::LoadAddress);
            }
            Ev::LoadAddress => {
                self.s = false;
                if self.abd(m) {
                    self.shift = self.txb;
                    self.txbe = true;
                } else {
                    self.shift = m.mem[self.adb[1]];
                }
                self.rw = self.shift & 1 != 0;
                self.st = St::Tx;
                self.sched(t + 8 * tt, Ev::Tx8);
            }
            Ev::RestartFlag => self.pirv |= 2,
            Ev::Tx8 => {
                if self.txbe && self.cnt_v != 0 && !(self.is_addr && self.rw) {
                    self.mdr = true;
                    self.st = St::StallTx;
                    return;
                }
                self.sched(t + tt, Ev::Tx9);
            }
            Ev::Tx9 => {
                let (b, was_addr) = (self.shift, self.is_addr);
                let ack = self.client_write(b, t, log);
                self.ackstat = !ack;
                if !ack {
                    self.errv |= 0x10;
                    self.end(m, t, tt);
                    return;
                }
                self.is_addr = false;
                self.first = was_addr;
                let first_counts = was_addr && self.acnt;
                if self.cnt_v == 0 {
                    self.pirv |= 0x80;
                    if first_counts && !self.rw && self.txbe {
                        notes.insert(format!("I2C{0}: ACNT = 1 with I2C{0}CNT = 0 and nothing in I2C{0}TXB at the end of the address: the transfer ends there", self.num));
                    }
                    if !first_counts || !self.rw && self.txbe {
                        self.end(m, t, tt);
                        return;
                    }
                }
                if self.rw {
                    self.st = St::Rx;
                    self.sched(t + 7 * tt, Ev::Rx7);
                } else {
                    self.load_data(t, tt);
                }
            }
            Ev::Rx7 => {
                if self.rxbf {
                    self.mdr = true;
                    self.st = St::StallRx;
                    return;
                }
                self.sched(t + tt, Ev::Rx8);
            }
            Ev::Rx8 => {
                self.rxb = match self.sel {
                    Some((i, true)) => {
                        let c = &mut self.i2c[i];
                        c.read_byte()
                    }
                    _ => 0xFF,
                };
                self.rxbf = true;
                self.count(self.first, self.rxb);
                self.read_idx = Some(log.total());
                log.push((self.num, t, I2cEv::Read(self.rxb, true)));
                self.sched(t + tt, Ev::Rx9);
            }
            Ev::Rx9 => {
                let counted = !(std::mem::take(&mut self.first) && self.acnt);
                let nack = m.mem[self.con1] & if self.cnt_v == 0 && counted { 0x80 } else { 0x40 } != 0;
                if let Some(i) = self.read_idx.take()
                    && let Some(e) = log.get_abs_mut(i)
                    && let I2cEv::Read(b, _) = e.2
                {
                    e.2 = I2cEv::Read(b, !nack);
                }
                if nack {
                    self.errv |= 0x10;
                }
                if self.cnt_v == 0 || nack {
                    self.pirv |= 0x80;
                    if self.rsen(m) && self.cnt_v == 0 {
                        self.mdr = true;
                        self.st = St::PauseRestart;
                    } else {
                        self.begin_stop(t, tt);
                    }
                    return;
                }
                self.st = St::Rx;
                self.sched(t + 7 * tt, Ev::Rx7);
            }
            Ev::StopDone => {
                self.mma = false;
                self.mdr = false;
                self.p = false;
                self.pirv |= 4;
                self.expect_addr = false;
                self.sel = None;
                log.push((self.num, t, I2cEv::Stop));
                self.st = St::Idle;
                self.bfre_at = Some(t + 8 * self.pre(m));
                // S = 1 came during the Stop [A198]
                if std::mem::take(&mut self.s) && self.host(m) {
                    self.start(t);
                }
            }
        }
    }

    /// The 9th edge of the last byte: the Stop, or the pause for a Restart.
    fn end(&mut self, m: &DataMem, t: u64, tt: u64) {
        if self.rsen(m) {
            self.mdr = true;
            self.st = St::PauseRestart;
        } else {
            self.begin_stop(t, tt);
        }
    }

    /// The next data byte into the shift register, or SCL held until there is one.
    fn load_data(&mut self, t: u64, tt: u64) {
        if self.txbe {
            self.mdr = true;
            self.st = St::StallLoad; // [A53]
            return;
        }
        self.shift = self.txb;
        self.txbe = true;
        let first = std::mem::take(&mut self.first);
        self.count(first, self.shift);
        self.st = St::Tx;
        self.sched(t + 8 * tt, Ev::Tx8);
    }

    /// The Start is asked for: it comes when the bus is free.
    fn start(&mut self, now: u64) {
        self.s = true;
        self.unstarted = None;
        self.st = St::StartPending;
        let at = self.bfre_at.map_or(now, |b| b.max(now)); // [A51]
        self.sched(at, Ev::TryStart);
    }

    fn begin_stop(&mut self, t: u64, tt: u64) {
        self.st = St::Stopping;
        self.sched(t + tt, Ev::StopDone);
    }

    /// A byte the host writes: the address after a Start or Restart, otherwise data. Returns the client's acknowledge.
    fn client_write(&mut self, b: u8, t: u64, log: &mut Log<(u8, u64, I2cEv)>) -> bool {
        if self.expect_addr {
            self.expect_addr = false;
            self.sel = self.i2c.iter().position(|c| c.address == b >> 1 && !c.absent).map(|i| (i, b & 1 != 0));
            if let Some((i, read)) = self.sel { self.i2c[i].addressed(read); }
            let ack = self.sel.is_some();
            log.push((self.num, t, I2cEv::Addr(b, ack)));
            ack
        } else {
            let ack = matches!(self.sel, Some((_, false)));
            if let Some((i, false)) = self.sel { self.i2c[i].write_byte(b); }
            log.push((self.num, t, I2cEv::Write(b, ack)));
            ack
        }
    }

    pub fn read_rxb(&mut self, m: &mut DataMem, now: u64) -> u8 {
        if self.rxbf {
            self.rxbf = false;
            self.cl.rx_read(now);
            if self.st == St::StallRx {
                self.mdr = false;
                self.st = St::Rx;
                let tt = self.t(m);
                self.sched(now + tt, Ev::Rx8);
            }
        } else {
            self.rxre = true; // [A59]
            self.errv |= 0x10;
        }
        self.publish(m, now);
        self.rxb
    }

    fn do_restart(&mut self, m: &mut DataMem, now: u64, log: &mut Log<(u8, u64, I2cEv)>) {
        let tt = self.t(m);
        self.mdr = false;
        self.s = true;
        self.st = St::Restarting;
        self.is_addr = true;
        self.expect_addr = true;
        self.sel = None;
        log.push((self.num, now, I2cEv::Restart));
        self.sched(now + tt, Ev::RestartFlag);
        self.sched(now + 2 * tt, Ev::LoadAddress);
    }

    pub fn write(&mut self, sub: u8, v: u8, now: u64, m: &mut DataMem, log: &mut Log<(u8, u64, I2cEv)>, notes: &mut BTreeSet<String>) {
        let tt = self.t(m);
        match sub {
            CON0 => {
                let (was, en) = (self.en(m), v & 0x80 != 0);
                let old = m.mem[self.con0];
                m.mem[self.con0] = v & 0xC7 | old & 0x28;
                if (old ^ v) & 7 != 0 && old & 4 == 0 {
                    self.cl.off();
                }
                if en && !was {
                    self.bfre_at = Some(now + 8 * self.pre(m));
                    self.sched(now + 3, Ev::Spurious); // [A58]
                } else if was && !en {
                    self.reset();
                }
                if self.client(m) {
                    self.cl.arm(now);
                    if v & 0x10 == 0 {
                        self.cl.cstr_cleared(now);
                    }
                }
                if v & 0x20 != 0 && !self.s && self.host(m) {
                    match self.st {
                        _ if self.abd(m) => {
                            let n = self.num;
                            notes.insert(format!("I2C{n}: a write of S = 1 is ignored in host mode while ABD = 1: the write of the address to I2C{n}TXB starts the transfer"));
                        }
                        St::Idle if !self.mma => self.start(now),
                        St::PauseRestart => self.do_restart(m, now, log),
                        // [A198]
                        St::Stopping => self.s = true,
                        _ => {
                            let n = self.num;
                            notes.insert(format!("I2C{n}: S = 1 was written in the middle of a transfer, neither at the pause for a Restart nor with the bus idle: it is ignored"));
                        }
                    }
                }
            }
            CON1 => {
                if v & !m.mem[self.con1] & 1 != 0 && self.client(m) && self.cl.in_address() {
                    notes.insert(format!("I2C{}: CSD set between a Start and the 8th SCL edge holds SCL for good on the part (DS80000901 1.3.5); not modelled", self.num));
                }
                m.mem[self.con1] = v & 0xC1 | m.mem[self.con1] & 0x3E;
                self.cl.rxo &= v & 4 != 0;
                self.cl.txu &= v & 2 != 0;
                if v & 8 != 0 && self.mma {
                    self.p = true; // [A57]
                    self.abort();
                    // a Start or Restart that was going out is over; one asked for during a Stop still follows it
                    self.s &= self.st == St::Stopping;
                    self.mdr = false;
                    self.st = St::Stopping;
                    self.sched(now + tt, Ev::StopDone);
                }
            }
            STAT0 => {}
            STAT1 => {
                if v & 0x80 == 0 {
                    self.txwe = false;
                }
                if v & 0x08 == 0 {
                    self.rxre = false;
                }
                if v & 4 != 0 {
                    self.txbe = true;
                    self.rxbf = false;
                    self.cl.rx_read(now);
                    self.unstarted = None;
                    if self.st == St::StartPending && self.abd(m) {
                        self.abort();
                        self.s = false;
                        self.st = St::Idle;
                    }
                }
            }
            PIR => self.pirv = v & 0xDF,
            ERR => {
                self.errv = v & 0x70;
                m.mem[self.err] = m.mem[self.err] & 0x70 | v & 7;
            }
            CNTL => self.cnt_v = self.cnt_v & 0xFF00 | u16::from(v),
            CNTH => self.cnt_v = self.cnt_v & 0xFF | u16::from(v) << 8,
            TXB => {
                if !self.txbe {
                    self.txwe = true; // [A59]
                    self.errv |= 0x10;
                } else {
                    self.txb = v;
                    self.txbe = false;
                    self.cl.tx_loaded(now);
                    if self.host(m) {
                        let abd = self.abd(m);
                        match self.st {
                            St::Idle if !self.mma && abd => self.start(now),
                            St::Idle if !self.mma => self.unstarted = Some(now + 100 * tt),
                            St::StallTx => {
                                self.mdr = false;
                                self.st = St::Tx;
                                self.sched(now + tt, Ev::Tx9);
                            }
                            St::StallLoad => {
                                self.mdr = false;
                                self.load_data(now, tt);
                            }
                            St::PauseRestart if abd => self.do_restart(m, now, log),
                            St::Stopping if abd => {
                                let n = self.num;
                                notes.insert(format!("I2C{n}: I2C{n}TXB was written while a Stop was going out (ABD = 1): the byte stays in I2C{n}TXB and starts no transfer; wait for PCIF, or for MMA = 0, before the next address"));
                            }
                            _ => {}
                        }
                    }
                }
            }
            _ => {}
        }
        self.publish(m, now);
    }
}
