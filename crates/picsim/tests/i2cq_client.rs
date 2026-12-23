//! I2C client modes of the PIC18-Q41 (DS40002214G 36.4.1, Figures 36-9, 36-10, 36-13 to 36-22, registers 36.5) against an `[[i2c_host]]` script.

use devdesc::Device;
use picsim::Machine;
use picsim::periph::I2cEv::{self, *};
use std::path::Path;

const SMA: u8 = 0x40;
const R: u8 = 0x10;
const D: u8 = 0x08;
const CSTR: u8 = 0x10;
const TXBE: u8 = 0x20;
const RXBF: u8 = 1;
const CNTIF: u8 = 0x80;
const ACKTIF: u8 = 0x40;
const WRIF: u8 = 0x10;
const ADRIF: u8 = 0x08;
const PCIF: u8 = 4;
const RSCIF: u8 = 2;
const SCIF: u8 = 1;
const NACKIF: u8 = 0x10;

/// Cycle of the Start; with a period of 40 the clock falls 20 cycles later and the n-th falling edge of the first byte is at LOW + 40 n.
const AT: u64 = 100;
const LOW: u64 = AT + 20;

fn w(m: &mut Machine, n: &str, v: u8) {
    let a = m.dev.find_sfr(n).unwrap_or_else(|| panic!("no {n}")).addr;
    m.cpu.write(a, v);
}

fn rd(m: &mut Machine, n: &str) -> u8 {
    let a = m.dev.find_sfr(n).unwrap().addr;
    m.cpu.read(a)
}

fn log(m: &Machine) -> Vec<I2cEv> {
    m.cpu.p.i2c_log.iter().map(|t| t.2).collect()
}

fn to(m: &mut Machine, cycle: u64) {
    assert!(m.cpu.cycles <= cycle, "already at {}", m.cpu.cycles);
    while m.cpu.cycles < cycle {
        m.cpu.step();
    }
}

/// Run until `f` holds (at most 5000 cycles) and give the cycle.
fn until(m: &mut Machine, what: &str, f: impl Fn(&mut Machine) -> bool) -> u64 {
    let end = m.cpu.cycles + 5000;
    while !f(m) {
        assert!(m.cpu.cycles < end, "timeout waiting for {what}");
        m.cpu.step();
    }
    m.cpu.cycles
}

fn pir(m: &mut Machine, mask: u8) -> bool {
    rd(m, "I2C1PIR") & mask != 0
}

fn flag(m: &Machine, name: &str) -> bool {
    for s in m.dev.sfr.iter().filter(|s| s.name.starts_with("PIR")) {
        if let Some(f) = s.fields.iter().chain(s.legacy.iter()).find(|f| f.name == name) {
            return m.cpu.m.mem[s.addr as usize] & (1 << f.pos) != 0;
        }
    }
    panic!("no {name}")
}

/// SCL and SDA on RC0 and RC1 (DS40002214G 21.4, 36.3.2).
fn route(m: &mut Machine) {
    for (n, v) in [("I2C1SCLPPS", 0x10), ("I2C1SDAPPS", 0x11), ("ANSELC", 0xFC), ("ODCONC", 3), ("RC0PPS", 0x21), ("RC1PPS", 0x22), ("TRISC", 0xFC)] {
        w(m, n, v);
    }
}

/// Client on address 50h (A0h / A1h), the enable's false Start and Stop flags cleared.
fn client(mode: u8, ops: &str) -> Machine {
    client_and(mode, ops, "")
}

/// The same with `more` stimulus.
fn client_and(mode: u8, ops: &str, more: &str) -> Machine {
    let dev = Device::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../devices/18F06Q41.toml")).unwrap();
    let mut m = Machine::new(dev).unwrap();
    m.load_stimulus(&format!("[[i2c_host]]\nat = {AT}\nperiod = 40\nops = [{ops}]\n{more}")).unwrap();
    route(&mut m);
    w(&mut m, "I2C1ADR0", 0xA0);
    w(&mut m, "I2C1CON0", 0x80 | mode);
    to(&mut m, 20);
    w(&mut m, "I2C1PIR", 0);
    m
}

