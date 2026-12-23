//! I2C module of the PIC18-Q41 (DS40002214G ch.36 p.603-660). This file has the host mode with 7-bit addressing (I2CxCON0 MODE = 100);
//! the client modes are in `i2cq/client.rs`. The host with 10-bit addressing, the multi-host modes, bus time-out, bus collisions and clock
//! stretching by a client are not modelled (a note is logged for the modes). The outside world of the host is the `[[i2c]]` clients of the stimulus file (as for the Q10 MSSP); the bytes and
//! conditions the host puts on the bus go to the same log. The bus has pull-ups and no other host. Of the pins the model has which ones
//! the module is on and whether they read high (`Lines`, from `Periph::i2cq_lines`), but no waveform. I2CxCLK other than FOSC/4 logs a note and runs as FOSC/4.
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
//!   be set (errata), modelled as set 3 cycles after the enable. BFRE becomes 1 after the
//!   enable or a Stop when 8, 16, 32 or 64 (BFRET, 36.5.3) prescaled clocks have passed.
//! * `[A59]` A TXB write while TXBE = 0 sets TXWE and NACKIF and is dropped; a read of RXB with RXBF = 0 sets RXRE and
//!   NACKIF and gives the old byte.
//! * `[A60]` A TXB write with EN = 0 or in a mode that is not modelled only fills TXB.
//! * `[A198]` S = 1 while a Stop goes out is kept: the Start follows after the bus free time (a P written then does not drop it). With
//!   ABD = 1 a byte written to TXB meanwhile starts the next transfer or is lost, by the clock of `[A199]`; a note is logged. S = 1 at any other time while the host runs, but for the pause
//!   for a Restart, does nothing and is not kept (a note is logged). A Start that S asked for is not taken back by S = 0 or CLRBF. A byte that was not sent (address refused, count 0) stays in TXB. The first byte loaded into
//!   I2CxCNTL (ACNT) leaves I2CxCNTH alone and is not counted, as for the client (`[A191]`). With ACNT = 1 and neither a count nor a
//!   byte in TXB at the 9th edge of the address nothing holds SCL (MDR needs a count), so the transfer ends (a note is logged).

//! * `[A199]` The pause for a Restart, measured on a PIC18F16Q41 (Curiosity Nano, 100 kHz, ABD = 1, MCP9808); 36.5.1 p.669 speaks of RSEN only at
//!   the 9th falling edge. RSEN = 0 at the pause ends the transfer with a Stop, whatever I2CxCNT is, at the next edge of the I2C clock (BAUD + 1
//!   clocks, a fifth of an SCL period with FME = 0). An address written before that edge gets its Restart: with 0.5 us between the two writes 12 of
//!   16 transfers did, with 2 us none. The Restart sets RSCIF and not PCIF; with RSEN = 0 by then MMA reads 0 from RSCIF until S is cleared.
//!   An address that comes later meets the Stop: in its first 2 clocks it is kept and the Start follows when the bus is free (MMA reads 1
//!   until then); from there until MMA falls, 3.5 clocks into the Stop, it stays in TXB and starts nothing, not even later; after that it
//!   starts the next transfer as on an idle bus. Assumed: that clock runs on from the 9th edge, S = 1 (ABD = 0) at the pause counts like the
//!   address, and every Stop has these times.
//! * `[A200]` Pins (21.4 p.324, Table 21-1 note 1, 36.3.2 p.605, 36.5.4): SCL and SDA each need one pin that the I2CxSCLPPS / I2CxSDAPPS input
//!   and the RxyPPS output select. Otherwise no client hears the host: its address gets a NACK. BFRE needs both lines high, so an analog pin
//!   (reads 0) or one held low keeps the Start waiting, and the bus free time after both are high it goes out. While a transfer runs the
//!   levels are not looked at. ODCONx = 0 or TRISx = 1 on such a pin only give a note: 36.3.2 asks for open-drain outputs with TRISx
//!   cleared, 21.3 has the module override TRISx.
//! * `[A202]` The pad registers RxyI2C (19.14.9 p.313): PU other than 00 pulls the pin up, whatever WPUxy is, also on an open-drain output. SLEW
//!   and TH are electrical and do nothing here.
//! * `[A201]` The client modes hear a Start, Restart or Stop, and set its flag, when the pins are set up as in `[A200]` at that moment. They take
//!   part in a transfer when they heard its Start or Restart.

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
    /// RSEN is 0 at the pause for a Restart. [A199]
    PauseOver,
    /// MMA falls during a Stop. [A199]
    HostOff,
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

