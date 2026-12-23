//! PIC18 core: the standard instruction set of DS40002214G Table 45-2 (pp.805-808), executed from the
//! program bytes pic-as wrote. Cycle counts are the table's: 1, +1 when the PC changes, +the length in
//! words of the skipped instruction for a taken skip, 2 for MOVFF/LFSR/TBLRD/TBLWT, 3 for MOVFFL.
//! Interrupts, resets other than the first, SLEEP and the Q41 hardware context are later milestones (S3).

use crate::mem::{DataMem, Special};
use crate::periph::{Periph, ResetKind};
use devdesc::Device;
use std::collections::{BTreeMap, BTreeSet};

/// Cycles a Sleep with an interrupt enabled but nothing scheduled that could set a flag moves on per step (`sleep_step`).
const IDLE_SLEEP_STEP: u64 = 1 << 16;

pub const C: u8 = 1;
pub const DC: u8 = 2;
pub const Z: u8 = 4;
pub const OV: u8 = 8;
pub const N: u8 = 16;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Running,
    /// SLEEP executed; ends by a watchdog time-out or an enabled interrupt flag.
    Sleeping,
}

pub struct Pic18 {
    pub m: DataMem,
    pub prog: Vec<u8>,
    /// Bytes outside program memory that TBLRD can see (user ID, configuration, EEPROM image, device ID).
    pub aux: BTreeMap<u32, u8>,
    pub pc: u32,
    pub cycles: u64,
    pub icount: u64,
    pub state: State,
    pub depth: u32,
    pub stack: Vec<u32>,
    /// FSR1 when each live call was made, by return-stack level (the level the call's return address went to; level 0 is
    /// the routine at the bottom). Noted at every push, and again when the PC reaches a routine's first instruction
    /// (`entry_watch`): a routine entered by a jump (XC8 -O3/-Os turns CALL; RETURN into GOTO, after pushing the callee's
    /// arguments) takes over the level of the routine that jumped. The debugger works out the frame of each call on XC8's
    /// software stack from it (`DebugInfo::frames`). `None` until a call at that level, and after a Reset.
    pub entry_sp: Vec<Option<u32>>,
    /// By the same level: true when an interrupt pushed the return address there (it is the instruction to resume, not the
    /// one after a CALL).
    pub entry_irq: Vec<bool>,
    /// The first instructions of the routines whose entry FSR1 is noted in `entry_sp` (`DebugInfo::entry_points`: `main`,
    /// which start-up code enters with GOTO, and the routines with a frame on the software stack), sorted.
    pub entry_watch: Vec<u32>,
    pub shadow: (u8, u8, u8),
    /// Configuration fields as programmed by the loaded image.
    pub cfg: crate::config::Config,
    cfg_regs: Vec<devdesc::ConfigRegister>,
    /// SFR addresses of the registers whose reset value depends on the configuration.
    cfg_sfrs: BTreeMap<&'static str, usize>,
    pub p: Periph,
    dma: Option<crate::dma::Dma>,
    /// The end-of-instruction peripheral sync may be skipped while no model has anything due (`Periph::tick`). Set by a
    /// run (`Machine::run`), which calls `settle` before it returns; with it set, `p` and the peripheral registers of `m`
    /// can lag behind `cycles` between instructions.
    pub lazy: bool,
    /// The cycle a sleeping step may jump to at most: the end of the run under way (`Machine::run`), so a long Sleep does
    /// not carry the part past it. `u64::MAX` outside a run.
    pub sleep_horizon: u64,
    /// Interrupts being served, innermost last (`true` = high priority).
    pub in_service: Vec<bool>,
    /// `[A108]` A request that arrived while the program ran waits one instruction (the one already fetched); this is the
    /// cycle it was raised. Only the Q10/K22 core (no vector table).
    irq_defer: Option<(u64, u64)>,
    /// Registers saved by the vectored controller's hardware context (Q41), innermost last.
    ctx: Vec<Ctx>,
    /// PIRn/PIEn/IPRn addresses per interrupt register group n.
    irq: Vec<[usize; 3]>,
    intcon: usize,
    /// RCON when it holds IPEN (bit 7) and INTCON does not (PIC18(L)F2x/4xK22, DS40001412H Register 4-1 p.56).
    rcon_ipen: Option<usize>,
    /// CPUDOZE, on the parts that have it.
    cpudoze: Option<usize>,
    /// The register whose bit 7 is IDLEN: CPUDOZE, or OSCCON on the K22 (DS40001412H Register 2-1).
    idlen: Option<usize>,
    /// Interrupt sources outside the PIRn/PIEn groups, in INTCON and INTCON3 (K22: TMR0, INT0, RB, INT1, INT2; Fig. 9-1 p.107):
    /// flag (register, mask), enable (register, mask), priority (register, mask), `None` for INT0, always high (9.2 p.106).
    core_irq: Vec<((usize, u8), (usize, u8), Option<(usize, u8)>)>,
    vic: bool,
    vec_high: u32,
    vec_low: u32,
    /// IVTBASEL/H/U, IVTADL/H/U and INTCON1 on the Q41 (zero when absent).
    ivtbase: [usize; 3],
    ivtad: [usize; 3],
    intcon1: usize,
    /// Messages about things the model does not do (undefined opcode, stray address), deduplicated.
    pub notes: BTreeSet<String>,
    wide_fsr: bool,
    /// ADDFSR/SUBFSR are standard instructions (Q41, DS40002214G 45.2 p.864) rather than extended ones that need
    /// XINST (Q10, DS40002043F 38.2 p.681).
    std_addfsr: bool,
    /// XINST is ON in the configuration words (the setting named ON, 0 on the Q parts, 1 on the K22): the extended instruction set is on.
    xinst: bool,
    stk_mask: u8,
    /// A stack over- or underflow with STVREN = 1 during this step: the reset happens at its end `[A99]`.
    stk_fault: Option<ResetKind>,
    /// The MCLR pin as the stimulus drives it: (from cycle, level), the next one to apply, the pin is low, the part is held in reset `[A100]`.
    mclr_ev: Vec<(u64, u8)>,
    mclr_next: usize,
    mclr_low: bool,
    mclr_hold: bool,
    pc_mask: u32,
    /// The device description, to rebuild the peripherals on a reset that is not a power-on reset.
    dev: Device,
    /// Stimulus text applied again to the rebuilt peripherals after such a reset (set by `Machine::load_stimulus`).
    pub stim: Option<String>,
    /// The peripherals as a warm reset rebuilds them (bound, stimulus applied), for the stimulus text they were built
    /// from. `bind` writes only `special`, the same for every call, so a clone stands in for a new bind (P2).
    reset_p: Option<(Option<String>, Box<Periph>)>,
    /// MCLR-column reset values (Table 9-3): register address, bits set, bits cleared; `u`, `q`, `x` bits are left alone.
    mclr: Vec<(usize, u8, u8)>,
    pcon0: Option<usize>,
    pcon1: Option<usize>,
    /// PIC18(L)F2x/4xK22 oscillator status (`osc_status`): OSCCON, OSCCON2, OSCTUNE, and the FOSC and PLLCFG configuration fields.
    osc: Option<(usize, usize, usize)>,
    oscillator: crate::oscillator::Oscillator,
    /// PIRx register and mask of CSWIF (Q10 PIR1 bit 6, Q41 PIR0 bit 3).
    cswif: Option<(usize, u8)>,
    fosc_cfg: u8,
    pllcfg: bool,
    /// TO and PD of STATUS (`[A129]`): read only, 1 after a power-on reset, set by CLRWDT. 0 on a part whose STATUS has neither.
    status_ro: u8,
}

/// What the vectored interrupt controller saves on entry (DS40002214G 11.6 p.120-121).
#[derive(Clone, Default)]
struct Ctx {
    w: u8,
    status: u8,
    bsr: u8,
    fsr: [u8; 6],
    prod: [u8; 2],
    pclat: [u8; 2],
}

#[inline]
fn add8(a: u8, b: u8, cin: u8) -> (u8, u8) {
    let t = u16::from(a) + u16::from(b) + u16::from(cin);
    let r = t as u8;
    let mut f = 0;
    if t > 0xFF {
        f |= C;
    }
    if (a & 15) + (b & 15) + cin > 15 {
        f |= DC;
    }
    if (a ^ r) & (b ^ r) & 0x80 != 0 {
        f |= OV;
    }
    (r, f | zn(r))
}

#[inline]
fn zn(r: u8) -> u8 {
    (if r == 0 { Z } else { 0 }) | (r & 0x80) >> 3
}

/// Words in the instruction starting with `w` (what a skip steps over).
fn words(w: u16) -> u32 {
    match w >> 12 {
        0xC => 2,
        0xE if matches!(w >> 8, 0xEC..=0xEF) => 2,
        0x0 if w & 0xFFF0 == 0x0060 => 3,
        _ => 1,
    }
}

