//! Comparators C1 and C2 on the PIC16F131xx, 132xx and 171xx (DS40002519D ch.34 p.490-500, DS40002343F ch.36): the output follows the
//! voltage the stimulus puts on the pin or the FVR, POL inverts it, CxIF follows INTP / INTN, the output reaches a pin through RxyPPS
//! (C1OUT 0x19, C2OUT 0x1A) and an interrupt wakes the part from Sleep.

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
/// The PIR bit `name` (a CMxIF).
fn flag(m: &mut Machine16, name: &str) -> bool {
    let (addr, mask) = m.dev.sfr.iter().find_map(|s| s.fields.iter().find(|f| f.name == name).map(|f| (s.addr, 1u8 << f.pos))).unwrap();
    m.cpu.read(addr) & mask != 0
}
fn run_to(m: &mut Machine16, c: u64) {
    while m.cpu.cycles < c {
        m.cpu.step();
    }
}

const PARTS: [&str; 3] = ["16F13145", "16F13245", "16F17146"];

/// C1: positive input RA0, negative input FVR_Buffer2 (1.024 V). RA0 steps to 2 V at cycle 100 and back to 0.5 V at 200.
#[test]
fn the_output_follows_the_pin_voltage_and_the_flags_follow_the_edges() {
    for part in PARTS {
        let mut m = machine(part, &[]);
        assert!(m.cpu.has_comparators(), "{part}");
        m.cpu.analog_feed(b'A', 0, 100, 2.0);
        m.cpu.analog_feed(b'A', 0, 200, 0.5);
        w(&mut m, "FVRCON", 0x84); // FVREN, CDAFVR = 1x
        w(&mut m, "CM1PCH", 0);
        w(&mut m, "CM1NCH", 6);
        w(&mut m, "CM1CON1", 0x02); // INTP
        w(&mut m, "CM1CON0", 0x80);
        run_to(&mut m, 50);
        assert_eq!(r(&mut m, "CM1CON0") & 0x40, 0, "{part}: 0 V below 1.024 V");
        assert!(!flag(&mut m, "CM1IF"));
        run_to(&mut m, 120);
        assert_eq!(r(&mut m, "CM1CON0") & 0x40, 0x40, "{part}");
        assert_eq!(r(&mut m, "CMOUT") & 1, 1);
        assert!(flag(&mut m, "CM1IF"), "{part}: rising edge with INTP");
        run_to(&mut m, 220);
        assert_eq!(r(&mut m, "CM1CON0") & 0x40, 0, "{part}");
        assert_eq!(r(&mut m, "CMOUT") & 1, 0);
        assert!(m.cpu.unmodelled.is_empty(), "{part}: {:?}", m.cpu.unmodelled);
    }
}

/// POL inverts the output; a disabled comparator gives 0 before POL (Table 34-1, 34.2.3).
#[test]
fn polarity_inverts_and_a_disabled_comparator_reads_zero() {
    let mut m = machine("16F13145", &[]);
    m.cpu.analog_feed(b'A', 0, 0, 2.0);
    for (n, v) in [("FVRCON", 0x84), ("CM1PCH", 0), ("CM1NCH", 6), ("CM1CON0", 0x90)] {
        w(&mut m, n, v); // EN, POL
    }
    assert_eq!(r(&mut m, "CM1CON0") & 0x40, 0, "2 V > 1.024 V, inverted");
    w(&mut m, "CM1CON0", 0x10); // disabled, POL
    assert_eq!(r(&mut m, "CM1CON0") & 0x40, 0x40, "EN = 0 gives 0, then POL");
    w(&mut m, "CM1CON0", 0x00);
    assert_eq!(r(&mut m, "CM1CON0") & 0x40, 0);
}

