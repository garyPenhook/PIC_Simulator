//! I2C host of the PIC18F06Q41 (DS40002214G ch.36): transfers by count, flags, client bytes, Stop and errors.

use devdesc::Device;
use picsim::Machine;
use picsim::periph::I2cEv;
use std::path::Path;

/// BAUD = 1: one SCL period is 10 cycles. ABD = 1: the address goes through TXB, whose write starts the transfer.
fn machine(stim: &str) -> Machine {
    let mut m = buffered(stim);
    w(&mut m, "I2C1CON2", 0x10); // ABD
    m
}

/// As after a Reset, ABD = 0: the address comes from ADB1 and S = 1 starts the transfer.
fn buffered(stim: &str) -> Machine {
    let dev = Device::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../devices/18F06Q41.toml")).unwrap();
    let mut m = Machine::new(dev).unwrap();
    m.load_stimulus(stim).unwrap();
    route(&mut m);
    w(&mut m, "I2C1BAUD", 1);
    w(&mut m, "I2C1CON0", 0x84); // EN, MODE = 100
    m
}

/// SCL and SDA on RC0 and RC1 as 36.3.2 asks. (DS40002214G Table 21-1 has the inputs there after a Reset, the vendor's device file has them the
/// other way round: D-SIM-22.)
fn route(m: &mut Machine) {
    w(m, "I2C1SCLPPS", 0x10);
    w(m, "I2C1SDAPPS", 0x11);
    w(m, "ANSELC", 0xFC);
    w(m, "ODCONC", 0x03);
    w(m, "RC0PPS", 0x21);
    w(m, "RC1PPS", 0x22);
    w(m, "TRISC", 0xFC);
}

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

/// Run until `f` holds (at most 3000 cycles).
fn until(m: &mut Machine, what: &str, f: impl Fn(&mut Machine) -> bool) {
    let end = m.cpu.cycles + 3000;
    while !f(m) {
        assert!(m.cpu.cycles < end, "timeout waiting for {what}");
        m.cpu.step();
    }
}

fn run_for(m: &mut Machine, n: u64) {
    let c = m.cpu.cycles + n;
    while m.cpu.cycles < c {
        m.cpu.step();
    }
}

/// Until the Stop, then the transfers so far and the count.
fn stopped(m: &mut Machine) -> (Vec<I2cEv>, u8) {
    until(m, "Stop", |m| rd(m, "I2C1PIR") & 4 != 0 && rd(m, "I2C1STAT0") & 0x20 == 0);
    (log(m), rd(m, "I2C1CNTL"))
}

fn notes(m: &Machine) -> String {
    m.cpu.notes.iter().chain(&m.cpu.p.notes).filter(|n| n.contains("I2C")).cloned().collect::<Vec<_>>().join("; ")
}

/// Past the bus free time, with the flags the enable may set cleared.
fn ready(m: &mut Machine) {
    run_for(m, 20);
    w(m, "I2C1PIR", 0);
}

fn flag(m: &Machine, name: &str) -> bool {
    for s in m.dev.sfr.iter().filter(|s| s.name.starts_with("PIR")) {
        if let Some(f) = s.fields.iter().chain(s.legacy.iter()).find(|f| f.name == name) {
            return m.cpu.m.mem[s.addr as usize] & (1 << f.pos) != 0;
        }
    }
    panic!("no {name}")
}

#[test]
fn bus_free_time_and_enable_flags() {
    let mut m = machine("");
    assert_eq!(rd(&mut m, "I2C1STAT0") & 0x80, 0, "BFRE needs 8 prescaled clocks");
    run_for(&mut m, 20);
    assert_eq!(rd(&mut m, "I2C1STAT0") & 0x80, 0x80);
    assert_eq!(rd(&mut m, "I2C1PIR") & 5, 5, "start / stop flags after the enable");
}

/// BFRET = 10: 32 clocks of BAUD + 1 (36.5.3).
#[test]
fn bfret_sets_the_bus_free_time() {
    let mut m = buffered("");
    w(&mut m, "I2C1CON0", 0);
    w(&mut m, "I2C1CON2", 2);
    w(&mut m, "I2C1CON0", 0x84);
    let from = m.cpu.cycles;
    until(&mut m, "BFRE", |m| rd(m, "I2C1STAT0") & 0x80 != 0);
    assert!((63..=66).contains(&(m.cpu.cycles - from)), "{}", m.cpu.cycles - from);
}

#[test]
fn write_two_bytes_to_a_client_then_stop() {
    let mut m = machine("[[i2c]]\naddress = 0x50\n");
    ready(&mut m);
    w(&mut m, "I2C1CNTL", 2);
    w(&mut m, "I2C1TXB", 0xA0);
    assert_eq!(rd(&mut m, "I2C1STAT1") & 0x20, 0, "a write to TXB clears TXBE at once");
    until(&mut m, "address in the shift register", |m| rd(m, "I2C1STAT1") & 0x20 != 0);
    assert_eq!(rd(&mut m, "I2C1STAT0") & 0x20, 0x20, "MMA");
    assert!(rd(&mut m, "I2C1PIR") & 1 != 0, "SCIF");
    assert!(flag(&m, "I2C1TXIF"), "count != 0 and TXBE");
    w(&mut m, "I2C1TXB", 0x10);
    until(&mut m, "TXBE", |m| rd(m, "I2C1STAT1") & 0x20 != 0);
    w(&mut m, "I2C1TXB", 0x55);
    until(&mut m, "Stop", |m| rd(m, "I2C1PIR") & 4 != 0);
    assert!(rd(&mut m, "I2C1PIR") & 0x80 != 0, "CNTIF");
    assert_eq!(rd(&mut m, "I2C1STAT0") & 0x20, 0, "MMA clear after the Stop");
    assert_eq!(rd(&mut m, "I2C1CNTL"), 0);
    assert_eq!(
        log(&m),
        [I2cEv::Start, I2cEv::Addr(0xA0, true), I2cEv::Write(0x10, true), I2cEv::Write(0x55, true), I2cEv::Stop]
    );
}

