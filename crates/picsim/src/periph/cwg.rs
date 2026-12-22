//! CWG1 of the PIC18F27Q10 (DS40002043F ch.25 p.377-405): steering, full-bridge, half-bridge and push-pull modes, dead
//! band, auto-shutdown.
//!
//! Rules relied on:
//! * Data input (CWG1ISM, Table 25-1 p.389): 0001 CCP1, 0010 CCP2, 0011 PWM3, 0100 PWM4, 0101 CMP1, 0110 CMP2. The other sources (pin,
//!   DSM, CLC) are not modelled; the module then sees a low input and a note says so.
//! * Outputs CWG1A..D are PPS output codes 0x01..0x04 (Table 18-2 p.287).
//! * MODE (p.397): 000 asynchronous steering, 001 synchronous steering (STRy changes take effect on the next rising edge of the
//!   input, OVRy do not), 010 forward full bridge (A active, B and C inactive, D modulated), 011 reverse (C active, A and D
//!   inactive, B modulated, 25.2.3 p.382-385), 100 half bridge (A = input, B = inverted input, C copies A, D copies B), 101
//!   push-pull (the first input pulse goes to A, the next to B, ...; C copies A, D copies B), 11x reserved.
//! * Steering (25.2.4 p.386-388, STR p.401): STRy = 1 the pin shows the input with POLy, STRy = 0 it shows OVRy (no polarity).
//! * POLy = 1 inverts the output (CWGxCON1, p.398).
//! * Dead band (25.7-25.9 p.389-391): half bridge only (and the modulated output of a full bridge after a direction change):
//!   the turn-on of A (and C) is delayed by DBR, that of B (and D) by DBF, counted in CWG clock periods; an input that turns
//!   round before the count ends shows no pulse. The counts are double buffered: written with EN = 0 they go to the buffer at
//!   once; with EN = 1 the buffer is loaded at the rising edge after the first falling edge following LD = 1 (LD clears).
//! * Auto-shutdown (25.11 p.391-394, AS0 p.402): SHUTDOWN set by software or by an enabled source, flag CWG1IF set on the 0 -> 1
//!   change. Override levels: LSAC for A and C, LSBD for B and D (11 high, 10 low, 01 tri-state, 00 the inactive level with
//!   polarity). In steering modes only pins with STRy = 1 are affected. SHUTDOWN cannot be cleared while a source is active.
//!   After the clear (by software, or by hardware with REN = 1) the outputs stay overridden until the next rising edge of the input.
//! Assumptions `[A#]`:
//! * `[A73]` Dead band is exactly DBx CWG clock periods (the data sheet allows DBx to DBx + 1, Equation 25-1) and the CWG clock
//!   is Fosc (CS = 1, HFINTOSC, is counted as Fosc too and a note is added).
//! * `[A74]` After EN goes 1 the modes with a modulated output (half bridge, push-pull, full bridge) hold the inactive level
//!   until the first rising edge of the input; the steering modes follow the input at once.
//! * `[A75]` With EN = 0 the module drives its four outputs low (like `[A65]`).
//! * `[A76]` The AS0E pin source is looked at when a CWG register is written and at each edge of the input, not between those.
//!   The other shutdown sources (comparators, CLC, Timer2/4/6 postscaled) are not modelled; enabling them adds a note.
//! * `[A77]` Polarity: the register description (POLy = 1 inverts) is followed, not the text of 25.6.2 which says the opposite.
//! * `[A78]` A direction change of the full bridge (MODE[0] written while EN = 1) switches the static outputs at the next rising
//!   edge and delays the turn-on of the new modulated output by DBR (forward to reverse) or DBF (reverse to forward).

use super::clc::{Family16, Src16};
use super::{addr, Flag};
use devdesc::Device;

/// Hook sub-codes (CWG0 + sub-code).
pub const CON0: u8 = 0;
pub const CON1: u8 = 1;
pub const AS0: u8 = 2;
pub const AS1: u8 = 3;
pub const STR: u8 = 4;
pub const DBR: u8 = 5;
pub const DBF: u8 = 6;
pub const HOOKS: u8 = 7;

