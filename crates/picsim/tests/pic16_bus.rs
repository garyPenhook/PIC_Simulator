//! Devices of the stimulus file on the MSSP of a PIC16 part (`[[spi]]`, `[[i2c]]`; DS40002343F ch.31, the module of the
//! PIC18F27Q10, `tests/mssp.rs`), and the log of the pins its peripherals drive (`Pic16::pin_log`).

use devdesc::Device;
use picsim::machine16::Machine16;
use picsim::periph::I2cEv;
use std::path::Path;

const PARTS: [&str; 2] = ["16F17146", "16F18346"];

fn machine(part: &str, stim: &str) -> Result<Machine16, String> {
    let dev = Device::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../devices/{part}.toml"))).unwrap();
    let mut m = Machine16::new(dev)?;
    m.load_hex(":00000001FF\n")?; // erased: every word is ADDLW FFh
    m.load_stimulus(stim)?;
    Ok(m)
}
fn addr(m: &Machine16, n: &str) -> u32 {
    m.dev.find_sfr(n).unwrap_or_else(|| panic!("no {n}")).addr
}
fn w(m: &mut Machine16, n: &str, v: u8) {
    let a = addr(m, n);
    m.cpu.write(a, v);
}
fn rd(m: &mut Machine16, n: &str) -> u8 {
    let a = addr(m, n);
    m.cpu.read(a)
}
fn run_for(m: &mut Machine16, n: u64) {
    let end = m.cpu.cycles + n;
    while m.cpu.cycles < end {
        m.cpu.pc = 0x100;
        m.cpu.step();
    }
}

#[test]
fn an_spi_device_answers_the_host() {
    for part in PARTS {
        let mut m = machine(part, "[[spi]]\ndata = [0xA5, 0x3C]\nfill = 0x7E\n").unwrap();
        w(&mut m, "SSP1CON1", 0x20); // SSPEN, SSPM = 0000: Fosc/4, a byte in 8 cycles
        for (send, want) in [(0x9F, 0xA5), (0x00, 0x3C), (0x11, 0x7E)] {
            w(&mut m, "SSP1BUF", send);
            run_for(&mut m, 9);
            assert_eq!(rd(&mut m, "SSP1STAT") & 1, 1, "{part}: BF");
            assert_eq!(rd(&mut m, "SSP1BUF"), want, "{part}: the answer to {send:02X}");
        }
        let sent: Vec<_> = m.cpu.spi_log.iter().map(|t| (t.0, t.2)).collect();
        assert_eq!(sent, [(1, 0x9F), (1, 0x00), (1, 0x11)], "{part}");
        // a Reset gives the device its list back
        m.reset().unwrap();
        w(&mut m, "SSP1CON1", 0x20);
        w(&mut m, "SSP1BUF", 0);
        run_for(&mut m, 9);
        assert_eq!(rd(&mut m, "SSP1BUF"), 0xA5, "{part}: after the reset");
    }
}

/// SSPxADD = 9: a bit is 10 cycles.
fn i2c(part: &str, stim: &str) -> Machine16 {
    let mut m = machine(part, stim).unwrap();
    w(&mut m, "SSP1ADD", 9);
    w(&mut m, "SSP1CON1", 0x28); // SSPEN, SSPM = 1000
    m
}
fn con2(m: &mut Machine16, v: u8) {
    w(m, "SSP1CON2", v);
    run_for(m, 120);
    assert_eq!(rd(m, "SSP1CON2") & 0x1F, 0, "the operation has ended");
}
fn send(m: &mut Machine16, v: u8) -> bool {
    w(m, "SSP1BUF", v);
    run_for(m, 120);
    rd(m, "SSP1CON2") & 0x40 == 0 // ACKSTAT = 0: acknowledged
}
fn receive(m: &mut Machine16, last: bool) -> u8 {
    con2(m, 0x08); // RCEN
    let v = rd(m, "SSP1BUF");
    con2(m, if last { 0x30 } else { 0x10 }); // ACKEN with ACKDT
    v
}

#[test]
fn i2c_devices_answer_at_their_addresses() {
    for part in PARTS {
        let mut m = i2c(part, "[[i2c]]\naddress = 0x50\ndata = [0xCA, 0xFE]\n[[i2c]]\naddress = 0x51\ndata = [0x12]\n");
        con2(&mut m, 1);
        assert!(send(&mut m, 0xA1), "{part}: 50h, read");
        assert_eq!([receive(&mut m, false), receive(&mut m, true)], [0xCA, 0xFE], "{part}");
        con2(&mut m, 2); // repeated Start
        assert!(send(&mut m, 0xA3), "{part}: 51h, read");
        assert_eq!(receive(&mut m, true), 0x12, "{part}");
        con2(&mut m, 4);
        con2(&mut m, 1);
        assert!(!send(&mut m, 0xA4), "{part}: nobody at 52h");
        con2(&mut m, 4);
        use I2cEv::*;
        let log: Vec<_> = m.cpu.i2c_log.iter().map(|t| t.2).collect();
        let want = [Start, Addr(0xA1, true), Read(0xCA, true), Read(0xFE, false), Restart, Addr(0xA3, true), Read(0x12, false), Stop, Start, Addr(0xA4, false), Stop];
        assert_eq!(log, want, "{part}");
    }
}

