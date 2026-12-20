//! Flash write protection of the PIC16F153xx (DS40001897C 4.2 p.29-30, Register 5-4 p.80, Table 5-1 p.81, 13.3.3 p.167,
//! 13.3.8 p.168, Table 13-4 p.168; the same text in DS40001889E, DS40001865F, DS40001853E and DS40001866E): an erase or a
//! row write to a protected address changes nothing, clears WR and sets WRERR; a latch load (LWLO = 1) ignores protection.
//! Code protection (CP) does not affect self-write (13.0 p.154), so it is not modelled.

use devdesc::Device;
use picsim::{hex::Image, machine16::Machine16};
use std::path::Path;

fn machine(part: &str, cfg: &[(&str, u32)], words: &[(u32, u16)]) -> Machine16 {
    let dev = Device::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../devices/{part}.toml"))).unwrap();
    let mut m = Machine16::new(dev).unwrap();
    let mut img = Image::default();
    for r in &m.dev.config {
        let mut v = r.default;
        for f in &r.fields {
            if let Some((_, value)) = cfg.iter().find(|(n, _)| *n == f.name) {
                let mask = ((1 << f.width) - 1) << f.pos;
                v = v & !mask | value << f.pos;
            }
        }
        img.bytes.insert(2 * r.addr, v as u8);
        img.bytes.insert(2 * r.addr + 1, (v >> 8) as u8);
    }
    for &(w, v) in words {
        img.bytes.insert(2 * w, v as u8);
        img.bytes.insert(2 * w + 1, (v >> 8) as u8);
    }
    m.cpu.load(&img);
    m
}

fn w(m: &mut Machine16, n: &str, v: u8) {
    let a = m.dev.find_sfr(n).unwrap_or_else(|| panic!("no {n}")).addr;
    m.cpu.write(a, v);
}

fn r(m: &mut Machine16, n: &str) -> u8 {
    let a = m.dev.find_sfr(n).unwrap().addr;
    m.cpu.read(a)
}

fn word(m: &Machine16, a: usize) -> u16 {
    u16::from(m.cpu.prog[2 * a]) | u16::from(m.cpu.prog[2 * a + 1]) << 8
}

/// Row erase of the word address `a` with the unlock sequence. Returns NVMCON1 afterwards.
fn erase(m: &mut Machine16, a: u16) -> u8 {
    w(m, "NVMADRL", a as u8);
    w(m, "NVMADRH", (a >> 8) as u8);
    w(m, "NVMCON1", 0x14); // FREE | WREN
    w(m, "NVMCON2", 0x55);
    w(m, "NVMCON2", 0xAA);
    w(m, "NVMCON1", 0x16); // WR
    for _ in 0..200_000 {
        if r(m, "NVMCON1") & 2 == 0 {
            break;
        }
        m.cpu.step();
    }
    r(m, "NVMCON1")
}

#[test]
fn an_unprotected_row_erases_and_a_protected_one_does_not() {
    for part in ["16F15325", "16LF15376"] {
        let words = [(0x500, 0x1234u16), (0x100, 0x0ABC)];
        let mut m = machine(part, &[], &words);
        let c = erase(&mut m, 0x500);
        assert_eq!((word(&m, 0x500), c & 0x08), (0x3FFF, 0), "{part}: nothing protected");
        // WRTAPP = 0: the application block is protected
        let mut m = machine(part, &[("WRTAPP", 0)], &words);
        let c = erase(&mut m, 0x500);
        assert_eq!(word(&m, 0x500), 0x1234, "{part}: protected, unchanged");
        assert_eq!(c & 0x0A, 0x08, "{part}: WR cleared, WRERR set (NVMCON1 = {c:#04x})");
    }
}

#[test]
fn the_boot_block_and_the_storage_area_are_protected_by_their_own_bits() {
    let words = [(0x100, 0x0ABC), (0x300, 0x0DEF), (0x1F7F, 0x0111), (0x1F80, 0x0222u16)];
    // 8K words: BBEN = 0, BBSIZE = 111: boot block 0000h-01FFh; SAFEN = 0: SAF 1F80h-1FFFh
    let mut m = machine("16F15325", &[("BBEN", 0), ("BBSIZE", 7), ("WRTB", 0), ("SAFEN", 0)], &words);
    assert_eq!(erase(&mut m, 0x100) & 0x08, 0x08, "boot block");
    assert_eq!(word(&m, 0x100), 0x0ABC);
    assert_eq!(erase(&mut m, 0x300) & 0x08, 0, "application block is not protected (WRTAPP = 1)");
    assert_eq!(word(&m, 0x300), 0x3FFF);
    let mut m = machine("16F15325", &[("SAFEN", 0), ("WRTSAF", 0)], &words);
    assert_eq!(erase(&mut m, 0x1F80) & 0x08, 0x08, "SAF");
    assert_eq!(word(&m, 0x1F80), 0x0222);
    assert_eq!(erase(&mut m, 0x1F7F) & 0x08, 0, "the word below the SAF is application block");
    assert_eq!(word(&m, 0x1F60), 0x3FFF, "the row of 1F7Fh was erased");
    // WRTB only counts with BBEN = 0, and WRTSAF only with SAFEN = 0
    let mut m = machine("16F15325", &[("WRTB", 0), ("WRTSAF", 0)], &words);
    assert_eq!(erase(&mut m, 0x100) & 0x08, 0);
    assert_eq!(erase(&mut m, 0x1F80) & 0x08, 0);
}

#[test]
fn the_boot_block_size_follows_bbsize_and_is_at_most_half_the_flash() {
    // 2K words (15313): BBSIZE 111 = 512 words, anything lower 1024 (half)
    for (bbsize, boot) in [(7u32, 0x200u16), (6, 0x400), (0, 0x400)] {
        let mut m = machine("16F15313", &[("BBEN", 0), ("BBSIZE", bbsize), ("WRTB", 0)], &[]);
        assert_eq!(erase(&mut m, boot - 1) & 0x08, 0x08, "BBSIZE {bbsize}: last boot word");
        let mut m = machine("16F15313", &[("BBEN", 0), ("BBSIZE", bbsize), ("WRTB", 0)], &[]);
        assert_eq!(erase(&mut m, boot) & 0x08, 0, "BBSIZE {bbsize}: first word after the boot block");
    }
}

#[test]
fn a_latch_load_ignores_write_protection() {
    let mut m = machine("16F15325", &[("WRTAPP", 0)], &[]);
    w(&mut m, "NVMADRL", 0x00);
    w(&mut m, "NVMADRH", 0x05);
    w(&mut m, "NVMDATL", 0x34);
    w(&mut m, "NVMDATH", 0x12);
    w(&mut m, "NVMCON1", 0x24); // LWLO | WREN
    w(&mut m, "NVMCON2", 0x55);
    w(&mut m, "NVMCON2", 0xAA);
    w(&mut m, "NVMCON1", 0x26); // WR
    assert_eq!(r(&mut m, "NVMCON1") & 0x08, 0, "no WRERR for a latch load");
    // the row write that follows is refused
    w(&mut m, "NVMCON1", 0x04); // WREN, LWLO clear
    w(&mut m, "NVMCON2", 0x55);
    w(&mut m, "NVMCON2", 0xAA);
    w(&mut m, "NVMCON1", 0x06);
    assert_eq!(r(&mut m, "NVMCON1") & 0x0A, 0x08);
    assert_eq!(word(&m, 0x500), 0xFFFF, "unchanged (never programmed)");
}