#[derive(Clone)]
pub struct Cwg {
    q41: bool,
    md: Option<(usize, u8)>,
    pub con0: usize,
    pub con1: usize,
    pub as0: usize,
    pub as1: usize,
    pub str_: usize,
    pub dbr: usize,
    pub dbf: usize,
    pub clk: usize,
    pub ism: usize,
    pub pps: Option<usize>,
    pub flag: Flag,
    /// The data input level.
    pub inp: bool,
    /// Push-pull sequencer: false = next pulse goes to A.
    seq: bool,
    /// A rising edge came since EN was set `[A74]`.
    started: bool,
    /// Outputs stay in the shutdown state until the next rising edge of the input.
    wait_rise: bool,
    /// STR bits in force (synchronous steering takes the register at a rising edge).
    str_eff: u8,
    /// Dead band count buffers.
    dbr_buf: u8,
    dbf_buf: u8,
    /// LD seen set; the first falling edge came since.
    ld_fall: bool,
    /// MODE[0] changed with EN = 1: the direction is still the old one, the next rising edge changes it `[A78]`.
    dir_chg: bool,
    /// Outputs that are tri-stated (bit y = CWG1A..D).
    pub hiz: u8,
}

/// The data input `code` (CWGxISM or CWGxDAT) of a PIC16 part; `None` when it is reserved or not modelled. Code 0 is the CWGxPPS pin.
/// PIC16F171xx DS40002343F 26.14.4 p.319, 180x6 DS40002325C 23.14.4 p.252, 153xx DS40001889E Register 30-9 p.357 (the same in DS40001897C
/// p.342), 183xx DS40001839E Register 20-4 p.215 (DS40001799F p.196, DS40001800E p.213, DS40001795 p.215).
pub fn input16(f: Family16, n: u8, code: u8) -> Option<Src16> {
    use Family16::*;
    use Src16::*;
    Some(match (f, code) {
        (_, 0) => CwgPin(n),
        (F183, 1 | 2) => Cmp(code),
        (F183, 3..=6) => Ccp(code - 2),
        (F183, 7 | 8) => Pwm(code - 5), // PWM5, PWM6 (RxyPPS codes 2, 3)
        (F183, 10..=13) => Clc(code - 9),
        (F183, _) => return None,
        (_, 1 | 2) => Ccp(code),
        (F171 | F153, 3..=6) => Pwm(code + 8), // PWM1S1P1 .. PWM2S1P2, PWM3 .. PWM6 (0Bh-0Eh)
        (F180, 3..=5) => Pwm(code + 8),
        (F180, 7) => Cmp(1),
        (F180, 8..=11) => Clc(code - 7),
        (F153, 8 | 9) => Cmp(code - 7),
        (F153, 10..=13) => Clc(code - 9),
        (F171, 12 | 13) => Cmp(code - 11),
        (F171, 14..=17) => Clc(code - 13),
        _ => return None,
    })
}

/// The auto-shutdown source ASyE of a PIC16 part; `None` when it is reserved or not modelled (Timer2/4/6 postscaled).
/// 171xx p.322, 180x6 p.255, 153xx Register 30-6 p.355 (DS40001897C p.340), 183xx Register 20-7 p.218 (DS40001799F p.199).
pub fn shutdown16(f: Family16, n: u8, y: u8) -> Option<Src16> {
    use Family16::*;
    use Src16::*;
    Some(match (f, y) {
        (_, 0) => CwgPin(n),
        (F171, 4 | 5) => Cmp(y - 3),
        (F171, 6) => Clc(2),
        (F171, 7) => Clc(4),
        (F180, 4) => Cmp(1),
        (F180, 5..=7) => Clc(y - 4),
        (F153, 2 | 3) => Cmp(y - 1),
        (F153, 4) => Clc(2),
        (F183, 1 | 2) => Cmp(y),
        (F183, 3) => Clc(2),
        (F183, 4) => Clc(4),
        _ => return None,
    })
}

/// RxyPPS code of CWGnA; B, C and D follow. 05h, on the 183xx 08h and 10h (the PPS tables cited at `Family16::output_code`).
pub fn code16(f: Family16, n: u8) -> u8 {
    if f == Family16::F183 { 8 * n } else { 5 }
}

/// What `Cwg` wants the outputs to do: the new level (`None` = tri-state) and the delay in Fosc ticks before it applies.
pub struct Change {
    pub level: Option<bool>,
    pub delay: u64,
}

