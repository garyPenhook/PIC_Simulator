//! CWG1 and CWG2 on the PIC16 parts (`[A177]`-`[A179]`): PIC16F171xx (DS40002343F ch.26), PIC16F180x6 (DS40002325C ch.23), PIC16F153xx
//! (DS40001897C and DS40001889E ch.30), PIC16F183xx (DS40001839E, DS40001799F ch.20).

use devdesc::Device;
use picsim::machine16::Machine16;
use std::path::Path;

const NOPS: [u16; 1024] = [0; 1024];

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

/// Parts with PORTC, and the RxyPPS code of CWG1A.
const PARTS: [(&str, u8); 7] = [("16F17126", 5), ("16F17146", 5), ("16F18076", 5), ("16F15324", 5), ("16LF15386", 5), ("16LF18323", 8), ("16F18346", 8)];

/// The CWG input register: CWGxISM or CWGxDAT.
fn ism(m: &Machine16, n: u8) -> String {
    let s = format!("CWG{n}ISM");
    if m.dev.find_sfr(&s).is_some() { s } else { format!("CWG{n}DAT") }
}
/// CWGnA-D on RC0-RC3, the input pin (CWGnPPS) RA0, all digital.
fn pins(m: &mut Machine16, n: u8, code: u8) {
    for x in ["ANSELA", "ANSELC"] {
        w(m, x, 0);
    }
    for y in 0..4 {
        w(m, &format!("RC{y}PPS"), code + y);
    }
    w(m, "TRISC", 0xF0);
    w(m, &format!("CWG{n}PPS"), 0);
}
/// The levels of RC0-RC3 = CWGA-D.
fn abcd(m: &mut Machine16) -> u8 {
    r(m, "PORTC") & 15
}

#[test]
fn half_bridge_with_dead_band_on_every_family() {
    for (part, code) in PARTS {
        let mut m = machine(part, &NOPS);
        pins(&mut m, 1, code);
        m.cpu.pin_feed(b'A', 0, 1, 0);
        m.cpu.pin_feed(b'A', 100, 1, 1);
        m.cpu.pin_feed(b'A', 120, 1, 0);
        m.cpu.pin_feed(b'A', 150, 1, 1);
        m.cpu.pin_feed(b'A', 152, 1, 0); // shorter than the dead band
        w(&mut m, "CWG1DBR", 12); // 3 cycles
        w(&mut m, "CWG1DBF", 20); // 5 cycles
        w(&mut m, "CWG1CON0", 0x84);
        let mut seen = vec![(0, abcd(&mut m))];
        while m.cpu.cycles < 200 {
            m.cpu.step();
            let v = abcd(&mut m);
            if v != seen.last().unwrap().1 {
                seen.push((m.cpu.cycles, v));
            }
        }
        // A and C, then B and D; the second pulse shows only as a gap of B and D
        assert_eq!(seen, [(0, 0), (103, 5), (120, 0), (125, 10), (150, 0), (157, 10)], "{part}");
        assert!(!m.cpu.notes.iter().any(|x| x.contains("CWG") || x.contains("this RxyPPS")), "{part}: {:?}", m.cpu.notes);
        assert!(m.cpu.unmodelled.is_empty(), "{part}: {:?}", m.cpu.unmodelled);
    }
}

#[test]
fn a_register_write_does_not_cut_the_dead_band_short() {
    let mut m = machine("16F15324", &NOPS);
    pins(&mut m, 1, 5);
    m.cpu.pin_feed(b'A', 0, 1, 0);
    m.cpu.pin_feed(b'A', 100, 1, 1);
    w(&mut m, "CWG1DBR", 40);
    w(&mut m, "CWG1CON0", 0x84);
    run_to(&mut m, 105);
    w(&mut m, "CWG1CON1", 0x08); // POLD
    run_to(&mut m, 109);
    assert_eq!(abcd(&mut m), 8);
    run_to(&mut m, 110);
    assert_eq!(abcd(&mut m), 0xD);
}

