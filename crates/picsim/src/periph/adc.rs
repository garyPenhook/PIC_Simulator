//! ADC with computation (ADCC), shared by the PIC18 `Periph` and the PIC16 core (`pic16.rs`):
//! the PIC18F27/47Q10 (DS40002043F ch.33 p.546-553, 566-576), the PIC18F06/16Q41 (DS40002214G ch.40) and the PIC16
//! ADCC parts (PIC16F17126/46 DS40002343F ch.33 p.485-536, PIC16F13145 DS40002519D ch.32, PIC16F18056/76 DS40002325C
//! ch.31). Every function works on the data memory as a byte slice, so the owner decides how the flags reach the interrupt
//! logic. The computation unit (accumulator, filter, threshold test, double sampling) is `Comp`, `[A181]`-`[A184]`.
//!
//! * ADGO = 1 with ADON = 1 starts a conversion. Q10: ADPRE + ADACQ ADC clocks (0 = not included) and then 11.5 TAD
//!   (33.1.4 p.549); TAD = 2(ADCLK+1) Fosc periods (Table 33-2). Q41 and PIC16: ADPRE and ADACQ are 13 bits counted in
//!   Fosc clocks (ADACQ = 0 with ADPRE != 0 is 8192, Table 33-9 p.520) and the conversion is 14 TAD + 2 TCY (AD21,
//!   DS40002343F p.635, DS40002519D p.557).
//! * The conversion loads ADRES (right or left justified by FM), clears ADGO unless ADCONT = 1, and sets ADIF
//!   (33.2.2 p.494). Clearing ADGO or ADON terminates it, ADRES keeps its value.
//! * The input is the stimulus value of the channel in ADPCH at the end of acquisition (0 without one).
//!   PIC16F17126/46 only: with IC = 1 (differential mode, its reset value) the result is the code of the ADPCH channel
//!   minus that of the ADNCH channel, in the format FM[1:0] selects (33.1.7 p.491-492).
//! * The simple 10-bit ADC of the PIC16F152xx (DS40002195E ch.27 p.318-335) and the PIC16F183xx (DS40001839E ch.22
//!   p.236-250) has ADCON0 = CHS<5:0>, GO, ON and ADCON1 = FM, CS<2:0>, no ADCLK, no precharge or acquisition registers
//!   (the program waits the acquisition time) and no continuous mode. The conversion starts at GO and takes 11.5 TAD
//!   `[A113]`: the PIC16F183xx data sheet says 12 TAD in 22.1.4 p.237 and 11 TAD (typ.) in AD22 p.430, the PIC16F152xx
//!   11 TAD (typ.) in AD22 p.378, and MDB clears GO at 11.5 TAD on the PIC16F18346 at every clock (`tests/probe/
//!   adc_simple_n.S`); TAD is 2, 4, 8, 16, 32 or 64 Fosc periods for CS = 000, 100, 001, 101, 010, 110 (Table 27-1,
//!   Table 22-1). A SLEEP aborts a running conversion unless ADCRC is the clock (27.2.3 p.323, 22.2.3 p.240)
//!   `[A114]`: GO is cleared, ADRES and ADIF are left alone, and the converter works again afterwards (the data
//!   sheets say only "turned off, ON remains set").
//! * The 10-bit ADC of the PIC18(L)F2x/4xK22 (DS40001412H ch.17 p.288-301) is the simple one with ADCON2 in place of ADCON1:
//!   ADCON0 = CHS<4:0> (6:2, an AN number), GO/DONE (1), ADON (0); ADCON2 = ADFM (7), ACQT<2:0> (5:3: 0, 2, 4, 6, 8, 12, 16, 20 TAD),
//!   ADCS<2:0> (2:0, the same TAD codes as CS<2:0> above, x11 = FRC) [Registers 17-1, 17-3 p.295, 297]. GO starts ACQT TAD of
//!   automatic acquisition (the input keeps being sampled), then the 11 TAD conversion (TCNV, parameter 131 p.452); ADRES, GO and
//!   ADIF change on the cycle after it (Figures 17-3, 17-4 p.292). `[A141]` the conversion ends (ACQT + 11) TAD after GO plus one
//!   cycle, rounded up to a cycle; with ACQT = 0 it starts TCY - TAD after GO (Figure 17-3), so it ends 10 TAD + 2 TCY after GO.
//!   The input is the one at the end of the acquisition (Figure 17-4: the holding capacitor is disconnected when the conversion
//!   starts). GO may not be set by the instruction that turns the ADC on (17.2.1 note p.292). MDB takes one TAD more (D-SIM-12 in
//!   docs/FACTS-SIM.md).
//! * Not modelled: the ADCRC clock (CS = 1; simple ADC CS = x11; a note), auto-conversion triggers (ADACT), and the analog
//!   side of the capacitive divider (precharge polarity, guard rings, ADCAP).
//! * `[A12]` The conversion starts in the cycle of the instruction that sets ADGO. `[A13]` ADGO written 1 while
//!   ADON = 0 reads back 0 and starts nothing. `[A14]` With ADCONT = 1 the next conversion starts in the cycle the
//!   previous one ended.