impl Pic18 {
    pub fn new(dev: &Device) -> Result<Pic18, String> {
        let mut m = DataMem::new(dev)?;
        let p = Periph::bind(dev, &mut m);
        let dma = crate::dma::Dma::bind(dev, &mut m);
        let intcon = dev
            .find_sfr("INTCON")
            .or_else(|| dev.find_sfr("INTCON0"))
            .map(|s| s.addr as usize)
            .ok_or_else(|| format!("{}: no INTCON", dev.device.name))?;
        let mut irq = Vec::new();
        for n in 0..16 {
            if let (Some(a), Some(b), Some(c)) =
                (dev.find_sfr(&format!("PIR{n}")), dev.find_sfr(&format!("PIE{n}")), dev.find_sfr(&format!("IPR{n}")))
            {
                irq.push([a.addr as usize, b.addr as usize, c.addr as usize]);
                for x in [a, b, c] {
                    if m.special[x.addr as usize] == Special::None {
                        m.special[x.addr as usize] = Special::Core;
                    }
                }
            } else {
                irq.push([0; 3]);
            }
        }
        m.special[intcon] = Special::Core;
        // PIC18(L)F2x/4xK22: OSCCON has IRCF and no OSCCON1 (DS40001412H Register 2-1 p.30).
        let osc = match (dev.find_sfr("OSCCON"), dev.find_sfr("OSCCON2"), dev.find_sfr("OSCTUNE")) {
            (Some(a), Some(b), Some(c)) if a.fields.iter().any(|f| f.name == "IRCF") && dev.find_sfr("OSCCON1").is_none() => {
                for x in [a, b, c] {
                    if m.special[x.addr as usize] == Special::None {
                        m.special[x.addr as usize] = Special::Core;
                    }
                }
                Some((a.addr as usize, b.addr as usize, c.addr as usize))
            }
            _ => None,
        };
        let field = |reg: &str, f: &str| dev.find_sfr(reg).and_then(|s| s.fields.iter().chain(&s.legacy).find(|x| x.name == f).map(|x| (s.addr as usize, 1u8 << x.pos)));
        // By register name: another register can have an IPEN field (the Q41's ADCON1.IPEN is the ADC's).
        let rcon_ipen = (field("INTCON", "IPEN").is_none() && field("INTCON0", "IPEN").is_none()).then(|| field("RCON", "IPEN").map(|(a, _)| a)).flatten();
        let mut core_irq = Vec::new();
        if rcon_ipen.is_some() {
            for (fl, en, pr) in [("TMR0IF", "TMR0IE", Some(("INTCON2", "TMR0IP"))), ("INT0IF", "INT0IE", None), ("RBIF", "RBIE", Some(("INTCON2", "RBIP")))] {
                if let (Some(f), Some(e)) = (field("INTCON", fl), field("INTCON", en)) {
                    core_irq.push((f, e, pr.and_then(|(r, b)| field(r, b))));
                }
            }
            for (fl, en, pr) in [("INT1IF", "INT1IE", "INT1IP"), ("INT2IF", "INT2IE", "INT2IP")] {
                if let (Some(f), Some(e)) = (field("INTCON3", fl), field("INTCON3", en)) {
                    core_irq.push((f, e, field("INTCON3", pr)));
                }
            }
        }
        let depth = dev.memory.hw_stack.max(1);
        let hi = m.regs.fsr[0] + 1;
        let wide_fsr = m.implemented[hi as usize] > 0x0F;
        let prog = vec![0xFF; dev.memory.program.size as usize];
        let mut p = Pic18 {
            m,
            prog,
            aux: BTreeMap::new(),
            pc: dev.vectors.reset,
            cycles: 0,
            icount: 0,
            state: State::Running,
            depth,
            stack: vec![0; depth as usize + 1],
            shadow: (0, 0, 0),
            cfg: crate::config::Config::decode(&dev.config, &BTreeMap::new()),
            cfg_regs: dev.config.clone(),
            cfg_sfrs: ["OSCCON1", "OSCCON2", "OSCFRQ", "WDTCON0", "WDTCON1"]
                .into_iter()
                .filter_map(|n| dev.find_sfr(n).map(|s| (n, s.addr as usize)))
                .collect(),
            p,
            dma,
            in_service: Vec::new(),
            irq_defer: None,
            ctx: Vec::new(),
            irq,
            intcon,
            rcon_ipen,
            cpudoze: dev.find_sfr("CPUDOZE").map(|s| s.addr as usize),
            idlen: dev.sfr.iter().find(|s| (s.name == "CPUDOZE" || s.name == "OSCCON") && s.fields.iter().any(|f| f.name == "IDLEN")).map(|s| s.addr as usize),
            core_irq,
            osc,
            oscillator: crate::oscillator::Oscillator::new(dev),
            cswif: crate::oscillator::Oscillator::new(dev).delayed().then(|| ()).and_then(|()| dev.sfr.iter().find_map(|r| r.fields.iter().find(|f| f.name == "CSWIF").map(|f| (r.addr as usize, 1u8 << f.pos)))),
            fosc_cfg: 0,
            pllcfg: false,
            vic: dev.find_sfr("SHADCON").is_some(),
            vec_high: dev.vectors.interrupt_high,
            vec_low: dev.vectors.interrupt_low,
            ivtbase: ["IVTBASEL", "IVTBASEH", "IVTBASEU"].map(|n| dev.find_sfr(n).map_or(0, |s| s.addr as usize)),
            ivtad: ["IVTADL", "IVTADH", "IVTADU"].map(|n| dev.find_sfr(n).map_or(0, |s| s.addr as usize)),
            intcon1: dev.find_sfr("INTCON1").map_or(0, |s| s.addr as usize),
            notes: BTreeSet::new(),
            wide_fsr,
            std_addfsr: dev.find_sfr("SHADCON").is_some(),
            xinst: false,
            stk_mask: (depth + 1).next_power_of_two() as u8 - 1,
            entry_sp: vec![None; depth as usize + 2],
            entry_irq: vec![false; depth as usize + 2],
            entry_watch: Vec::new(),
            stk_fault: None,
            mclr_ev: Vec::new(),
            mclr_next: 0,
            mclr_low: false,
            mclr_hold: false,
            pc_mask: (dev.memory.program.size.next_power_of_two() - 1) & !1,
            dev: dev.clone(),
            stim: None,
            reset_p: None,
            lazy: crate::periph::check_lazy(),
            sleep_horizon: u64::MAX,
            mclr: dev
                .sfr
                .iter()
                .filter(|s| s.width == 8 && s.mclr.len() == 8 && s.name != "STATUS" && s.name != "PCON0")
                .map(|s| {
                    let (mut set, mut clr) = (0u8, 0u8);
                    for (i, c) in s.mclr.chars().enumerate() {
                        match c {
                            '1' => set |= 0x80 >> i,
                            '0' => clr |= 0x80 >> i,
                            _ => {}
                        }
                    }
                    (s.addr as usize, set, clr)
                })
                .filter(|&(_, set, clr)| set | clr != 0)
                .collect(),
            pcon0: dev.find_sfr("PCON0").map(|s| s.addr as usize),
            pcon1: dev.find_sfr("PCON1").map(|s| s.addr as usize),
            status_ro: dev
                .find_sfr("STATUS")
                .map_or(0, |s| {
                    // TO/PD on the PIC18F27Q10, nTO/nPD on the PIC18F16Q41 (the legacy list has the other spelling).
                    let is = |n: &str| ["TO", "PD", "nTO", "nPD"].iter().any(|x| n.eq_ignore_ascii_case(x));
                    s.fields.iter().chain(&s.legacy).filter(|f| f.width == 1 && is(&f.name)).fold(0, |m, f| m | 1u8 << f.pos)
                }),
        };
        // The pack gives the PIC18F16Q41's STATUS as `-xxxxxxx`; the data sheet has TO = PD = 1 at POR/BOR (DS40002214G 7.7.7 p.40).
        let st = p.m.regs.status as usize;
        p.m.mem[st] |= p.status_ro;
        // PIC18(L)F2x/4xK22: the oscillator status and the CCP pins as the unprogrammed configuration words give them, until a program's
        // configuration is loaded (`apply_decoded_config`).
        if p.osc.is_some() {
            p.fosc_cfg = p.cfg.get("FOSC").unwrap_or(0) as u8;
            p.pllcfg = p.cfg.get("PLLCFG").is_some_and(|v| v != 0);
            p.osc_status();
            p.p.route_k22_ccp(p.cfg.get("CCP2MX").is_none_or(|v| v != 0), p.cfg.get("CCP3MX").is_none_or(|v| v != 0));
        }
        for a in p.oscillator.addresses() { p.m.special[a] = Special::Core; }
        if let Some(a) = p.cpudoze { p.m.special[a] = Special::Core; } // modelled: IDLEN is read by `sleep`
        for (name, v) in crate::config::reset_sfrs(&p.cfg, p.vic) {
            if let Some(&a) = p.cfg_sfrs.get(name) { p.m.mem[a] = v & p.m.implemented[a]; }
        }
        p.update_clock();
        Ok(p)
    }

    /// Put a hex image into program memory (and the auxiliary regions).
    pub fn load(&mut self, img: &crate::hex::Image) {
        for (&a, &b) in &img.bytes {
            if (a as usize) < self.prog.len() {
                self.prog[a as usize] = b;
            } else {
                self.aux.insert(a, b);
            }
        }
        let aux = &self.aux;
        self.p.load_eeprom(|a| aux.get(&a).copied());
        self.apply_config();
    }

    /// Decode the configuration words and set the SFR reset values that depend on them. Called on every load, and
    /// a reset builds a fresh core and loads again, so it runs after every power-on reset.
    fn apply_config(&mut self) {
        self.oscillator.cancel(); // a reset or a new program abandons a clock switch
        self.cfg.redecode(&self.cfg_regs, &self.aux);
        self.apply_decoded_config();
    }

    /// The read-only status bits of the K22 oscillator (DS40001412H Registers 2-1, 2-2 p.30-31; PLL selection Table 2-1 p.28):
    /// OSCCON.OSTS (bit 3) = 1 while the part runs from the FOSC clock (SCS = 00), OSCCON.HFIOFS (bit 2) = 1 while the internal block
    /// clocks it (SCS = 1x, or SCS = 00 with FOSC = 100x), OSCCON2.PLLRDY (bit 7) = 1 when the system clock comes from the 4x PLL: SCS =
    /// 00 and PLLEN with an INTOSC or EC primary clock (FOSC 1000-1111), or PLLCFG with an oscillator on OSC1/OSC2 (FOSC 0000-0111).
    /// `[A145]` the oscillators are stable at once (no start-up or lock time is modelled).
    /// `[A146]` Table 2-1 is followed for the PLL: FOSC 0000-0111 by PLLCFG only, 1000-1111 by PLLEN only; 2.8.1 p.37 says PLLEN also
    /// works for "any of the external oscillator modes", which the table does not show for 0000-0111.
    fn osc_status(&mut self) {
        let Some((con, con2, _)) = self.osc else { return };
        let [c, _, tune_v] = self.oscillator.k22_view(&self.m.mem); // the running clock: the old one until a switch completes
        let scs = c & 3;
        let intio = self.fosc_cfg & 0x0E == 8;
        let internal = scs >= 2 || (scs == 0 && intio);
        let pllen = tune_v & 0x40 != 0;
        let pll = scs == 0 && if self.fosc_cfg >= 8 { pllen } else { self.pllcfg };
        let c = self.m.mem[con];
        self.m.mem[con] = c & !0x0C | if scs == 0 { 8 } else { 0 } | if internal { 4 } else { 0 };
        self.m.mem[con2] = self.m.mem[con2] & !0x80 | if pll { 0x80 } else { 0 };
    }

