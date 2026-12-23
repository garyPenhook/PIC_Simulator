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
    w(&mut m, "I2C1BAUD", 1);
    w(&mut m, "I2C1CON0", 0x84); // EN, MODE = 100
    m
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
    until(m, "Stop", |m| rd(m, "I2C1PIR") & 4 != 0);
    (log(m), rd(m, "I2C1CNTL"))
}

fn notes(m: &Machine) -> String {
    m.cpu.notes.iter().chain(&m.cpu.p.notes).filter(|n| n.starts_with("I2C")).cloned().collect::<Vec<_>>().join("; ")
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
    until(&mut m, "MDR or Stop", |m| rd(m, "I2C1PIR") & 4 != 0 || rd(m, "I2C1CON0") & 8 != 0);
    if rd(&mut m, "I2C1CON0") & 8 != 0 {
        w(&mut m, "I2C1CON1", 8); // P
        run_for(&mut m, 12);
    }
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
fn abd_1_a_byte_written_while_the_stop_goes_out_starts_nothing_and_is_noted() {
    let mut m = machine("[[i2c]]\naddress = 0x50\n");
    ready(&mut m);
    w(&mut m, "I2C1CNTL", 0);
    w(&mut m, "I2C1TXB", 0xA0);
    until(&mut m, "CNTIF", |m| rd(m, "I2C1PIR") & 0x80 != 0);
    assert_eq!(notes(&m), "");
    w(&mut m, "I2C1TXB", 0xA0);
    run_for(&mut m, 500);
    assert_eq!(log(&m), [I2cEv::Start, I2cEv::Addr(0xA0, true), I2cEv::Stop]);
    assert_eq!(rd(&mut m, "I2C1STAT1") & 0x20, 0, "the byte is still in TXB");
    assert!(notes(&m).contains("while a Stop was going out"), "{}", notes(&m));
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
