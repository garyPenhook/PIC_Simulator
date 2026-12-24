//! Where a program ends. The compilers put the label `__halt` after the program's body, on a jump to itself. When the body never
//! ends they leave that jump out, and the label lies on the first instruction of the next routine: arriving there is no end.
//! The fixtures `data/halt_*.c` were built with cpic at -Os.
use devdesc::Device;
use picsim::machine16::Machine16;
use picsim::{Machine, Stop};
use std::path::Path;

macro_rules! machine {
    ($kind:ident, $part:literal, $file:expr) => {{
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut m = $kind::new(Device::load(&root.join(concat!("../../devices/", $part, ".toml"))).unwrap()).unwrap();
        let elf = root.join("tests/data").join($file);
        m.load_hex(&std::fs::read_to_string(elf.with_extension("hex")).unwrap()).unwrap();
        m.load_elf(&elf).unwrap();
        m
    }};
}

macro_rules! on_both {
    ($m:ident, $program:literal, $body:block) => {{
        {
            let mut $m = machine!(Machine, "18F27Q10", concat!($program, "_q10.elf"));
            $body
        }
        {
            let mut $m = machine!(Machine16, "16F17146", concat!($program, "_p16.elf"));
            $body
        }
    }};
}

#[test]
fn a_routine_at_the_label_that_loops_to_its_start_does_not_end_the_run() {
    on_both!(m, "halt_loop", {
        assert_eq!(m.syms["__halt"], m.syms["count"]);
        assert_eq!(m.halt(), None);
        assert_eq!(m.run(m.halt(), 2000), Stop::Cycles);
        let done = m.syms["done"];
        assert!(m.peek(done, 1)[0] > 20, "count() returned {} times", m.peek(done, 1)[0]);
    });
}

fn line(at: &Option<(&std::path::PathBuf, u32)>) -> u32 {
    at.map_or(0, |(_, l)| l)
}

#[test]
fn line_steps_go_through_that_routine() {
    on_both!(m, "halt_loop", {
        for i in 0..60 {
            assert_eq!(m.step_line(false, false, 5000), None, "step {i}, line {}", line(&m.debug.lines.lookup(m.cpu.pc)));
        }
        for i in 0..20 {
            while line(&m.debug.lines.lookup(m.cpu.pc)) != 7 {
                assert_eq!(m.step_line(false, false, 5000), None, "to count(), {i}");
            }
            assert_eq!(m.step_line(false, true, 5000), None, "out of count(), {i}");
            assert!(line(&m.debug.lines.lookup(m.cpu.pc)) > 10);
            assert_eq!(m.step_line(true, false, 5000), None, "over the next line, {i}");
        }
    });
}

#[test]
fn a_routine_that_is_an_endless_loop_is_not_the_end() {
    on_both!(m, "halt_idle", {
        assert_eq!(m.syms["__halt"], m.syms["idle"]);
        assert_eq!(m.halt(), None);
        assert_eq!(m.run(m.halt(), 2000), Stop::Cycles);
    });
}

#[test]
fn an_empty_program_ends_at_once() {
    on_both!(m, "halt_empty", {
        assert_eq!(m.halt(), Some(0));
        assert_eq!(m.run(m.halt(), 2000), Stop::Halt);
    });
}

/// Without debug information the code tells it: only a jump to itself ends the program.
#[test]
fn the_code_at_the_label_decides_without_an_elf() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let part = |p: &str| Device::load(&root.join(format!("../../devices/{p}.toml"))).unwrap();
    // PIC18: nop; bra $ / goto 4 at 4 / bra $-2
    let mut m = Machine::new(part("18F27Q10")).unwrap();
    m.load_hex(":0A0000000000FFD702EF00F0FED76A\n:00000001FF\n").unwrap();
    for (at, end) in [(0, false), (2, true), (4, true), (8, false), (0x100, false)] {
        m.syms.insert("__halt".into(), at);
        assert_eq!(m.halt(), end.then_some(at), "PIC18 {at:#x}");
        m.cpu.pc = at;
        m.step();
        assert_eq!(m.cpu.pc == at, end, "PIC18 {at:#x}: what the core does with it");
    }
    // enhanced mid-range: nop; bra $ / goto 2 at 2 / bra $-1
    let mut m = Machine16::new(part("16F17146")).unwrap();
    m.load_hex(":080000000000FF330228FE336B\n:00000001FF\n").unwrap();
    for (at, end) in [(0, false), (1, true), (2, true), (3, false), (0x100, false)] {
        m.syms.insert("__halt".into(), at);
        assert_eq!(m.halt(), end.then_some(at), "PIC16 {at:#x}");
        m.cpu.pc = at;
        m.step();
        assert_eq!(m.cpu.pc == at, end, "PIC16 {at:#x}: what the core does with it");
    }
}