use super::{addr, Flag};
use devdesc::Device;
use std::collections::BTreeSet;

/// A conversion: the cycles its precharge, its acquisition and the conversion itself end, the value it will load (negative
/// only in differential mode) and whether that mode was selected when it started.
#[derive(Clone, Copy)]
pub(crate) struct Conv {
    pre: u64,
    acq: u64,
    end: u64,
    code: i32,
    diff: bool,
}

/// A 16-bit register pair and the value behind it. The converter keeps and computes with right-justified values and only
/// shows them in the format FM selects: "writes to the ADRES register pair are always right justified, regardless of the
/// selected format mode" (DS40002325C 31.1.6), "the Formatting mode does not affect the right-justification of ADACC"
/// (31.4.3) `[A181]`. `word` is what the model last stored: another value there was written by the program.
#[derive(Clone, Copy, Default)]
struct Pair {
    l: usize,
    h: usize,
    word: u16,
    value: i32,
}

impl Pair {
    fn find(dev: &Device, n: &str) -> Option<Pair> {
        Some(Pair { l: addr(dev, &format!("{n}L"))?, h: addr(dev, &format!("{n}H"))?, word: 0, value: 0 })
    }
    fn stored(&self, mem: &[u8]) -> u16 {
        u16::from_le_bytes([mem[self.l], mem[self.h]])
    }
    /// The register as a signed 16-bit number (ADSTPT, ADLTH, ADUTH, ADERR).
    fn signed(&self, mem: &[u8]) -> i32 {
        i32::from(self.stored(mem) as i16)
    }
    fn get(&self, mem: &[u8]) -> i32 {
        if self.stored(mem) == self.word { self.value } else { self.signed(mem) }
    }
    fn set(&mut self, mem: &mut [u8], word: u16, value: i32) {
        (self.word, self.value) = (word, value);
        [mem[self.l], mem[self.h]] = word.to_le_bytes();
    }
}

/// The computation unit (DS40002043F 33.5 p.561-565, DS40002214G 40.5, DS40002343F 33.4, DS40002519D 32.4, DS40002686B
/// 32.4, DS40002325C 31.4).
///
/// * When a conversion ends the old ADRES goes to ADPREV (PSIS = 1: the old ADFLTR), the result to ADRES, MATH is set and
///   ADIF too (DS40002325C 31.2.2; "at the start of the conversion" in the ADPREV description).
/// * MD (ADCON2 bits 2:0): 0 basic, no accumulation; 1 accumulate, 2 average, 3 burst average: ADACC += result; 4 low-pass
///   filter: ADACC += result - ADACC / 2^CRS. ADFLTR = ADACC / 2^CRS. ADCNT counts to 255 and stays there; basic mode
///   leaves it alone (Table 31-2). ADACC and ADCNT are cleared by ACLR, in average mode by a trigger that finds
///   ADCNT >= ADRPT, in burst average mode by the trigger; a burst goes on by itself while ADCNT < ADRPT.
/// * After it ADERR = the difference CALC selects (Table 31-5; 6 and 7 on the Q10 only) and, in basic and accumulate mode
///   always, else once ADCNT >= ADRPT, the signed threshold test: UTHR = ADERR > ADUTH, LTHR = ADERR < ADLTH, and ADTIF as
///   TMD selects. With CONT = 1 and SOI = 1 that ends the continuous conversions.
/// * Double sampling (DSEN): two conversions make one computation, of S2 - S1. The first only updates ADACC (S1 is subtracted)
///   and MATH; without CONT it waits for a second trigger (STAT = 100, not on the Q10). A burst triggers both itself.
/// * `[A182]` ADACC has 18 bits (16 on the Q10). The data sheets call it signed but set AOV above 2^18 - 1 = 262143 (Q10:
///   65535), and an average of 64 12-bit samples needs that range: single-ended samples are added without a sign,
///   differential and double samples with one. AOV is also set when ADFLTR (not on the Q10) or ADERR does not fit a signed
///   16-bit number.
/// * `[A183]` An overflow raises ADTIF as well ("if AOV is set, a threshold interrupt is signaled", 31.4.7) unless TMD = 0
///   ("never interrupt"). The clear at a trigger clears AOV too, as ACLR does. ACLR acts at once.
/// * `[A184]` TMD = 011 leaves the limits out, as Register 31-4 has it ("ADERR > ADLTH and ADERR < ADUTH") and MDB does; the
///   text of 31.4.7 says "between thresholds (inclusive)". Reserved CALC codes leave ADERR as it is, reserved modes act as
///   basic mode; both add a note.
#[derive(Clone)]
pub(crate) struct Comp {
    con1: usize,
    con2: usize,
    con3: usize,
    stat: usize,
    rpt: usize,
    cnt: usize,
    /// ADACCL, ADACCH and (not on the Q10) ADACCU with its implemented bits.
    acc: [usize; 2],
    accu: Option<(usize, u8)>,
    res: Pair,
    prev: Pair,
    fltr: Pair,
    err: Pair,
    stpt: Pair,
    lth: Pair,
    uth: Pair,
    pub tflag: Flag,
    q10: bool,
    /// The erratum of double samples without precharge and acquisition, on the parts whose errata sheet has it.
    pair_erratum: Option<&'static str>,
    /// DSEN: the first sample is done, and its value.
    first: Option<i32>,
}