    /// `apply_config` without the decoding: the configuration words do not change across a warm reset, and
    /// decoding them allocates a string per field (REVIEW-2026-11-11 P2).
    fn apply_decoded_config(&mut self) {
        for (name, v) in crate::config::reset_sfrs(&self.cfg, self.vic) {
            if let Some(&a) = self.cfg_sfrs.get(name) {
                self.m.mem[a] = v & self.m.implemented[a];
            }
        }
        let (wdte, cps, cws, ccs) = (self.cfg.get("WDTE"), self.cfg.get("WDTCPS"), self.cfg.get("WDTCWS"), self.cfg.get("WDTCCS"));
        let modelled = self.p.wdt_config(wdte.unwrap_or(0) as u8, cps.unwrap_or(0x1F) as u8, cws.unwrap_or(7) as u8, ccs.unwrap_or(7) as u8);
        if let Some(enable) = self.cfg.get("WDTEN") {
            self.p.wdt_config_k22(enable as u8, self.cfg.get("WDTPS").or_else(|| self.cfg.get("WDPS")).unwrap_or(15) as u8);
        }
        self.p.scan_config(self.cfg.get("SCANE").is_none_or(|v| v != 0));
        self.fosc_cfg = self.cfg.get("FOSC").unwrap_or(0) as u8;
        self.pllcfg = self.cfg.get("PLLCFG").is_some_and(|v| v != 0);
        self.osc_status();
        self.update_clock();
        // PIC18(L)F2x/4xK22: CONFIG3H CCP2MX and CCP3MX move CCP2 and CCP3 (both 1 when unprogrammed, DS40001412H Table 24-1 p.344).
        self.p.route_k22_ccp(self.cfg.get("CCP2MX").is_none_or(|v| v != 0), self.cfg.get("CCP3MX").is_none_or(|v| v != 0));
        // The value the part's description calls ON: 0 on the Q10 and Q41 (DS40002043F 38.2 p.681), 1 on the PIC18(L)F2x/4xK22
        // (CONFIG4L bit 6, DS40001412H Table 24-1 p.344; the pack's XINST settings ON = 1, OFF = 0).
        let on = self.cfg_regs.iter().flat_map(|r| r.fields.iter()).find(|f| f.name == "XINST").and_then(|f| f.settings.iter().find(|s| s.name == "ON")).map_or(0, |s| s.value);
        self.xinst = self.cfg.get("XINST") == Some(on);
        if self.xinst {
            self.notes.insert(format!(
                "XINST set: of the extended instruction set only {} modelled; ADDULNK, SUBULNK, CALLW, MOVSF, MOVSFL, MOVSS, PUSHL and Indexed Literal Offset addressing are not (they run as undefined opcodes or as the standard instructions)",
                if self.std_addfsr { "nothing is" } else { "ADDFSR and SUBFSR are" }
            ));
        }
        if !modelled && self.cfg.get("WDTE").is_some_and(|w| w != 0) {
            self.notes.insert("watchdog enabled by WDTE: a timeout reset is not modelled (CLRWDT does nothing)".into());
        }
    }

    /// Time and frequencies a clock switch needs (`[A157]`). An external oscillator's frequency is not known: a stimulus or CLI
    /// override stands in for it, else the family maximum.
    fn osc_timing(&self) -> crate::oscillator::Timing {
        let b = &self.p.board;
        crate::oscillator::Timing { now: self.cycles, cur_mhz: b.effective_fosc_mhz(), ext_mhz: if b.fosc_mhz > 0.0 { b.fosc_mhz } else { self.dev.fosc_max_mhz() } }
    }

    /// CSWIF rises with NOSCR (DS40002043F 5.3.1 p.48); a completed switch changes the clock.
    fn osc_event(&mut self, ev: crate::oscillator::SwitchEvent) {
        if ev.ready && let Some((a, m)) = self.cswif {
            self.m.mem[a] |= m;
            self.p.invalidate();
        }
        if ev.done {
            self.osc_status();
            self.update_clock();
        }
    }

    fn osc_poll(&mut self) {
        let now = self.cycles;
        let ev = self.oscillator.poll(&mut self.m.mem, now);
        if ev.ready || ev.done {
            self.p.catch_up(&mut self.m);
            self.p.invalidate();
            self.osc_event(ev);
        }
    }

    fn update_clock(&mut self) {
        self.oscillator.status(&mut self.m.mem);
        let f = self.oscillator.mhz(&self.m.mem, &self.cfg);
        self.notes.retain(|n| !n.starts_with("Fosc:"));
        self.p.board.firmware_fosc_mhz = f.unwrap_or(self.dev.fosc_max_mhz());
        if f.is_none() && self.p.board.fosc_mhz == 0.0 {
            self.notes.insert("Fosc: external or reserved oscillator selection; without an explicit override timing uses the family maximum".into());
        }
        self.p.board.clock_changed(self.cycles);
        self.p.wdt_fosc(self.cycles);
    }

    // ----- data memory ---------------------------------------------------------------------------------------

    #[inline]
    fn fsr(&self, n: usize) -> u32 {
        let a = self.m.regs.fsr[n] as usize;
        u32::from(self.m.mem[a + 1]) << 8 | u32::from(self.m.mem[a])
    }

    #[inline]
    fn set_fsr(&mut self, n: usize, v: u32) {
        let a = self.m.regs.fsr[n] as usize;
        self.m.mem[a] = v as u8;
        self.m.mem[a + 1] = (v >> 8) as u8 & self.m.implemented[a + 1];
    }

    #[inline]
    fn w(&self) -> u8 {
        self.m.mem[self.m.regs.wreg as usize]
    }

    #[inline]
    fn set_w(&mut self, v: u8) {
        self.m.mem[self.m.regs.wreg as usize] = v;
    }

    #[inline]
    fn st(&self) -> u8 {
        self.m.mem[self.m.regs.status as usize]
    }

    /// Set the flags in `mask` to the matching bits of `v`.
    #[inline]
    fn flags(&mut self, mask: u8, v: u8) {
        let a = self.m.regs.status as usize;
        self.m.mem[a] = self.m.mem[a] & !mask | v & mask;
    }

    pub fn tos(&self) -> u32 {
        let sp = (self.m.mem[self.m.regs.stkptr as usize] & self.stk_mask) as usize;
        self.stack[sp.min(self.depth as usize)]
    }

    /// Effective address of a file-register operand for an instruction that reads and/or writes it. An access
    /// through an FSR indirect register is resolved once here (the FSR is stepped once, as the hardware does for a
    /// read-modify-write such as `addwf POSTINC0, f`), and the returned address is the real target; a target that is
    /// itself an indirect register reads 0 and ignores writes.
    fn ea_rmw(&mut self, f: u32, acc: bool) -> u32 {
        let a = self.m.ea(f, acc);
        if let Some(Special::Indirect(n, kind)) = self.m.special.get(a as usize).copied() {
            let n = n as usize;
            let v = self.fsr(n);
            let target = match kind {
                0 | 1 | 2 => v,
                3 => v.wrapping_add(1),
                _ => v.wrapping_add(i32::from(self.w() as i8) as u32),
            } & (self.m.size - 1);
            match kind {
                1 | 3 => self.set_fsr(n, v.wrapping_add(1)),
                2 => self.set_fsr(n, v.wrapping_sub(1)),
                _ => {}
            }
            return if matches!(self.m.special.get(target as usize), Some(Special::Indirect(..))) { u32::MAX } else { target };
        }
        a
    }

    /// A register as a display shows it: what the CPU would read, without side effects (no FIFO pops, no flags cleared).
    pub fn peek(&self, a: u32) -> u8 {
        let i = a as usize;
        let Some(&stored) = self.m.mem.get(i) else { return 0 };
        match self.m.special[i] {
            Special::Hook(k) => self.p.peek_hook(k, &self.m, self.cycles).unwrap_or(stored),
            Special::PwmQ(i, k) => self.p.pwmq_read(i, k, &self.m),
            Special::CrcQ(k) => self.p.crcq_read(k, &self.m),
            Special::Clc(k) => self.p.clc_read(k, &self.m),
            Special::Dma(k) => self.dma.as_ref().map_or(0, |d| d.read(k)),
            Special::Pcl => self.pc as u8,
            Special::Tos(k) => (self.tos() >> (8 * u32::from(k))) as u8,
            _ => stored,
        }
    }

    pub fn read(&mut self, a: u32) -> u8 {
        self.m.note_access(a);
        let i = a as usize;
        if i >= self.m.mem.len() {
            return 0;
        }
        match self.m.special[i] {
            Special::PwmQ(i, k) => { self.p.catch_up(&mut self.m); self.p.pwmq_read(i, k, &self.m) },
            Special::CrcQ(k) => { self.p.catch_up(&mut self.m); self.p.crcq_read(k, &self.m) },
            Special::Clc(k) => { self.p.catch_up(&mut self.m); self.p.clc_read(k, &self.m) },
            Special::Dma(k) => {
                if self.dma.is_none() { self.notes.insert("DMA access to its own or another DMA's control registers is not modelled".into()); }
                self.dma.as_ref().map_or(0, |d| d.read(k))
            }
            Special::Core | Special::Arbiter => self.m.mem[i],
            Special::None | Special::Crc(_) | Special::Sync => {
                if self.m.is_sfr[i] || self.m.special[i] != Special::None {
                    self.p.catch_up(&mut self.m);
                }
                self.m.mem[i]
            }
            Special::Hook(k) => {
                self.p.catch_up(&mut self.m);
                if Periph::is_stored(k) {
                    self.m.mem[i]
                } else {
                    self.p.invalidate(); // a read with a side effect (a FIFO pop, an armed watchdog)
                    self.p.read(k, &mut self.m, self.cycles)
                }
            }
            Special::Pcl => {
                let pc = self.pc;
                self.m.mem[self.m.regs.pclath as usize] = (pc >> 8) as u8;
                self.m.mem[self.m.regs.pclatu as usize] = (pc >> 16) as u8 & self.m.implemented[self.m.regs.pclatu as usize];
                pc as u8
            }
            Special::Tos(k) => (self.tos() >> (8 * u32::from(k))) as u8,
            Special::Indirect(n, kind) => {
                let n = n as usize;
                let f = self.fsr(n);
                let target = match kind {
                    0 | 1 | 2 => f,
                    3 => f.wrapping_add(1),
                    _ => f.wrapping_add(i32::from(self.w() as i8) as u32),
                } & (self.m.size - 1);
                let v = if matches!(self.m.special.get(target as usize), Some(Special::Indirect(..))) {
                    0
                } else {
                    self.read(target)
                };
                match kind {
                    1 | 3 => self.set_fsr(n, f.wrapping_add(1)),
                    2 => self.set_fsr(n, f.wrapping_sub(1)),
                    _ => {}
                }
                v
            }
        }
    }

    /// The count of the 16-bit timer whose low byte is at `low`, for a debugger that shows the two bytes as one number: what the
    /// program gets when it reads the low byte and then the high one.
    pub fn timer_count(&self, low: u32) -> Option<u16> {
        self.p.timer_count(low as usize, &self.m)
    }

