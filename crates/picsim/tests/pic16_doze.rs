//! Doze mode on the PIC16 core (`[A171]`): with CPUDOZE.DOZEN set the CPU runs one instruction cycle in N (DOZE<2:0> = 000
//! .. 111 is 1:2 .. 1:256) and the peripherals keep the system clock (PIC16F153xx DS40001897C 11.1 p.139-140, Register 11-2
//! p.144; the PIC16F171xx, F131xx and F183xx data sheets say the same). ROI clears DOZEN on interrupt entry, DOE sets it on
//! RETFIE. MDB does not model Doze (`tests/probe/doze.S` takes the same cycles with it on), so these are the data sheet's rules.

use devdesc::Device;
use picsim::machine16::Machine16;
use std::path::Path;

const PARTS: [&str; 5] = ["16F15313", "16LF15376", "16F17146", "16F13145", "16F18346"];

fn hexrec(b: &[u8]) -> String {
    let sum = b.iter().fold(0u8, |a, &x| a.wrapping_add(x));
    format!(":{}{:02X}\n", b.iter().map(|x| format!("{x:02X}")).collect::<String>(), sum.wrapping_neg())
}

/// NOPs everywhere, a RETFIE at the interrupt vector.
fn machine(part: &str) -> Machine16 {
    machine_with(part, false)
}

/// The same with a RETFIE at the vector when `isr`.
fn machine_with(part: &str, isr: bool) -> Machine16 {
    let dev = Device::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../devices/{part}.toml"))).unwrap();
    let mut m = Machine16::new(dev).unwrap();
    let mut text = String::new();
    for i in 0..1000u32 {
        let v: u16 = if isr && i == 4 { 0x0009 } else { 0 };
        let a = 2 * i;
        text += &hexrec(&[2, 0, 0, 4, 0, 0]);
        text += &hexrec(&[1, (a >> 8) as u8, a as u8, 0, v as u8]);
        text += &hexrec(&[1, ((a + 1) >> 8) as u8, (a + 1) as u8, 0, (v >> 8) as u8]);
    }
    for r in m.dev.config.clone() {
        if let Some(f) = r.fields.iter().find(|f| f.name == "WDTE") {
            let v = (r.default & !(((1u32 << f.width) - 1) << f.pos)) as u16; // the watchdog is off
            let a = 2 * r.addr;
            text += &hexrec(&[2, 0, 0, 4, (a >> 24) as u8, (a >> 16) as u8]);
            text += &hexrec(&[1, (a >> 8) as u8, a as u8, 0, v as u8]);
            text += &hexrec(&[1, ((a + 1) >> 8) as u8, (a + 1) as u8, 0, (v >> 8) as u8]);
        }
    }
    m.load_hex(&(text + ":00000001FF\n")).unwrap();
    m
}

fn addr(m: &Machine16, n: &str) -> u32 {
    m.dev.find_sfr(n).unwrap_or_else(|| panic!("no {n}")).addr
}

fn w(m: &mut Machine16, n: &str, v: u8) {
    let a = addr(m, n);
    m.cpu.write(a, v);
}

fn r(m: &mut Machine16, n: &str) -> u8 {
    let a = addr(m, n);
    m.cpu.read(a)
}

#[test]
fn an_instruction_takes_n_peripheral_cycles_in_doze() {
    for part in PARTS {
        for (doze, n) in [(0u8, 2u64), (1, 4), (2, 8), (4, 32), (7, 256)] {
            let mut m = machine(part);
            w(&mut m, "CPUDOZE", 0x40 | doze);
            let t0 = m.cpu.cycles;
            let mut d = vec![];
            for _ in 0..8 {
                let c = m.cpu.cycles;
                m.cpu.step();
                d.push(m.cpu.cycles - c);
            }
            assert_eq!(m.cpu.cycles - t0, 8 * n, "{part}: 1:{n} {d:?}");
        }
        let mut m = machine(part);
        let t0 = m.cpu.cycles;
        for _ in 0..8 {
            m.cpu.step();
        }
        assert_eq!(m.cpu.cycles - t0, 8, "{part}: DOZEN clear is full speed");
    }
}