#[test]
fn steering_polarity_push_pull_and_ld() {
    let mut m = machine("16F18346", &NOPS);
    pins(&mut m, 2, 0x10);
    m.cpu.pin_feed(b'A', 0, 1, 0);
    for k in 1..20 {
        m.cpu.pin_feed(b'A', 100 * k, 1, 1);
        m.cpu.pin_feed(b'A', 100 * k + 50, 1, 0);
    }
    // asynchronous steering: A follows, B follows inverted, C = OVRC = 1, D = OVRD = 0 whatever POLD
    w(&mut m, "CWG2STR", 0x43);
    w(&mut m, "CWG2CON1", 0x0A);
    w(&mut m, "CWG2CON0", 0x80);
    run_to(&mut m, 10);
    assert_eq!(abcd(&mut m), 0b0110);
    run_to(&mut m, 110);
    assert_eq!(abcd(&mut m), 0b0101);
    assert_eq!(r(&mut m, "CWG2CON1"), 0x2A, "IN");
    w(&mut m, "CWG2STR", 0x41);
    assert_eq!(abcd(&mut m), 0b0101, "OVRB = 0");
    // synchronous: STR at the next rising edge
    w(&mut m, "CWG2CON0", 0);
    w(&mut m, "CWG2CON1", 0);
    w(&mut m, "CWG2STR", 0x01);
    w(&mut m, "CWG2CON0", 0x81);
    w(&mut m, "CWG2STR", 0x02);
    run_to(&mut m, 210 - 70);
    assert_eq!(abcd(&mut m), 0b0001);
    run_to(&mut m, 210);
    assert_eq!(abcd(&mut m), 0b0010);
    // push-pull
    w(&mut m, "CWG2CON0", 0);
    w(&mut m, "CWG2CON0", 0x85);
    let mut pulses = Vec::new();
    for k in 3..7 {
        run_to(&mut m, 100 * k + 10);
        pulses.push(abcd(&mut m));
        run_to(&mut m, 100 * k + 60);
        assert_eq!(abcd(&mut m), 0);
    }
    assert_eq!((pulses[0], pulses[1]), (pulses[2], pulses[3]));
    assert_eq!(pulses[0] | pulses[1], 15);
    assert_eq!(pulses[0] & pulses[1], 0);
    // LD: the buffer takes DBR at the rising edge after the next falling edge
    w(&mut m, "CWG2CON0", 0);
    w(&mut m, "CWG2CON0", 0x84);
    w(&mut m, "CWG2DBR", 40);
    w(&mut m, "CWG2CON0", 0xC4);
    run_to(&mut m, 701);
    assert_eq!(abcd(&mut m), 5, "old dead band");
    assert_eq!(r(&mut m, "CWG2CON0"), 0xC4);
    run_to(&mut m, 801);
    assert_eq!((abcd(&mut m), r(&mut m, "CWG2CON0")), (0, 0x84));
    run_to(&mut m, 811);
    assert_eq!(abcd(&mut m), 5);
}

/// 26.2.3.1 p.305: the direction changes at the next rising edge; only the new modulated output waits for the dead band.
#[test]
fn a_full_bridge_turns_at_the_next_rising_edge() {
    let mut m = machine("16F17146", &NOPS);
    pins(&mut m, 1, 5);
    m.cpu.pin_feed(b'A', 0, 1, 0);
    for k in 1..10 {
        m.cpu.pin_feed(b'A', 100 * k, 1, 1);
        m.cpu.pin_feed(b'A', 100 * k + 50, 1, 0);
    }
    w(&mut m, "CWG1DBR", 40); // 10 cycles
    w(&mut m, "CWG1DBF", 20); // 5 cycles
    w(&mut m, "CWG1CON0", 0x82);
    let at = |m: &mut Machine16, c: u64| {
        run_to(m, c);
        abcd(m)
    };
    assert_eq!([at(&mut m, 90), at(&mut m, 110), at(&mut m, 160)], [1, 9, 1]);
    w(&mut m, "CWG1CON0", 0x83);
    assert_eq!([at(&mut m, 199), at(&mut m, 201), at(&mut m, 209), at(&mut m, 210), at(&mut m, 260), at(&mut m, 301)], [1, 4, 4, 6, 4, 6]);
    w(&mut m, "CWG1CON0", 0x82);
    assert_eq!([at(&mut m, 340), at(&mut m, 360), at(&mut m, 404), at(&mut m, 405)], [6, 4, 1, 9]);
    // there and back before the edge: nothing changes
    w(&mut m, "CWG1CON0", 0x83);
    w(&mut m, "CWG1CON0", 0x82);
    assert_eq!([at(&mut m, 460), at(&mut m, 501)], [1, 9]);
}