#[test]
fn read_two_bytes_with_nack_on_the_last() {
    let mut m = machine("[[i2c]]\naddress = 0x50\ndata = [0xCA, 0xFE]\n");
    ready(&mut m);
    w(&mut m, "I2C1CNTL", 2);
    w(&mut m, "I2C1CON1", 0x80); // ACKCNT = 1 (NACK the last byte), ACKDT = 0
    w(&mut m, "I2C1TXB", 0xA1);
    until(&mut m, "RXBF", |m| rd(m, "I2C1STAT1") & 1 != 0);
    assert!(flag(&m, "I2C1RXIF"));
    assert_eq!(rd(&mut m, "I2C1RXB"), 0xCA);
    assert!(!flag(&m, "I2C1RXIF"), "a read of RXB clears it");
    until(&mut m, "RXBF", |m| rd(m, "I2C1STAT1") & 1 != 0);
    assert_eq!(rd(&mut m, "I2C1RXB"), 0xFE);
    until(&mut m, "Stop", |m| rd(m, "I2C1PIR") & 4 != 0);
    assert_eq!(
        log(&m),
        [I2cEv::Start, I2cEv::Addr(0xA1, true), I2cEv::Read(0xCA, true), I2cEv::Read(0xFE, false), I2cEv::Stop]
    );
}

#[test]
fn unowned_address_sets_nack_and_stops() {
    let mut m = machine("");
    ready(&mut m);
    w(&mut m, "I2C1TXB", 0xB4); // count 0: nothing to send after the address
    until(&mut m, "Stop", |m| rd(m, "I2C1PIR") & 4 != 0);
    assert_eq!(rd(&mut m, "I2C1CON1") & 0x20, 0x20, "ACKSTAT");
    assert!(rd(&mut m, "I2C1ERR") & 0x10 != 0, "NACKIF");
    assert_eq!(log(&m), [I2cEv::Start, I2cEv::Addr(0xB4, false), I2cEv::Stop]);
}

#[test]
fn restart_after_write_then_read_and_buffer_errors() {
    let mut m = machine("[[i2c]]\naddress = 0x50\ndata = [0x77]\n");
    ready(&mut m);
    w(&mut m, "I2C1CON0", 0xC4); // RSEN
    w(&mut m, "I2C1CON1", 0x80); // NACK the last byte
    w(&mut m, "I2C1CNTL", 1);
    w(&mut m, "I2C1TXB", 0xA0);
    until(&mut m, "TXBE", |m| rd(m, "I2C1STAT1") & 0x20 != 0);
    w(&mut m, "I2C1TXB", 0x10);
    until(&mut m, "MDR", |m| rd(m, "I2C1CON0") & 8 != 0);
    w(&mut m, "I2C1CNTL", 1);
    w(&mut m, "I2C1TXB", 0xA1); // Restart with the read address
    until(&mut m, "RXBF", |m| rd(m, "I2C1STAT1") & 1 != 0);
    assert_eq!(rd(&mut m, "I2C1RXB"), 0x77);
    w(&mut m, "I2C1CON0", 0x84); // RSEN off: Stop after the byte
    until(&mut m, "MDR or Stop", |m| rd(m, "I2C1STAT0") & 0x20 == 0 || rd(m, "I2C1CON0") & 8 != 0);
    if rd(&mut m, "I2C1CON0") & 8 != 0 {
        w(&mut m, "I2C1CON1", 8); // P
    }
    until(&mut m, "PCIF", |m| rd(m, "I2C1PIR") & 4 != 0); // after MMA
    assert!(rd(&mut m, "I2C1PIR") & 2 != 0, "RSCIF");
    assert_eq!(
        log(&m),
        [I2cEv::Start, I2cEv::Addr(0xA0, true), I2cEv::Write(0x10, true), I2cEv::Restart, I2cEv::Addr(0xA1, true), I2cEv::Read(0x77, false), I2cEv::Stop]
    );
    // an empty RXB read sets RXRE and NACKIF
    w(&mut m, "I2C1ERR", 0);
    rd(&mut m, "I2C1RXB");
    assert_eq!(rd(&mut m, "I2C1STAT1") & 8, 8, "RXRE");
    assert!(rd(&mut m, "I2C1ERR") & 0x10 != 0);
}

#[test]
fn memory_client_write_then_pointer_selection_and_read() {
    let mut m = machine("[[i2c]]\naddress = 0x50\nmode = \"memory\"\n");
    ready(&mut m);
    w(&mut m, "I2C1CNTL", 2);
    w(&mut m, "I2C1TXB", 0xA0);
    until(&mut m, "address", |m| rd(m, "I2C1STAT1") & 0x20 != 0);
    w(&mut m, "I2C1TXB", 0x10);
    until(&mut m, "TXBE", |m| rd(m, "I2C1STAT1") & 0x20 != 0);
    w(&mut m, "I2C1TXB", 0x55);
    until(&mut m, "Stop", |m| rd(m, "I2C1PIR") & 4 != 0);
    ready(&mut m);
    w(&mut m, "I2C1CON0", 0xC4);
    w(&mut m, "I2C1CON1", 0x80);
    w(&mut m, "I2C1CNTL", 1);
    w(&mut m, "I2C1TXB", 0xA0);
    until(&mut m, "address", |m| rd(m, "I2C1STAT1") & 0x20 != 0);
    w(&mut m, "I2C1TXB", 0x10);
    until(&mut m, "MDR", |m| rd(m, "I2C1CON0") & 8 != 0);
    w(&mut m, "I2C1CNTL", 1);
    w(&mut m, "I2C1TXB", 0xA1);
    until(&mut m, "RXBF", |m| rd(m, "I2C1STAT1") & 1 != 0);
    assert_eq!(rd(&mut m, "I2C1RXB"), 0x55);
}

// ----- address buffers (ABD = 0): 36.3.8 p.612, 36.4.2 p.643, 36.4.2.7 p.652-656 -----