/// What the pins do for the module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lines {
    /// SCL and SDA read high while nobody sends: the bus can be free.
    pub high: bool,
    /// Both have a digital pin that is input and output of the module.
    pub joined: bool,
}

#[derive(Clone)]
pub struct I2cQ {
    pub num: u8,
    pub lines: Lines,
    /// A transfer begins: say what is wrong with the pins (`Periph::i2cq_faults`).
    pub check: bool,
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
    /// Since when both lines are high with no transfer, and whether the bus free time after it is past.
    free_from: Option<u64>,
    free: bool,
    /// A line is low with the host idle: when to say so, and whether that is done.
    low_due: Option<u64>,
    low_told: bool,
    /// The 9th edge that began the pause for a Restart.
    paused_at: u64,
    /// MMA reads 0 in a Restart with RSEN = 0. [A199]
    dip: bool,
    /// When the Stop that goes out began, and whether MMA reads 1 after it for the Start that was asked for before MMA fell. [A199]
    stop_at: u64,
    again: bool,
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
        !self.q.is_empty() || self.free_from.is_some() && !self.free && !self.mma || self.check || self.cl.busy()
    }

    /// The next thing `sync` has to do while the module is not `busy`.
    pub fn next_due(&self) -> Option<u64> {
        self.unstarted.into_iter().chain(self.low_due).min()
    }

    pub fn find(dev: &Device, n: u8) -> Option<(I2cQ, [usize; 10])> {
        let a = |s: &str| addr(dev, &format!("I2C{n}{s}"));
        let s = I2cQ {
            num: n,
            lines: Lines { high: true, joined: true },
            check: false,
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
            free_from: None,
            free: false,
            low_due: None,
            low_told: false,
            paused_at: 0,
            dip: false,
            stop_at: 0,
            again: false,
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

    pub fn en(&self, m: &DataMem) -> bool {
        m.mem[self.con0] & 0x80 != 0
    }
    pub fn host(&self, m: &DataMem) -> bool {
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
        (if self.fme(m) { 4 } else { 5 }) * (u64::from(m.mem[self.baud]) + 1)
    }
    pub fn fme(&self, m: &DataMem) -> bool {
        m.mem[self.con2] & 0x20 != 0
    }
    fn pre(&self, m: &DataMem) -> u64 {
        u64::from(m.mem[self.baud]) + 1
    }
    /// The time both lines have to be high until the bus is free: BFRET (36.5.3).
    fn free_time(&self, m: &DataMem) -> u64 {
        (8 << (m.mem[self.con2] & 3)) * self.pre(m)
    }
    /// When the bus is free if the lines stay high, by BFRET and BAUD as they are now. Once it is free it stays so.
    fn free_at(&self, m: &DataMem) -> Option<u64> {
        self.free_from.map(|t| if self.free { t } else { t + self.free_time(m) })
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
        let bfre = self.en(m) && !self.mma && self.free_at(m).is_some_and(|b| now >= b);
        self.free = bfre;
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
        m.mem[self.stat0] = u8::from(bfre) << 7 | u8::from(c.sma) << 6 | u8::from(self.mma && !self.dip || self.again) << 5 | u8::from(c.r) << 4 | u8::from(c.d) << 3;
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
        for t in [&mut self.free_from, &mut self.unstarted, &mut self.low_due].into_iter().flatten() {
            *t += d;
        }
        self.paused_at += d;
        self.stop_at += d;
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
        self.free_from = None;
        self.unstarted = None;
        self.low_due = None;
        self.low_told = false;
        self.dip = false;
        self.again = false;
        self.sel = None;
        self.expect_addr = false;
        self.read_idx = None;
        self.check = false;
    }

    /// BFRE follows the lines while no transfer runs; a Start that waits goes out once the bus is free. A host whose bus stays low for 100 SCL
    /// periods is told, as the program may wait for BFRE before it asks for a Start. [A200]
    fn follow_lines(&mut self, m: &DataMem, now: u64) {
        if !self.en(m) || self.mma || self.st == St::Stopping || self.cl.on_bus {
            return;
        }
        if self.lines.high {
            self.low_due = None;
            self.low_told = false;
            if self.free_from.is_none() {
                self.free_from = Some(now);
                if self.st == St::StartPending {
                    self.sched(now + self.free_time(m), Ev::TryStart);
                }
            }
            return;
        }
        self.free_from = None;
        if self.low_due.is_some_and(|t| t <= now) {
            self.low_due = None;
            self.low_told = true;
            self.check = true;
        } else if self.low_due.is_none() && !self.low_told && self.host(m) {
            self.low_due = Some(now + 100 * self.t(m));
        }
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
        self.follow_lines(m, now);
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
                match self.free_at(m) {
                    Some(b) if b <= t => {}
                    Some(b) => return self.sched(b, Ev::TryStart), // BFRET or BAUD was written meanwhile
                    None => return,                               // `follow_lines` asks again when the lines are high
                }
                self.mma = true;
                self.again = false;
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
                self.dip = false;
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
            Ev::RestartFlag => {
                self.pirv |= 2;
                self.dip = !self.rsen(m); // [A199]
            }
            Ev::PauseOver => {
                if self.st == St::PauseRestart && !self.rsen(m) {
                    self.mdr = false;
                    self.begin_stop(m, t);
                    let n = self.num;
                    notes.insert(format!("I2C{n}: RSEN was cleared at the pause for a Restart, which ends the transfer with a Stop (measured on a PIC18F16Q41). For a Restart write the address (or S = 1) first and clear RSEN after it"));
                }
            }
            Ev::HostOff => {
                self.mma = false;
                self.dip = false;
                self.free_from = None;
                self.again = self.s;
            }
            Ev::Tx8 => {
                self.cl.d = !self.is_addr;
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
                    self.end(m, t);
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
                        self.end(m, t);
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
                self.cl.d = true;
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
                        self.pause(t);
                    } else {
                        self.begin_stop(m, t);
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
                self.free_from = Some(t);
                self.free = false;
                self.dip = false;
                // S = 1 came during the Stop [A198]
                let next = std::mem::take(&mut self.s) && self.host(m);
                self.again &= next;
                if next {
                    self.start(m, t);
                }
            }
        }
    }

    /// The 9th edge of the last byte: the Stop, or the pause for a Restart.
    fn end(&mut self, m: &DataMem, t: u64) {
        if self.rsen(m) {
            self.pause(t);
        } else {
            self.begin_stop(m, t);
        }
    }

    /// The pause for a Restart.
    fn pause(&mut self, t: u64) {
        self.mdr = true;
        self.st = St::PauseRestart;
        self.paused_at = t;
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
    fn start(&mut self, m: &DataMem, now: u64) {
        self.s = true;
        self.unstarted = None;
        self.st = St::StartPending;
        self.check = true;
        if let Some(b) = self.free_at(m) {
            self.sched(b.max(now), Ev::TryStart); // [A51]
        }
    }

    fn begin_stop(&mut self, m: &DataMem, t: u64) {
        self.st = St::Stopping;
        self.stop_at = t;
        self.sched(t + 7 * self.pre(m) / 2, Ev::HostOff);
        self.sched(t + self.t(m), Ev::StopDone);
    }

    /// A byte the host writes: the address after a Start or Restart, otherwise data. Returns the client's acknowledge.
    fn client_write(&mut self, b: u8, t: u64, log: &mut Log<(u8, u64, I2cEv)>) -> bool {
        if self.expect_addr {
            self.expect_addr = false;
            self.sel = self.i2c.iter().position(|c| c.address == b >> 1 && !c.absent && self.lines.joined).map(|i| (i, b & 1 != 0));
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
                    self.free_from = Some(now);
                    self.free = false;
                    self.sched(now + 3, Ev::Spurious); // [A58]
                } else if was && !en {
                    self.reset();
                }
                if self.st == St::PauseRestart && old & !v & 0x40 != 0 {
                    let clock = self.pre(m);
                    self.sched(self.paused_at + ((now - self.paused_at) / clock + 1) * clock, Ev::PauseOver);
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
                        St::Idle if !self.mma => self.start(m, now),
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
                    self.begin_stop(m, now);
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
                        self.again = false;
                        self.st = St::Idle;
                    } else if self.st == St::Stopping && self.abd(m) {
                        self.s = false; // the address it waited with is gone
                        self.again = false;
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
                            St::Idle if !self.mma && abd => self.start(m, now),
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
                                // [A199]
                                self.s |= !self.mma || now < self.stop_at + 2 * self.pre(m);
                                if !self.mma {
                                    return self.publish(m, now); // the program may write the next address now
                                }
                                let n = self.num;
                                let then = if self.s { "starts the next transfer; 2 clocks of the module into the Stop it would have been lost" } else { "stays there and starts no transfer; in the first 2 clocks of the Stop it would have" };
                                notes.insert(format!("I2C{n}: I2C{n}TXB was written while a Stop was going out (ABD = 1): the byte {then} (measured on a PIC18F16Q41). Wait for PCIF, or for MMA = 0, before the next address"));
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