const AOV: u8 = 0x80;
const UTHR: u8 = 0x40;
const LTHR: u8 = 0x20;
const MATH: u8 = 0x10;

impl Comp {
    fn find(dev: &Device, q10: bool) -> Option<Comp> {
        let a = |n: &str| addr(dev, n);
        let p = |n: &str| Pair::find(dev, n);
        let pair_erratum = match dev.device.name.as_str() {
            "PIC18F06Q41" | "PIC18F16Q41" => Some("DS80000901 1.1.2"),
            "PIC16F17126" | "PIC16F17146" => Some("DS80001009 1.1.1"),
            _ => None,
        };
        let accu = dev.find_sfr("ADACCU").map(|s| (s.addr as usize, s.implemented.map_or(0xFF, |v| v as u8)));
        Some(Comp {
            con1: a("ADCON1")?, con2: a("ADCON2")?, con3: a("ADCON3")?, stat: a("ADSTAT")?, rpt: a("ADRPT")?, cnt: a("ADCNT")?,
            acc: [a("ADACCL")?, a("ADACCH")?], accu, res: p("ADRES")?, prev: p("ADPREV")?, fltr: p("ADFLTR")?, err: p("ADERR")?,
            stpt: p("ADSTPT")?, lth: p("ADLTH")?, uth: p("ADUTH")?, tflag: Flag::find(dev, "ADTIF")?, q10, pair_erratum, first: None,
        })
    }

    /// The registers a conversion changes.
    fn results(&self) -> Vec<usize> {
        let mut r = vec![self.stat, self.cnt, self.con2, self.acc[0], self.acc[1]];
        r.extend(self.accu.map(|a| a.0));
        r.extend([self.res, self.prev, self.fltr, self.err].iter().flat_map(|p| [p.l, p.h]));
        r
    }

    fn settings(&self) -> Vec<usize> {
        let mut r = vec![self.con1, self.con3, self.rpt];
        r.extend([self.stpt, self.lth, self.uth].iter().flat_map(|p| [p.l, p.h]));
        r
    }

    fn acc_bits(&self) -> u32 {
        if self.accu.is_some() { 18 } else { 16 }
    }

    /// `v` as the accumulator holds it, and whether it is another number there.
    fn wrap(&self, v: i32, signed: bool) -> (i32, bool) {
        let n = 32 - self.acc_bits();
        let w = if signed { v << n >> n } else { ((v as u32) << n >> n) as i32 };
        (w, w != v)
    }

    fn acc(&self, mem: &[u8], signed: bool) -> i32 {
        let up = self.accu.map_or(0, |(a, _)| i32::from(mem[a]) << 16);
        self.wrap(up | i32::from(mem[self.acc[1]]) << 8 | i32::from(mem[self.acc[0]]), signed).0
    }

    fn set_acc(&self, mem: &mut [u8], v: i32) {
        [mem[self.acc[0]], mem[self.acc[1]]] = [v as u8, (v >> 8) as u8];
        if let Some((a, mask)) = self.accu {
            mem[a] = (v >> 16) as u8 & mask;
        }
    }

    fn clear(&self, mem: &mut [u8]) {
        self.set_acc(mem, 0);
        mem[self.cnt] = 0;
        mem[self.stat] &= !AOV;
    }

    fn mode(&self, mem: &[u8]) -> u8 {
        match mem[self.con2] & 7 { m @ 0..=4 => m, _ => 0 }
    }

    fn dsen(&self, mem: &[u8]) -> bool {
        mem[self.con1] & 1 != 0
    }