    pub fn write(&mut self, a: u32, v: u8) {
        self.m.note_access(a);
        let i = a as usize;
        if i >= self.m.mem.len() {
            return;
        }
        let model_reg = self.oscillator.contains(i) || match self.m.special[i] {
            Special::None => self.m.is_sfr[i],
            Special::Arbiter | Special::Hook(_) | Special::Crc(_) | Special::Dma(_) | Special::Clc(_) | Special::PwmQ(..) | Special::CrcQ(_) | Special::Sync => true,
            Special::Core | Special::Pcl | Special::Tos(_) | Special::Indirect(..) => false,
        };
        if model_reg {
            // A register a model may read: the models see the old value up to now and the new one from the next sync.
            self.p.catch_up(&mut self.m);
            self.p.invalidate();
        }
        if self.oscillator.contains(i) {
            let old = self.m.mem[i];
            let t = self.osc_timing();
            let ev = self.oscillator.write_at(&mut self.m.mem, i, v & self.m.implemented[i], &self.cfg, Some(t));
            self.osc_event(ev);
            if self.osc.is_some_and(|(con, _, _)| con == i) && (old ^ self.m.mem[i]) & 0x70 != 0 {
                self.p.k22_wdt_clock_clear(self.cycles);
            }
            self.osc_status();
            self.update_clock();
            return;
        }
        match self.m.special[i] {
            Special::None | Special::Core => {
                let keep = if i == self.m.regs.status as usize { self.status_ro } else { 0 };
                self.m.mem[i] = (v & !keep | self.m.mem[i] & keep) & self.m.implemented[i];
            }
            Special::Sync => {
                if self.p.watching(&self.m) {
                    let now = self.cycles;
                    self.p.sync(&mut self.m, now);
                }
                self.m.mem[i] = v & self.m.implemented[i];
                self.p.synced_write(i);
            }
            Special::PwmQ(i, k) => self.p.pwmq_write(i, k, v, &mut self.m, self.cycles),
            Special::CrcQ(k) => self.p.crcq_write(k, v, self.cycles, &mut self.m),
            Special::Clc(k) => self.p.clc_write(k, v, &mut self.m, self.cycles),
            Special::Arbiter => {
                if let Some(d) = &mut self.dma { d.priority_write(i, v, self.cfg.get("PR1WAY") != Some(0), &mut self.m); }
            }
            Special::Dma(k) => {
                if let Some(d) = &mut self.dma { d.write(k, v, &mut self.m); }
                else { self.notes.insert("DMA access to its own or another DMA's control registers is not modelled".into()); }
            }
            Special::Crc(k) => {
                let now = self.cycles;
                self.p.sync(&mut self.m, now);
                self.p.crc_write(k, v & self.m.implemented[i], now, &mut self.m, &self.prog);
                self.cycles += self.p.take_stall();
            }
            Special::Hook(k) => {
                let now = self.cycles;
                self.p.sync(&mut self.m, now);
                self.p.write(k, v & self.m.implemented[i], now, &mut self.m, &mut self.prog);
                self.cycles += self.p.take_stall(); // the CPU waits for a program flash write or erase
            }
            Special::Pcl => {
                self.m.mem[self.m.regs.pcl as usize] = v;
                let hi = u32::from(self.m.mem[self.m.regs.pclatu as usize]) << 16
                    | u32::from(self.m.mem[self.m.regs.pclath as usize]) << 8;
                self.pc = (hi | u32::from(v)) & self.pc_mask;
                self.cycles += 1;
            }
            Special::Tos(k) => {
                let sp = (self.m.mem[self.m.regs.stkptr as usize] & self.stk_mask) as usize;
                if sp > 0 && sp <= self.depth as usize {
                    let sh = 8 * u32::from(k);
                    self.stack[sp] = self.stack[sp] & !(0xFF << sh) | u32::from(v) << sh;
                }
            }
            Special::Indirect(n, kind) => {
                let n = n as usize;
                let f = self.fsr(n);
                let target = match kind {
                    0 | 1 | 2 => f,
                    3 => f.wrapping_add(1),
                    _ => f.wrapping_add(i32::from(self.w() as i8) as u32),
                } & (self.m.size - 1);
                if !matches!(self.m.special.get(target as usize), Some(Special::Indirect(..))) {
                    self.write(target, v);
                }
                match kind {
                    1 | 3 => self.set_fsr(n, f.wrapping_add(1)),
                    2 => self.set_fsr(n, f.wrapping_sub(1)),
                    _ => {}
                }
            }
        }
        if model_reg { self.p.publish_pins(&self.m, self.cycles); }
    }

    // ----- hardware stack ------------------------------------------------------------------------------------

    /// Return-stack levels in use: STKPTR without its flag bits (`stk_mask`), at most the part's depth.
    pub fn stack_level(&self) -> u32 {
        u32::from(self.m.mem[self.m.regs.stkptr as usize] & self.stk_mask).min(self.depth)
    }

    fn push(&mut self, v: u32) {
        let a = self.m.regs.stkptr as usize;
        let sp = u32::from(self.m.mem[a] & self.stk_mask);
        if sp >= self.depth {
            self.set_pcon(0x80); // STKOVF
            self.stack[self.depth as usize] = v; // overwrites the top entry; the pointer stays
            self.entry_sp[self.depth as usize] = Some(self.fsr(1));
            self.entry_irq[self.depth as usize] = false;
            if self.cfg.get("STVREN") != Some(0) {
                self.stk_fault = Some(ResetKind::StackOverflow);
            }
        } else {
            self.stack[sp as usize + 1] = v;
            self.entry_sp[sp as usize + 1] = Some(self.fsr(1));
            self.entry_irq[sp as usize + 1] = false;
            self.m.mem[a] = self.m.mem[a] & !self.stk_mask | (sp as u8 + 1);
        }
    }

    fn pop(&mut self) -> u32 {
        let a = self.m.regs.stkptr as usize;
        let sp = self.m.mem[a] & self.stk_mask;
        if sp == 0 {
            self.set_pcon(0x40); // STKUNF
            if self.cfg.get("STVREN") != Some(0) {
                self.stk_fault = Some(ResetKind::StackUnderflow);
            }
            return 0;
        }
        let v = self.stack[sp as usize];
        self.m.mem[a] = self.m.mem[a] & !self.stk_mask | (sp - 1);
        v
    }

    // ----- program memory ------------------------------------------------------------------------------------

    #[inline]
    pub fn fetch(&self, at: u32) -> u16 {
        let a = (at & self.pc_mask) as usize;
        if a + 1 < self.prog.len() { u16::from(self.prog[a]) | u16::from(self.prog[a + 1]) << 8 } else { 0xFFFF }
    }

    fn table_byte(&self, a: u32) -> u8 {
        if (a as usize) < self.prog.len() {
            self.prog[a as usize]
        } else {
            self.aux.get(&a).copied().unwrap_or(0xFF)
        }
    }

    // ----- execution -----------------------------------------------------------------------------------------

    fn skip(&mut self) -> u32 {
        let n = self.fetch(self.pc);
        let k = words(n);
        self.pc = self.pc.wrapping_add(2 * k) & self.pc_mask;
        k
    }

    /// End of a lazy run: the models are brought to the last instruction boundary and `lazy` is cleared.
    pub fn settle(&mut self) {
        self.p.catch_up(&mut self.m);
        self.lazy = crate::periph::check_lazy();
    }

    /// Execute one instruction; returns the cycles it took (also added to `self.cycles`).
    pub fn step(&mut self) -> u32 {
        // A switch does not complete in Sleep (DS40002043F 5.3.3 p.49); in Idle Fosc runs, so it does.
        if self.state != State::Sleeping || !self.p.fosc_stopped() { self.osc_poll(); }
        self.p.board.clock_changed(self.cycles);
        self.p.wdt_fosc(self.cycles);
        let n = if !self.p.fosc_stopped() && !self.mclr_hold && let Some(n) = self.dma_cycle() { n } else { self.step_inner() };
        if crate::periph::check_lazy() {
            // Check mode: every step predicts and checks its skip (`Periph::tick`), then syncs anyway, so a test that
            // steps by hand sees what it always saw.
            self.p.catch_up(&mut self.m);
        }
        self.note_entry(); // after the instruction, so a run that stops at a routine's first instruction has it noted
        n
    }

    /// One DMA bus phase granted ahead of the CPU; each read/write costs one cycle.
    fn dma_cycle(&mut self) -> Option<u32> {
        let start = self.cycles;
        let mut dma = self.dma.take()?;
        if !dma.enabled() && !self.p.scanner_active(&self.m) {
            if let Some(q) = &mut self.m.dma_requests { q.clear(); }
            self.dma = Some(dma);
            return None;
        }
        self.p.catch_up(&mut self.m);
        let scanner = self.p.scanner_request(&mut self.m, self.cycles);
        if !dma.enabled() && scanner.is_none() {
            if let Some(q) = &mut self.m.dma_requests { q.clear(); }
            self.dma = Some(dma);
            return None;
        }
        self.p.catch_up(&mut self.m);
        let free = (self.state == State::Sleeping).then_some((true, true));
        let action = dma.next(&mut self.m, !self.in_service.is_empty(), free);
        let scan = scanner.is_some_and(|ee| dma.scanner_wins(&self.m, !self.in_service.is_empty(), free, ee, action.map(|a| a.0)));
        let active = scan || action.is_some();
        if scan { self.p.scanner_cycle(&mut self.m, &self.prog, self.cycles); }
        else if let Some(action) = action { self.dma_action(&mut dma, action); }
        self.dma = Some(dma);
        if active {
            let ic0 = self.m.mem[self.intcon];
            self.cycles += 1;
            self.p.sync(&mut self.m, self.cycles);
            self.p.board_poll(&self.m, self.cycles);
            if let Some(k) = self.mclr_fell().or_else(|| self.p.take_reset()) { self.reset_cond(k); }
            else {
                if self.state == State::Sleeping && self.wake_irq() {
                    self.power_flags(false, true);
                    self.state = State::Running;
                    self.p.exit_sleep(self.cycles);
                }
                if self.state == State::Running {
                    self.irq_check(ic0, false);
                    if let Some(k) = self.stk_fault.take() { self.reset_cond(k); }
                }
            }
        }
        active.then_some((self.cycles - start) as u32)
    }

    fn dma_action(&mut self, dma: &mut crate::dma::Dma, action: (usize, bool, u8, u32, u8)) {
        let (channel, write, region, address, value) = action;
        if address >= 0x4000 && (write || region == 0) {
            self.notes.insert("DMA-only register mirrors (4000h and above) are not modelled".into());
        }
        if write {
            self.write(address, value);
            dma.written(channel, &mut self.m);
        } else {
            let value = match region {
                0 => self.read(address),
                1 => self.prog.get(address as usize).copied().unwrap_or(0xFF),
                _ => self.p.dma_eeprom(address),
            };
            dma.read_complete(channel, value);
        }
    }

