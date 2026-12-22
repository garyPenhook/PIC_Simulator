//! CLC1-CLC4 on the PIC16 parts (`[A174]`-`[A176]`): PIC16F171xx (DS40002343F ch.30), PIC16F131xx (DS40002519D ch.28), PIC16F132xx
//! (DS40002686B ch.28), PIC16F153xx (DS40001897C ch.31), PIC16F180x6 (DS40002325C ch.28), PIC16F183xx (DS40001839E, DS40001799F ch.21).

use devdesc::Device;
use picsim::machine16::Machine16;
use std::path::Path;

fn machine(part: &str, words: &[u16]) -> Machine16 {
    let dev = Device::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../devices/{part}.toml"))).unwrap();
    let mut m = Machine16::new(dev).unwrap();
    let mut text = String::new();
    for (i, &w) in words.iter().enumerate() {
        let a = 2 * i;
        let rec = [2u8, (a >> 8) as u8, a as u8, 0, w as u8, (w >> 8) as u8];
        let sum = rec.iter().fold(0u8, |s, &x| s.wrapping_add(x));
        text += &format!(":{}{:02X}\n", rec.iter().map(|x| format!("{x:02X}")).collect::<String>(), sum.wrapping_neg());
    }
    m.load_hex(&(text + ":00000001FF\n")).unwrap();
    m
}

/// One cycle a step.
const NOPS: [u16; 1024] = [0; 1024];

fn a(m: &Machine16, n: &str) -> u32 {
    m.dev.find_sfr(n).unwrap_or_else(|| panic!("no {n}")).addr
}
fn r(m: &mut Machine16, n: &str) -> u8 {
    let x = a(m, n);
    m.cpu.read(x)
}
fn w(m: &mut Machine16, n: &str, v: u8) {
    let x = a(m, n);
    m.cpu.write(x, v);
}
fn field(m: &Machine16, name: &str) -> (String, u8) {
    m.dev.sfr.iter().find_map(|s| s.fields.iter().find(|f| f.name == name).map(|f| (s.name.clone(), 1u8 << f.pos))).unwrap_or_else(|| panic!("no {name}"))
}
fn flag(m: &mut Machine16, name: &str) -> bool {
    let (reg, mask) = field(m, name);
    r(m, &reg) & mask != 0
}
fn clear(m: &mut Machine16, name: &str) {
    let (reg, mask) = field(m, name);
    let v = r(m, &reg);
    w(m, &reg, v & !mask);
}
fn run_to(m: &mut Machine16, c: u64) {
    while m.cpu.cycles < c {
        m.cpu.step();
    }
}

/// Write register `reg` (CON, POL, SEL0..) of cell `n`, through CLCSELECT where the part has one.
fn cw(m: &mut Machine16, n: u8, reg: &str, v: u8) {
    if m.dev.find_sfr("CLCSELECT").is_some() {
        w(m, "CLCSELECT", n - 1);
        w(m, &format!("CLCn{reg}"), v);
    } else {
        w(m, &format!("CLC{n}{reg}"), v);
    }
}
fn cr(m: &mut Machine16, n: u8, reg: &str) -> u8 {
    if m.dev.find_sfr("CLCSELECT").is_some() {
        w(m, "CLCSELECT", n - 1);
        r(m, &format!("CLCn{reg}"))
    } else {
        r(m, &format!("CLC{n}{reg}"))
    }
}
fn cell(m: &mut Machine16, n: u8, sel: [u8; 4], gls: [u8; 4], pol: u8, con: u8) {
    cw(m, n, "CON", 0);
    for k in 0..4 {
        cw(m, n, &format!("SEL{k}"), sel[k]);
        cw(m, n, &format!("GLS{k}"), gls[k]);
    }
    cw(m, n, "POL", pol);
    cw(m, n, "CON", con);
}
fn out(m: &mut Machine16, n: u8) -> bool {
    let d = r(m, "CLCDATA") >> (n - 1) & 1 != 0;
    assert_eq!(cr(m, n, "CON") & 0x20 != 0, d, "CLC{n}: OUT and CLCDATA agree");
    d
}
/// A cell that repeats its data input 1: gate 1 = input, gate 2 = 1, AND-OR.
fn follow(m: &mut Machine16, n: u8, src: u8, con: u8) {
    cell(m, n, [src, 0, 0, 0], [0x02, 0, 0, 0], 0x02, 0x80 | con);
}
/// CLCIN0PPS-CLCIN3PPS name RA0, RA1, RA2, RA4 (digital inputs).
fn inputs(m: &mut Machine16) {
    w(m, "ANSELA", 0);
    for (k, b) in [0u8, 1, 2, 4].into_iter().enumerate() {
        w(m, &format!("CLCIN{k}PPS"), b);
    }
}