#[test]
fn abd_0_takes_the_address_from_adb1_and_starts_on_s() {
    let mut m = buffered("[[i2c]]\naddress = 0x50\n");
    ready(&mut m);
    w(&mut m, "I2C1ADB1", 0xA0);
    w(&mut m, "I2C1CNTL", 2);
    w(&mut m, "I2C1TXB", 0x10); // the first data byte: no Start yet
    run_for(&mut m, 200);
    assert_eq!(log(&m), [], "a write to TXB does not start anything");
    assert_eq!(rd(&mut m, "I2C1STAT1") & 0x20, 0, "the byte waits in TXB");
    w(&mut m, "I2C1CON0", 0xA4); // S
    assert_eq!(rd(&mut m, "I2C1CON0") & 0x20, 0x20, "S reads 1 until the Start is out");
    until(&mut m, "Start", |m| rd(m, "I2C1PIR") & 1 != 0);
    until(&mut m, "S cleared", |m| rd(m, "I2C1CON0") & 0x20 == 0);
    assert_eq!(rd(&mut m, "I2C1STAT1") & 0x20, 0, "the address does not go through TXB");
    until(&mut m, "TXBE", |m| rd(m, "I2C1STAT1") & 0x20 != 0);
    assert_eq!(rd(&mut m, "I2C1CNTL"), 1);
    w(&mut m, "I2C1TXB", 0x55);
    let (l, n) = stopped(&mut m);
    assert_eq!(l, [I2cEv::Start, I2cEv::Addr(0xA0, true), I2cEv::Write(0x10, true), I2cEv::Write(0x55, true), I2cEv::Stop]);
    assert_eq!(n, 0);
    assert!(rd(&mut m, "I2C1PIR") & 0x80 != 0, "CNTIF");
    assert_eq!(rd(&mut m, "I2C1ERR") & 0x70, 0);
}

#[test]
fn abd_0_start_waits_for_a_free_bus_and_for_data() {
    let mut m = buffered("[[i2c]]\naddress = 0x50\n");
    w(&mut m, "I2C1ADB1", 0xA0);
    w(&mut m, "I2C1CNTL", 1);
    w(&mut m, "I2C1CON0", 0x04);
    w(&mut m, "I2C1CON0", 0xA4); // EN and S together
    let t0 = m.cpu.cycles;
    until(&mut m, "Start", |m| !log(m).is_empty());
    assert!(m.cpu.cycles - t0 >= 16, "the bus free time comes first");
    // nothing in TXB at the 8th edge of the address: MDR, SCL held, until TXB is written
    until(&mut m, "MDR", |m| rd(m, "I2C1CON0") & 8 != 0);
    assert!(flag(&m, "I2C1TXIF"));
    run_for(&mut m, 300);
    assert_eq!(log(&m), [I2cEv::Start]);
    w(&mut m, "I2C1PIR", 0); // PCIF of the enable (errata)
    w(&mut m, "I2C1TXB", 0x42);
    assert_eq!(rd(&mut m, "I2C1CON0") & 8, 0);
    assert_eq!(stopped(&mut m).0, [I2cEv::Start, I2cEv::Addr(0xA0, true), I2cEv::Write(0x42, true), I2cEv::Stop]);
}

#[test]
fn abd_0_restart_comes_from_s_not_from_txb() {
    let mut m = buffered("[[i2c]]\naddress = 0x50\ndata = [0x77]\n");
    ready(&mut m);
    w(&mut m, "I2C1CON1", 0x80); // NACK the last byte
    w(&mut m, "I2C1ADB1", 0xA0);
    w(&mut m, "I2C1CNTL", 1);
    w(&mut m, "I2C1TXB", 0x10);
    w(&mut m, "I2C1CON0", 0xE4); // RSEN, S
    until(&mut m, "MDR", |m| rd(m, "I2C1CON0") & 8 != 0);
    assert_eq!(log(&m).len(), 3);
    w(&mut m, "I2C1ADB1", 0xA1);
    w(&mut m, "I2C1CNTL", 1);
    run_for(&mut m, 200);
    assert_eq!(log(&m).len(), 3, "SCL stays low until S is set");
    w(&mut m, "I2C1CON0", 0xA4); // S, RSEN off
    until(&mut m, "RXBF", |m| rd(m, "I2C1STAT1") & 1 != 0);
    assert_eq!(rd(&mut m, "I2C1RXB"), 0x77);
    let (l, _) = stopped(&mut m);
    assert_eq!(
        l,
        [I2cEv::Start, I2cEv::Addr(0xA0, true), I2cEv::Write(0x10, true), I2cEv::Restart, I2cEv::Addr(0xA1, true), I2cEv::Read(0x77, false), I2cEv::Stop]
    );
}

#[test]
fn abd_0_a_byte_loaded_at_the_pause_is_sent_after_the_restart() {
    let mut m = buffered("[[i2c]]\naddress = 0x50\n");
    ready(&mut m);
    w(&mut m, "I2C1ADB1", 0xA0);
    w(&mut m, "I2C1CNTL", 1);
    w(&mut m, "I2C1TXB", 0x10);
    w(&mut m, "I2C1CON0", 0xE4);
    until(&mut m, "MDR", |m| rd(m, "I2C1CON0") & 8 != 0);
    w(&mut m, "I2C1CNTL", 1);
    w(&mut m, "I2C1TXB", 0x20);
    run_for(&mut m, 200);
    assert_eq!(log(&m).len(), 3, "TXB does not issue the Restart with ABD = 0");
    w(&mut m, "I2C1CON0", 0xA4);
    assert_eq!(
        stopped(&mut m).0,
        [I2cEv::Start, I2cEv::Addr(0xA0, true), I2cEv::Write(0x10, true), I2cEv::Restart, I2cEv::Addr(0xA0, true), I2cEv::Write(0x20, true), I2cEv::Stop]
    );
}

#[test]
fn abd_0_a_refused_address_leaves_the_byte_in_txb() {
    let mut m = buffered("");
    ready(&mut m);
    w(&mut m, "I2C1ADB1", 0xB4);
    w(&mut m, "I2C1CNTL", 1);
    w(&mut m, "I2C1TXB", 0x10);
    w(&mut m, "I2C1CON0", 0xA4);
    let (l, n) = stopped(&mut m);
    assert_eq!(l, [I2cEv::Start, I2cEv::Addr(0xB4, false), I2cEv::Stop]);
    assert_eq!((n, rd(&mut m, "I2C1STAT1") & 0x20), (1, 0));
    // CLRBF empties it; it does not cancel a Start that is asked for by S
    w(&mut m, "I2C1PIR", 0);
    w(&mut m, "I2C1CNTL", 0);
    w(&mut m, "I2C1CON0", 0xA4);
    w(&mut m, "I2C1STAT1", 4);
    assert_eq!(rd(&mut m, "I2C1STAT1") & 0x20, 0x20);
    assert_eq!(stopped(&mut m).0.len(), 6);
}