#[test]
fn reception_of_two_bytes_as_in_figure_36_16() {
    let mut m = client(0, r#""S", "w 0xA0", "w 0x12", "w 0x34", "P""#);
    w(&mut m, "I2C1CNTL", 2);
    w(&mut m, "I2C1CON1", 0x80); // ACKCNT = 1: NACK at the end of the count
    to(&mut m, AT - 1);
    assert!(!pir(&mut m, SCIF));
    to(&mut m, AT + 1);
    assert!(pir(&mut m, SCIF));
    // the address: 8th falling edge
    to(&mut m, LOW + 319);
    assert_eq!((rd(&mut m, "I2C1STAT0") & SMA, pir(&mut m, ADRIF)), (0, false));
    to(&mut m, LOW + 321);
    assert_eq!(rd(&mut m, "I2C1STAT0") & (SMA | R | D), SMA);
    assert!(pir(&mut m, ADRIF));
    assert_eq!(rd(&mut m, "I2C1ADB0"), 0xA0);
    assert_eq!(rd(&mut m, "I2C1CON1") & 0x10, 0x10, "ACKT from the 8th falling edge");
    assert_eq!(rd(&mut m, "I2C1STAT1") & RXBF, 0, "the address does not go to RXB with ABD = 0");
    assert!(!pir(&mut m, ACKTIF));
    to(&mut m, LOW + 341);
    assert_eq!(rd(&mut m, "I2C1CON1") & 0x10, 0, "to the 9th rising edge");
    to(&mut m, LOW + 361);
    assert!(pir(&mut m, ACKTIF));
    assert!(!pir(&mut m, CNTIF));
    // first data byte
    to(&mut m, LOW + 360 + 319);
    assert!(!pir(&mut m, WRIF));
    to(&mut m, LOW + 360 + 321);
    assert!(pir(&mut m, WRIF));
    assert_eq!(rd(&mut m, "I2C1STAT0") & (SMA | R | D), SMA | D);
    assert_eq!(rd(&mut m, "I2C1CNTL"), 1);
    assert!(flag(&m, "I2C1RXIF"));
    assert_eq!(rd(&mut m, "I2C1RXB"), 0x12);
    assert!(!flag(&m, "I2C1RXIF"));
    // second byte: the count is 0 at its 8th edge, CNTIF and the NACK follow at the 9th
    to(&mut m, LOW + 720 + 321);
    assert_eq!(rd(&mut m, "I2C1CNTL"), 0);
    assert_eq!((pir(&mut m, CNTIF), rd(&mut m, "I2C1ERR") & NACKIF), (false, 0));
    to(&mut m, LOW + 720 + 361);
    assert!(pir(&mut m, CNTIF));
    assert_eq!(rd(&mut m, "I2C1ERR") & NACKIF, NACKIF);
    assert_eq!(rd(&mut m, "I2C1STAT0") & SMA, SMA, "SMA lasts to the Stop");
    assert!(!pir(&mut m, PCIF));
    until(&mut m, "Stop", |m| pir(m, PCIF));
    assert_eq!(rd(&mut m, "I2C1STAT0") & SMA, 0);
    assert!(flag(&m, "I2C1RXIF"), "the unread byte still asks to be read after the Stop");
    assert_eq!(rd(&mut m, "I2C1RXB"), 0x34);
    assert_eq!(log(&m), [Start, Addr(0xA0, true), Write(0x12, true), Write(0x34, false), Stop]);
    let c = m.cpu.cycles;
    to(&mut m, c + 20);
    assert_eq!(rd(&mut m, "I2C1STAT0") & 0x80, 0x80, "BFRE after the Stop");
}

#[test]
fn transmission_of_two_bytes_as_in_figure_36_13() {
    let mut m = client(0, r#""S", "w 0xA1", "r", "rn", "P""#);
    w(&mut m, "I2C1CNTL", 2);
    w(&mut m, "I2C1TXB", 0x55);
    assert!(!flag(&m, "I2C1TXIF"));
    to(&mut m, LOW + 321);
    assert_eq!(rd(&mut m, "I2C1STAT0") & (SMA | R | D), SMA | R);
    assert_eq!(rd(&mut m, "I2C1CON0") & CSTR, 0, "TXB is loaded: no stretching");
    to(&mut m, LOW + 361);
    assert_eq!(rd(&mut m, "I2C1STAT1") & TXBE, TXBE, "in the shift register at the 9th falling edge");
    assert_eq!(rd(&mut m, "I2C1CNTL"), 1);
    assert_eq!(rd(&mut m, "I2C1STAT0") & D, D);
    assert!(flag(&m, "I2C1TXIF"));
    w(&mut m, "I2C1TXB", 0x66);
    assert!(!flag(&m, "I2C1TXIF"));
    to(&mut m, LOW + 360 + 361);
    assert_eq!(rd(&mut m, "I2C1CNTL"), 0);
    assert_eq!(rd(&mut m, "I2C1STAT1") & TXBE, TXBE);
    assert!(!flag(&m, "I2C1TXIF"), "not with a count of 0");
    assert!(!pir(&mut m, CNTIF), "CNTIF waits for the 9th edge of the last byte");
    assert_eq!(rd(&mut m, "I2C1CON1") & 0x20, 0, "ACKSTAT");
    to(&mut m, LOW + 720 + 341);
    assert_eq!(rd(&mut m, "I2C1CON1") & 0x20, 0x20, "the host's NACK at the 9th rising edge");
    assert_eq!(rd(&mut m, "I2C1ERR") & NACKIF, NACKIF);
    assert!(!pir(&mut m, CNTIF));
    to(&mut m, LOW + 720 + 361);
    assert!(pir(&mut m, CNTIF));
    assert_eq!(rd(&mut m, "I2C1STAT0") & SMA, SMA);
    until(&mut m, "Stop", |m| pir(m, PCIF));
    assert_eq!(rd(&mut m, "I2C1STAT0") & (SMA | R), R, "R keeps the last request");
    assert_eq!(log(&m), [Start, Addr(0xA1, true), Read(0x55, true), Read(0x66, false), Stop]);
}

#[test]
fn an_empty_transmit_buffer_holds_the_clock_until_it_is_written() {
    let mut m = client(0, r#""S", "w 0xA1", "r", "rn", "P""#);
    w(&mut m, "I2C1CNTL", 2);
    to(&mut m, LOW + 321);
    assert_eq!(rd(&mut m, "I2C1CON0") & CSTR, CSTR);
    assert!(flag(&m, "I2C1TXIF"));
    to(&mut m, 2000);
    assert!(!pir(&mut m, ACKTIF), "the 9th clock has not come");
    w(&mut m, "I2C1CON0", 0x80);
    assert_eq!(rd(&mut m, "I2C1CON0") & CSTR, CSTR, "clearing CSTR alone does not release SCL");
    to(&mut m, 2100);
    w(&mut m, "I2C1TXB", 0x11);
    assert_eq!(rd(&mut m, "I2C1CON0") & CSTR, 0, "hardware clears CSTR on the write");
    // SCL rises at once and falls half a period later
    assert_eq!(until(&mut m, "9th falling edge", |m| pir(m, ACKTIF)), 2120);
    // the next empty buffer: at the 8th falling edge of the data byte
    assert_eq!(until(&mut m, "CSTR", |m| rd(m, "I2C1CON0") & CSTR != 0), 2120 + 320);
    w(&mut m, "I2C1TXB", 0x22);
    until(&mut m, "Stop", |m| pir(m, PCIF));
    assert_eq!(log(&m), [Start, Addr(0xA1, true), Read(0x11, true), Read(0x22, false), Stop]);
}

#[test]
fn a_full_receive_buffer_holds_the_clock_after_the_7th_bit() {
    let mut m = client(0, r#""S", "w 0xA0", "w 1", "w 2", "P""#);
    w(&mut m, "I2C1CNTL", 9);
    to(&mut m, LOW + 720 + 279);
    assert_eq!(rd(&mut m, "I2C1CON0") & CSTR, 0);
    to(&mut m, LOW + 720 + 281);
    assert_eq!(rd(&mut m, "I2C1CON0") & CSTR, CSTR);
    to(&mut m, 2000);
    assert_eq!(rd(&mut m, "I2C1CNTL"), 8);
    w(&mut m, "I2C1CON0", 0x80);
    assert_eq!(rd(&mut m, "I2C1CON0") & CSTR, CSTR);
    assert_eq!(rd(&mut m, "I2C1RXB"), 1);
    assert_eq!(rd(&mut m, "I2C1CON0") & CSTR, 0);
    until(&mut m, "second byte", |m| rd(m, "I2C1STAT1") & RXBF != 0);
    assert_eq!(rd(&mut m, "I2C1RXB"), 2);
    until(&mut m, "Stop", |m| pir(m, PCIF));
    assert_eq!(rd(&mut m, "I2C1CNTL"), 7);
    assert_eq!(log(&m), [Start, Addr(0xA0, true), Write(1, true), Write(2, true), Stop]);
}

#[test]
fn address_hold_lets_the_program_choose_the_acknowledge() {
    for nack in [false, true] {
        let mut m = client(0, r#""S", "w 0xA0", "w 7", "P""#);
        w(&mut m, "I2C1CNTL", 5);
        w(&mut m, "I2C1PIE", ADRIF);
        until(&mut m, "address", |m| pir(m, ADRIF));
        assert!(flag(&m, "I2C1IF"));
        assert_eq!(rd(&mut m, "I2C1CON0") & CSTR, CSTR);
        to(&mut m, 1000);
        w(&mut m, "I2C1CON1", u8::from(nack) << 6);
        w(&mut m, "I2C1PIR", 0);
        assert!(!flag(&m, "I2C1IF"));
        assert_eq!(rd(&mut m, "I2C1CON0") & CSTR, CSTR, "clearing ADRIF does not release SCL");
        w(&mut m, "I2C1CON0", 0x80);
        assert_eq!(rd(&mut m, "I2C1CON0") & CSTR, 0);
        until(&mut m, "Stop", |m| pir(m, PCIF));
        assert_eq!(log(&m), [Start, Addr(0xA0, !nack), Write(7, !nack), Stop]);
        assert_eq!(rd(&mut m, "I2C1STAT1") & RXBF, u8::from(!nack), "nothing is received after a NACK");
        assert_eq!(rd(&mut m, "I2C1ERR") & NACKIF != 0, nack);
    }
}

#[test]
fn write_hold_and_acknowledge_hold() {
    let mut m = client(0, r#""S", "w 0xA0", "w 7", "w 8", "P""#);
    w(&mut m, "I2C1CNTL", 5);
    w(&mut m, "I2C1PIE", WRIF);
    to(&mut m, LOW + 360 + 321);
    assert_eq!(rd(&mut m, "I2C1CON0") & CSTR, CSTR);
    assert!(flag(&m, "I2C1IF"));
    assert_eq!(rd(&mut m, "I2C1RXB"), 7);
    assert_eq!(rd(&mut m, "I2C1CON0") & CSTR, CSTR, "the read does not answer the WRIE hold");
    // from here hold after the 9th edge; the second byte is refused
    w(&mut m, "I2C1PIE", ACKTIF);
    w(&mut m, "I2C1PIR", 0);
    w(&mut m, "I2C1CON0", 0x80);
    until(&mut m, "ACKTIF", |m| pir(m, ACKTIF));
    assert_eq!(rd(&mut m, "I2C1CON0") & CSTR, CSTR);
    let c = m.cpu.cycles;
    to(&mut m, c + 500);
    w(&mut m, "I2C1CON1", 0x40); // ACKDT = 1
    w(&mut m, "I2C1PIR", 0);
    w(&mut m, "I2C1CON0", 0x80);
    until(&mut m, "ACKTIF", |m| pir(m, ACKTIF));
    assert_eq!(rd(&mut m, "I2C1CON0") & CSTR, 0, "no stretching after a NACK");
    until(&mut m, "Stop", |m| pir(m, PCIF));
    assert_eq!(log(&m), [Start, Addr(0xA0, true), Write(7, true), Write(8, false), Stop]);
}

#[test]
fn two_reasons_to_hold_the_clock_both_have_to_be_answered() {
    let mut m = client(0, r#""S", "w 0xA1", "rn", "P""#);
    w(&mut m, "I2C1CNTL", 1);
    w(&mut m, "I2C1PIE", ADRIF);
    until(&mut m, "address", |m| pir(m, ADRIF));
    w(&mut m, "I2C1TXB", 0x42);
    assert_eq!(rd(&mut m, "I2C1CON0") & CSTR, CSTR, "ADRIE still holds");
    w(&mut m, "I2C1CON0", 0x80);
    assert_eq!(rd(&mut m, "I2C1CON0") & CSTR, 0);
    until(&mut m, "Stop", |m| pir(m, PCIF));
    assert_eq!(log(&m), [Start, Addr(0xA1, true), Read(0x42, false), Stop]);
}

#[test]
fn overflow_and_underflow_without_clock_stretching() {
    let mut m = client(0, r#""S", "w 0xA0", "w 1", "w 2", "P", "S", "w 0xA0", "P""#);
    w(&mut m, "I2C1CNTL", 9);
    w(&mut m, "I2C1CON1", 1); // CSD
    until(&mut m, "Stop", |m| pir(m, PCIF));
    assert_eq!(rd(&mut m, "I2C1CON1") & 5, 5, "RXO, and CSD kept");
    assert_eq!(rd(&mut m, "I2C1ERR") & NACKIF, NACKIF);
    assert_eq!(rd(&mut m, "I2C1RXB"), 1, "the byte in RXB stays, the new one is lost");
    w(&mut m, "I2C1PIR", 0);
    until(&mut m, "Stop", |m| pir(m, PCIF));
    assert_eq!(
        log(&m),
        [Start, Addr(0xA0, true), Write(1, true), Write(2, false), Stop, Start, Addr(0xA0, false), Stop],
        "NACK while RXO is set"
    );

    let mut m = client(0, r#""S", "w 0xA1", "r", "rn", "P""#);
    w(&mut m, "I2C1CNTL", 9);
    w(&mut m, "I2C1CON1", 1);
    w(&mut m, "I2C1TXB", 0x33);
    until(&mut m, "Stop", |m| pir(m, PCIF));
    assert_eq!(rd(&mut m, "I2C1CON1") & 3, 3, "TXU");
    assert_eq!(log(&m), [Start, Addr(0xA1, true), Read(0x33, true), Read(0xFF, false), Stop]);
    w(&mut m, "I2C1CON1", 1);
    assert_eq!(rd(&mut m, "I2C1CON1") & 3, 1, "software clears TXU");
}

#[test]
fn four_addresses_masks_and_the_general_call() {
    let hit = |mode: u8, regs: [u8; 4], gcen: bool, byte: u8| {
        let mut m = client(mode, &format!("\"S\", \"w {byte:#x}\", \"P\""));
        for (i, v) in regs.into_iter().enumerate() {
            w(&mut m, &format!("I2C1ADR{i}"), v);
        }
        w(&mut m, "I2C1CON2", u8::from(gcen) << 6);
        w(&mut m, "I2C1CNTL", 1);
        w(&mut m, "I2C1TXB", 0);
        until(&mut m, "Stop", |m| pir(m, PCIF));
        let I2cEv::Addr(_, ack) = log(&m)[1] else { panic!() };
        assert_eq!(pir(&mut m, ADRIF), ack);
        if ack { assert_eq!(rd(&mut m, "I2C1ADB0"), byte); }
        assert_eq!(rd(&mut m, "I2C1ERR") & NACKIF, 0, "no NACKIF for an address that is not ours");
        ack
    };
    let four = [0x10, 0x20, 0x31, 0x40]; // bit 0 is a don't care
    for (byte, want) in [(0x10, true), (0x11, true), (0x20, true), (0x30, true), (0x41, true), (0x50, false), (0x00, false)] {
        assert_eq!(hit(0, four, false, byte), want, "{byte:02X}");
    }
    assert!(hit(0, four, true, 0x00));
    // Figure 36-11: ADR0 = 1100 111x under the mask 1111 100x takes 1100 100x
    let masked = [0xCE, 0xF8, 0x40, 0xFE];
    for (byte, want) in [(0xC8, true), (0xCF, true), (0xD8, false), (0x40, true), (0x42, false), (0xF8, false)] {
        assert_eq!(hit(1, masked, false, byte), want, "{byte:02X}");
    }
}

#[test]
fn ten_bit_write_then_read_after_a_restart() {
    let mut m = client(2, r#""S", "w 0xF4", "w 0x5A", "w 0x77", "Sr", "w 0xF5", "rn", "P""#);
    for (r, v) in [("I2C1ADR0", 0x11), ("I2C1ADR1", 0xF0), ("I2C1ADR2", 0x5A), ("I2C1ADR3", 0xF4)] {
        w(&mut m, r, v);
    }
    w(&mut m, "I2C1CNTL", 2);
    w(&mut m, "I2C1PIE", ADRIF);
    to(&mut m, LOW + 321);
    assert!(pir(&mut m, ADRIF));
    assert_eq!(rd(&mut m, "I2C1CON0") & CSTR, 0, "no stretching on a high byte with R/W = 0");
    assert_eq!(rd(&mut m, "I2C1STAT0") & SMA, 0);
    assert_eq!(rd(&mut m, "I2C1ADB1"), 0xF4);
    w(&mut m, "I2C1PIR", 0);
    to(&mut m, LOW + 361);
    assert!(!pir(&mut m, ACKTIF), "not for that byte (I2CxPIR note 2)");
    to(&mut m, LOW + 360 + 321);
    assert_eq!(rd(&mut m, "I2C1ADB0"), 0x5A);
    assert_eq!(rd(&mut m, "I2C1STAT0") & (SMA | R | D), SMA);
    assert_eq!(rd(&mut m, "I2C1CON0") & CSTR, CSTR);
    w(&mut m, "I2C1PIR", 0);
    w(&mut m, "I2C1CON0", 0x82);
    until(&mut m, "data", |m| rd(m, "I2C1STAT1") & RXBF != 0);
    assert_eq!(rd(&mut m, "I2C1RXB"), 0x77);
    w(&mut m, "I2C1TXB", 0x99);
    w(&mut m, "I2C1PIR", 0);
    until(&mut m, "Restart", |m| pir(m, RSCIF));
    assert_eq!(rd(&mut m, "I2C1STAT0") & SMA, 0);
    assert!(!pir(&mut m, SCIF));
    until(&mut m, "high address with R/W = 1", |m| pir(m, ADRIF));
    assert_eq!(rd(&mut m, "I2C1STAT0") & (SMA | R | D), SMA | R);
    assert_eq!(rd(&mut m, "I2C1ADB1"), 0xF5);
    assert_eq!(rd(&mut m, "I2C1CON0") & CSTR, CSTR);
    w(&mut m, "I2C1CON0", 0x82);
    until(&mut m, "Stop", |m| pir(m, PCIF));
    assert_eq!(
        log(&m),
        [Start, Addr(0xF4, true), Addr(0x5A, true), Write(0x77, true), Restart, Addr(0xF5, true), Read(0x99, false), Stop]
    );
}

#[test]
fn ten_bit_matching() {
    let run = |mode: u8, regs: [u8; 4], ops: &str| {
        let mut m = client(mode, ops);
        for (i, v) in regs.into_iter().enumerate() {
            w(&mut m, &format!("I2C1ADR{i}"), v);
        }
        w(&mut m, "I2C1CNTL", 9);
        w(&mut m, "I2C1TXB", 0);
        until(&mut m, "Stop", |m| pir(m, PCIF));
        log(&m).iter().filter_map(|e| if let Addr(_, a) = e { Some(*a) } else { None }).collect::<Vec<_>>()
    };
    let two = [0x11, 0xF0, 0x5A, 0xF4];
    assert_eq!(run(2, two, r#""S", "w 0xF0", "w 0x11", "P""#), [true, true]);
    assert_eq!(run(2, two, r#""S", "w 0xF0", "w 0x5A", "P""#), [true, false], "the low byte of the other address");
    assert_eq!(run(2, two, r#""S", "w 0xF2", "P""#), [false]);
    assert_eq!(run(2, two, r#""S", "w 0xF1", "P""#), [false], "a read needs the full address first");
    assert_eq!(run(2, two, r#""S", "w 0xF0", "w 0x11", "Sr", "w 0xF5", "P""#), [true, true, false], "of the same address");
    assert_eq!(run(2, two, r#""S", "w 0xF0", "w 0x11", "Sr", "w 0xF1", "P""#), [true, true, true]);
    // address 2 11h under masks: A9 A8 of the high byte and bit 0 of the low byte are don't cares
    let masked = [0x11, 0xF4, 0xFE, 0xF8];
    assert_eq!(run(3, masked, r#""S", "w 0xF2", "w 0x10", "P""#), [true, true]);
    assert_eq!(run(3, masked, r#""S", "w 0xF2", "w 0x12", "P""#), [true, false]);
    assert_eq!(run(3, masked, r#""S", "w 0xE2", "P""#), [false]);
}

#[test]
fn without_address_buffers_the_address_goes_to_rxb() {
    let mut m = client(0, r#""S", "w 0xA0", "w 5", "P""#);
    w(&mut m, "I2C1CON2", 0x10); // ABD
    w(&mut m, "I2C1CNTL", 1);
    to(&mut m, LOW + 321);
    assert!(flag(&m, "I2C1RXIF"));
    to(&mut m, 2000);
    assert_eq!(rd(&mut m, "I2C1CON0") & CSTR, CSTR, "held until the address is read");
    assert_eq!(rd(&mut m, "I2C1RXB"), 0xA0);
    assert_eq!(rd(&mut m, "I2C1CNTL"), 1, "an address does not count");
    until(&mut m, "data", |m| rd(m, "I2C1STAT1") & RXBF != 0);
    assert_eq!(rd(&mut m, "I2C1RXB"), 5);

    // 10 bits: the unread high byte holds the low byte (I2CxCON0 note 6)
    let mut m = client(2, r#""S", "w 0xF0", "w 0x11", "P""#);
    w(&mut m, "I2C1ADR0", 0x11);
    w(&mut m, "I2C1ADR1", 0xF0);
    w(&mut m, "I2C1CON2", 0x10);
    to(&mut m, 2000);
    assert_eq!(rd(&mut m, "I2C1CON0") & CSTR, CSTR);
    assert_eq!(rd(&mut m, "I2C1RXB"), 0xF0);
    until(&mut m, "low byte", |m| rd(m, "I2C1STAT1") & RXBF != 0);
    assert_eq!(rd(&mut m, "I2C1RXB"), 0x11);
    until(&mut m, "Stop", |m| pir(m, PCIF));
    assert_eq!(log(&m), [Start, Addr(0xF0, true), Addr(0x11, true), Stop]);
}

#[test]
fn an_old_unread_byte_does_not_hold_a_buffered_ten_bit_address() {
    let mut m = client(2, r#""S", "w 0xF0", "w 0x11", "w 3", "P", "S", "w 0xF0", "w 0x11", "w 4", "P""#);
    w(&mut m, "I2C1ADR0", 0x11);
    w(&mut m, "I2C1ADR1", 0xF0);
    w(&mut m, "I2C1CNTL", 9);
    until(&mut m, "Stop", |m| pir(m, PCIF));
    w(&mut m, "I2C1PIR", 0);
    until(&mut m, "low byte", |m| rd(m, "I2C1STAT0") & SMA != 0);
    assert_eq!(rd(&mut m, "I2C1CON0") & CSTR, 0, "the address goes to ADB0, RXB is not in the way");
    until(&mut m, "data", |m| rd(m, "I2C1CON0") & CSTR != 0);
    assert_eq!(rd(&mut m, "I2C1RXB"), 3);
    until(&mut m, "Stop", |m| pir(m, PCIF));
    assert_eq!(rd(&mut m, "I2C1RXB"), 4);
}

#[test]
fn the_first_byte_can_load_the_count() {
    let mut m = client(0, r#""S", "w 0xA0", "w 2", "w 0x71", "w 0x72", "P""#);
    w(&mut m, "I2C1CON2", 0x80); // ACNT
    w(&mut m, "I2C1CON1", 0x80); // ACKCNT
    to(&mut m, LOW + 361);
    assert!(pir(&mut m, CNTIF), "a count of 0 at the 9th edge of the address (36.3.12.1)");
    w(&mut m, "I2C1PIR", 0);
    let mut got = Vec::new();
    for n in [2, 1, 0] {
        until(&mut m, "byte", |m| rd(m, "I2C1STAT1") & RXBF != 0);
        assert_eq!(rd(&mut m, "I2C1CNTL"), n);
        got.push(rd(&mut m, "I2C1RXB"));
    }
    until(&mut m, "Stop", |m| pir(m, PCIF));
    assert_eq!(got, [2, 0x71, 0x72]);
    assert_eq!(log(&m), [Start, Addr(0xA0, true), Write(2, true), Write(0x71, true), Write(0x72, false), Stop]);

    let mut m = client(0, r#""S", "w 0xA1", "r", "rn", "P""#);
    w(&mut m, "I2C1CON2", 0x80);
    w(&mut m, "I2C1CNTL", 0x40);
    w(&mut m, "I2C1TXB", 1);
    to(&mut m, LOW + 361);
    assert_eq!(rd(&mut m, "I2C1CNTL"), 1);
    w(&mut m, "I2C1TXB", 0x66);
    until(&mut m, "Stop", |m| pir(m, PCIF));
    assert_eq!(rd(&mut m, "I2C1CNTL"), 0);
    assert_eq!(log(&m), [Start, Addr(0xA1, true), Read(1, true), Read(0x66, false), Stop]);
}

#[test]
fn a_foreign_transfer_only_shows_its_start_and_stop() {
    let mut m = client(0, r#""S", "w 0x30", "w 1", "Sr", "w 0x31", "rn", "P""#);
    w(&mut m, "I2C1CNTL", 3);
    until(&mut m, "Stop", |m| pir(m, PCIF));
    assert_eq!(rd(&mut m, "I2C1PIR"), PCIF | RSCIF | SCIF);
    assert_eq!(rd(&mut m, "I2C1CNTL"), 3);
    assert_eq!((rd(&mut m, "I2C1ERR"), rd(&mut m, "I2C1STAT0") & SMA), (0, 0));
    assert_eq!(log(&m), [Start, Addr(0x30, false), Write(1, false), Restart, Addr(0x31, false), Read(0xFF, false), Stop]);
}

#[test]
fn switching_the_module_off_releases_the_clock_and_the_script_goes_on() {
    let mut m = client(0, r#""S", "w 0xA1", "rn", "P", "S", "w 0xA0", "P""#);
    w(&mut m, "I2C1CNTL", 1);
    until(&mut m, "CSTR", |m| rd(m, "I2C1CON0") & CSTR != 0);
    w(&mut m, "I2C1CON0", 0);
    assert_eq!((rd(&mut m, "I2C1CON0"), rd(&mut m, "I2C1STAT0")), (0, 0));
    to(&mut m, 3000);
    assert_eq!(log(&m), [Start], "nothing happens while the module is off");
    w(&mut m, "I2C1CON0", 0x80);
    until(&mut m, "second transfer", |m| pir(m, ADRIF));
    until(&mut m, "end", |m| m.cpu.p.i2c_log.total() == 6);
    assert_eq!(log(&m), [Start, Read(0xFF, false), Stop, Start, Addr(0xA0, true), Stop], "the address in flight is dropped");
}

#[test]
fn a_reset_of_the_part_keeps_the_rest_of_the_script() {
    let mut m = client(0, r#""S", "w 0xA0", "P""#);
    until(&mut m, "address", |m| pir(m, ADRIF));
    m.cpu.reset_cond(picsim::periph::ResetKind::Mclr);
    assert_eq!(rd(&mut m, "I2C1STAT0"), 0);
    w(&mut m, "I2C1CON0", 0x80);
    until(&mut m, "Stop", |m| m.cpu.p.i2c_log.iter().any(|e| e.2 == Stop));
}

#[test]
fn notes_name_what_is_missing() {
    let notes = |mode: u8, stim: &str| {
        let dev = Device::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../devices/18F06Q41.toml")).unwrap();
        let mut m = Machine::new(dev).unwrap();
        m.load_stimulus(stim).unwrap();
        route(&mut m);
        w(&mut m, "I2C1CON0", 0x80 | mode);
        to(&mut m, 50);
        m.cpu.notes.iter().chain(m.cpu.p.notes.iter()).filter(|n| n.contains("I2C1")).cloned().collect::<Vec<_>>().join("\n")
    };
    assert!(notes(0, "").contains("[[i2c_host]]"));
    assert_eq!(notes(3, "[[i2c_host]]\nops = [\"S\", \"P\"]\n"), "");
    assert_eq!(notes(4, ""), "");
    for mode in [5, 6, 7] {
        assert!(notes(mode, "").contains("not modelled"), "{mode}");
    }
}

#[test]
fn a_new_script_replaces_the_old_one_at_the_next_enable() {
    let host = |ops: Vec<picsim::periph::HostOp>| picsim::periph::I2cHost { ops: ops.into(), period: 40, at: 0 };
    use picsim::periph::HostOp;
    // the old script at its end, and in the middle of a byte
    for at in [2000, LOW + 100] {
        let mut m = client(0, r#""S", "w 0xA0", "P""#);
        to(&mut m, at);
        let seen = m.cpu.p.i2c_log.iter().count();
        assert!(m.cpu.p.i2c_host(1, host(vec![HostOp::Start, HostOp::Write(0xA0), HostOp::Stop])));
        to(&mut m, at + 1000);
        assert_eq!(log(&m).len(), seen, "at {at}: nothing of the old script goes on");
        w(&mut m, "I2C1CON0", 0);
        w(&mut m, "I2C1CON0", 0x80);
        to(&mut m, at + 3000);
        assert_eq!(log(&m)[seen..], [Start, Addr(0xA0, true), Stop], "at {at}");
    }
}

#[test]
fn a_client_that_is_not_on_its_pins_hears_nothing() {
    for (reg, v, why) in [("RC0PPS", 0, "RC0PPS is 0x00"), ("ANSELC", 0xFE, "SDA on RC1 is analog (ANSELC)")] {
        let mut m = client(0, r#""S", "w 0xA0", "w 0x12", "Sr", "w 0xA0", "P""#);
        w(&mut m, reg, v);
        until(&mut m, "Stop", |m| log(m).last() == Some(&Stop));
        assert_eq!(log(&m), [Start, Addr(0xA0, false), Write(0x12, false), Restart, Addr(0xA0, false), Stop], "{reg}");
        assert_eq!((rd(&mut m, "I2C1PIR"), rd(&mut m, "I2C1STAT0") & SMA), (0, 0), "{reg}");
        assert!(m.cpu.notes.iter().chain(&m.cpu.p.notes).any(|n| n.contains(why)), "{reg}: {:?}", m.cpu.notes);
    }
}

#[test]
fn bfre_of_a_client_follows_its_pins() {
    const BFRE: u8 = 0x80;
    let ops = r#""S", "w 0xA0", "P""#;
    let mut m = client(0, ops);
    to(&mut m, AT - 5);
    assert_eq!(rd(&mut m, "I2C1STAT0") & BFRE, BFRE, "both lines high");
    w(&mut m, "ANSELC", 0xFF);
    m.cpu.step();
    m.cpu.step();
    assert_eq!(rd(&mut m, "I2C1STAT0") & BFRE, 0, "analog pins read 0");
    // not on the bus: a transfer there does not show
    let mut m = client(0, ops);
    w(&mut m, "RC0PPS", 0);
    w(&mut m, "TRISC", 0xFD); // or the latch would hold SCL low
    until(&mut m, "Start", |m| log(m).last() == Some(&Start));
    m.cpu.step();
    assert_eq!(rd(&mut m, "I2C1STAT0") & BFRE, BFRE);
}

#[test]
fn a_line_held_low_is_told_to_a_client_as_it_is() {
    let mut m = client_and(0, r#""S", "w 0xA0", "P""#, "[[pin]]\nport = \"C\"\nbit = 1\nlevel = 0\n");
    until(&mut m, "Stop", |m| log(m).last() == Some(&Stop));
    assert_eq!(log(&m), [Start, Addr(0xA0, true), Stop]);
    let n = m.cpu.notes.iter().chain(&m.cpu.p.notes).cloned().collect::<Vec<_>>().join("; ");
    assert!(n.contains("SDA (RC1) is held low: the script goes on, a real host could not start") && !n.contains("waits"), "{n}");
}

/// Each condition is heard when the pins are set up at that moment. [A201]
#[test]
fn a_client_that_comes_to_its_pins_late_sees_the_stop() {
    let mut m = client(0, r#""S", "w 0xA0", "P""#);
    w(&mut m, "RC0PPS", 0);
    w(&mut m, "TRISC", 0xFD);
    until(&mut m, "address", |m| log(m).len() == 2);
    w(&mut m, "RC0PPS", 0x21);
    until(&mut m, "Stop", |m| pir(m, PCIF));
    assert_eq!((log(&m), rd(&mut m, "I2C1PIR")), (vec![Start, Addr(0xA0, false), Stop], PCIF));
    assert_eq!(rd(&mut m, "I2C1STAT0") & 0x80, 0, "BFRE: the bus free time begins with the Stop");
    until(&mut m, "BFRE", |m| rd(m, "I2C1STAT0") & 0x80 != 0);
}