    /// Reuse otherwise idle buses without extending the instruction. CPU memory operations
    /// are atomic in this core; DMA side effects are committed at its instruction boundary.
    fn dma_bubbles(&mut self, w: u16, elapsed: u64, isr: bool) {
        if self.p.fosc_stopped() || self.mclr_hold { return; }
        let Some(mut dma) = self.dma.take() else { return };
        if dma.enabled() || self.p.scanner_request(&mut self.m, self.cycles).is_some() {
            // Literal/control instructions do not use the data bus. MOVFF/LFSR and table
            // operations reserve their multi-cycle buses; branch flush cycles free both.
            let data_free = matches!(w, 0x0000..=0x0007 | 0x0010..=0x0014 | 0x0100..=0x01FF | 0x0800..=0x0FFF | 0xD000..=0xE7FF | 0xEC00..=0xEDFF | 0xEF00..=0xFFFF);
            let branch = matches!(w, 0x0010..=0x0014 | 0x0C00..=0x0CFF | 0xD000..=0xE7FF | 0xEC00..=0xEDFF | 0xEF00..=0xEFFF);
            let skip = matches!(w, 0x2C00..=0x2FFF | 0x3C00..=0x3FFF | 0x4800..=0x4FFF | 0x6000..=0x67FF | 0xA000..=0xBFFF);
            for slot in 0..elapsed.min(3) {
                let flash_free = slot > 0 && (branch || skip);
                let free = Some((data_free || flash_free, flash_free));
                let action = dma.next(&mut self.m, isr, free);
                let scan = self.p.scanner_request(&mut self.m, self.cycles).is_some_and(|ee| dma.scanner_wins(&self.m, isr, free, ee, action.map(|a| a.0)));
                if scan { self.p.scanner_cycle(&mut self.m, &self.prog, self.cycles); }
                else if let Some(action) = action { self.dma_action(&mut dma, action); }
            }
        }
        self.dma = Some(dma);
    }

    /// At a routine's first instruction (`entry_watch`): notes FSR1 for the current return-stack level (`entry_sp`). After
    /// each instruction, and when the list is set (`Machine::load_debug`, a Reset).
    pub fn note_entry(&mut self) {
        if !self.entry_watch.is_empty() && self.entry_watch.binary_search(&self.pc).is_ok() {
            // The level push() notes a call at (on an overflow, the top one it overwrote).
            let level = self.stack_level() as usize;
            self.entry_sp[level] = Some(self.fsr(1));
        }
    }

    fn step_inner(&mut self) -> u32 {
        let start = self.cycles;
        if self.mclr_hold {
            return self.hold_step();
        }
        if self.state != State::Running {
            return self.sleep_step();
        }
        let ic0 = self.m.mem[self.intcon];
        let was_isr = !self.in_service.is_empty();
        if self.irq_defer.is_none() {
            self.p.clear_event();
        }
        let doze = self.doze_ratio();
        let w = self.fetch(self.pc);
        let at = self.pc;
        self.pc = (self.pc + 2) & self.pc_mask;
        if self.pc < at {
            self.wrap_note(at);
        }
        self.cycles += 1;
        self.icount += 1;
        let f = u32::from(w & 0xFF);
        let acc = w & 0x100 != 0;
        let d_file = w & 0x200 != 0;
        match w >> 12 {
            0x0 => self.group0(w, at),
            0x1 => {
                let (a, wv) = (self.ea_rmw(f, acc), self.w());
                let v = self.read(a);
                let r = match (w >> 10) & 3 {
                    0 => v | wv,
                    1 => v & wv,
                    2 => v ^ wv,
                    _ => !v,
                };
                self.dest(d_file, a, r);
                self.flags(Z | N, zn(r));
            }
            0x2 => {
                let a = self.ea_rmw(f, acc);
                let v = self.read(a);
                match (w >> 10) & 3 {
                    0 => {
                        let (r, fl) = add8(v, self.w(), self.st() & C);
                        self.dest(d_file, a, r);
                        self.flags(C | DC | Z | OV | N, fl);
                    }
                    1 => {
                        let (r, fl) = add8(v, self.w(), 0);
                        self.dest(d_file, a, r);
                        self.flags(C | DC | Z | OV | N, fl);
                    }
                    2 => {
                        let (r, fl) = add8(v, 1, 0);
                        self.dest(d_file, a, r);
                        self.flags(C | DC | Z | OV | N, fl);
                    }
                    _ => {
                        let r = v.wrapping_sub(1);
                        self.dest(d_file, a, r);
                        if r == 0 {
                            let k = self.skip();
                            self.cycles += u64::from(k);
                        }
                    }
                }
            }
            0x3 => {
                let a = self.ea_rmw(f, acc);
                let v = self.read(a);
                let cin = self.st() & C;
                match (w >> 10) & 3 {
                    0 => {
                        let r = v >> 1 | cin << 7;
                        self.dest(d_file, a, r);
                        self.flags(C | Z | N, v & 1 | zn(r));
                    }
                    1 => {
                        let r = v << 1 | cin;
                        self.dest(d_file, a, r);
                        self.flags(C | Z | N, v >> 7 | zn(r));
                    }
                    2 => self.dest(d_file, a, v.rotate_left(4)),
                    _ => {
                        let r = v.wrapping_add(1);
                        self.dest(d_file, a, r);
                        if r == 0 {
                            let k = self.skip();
                            self.cycles += u64::from(k);
                        }
                    }
                }
            }
            0x4 => {
                let a = self.ea_rmw(f, acc);
                let v = self.read(a);
                match (w >> 10) & 3 {
                    0 => {
                        let r = v.rotate_right(1);
                        self.dest(d_file, a, r);
                        self.flags(Z | N, zn(r));
                    }
                    1 => {
                        let r = v.rotate_left(1);
                        self.dest(d_file, a, r);
                        self.flags(Z | N, zn(r));
                    }
                    2 => {
                        let r = v.wrapping_add(1);
                        self.dest(d_file, a, r);
                        if r != 0 {
                            let k = self.skip();
                            self.cycles += u64::from(k);
                        }
                    }
                    _ => {
                        let r = v.wrapping_sub(1);
                        self.dest(d_file, a, r);
                        if r != 0 {
                            let k = self.skip();
                            self.cycles += u64::from(k);
                        }
                    }
                }
            }
            0x5 => {
                let a = self.ea_rmw(f, acc);
                let v = self.read(a);
                let wv = self.w();
                let cin = self.st() & C;
                match (w >> 10) & 3 {
                    0 => {
                        self.dest(d_file, a, v);
                        self.flags(Z | N, zn(v));
                    }
                    1 => {
                        let (r, fl) = add8(wv, !v, cin);
                        self.dest(d_file, a, r);
                        self.flags(C | DC | Z | OV | N, fl);
                    }
                    2 => {
                        let (r, fl) = add8(v, !wv, cin);
                        self.dest(d_file, a, r);
                        self.flags(C | DC | Z | OV | N, fl);
                    }
                    _ => {
                        let (r, fl) = add8(v, !wv, 1);
                        self.dest(d_file, a, r);
                        self.flags(C | DC | Z | OV | N, fl);
                    }
                }
            }
            0x6 => {
                let a = self.ea_rmw(f, acc);
                match (w >> 9) & 7 {
                    0 | 1 | 2 | 3 => {
                        let v = self.read(a);
                        let wv = self.w();
                        let go = match (w >> 9) & 7 {
                            0 => v < wv,
                            1 => v == wv,
                            2 => v > wv,
                            _ => v == 0,
                        };
                        if go {
                            let k = self.skip();
                            self.cycles += u64::from(k);
                        }
                    }
                    4 => self.write(a, 0xFF),
                    5 => {
                        self.write(a, 0);
                        self.flags(Z, Z);
                    }
                    6 => {
                        let v = self.read(a);
                        let (r, fl) = add8(0, !v, 1);
                        self.write(a, r);
                        self.flags(C | DC | Z | OV | N, fl);
                    }
                    _ => {
                        let wv = self.w();
                        self.write(a, wv);
                    }
                }
            }
            0x7 | 0x8 | 0x9 => {
                let a = self.ea_rmw(f, acc);
                let bit = 1u8 << ((w >> 9) & 7);
                let v = self.read(a);
                let r = match w >> 12 {
                    7 => v ^ bit,
                    8 => v | bit,
                    _ => v & !bit,
                };
                self.write(a, r);
            }
            0xA | 0xB => {
                let a = self.ea_rmw(f, acc);
                let bit = 1u8 << ((w >> 9) & 7);
                let set = self.read(a) & bit != 0;
                if set == (w >> 12 == 0xA) {
                    let k = self.skip();
                    self.cycles += u64::from(k);
                }
            }
            0xC => {
                let w2 = self.fetch(self.pc);
                self.pc = (self.pc + 2) & self.pc_mask;
                let (s, d) = (u32::from(w & 0xFFF), u32::from(w2 & 0xFFF));
                self.p.suppress_ioc_latch = true;
                let v = self.read(s);
                self.write(d, v);
                self.p.suppress_ioc_latch = false;
                self.cycles += 1;
            }
            0xD => {
                if w & 0x800 != 0 {
                    let ret = self.pc;
                    self.push(ret);
                }
                let off = i32::from((w & 0x7FF) as i16) - if w & 0x400 != 0 { 0x800 } else { 0 };
                self.pc = self.pc.wrapping_add((off * 2) as u32) & self.pc_mask;
                self.cycles += 1;
            }
            0xE => self.groupe(w),
            _ => {} // 0xFxxx executed alone is a NOP
        }
        // Doze: the CPU runs one instruction cycle in N while the peripherals keep the system clock (DS40002214G 17.1 p.288,
        // DS40001897C 11.1), so an instruction of c cycles takes c * N `[A171]`.
        if doze > 1 {
            self.cycles += (self.cycles - start) * (doze - 1);
        }
        self.dma_bubbles(w, self.cycles - start, was_isr);
        let now = self.cycles;
        if self.lazy {
            self.p.tick(&mut self.m, now);
        } else {
            self.p.sync(&mut self.m, now);
        }
        let dead = (now - start).saturating_sub(1);
        self.p.crc_scan(&mut self.m, &self.prog, now, dead, !self.in_service.is_empty());
        self.cycles += self.p.take_stall();
        if let Some(k) = self.stk_fault.take().or_else(|| self.mclr_fell()).or_else(|| self.p.take_reset()) {
            self.reset_cond(k);
            return (self.cycles - start) as u32;
        }
        self.p.board_poll(&self.m, now);
        self.irq_check(ic0, true);
        if let Some(k) = self.stk_fault.take() {
            self.reset_cond(k);
        }
        if !self.p.notes.is_empty() {
            let n = std::mem::take(&mut self.p.notes);
            self.notes.extend(n);
        }
        (self.cycles - start) as u32
    }

    // ----- MCLR pin --------------------------------------------------------------------------------------------

    pub fn set_mclr_events(&mut self, ev: Vec<(u64, u8)>) {
        self.mclr_ev = ev;
        self.mclr_next = 0;
        self.mclr_low = false;
        self.mclr_hold = false;
    }

    /// The pin is the reset input: LVP = 1 makes it MCLR whatever MCLRE says, otherwise MCLRE = 1 (DS40002043F 4.7.2 p.32).
    fn mclr_enabled(&self) -> bool {
        self.cfg.get("LVP") == Some(1) || self.cfg.get("MCLRE") != Some(0)
    }

