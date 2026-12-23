//! CCP1..CCP5 of the PIC18(L)F2x/4xK22 in capture and compare mode and the pins they share with the ports (DS40001412H ch.14
//! p.173-201; `[A185]`-`[A187]` in `docs/FACTS-SIM.md`). Cycle numbers marked MDB are those of `tests/probe/ccp_k22.c` on MDB.

use devdesc::Device;
use picsim::Machine;
use std::path::Path;

/// (CCP, CCPTMRS register, shift of CxTSEL, IF register, IF bit, port, bit) on the 28-pin parts and with ports D and E.
const CCPS: [(u8, &str, u8, &str, u8, [(char, u8); 2]); 5] = [
    (1, "CCPTMRS0", 0, "PIR1", 2, [('C', 2), ('C', 2)]),
    (2, "CCPTMRS0", 3, "PIR2", 0, [('C', 1), ('C', 1)]),
    (3, "CCPTMRS0", 6, "PIR4", 0, [('B', 5), ('B', 5)]),
    (4, "CCPTMRS1", 0, "PIR4", 1, [('B', 0), ('D', 1)]),
    (5, "CCPTMRS1", 2, "PIR4", 2, [('A', 4), ('E', 2)]),
];

fn machine(part: &str) -> Machine {
    let dev = Device::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../devices/{part}.toml"))).unwrap();
    let mut m = Machine::new(dev).unwrap();
    m.cpu.p.board.fosc_mhz = 4.0;
    for p in ["ANSELA", "ANSELB", "ANSELC", "ANSELD", "ANSELE"] {
        if m.dev.find_sfr(p).is_some() {
            w(&mut m, p, 0);
        }
    }
    m
}

fn addr(m: &Machine, n: &str) -> u32 {
    m.dev.find_sfr(n).unwrap_or_else(|| panic!("no {n}")).addr
}

fn w(m: &mut Machine, n: &str, v: u8) {
    let a = addr(m, n);
    m.cpu.write(a, v);
}

fn r(m: &mut Machine, n: &str) -> u8 {
    let a = addr(m, n);
    m.cpu.read(a)
}

fn w16(m: &mut Machine, h: &str, l: &str, v: u16) {
    w(m, h, (v >> 8) as u8);
    w(m, l, v as u8);
}

fn ccpr(m: &mut Machine, n: u8) -> u16 {
    u16::from(r(m, &format!("CCPR{n}H"))) << 8 | u16::from(r(m, &format!("CCPR{n}L")))
}

/// Steps NOPs until cycle `t`.
fn run_to(m: &mut Machine, t: u64) {
    while m.cpu.cycles < t {
        m.cpu.step();
    }
}

fn pin(m: &mut Machine, p: (char, u8)) -> bool {
    r(m, &format!("PORT{}", p.0)) >> p.1 & 1 != 0
}

fn lat(m: &mut Machine, p: (char, u8), v: bool) {
    let n = format!("LAT{}", p.0);
    let old = r(m, &n);
    w(m, &n, old & !(1 << p.1) | u8::from(v) << p.1);
}

fn output(m: &mut Machine, p: (char, u8)) {
    let n = format!("TRIS{}", p.0);
    let old = r(m, &n);
    w(m, &n, old & !(1 << p.1));
}

/// Timer1 from 0 on FOSC/4 with CCPn = `mode`, CCPRn = `v`; returns the cycle it starts at.
fn start(m: &mut Machine, n: u8, mode: u8, v: u16) -> u64 {
    w(m, "T1CON", 0);
    w16(m, "TMR1H", "TMR1L", 0);
    w16(m, &format!("CCPR{n}H"), &format!("CCPR{n}L"), v);
    w(m, &format!("CCP{n}CON"), mode);
    w(m, "T1CON", 1);
    m.cpu.cycles
}

fn each(mut f: impl FnMut(&mut Machine, u8, (&str, u8), (char, u8), (&str, u8))) {
    for (big, part) in ["18F25K22", "18F45K22"].into_iter().enumerate() {
        for (n, sel, shift, pir, bit, pins) in CCPS {
            f(&mut machine(part), n, (sel, shift), pins[big], (pir, 1 << bit));
        }
    }
}

