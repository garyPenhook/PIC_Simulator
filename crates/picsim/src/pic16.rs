//! PIC16 enhanced mid-range core (`pic16e`): the standard instruction set of DS40002343F Table 41-3 (pp.592-594) and
//! the instruction descriptions on pp.595-607, executed from the 14-bit words pic-as wrote. Written for the
//! PIC16F17126/46; the PIC16F131xx, 152xx and 180x6 share it. The PIC16F183xx (DS40001839E) is the same core with a
//! 5-bit BSR: 32 banks, MOVLB `00 0000 001k kkkk` (Table 34-3 p.399, p.406), a shorter linear region and the EEPROM
//! readable through the FSRs (4.5 pp.60-62); its Timer1/3/5 and Timer2/4/6 are the older register layout (ch.27-28).
//!
//! Cycle counts are the data sheet's (p.591): 1; 2 for CALL, CALLW, RETURN, RETLW, RETFIE, GOTO, BRA, BRW, a taken
//! skip and a write to PCL; +1 when an instruction reaches program flash through an INDFn register.
//! Of the peripherals only the timers (0, 1/3, 2/4/6; milestone S3/S4) exist: the other registers are plain storage and `unmodelled` lists
//! the ones a program touched. The facts the core relies on, with their pages, are in `docs/FACTS-SIM.md` (PIC16 core).

use crate::log::Log;
use crate::config::Config;
use crate::periph::adc::Adc;
use crate::periph::ccp16::{self, Ccp16};
use crate::periph::{pwm16::Pwm16, pwmq::PwmQ};
use crate::periph::cmp::{self, Cmp};
use crate::periph::clb::{self, Clb};
use crate::periph::clc::{self, Clc};
use crate::periph::cwg::{self, Cwg};
use crate::periph::nvm16::Nvm16;
use crate::periph::uart::{self, Uart};
use crate::periph::wdt::{self, Wdt};
use crate::periph::mssp::{self, I2cEv, Mssp};
use crate::periph::{pin_name, Board, Bus, Pin, PinInfo, PinView, RxStream};
use devdesc::Device;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub const C: u8 = 1;
pub const DC: u8 = 2;
pub const Z: u8 = 4;
pub const NPD: u8 = 8;
pub const NTO: u8 = 16;

/// Size of the data address space the model keeps: banks 0-63 of 128 bytes (DS40002343F 9.2).
const MEM: usize = 0x2000;
/// An empty stack: STKPTR resets to 1Fh (DS40002343F Fig. 9-14 p.53).
const EMPTY: u8 = 0x1F;

/// One I/O port: PORTx, LATx, TRISx and ANSELx (DS40002343F ch.16).
#[derive(Clone)]
struct Port16 {
    letter: u8,
    port: usize,
    lat: usize,
    tris: usize,
    ansel: Option<usize>,
    wpu: Option<usize>,
    odcon: Option<usize>,
}

/// Electrical state before external drives and the digital input buffer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct PinState {
    output: u8,
    high: u8,
    weak: u8,
    analog: u8,
    od: u8,
    uart: [u8; 2],
    inverted: u8,
    /// The pins a modelled peripheral drives through RxyPPS (the others show LATx).
    periph: u8,
}

/// Timer0 (DS40002343F ch.22 p.244-249; same behaviour as the PIC18 model in `periph.rs`): Fosc/4 clock only.
/// 8-bit mode compares TMR0L with the live TMR0H and goes to 0 on the next clock; 16-bit mode rolls over at FFFFh and
/// buffers TMR0H; prescaler and postscaler are cleared by a write to TMR0L, T0CON0 or T0CON1 `[A106]`.
#[derive(Clone)]
struct Timer0 {
    /// T0CKIPPS, the pin of the clock sources 000 (true) and 001 (inverted).
    cki: Option<usize>,
    l: usize,
    h: usize,
    c0: usize,
    c1: usize,
    flag: (usize, u8),
    cnt: u16,
    pre: u64,
    post: u8,
    last: u64,
}

/// Timer1/Timer3 (DS40002343F ch.23 p.252-267): 16-bit up counter, prescaler 1:1-1:8, TMRxIF on the roll-over from FFFFh to
/// 0000h. RD16 buffers TMRxH like Timer0; only a write to TMRxL clears the prescaler (23.6). Fosc/4 and Fosc clocks `[A107]`.
#[derive(Clone)]
struct Timer1 {
    n: u8,
    /// TxCKIPPS (the clock pin), TxGPPS (the gate pin) and TxGATE (the gate source, newer layout only).
    cki: Option<usize>,
    gpps: Option<usize>,
    gate: Option<usize>,
    l: usize,
    h: usize,
    con: usize,
    /// TxCLK; `None` on the PIC16F183xx, where TMRxCS<1:0> is T1CON<7:6> (00 Fosc/4, 01 Fosc; DS40001839E Register
    /// 27-1 p.293) and a write to TMRxH or TMRxL clears the prescaler (27.3 p.286).
    clk: Option<usize>,
    gcon: usize,
    flag: (usize, u8),
    cnt: u16,
    pre: u64,
    last: u64,
}

/// Timer2/4/6 (DS40002343F ch.24 p.268-287): T2TMR counts up, matches T2PR and goes to 0 on the next clock; the postscaler
/// counts matches and TMRxIF is set when it reaches OUTPS+1. Prescaler and postscaler are cleared by a write to T2TMR or
/// T2CON (T2TMR is not cleared by T2CON, 24.1). Software-gate and software-start one-shot modes only `[A107]`.
#[derive(Clone)]
struct Timer2 {
    n: u8,
    tmr: usize,
    pr: usize,
    con: usize,
    /// TxHLT and TxCLKCON; `None` on the PIC16F183xx: Fosc/4 only, T2CON = -/OUTPS<3:0>/ON/CKPS<1:0> with prescaler
    /// 1, 4, 16, 64 (DS40001839E 28.1 p.298, Register 28-1 p.299).
    hlt: Option<usize>,
    clk: Option<usize>,
    flag: (usize, u8),
    cnt: u8,
    pre: u64,
    post: u8,
    last: u64,
}

/// The clock of a Timer1-type timer.
enum Src {
    /// Fosc/4 ticks per instruction cycle: 1 for Fosc/4, 4 for Fosc.
    Cycles(u64),
    /// The rising edges of the pin an input selection register (TxCKIPPS) selects.
    Pin(usize),
    /// A source the simulator does not model.
    None,
}

/// Where an access made through a file-register operand or an FSR ends up.
#[derive(Clone, Copy, Debug)]
enum Tgt {
    /// A data memory address (0..MEM).
    Mem(usize),
    /// A program flash word (readable through INDF: its low eight bits; writes are ignored), DS40002343F 9.6.3 p.57.
    Flash(u32),
    /// A data EEPROM byte at FSR 7000h-70FFh on the PIC16F183xx (read only, one extra cycle; DS40001839E 4.5.3 p.62).
    Eeprom(u8),
    /// Reads 0, writes are ignored: an INDF that points at an INDF (9.6 p.55) or the reserved FSR range.
    Null,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reset {
    /// The RESET instruction (clears PCON0.nRI).
    Software,
    StackOverflow,
    StackUnderflow,
    /// Watchdog time-out (TO = 0, PCON0.RWDT = 0).
    Wdt,
    /// CLRWDT in the closed window of the windowed watchdog, or unarmed (PCON0.WDTWV = 0 only, `[A91]`; the CLRWDT itself left TO = PD = 1).
    WdtWindow,
}

/// Fallback when the firmware selects an external or unknown clock: OS20 = 32 MHz (`Device::fosc_max_mhz`).
pub const FOSC_DEFAULT_MHZ: f64 = 32.0;

#[derive(Clone)]
pub struct Pic16 {
    pub mem: Vec<u8>,
    /// Bits that exist, per address.
    pub implemented: Vec<u8>,
    is_sfr: Vec<bool>,
    names: Vec<Option<String>>,
    /// Addresses the core handles itself; an SFR outside this set is storage only (listed in `unmodelled` when used).
    core: Vec<bool>,
    /// SFRs read or written that nothing models.
    pub unmodelled: BTreeSet<String>,
    /// Data addresses outside every RAM and SFR range that were accessed.
    pub stray: BTreeSet<u32>,
    /// Program memory as the bytes of the hex file (word `w` is at `2w`, `2w + 1`); erased = FFh.
    pub prog: Vec<u8>,
    /// Bytes outside program memory (user ID, configuration words, ...), by byte address.
    pub aux: BTreeMap<u32, u8>,
    /// Program counter in words: the address of the next instruction to fetch.
    pub pc: u32,
    pub cycles: u64,
    pub icount: u64,
    stack: [u16; 16],
    /// FSR1 when each live call was made, by return-stack level (the level the call's return address went to; level 0 is
    /// the routine at the bottom). Noted at every push, and again when the PC reaches a routine's first instruction
    /// (`entry_watch`): a routine entered by a jump (XC8 -O3/-Os turns CALL; RETURN into GOTO, after pushing the callee's
    /// arguments) takes over the level of the routine that jumped. The debugger works out the frame of each call on XC8's
    /// software stack from it (`DebugInfo::frames`). `None` until a call at that level, and after a Reset.
    pub entry_sp: [Option<u32>; 17],
    /// By the same level: true when an interrupt pushed the return address there (it is the instruction to resume, not the
    /// one after a CALL).
    pub entry_irq: [bool; 17],
    /// The first instructions of the routines whose entry FSR1 is noted in `entry_sp` (`DebugInfo::entry_points`: `main`,
    /// which start-up code enters with GOTO, and the routines with a frame on the software stack), sorted.
    pub entry_watch: Vec<u32>,
    pub cfg: Config,
    cfg_regs: Vec<devdesc::ConfigRegister>,
    oscillator: crate::oscillator::Oscillator,
    /// PIRx register and mask of CSWIF (`[A157]`).
    cswif: Option<(usize, u8)>,
    /// Messages about things the model does not do, deduplicated.
    pub notes: BTreeSet<String>,
    words: u32,
    /// The PIC16F183xx: BSR is 5 bits wide (32 banks, the MOVLB encoding and FSR map of DS40001839E).
    pub bsr5: bool,
    /// End of the linear data region (exclusive): 2FF0h (banks 0-50, DS40002343F 9.6.2) or 29B0h (banks 0-30,
    /// DS40001839E 4.5.2 p.62).
    lin_end: u32,
    /// Byte address in `aux` of EEPROM byte 0 (word `memory.eeprom.start` of the hex image), for FSR reads.
    ee_base: Option<u32>,
    vector: u32,
    sleeping: bool,
    /// Asleep in Idle (CPUDOZE.IDLEN = 1): the CPU is halted and the peripheral clocks run (DS40002343F 13.3).
    idle: bool,
    /// CPUDOZE, on the parts that have it.
    a_cpudoze: Option<usize>,
    /// PIC16(L)F153xx: its flash write protection is modelled (`periph::nvm16::WriteProt`).
    f153: bool,
    /// The instruction after SLEEP always runs before an interrupt is taken (12.7 p.113).
    no_irq: bool,
    /// A peripheral set a flag that made a request (PIE & PIR, PEIE for the other groups) pending since the previous
    /// step began (`raise_flag`): the request arrived while the program was running (`[A108]`). A request made pending
    /// by software (a PIE, PIR or PEIE write) does not set it and is taken at once (`[A104]`).
    irq_new: bool,
    /// The flags whose rise set `irq_new` during the current step: a software write that clears all of them again
    /// withdraws the fresh request (`[A110]`), so a request the same write makes is taken at once (`[A104]`).
    irq_new_by: Vec<(usize, u8)>,
    stk_fault: Option<Reset>,
    /// A reset requested by the instruction that is executing, done at its end.
    reset_req: Option<Reset>,
    /// The end-of-instruction sync may be skipped while no model has anything due (`tick`). Set by a run
    /// (`Machine16::run`), which calls `settle` before it returns; with it set, the models and their registers can lag
    /// behind `cycles` between instructions.
    pub lazy: bool,
    /// The cycle a sleeping step may jump to at most: the end of the run under way (`Machine16::run`), so a long Sleep does
    /// not carry the part past it. `u64::MAX` outside a run.
    pub sleep_horizon: u64,
    /// `tick` skips the end-of-instruction sync before this cycle (`next_due`); 0 = unknown, sync on the next one.
    due: u64,
    /// The cycle of the last end-of-instruction sync that was skipped; `catch_up` brings the models there.
    owed: Option<u64>,
    extra: u64,
    /// An access through INDFn reached program flash during this instruction (one extra cycle in all, however many accesses).
    flash_cycle: bool,
    // register addresses
    a_status: usize,
    a_wreg: usize,
    a_bsr: usize,
    a_pclath: usize,
    a_intcon: usize,
    a_stkptr: usize,
    a_tos: usize,
    a_pcon0: Option<usize>,
    /// FSRnL addresses (FSRnH is +1) and the matching shadow registers (STATUS, WREG, BSR, PCLATH, FSR0L/H, FSR1L/H).
    a_fsr: [usize; 2],
    shad: [usize; 8],
    a_tris: [Option<usize>; 3],
    /// (PIRn, PIEn) addresses; group 0 does not depend on PEIE.
    irq: Vec<(usize, usize)>,
    /// MCLR-column reset values: register address, bits set, bits cleared.
    mclr: Vec<(usize, u8, u8)>,
    reset_vector: u32,
    t0: Option<Timer0>,
    t1: Vec<Timer1>,
    t2: Vec<Timer2>,
    /// Registers of any timer: an access first brings the timers to the current cycle.
    tmr_reg: Vec<bool>,
    /// The PIRn registers: a read or write first brings Timer1/3/5 and the PIC16F183xx's Timer2/4/6 to the accessing
    /// cycle, so a read sees a flag they set in that cycle, as a timer register read sees its count (`[A2]`), and a
    /// clear in that cycle wins. Timer0 and the newer Timer2/4/6 (with TxHLT) set their flags after the access: a read in
    /// that cycle misses it and a clear leaves it set (MDB, `tests/probe/t1_poll.S`, `t2_f183.S`, `t2_poll.S`,
    /// `t0_poll.S`, `[A110]`).
    flag_reg: Vec<bool>,
    /// EUSARTs (`periph/uart.rs`, the module of the Q10) and, per address, which register of which one it is
    /// (index, hook sub-code 0 TXREG .. 4 RCSTA). `tx` logs the bytes they start to send: (EUSART number, cycle, byte).
    uarts: Vec<Uart>,
    uart_reg: Vec<Option<(u8, u8)>>,
    pub tx: Log<(u8, u64, u8)>,
    /// MSSPs (`periph/mssp.rs`, the module of the Q10; I2C host mode drives the OLED on a hardware bus) and, per address,
    /// which register of which one it is (index, sub-code `mssp::BUF` ..). `i2c_log` is what the hosts put on the bus.
    mssps: Vec<Mssp>,
    mssp_reg: Vec<Option<(u8, u8)>>,
    pub i2c_log: Log<(u8, u64, I2cEv)>,
    /// What the SPI hosts sent: (MSSP number, cycle, byte).
    pub spi_log: Log<(u8, u64, u8)>,
    /// Per MSSP: (number, SSPxCLKPPS, SSPxDATPPS, SCL1 and SDA1 output codes of RxyPPS); `None` codes when the family's
    /// table is not known to the simulator.
    i2c_pps: Vec<(u8, usize, usize, Option<(u8, u8)>)>,
    /// Cycle SLEEP was executed (the EUSARTs owe the cycles of Sleep when the part wakes).
    sleep_at: u64,
    /// The ADC (`periph/adc.rs`, the ADCC of the Q41) and which addresses are its ADCON0 or ADRES (a read of them sees
    /// the conversion that has just ended).
    adc: Option<Adc>,
    adc_reg: Vec<bool>,
    /// FVRCON: FVRRDY (bit 6, read only) follows FVREN (bit 7) `[A15]`; on the PIC16F152xx it is always 1 (DS40002195E
    /// 26.3.1 p.316 note 2; MDB agrees). The PIC16F183xx data sheet says the same (Register 16-1 p.180 note 1) but also
    /// lists the bit as "R-q/q", and MDB follows FVREN there, so the model does too (D-SIM-7).
    a_fvr: Option<usize>,
    fvr_always: bool,
    /// The data EEPROM (`periph/nvm16.rs`) and which addresses are its NVMCON1 / NVMCON2 (hook sub-code).
    nvm: Option<Nvm16>,
    nvm_reg: Vec<Option<u8>>,
    /// Unimplemented bits that read 1 (NVMADRH bit 7 on the PIC16F183xx, DS40001839E Register 11-4 p.137: "U-1").
    ones: Vec<u8>,
    /// The I/O ports and, per address, which port's PORTx (`true`) or LATx (`false`) it is.
    ports: Vec<Port16>,
    port_reg: Vec<Option<(u8, bool)>>,
    /// What the outside world drives on the input pins: (from cycle, port index, pin mask, levels), stable-sorted by cycle.
    drive: crate::drive::Drive,
    /// Internal changes become visible to edge consumers on the following instruction clock.
    pin_history: Vec<VecDeque<(u64, PinState)>>,
    uart_pins: Vec<(Option<usize>, u8)>,
    uart_scan: u64,
    /// Changes of the pins a peripheral drives through RxyPPS: (time in Fosc ticks, 4 to the instruction cycle, port letter,
    /// pin, level), as on the PIC18 but to the cycle. The MSSP's lines are not among them: its waveforms are not on the pins.
    pub pin_log: Log<(u64, u8, u8, bool)>,
    /// The cycle up to which `log_tx_edges` has looked.
    tx_edges: u64,
    /// PPSLOCK, how far the 55h, AAh sequence has got (0 none, 1 after 55h, 2 after AAh), and which addresses are PPS
    /// selection registers (xxxPPS, RxyPPS): writes to them are ignored while PPSLOCKED is set.
    pps_lock: Option<usize>,
    pps_seq: u8,
    pps_reg: Vec<bool>,
    /// RxyPPS: (register, index into `ports`, pin).
    pps_out: Vec<(usize, usize, u8)>,
    /// The MCLR pin (index into `ports`, mask): input only, no analog function, and it reads 1 while MCLRE = 1.
    mclr_pin: Option<(usize, u8)>,
    /// The parts on the board (LEDs, a bit-banged OLED) and, per port, the pins their external pull-ups raise and the
    /// pins an OLED holds low (see `periph/board.rs`).
    pub board: Board,
    pullup: Vec<u8>,
    forced: Vec<u8>,
    /// Interrupt-on-change `[A125]`: (index into `ports`, IOCxF, IOCxN, IOCxP), the IOCIF flag, and the INT pin: (INTPPS,
    /// INTF flag, INTEDG register and mask). `ioc_at` is the cycle the pins have been looked at up to.
    ioc: Vec<(usize, usize, usize, usize)>,
    iocif: Option<(usize, u8)>,
    int_pin: Option<(usize, (usize, u8), usize, u8)>,
    ioc_at: u64,
    /// The watchdog (`periph/wdt.rs`, the timing model of the Q10; `[A126]`): the windowed WWDT of the PIC16F131xx and
    /// PIC16F171xx (WDTCON0/1) or the single-register WDT (WDTCON). `wdt_reg` marks its registers.
    wdt: Option<Wdt>,
    wdt_simple: bool,
    wdt_reg: Vec<bool>,
    /// CCP1-CCP4 (`periph/ccp16.rs`, `[A128]`), CCPTMRS(0), and per address the CCPxCON register's module.
    ccps: Vec<Ccp16>,
    pwms: Vec<Pwm16>,
    pwm_sleep_last: u64,
    /// Comparators C1/C2 (PIC16F131xx, 132xx, 171xx; `periph/cmp.rs`), per address the comparator and register, CMOUT, and the
    /// voltages the stimulus puts on the pins (cycle, port letter, bit, volts).
    cmps: Vec<Cmp>,
    cmp_reg: Vec<Option<(u8, u8)>>,
    a_cmout: Option<usize>,
    analog: Vec<(u64, u8, u8, f64)>,
    /// CLC1-CLC4 (`periph/clc.rs`, `[A174]`-`[A176]`) and the family whose input table they use. Per address: the cell (`CLC_WINDOW`
    /// for the CLCn registers that CLCSELECT banks) and the register (0-9 as `Clc::regs`, else CLCSELECT, CLCDATA).
    clcs: Vec<Clc>,
    clc_family: clc::Family16,
    clc_reg: Vec<Option<(u8, u8)>>,
    clc_select: Option<usize>,
    clc_data: Option<usize>,
    /// CLCIN0PPS-CLCIN3PPS.
    clc_pins: [Option<usize>; 4],
    /// The cycle the cells have been evaluated up to, and whether they had not settled then (a ring).
    clc_scan: u64,
    clc_ring: bool,
    /// CWG1, CWG2 (`periph/cwg.rs`, `[A177]`-`[A179]`) and, per address, the module and register (`cwg::CON0`.., CWG_SEL).
    cwgs: Vec<Cwg16>,
    cwg_reg: Vec<Option<(u8, u8)>>,
    pwmqs: Vec<PwmQ>,
    pwm_reg: Vec<Option<(u8, u8)>>, // instance, subregister (10-bit first, then 16-bit)
    ccptmrs: Option<usize>,
    ccp_con: Vec<Option<u8>>,
    /// CCPRxL/H and CCPxCAP: a write first brings the timers to the writing cycle, as a timer register write does.
    ccp_data: Vec<bool>,
    /// The CLB (`periph/clb.rs`, `[A133]`-`[A140]`), the pins CLBIN0-3PPS and CLBCLKPPS, and which addresses are its registers.
    clb: Option<ClbHw>,
    clb_pins: [Option<usize>; 5],
    clb_reg: Vec<bool>,
    /// First RxyPPS code of CLBPPSOUT0 (24h on the PIC16F131xx, 36h on the PIC16F132xx) and the code of CLBDEBUG0.
    clb_code0: u8,
    /// PIC16F132xx: TRISxyPPS per pin: (index into `ports`, bit, register).
    clb_oe: Vec<(usize, u8, usize)>,
    /// What the pin logic needs of the CLB, kept apart so it is there while the engine is running (`sync_clb`): the BLE outputs,
    /// CLBPPSOUTn selections, the CLBDEBUG0 selection (None without that register) and the CLBPPSCONn addresses.
    clb_view: ClbView,
}

#[derive(Default)]
#[derive(Clone)]
struct ClbView {
    out: u32,
    outsel: [u8; 8],
    dbg: Option<u8>,
    ppscon: Vec<usize>,
}

/// The CLB and where its registers are.
#[derive(Clone)]
struct ClbHw {
    clb: Clb,
    con: usize,
    /// CLBSWINU, H, M, L.
    swin: [usize; 4],
    clk: usize,
    /// CLBSWOUTH, L and CLBDEBUG0 (PIC16F132xx).
    swout: Option<[usize; 2]>,
    dbg: Option<usize>,
    md: Option<(usize, u8)>,
    irq: [Option<(usize, u8)>; 4],
}

fn por_bits(s: &str) -> u8 {
    let mut v = 0u8;
    for (i, c) in s.chars().rev().enumerate() {
        if c == '1' && i < 8 {
            v |= 1 << i;
        }
    }
    v
}

/// a + b + cin with the C, DC and Z flags (C is the carry out; for a subtraction `a + !b + 1` it means "no borrow").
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
    (r, f | z(r))
}

#[inline]
fn z(r: u8) -> u8 {
    if r == 0 { Z } else { 0 }
}

/// Sign-extend the low `bits` bits of `v`.
#[inline]
fn sext(v: u32, bits: u32) -> i32 {
    ((v << (32 - bits)) as i32) >> (32 - bits)
}

/// A CWG with its pins.
#[derive(Clone)]
struct Cwg16 {
    n: u8,
    /// RxyPPS code of CWGnA; B, C and D follow.
    code: u8,
    c: Cwg,
    /// EN = 1 and CWGnMD = 0 at the last look.
    on: bool,
    /// The outputs CWGnA-D, and a turn-on that waits for its dead band: (cycle, level).
    out: [bool; 4],
    pend: [Option<(u64, bool)>; 4],
}

/// `cwg_reg`: CWGxCLK and CWGxISM.
const CWG_SEL: u8 = 7;

/// `clc_reg`: not one cell's register, and the registers after `Clc::regs`.
const CLC_WINDOW: u8 = 0xFF;
const CLC_SELECT: u8 = 10;
const CLC_DATA: u8 = 11;

