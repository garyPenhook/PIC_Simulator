//! SPI client modes of the MSSP, SSPM = 0100 / 0101 (DS40002043F 28.2.2-28.2.5 p.446-450, Figures 28-6 to 28-8; DS40001412H 15.2.4-15.2.6 p.211-214;
//! DS40002343F 31.2.2-31.2.5) against an `[[spi_host]]` script, on both cores.

use devdesc::Device;
use picsim::Machine;
use picsim::machine16::Machine16;
use std::path::Path;

const PARTS: [&str; 4] = ["18F27Q10", "18F25K22", "16F17146", "16F18346"];
const BF: u8 = 1;
const CKE: u8 = 0x40;
const SSPOV: u8 = 0x40;
const WCOL: u8 = 0x80;
const BOEN: u8 = 0x10;

enum M {
    P18(Box<Machine>),
    P16(Box<Machine16>),
}

macro_rules! each {
    ($s:expr, $m:ident => $e:expr) => {
        match $s {
            M::P18($m) => $e,
            M::P16($m) => $e,
        }
    };
}

impl M {
    /// `code` = program words from address 0, then the part idles in place.
    fn with(part: &str, stim: &str, code: &[u16]) -> Result<M, String> {
        let dev = Device::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../devices/{part}.toml"))).unwrap();
        let mut hex = String::new();
        for (i, w) in code.iter().enumerate() {
            let a = 2 * i as u16;
            let b = [2, (a >> 8) as u8, a as u8, 0, *w as u8, (w >> 8) as u8];
            let sum = b.iter().fold(0u8, |s, x| s.wrapping_add(*x)).wrapping_neg();
            hex += &format!(":{}{sum:02X}\n", b.iter().map(|x| format!("{x:02X}")).collect::<String>());
        }
        hex += ":00000001FF\n";
        if part.starts_with("16") {
            let mut m = Machine16::new(dev)?;
            m.load_hex(&hex)?;
            m.load_stimulus(stim)?;
            Ok(M::P16(Box::new(m)))
        } else {
            let mut m = Machine::new(dev)?;
            m.load_hex(&hex)?;
            m.load_stimulus(stim)?;
            Ok(M::P18(Box::new(m)))
        }
    }
    fn w(&mut self, n: &str, v: u8) {
        each!(self, m => { let a = m.dev.find_sfr(n).unwrap_or_else(|| panic!("no {n}")).addr; m.cpu.write(a, v) });
    }
    fn rd(&mut self, n: &str) -> u8 {
        each!(self, m => { let a = m.dev.find_sfr(n).unwrap_or_else(|| panic!("no {n}")).addr; m.cpu.read(a) })
    }
    fn cycles(&self) -> u64 {
        each!(self, m => m.cpu.cycles)
    }
    /// Steps over the same erased words again and again.
    fn to(&mut self, cycle: u64) {
        assert!(self.cycles() <= cycle, "already at {}", self.cycles());
        while self.cycles() < cycle {
            each!(self, m => { m.cpu.pc = 0x100; m.cpu.step(); });
        }
    }
    fn flag_at(&self, name: &str) -> (usize, u8) {
        let dev = each!(self, m => &m.dev);
        for s in dev.sfr.iter().filter(|s| s.name.starts_with("PIR") || s.name.starts_with("PIE")) {
            if let Some(f) = s.fields.iter().chain(s.legacy.iter()).find(|f| f.name == name) {
                return (s.addr as usize, 1 << f.pos);
            }
        }
        panic!("no {name}")
    }
    fn sspif(&mut self) -> bool {
        let (a, bit) = self.flag_at("SSP1IF");
        each!(self, m => m.cpu.read(a as u32)) & bit != 0
    }
    fn clear_sspif(&mut self) {
        let (a, bit) = self.flag_at("SSP1IF");
        each!(self, m => { let v = m.cpu.read(a as u32); m.cpu.write(a as u32, v & !bit) });
    }
    /// What the module sent, byte by byte.
    fn sent(&self) -> Vec<u8> {
        match self {
            M::P18(m) => m.cpu.p.spi_tx.iter().map(|t| t.2).collect(),
            M::P16(m) => m.cpu.spi_log.iter().map(|t| t.2).collect(),
        }
    }
    fn notes(&self) -> String {
        match self {
            M::P18(m) => m.cpu.notes.iter().chain(m.cpu.p.notes.iter()).cloned().collect::<Vec<_>>().join("\n"),
            M::P16(m) => m.cpu.notes.iter().cloned().collect::<Vec<_>>().join("\n"),
        }
    }
}