/// The CCP takes its pin only in the PWM modes and the compare modes that drive it (Figure 14-2 p.177: 1010 and 1011 leave the
/// pin alone); with the module off, and in capture mode, the pin shows LATx. MDB: the same on RC2.
#[test]
fn the_port_latch_drives_the_pin_unless_the_ccp_does() {
    each(|m, n, _, p, _| {
        output(m, p);
        for (mode, owned) in [(0u8, false), (1, false), (2, true), (3, false), (4, false), (5, false), (6, false), (7, false), (8, true), (10, false), (11, false), (12, true)] {
            for v in [true, false] {
                w(m, &format!("CCP{n}CON"), 0);
                w(m, &format!("CCP{n}CON"), mode);
                lat(m, p, v);
                m.cpu.step();
                assert_eq!(pin(m, p), v && !owned, "CCP{n} mode {mode:04b} LAT {v}");
            }
        }
        w(m, &format!("CCP{n}CON"), 0);
        lat(m, p, true);
        m.cpu.step();
        assert!(pin(m, p), "CCP{n} off again");
    });
}

/// The flag and the pin change in the cycle in which the timer becomes equal to CCPRx (`[A61]`; MDB: flag and pin at TMR1 = CCPR).
/// 1001 drives the pin high until the match (`[A186]`, MDB); the DCxB bits are unused.
#[test]
fn compare_modes_change_the_pin_and_the_flag_at_the_match() {
    each(|m, n, _, p, (pir, mask)| {
        output(m, p);
        for (mode, before, after) in [(0x02u8, false, true), (0x08, false, true), (0x09, true, false), (0x38, false, true)] {
            w(m, &format!("CCP{n}CON"), 0);
            lat(m, p, !before);
            w(m, pir, 0);
            let t0 = start(m, n, mode, 100);
            run_to(m, t0 + 99);
            assert_eq!((pin(m, p), r(m, pir) & mask), (before, 0), "CCP{n} {mode:02X} before the match");
            run_to(m, t0 + 100);
            assert_eq!(r(m, pir) & mask, mask, "CCP{n} {mode:02X} CCPxIF");
            run_to(m, t0 + 102);
            assert_eq!(pin(m, p), after, "CCP{n} {mode:02X} after the match");
            assert_eq!(r(m, &format!("CCP{n}CON")), mode, "nothing is written to CCPxCON (DC{n}B)");
        }
        // toggling goes on at every match of the free-running timer
        w(m, &format!("CCP{n}CON"), 0);
        let t0 = start(m, n, 2, 100);
        run_to(m, t0 + 65536 + 98);
        assert!(pin(m, p));
        run_to(m, t0 + 65536 + 103);
        assert!(!pin(m, p), "CCP{n} toggles back a timer period later");
    });
}

/// 1011: the timer is reset on the clock after the match without its interrupt flag: CCPRx is a period register (14.2.4 p.178).
#[test]
fn the_special_event_trigger_resets_the_timer() {
    each(|m, n, _, p, (pir, mask)| {
        output(m, p);
        w(m, "PIR1", 0);
        let t0 = start(m, n, 0x0B, 30);
        run_to(m, t0 + 30);
        assert_eq!((r(m, "TMR1L"), r(m, pir) & mask), (30, mask), "CCP{n}");
        w(m, pir, 0);
        run_to(m, t0 + 31);
        assert_eq!(r(m, "TMR1L"), 0, "CCP{n}: the next clock");
        run_to(m, t0 + 60);
        assert_eq!(r(m, pir) & mask, 0, "CCP{n}");
        run_to(m, t0 + 61);
        assert_eq!(r(m, pir) & mask, mask, "CCP{n}: every CCPR + 1 clocks");
        assert_eq!(r(m, "PIR1") & 1, 0, "TMR1IF stays clear");
        assert!(!pin(m, p));
    });
}

/// The special event trigger of CCP5 sets GO/DONE when the ADC is on (14.2.4 p.178); the other CCPs do not.
#[test]
fn the_ccp5_special_event_starts_a_conversion() {
    for (n, adon, starts) in [(5u8, 1u8, true), (5, 0, false), (4, 1, false), (1, 1, false)] {
        let mut m = machine("18F25K22");
        m.load_stimulus("[[adc]]\nchannel = 0\nvalue = 700\n").unwrap();
        w(&mut m, "ADCON2", 0x80 | 1 << 3 | 1); // right justified, ACQT 2 TAD, FOSC/8: TAD = 2 cycles
        w(&mut m, "ADCON0", adon);
        w(&mut m, "PIR1", 0);
        let t0 = start(&mut m, n, 0x0B, 1000);
        run_to(&mut m, t0 + 999);
        assert_eq!(r(&mut m, "ADCON0"), adon);
        run_to(&mut m, t0 + 1001);
        assert_eq!(r(&mut m, "ADCON0"), adon | if starts { 2 } else { 0 }, "CCP{n} ADON = {adon}");
        run_to(&mut m, t0 + 1000 + 13 * 2 + 1); // (2 + 11) TAD and one cycle
        let res = u16::from(r(&mut m, "ADRESH")) << 8 | u16::from(r(&mut m, "ADRESL"));
        assert_eq!((r(&mut m, "ADCON0") & 2, r(&mut m, "PIR1") >> 6 & 1, res == 700), (0, u8::from(starts), starts), "CCP{n} ADON = {adon}");
    }
}