impl Pic16 {
    pub fn new(dev: &Device) -> Result<Pic16, String> {
        if dev.device.family != "pic16e" {
            return Err(format!("{}: family {} is not a pic16e part", dev.device.name, dev.device.family));
        }
        let d = &dev.memory.data;
        let mut p = Pic16 {
            mem: vec![0; MEM],
            implemented: vec![0; MEM],
            is_sfr: vec![false; MEM],
            names: vec![None; MEM],
            core: vec![false; MEM],
            unmodelled: BTreeSet::new(),
            stray: BTreeSet::new(),
            prog: vec![0xFF; 2 * dev.memory.program.size as usize],
            aux: BTreeMap::new(),
            pc: dev.vectors.reset,
            cycles: 0,
            icount: 0,
            stack: [0; 16],
            entry_sp: [None; 17],
            entry_irq: [false; 17],
            entry_watch: Vec::new(),
            cfg: Config::decode_words(&dev.config, &BTreeMap::new()),
            cfg_regs: dev.config.clone(),
            oscillator: crate::oscillator::Oscillator::new(dev),
            cswif: dev.sfr.iter().find_map(|r| r.fields.iter().find(|f| f.name == "CSWIF").map(|f| (r.addr as usize, 1u8 << f.pos))),
            notes: BTreeSet::new(),
            words: dev.memory.program.size,
            bsr5: false,
            lin_end: 0x2FF0,
            ee_base: None,
            vector: dev.vectors.interrupt_high,
            sleeping: false,
            idle: false,
            a_cpudoze: dev.find_sfr("CPUDOZE").map(|s| s.addr as usize),
            f153: dev.device.name.replacen("PIC16LF", "PIC16F", 1).starts_with("PIC16F153"),
            no_irq: false,
            irq_new: false,
            irq_new_by: Vec::new(),
            stk_fault: None,
            reset_req: None,
            lazy: crate::periph::check_lazy(),
            sleep_horizon: u64::MAX,
            due: 0,
            owed: None,
            extra: 0,
            flash_cycle: false,
            a_status: 0,
            a_wreg: 0,
            a_bsr: 0,
            a_pclath: 0,
            a_intcon: 0,
            a_stkptr: 0,
            a_tos: 0,
            a_pcon0: None,
            a_fsr: [0; 2],
            shad: [0; 8],
            a_tris: [None; 3],
            irq: Vec::new(),
            mclr: Vec::new(),
            reset_vector: dev.vectors.reset,
            t0: None,
            t1: Vec::new(),
            t2: Vec::new(),
            tmr_reg: vec![false; MEM],
            flag_reg: vec![false; MEM],
            uarts: Vec::new(),
            uart_reg: vec![None; MEM],
            tx: Log::new(),
            mssps: Vec::new(),
            mssp_reg: vec![None; MEM],
            i2c_log: Log::new(),
            spi_log: Log::new(),
            i2c_pps: Vec::new(),
            sleep_at: 0,
            adc: None,
            adc_reg: vec![false; MEM],
            a_fvr: None,
            fvr_always: false,
            nvm: None,
            nvm_reg: vec![None; MEM],
            ones: vec![0; MEM],
            ports: Vec::new(),
            port_reg: vec![None; MEM],
            drive: Default::default(),
            pin_history: Vec::new(),
            uart_pins: Vec::new(),
            uart_scan: 0,
            pin_log: Log::new(),
            tx_edges: 0,
            pps_lock: None,
            pps_seq: 0,
            pps_reg: vec![false; MEM],
            pps_out: Vec::new(),
            mclr_pin: None,
            board: Board { firmware_fosc_mhz: FOSC_DEFAULT_MHZ, ..Board::default() },
            pullup: Vec::new(),
            forced: Vec::new(),
            ioc: Vec::new(),
            iocif: None,
            int_pin: None,
            ioc_at: 0,
            wdt: None,
            wdt_simple: false,
            wdt_reg: vec![false; MEM],
            ccps: Vec::new(),
            pwms: Vec::new(), pwm_sleep_last: 0, cmps: Vec::new(), cmp_reg: vec![None; MEM], a_cmout: None, analog: Vec::new(),
            clcs: Vec::new(), clc_family: clc::Family16::F171, clc_reg: vec![None; MEM], clc_select: None, clc_data: None, clc_pins: [None; 4], clc_scan: 0, clc_ring: false, cwgs: Vec::new(), cwg_reg: vec![None; MEM],
            pwmqs: Vec::new(), pwm_reg: vec![None; MEM],
            ccptmrs: None,
            ccp_con: vec![None; MEM],
            ccp_data: vec![false; MEM],
            clb: None,
            clb_pins: [None; 5],
            clb_reg: vec![false; MEM],
            clb_code0: 0,
            clb_oe: Vec::new(),
            clb_view: ClbView::default(),
        };
        for g in &d.gpr {
            for a in g.start..g.end {
                if (a as usize) < MEM {
                    p.implemented[a as usize] = 0xFF;
                }
            }
        }
        for r in &d.sfr {
            for a in r.start..r.end {
                if (a as usize) < MEM {
                    p.is_sfr[a as usize] = true;
                    p.implemented[a as usize] = 0xFF;
                }
            }
        }
        for s in &dev.sfr {
            let a = s.addr as usize;
            if s.width != 8 || a >= MEM {
                continue;
            }
            p.names[a] = Some(s.name.clone());
            p.implemented[a] = s.implemented.map_or(0xFF, |v| v as u8);
            p.mem[a] = por_bits(&s.por) & p.implemented[a];
        }
        let addr = |name: &str| -> Result<usize, String> {
            dev.find_sfr(name).map(|s| s.addr as usize).ok_or_else(|| format!("{}: no SFR {name}", dev.device.name))
        };
        // The core registers sit at fixed offsets in every bank (DS40002343F 9.2.2); check the description agrees.
        for (n, want) in [("INDF0", 0), ("INDF1", 1), ("PCL", 2), ("STATUS", 3), ("FSR0L", 4), ("FSR0H", 5), ("FSR1L", 6), ("FSR1H", 7), ("BSR", 8), ("WREG", 9), ("PCLATH", 10), ("INTCON", 11)] {
            if addr(n)? != want {
                return Err(format!("{}: {n} is not at {want:#x}", dev.device.name));
            }
            p.core[want] = true;
        }
        p.a_status = 3;
        p.a_wreg = 9;
        p.a_bsr = 8;
        p.a_pclath = 10;
        p.a_intcon = 11;
        p.a_fsr = [4, 6];
        p.a_stkptr = addr("STKPTR")?;
        // The stack is empty after any reset (DS40001839E 4.4 Fig. 4-4 p.57); the PIC16F183xx packs give STKPTR's POR
        // value as unknown (Table 4-4 p.55 likewise), which would read as one entry deep.
        p.mem[p.a_stkptr] = EMPTY & p.implemented[p.a_stkptr];
        p.a_tos = addr("TOSL")?;
        if addr("TOSH")? != p.a_tos + 1 {
            return Err(format!("{}: TOSH does not follow TOSL", dev.device.name));
        }
        for (i, n) in ["STATUS_SHAD", "WREG_SHAD", "BSR_SHAD", "PCLATH_SHAD", "FSR0L_SHAD", "FSR0H_SHAD", "FSR1L_SHAD", "FSR1H_SHAD"].iter().enumerate() {
            p.shad[i] = addr(n)?;
            p.core[p.shad[i]] = true;
        }
        for a in [p.a_stkptr, p.a_tos, p.a_tos + 1] {
            p.core[a] = true;
        }
        p.wdt = Wdt::find(dev);
        p.wdt_simple = p.wdt.is_none();
        if p.wdt_simple {
            p.wdt = Wdt::find_simple(dev);
        }
        if let Some(w) = &p.wdt {
            let regs: Vec<usize> = if p.wdt_simple { vec![w.con0] } else { vec![w.con0, w.con1, w.psl, w.psh, w.tmr] };
            if regs.iter().all(|&r| r < MEM) {
                for r in regs {
                    (p.core[r], p.wdt_reg[r]) = (true, true);
                }
            } else {
                p.wdt = None;
            }
        }
        p.a_pcon0 = dev.find_sfr("PCON0").map(|s| s.addr as usize);
        if let Some(a) = p.a_pcon0 {
            p.core[a] = true;
        }
        for (i, n) in ["TRISA", "TRISB", "TRISC"].iter().enumerate() {
            p.a_tris[i] = dev.find_sfr(n).map(|s| s.addr as usize);
        }
        for n in 0..8 {
            if let (Some(r), Some(e)) = (dev.find_sfr(&format!("PIR{n}")), dev.find_sfr(&format!("PIE{n}"))) {
                p.irq.push((r.addr as usize, e.addr as usize));
                p.flag_reg[r.addr as usize] = true;
                p.core[r.addr as usize] = true;
                p.core[e.addr as usize] = true;
            }
        }
        let flag_of = |name: &str| {
            dev.sfr
                .iter()
                .filter(|s| s.name.starts_with("PIR"))
                .find_map(|s| s.fields.iter().chain(s.legacy.iter()).find(|f| f.name == name).map(|f| (s.addr as usize, 1u8 << f.pos)))
        };
        let addr = |name: &str| dev.find_sfr(name).map(|s| s.addr as usize);
        let has_field = |reg: &str, field: &str| dev.find_sfr(reg).is_some_and(|s| s.fields.iter().any(|f| f.name == field));
        if let (Some(l), Some(h), Some(c0), Some(c1), Some(flag)) = (addr("TMR0L"), addr("TMR0H"), addr("T0CON0"), addr("T0CON1"), flag_of("TMR0IF")) {
            for a in [l, h, c0, c1] {
                p.core[a] = true;
                p.tmr_reg[a] = true;
            }
            if let Some(a) = addr("T0CKIPPS") {
                p.core[a] = true;
            }
            p.t0 = Some(Timer0 { cki: addr("T0CKIPPS"), l, h, c0, c1, flag, cnt: 0, pre: 0, post: 0, last: 0 });
        }
        // Timer1/3/5: the newer parts select the clock in TxCLK; the PIC16F183xx has no TxCLK (clock in TxCON).
        for n in [1u8, 3, 5] {
            if let (Some(l), Some(h), Some(con), Some(gcon), Some(flag)) = (
                addr(&format!("TMR{n}L")),
                addr(&format!("TMR{n}H")),
                addr(&format!("T{n}CON")),
                addr(&format!("T{n}GCON")),
                flag_of(&format!("TMR{n}IF")),
            ) {
                // The layout is the one the TxCON fields name (TMRxCS: clock select in TxCON, DS40001839E Register 27-1;
                // RD16: DS40002343F 23.13.1 p.261, clock in TxCLK); TxCLK must be there exactly for the newer one.
                let clk = addr(&format!("T{n}CLK"));
                let con_name = format!("T{n}CON");
                let old = has_field(&con_name, &format!("TMR{n}CS"));
                if old == has_field(&con_name, "RD16") || old == clk.is_some() {
                    p.notes.insert(format!("Timer{n}: T{n}CON fields and T{n}CLK do not agree on a register layout; it is not modelled"));
                    continue;
                }
                for a in [l, h, con, gcon].into_iter().chain(clk) {
                    p.core[a] = true;
                    p.tmr_reg[a] = true;
                }
                for a in [addr(&format!("T{n}CKIPPS")), addr(&format!("T{n}GPPS")), addr(&format!("T{n}GATE"))].into_iter().flatten() {
                    p.core[a] = true; // read by the model (the clock and gate pins)
                }
                p.t1.push(Timer1 { n, cki: addr(&format!("T{n}CKIPPS")), gpps: addr(&format!("T{n}GPPS")), gate: addr(&format!("T{n}GATE")), l, h, con, clk, gcon, flag, cnt: 0, pre: 0, last: 0 });
            }
        }
        // Timer2/4/6: T2TMR/T2PR with T2HLT and T2CLKCON, or the PIC16F183xx's TMR2/PR2 with neither.
        for n in [2u8, 4, 6] {
            let tmr = addr(&format!("T{n}TMR")).or_else(|| addr(&format!("TMR{n}")));
            let pr = addr(&format!("T{n}PR")).or_else(|| addr(&format!("PR{n}")));
            let (hlt, clk) = (addr(&format!("T{n}HLT")), addr(&format!("T{n}CLKCON")));
            if hlt.is_some() != clk.is_some() {
                p.notes.insert(format!("Timer{n} has only one of T{n}HLT and T{n}CLKCON in the description; it is not modelled"));
                continue;
            }
            let con_name = format!("T{n}CON");
            if let (Some(tmr), Some(pr), Some(con), Some(flag)) = (tmr, pr, addr(&con_name), flag_of(&format!("TMR{n}IF"))) {
                // TMRxON in TxCON is the older layout (DS40001839E Register 28-1), ON the newer (DS40002343F 24.10.3
                // p.284); TxHLT and TxCLKCON must be there exactly for the newer one.
                let old = has_field(&con_name, &format!("TMR{n}ON"));
                if old == has_field(&con_name, "ON") || old == hlt.is_some() {
                    p.notes.insert(format!("Timer{n}: T{n}CON fields and T{n}HLT/T{n}CLKCON do not agree on a register layout; it is not modelled"));
                    continue;
                }
                for a in [tmr, pr, con].into_iter().chain(hlt).chain(clk) {
                    p.core[a] = true;
                    p.tmr_reg[a] = true;
                }
                p.t2.push(Timer2 { n, tmr, pr, con, hlt, clk, flag, cnt: 0, pre: 0, post: 0, last: 0 });
            }
        }
        for n in 1..=2u8 {
            if let Some((u, regs)) = Uart::find(dev, n) {
                if regs.iter().any(|&a| a >= MEM) {
                    continue;
                }
                let i = p.uarts.len() as u8;
                for (sub, a) in regs.into_iter().enumerate() {
                    p.core[a] = true;
                    p.uart_reg[a] = Some((i, sub as u8));
                }
                // the baud rate registers are read from the stored bytes by the model
                p.core[u.brgl] = true;
                p.core[u.brgh] = true;
                p.uarts.push(u);
            }
        }
        // RxyPPS output codes of SCL1 and SDA1 (Table 18-2: DS40002343F p.202 and DS40002519D p.188 for the PIC16F171xx and
        // PIC16F131xx, DS40002686B p.207 for the PIC16F132xx; the other families as recorded in lib/i2c.bas from their data sheets).
        // A PIC16LF part has the PPS codes of its PIC16F twin (B3).
        let name = dev.device.name.replacen("PIC16LF", "PIC16F", 1);
        let name = name.as_str();
        let codes = if name.starts_with("PIC16F171") || name.starts_with("PIC16F131") || name.starts_with("PIC16F132") {
            Some((0x1B, 0x1C))
        } else if name.starts_with("PIC16F152") {
            Some((0x07, 0x08))
        } else if name.starts_with("PIC16F180") {
            Some((0x15, 0x16))
        } else if name.starts_with("PIC16F183") {
            Some((0x18, 0x19))
        } else if name.starts_with("PIC16F153") {
            // SCK1/SCL1 15h, SDO1/SDA1 16h; SCK2/SCL2 17h, SDO2/SDA2 18h (DS40001897C Table 15-4 p.190, DS40001889E, DS40001865F,
            // DS40001853E, DS40001866E Table 15-5 p.241): chosen per module below
            Some((0x15, 0x16))
        } else {
            None
        };
        for n in 1..=2u8 {
            if let Some((q, regs)) = Mssp::find(dev, n) {
                if regs.iter().any(|&a| a >= MEM) {
                    continue;
                }
                let i = p.mssps.len() as u8;
                for (sub, a) in regs.into_iter().enumerate() {
                    p.core[a] = true;
                    p.mssp_reg[a] = Some((i, sub as u8));
                }
                if let (Some(c), Some(d)) = (addr(&format!("SSP{n}CLKPPS")), addr(&format!("SSP{n}DATPPS"))) {
                    let codes = if name.starts_with("PIC16F153") { codes.map(|(s, d)| (s + 2 * (n - 1), d + 2 * (n - 1))) } else { codes };
                    p.i2c_pps.push((n, c, d, codes));
                }
                p.mssps.push(q);
            }
        }
        // Comparators of the families whose CMxNCH/CMxPCH select tables the pin maps follow (DS40002519D, DS40002686B, 153xx `[A173]`,
        // DS40002343F); the PIC16F180xx and 183xx have other registers and stay unmodelled.
        if ["PIC16F131", "PIC16F132", "PIC16F171", "PIC16F153"].iter().any(|f| name.starts_with(f)) {
            for n in 1..=2u8 {
                if let Some(mut c) = Cmp::find(dev, n) && [c.con0, c.con1, c.nch, c.pch].iter().all(|&a| a < MEM) {
                    if !name.starts_with("PIC16F153") {
                        c.sig = 0x18 + n; // C1OUT 0x19, C2OUT 0x1A in the RxyPPS table (the 153xx: 0x13, 0x14, set by `find`)
                    }
                    let i = p.cmps.len() as u8;
                    for (sub, a) in [c.con0, c.con1, c.nch, c.pch].into_iter().enumerate() {
                        p.core[a] = true;
                        p.cmp_reg[a] = Some((i, sub as u8));
                    }
                    p.cmps.push(c);
                }
            }
            if !p.cmps.is_empty() && let Some(a) = addr("CMOUT").filter(|&a| a < MEM) {
                p.core[a] = true;
                p.a_cmout = Some(a);
            }
        }
        if let Some(a) = dev.find_sfr("FVRCON").map(|s| s.addr as usize).filter(|&a| a < MEM) {
            p.core[a] = true;
            p.a_fvr = Some(a);
            let n = dev.device.name.replacen("PIC16LF", "PIC16F", 1);
            // FVRRDY is always 1: DS40002195E (152xx), DS40001897C Register 18-1 note 1 p.209 (153xx)
            p.fvr_always = n.starts_with("PIC16F152") || n.starts_with("PIC16F153");
            if p.fvr_always {
                p.mem[a] |= 0x40;
            }
        }
        if let Some(a) = Adc::find(dev) {
            let regs = a.regs();
            if regs.iter().all(|&r| r < MEM) {
                for r in regs {
                    p.core[r] = true;
                }
                for r in a.results() {
                    p.adc_reg[r] = true;
                }
                p.adc = Some(a);
            } else {
                p.notes.insert("the ADC of this part is not modelled (a register is outside the data memory); GO never clears".into());
            }
        } else if dev.find_sfr("ADCON0").is_some() {
            p.notes.insert("the ADC of this part is not modelled; GO never clears".into());
        }
        if p.irq.is_empty() {
            return Err(format!("{}: no PIR0/PIE0 interrupt registers", dev.device.name));
        }
        p.ee_base = (dev.memory.eeprom.size > 0).then_some(2 * dev.memory.eeprom.start);
        match p.implemented[p.a_bsr] {
            0x3F => {}
            0x1F => {
                p.bsr5 = true;
                p.lin_end = 0x29B0;
            }
            m => return Err(format!("{}: BSR implemented mask {m:#04x}: only 5-bit (PIC16F183xx) and 6-bit BSRs are modelled", dev.device.name)),
        }
        p.nvm = Nvm16::find(dev, p.bsr5).filter(|n| n.addrs().iter().all(|&r| r < MEM));
        if let Some(n) = &p.nvm {
            let adrh = n.adrh();
            p.ones[adrh] = por_bits(&dev.find_sfr("NVMADRH").map_or(String::new(), |s| s.por.clone())) & !p.implemented[adrh];
            p.mem[adrh] |= p.ones[adrh];
            for (k, r) in n.regs().into_iter().enumerate() {
                p.core[r] = true;
                p.nvm_reg[r] = Some(k as u8);
            }
        }
        // Ports: PORTx reads the pins and writes LATx; the other registers are storage.
        for letter in b'A'..=b'H' {
            let l = char::from(letter);
            let (Some(port), Some(lat), Some(tris)) = (addr(&format!("PORT{l}")), addr(&format!("LAT{l}")), addr(&format!("TRIS{l}"))) else { continue };
            let ansel = addr(&format!("ANSEL{l}"));
            if [port, lat, tris].into_iter().chain(ansel).any(|a| a >= MEM) {
                continue;
            }
            let i = p.ports.len() as u8;
            let wpu = addr(&format!("WPU{l}"));
            let odcon = addr(&format!("ODCON{l}"));
            for a in [tris].into_iter().chain(ansel).chain(wpu).chain(odcon) {
                p.core[a] = true;
            }
            (p.core[port], p.core[lat]) = (true, true);
            (p.port_reg[port], p.port_reg[lat]) = (Some((i, true)), Some((i, false)));
            p.ports.push(Port16 { letter, port, lat, tris, ansel, wpu, odcon });
        }
        // The MCLR pin is RA3, or RE3 where the part has PORTE (PIC16F180x6). Its TRIS bit, where there is one, is read only
        // and reads 1 (DS40002195E 16.14.3 p.133; DS40001839E Register 12-2 p.143 "U-1"): the reset value says whether it does.
        p.mclr_pin = b"EA".iter().copied().find_map(|l| {
            let i = p.ports.iter().position(|q| q.letter == l)?;
            (p.implemented[p.ports[i].port] & 8 != 0).then_some((i, 8u8))
        });
        if let Some((i, m)) = p.mclr_pin {
            let t = p.ports[i].tris;
            if por_bits(&dev.find_sfr(&format!("TRIS{}", char::from(p.ports[i].letter))).map_or(String::new(), |s| s.por.clone())) & m != 0 {
                p.ones[t] |= m;
                p.mem[t] |= m;
            }
        }
        for i in 0..p.ports.len() {
            let l = char::from(p.ports[i].letter);
            if let (Some(f), Some(n), Some(pp)) = (addr(&format!("IOC{l}F")), addr(&format!("IOC{l}N")), addr(&format!("IOC{l}P"))) {
                p.ioc.push((i, f, n, pp));
            }
        }
        p.iocif = flag_of("IOCIF");
        let edg = dev.sfr.iter().find_map(|s| s.fields.iter().find(|f| f.name == "INTEDG").map(|f| (s.addr as usize, 1u8 << f.pos)));
        if let (Some(pps), Some(flag), Some((ea, em))) = (addr("INTPPS"), flag_of("INTF"), edg) {
            p.int_pin = Some((pps, flag, ea, em));
        }
        // PPS: the selection registers are xxxPPS and RxyPPS; PPSLOCK is the lock.
        p.pps_lock = addr("PPSLOCK").filter(|&a| a < MEM);
        if let Some(a) = p.pps_lock {
            p.core[a] = true;
            for s in &dev.sfr {
                let a = s.addr as usize;
                if a < MEM && s.width == 8 && s.name.ends_with("PPS") {
                    p.pps_reg[a] = true;
                    p.core[a] = true;
                    let b = s.name.as_bytes();
                    if b.len() == 6 && b[0] == b'R' && (b'0'..=b'7').contains(&b[2])
                        && let Some(i) = p.ports.iter().position(|q| q.letter == b[1])
                    {
                        p.pps_out.push((a, i, b[2] - b'0'));
                    }
                }
            }
        }
        // CCP1-CCP4: the registers belong to the model (CCPxCON through `write_ccp_con`); the pin they drive is chosen by RxyPPS.
        p.ccptmrs = addr("CCPTMRS0").or_else(|| addr("CCPTMRS")).filter(|&a| a < MEM);
        for n in 1..=4u8 {
            let Some(flag) = flag_of(&format!("CCP{n}IF")) else { continue };
            match Ccp16::find(dev, n, flag) {
                Some(c) if [c.con, c.cap, c.rl, c.rh].iter().all(|&a| a < MEM) => {
                    for a in [c.con, c.cap, c.rl, c.rh].into_iter().chain(c.pps) {
                        p.core[a] = true;
                    }
                    p.ccp_con[c.con] = Some(p.ccps.len() as u8);
                    for a in [c.cap, c.rl, c.rh] {
                        p.ccp_data[a] = true;
                    }
                    p.ccps.push(c);
                }
                Some(_) => {
                    p.notes.insert(format!("CCP{n}: a register is outside the data memory; it is not modelled"));
                }
                None if dev.find_sfr(&format!("CCP{n}CON")).is_some() => {
                    p.notes.insert(format!("CCP{n}: the simulator does not know this family's RxyPPS output code; it is not modelled"));
                }
                None => {}
            }
        }
        if let Some(a) = p.ccptmrs.filter(|_| !p.ccps.is_empty()) {
            p.core[a] = true;
        }
        for n in 1..=6 {
            if let Some(pwm) = Pwm16::find(dev, n) {
                let i = p.pwms.len() as u8;
                for (sub, a) in [pwm.con, pwm.dcl, pwm.dch].into_iter().enumerate() {
                    p.core[a] = true;
                    p.pwm_reg[a] = Some((i, sub as u8));
                }
                if let Some((a, _)) = pwm.selector { p.core[a] = true; p.ccp_data[a] = true; }
                p.pwms.push(pwm);
            }
        }
        for n in 1..=2 {
            if let Some(pwm) = PwmQ::find(dev, n) {
                let i = (p.pwms.len() + p.pwmqs.len()) as u8;
                for (sub, &a) in pwm.regs.iter().enumerate() {
                    p.core[a] = true;
                    p.pwm_reg[a] = Some((i, sub as u8));
                }
                p.pwmqs.push(pwm);
            }
        }
        let clc_name = dev.device.name.replacen("PIC16LF", "PIC16F", 1);
        if let Some(f) = clc::Family16::of(&clc_name) {
            let banked = addr("CLCSELECT").filter(|&a| a < MEM);
            for n in 1..=4u8 {
                let c = if banked.is_some() { Clc::find_q41(dev, n) } else { Clc::find(dev, n) };
                if let Some(mut c) = c.filter(|c| c.regs().iter().all(|&a| a < MEM)) {
                    c.sig = f.output_code(n);
                    let i = if banked.is_some() { CLC_WINDOW } else { p.clcs.len() as u8 };
                    for (sub, a) in c.regs().into_iter().enumerate() {
                        p.core[a] = true;
                        p.clc_reg[a] = Some((i, sub as u8));
                    }
                    p.clcs.push(c);
                }
            }
            if !p.clcs.is_empty() {
                p.clc_family = f;
                p.clc_select = banked;
                p.clc_data = addr("CLCDATA").filter(|&a| a < MEM);
                for (a, sub) in [(p.clc_select, CLC_SELECT), (p.clc_data, CLC_DATA)] {
                    if let Some(a) = a {
                        p.core[a] = true;
                        p.clc_reg[a] = Some((CLC_WINDOW, sub));
                    }
                }
                p.clc_pins = std::array::from_fn(|k| addr(&format!("CLCIN{k}PPS")).filter(|&a| a < MEM));
                for a in p.clc_pins.into_iter().flatten() {
                    p.core[a] = true;
                }
            }
        }
        if let Some(f) = clc::Family16::of(&clc_name) {
            for n in 1..=2u8 {
                let Some(c) = Cwg::find(dev, n) else { continue };
                let regs = [(c.con0, cwg::CON0), (c.con1, cwg::CON1), (c.as0, cwg::AS0), (c.as1, cwg::AS1), (c.str_, cwg::STR), (c.dbr, cwg::DBR), (c.dbf, cwg::DBF), (c.clk, CWG_SEL), (c.ism, CWG_SEL)];
                if regs.iter().any(|r| r.0 >= MEM) {
                    continue;
                }
                for (a, sub) in regs {
                    p.core[a] = true;
                    p.cwg_reg[a] = Some((p.cwgs.len() as u8, sub));
                }
                if let Some(a) = c.pps.filter(|&a| a < MEM) {
                    p.core[a] = true;
                }
                p.clc_family = f;
                p.cwgs.push(Cwg16 { n, code: cwg::code16(f, n), c, on: false, out: [false; 4], pend: [None; 4] });
            }
        }
        // The CLB: PIC16F131xx (CLBPPSCON1-4) or PIC16F132xx (CLBSWOUTH/L, CLBDEBUG0, TRISxyPPS).
        if let (Some(con), Some(sl), Some(sm), Some(sh), Some(su), Some(clk)) =
            (addr("CLBCON"), addr("CLBSWINL"), addr("CLBSWINM"), addr("CLBSWINH"), addr("CLBSWINU"), addr("CLBCLK"))
            && [con, sl, sm, sh, su, clk].iter().all(|&a| a < MEM)
        {
            let swout = addr("CLBSWOUTH").zip(addr("CLBSWOUTL")).map(|(h, l)| [h, l]);
            let family = if swout.is_some() { clb::Family::F132 } else { clb::Family::F131 };
            let dbg = addr("CLBDEBUG0");
            let ppscon: Vec<usize> = (1..=4).filter_map(|n| addr(&format!("CLBPPSCON{n}"))).collect();
            let md = dev.sfr.iter().find_map(|s| s.fields.iter().find(|f| f.name == "CLBMD").map(|f| (s.addr as usize, 1u8 << f.pos)));
            let irq = std::array::from_fn(|k| flag_of(&format!("CLB1IF{k}")));
            for a in [con, sl, sm, sh, su, clk].into_iter().chain(swout.into_iter().flatten()).chain(dbg).chain(ppscon.iter().copied()) {
                p.core[a] = true;
                p.clb_reg[a] = true;
            }
            p.clb_pins = [addr("CLBIN0PPS"), addr("CLBIN1PPS"), addr("CLBIN2PPS"), addr("CLBIN3PPS"), addr("CLBCLKPPS")];
            p.clb_code0 = if family == clb::Family::F132 { 0x36 } else { 0x24 };
            if family == clb::Family::F132 {
                for (i, q) in p.ports.iter().enumerate() {
                    for b in 0..8u8 {
                        if let Some(r) = addr(&format!("TRIS{}{b}PPS", q.letter as char)) {
                            p.clb_oe.push((i, b, r));
                            p.core[r] = true;
                        }
                    }
                }
            }
            p.clb_view.ppscon = ppscon.clone();
            p.clb = Some(ClbHw { clb: Clb::new(family, 0), con, swin: [su, sh, sm, sl], clk, swout, dbg, md, irq });
        }
        p.mclr = dev
            .sfr
            .iter()
            .filter(|s| s.width == 8 && s.mclr.len() == 8 && (s.addr as usize) < MEM)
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
            .filter(|&(a, set, clr)| set | clr != 0 && a != 3)
            .collect();
        for a in p.oscillator.addresses() { p.core[a] = true; }
        if let Some(a) = p.a_cpudoze { p.core[a] = true; } // modelled: IDLEN is read by SLEEP
        p.reset_clock();
        let family = dev.device.name.replacen("PIC16LF", "PIC16F", 1);
        let txcode = if family.starts_with("PIC16F183") { 0x14 }
            else if family.starts_with("PIC16F152") { 0x05 }
            else if family.starts_with("PIC16F153") { 0x0F } // TX1/CK1 0Fh, DT1 10h, TX2/CK2 11h, DT2 12h (DS40001866E Table 15-5 p.241)
            else if family.starts_with("PIC16F180") { 0x0E }
            else if family.starts_with("PIC16F171") || family.starts_with("PIC16F131") || family.starts_with("PIC16F132") { 0x13 }
            else { 0 };
        for u in &p.uarts {
            // RXxPPS, RXPPS on the PIC16F183xx, RXxDTPPS on the PIC16F153xx (DS40001897C Table 15-2)
            let rx = addr(&format!("RX{}PPS", u.num)).or_else(|| addr(&format!("RX{}DTPPS", u.num))).or_else(|| (u.num == 1).then(|| addr("RXPPS")).flatten());
            p.uart_pins.push((rx, if txcode == 0 { 0 } else { txcode + if family.starts_with("PIC16F153") { 2 } else { 3 } * (u.num - 1) }));
        }
        p.pin_history = (0..p.ports.len()).map(|i| VecDeque::from([(0, p.pin_state(i, 0))])).collect();
        Ok(p)
    }