/// (part, cells, DyS of CLC1, RxyPPS code of CLC1OUT)
const PARTS: [(&str, u8, u8, u8); 14] = [
    ("16F17146", 4, 35, 1),
    ("16F17126", 4, 35, 1),
    ("16F13145", 4, 35, 1),
    ("16F13245", 4, 35, 1),
    ("16F18076", 4, 28, 1),
    ("16F18056", 4, 28, 1),
    ("16F15313", 4, 26, 1),
    ("16LF15324", 4, 26, 1),
    ("16F15386", 4, 26, 1),
    ("16F18313", 2, 4, 4),
    ("16LF18323", 2, 4, 4),
    ("16F18324", 4, 4, 4),
    ("16F18345", 4, 4, 4),
    ("16F18346", 4, 4, 4),
];

/// Every cell of every family: a pin through the cell to CLCxOUT, CLCDATA, the flags, another cell and a pin.
#[test]
fn a_pin_goes_through_a_cell_to_the_registers_the_flag_another_cell_and_a_pin() {
    for (part, cells, dys, code) in PARTS {
        for n in 1..=cells {
            let mut m = machine(part, &NOPS);
            inputs(&mut m);
            m.cpu.pin_feed(b'A', 0, 0x17, 0);
            m.cpu.pin_feed(b'A', 200, 1, 1);
            m.cpu.pin_feed(b'A', 300, 1, 0);
            follow(&mut m, n, 0, 0x10); // INTP
            let next = n % cells + 1;
            follow(&mut m, next, dys + n - 1, 0x08); // INTN
            w(&mut m, "RA5PPS", code + next - 1);
            w(&mut m, "TRISA", !0x20);
            run_to(&mut m, 199);
            assert!(!out(&mut m, n) && !out(&mut m, next), "{part} CLC{n}");
            assert_eq!(r(&mut m, "PORTA") & 0x20, 0);
            run_to(&mut m, 201);
            assert!(out(&mut m, n) && out(&mut m, next), "{part} CLC{n}");
            run_to(&mut m, 203);
            assert_eq!(r(&mut m, "PORTA") & 0x20, 0x20, "{part} CLC{next} on RA5");
            assert!(flag(&mut m, &format!("CLC{n}IF")) && !flag(&mut m, &format!("CLC{next}IF")), "{part}: INTP only on CLC{n}");
            clear(&mut m, &format!("CLC{n}IF"));
            run_to(&mut m, 303);
            assert!(!out(&mut m, n) && !out(&mut m, next), "{part} CLC{n}");
            assert_eq!(r(&mut m, "PORTA") & 0x20, 0);
            assert!(!flag(&mut m, &format!("CLC{n}IF")) && flag(&mut m, &format!("CLC{next}IF")), "{part}: INTN only on CLC{next}");
            assert!(!m.cpu.notes.iter().any(|x| x.contains("CLC") || x.contains("this RxyPPS")), "{part}: {:?}", m.cpu.notes);
            assert!(m.cpu.unmodelled.is_empty(), "{part}: {:?}", m.cpu.unmodelled);
        }
    }
}

#[test]
fn the_four_inputs_and_all_logic_modes_follow_the_truth_table() {
    // gates 1-4 = inputs 0-3; the reference is written out from Figure 30-3 (DS40002343F p.373)
    let mut m = machine("16F17146", &NOPS);
    inputs(&mut m);
    let mut seed = 0x1234_5678u32;
    for mode in 0..8u8 {
        cell(&mut m, 2, [0, 1, 2, 3], [0x02, 0x08, 0x20, 0x80], 0, 0x80 | mode);
        let (mut q, mut prev) = (false, true);
        let mut first = true;
        for step in 0..200 {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            let v = (seed >> 16) as u8 & 15;
            let at = m.cpu.cycles + 1;
            m.cpu.pin_feed(b'A', at, 0x17, v & 7 | (v & 8) << 1);
            m.cpu.step();
            m.cpu.step();
            let [g1, g2, g3, g4] = [v & 1 != 0, v & 2 != 0, v & 4 != 0, v & 8 != 0];
            let rise = g1 && !prev;
            prev = g1;
            q = match mode {
                0 => g1 && g2 || g3 && g4,
                1 => (g1 || g2) ^ (g3 || g4),
                2 => v == 15,
                3 => !(g3 || g4) && (g1 || g2 || q),
                4 => !g3 && (g4 || if rise { g2 } else { q }),
                5 => !g3 && if rise { g2 || g4 } else { q },
                6 => !g3 && if rise { g2 && !q || !g4 && q } else { q },
                _ => !g1 && (g4 || if g3 { g2 } else { q }),
            };
            // the state from before the first known clock level is not compared
            if first && matches!(mode, 3..=7) {
                first = q != out(&mut m, 2);
                q = out(&mut m, 2);
                continue;
            }
            assert_eq!(out(&mut m, 2), q, "mode {mode} step {step} inputs {v:04b}");
        }
    }
}