    /// Applies the pin levels due by now; true if the pin fell while it is the reset input.
    fn mclr_fell(&mut self) -> Option<ResetKind> {
        let mut fell = false;
        while let Some(&(at, level)) = self.mclr_ev.get(self.mclr_next)
            && at <= self.cycles
        {
            self.mclr_next += 1;
            fell |= level == 0 && !self.mclr_low;
            self.mclr_low = level == 0;
        }
        if fell && self.mclr_enabled() {
            self.mclr_hold = self.mclr_low;
            return Some(ResetKind::Mclr);
        }
        None
    }

    /// The part is held in reset while MCLR is low: time passes up to the release, nothing runs.
    fn hold_step(&mut self) -> u32 {
        let start = self.cycles;
        self.cycles = match self.mclr_ev.get(self.mclr_next) {
            Some(&(at, _)) => at.max(start + 1),
            None => start + 1,
        };
        let _ = self.mclr_fell();
        if !self.mclr_low {
            self.mclr_hold = false;
            self.p.ioc_rebase(self.cycles);
        }
        (self.cycles - start) as u32
    }

    // ----- sleep ---------------------------------------------------------------------------------------------

    /// Some interrupt flag is set with its enable bit (and PEIE for the groups after PIR0), whatever GIE says
    /// (DS40002043F 7.2.1-7.2.2 p.69).
    fn wake_irq(&self) -> bool {
        // With IPEN = 0 the peripheral interrupts need PEIE (DS40001412H 9.6 p.112); with IPEN set (K22) the enable bit alone wakes.
        let ipen_k22 = self.rcon_ipen.is_some_and(|r| self.m.mem[r] & 0x80 != 0);
        let peie = self.m.mem[self.intcon] & 0x40 != 0 || ipen_k22;
        self.core_irq.iter().any(|&((fa, fm), (ea, em), _)| self.m.mem[fa] & fm != 0 && self.m.mem[ea] & em != 0) || self.irq.iter().enumerate().any(|(n, g)| g[0] != 0 && (n == 0 || self.vic || peie) && self.m.mem[g[0]] & self.m.mem[g[1]] != 0)
    }

    /// SLEEP: a wake-up interrupt already pending makes it a NOP; otherwise PD = 0, TO = 1, the watchdog is cleared `[A93]`.
    fn sleep(&mut self) {
        if self.wake_irq() {
            return;
        }
        self.power_flags(false, true);
        self.state = State::Sleeping;
        let now = self.cycles;
        let idle = self.idlen.is_some_and(|a| self.m.mem[a] & 0x80 != 0);
        self.p.enter_sleep(&mut self.m, now, idle);
    }

    fn power_flags(&mut self, pd: bool, to: bool) {
        let (a, p, t) = if let Some(a) = self.rcon_ipen { (a, 4, 8) } else { (self.m.regs.status as usize, 0x20, 0x40) };
        self.m.mem[a] = self.m.mem[a] & !(p | t) | if pd { p } else { 0 } | if to { t } else { 0 };
    }

    /// The CPU is halted (Sleep or Idle): the PC stays at the next instruction, so a breakpoint there is not reached anew.
    pub fn asleep(&self) -> bool {
        self.state == State::Sleeping
    }

    /// Nothing can end this Sleep: no interrupt is enabled and the watchdog does not count.
    pub fn sleep_dead(&self) -> bool {
        self.state == State::Sleeping && (self.p.fosc_stopped() || !(self.dma.as_ref().is_some_and(|d| d.enabled()) || self.p.scanner_active(&self.m) || self.p.mid_transfer())) && !self.core_irq.iter().any(|&(_, (ea, em), _)| self.m.mem[ea] & em != 0) && !self.irq.iter().any(|g| g[0] != 0 && self.m.mem[g[1]] != 0) && self.p.wdt_sleep_deadline(&self.m).is_none()
    }

    /// One step while asleep: a cycle, or a jump to the watchdog time-out when no interrupt is enabled. Wake-up by the watchdog
    /// (TO = PD = 0) or by an interrupt (TO = 1, PD = 0) continues at PC + 2, which the SLEEP fetch already left in the PC (Table 9-3 p.90).
    fn sleep_step(&mut self) -> u32 {
        let start = self.cycles;
        let mut next = start + 1;
        let irq_on = self.core_irq.iter().any(|&(_, (ea, em), _)| self.m.mem[ea] & em != 0) || self.irq.iter().any(|g| g[0] != 0 && self.m.mem[g[1]] != 0);
        if !irq_on && let Some(d) = self.p.wdt_sleep_deadline(&self.m) {
            next = d.max(next);
        }
        // With an interrupt enabled, look at the next thing that can set a flag rather than at every cycle: an edge of the
        // oscillator of a timer that counts in Sleep (LFINTOSC, SOSC `[A102]`), the watchdog, an analog level, a scheduled
        // pin change or the end of an EEPROM write; clock edges of an SPI client's host, pin and MCLR changes are added below. Nothing else runs without Fosc
        // (`Periph::sync_asleep`). With none to come, only a write from outside (a debugger) can set a flag, which happens
        // between steps: time moves on by `IDLE_SLEEP_STEP` cycles a step.
        // In Idle (IDLEN = 1) the peripherals keep Fosc: see the jump to `next_due_idle` below.
        if irq_on && (self.p.timer_in_sleep() || self.p.fosc_stopped()) {
            let ev = [self.p.next_osc_edge(&self.m, start), self.p.wdt_sleep_deadline(&self.m), self.p.next_analog(start), self.p.next_pending(start)];
            let none = if self.p.fosc_stopped() { start + IDLE_SLEEP_STEP } else { next };
            next = ev.into_iter().flatten().min().unwrap_or(none).max(next);
        }
        // Idle: every clock runs, so jump to the next thing a model can change (a timer overflow, a match, a stimulus edge, the
        // watchdog) rather than stepping each cycle; a transfer under way is followed cycle by cycle (`next_due`).
        if irq_on && !self.p.fosc_stopped() && !self.dma.as_ref().is_some_and(|d| d.enabled()) && !self.p.scanner_active(&self.m) {
            next = self.p.next_due_idle(&self.m, start).clamp(next, start + IDLE_SLEEP_STEP);
        }
        if let Some(t) = self.p.next_spi_client() {
            next = next.min(t.max(start + 1)); // each clock edge at its own cycle, for SDO on its pin
        }
        if let Some(&(at, _)) = self.mclr_ev.get(self.mclr_next) {
            next = next.min(at.max(start + 1));
        }
        if let Some(t) = self.p.next_drive(start) {
            next = next.min(t); // a pin edge may wake the part
        }
        next = next.min(self.sleep_horizon).max(start + 1);
        self.cycles = next;
        if let Some(k) = self.mclr_fell() {
            self.reset_cond(k);
            return (self.cycles - start) as u32;
        }
        self.p.sync(&mut self.m, next);
        let by_wdt = self.p.wdt_woke();
        if by_wdt || self.wake_irq() {
            if !by_wdt && self.idlen.is_some_and(|a| self.m.mem[a] & 0x80 != 0) {
                self.doze_roi(); // the interrupt that ends Idle restores full speed (DS40002214G 17.3.1)
            }
            self.power_flags(false, !by_wdt);
            self.state = State::Running;
            self.p.exit_sleep(next);
        }
        (self.cycles - start) as u32
    }

    // ----- interrupts ----------------------------------------------------------------------------------------

    /// Take an interrupt if one is enabled and pending after the instruction that just finished.
    /// Rules: DS40002043F 15.1-15.3 p.193-194 (Q10), DS40002214G 11.3-11.8 p.113-124 (Q41, `MVECEN` 0 or 1, `[A126]`).
    /// `[A4]` Entry costs two cycles (return address pushed, vector fetched), like a CALL.
    fn irq_check(&mut self, ic0: u8, allow_defer: bool) {
        let deferred = self.irq_defer.take();
        self.irq_try(ic0, deferred, allow_defer && !self.vic);
        if deferred.is_some() && self.irq_defer.is_none() {
            self.p.take_event(); // the request was dropped (GIE or the enable cleared by the instruction that ran first)
        }
    }