    /// Put a hex image into program memory (and the auxiliary regions), then decode the configuration words.
    pub fn load(&mut self, img: &crate::hex::Image) {
        for (&a, &b) in &img.bytes {
            if (a as usize) < self.prog.len() {
                self.prog[a as usize] = b;
            } else {
                self.aux.insert(a, b);
            }
        }
        self.cfg = Config::decode_words(&self.cfg_regs, &self.aux);
        self.wdt_reset_regs();
        self.reset_clock();
        if let (Some(n), Some(b)) = (self.nvm.as_mut(), self.ee_base) {
            for (i, v) in n.eeprom.iter_mut().enumerate() {
                *v = self.aux.get(&(b + 2 * i as u32)).copied().unwrap_or(0xFF);
            }
        }
    }

    fn reset_clock(&mut self) {
        self.oscillator.cancel(); // a reset or a new program abandons a clock switch
        self.oscillator.reset(&mut self.mem, &self.cfg);
        self.update_clock();
    }

    /// Time and frequencies a clock switch needs (`[A157]`); an external oscillator's frequency is the override, else the family maximum.
    fn osc_timing(&self) -> crate::oscillator::Timing {
        let b = &self.board;
        crate::oscillator::Timing { now: self.cycles, cur_mhz: b.effective_fosc_mhz(), ext_mhz: if b.fosc_mhz > 0.0 { b.fosc_mhz } else { FOSC_DEFAULT_MHZ } }
    }

    /// CSWIF rises with NOSCR (DS40002343F 11.2.3 p.93; DS40001839E 7.3.1 p.85).
    fn osc_event(&mut self, ev: crate::oscillator::SwitchEvent) {
        if ev.ready && let Some(f) = self.cswif {
            self.raise_flag(f);
            self.due = 0;
        }
    }

    /// Advance a pending clock switch; Fosc is stopped in Sleep, so the switch waits (DS40002343F 11.2.5 p.93).
    fn osc_poll(&mut self) {
        if self.fosc_off() {
            return;
        }
        let now = self.cycles;
        let ev = self.oscillator.poll(&mut self.mem, now);
        if ev.ready || ev.done {
            self.catch_up();
            self.osc_event(ev);
            self.due = 0;
            self.update_clock();
        }
    }

    fn update_clock(&mut self) {
        let f = self.oscillator.mhz(&self.mem, &self.cfg);
        self.notes.retain(|n| !n.starts_with("Fosc:"));
        self.board.firmware_fosc_mhz = f.unwrap_or(FOSC_DEFAULT_MHZ);
        if f.is_none() && self.board.fosc_mhz == 0.0 {
            self.notes.insert("Fosc: external or reserved oscillator selection; without an explicit override timing uses the family maximum".into());
        }
        self.board.clock_changed(self.cycles);
        self.wdt_fosc();
    }

    // ----- registers -------------------------------------------------------------------------------------------

    #[inline]
    fn w(&self) -> u8 {
        self.mem[self.a_wreg]
    }

    #[inline]
    fn set_w(&mut self, v: u8) {
        self.mem[self.a_wreg] = v;
    }

    /// Set the STATUS flags in `mask` to the matching bits of `v`.
    #[inline]
    fn flags(&mut self, mask: u8, v: u8) {
        self.mem[self.a_status] = self.mem[self.a_status] & !mask | v & mask;
    }

    #[inline]
    fn carry(&self) -> u8 {
        self.mem[self.a_status] & C
    }

    fn fsr(&self, n: usize) -> u16 {
        u16::from(self.mem[self.a_fsr[n] + 1]) << 8 | u16::from(self.mem[self.a_fsr[n]])
    }

    fn set_fsr(&mut self, n: usize, v: u16) {
        self.mem[self.a_fsr[n]] = v as u8;
        self.mem[self.a_fsr[n] + 1] = (v >> 8) as u8 & self.implemented[self.a_fsr[n] + 1];
    }

    // ----- data memory -----------------------------------------------------------------------------------------

    /// The data address behind a banked address: the core registers (offset 00h-0Bh) and the common RAM (70h-7Fh)
    /// are the same bytes in every bank (DS40002343F 9.2).
    #[inline]
    fn phys(a: u32) -> usize {
        let a = (a & 0x1FFF) as usize;
        let o = a & 0x7F;
        if o < 0x0C || o >= 0x70 { o } else { a }
    }

    /// Where an FSR value points: banked memory, linear memory (the 80-byte GPR blocks of banks 0-50 laid end to end)
    /// or program flash (DS40002343F 9.6 pp.55-57). On the PIC16F183xx (Fig. 4-8 p.60, 4.5.2-4.5.3 p.62): banked
    /// 0000h-0FFFh, 1000h-1FFFh reserved, linear 2000h-29AFh (banks 0-30), EEPROM 7000h-70FFh; reserved space reads 0.
    fn target_of(&self, p: u16) -> Tgt {
        let p = u32::from(p);
        let banked_end = if self.bsr5 { 0x1000 } else { 0x2000 };
        if p & 0x8000 != 0 {
            Tgt::Flash(p & 0x7FFF)
        } else if p < banked_end {
            let a = Pic16::phys(p);
            if a < 2 { Tgt::Null } else { Tgt::Mem(a) }
        } else if (0x2000..self.lin_end).contains(&p) {
            Tgt::Mem(linear_to_data(p - 0x2000))
        } else if self.nvm.as_ref().is_some_and(|n| !n.eeprom.is_empty()) && p >> 8 == 0x70 {
            Tgt::Eeprom(p as u8)
        } else {
            Tgt::Null
        }
    }

    /// An EEPROM byte: the hex image's, or what the program wrote (erased = FFh).
    fn ee_byte(&self, n: u8) -> u8 {
        self.nvm.as_ref().map_or(0xFF, |x| x.eeprom[usize::from(n)])
    }

    /// The operand of a file-register instruction: direct through BSR, or through FSRn for INDFn.
    fn file(&mut self, f: u32) -> Tgt {
        let a = Pic16::phys(u32::from(self.mem[self.a_bsr] & 0x3F) << 7 | f);
        if a < 2 { self.target_of(self.fsr(a)) } else { Tgt::Mem(a) }
    }

    fn flash_word(&self, w: u32) -> u8 {
        let a = 2 * (w % self.words) as usize;
        self.prog[a]
    }

    fn rd(&mut self, t: Tgt) -> u8 {
        match t {
            Tgt::Null => 0,
            Tgt::Flash(w) => {
                self.flash_cycle = true;
                self.flash_word(w)
            }
            Tgt::Eeprom(n) => {
                self.flash_cycle = true; // "one additional instruction cycle" (DS40001839E 4.5.3 p.62)
                self.ee_byte(n)
            }
            Tgt::Mem(a) => {
                self.note(a);
                if self.model_reg(a) {
                    self.catch_up();
                    if !self.flag_reg[a] && self.port_reg[a].is_none() {
                        self.due = 0; // a read may have a side effect (a FIFO pop, an armed watchdog, the TMRxH buffer)
                    }
                }
                if self.tmr_reg[a] {
                    return self.read_tmr(a);
                }
                if self.flag_reg[a] {
                    self.sync_flag_timers();
                }
                if self.adc_reg[a] {
                    self.sync_adc();
                }
                if let Some((i, cwg::CON1)) = self.cwg_reg[a] {
                    // IN is the level of the data input, whatever EN is (DS40002343F 26.14.2)
                    self.sync_timers();
                    return self.cwg_con1(usize::from(i));
                }
                if self.nvm_reg[a].is_some() {
                    self.sync_nvm();
                }
                if self.clb_reg[a] {
                    self.sync_clb();
                }
                if self.pwm_reg[a].is_some() { self.sync_timers(); }
                if let Some((i, true)) = self.port_reg[a] {
                    let v = self.port_levels(usize::from(i));
                    self.mem[a] = v;
                    return v;
                }
                if let Some((i, sub)) = self.mssp_reg[a] {
                    self.sync_mssps();
                    if sub == mssp::BUF {
                        return self.mssps[usize::from(i)].read_buf(&mut self.mem);
                    }
                }
                if let Some((i, sub)) = self.uart_reg[a] {
                    self.sync_uarts();
                    if sub == uart::RCREG {
                        let before = self.flags_of(i);
                        let v = self.uarts[usize::from(i)].read_rc(&mut self.mem);
                        self.flags_after(i, before);
                        return v;
                    }
                }
                if self.wdt_reg[a] {
                    let w = self.wdt.as_ref().unwrap();
                    return if a == w.con0 {
                        self.wdt.as_mut().unwrap().armed = true; // a read of WDTCON0 arms the WWDT in every mode (`[A90]`)
                        self.mem[a]
                    } else if a == w.con1 {
                        self.mem[a]
                    } else {
                        self.wdt_value(if a == w.psl { wdt::PSL } else if a == w.psh { wdt::PSH } else { wdt::TMR })
                    };
                }
                if a == 2 {
                    self.pc as u8
                } else if a == self.a_tos || a == self.a_tos + 1 {
                    self.tos_byte(a - self.a_tos)
                } else {
                    self.mem[a]
                }
            }
        }
    }

    /// Write `v`; `alu` is true when the instruction also sets Z, DC and C, which then disables those three bits
    /// of STATUS (DS40002343F 9.3 p.50). TO and PD cannot be written.
    fn wr(&mut self, t: Tgt, v: u8, alu: bool) {
        match t {
            Tgt::Null => {}
            Tgt::Flash(_) => self.flash_cycle = true, // the write is ignored but the access still takes the cycle
            Tgt::Eeprom(_) => {
                // ignored; only reads are said to take the extra cycle (4.5.3 p.62) `[A110]`
                self.notes.insert("a write through an FSR to the EEPROM (7000h-70FFh) is ignored".into());
            }
            Tgt::Mem(a) => {
                self.note(a);
                if !self.is_sfr[a] {
                    self.mem[a] = v & self.implemented[a] | self.ones[a];
                    return; // RAM: none of the registers below
                }
                if self.model_reg(a) {
                    // the models see the old value up to now and the new one from the next sync
                    self.catch_up();
                    self.due = 0;
                }
                if self.oscillator.contains(a) {
                    let t = self.osc_timing();
                    let ev = self.oscillator.write_at(&mut self.mem, a, v & self.implemented[a], &self.cfg, Some(t));
                    self.osc_event(ev);
                    self.update_clock();
                    return;
                }
                if a == 2 {
                    self.mem[2] = v;
                    self.pc = (u32::from(self.mem[self.a_pclath] & 0x7F) << 8 | u32::from(v)) % self.words;
                    self.extra += 1;
                } else if a == self.a_status {
                    if !alu {
                        self.flags(C | DC | Z, v);
                    }
                } else if a == self.a_tos || a == self.a_tos + 1 {
                    let sp = self.mem[self.a_stkptr] & 0x1F;
                    if sp != EMPTY {
                        let i = usize::from(sp & 15);
                        let s = 8 * (a - self.a_tos);
                        self.stack[i] = (self.stack[i] & !(0xFF << s) | u16::from(v) << s) & 0x7FFF;
                    }
                } else if let Some((i, _)) = self.port_reg[a] {
                    // a write to PORTx is a write to LATx (DS40002343F 16.2 p.179, 16.14.1 p.184)
                    let p = &self.ports[usize::from(i)];
                    let v = v & self.implemented[p.lat]; // RA3 has no latch bit where it is input only
                    (self.mem[p.lat], self.mem[p.port]) = (v, v & self.implemented[p.port]);
                } else if self.wdt_reg[a] {
                    self.wdt_write(a, v);
                } else if self.pps_lock == Some(a) {
                    self.write_ppslock(v);
                } else if self.pps_reg[a] {
                    self.write_pps(a, v);
                } else if self.tmr_reg[a] {
                    self.write_tmr(a, v & self.implemented[a]);
                } else if let Some((i, sub)) = self.pwm_reg[a] {
                    self.sync_timers();
                    let v = v & self.implemented[a];
                    if usize::from(i) < self.pwms.len() {
                        self.mem[a] = if sub == 0 { v & !0x20 | self.mem[a] & 0x20 } else { v };
                        self.pwms[usize::from(i)].update(&mut self.mem);
                    } else {
                        let k = usize::from(i) - self.pwms.len();
                        let flags = self.pwmqs[k].flags();
                        let before = flags.map(|f| self.mem[f.addr] & f.mask != 0);
                        self.pwmqs[k].write16(sub, v, self.cycles, &mut self.mem);
                        self.pwm_flags_after(flags, before);
                    }
                } else if let Some(ci) = self.ccp_con[a] {
                    self.write_ccp_con(usize::from(ci), a, v);
                } else if self.a_fvr == Some(a) {
                    // RDY is read only and follows EN at once; the data sheets give no start-up time (17146: 37.2 p.569)
                    let v = v & self.implemented[a];
                    if v & 0x80 != 0 && !self.fvr_always {
                        self.notes.insert("FVR start-up time is not modelled; FVRRDY is set at once".into());
                    }
                    self.mem[a] = v & !0x40 | if self.fvr_always { 0x40 } else { (v >> 1) & 0x40 };
                    self.cmp_refresh();
                } else if let Some((i, sub)) = self.cmp_reg[a] {
                    self.sync_cmps();
                    let v = v & self.implemented[a];
                    let c = &self.cmps[usize::from(i)];
                    self.mem[a] = match sub {
                        0 => v & 0x97 | self.mem[a] & 0x40, // EN, POL, SP, HYS, SYNC; OUT is read only
                        1 => v & 0x03,
                        _ => v & 7,
                    };
                    if sub == 0 && v & 1 != 0 {
                        self.notes.insert(format!("C{} SYNC (output latched on the Timer1 clock) is not modelled; the output is asynchronous", c.n));
                    }
                    self.cmp_update(usize::from(i), self.cycles);
                    self.publish_pins();
                } else if let Some((i, sub)) = self.clc_reg[a] {
                    self.clc_write(i, sub, a, v & self.implemented[a]);
                } else if let Some((i, sub)) = self.cwg_reg[a] {
                    self.cwg_write(usize::from(i), sub, a, v & self.implemented[a]);
                } else if Some(a) == self.a_cmout {
                    // read only: the mirror of the OUT bits
                } else if self.adc.as_ref().is_some_and(|x| x.con == a) {
                    self.sync_adc();
                    let (now, v) = (self.cycles, v & self.implemented[a]);
                    if let Some(x) = self.adc.as_mut() {
                        x.write_con(&mut self.mem, v, now, &mut self.notes);
                    }
                } else if self.adc.as_ref().and_then(Adc::comp_regs).is_some_and(|(con2, stat)| a == con2 || a == stat) {
                    self.sync_adc();
                    let v = v & self.implemented[a];
                    if let Some(x) = self.adc.as_mut() {
                        x.write_comp(&mut self.mem, a, v);
                    }
                } else if self.clb_reg[a] {
                    self.clb_write(a, v);
                } else if let Some(k) = self.nvm_reg[a] {
                    self.sync_nvm();
                    let (now, v) = (self.cycles, v & self.implemented[a]);
                    let wrtd = self.cfg.get("WRTD") == Some(0);
                    let wp = crate::periph::nvm16::WriteProt::of(&self.cfg, self.f153, self.prog.len() / 2);
                    let f = self.board.effective_fosc_mhz();
                    if let Some(n) = self.nvm.as_mut() {
                        n.fosc_mhz = f;
                        self.extra += n.write(k, v, now, &mut self.mem, &mut self.prog, wrtd, wp, &mut self.notes);
                    }
                    self.sync_nvm();
                } else if let Some((i, sub)) = self.mssp_reg[a] {
                    self.sync_mssps();
                    let (now, v) = (self.cycles, v & self.implemented[a]);
                    let fl = self.mssps[usize::from(i)].sspif();
                    let before = self.mem[fl.0] & fl.1 != 0;
                    self.mssps[usize::from(i)].write(sub, v, now, &mut self.mem, &mut self.notes);
                    self.mssp_flag_after(fl, before);
                } else if let Some((i, sub)) = self.uart_reg[a] {
                    self.sync_uarts();
                    let before = self.flags_of(i);
                    let (now, v) = (self.cycles, v & self.implemented[a]);
                    self.uarts[usize::from(i)].write(sub, v, now, &mut self.mem, &mut self.tx);
                    self.flags_after(i, before);
                } else {
                    if self.ccp_data[a] {
                        self.sync_timers(); // a match or a capture of the writing cycle sees the old CCPRx
                    }
                    if self.flag_reg[a] {
                        // a flag Timer1 or the older Timer2 sets in this cycle is set before the write, so a write that
                        // clears it wins, also for CLRF and MOVWF; Timer0's and the newer Timer2's come after it (`[A110]`)
                        self.sync_flag_timers();
                    }
                    self.mem[a] = v & self.implemented[a] | self.ones[a];
                    if self.flag_reg[a] {
                        // TXIF and RCIF follow the EUSART's state and cannot be cleared by software (DS40002343F 32.1.1.4
                        // p.456): they are back at once, not as a new request
                        for u in &self.uarts {
                            if u.flag.addr == a || u.rcflag.addr == a {
                                u.bits(&mut self.mem);
                            }
                        }
                    }
                    if self.flag_reg[a] && self.irq_new && self.irq_new_by.iter().all(|&(r, b)| self.mem[r] & b == 0) {
                        self.irq_new = false;
                    }
                }
            }
        }
        if let Tgt::Mem(a) = t
            && self.cmps.iter().any(|c| c.md.is_some_and(|(x, _)| x == a))
        {
            self.cmp_refresh(); // CMxMD switches the comparator off or on
        }
        if let Tgt::Mem(a) = t {
            if self.pps_reg[a] || self.port_reg[a].is_some() || self.uart_reg[a].is_some()
                || self.ports.iter().any(|p| a == p.tris || p.ansel == Some(a) || p.wpu == Some(a) || p.odcon == Some(a)) {
                self.publish_pins();
            }
        }
    }

    // ----- ports and PPS ---------------------------------------------------------------------------------------

    /// Electrical output source, direction, pull-up and analog input-buffer state.
    fn pin_state(&self, i: usize, t: u64) -> PinState {
        let p = &self.ports[i];
        let tris = self.tris_of(i);
        let m = self.mclr_pin.filter(|&(k, _)| k == i).map_or(0, |(_, m)| m);
        let mut high = self.mem[p.lat];
        let mut uart = [0; 2];
        let (mut inverted, mut hiz, mut periph) = (0, 0, 0);
        for &(reg, pi, bit) in &self.pps_out {
            if pi != i { continue; }
            let code = self.mem[reg] & self.implemented[reg];
            if code == 0 { continue; } // LATxy: no peripheral has output code 0
            if let Some((k, _)) = self.uart_pins.iter().enumerate().find(|(_, p)| p.1 != 0 && p.1 == code) {
                if self.uarts[k].tx_level(&self.mem, t).is_some() {
                    uart[k] |= 1 << bit;
                    if self.mem[self.uarts[k].baud] & 0x10 != 0 { inverted |= 1 << bit; }
                }
            }
            let level = self.ccps.iter().find(|c| code != 0 && c.code == code).map(|c| c.out)
                .or_else(|| self.pwms.iter().find(|p| p.code == code).map(|p| p.output(&self.mem)))
                .or_else(|| self.pwmqs.iter().find_map(|p| p.output(code)))
                .or_else(|| self.cmps.iter().find(|c| code != 0 && c.sig == code).map(|c| c.out))
                .or_else(|| self.clcs.iter().find(|c| c.sig == code).map(|c| c.out))
                .or_else(|| self.cwgs.iter().find(|c| code.wrapping_sub(c.code) < 4).map(|c| {
                    let y = code - c.code;
                    hiz |= (c.c.hiz >> y & 1) << bit;
                    c.out[usize::from(y)]
                }))
                .or_else(|| self.clb_pin_level(code))
                .or_else(|| self.uart_pins.iter().enumerate().find(|(_, p)| p.1 != 0 && p.1 == code)
                    .and_then(|(k, _)| self.uarts[k].tx_level(&self.mem, t).map(|_| true)));
            if let Some(level) = level {
                high = high & !(1 << bit) | u8::from(level) << bit;
                periph |= 1 << bit;
            }
        }
        let od = p.odcon.map_or(0, |a| self.mem[a]);
        let output = (!tris | uart.iter().copied().fold(0, |a, b| a | b)) & !hiz & self.implemented[p.tris] & self.implemented[p.port];
        PinState {
            output, high, od, uart, inverted, periph,
            // WPU is disabled for an output, including an open-drain output released high.
            weak: p.wpu.map_or(0, |a| self.mem[a]) & !output | self.pullup.get(i).copied().unwrap_or(0),
            analog: p.ansel.map_or(0, |a| self.mem[a]) & !m,
        }
    }

    fn resolve_pins(&self, i: usize, t: u64, s: PinState, source_at: u64) -> u8 {
        self.physical(i, t, s, source_at) & !s.analog
    }

    /// The levels on the pins themselves, whatever ANSELx says about the input buffers.
    fn physical(&self, i: usize, t: u64, s: PinState, source_at: u64) -> u8 {
        let p = &self.ports[i];
        let driven = self.drive.mask(i, t);
        let ext = self.drive.level(i, t);
        let m = self.mclr_pin.filter(|&(k, _)| k == i && self.cfg.get("MCLRE") == Some(1)).map_or(0, |(_, m)| m);
        let input = ext | s.weak & !driven | m;
        let (output, high) = self.electrical_output(s, source_at);
        (high & output | input & !output)
            & !self.forced.get(i).copied().unwrap_or(0) & self.implemented[p.port]
    }

    fn electrical_output(&self, s: PinState, t: u64) -> (u8, u8) {
        let mut high = s.high;
        for (k, &mask) in s.uart.iter().enumerate() {
            if mask != 0 {
                high = high & !mask | if self.uarts[k].tx_signal(t) { mask } else { 0 };
            }
        }
        high ^= s.inverted;
        (s.output & !(s.od & high), high)
    }

    fn port_levels(&self, i: usize) -> u8 {
        self.resolve_pins(i, self.cycles, self.pin_state(i, self.cycles), self.cycles)
    }

    /// Historical internal state combined with the external stimulus at exactly `t`.
    fn port_levels_at(&self, i: usize, t: u64) -> u8 {
        let s = self.pin_history.get(i).and_then(|h| h.iter().rev().find(|e| e.0 <= t)).map(|e| e.1)
            .unwrap_or_else(|| self.pin_state(i, t));
        // Analytical UART edges use the same following-clock propagation as sampled GPIO/CCP/CLB states.
        self.resolve_pins(i, t, s, t.saturating_sub(1))
    }

    fn publish_pins(&mut self) {
        let at = self.cycles + 1;
        for i in 0..self.ports.len() {
            let s = self.pin_state(i, self.cycles);
            let last = self.pin_history[i].back().map(|e| e.1);
            if last == Some(s) && self.pin_history[i].len() <= 2 {
                continue; // most looks: nothing has changed and nothing is old enough to drop
            }
            if let Some(old) = last.filter(|&old| old != s && (old.periph | s.periph) != 0) {
                // A pin a peripheral drives, or has just been given or taken away: the change is the peripheral's. Both looks
                // take the serial line as `log_tx_edges` left it; its next edge is logged there.
                let mask = old.periph & old.output | s.periph & s.output;
                let line = self.cycles.saturating_sub(1);
                let was = self.physical(i, self.cycles, old, line);
                let is = self.physical(i, self.cycles, s, line);
                self.log_pins(i, self.cycles, (was ^ is) & mask, is);
            }
            let h = &mut self.pin_history[i];
            if h.back().is_none_or(|e| e.1 != s) {
                if h.back().is_some_and(|e| e.0 == at) { h.pop_back(); }
                h.push_back((at, s));
            }
            // All edge consumers are synchronized at each instruction boundary. Keep the preceding
            // state as well as changes of the current and following clocks for two-cycle instructions.
            // Interrupt-on-change looks only at the end of the instruction, which Doze can make long.
            while h.len() > 2 && h[1].0 < self.cycles.saturating_sub(4).min(self.ioc_at) { h.pop_front(); }
        }
    }

    fn log_pins(&mut self, i: usize, at: u64, changed: u8, level: u8) {
        for bit in (0..8u8).filter(|b| changed >> b & 1 != 0) {
            self.pin_log.push((4 * at, self.ports[i].letter, bit, level >> bit & 1 != 0));
        }
    }

    /// Logs the edges of the EUSART transmitters on their pins up to the cycle before this one: a character written in this
    /// cycle starts in it, after the look that belongs to it.
    fn log_tx_edges(&mut self) {
        let (from, to) = (self.tx_edges, self.cycles.saturating_sub(1));
        if to <= from {
            return;
        }
        self.tx_edges = to;
        for k in 0..self.uarts.len().min(2) {
            if self.uarts[k].tx_quiet(from) {
                continue;
            }
            let times: Vec<u64> = self.uarts[k].tx_times(from, to).collect();
            for t in times {
                if self.uarts[k].tx_signal(t) == self.uarts[k].tx_signal(t - 1) {
                    continue;
                }
                for i in 0..self.ports.len() {
                    let s = self.pin_state(i, t);
                    self.log_pins(i, t, s.uart[k] & s.output, self.physical(i, t, s, t));
                }
            }
        }
    }

    /// Whether `pin_times` has any cycle in it, without building the list: most instructions change no pin.
    fn pins_moved(&self, from: u64, to: u64) -> bool {
        // a port's history is in order of time, so only its newest entries need a look
        self.pin_history.iter().any(|h| h.iter().rev().take_while(|e| e.0 > from).any(|e| e.0 <= to))
            || !self.drive.is_empty() && self.drive.next_after(from).is_some_and(|t| t <= to)
            || self.uarts.iter().any(|u| u.tx_times(from.saturating_sub(1), to.saturating_sub(1)).next().is_some())
    }

    fn pin_times(&self, from: u64, to: u64) -> Vec<u64> {
        let mut times: Vec<_> = self.drive.times(from, to).collect();
        times.extend(self.uarts.iter().flat_map(|u| u.tx_times(from.saturating_sub(1), to.saturating_sub(1))).map(|t| t + 1));
        times.extend(self.pin_history.iter().flat_map(|h| h.iter().map(|e| e.0)).filter(|&t| from < t && t <= to));
        times.sort_unstable();
        times.dedup();
        times
    }

    /// What the CLB drives on a pin whose RxyPPS holds `code`: CLBPPSOUT0-7 or CLBDEBUG0 (DB0); `None` for any other code.
    fn clb_pin_level(&self, code: u8) -> Option<bool> {
        if self.clb_code0 == 0 {
            return None;
        }
        let v = &self.clb_view;
        if code >= self.clb_code0 && code < self.clb_code0 + 8 {
            let n = usize::from(code - self.clb_code0);
            return Some(v.out >> (4 * n + usize::from(v.outsel[n] % 4)) & 1 != 0);
        }
        v.dbg.filter(|_| code == 0x3E).map(|d| v.out >> (d % 32) & 1 != 0)
    }

    /// The output enable the CLB gives a pin (`Some`) instead of its TRISx bit: TRISxyPPS on the PIC16F132xx (Register 18.9.3
    /// p.213), OESELn of CLBPPSCONn on the PIC16F131xx (DS40002519D 29.5.1 p.326), `[A137]`.
    fn clb_oe_of(&self, i: usize, bit: u8) -> Option<bool> {
        let v = &self.clb_view;
        if let Some(&(_, _, r)) = self.clb_oe.iter().find(|o| o.0 == i && o.1 == bit) {
            return match self.mem[r] & 15 {
                s @ 1..=8 => Some(v.out >> (4 * (s - 1) + 3) & 1 != 0),
                _ => None,
            };
        }
        if v.ppscon.is_empty() {
            return None;
        }
        let reg = self.pps_out.iter().find(|o| o.1 == i && o.2 == bit)?.0;
        let n = self.mem[reg].checked_sub(self.clb_code0).filter(|&n| n < 8)?;
        let sel = self.mem[*v.ppscon.get(usize::from(n / 2))?] >> (4 * (n % 2)) & 15;
        (sel >= 8).then(|| v.out >> (4 * (sel - 8) + 3) & 1 != 0)
    }