    /// A trigger (GO set, or a retrigger) starts a conversion: the accumulator is cleared if it begins a new sum.
    fn trigger(&mut self, mem: &mut [u8], software: bool) {
        if !self.dsen(mem) {
            self.first = None;
        }
        let full = mem[self.cnt] >= mem[self.rpt];
        if self.first.is_none() && (self.mode(mem) == 2 && full || self.mode(mem) == 3 && (full || software)) {
            self.clear(mem);
        }
    }

    /// A conversion ended with `code`; `word` is the format of ADRES and ADPREV. Returns whether the threshold interrupt is
    /// raised and whether the unit goes on with another conversion by itself.
    fn compute(&mut self, mem: &mut [u8], code: i32, diff: bool, cont: bool, word: impl Fn(i32) -> u16) -> (bool, bool) {
        let (con2, con3, mode, dsen) = (mem[self.con2], mem[self.con3], self.mode(mem), self.dsen(mem));
        let (crs, signed) = (con2 >> 4 & 7, diff || dsen);
        let old = self.res.get(mem);
        if con2 & 0x80 != 0 {
            let f = self.fltr.get(mem);
            self.prev.set(mem, f as u16, f);
        } else {
            self.prev.set(mem, word(old), old);
        }
        self.res.set(mem, word(code), code);
        mem[self.stat] |= MATH;
        if dsen && self.first.is_none() {
            self.first = Some(code);
            if mode != 0 {
                let a = self.wrap(self.acc(mem, true) - code, true).0;
                self.set_acc(mem, a);
            }
            return (false, cont || mode == 3);
        }
        let s1 = self.first.take().filter(|_| dsen).unwrap_or(0);
        let mut over = false;
        if mode != 0 {
            // the sum before the pair: the first sample was subtracted, and what wrapped then does not count
            let acc = self.wrap(self.acc(mem, signed) + s1, signed).0;
            let decay = if mode == 4 { acc >> crs } else { 0 };
            let (a, lost) = self.wrap(acc - s1 + code - decay, signed);
            self.set_acc(mem, a);
            let f = a >> crs;
            // a signed 16-bit number; on the Q10 (ADACC has no more bits than it) it goes with ADACC and has no part in AOV
            let kept = if self.q10 { f } else { i32::from(f as i16) };
            self.fltr.set(mem, f as u16, kept);
            over = lost || kept != f;
            mem[self.cnt] = mem[self.cnt].saturating_add(1);
        }
        let (prev, fltr, stpt) = (self.prev.get(mem), self.fltr.get(mem), self.stpt.signed(mem));
        let now = if dsen { code - prev } else { code };
        let err = match con3 >> 4 & 7 {
            0 => Some(code - prev),
            1 => Some(now - stpt),
            2 => Some(now - fltr),
            4 => Some(prev - fltr),
            5 => Some(fltr - stpt),
            6 if self.q10 => Some(code),
            7 if self.q10 => Some(fltr),
            _ => None,
        };
        if let Some(e) = err {
            over |= i16::try_from(e).is_err();
            self.err.set(mem, e as u16, i32::from(e as i16));
        }
        if over {
            mem[self.stat] |= AOV;
        }
        let full = mem[self.cnt] >= mem[self.rpt];
        let mut hit = false;
        if mode < 2 || full {
            let e = self.err.signed(mem);
            let (uth, lth) = (self.uth.signed(mem), self.lth.signed(mem));
            let (hi, lo) = (e > uth, e < lth);
            mem[self.stat] = mem[self.stat] & !(UTHR | LTHR) | if hi { UTHR } else { 0 } | if lo { LTHR } else { 0 };
            hit = match con3 & 7 {
                0 => false,
                1 => lo,
                2 => !lo,
                3 => e > lth && e < uth,
                4 => lo || hi,
                5 => !hi,
                6 => hi,
                _ => true,
            };
        }
        hit |= over && con3 & 7 != 0;
        let again = mode == 3 && !full || cont && !(hit && con3 & 8 != 0);
        (hit, again)
    }

    /// Settings that the data sheets reserve or an errata sheet lists, looked at when a conversion is started.
    /// `lead`: there is a precharge or an acquisition time.
    fn check(&self, mem: &[u8], cont: bool, lead: bool, notes: &mut BTreeSet<String>) {
        let calc = mem[self.con3] >> 4 & 7;
        if calc == 3 || calc > 5 && !self.q10 {
            notes.insert(format!("ADC: CALC = {calc} (ADCON3) is reserved; ADERR keeps its value"));
        }
        if mem[self.con2] & 7 > 4 {
            notes.insert(format!("ADC: MD = {} (ADCON2) is reserved; it acts as basic mode", mem[self.con2] & 7));
        }
        if self.q10 && self.mode(mem) == 3 && self.dsen(mem) && !cont {
            notes.insert("ADC: burst average mode with ADDSEN = 1 and ADCONT = 0 does not count past ADCNT = 1 on the part (errata DS80000832 1.4.2); here it does".into());
        }
        if let Some(sheet) = self.pair_erratum.filter(|_| self.dsen(mem) && !lead) {
            notes.insert(format!("ADC: double samples with ADPRE = 0 and ADACQ = 0 get the maximum acquisition time before the second one on some silicon revisions (errata {sheet}); here they do not"));
        }
    }
}