#[test]
fn an_i2c_memory_keeps_what_is_written_until_a_reset() {
    for part in PARTS {
        let mut m = i2c(part, "[[i2c]]\naddress = 0x50\nmode = \"memory\"\ndata = [0x12, 0x34]\n");
        let read1 = |m: &mut Machine16| {
            con2(m, 1);
            assert!(send(m, 0xA0) && send(m, 1), "{part}: register 1");
            con2(m, 2);
            assert!(send(m, 0xA1));
            let v = receive(m, true);
            con2(m, 4);
            v
        };
        assert_eq!(read1(&mut m), 0x34, "{part}");
        con2(&mut m, 1);
        assert!(send(&mut m, 0xA0) && send(&mut m, 1) && send(&mut m, 0x99), "{part}");
        con2(&mut m, 4);
        assert_eq!(read1(&mut m), 0x99, "{part}");
        m.reset().unwrap();
        w(&mut m, "SSP1ADD", 9);
        w(&mut m, "SSP1CON1", 0x28);
        assert_eq!(read1(&mut m), 0x34, "{part}: after the reset");
    }
}

#[test]
fn a_device_and_an_oled_share_the_bus() {
    let stim = "[[i2c]]\naddress = 0x50\ndata = [0x77]\n[[oled]]\nbus = \"i2c1\"\nscl = \"RC3\"\nsda = \"RC4\"\n";
    let mut m = i2c("16F17146", stim);
    con2(&mut m, 1);
    assert!(send(&mut m, 0xA1), "the device of the stimulus file is still there");
    assert_eq!(receive(&mut m, true), 0x77);
    con2(&mut m, 4);
}

#[test]
fn a_device_on_an_mssp_the_part_lacks_is_an_error() {
    for part in PARTS {
        for s in ["[[spi]]\nport = 3\n", "[[i2c]]\nport = 3\naddress = 0x50\n"] {
            let e = machine(part, s).err().unwrap();
            assert!(e.contains("no MSSP3"), "{part}: {e}");
        }
        let e = machine(part, "[[mclr]]\nat = 5\nlevel = 0\n").err().unwrap();
        assert!(e.contains("[[mclr]]"), "{part}: {e}");
    }
}

/// The levels the pin log gives pin `pin` of port `port`, with their cycles.
fn pin(m: &Machine16, port: u8, pin: u8) -> Vec<(u64, bool)> {
    m.cpu.pin_log.iter().filter(|e| (e.1, e.2) == (port, pin)).map(|e| (e.0 / 4, e.3)).collect()
}

#[test]
fn the_pin_log_has_the_character_on_the_tx_pin() {
    let mut m = machine("16F17146", "").unwrap();
    w(&mut m, "TRISC", 0xEF);
    w(&mut m, "RC4PPS", 0x13); // TX1 (DS40002343F Table 18-2 p.202)
    w(&mut m, "BAUD1CON", 0x08); // BRG16
    w(&mut m, "SP1BRGL", 4);
    w(&mut m, "TX1STA", 0x24); // TXEN, BRGH: Fosc / (4 (n + 1)): 5 cycles a bit
    w(&mut m, "RC1STA", 0x80); // SPEN: the pin goes to idle high
    run_for(&mut m, 20);
    assert_eq!(pin(&m, b'C', 4).iter().map(|e| e.1).collect::<Vec<_>>(), [true], "idle");
    w(&mut m, "TX1REG", 0x35);
    run_for(&mut m, 80);
    let e = pin(&m, b'C', 4)[1..].to_vec();
    // Start 0, then 35h from bit 0: 1 0 1 0 1 1 0 0, Stop 1
    let t0 = e[0].0;
    let got: Vec<_> = e.iter().map(|x| ((x.0 - t0) / 5, x.1)).collect();
    assert_eq!(got, [(0, false), (1, true), (2, false), (3, true), (4, false), (5, true), (7, false), (9, true)]);
    assert!(e.iter().all(|x| (x.0 - t0) % 5 == 0), "{e:?}");
    assert!(m.cpu.pin_log.iter().zip(m.cpu.pin_log.iter().skip(1)).all(|(a, b)| a.0 <= b.0), "in order of time");
}

#[test]
fn the_pin_log_leaves_out_what_the_program_writes_itself() {
    for part in PARTS {
        let mut m = machine(part, "").unwrap();
        w(&mut m, "TRISC", 0xFE);
        for v in [1, 0, 1] {
            w(&mut m, "LATC", v);
            run_for(&mut m, 4);
        }
        assert!(m.cpu.pin_log.is_empty(), "{part}: LATC is not a peripheral");
    }
}

#[test]
fn the_pin_log_has_the_level_a_reset_leaves_on_a_peripheral_s_pin() {
    let mut m = machine("16F17146", "").unwrap();
    // MOVLB and so on are written by hand: RESET at 100h, where run_for keeps the PC
    let tx_on = |m: &mut Machine16| {
        w(m, "TRISC", 0xEF);
        w(m, "RC4PPS", 0x13);
        w(m, "TX1STA", 0x24);
        w(m, "RC1STA", 0x80);
        run_for(m, 10);
    };
    for n in 1..=3 {
        tx_on(&mut m);
        m.cpu.prog[0x200..0x202].copy_from_slice(&[0x01, 0x00]); // RESET
        run_for(&mut m, 1);
        m.cpu.prog[0x200..0x202].copy_from_slice(&[0xFF, 0x3F]);
        run_for(&mut m, 5);
        let levels: Vec<_> = pin(&m, b'C', 4).iter().map(|e| e.1).collect();
        assert_eq!(levels, [true, false].repeat(n), "high while the transmitter has the pin, low when it is an input again");
    }
}