/// (part, input code, how to make it high)
#[test]
fn the_inputs_of_each_family() {
    // CLC cells with a constant output; the code of CLC1..CLC4
    for (part, first, cells) in [("16F17146", 14, 4u8), ("16F18076", 8, 4), ("16F15324", 10, 4), ("16F18346", 10, 4), ("16F18313", 10, 2)] {
        for n in 1..=cells {
            let mut m = machine(part, &NOPS);
            let banked = m.dev.find_sfr("CLCSELECT").is_some();
            w(&mut m, "ANSELA", 0);
            let code = if part.contains("F183") { 8 } else { 5 };
            w(&mut m, "RA5PPS", code);
            w(&mut m, "TRISA", !0x20);
            let i = ism(&m, 1);
            w(&mut m, &i, first + n - 1);
            w(&mut m, "CWG1STR", 1);
            w(&mut m, "CWG1CON0", 0x80);
            m.cpu.step();
            assert_eq!(r(&mut m, "PORTA") & 0x20, 0);
            let reg = if banked { w(&mut m, "CLCSELECT", n - 1); "CLCn".to_string() } else { format!("CLC{n}") };
            w(&mut m, &format!("{reg}POL"), 0x80);
            w(&mut m, &format!("{reg}CON"), 0x80);
            assert_eq!(r(&mut m, "PORTA") & 0x20, 0x20, "{part} CLC{n}");
        }
    }
    // PWM outputs: the CWG output is the PWM's own waveform
    for (part, input, pwm, code) in [("16F15324", 3, 3u8, 0x0Bu8), ("16F15324", 6, 6, 0x0E), ("16F18076", 5, 5, 0x0D), ("16F18346", 7, 5, 2), ("16F18346", 8, 6, 3)] {
        let mut m = machine(part, &NOPS);
        pins(&mut m, 1, if part.contains("F183") { 8 } else { 5 });
        w(&mut m, "RC1PPS", code);
        let i = ism(&m, 1);
        w(&mut m, &i, input);
        w(&mut m, "CWG1STR", 1);
        w(&mut m, "CWG1CON0", 0x80);
        let new = m.dev.find_sfr("T2PR").is_some();
        w(&mut m, if new { "T2PR" } else { "PR2" }, 19);
        w(&mut m, &format!("PWM{pwm}DCH"), 5);
        w(&mut m, &format!("PWM{pwm}CON"), 0x80);
        if new {
            w(&mut m, "T2CLKCON", 1);
        }
        w(&mut m, "T2CON", if new { 0x80 } else { 0x04 });
        let mut high = 0;
        for _ in 0..200 {
            m.cpu.step();
            let v = abcd(&mut m);
            assert!(v == 0 || v == 3, "{part} PWM{pwm}: {v:#x} at {}", m.cpu.cycles);
            high += u32::from(v == 3);
        }
        assert!((40..=60).contains(&high), "{part}: {high}");
    }
    // comparators
    for (part, input) in [("16F17146", 12), ("16F15324", 8)] {
        let mut m = machine(part, &NOPS);
        pins(&mut m, 1, 5);
        w(&mut m, "CM1CON0", 0x90); // both inputs 0 V, inverted: high
        let i = ism(&m, 1);
        w(&mut m, &i, input);
        w(&mut m, "CWG1STR", 1);
        w(&mut m, "CWG1CON0", 0x80);
        assert_eq!(abcd(&mut m), 1, "{part}");
        w(&mut m, "CM1CON0", 0x80);
        m.cpu.step();
        assert_eq!(abcd(&mut m), 0, "{part}");
    }
    let mut m = machine("16F18346", &NOPS);
    w(&mut m, "CWG1DAT", 9);
    w(&mut m, "CWG1CON0", 0x80);
    assert!(m.cpu.notes.iter().any(|x| x.starts_with("CWG1 data input 9")));
}

