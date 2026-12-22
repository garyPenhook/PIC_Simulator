//! Configurable logic cells CLC1-CLC8 of the PIC18F27Q10 (DS40002043F ch.26 p.406-426).
//!
//! Rules relied on:
//! * CLCxCON (p.416): EN bit 7, OUT bit 5 (read only), INTP bit 4, INTN bit 3, MODE bits 2:0. CLCxPOL (p.417): POL bit 7, G4POL..G1POL
//!   bits 3:0. CLCxSELy (p.418-421): DyS bits 5:0. CLCxGLSy (p.422-425): bit 2(k-1)+1 = GyDkT, bit 2(k-1) = GyDkN (k = data input 1-4).
//!   CLCDATA (p.426): MLCxOUT bit x-1. With EN = 0 the cell has a logic zero output (p.416). A reset clears CLCxCON only (26.4 p.412).
//! * Gate (Figure 26-2 p.408, Table 26-1 p.410): lcxgy = (OR over the enabled terms dkT / dkN) XOR GyPOL. No enabled term gives GyPOL.
//! * Logic functions (Figure 26-3 p.411), g1..g4 = lcxg1..lcxg4:
//!   000 AND-OR (g1 & g2) | (g3 & g4); 001 OR-XOR (g1 | g2) ^ (g3 | g4); 010 AND g1 & g2 & g3 & g4; 011 S-R latch S = g1 | g2, R = g3 | g4;
//!   100 D flip-flop with S and R: D = g2, clock = g1 (rising), S = g4, R = g3; 101 D flip-flop with R: D = g4 | g2, clock g1, R = g3;
//!   110 J-K flip-flop with R: J = g2, K = g4, clock g1, R = g3; 111 transparent latch with S and R: D = g2, LE = g3, S = g4, R = g1.
//! * The output is the logic result XOR POL; a rising edge sets CLCxIF when INTP = 1, a falling edge when INTN = 1 (26.2 p.411).
//! * Output PPS codes CLC1OUT..CLC8OUT = 0x18..0x1F (Table 18-2 p.287); input codes in DS table "CLC Data Input Sources" p.409 (see `Periph::clc_input`).
//!
//! Assumptions `[A#]`:
//! * `[A83]` The cell is evaluated at the end of every instruction and at every event that changes one of its modelled inputs; it has no
//!   propagation delay (the data sheet gives it only in 39.4.20 p.715). The text of 26.1.2 says the data are "ANDed" in the gate; the figure
//!   and Table 26-1 show the enable AND per term and the OR across terms, which is what is modelled.
//! * `[A84]` In the latch and flip-flop modes the data sheet does not say which of R and S wins when both are 1: reset wins.
//! * `[A85]` Disabling the cell clears the flip-flop; enabling it takes the present clock level as the previous one (no edge).
//! * `[A86]` Modelled inputs: the CLCIN0-7 pins (CLCINxPPS), CCP1/CCP2, PWM3/PWM4, CMP1/CMP2, CWG1A/CWG1B and the CLC outputs. The clocks,
//!   timer overflows, EUSART/SPI lines, DSM, ZCD and IOC flag read low (note when a gate uses one).
//! * `[A87]` Loops through combinational cells are iterated at most 8 times per instant; a ring that has not settled then is left as it is.
//!
//! The PIC16 parts have the same cell (`Pic16::sync_clcs` evaluates it); what differs is where the registers are, the data input
//! table and the output codes: `Family16` below, `[A174]`-`[A176]` in docs/FACTS-SIM.md.

use super::Flag;
use devdesc::Device;

#[derive(Clone)]
pub struct Clc {
    pub n: u8,
    pub md: Option<(usize, u8)>,
    pub bank: Option<[u8; 10]>,
    pub con: usize,
    pub pol: usize,
    pub sel: [usize; 4],
    pub gls: [usize; 4],
    pub flag: Flag,
    /// PPS output code: CLC1OUT = 0x18 .. CLC8OUT = 0x1F.
    pub sig: u8,
    /// Output after POL.
    pub out: bool,
    /// Flip-flop / latch state before POL.
    pub q: bool,
    /// Level of lcxg1 at the last evaluation (clock of the flip-flops).
    pub clk: bool,
    /// The cell was enabled at the last evaluation.
    pub on: bool,
}