#[test]
fn abd_1_ignores_writes_to_s() {
    let mut m = machine("[[i2c]]\naddress = 0x50\n");
    ready(&mut m);
    w(&mut m, "I2C1ADB1", 0xA0);
    w(&mut m, "I2C1CON0", 0xA4);
    assert_eq!(rd(&mut m, "I2C1CON0") & 0x20, 0);
    run_for(&mut m, 300);
    assert_eq!(log(&m), []);
    assert!(notes(&m).contains("ABD = 1"), "{}", notes(&m));
    // and at the pause for a Restart
    w(&mut m, "I2C1CNTL", 1);
    w(&mut m, "I2C1CON0", 0xC4);
    w(&mut m, "I2C1TXB", 0xA0);
    until(&mut m, "address", |m| rd(m, "I2C1STAT1") & 0x20 != 0);
    w(&mut m, "I2C1TXB", 0x10);
    until(&mut m, "MDR", |m| rd(m, "I2C1CON0") & 8 != 0);
    w(&mut m, "I2C1CON0", 0xE4);
    run_for(&mut m, 300);
    assert_eq!(log(&m), [I2cEv::Start, I2cEv::Addr(0xA0, true), I2cEv::Write(0x10, true)]);
}

#[test]
fn a_program_that_waits_for_txb_to_start_with_abd_0_is_told() {
    let mut m = buffered("[[i2c]]\naddress = 0x50\n");
    ready(&mut m);
    w(&mut m, "I2C1CNTL", 1);
    w(&mut m, "I2C1TXB", 0xA0);
    run_for(&mut m, 5000);
    assert!(notes(&m).contains("ABD = 0") && notes(&m).contains("I2C1ADB1"), "{}", notes(&m));
    // the normal order says nothing
    let mut m = buffered("[[i2c]]\naddress = 0x50\n");
    ready(&mut m);
    w(&mut m, "I2C1ADB1", 0xA0);
    w(&mut m, "I2C1CNTL", 1);
    w(&mut m, "I2C1TXB", 0x10);
    run_for(&mut m, 30);
    w(&mut m, "I2C1CON0", 0xA4);
    run_for(&mut m, 5000);
    assert_eq!(notes(&m), "");
}

// ----- the count: 36.3.12 p.616, 36.3.12.1 p.617, 36.5.11 p.684 -----

#[test]
fn acnt_loads_the_count_from_the_first_byte_sent() {
    let mut m = buffered("[[i2c]]\naddress = 0x50\n");
    ready(&mut m);
    w(&mut m, "I2C1CON2", 0x80); // ACNT, ABD = 0
    w(&mut m, "I2C1ADB1", 0xA0);
    w(&mut m, "I2C1TXB", 2);
    w(&mut m, "I2C1CON0", 0xA4);
    until(&mut m, "count byte in the shift register", |m| rd(m, "I2C1STAT1") & 0x20 != 0);
    assert_eq!(rd(&mut m, "I2C1CNTL"), 2);
    assert!(rd(&mut m, "I2C1PIR") & 0x80 != 0, "CNTIF: the count was 0 at the 9th edge of the address");
    w(&mut m, "I2C1PIR", 0);
    for b in [0x11, 0x22] {
        until(&mut m, "TXBE", |m| rd(m, "I2C1STAT1") & 0x20 != 0);
        w(&mut m, "I2C1TXB", b);
    }
    let (l, n) = stopped(&mut m);
    assert_eq!(
        l,
        [I2cEv::Start, I2cEv::Addr(0xA0, true), I2cEv::Write(2, true), I2cEv::Write(0x11, true), I2cEv::Write(0x22, true), I2cEv::Stop]
    );
    assert_eq!(n, 0);
    assert!(rd(&mut m, "I2C1PIR") & 0x80 != 0, "CNTIF at the end");
}

#[test]
fn acnt_with_a_count_loaded_before_does_not_set_cntif_and_works_with_abd_1() {
    let mut m = machine("[[i2c]]\naddress = 0x50\n");
    ready(&mut m);
    w(&mut m, "I2C1CON2", 0x90); // ACNT, ABD = 1
    w(&mut m, "I2C1CNTL", 9);
    w(&mut m, "I2C1TXB", 0xA0);
    until(&mut m, "address", |m| rd(m, "I2C1STAT1") & 0x20 != 0);
    assert_eq!(rd(&mut m, "I2C1CNTL"), 9, "the address is not the count");
    w(&mut m, "I2C1TXB", 1);
    until(&mut m, "count byte", |m| rd(m, "I2C1STAT1") & 0x20 != 0);
    assert_eq!((rd(&mut m, "I2C1CNTL"), rd(&mut m, "I2C1PIR") & 0x80), (1, 0));
    w(&mut m, "I2C1TXB", 0x33);
    assert_eq!(stopped(&mut m).0, [I2cEv::Start, I2cEv::Addr(0xA0, true), I2cEv::Write(1, true), I2cEv::Write(0x33, true), I2cEv::Stop]);
}

#[test]
fn acnt_loads_the_count_from_the_first_byte_received() {
    let mut m = buffered("[[i2c]]\naddress = 0x50\ndata = [2, 0xCA, 0xFE, 0x99]\n");
    ready(&mut m);
    w(&mut m, "I2C1CON2", 0x80);
    w(&mut m, "I2C1CON1", 0x80); // ACKCNT = 1, ACKDT = 0
    w(&mut m, "I2C1ADB1", 0xA1);
    w(&mut m, "I2C1CON0", 0xA4);
    let mut got = Vec::new();
    for left in [2, 1, 0] {
        until(&mut m, "RXBF", |m| rd(m, "I2C1STAT1") & 1 != 0);
        assert_eq!(rd(&mut m, "I2C1CNTL"), left);
        got.push(rd(&mut m, "I2C1RXB"));
    }
    assert_eq!(got, [2, 0xCA, 0xFE]);
    assert_eq!(
        stopped(&mut m).0,
        [I2cEv::Start, I2cEv::Addr(0xA1, true), I2cEv::Read(2, true), I2cEv::Read(0xCA, true), I2cEv::Read(0xFE, false), I2cEv::Stop]
    );
}