#[derive(Clone)]
pub(crate) struct Adc {
    pub con: usize,
    pub clk: usize,
    pub pre: usize,
    pub acq: usize,
    /// High bytes of ADPRE and ADACQ (Q41, PIC16: 13-bit values counted in Fosc clocks).
    pub wide: Option<(usize, usize)>,
    /// The Q41 does not start a conversion with the instruction that turns the ADC on (DS40002214G 40.2.1 p.720, `[A20]`);
    /// the PIC16 says the same (DS40002343F 33.2.1 p.494).
    pub go_needs_on: bool,
    pub pch: usize,
    /// The simple ADC: its ADCON1. Its ADCON0 has GO at bit 1 and ON at bit 0.
    pub simple: Option<usize>,
    /// ADNCH, the negative channel of the differential mode (PIC16F17126/46).
    pub nch: Option<usize>,
    /// The PIC18(L)F2x/4xK22 ADC: `simple` is ADCON2 (ADCS in bits 2:0, ACQT in 5:3), not ADCON1.
    pub k22: bool,
    pub resl: usize,
    pub resh: usize,
    pub flag: Flag,
    pub bits: u32,
    /// TAD periods of a conversion after the acquisition (AD21 "+ 2 TCY" is added separately): 14 on the Q41, the PIC16F171xx,
    /// the PIC16F131xx and the PIC16F18056/76 (DS40002325C AD21), 12 on the PIC16F132xx (DS40002686B AD21 p.611: 12*TAD + 2*TCY).
    pub conv_tad: u64,
    /// The conversion under way.
    pub run: Option<Conv>,
    /// The computation unit (None on the simple ADC).
    pub comp: Option<Comp>,
    /// Stimulus: (channel, from cycle, code), in the order given.
    pub feed: Vec<(u8, u64, u16)>,
}

impl Adc {
    /// Something is under way that `sync` must follow cycle by cycle (`Periph::tick` does not skip a sync meanwhile).
    pub fn busy(&self) -> bool {
        self.run.is_some()
    }

    /// A reset: a conversion under way is lost (the registers have their own reset values).
    pub fn reset(&mut self) {
        self.run = None;
        if let Some(k) = &mut self.comp {
            k.first = None;
        }
    }

    /// ADCON2 and ADSTAT, whose writes the unit sees (`write_comp`).
    pub fn comp_regs(&self) -> Option<(usize, usize)> {
        self.comp.as_ref().map(|k| (k.con2, k.stat))
    }

    /// The registers a conversion changes, brought up to date before the program reads them.
    pub fn results(&self) -> Vec<usize> {
        let mut r = vec![self.con, self.resl, self.resh];
        r.extend(self.comp.iter().flat_map(Comp::results));
        r
    }

    /// A write to ADCON2 or ADSTAT (`v` masked to the implemented bits). ACLR in ADCON2 clears the accumulator, ADCNT and AOV
    /// and reads 0. In ADSTAT AOV and MATH can only be cleared, MATH not between the two samples of a pair (Register 31-5
    /// note 1); the rest is read only.
    pub fn write_comp(&mut self, mem: &mut [u8], a: usize, v: u8) {
        let Some(k) = &self.comp else { return };
        if a == k.con2 {
            mem[a] = v & !8;
            if v & 8 != 0 {
                k.clear(mem);
            }
        } else if a == k.stat {
            let clear = if mem[a] & 7 == 4 { AOV } else { AOV | MATH };
            mem[a] &= v | !clear;
        }
    }

    /// ADSTAT<2:0>, the stage the converter is in at cycle `now`.
    fn show_stage(&self, mem: &mut [u8], now: u64) {
        let Some(k) = &self.comp else { return };
        let second = k.first.is_some();
        let stage = match self.run {
            Some(c) => (if now < c.pre { 1 } else if now < c.acq { 2 } else { 3 }) | if second { 4 } else { 0 },
            None if second && !k.q10 && k.dsen(mem) && mem[self.con] & 0xC0 == 0x80 => 4,
            None => 0,
        };
        mem[k.stat] = mem[k.stat] & !7 | stage;
    }

