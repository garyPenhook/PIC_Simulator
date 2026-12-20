//! Comparators C1 and C2 of the PIC16F153xx (DS40001897C ch.23 p.245-253 and the same chapter of DS40001889E, DS40001865F,
//! DS40001853E, DS40001866E): Registers 23-1 to 23-5, Table 23-2, the pin tables, RxyPPS codes C1OUT 0x13 and C2OUT 0x14.
//! Two pin layouts: 15313..15345 (CxIN0+ RA0 / RC0, CxIN0- RA1, CxIN1- RC1, CxIN2- RC2, CxIN3- RC3) and 15354 and up (CxIN0+ RA2,
//! C1IN1+ RA3, C2IN1+ RB0, CxIN0- RA0, CxIN1- RA1, CxIN2- RB3, CxIN3- RB1).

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
fn run_to(m: &mut Machine16, c: u64) {
    while m.cpu.cycles < c {
        m.cpu.step();
    }
}

/// (part, first positive pin, negative pins for NCH 0..=3, comparator count)
type Layout = (&'static str, (u8, u8), [(u8, u8); 4]);
const A: [Layout; 4] = [
    ("16F15323", (b'A', 0), [(b'A', 1), (b'C', 1), (b'C', 2), (b'C', 3)]),
    ("16LF15324", (b'A', 0), [(b'A', 1), (b'C', 1), (b'C', 2), (b'C', 3)]),
    ("16F15345", (b'A', 0), [(b'A', 1), (b'C', 1), (b'C', 2), (b'C', 3)]),
    ("16F15313", (b'A', 0), [(b'A', 1), (b'A', 4), (b'C', 2), (b'C', 3)]),
];
const B: [Layout; 3] = [
    ("16F15354", (b'A', 2), [(b'A', 0), (b'A', 1), (b'B', 3), (b'B', 1)]),
    ("16LF15376", (b'A', 2), [(b'A', 0), (b'A', 1), (b'B', 3), (b'B', 1)]),
    ("16F15386", (b'A', 2), [(b'A', 0), (b'A', 1), (b'B', 3), (b'B', 1)]),
];

/// C1: the positive input against FVR_Buffer2 (1.024 V, CDAFVR = 01); the pin steps to 2 V at cycle 100 and back to 0.5 V at 200.
#[test]
fn the_output_follows_the_pin_voltage_and_the_flags_follow_the_edges() {
    for (part, pos, _) in A.iter().chain(B.iter()) {
        let mut m = machine(part, &[]);
        assert!(m.cpu.has_comparators(), "{part}");
        assert!(m.cpu.analog_feed(pos.0, pos.1, 100, 2.0), "{part}: the pin exists");
        m.cpu.analog_feed(pos.0, pos.1, 200, 0.5);
        w(&mut m, "FVRCON", 0x84);
        w(&mut m, "CM1PCH", 0);
        w(&mut m, "CM1NCH", 6);
        w(&mut m, "CM1CON1", 0x02); // INTP
        w(&mut m, "CM1CON0", 0x80);
        run_to(&mut m, 50);
        assert_eq!(r(&mut m, "CM1CON0") & 0x40, 0, "{part}: 0 V is below the FVR");
        assert!(!flag(&mut m, "C1IF"));
        run_to(&mut m, 120);
        assert_eq!(r(&mut m, "CM1CON0") & 0x40, 0x40, "{part}");
        assert_eq!(r(&mut m, "CMOUT") & 1, 1, "{part}: MC1OUT mirrors C1OUT");
        assert!(flag(&mut m, "C1IF"), "{part}: rising edge with INTP");
        run_to(&mut m, 220);
        assert_eq!(r(&mut m, "CM1CON0") & 0x40, 0, "{part}");
        assert_eq!(r(&mut m, "CMOUT") & 1, 0, "{part}");
        assert!(m.cpu.unmodelled.is_empty(), "{part}: {:?}", m.cpu.unmodelled);
    }
}

/// CxNCH 0..3 pick the negative pins of the part's layout; each is tested against the FVR on the positive side (PCH = 110).
#[test]
fn every_negative_channel_reads_its_pin() {
    for (part, _, negs) in A.iter().map(|x| (x.0, x.1, x.2)).chain(B.iter().map(|x| (x.0, x.1, x.2))) {
        for (nch, pin) in negs.iter().enumerate() {
            let mut m = machine(part, &[]);
            // FVR 1.024 V on the positive input, the negative pin at 2 V: output 0; at 0.2 V: output 1
            if !m.cpu.analog_feed(pin.0, pin.1, 0, 2.0) {
                assert!(part == "16F15313" && nch >= 2, "{part}: no pin R{}{}", pin.0 as char, pin.1); // no port C: CxIN2-/CxIN3- are 15323 only
                continue;
            }
            m.cpu.analog_feed(pin.0, pin.1, 100, 0.2);
            w(&mut m, "FVRCON", 0x84);
            w(&mut m, "CM1PCH", 6);
            w(&mut m, "CM1NCH", nch as u8);
            w(&mut m, "CM1CON0", 0x80);
            assert_eq!(r(&mut m, "CM1CON0") & 0x40, 0, "{part} NCH {nch}: pin R{}{} at 2 V", pin.0 as char, pin.1);
            run_to(&mut m, 120);
            assert_eq!(r(&mut m, "CM1CON0") & 0x40, 0x40, "{part} NCH {nch}: pin R{}{} at 0.2 V", pin.0 as char, pin.1);
        }
    }
}

/// The positive input of the two layouts: 15354 and up have CxIN1+ (C1: RA3, C2: RB0), the smaller parts have no pin for PCH = 001.
#[test]
fn the_second_positive_input_exists_only_on_the_larger_layout() {
    let mut m = machine("16F15354", &[]);
    m.cpu.analog_feed(b'A', 3, 0, 2.0);
    m.cpu.analog_feed(b'B', 0, 0, 2.0);
    for (n, v) in [("FVRCON", 0x84), ("CM1PCH", 1), ("CM1NCH", 6), ("CM1CON0", 0x80), ("CM2PCH", 1), ("CM2NCH", 6), ("CM2CON0", 0x80)] {
        w(&mut m, n, v);
    }
    assert_eq!(r(&mut m, "CM1CON0") & 0x40, 0x40, "C1IN1+ is RA3");
    assert_eq!(r(&mut m, "CM2CON0") & 0x40, 0x40, "C2IN1+ is RB0");
    assert_eq!(r(&mut m, "CMOUT") & 3, 3);
    let mut m = machine("16F15324", &[]);
    m.cpu.analog_feed(b'A', 0, 0, 2.0);
    m.cpu.analog_feed(b'C', 0, 0, 2.0);
    for (n, v) in [("FVRCON", 0x84), ("CM1PCH", 1), ("CM1NCH", 6), ("CM1CON0", 0x80), ("CM2PCH", 1), ("CM2NCH", 6), ("CM2CON0", 0x80)] {
        w(&mut m, n, v);
    }
    assert_eq!(r(&mut m, "CMOUT") & 3, 0, "no pin carries CxIN1+ on the 15324");
    w(&mut m, "CM1PCH", 0);
    w(&mut m, "CM2PCH", 0);
    assert_eq!(r(&mut m, "CMOUT") & 3, 3, "C1IN0+ is RA0 and C2IN0+ is RC0");
}

/// POL inverts the output; a disabled comparator gives 0 before POL (Table 23-2, 23.5 note); the reserved and unconnected
/// selections read 0 V; VSS reads 0 V.
#[test]
fn polarity_inverts_and_a_disabled_comparator_reads_zero() {
    let mut m = machine("16F15325", &[]);
    m.cpu.analog_feed(b'A', 0, 0, 2.0);
    for (n, v) in [("FVRCON", 0x84), ("CM1PCH", 0), ("CM1NCH", 6), ("CM1CON0", 0x90)] {
        w(&mut m, n, v);
    }
    assert_eq!(r(&mut m, "CM1CON0") & 0x40, 0, "2 V > 1.024 V, inverted");
    w(&mut m, "CM1CON0", 0x10);
    assert_eq!(r(&mut m, "CM1CON0") & 0x40, 0x40, "ON = 0 gives 0, then POL");
    w(&mut m, "CM1CON0", 0x80);
    w(&mut m, "CM1NCH", 7);
    assert_eq!(r(&mut m, "CM1CON0") & 0x40, 0x40, "2 V above VSS");
    w(&mut m, "CM1NCH", 4);
    assert_eq!(r(&mut m, "CM1CON0") & 0x40, 0x40, "an unconnected input reads 0 V");
    w(&mut m, "CM1CON0", 0xFF);
    assert_eq!(r(&mut m, "CM1CON0") & 0x2C, 0, "only ON, POL, HYS and SYNC are writable: {:#04x}", r(&mut m, "CM1CON0"));
    w(&mut m, "CM1CON1", 0xFF);
    assert_eq!(r(&mut m, "CM1CON1"), 0x03);
    w(&mut m, "CM1NCH", 0xFF);
    w(&mut m, "CM1PCH", 0xFF);
    assert_eq!((r(&mut m, "CM1NCH"), r(&mut m, "CM1PCH")), (7, 7));
}

/// A comparator drives a pin through RxyPPS: C1OUT 0x13, C2OUT 0x14.
#[test]
fn the_outputs_drive_a_pin_through_pps() {
    for (part, tris_c) in [("16F15325", true), ("16F15355", false)] {
        let mut m = machine(part, &[]);
        let (p2, n2) = if tris_c { ((b'C', 0), (b'C', 2)) } else { ((b'A', 2), (b'B', 3)) };
        m.cpu.analog_feed(p2.0, p2.1, 10, 1.5);
        m.cpu.analog_feed(n2.0, n2.1, 0, 1.0);
        w(&mut m, "CM2PCH", 0);
        w(&mut m, "CM2NCH", 2);
        w(&mut m, "CM2CON0", 0x80);
        w(&mut m, "RA5PPS", 0x14);
        w(&mut m, "TRISA", 0xDF);
        w(&mut m, "ANSELA", 0xDF); // RA5 is digital
        run_to(&mut m, 5);
        let level = |m: &Machine16| m.cpu.pin_overview().iter().find(|p| p.pin == (b'A', 5)).map(|p| (p.output, p.high)).unwrap();
        assert_eq!(level(&m), (true, false), "{part}");
        run_to(&mut m, 20);
        assert_eq!(r(&mut m, "CMOUT") & 2, 2, "{part}");
        assert_eq!(level(&m), (true, true), "{part}: C2OUT drives RA5");
        assert!(m.cpu.notes.iter().all(|n| !n.contains("RxyPPS")), "{part}: {:?}", m.cpu.notes);
        w(&mut m, "RA5PPS", 0x13);
        assert_eq!(level(&m), (true, false), "{part}: 0x13 is C1OUT, which is off");
    }
}

/// The comparator runs in Sleep and its interrupt wakes the part (23.11): SLEEP, NOP, with RA0 rising at cycle 5000.
#[test]
fn a_comparator_interrupt_wakes_the_part_from_sleep() {
    let mut m = machine("16F15324", &[0x0063, 0x0000, 0x0000]);
    m.cpu.analog_feed(b'A', 0, 5000, 2.0);
    for (n, v) in [("FVRCON", 0x84), ("CM1PCH", 0), ("CM1NCH", 6), ("CM1CON1", 0x02), ("CM1CON0", 0x80)] {
        w(&mut m, n, v);
    }
    let (reg, mask) = field(&m, "C1IE");
    w(&mut m, &reg, mask);
    for _ in 0..50 {
        m.cpu.step();
        if m.cpu.cycles >= 5000 {
            break;
        }
    }
    assert!(m.cpu.cycles >= 5000, "{}", m.cpu.cycles);
    m.cpu.step();
    assert!(m.cpu.pc > 1, "woke at {} pc {}", m.cpu.cycles, m.cpu.pc);
    assert!(flag(&mut m, "C1IF"));
}

/// A run (which skips the sync of cycles where no model can change) still sees the stimulus edge at its cycle.
#[test]
fn a_run_sees_the_stimulus_edge() {
    let mut m = machine("16F15376", &[]);
    m.cpu.analog_feed(b'A', 2, 1000, 2.0);
    for (n, v) in [("FVRCON", 0x84), ("CM1PCH", 0), ("CM1NCH", 6), ("CM1CON1", 0x02), ("CM1CON0", 0x80)] {
        w(&mut m, n, v);
    }
    m.run(None, 500);
    assert!(!flag(&mut m, "C1IF"));
    m.run(None, 1000);
    assert!(flag(&mut m, "C1IF"));
    assert_eq!(r(&mut m, "CMOUT") & 1, 1);
}

/// CMPxMD in PMD stops the comparator: the output goes low (POL clear).
#[test]
fn the_peripheral_module_disable_bit_stops_the_comparator() {
    let mut m = machine("16F15313", &[]);
    m.cpu.analog_feed(b'A', 0, 0, 2.0);
    for (n, v) in [("FVRCON", 0x84), ("CM1PCH", 0), ("CM1NCH", 6), ("CM1CON0", 0x80)] {
        w(&mut m, n, v);
    }
    assert_eq!(r(&mut m, "CM1CON0") & 0x40, 0x40);
    let (reg, mask) = field(&m, "CMP1MD");
    w(&mut m, &reg, mask);
    assert_eq!(r(&mut m, "CM1CON0") & 0x40, 0);
    assert!(m.dev.find_sfr("CM2CON0").is_none(), "the 8-pin 15313 has one comparator");
}