#[test]
fn acnt_with_nothing_to_send_and_no_count_ends_with_a_note() {
    let mut m = buffered("[[i2c]]\naddress = 0x50\n");
    ready(&mut m);
    w(&mut m, "I2C1CON2", 0x80);
    w(&mut m, "I2C1ADB1", 0xA0);
    w(&mut m, "I2C1CON0", 0xA4);
    assert_eq!(stopped(&mut m).0, [I2cEv::Start, I2cEv::Addr(0xA0, true), I2cEv::Stop]);
    assert!(notes(&m).contains("ACNT"), "{}", notes(&m));
}

#[test]
fn a_count_of_0_ends_the_transfer_after_the_address() {
    // read: nothing is clocked in; write: the byte in TXB is not sent
    for (adr, txb) in [(0xA1, None), (0xA0, Some(0x10))] {
        let mut m = buffered("[[i2c]]\naddress = 0x50\ndata = [1]\n");
        ready(&mut m);
        w(&mut m, "I2C1ADB1", adr);
        if let Some(b) = txb {
            w(&mut m, "I2C1TXB", b);
        }
        w(&mut m, "I2C1CON0", 0xA4);
        assert_eq!(stopped(&mut m).0, [I2cEv::Start, I2cEv::Addr(adr, true), I2cEv::Stop]);
        assert!(rd(&mut m, "I2C1PIR") & 0x80 != 0, "CNTIF");
    }
}

#[test]
fn a_count_written_after_the_8th_edge_of_the_address_waits_for_data() {
    let mut m = machine("[[i2c]]\naddress = 0x50\n");
    ready(&mut m);
    w(&mut m, "I2C1TXB", 0xA0);
    until(&mut m, "address", |m| rd(m, "I2C1STAT1") & 0x20 != 0);
    run_for(&mut m, 84); // between the 8th and the 9th edge
    w(&mut m, "I2C1CNTL", 1);
    until(&mut m, "MDR", |m| rd(m, "I2C1CON0") & 8 != 0);
    w(&mut m, "I2C1TXB", 0x42);
    assert_eq!(stopped(&mut m).0, [I2cEv::Start, I2cEv::Addr(0xA0, true), I2cEv::Write(0x42, true), I2cEv::Stop]);
}

#[test]
fn a_bus_time_out_in_host_mode_is_noted() {
    let mut m = machine("");
    assert_eq!(notes(&m), "");
    w(&mut m, "I2C1BTOC", 1);
    run_for(&mut m, 20);
    assert!(notes(&m).contains("I2CxBTOC"), "{}", notes(&m));
}

#[test]
fn a_start_asked_for_while_the_stop_goes_out_follows_it() {
    // CNTIF comes at the 9th edge of the last byte, one SCL period before the Stop is out
    let mut m = buffered("[[i2c]]\naddress = 0x50\n");
    ready(&mut m);
    w(&mut m, "I2C1ADB1", 0xA0);
    for first in [0x11, 0x22] {
        w(&mut m, "I2C1CNTL", 1);
        w(&mut m, "I2C1TXB", first);
        w(&mut m, "I2C1CON0", 0xA4);
        assert_eq!(rd(&mut m, "I2C1CON0") & 0x20, 0x20, "S is kept");
        until(&mut m, "CNTIF", |m| rd(m, "I2C1PIR") & 0x80 != 0);
        w(&mut m, "I2C1PIR", 0);
        assert_eq!(rd(&mut m, "I2C1STAT0") & 0x20, 0x20, "the Stop is not out yet");
    }
    let (l, _) = stopped(&mut m);
    let one = |b| [I2cEv::Start, I2cEv::Addr(0xA0, true), I2cEv::Write(b, true), I2cEv::Stop];
    assert_eq!(l, [one(0x11), one(0x22)].concat());
    let t: Vec<u64> = m.cpu.p.i2c_log.iter().map(|e| e.1).collect();
    assert!(t[4] - t[3] >= 8, "the bus is free between them: {t:?}");
    run_for(&mut m, 500);
    assert_eq!((log(&m).len(), notes(&m)), (8, String::new()), "one Start for one S");
}

#[test]
fn a_stop_ends_the_start_or_restart_that_was_going_out() {
    // P while the Start is under way: S goes with it, and nothing follows the Stop
    let mut m = buffered("[[i2c]]\naddress = 0x50\n");
    ready(&mut m);
    w(&mut m, "I2C1ADB1", 0xA0);
    w(&mut m, "I2C1CNTL", 1);
    w(&mut m, "I2C1TXB", 0x11);
    w(&mut m, "I2C1CON0", 0xA4);
    until(&mut m, "MMA", |m| rd(m, "I2C1STAT0") & 0x20 != 0);
    assert_eq!(rd(&mut m, "I2C1CON0") & 0x20, 0x20);
    w(&mut m, "I2C1CON1", 8);
    run_for(&mut m, 500);
    assert_eq!((log(&m), rd(&mut m, "I2C1CON0")), (vec![I2cEv::Start, I2cEv::Stop], 0x84));
}

#[test]
fn abd_1_a_byte_written_while_the_stop_goes_out_starts_a_transfer_or_is_lost() {
    // BAUD = 1: the first 2 clocks of the Stop are 4 cycles, MMA falls after 7 [A199]
    let sent = [I2cEv::Start, I2cEv::Addr(0xA0, true), I2cEv::Stop];
    for (gap, starts, note) in [(1, 2, "starts the next transfer"), (5, 1, "stays there and starts no transfer"), (8, 2, "")] {
        let mut m = machine("[[i2c]]\naddress = 0x50\n");
        ready(&mut m);
        w(&mut m, "I2C1CNTL", 0);
        w(&mut m, "I2C1TXB", 0xA0);
        until(&mut m, "CNTIF", |m| rd(m, "I2C1PIR") & 0x80 != 0);
        assert_eq!(notes(&m), "");
        run_for(&mut m, gap);
        w(&mut m, "I2C1TXB", 0xA0);
        run_for(&mut m, 500);
        assert_eq!(log(&m), sent.repeat(starts), "{gap} cycles");
        assert_eq!(rd(&mut m, "I2C1STAT1") & 0x20 == 0, starts == 1, "the byte is still in TXB");
        // after MMA fell the program may write: nothing to tell
        assert_eq!(notes(&m).contains("while a Stop was going out"), !note.is_empty(), "{}", notes(&m));
        assert!(notes(&m).contains(note), "{}", notes(&m));
    }
}

