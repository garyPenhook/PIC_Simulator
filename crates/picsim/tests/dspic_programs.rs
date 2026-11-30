//! Programs the Basil compiler built for the dsPIC33CK64MC105 (`tests/dspic/*.hex`) run to their `__halt` with the results
//! the compiler's own MDB-checked tests expect (`Basic_Compiler/tests/exec_dspic`), and the UART shows its output.
use picsim::machine_ds::MachineDs;
use picsim::Stop;
use std::path::Path;

fn machine(name: &str) -> MachineDs {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dev = devdesc::Device::load(&root.join("devices/DSPIC33CK64MC105.toml")).unwrap();
    let mut m = MachineDs::new(dev).unwrap();
    m.load_hex(&std::fs::read_to_string(root.join(format!("tests/dspic/{name}.hex"))).unwrap()).unwrap();
    m
}

fn word(m: &MachineDs, a: u32) -> u32 {
    let b = m.peek(a, 4);
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

#[test]
fn arithmetic_matches_the_compilers_expectations() {
    let mut m = machine("arith");
    assert_eq!(m.run(Some(0x376), 100_000), Stop::Halt);
    assert_eq!(m.cpu.cycles, 762, "cycles to __halt: MDB's stopwatch gives 762 for the same hex");
    assert_eq!(m.peek(0x1000, 1), [44]);
    assert_eq!(word(&m, 0x1002) & 0xFFFF, 60000);
    assert_eq!(word(&m, 0x1004) & 0xFFFF, (-35i16) as u16 as u32);
    assert_eq!(word(&m, 0x1006), 300_000);
    assert_eq!(word(&m, 0x100A) as i32, -14285);
}

#[test]
fn timer1_interrupts_the_main_line() {
    let mut m = machine("isr_timer1");
    assert_eq!(m.run(Some(0x31C), 5_000_000), Stop::Halt);
    assert_eq!(word(&m, 0x1000) & 0xFFFF, 3, "ticks");
    assert_eq!(m.peek(0x1002, 1), [1], "done");
}

#[test]
fn uart_sends_what_the_program_writes() {
    let mut m = machine("lib_serial");
    assert_eq!(m.run(Some(0x318), 1_000_000), Stop::Halt);
    assert_eq!(m.cpu.p.tx.iter().map(|t| t.2).collect::<Vec<_>>(), b"U");
    // 9600 baud at 4 MIPS: 10 bits of 417 cycles
    assert!(m.cpu.cycles > 4000 && m.cpu.cycles < 4600, "{}", m.cpu.cycles);
}

#[test]
fn the_watchdog_resets_a_program_that_never_clears_it() {
    use picsim::dspic::Dspic;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dev = devdesc::Device::load(&root.join("devices/DSPIC33CK64MC105.toml")).unwrap();
    let mut c = Dspic::new(&dev).unwrap();
    // FWDT: FWDTEN = ON (bit 15) with RWDTPS = PS1 (a 1 ms period), the rest erased; `bra .` at the reset vector's target
    let fwdt = 0xAF20 / 2;
    c.set_prog(fwdt as usize, 0xFF_FFFF & !0x1F);
    c.set_prog(0, 0x37_FFFF); // bra -1: a loop on itself
    c.clock_reset();
    let mut n = 0;
    while c.cycles < 100_000 && c.p.tx.is_empty() {
        c.step();
        n += 1;
        if c.mem[0xF80] & 0x10 != 0 {
            break;
        }
    }
    assert!(n > 0 && c.mem[0xF80] & 0x10 != 0, "WDTO set after the time-out");
}

fn core() -> picsim::dspic::Dspic {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dev = devdesc::Device::load(&root.join("devices/DSPIC33CK64MC105.toml")).unwrap();
    picsim::dspic::Dspic::new(&dev).unwrap()
}

fn dev() -> devdesc::Device {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    devdesc::Device::load(&root.join("devices/DSPIC33CK64MC105.toml")).unwrap()
}

/// `ed w4*w4,a,[w8]+=2,[w10]+=2,w5` then `edac w4*w4,a,[w8]+=2,[w10]+=2,w4` (encodings from xc-dsc-as). ED squares Wm and
/// puts the difference of the prefetched words in Wxd (DS70000157G; MDB: ACCAL = 0x12 for W4 = 3, [W8] = 10, [W10] = 4).
#[test]
fn ed_squares_wm_and_puts_the_difference_in_wxd() {
    let mut c = core();
    c.set_prog(0, 0xF0_5047);
    c.set_prog(1, 0xF0_4046);
    c.w[4] = 3;
    c.w[8] = 0x1000;
    c.w[10] = 0x2000;
    for (a, v) in [(0x1000, 10u16), (0x2000, 4), (0x1002, 7), (0x2002, 9)] {
        c.wr16(a, v);
    }
    c.step();
    assert_eq!(c.acc[0], 0x12, "3*3, fractional (doubled)");
    assert_eq!((c.w[5], c.w[8], c.w[10]), (6, 0x1002, 0x2002));
    c.step();
    // the square uses W4 before the instruction writes the new difference into it
    assert_eq!(c.acc[0], 0x24);
    assert_eq!(c.w[4], 0xFFFE, "7 - 9");
}

/// A write to ACCAU keeps the accumulator sign-extended: `mov #0xFF,w0; mov w0,ACCAU; sac a,w1` gives W1 = 0x8000 in MDB.
#[test]
fn a_negative_accau_write_stays_negative() {
    let mut c = core();
    c.wr16(0x26, 0x00FF);
    assert_eq!(c.acc[0], -(1i64 << 32));
    assert_eq!(c.rd16(0x26), 0xFFFF, "ACCAU reads sign-extended");
    c.set_prog(0, 0xCC_0001); // sac a,w1
    c.step();
    assert_eq!(c.w[1], 0x8000, "saturated to the most negative value (SATDW)");
    c.wr16(0x2C, 0x0012);
    assert_eq!(c.acc[1], 0x12i64 << 32, "a positive ACCBU");
}

/// The watchdog wakes the part from Sleep: `pwrsav #0` with FWDTEN on and a 1 ms sleep period, then `nop; bra .`.
#[test]
fn the_watchdog_wakes_the_part_from_sleep() {
    let mut m = MachineDs::new(dev()).unwrap();
    // FWDT: FWDTEN on, RWDTPS = SWDTPS = PS1 (1 ms)
    m.cpu.set_prog(0xAF20 / 2, 0xFF_FFFF & !0x1F & !(0x1F << 10));
    m.cpu.set_prog(0, 0xFE_4000); // pwrsav #0
    m.cpu.set_prog(1, 0x00_0000); // nop: the PC is here while the part sleeps
    m.cpu.set_prog(2, 0x37_FFFF); // bra .
    m.cpu.clock_reset();
    assert_eq!(m.run(Some(4), 1_000_000), Stop::Halt, "woken, not stopped as a dead sleep");
    // 1 ms at Fcy = 4 MHz (FRC 8 MHz)
    assert!((3_900..4_200).contains(&m.cpu.cycles), "{}", m.cpu.cycles);
    assert_eq!(m.cpu.mem[0xF80] & 0x18, 0x18, "RCON: WDTO and SLEEP");
}

/// With neither an interrupt nor the watchdog enabled, Sleep stops the run at once.
#[test]
fn sleep_with_nothing_to_wake_it_stops_the_run() {
    let mut m = MachineDs::new(dev()).unwrap();
    m.cpu.set_prog(0xAF20 / 2, 0xFF_FFFF & !(1 << 15)); // FWDTEN off
    m.cpu.set_prog(0, 0xFE_4000);
    m.cpu.clock_reset();
    assert_eq!(m.run(None, 1_000_000), Stop::Sleep);
    assert!(m.cpu.cycles < 10);
}

/// A warm reset clears the peripheral state along with the SFRs: Timer1 stops, the UART FIFOs empty, and what the
/// stimulus drives is kept.
#[test]
fn a_warm_reset_clears_the_peripheral_state() {
    let mut c = core();
    c.set_prog(0xAF20 / 2, 0xFF_FFFF & !(1 << 15)); // no watchdog
    c.set_prog(0, 0x37_FFFF); // bra .
    let (t1con, tmr1) = (c.p.a.t1con as u16, c.p.a.tmr1 as u16);
    c.wr16(t1con, 0x8000);
    for _ in 0..20 {
        c.step();
    }
    assert!(c.rd16(tmr1) > 0, "Timer1 counts");
    c.p.uart[0].tx_fifo.push_back(0x55);
    c.p.uart[0].queue.push_back(picsim::periph::RxStream { at: 1_000_000, words: [0x41].into(), bit: None, gap: 0, nine: false, bad_stop: false });
    c.reset_with(0x0040);
    for _ in 0..50 {
        c.step();
    }
    assert_eq!(c.rd16(t1con), 0);
    assert_eq!(c.rd16(tmr1), 0, "Timer1 stopped by the reset");
    assert!(c.p.uart[0].tx_fifo.is_empty());
    assert_eq!(c.p.uart[0].queue.len(), 1, "the stimulus stream survives");
}

/// Stimulus times on a dsPIC33 count two Fosc clocks per instruction cycle, and `fosc_mhz` goes up to the part's 200 MHz.
#[test]
fn stimulus_times_on_a_dspic_use_fosc_over_two() {
    use picsim::stimulus::Stimulus;
    let d = dev();
    let text = "fosc_mhz = 100\n[[pin]]\nport = \"B\"\nbit = 0\nlevel = 1\nat = \"1ms\"\n";
    let st = Stimulus::parse_for(text, &d).unwrap();
    assert_eq!(st.pins[0].1, 50_000, "1 ms at Fcy = 50 MHz");
    let slow = text.replace("100", "16");
    assert_eq!(Stimulus::parse_for(&slow, &d).unwrap().pins[0].1, 8_000);
    assert_eq!(Stimulus::parse(&slow).unwrap().pins[0].1, 4_000, "the PIC16/PIC18 rule: Fosc/4");
    let fast = text.replace("100", "200");
    assert!(Stimulus::parse_for(&fast, &d).is_ok());
    assert!(Stimulus::parse(&fast).is_err(), "above 64 MHz for a PIC18");
}

fn w16(c: &picsim::dspic::Dspic, a: u32) -> u16 {
    u16::from(c.peek(a)) | u16::from(c.peek(a + 1)) << 8
}

const CTXTSTAT: u32 = 0x5A;

/// `ctxtswp #1` then `ctxtswp #0`: W0-W14 and the accumulators belong to the context (DS70000157G table 3-9 note 3,
/// DS70005158C section 4.2.2), W15 is shared, CTXTSTAT shows CCTXI and MCTXI (MDB: 0x0101), two cycles each.
#[test]
fn ctxtswp_switches_the_register_context() {
    let mut c = core();
    c.set_prog(0, 0xFE_E001);
    c.set_prog(1, 0xFE_E000);
    c.w[1] = 0x1234;
    c.w[15] = 0x1800;
    c.acc[0] = 5;
    c.step();
    assert_eq!(c.cycles, 2);
    assert_eq!((c.w[1], c.w[15], c.acc[0]), (0, 0x1800, 0));
    assert_eq!(w16(&c, CTXTSTAT), 0x0101);
    c.w[1] = 7;
    c.step();
    assert_eq!((c.w[1], c.acc[0]), (0x1234, 5));
    assert_eq!(w16(&c, CTXTSTAT), 0x0000);
    c.set_prog(2, 0xFE_E001);
    c.step();
    assert_eq!(c.w[1], 7, "context 1 kept its registers");
}

/// CORCON writes in the default context are copied to every context until one is written in another context
/// (DS70005158C section 4.2.2); after that each context keeps its own DSP bits.
#[test]
fn corcon_dsp_bits_belong_to_the_context() {
    let mut c = core();
    for i in 0..4 {
        c.set_prog(i, [0xFE_E001, 0xFE_E000, 0xFE_E002, 0xFE_E000][i]);
    }
    c.wr16(0x44, 0x00F1);
    c.step(); // to context 1
    assert_eq!(c.rd16(0x44) & 0x30F3, 0x00F1, "replicated");
    c.wr16(0x44, 0x0020);
    c.step(); // back to 0
    assert_eq!(c.rd16(0x44) & 0x30F3, 0x00F1);
    c.wr16(0x44, 0x0021);
    c.step(); // to context 2: no longer replicated
    assert_eq!(c.rd16(0x44) & 0x30F3, 0x00F1);
    c.step();
    assert_eq!(c.rd16(0x44) & 0x30F3, 0x0021);
}

/// INT0 at priority 4 with FALTREG CTXT1 = IPL4: the handler runs in context 1 and RETFIE comes back to the default
/// set (DS70005158C section 4.2, DS70000600E section 3.4.2). MDB does not switch contexts on interrupts.
#[test]
fn an_interrupt_at_an_assigned_level_runs_in_its_context() {
    let mut c = core();
    c.set_prog(0xAF44 / 2, 0xFF_FFFB); // FALTREG: CTXT1 = IPL4, the others not assigned
    c.set_prog(0, 0); // nop
    c.set_prog(1, 0);
    c.set_prog(0x14 / 2, 0x200); // the INT0 vector
    c.set_prog(0x200 / 2, 0x06_4000); // retfie
    c.w[1] = 0x1111;
    c.w[15] = 0x1800;
    c.wr16(0x8C2, 0x8000); // GIE
    c.wr16(0x840, 4); // INT0IP = 4
    c.wr16(0x820, 1); // INT0IE
    c.wr16(0x800, 1); // INT0IF
    c.step();
    assert_eq!((c.pc, c.ctx), (0x200, 1));
    assert_eq!(c.w[1], 0);
    assert_eq!(c.w[15], 0x1804, "W15 is shared: the return address was stacked");
    assert_eq!(w16(&c, CTXTSTAT), 0x0100, "CCTXI = 1, MCTXI = 0");
    c.w[1] = 0x2222;
    c.wr16(0x800, 0);
    c.step();
    assert_eq!((c.pc, c.ctx, c.w[1]), (0, 0, 0x1111));
    c.wr16(0x800, 1);
    c.step();
    assert_eq!(c.w[1], 0x2222, "context 1 is persistent");
}

/// A POP that takes the Stack Pointer below 0x1000 is a stack error (DS70005158C section 5.4).
#[test]
fn a_pop_below_ram_is_a_stack_error() {
    let mut c = core();
    assert_eq!(c.w[15], 0x1000, "W15 after a Reset (DS70005399D section 4.5.1.2)");
    c.set_prog(0, 0x78_004F); // pop w0
    c.set_prog(1, 0x78_004F);
    c.w[15] = 0x1002;
    c.step();
    assert_eq!(c.trap_pending, None);
    c.step();
    assert_eq!(c.trap_pending, Some(picsim::dspic::Trap::Stack));
    assert_ne!(c.peek(0x8C0) & 0x04, 0, "STKERR");
}

/// The debugger's `peek` reads computed SFRs as the CPU does: PORTx from latch and pins, the UART status flags.
#[test]
fn peek_reads_computed_sfrs_as_the_cpu_does() {
    let mut c = core();
    let p = c.p.a.ports[1].clone(); // port B
    c.wr16(p.tris as u16, 0);
    c.wr16(p.lat as u16, 5);
    assert_eq!(w16(&c, p.port as u32), 5);
    assert_eq!(w16(&c, p.port as u32), c.rd16(p.port as u16));
    let a = dev().find_sfr("U1STAH").unwrap().addr as u16;
    assert_eq!(w16(&c, u32::from(a)), c.rd16(a), "U1STAH: the FIFO-empty flags");
    assert_ne!(w16(&c, u32::from(a)) & 0x22, 0);
}

/// Timer1 after a long gap: the closed form gives what counting tick by tick gives, including TMR1 above PR1.
#[test]
fn timer1_catches_up_in_one_step() {
    let mut c = core();
    let (t1con, tmr1, pr1) = (c.p.a.t1con as u16, c.p.a.tmr1 as u16, c.p.a.pr1 as u16);
    for pr in [0u16, 1, 2, 5] {
        for start in [0u16, 1, 4, 7] {
            for ticks in [1u64, 2, 3, 6, 7, 13, 100] {
                c.wr16(t1con, 0);
                c.wr16(pr1, pr);
                c.wr16(tmr1, start);
                c.wr16(0x800, 0);
                c.wr16(t1con, 0x8000);
                c.advance_periph();
                // tick by tick: at the match (or above PR1) the next tick clears the counter and sets T1IF
                let (mut t, mut fired) = (start, false);
                for _ in 0..ticks {
                    if t >= pr {
                        t = 0;
                        fired = true;
                    } else {
                        t += 1;
                    }
                }
                c.cycles += ticks;
                c.advance_periph();
                assert_eq!(c.rd16(tmr1), t, "PR1 {pr} TMR1 {start} ticks {ticks}");
                assert_eq!(c.rd16(0x800) & 2 != 0, fired, "T1IF, PR1 {pr} TMR1 {start} ticks {ticks}");
            }
        }
    }
    // a gap of ten million cycles with PR1 = 1 is one step, not five million
    c.wr16(t1con, 0);
    c.wr16(pr1, 1);
    c.wr16(tmr1, 0);
    c.wr16(t1con, 0x8000);
    c.advance_periph();
    c.cycles += 10_000_001;
    c.advance_periph();
    assert_eq!(c.rd16(tmr1), 1);
}

/// NVMCON: NVMSIDL is read/write, WR without the unlock sequence sets WRERR, which software can clear (DS70005399D
/// Register 5-1).
#[test]
fn nvmcon_keeps_its_writable_bits() {
    let mut c = core();
    let a = c.p.a.nvmcon as u16;
    c.wr16(a, 0x1000);
    assert_eq!(c.rd16(a), 0x1000);
    c.wr16(a, 0x9000);
    assert_eq!(c.rd16(a), 0x3000, "WRERR, WR reads 0");
    c.wr16(a, 0x1000);
    assert_eq!(c.rd16(a), 0x1000, "WRERR cleared");
}

/// Sections the dsPIC33 model does not drive are refused, and `fosc_mhz = 0` goes back to the firmware's clock.
#[test]
fn a_dspic_stimulus_refuses_what_it_cannot_drive() {
    use picsim::stimulus::Stimulus;
    let d = dev();
    for text in ["[[led]]\npin = \"RB0\"\n", "[[uart_device]]\nport = 1\nrequest = \"a\"\nreply = \"b\"\n"] {
        let mut c = core();
        let st = Stimulus::parse_for(text, &d).unwrap();
        assert!(st.apply_dspic(&d, &mut c).unwrap_err().contains("not modelled"), "{text}");
    }
    let mut c = core();
    c.set_fosc_override(50.0);
    Stimulus::parse_for("fosc_mhz = 0\n", &d).unwrap().apply_dspic(&d, &mut c).unwrap();
    assert_eq!(c.p.fosc_override, None);
    assert_eq!(c.fosc_mhz(), 8.0, "the FRC");
}

/// A power-on reset keeps a clock override (`--fosc`, the window's box).
#[test]
fn a_reset_keeps_the_clock_override() {
    let mut m = MachineDs::new(dev()).unwrap();
    m.cpu.set_fosc_override(50.0);
    m.reset().unwrap();
    assert_eq!(m.cpu.p.fosc_override, Some(50.0));
}

/// Erased configuration words enable the watchdog with a 2^31 ms Sleep period: a Sleep goes to the end of the run in
/// one step instead of one cycle at a time.
#[test]
fn a_long_watchdog_sleep_is_skipped_to_the_end_of_the_run() {
    let mut m = MachineDs::new(dev()).unwrap();
    m.cpu.set_prog(0, 0xFE_4000); // pwrsav #0
    m.cpu.clock_reset();
    let t = std::time::Instant::now();
    assert_eq!(m.run(None, 2_000_000_000), Stop::Cycles);
    assert_eq!(m.cpu.cycles, 2_000_000_000);
    assert!(t.elapsed().as_secs() < 2);
    assert!(m.cpu.sleeping.is_some(), "still asleep");
    assert_eq!(m.cpu.sleep_horizon, u64::MAX, "the bound is the run's only");
    // a single step outside a run stays one cycle
    m.step();
    assert_eq!(m.cpu.cycles, 2_000_000_001);
}

/// An interrupt already pending when the part goes to sleep wakes it at once, not at the watchdog time-out.
#[test]
fn a_pending_interrupt_wakes_the_part_before_any_sleep_skip() {
    let mut m = MachineDs::new(dev()).unwrap();
    m.cpu.set_prog(0, 0xFE_4000); // pwrsav #0, erased configuration: the watchdog is on
    m.cpu.set_prog(1, 0x37_FFFF); // bra .
    m.cpu.clock_reset();
    m.cpu.wr16(0x820, 1); // INT0IE
    m.cpu.wr16(0x800, 1); // INT0IF, with GIE off: it wakes the part but is not taken
    assert_eq!(m.run(Some(2), 1_000_000), Stop::Halt);
    assert!(m.cpu.cycles < 10, "{}", m.cpu.cycles);
}

/// With an interrupt enabled and a pin change still to come, Sleep is not a dead end; once nothing is left to come it is.
#[test]
fn sleep_with_an_enabled_interrupt_waits_for_what_is_still_to_come() {
    let mut m = MachineDs::new(dev()).unwrap();
    m.cpu.set_prog(0xAF20 / 2, 0xFF_FFFF & !(1 << 15)); // FWDTEN off
    m.cpu.set_prog(0, 0xFE_4000);
    m.cpu.clock_reset();
    m.cpu.wr16(0x820, 1); // INT0IE, no flag
    assert!(m.cpu.pin_feed(b'B', 10_000, 1, 1));
    assert_eq!(m.run(None, 5_000), Stop::Cycles);
    assert_eq!(m.run(None, 100_000), Stop::Sleep);
    assert!(m.cpu.cycles >= 10_000);
}

/// An interrupt taken with W15 at the stack limit pushes past SPLIM: a stack error trap follows the entry (DS70005158C
/// section 5.3 note), and the frame is written so the handler can return. Below the limit nothing happens.
#[test]
fn an_interrupt_that_pushes_past_splim_is_a_stack_error() {
    for (w15, err) in [(0x17F0u16, false), (0x1800, true)] {
        let mut c = core();
        c.set_prog(0, 0); // nop
        c.set_prog(0x0A / 2, 0x300); // the stack error trap vector
        c.set_prog(0x14 / 2, 0x200); // the INT0 vector
        c.wr16(0x20, 0x1800); // SPLIM: the check is on from this write
        c.w[15] = w15;
        c.wr16(0x8C2, 0x8000); // GIE
        c.wr16(0x840, 4); // INT0IP = 4
        c.wr16(0x820, 1); // INT0IE
        c.wr16(0x800, 1); // INT0IF
        c.step();
        assert_eq!((c.pc, c.w[15]), (0x200, w15 + 4), "the interrupt was taken and its frame stacked");
        assert_eq!(c.trap_pending.is_some(), err, "W15 = {w15:#X}");
        assert_eq!(c.peek(0x8C0) & 0x04 != 0, err, "STKERR");
        if err {
            c.step();
            assert_eq!(c.pc, 0x300, "the stack error trap is taken next");
            assert_eq!(c.trap_pending, None, "its own frame does not trap again");
        }
    }
}

/// In Idle with Timer1 running, a run goes from event to event: it wakes at the Timer1 match exactly as stepping cycle by
/// cycle does, and a long period costs no time. (In Sleep Timer1 stops: `timer1_stops_in_sleep_and_with_sidl_in_idle`.)
#[test]
fn a_sleep_skips_to_the_next_timer1_match() {
    let setup = |pr1: u16, tckps: u16| {
        let mut m = MachineDs::new(dev()).unwrap();
        m.cpu.set_prog(0xAF20 / 2, 0xFF_FFFF & !(1 << 15)); // FWDTEN off
        m.cpu.set_prog(0, 0xFE_4001); // pwrsav #1 (Idle)
        m.cpu.set_prog(1, 0); // nop
        m.cpu.set_prog(2, 0x37_FFFF); // bra .
        m.cpu.clock_reset();
        let (t1con, pr) = (m.cpu.p.a.t1con as u16, m.cpu.p.a.pr1 as u16);
        m.cpu.wr16(pr, pr1);
        m.cpu.wr16(t1con, 0x8000 | tckps << 4); // TON, prescaler
        m.cpu.wr16(0x820, 1 << 1); // T1IE: the match wakes the part (GIE off: not taken)
        m
    };
    let mut skipped = setup(1000, 1);
    assert_eq!(skipped.run(Some(4), 1_000_000), Stop::Halt);
    let mut stepped = setup(1000, 1);
    while stepped.cpu.pc != 4 {
        stepped.cpu.step(); // outside a run: one cycle per step asleep
    }
    assert_eq!(skipped.cpu.cycles, stepped.cpu.cycles);
    assert!((8_000..8_100).contains(&skipped.cpu.cycles), "1001 ticks of 8 cycles: {}", skipped.cpu.cycles);
    let tmr1 = skipped.cpu.p.a.tmr1 as u16;
    assert_eq!(skipped.cpu.rd16(tmr1), stepped.cpu.rd16(tmr1));
    // 65536 ticks of 256 cycles
    let mut long = setup(0xFFFF, 3);
    let t = std::time::Instant::now();
    assert_eq!(long.run(Some(4), 100_000_000), Stop::Halt);
    assert!(t.elapsed().as_secs() < 2);
    assert!(long.cpu.cycles >= 65_536 * 256, "{}", long.cpu.cycles);
}

/// Characters whose Start bit falls while the receiver is off are lost, as on the wire; the receiver gets those sent
/// after it is turned on.
#[test]
fn uart_characters_sent_while_the_receiver_is_off_are_lost() {
    let mut c = core();
    let rx = |at: u64, s: &str| picsim::periph::RxStream { at, words: s.bytes().map(u16::from).collect(), bit: Some(100), gap: 0, nine: false, bad_stop: false };
    assert!(c.uart_feed(1, rx(0, "ABCDEFGHIJ")));
    assert!(c.uart_feed(1, rx(50_000, "Z")));
    c.cycles = 20_000;
    c.advance_periph();
    c.wr16(0x238, 0x8010); // U1MODE: UARTEN, URXEN, at 20 000 cycles: "ABC..J" (10 x 1000 cycles) has gone by
    c.cycles = 60_000;
    c.advance_periph();
    let got: Vec<u16> = c.p.uart[0].rx_fifo.iter().map(|x| x.0).collect();
    assert_eq!(got, [u16::from(b'Z')]);
    assert!(!c.p.uart[0].oerr, "no overrun from characters that were never received");
    assert!(c.p.uart[0].queue.is_empty());
}

/// A device file whose map puts a register the model uses at a fixed address elsewhere is refused.
#[test]
fn a_device_file_with_another_register_map_is_refused() {
    let mut d = dev();
    d.sfr.iter_mut().find(|s| s.name == "RCON").unwrap().addr += 2;
    let e = picsim::dspic::Dspic::new(&d).err().expect("refused");
    assert!(e.contains("RCON"), "{e}");
}

/// A dsPIC `[[port]]` without a mask drives every pin of the 16-bit port; a mask or `[[pin]]` naming a pin the port
/// lacks is refused.
#[test]
fn a_dspic_port_entry_drives_the_whole_port() {
    let d = dev();
    let st = picsim::stimulus::Stimulus::parse_for("[[port]]\nport = \"B\"\nvalue = 0x1234\n", &d).unwrap();
    assert_eq!(st.pins[0].2, 0xFFFF, "mask: every pin");
    let mut c = core();
    let pins = c.port_pins(b'B').unwrap();
    st.apply_dspic(&d, &mut c).unwrap();
    c.cycles = 1;
    c.advance_periph();
    assert_eq!(c.p.pins_in[1], 0x1234 & pins, "the high byte too");
    // a port with fewer than 16 pins: all ones without a mask drives the pins it has; a mask or a [[pin]] naming a
    // missing pin is refused
    let (l, short) = c.p.a.ports.iter().map(|p| (p.letter, p.mask)).find(|p| p.1 != 0xFFFF).expect("a port with fewer pins");
    let i = c.p.a.ports.iter().position(|p| p.letter == l).unwrap();
    let mut c2 = core();
    picsim::stimulus::Stimulus::parse_for(&format!("[[port]]\nport = \"{}\"\nvalue = 0xFFFF\n", l as char), &d).unwrap().apply_dspic(&d, &mut c2).unwrap();
    c2.cycles = 1;
    c2.advance_periph();
    assert_eq!(c2.p.pins_in[i], short);
    let missing = (!short).trailing_zeros();
    for text in [format!("[[port]]\nport = \"{}\"\nvalue = 0\nmask = {}\n", l as char, 1u32 << missing), format!("[[pin]]\nport = \"{}\"\nbit = {missing}\nlevel = 0\n", l as char)] {
        let e = picsim::stimulus::Stimulus::parse_for(&text, &d).unwrap().apply_dspic(&d, &mut core()).unwrap_err();
        assert!(e.contains("has no pin"), "{e}");
    }
}

/// Step over a recursive call stops back in the frame it started in, not where a deeper call returns to the same address.
/// `mov #3,w0; rcall f; bra .` with `f: dec w0,w0; bra z,out; rcall f; out: return`.
#[test]
fn step_over_a_recursive_call_stops_in_its_own_frame() {
    let mut m = MachineDs::new(dev()).unwrap();
    for (i, w) in [0x20_0030, 0x07_0001, 0x37_FFFF, 0xE9_0000, 0x32_0001, 0x07_FFFD, 0x06_0000].into_iter().enumerate() {
        m.cpu.set_prog(i, w);
    }
    assert_eq!(m.run(Some(0x0A), 1000), Stop::Halt, "first time at the recursive rcall");
    let sp = m.cpu.w[15];
    assert_eq!(m.run_over(0x0C, sp, 1000), Stop::Halt);
    assert_eq!((m.cpu.pc, m.cpu.w[15]), (0x0C, sp), "back at the depth the step started at");
    assert_eq!(m.cpu.w[0], 0);
    // a breakpoint at the return address still stops a deeper call
    let mut m2 = MachineDs::new(dev()).unwrap();
    for (i, w) in [0x20_0030, 0x07_0001, 0x37_FFFF, 0xE9_0000, 0x32_0001, 0x07_FFFD, 0x06_0000].into_iter().enumerate() {
        m2.cpu.set_prog(i, w);
    }
    m2.run(Some(0x0A), 1000);
    let sp = m2.cpu.w[15];
    m2.breakpoints.push(0x0C);
    assert_eq!(m2.run_over(0x0C, sp, 1000), Stop::Breakpoint(0x0C));
    assert!(m2.cpu.w[15] > sp);
}

/// A stack error found while entering a higher priority trap (address error, level 14) waits: STKERR is set at once,
/// and the stack error trap is taken after the address error handler's RETFIE (DS70000600E sections 3.1, 3.2.1).
#[test]
fn a_stack_error_under_a_hard_trap_waits_for_its_handler() {
    let mut c = core();
    c.set_prog(0x06 / 2, 0x300); // address error trap vector
    c.set_prog(0x0A / 2, 0x400); // stack error trap vector
    c.set_prog(0x300 / 2, 0x06_4000); // retfie
    c.set_prog(0, 0);
    c.wr16(0x20, 0x1800); // SPLIM
    c.w[15] = 0x1800;
    c.trap_pending = Some(picsim::dspic::Trap::Address);
    c.step();
    assert_eq!(c.pc, 0x300);
    assert_ne!(c.peek(0x8C0) & 0x04, 0, "STKERR at once");
    assert_eq!(c.trap_pending, None, "the stack error waits under the address error");
    c.step(); // retfie
    assert_eq!(c.w[15], 0x1800);
    c.step();
    assert_eq!(c.pc, 0x400, "taken once the handler is done");
}

/// With a watchpoint set, an Idle is not skipped ahead: a watch on TMR1 stops at its first tick.
#[test]
fn a_watchpoint_sees_every_tick_while_the_part_sleeps() {
    let mut m = MachineDs::new(dev()).unwrap();
    m.cpu.set_prog(0xAF20 / 2, 0xFF_FFFF & !(1 << 15)); // FWDTEN off
    m.cpu.set_prog(0, 0xFE_4001); // pwrsav #1 (Idle)
    m.cpu.clock_reset();
    let (t1con, tmr1, pr1) = (m.cpu.p.a.t1con as u16, m.cpu.p.a.tmr1 as u16, m.cpu.p.a.pr1 as u16);
    m.cpu.wr16(pr1, 0x8000);
    m.cpu.wr16(t1con, 0x8000); // TON, 1:1
    m.cpu.wr16(0x820, 1 << 1); // T1IE
    m.step(); // into Sleep
    m.debugger.watchpoints.push(u32::from(tmr1));
    assert!(matches!(m.run(None, 1_000_000), Stop::Watchpoint(_)));
    assert!(m.cpu.rd16(tmr1) < 4, "TMR1 = {}", m.cpu.rd16(tmr1));
}

/// Every stream loses the characters that started while the receiver was off, not only the first one queued.
#[test]
fn uart_streams_queued_behind_another_also_lose_their_characters() {
    let mut c = core();
    let rx = |at: u64, s: &str| picsim::periph::RxStream { at, words: s.bytes().map(u16::from).collect(), bit: Some(100), gap: 0, nine: false, bad_stop: false };
    assert!(c.uart_feed(1, rx(0, "ABCDEFGH"))); // one character every 1000 cycles: F starts at 5000
    assert!(c.uart_feed(1, rx(100, "X")));
    c.cycles = 4_500;
    c.advance_periph();
    c.wr16(0x238, 0x8010); // UARTEN, URXEN
    c.cycles = 20_000;
    c.advance_periph();
    let got: String = c.p.uart[0].rx_fifo.iter().map(|x| x.0 as u8 as char).collect();
    assert_eq!(got, "FGH", "the characters of the first stream that start after the receiver is on; X is lost");
}

/// An XC-DSC C program (`tests/data/xcdsc_frames.c`): its ELF stores each byte of the DWARF sections followed by a zero,
/// which the reader drops; then the source lines, routines, globals and the W14-based locals of every live call are read,
/// one frame per level of a recursion.
#[test]
fn an_xc_dsc_program_gives_lines_routines_and_the_locals_of_each_call() {
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dev = devdesc::Device::load(&root.join("devices/DSPIC33CK64MC105.toml")).unwrap();
    let mut m = MachineDs::new(dev).unwrap();
    m.load_hex(&std::fs::read_to_string(data.join("xcdsc_frames.hex")).unwrap()).unwrap();
    m.load_elf(&data.join("xcdsc_frames.elf")).unwrap();
    let file = m.debug.lines.source_files().into_iter().find(|f| f.ends_with("xcdsc_frames.c")).cloned().expect("source lines");
    assert!(file.is_absolute(), "the name XC-DSC gives relative to DW_AT_comp_dir is made absolute: {file:?}");
    for name in ["main", "add", "fact", "done"] {
        assert!(m.debug.routine(name).is_some(), "routine {name}");
    }
    // line 17 (`r = 1;`) runs once, in the innermost call fact(1)
    let at = m.debug.lines.first_addr(&file, 17).expect("code for line 17");
    m.breakpoints.push(at);
    assert_eq!(m.run(None, 1_000_000), Stop::Breakpoint(at));
    let mem = m.peek(0, m.cpu.mem.len());
    let show = |name: &str| m.debug.global(name, None).map(|v| v.show_framed(&mem, &[], &m.debug, None)).unwrap();
    assert!(show("total").starts_with("45"), "total = {}", show("total"));
    assert!(show("p").contains("x = 7") && show("p").contains("y = -300"), "p = {}", show("p"));
    // a const in the PSV window (DW_OP_addr 8000h and up), read through DSRPAG as the CPU reads it
    assert!(m.debug.global("squares", None).unwrap().addr >= 0x8000);
    assert!(show("squares").contains("16"), "squares = {}", show("squares"));
    let frames = m.frames();
    let fact = m.debug.routine("fact").unwrap();
    let ns: Vec<String> = frames
        .iter()
        .filter(|f| f.func == Some(fact))
        .map(|f| m.debug.vars.iter().find(|v| v.name == "n" && v.scope == Some(fact)).unwrap().show_framed(&mem, &[], &m.debug, f.base))
        .collect();
    assert_eq!(ns.len(), 4, "fact(1) .. fact(4) are live: {frames:?}");
    for (s, want) in ns.iter().zip(["1", "2", "3", "4"]) {
        assert!(s.starts_with(want), "n of each call, innermost first: {ns:?}");
    }
    // then main, called by the start-up code (which has no debug information)
    let main = frames.iter().find(|f| f.func == m.debug.routine("main")).expect("main's frame");
    let i = m.debug.vars.iter().find(|v| v.name == "i").unwrap();
    assert!(i.show_framed(&mem, &[], &m.debug, main.base).starts_with("10"), "main's i after the loop");
    // the program is the same as the debug information says: done() is reached
    let done = m.syms["done"];
    m.breakpoints.clear();
    m.until_routine = true;
    assert_eq!(m.run(Some(done), 1_000_000), Stop::Halt);
    let mem = m.peek(0, m.cpu.mem.len());
    assert!(m.debug.global("total", None).unwrap().show_framed(&mem, &[], &m.debug, None).starts_with("85"), "45 + 4! + squares[3]");
}

/// The power-saving modes stop the modules clocked from the system clock (DS70005399D sections 27.2.1, 27.2.2): Timer1
/// holds in Sleep, so a Sleep that only its match could end is a dead one, and in Idle it holds when SIDL (T1CON bit 13)
/// is set. Entering either mode clears the watchdog.
#[test]
fn timer1_stops_in_sleep_and_with_sidl_in_idle() {
    let setup = |pwrsav: u32, t1con: u16| {
        let mut m = MachineDs::new(dev()).unwrap();
        m.cpu.set_prog(0xAF20 / 2, 0xFF_FFFF & !(1 << 15)); // FWDTEN off
        m.cpu.set_prog(0, pwrsav);
        m.cpu.set_prog(1, 0); // nop
        m.cpu.set_prog(2, 0x37_FFFF); // bra .
        m.cpu.clock_reset();
        let (con, pr) = (m.cpu.p.a.t1con as u16, m.cpu.p.a.pr1 as u16);
        m.cpu.wr16(pr, 100);
        m.cpu.wr16(con, t1con);
        m.cpu.wr16(0x820, 1 << 1); // T1IE: a match would wake the part
        m
    };
    let mut sleep = setup(0xFE_4000, 0x8000);
    assert_eq!(sleep.run(Some(4), 1_000_000), Stop::Sleep, "nothing runs that could wake it");
    assert_eq!(sleep.cpu.rd16(sleep.cpu.p.a.tmr1 as u16), 0, "TMR1 held");
    let mut idle = setup(0xFE_4001, 0x8000);
    assert_eq!(idle.run(Some(4), 1_000_000), Stop::Halt, "the match wakes it from Idle");
    let mut sidl = setup(0xFE_4001, 0xA000);
    assert_eq!(sidl.run(Some(4), 1_000_000), Stop::Sleep, "SIDL stops Timer1 in Idle");
    // an asynchronous counter of the FRC (TCS = 1, TSYNC = 0, TECS = 11) runs in Sleep (DS70005399D section 19.0)
    let mut frc = setup(0xFE_4000, 0x8302);
    assert_eq!(frc.run(Some(4), 1_000_000), Stop::Halt, "the FRC counter's match wakes it from Sleep");
    let mut sync = setup(0xFE_4000, 0x8306);
    assert_eq!(sync.run(Some(4), 1_000_000), Stop::Sleep, "synchronised (TSYNC = 1), it stops with the system clock");
    // the watchdog count starts again at PWRSAV
    let mut w = setup(0xFE_4001, 0x8000);
    w.cpu.p.wdt_count = 1234;
    w.cpu.step();
    assert_eq!(w.cpu.p.wdt_count, 0);
}

/// A UART's baud clock stops in Sleep unless SLPEN (UxMODEH bit 15) is set: the character being sent waits, and one
/// arriving meanwhile is lost (DS70005399D Registers 15-1, 15-2).
#[test]
fn a_uart_waits_in_sleep_unless_slpen() {
    let run = |slpen: bool| {
        let mut c = core();
        c.wr16(0x238 + 8, 0); // U1BRG 0, BRGH 0: 16 cycles a bit, 160 a character
        c.wr16(0x238 + 2, if slpen { 0x8000 } else { 0 });
        c.wr16(0x238, 0x8030); // UARTEN, UTXEN, URXEN
        c.wr16(0x238 + 0x10, u16::from(b'A'));
        c.sleeping = Some(0);
        assert!(c.uart_feed(1, picsim::periph::RxStream { at: c.cycles + 10, words: vec![u16::from(b'Z')].into(), bit: Some(16), gap: 0, nine: false, bad_stop: false }));
        let start = c.cycles;
        c.cycles += 1000;
        c.advance_periph();
        let sent_asleep = c.p.tx.iter().count();
        c.sleeping = None;
        c.cycles += 1000;
        c.advance_periph();
        let got = c.p.uart[0].rx_fifo.len();
        (sent_asleep, c.p.tx.iter().map(|t| t.1 - start).collect::<Vec<_>>(), got)
    };
    let (asleep, at, got) = run(false);
    assert_eq!(asleep, 0, "nothing goes out while the clock is stopped");
    assert!(at.len() == 1 && at[0] > 1000, "sent after the wake-up: {at:?}");
    assert_eq!(got, 0, "the character that arrived asleep is lost");
    let (asleep, _, got) = run(true);
    assert_eq!(asleep, 1, "SLPEN: the UART keeps running");
    assert_eq!(got, 1);
}

/// An illegal opcode resets the part with IOPUWR (RCON bit 14) set (DS70005399D section 6.0, Register 6-1); program memory
/// and RAM are kept.
#[test]
fn an_illegal_opcode_resets_the_part() {
    let mut c = core();
    c.set_prog(0x200 / 2, 0x3F_0000); // DS70000602C 3.8.1: 0x3F in the upper byte is an illegal opcode
    c.pc = 0x200;
    c.mem[0x1000] = 0x5A;
    c.step();
    assert_eq!(c.pc, 0, "from the reset vector");
    assert!(c.peek(0xF81) & 0x40 != 0, "IOPUWR");
    assert_eq!(c.mem[0x1000], 0x5A, "RAM kept");
    assert!(c.notes.iter().any(|n| n.contains("illegal opcode")), "{:?}", c.notes);
}

/// A PORTx bit of a pin set as an analog input (ANSELx and TRISx set) reads 0, whatever is driven (DS70005399D section
/// 8.2); ANSELx holds only the pins with an analog function.
#[test]
fn an_analog_input_reads_0() {
    let mut c = core();
    let (ansel, tris, port) = (0xE1C_u16, 0xE1E_u16, 0xE20_u16); // ANSELB, TRISB, PORTB
    assert!(c.pin_feed(b'B', 0, 0xFFFF, 0xFFFF));
    c.wr16(tris, 0xFFFF);
    c.cycles += 1;
    c.advance_periph();
    let analog = 927; // ANSELB's pins (the device file's implemented bits)
    c.wr16(ansel, 0xFFFF);
    assert_eq!(c.rd16(ansel), analog);
    assert_eq!(c.rd16(port), !analog, "the analog inputs read 0");
    c.wr16(ansel, 0);
    assert_eq!(c.rd16(port), 0xFFFF);
}

/// Config FCKSM = 1x (the erased value) disables clock switching: OSWEN starts no switch (DS70005399D Register 28-5).
#[test]
fn fcksm_disables_clock_switching() {
    for (fosc_word, switches) in [(0xFF_FFFF, false), (0xFF_FFFF & !0x80, true)] {
        let mut c = core();
        c.set_prog(0xAF1C / 2, fosc_word); // FOSC: FCKSM is bits 7-6
        c.clock_reset();
        for b in [0x78u16, 0x9A] {
            c.wr8(0xF85, b as u8);
        }
        c.wr8(0xF85, 0x01); // NOSC = FRC with PLL
        for b in [0x46u16, 0x57] {
            c.wr8(0xF84, b as u8);
        }
        c.wr8(0xF84, 0x01); // OSWEN
        assert_eq!(c.clock.switch_at.is_some(), switches, "FOSC = {fosc_word:06X}");
    }
}