    fn irq_try(&mut self, ic0: u8, deferred: Option<(u64, u64)>, allow_defer: bool) {
        // A flag set in the last cycle of the instruction that clears GIE is still taken `[A6]` (MDB; the Q10 code
        // that clears GIE re-checks it for exactly this reason).
        let mut c = self.m.mem[self.intcon];
        let mut gie_cleared = false;
        if c & 0x80 == 0 && ic0 & 0x80 != 0 && deferred.is_some_and(|(e, end1)| e < end1) && self.p.peek_event().is_some() {
            c = ic0;
            gie_cleared = true;
        }
        if c & 0x80 == 0 {
            return;
        }
        let ipen = match self.rcon_ipen {
            Some(r) => self.m.mem[r] & 0x80 != 0,
            None => c & 0x20 != 0,
        };
        let giel = c & 0x40 != 0;
        // The lowest vector number pending at each priority (natural order priority `DS40002214G 11.4.2 p.116`).
        let (mut hi, mut lo): (Option<u32>, Option<u32>) = (None, None);
        // K22 core sources: GIE alone enables them without priorities (PEIE gates only the peripherals, 9.1 p.106); with
        // IPEN their priority bit chooses the level, INT0 being always high (9.2).
        for &((fa, fm), (ea, em), pr) in &self.core_irq {
            if self.m.mem[fa] & fm == 0 || self.m.mem[ea] & em == 0 {
                continue;
            }
            let high = !ipen || pr.is_none_or(|(pa, pm)| self.m.mem[pa] & pm != 0);
            let slot = if high { &mut hi } else { &mut lo };
            if slot.is_none() {
                *slot = Some(0);
            }
        }
        for (n, g) in self.irq.iter().enumerate() {
            if g[0] == 0 {
                continue;
            }
            let f = self.m.mem[g[0]] & self.m.mem[g[1]];
            if f == 0 {
                continue;
            }
            let ip = self.m.mem[g[2]];
            for b in 0..8u32 {
                if f >> b & 1 == 0 {
                    continue;
                }
                let vec = 8 * n as u32 + b;
                // Without priorities PEIE gates the peripheral groups (PIR1 and up) on the Q10, whose PIR0 sources
                // are core interrupts `[A5]`; the Q41 has no PEIE (GIEL is reserved).
                let high = if ipen { ip >> b & 1 != 0 } else { self.vic || n == 0 || giel };
                if !ipen && !high {
                    continue;
                }
                let slot = if high { &mut hi } else { &mut lo };
                if slot.is_none() {
                    *slot = Some(vec);
                }
            }
        }
        if hi.is_none() && lo.is_none() {
            return;
        }
        let blocked_hi = self.vic && if ipen { self.in_service.contains(&true) } else { !self.in_service.is_empty() };
        let (high, vnum) = if hi.is_some() && !blocked_hi {
            (true, hi)
        } else if lo.is_some() && giel && !(self.vic && !self.in_service.is_empty()) {
            (false, lo)
        } else {
            return;
        };
        let mvec = self.vic && self.cfg.get("MVECEN") == Some(1);
        let target = if mvec {
            // The vector table entry holds the ISR address >> 2 `[A126]`; an entry or an ISR outside the program
            // memory resets the part with nMEMV clear `DS40002214G 11.3.4 p.115`.
            let base = self.ivtbase_addr();
            let at = base.wrapping_add(2 * vnum.unwrap_or(0)) as usize;
            let isr = if at + 1 < self.prog.len() { (u32::from(self.prog[at]) | u32::from(self.prog[at + 1]) << 8) << 2 } else { u32::MAX };
            if isr as usize >= self.prog.len() {
                self.notes.insert(format!("vectored interrupt {} has no valid vector at {at:06X} (erased or outside the program memory): the part was reset", vnum.unwrap_or(0)));
                self.stk_fault = Some(ResetKind::MemoryViolation);
                return;
            }
            isr
        } else if self.vic {
            let base = self.ivtbase_addr();
            if high { base } else { base + 16 }
        } else if high {
            self.vec_high
        } else {
            self.vec_low
        };
        if allow_defer && deferred.is_none() && !gie_cleared && !mvec && self.p.peek_event().is_some() {
            // `[A108]` the instruction already fetched runs first; the vector is 3 cycles after it started.
            self.irq_defer = self.p.peek_event().map(|e| (e, self.cycles));
            self.doze_roi(); // the instruction already fetched runs at full speed
            return;
        }
        let ret = self.pc;
        self.doze_roi();
        self.push(ret);
        let level = self.stack_level() as usize;
        self.entry_irq[level] = true;
        self.pc = target & self.pc_mask;
        // MDB reaches the vector three cycles after the flag was set, whichever cycle of a multi-cycle instruction
        // that was; never less than two cycles after the instruction `[A4]`. A flag that was already pending
        // (interrupts were enabled later) counts as set one cycle before the end of the instruction.
        let end = self.cycles;
        // With the vector table the latency is three cycles instead of two `DS40002214G 11.8 p.122` `[A126]`.
        let lat = u64::from(mvec);
        self.cycles = match self.p.take_event() {
            _ if let Some((e, _)) = deferred => (e + 3).max(end + 1) + lat,
            Some(e) => (e + 3 + lat).max(end + 2 + lat),
            // Already pending and enabled by this very instruction (BSF INTCON, GIE): MDB enters one cycle after it
            // `[A7]`; otherwise (RETFIE re-enabling, PIE written) two.
            None => end + 2 + lat,
        };
        if self.vic {
            let r = &self.m.regs;
            let mut fsr = [0u8; 6];
            for n in 0..3 {
                fsr[2 * n] = self.m.mem[r.fsr[n] as usize];
                fsr[2 * n + 1] = self.m.mem[r.fsr[n] as usize + 1];
            }
            let ctx = Ctx {
                w: self.w(),
                status: self.st(),
                bsr: self.m.mem[r.bsr as usize],
                fsr,
                prod: [self.m.mem[r.prodl as usize], self.m.mem[r.prodh as usize]],
                pclat: [self.m.mem[r.pclath as usize], self.m.mem[r.pclatu as usize]],
            };
            self.ctx.push(ctx);
            if mvec {
                // The resolved vector number goes to WREG and the vector address to IVTAD `DS40002214G 11.5, 11.3.3`.
                self.set_w(vnum.unwrap_or(0) as u8);
                let a = self.ivtbase_addr().wrapping_add(2 * vnum.unwrap_or(0));
                for (i, r) in self.ivtad.into_iter().enumerate() {
                    if r != 0 {
                        self.m.mem[r] = (a >> (8 * i)) as u8;
                    }
                }
            }
        } else {
            self.shadow_save();
            let bit = if ipen && !high { 0x40 } else { 0x80 };
            self.m.mem[self.intcon] &= !bit;
        }
        self.in_service.push(high);
        self.set_stat();
        let now = self.cycles;
        self.p.sync(&mut self.m, now);
    }

    /// IVTBASE as a program byte address.
    fn ivtbase_addr(&self) -> u32 {
        self.ivtbase.iter().enumerate().filter(|&(_, &r)| r != 0).fold(0, |a, (i, &r)| a | u32::from(self.m.mem[r]) << (8 * i))
    }

    /// INTCON1.STAT: 00 main code, 01 low-priority ISR, 10 high-priority ISR, 11 high over low `DS40002214G 11.5 Figure 11-1`.
    fn set_stat(&mut self) {
        if self.intcon1 == 0 {
            return;
        }
        let stat = match self.in_service.as_slice() {
            [] => 0,
            [false] => 0x40,
            [true] => 0x80,
            _ => 0xC0,
        };
        self.m.mem[self.intcon1] = self.m.mem[self.intcon1] & 0x3F | stat;
    }

    /// N of the 1:N ratio the CPU runs at: 1 unless CPUDOZE.DOZEN is set, else 2 << DOZE<2:0>.
    fn doze_ratio(&self) -> u64 {
        match self.cpudoze {
            Some(a) if self.m.mem[a] & 0x40 != 0 => 2 << (self.m.mem[a] & 7),
            _ => 1,
        }
    }

    /// Entering an interrupt service routine, or waking from Idle by an interrupt, with ROI set clears DOZEN.
    fn doze_roi(&mut self) {
        if let Some(a) = self.cpudoze && self.m.mem[a] & 0x20 != 0 {
            self.m.mem[a] &= !0x40;
        }
    }

    fn retfie(&mut self, s: bool) {
        if let Some(a) = self.cpudoze && self.m.mem[a] & 0x10 != 0 {
            self.m.mem[a] |= 0x40; // DOE: exiting the ISR returns the CPU to the reduced rate
        }
        self.cycles += 1;
        self.pc = self.pop();
        let level = self.in_service.pop();
        self.set_stat();
        if self.vic {
            // The controller tracks the level itself; GIE is not changed `DS40002214G 11.8.1 p.123`.
            if let Some(c) = self.ctx.pop()
                && s
            {
                let r = self.m.regs.clone();
                self.set_w(c.w);
                self.m.mem[r.status as usize] = c.status;
                self.m.mem[r.bsr as usize] = c.bsr;
                for n in 0..3 {
                    self.m.mem[r.fsr[n] as usize] = c.fsr[2 * n];
                    self.m.mem[r.fsr[n] as usize + 1] = c.fsr[2 * n + 1];
                }
                self.m.mem[r.prodl as usize] = c.prod[0];
                self.m.mem[r.prodh as usize] = c.prod[1];
                self.m.mem[r.pclath as usize] = c.pclat[0];
                self.m.mem[r.pclatu as usize] = c.pclat[1];
            }
        } else {
            if s {
                self.shadow_restore();
            }
            // IPEN: RCON bit 7 on the K22 (DS40001412H 9.3 p.106), INTCON bit 5 on the Q10.
            let ipen = match self.rcon_ipen {
                Some(r) => self.m.mem[r] & 0x80 != 0,
                None => self.m.mem[self.intcon] & 0x20 != 0,
            };
            let c = &mut self.m.mem[self.intcon];
            // RETFIE sets GIE/GIEH, or GIEL when returning from a low-priority handler `DS40002043F p.194`, DS40001412H 9.3 p.106.
            *c |= if level == Some(false) && ipen { 0x40 } else { 0x80 };
        }
    }

    #[inline]
    fn dest(&mut self, to_file: bool, a: u32, r: u8) {
        if to_file {
            self.write(a, r);
        } else {
            self.set_w(r);
        }
    }

    fn lit_alu(&mut self, op: u16, k: u8) {
        let wv = self.w();
        let (r, fl, mask) = match op {
            0x8 => {
                let (r, fl) = add8(k, !wv, 1);
                (r, fl, C | DC | Z | OV | N)
            }
            0x9 => (wv | k, zn(wv | k), Z | N),
            0xA => (wv ^ k, zn(wv ^ k), Z | N),
            0xB => (wv & k, zn(wv & k), Z | N),
            _ => {
                let (r, fl) = add8(wv, k, 0);
                (r, fl, C | DC | Z | OV | N)
            }
        };
        self.set_w(r);
        self.flags(mask, fl);
    }

    fn group0(&mut self, w: u16, at: u32) {
        match w >> 8 {
            0x00 => match w & 0xFF {
                0x00 => {}
                0x03 => self.sleep(),
                0x04 => {
                    // CLRWDT: TO = PD = 1 (DS40002214G 7.7.7 p.40, DS40002043F 11.8.5 p.131); a window violation then resets with
                    // TO and PD as the CLRWDT left them (`[A91]`).
                    self.power_flags(true, true);
                    let now = self.cycles;
                    self.p.catch_up(&mut self.m);
                    self.p.clrwdt(&self.m, now);
                    self.p.invalidate();
                }
                0x05 => {
                    let pc = self.pc;
                    self.push(pc);
                }
                0x06 => {
                    self.pop();
                }
                0x07 => self.daw(),
                0x08..=0x0B => self.tblrd((w & 3) as u8),
                0x0C..=0x0F => self.tblwt((w & 3) as u8),
                0x10 | 0x11 => self.retfie(w & 1 != 0),
                0x12 | 0x13 => {
                    self.cycles += 1;
                    self.pc = self.pop();
                    if w & 1 != 0 {
                        self.shadow_restore();
                    }
                }
                0x14 => {
                    let pc = self.pc;
                    self.push(pc);
                    self.pc = (u32::from(self.m.mem[self.m.regs.pclatu as usize]) << 16
                        | u32::from(self.m.mem[self.m.regs.pclath as usize]) << 8
                        | u32::from(self.w()))
                        & self.pc_mask;
                    self.cycles += 1;
                }
                0x60..=0x6F => self.movffl(w),
                0xFF => self.reset(),
                _ => self.undefined(w, at),
            },
            0x01 => {
                let b = (w & 0x3F) as u8;
                let a = self.m.regs.bsr as usize;
                self.m.mem[a] = b & self.m.implemented[a];
            }
            0x02 | 0x03 => {
                let a = self.ea_rmw(u32::from(w & 0xFF), w & 0x100 != 0);
                let p = u16::from(self.read(a)) * u16::from(self.w());
                self.m.mem[self.m.regs.prodl as usize] = p as u8;
                self.m.mem[self.m.regs.prodh as usize] = (p >> 8) as u8;
            }
            0x04..=0x07 => {
                let a = self.ea_rmw(u32::from(w & 0xFF), w & 0x100 != 0);
                let v = self.read(a);
                let (r, fl) = add8(v, 0xFF, 0);
                self.dest(w & 0x200 != 0, a, r);
                self.flags(C | DC | Z | OV | N, fl);
            }
            0x0C => {
                self.cycles += 1;
                self.pc = self.pop();
                self.set_w(w as u8);
            }
            0x0D => {
                let p = u16::from(w as u8) * u16::from(self.w());
                self.m.mem[self.m.regs.prodl as usize] = p as u8;
                self.m.mem[self.m.regs.prodh as usize] = (p >> 8) as u8;
            }
            0x0E => self.set_w(w as u8),
            0x08..=0x0B | 0x0F => self.lit_alu(w >> 8, w as u8),
            _ => self.undefined(w, at),
        }
    }