#[test]
fn a_two_cycle_instruction_takes_two_cpu_cycles_in_doze() {
    for part in PARTS {
        let mut m = machine(part);
        // GOTO 0x20 (two cycles) at 0
        let mut text = String::new();
        for (a, b) in [(0u32, 0x20u8), (1, 0x28)] {
            text += &hexrec(&[2, 0, 0, 4, 0, 0]);
            text += &hexrec(&[1, 0, a as u8, 0, b]);
        }
        m.load_hex(&(text + ":00000001FF\n")).unwrap();
        w(&mut m, "CPUDOZE", 0x41); // 1:4
        let t0 = m.cpu.cycles;
        m.cpu.step();
        assert_eq!(m.cpu.cycles - t0, 8, "{part}");
    }
}

/// Timer0 (Fosc/4, 8 bit) interrupt armed, the interrupt flag set from the first period.
fn arm_timer0(m: &mut Machine16) {
    w(m, "T0CON1", 0x40);
    w(m, "TMR0H", 3);
    w(m, "T0CON0", 0x80);
    w(m, "PIE0", 0x20);
    w(m, "INTCON", 0xC0);
}

fn step_to_vector(m: &mut Machine16) {
    for _ in 0..2000 {
        if m.cpu.pc == 4 {
            return;
        }
        m.cpu.step();
    }
    panic!("the interrupt never came");
}

#[test]
fn roi_clears_dozen_on_interrupt_entry_and_doe_sets_it_on_retfie() {
    for part in ["16F15313", "16LF15376", "16F17146", "16F13145"] {
        // ROI = 1, DOE = 1: entry clears DOZEN, RETFIE sets it again
        let mut m = machine_with(part, true);
        arm_timer0(&mut m);
        w(&mut m, "CPUDOZE", 0x40 | 0x20 | 0x10 | 1);
        step_to_vector(&mut m);
        assert_eq!(r(&mut m, "CPUDOZE") & 0x40, 0, "{part}: ROI cleared DOZEN");
        m.cpu.step(); // RETFIE
        assert_eq!(r(&mut m, "CPUDOZE") & 0x40, 0x40, "{part}: DOE set DOZEN");
        // ROI = 1, DOE = 0: it stays clear
        let mut m = machine_with(part, true);
        arm_timer0(&mut m);
        w(&mut m, "CPUDOZE", 0x40 | 0x20 | 1);
        step_to_vector(&mut m);
        m.cpu.step();
        assert_eq!(r(&mut m, "CPUDOZE") & 0x40, 0, "{part}");
        // ROI = 0: the handler runs at the reduced rate
        let mut m = machine_with(part, true);
        arm_timer0(&mut m);
        w(&mut m, "CPUDOZE", 0x40 | 1);
        step_to_vector(&mut m);
        assert_eq!(r(&mut m, "CPUDOZE") & 0x40, 0x40, "{part}: entry leaves DOZEN alone");
        let t0 = m.cpu.cycles;
        m.cpu.step(); // RETFIE: two CPU cycles at 1:4
        assert_eq!(m.cpu.cycles - t0, 8, "{part}");
    }
}

#[test]
fn peripherals_run_at_full_speed_in_doze() {
    for part in ["16F15313", "16F17146"] {
        let mut m = machine(part);
        w(&mut m, "T0CON1", 0x40);
        w(&mut m, "TMR0H", 0xFF);
        w(&mut m, "T0CON0", 0x80);
        w(&mut m, "CPUDOZE", 0x40 | 2); // 1:8
        m.cpu.step(); // one NOP: 8 peripheral cycles, so the 8-bit timer has counted about 8
        assert!(r(&mut m, "TMR0L") >= 7, "{part}: TMR0L = {}", r(&mut m, "TMR0L"));
    }
}

// ---- PIC18-Q10 and PIC18-Q41 (DS40002214G 17.1 p.288, 17.5.1 p.289; DS40002043F ch.7) ----

mod pic18 {
    use devdesc::Device;
    use picsim::{Machine, hex::Image};
    use std::path::Path;