    /// The ADC of the device, or None when it has none of the sourced ones. The resolution is not in the device
    /// description (the 10-bit PIC16F13145 and the 12-bit PIC16F17146 use the same register layout), so it comes from
    /// the part: Q10 10 bits (DS40002043F ch.33), Q41 12 (DS40002214G ch.40), PIC16F131xx 10 (DS40002519D Figure 32-3
    /// p.443) and PIC16F132xx 10 (DS40002686B Figure 32-3 p.486), PIC16F18056/76 10 (DS40002325C Figure 31-3, AD01),
    /// PIC16F171xx 12 (DS40002343F Figure 33-3 p.491). Any other ADCC is left alone.
    pub fn find(dev: &Device) -> Option<Adc> {
        if addr(dev, "ADCLK").is_none() {
            return Self::find_simple(dev);
        }
        let q41 = addr(dev, "ADCPCON").is_some();
        let pic18 = addr(dev, "PRODL").is_some();
        let name = dev.device.name.as_str();
        let bits = if q41 {
            12
        } else if pic18 || ["PIC16F131", "PIC16F132", "PIC16F180"].iter().any(|f| name.starts_with(f)) {
            10
        } else if name.starts_with("PIC16F171") {
            12
        } else {
            return None;
        };
        let wide = q41 || !pic18;
        let conv_tad = if name.starts_with("PIC16F132") { 12 } else { 14 };
        let (con, clk, pch, resl, resh) = (addr(dev, "ADCON0")?, addr(dev, "ADCLK")?, addr(dev, "ADPCH")?, addr(dev, "ADRESL")?, addr(dev, "ADRESH")?);
        let flag = Flag::find(dev, "ADIF")?;
        let comp = Some(Comp::find(dev, !wide)?);
        if wide {
            let (pre, acq) = (addr(dev, "ADPREL")?, addr(dev, "ADACQL")?);
            let hi = (addr(dev, "ADPREH")?, addr(dev, "ADACQH")?);
            Some(Adc { con, clk, pre, acq, wide: Some(hi), go_needs_on: true, simple: None, pch, nch: addr(dev, "ADNCH"), k22: false, resl, resh, flag, bits, conv_tad, run: None, comp, feed: Vec::new() })
        } else {
            let (pre, acq) = (addr(dev, "ADPRE")?, addr(dev, "ADACQ")?);
            Some(Adc { con, clk, pre, acq, wide: None, go_needs_on: false, simple: None, pch, nch: None, k22: false, resl, resh, flag, bits, conv_tad, run: None, comp, feed: Vec::new() })
        }
    }

    /// The simple ADC of the PIC16F152xx and PIC16F183xx; the register layouts of the parts of one family are the same
    /// in the device descriptions, DS40001839E covers the PIC16(L)F18326/18346 and the others are taken to match.
    fn find_simple(dev: &Device) -> Option<Adc> {
        let name = dev.device.name.as_str();
        if dev.find_sfr("ADCON2").is_some_and(|s| s.fields.iter().any(|f| f.name == "ACQT")) {
            let (con, con2, resl, resh) = (addr(dev, "ADCON0")?, addr(dev, "ADCON2")?, addr(dev, "ADRESL")?, addr(dev, "ADRESH")?);
            let flag = Flag::find(dev, "ADIF")?;
            return Some(Adc { con, clk: 0, pre: 0, acq: 0, wide: None, go_needs_on: true, simple: Some(con2), pch: 0, nch: None, k22: true, resl, resh, flag, bits: 10, conv_tad: 0, run: None, comp: None, feed: Vec::new() });
        }
        if !(name.starts_with("PIC16F152") || name.starts_with("PIC16F153") || name.starts_with("PIC16LF153") || name.starts_with("PIC16F183") || name.starts_with("PIC16LF183")) {
            return None;
        }
        let (con, con1, resl, resh) = (addr(dev, "ADCON0")?, addr(dev, "ADCON1")?, addr(dev, "ADRESL")?, addr(dev, "ADRESH")?);
        let flag = Flag::find(dev, "ADIF")?;
        Some(Adc { con, clk: 0, pre: 0, acq: 0, wide: None, go_needs_on: true, simple: Some(con1), pch: 0, nch: None, k22: false, resl, resh, flag, bits: 10, conv_tad: 0, run: None, comp: None, feed: Vec::new() })
    }

    /// The addresses of the registers this model handles.
    pub fn regs(&self) -> Vec<usize> {
        let mut r = vec![self.con, self.resl, self.resh];
        match self.simple {
            Some(con1) => r.push(con1),
            None => {
                r.extend([self.clk, self.pre, self.acq, self.pch]);
                r.extend(self.wide.iter().flat_map(|&(h, l)| [h, l]));
                r.extend(self.nch);
                r.extend(self.comp.iter().flat_map(|k| [k.results(), k.settings()].concat()));
            }
        }
        r
    }