/// Cells on a common clock take each other's old outputs, in whichever order they are chained.
#[test]
fn chained_flip_flops_shift_one_place_a_clock() {
    for order in [[1u8, 2, 3, 4], [4, 3, 2, 1], [2, 4, 1, 3]] {
        let mut m = machine("16F15324", &NOPS);
        inputs(&mut m);
        m.cpu.pin_feed(b'A', 0, 0x17, 0x02); // data (CLCIN1) 1, clock (CLCIN0) 0
        let mut src = 1;
        for n in order {
            cell(&mut m, n, [0, src, 0, 0], [0x02, 0x08, 0, 0], 0, 0x84);
            src = 25 + n;
        }
        for clocks in 1..=4 {
            let t = m.cpu.cycles;
            m.cpu.pin_feed(b'A', t + 2, 1, 1);
            m.cpu.pin_feed(b'A', t + 4, 1, 0);
            run_to(&mut m, t + 6);
            for (k, n) in order.into_iter().enumerate() {
                assert_eq!(out(&mut m, n), k < clocks, "{order:?}: CLC{n} after {clocks} clocks");
            }
        }
    }
}

#[test]
fn both_edges_inside_one_two_cycle_instruction_are_seen() {
    // GOTO $: every step takes two cycles; the pulse is one cycle long
    for start in 100..104 {
        let mut m = machine("16F17146", &[0x2800]);
        inputs(&mut m);
        m.cpu.pin_feed(b'A', 0, 0x17, 0);
        m.cpu.pin_feed(b'A', start, 1, 1);
        m.cpu.pin_feed(b'A', start + 1, 1, 0);
        // toggle: J = K = 1
        cell(&mut m, 1, [0; 4], [0x02, 0, 0, 0], 0x0A, 0x86);
        run_to(&mut m, 120);
        assert!(out(&mut m, 1), "pulse at {start}");
    }
}

#[test]
fn a_latch_of_two_gates_settles_and_a_ring_is_reported() {
    let mut m = machine("16F18346", &NOPS);
    inputs(&mut m);
    m.cpu.pin_feed(b'A', 0, 0x17, 0);
    // two cross-coupled NORs: out = !(in | other), each on one input pin
    cell(&mut m, 1, [0, 5, 0, 0], [0x0A, 0, 0, 0], 0x82, 0x80);
    cell(&mut m, 2, [1, 4, 0, 0], [0x0A, 0, 0, 0], 0x82, 0x80);
    m.cpu.pin_feed(b'A', 100, 1, 1);
    m.cpu.pin_feed(b'A', 110, 1, 0);
    run_to(&mut m, 120);
    assert!(!out(&mut m, 1) && out(&mut m, 2));
    m.cpu.pin_feed(b'A', 130, 2, 2);
    m.cpu.pin_feed(b'A', 140, 2, 0);
    run_to(&mut m, 150);
    assert!(out(&mut m, 1) && !out(&mut m, 2));
    assert!(!m.cpu.notes.iter().any(|x| x.contains("does not settle")), "{:?}", m.cpu.notes);
    follow(&mut m, 3, 6, 0);
    assert!(!m.cpu.notes.iter().any(|x| x.contains("does not settle")));
    cell(&mut m, 3, [6, 0, 0, 0], [0x02, 0, 0, 0], 0x82, 0x80); // out = !out
    assert!(m.cpu.notes.iter().any(|x| x.contains("does not settle")));
}