/// Captures of an outside signal on every CCP and with every timer.
#[test]
fn capture_copies_the_selected_timer_at_the_edge() {
    each(|m, n, (sel, shift), p, (pir, mask)| {
        let stim: String = [(0, 0), (100, 1), (150, 0), (200, 1)].iter().map(|(at, v)| format!("[[pin]]\nport = \"{}\"\nbit = {}\nlevel = {v}\nat = {at}\n", p.0, p.1)).collect();
        m.load_stimulus(&stim).unwrap();
        for (code, t) in [(0u8, 1u8), (1, 3), (2, 5)] {
            w(m, sel, code << shift);
            w(m, &format!("T{t}CON"), 1);
        }
        w(m, &format!("CCP{n}CON"), 5); // CxTSEL = 10: Timer5, started last
        run_to(m, 90);
        assert_eq!((r(m, pir) & mask, ccpr(m, n)), (0, 0), "CCP{n}: no edge yet");
        run_to(m, 140);
        assert_eq!((r(m, pir) & mask, ccpr(m, n)), (mask, 100), "CCP{n}: rising edge at cycle 100");
        w(m, pir, 0);
        w(m, sel, 3 << shift); // reserved
        run_to(m, 220);
        assert_eq!((r(m, pir) & mask, ccpr(m, n)), (0, 100), "CCP{n}: CxTSEL = 11 is reserved");
        let noted = m.cpu.notes.iter().chain(&m.cpu.p.notes).any(|s| s.contains(&format!("CCP{n} ")));
        assert!(noted, "CCP{n}: and noted");
    });
}

/// Edges the program makes on the pin are captured too (14.1.1 note p.174), and MDB counts the same way.
#[test]
fn capture_edges_and_the_prescaler() {
    each(|m, n, _, p, (pir, mask)| {
        output(m, p);
        let con = format!("CCP{n}CON");
        let edge = |m: &mut Machine, v: bool| {
            lat(m, p, v);
            m.cpu.step();
            m.cpu.step();
            let hit = r(m, pir) & mask != 0;
            w(m, pir, 0);
            hit
        };
        for (mode, want) in [(4u8, [false, true, false, true]), (5, [true, false, true, false]), (1, [false; 4]), (3, [false; 4])] {
            lat(m, p, false);
            w(m, &con, 0);
            start(m, n, mode, 0xFFFF);
            m.cpu.step();
            w(m, pir, 0);
            for (k, hit) in want.into_iter().enumerate() {
                assert_eq!(edge(m, k % 2 == 0), hit, "CCP{n} mode {mode:04b} edge {k}");
            }
        }
        // every 4th and 16th rising edge; the count goes on over a change of the prescaler (14.1.4 p.175)
        w(m, &con, 0);
        w(m, &con, 6);
        m.cpu.step();
        let hits: Vec<usize> = (1..=8).filter(|_| { let h = edge(m, true); edge(m, false); h }).collect();
        assert_eq!(hits, [4, 8], "CCP{n} every 4th");
        for _ in 0..3 {
            assert!(!edge(m, true));
            edge(m, false);
        }
        w(m, &con, 7);
        m.cpu.step();
        let hits: Vec<usize> = (4..=20).filter(|_| { let h = edge(m, true); edge(m, false); h }).collect();
        assert_eq!(hits, [16], "CCP{n} every 16th: the 3 edges before count");
        w(m, &con, 6);
        m.cpu.step();
        w(m, &con, 0); // off clears the count
        w(m, &con, 6);
        m.cpu.step();
        let hits: Vec<usize> = (1..=4).filter(|_| { let h = edge(m, true); edge(m, false); h }).collect();
        assert_eq!(hits, [4], "CCP{n} after off");
    });
}

/// Without anything unsupported selected there is no note, and the registers count as modelled.
#[test]
fn capture_and_compare_leave_no_note() {
    each(|m, n, (sel, _), p, _| {
        output(m, p);
        w(m, sel, 0);
        for mode in [2, 4, 5, 6, 7, 8, 9, 10, 11] {
            w(m, &format!("CCP{n}CON"), 0);
            start(m, n, mode, 20);
            for _ in 0..60 {
                m.cpu.step();
            }
        }
        ccpr(m, n);
        let notes: Vec<_> = m.cpu.notes.iter().chain(&m.cpu.p.notes).filter(|s| s.contains("CCP")).collect();
        assert!(notes.is_empty(), "CCP{n}: {notes:?}");
        assert!(!m.cpu.m.unmodelled.iter().any(|s| s.starts_with("CCP")), "{:?}", m.cpu.m.unmodelled);
        for mode in [1, 3] {
            w(m, &format!("CCP{n}CON"), mode);
            m.cpu.step();
        }
        assert!(m.cpu.notes.iter().chain(&m.cpu.p.notes).any(|s| s.contains("reserved")), "CCP{n}: 0001 and 0011");
    });
}