impl Clc {
    pub fn regs(&self) -> [usize; 10] {
        [self.con, self.pol, self.sel[0], self.sel[1], self.sel[2], self.sel[3], self.gls[0], self.gls[1], self.gls[2], self.gls[3]]
    }
    pub fn values(&self, m: &crate::mem::DataMem) -> [u8; 10] {
        self.bank.unwrap_or_else(|| self.regs().map(|a| m.mem[a]))
    }
    /// Q41 uses CLCSELECT and one register window for four independent logic cells (DS ch.22).
    pub fn find_q41(dev: &Device, n: u8) -> Option<Self> {
        let a = |s: &str| dev.find_sfr(&format!("CLCn{s}")).map(|x| x.addr as usize);
        Some(Self { n, md: super::pmd(dev, &format!("CLC{n}MD")), bank: Some([0; 10]), con: a("CON")?, pol: a("POL")?,
            sel: [a("SEL0")?, a("SEL1")?, a("SEL2")?, a("SEL3")?],
            gls: [a("GLS0")?, a("GLS1")?, a("GLS2")?, a("GLS3")?],
            flag: Flag::find(dev, &format!("CLC{n}IF"))?, sig: 0x17 + n,
            out: false, q: false, clk: false, on: false })
    }
    pub fn find(dev: &Device, n: u8) -> Option<Clc> {
        let a = |s: &str| dev.find_sfr(&format!("CLC{n}{s}")).map(|x| x.addr as usize);
        Some(Clc {
            n,
            md: super::pmd(dev, &format!("CLC{n}MD")),
            bank: None,
            con: a("CON")?,
            pol: a("POL")?,
            sel: [a("SEL0")?, a("SEL1")?, a("SEL2")?, a("SEL3")?],
            gls: [a("GLS0")?, a("GLS1")?, a("GLS2")?, a("GLS3")?],
            flag: Flag::find(dev, &format!("CLC{n}IF"))?,
            sig: 0x17 + n,
            out: false,
            q: false,
            clk: false,
            on: false,
        })
    }
}

/// A CLC data input of a PIC16 part.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Src16 {
    /// The pin CLCINnPPS selects.
    Pin(u8),
    Ccp(u8),
    /// A PWM output, by its RxyPPS code.
    Pwm(u8),
    Cmp(u8),
    Clc(u8),
    /// TXn/CKn of an EUSART.
    Tx(u8),
    Iocif,
    /// CWG1A, CWG1B: output 0, 1.
    Cwg(u8),
    /// The pin CWGnPPS selects (a source of the CWG only).
    CwgPin(u8),
}

/// The PIC16 families by their CLC input table and output codes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Family16 {
    /// PIC16F171xx (DS40002343F Table 30-2 p.379); the PIC16F131xx (DS40002519D Table 28-2 p.307) and PIC16F132xx (DS40002686B
    /// Table 28-2 p.349) number the sources they have the same way.
    F171,
    /// PIC16(L)F153xx: DS40001897C Table 31-2 p.346, the same in DS40001889E p.361, DS40001865F p.356, DS40001853E p.359, DS40001866E p.404.
    F153,
    /// PIC16F180x6: DS40002325C Table 28-2 p.296.
    F180,
    /// PIC16(L)F183xx: DS40001839E Table 21-1 p.222, DS40001799F Table 21-1 p.203, DS40001800E and DS40001795 Table 21-1.
    F183,
}

impl Family16 {
    /// `name` with "PIC16LF" already read as "PIC16F".
    pub fn of(name: &str) -> Option<Self> {
        Some(match name.get(..8)? {
            "PIC16F17" | "PIC16F13" => Self::F171,
            "PIC16F15" => Self::F153, // the PIC16F152xx has no CLC
            "PIC16F18" if name.starts_with("PIC16F180") => Self::F180,
            "PIC16F18" => Self::F183,
            _ => return None,
        })
    }