#[test]
fn peripheral_inputs_reach_the_cell() {
    // a read of PORTx and the cell show the same waveform
    for (part, dys, code, pwm) in [("16F13145", 47, 0x2C, 1u8), ("16F15324", 17, 0x0B, 3), ("16F18076", 21, 0x0B, 3), ("16F18346", 16, 0x02, 5)] {
        let mut m = machine(part, &NOPS);
        w(&mut m, "ANSELA", 0);
        follow(&mut m, 1, dys, 0);
        w(&mut m, "RA5PPS", code);
        w(&mut m, "TRISA", !0x20);
        let pr = if m.dev.find_sfr("T2PR").is_some() { "T2PR" } else { "PR2" };
        w(&mut m, pr, 19);
        w(&mut m, &format!("PWM{pwm}DCH"), 5);
        w(&mut m, &format!("PWM{pwm}CON"), 0x80);
        let new = m.dev.find_sfr("T2CLKCON").is_some();
        if new {
            w(&mut m, "T2CLKCON", 1);
        }
        w(&mut m, "T2CON", if new { 0x80 } else { 0x04 });
        let mut high = 0;
        for _ in 0..200 {
            m.cpu.step();
            let pin = r(&mut m, "PORTA") & 0x20 != 0;
            let v = out(&mut m, 1);
            assert_eq!(pin, v, "{part} at {}", m.cpu.cycles);
            high += u32::from(v);
        }
        assert!((40..=60).contains(&high), "{part}: {high} of 200 cycles high at 25 %");
    }
}

#[test]
fn the_uart_line_is_an_input() {
    for (part, dys, code) in [("16F17146", 39, 0x13), ("16F15324", 31, 0x0F), ("16F18076", 32, 0x0E), ("16F18346", 22, 0x14)] {
        let mut m = machine(part, &NOPS);
        w(&mut m, "ANSELA", 0);
        follow(&mut m, 1, dys, 0);
        w(&mut m, "RA5PPS", code);
        w(&mut m, "TRISA", !0x20);
        w(&mut m, "SP1BRGL", 1);
        w(&mut m, "TX1STA", 0x24);
        w(&mut m, "RC1STA", 0x80);
        run_to(&mut m, 10);
        assert!(out(&mut m, 1), "{part}: the idle line is high");
        w(&mut m, "TX1REG", 0x55);
        let (mut edges, mut last) = (0, true);
        let mut pin = r(&mut m, "PORTA") & 0x20 != 0;
        for _ in 0..200 {
            m.cpu.step();
            let v = out(&mut m, 1);
            assert_eq!(v, pin, "{part}: the cell follows the line by one cycle");
            pin = r(&mut m, "PORTA") & 0x20 != 0;
            edges += u32::from(v != last);
            last = v;
        }
        assert_eq!(edges, 10, "{part}: 0x55 with start and stop bits has ten edges");
    }
}

#[test]
fn comparator_ccp_and_iocif_are_inputs() {
    let mut m = machine("16F15324", &NOPS);
    m.cpu.analog_feed(b'A', 0, 100, 2.0);
    w(&mut m, "FVRCON", 0x84);
    w(&mut m, "CM1NCH", 6);
    w(&mut m, "CM1PCH", 0);
    w(&mut m, "CM1CON0", 0x80);
    follow(&mut m, 1, 22, 0);
    run_to(&mut m, 98);
    assert!(!out(&mut m, 1));
    run_to(&mut m, 101);
    assert!(out(&mut m, 1), "C1OUT");
    // IOCIF: a rising edge of RA2, cleared by software
    w(&mut m, "ANSELA", 0);
    w(&mut m, "IOCAP", 4);
    follow(&mut m, 2, 25, 0);
    m.cpu.pin_feed(b'A', 120, 4, 4);
    run_to(&mut m, 119);
    assert!(!out(&mut m, 2));
    run_to(&mut m, 121);
    assert!(out(&mut m, 2), "IOCIF");
    w(&mut m, "IOCAF", 0);
    m.cpu.step();
    m.cpu.step();
    assert!(!out(&mut m, 2));
}

#[test]
fn sources_that_are_not_modelled_read_low_with_a_note() {
    for (part, dys) in [("16F17146", 4), ("16F18076", 25), ("16F15313", 21), ("16F18346", 8), ("16F13145", 22)] {
        let mut m = machine(part, &NOPS);
        follow(&mut m, 1, dys, 0);
        assert!(!out(&mut m, 1));
        assert!(m.cpu.notes.iter().any(|x| x.contains(&format!("CLC1 data input {dys} "))), "{part}: {:?}", m.cpu.notes);
    }
}