/// The CONFIG3H pin choices (Table 14-2 p.174) move the capture input as well as the output.
#[test]
fn ccp2mx_and_ccp3mx_move_the_capture_pins() {
    for (part, ccp3_alt) in [("18F25K22", ('C', 6)), ("18F45K22", ('E', 0))] {
        for (n, alt, old) in [(2u8, ('B', 3), ('C', 1)), (3, ccp3_alt, ('B', 5))] {
            let mut m = machine(part);
            m.cpu.p.route_k22_ccp(false, false);
            for p in [alt, old] {
                output(&mut m, p);
            }
            w(&mut m, &format!("CCP{n}CON"), 5);
            w(&mut m, "T1CON", 1);
            for (p, hit) in [(old, false), (alt, true)] {
                lat(&mut m, p, true);
                m.cpu.step();
                m.cpu.step();
                assert_eq!(ccpr(&mut m, n) != 0, hit, "{part} CCP{n} R{}{}", p.0, p.1);
            }
        }
    }
}

/// The pin log has the change when the module takes the pin or gives it back to the port, once.
#[test]
fn the_pin_log_shows_the_pin_changing_hands() {
    each(|m, n, _, p, _| {
        output(m, p);
        lat(m, p, true);
        m.cpu.step();
        let n0 = m.cpu.p.pin_log.len();
        for (mode, level) in [(8u8, Some(false)), (9, Some(true)), (0, None), (12, Some(false)), (10, Some(true))] {
            let k = m.cpu.p.pin_log.len();
            w(m, &format!("CCP{n}CON"), mode);
            let new: Vec<_> = m.cpu.p.pin_log.iter().skip(k).map(|e| (e.1 as char, e.2, e.3)).collect();
            assert_eq!(new, level.map(|l| (p.0, p.1, l)).into_iter().collect::<Vec<_>>(), "CCP{n} to {mode:04b}");
        }
        assert_eq!(m.cpu.p.pin_log.len(), n0 + 4);
    });
}

/// Modes 1010 and 1011 leave the pin "unaffected" (Registers 14-1, 14-2 p.198-201), also the level that a mode which drives the pin starts from.
#[test]
fn the_modes_without_a_pin_leave_the_output_latch_alone() {
    each(|m, n, _, p, _| {
        for mode in [0x0A, 0x0B] {
            output(m, p);
            lat(m, p, false);
            let t = start(m, n, mode, 30);
            run_to(m, t + 45); // the special event has restarted the timer: the next match is at t + 61
            w(m, &format!("CCP{n}CON"), 0x02);
            m.cpu.step();
            assert!(!pin(m, p), "CCP{n} mode {mode:X}");
            w(m, &format!("CCP{n}CON"), 0);
        }
    });
}

/// Compare does not work properly in Sleep (14.2.5 p.178) and without FRC the ADC has no clock there (17.2.7 p.293): no conversion.
#[test]
fn a_special_event_in_sleep_starts_no_conversion() {
    let mut m = machine("18F45K22");
    m.load_hex(":0200000003 00FB\n:00000001FF\n".replace(' ', "").as_str()).unwrap(); // SLEEP
    w(&mut m, "ADCON2", 0x80 | 1 << 3 | 1);
    w(&mut m, "ADCON0", 1);
    w16(&mut m, "CCPR5H", "CCPR5L", 10);
    w(&mut m, "CCP5CON", 0x0B);
    w(&mut m, "PIE4", 4);
    w(&mut m, "INTCON", 0x40);
    w(&mut m, "T1CON", 0x8D); // SOSC, not synchronised
    while m.cpu.cycles < 5000 && m.cpu.pc <= 2 {
        m.cpu.step();
    }
    assert!((200..1000).contains(&m.cpu.cycles), "woke at {}", m.cpu.cycles);
    assert_eq!(r(&mut m, "PIR4") & 4, 4);
    let t = m.cpu.cycles;
    run_to(&mut m, t + 100);
    assert_eq!((r(&mut m, "ADCON0") & 2, r(&mut m, "PIR1") >> 6 & 1), (0, 0));
}