impl Cwg {
    /// CWGn. The PIC16F153xx and 183xx call the clock and input registers CWGxCLKCON and CWGxDAT.
    pub fn find(dev: &Device, n: u8) -> Option<Cwg> {
        let a = |s: &str| addr(dev, &format!("CWG{n}{s}"));
        Some(Cwg {
            md: super::pmd(dev, &format!("CWG{n}MD")),
            q41: addr(dev, "ADCPCON").is_some(),
            con0: a("CON0")?,
            con1: a("CON1")?,
            as0: a("AS0")?,
            as1: a("AS1")?,
            str_: a("STR")?,
            dbr: a("DBR")?,
            dbf: a("DBF")?,
            clk: a("CLK").or_else(|| a("CLKCON"))?,
            ism: a("ISM").or_else(|| a("DAT"))?,
            pps: a("PPS"),
            flag: Flag::find(dev, &format!("CWG{n}IF"))?,
            inp: false,
            seq: false,
            started: false,
            wait_rise: false,
            str_eff: 0,
            dbr_buf: 0,
            dbf_buf: 0,
            ld_fall: false,
            dir_chg: false,
            hiz: 0,
        })
    }

    pub fn en(&self, m: &[u8]) -> bool {
        m[self.con0] & 0x80 != 0 && !self.md.is_some_and(|(a, b)| m[a] & b != 0)
    }

    /// The mode in force: a direction change waits for the rising edge.
    fn mode(&self, m: &[u8]) -> u8 {
        m[self.con0] & 7 ^ u8::from(self.dir_chg)
    }

    fn pol(&self, m: &[u8], y: usize) -> bool {
        m[self.con1] >> y & 1 != 0
    }

    /// PPS output code of the PPS source the data input comes from (CCP1 = 5, CCP2 = 6, PWM3 = 7, PWM4 = 8), if modelled.
    pub fn source(&self, m: &[u8]) -> Option<u8> {
        if self.q41 {
            return match m[self.ism] & 15 {
                1 => Some(5), 2..=7 => Some((m[self.ism] & 15) + 4),
                9 | 10 => Some((m[self.ism] & 15) + 4),
                12..=15 => Some((m[self.ism] & 15) + 12), _ => None,
            };
        }
        match m[self.ism] & 15 {
            n @ 1..=4 => Some(4 + n),
            n @ 5..=6 => Some(8 + n), // CMP1 = 0x0D, CMP2 = 0x0E
            _ => None,
        }
    }

    pub fn shutdown(&self, m: &[u8]) -> bool {
        m[self.as0] & 0x80 != 0
    }

    /// The shutdown levels are in force.
    fn overridden(&self, m: &[u8]) -> bool {
        self.shutdown(m) || self.wait_rise
    }

    /// Output `y` going to `level` is an active output of a mode with a dead band: a turn-on that waits goes on waiting.
    pub fn waits(&self, m: &[u8], y: usize, level: bool) -> bool {
        self.en(m) && !self.overridden(m) && (2..=4).contains(&self.mode(m)) && level != self.pol(m, y)
    }

    fn steering(&self, m: &[u8]) -> bool {
        self.mode(m) < 2
    }

    /// The ideal (pre-polarity) data of A..D in the steady state of the present input.
    fn data(&self, m: &[u8]) -> [bool; 4] {
        let i = self.inp;
        let go = i && self.started;
        match self.mode(m) {
            0 | 1 => [i; 4],
            2 => [true, false, false, go],
            3 => [false, go, true, false],
            4 => {
                let (a, b) = (go, self.started && !i);
                [a, b, a, b]
            }
            5 => {
                let (a, b) = (go && !self.seq, go && self.seq);
                [a, b, a, b]
            }
            _ => [false; 4],
        }
    }

    /// The level each output pin shows for `data` (`None` = tri-state), with steering, polarity and shutdown.
    fn finals(&self, m: &[u8], data: [bool; 4]) -> [Option<bool>; 4] {
        if !self.en(m) {
            return [Some(false); 4]; // [A75]
        }
        let stage = self.steering(m);
        let shut = self.overridden(m);
        let as0 = m[self.as0];
        let strv = if self.mode(m) == 1 { self.str_eff } else { m[self.str_] };
        let mut out = [None; 4];
        for (y, o) in out.iter_mut().enumerate() {
            let steered = strv >> y & 1 != 0;
            let pol = self.pol(m, y);
            *o = if stage && !steered {
                Some(m[self.str_] >> (4 + y) & 1 != 0) // OVRy, no polarity
            } else if shut {
                match as0 >> (if y % 2 == 0 { 2 } else { 4 }) & 3 {
                    3 => Some(true),
                    2 => Some(false),
                    1 => None,
                    _ => Some(pol),
                }
            } else {
                Some(data[y] ^ pol)
            };
        }
        out
    }