    /// TAD in Fosc periods for the simple ADC's CS<2:0> (ADCON1 bits 6:4, or ADCON2 bits 2:0 on the K22); None for ADCRC/FRC.
    fn simple_tad(&self, con1: u8) -> Option<u64> {
        let cs = if self.k22 { con1 & 7 } else { con1 >> 4 & 7 };
        [Some(2), Some(8), Some(32), None, Some(4), Some(16), Some(64), None][usize::from(cs)]
    }

    /// A write to ADCON0 (`v` already masked to the implemented bits) at cycle `now`.
    pub fn write_con(&mut self, mem: &mut [u8], v: u8, now: u64, notes: &mut BTreeSet<String>) {
        let (on_bit, go_bit) = if self.simple.is_some() { (1, 2) } else { (0x80, 1) };
        let was_on = mem[self.con] & on_bit != 0;
        let (on, go) = (v & on_bit != 0, v & go_bit != 0 && (!self.go_needs_on || was_on));
        let mut new = v & !go_bit;
        if let Some(k) = self.comp.as_mut().filter(|_| !on) {
            k.first = None;
        }
        if !(on && go) {
            self.run = None;
        } else {
            new |= go_bit;
            if self.simple.is_some_and(|c1| self.simple_tad(mem[c1]).is_none()) || (self.simple.is_none() && v & 0x10 != 0) {
                notes.insert("the ADC FRC clock (ADCS = 1) is not modelled; ADGO never clears".into());
            } else if self.run.is_none() {
                mem[self.con] = new;
                if let Some(k) = &self.comp {
                    let (ph, ah) = self.wide.unwrap_or((self.pre, self.acq));
                    let lead = [self.pre, self.acq, ph, ah].iter().any(|&r| mem[r] != 0);
                    k.check(mem, v & 0x40 != 0, lead, notes);
                }
                self.start(mem, now, true);
            }
        }
        mem[self.con] = new;
        self.show_stage(mem, now);
    }

    /// Start a conversion at cycle `t` (GO written by the program, or the unit going on): its stages and the code it will load.
    fn start(&mut self, mem: &mut [u8], t: u64, software: bool) {
        if let Some(k) = &mut self.comp {
            k.trigger(mem, software);
        }
        if let Some(con1) = self.simple {
            let tad = self.simple_tad(mem[con1]).unwrap_or(2);
            if self.k22 {
                // [A141] ACQT TAD of acquisition, the input sampled at its end, then 11 TAD and one cycle.
                let acq = [0u64, 2, 4, 6, 8, 12, 16, 20][usize::from(mem[con1] >> 3 & 7)];
                let ch = mem[self.con] >> 2 & 31;
                let sample = t + (tad * acq).div_ceil(4);
                let code = i32::from(self.feed.iter().rfind(|(c, when, _)| *c == ch && *when <= sample).map_or(0, |f| f.2));
                let len = if acq == 0 { (tad * 10).div_ceil(4) + 2 } else { (tad * (acq + 11)).div_ceil(4) + 1 };
                self.run = Some(Conv { pre: t, acq: sample, end: t + len, code: code.min(1023), diff: false });
                return;
            }
            // the input is the one at the start; the acquisition time is the program's business
            let ch = mem[self.con] >> 2;
            let code = i32::from(self.feed.iter().rfind(|(c, when, _)| *c == ch && *when <= t).map_or(0, |f| f.2));
            self.run = Some(Conv { pre: t, acq: t, end: t + (23 * tad).div_ceil(8), code: code.min(1023), diff: false }); // 11.5 TAD of tad Fosc periods, 4 to a cycle
            return;
        }
        let n = u64::from(mem[self.clk] & 0x3F) + 1; // TAD = 2n Fosc periods
        let (lead, sample, end);
        if let Some((ph, ah)) = self.wide {
            // precharge and acquisition are counted in Fosc clocks (ADACQ = 0 with ADPRE != 0 is 8192),
            // the conversion is 14 TAD + 2 TCY (12 on the PIC16F132xx). `[A18]`
            let pre = u64::from(mem[ph] & 0x1F) << 8 | u64::from(mem[self.pre]);
            let mut acq = u64::from(mem[ah] & 0x1F) << 8 | u64::from(mem[self.acq]);
            if acq == 0 && pre != 0 {
                acq = 8192;
            }
            lead = t + pre.div_ceil(4);
            sample = t + (pre + acq).div_ceil(4);
            end = sample + (2 * n * self.conv_tad).div_ceil(4) + 2;
        } else {
            let (pre, acq) = (u64::from(mem[self.pre]), u64::from(mem[self.acq]));
            lead = t + (2 * n * pre).div_ceil(4);
            sample = t + (2 * n * (pre + acq)).div_ceil(4);
            end = t + (n * (2 * (pre + acq) + 23)).div_ceil(4);
        }
        let max = (1i32 << self.bits) - 1;
        let at = |ch: u8| i32::from(self.feed.iter().rfind(|(c, when, _)| *c == ch && *when <= sample).map_or(0, |f| f.2)).min(max);
        let diff = self.nch.is_some() && mem[self.con] & 2 != 0;
        let code = if diff { at(mem[self.pch] & 0x3F) - at(mem[self.nch.unwrap()] & 0x3F) } else { at(if self.wide.is_some() { mem[self.pch] } else { mem[self.pch] & 0x3F }) };
        self.run = Some(Conv { pre: lead, acq: sample, end, code, diff });
    }