    fn groupe(&mut self, w: u16) {
        match (w >> 8) & 0xF {
            c @ 0..=7 => {
                let st = self.st();
                let go = match c {
                    0 => st & Z != 0,
                    1 => st & Z == 0,
                    2 => st & C != 0,
                    3 => st & C == 0,
                    4 => st & OV != 0,
                    5 => st & OV == 0,
                    6 => st & N != 0,
                    _ => st & N == 0,
                };
                if go {
                    let off = i32::from(w as u8 as i8);
                    self.pc = self.pc.wrapping_add((off * 2) as u32) & self.pc_mask;
                    self.cycles += 1;
                }
            }
            8 | 9 if !self.std_addfsr && !self.xinst => self.undefined(w, self.pc.wrapping_sub(2)),
            8 | 9 => {
                let n = ((w >> 6) & 3) as usize;
                let k = u32::from(w & 0x3F);
                if n < 3 {
                    let v = self.fsr(n);
                    let r = if w >> 8 & 1 == 0 { v.wrapping_add(k) } else { v.wrapping_sub(k) };
                    self.set_fsr(n, r);
                }
            }
            0xC | 0xD => {
                let w2 = self.fetch(self.pc);
                self.pc = (self.pc + 2) & self.pc_mask;
                let target = (u32::from(w2 & 0xFFF) << 8 | u32::from(w & 0xFF)) << 1;
                let ret = self.pc;
                self.push(ret);
                if w & 0x100 != 0 {
                    self.shadow_save();
                }
                self.pc = target & self.pc_mask;
                self.cycles += 1;
            }
            0xE => {
                let w2 = self.fetch(self.pc);
                self.pc = (self.pc + 2) & self.pc_mask;
                let n = ((w >> 4) & 3) as usize;
                let k = if self.wide_fsr {
                    u32::from(w & 0xF) << 10 | u32::from(w2 & 0x3FF)
                } else {
                    u32::from(w & 0xF) << 8 | u32::from(w2 & 0xFF)
                };
                if n < 3 {
                    self.set_fsr(n, k);
                }
                self.cycles += 1;
            }
            0xF => {
                let w2 = self.fetch(self.pc);
                self.pc = (self.pc + 2) & self.pc_mask;
                self.pc = ((u32::from(w2 & 0xFFF) << 8 | u32::from(w & 0xFF)) << 1) & self.pc_mask;
                self.cycles += 1;
            }
            _ => self.undefined(w, self.pc.wrapping_sub(2)),
        }
    }

    fn movffl(&mut self, w: u16) {
        let w2 = self.fetch(self.pc);
        let w3 = self.fetch(self.pc + 2);
        self.pc = (self.pc + 4) & self.pc_mask;
        // fs = word1<3:0> : word2<11:2>;  fd = word2<1:0> : word3<11:0>   (DS40002214G Table 45-2)
        let s = u32::from(w & 0xF) << 10 | u32::from(w2 & 0xFFF) >> 2;
        let d = u32::from(w2 & 3) << 12 | u32::from(w3 & 0xFFF);
        let v = self.read(s);
        self.write(d, v);
        self.cycles += 2;
    }

    fn tblrd(&mut self, mode: u8) {
        let a = self.m.regs.tblptr as usize;
        let ptr = |m: &DataMem| u32::from(m.mem[a + 2]) << 16 | u32::from(m.mem[a + 1]) << 8 | u32::from(m.mem[a]);
        let mut p = ptr(&self.m);
        if mode == 3 {
            p = p.wrapping_add(1);
        }
        let b = self.table_byte(p & 0x3FFFFF);
        self.m.mem[self.m.regs.tablat as usize] = b;
        match mode {
            1 => p = p.wrapping_add(1),
            2 => p = p.wrapping_sub(1),
            _ => {}
        }
        self.m.mem[a] = p as u8;
        self.m.mem[a + 1] = (p >> 8) as u8;
        self.m.mem[a + 2] = (p >> 16) as u8 & self.m.implemented[a + 2];
        self.cycles += 1;
    }

    /// TBLWT: TABLAT goes to the holding register (Q10) or buffer RAM byte (Q41) that TBLPTR[7:0] selects, not to
    /// flash (DS40002043F 12.1.4 p.151; DS40002214G 10.3.10.5 p.99). The pointer moves as for TBLRD.
    fn tblwt(&mut self, mode: u8) {
        let a = self.m.regs.tblptr as usize;
        let mut p = u32::from(self.m.mem[a + 2]) << 16 | u32::from(self.m.mem[a + 1]) << 8 | u32::from(self.m.mem[a]);
        if mode == 3 {
            p = p.wrapping_add(1);
        }
        match self.p.hold_base() {
            Some(base) => {
                let t = self.m.mem[self.m.regs.tablat as usize];
                self.m.mem[base + (p & 0xFF) as usize] = t;
            }
            None => {
                let t = self.m.mem[self.m.regs.tablat as usize];
                if !self.p.tblwt_latch(p, t) {
                    self.notes.insert("TBLWT on a part without holding registers is not modelled".into());
                }
            }
        }
        match mode {
            1 => p = p.wrapping_add(1),
            2 => p = p.wrapping_sub(1),
            _ => {}
        }
        self.m.mem[a] = p as u8;
        self.m.mem[a + 1] = (p >> 8) as u8;
        self.m.mem[a + 2] = (p >> 16) as u8 & self.m.implemented[a + 2];
        self.cycles += 1;
    }

    fn daw(&mut self) {
        let mut v = self.w();
        let st = self.st();
        let mut c = st & C;
        if v & 0xF > 9 || st & DC != 0 {
            let (r, fl) = add8(v, 6, 0);
            v = r;
            if fl & C != 0 {
                c = C;
            }
        }
        if v >> 4 > 9 || c != 0 {
            v = v.wrapping_add(0x60);
            c = C;
        }
        self.set_w(v);
        self.flags(C, c);
    }

    fn shadow_save(&mut self) {
        self.shadow = (self.w(), self.st(), self.m.mem[self.m.regs.bsr as usize]);
    }

    fn shadow_restore(&mut self) {
        let (w, s, b) = self.shadow;
        self.set_w(w);
        self.m.mem[self.m.regs.status as usize] = s;
        self.m.mem[self.m.regs.bsr as usize] = b;
    }

    /// A reset that is not a power-on reset (RESET instruction, watchdog): the registers take their MCLR-column reset values, the
    /// cause bits of STATUS and PCON0 change as in Table 9-3 (DS40002043F p.89-90), the program counter and the stack pointer go to
    /// the reset state, data RAM and the program stay, and the peripherals start over (rebuilt, the stimulus applied again; the
    /// logs, the notes, the board and the `[[spi]]`/`[[i2c]]` clients' places in their data stay). `[A91]`-`[A93]` in FACTS-SIM.md.
    pub fn reset_cond(&mut self, kind: ResetKind) {
        self.dma = crate::dma::Dma::bind(&self.dev, &mut self.m);
        self.entry_sp.fill(None);
        self.entry_irq.fill(false);
        for &(a, set, clr) in &self.mclr {
            self.m.mem[a] = (self.m.mem[a] & !clr | set) & self.m.implemented[a];
        }
        match kind {
            ResetKind::Wdt => {
                let a = self.rcon_ipen.unwrap_or(self.m.regs.status as usize);
                self.m.mem[a] &= !if self.rcon_ipen.is_some() { 8 } else { 0x40 }; // nTO
                self.clear_pcon(0x10); // RWDT
            }
            ResetKind::WdtWindow => self.clear_pcon(0x20), // WDTWV
            ResetKind::Instruction => self.clear_pcon(0x04), // RI
            ResetKind::Mclr => self.clear_pcon(0x08), // RMCLR
            ResetKind::MemoryViolation => self.clear_pcon1(0x02), // nMEMV
            ResetKind::StackOverflow => self.set_pcon(0x80), // STKOVF
            ResetKind::StackUnderflow => self.set_pcon(0x40), // STKUNF
        }
        self.stk_fault = None;
        self.irq_defer = None;
        self.apply_config();
        self.in_service.clear();
        self.set_stat();
        self.pc = self.dev.vectors.reset;
        self.state = State::Running;
        self.in_service.clear();
        self.ctx.clear();
        self.shadow = (0, 0, 0);
        if self.reset_p.as_ref().is_none_or(|(t, _)| *t != self.stim) {
            let mut np = Periph::bind(&self.dev, &mut self.m);
            if let Some(t) = &self.stim
                && let Ok(st) = crate::stimulus::Stimulus::parse(t)
            {
                let _ = st.apply(&self.dev, &self.m, &mut np);
            }
            self.reset_p = Some((self.stim.clone(), Box::new(np)));
        }
        let np = (*self.reset_p.as_ref().unwrap().1).clone();
        np.init_mem(&mut self.m);
        let old = std::mem::replace(&mut self.p, np);
        self.p.carry_over(old, kind == ResetKind::Mclr);
        self.apply_decoded_config(); // the new peripherals need the watchdog configuration
        self.p.ioc_rebase(self.cycles);
    }

    fn set_pcon(&mut self, bit: u8) {
        if let Some(a) = self.pcon0 {
            self.m.mem[a] |= bit;
        }
    }

    fn clear_pcon1(&mut self, bit: u8) {
        if let Some(a) = self.pcon1 {
            self.m.mem[a] &= !bit;
        }
    }

    fn clear_pcon(&mut self, bit: u8) {
        if let Some(a) = self.pcon0 {
            self.m.mem[a] &= !bit;
        }
    }

    fn reset(&mut self) {
        self.reset_cond(ResetKind::Instruction);
    }

    /// The PC ran off the last word of program memory and wrapped to 0 (C3): usually a program that does not end in a loop.
    #[cold]
    fn wrap_note(&mut self, at: u32) {
        self.notes.insert(format!("the PC ran past the end of program memory at {at:06X} and wrapped to 000000"));
    }

    fn undefined(&mut self, w: u16, at: u32) {
        self.notes.insert(format!("undefined opcode {w:04X} at {at:06X}, executed as NOP"));
    }
}