#[test]
fn the_clc_takes_the_cwg_outputs() {
    for (part, dys) in [("16F17146", 45), ("16F18076", 38), ("16F15324", 38)] {
        let mut m = machine(part, &NOPS);
        pins(&mut m, 1, 5);
        m.cpu.pin_feed(b'A', 0, 1, 0);
        m.cpu.pin_feed(b'A', 50, 1, 1);
        let c = if part == "16F15324" { "CLC1" } else { "CLCn" };
        // CLC1 = CWG1A or CWG1B: low only in the dead band
        w(&mut m, &format!("{c}SEL0"), dys);
        w(&mut m, &format!("{c}SEL1"), dys + 1);
        w(&mut m, &format!("{c}GLS0"), 0x0A);
        w(&mut m, &format!("{c}POL"), 2);
        w(&mut m, &format!("{c}CON"), 0x80);
        w(&mut m, "CWG1DBR", 40);
        w(&mut m, "CWG1DBF", 40);
        w(&mut m, "CWG1CON0", 0x84);
        m.cpu.pin_feed(b'A', 100, 1, 0);
        run_to(&mut m, 99);
        assert_eq!(r(&mut m, "CLCDATA"), 1, "{part}");
        run_to(&mut m, 100);
        assert_eq!(r(&mut m, "CLCDATA"), 0, "{part}");
        run_to(&mut m, 109);
        assert_eq!(r(&mut m, "CLCDATA"), 0, "{part}");
        run_to(&mut m, 110);
        assert_eq!(r(&mut m, "CLCDATA"), 1, "{part}");
        assert!(!m.cpu.notes.iter().any(|x| x.contains("CLC")), "{:?}", m.cpu.notes);
    }
}

/// 26.10-26.11 p.312-314: the sources are active low and level sensitive.
#[test]
fn auto_shutdown_by_the_pin() {
    for (part, code) in PARTS {
        for ren in [false, true] {
            let mut m = machine(part, &NOPS);
            pins(&mut m, 1, code);
            // the pin is the data input and the shutdown source
            m.cpu.pin_feed(b'A', 0, 1, 1);
            m.cpu.pin_feed(b'A', 100, 1, 0);
            m.cpu.pin_feed(b'A', 200, 1, 1);
            m.cpu.pin_feed(b'A', 300, 1, 0);
            m.cpu.step(); // the pin is high
            w(&mut m, "CWG1STR", 0x87); // A, B, C steered; D = OVRD = 1
            w(&mut m, "CWG1AS0", 0x3C | u8::from(ren) << 6); // all ones in shutdown
            w(&mut m, "CWG1AS1", 1);
            w(&mut m, "CWG1CON0", 0x80);
            run_to(&mut m, 99);
            assert_eq!((abcd(&mut m), flag(&mut m, "CWG1IF")), (15, false), "{part}");
            w(&mut m, "CWG1CON1", 7); // inverted: 0 while the input is 1
            assert_eq!(abcd(&mut m), 8);
            run_to(&mut m, 101);
            assert_eq!((abcd(&mut m), flag(&mut m, "CWG1IF")), (15, true), "{part}");
            let v = r(&mut m, "CWG1AS0");
            assert_eq!(v & 0x80, 0x80);
            w(&mut m, "CWG1AS0", v & 0x7F);
            assert_eq!(r(&mut m, "CWG1AS0") & 0x80, 0x80, "{part}: still active");
            clear(&mut m, "CWG1IF");
            run_to(&mut m, 201);
            assert_eq!(r(&mut m, "CWG1AS0") & 0x80 != 0, !ren, "{part}");
            assert!(!flag(&mut m, "CWG1IF"));
            if !ren {
                w(&mut m, "CWG1AS0", 0x3C);
                assert_eq!(r(&mut m, "CWG1AS0"), 0x3C);
                assert_eq!(abcd(&mut m), 15, "{part}: waits for the next rising edge");
            } else {
                assert_eq!(abcd(&mut m), 8, "{part}: the edge that ended the shutdown is the rising edge");
            }
        }
    }
}