    /// The 16-bit ADRES word for result `v` in the format ADCON0 selects (single-ended: FM bit; differential:
    /// FM[1:0] = 00 left/two's complement, 01 right/two's complement, 10 left/sign-magnitude, 11 right/sign-magnitude,
    /// DS40002343F 33.1.7 p.491-492). `[A112]` the difference of the two codes is taken as it is (the data sheet gives
    /// no transfer function) and limited to the range of the format: -2047 .. 2046 in two's complement (Equation 33-4
    /// p.493), -2047 .. 2047 in sign/magnitude (Equation 33-3 p.492).
    fn word(&self, con: u8, v: i32, diff: bool) -> u16 {
        if !diff {
            return if con & 4 != 0 { v as u16 } else { (v << (16 - self.bits)) as u16 };
        }
        let (neg, mag) = (v < 0, v.unsigned_abs().min(2047) as u16);
        match con >> 2 & 3 {
            0 => ((v.clamp(-2047, 2046) as u16) & 0xFFF) << 4,
            1 => v.clamp(-2047, 2046) as i16 as u16,
            2 => u16::from(neg) << 15 | mag << 4,
            _ => (if neg { 0xF800 } else { 0 }) | mag,
        }
    }

    /// Finish the conversions that end by cycle `now`: the results, ADGO and the next conversion of continuous mode or of a
    /// burst. The cycles they ended in are pushed to `ev`; returns whether ADIF and ADTIF have to be raised.
    pub fn sync(&mut self, mem: &mut [u8], now: u64, ev: &mut Vec<u64>) -> (bool, bool) {
        let (mut done, mut threshold) = (false, false);
        while let Some(c) = self.run.filter(|c| c.end <= now) {
            self.run = None;
            done = true;
            ev.push(c.end);
            let con = mem[self.con];
            if let Some(con1) = self.simple {
                let word = self.word(mem[con1] >> 5 & 4, c.code, false); // FM is ADCON1 bit 7
                [mem[self.resl], mem[self.resh]] = word.to_le_bytes();
                mem[self.con] &= !2;
                continue;
            }
            let Some(mut k) = self.comp.take() else { continue };
            // the range of the differential formats (Equations 33-3 and 33-4, see `word`)
            let code = if c.diff { c.code.clamp(-2047, if con & 8 != 0 { 2047 } else { 2046 }) } else { c.code };
            let (hit, again) = k.compute(mem, code, c.diff, con & 0x40 != 0, |v| self.word(con, v, c.diff));
            self.comp = Some(k);
            threshold |= hit;
            if again {
                self.start(mem, c.end, false); // [A14]
            } else {
                mem[self.con] &= !1;
            }
        }
        // between the samples of a pair too: clearing DSEN there ends the pair
        if done || self.run.is_some() || self.comp.as_ref().is_some_and(|k| k.first.is_some()) {
            self.show_stage(mem, now);
        }
        (done, threshold)
    }

    /// SLEEP: the simple ADC aborts a running conversion, the ADCC's waits for the clock `[A113]`.
    pub fn enter_sleep(&mut self, mem: &mut [u8], notes: &mut BTreeSet<String>) {
        if self.run.is_some() {
            if self.simple.is_some() {
                self.run = None;
                mem[self.con] &= !2;
                notes.insert("SLEEP aborts the running ADC conversion (ADCRC is not modelled)".into());
            } else {
                notes.insert("a conversion running at SLEEP waits for the wake-up (ADCRC is not modelled; the data sheet does not say)".into());
            }
        }
    }

    /// The part slept for `d` cycles with the conversion running: it goes on afterwards.
    pub fn shift(&mut self, d: u64) {
        if let Some(c) = self.run.as_mut() {
            for t in [&mut c.pre, &mut c.acq, &mut c.end] {
                *t += d;
            }
        }
    }

    /// Stimulus: the input of channel `ch` is code `v` (full scale = the part's resolution) from cycle `at` on.
    pub fn push_feed(&mut self, ch: u8, at: u64, v: u16) {
        self.feed.push((ch, at, v));
        self.feed.sort_by_key(|f| f.1); // stable: same cycle keeps file order
    }
}