    /// TRISx of port `i` as the pins see it: a pin without a TRISx bit and the MCLR pin are always inputs.
    fn tris_of(&self, i: usize) -> u8 {
        let p = &self.ports[i];
        let m = self.mclr_pin.filter(|&(k, _)| k == i).map_or(0, |(_, m)| m);
        let t = self.mem[p.tris] | self.implemented[p.port] & !self.implemented[p.tris] | m;
        // only a pin whose output enable the CLB took over (TRISxyPPS or OESELn written) needs the search
        let any = self.clb_oe.iter().any(|o| self.mem[o.2] & 15 != 0) || self.clb_view.ppscon.iter().any(|&r| self.mem[r] != 0);
        if !any {
            return t;
        }
        (0..8u8).fold(t, |t, b| match self.clb_oe_of(i, b) {
            Some(oe) => t & !(1 << b) | u8::from(!oe) << b,
            None => t,
        })
    }

    /// Every pin of the part, for a pin chooser.
    pub fn pins(&self) -> Vec<Pin> {
        self.ports.iter().flat_map(|q| (0..8u8).filter(move |b| self.implemented[q.port] >> b & 1 != 0).map(move |b| (q.letter, b))).collect()
    }

    /// Direction, level and analog selection of every pin at the current cycle, without side effects.
    pub fn pin_overview(&self) -> Vec<PinInfo> {
        let mut out = Vec::new();
        for (i, q) in self.ports.iter().enumerate() {
            let s = self.pin_state(i, self.cycles);
            let level = self.resolve_pins(i, self.cycles, s, self.cycles);
            let driven = self.electrical_output(s, self.cycles).0;
            for b in (0..8u8).filter(|b| self.implemented[q.port] >> b & 1 != 0) {
                out.push(PinInfo { pin: (q.letter, b), output: driven >> b & 1 != 0, high: level >> b & 1 != 0, analog: s.analog >> b & 1 != 0 });
            }
        }
        out
    }

    /// Replace the parts on the board (their states start at power-on); an OLED on a hardware I2C bus is registered on
    /// that MSSP as a client.
    pub fn set_board(&mut self, b: Board) {
        let f = if b.fosc_mhz > 0.0 { b.fosc_mhz } else { self.board.fosc_mhz };
        self.board = Board { fosc_mhz: f, firmware_fosc_mhz: self.board.firmware_fosc_mhz, clock_segments: self.board.clock_segments.clone(), ..b.fresh() };
        self.board_wiring();
    }

    /// Call after the pins or addresses in `board` were edited.
    pub fn board_wiring(&mut self) {
        for s in &mut self.mssps {
            s.i2c.retain(|c| c.tag == 0);
        }
        self.pullup = vec![0; self.ports.len()];
        self.forced = vec![0; self.ports.len()];
        for (k, o) in self.board.oleds.iter().enumerate() {
            match o.bus {
                Bus::I2c(n) => {
                    let c = crate::periph::I2cClient { address: o.address, fill: 0xFF, tag: k as u8 + 1, ..Default::default() }; // a read finds SDA undriven: 0xFF
                    if let Some(s) = self.mssps.iter_mut().find(|s| s.num == n) {
                        s.i2c.push(c);
                    }
                }
                Bus::Gpio => {
                    for p in [o.scl, o.sda] {
                        if let Some(i) = self.ports.iter().position(|q| q.letter == p.0) {
                            self.pullup[i] |= 1 << p.1;
                        }
                    }
                }
            }
        }
        self.board.set_log_pos(self.i2c_log.total());
    }

    /// Is the OLED `o` on MSSP `num` wired as the code expects: the input selections name its pins and its pins' output
    /// selections are SCL1 and SDA1? The reason when not.
    /// The register values `hw_wiring` reads for the OLED `o` on MSSP `num` (0 where it reads none).
    fn hw_key(&self, o: &crate::periph::Oled, num: u8) -> [u8; 4] {
        let Some(&(_, scl_in, sda_in, _)) = self.i2c_pps.iter().find(|p| p.0 == num) else { return [0; 4] };
        let out = |pin: Pin| self.pps_out.iter().find(|&&(_, pi, bit)| self.ports[pi].letter == pin.0 && bit == pin.1).map_or(0, |&(reg, ..)| self.mem[reg]);
        [self.mem[scl_in], self.mem[sda_in], out(o.scl), out(o.sda)]
    }

    fn hw_wiring(&self, o: &crate::periph::Oled, num: u8) -> Result<(), String> {
        let Some(&(_, scl_in, sda_in, codes)) = self.i2c_pps.iter().find(|p| p.0 == num) else {
            return Err(format!("the part has no I2C host {num}"));
        };
        let Some((scl_code, sda_code)) = codes else {
            return Err("the simulator does not know this family's RxyPPS output codes for the MSSP".into());
        };
        for (name, inreg, code, pin) in [("SCL", scl_in, scl_code, o.scl), ("SDA", sda_in, sda_code, o.sda)] {
            let v = self.mem[inreg];
            let sel: Pin = (b'A' + (v >> 3 & 7), v & 7);
            if sel != pin {
                return Err(format!("SSP{num}{}PPS selects {} but the OLED {name} is on {}", if name == "SCL" { "CLK" } else { "DAT" }, pin_name(sel), pin_name(pin)));
            }
            let out = self.pps_out.iter().find(|&&(_, pi, bit)| self.ports[pi].letter == pin.0 && bit == pin.1);
            match out {
                Some(&(reg, ..)) if self.mem[reg] & 0x3F == code => {}
                Some(&(reg, ..)) => return Err(format!("{}PPS is {:#04x}, the {name} output code is {code:#04x}", pin_name(pin), self.mem[reg] & 0x3F)),
                None => return Err(format!("{} has no output selection (RxyPPS)", pin_name(pin))),
            }
        }
        Ok(())
    }

    /// Update the parts after an instruction ended at the current cycle.
    fn board_poll(&mut self) {
        if self.board.is_empty() {
            return;
        }
        self.sync_mssps();
        let now = self.cycles;
        let mut b = std::mem::take(&mut self.board);
        let mut notes = BTreeSet::new();
        let held = b.poll_pins(&*self, now, &mut notes);
        for o in &mut b.oleds {
            if let Bus::I2c(n) = o.bus {
                let key = (n, o.scl, o.sda, self.hw_key(o, n));
                if o.wiring.is_none_or(|(k, _)| k != key) {
                    let w = self.hw_wiring(o, n);
                    o.wiring = Some((key, w.is_ok()));
                    o.status = w.err().unwrap_or_default();
                }
            }
        }
        if !b.oleds.is_empty() {
            self.forced.clear();
            self.forced.resize(self.ports.len(), 0);
            for pin in held {
                if let Some(i) = self.ports.iter().position(|q| q.letter == pin.0) {
                    self.forced[i] |= 1 << pin.1;
                }
            }
        }
        for s in &mut self.mssps {
            for c in s.i2c.iter_mut().filter(|c| c.tag != 0) {
                c.absent = !b.hw_wired(c.tag, s.num);
            }
        }
        b.feed_log(&self.i2c_log, &mut notes);
        self.notes.extend(notes);
        self.board = b;
    }

    /// The pin level an input selection register (PORT field at bits 5:3, PIN at 2:0; the PIC16F183xx has 5 bits and the
    /// same layout, DS40002343F Register 18-1, DS40001839E Register 13-1) selects. `None` when it names no pin of the part.
    pub fn pps_input(&self, reg: usize) -> Option<bool> {
        let v = self.mem[reg];
        let i = self.ports.iter().position(|p| p.letter == b'A' + (v >> 3 & 7))?;
        (self.implemented[self.ports[i].port] & (1 << (v & 7)) != 0)
            .then(|| self.port_levels(i) >> (v & 7) & 1 != 0)
    }

    fn pps_input_at(&self, reg: usize, t: u64) -> Option<bool> {
        let v = self.mem[reg];
        let i = self.ports.iter().position(|p| p.letter == b'A' + (v >> 3 & 7))?;
        (self.implemented[self.ports[i].port] & (1 << (v & 7)) != 0)
            .then(|| self.port_levels_at(i, t) >> (v & 7) & 1 != 0)
    }

    /// Interrupt-on-change and the INT pin `[A125]`: resolved pin changes since the last look (up to
    /// the current cycle, also while asleep) set the IOCxF bits whose edge is enabled, and INTF on the INTEDG edge of the
    /// INTPPS pin, whatever the enable bits say; IOCIF follows the IOCxF registers (read only).
    fn ioc_scan(&mut self) {
        let (from, now) = (self.ioc_at, self.cycles);
        self.ioc_at = now;
        if self.ioc.is_empty() && self.int_pin.is_none() {
            return;
        }
        let moved = self.pins_moved(from, now);
        if crate::periph::check_lazy() {
            assert_eq!(moved, !self.pin_times(from, now).is_empty(), "pin changes in cycles {from}..={now}");
        }
        if moved {
            // IOCIF is a data input of the CLC, and this scan comes after the instruction's sync, which saw the flags as they are
            // here (the stored IOCIF bit may be older: the program can have cleared IOCxF in this instruction)
            let any = |p: &Self| p.ioc.iter().any(|&(_, f, ..)| p.mem[f] != 0);
            let before = any(self);
            self.ioc_edges(from, now);
            if any(self) != before && self.clc_active() {
                self.catch_up();
                self.sync_logic();
                self.publish_pins();
                self.due = 0;
            }
        }
        // on every instruction: the program may have written the IOCxF bits
        if let Some((r, b)) = self.iocif {
            if self.ioc.iter().any(|&(_, f, ..)| self.mem[f] != 0) {
                self.raise_flag((r, b));
            } else {
                self.mem[r] &= !b;
            }
        }
    }

    /// The pin changes after cycle `from`, up to `now`, for `ioc_scan`.
    fn ioc_edges(&mut self, from: u64, now: u64) {
        // With MCLRE = 1 or LVP = 1 the MCLR pin has no port function and no IOC (Register 17.7.1 Important)
        let mclr_off = self.cfg.get("MCLRE") == Some(1) || self.cfg.get("LVP") == Some(1);
        for t in self.pin_times(from, now) {
            for k in 0..self.ioc.len() {
                let (pi, f, n, pp) = self.ioc[k];
                let off = self.mclr_pin.filter(|&(q, _)| q == pi && mclr_off).map_or(0, |(_, m)| m);
                let (old, new) = (self.port_levels_at(pi, t - 1), self.port_levels_at(pi, t));
                let hit = (old ^ new) & (new & self.mem[pp] | !new & self.mem[n]) & !off & self.implemented[f];
                if hit != 0 {
                    self.mem[f] |= hit;
                }
            }
            if let Some((pps, flag, ea, em)) = self.int_pin {
                if let (Some(old), Some(new)) = (self.pps_input_at(pps, t - 1), self.pps_input_at(pps, t)) {
                    if old != new && new == (self.mem[ea] & em != 0) {
                        self.raise_flag(flag);
                    }
                }
            }
        }
    }

    /// A write to PPSLOCK. 55h then AAh (consecutive writes to PPSLOCK) arm the next write, whose bit 0 sets or clears
    /// PPSLOCKED; any other write is ignored and starts over `[A121]`. With PPS1WAY set the bit cannot be cleared again
    /// (DS40002343F 18.5.1 p.204).
    fn write_ppslock(&mut self, v: u8) {
        let a = self.pps_lock.unwrap();
        self.pps_seq = match (self.pps_seq, v) {
            (0, 0x55) => 1,
            (1, 0xAA) => 2,
            (2, 0x55) => 1, // not a bit write: the sequence starts over
            (2, _) => {
                let one_way = self.cfg.get("PPS1WAY") == Some(1);
                if v & 1 != 0 || !(one_way && self.mem[a] & 1 != 0) {
                    self.mem[a] = v & 1;
                } else {
                    self.notes.insert("PPS1WAY is set: PPSLOCKED cannot be cleared again until a Reset; the write is ignored".into());
                }
                0
            }
            (_, 0x55) => 1,
            _ => 0,
        };
    }

    /// A write to a PPS selection register: ignored while PPSLOCKED is set (Register 18-3: "Writes to any PPS register are
    /// ignored"). Unsupported output sources keep the latch fallback and produce a note.
    fn write_pps(&mut self, a: usize, v: u8) {
        if self.pps_lock.is_some_and(|l| self.mem[l] & 1 != 0) {
            self.notes.insert("a write to a PPS selection register while PPSLOCKED is set is ignored".into());
            return;
        }
        let v = v & self.implemented[a];
        self.mem[a] = v;
        if v != 0 && self.pps_out.iter().any(|o| o.0 == a) && !self.ccps.iter().any(|c| c.code == v) && !self.pwms.iter().any(|p| p.code == v) && !self.pwmqs.iter().any(|p| p.output(v).is_some()) && !self.cmps.iter().any(|c| c.sig == v) && !self.clcs.iter().any(|c| c.sig == v) && self.cwg_pin(v).is_none() && self.clb_pin_level(v).is_none() && !self.uart_pins.iter().any(|p| p.1 != 0 && p.1 == v) {
            self.notes.insert("this RxyPPS output source is not modelled on PIC16 parts; the pin shows its latch".into());
        }
    }

    pub fn has_port(&self, letter: u8) -> bool {
        self.ports.iter().any(|p| p.letter == letter)
    }

    /// Attach a periodic input clock to a port.
    pub fn clock_feed(&mut self, clock: crate::drive::Clock) -> bool {
        let Some(i) = self.ports.iter().position(|p| p.letter == clock.pin.0) else { return false; };
        self.drive.clock(i, clock);
        self.due = 0;
        true
    }

    /// Stimulus: the pins `mask` of port `letter` are driven to `val` from cycle `at` on.
    pub fn pin_feed(&mut self, letter: u8, at: u64, mask: u8, val: u8) -> bool {
        match self.ports.iter().position(|p| p.letter == letter) {
            Some(i) => {
                self.drive.push(at, i, mask, val);
                true
            }
            None => false,
        }
    }

    /// Bring Timer0 to the current cycle: the clock ticks of cycles `last+1 ..= cycles`.
    fn sync_t0(&mut self) {
        let now = self.cycles;
        let Some(t0) = self.t0.as_ref() else { return };
        let (last, cki) = (t0.last, t0.cki);
        let (c0, c1) = (self.mem[t0.c0], self.mem[t0.c1]);
        let dt = now.saturating_sub(last);
        self.t0.as_mut().unwrap().last = now;
        if c0 & 0x80 == 0 || dt == 0 {
            return;
        }
        // the clock ticks of cycles last+1 ..= now: Fosc/4 cycles, or the edges of the T0CKIPPS pin that the stimulus makes (CS = 000
        // counts rising edges, 001 the pin inverted: falling ones; the synchroniser of ASYNC = 0 adds no delay `[A127]`)
        let ticks = match c1 >> 5 {
            2 => dt,
            cs @ (0 | 1) => match cki {
                Some(r) => self.pin_edges(r, last, now, cs == 0),
                None => 0,
            },
            cs => {
                self.notes.insert(format!("Timer0 clock source CS={cs} is not modelled (Fosc/4 and the T0CKIPPS pin are); it does not count"));
                return;
            }
        };
        let t = self.t0.as_mut().unwrap();
        let sh = u32::from(c1 & 15);
        let mut raised = false;
        let total = t.pre + ticks;
        t.pre = total & ((1u64 << sh) - 1);
        for _ in 0..total >> sh {
            let wrap = if c0 & 0x10 != 0 {
                t.cnt = t.cnt.wrapping_add(1);
                t.cnt == 0
            } else if t.cnt as u8 == self.mem[t.h] {
                t.cnt = 0;
                true
            } else {
                // 8-bit mode counts in TMR0L only; a high byte left from 16-bit mode is dropped (B4)
                t.cnt = u16::from((t.cnt as u8).wrapping_add(1));
                false
            };
            if wrap {
                if t.post >= c0 & 15 {
                    t.post = 0;
                    self.mem[t.c0] ^= 0x20; // T0OUT toggles
                    raised = true;
                } else {
                    t.post += 1;
                }
            }
        }
        self.mem[t.l] = t.cnt as u8;
        let f = t.flag;
        if raised {
            self.raise_flag(f);
        }
    }

    /// Bring every peripheral to the current cycle. While a logic cell or a CWG is on, the cycles of a longer instruction (two cycles, or
    /// Doze) are taken one by one: a pulse inside it clocks a cell, and a cell's own pulse reaches its pin `[A175]`. Nothing
    /// happens before `due`, so a skipped span is not gone through.
    fn sync_timers(&mut self) {
        if self.clc_active() || self.cwg_active() {
            let now = self.cycles;
            for c in (self.clc_scan + 1).max(self.due.min(now))..now {
                self.cycles = c;
                self.sync_models();
            }
            self.cycles = now;
        }
        self.sync_models();
    }

    fn sync_models(&mut self) {
        self.log_tx_edges();
        self.publish_pins();
        self.sync_uarts();
        self.sync_captures(); // before the timers move on: a capture reads the count at its edge
        self.sync_mssps();
        self.sync_adc();
        self.sync_nvm();
        self.sync_clb();
        self.sync_pwmqs();
        self.sync_cmps();
        self.sync_t0();
        for i in 0..self.t1.len() {
            self.sync_t1(i);
        }
        for i in 0..self.t2.len() {
            self.sync_t2(i);
        }
        self.sync_logic(); // last: the outputs of the peripherals above are its inputs
        self.publish_pins();
    }

    /// Voltage of a comparator input at cycle `now`: a pin as the stimulus set it (0 V until it says otherwise, `[A79]`), FVR_Buffer2.
    fn cmp_volts(&self, src: cmp::Src, now: u64) -> f64 {
        match src {
            cmp::Src::Pin(l, b) => self.analog[..self.analog.partition_point(|e| e.0 <= now)].iter().rev().find(|e| e.1 == l && e.2 == b).map_or(0.0, |e| e.3),
            cmp::Src::Fvr => self.a_fvr.map_or(0.0, |a| cmp::fvr_volts(self.mem[a])),
            _ => 0.0,
        }
    }

    /// The output of comparator `i` at cycle `now`, after POL: with EN = 0 the comparator gives 0 and POL is applied to that
    /// (DS40002519D 34.2.3, 34.4).
    fn cmp_level(&self, i: usize, now: u64) -> bool {
        let c = &self.cmps[i];
        let con = self.mem[c.con0];
        let off = c.md.is_some_and(|(a, m)| self.mem[a] & m != 0);
        let core = con & 0x80 != 0 && !off && {
            let (p, n) = (c.pos_in(self.mem[c.pch]), c.neg_in(self.mem[c.nch], self.has_port(b'C')));
            self.cmp_volts(p, now) > self.cmp_volts(n, now)
        };
        core != (con & 0x10 != 0)
    }

    /// Re-evaluate comparator `i` at cycle `at`: on a change OUT and CMOUT follow and CxIF is set per INTP / INTN.
    fn cmp_update(&mut self, i: usize, at: u64) {
        let c = &self.cmps[i];
        let (con0, con1, flag, n) = (c.con0, c.con1, c.flag, c.n);
        if self.mem[con0] & 0x80 != 0 {
            let (p, q) = (c.pos_in(self.mem[c.pch]), c.neg_in(self.mem[c.nch], self.has_port(b'C')));
            if p == cmp::Src::Dac || q == cmp::Src::Dac {
                self.notes.insert(format!("C{n}: a DAC or op-amp input is not modelled; it reads 0 V"));
            }
        }
        let new = self.cmp_level(i, at);
        if new == self.cmps[i].out {
            return;
        }
        self.cmps[i].out = new;
        self.mem[con0] = self.mem[con0] & !0x40 | u8::from(new) << 6;
        if let Some(cm) = self.a_cmout {
            self.mem[cm] = self.mem[cm] & !(1 << (n - 1)) | u8::from(new) << (n - 1);
        }
        if self.mem[con1] & if new { 2 } else { 1 } != 0 {
            self.raise_flag((flag.addr, flag.mask));
        }
    }

    /// The stimulus changed a pin voltage between the last look and now: each distinct cycle is evaluated in order.
    fn sync_cmps(&mut self) {
        let now = self.cycles;
        let mut moved = false;
        for i in 0..self.cmps.len() {
            let from = self.cmps[i].scan;
            let (a, b) = (self.analog.partition_point(|e| e.0 <= from), self.analog.partition_point(|e| e.0 <= now));
            let mut at: Vec<u64> = self.analog[a..b.max(a)].iter().map(|e| e.0).collect();
            at.dedup();
            let out = self.cmps[i].out;
            for t in at {
                self.cmp_update(i, t);
            }
            moved |= out != self.cmps[i].out;
            self.cmps[i].scan = now;
        }
        if moved {
            self.publish_pins();
        }
    }

    /// A register a comparator input depends on (FVRCON) changed.
    fn cmp_refresh(&mut self) {
        self.sync_cmps();
        for i in 0..self.cmps.len() {
            self.cmp_update(i, self.cycles);
        }
        self.publish_pins();
    }

    // ----- CLC1-CLC4 (`periph/clc.rs`) ------------------------------------------------------------------------

    /// Some cell is enabled, or was at the last evaluation.
    fn clc_active(&self) -> bool {
        self.clcs.iter().any(|c| c.on || c.out || c.bank.map_or_else(|| self.mem[c.con], |b| b[0]) & 0x80 != 0)
    }

    /// The level of data input `code` at cycle `t`; `None` for a source that is not modelled. The CLCIN pins and the EUSART's TX
    /// line are looked at in the cycle `t` itself, the outputs of the other peripherals as they are now.
    fn clc_input(&self, code: u8, t: u64) -> Option<bool> {
        self.src_level(self.clc_family.source(code)?, t)
    }

    /// The level of an input of the CLC or the CWG.
    fn src_level(&self, src: clc::Src16, t: u64) -> Option<bool> {
        use clc::Src16;
        match src {
            // an input selection that names no pin of the part reads low
            Src16::Pin(n) => Some(self.clc_pins[usize::from(n)].and_then(|r| self.pps_input_at(r, t)).unwrap_or(false)),
            Src16::Ccp(n) => self.ccps.iter().find(|c| c.n == n).map(|c| c.out),
            Src16::Pwm(code) => self.pwms.iter().find(|p| p.code == code).map(|p| p.output(&self.mem)).or_else(|| self.pwmqs.iter().find_map(|p| p.output(code))),
            Src16::Cmp(n) => self.cmps.iter().find(|c| c.n == n).map(|c| c.out),
            Src16::Clc(n) => self.clcs.iter().find(|c| c.n == n).map(|c| c.out),
            // as on a pin, the line follows one cycle after the edge (`port_levels_at`)
            Src16::Tx(n) => self.uarts.iter().find(|u| u.num == n).map(|u| u.tx_level(&self.mem, t.saturating_sub(1)).unwrap_or(false)),
            // read only and the OR of the IOCxF bits: not the stored bit, which a write to PIR0 drops until `ioc_scan`
            Src16::Cwg(y) => self.cwgs.first().map(|c| c.out[usize::from(y)]),
            Src16::CwgPin(n) => {
                let pps = self.cwgs.iter().find(|c| c.n == n)?.c.pps?;
                Some(self.pps_input_at(pps, t).unwrap_or(false))
            }
            Src16::Iocif => self.iocif.map(|_| self.ioc.iter().any(|&(_, f, ..)| self.mem[f] != 0)),
        }
    }

    /// What cell `i` holds after an evaluation at cycle `t`: (enabled, flip-flop, clock gate, output).
    fn clc_next(&mut self, i: usize, t: u64) -> (bool, bool, bool, bool) {
        let c = &self.clcs[i];
        let (n, was_on, q0, clk0) = (c.n, c.on, c.q, c.clk);
        let r = c.bank.unwrap_or_else(|| c.regs().map(|a| self.mem[a]));
        if r[0] & 0x80 == 0 || c.md.is_some_and(|(a, m)| self.mem[a] & m != 0) {
            return (false, false, false, false);
        }
        let mut d = [false; 4];
        for (k, dk) in d.iter_mut().enumerate() {
            if r[6..10].iter().any(|&g| g >> (2 * k) & 3 != 0) {
                *dk = self.clc_input(r[2 + k], t).unwrap_or_else(|| {
                    self.notes.insert(format!("CLC{n} data input {} (a clock, timer, serial, NCO, ZCD or reserved source) is not modelled; it reads low", r[2 + k]));
                    false
                });
            }
        }
        let g: [bool; 4] = std::array::from_fn(|y| clc::gate(r[6 + y], r[1] >> y & 1 != 0, d));
        let q = clc::logic(r[0] & 7, g, was_on && q0, if was_on { clk0 } else { g[0] });
        (true, q, g[0], q != (r[1] & 0x80 != 0))
    }

    /// Put an evaluation in cell `i`; true when its output or its flip-flop changed. The registers follow in `clc_eval`.
    fn clc_put(&mut self, i: usize, (on, q, clk, out): (bool, bool, bool, bool)) -> bool {
        let c = &mut self.clcs[i];
        let changed = (c.q, c.out) != (q, out);
        (c.on, c.q, c.clk, c.out) = (on, q, clk, out);
        changed
    }

    /// Settle the cells without a state (those not in `state`); true when they do not come to rest.
    fn clc_plain(&mut self, t: u64, state: &[bool]) -> bool {
        for _ in 0..8 {
            let mut moved = false;
            for i in (0..state.len()).filter(|&i| !state[i]) {
                let v = self.clc_next(i, t);
                moved |= self.clc_put(i, v);
            }
            if !moved {
                return false;
            }
        }
        true
    }

    /// Settle the cells with their inputs at cycle `t` `[A175]`: first those without a state (AND-OR, OR-XOR, AND, off), so that
    /// what they pass through on the way is seen by no one; then the latches and flip-flops, all at once from the outputs before
    /// the step (cells on a common clock shift), except that of those in `slow` only one changes in a step, in turn; and again until
    /// none changes. `swing` gets the cells that still changed in the second half of the steps, `edges` collects the
    /// rising and falling outputs of the settled steps. The CWG belongs to the first half: see `cwg_settle`. `Some(false)`: a ring of cells without a state swings on, the others are
    /// done; `None`: the latches and flip-flops do not come to rest.
    fn clc_settle(&mut self, t: u64, slow: [bool; 4], swing: &mut [bool; 4], edges: &mut [(bool, bool); 4], shut: &mut [bool; 2]) -> Option<bool> {
        let n = self.clcs.len();
        let state: Vec<bool> = self.clcs.iter().map(|c| {
            let con = c.bank.map_or_else(|| self.mem[c.con], |b| b[0]);
            con & 0x80 != 0 && con & 7 >= 3
        }).collect();
        let mut seen: Vec<bool> = self.clcs.iter().map(|c| c.out).collect();
        let (mut ring, mut turn) = (false, 0);
        for step in 0..16 {
            ring |= self.clc_plain(t, &state);
            if self.cwg_active() {
                ring |= self.cwg_settle(t, &state, shut);
            }
            for (i, old) in seen.iter_mut().enumerate() {
                let out = self.clcs[i].out;
                if out != *old {
                    if out { edges[i].0 = true } else { edges[i].1 = true }
                    *old = out;
                }
            }
            let mut changed = false;
            let next: Vec<_> = (0..n).map(|k| (turn + k) % n).filter(|&i| state[i]).map(|i| (i, self.clc_next(i, t))).collect();
            let mut taken = false;
            for (i, v) in next {
                let c = &self.clcs[i];
                let moves = (c.q, c.out) != (v.1, v.3);
                if slow[i] && moves {
                    if taken {
                        continue; // its turn comes: it is looked at again with the outputs as they are then
                    }
                    (taken, turn) = (true, i + 1);
                }
                self.clc_put(i, v);
                changed |= moves;
                swing[i] |= moves && step >= 8;
            }
            if !changed {
                return Some(!ring);
            }
        }
        None
    }