#[test]
fn clcselect_banks_the_registers() {
    let mut m = machine("16F17146", &NOPS);
    for n in 1..=4 {
        cw(&mut m, n, "SEL0", 10 + n);
        cw(&mut m, n, "GLS3", 0x10 + n);
        cw(&mut m, n, "POL", 0x80 | n);
    }
    for n in 1..=4 {
        assert_eq!((cr(&mut m, n, "SEL0"), cr(&mut m, n, "GLS3"), cr(&mut m, n, "POL")), (10 + n, 0x10 + n, 0x80 | n));
    }
    w(&mut m, "CLCSELECT", 9);
    assert_eq!(r(&mut m, "CLCnSEL0"), 0);
    w(&mut m, "CLCnSEL0", 0x55);
    assert_eq!(r(&mut m, "CLCnSEL0"), 0);
    assert_eq!(cr(&mut m, 1, "SEL0"), 11);
    assert!(m.cpu.notes.iter().any(|x| x.starts_with("CLCSELECT = 9")));
}

#[test]
fn out_and_clcdata_are_read_only_and_a_disabled_cell_is_low() {
    for (part, md) in [("16F17146", true), ("16F18346", true), ("16F18076", false)] {
        let mut m = machine(part, &NOPS);
        cell(&mut m, 1, [0; 4], [0; 4], 0x80, 0x80); // constant 1
        assert!(out(&mut m, 1), "{part}");
        w(&mut m, "CLCDATA", 0);
        assert!(out(&mut m, 1), "{part}");
        cw(&mut m, 1, "CON", 0x20);
        assert_eq!(cr(&mut m, 1, "CON"), 0, "{part}: EN = 0, OUT not written");
        cw(&mut m, 1, "CON", 0x80);
        if md {
            let (reg, mask) = field(&m, "CLC1MD");
            w(&mut m, &reg, mask);
            m.cpu.step();
            assert!(!out(&mut m, 1), "{part}: CLC1MD");
            w(&mut m, &reg, 0);
            m.cpu.step();
            assert!(out(&mut m, 1), "{part}");
        }
    }
}

/// 30.3 p.374, 30.8.3 p.378: a Reset clears CLCnCON and POL; the selections and gate polarities stay.
#[test]
fn a_reset_clears_con_and_pol_only() {
    for part in ["16F17146", "16F15324", "16F18346"] {
        let mut m = machine(part, &[0x0000, 0x0001]); // NOP, RESET
        for n in 1..=2 {
            cell(&mut m, n, [n; 4], [0; 4], 0x85, 0x90);
        }
        m.cpu.step();
        assert_eq!(r(&mut m, "CLCDATA"), 3);
        m.cpu.step();
        assert_eq!(m.cpu.pc, 0, "{part}");
        assert_eq!(r(&mut m, "CLCDATA"), 0, "{part}");
        for n in 1..=2 {
            assert_eq!((cr(&mut m, n, "CON"), cr(&mut m, n, "POL"), cr(&mut m, n, "SEL3")), (0, 0x05, n), "{part}: POL = 0, the gate polarities stay");
        }
    }
}

/// 30.5 p.374: the cells go on in Sleep; the interrupt wakes the part. Through `run`, so with the lazy sync.
#[test]
fn a_cell_wakes_the_part_and_the_run_is_the_same_as_step_by_step() {
    // NOP; SLEEP; NOP; GOTO $
    let words = [0x0000, 0x0063, 0x0000, 0x2803];
    for (part, dys) in [("16F17146", 35), ("16F15324", 26), ("16F18076", 28), ("16F18346", 4)] {
        let build = || {
            let mut m = machine(part, &words);
            inputs(&mut m);
            m.cpu.pin_feed(b'A', 0, 0x17, 0);
            for k in 0..6 {
                m.cpu.pin_feed(b'A', 1000 + 700 * k, 1, 1);
                m.cpu.pin_feed(b'A', 1300 + 700 * k, 1, 0);
            }
            cell(&mut m, 1, [0; 4], [0x02, 0, 0, 0], 0x0A, 0x86); // toggles on each rising edge
            cell(&mut m, 2, [dys, 0, 0, 0], [0x02, 0, 0, 0], 0x0A, 0x96); // and divides by 4, INTP
            let (pir, mask) = field(&m, "CLC2IF");
            w(&mut m, &pir.replace("PIR", "PIE"), mask);
            w(&mut m, "INTCON", 0x40);
            m
        };
        let mut m = build();
        run_to(&mut m, 5000);
        assert!(!m.cpu.asleep(), "{part}");
        assert!(flag(&mut m, "CLC2IF"));
        let mut l = build();
        l.run(None, 5000);
        assert!(!l.cpu.asleep(), "{part}");
        for reg in ["CLCDATA", "PORTA"] {
            assert_eq!(r(&mut l, reg), r(&mut m, reg), "{part} {reg}");
        }
        assert!(flag(&mut l, "CLC2IF"));
    }
}