#[test]
fn s_in_the_middle_of_a_transfer_is_noted_and_not_kept() {
    let mut m = buffered("[[i2c]]\naddress = 0x50\n");
    ready(&mut m);
    w(&mut m, "I2C1ADB1", 0xA0);
    w(&mut m, "I2C1CNTL", 2);
    w(&mut m, "I2C1TXB", 0x10);
    w(&mut m, "I2C1CON0", 0xA4);
    until(&mut m, "TXBE", |m| rd(m, "I2C1STAT1") & 0x20 != 0);
    assert_eq!(notes(&m), "");
    w(&mut m, "I2C1CON0", 0xA4); // the first byte is on its way
    assert_eq!(rd(&mut m, "I2C1CON0") & 0x20, 0);
    assert!(notes(&m).contains("S = 1"), "{}", notes(&m));
    w(&mut m, "I2C1CON1", 8); // P
    let (l, _) = stopped(&mut m);
    run_for(&mut m, 500);
    assert_eq!((log(&m), l.last()), (l.clone(), Some(&I2cEv::Stop)), "nothing starts by itself");
}

/// A write of one byte to 50h, up to the pause for a Restart, with the count for the read written.
fn paused(stim: &str) -> Machine {
    paused_with(1, stim)
}

fn paused_with(baud: u8, stim: &str) -> Machine {
    let mut m = machine(stim);
    w(&mut m, "I2C1BAUD", baud);
    ready(&mut m);
    w(&mut m, "I2C1CON0", 0xC4); // RSEN
    w(&mut m, "I2C1CON1", 0x80);
    w(&mut m, "I2C1CNTL", 1);
    w(&mut m, "I2C1TXB", 0xA0);
    until(&mut m, "TXBE", |m| rd(m, "I2C1STAT1") & 0x20 != 0);
    w(&mut m, "I2C1TXB", 0x10);
    until(&mut m, "MDR", |m| rd(m, "I2C1CON0") & 8 != 0);
    assert_eq!(rd(&mut m, "I2C1PIR") & 4, 0, "no Stop so far");
    w(&mut m, "I2C1CNTL", 2);
    m
}

const MEMORY: &str = "[[i2c]]\naddress = 0x50\ndata = [0xCA, 0xFE]\n";

/// Measured on a PIC18F16Q41: the Restart sets RSCIF alone, and with RSEN = 0 after the address the Stop comes after the read. [A199]
#[test]
fn a_restart_sets_its_own_flag_only() {
    let mut m = paused(MEMORY);
    w(&mut m, "I2C1PIR", 0);
    w(&mut m, "I2C1TXB", 0xA1);
    w(&mut m, "I2C1CON0", 0x84); // RSEN = 0
    for b in [0xCA, 0xFE] {
        until(&mut m, "RXBF", |m| rd(m, "I2C1STAT1") & 1 != 0);
        assert_eq!(rd(&mut m, "I2C1PIR"), 2, "RSCIF");
        assert_eq!(rd(&mut m, "I2C1RXB"), b);
    }
    let (events, _) = stopped(&mut m);
    assert_eq!(events[3..], [I2cEv::Restart, I2cEv::Addr(0xA1, true), I2cEv::Read(0xCA, true), I2cEv::Read(0xFE, false), I2cEv::Stop]);
}

/// Measured on a PIC18F16Q41: RSEN = 0 at the pause ends the transfer with a Stop at the next edge of the I2C clock, whatever the count is,
/// unless the address was written by then. [A199]
#[test]
fn rsen_cleared_at_the_pause_stops_the_transfer() {
    for count in [0, 2] {
        let mut m = paused(MEMORY);
        w(&mut m, "I2C1PIR", 0);
        w(&mut m, "I2C1CNTL", count);
        w(&mut m, "I2C1CON0", 0x84);
        run_for(&mut m, 3); // one I2C clock is 2 cycles
        assert_eq!(rd(&mut m, "I2C1CON0") & 8, 0, "MDR");
        run_for(&mut m, 40);
        assert_eq!((rd(&mut m, "I2C1PIR"), rd(&mut m, "I2C1STAT0") & 0x20, rd(&mut m, "I2C1CNTL")), (4, 0, count), "PCIF alone, MMA, the count");
        assert_eq!(log(&m), [I2cEv::Start, I2cEv::Addr(0xA0, true), I2cEv::Write(0x10, true), I2cEv::Stop]);
        assert!(notes(&m).contains("RSEN was cleared at the pause for a Restart"), "{}", notes(&m));
    }
}

/// Measured on a PIC18F16Q41 with BAUD = 31 at 64 MHz, 16 transfers for each gap: what becomes of the address by the cycles between RSEN = 0
/// and its write. The Stop begins at the next edge of the I2C clock. Here that clock is 4 times faster: 8 cycles. [A199]
#[test]
fn an_address_after_rsen_restarts_starts_anew_or_is_lost() {
    // cycles, then of 4 transfers in different phases: Restarts, new Starts, addresses lost
    for (gap, want) in [(4, [2, 2, 0]), (10, [0, 4, 0]), (20, [0, 2, 2]), (26, [0, 0, 4]), (32, [0, 2, 2]), (40, [0, 4, 0]), (150, [0, 4, 0])] {
        let mut got = [0; 3];
        for phase in 0..4 {
            let mut m = paused_with(7, MEMORY);
            run_for(&mut m, 2 * phase);
            w(&mut m, "I2C1CON0", 0x84);
            run_for(&mut m, gap);
            w(&mut m, "I2C1TXB", 0xA1);
            for _ in 0..30 {
                run_for(&mut m, 50);
                if rd(&mut m, "I2C1STAT1") & 1 != 0 {
                    rd(&mut m, "I2C1RXB");
                }
            }
            let l = &log(&m)[3..];
            let read = [I2cEv::Addr(0xA1, true), I2cEv::Read(0xCA, true), I2cEv::Read(0xFE, false), I2cEv::Stop];
            match l {
                [I2cEv::Restart, rest @ ..] if *rest == read => got[0] += 1,
                [I2cEv::Stop, I2cEv::Start, rest @ ..] if *rest == read => got[1] += 1,
                [I2cEv::Stop] => {
                    got[2] += 1;
                    assert_eq!((rd(&mut m, "I2C1STAT0") & 0xA0, rd(&mut m, "I2C1STAT1")), (0x80, 0), "the bus is free and TXB still full");
                }
                _ => panic!("{gap} cycles, phase {phase}: {l:?}"),
            }
        }
        assert_eq!(got, want, "{gap} cycles");
    }
}