    /// Evaluate the cells with their inputs at cycle `t`, then OUT, CLCDATA, and CLCxIF per INTP / INTN.
    fn clc_eval(&mut self, t: u64) {
        self.cwg_ends();
        let before: Vec<_> = self.clcs.iter().map(|c| (c.on, c.q, c.clk, c.out)).collect();
        let cwgs = self.cwg_save();
        let mut shut = [false; 2];
        let mut edges = [(false, false); 4];
        let mut swing = [false; 4];
        let mut settled = self.clc_settle(t, [false; 4], &mut swing, &mut edges, &mut shut);
        if settled.is_none() {
            // latches that feed each other can swing when they step at once: from the start again, those one at a time
            for (i, v) in before.into_iter().enumerate() {
                self.clc_put(i, v);
            }
            self.cwg_restore(&cwgs);
            shut = [false; 2];
            edges = [(false, false); 4];
            settled = self.clc_settle(t, swing, &mut [false; 4], &mut edges, &mut shut);
        }
        for i in (0..self.cwgs.len()).filter(|&i| shut[i]) {
            let f = self.cwgs[i].c.flag;
            self.raise_flag((f.addr, f.mask));
        }
        self.clc_ring = settled != Some(true);
        if self.clc_ring {
            self.notes.insert("CLC: a loop of cells (or of cells and the CWG) does not settle (a ring oscillator); its frequency is not modelled".into());
        }
        for (i, (rose, fell)) in edges.into_iter().enumerate().take(self.clcs.len()) {
            let c = &mut self.clcs[i];
            let con = c.bank.as_mut().map_or(&mut self.mem[c.con], |b| &mut b[0]);
            *con = *con & !0x20 | u8::from(c.out) << 5;
            let (con, bit, flag, out) = (*con, 1u8 << (c.n - 1), c.flag, c.out);
            if let Some(a) = self.clc_data {
                self.mem[a] = self.mem[a] & !bit | if out { bit } else { 0 };
            }
            if rose && con & 0x10 != 0 || fell && con & 0x08 != 0 {
                self.raise_flag((flag.addr, flag.mask));
            }
        }
    }

    /// Evaluate the CLC and the CWG at the current cycle (`sync_timers` comes here in every cycle in which something may change).
    fn sync_logic(&mut self) {
        self.clc_scan = self.cycles;
        if self.clc_active() || self.cwg_active() {
            self.clc_eval(self.cycles);
            self.clc_window();
        }
    }

    fn cwg_active(&self) -> bool {
        self.cwgs.iter().any(|c| c.on || c.c.en(&self.mem))
    }

    /// The level CWGn puts on the pins with RxyPPS `code`.
    fn cwg_pin(&self, code: u8) -> Option<bool> {
        self.cwgs.iter().find_map(|c| code.checked_sub(c.code).filter(|&y| y < 4).map(|y| c.out[usize::from(y)]))
    }

    /// Put outputs in force: after an input edge a turn-on waits for its dead band; without one (a register write, a shutdown) a
    /// turn-on that is waiting already goes on waiting.
    fn cwg_apply(&mut self, i: usize, ch: [cwg::Change; 4], edge: bool) {
        let now = self.cycles;
        let k = &mut self.cwgs[i];
        for (y, c) in ch.into_iter().enumerate() {
            let Some(l) = c.level else {
                k.c.hiz |= 1 << y;
                k.pend[y] = None;
                continue;
            };
            k.c.hiz &= !(1 << y);
            let end = match k.pend[y] {
                Some((end, _)) if !edge && k.c.waits(&self.mem, y, l) => Some(end),
                _ => (c.delay != 0).then(|| now + c.delay.div_ceil(4)), // the delay is in Fosc clocks
            };
            k.pend[y] = end.map(|t| (t, l));
            k.out[y] = l ^ end.is_some(); // inactive for the dead band, whatever a shutdown left there
        }
    }

    /// The CWGs with the registers they write themselves.
    fn cwg_save(&self) -> Vec<(Cwg16, [u8; 3])> {
        self.cwgs.iter().map(|k| (k.clone(), [k.c.con0, k.c.con1, k.c.as0].map(|a| self.mem[a]))).collect()
    }

    fn cwg_restore(&mut self, saved: &[(Cwg16, [u8; 3])]) {
        for (i, (k, r)) in saved.iter().enumerate() {
            for (a, v) in [k.c.con0, k.c.con1, k.c.as0].into_iter().zip(r) {
                self.mem[a] = *v;
            }
            self.cwgs[i] = k.clone();
        }
    }

    /// The dead bands that are over.
    fn cwg_ends(&mut self) {
        let now = self.cycles;
        for k in &mut self.cwgs {
            for (p, out) in k.pend.iter_mut().zip(&mut k.out) {
                if let Some((_, l)) = p.take_if(|p| p.0 <= now) {
                    *out = l;
                }
            }
        }
    }

    /// The data input of CWG `i`.
    fn cwg_level(&self, i: usize, t: u64) -> Option<bool> {
        let k = &self.cwgs[i];
        cwg::input16(self.clc_family, k.n, self.mem[k.c.ism]).and_then(|s| self.src_level(s, t))
    }

    /// CWGxCON1 with IN as it is now.
    fn cwg_con1(&self, i: usize) -> u8 {
        self.mem[self.cwgs[i].c.con1] & !0x20 | u8::from(self.cwg_level(i, self.cycles).unwrap_or(false)) << 5
    }

    /// The data inputs; one that is off or whose source is not modelled is low.
    fn cwg_levels(&mut self, t: u64) -> [bool; 2] {
        let mut v = [false; 2];
        for (i, v) in v.iter_mut().enumerate().take(self.cwgs.len()) {
            if !self.cwgs[i].c.en(&self.mem) {
                continue;
            }
            let level = self.cwg_level(i, t);
            let k = &self.cwgs[i];
            if level.is_none() {
                self.notes.insert(format!("CWG{} data input {} (NCO or a reserved source) is not modelled; the CWG sees it low", k.n, self.mem[k.c.ism]));
            }
            if self.mem[k.c.clk] & 1 != 0 {
                self.notes.insert(format!("CWG{} clock HFINTOSC is counted as Fosc", k.n));
            }
            *v = level.unwrap_or(false);
        }
        v
    }

    /// Settle the CWGs and the cells without a state together `[A179]`: from the state before, the CWGs take their inputs until these
    /// agree with the outputs, so what passes on the way counts nowhere. Only then the shutdown sources are looked at; if they
    /// change SHUTDOWN, it is done again from the state before with that first. `shut` collects the shutdowns. True: no rest.
    fn cwg_settle(&mut self, t: u64, state: &[bool], shut: &mut [bool; 2]) -> bool {
        let n = self.cwgs.len();
        let mut levels = self.cwg_levels(t);
        let quiet = (0..n).all(|i| {
            let k = &self.cwgs[i];
            let en = k.c.en(&self.mem);
            k.on == en && (!en || levels[i] == k.c.inp && self.mem[k.c.as1] == 0 && self.mem[k.c.as0] & 0x80 == 0)
        });
        if quiet {
            return false;
        }
        let start = self.cwg_save();
        let (mut act, mut ring) = ([None; 2], false);
        for again in [false, true] {
            let mut rest = false;
            for _ in 0..8 {
                self.cwg_restore(&start);
                for i in 0..n {
                    self.cwg_advance(i, levels[i], act[i]);
                }
                ring |= self.clc_plain(t, state);
                let now = self.cwg_levels(t);
                rest = now == levels;
                if rest {
                    break;
                }
                levels = now;
            }
            ring |= !rest;
            if again {
                break;
            }
            for (i, a) in act.iter_mut().enumerate().take(n) {
                *a = self.cwg_sources(i);
                shut[i] |= *a == Some(true);
            }
            if act == [None; 2] {
                break;
            }
        }
        ring
    }

    /// CWG `i` takes EN and CWGxMD, SHUTDOWN set or cleared by a source, and the level of its data input.
    fn cwg_advance(&mut self, i: usize, level: bool, act: Option<bool>) {
        let on = self.cwgs[i].c.en(&self.mem);
        let was = std::mem::replace(&mut self.cwgs[i].on, on);
        if !on {
            if was {
                self.cwgs[i].c.disable();
                self.cwgs[i].pend = [None; 4];
                let ch = self.cwgs[i].c.now(&self.mem);
                self.cwg_apply(i, ch, false);
            }
            return;
        }
        let k = &mut self.cwgs[i];
        if !was {
            k.c.enable(&mut self.mem, level);
        }
        match act {
            Some(true) => {
                self.mem[k.c.as0] |= 0x80;
                k.c.reset_seq();
            }
            Some(false) => {
                self.mem[k.c.as0] &= !0x80;
                k.c.wait_rise_set();
            }
            None => {}
        }
        if act.is_some() || !was {
            let ch = self.cwgs[i].c.now(&self.mem);
            self.cwg_apply(i, ch, false);
        }
        if level != self.cwgs[i].c.inp {
            let ch = self.cwgs[i].c.edge(&mut self.mem, level);
            self.cwg_apply(i, ch, true);
        }
    }

    /// Some enabled auto-shutdown source of CWG `i` is active (low, DS40002343F 26.10.3 p.313).
    fn cwg_fault(&mut self, i: usize) -> bool {
        let (n, as1) = (self.cwgs[i].n, self.mem[self.cwgs[i].c.as1]);
        let mut active = false;
        for y in (0..8).filter(|y| as1 >> y & 1 != 0) {
            match cwg::shutdown16(self.clc_family, n, y).and_then(|s| self.src_level(s, self.cycles)) {
                Some(level) => active |= !level,
                None => {
                    self.notes.insert(format!("CWG{n} auto-shutdown source AS{y}E is not modelled; it never shuts the CWG down"));
                }
            }
        }
        active
    }

    /// What the shutdown sources do to SHUTDOWN of CWG `i`: set it when one is active, clear it with REN = 1 when none is.
    fn cwg_sources(&mut self, i: usize) -> Option<bool> {
        if !self.cwgs[i].c.en(&self.mem) {
            return None;
        }
        let active = self.cwg_fault(i);
        let as0 = self.mem[self.cwgs[i].c.as0];
        (if active { as0 & 0x80 == 0 } else { as0 & 0xC0 == 0xC0 }).then_some(active)
    }

    /// A write to a CWG register.
    fn cwg_write(&mut self, i: usize, sub: u8, a: usize, v: u8) {
        self.sync_timers(); // up to now with the old settings
        let old = self.mem[a];
        self.mem[a] = v;
        let k = &mut self.cwgs[i];
        match sub {
            cwg::CON0 if v & old & 0x80 != 0 => {
                if v & 0x40 != 0 && old & 0x40 == 0 {
                    k.c.ld_set();
                }
                k.c.mode_written(&self.mem, old, v);
            }
            cwg::CON1 => self.mem[a] = v & 0x0F | old & 0x20, // IN is read only
            cwg::AS0 if v & 0x80 == 0 && old & 0x80 != 0 => {
                if self.cwg_fault(i) {
                    self.mem[a] |= 0x80; // it cannot be cleared while the source is active
                } else {
                    self.cwgs[i].c.wait_rise_set();
                }
            }
            cwg::AS0 if v & 0x80 != 0 && old & 0x80 == 0 => {
                k.c.reset_seq();
                let f = k.c.flag;
                self.raise_flag((f.addr, f.mask));
            }
            cwg::DBR | cwg::DBF if self.mem[k.c.con0] & 0x80 == 0 => k.c.load_buffers(&self.mem),
            _ => {}
        }
        if self.cwgs[i].on && self.cwgs[i].c.en(&self.mem) {
            let ch = self.cwgs[i].c.now(&self.mem);
            self.cwg_apply(i, ch, false);
        }
        self.sync_logic();
        self.publish_pins();
    }

    /// The registers at the CLCn addresses are those of the cell CLCSELECT names; one it does not have reads 0.
    fn clc_window(&mut self) {
        let Some(s) = self.clc_select else { return };
        let regs = self.clcs[0].regs();
        let bank = self.clcs.get(usize::from(self.mem[s])).and_then(|c| c.bank).unwrap_or_default();
        for (a, v) in regs.into_iter().zip(bank) {
            self.mem[a] = v;
        }
    }

    /// A write to a CLC register: OUT and CLCDATA are read only.
    fn clc_write(&mut self, i: u8, sub: u8, a: usize, v: u8) {
        self.sync_timers(); // up to now with the old settings
        match sub {
            CLC_DATA => return,
            CLC_SELECT => {
                self.mem[a] = v;
                if usize::from(v) >= self.clcs.len() {
                    self.notes.insert(format!("CLCSELECT = {v} selects no CLC of this part: its registers read 0 and writes are ignored"));
                }
            }
            _ => {
                let v = if sub == 0 { v & !0x20 | self.mem[a] & 0x20 } else { v };
                if i != CLC_WINDOW {
                    self.mem[a] = v;
                } else if let Some(b) = self.clcs.get_mut(usize::from(self.mem[self.clc_select.unwrap()])).and_then(|c| c.bank.as_mut()) {
                    b[usize::from(sub)] = v;
                }
                self.sync_logic();
            }
        }
        self.clc_window();
        self.publish_pins();
    }

    pub fn has_comparators(&self) -> bool {
        !self.cmps.is_empty()
    }

    /// Stimulus: pin `bit` of port `letter` is `volts` from cycle `at` on (comparator inputs).
    pub fn analog_feed(&mut self, letter: u8, bit: u8, at: u64, volts: f64) -> bool {
        if !self.has_port(letter) {
            return false;
        }
        crate::drive::insert_sorted(&mut self.analog, (at, letter, bit, volts), |e| e.0);
        true
    }

    fn pwm_flags_after(&mut self, flags: [crate::periph::Flag; 2], before: [bool; 2]) {
        let rose = std::array::from_fn::<_, 2, _>(|i| !before[i] && self.mem[flags[i].addr] & flags[i].mask != 0);
        for (f, new) in flags.into_iter().zip(rose) { if new { self.mem[f.addr] &= !f.mask; } }
        for (f, new) in flags.into_iter().zip(rose) { if new { self.raise_flag((f.addr, f.mask)); } }
    }

    fn sync_pwmqs(&mut self) {
        for i in 0..self.pwmqs.len() {
            let flags = self.pwmqs[i].flags();
            let before = flags.map(|f| self.mem[f.addr] & f.mask != 0);
            let off = self.fosc_off();
            self.pwmqs[i].sync_regs(&mut self.mem, self.cycles, off, &mut Vec::new(), &mut self.notes, &mut None);
            self.pwm_flags_after(flags, before);
        }
        for pwm in &mut self.pwms { pwm.update(&mut self.mem); }
    }

    /// Bring the timers whose flags land before a PIRn access in the same cycle to the current cycle: Timer1/3/5 and
    /// the older Timer2/4/6 (`flag_reg`, `[A110]`).
    fn sync_flag_timers(&mut self) {
        self.sync_uarts();
        self.sync_captures();
        self.sync_mssps();
        self.sync_adc();
        self.sync_nvm();
        self.sync_clb();
        self.sync_pwmqs();
        for i in 0..self.t1.len() {
            self.sync_t1(i);
        }
        for i in 0..self.t2.len() {
            if self.t2[i].clk.is_none() {
                self.sync_t2(i);
            }
        }
    }

    /// The TXIF and RCIF bits of EUSART `i` as they are now.
    fn flags_of(&self, i: u8) -> [bool; 2] {
        let u = &self.uarts[usize::from(i)];
        [self.mem[u.flag.addr] & u.flag.mask != 0, self.mem[u.rcflag.addr] & u.rcflag.mask != 0]
    }

    /// A flag of EUSART `i` that rose since `before` is raised through `raise_flag`, so that it counts as a request
    /// that arrived while the program was running.
    fn flags_after(&mut self, i: u8, before: [bool; 2]) {
        let u = &self.uarts[usize::from(i)];
        let fl = [(u.flag.addr, u.flag.mask), (u.rcflag.addr, u.rcflag.mask)];
        for (k, &(r, b)) in fl.iter().enumerate() {
            if !before[k] && self.mem[r] & b != 0 {
                self.mem[r] &= !b;
                self.raise_flag((r, b));
            }
        }
    }

    /// Bring the CLB to the current cycle: the interrupts it raised, CLBCON's BUSY and DB0, CLBSWOUT.
    fn sync_clb(&mut self) {
        let Some(mut h) = self.clb.take() else { return };
        let regs = clb::Regs {
            en: self.mem[h.con] & 0x80 != 0,
            md: h.md.is_some_and(|(a, m)| self.mem[a] & m != 0),
            clk: self.mem[h.clk] & 0x1F,
        };
        let mut notes = BTreeSet::new();
        let raised = h.clb.advance(&*self, regs, self.cycles * 4, &mut notes);
        self.notes.extend(notes);
        self.clb = Some(h);
        self.clb_regs_out();
        for k in raised {
            if let Some(f) = self.clb.as_ref().and_then(|h| h.irq[usize::from(k)]) {
                self.raise_flag(f);
            }
        }
    }

    /// The read-only registers of the CLB as the engine has them now.
    fn clb_regs_out(&mut self) {
        let Some(h) = self.clb.as_ref() else { return };
        self.clb_view.out = h.clb.out_bits();
        self.clb_view.outsel = h.clb.cfg.outsel;
        self.clb_view.dbg = h.dbg.map(|_| h.clb.debug);
        let keep = if h.dbg.is_some() { 0x05 } else { 0x01 };
        let bits = u8::from(h.clb.busy) | if h.dbg.is_some() { u8::from(h.clb.out[usize::from(h.clb.debug % 32)]) << 2 } else { 0 };
        let (con, swout, sw) = (h.con, h.swout, h.clb.swout());
        self.mem[con] = self.mem[con] & !keep | bits;
        if let Some([hi, lo]) = swout {
            (self.mem[hi], self.mem[lo]) = ((sw >> 8) as u8, sw as u8);
        }
    }

    /// A write to a CLB register `[A138]`: CLBCON (EN, RDHOLD; BUSY and DB0 are read only), CLBSWINU/H/M/L (locked while BUSY;
    /// the write of CLBSWINL starts the synchronisation), CLBCLK, CLBDEBUG0, CLBPPSCONn; CLBSWOUTH/L are read only.
    fn clb_write(&mut self, a: usize, v: u8) {
        self.sync_clb();
        let v = v & self.implemented[a];
        let now = self.cycles * 4;
        let Some(h) = self.clb.as_mut() else { return };
        if a == h.con {
            let old = self.mem[a];
            if v & 0x80 != 0 && old & 0x80 == 0 {
                if !h.clb.cfg.given {
                    self.notes.insert("the CLB is enabled but the stimulus file has no [clb] netlist: the bitstream the NVM scanner loads from program memory is not interpreted (its format is not published), so every BLE output reads low".into());
                }
                h.clb.park(now);
            }
            if v & 0x80 == 0 && old & 0x80 != 0 {
                h.clb.reset(now); // held in Reset from now on: the outputs are zero at once
            }
            if h.dbg.is_some() {
                h.clb.set_rdhold(v & 2 != 0);
            }
            let keep = if h.dbg.is_some() { 0x05 } else { 0x01 };
            self.mem[a] = v & !keep | old & keep;
        } else if h.swin.contains(&a) {
            if h.clb.busy {
                self.notes.insert("a write to CLBSWINx while BUSY = 1 is ignored (the registers are locked until the next BLE_clk)".into());
                return;
            }
            self.mem[a] = v;
            if a == h.swin[3] {
                let r = h.swin.map(|x| self.mem[x]);
                h.clb.swin_written(r);
            }
        } else if h.swout.is_some_and(|s| s.contains(&a)) {
            // read only
        } else if h.dbg == Some(a) {
            self.mem[a] = v;
            h.clb.debug = v & 0x1F;
        } else {
            self.mem[a] = v;
        }
        self.clb_regs_out();
    }

    pub fn has_clb(&self) -> bool {
        self.clb.is_some()
    }

    /// Stimulus: the CLB netlist. `false` for a part without a CLB.
    pub fn clb_set(&mut self, cfg: clb::Cfg) -> bool {
        match self.clb.as_mut() {
            Some(h) => {
                h.clb.set_cfg(cfg);
                self.clb_regs_out();
                true
            }
            None => false,
        }
    }

    /// Bring the EUSARTs to the current cycle: the transmitter shifts out, the receiver takes in the characters of the
    /// stimulus, TXIF, TRMT, RCIF and the error bits follow. A part in Sleep has no clock for them: characters that
    /// arrive then are lost (`[A94]`).
    fn sync_uarts(&mut self) {
        let mut ev = Vec::new();
        let from = self.uart_scan;
        self.uart_scan = self.cycles;
        let before: Vec<_> = (0..self.uarts.len()).map(|i| self.flags_of(i as u8)).collect();
        // Publish every transmitter first, including a pending frame that starts in this interval.
        for u in &mut self.uarts {
            u.sync(&mut self.mem, self.cycles, &mut ev, &mut self.tx, &mut self.notes);
        }
        for (i, flags) in before.into_iter().enumerate() {
            if let Some(reg) = self.uart_pins[i].0 {
                if self.mem[self.uarts[i].rcsta] & 0x90 == 0x90 {
                    for t in from.saturating_add(1)..=self.cycles {
                        let high = self.pps_input_at(reg, t).unwrap_or(true);
                        self.uarts[i].rx_pin(&mut self.mem, t, high);
                    }
                    self.uarts[i].bits(&mut self.mem);
                }
            }
            self.flags_after(i as u8, flags);
        }
    }

    /// Bring the MSSPs to the current cycle (steps of an I2C or SPI operation that are due).
    fn sync_mssps(&mut self) {
        let mut ev = Vec::new();
        for i in 0..self.mssps.len() {
            let fl = self.mssps[i].sspif();
            let before = self.mem[fl.0] & fl.1 != 0;
            self.mssps[i].sync(&mut self.mem, None, self.cycles, &mut ev, &mut self.spi_log, &mut self.i2c_log, &mut self.notes);
            self.mssp_flag_after(fl, before);
        }
    }

    /// SSPxIF that rose since `before` is raised through `raise_flag`, so that it counts as a request that arrived
    /// while the program was running.
    fn mssp_flag_after(&mut self, fl: (usize, u8), before: bool) {
        if !before && self.mem[fl.0] & fl.1 != 0 {
            self.mem[fl.0] &= !fl.1;
            self.raise_flag(fl);
        }
    }

    /// Bring the ADC to the current cycle: a conversion that has ended loads ADRES, clears GO and raises ADIF (through
    /// `raise_flag`, so it is a request arriving while the program runs, `[A108]`).
    fn sync_adc(&mut self) {
        let Some(a) = self.adc.as_mut() else { return };
        let tflag = a.comp.as_ref().map(|k| (k.tflag.addr, k.tflag.mask));
        let (flag, mut ev) = ((a.flag.addr, a.flag.mask), Vec::new());
        let (done, threshold) = a.sync(&mut self.mem, self.cycles, &mut ev);
        if done {
            self.raise_flag(flag);
        }
        if let Some(f) = tflag.filter(|_| threshold) {
            self.raise_flag(f);
        }
    }

    /// The data EEPROM as it is now (empty on a part without one).
    pub fn eeprom(&self) -> &[u8] {
        self.nvm.as_ref().map_or(&[], |n| &n.eeprom)
    }

    /// Bring the data EEPROM to the current cycle: a write that has ended clears WR and raises NVMIF.
    fn sync_nvm(&mut self) {
        let Some(n) = self.nvm.as_mut() else { return };
        let flag = (n.flag.addr, n.flag.mask);
        if n.sync(&mut self.mem, self.cycles) {
            self.raise_flag(flag);
        }
    }

    /// The part has an ADC the simulator models.
    pub fn has_adc(&self) -> bool {
        self.adc.is_some()
    }

    /// Stimulus: the input of ADC channel `ch` is code `v` (full scale = the part's resolution) from cycle `at` on;
    /// false when the part has no ADC in the simulator.
    pub fn adc_feed(&mut self, ch: u8, at: u64, v: u16) -> bool {
        match self.adc.as_mut() {
            Some(a) => {
                a.push_feed(ch, at, v);
                true
            }
            None => false,
        }
    }

    /// The part has MSSP `num` (its I2C host mode is modelled).
    pub fn has_mssp(&self, num: u8) -> bool {
        self.mssps.iter().any(|q| q.num == num)
    }

    /// Set the byte-level client that answers the SPI host of MSSP `num` (1-based). False when the part has no such MSSP.
    pub fn spi_client(&mut self, num: u8, c: crate::periph::SpiClient) -> bool {
        self.due = 0;
        let Some(s) = self.mssps.iter_mut().find(|s| s.num == num) else { return false };
        s.spi = c;
        s.byte_client = true;
        true
    }

    /// Add an I2C client to the bus of MSSP `num` (1-based). False when the part has no such MSSP.
    pub fn i2c_client(&mut self, num: u8, c: crate::periph::I2cClient) -> bool {
        self.due = 0;
        let Some(s) = self.mssps.iter_mut().find(|s| s.num == num) else { return false };
        s.i2c.push(c);
        true
    }

    /// Set the external host that drives the I2C client mode of MSSP `num` (1-based). False when the part has no such MSSP.
    /// Byte level only: the PIC16 pin model does not put the MSSP waveforms on the pins.
    pub fn i2c_host(&mut self, num: u8, h: crate::periph::I2cHost) -> bool {
        self.due = 0;
        if let Some(s) = self.mssps.iter_mut().find(|s| s.num == num) { s.host = Some(h); true } else { false }
    }

    /// Set the external host that drives the SPI client modes of MSSP `num` (1-based). False when the part has no such MSSP.
    pub fn spi_host(&mut self, num: u8, h: crate::periph::SpiHost) -> bool {
        self.due = 0;
        let Some(s) = self.mssps.iter_mut().find(|s| s.num == num) else { return false };
        s.set_spi_host(Some(h));
        true
    }

    /// The next clock edge an external SPI host gives a client, in Sleep too.
    fn next_spi_client(&self) -> Option<u64> {
        self.mssps.iter().filter_map(Mssp::spi_client_due).min()
    }

    /// Asleep: the SPI clients go on with the clock of their host and SSPxIF can wake the part.
    fn sync_spi_clients(&mut self) {
        for i in 0..self.mssps.len() {
            let (fl, mut ev) = (self.mssps[i].sspif(), Vec::new());
            let before = self.mem[fl.0] & fl.1 != 0;
            self.mssps[i].spi_client_sync(&mut self.mem, self.cycles, &mut ev, &mut self.spi_log, &mut self.notes);
            self.mssp_flag_after(fl, before);
        }
    }

    /// A register read as the program sees it (for tests and tools): the models are brought to the current cycle first.
    pub fn read(&mut self, a: u32) -> u8 {
        self.rd(Tgt::Mem(a as usize))
    }

    /// A register written as the program would (for tests and tools).
    pub fn write(&mut self, a: u32, v: u8) {
        self.wr(Tgt::Mem(a as usize), v, false);
    }

    /// The part has EUSART `num`.
    pub fn has_uart(&self, num: u8) -> bool {
        self.uarts.iter().any(|u| u.num == num)
    }

    /// Attach a reactive request/reply rule; false when this UART is absent.
    pub fn uart_reply(&mut self, num: u8, rule: crate::periph::UartReply) -> bool {
        let Some(u) = self.uarts.iter_mut().find(|u| u.num == num) else { return false; };
        u.replies.push(rule);
        true
    }