/// Every pulse the cell repeats is on its pin, wherever in an instruction it falls, also in Doze.
#[test]
fn a_pulse_inside_an_instruction_reaches_the_pin() {
    for (doze, width) in [(0, 1), (0x42, 1), (0x42, 3), (0x47, 1)] {
        for start in 1000..1010 {
            let mut m = machine("16F15324", &[0x2800]); // GOTO $
            inputs(&mut m);
            m.cpu.pin_feed(b'A', 0, 0x17, 0);
            m.cpu.pin_feed(b'A', start, 1, 1);
            m.cpu.pin_feed(b'A', start + width, 1, 0);
            follow(&mut m, 1, 0, 0);
            w(&mut m, "RA5PPS", 1);
            w(&mut m, "TRISA", !0x20);
            w(&mut m, "IOCAP", 0x21);
            w(&mut m, "CPUDOZE", doze);
            run_to(&mut m, 3000);
            assert_eq!(r(&mut m, "IOCAF"), 0x21, "CPUDOZE {doze:#x} pulse of {width} at {start}");
        }
    }
}

/// A divider clocked by the PWM counts every period, however long the instructions are.
#[test]
fn a_cell_counts_every_pwm_pulse_in_doze() {
    for (duty, doze) in [(5, 0), (1, 0), (5, 0x40), (5, 0x47), (1, 0x47)] {
        let mut m = machine("16F15324", &[0x2800]);
        cell(&mut m, 1, [17, 0, 0, 0], [0x02, 0, 0, 0], 0x0A, 0x86); // J = K = 1, clock PWM3
        cell(&mut m, 2, [26, 0, 0, 0], [0x02, 0, 0, 0], 0x0A, 0x86);
        cell(&mut m, 3, [27, 0, 0, 0], [0x02, 0, 0, 0], 0x0A, 0x86);
        cell(&mut m, 4, [28, 0, 0, 0], [0x02, 0, 0, 0], 0x0A, 0x96); // INTP: every 16th period
        w(&mut m, "T2PR", 63);
        w(&mut m, "PWM3DCH", duty);
        w(&mut m, "PWM3CON", 0x80);
        w(&mut m, "T2CLKCON", 1);
        w(&mut m, "T2CON", 0x80);
        w(&mut m, "CPUDOZE", doze);
        // the first flag comes with the 8th rising edge, then every 16 periods of 64 cycles
        let mut seen = Vec::new();
        while m.cpu.cycles < 10_000 {
            m.cpu.step();
            if flag(&mut m, "CLC4IF") {
                clear(&mut m, "CLC4IF");
                seen.push(m.cpu.cycles);
            }
        }
        assert!((9..=10).contains(&seen.len()), "duty {duty} CPUDOZE {doze:#x}: {seen:?}");
        assert!(seen.windows(2).all(|p| (p[1] - p[0]).abs_diff(1024) <= 512), "duty {duty} CPUDOZE {doze:#x}: {seen:?}");
    }
}

#[test]
fn a_write_to_pir0_does_not_move_iocif() {
    let mut m = machine("16F15324", &NOPS);
    inputs(&mut m);
    m.cpu.pin_feed(b'A', 0, 0x17, 0);
    m.cpu.pin_feed(b'A', 50, 4, 4);
    w(&mut m, "IOCAP", 4);
    cell(&mut m, 1, [25, 0, 0, 0], [0x02, 0, 0, 0], 0x0A, 0x86); // toggles on each rise of IOCIF
    run_to(&mut m, 60);
    assert!(out(&mut m, 1));
    for _ in 0..3 {
        w(&mut m, "PIR0", 0);
        m.cpu.step();
        assert!(out(&mut m, 1) && flag(&mut m, "IOCIF"));
    }
}