/// C2: positive RC0 against the negative pin CxIN2- (RC2); the output goes to RB4 through RB4PPS = 0x1A.
#[test]
fn comparator_two_drives_a_pin_through_pps() {
    let mut m = machine("16F13145", &[]);
    m.cpu.analog_feed(b'C', 0, 10, 1.5);
    m.cpu.analog_feed(b'C', 2, 0, 1.0);
    w(&mut m, "CM2PCH", 0);
    w(&mut m, "CM2NCH", 2);
    w(&mut m, "CM2CON0", 0x80);
    w(&mut m, "RC4PPS", 0x1A);
    w(&mut m, "TRISC", 0xEF);
    w(&mut m, "ANSELC", 0xEF); // RC4 is digital
    run_to(&mut m, 5);
    let level = |m: &Machine16| m.cpu.pin_overview().iter().find(|p| p.pin == (b'C', 4)).map(|p| (p.output, p.high)).unwrap();
    assert_eq!(level(&m), (true, false));
    run_to(&mut m, 20);
    assert_eq!(r(&mut m, "CMOUT") & 2, 2);
    assert_eq!(level(&m), (true, true), "C2OUT drives the pin");
    assert!(m.cpu.notes.iter().all(|n| !n.contains("RxyPPS")), "{:?}", m.cpu.notes);
}

/// The comparator runs in Sleep and its interrupt wakes the part (34.9): SLEEP, NOP, with RA0 rising at cycle 5000.
#[test]
fn a_comparator_interrupt_wakes_the_part_from_sleep() {
    let mut m = machine("16F13145", &[0x0063, 0x0000, 0x0000]);
    m.cpu.analog_feed(b'A', 0, 5000, 2.0);
    for (n, v) in [("FVRCON", 0x84), ("CM1PCH", 0), ("CM1NCH", 6), ("CM1CON1", 0x02), ("CM1CON0", 0x80), ("PIE2", 0x01)] {
        if m.dev.find_sfr(n).is_some() {
            w(&mut m, n, v);
        }
    }
    let ie = m.dev.sfr.iter().find_map(|s| s.fields.iter().find(|f| f.name == "CM1IE").map(|f| (s.name.clone(), 1u8 << f.pos))).unwrap();
    w(&mut m, &ie.0, ie.1);
    for _ in 0..50 {
        m.cpu.step();
        if m.cpu.cycles >= 5000 {
            break;
        }
    }
    assert!(m.cpu.cycles >= 5000, "{}", m.cpu.cycles);
    m.cpu.step(); // the flag is set: the part wakes on this step
    assert!(m.cpu.pc > 1, "woke at {} pc {}", m.cpu.cycles, m.cpu.pc);
    assert!(flag(&mut m, "CM1IF"));
}

/// A run (which skips the sync of cycles where no model can change) still sees the stimulus edge at its cycle.
#[test]
fn a_run_sees_the_stimulus_edge() {
    let mut m = machine("16F13145", &[]);
    m.cpu.analog_feed(b'A', 0, 1000, 2.0);
    for (n, v) in [("FVRCON", 0x84), ("CM1PCH", 0), ("CM1NCH", 6), ("CM1CON1", 0x02), ("CM1CON0", 0x80)] {
        w(&mut m, n, v);
    }
    m.run(None, 500);
    assert!(!flag(&mut m, "CM1IF"));
    m.run(None, 1000);
    assert!(flag(&mut m, "CM1IF"));
    assert_eq!(r(&mut m, "CMOUT") & 1, 1);
}

/// Setting CMxMD in PMD stops the comparator: the output goes low (POL clear).
#[test]
fn the_peripheral_module_disable_bit_stops_the_comparator() {
    let mut m = machine("16F13145", &[]);
    m.cpu.analog_feed(b'A', 0, 0, 2.0);
    for (n, v) in [("FVRCON", 0x84), ("CM1PCH", 0), ("CM1NCH", 6), ("CM1CON0", 0x80)] {
        w(&mut m, n, v);
    }
    assert_eq!(r(&mut m, "CM1CON0") & 0x40, 0x40);
    let (reg, mask) = m.dev.sfr.iter().find_map(|s| s.fields.iter().find(|f| f.name == "CM1MD").map(|f| (s.name.clone(), 1u8 << f.pos))).unwrap();
    w(&mut m, &reg, mask);
    assert_eq!(r(&mut m, "CM1CON0") & 0x40, 0);
}