#[test]
fn shutdown_levels_software_shutdown_and_the_clc_sources() {
    let mut m = machine("16F15324", &NOPS);
    pins(&mut m, 1, 5);
    m.cpu.pin_feed(b'A', 0, 1, 0);
    m.cpu.pin_feed(b'A', 100, 1, 1);
    m.cpu.pin_feed(b'C', 0, 0x0F, 0x0F); // the board pulls the released pins up
    w(&mut m, "CWG1CON0", 0x84);
    w(&mut m, "CWG1AS0", 0x80 | 2 << 4 | 1 << 2); // B, D low; A, C tri-state
    assert!(flag(&mut m, "CWG1IF"));
    assert_eq!(abcd(&mut m), 5);
    w(&mut m, "CWG1AS0", 0x80 | 3 << 4); // B, D high; A, C inactive
    assert_eq!(abcd(&mut m), 10);
    w(&mut m, "CWG1CON1", 1);
    assert_eq!(abcd(&mut m), 11, "inactive, with polarity");
    w(&mut m, "CWG1AS0", 0x30);
    run_to(&mut m, 99);
    assert_eq!(abcd(&mut m), 11, "until the next rising edge");
    run_to(&mut m, 101);
    assert_eq!(abcd(&mut m), 4);
    // a CLC cell that goes low: (part, bit, cell)
    for (part, bit, cell) in [("16F17146", 6, 2u8), ("16F17146", 7, 4), ("16F18076", 5, 1), ("16F18076", 7, 3), ("16F15324", 4, 2), ("16F18346", 3, 2), ("16F18346", 4, 4)] {
        let mut m = machine(part, &NOPS);
        let reg = if m.dev.find_sfr("CLCSELECT").is_some() { w(&mut m, "CLCSELECT", cell - 1); "CLCn".to_string() } else { format!("CLC{cell}") };
        w(&mut m, &format!("{reg}POL"), 0x80);
        w(&mut m, &format!("{reg}CON"), 0x80);
        w(&mut m, "CWG1AS1", 1 << bit);
        assert_eq!(r(&mut m, "CWG1AS1"), 1 << bit, "{part}");
        w(&mut m, "CWG1CON0", 0x80);
        assert_eq!(r(&mut m, "CWG1AS0") & 0x80, 0, "{part} AS{bit}E");
        w(&mut m, &format!("{reg}POL"), 0);
        assert_eq!(r(&mut m, "CWG1AS0") & 0x80, 0x80, "{part} AS{bit}E");
    }
    let mut m = machine("16F17146", &NOPS);
    w(&mut m, "CWG1AS1", 2);
    w(&mut m, "CWG1CON0", 0x80);
    assert_eq!(r(&mut m, "CWG1AS0") & 0x80, 0);
    assert!(m.cpu.notes.iter().any(|x| x.contains("AS1E is not modelled")));
}

#[test]
fn off_by_en_md_and_reset() {
    for (part, code) in [("16F17146", 5), ("16F18346", 8)] {
        let mut m = machine(part, &[0, 0, 0, 0, 0x0001]);
        pins(&mut m, 1, code);
        w(&mut m, "CWG1CON1", 15);
        w(&mut m, "CWG1STR", 15);
        w(&mut m, "CWG1CON0", 0x80);
        assert_eq!(abcd(&mut m), 15, "{part}");
        w(&mut m, "CWG1CON0", 0);
        assert_eq!(abcd(&mut m), 0);
        w(&mut m, "CWG1CON0", 0x80);
        let (reg, mask) = field(&m, "CWG1MD");
        w(&mut m, &reg, mask);
        m.cpu.step();
        assert_eq!(abcd(&mut m), 0, "{part}: CWG1MD");
        w(&mut m, &reg, 0);
        m.cpu.step();
        assert_eq!(abcd(&mut m), 15, "{part}");
        for _ in 0..3 {
            m.cpu.step();
        }
        assert_eq!(m.cpu.pc, 0, "{part}: RESET ran");
        assert_eq!((r(&mut m, "CWG1CON0"), r(&mut m, "CWG1AS0")), (0, 0x14));
        w(&mut m, "ANSELC", 0);
        w(&mut m, "TRISC", 0xF0);
        assert_eq!(abcd(&mut m), 0);
    }
}