/// `CLRF IOCAF` in the very cycle of another enabled edge: IOCIF falls and rises again, for the cell too.
#[test]
fn an_edge_in_the_cycle_that_clears_the_flags_is_a_new_rise() {
    for edge in 48..56 {
        let iocaf = {
            let m = machine("16F15324", &[]);
            a(&m, "IOCAF") as u16
        };
        let mut words = [0u16; 1024];
        words[50] = 0x0140 | iocaf >> 7; // MOVLB (BSR)
        words[51] = 0x0180 | iocaf & 0x7F; // CLRF IOCAF
        let build = || {
            let mut m = machine("16F15324", &words);
            inputs(&mut m);
            m.cpu.pin_feed(b'A', 0, 0x17, 0);
            m.cpu.pin_feed(b'A', 20, 4, 4);
            m.cpu.pin_feed(b'A', edge, 1, 1);
            w(&mut m, "IOCAP", 5);
            cell(&mut m, 1, [25, 0, 0, 0], [0x02, 0, 0, 0], 0x0A, 0x86);
            m
        };
        // cleared at the end of cycle 52; an edge up to 51 is cleared with the first, a later one is a second rise
        let want = edge < 52;
        let mut m = build();
        run_to(&mut m, 70);
        assert_eq!(out(&mut m, 1), want, "edge at {edge}");
        assert_eq!(r(&mut m, "IOCAF"), u8::from(!want), "edge at {edge}");
        let mut l = build();
        l.run(None, 70);
        assert_eq!(out(&mut l, 1), want, "edge at {edge}, run");
    }
}

/// Both inputs of a latch made of two NORs are released in one cycle: one clean edge for the cells it clocks.
#[test]
fn a_latch_released_on_both_sides_gives_one_edge() {
    let mut m = machine("16F18346", &NOPS);
    inputs(&mut m);
    m.cpu.pin_feed(b'A', 0, 0x17, 3);
    m.cpu.pin_feed(b'A', 100, 3, 0);
    cell(&mut m, 1, [0, 5, 0, 0], [0x0A, 0, 0, 0], 0x82, 0x80);
    cell(&mut m, 2, [1, 4, 0, 0], [0x0A, 0, 0, 0], 0x82, 0x80);
    cell(&mut m, 3, [4, 0, 0, 0], [0x02, 0, 0, 0], 0x0A, 0x86);
    cell(&mut m, 4, [6, 0, 0, 0], [0x02, 0, 0, 0], 0x0A, 0x86);
    run_to(&mut m, 90);
    assert_eq!(r(&mut m, "CLCDATA"), 0);
    for n in 1..=4 {
        let c = cr(&mut m, n, "CON");
        cw(&mut m, n, "CON", c | 0x18);
    }
    run_to(&mut m, 110);
    assert_eq!(r(&mut m, "CLCDATA"), 0x0D);
    assert!(flag(&mut m, "CLC1IF") && !flag(&mut m, "CLC2IF") && flag(&mut m, "CLC3IF") && flag(&mut m, "CLC4IF"));
    assert!(!m.cpu.notes.iter().any(|x| x.contains("does not settle")));
}

/// CLC2 = RA0 and not CLC1, where CLC1 repeats RA0: always 0, in either order of the cells, for the flag, a latch and a clock.
#[test]
fn a_cell_that_is_logically_constant_gives_no_edge() {
    for (rep, and) in [(1u8, 2u8), (2, 1)] {
        let mut m = machine("16F15324", &NOPS);
        inputs(&mut m);
        m.cpu.pin_feed(b'A', 0, 0x17, 0);
        for k in 0..5 {
            m.cpu.pin_feed(b'A', 100 + 10 * k, 1, 1 - (k & 1) as u8);
        }
        follow(&mut m, rep, 0, 0);
        // gate 1 = RA0, gate 2 = not CLC(rep)
        cell(&mut m, and, [0, 25 + rep, 0, 0], [0x02, 0x04, 0, 0], 0, 0x98);
        cell(&mut m, 3, [25 + and, 0, 0, 0], [0x02, 0, 0, 0], 0, 0x9B); // S-R latch
        cell(&mut m, 4, [25 + and, 0, 0, 0], [0x02, 0, 0, 0], 0x0A, 0x9E); // toggle
        run_to(&mut m, 200);
        assert_eq!(r(&mut m, "CLCDATA"), 1 << (rep - 1));
        for n in [and, 3, 4] {
            assert!(!flag(&mut m, &format!("CLC{n}IF")), "CLC{n}");
        }
    }
}