/// The Start that was asked for early in the Stop does not come in a client mode: MMA does not stay 1 for it.
#[test]
fn mma_falls_when_the_module_leaves_the_host_mode_during_the_stop() {
    let mut m = paused_with(7, MEMORY);
    w(&mut m, "I2C1CON0", 0x84);
    run_for(&mut m, 10);
    w(&mut m, "I2C1TXB", 0xA1);
    run_for(&mut m, 28); // MMA would have fallen 28 cycles into the Stop, which takes 40
    w(&mut m, "I2C1CON0", 0x80);
    run_for(&mut m, 1000);
    assert_eq!((&log(&m)[3..], rd(&mut m, "I2C1STAT0") & 0x20), (&[I2cEv::Stop][..], 0));
}

/// CLRBF takes the address back that waits for the end of the Stop, as it does on an idle bus.
#[test]
fn clrbf_during_the_stop_takes_the_next_start_back() {
    for gap in [10, 40] {
        let mut m = paused_with(7, MEMORY);
        w(&mut m, "I2C1CON0", 0x84);
        run_for(&mut m, gap);
        w(&mut m, "I2C1TXB", 0xA1);
        w(&mut m, "I2C1STAT1", 4);
        run_for(&mut m, 1500);
        assert_eq!((&log(&m)[3..], rd(&mut m, "I2C1CON0"), rd(&mut m, "I2C1STAT0") & 0xA0), (&[I2cEv::Stop][..], 0x84, 0x80), "{gap} cycles");
    }
}

/// Measured on a PIC18F16Q41 (three diagnostic builds): with the address taken early in the Stop, MMA reads 1 when PCIF comes. [A199]
#[test]
fn mma_stays_1_when_the_next_start_was_asked_for_early_in_the_stop() {
    for (gap, mma) in [(10, 0x20), (40, 0)] {
        let mut m = paused_with(7, MEMORY);
        w(&mut m, "I2C1PIR", 0);
        w(&mut m, "I2C1CON0", 0x84);
        run_for(&mut m, gap);
        w(&mut m, "I2C1TXB", 0xA1);
        until(&mut m, "PCIF", |m| rd(m, "I2C1PIR") & 4 != 0);
        assert_eq!((rd(&mut m, "I2C1STAT0") & 0xA0, rd(&mut m, "I2C1CNTL")), (mma, 2), "{gap} cycles: BFRE and MMA, the count");
    }
}

/// Measured on a PIC18F16Q41, and 36.5.4 p.674: D tells of the bytes the host sends and receives too.
#[test]
fn d_follows_the_bytes_of_the_host() {
    let mut m = paused(MEMORY);
    assert_eq!(rd(&mut m, "I2C1STAT0") & 8, 8, "after the byte written");
    w(&mut m, "I2C1TXB", 0xA1);
    w(&mut m, "I2C1CON0", 0x84);
    run_for(&mut m, 115); // the address is out 100 cycles after the Restart, the first byte in 90 later
    assert_eq!(rd(&mut m, "I2C1STAT0") & 8, 0, "after the address");
    until(&mut m, "RXBF", |m| rd(m, "I2C1STAT1") & 1 != 0);
    assert_eq!(rd(&mut m, "I2C1STAT0") & 8, 8, "after the byte read");
}

/// Address 50h with no data, 1000 cycles later: the bus log and the notes.
fn addressed(prepare: impl Fn(&mut Machine)) -> (Machine, Vec<I2cEv>, String) {
    let mut m = machine("[[i2c]]\naddress = 0x50\n");
    prepare(&mut m);
    ready(&mut m);
    w(&mut m, "I2C1TXB", 0xA0);
    run_for(&mut m, 1000);
    let (l, n) = (log(&m), notes(&m));
    (m, l, n)
}

#[test]
fn the_bus_is_reached_only_through_pins_with_both_selections() {
    let sent = |ack| vec![I2cEv::Start, I2cEv::Addr(0xA0, ack), I2cEv::Stop];
    let (_, l, n) = addressed(|_| ());
    assert_eq!((l, n.as_str()), (sent(true), ""));
    // SCL and SDA on other pins: both selections go along
    let (_, l, n) = addressed(|m| {
        w(m, "I2C1SCLPPS", 0x13); // RC3
        w(m, "RC0PPS", 0);
        w(m, "RC3PPS", 0x21);
        w(m, "ANSELC", 0xF4);
        w(m, "ODCONC", 0x0B);
        w(m, "TRISC", 0xF4);
    });
    assert_eq!((l, n.as_str()), (sent(true), ""));
    type Case = (&'static str, u8, &'static str);
    let cases: [Case; 4] = [
        ("RC0PPS", 0, "I2C1SCLPPS takes SCL from RC0, but RC0PPS is 0x00"),
        ("RC1PPS", 0x21, "I2C1SDAPPS takes SDA from RC1, but RC1PPS is 0x21"),
        ("I2C1SCLPPS", 0x14, "I2C1SCLPPS takes SCL from RC4, but RC4PPS is 0x00"),
        ("I2C1SDAPPS", 0x14, "I2C1SDAPPS takes SDA from RC4, but RC4PPS is 0x00"),
    ];
    for (reg, v, why) in cases {
        let (_, l, n) = addressed(|m| {
            w(m, "LATC", 0xFF); // open-drain pins without the module: released
            w(m, "ANSELC", 0);
            w(m, reg, v);
        });
        assert_eq!(l, sent(false), "{reg}");
        assert!(n.contains(why), "{reg}: {n}");
    }
}