    /// Queue characters for the receiver of EUSART `num`; false when the part has no such EUSART.
    pub fn rx_send(&mut self, num: u8, s: RxStream) -> bool {
        self.due = 0; // newly queued input invalidates the next peripheral deadline
        match self.uarts.iter_mut().find(|u| u.num == num) {
            Some(u) => {
                u.rx_in.push_back(s);
                true
            }
            None => false,
        }
    }

    /// A peripheral sets interrupt flag `(register, bit)`. Every peripheral sets its flag through here: a flag that
    /// makes a request pending is a request arriving while the program runs (`irq_new`, `[A108]`), also when software
    /// cleared it earlier in the same step.
    fn raise_flag(&mut self, (r, b): (usize, u8)) {
        if self.mem[r] & b != 0 {
            return;
        }
        let before = self.enabled_flag();
        self.mem[r] |= b;
        if !before && self.enabled_flag() {
            self.irq_new = true;
            self.irq_new_by.push((r, b));
        }
    }

    /// Sleep: Fosc/4 and Fosc stop, so no timer counts and none owes ticks when the part wakes.
    fn park_timers(&mut self) {
        let now = self.cycles;
        if let Some(h) = self.clb.as_mut() {
            h.clb.park(now * 4); // FOSC does not run in Sleep (29.8)
        }
        // Timer0 with ASYNC = 1 and Timer1 with SYNC = 1 on their clock pins go on in Sleep and wake the part (DS40002343F 22.4
        // p.246, 23.5 p.255, `[A127]`); the others have no clock
        if self.t0_pin_async() {
            self.sync_t0();
        } else if let Some(t) = self.t0.as_mut() {
            t.last = now;
        }
        // `max` keeps the one-cycle start delay of a timer switched on just before SLEEP (`[A110]`)
        for i in 0..self.t1.len() {
            if self.t1_pin_async(i) {
                self.sync_t1(i);
            } else {
                self.t1[i].last = self.t1[i].last.max(now);
            }
        }
        for t in &mut self.t2 {
            t.last = t.last.max(now);
        }
        self.sync_pwmqs();
        for pwm in &mut self.pwms {
            // park_timers can run repeatedly; Timer2's previous boundary was advanced above,
            // so the separate scan marker tracks only this sleep interval's new cycles.
            if let Some(q) = pwm.clear_at.as_mut() { *q += now.saturating_sub(self.pwm_sleep_last.max(self.sleep_at)); }
        }
        self.pwm_sleep_last = now;
        // no capture edges are looked for in Sleep, and a PWM pulse that was running goes on when the part wakes: the pin keeps
        // its level and Timer2 does not count (27.4.7 p.334)
        for c in &mut self.ccps {
            if let Some(q) = c.clear_at.as_mut() {
                *q += now - c.scan;
            }
            c.scan = now;
        }
    }

    /// Timer0 is on, takes its clock from the T0CKIPPS pin and is not synchronised to Fosc/4 (ASYNC = 1).
    fn t0_pin_async(&self) -> bool {
        self.t0.as_ref().is_some_and(|t| self.mem[t.c0] & 0x80 != 0 && self.mem[t.c1] >> 5 < 2 && self.mem[t.c1] & 0x10 != 0 && t.cki.is_some())
    }

    /// Timer1-type timer `i` is on, takes its clock from the TxCKIPPS pin and is not synchronised (SYNC = 1).
    fn t1_pin_async(&self, i: usize) -> bool {
        let t = &self.t1[i];
        let con = self.mem[t.con];
        let pin = match t.clk {
            Some(c) => self.mem[c] & 0x1F == 0,
            None => con >> 6 == 2 && con & 8 == 0,
        };
        con & 1 != 0 && con & 4 != 0 && pin && t.cki.is_some()
    }

    /// Timer1-type timer `i`: the Fosc/4 (CS = 1) or Fosc (CS = 2, four ticks a cycle) clock ticks of cycles `last+1 ..= cycles`,
    /// or the rising edges of the TxCKIPPS pin (CS = 0; on the PIC16F183xx TMRxCS = 10 with TxSOSC = 0), counted only while the
    /// gate lets the timer count when TMRxGE = 1 and the gate source is the TxGPPS pin `[A127]`.
    fn sync_t1(&mut self, i: usize) {
        self.sync_t1_to(i, self.cycles);
    }