/// 26.3 p.309, 26.12 p.314: it runs in Sleep; the dead band only with the HFINTOSC clock. A shutdown wakes the part.
#[test]
fn sleep() {
    for cs in [0u8, 1] {
        let build = || {
            let mut m = machine("16F15324", &[0, 0x0063, 0, 0x2803]); // NOP; SLEEP; NOP; GOTO $
            pins(&mut m, 1, 5);
            w(&mut m, "RA1PPS", 0);
            m.cpu.pin_feed(b'A', 0, 1, 0);
            m.cpu.pin_feed(b'A', 1000, 1, 1);
            m.cpu.pin_feed(b'A', 2000, 1, 0);
            w(&mut m, "CWG1CLKCON", cs);
            w(&mut m, "CWG1DBR", 40);
            w(&mut m, "CWG1CON0", 0x84);
            m
        };
        let mut m = build();
        m.run(None, 1005);
        assert_eq!(abcd(&mut m), 0, "CS = {cs}: in the dead band");
        m.run(None, 500);
        assert_eq!(abcd(&mut m), if cs == 1 { 5 } else { 0 }, "CS = {cs}");
        assert!(m.cpu.asleep());
        // SHUTDOWN by the pin wakes the part
        let mut m = build();
        w(&mut m, "CWG1CON0", 0x80);
        w(&mut m, "CWG1STR", 1);
        run_to(&mut m, 1);
        let (reg, mask) = field(&m, "CWG1IE");
        w(&mut m, &reg, mask);
        w(&mut m, "INTCON", 0x40);
        m.run(None, 1500);
        w(&mut m, "CWG1AS1", 1); // the pin is high
        assert!(m.cpu.asleep());
        m.run(None, 1000);
        assert!(!m.cpu.asleep() && flag(&mut m, "CWG1IF"));
    }
}

/// `run` skips syncs, `step` does not: the same waveform on an interrupt-on-change pin and the same registers.
#[test]
fn a_run_is_the_same_as_step_by_step() {
    for doze in [0, 0x43] {
        let build = || {
            let mut m = machine("16F15324", &[0x2800]);
            pins(&mut m, 1, 5);
            for (n, v) in [("CWG1DAT", 3), ("CWG1DBR", 9), ("CWG1DBF", 5), ("CWG1CON0", 0x84), ("T2PR", 30), ("PWM3DCH", 9), ("PWM3CON", 0x80), ("T2CLKCON", 1), ("T2CON", 0x80), ("CPUDOZE", doze)] {
                w(&mut m, n, v);
            }
            m
        };
        let (mut s, mut l) = (build(), build());
        for c in (50..3000).step_by(37) {
            run_to(&mut s, c);
            let left = c.saturating_sub(l.cpu.cycles);
            if left > 0 {
                l.run(None, left);
            }
            if s.cpu.cycles == l.cpu.cycles {
                assert_eq!(abcd(&mut s), abcd(&mut l), "cycle {c}");
            }
        }
    }
}

/// 26.10.3 p.313: the override levels come at once, also in a dead band; and the first turn-on after a shutdown has its dead band.
#[test]
fn shutdown_and_dead_band() {
    let build = || {
        let mut m = machine("16F15324", &NOPS);
        pins(&mut m, 1, 5);
        for (t, l) in [(0, 0), (50, 1), (100, 0), (150, 1), (200, 0)] {
            m.cpu.pin_feed(b'A', t, 1, l);
        }
        w(&mut m, "CWG1DBR", 40); // 10 cycles
        w(&mut m, "CWG1CON0", 0x84);
        m
    };
    let mut m = build();
    run_to(&mut m, 52);
    w(&mut m, "CWG1AS0", 0xBC); // all high
    assert_eq!(abcd(&mut m), 15, "in the dead band");
    run_to(&mut m, 101);
    assert_eq!(abcd(&mut m), 15);
    // tri-state (the pin floats low) and high overrides, released before the edge at 150
    for (as0, held) in [(0x94u8, 0u8), (0xBC, 15)] {
        let mut m = build();
        run_to(&mut m, 70);
        assert_eq!(abcd(&mut m), 5);
        w(&mut m, "CWG1AS0", as0);
        run_to(&mut m, 120);
        w(&mut m, "CWG1AS0", as0 & 0x7F);
        run_to(&mut m, 149);
        assert_eq!(abcd(&mut m), held, "{as0:#x}: until the rising edge");
        run_to(&mut m, 152);
        assert_eq!(abcd(&mut m), 0, "{as0:#x}: dead band");
        run_to(&mut m, 159);
        assert_eq!(abcd(&mut m), 0, "{as0:#x}: dead band");
        run_to(&mut m, 160);
        assert_eq!(abcd(&mut m), 5, "{as0:#x}");
    }
    // the polarity of the waiting output changes: it stays inactive to the end of the dead band
    let mut m = build();
    run_to(&mut m, 55);
    w(&mut m, "CWG1CON1", 1);
    assert_eq!(abcd(&mut m), 1);
    run_to(&mut m, 59);
    assert_eq!(abcd(&mut m), 1);
    run_to(&mut m, 60);
    assert_eq!(abcd(&mut m), 4);
}