/// The script starts at cycle 100. `select` and `release` take 10 cycles, the edge in the middle... of a clock period of 10: the first
/// clock edge of a byte 5 cycles after its start, the last at 80.
fn client(part: &str, ops: &str, stat: u8, mode: u8) -> M {
    let mut m = M::with(part, &format!("[[spi_host]]\nat = 100\nperiod = 10\nops = [{ops}]\n"), &[]).unwrap();
    m.w("SSP1STAT", stat);
    m.w("SSP1CON1", 0x20 | mode);
    m
}
/// Start of the first byte after a `select` at 100: SS falls at 100.
const B: u64 = 105;

#[test]
fn a_byte_each_way() {
    for part in PARTS {
        for stat in [0, CKE] {
            let mut m = client(part, r#""select", "x 0x3C", "release", "wait 50", "select", "x 0x81", "release""#, stat, 4);
            m.w("SSP1BUF", 0xA5);
            m.to(B + 79);
            assert!(!m.sspif(), "{part}");
            assert_eq!(m.rd("SSP1STAT") & BF, 0, "{part}");
            m.to(B + 80);
            assert!(m.sspif(), "{part} CKE {stat:02X}: SSPxIF at the last clock edge");
            assert_eq!(m.rd("SSP1STAT") & BF, BF);
            assert_eq!(m.rd("SSP1BUF"), 0x3C);
            assert_eq!(m.rd("SSP1STAT") & BF, 0, "a read clears BF");
            m.clear_sspif();
            m.to(B + 95); // SS is high again
            m.w("SSP1BUF", 0x5A);
            m.to(500);
            assert!(m.sspif());
            assert_eq!(m.rd("SSP1BUF"), 0x81);
            assert_eq!(m.sent(), [0xA5, 0x5A], "{part}");
            assert_eq!(m.rd("SSP1CON1"), 0x24, "{part}: no WCOL, no SSPOV");
        }
    }
}

#[test]
fn an_unread_byte_overflows() {
    for part in PARTS {
        for boen in [0, BOEN] {
            let mut m = client(part, r#""select", "x 1", "x 2", "release""#, 0, 4);
            m.w("SSP1CON3", boen);
            m.to(B + 85);
            m.clear_sspif();
            assert_eq!(m.rd("SSP1CON1") & SSPOV, 0);
            m.to(300);
            assert_eq!(m.rd("SSP1CON1") & SSPOV, SSPOV, "{part}: SSPOV whatever BOEN (SSPxCON3 note)");
            assert!(m.sspif());
            assert_eq!(m.rd("SSP1BUF"), if boen == 0 { 1 } else { 2 }, "{part}");
        }
    }
}

#[test]
fn without_a_new_byte_the_module_sends_back_what_it_received() {
    for part in PARTS {
        // the daisy chain of 28.2.3
        let mut m = client(part, r#""select", "x 0x12", "x 0x34", "x 0x56", "release""#, 0, 4);
        m.w("SSP1CON3", BOEN);
        m.w("SSP1BUF", 0xEE);
        m.to(500);
        assert_eq!(m.sent(), [0xEE, 0x12, 0x34], "{part}");
        assert_eq!(m.rd("SSP1BUF"), 0x56);
    }
}

#[test]
fn write_collisions() {
    for part in PARTS {
        // CKE = 0: a write is good until the first clock edge
        let mut m = client(part, r#""select", "x 1", "release""#, 0, 4);
        m.w("SSP1BUF", 0x11);
        m.to(B + 3);
        m.w("SSP1BUF", 0x22);
        assert_eq!(m.rd("SSP1CON1") & WCOL, 0, "{part}");
        m.to(B + 6);
        m.w("SSP1BUF", 0x33);
        assert_eq!(m.rd("SSP1CON1") & WCOL, WCOL, "{part}");
        m.w("SSP1CON1", 0x24);
        assert_eq!(m.rd("SSP1CON1") & WCOL, 0);
        m.to(B + 81);
        m.w("SSP1BUF", 0x44);
        assert_eq!(m.rd("SSP1CON1") & WCOL, 0, "{part}: the byte is through");
        m.to(300);
        assert_eq!(m.sent(), [0x22], "{part}");

        // CKE = 1: bit 7 is on SDO from the falling edge of SS on
        let mut m = client(part, r#""select", "x 1", "x 2", "release""#, CKE, 4);
        m.w("SSP1BUF", 0x11);
        m.to(102);
        m.w("SSP1BUF", 0x22);
        assert_eq!(m.rd("SSP1CON1") & WCOL, WCOL, "{part}");
        m.w("SSP1CON1", 0x24);
        m.to(B + 81);
        m.rd("SSP1BUF");
        m.w("SSP1BUF", 0x55);
        assert_eq!(m.rd("SSP1CON1") & WCOL, 0, "{part}");
        m.to(400);
        assert_eq!(m.sent(), [0x11, 0x55], "{part}");
    }
}

#[test]
fn ss_high_resets_the_bit_counter_and_reloads_the_shift_register() {
    for part in PARTS {
        // Figure 28-6: two bits, SS up and down, then the whole byte
        let ops = r#""select", "x 0xC0 2", "release", "select", "x 0x77", "release""#;
        let mut m = client(part, ops, 0, 4);
        m.w("SSP1BUF", 0x9A);
        m.to(400);
        assert_eq!(m.sent(), [0x9A], "{part}");
        assert_eq!(m.rd("SSP1BUF"), 0x77);
        // without SS control the module stays two bits off (28.2.4)
        let mut m = client(part, ops, 0, 5);
        m.w("SSP1BUF", 0x9A);
        m.to(400);
        assert_eq!(m.rd("SSP1BUF"), 0b11_011101, "{part}");
    }
}

#[test]
fn a_module_that_is_not_selected_ignores_the_clock() {
    for part in PARTS {
        let mut m = client(part, r#""x 0x55", "select", "x 0x66", "release", "x 0x77""#, 0, 4);
        m.w("SSP1BUF", 0x10);
        m.to(500);
        assert_eq!(m.sent(), [0x10], "{part}");
        assert_eq!(m.rd("SSP1BUF"), 0x66);
        assert_eq!(m.rd("SSP1CON1") & SSPOV, 0);
        let mut m = client(part, r#""x 0x55""#, 0, 5);
        m.to(300);
        assert_eq!(m.rd("SSP1BUF"), 0x55, "{part}: SSPM = 0101 does not look at SS");
    }
}

#[test]
fn sspen_clear_drops_the_byte_and_the_script_waits() {
    for part in PARTS {
        let mut m = client(part, r#""x 0x55", "x 0x66""#, 0, 5);
        m.to(140);
        m.w("SSP1CON1", 0x05);
        m.to(400);
        assert_eq!((m.rd("SSP1STAT") & BF, m.sspif()), (0, false), "{part}");
        m.w("SSP1CON1", 0x25);
        m.to(600);
        assert_eq!(m.rd("SSP1BUF"), 0x66, "{part}: eight fresh bits");
    }
}

#[test]
fn a_byte_received_in_sleep_wakes_the_part() {
    for part in PARTS {
        // SLEEP, then NOPs
        let (sleep, nop) = if part.starts_with("16") { (0x0063, 0) } else { (0x0003, 0) };
        let mut m = M::with(part, "[[spi_host]]\nat = 5000\nperiod = 10\nops = [\"select\", \"x 0x42\", \"release\"]\n", &[sleep, nop, nop, nop, nop, nop]).unwrap();
        let (a, bit) = m.flag_at("SSP1IE");
        each!(&mut m, m => { let v = m.cpu.read(a as u32); m.cpu.write(a as u32, v | bit) });
        if part.starts_with("16") || part == "18F25K22" { m.w("INTCON", 0x40); } // PEIE, GIE = 0: wake without a vector
        if part == "18F27Q10" { m.w("INTCON", 0x40); }
        m.w("SSP1BUF", 0x99);
        m.w("SSP1CON1", 0x24);
        let mut n = 0;
        while each!(&m, m => m.cpu.pc) <= 2 && n < 100_000 {
            each!(&mut m, m => { m.cpu.step(); });
            n += 1;
        }
        let c = m.cycles();
        assert!((5085..5110).contains(&c), "{part}: woke at {c}");
        assert_eq!(m.rd("SSP1BUF"), 0x42, "{part}");
        assert_eq!(m.sent(), [0x99]);
    }
}

#[test]
fn sdo_is_on_its_pin_and_floats_while_ss_is_high() {
    // the K22 has SDO1 on RC5; the pull-up makes the floating pin read 1
    let stim = "[[spi_host]]\nat = 100\nperiod = 10\nops = [\"select\", \"x 0\", \"release\"]\n[[pin]]\nport = \"C\"\nbit = 5\nlevel = 1\n";
    let mut m = M::with("18F25K22", stim, &[]).unwrap();
    m.w("ANSELC", 0);
    m.w("TRISC", 0xDF);
    m.w("SSP1CON1", 0x24);
    m.w("SSP1BUF", 0b0101_0000);
    m.to(95);
    assert_eq!(m.rd("PORTC") & 0x20, 0x20, "floating");
    let mut bits = 0u8;
    for n in 0..8 {
        m.to(B + 10 * n + 8);
        bits = bits << 1 | m.rd("PORTC") >> 5 & 1;
    }
    assert_eq!(bits, 0b0101_0000);
    m.to(B + 95);
    assert_eq!(m.rd("PORTC") & 0x20, 0x20, "floating again");
}

#[test]
fn notes_and_errors() {
    for part in PARTS {
        let note = |stim: &str, stat: u8, mode: u8| {
            let mut m = M::with(part, stim, &[]).unwrap();
            m.w("SSP1STAT", stat);
            m.w("SSP1CON1", 0x20 | mode);
            m.to(50);
            m.rd("SSP1STAT");
            m.notes()
        };
        let host = "[[spi_host]]\nops = [\"x 1\"]\n";
        assert!(note("", 0, 4).contains("[[spi_host]]"), "{part}");
        assert!(!note(host, 0, 5).contains("MSSP1"), "{part}");
        assert!(note(host, CKE, 5).contains("CKE"), "{part}");
        assert!(note(host, 0x80, 4).contains("SMP"), "{part}");
        assert!(note("", 0, 11).contains("not modelled"), "{part}");
        for bad in ["ops = [\"y\"]", "ops = [\"x 256\"]", "ops = [\"x 1 9\"]", "ops = [\"x 1 0\"]", "period = 3\nops = []", "ops = [\"wait\"]", "", "port = 9\nops = []", "ops = []\nspeed = 1"] {
            assert!(M::with(part, &format!("[[spi_host]]\n{bad}\n"), &[]).is_err(), "{part}: {bad}");
        }
    }
    // the SPI module of the Q41 is another one
    assert!(M::with("18F06Q41", "[[spi_host]]\nops = [\"x 1\"]\n", &[]).is_err());
}

/// With no interrupt enabled the part sleeps on to the watchdog in one step; what SDO did meanwhile is in the pin log all the same.
#[test]
fn sdo_changes_in_a_sleep_that_only_the_watchdog_ends() {
    let mut m = M::with("18F25K22", "[[spi_host]]\nat = 5000\nperiod = 10\nops = [\"select\", \"x 0x42\", \"release\"]\n", &[0x0003, 0, 0]).unwrap();
    m.w("TRISC", 0xDF);
    m.w("SSP1CON1", 0x24);
    m.w("SSP1BUF", 0x55);
    let M::P18(m) = &mut m else { unreachable!() };
    while m.cpu.pc <= 2 && m.cpu.cycles < 1 << 40 {
        m.cpu.step();
    }
    assert!(m.cpu.cycles > 10_000, "woke at {}", m.cpu.cycles);
    let edges: Vec<(u64, bool)> = m.cpu.p.pin_log.iter().filter(|e| e.0 > 4 * 5000 && (e.1, e.2) == (b'C', 5)).map(|e| (e.0, e.3)).collect();
    // 55h, bit 7 first: a change at the first edge of each of the bits 6 to 0; the first bit starts at 5005
    let want: Vec<(u64, bool)> = (1..8).map(|n| (4 * (5010 + 10 * n) + 1, n % 2 == 1)).collect();
    assert_eq!(edges, want);
}

#[test]
fn one_script_a_port() {
    let two = |s: &str, p: u8| format!("[[{s}]]\nport = 1\nops = []\n[[{s}]]\nport = {p}\nops = []\n");
    for part in ["18F25K22", "16F17146"] {
        for s in ["spi_host", "i2c_host"] {
            assert!(M::with(part, &two(s, 1), &[]).err().is_some_and(|e| e.contains("port 1")), "{part} {s}");
            assert!(M::with(part, &two(s, 2), &[]).is_ok(), "{part} {s}");
        }
    }
}