#[test]
fn no_start_goes_out_while_a_line_reads_low() {
    // an analog pin reads 0
    let (mut m, l, n) = addressed(|m| w(m, "ANSELC", 0xFD));
    assert_eq!((l.len(), rd(&mut m, "I2C1STAT0") & 0xA0), (0, 0), "{l:?}");
    assert!(n.contains("SCL on RC0 is analog (ANSELC)"), "{n}");
    // digital now: the Start that waits goes out after the bus free time
    w(&mut m, "ANSELC", 0xFC);
    run_for(&mut m, 14);
    assert!(log(&m).is_empty());
    until(&mut m, "Stop", |m| log(m).last() == Some(&I2cEv::Stop));
    assert_eq!(log(&m), [I2cEv::Start, I2cEv::Addr(0xA0, true), I2cEv::Stop]);

    // a line held low from outside, until cycle 2000
    let mut m = machine("[[i2c]]\naddress = 0x50\n[[pin]]\nport = \"C\"\nbit = 1\nlevel = 0\n[[pin]]\nport = \"C\"\nbit = 1\nat = 2000\nlevel = 1\n");
    run_for(&mut m, 100);
    assert_eq!(rd(&mut m, "I2C1STAT0") & 0x80, 0, "BFRE");
    w(&mut m, "I2C1TXB", 0xA0);
    run_for(&mut m, 1800);
    assert!(log(&m).is_empty() && notes(&m).contains("SDA (RC1) is held low"), "{}", notes(&m));
    until(&mut m, "Start", |m| !log(m).is_empty());
    let at = m.cpu.p.i2c_log.iter().next().unwrap().1;
    assert!((2016..2020).contains(&at), "8 clocks of BAUD + 1 after the rise, not {at}");

    // the program itself holds SCL: the pin follows LATx
    let (_, l, n) = addressed(|m| {
        w(m, "LATC", 0);
        w(m, "RC0PPS", 0);
    });
    assert!(l.is_empty() && n.contains("SCL (RC0) is held low"), "{l:?} {n}");
    // with the module on the pin the latch does not matter
    let (_, l, _) = addressed(|m| w(m, "LATC", 0));
    assert_eq!(l.len(), 3);
}

#[test]
fn pins_not_set_up_as_the_data_sheet_asks_are_noted() {
    for (reg, v, why) in [("ODCONC", 1, "RC1 is not open-drain (ODCONC)"), ("TRISC", 0xFD, "RC0 is an input (TRISC)"), ("RC0I2C", 0x80, "RC0I2C: SLEW = 10 is reserved"), ("RC1I2C", 0x30, "RC1I2C: PU = 11 is reserved")] {
        let (_, l, n) = addressed(|m| w(m, reg, v));
        assert_eq!(l.len(), 3, "{reg}");
        assert!(n.contains(why), "{reg}: {n}");
    }
    // PU = 11 has a meaning with FME = 1
    let (_, _, n) = addressed(|m| {
        w(m, "I2C1CON2", 0x30);
        w(m, "RC1I2C", 0x30);
    });
    assert_eq!(n, "");
}

#[test]
fn the_pad_register_pulls_its_pin_up() {
    let mut m = machine("");
    assert_eq!(rd(&mut m, "PORTC") & 3, 0, "nothing pulls the pins up");
    w(&mut m, "RC0I2C", 0x21); // PU = 10, I2C thresholds
    run_for(&mut m, 5);
    assert_eq!(rd(&mut m, "PORTC") & 3, 1);
    w(&mut m, "RC1I2C", 0x41); // no pull-up
    run_for(&mut m, 5);
    assert_eq!(rd(&mut m, "PORTC") & 3, 1);
    assert!(m.cpu.m.unmodelled.is_empty(), "{:?}", m.cpu.m.unmodelled);
}

#[test]
fn a_program_that_waits_for_bfre_is_told_of_its_pins() {
    let mut m = machine("");
    w(&mut m, "ANSELC", 0xFF);
    run_for(&mut m, 500);
    assert_eq!(notes(&m), "", "the program may still set its pins up");
    run_for(&mut m, 1000);
    assert_eq!(rd(&mut m, "I2C1STAT0") & 0x80, 0, "BFRE");
    assert!(notes(&m).contains("SCL on RC0 is analog (ANSELC)"), "{}", notes(&m));
}

#[test]
fn the_bus_free_time_follows_bfret_and_baud_written_after_the_enable() {
    let mut m = machine("[[i2c]]\naddress = 0x50\n"); // BAUD = 1, BFRET = 00: 16 cycles
    w(&mut m, "I2C1CON2", 0x13); // BFRET = 11: 64 clocks
    w(&mut m, "I2C1TXB", 0xA0);
    run_for(&mut m, 120);
    assert_eq!((rd(&mut m, "I2C1STAT0") & 0x80, log(&m)), (0, vec![]));
    run_for(&mut m, 20);
    assert_eq!(log(&m), [I2cEv::Start]);
}

#[test]
fn an_oled_on_an_analog_pin_is_not_wired() {
    let mut m = machine("[[oled]]\nbus = \"i2c1\"\nscl = \"RC0\"\nsda = \"RC1\"\naddress = 0x3C\n");
    run_for(&mut m, 5);
    assert_eq!(m.cpu.p.board.oleds[0].status, "");
    w(&mut m, "ANSELC", 0xFE); // RC1
    run_for(&mut m, 5);
    assert!(m.cpu.p.board.oleds[0].status.contains("SDA on RC1 is analog (ANSELC)"), "{}", m.cpu.p.board.oleds[0].status);
    w(&mut m, "ANSELC", 0xFC);
    run_for(&mut m, 5);
    assert_eq!(m.cpu.p.board.oleds[0].status, "");
}

/// The module releases its pins, so a line held low from outside reads low in PORTx too, also on an output that is not open-drain.
#[test]
fn portx_shows_an_i2c_pin_that_is_held_low() {
    let mut m = machine("[[pin]]\nport = \"C\"\nbit = 1\nlevel = 0\n[[pin]]\nport = \"C\"\nbit = 0\nlevel = 1\n");
    for odcon in [3, 0] {
        w(&mut m, "ODCONC", odcon);
        run_for(&mut m, 5);
        assert_eq!(rd(&mut m, "PORTC") & 3, 1, "ODCONC = {odcon}");
    }
}