#[test]
fn synchronous_steering_starts_with_the_str_in_force() {
    let mut m = machine("16F15324", &NOPS);
    pins(&mut m, 1, 5);
    m.cpu.pin_feed(b'A', 0, 1, 1);
    m.cpu.step();
    w(&mut m, "CWG1CON0", 0x80);
    w(&mut m, "CWG1STR", 1);
    assert_eq!(abcd(&mut m), 1);
    w(&mut m, "CWG1CON0", 0x81);
    assert_eq!(abcd(&mut m), 1);
    w(&mut m, "CWG1STR", 2);
    assert_eq!(abcd(&mut m), 1, "the next rising edge");
}

/// CLC1 = RA0 xor CWG1A (`eq`: inverted) on the 16F15324; CWG1 steers RA0 to A.
fn xor_cell(m: &mut Machine16, cell: u8, eq: bool) {
    let c = format!("CLC{cell}");
    for (n, v) in [("SEL0", 0u8), ("SEL1", 38), ("GLS0", 0x02), ("GLS1", 0x00), ("GLS2", 0x08), ("GLS3", 0x00), ("POL", u8::from(eq) << 7), ("CON", 0x81)] {
        w(m, &format!("{c}{n}"), v);
    }
    w(m, "CLCIN0PPS", 0);
}

#[test]
fn the_clc_and_the_cwg_settle_together() {
    let feed = |m: &mut Machine16| {
        for (t, l) in [(0, 0), (50, 1), (100, 0), (150, 1)] {
            m.cpu.pin_feed(b'A', t, 1, l);
        }
    };
    // the two inputs of the cell are always equal: no edge, no flag
    let mut m = machine("16F15324", &NOPS);
    pins(&mut m, 1, 5);
    feed(&mut m);
    w(&mut m, "CWG1STR", 1);
    w(&mut m, "CWG1CON0", 0x80);
    xor_cell(&mut m, 1, false);
    w(&mut m, "CLC1CON", 0x99);
    clear(&mut m, "CLC1IF");
    run_to(&mut m, 200);
    assert_eq!(r(&mut m, "CLC1CON") & 0x20, 0);
    assert!(!flag(&mut m, "CLC1IF"));
    w(&mut m, "CWG1STR", 0); // A is OVRA = 0, RA0 is high: the cell does look at both
    assert_eq!((r(&mut m, "CLC1CON") & 0x20, flag(&mut m, "CLC1IF")), (0x20, true));
    // a shutdown source that is always high
    let mut m = machine("16F15324", &NOPS);
    pins(&mut m, 1, 5);
    feed(&mut m);
    w(&mut m, "CWG1STR", 1);
    xor_cell(&mut m, 2, true);
    w(&mut m, "CWG1AS1", 0x10);
    w(&mut m, "CWG1CON0", 0x80);
    for (t, l) in [(40, 0), (60, 1), (110, 0), (160, 1)] {
        run_to(&mut m, t);
        assert_eq!((abcd(&mut m) & 1, r(&mut m, "CWG1AS0")), (l, 0x14), "cycle {t}");
    }
    assert!(!flag(&mut m, "CWG1IF"));
    // a fault that A itself makes: CLC2 = not A
    let mut m = machine("16F15324", &NOPS);
    pins(&mut m, 1, 5);
    feed(&mut m);
    w(&mut m, "CWG1STR", 1);
    for (n, v) in [("CLC2SEL1", 38u8), ("CLC2GLS0", 0x08), ("CLC2POL", 0x80), ("CLC2CON", 0x80)] {
        w(&mut m, n, v);
    }
    // AND-OR with gates 2-4 at 0 is always 0; gate 2 at 1 makes it gate 1
    w(&mut m, "CLC2POL", 0x82);
    w(&mut m, "CWG1AS1", 0x10);
    w(&mut m, "CWG1CON0", 0x80);
    run_to(&mut m, 40);
    assert_eq!(r(&mut m, "CWG1AS0"), 0x14);
    run_to(&mut m, 60);
    assert_eq!((r(&mut m, "CWG1AS0"), flag(&mut m, "CWG1IF")), (0x94, true));
}