/// A ripple counter, and a flip-flop that resets itself: OUT is never seen high, the interrupt comes.
#[test]
fn a_ripple_counter_counts_and_a_self_resetting_flip_flop_interrupts() {
    let mut m = machine("16F15324", &NOPS);
    inputs(&mut m);
    m.cpu.pin_feed(b'A', 0, 0x17, 0);
    // three toggles, each on the falling edge of the one before; CLC4: D = 1, R = its own output
    for n in 1..=3u8 {
        let (src, gls) = if n == 1 { (0, 0x02) } else { (24 + n, 0x01) };
        cell(&mut m, n, [src, 0, 0, 0], [gls, 0, 0, 0], 0x0A, 0x86);
    }
    cell(&mut m, 4, [0, 29, 0, 0], [0x02, 0, 0x08, 0], 0x02, 0x94);
    for k in 1..=12u64 {
        let t = m.cpu.cycles;
        m.cpu.pin_feed(b'A', t + 1, 1, 1);
        m.cpu.pin_feed(b'A', t + 3, 1, 0);
        run_to(&mut m, t + 5);
        assert_eq!(u64::from(r(&mut m, "CLCDATA")), k % 8, "{k} clocks");
        assert!(flag(&mut m, "CLC4IF"));
        clear(&mut m, "CLC4IF");
    }
    assert!(!m.cpu.notes.iter().any(|x| x.contains("does not settle")));
}

/// A ring of gates does not stop the cells that have nothing to do with it.
#[test]
fn a_ring_leaves_the_other_cells_alone() {
    let mut m = machine("16F15324", &NOPS);
    inputs(&mut m);
    m.cpu.pin_feed(b'A', 0, 0x17, 2);
    cell(&mut m, 1, [26, 0, 0, 0], [0x02, 0, 0, 0], 0x82, 0x80); // out = not out
    // two places of a shift register: D = CLCIN1, clock CLCIN0
    cell(&mut m, 2, [0, 1, 0, 0], [0x02, 0x08, 0, 0], 0, 0x84);
    cell(&mut m, 3, [0, 27, 0, 0], [0x02, 0x08, 0, 0], 0, 0x84);
    for want in [2u8, 6] {
        let t = m.cpu.cycles;
        m.cpu.pin_feed(b'A', t + 2, 1, 1);
        m.cpu.pin_feed(b'A', t + 4, 1, 0);
        run_to(&mut m, t + 6);
        assert_eq!(r(&mut m, "CLCDATA") & 6, want);
    }
    assert!(m.cpu.notes.iter().any(|x| x.contains("does not settle")));
}

/// Cells 3 and 4 (or 1 and 2) shift one place a clock while the other two are a swinging S-R latch, or latches that feed each other
/// and are released on that very clock.
#[test]
fn swinging_latches_leave_a_shift_register_alone() {
    for ring in [true, false] {
        for (x, y, p, q) in [(1u8, 2u8, 3u8, 4u8), (3, 4, 1, 2), (1, 3, 2, 4), (2, 4, 3, 1), (4, 1, 3, 2)] {
            let mut m = machine("16F15324", &NOPS);
            inputs(&mut m);
            m.cpu.pin_feed(b'A', 0, 0x17, 0x06); // CLCIN0 clock 0, CLCIN1 data 1, CLCIN2 holds the latches
            if ring {
                cell(&mut m, x, [25 + x, 0, 0, 0], [0x01, 0, 0x02, 0], 0, 0x83); // S = not out, R = out
                cell(&mut m, y, [0; 4], [0; 4], 0, 0);
            } else {
                // S = not the other, R = the other or CLCIN2
                cell(&mut m, x, [25 + y, 2, 0, 0], [0x01, 0, 0x0A, 0], 0, 0x83);
                cell(&mut m, y, [25 + x, 2, 0, 0], [0x01, 0, 0x0A, 0], 0, 0x83);
            }
            cell(&mut m, p, [0, 1, 0, 0], [0x02, 0x08, 0, 0], 0, 0x84);
            cell(&mut m, q, [0, 25 + p, 0, 0], [0x02, 0x08, 0, 0], 0, 0x84);
            let bits = |n: u8| 1u8 << (n - 1);
            for (k, want) in [bits(p), bits(p) | bits(q)].into_iter().enumerate() {
                let t = m.cpu.cycles;
                m.cpu.pin_feed(b'A', t + 2, 5, 1); // the clock rises as the latches are released
                m.cpu.pin_feed(b'A', t + 4, 1, 0);
                run_to(&mut m, t + 6);
                let d = r(&mut m, "CLCDATA");
                assert_eq!(d & (bits(p) | bits(q)), want, "ring {ring} cells {x}{y}{p}{q} clock {k}");
                if !ring {
                    assert_eq!((d & (bits(x) | bits(y))).count_ones(), 1, "one of the latches won");
                }
            }
            assert_eq!(m.cpu.notes.iter().any(|x| x.contains("does not settle")), ring, "cells {x}{y}");
        }
    }
}