    /// Present outputs without any edge (after a register write, EN, shutdown change).
    pub fn now(&self, m: &[u8]) -> [Change; 4] {
        let f = self.finals(m, self.data(m));
        f.map(|level| Change { level, delay: 0 })
    }

    /// The input source changed to `new`. Returns the output changes and whether a pending (delayed) change must be dropped first.
    pub fn edge(&mut self, m: &mut [u8], new: bool) -> [Change; 4] {
        m[self.con1] = m[self.con1] & !0x20 | u8::from(new) << 5;
        let old = self.data(m);
        let was = self.inp;
        self.inp = new;
        let turned = self.dir_chg && self.en(m) && new && !was;
        if turned {
            self.dir_chg = false;
        }
        let mode = self.mode(m);
        let mut dly = [0u64; 4];
        if self.en(m) && new != was {
            if new {
                if self.wait_rise {
                    self.wait_rise = false;
                }
                if mode == 1 {
                    self.str_eff = m[self.str_] & 15; // only STR is synchronised
                }
                if self.ld_fall {
                    // The buffers load at the rising edge that follows the first falling edge after LD was set.
                    self.dbr_buf = m[self.dbr] & 63;
                    self.dbf_buf = m[self.dbf] & 63;
                    self.ld_fall = false;
                    m[self.con0] &= !0x40;
                }
                self.started = true;
            } else {
                if m[self.con0] & 0x40 != 0 {
                    self.ld_fall = true;
                }
                if mode == 5 && self.started && !self.overridden(m) {
                    self.seq = !self.seq; // the next pulse goes to the other output, from the falling edge on
                }
            }
        }
        let new_data = self.data(m);
        let (r, f) = (u64::from(self.dbr_buf), u64::from(self.dbf_buf));
        if mode == 4 {
            dly = [r, f, r, f];
        } else if (mode == 2 || mode == 3) && turned {
            dly = if mode == 3 { [0, r, 0, 0] } else { [0, 0, 0, f] }; // [A78]
        }
        let fin = self.finals(m, new_data);
        let shut = self.overridden(m);
        let mut i = 0;
        fin.map(|level| {
            let y = i;
            i += 1;
            let turn_on = !shut && !old[y] && new_data[y]; // the override levels know no dead band (26.10.3)
            Change { level, delay: if turn_on { dly[y] } else { 0 } }
        })
    }

    /// EN went 0 -> 1 with the data input at `lvl` `[A74]`.
    pub fn enable(&mut self, m: &mut [u8], lvl: bool) {
        self.inp = lvl;
        m[self.con1] = m[self.con1] & !0x20 | u8::from(lvl) << 5;
        self.seq = false;
        self.started = false;
        self.wait_rise = false;
        self.ld_fall = false;
        self.dir_chg = false;
        self.str_eff = m[self.str_] & 15;
        m[self.con0] &= !0x40; // LD cannot be set in the cycle that sets EN
        self.hiz = 0;
    }

    pub fn disable(&mut self) {
        self.seq = false;
        self.started = false;
        self.wait_rise = false;
        self.ld_fall = false;
        self.dir_chg = false;
        self.hiz = 0;
    }

    /// LD set while enabled: the buffers load at the rising edge after the next falling edge.
    pub fn ld_set(&mut self) {
        self.ld_fall = false;
    }

    /// MODE was written while EN = 1. The other full-bridge direction: a second change before the edge takes the first one back.
    /// Synchronous steering starts with the STR in force.
    pub fn mode_written(&mut self, m: &[u8], old: u8, new: u8) {
        if new & 7 == 1 && old & 7 != 1 {
            self.str_eff = m[self.str_] & 15;
        }
        if new & 6 != 2 {
            self.dir_chg = false;
        } else if (new ^ old) & 7 == 1 {
            self.dir_chg = !self.dir_chg;
        }
    }

    /// After a shutdown clear the outputs stay overridden until the next rising edge of the input.
    pub fn wait_rise_set(&mut self) {
        self.wait_rise = true;
    }

    /// A shutdown event resets the push-pull sequencer (25.2.2).
    pub fn reset_seq(&mut self) {
        self.seq = false;
    }

    /// DBR/DBF written with EN = 0: the buffers take the registers.
    pub fn load_buffers(&mut self, m: &[u8]) {
        self.dbr_buf = m[self.dbr] & 63;
        self.dbf_buf = m[self.dbf] & 63;
    }
}