    /// `sync_t1` up to cycle `now`, which is not later than the current one (a capture edge is looked at in its own cycle).
    fn sync_t1_to(&mut self, i: usize, now: u64) {
        let (con_a, clk_a, gcon_a, gate_a, cki, gpps, last) = {
            let t = &self.t1[i];
            (t.con, t.clk, t.gcon, t.gate, t.cki, t.gpps, t.last)
        };
        let dt = now.saturating_sub(last);
        self.t1[i].last = last.max(now); // `last` is one cycle ahead just after TMRxON is set (`[A110]`)
        let con = self.mem[con_a];
        // the clock: Fosc/4 ticks per cycle (1 for Fosc/4, 4 for Fosc), a pin, or a source that is not modelled
        let (cs, src) = match clk_a {
            Some(c) => {
                let cs = self.mem[c] & 0x1F;
                (cs, match cs {
                    1 => Src::Cycles(1),
                    2 => Src::Cycles(4),
                    0 => cki.map_or(Src::None, Src::Pin),
                    _ => Src::None,
                })
            }
            None => (con >> 6, match con >> 6 {
                0 => Src::Cycles(1),
                1 => Src::Cycles(4),
                2 if con & 8 == 0 => cki.map_or(Src::None, Src::Pin),
                _ => Src::None,
            }),
        };
        let g = self.mem[gcon_a];
        let n = self.t1[i].n;
        let mut raised = false;
        'run: {
            if con & 1 == 0 || dt == 0 {
                break 'run;
            }
            let mut gate = None;
            if g & 0x80 != 0 {
                // gate enable mode on the gate pin; toggle, single-pulse and the other gate sources hold the count (noted)
                let pin_src = gate_a.map_or(g & 3 == 0, |r| self.mem[r] & 0x1F == 0);
                match gpps {
                    Some(r) if pin_src && g & 0x30 == 0 => gate = Some((r, g & 0x40 != 0)),
                    _ => {
                        self.notes.insert(format!("Timer{n} gate: only the gate enable mode on the TxGPPS pin is modelled (not toggle, single pulse, or another source); the timer holds its count"));
                        break 'run;
                    }
                }
            }
            if matches!(src, Src::None) {
                self.notes.insert(format!("Timer{n} clock source CS={cs} is not modelled (Fosc/4, Fosc and the TxCKIPPS pin are); it does not count"));
                break 'run;
            }
            let ticks = self.t1_ticks(&src, gate, last, now);
            let t = &mut self.t1[i];
            let sh = u32::from((con >> 4) & 3);
            let total = t.pre + ticks;
            t.pre = total & ((1u64 << sh) - 1);
            raised = self.t1_count(i, total >> sh);
        }
        let t = &self.t1[i];
        let cnt = t.cnt;
        let (h, l, f) = (t.h, t.l, t.flag);
        if con & 2 == 0 {
            self.mem[h] = (cnt >> 8) as u8;
        }
        self.mem[l] = cnt as u8;
        if raised {
            self.raise_flag(f);
        }
    }

    // ----- CCP1-CCP4 (`periph/ccp16.rs`, `[A128]`) ----------------------------------------------------

    /// Set the output latch of CCP `ci` and the OUT bit of its CCPxCON.
    fn ccp_set_out(&mut self, ci: usize, level: bool) {
        let c = &mut self.ccps[ci];
        c.out = level;
        if level { self.mem[c.con] |= 0x20 } else { self.mem[c.con] &= !0x20 }
    }

    /// Timer1-type timer `i` counts `incr` clocks (after its prescaler): the compare modules that use it see their matches.
    /// Returns whether TMRx rolled over from FFFFh to 0000h (TMRxIF).
    fn t1_count(&mut self, i: usize, incr: u64) -> bool {
        let n = self.t1[i].n;
        let cnt = self.t1[i].cnt;
        let users: Vec<usize> = (0..self.ccps.len())
            .filter(|&k| {
                let c = &self.ccps[k];
                c.en(&self.mem) && matches!(c.mode(&self.mem), 1 | 2 | 8 | 9 | 10 | 11) && ccp16::timer_of(self.ccptmrs, &self.mem, c.n, false) == n
            })
            .collect();
        if users.is_empty() {
            let sum = u64::from(cnt) + incr;
            self.t1[i].cnt = sum as u16;
            return sum >= 0x10000;
        }
        let cmps: Vec<ccp16::Cmp> = users.iter().map(|&k| ccp16::Cmp { ccpr: self.ccps[k].ccpr(&self.mem), mode: self.ccps[k].mode(&self.mem) }).collect();
        let a = ccp16::advance(cnt, incr, &cmps);
        self.t1[i].cnt = a.cnt;
        for (j, &k) in users.iter().enumerate() {
            let hits = a.matches[j];
            if hits == 0 {
                continue;
            }
            match cmps[j].mode {
                8 => self.ccp_set_out(k, true),
                9 => self.ccp_set_out(k, false),
                1 | 2 => {
                    if hits % 2 == 1 {
                        let level = !self.ccps[k].out;
                        self.ccp_set_out(k, level);
                    }
                }
                _ => {
                    self.notes.insert(format!("CCP{} compare pulse output (MODE 1010/1011) does not drive the pin", self.ccps[k].n));
                }
            }
            let f = self.ccps[k].flag;
            self.raise_flag(f);
        }
        a.overflow
    }

    /// Capture: resolved edges on the CCPxPPS pins since the last look. Each is looked at in its own cycle, with
    /// Timer1 brought to that cycle first, so the captured count is the one at the edge. Edges are not watched in Sleep
    /// (Timer1 does not run from Fosc/4 then, 27.2.5 p.328) nor while a module is not capturing.
    fn sync_captures(&mut self) {
        let now = self.cycles;
        for ci in 0..self.ccps.len() {
            let (scan, mode, ok) = {
                let c = &self.ccps[ci];
                (c.scan, c.mode(&self.mem), c.en(&self.mem))
            };
            self.ccps[ci].scan = now;
            if !ok || !(3..=7).contains(&mode) {
                continue;
            }
            let c = &self.ccps[ci];
            let (n, cap, pps) = (c.n, self.mem[c.cap] & 15, c.pps);
            let tn = ccp16::timer_of(self.ccptmrs, &self.mem, n, false);
            let Some(ti) = self.t1.iter().position(|t| t.n == tn) else {
                self.notes.insert(format!("CCP{n} selects a capture/compare timer this part does not have (CCPTMRS); it is not modelled"));
                continue;
            };
            if cap != 0 {
                self.notes.insert(format!("CCP{n} capture source CTS={cap} is not modelled (only the CCPxPPS pin); no capture"));
                continue;
            }
            let Some(reg) = pps else { continue };
            for (t, rising) in self.pin_changes(reg, scan, now) {
                let hit = match mode {
                    3 => true,
                    4 => !rising,
                    5 => rising,
                    _ if rising => {
                        let c = &mut self.ccps[ci];
                        c.edges += 1;
                        if c.edges == if mode == 6 { 4 } else { 16 } {
                            c.edges = 0;
                            true
                        } else {
                            false
                        }
                    }
                    _ => false,
                };
                if hit {
                    self.sync_t1_to(ti, t);
                    let cnt = self.t1[ti].cnt;
                    let c = &self.ccps[ci];
                    (self.mem[c.rl], self.mem[c.rh]) = (cnt as u8, (cnt >> 8) as u8);
                    let f = c.flag;
                    self.raise_flag(f);
                }
            }
        }
    }

    /// PWM: Timer2-type timer `i` went through the period ends `ends` (cycles) with PR `pr` and prescaler 1:2^`sh` and is now at
    /// cycle `now`. At each the pin of a module that uses the timer is set, unless the duty is 0, and the duty is taken from
    /// CCPRx; the pin clears, and CCPxIF is set, when the time base reaches the duty `[A62]`.
    fn pwm_apply(&mut self, i: usize, ends: &[u64], pr: u8, sh: u32, now: u64) {
        let tn = self.t2[i].n;
        for ci in 0..self.ccps.len() {
            let c = &self.ccps[ci];
            if !c.en(&self.mem) || c.mode(&self.mem) < 12 || ccp16::timer_of(self.ccptmrs, &self.mem, c.n, true) != tn {
                continue;
            }
            let duty = c.duty(&self.mem);
            // MDB (`tests/probe/ccp_pwm_seq.S`): the pin stays set for ceil(duty / 4) + 1 Timer2 counts (one count = 2^sh
            // cycles), whatever the prescaler: one count longer than Equation 27-2 says at 1:1 and more at the others `[A128]`
            let (pulse, period) = ((duty.div_ceil(4) + 1) << sh, (u64::from(pr) + 1) << sh);
            let mut ended = false;
            for &w in ends {
                if self.ccps[ci].clear_at.is_some_and(|q| q <= w) {
                    ended = true;
                    self.ccp_set_out(ci, false);
                }
                self.ccps[ci].clear_at = None;
                if duty == 0 {
                    self.ccp_set_out(ci, false);
                } else {
                    self.ccp_set_out(ci, true);
                    self.ccps[ci].clear_at = (pulse < period).then_some(w + pulse);
                }
            }
            if self.ccps[ci].clear_at.is_some_and(|q| q <= now) {
                ended = true;
                self.ccps[ci].clear_at = None;
                self.ccp_set_out(ci, false);
            }
            if ended {
                let f = self.ccps[ci].flag;
                self.raise_flag(f);
            }
        }
    }

    /// A write to CCPxCON: OUT is read only; turning the module off, or EN = 0, forces the output latch low (27.3.1 p.329) and
    /// clears the capture prescaler; another mode ends a running PWM pulse's schedule.
    fn write_ccp_con(&mut self, ci: usize, a: usize, v: u8) {
        self.sync_timers();
        let old = self.mem[a];
        let v = v & self.implemented[a];
        self.mem[a] = v & !0x20 | old & 0x20;
        let changed = (v ^ old) & 0x8F != 0; // EN or MODE: a write of the same mode (FMT, a read-modify-write) changes nothing
        if changed {
            self.ccps[ci].edges = 0;
        }
        if v & 0x80 == 0 || v & 15 == 0 {
            self.ccps[ci].clear_at = None;
            self.ccp_set_out(ci, false);
        } else if (v ^ old) & 15 != 0 {
            self.ccps[ci].clear_at = None;
            if (v & 15 >= 12) != (old & 15 >= 12) {
                self.ccp_set_out(ci, false); // into or out of PWM: a pulse that was running does not outlive its mode
            }
        }
    }

    /// Resolved changes of the pin selected by `reg` in cycles `from+1 ..= to`: (cycle, new level).
    fn pin_changes(&self, reg: usize, from: u64, to: u64) -> Vec<(u64, bool)> {
        let times = self.pin_times(from, to);
        times
            .into_iter()
            .filter_map(|t| {
                let (old, new) = (self.pps_input_at(reg, t - 1)?, self.pps_input_at(reg, t)?);
                (old != new).then_some((t, new))
            })
            .collect()
    }

    /// Rising (or falling) edges of the pin of `reg` in cycles `from+1 ..= to`.
    fn pin_edges(&self, reg: usize, from: u64, to: u64, rising: bool) -> u64 {
        self.pin_changes(reg, from, to).iter().filter(|c| c.1 == rising).count() as u64
    }

    /// The clock ticks `src` makes in cycles `from+1 ..= to` while the gate (the level of the pin of the register, active high or
    /// low) is open; no gate: all of them.
    fn t1_ticks(&self, src: &Src, gate: Option<(usize, bool)>, from: u64, to: u64) -> u64 {
        // the gate pin's changes cut the interval into stretches of one level: stretch (a, b] ends one cycle before a change
        if gate.is_none() {
            match *src {
                Src::Cycles(m) => return m * (to - from),
                Src::None => return 0,
                Src::Pin(_) => {}
            }
        }
        let mut cuts = vec![from];
        if let Some((r, _)) = gate {
            cuts.extend(self.pin_changes(r, from, to).into_iter().map(|c| c.0 - 1));
        }
        cuts.push(to);
        let mut total = 0;
        for w in cuts.windows(2) {
            let (a, b) = (w[0], w[1]);
            if b <= a || gate.is_some_and(|(r, hi)| self.pps_input_at(r, b) != Some(hi)) {
                continue;
            }
            total += match *src {
                Src::Cycles(m) => m * (b - a),
                Src::Pin(r) => self.pin_edges(r, a, b, true),
                Src::None => 0,
            };
        }
        total
    }

    /// Timer2-type timer `i`: the clock ticks of cycles `last+1 ..= cycles`.
    fn sync_t2(&mut self, i: usize) {
        let now = self.cycles;
        // a CCP in PWM mode that uses this timer
        let tn = self.t2[i].n;
        let pwm_user = self.ccps.iter().any(|c| c.en(&self.mem) && c.mode(&self.mem) >= 12 && ccp16::timer_of(self.ccptmrs, &self.mem, c.n, true) == tn);
        let standalone = self.pwms.iter().any(|p| p.enabled(&self.mem) && p.timer(&self.mem) == tn);
        let t = &mut self.t2[i];
        let dt = now.saturating_sub(t.last);
        t.last = t.last.max(now); // one cycle ahead just after TMR2ON is set (`[A110]`)
        let con = self.mem[t.con];
        let mut raised = false;
        let mut pwm: Option<(Vec<u64>, u8, u32)> = None;
        let mut standalone_periods = None;
        // (on, clock source, prescaler shift, OUTPS): T2CON of the newer parts, or the PIC16F183xx's (Fosc/4 only)
        let (on, cs, sh, outps) = match t.clk {
            Some(c) => (con & 0x80 != 0, self.mem[c] & 15, u32::from((con >> 4) & 7), con & 15),
            None => (con & 4 != 0, 1, 2 * u32::from(con & 3), (con >> 3) & 15),
        };
        if on && dt > 0 {
            let mode = t.hlt.map_or(0, |h| self.mem[h] & 0x1F);
            if cs != 1 && cs != 2 {
                self.notes.insert(format!("Timer{} clock source CS={cs} is not modelled (only Fosc/4 and Fosc); it does not count", t.n));
            } else {
                if mode != 0 && mode != 8 {
                    self.notes.insert(format!("Timer{} MODE={mode:#04x} needs an external reset/gate source; run as the software mode", t.n));
                }
                let one_shot = mode >> 3 == 1;
                // CCP PWM: the period ends of a free-running timer on Fosc/4 (27.4.1 p.330)
                if pwm_user && cs == 1 && mode == 0 {
                    pwm = Some((ccp16::period_sets(t.cnt, t.pre, self.mem[t.pr], sh, u64::from(t.clk.is_none()), t.last - dt, t.last), self.mem[t.pr], sh));
                } else if pwm_user {
                    self.notes.insert(format!("Timer{} is not a free-running Fosc/4 timer: the CCP PWM that uses it does not run", t.n));
                }
                if standalone && cs == 1 && mode == 0 {
                    // True timer rollovers, independent of the interrupt postscaler.
                    let period = (u64::from(self.mem[t.pr]) + 1) << sh;
                    let count = (u64::from(t.cnt) << sh) + t.pre;
                    let first = if t.cnt <= self.mem[t.pr] { period - count } else { ((256 - u64::from(t.cnt) + u64::from(self.mem[t.pr]) + 1) << sh) - t.pre };
                    let ends = (first..=dt).step_by(period as usize).map(|d| now - dt + d).collect::<Vec<_>>();
                    standalone_periods = Some((ends, self.mem[t.pr], sh));
                } else if standalone {
                    self.notes.insert(format!("Timer{tn} standalone PWM needs free-running Fosc/4; its output holds"));
                }
                let total = t.pre + if cs == 2 { 4 * dt } else { dt };
                t.pre = total & ((1u64 << sh) - 1);
                let mut left = total >> sh;
                let pr = self.mem[t.pr];
                while left > 0 {
                    // Jump straight to the next period end when no event can happen before it.
                    if t.cnt < pr && left > 1 {
                        let step = u64::from(pr - t.cnt).min(left - 1);
                        t.cnt += step as u8;
                        left -= step;
                        continue;
                    }
                    left -= 1;
                    if t.cnt == pr {
                        t.cnt = 0;
                        if one_shot {
                            self.mem[t.con] &= if t.clk.is_some() { !0x80 } else { !0x04 }; // the match clears ON (24.1.2)
                            t.pre = 0;
                            t.post = 0;
                            raised = true;
                            break;
                        }
                        if t.post >= outps {
                            t.post = 0;
                            raised = true;
                        } else {
                            t.post += 1;
                        }
                    } else {
                        t.cnt = t.cnt.wrapping_add(1);
                    }
                }
            }
        }
        self.mem[t.tmr] = t.cnt;
        let f = t.flag;
        if raised {
            self.raise_flag(f);
        }
        if let Some((ends, pr, sh)) = standalone_periods {
            for p in &mut self.pwms {
                if p.enabled(&self.mem) && p.timer(&self.mem) == tn { p.apply(&mut self.mem, &ends, pr, sh, now); }
            }
        } else if dt > 0 {
            for p in &mut self.pwms {
                if p.timer(&self.mem) == tn && let Some(q) = p.clear_at.as_mut() { *q += dt; }
            }
        }
        if let Some((ends, pr, sh)) = pwm {
            self.pwm_apply(i, &ends, pr, sh, now);
        } else if dt > 0 {
            // Timer2 did not count (off, or a mode that is not modelled): a pulse that was running holds, pin and all
            for ci in 0..self.ccps.len() {
                let c = &mut self.ccps[ci];
                if ccp16::timer_of(self.ccptmrs, &self.mem, c.n, true) == tn
                    && let Some(q) = c.clear_at.as_mut()
                {
                    *q += dt;
                }
            }
        }
    }

    /// A read of a timer register: the timers are brought to the reading cycle first (`[A2]`). Reading TMRxL loads the
    /// TMRxH buffer when RD16 is set (23.6).
    fn read_tmr(&mut self, a: usize) -> u8 {
        self.sync_timers();
        if let Some(t) = &self.t0
            && a == t.l
        {
            if self.mem[t.c0] & 0x10 != 0 {
                self.mem[t.h] = (t.cnt >> 8) as u8;
            }
            return t.cnt as u8;
        }
        for t in &self.t1 {
            if a == t.l {
                if self.mem[t.con] & 2 != 0 {
                    self.mem[t.h] = (t.cnt >> 8) as u8;
                }
                return t.cnt as u8;
            }
            if a == t.h && self.mem[t.con] & 2 == 0 {
                return (t.cnt >> 8) as u8;
            }
        }
        self.mem[a]
    }

    /// A write to a timer register; `v` is already masked to the implemented bits.
    fn write_tmr(&mut self, a: usize, v: u8) {
        self.sync_timers();
        if self.t0.as_ref().is_some_and(|t| [t.l, t.h, t.c0, t.c1].contains(&a)) {
            return self.write_t0(a, v);
        }
        let now = self.cycles;
        for t in &mut self.t1 {
            if a == t.l {
                t.pre = 0;
                t.cnt = if self.mem[t.con] & 2 != 0 { u16::from(self.mem[t.h]) << 8 | u16::from(v) } else { t.cnt & 0xFF00 | u16::from(v) };
            } else if a == t.h && self.mem[t.con] & 2 == 0 {
                // A write to TMRx clears the prescaler (DS40002343F 23.3 p.255, DS40001839E 27.3 p.286); with RD16 set
                // the write goes to the buffer and only a TMRxL write does (23.6) `[A110]`
                t.cnt = t.cnt & 0xFF | u16::from(v) << 8;
                t.pre = 0;
            } else if a == t.con && self.mem[a] & 1 == 0 && v & 1 != 0 {
                // TMRxON 0 -> 1: the first clock is counted one cycle later than for a running timer (MDB, `[A110]`)
                t.last = now + 1;
            }
            if a == t.gcon {
                self.mem[a] = v & !4 | self.mem[a] & 4; // GVAL is read only
                return;
            }
        }
        for t in &mut self.t2 {
            if a == t.tmr {
                (t.cnt, t.pre, t.post) = (v, 0, 0);
            } else if a == t.con {
                (t.pre, t.post) = (0, 0);
                // the PIC16F183xx's TMR2ON 0 -> 1: the first clock is one cycle later, as for Timer1 (MDB, `[A110]`);
                // not measured on the newer Timer2
                if t.clk.is_none() && self.mem[a] & 4 == 0 && v & 4 != 0 {
                    t.last = now + 1;
                }
            }
        }
        self.mem[a] = v;
    }

    /// A write to a Timer0 register takes effect after the cycle of the writing instruction `[A2]`.
    fn write_t0(&mut self, a: usize, v: u8) {
        self.sync_t0();
        let t = self.t0.as_mut().unwrap();
        if a == t.l {
            t.pre = 0;
            t.post = 0;
            t.cnt = if self.mem[t.c0] & 0x10 != 0 { u16::from(self.mem[t.h]) << 8 | u16::from(v) } else { u16::from(v) };
            self.mem[a] = v;
        } else if a == t.h {
            self.mem[a] = v;
        } else if a == t.c0 {
            t.pre = 0;
            t.post = 0;
            // T0OUT is read only; it reads 0 while EN = 0 (MDB, `[A109]`; the data sheet does not say)
            self.mem[a] = if v & 0x80 == 0 { v & !0x20 } else { v & !0x20 | self.mem[a] & 0x20 };
        } else {
            t.pre = 0;
            t.post = 0;
            self.mem[a] = v;
        }
    }

    fn note(&mut self, a: usize) {
        if self.implemented[a] == 0 && !self.is_sfr[a] {
            self.stray.insert(a as u32);
        } else if self.is_sfr[a] && !self.core[a]
            && let Some(n) = &self.names[a]
        {
            self.unmodelled.insert(n.clone());
        }
    }

    /// A register as a display shows it: what the CPU would read, without side effects.
    pub fn peek(&self, a: u32) -> u8 {
        let i = Pic16::phys(a);
        if i == 2 {
            self.pc as u8
        } else if i == self.a_tos || i == self.a_tos + 1 {
            self.tos_byte(i - self.a_tos)
        } else if i < 2 {
            match self.target_of(self.fsr(i)) {
                Tgt::Mem(m) => self.mem[m],
                Tgt::Flash(w) => self.flash_word(w),
                Tgt::Eeprom(n) => self.ee_byte(n),
                Tgt::Null => 0,
            }
        } else if let Some((p, true)) = self.port_reg[i] {
            self.port_levels(usize::from(p))
        } else if let Some((c, cwg::CON1)) = self.cwg_reg[i] {
            self.cwg_con1(usize::from(c))
        } else {
            self.mem[i]
        }
    }

    /// The count of the 16-bit timer whose low byte is at `low`, for a debugger that shows the two bytes as one number: what the
    /// program gets when it reads the low byte and then the high one.
    pub fn timer_count(&self, low: u32) -> Option<u16> {
        let low = Pic16::phys(low);
        let t0 = self.t0.as_ref().filter(|t| t.l == low && self.mem[t.c0] & 0x10 != 0).map(|t| t.cnt);
        t0.or_else(|| self.t1.iter().find(|t| t.l == low).map(|t| t.cnt))
    }

    // ----- hardware stack --------------------------------------------------------------------------------------

    fn stvren(&self) -> bool {
        self.cfg.get("STVREN") != Some(0)
    }

    /// TOSL (k = 0) or TOSH (k = 1): the top entry; with an empty stack 0 if the stack Reset is enabled and the
    /// contents of entry 0Fh if not (DS40002343F Fig. 9-14 p.53).
    fn tos_byte(&self, k: usize) -> u8 {
        let sp = self.mem[self.a_stkptr] & 0x1F;
        let v = if sp == EMPTY {
            if self.stvren() { 0 } else { self.stack[15] }
        } else {
            self.stack[usize::from(sp & 15)]
        };
        (v >> (8 * k)) as u8
    }

    /// Stack depth for the front ends: 0 when empty.
    pub fn depth(&self) -> u32 {
        let sp = self.mem[self.a_stkptr] & 0x1F;
        if sp == EMPTY { 0 } else { u32::from(sp) + 1 }
    }

    pub fn tos(&self) -> u32 {
        u32::from(self.tos_byte(1)) << 8 | u32::from(self.tos_byte(0))
    }

    /// End (exclusive) of the part's linear data region (see `lin_end`), for the debugger's view of data memory.
    pub fn linear_end(&self) -> u32 {
        self.lin_end
    }

    /// Entry `i` of the hardware return stack (0 is the oldest; `depth()` entries are in use), for the front ends.
    pub fn stack_entry(&self, i: usize) -> u32 {
        u32::from(self.stack[i & 15])
    }

    fn set_pcon(&mut self, bits: u8) {
        if let Some(a) = self.a_pcon0 {
            self.mem[a] |= bits;
        }
    }

    /// CALL, CALLW and an interrupt: the stack pointer goes up, then the entry is written. The 17th push (pointer 10h)
    /// sets STKOVF and wraps onto entry 0, or resets the part when STVREN = 1 (9.5 p.52, Fig. 9-17 p.55).
    fn push(&mut self, v: u32) {
        let sp = self.mem[self.a_stkptr] & 0x1F;
        if (0x0F..EMPTY).contains(&sp) {
            self.set_pcon(0x80);
            if self.stvren() {
                self.stk_fault = Some(Reset::StackOverflow);
                return;
            }
        }
        if (0x0F..EMPTY).contains(&sp) {
            self.notes.insert("stack overflow with STVREN = 0: the data sheet describes only the 17th push; further pushes keep counting STKPTR, which reaches the empty marker 1Fh".into());
        }
        let n = (sp + 1) & 0x1F;
        self.stack[usize::from(n & 15)] = (v & 0x7FFF) as u16;
        self.entry_sp[usize::from(n & 15) + 1] = Some(u32::from(self.fsr(1)));
        self.entry_irq[usize::from(n & 15) + 1] = false;
        self.mem[self.a_stkptr] = n;
    }

    /// RETURN, RETLW and RETFIE. A pop of an empty stack sets STKUNF and resets the part when STVREN = 1; otherwise
    /// the model returns entry 0Fh and leaves the pointer alone (the data sheet does not say what the pointer does).
    fn pop(&mut self) -> u32 {
        let sp = self.mem[self.a_stkptr] & 0x1F;
        if sp == EMPTY {
            self.set_pcon(0x40);
            if self.stvren() {
                self.stk_fault = Some(Reset::StackUnderflow);
                return 0;
            }
            self.notes.insert("stack underflow with STVREN = 0: the stack pointer after it is not documented".into());
            return u32::from(self.stack[15]);
        }
        self.mem[self.a_stkptr] = (sp.wrapping_sub(1)) & 0x1F;
        u32::from(self.stack[usize::from(sp & 15)])
    }

    // ----- resets ----------------------------------------------------------------------------------------------

    /// A reset other than power-on: SFRs take their MCLR-column value (bits marked u, q, x or - are left alone), the
    /// PC is cleared and the stack is empty. Peripherals do not exist yet.
    fn do_reset(&mut self, kind: Reset) {
        self.catch_up();
        // the pins peripherals drive, which the Reset takes from them, and their levels
        self.log_tx_edges();
        let line = self.cycles.saturating_sub(1);
        let driven: Vec<(u8, u8)> = (0..self.pin_history.len())
            .map(|i| self.pin_history[i].back().map_or((0, 0), |&(_, s)| (s.periph & s.output, self.physical(i, self.cycles, s, line))))
            .collect();
        self.due = 0;
        self.entry_sp = [None; 17];
        self.entry_irq = [false; 17];
        self.sync_nvm(); // a write that ended before the Reset is done, not lost
        if kind == Reset::Software
            && let Some(a) = self.a_pcon0
        {
            self.mem[a] &= !0x04; // nRI = 0 (DS40002343F RESET p.603)
        }
        for i in 0..self.mclr.len() {
            let (a, set, clr) = self.mclr[i];
            self.mem[a] = (self.mem[a] & !clr | set) & self.implemented[a] | self.ones[a];
        }
        // Table 10-4 (DS40002343F p.76): a watchdog time-out clears TO and RWDT; as on the Q10 the table, not the prose, decides
        // (`[A91]`): a window violation only clears WDTWV.
        match kind {
            Reset::Wdt => {
                self.flags(NTO, 0);
                if let Some(a) = self.a_pcon0 {
                    self.mem[a] &= !0x10;
                }
            }
            Reset::WdtWindow => {
                if let Some(a) = self.a_pcon0 {
                    self.mem[a] &= !0x20;
                }
            }
            _ => {}
        }
        self.wdt_reset_regs();
        self.reset_clock();
        self.mem[self.a_stkptr] = EMPTY;
        if let Some(t) = self.t0.as_mut() {
            (t.cnt, t.pre, t.post, t.last) = (0, 0, 0, self.cycles);
            self.mem[t.l] = 0;
        }
        // Timer1 keeps its count in every reset but POR (TMRxL/H MCLR column u); Timer2/4/6 clear T2TMR (MCLR column 0).
        for t in &mut self.t1 {
            (t.pre, t.last) = (0, self.cycles);
        }
        for t in &mut self.t2 {
            (t.cnt, t.pre, t.post, t.last) = (0, 0, 0, self.cycles);
        }
        for c in &mut self.cmps {
            (c.out, c.scan) = (false, self.cycles);
        }
        // a Reset clears CLCxCON and CLCxPOL.POL and leaves the selections and gates (DS40002343F 30.3 p.374, 30.8.3 p.378);
        // CLCSELECT is 0 again. The table of MCLR values above did the registers that are not banked.
        for c in &mut self.clcs {
            (c.on, c.q, c.clk, c.out) = (false, false, false, false);
            if let Some(b) = c.bank.as_mut() {
                (b[0], b[1]) = (0, b[1] & !0x80);
            }
        }
        if let Some(a) = self.clc_data {
            self.mem[a] = 0;
        }
        for k in &mut self.cwgs {
            k.c.disable();
            k.c.inp = false;
            k.c.load_buffers(&self.mem);
            (k.on, k.out, k.pend) = (false, [false; 4], [None; 4]);
        }
        (self.clc_scan, self.clc_ring) = (self.cycles, false);
        self.clc_window();
        for c in &mut self.ccps {
            (c.out, c.clear_at, c.edges, c.scan) = (false, None, 0, self.cycles);
            self.mem[c.con] &= !0x20;
        }
        if let Some(a) = self.a_fvr {
            // the MCLR column leaves FVRRDY (q) alone: it follows FVREN, or stays 1
            self.mem[a] = self.mem[a] & !0x40 | if self.fvr_always { 0x40 } else { (self.mem[a] >> 1) & 0x40 };
        }
        if let Some(n) = self.nvm.as_mut() {
            n.reset(&mut self.mem);
        }
        if let Some(a) = self.adc.as_mut() {
            a.reset(); // a conversion in flight is lost; ADRES is a register with a reset value
        }
        for u in &mut self.uarts {
            (u.tsr_end, u.pending, u.rx_cur, u.asleep) = (None, None, None, false);
            u.reset_pins();
            u.fifo.clear();
            u.bits(&mut self.mem);
        }
        self.mssps.iter_mut().for_each(Mssp::abort);
        if let Some(h) = self.clb.as_mut() {
            let (cfg, family) = (h.clb.cfg.clone(), h.clb.family);
            h.clb = Clb::new(family, self.cycles * 4);
            h.clb.cfg = cfg;
        }
        self.uart_scan = self.cycles;
        self.pin_history = (0..self.ports.len()).map(|i| VecDeque::from([(self.cycles, self.pin_state(i, self.cycles))])).collect();
        for (i, (mask, was)) in driven.into_iter().enumerate() {
            let is = self.physical(i, self.cycles, self.pin_history[i][0].1, line);
            self.log_pins(i, self.cycles, (was ^ is) & mask, is);
        }
        self.pps_seq = 0;
        self.ioc_at = self.cycles; // the pins are not watched during a Reset
        self.pc = self.reset_vector;
        self.sleeping = false;
        self.no_irq = false;
        self.irq_new = false;
        self.stk_fault = None;
        self.reset_req = None;
        if let Some(w) = self.wdt.as_mut() {
            (w.start, w.armed, w.was_on) = (self.cycles, false, false); // any Reset clears the watchdog (14.5)
        }
    }

    // ----- watchdog --------------------------------------------------------------------------------------------

    /// WDTE, WDTCPS, WDTCWS and WDTCCS from the configuration words, and the registers' values after a Reset `[A126]`.
    /// Windowed (DS40002343F 14.7.1-14.7.2 p.148-149): PS = WDTCPS (01011 when WDTCPS = 11111), WINDOW = WDTCWS, CS = WDTCCS
    /// (000 when 111); SEN = 0; a field the configuration fixes is read only. Single register (DS40001839E Register 10-1
    /// p.121, DS40002195E 14.6.1 p.105): PS = 01011 (2 s), SEN = 0, CS = 0.
    fn wdt_reset_regs(&mut self) {
        let Some(w) = self.wdt.as_mut() else { return };
        let (cps, cws, ccs) = (self.cfg.get("WDTCPS").unwrap_or(0x1F), self.cfg.get("WDTCWS").unwrap_or(7), self.cfg.get("WDTCCS").unwrap_or(7));
        (w.wdte, w.ps_fixed, w.win_fixed, w.cs_fixed) = (self.cfg.get("WDTE").unwrap_or(0) as u8, cps != 0x1F, cws != 7, ccs != 7);
        if self.wdt_simple {
            self.mem[w.con0] = 0x16 & self.implemented[w.con0];
        } else {
            let ps = if cps == 0x1F { 0x0B } else { cps as u8 };
            self.mem[w.con0] = ps << 1 & self.implemented[w.con0];
            let cs = if ccs == 7 { 0 } else { ccs as u8 };
            self.mem[w.con1] = (cs << 4 | cws as u8) & self.implemented[w.con1];
        }
    }

    /// WDTCON0 or WDTCON1 as `Wdt` expects them (the single-register WDT keeps CS in bit 7 of WDTCON: 1 is MFINTOSC).
    fn wdt_cons(&self) -> (u8, u8) {
        let w = self.wdt.as_ref().unwrap();
        let c0 = self.mem[w.con0];
        (c0, if self.wdt_simple { (c0 >> 7) << 4 } else { self.mem[w.con1] })
    }

    fn wdt_fosc(&mut self) {
        let f = self.board.effective_fosc_mhz();
        if let Some(w) = self.wdt.as_mut() {
            w.set_fosc(f, self.cycles);
        }
    }

    /// Awake: the watchdog is held clear while it is off, and a time-out resets the part.
    fn wdt_tick(&mut self) {
        if self.wdt.is_none() {
            return;
        }
        self.wdt_fosc();
        let (c0, c1) = self.wdt_cons();
        let now = self.cycles;
        let w = self.wdt.as_mut().unwrap();
        let on = w.on(c0);
        if !on || !w.was_on {
            (w.start, w.armed) = (now, false);
        }
        w.was_on = on;
        if on && now >= w.deadline(c0, c1) {
            self.reset_req.get_or_insert(Reset::Wdt);
        }
    }

    /// The cycle the watchdog times out while the part sleeps, when it counts in Sleep.
    fn wdt_sleep_deadline(&mut self) -> Option<u64> {
        self.wdt.as_ref()?;
        self.wdt_fosc();
        let (c0, c1) = self.wdt_cons();
        let w = self.wdt.as_ref().unwrap();
        w.on_sleep(c0).then(|| w.deadline(c0, c1))
    }

    /// Value of WDTPSL, WDTPSH or WDTTMR (`sub`) now (DS40002343F 14.7.3-14.7.5 p.150-152).
    fn wdt_value(&mut self, sub: u8) -> u8 {
        self.wdt_fosc();
        let (c0, c1) = self.wdt_cons();
        let (w, now) = (self.wdt.as_ref().unwrap(), self.cycles);
        let psc = (w.clocks(now, c1) & ((1u64 << Wdt::n(c0)) - 1)) as u32;
        match sub {
            wdt::PSL => psc as u8,
            wdt::PSH => (psc >> 8) as u8,
            _ => w.window_value(now, c0, c1) << 3 | u8::from(w.armed) << 2 | (psc >> 16) as u8 & 3,
        }
    }

    /// A write to WDTCON0 / WDTCON1 / WDTCON: read-only fields keep their value and the watchdog is cleared (14.5). The other
    /// watchdog registers are read only.
    fn wdt_write(&mut self, a: usize, v: u8) {
        let Some(w) = self.wdt.as_mut() else { return };
        let v = v & self.implemented[a];
        if a == w.con0 {
            let keep = if w.ps_fixed { 0x3E } else { 0 };
            self.mem[a] = v & !keep | self.mem[a] & keep;
        } else if a == w.con1 {
            let keep = if w.cs_fixed { 0x70 } else { 0 } | if w.win_fixed { 0x07 } else { 0 };
            self.mem[a] = v & !keep | self.mem[a] & keep;
            if self.mem[a] >> 4 & 7 > 1 {
                self.notes.insert("WDTCS selects a clock the simulator does not model (EXTOSC, SOSC or reserved): the watchdog runs from LFINTOSC".into());
            }
        } else {
            return;
        }
        (w.start, w.armed) = (self.cycles, false);
    }

    /// CLRWDT. A valid one clears the watchdog; in the windowed WWDT one in the closed window, or not armed by a read of
    /// WDTCON0, is a window violation and resets the part (14.4, 14.5.1 p.146-147). Nothing happens while the watchdog is off.
    fn wdt_clear(&mut self) {
        if self.wdt.is_none() {
            return;
        }
        self.wdt_fosc();
        let (c0, c1) = self.wdt_cons();
        let now = self.cycles;
        let w = self.wdt.as_mut().unwrap();
        if !w.on(c0) {
            return;
        }
        if !self.wdt_simple && w.violation(now, c0, c1) {
            self.reset_req.get_or_insert(Reset::WdtWindow);
        } else {
            (w.start, w.armed) = (now, false);
        }
    }

    // ----- program memory --------------------------------------------------------------------------------------

    /// The 14-bit word at word address `at`.
    #[inline]
    pub fn fetch(&self, at: u32) -> u16 {
        let a = 2 * (at % self.words) as usize;
        (u16::from(self.prog[a]) | u16::from(self.prog[a + 1]) << 8) & 0x3FFF
    }

    #[inline]
    fn inc_pc(&self, pc: u32) -> u32 {
        (pc + 1) % self.words
    }

    // ----- interrupts ------------------------------------------------------------------------------------------

    /// An enabled flag in PIE0/PIR0, or in another group with PEIE set (Fig. 12-1 p.110).
    fn enabled_flag(&self) -> bool {
        let peie = self.mem[self.a_intcon] & 0x40 != 0;
        self.irq.iter().enumerate().any(|(n, &(r, e))| (n == 0 || peie) && self.mem[r] & self.mem[e] != 0)
    }

    /// Take the interrupt if one is pending and GIE is set: GIE cleared, PC pushed, context saved in the shadow
    /// registers, PC = the vector (12.5 p.110-111, 12.9 p.113). The two cycles are the forced NOPs of Fig. 12-2 p.112.
    /// `cost` is 2, or 1 after a 2-cycle instruction of a request that arrived while running (`[A108]`).
    fn interrupt(&mut self, cost: u64) -> bool {
        if self.mem[self.a_intcon] & 0x80 == 0 || self.no_irq || !self.enabled_flag() {
            return false;
        }
        self.mem[self.a_intcon] &= !0x80;
        self.doze_roi();
        let before = self.mem[self.a_stkptr];
        self.push(self.pc);
        if self.mem[self.a_stkptr] != before {
            let level = usize::from(self.mem[self.a_stkptr] & 15) + 1; // where push() noted this level
            self.entry_irq[level] = true;
        }
        let st = self.a_status;
        let src = [st, self.a_wreg, self.a_bsr, self.a_pclath, 4, 5, 6, 7];
        for (i, &s) in src.iter().enumerate() {
            let v = self.mem[s];
            self.mem[self.shad[i]] = if i == 0 { v & 0x07 } else { v } & self.implemented[self.shad[i]];
        }
        self.pc = self.vector;
        self.cycles += cost;
        true
    }

    /// RETFIE restores what the interrupt saved; TO and PD keep their current values.
    fn restore_context(&mut self) {
        let st = self.a_status;
        let dst = [st, self.a_wreg, self.a_bsr, self.a_pclath, 4, 5, 6, 7];
        for (i, &d) in dst.iter().enumerate() {
            let v = self.mem[self.shad[i]];
            self.mem[d] = if i == 0 { self.mem[st] & 0x18 | v & 0x07 } else { v & self.implemented[d] };
        }
    }

    /// The CPU is halted (Sleep or Idle): the PC stays at the next instruction, so a breakpoint there is not reached anew.
    pub fn asleep(&self) -> bool {
        self.sleeping
    }

    /// Asleep with nothing that can wake the part (no watchdog or peripheral is modelled yet).
    pub fn sleep_dead(&self) -> bool {
        // a pin the stimulus has yet to change can raise an IOC or INT flag
        if !self.sleeping || self.enabled_flag_any() || self.wdt_counts_in_sleep() {
            return false;
        }
        if self.idle {
            // any peripheral may still raise a flag: dead only with no interrupt enabled
            return self.irq.iter().all(|&(_, e)| self.mem[e] == 0) && !self.uarts.iter().any(Uart::busy) && !self.mssps.iter().any(Mssp::busy) && !self.adc.as_ref().is_some_and(Adc::busy);
        }
        self.next_spi_client().is_none() && self.drive.next_after(self.cycles).is_none() && self.cwg_sleep_deadline() == u64::MAX && !self.analog.iter().any(|e| e.0 > self.cycles) && !self.pin_history.iter().any(|h| h.back().is_some_and(|e| e.0 > self.cycles))
    }

    /// Fosc and Fosc/4 are stopped: asleep, and not in Idle.
    fn fosc_off(&self) -> bool {
        self.sleeping && !self.idle
    }

    /// The watchdog is on in Sleep (WDTE = 3, or 1 with SEN): it will wake the part.
    fn wdt_counts_in_sleep(&self) -> bool {
        self.wdt.as_ref().is_some_and(|w| w.on_sleep(self.mem[w.con0]))
    }

    /// Some interrupt enable bit (PIE) is set.
    fn enabled_irq_any(&self) -> bool {
        self.irq.iter().any(|&(_, e)| self.mem[e] != 0)
    }

    /// A PIE & PIR bit pair is set (the wake-up condition; GIE and PEIE do not matter, 12.7 p.113).
    fn enabled_flag_any(&self) -> bool {
        self.irq.iter().any(|&(r, e)| self.mem[r] & self.mem[e] != 0)
    }

    // ----- execution -------------------------------------------------------------------------------------------

    /// Execute one instruction (or take one interrupt); returns the cycles it took (also added to `self.cycles`).
    /// A data address a peripheral model reads or writes: an SFR outside the core registers (bank offsets 00h-0Bh, see
    /// `phys`) and the return stack registers.
    fn model_reg(&self, a: usize) -> bool {
        self.is_sfr[a] && a & 0x7F >= 0x0C && a != self.a_stkptr && a != self.a_tos && a != self.a_tos + 1
    }

    /// The end-of-instruction sync of every model. With `lazy` it is skipped while the cycle is before `due`: no model can
    /// change a register, a flag, a pin or a log sooner (`next_due`). `rd` and `wr` call `catch_up` before they touch a
    /// model register and reset `due` after a write, so a skipped span never sees a register value it did not have.
    /// `PICSIM_CHECK_LAZY=1` checks every skip against a full sync of a copy and panics on a difference.
    fn tick(&mut self) {
        if self.lazy && !self.sleeping && self.cycles < self.due {
            if crate::periph::check_lazy() {
                self.check_skip();
            }
            self.owed = Some(self.cycles);
            return;
        }
        self.owed = None;
        self.sync_timers();
        self.wdt_tick();
        self.due = if self.lazy { self.next_due(false) } else { 0 };
    }

    /// Bring the models to the last skipped end-of-instruction sync, if there is one.
    fn catch_up(&mut self) {
        if let Some(t) = self.owed.take() {
            let now = self.cycles;
            self.cycles = t;
            self.sync_timers();
            self.wdt_tick();
            self.cycles = now;
        }
    }

    /// End of a lazy run: the models are brought to the last instruction boundary.
    pub fn settle(&mut self) {
        self.catch_up();
        self.lazy = crate::periph::check_lazy();
        self.due = 0;
    }

    /// The first cycle after now at which some model may change what the CPU or the outside sees: a timer overflow,
    /// compare or period match, the end of a PWM pulse, a stimulus pin change, the end of an EEPROM write, a watchdog
    /// time-out. Early is always safe (it only costs a sync); the next cycle while a model is mid-way through something it
    /// follows cycle by cycle (a serial transfer, a conversion, the CLB, a board).
    fn next_due(&self, idle: bool) -> u64 {
        let now = self.cycles;
        let soon = now + 1;
        if (self.sleeping && !idle)
            || self.reset_req.is_some()
            || self.stk_fault.is_some()
            || self.pin_history.iter().any(|h| h.back().is_some_and(|e| e.0 > now))
            || self.uarts.iter().any(|u| self.mem[u.rcsta] & 0x90 == 0x90)
            || !self.board.is_empty()
            || self.clb.as_ref().is_some_and(|h| self.mem[h.con] & 0x80 != 0)
            || self.uarts.iter().any(Uart::busy)
            || self.mssps.iter().any(Mssp::busy)
            || self.pwms.iter().any(|p| p.enabled(&self.mem))
            || self.pwmqs.iter().any(|p| p.enabled_regs(&self.mem))
            || self.adc.as_ref().is_some_and(Adc::busy)
            || self.clc_ring
            || self.cwg_active()
        {
            return soon;
        }
        let mut due = u64::MAX;
        let mut at = |c: u64| due = due.min(c.max(soon));
        if let Some(t) = self.drive.next_after(now) {
            at(t);
        }
        if let Some(d) = self.nvm.as_ref().and_then(Nvm16::deadline) {
            at(d);
        }
        if let Some(e) = self.analog.get(self.analog.partition_point(|e| e.0 <= now)) {
            at(e.0);
        }
        for c in &self.ccps {
            if let Some(q) = c.clear_at {
                at(q);
            }
        }
        if let Some(w) = &self.wdt {
            let (c0, c1) = self.wdt_cons();
            if w.on(c0) {
                at(if w.was_on { w.deadline(c0, c1) } else { soon });
            }
        }
        // The cycle at which `clocks` prescaled clocks have passed after `last`, with `ticks` timer ticks a cycle.
        let when = |last: u64, pre: u64, sh: u32, clocks: u64, ticks: u64| last + ((clocks << sh) - pre).div_ceil(ticks);
        if let Some(t) = &self.t0 {
            let (c0, c1) = (self.mem[t.c0], self.mem[t.c1]);
            if c0 & 0x80 != 0 && c1 >> 5 == 2 {
                let d = if c0 & 0x10 != 0 { 65536 - u64::from(t.cnt) } else { u64::from(self.mem[t.h].wrapping_sub(t.cnt as u8)) + 1 };
                at(when(t.last, t.pre, u32::from(c1 & 15), d, 1));
            }
        }
        for t in &self.t1 {
            let con = self.mem[t.con];
            let ticks = match t.clk {
                Some(c) => match self.mem[c] & 0x1F {
                    1 => 1,
                    2 => 4,
                    _ => 0,
                },
                None => match con >> 6 {
                    0 => 1,
                    1 => 4,
                    _ => 0,
                },
            };
            if con & 1 == 0 || ticks == 0 {
                continue; // off, or on a pin (its edges are stimulus changes, counted above)
            }
            let mut d = 65536 - u64::from(t.cnt);
            for c in &self.ccps {
                if c.en(&self.mem) && matches!(c.mode(&self.mem), 1 | 2 | 8 | 9 | 10 | 11) && ccp16::timer_of(self.ccptmrs, &self.mem, c.n, false) == t.n {
                    d = d.min(u64::from(c.ccpr(&self.mem).wrapping_sub(t.cnt)).max(1));
                }
            }
            at(when(t.last, t.pre, u32::from((con >> 4) & 3), d, ticks));
        }
        for t in &self.t2 {
            let con = self.mem[t.con];
            let (on, cs, sh) = match t.clk {
                Some(c) => (con & 0x80 != 0, self.mem[c] & 15, u32::from((con >> 4) & 7)),
                None => (con & 4 != 0, 1, 2 * u32::from(con & 3)),
            };
            if on && (cs == 1 || cs == 2) {
                // the clock that brings TMRx to PRx: a CCP PWM pulse starts there (`ccp16::period_sets`), the flag one
                // clock later at the reset
                let d = u64::from(self.mem[t.pr].wrapping_sub(t.cnt)).max(1);
                at(when(t.last, t.pre, sh, d, if cs == 2 { 4 } else { 1 }));
            }
        }
        due
    }

    /// `PICSIM_CHECK_LAZY`: a skipped sync must change nothing. A copy of the part is synced now and compared with the
    /// part (the timer registers, which a read computes, are left out).
    fn check_skip(&self) {
        let mut c = self.clone();
        c.catch_up();
        let before = (c.mem.clone(), c.irq_new, c.tx.total(), (c.spi_log.total(), c.pin_log.total()), c.i2c_log.total(), c.ccps.iter().map(|x| x.out).collect::<Vec<_>>(), c.clcs.iter().map(|x| (x.on, x.q, x.clk, x.out)).collect::<Vec<_>>());
        c.sync_timers();
        c.wdt_tick();
        for a in 0..c.mem.len() {
            if before.0[a] != c.mem[a] && !c.tmr_reg[a] {
                panic!("lazy sync: skipping at cycle {} (due {}) missed a change of {} ({a:#06X}): {:#04X} -> {:#04X}", self.cycles, self.due, c.names[a].as_deref().unwrap_or("?"), before.0[a], c.mem[a]);
            }
        }
        let after = (c.irq_new, c.tx.total(), (c.spi_log.total(), c.pin_log.total()), c.i2c_log.total(), c.ccps.iter().map(|x| x.out).collect::<Vec<_>>(), c.clcs.iter().map(|x| (x.on, x.q, x.clk, x.out)).collect::<Vec<_>>());
        assert!((before.1, before.2, before.3, before.4, before.5, before.6) == after && c.reset_req == self.reset_req, "lazy sync: skipping at cycle {} (due {}) missed a flag, a serial byte, a CCP output, a CLC or a reset", self.cycles, self.due);
    }

    pub fn step(&mut self) -> u32 {
        self.osc_poll();
        self.board.clock_changed(self.cycles);
        self.wdt_fosc();
        let n = self.step_core();
        if crate::periph::check_lazy() {
            // Check mode: every step predicts and checks its skip (`tick`), then syncs anyway, so a test that steps by
            // hand sees what it always saw.
            self.catch_up();
        }
        self.ioc_scan();
        self.board_poll();
        self.note_entry(); // after the instruction, so a run that stops at a routine's first instruction has it noted
        n
    }

    /// At a routine's first instruction (`entry_watch`): notes FSR1 for the current return-stack level (`entry_sp`). After
    /// each instruction, and when the list is set (`Machine16::load_debug`, a Reset).
    pub fn note_entry(&mut self) {
        if !self.entry_watch.is_empty() && self.entry_watch.binary_search(&self.pc).is_ok() {
            // The level push() notes a call at: 0 with the return stack empty, else STKPTR (its low 4 bits) plus one.
            let level = if self.depth() == 0 { 0 } else { usize::from(self.mem[self.a_stkptr] & 15) + 1 };
            self.entry_sp[level] = Some(u32::from(self.fsr(1)));
        }
    }

    /// The end of a dead band that the HFINTOSC times in Sleep.
    fn cwg_sleep_deadline(&self) -> u64 {
        self.cwgs.iter().filter(|k| self.mem[k.c.clk] & 1 != 0).flat_map(|k| k.pend.iter().flatten()).map(|p| p.0).min().unwrap_or(u64::MAX)
    }

    /// `adv` cycles of a Sleep or Idle, cut at the end of the run under way (`sleep_horizon`); at least one.
    fn to_horizon(&self, adv: u64) -> u64 {
        adv.min(self.sleep_horizon.saturating_sub(self.cycles)).max(1)
    }

    fn step_core(&mut self) -> u32 {
        let start = self.cycles;
        if self.sleeping {
            let wdt_wake = self.wdt_sleep_deadline().is_some_and(|d| self.cycles >= d);
            if self.enabled_flag_any() || wdt_wake {
                self.sleeping = false;
                if let Some(w) = self.wdt.as_mut() {
                    (w.start, w.armed) = (self.cycles, false); // leaving Sleep clears the watchdog again
                }
                if wdt_wake && !self.enabled_flag_any() {
                    // a time-out in Sleep is no Reset: the part runs on with TO = PD = 0 (14.6 p.147); the single-register WDT also
                    // clears RWDT (DS40002195E 14.5 p.104), the windowed one leaves PCON0 alone (Table 10-4) `[A126]`
                    self.flags(NPD | NTO, 0);
                    if self.wdt_simple && let Some(a) = self.a_pcon0 {
                        self.mem[a] &= !0x10;
                    }
                }
                if self.idle && self.enabled_flag_any() {
                    self.doze_roi(); // the interrupt that ends Idle restores full speed
                }
                // in Idle no clock stopped, so nothing is owed
                let slept = if self.idle { 0 } else { self.cycles - self.sleep_at };
                if let Some(a) = self.adc.as_mut() {
                    a.shift(slept); // only the ADCRC clock runs in Sleep and it is not modelled: the conversion waits
                }
                self.mssps.iter_mut().for_each(|q| q.shift(slept)); // the module's clock stopped
                for u in self.uarts.iter_mut().filter(|_| !self.idle) {
                    u.sleep(false, slept);
                    u.bits(&mut self.mem); // RCIDL, TRMT and the rest are current at once
                }
                self.no_irq = true; // the instruction after SLEEP runs first
            } else if self.idle {
                // The peripherals run, a cycle at a time. The watchdog is not ticked: a time-out wakes instead of resetting.
                // With `lazy` it jumps to the next cycle a model may change something (`next_due`).
                let adv = if self.lazy && self.enabled_irq_any() { self.next_due(true).saturating_sub(self.cycles).clamp(1, 1 << 16) } else { 1 };
                self.cycles += self.to_horizon(adv);
                self.due = self.cycles; // nothing happens before it
                self.sync_timers();
                return 1;
            } else {
                // Jump to the next thing that can wake the part instead of stepping every cycle of a long Sleep: the watchdog
                // time-out, the next change the stimulus makes (an interrupt-on-change or INT edge, and the only clock of a
                // Timer0/Timer1 counting in Sleep, `park_timers`), the end of a data EEPROM write (NVMIF). Fosc/4 is stopped,
                // so nothing else moves. A UART still receiving is stepped cycle by cycle; with nothing pending
                // (`sleep_dead`) the step stays one cycle and the run stops.
                let mut adv = 1;
                if !self.uarts.iter().any(|u| !u.rx_in.is_empty() || u.rx_cur.is_some()) {
                    let wdt = self.wdt_sleep_deadline().unwrap_or(u64::MAX);
                    let next = self.drive.next_after(self.cycles).unwrap_or(u64::MAX);
                    let nvm = self.nvm.as_ref().and_then(Nvm16::deadline).unwrap_or(u64::MAX);
                    let pins = self.pin_history.iter().filter_map(|h| h.back().map(|e| e.0)).filter(|&t| t > self.cycles).min().unwrap_or(u64::MAX);
                    let analog = self.analog.get(self.analog.partition_point(|e| e.0 <= self.cycles)).map_or(u64::MAX, |e| e.0);
                    let spi = self.next_spi_client().unwrap_or(u64::MAX);
                    let d = wdt.min(next).min(nvm).min(pins).min(analog).min(spi).min(self.cwg_sleep_deadline());
                    if d != u64::MAX {
                        adv = d.saturating_sub(self.cycles).max(1);
                    }
                }
                let adv = self.to_horizon(adv);
                self.cycles += adv;
                self.park_timers(); // Fosc/4 does not run in Sleep
                for k in self.cwgs.iter_mut().filter(|k| self.mem[k.c.clk] & 1 == 0) {
                    k.pend.iter_mut().flatten().for_each(|p| p.0 += adv); // nor does Fosc: the dead band stands still (26.3 p.309)
                }
                self.sync_cmps(); // the comparators run in Sleep (DS40002519D 34.9)
                self.sync_logic(); // and so do the logic cells and the CWG (DS40002343F 30.5 p.374, 26.12 p.314)
                if self.clc_active() || self.cwg_active() {
                    self.publish_pins();
                }
                self.sync_nvm(); // the EEPROM write has its own timer `[A117]`
                self.sync_spi_clients(); // clocked from outside (DS40002343F 31.2.6)
                let mut ev = Vec::new();
                for u in &mut self.uarts {
                    u.rx(&mut self.mem, self.cycles, &mut ev); // the stimulus goes on; the receiver is off
                }
                return 1;
            }
        }
        // [A108] A request that a peripheral made pending while the program was running lets the instruction already
        // fetched at the return address finish; the PC stacked is the one after it, and the vector is reached 3 cycles
        // after that instruction started (MDB; Fig. 12-2 p.112 shows the fetched instruction executing before the two
        // NOPs). MDB also steps over the two as one step: STEPI from that instruction stops at the vector, and a
        // breakpoint at the stacked PC is not hit first. A request that was already pending (GIE just set by BSF or
        // RETFIE) or that software made pending is taken at once (`[A104]`, MDB: `tests/probe/sw_pending.S`).
        let fresh = std::mem::take(&mut self.irq_new) && self.enabled_flag();
        self.irq_new_by.clear();
        if fresh && self.mem[self.a_intcon] & 0x80 != 0 && !self.no_irq {
            self.doze_roi(); // the prefetched instruction already runs at full speed (11.1.2 p.140)
            self.run_one();
            self.catch_up();
            self.sync_timers();
            self.due = 0;
            // 2 cycles of entry after a 1-cycle instruction, 1 after a 2-cycle one (a longer one is counted as 2).
            // The instruction may have dropped the request (GIE, PIE or the flag cleared) or asked for a reset.
            let cost = if self.cycles - start >= 2 { 1 } else { 2 };
            if self.reset_req.is_none() && self.stk_fault.is_none() {
                self.interrupt(cost);
            }
        } else if !self.interrupt(2) {
            self.run_one();
        }
        self.tick();
        if let Some(k) = self.stk_fault.or(self.reset_req) {
            self.do_reset(k);
        }
        (self.cycles - start) as u32
    }

    /// Fetch and execute one instruction.
    fn run_one(&mut self) {
        self.no_irq = false;
        let doze = self.doze_ratio();
        let c0 = self.cycles;
        let w = self.fetch(self.pc);
        let at = self.pc;
        self.pc = self.inc_pc(self.pc);
        if self.pc < at {
            self.wrap_note(at);
        }
        self.cycles += 1;
        self.icount += 1;
        self.extra = 0;
        self.flash_cycle = false;
        self.exec(w);
        self.cycles += self.extra + u64::from(self.flash_cycle);
        // Doze: the CPU runs one instruction cycle in N and the peripherals go on at the system clock (DS40001897C 11.1 p.139),
        // so an instruction of c cycles takes c * N peripheral cycles `[A171]`.
        if doze > 1 {
            self.cycles += (self.cycles - c0) * (doze - 1);
        }
    }

    /// N of the 1:N ratio the CPU runs at: 1 unless CPUDOZE.DOZEN is set, else 2 << DOZE<2:0> (1:2 ... 1:256).
    fn doze_ratio(&self) -> u64 {
        match self.a_cpudoze {
            Some(a) if self.mem[a] & 0x40 != 0 => 2 << (self.mem[a] & 7),
            _ => 1,
        }
    }

    /// Entering the interrupt service routine with ROI set clears DOZEN: the CPU is at full speed again.
    fn doze_roi(&mut self) {
        if let Some(a) = self.a_cpudoze && self.mem[a] & 0x20 != 0 {
            self.mem[a] &= !0x40;
        }
    }

    /// The PC ran off the last word of program memory and wrapped to 0 (C3): usually a program that does not end in a loop.
    #[cold]
    fn wrap_note(&mut self, at: u32) {
        self.notes.insert(format!("the PC ran past the end of program memory at {at:04X} and wrapped to 0000"));
    }

    fn skip(&mut self) {
        self.pc = self.inc_pc(self.pc);
        self.extra += 1;
    }

    fn jump(&mut self, pc: u32) {
        self.pc = pc % self.words;
        self.extra += 1;
    }

    /// Store a byte-oriented result: W when d = 0, else the file register.
    fn put(&mut self, t: Tgt, d: bool, v: u8, alu: bool) {
        if d { self.wr(t, v, alu) } else { self.set_w(v) }
    }

    /// An instruction with a literal and/or W operand that returns through the shared flag logic.
    fn exec(&mut self, w: u16) {
        let wv = u32::from(w);
        let d = w & 0x80 != 0;
        let f = wv & 0x7F;
        match w >> 12 {
            0 => match w >> 8 {
                0x00 => self.misc(w),
                0x01 => {
                    match (w >> 6) & 3 {
                        0 => {
                            self.set_w(0); // CLRW
                            self.flags(Z, Z);
                        }
                        1 if !self.bsr5 => self.mem[self.a_bsr] = (w & 0x3F) as u8 & self.implemented[self.a_bsr], // MOVLB
                        1 => {
                            self.notes.insert(format!("undefined opcode {w:#06x} (MOVLB of the 6-bit-BSR parts)"));
                        }
                        _ => {
                            let t = self.file(f); // CLRF
                            self.wr(t, 0, true);
                            self.flags(Z, Z);
                        }
                    }
                }
                op => {
                    let t = self.file(f);
                    let a = self.rd(t);
                    let wr = self.w();
                    match op {
                        0x02 => {
                            let (r, fl) = add8(a, !wr, 1); // SUBWF: f - W
                            self.put(t, d, r, true);
                            self.flags(C | DC | Z, fl);
                        }
                        0x03 | 0x0A => {
                            let r = if op == 0x03 { a.wrapping_sub(1) } else { a.wrapping_add(1) }; // DECF, INCF
                            self.put(t, d, r, true);
                            self.flags(Z, z(r));
                        }
                        0x04 | 0x05 | 0x06 => {
                            let r = match op {
                                0x04 => a | wr,
                                0x05 => a & wr,
                                _ => a ^ wr,
                            };
                            self.put(t, d, r, true);
                            self.flags(Z, z(r));
                        }
                        0x07 => {
                            let (r, fl) = add8(a, wr, 0); // ADDWF
                            self.put(t, d, r, true);
                            self.flags(C | DC | Z, fl);
                        }
                        0x08 => {
                            self.put(t, d, a, true); // MOVF
                            self.flags(Z, z(a));
                        }
                        0x09 => {
                            let r = !a; // COMF
                            self.put(t, d, r, true);
                            self.flags(Z, z(r));
                        }
                        0x0B | 0x0F => {
                            let r = if op == 0x0B { a.wrapping_sub(1) } else { a.wrapping_add(1) }; // DECFSZ, INCFSZ
                            self.put(t, d, r, false);
                            if r == 0 {
                                self.skip();
                            }
                        }
                        0x0C => {
                            let r = a >> 1 | self.carry() << 7; // RRF
                            self.put(t, d, r, true);
                            self.flags(C, a & 1);
                        }
                        0x0D => {
                            let r = a << 1 | self.carry(); // RLF
                            self.put(t, d, r, true);
                            self.flags(C, a >> 7);
                        }
                        _ => {
                            let r = a.rotate_left(4); // 0x0E SWAPF
                            self.put(t, d, r, false);
                        }
                    }
                }
            },
            1 => {
                // BCF, BSF, BTFSC, BTFSS
                let t = self.file(f);
                let b = ((wv >> 7) & 7) as u8;
                let a = self.rd(t);
                match (w >> 10) & 3 {
                    0 => self.wr(t, a & !(1 << b), false),
                    1 => self.wr(t, a | 1 << b, false),
                    2 => {
                        if a >> b & 1 == 0 {
                            self.skip();
                        }
                    }
                    _ => {
                        if a >> b & 1 != 0 {
                            self.skip();
                        }
                    }
                }
            }
            2 => {
                // CALL (bit 11 = 0), GOTO (bit 11 = 1): PC[10:0] = k, PC[14:11] = PCLATH[6:3] (pp.597, 599)
                let to = u32::from(self.mem[self.a_pclath] & 0x78) << 8 | (wv & 0x7FF);
                if w & 0x0800 == 0 {
                    self.push(self.pc);
                }
                self.jump(to);
            }
            _ => self.lit(w),
        }
    }

    /// The group with opcode bits 13:12 = 11: literal operations, shifts, BRA, RETLW, ADDFSR, MOVLP, MOVIW/MOVWI k[n].
    fn lit(&mut self, w: u16) {
        let wv = u32::from(w);
        let d = w & 0x80 != 0;
        let k = (w & 0xFF) as u8;
        let wr = self.w();
        match (w >> 8) & 0xF {
            0x0 => self.set_w(k), // MOVLW
            0x1 => {
                if w & 0x80 == 0 {
                    // ADDFSR n, k
                    let n = usize::from(w >> 6 & 1);
                    let v = self.fsr(n).wrapping_add(sext(wv & 0x3F, 6) as u16);
                    self.set_fsr(n, v);
                } else {
                    self.mem[self.a_pclath] = (w & 0x7F) as u8 & self.implemented[self.a_pclath]; // MOVLP
                }
            }
            0x2 | 0x3 => {
                let to = (self.pc as i32 + sext(wv & 0x1FF, 9)) as u32; // BRA: PC + 1 + k, PC is already PC + 1
                self.jump(to);
            }
            0x4 => {
                let to = self.pop(); // RETLW
                self.set_w(k);
                self.jump(to);
            }
            0x5 | 0x6 | 0x7 => {
                // LSLF, LSRF, ASRF: C and Z only (Table 41-3 p.592)
                let t = self.file(wv & 0x7F);
                let a = self.rd(t);
                let (r, c) = match (w >> 8) & 0xF {
                    0x5 => (a << 1, a >> 7),
                    0x6 => (a >> 1, a & 1),
                    _ => ((a >> 1) | (a & 0x80), a & 1),
                };
                self.put(t, d, r, true);
                self.flags(C | Z, c | z(r));
            }
            0xB | 0xD => {
                // SUBWFB (f - W - borrow), ADDWFC
                let t = self.file(wv & 0x7F);
                let a = self.rd(t);
                let (r, fl) = if (w >> 8) & 0xF == 0xB { add8(a, !wr, self.carry()) } else { add8(a, wr, self.carry()) };
                self.put(t, d, r, true);
                self.flags(C | DC | Z, fl);
            }
            0x8 | 0x9 | 0xA => {
                let r = match (w >> 8) & 0xF {
                    0x8 => wr | k,
                    0x9 => wr & k,
                    _ => wr ^ k,
                };
                self.set_w(r);
                self.flags(Z, z(r));
            }
            0xC => {
                let (r, fl) = add8(k, !wr, 1); // SUBLW: k - W
                self.set_w(r);
                self.flags(C | DC | Z, fl);
            }
            0xE => {
                let (r, fl) = add8(wr, k, 0); // ADDLW
                self.set_w(r);
                self.flags(C | DC | Z, fl);
            }
            _ => {
                // 0xF: MOVIW k[n] (bit 7 = 0), MOVWI k[n] (bit 7 = 1)
                let n = usize::from(w >> 6 & 1);
                let t = self.target_of(self.fsr(n).wrapping_add(sext(wv & 0x3F, 6) as u16));
                if w & 0x80 == 0 {
                    let v = self.rd(t);
                    self.set_w(v);
                    self.flags(Z, z(v));
                } else {
                    self.wr(t, wr, false);
                }
            }
        }
    }

    /// The instructions with opcode bits 13:8 = 000000 (the byte at 0x00..=0xFF).
    fn misc(&mut self, w: u16) {
        if w & 0x80 != 0 {
            let t = self.file(u32::from(w & 0x7F)); // MOVWF
            let v = self.w();
            self.wr(t, v, false);
            return;
        }
        match w {
            0x0000 => {}                                 // NOP
            0x0001 => self.reset_req = Some(Reset::Software), // RESET
            0x0008 | 0x0009 => {
                let to = self.pop(); // RETURN, RETFIE
                if w == 0x0009 {
                    self.mem[self.a_intcon] |= 0x80;
                    self.restore_context();
                    if let Some(a) = self.a_cpudoze && self.mem[a] & 0x10 != 0 {
                        self.mem[a] |= 0x40; // DOE: the CPU goes back to the reduced rate
                    }
                }
                self.jump(to);
            }
            0x000A => {
                let to = u32::from(self.mem[self.a_pclath] & 0x7F) << 8 | u32::from(self.w()); // CALLW
                self.push(self.pc);
                self.jump(to);
            }
            0x000B => {
                let to = self.pc + u32::from(self.w()); // BRW: PC + 1 + W
                self.jump(to);
            }
            0x0020..=0x003F if self.bsr5 => self.mem[self.a_bsr] = (w & 0x1F) as u8, // MOVLB k (DS40001839E p.406)
            0x0010..=0x001F => {
                // MOVIW (0x10-0x17) / MOVWI (0x18-0x1F) ++FSRn, --FSRn, FSRn++, FSRn--
                let n = usize::from(w >> 2 & 1);
                let mm = w & 3;
                let v = self.fsr(n);
                let (at, after) = match mm {
                    0 => (v.wrapping_add(1), v.wrapping_add(1)),
                    1 => (v.wrapping_sub(1), v.wrapping_sub(1)),
                    2 => (v, v.wrapping_add(1)),
                    _ => (v, v.wrapping_sub(1)),
                };
                let t = self.target_of(at);
                if w & 0x08 == 0 {
                    let x = self.rd(t);
                    self.set_w(x);
                    self.flags(Z, z(x));
                } else {
                    let x = self.w();
                    self.wr(t, x, false);
                }
                self.set_fsr(n, after);
            }
            0x0063 => {
                // An enabled flag already set: SLEEP executes as a NOP, TO and PD unchanged (13.2.2 p.139; MDB agrees
                // when the request arrived just before SLEEP with GIE set: vector 3 cycles after SLEEP started, PD = 1).
                if self.enabled_flag_any() {
                    return;
                }
                // SLEEP: PD = 0, TO = 1
                self.flags(NPD | NTO, NTO);
                self.sleeping = true;
                self.sleep_at = self.cycles;
                self.idle = self.a_cpudoze.is_some_and(|a| self.mem[a] & 0x80 != 0);
                if !self.idle {
                    self.sync_adc(); // a conversion that ended in this cycle is done, not interrupted
                    if let Some(a) = self.adc.as_mut() {
                        a.enter_sleep(&mut self.mem, &mut self.notes);
                    }
                    for u in &mut self.uarts {
                        u.freeze_pins(self.cycles);
                        u.sleep(true, 0);
                    }
                }
                if let Some(w) = self.wdt.as_mut() {
                    (w.start, w.armed) = (self.cycles, false); // entering Sleep clears the watchdog (14.6)
                }
            }
            0x0064 => {
                self.flags(NPD | NTO, NPD | NTO); // CLRWDT: TO = PD = 1
                self.catch_up();
                self.wdt_clear();
                self.due = 0;
            }
            0x0065..=0x0067 => {
                if let Some(a) = self.a_tris[usize::from(w - 0x65)] {
                    let v = self.w();
                    self.wr(Tgt::Mem(a), v, false);
                }
            }
            _ => {
                self.notes.insert(format!("undefined opcode {w:#06x}"));
            }
        }
    }
}