    fn machine(part: &str, retfie_at_8: bool) -> Machine {
        let dev = Device::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../devices/{part}.toml"))).unwrap();
        let mut m = Machine::new(dev).unwrap();
        let mut img = Image::default();
        if retfie_at_8 {
            img.bytes.insert(8, 0x10); // RETFIE (0010h) at the high-priority vector
            img.bytes.insert(9, 0x00);
        }
        // the configuration words: MVECEN off on the Q41 so that the vector is 0008h; the rest as erased
        for r in m.dev.config.clone() {
            let mut v = r.default;
            for f in &r.fields {
                if f.name == "MVECEN" {
                    v &= !(((1 << f.width) - 1) << f.pos);
                }
                if f.name == "WDTE" {
                    v &= !(((1 << f.width) - 1) << f.pos);
                }
            }
            img.bytes.insert(r.addr, v as u8);
        }
        m.cpu.load(&img);
        m
    }

    fn w(m: &mut Machine, n: &str, v: u8) {
        let a = m.dev.find_sfr(n).unwrap_or_else(|| panic!("no {n}")).addr;
        m.cpu.write(a, v);
    }

    fn r(m: &mut Machine, n: &str) -> u8 {
        let a = m.dev.find_sfr(n).unwrap().addr;
        m.cpu.read(a)
    }

    #[test]
    fn instructions_take_n_cycles_in_doze() {
        for part in ["18F27Q10", "18F16Q41"] {
            for (doze, n) in [(0u8, 2u64), (1, 4), (3, 16), (7, 256)] {
                let mut m = machine(part, false);
                w(&mut m, "CPUDOZE", 0x40 | doze);
                let t0 = m.cpu.cycles;
                for _ in 0..6 {
                    m.cpu.step();
                }
                assert_eq!(m.cpu.cycles - t0, 6 * n, "{part}: 1:{n}");
            }
            let mut m = machine(part, false);
            let t0 = m.cpu.cycles;
            for _ in 0..6 {
                m.cpu.step();
            }
            assert_eq!(m.cpu.cycles - t0, 6, "{part}");
        }
    }

    #[test]
    fn roi_and_doe_on_the_pic18() {
        for part in ["18F27Q10", "18F16Q41"] {
            // the register that holds TMR0IE (PIE0 on the Q10, PIE3 on the Q41) and the interrupt control register
            let pie = |m: &Machine| {
                let s = m.dev.sfr.iter().find(|s| s.name.starts_with("PIE") && s.fields.iter().any(|f| f.name == "TMR0IE")).unwrap();
                (s.name.clone(), 1u8 << s.fields.iter().find(|f| f.name == "TMR0IE").unwrap().pos)
            };
            let arm = |m: &mut Machine, doze: u8| {
                let (pie, bit) = pie(m);
                w(m, "T0CON1", 0x40);
                w(m, "TMR0H", 3);
                w(m, "T0CON0", 0x80);
                w(m, &pie, bit);
                let ic = if m.dev.find_sfr("INTCON").is_some() { "INTCON" } else { "INTCON0" };
                w(m, ic, 0xC0);
                w(m, "CPUDOZE", doze);
            };
            let to_vector = |m: &mut Machine| {
                for _ in 0..4000 {
                    if m.cpu.pc == 8 {
                        return;
                    }
                    m.cpu.step();
                }
                panic!("{part}: the interrupt never came");
            };
            let mut m = machine(part, true);
            arm(&mut m, 0x40 | 0x20 | 0x10 | 1);
            to_vector(&mut m);
            assert_eq!(r(&mut m, "CPUDOZE") & 0x40, 0, "{part}: ROI cleared DOZEN");
            let (pie_reg, _) = pie(&m);
            w(&mut m, &pie_reg, 0); // or the pending flag takes the interrupt again at once and ROI clears DOZEN again
            m.cpu.step(); // RETFIE
            assert_eq!(r(&mut m, "CPUDOZE") & 0x40, 0x40, "{part}: DOE set DOZEN");
            let mut m = machine(part, true);
            arm(&mut m, 0x40 | 1);
            to_vector(&mut m);
            assert_eq!(r(&mut m, "CPUDOZE") & 0x40, 0x40, "{part}: no ROI, DOZEN stays");
        }
    }
}