#[test]
fn in_follows_the_input_with_en_0() {
    for (part, _) in PARTS {
        let mut m = machine(part, &NOPS);
        w(&mut m, "ANSELA", 0);
        w(&mut m, "CWG1PPS", 0);
        m.cpu.pin_feed(b'A', 10, 1, 1);
        m.cpu.pin_feed(b'A', 20, 1, 0);
        assert_eq!(r(&mut m, "CWG1CON1"), 0, "{part}");
        run_to(&mut m, 12);
        let con1 = a(&m, "CWG1CON1");
        assert_eq!(m.cpu.peek(con1), 0x20, "{part}: the register view");
        assert_eq!(r(&mut m, "CWG1CON1"), 0x20, "{part}");
        w(&mut m, "CWG1CON1", 3);
        assert_eq!(r(&mut m, "CWG1CON1"), 0x23, "{part}");
        run_to(&mut m, 22);
        assert_eq!(r(&mut m, "CWG1CON1"), 3, "{part}");
    }
}

/// 26.2.2 p.301: after EN and after a shutdown the first pulse is on A (and C).
#[test]
fn push_pull_starts_with_a() {
    let mut m = machine("16F15324", &NOPS);
    pins(&mut m, 1, 5);
    m.cpu.pin_feed(b'A', 0, 1, 1);
    for k in 1..10 {
        m.cpu.pin_feed(b'A', 100 * k, 1, 0);
        m.cpu.pin_feed(b'A', 100 * k + 50, 1, 1);
    }
    let at = |m: &mut Machine16, c: u64| {
        run_to(m, c);
        abcd(m)
    };
    m.cpu.step();
    w(&mut m, "CWG1CON0", 0x85); // the input is high: nothing until the first rising edge
    assert_eq!([at(&mut m, 60), at(&mut m, 110), at(&mut m, 160), at(&mut m, 260)], [0, 0, 5, 10]);
    // a shutdown over one falling edge, then over two
    w(&mut m, "CWG1AS0", 0xA8);
    run_to(&mut m, 320);
    w(&mut m, "CWG1AS0", 0x28);
    assert_eq!([at(&mut m, 360), at(&mut m, 460), at(&mut m, 560)], [5, 10, 5]);
    w(&mut m, "CWG1AS0", 0xA8);
    run_to(&mut m, 720);
    w(&mut m, "CWG1AS0", 0x28);
    assert_eq!([at(&mut m, 760), at(&mut m, 860)], [5, 10]);
}

/// Registers 30-3 to 30-6 (DS40001889E p.353-355), 20-7 to 20-9 (DS40001839E p.218-219): every Reset clears CWGxAS1; CWGxDBR and
/// CWGxDBF stand through a Reset that is not a power-on, except on the PIC16F183xx.
#[test]
fn a_warm_reset() {
    for (part, _) in PARTS {
        let mut m = machine(part, &[0, 0x0001]); // NOP; RESET
        w(&mut m, "CWG1AS1", 0x1F);
        w(&mut m, "CWG1DBR", 9);
        w(&mut m, "CWG1DBF", 5);
        m.cpu.step();
        m.cpu.step();
        assert_eq!(m.cpu.pc, 0, "{part}");
        let db = if part.contains("F183") { (0, 0) } else { (9, 5) };
        assert_eq!(r(&mut m, "CWG1AS1"), 0, "{part}");
        assert_eq!((r(&mut m, "CWG1DBR"), r(&mut m, "CWG1DBF")), db, "{part}");
    }
}