    /// The RxyPPS code of CLCnOUT: 01h-04h (DS40002343F Table 18-2 p.202, DS40002519D p.188, DS40002686B p.207, DS40002325C p.170,
    /// DS40001897C Table 15-4 p.190), 04h-07h on the PIC16F183xx (DS40001839E Register 13-2 p.163, DS40001799F p.145).
    pub fn output_code(self, n: u8) -> u8 {
        if self == Self::F183 { 3 + n } else { n }
    }

    /// The source of data input `code` (LCxDyS), or `None` for one that is reserved or not modelled.
    pub fn source(self, code: u8) -> Option<Src16> {
        use Src16::*;
        Some(match (self, code) {
            (_, 0..=3) => Pin(code),
            (Self::F171, 20 | 21) => Ccp(code - 19),
            (Self::F171, 22..=25) => Pwm(code - 22 + 0x0B), // PWM1S1P1 .. PWM2S1P2
            (Self::F171, 31 | 32) => Cmp(code - 30),
            (Self::F171, 34) => Iocif,
            (Self::F171, 35..=38) => Clc(code - 34),
            (Self::F171, 39 | 40) => Tx(code - 38),
            (Self::F171, 45 | 46) => Cwg(code - 45),
            (Self::F171, 47 | 48) => Pwm(code - 47 + 0x2C), // PWM1, PWM2 of the PIC16F131xx
            (Self::F153, 15 | 16) => Ccp(code - 14),
            (Self::F153, 17..=20) => Pwm(code - 17 + 0x0B), // PWM3 .. PWM6
            (Self::F153, 22 | 23) => Cmp(code - 21),
            (Self::F153, 25) => Iocif,
            (Self::F153, 26..=29) => Clc(code - 25),
            (Self::F153, 31) => Tx(1),
            (Self::F153, 33) => Tx(2),
            (Self::F153, 38 | 39) => Cwg(code - 38),
            (Self::F180, 19 | 20) => Ccp(code - 18),
            (Self::F180, 21..=23) => Pwm(code - 21 + 0x0B), // PWM3 .. PWM5
            (Self::F180, 27) => Iocif,
            (Self::F180, 28..=31) => Clc(code - 27),
            (Self::F180, 32 | 33) => Tx(code - 31),
            (Self::F180, 38 | 39) => Cwg(code - 38),
            (Self::F183, 4..=7) => Clc(code - 3),
            (Self::F183, 12..=15) => Ccp(code - 11),
            (Self::F183, 16 | 17) => Pwm(code - 16 + 2), // PWM5, PWM6
            (Self::F183, 22) => Tx(1),
            (Self::F183, 27) => Iocif,
            _ => return None,
        })
    }
}

/// Gate output for the GLS register `gls`, the polarity bit `pol` and the four selected data inputs `d`.
pub fn gate(gls: u8, pol: bool, d: [bool; 4]) -> bool {
    let mut any = false;
    for (k, &v) in d.iter().enumerate() {
        any |= gls >> (2 * k + 1) & 1 != 0 && v || gls >> (2 * k) & 1 != 0 && !v;
    }
    any != pol
}

/// Next logic value (before POL) of mode `mode` for gate outputs `g` (g1..g4), the stored state `q` and the previous clock level.
pub fn logic(mode: u8, g: [bool; 4], q: bool, clk: bool) -> bool {
    let rise = g[0] && !clk;
    match mode & 7 {
        0 => g[0] && g[1] || g[2] && g[3],
        1 => (g[0] || g[1]) != (g[2] || g[3]),
        2 => g[0] && g[1] && g[2] && g[3],
        3 => {
            let (s, r) = (g[0] || g[1], g[2] || g[3]);
            if r { false } else { s || q }
        }
        4 => {
            if g[2] {
                false
            } else if g[3] {
                true
            } else if rise {
                g[1]
            } else {
                q
            }
        }
        5 => {
            if g[2] {
                false
            } else if rise {
                g[3] || g[1]
            } else {
                q
            }
        }
        6 => {
            if g[2] {
                false
            } else if rise {
                match (g[1], g[3]) {
                    (false, false) => q,
                    (true, false) => true,
                    (false, true) => false,
                    (true, true) => !q,
                }
            } else {
                q
            }
        }
        _ => {
            if g[0] {
                false
            } else if g[3] {
                true
            } else if g[2] {
                g[1]
            } else {
                q
            }
        }
    }
}