impl Pic16 {
    /// Disassembly of one word for this part (the MOVLB encoding depends on the BSR width).
    pub fn disasm(&self, w: u16) -> String {
        disasm_for(w, self.bsr5)
    }
}

/// The banked data address of byte `n` of linear memory (FSR value 2000h + `n`): the 80 general-purpose bytes (20h-6Fh) of
/// each bank laid end to end (DS40002343F 9.6.2 p.57, Figure 9-20).
pub fn linear_to_data(n: u32) -> usize {
    ((n / 80) << 7) as usize + 0x20 + (n % 80) as usize
}

/// Disassembly of one word in the syntax of Table 41-3; `bsr5` selects the PIC16F183xx MOVLB encoding (DS40001839E
/// Table 34-3 p.399). `Pic16::disasm` picks it for the loaded part.
pub fn disasm_for(w: u16, bsr5: bool) -> String {
    let f = w & 0x7F;
    let d = if w & 0x80 != 0 { "f" } else { "w" };
    let fd = |m: &str| format!("{m:<7} {f:#04x},{d}");
    let fb = |m: &str| format!("{m:<7} {f:#04x},{}", (w >> 7) & 7);
    let k8 = w & 0xFF;
    let s6 = sext(u32::from(w) & 0x3F, 6);
    let n = w >> 6 & 1;
    match w >> 12 {
        0 => match w >> 8 {
            0 => match w {
                0x0000 => "nop".into(),
                0x0001 => "reset".into(),
                0x0008 => "return".into(),
                0x0009 => "retfie".into(),
                0x000A => "callw".into(),
                0x000B => "brw".into(),
                0x0010..=0x001F => {
                    let (m, i) = if w & 8 == 0 { ("moviw", w) } else { ("movwi", w) };
                    let n = i >> 2 & 1;
                    let s = match i & 3 {
                        0 => format!("++FSR{n}"),
                        1 => format!("--FSR{n}"),
                        2 => format!("FSR{n}++"),
                        _ => format!("FSR{n}--"),
                    };
                    format!("{m:<7} {s}")
                }
                0x0020..=0x003F if bsr5 => format!("movlb   {}", w & 0x1F),
                0x0063 => "sleep".into(),
                0x0064 => "clrwdt".into(),
                0x0065..=0x0067 => format!("tris    {}", w - 0x60),
                _ if w & 0x80 != 0 => format!("movwf   {f:#04x}"),
                _ => format!("dw      {w:#06x}"),
            },
            1 => match (w >> 6) & 3 {
                0 => "clrw".into(),
                1 if !bsr5 => format!("movlb   {}", w & 0x3F),
                1 => format!("dw      {w:#06x}"),
                _ => format!("clrf    {f:#04x}"),
            },
            op => fd(match op {
                2 => "subwf",
                3 => "decf",
                4 => "iorwf",
                5 => "andwf",
                6 => "xorwf",
                7 => "addwf",
                8 => "movf",
                9 => "comf",
                0xA => "incf",
                0xB => "decfsz",
                0xC => "rrf",
                0xD => "rlf",
                0xE => "swapf",
                _ => "incfsz",
            }),
        },
        1 => fb(["bcf", "bsf", "btfsc", "btfss"][usize::from(w >> 10 & 3)]),
        2 => format!("{:<7} {:#06x}", if w & 0x800 == 0 { "call" } else { "goto" }, w & 0x7FF),
        _ => match (w >> 8) & 0xF {
            0 => format!("movlw   {k8:#04x}"),
            1 if w & 0x80 == 0 => format!("addfsr  {n},{s6}"),
            1 => format!("movlp   {:#04x}", w & 0x7F),
            2 | 3 => format!("bra     {:+}", sext(u32::from(w) & 0x1FF, 9)),
            4 => format!("retlw   {k8:#04x}"),
            5 => fd("lslf"),
            6 => fd("lsrf"),
            7 => fd("asrf"),
            8 => format!("iorlw   {k8:#04x}"),
            9 => format!("andlw   {k8:#04x}"),
            0xA => format!("xorlw   {k8:#04x}"),
            0xB => fd("subwfb"),
            0xC => format!("sublw   {k8:#04x}"),
            0xD => fd("addwfc"),
            0xE => format!("addlw   {k8:#04x}"),
            _ => format!("{:<7} {s6}[FSR{n}]", if w & 0x80 == 0 { "moviw" } else { "movwi" }),
        },
    }
}

impl PinView for Pic16 {
    fn pin(&self, p: Pin) -> Option<(bool, bool)> {
        let i = self.ports.iter().position(|q| q.letter == p.0)?;
        if p.1 >= 8 || self.implemented[self.ports[i].port] & (1 << p.1) == 0 { return None; }
        let mut state = self.pin_state(i, self.cycles);
        let output = self.electrical_output(state, self.cycles).0;
        state.analog = 0; // the board sees the physical pin, independently of the digital input buffer
        Some((output >> p.1 & 1 != 0, self.resolve_pins(i, self.cycles, state, self.cycles) >> p.1 & 1 != 0))
    }

    fn open_drain(&self, p: Pin) -> bool {
        if p.1 >= 8 { return true; }
        match self.ports.iter().position(|q| q.letter == p.0) {
            Some(i) => {
                let (output, high) = self.electrical_output(self.pin_state(i, self.cycles), self.cycles);
                output & !high & (1 << p.1) == 0
            }
            None => true,
        }
    }
}

impl clb::Ctx for Pic16 {
    fn pin(&self, n: u8, cycle: u64) -> bool {
        self.clb_pins.get(usize::from(n)).copied().flatten().and_then(|r| self.pps_input_at(r, cycle)).unwrap_or(false)
    }

    fn ccp(&self, n: u8) -> bool {
        self.ccps.iter().find(|c| c.n == n).is_some_and(|c| c.out)
    }

    fn iocif(&self) -> bool {
        self.iocif.is_some_and(|(r, b)| self.mem[r] & b != 0)
    }

    fn pin_events(&self, from: u64, to: u64) -> Vec<u64> {
        let mut v: Vec<u64> = self.drive.times(from, to).collect();
        v.dedup();
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `pins_moved` is `pin_times` without the list, for a pin the program toggles, stimulus edges and a clock, and a UART's TX.
    #[test]
    fn pins_moved_agrees_with_pin_times() {
        for part in ["16F17146", "16F15313", "16F18346"] {
            let dev = Device::load(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../devices/{part}.toml"))).unwrap();
            let at = |n: &str| dev.find_sfr(n).unwrap_or_else(|| panic!("{part}: no {n}")).addr;
            let (lat, tris) = (at("LATA"), at("TRISA"));
            let mut c = crate::machine16::Machine16::new(dev.clone()).unwrap().cpu;
            c.write(tris, 0xFB);
            c.drive.push(40, 0, 1, 1);
            c.drive.push(41, 0, 1, 0);
            c.drive.clock(0, crate::drive::Clock { pin: (b'A', 1), at: 100, period: 37, high: 5, until: Some(400) });
            c.write(at("TX1STA"), 0x24); // TXEN, BRGH
            c.write(at("RC1STA"), 0x80); // SPEN
            c.write(at("TX1REG"), 0x55);
            let (mut yes, mut no) = (0, 0);
            for n in 0..600u32 {
                if n % 23 == 0 {
                    c.write(lat, ((n / 23 % 2) << 2) as u8);
                }
                c.step();
                let now = c.cycles;
                for from in now.saturating_sub(6)..=now {
                    for to in from..=now + 2 {
                        let moved = c.pins_moved(from, to);
                        assert_eq!(moved, !c.pin_times(from, to).is_empty(), "{part}: {from}..={to}");
                        if moved { yes += 1 } else { no += 1 }
                    }
                }
            }
            assert!(c.uarts[0].tx_times(0, u64::MAX).next().is_some(), "{part}: a character was sent");
            assert!(yes > 100 && no > 100, "{part}: both answers were seen ({yes}, {no})");
        }
    }
}
