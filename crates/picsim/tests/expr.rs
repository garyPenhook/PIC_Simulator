//! Breakpoint conditions and watch expressions (`expr.rs`) over real programs: `data/xc8_types_*` (structures, enumerations,
//! bit-fields, arrays, built by XC8 for a PIC18 and a PIC16) after they have run into their final loop.

use devdesc::Device;
use picsim::debuginfo::{DebugInfo, Form, Item, Place};
use picsim::expr::{Expr, Memory, Names, Value};
use picsim::machine16::Machine16;
use picsim::Machine;
use std::path::Path;

const DATA: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data");

struct Part {
    dev: Device,
    debug: DebugInfo,
    mem: Vec<u8>,
}

impl Memory for Part {
    fn pc(&self) -> u32 {
        0x1234
    }
    fn cycles(&self) -> u64 {
        5_000_000_000
    }
    fn bytes(&self, i: &Item) -> Result<Vec<u8>, String> {
        let Place::At(a) = i.place else { return Err("no frame".into()) };
        Ok(self.mem[a as usize..(a + i.ty.bytes) as usize].to_vec())
    }
}

impl Part {
    fn eval(&self, text: &str) -> Result<Value, String> {
        Expr::compile(text, &Names { debug: &self.debug, dev: &self.dev, func: None, pc: None })?.eval(self)
    }
    fn int(&self, text: &str) -> i128 {
        match self.eval(text) {
            Ok(v) if v.whole().is_some() => v.whole().unwrap(),
            other => panic!("{text}: {other:?}"),
        }
    }
    fn is(&self, text: &str) -> bool {
        match self.eval(text) {
            Ok(Value::Bool(v)) => v,
            other => panic!("{text}: {other:?}"),
        }
    }
    fn err(&self, text: &str) -> String {
        match self.eval(text) {
            Err(e) => e,
            Ok(v) => panic!("{text}: {v:?} instead of an error"),
        }
    }
}

fn parts() -> Vec<Part> {
    let dev = |p: &str| Device::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../devices/{p}.toml"))).unwrap();
    let file = |tag: &str, ext: &str| format!("{DATA}/xc8_types_{tag}.{ext}");
    let mut a = Machine::new(dev("18F27Q10")).unwrap();
    a.load_hex(&std::fs::read_to_string(file("q10", "hex")).unwrap()).unwrap();
    a.load_elf(Path::new(&file("q10", "elf"))).unwrap();
    a.run(None, 20_000);
    let mut b = Machine16::new(dev("16F17146")).unwrap();
    b.load_hex(&std::fs::read_to_string(file("p16", "hex")).unwrap()).unwrap();
    b.load_elf(Path::new(&file("p16", "elf"))).unwrap();
    b.run(None, 20_000);
    vec![
        Part { dev: a.dev.clone(), debug: a.debug.clone(), mem: (0..0x1000).map(|x| a.cpu.peek(x)).collect() },
        Part { dev: b.dev.clone(), debug: b.debug.clone(), mem: (0..0x1000).map(|x| b.cpu.peek(x)).collect() },
    ]
}

#[test]
fn members_elements_bit_fields_and_enumerators() {
    for p in parts() {
        assert_eq!(p.int("pt.y"), -300, "a signed member");
        assert_eq!(p.int("sh.origin.x"), 3);
        assert_eq!(p.int("sh.tag[1]"), 107);
        assert_eq!(p.int("sh.tag[sh.origin.x - 2]"), 107, "an index that is computed");
        assert_eq!((p.int("fl.a"), p.int("fl.b")), (5, 2), "bit-fields");
        assert_eq!(p.int("uw.w"), 0x1234);
        assert!(p.is("col == GREEN") && p.is("sh.c == BLUE") && !p.is("col == BLUE"), "enumerators by name");
        assert_eq!(p.int("pts[1].x"), p.int("pts[sh.origin.x - 2].x"), "a member of a computed element");
    }
}

#[test]
fn operators_follow_c() {
    for p in parts() {
        for (text, want) in [("2 + 3 * 4", 14), ("(2 + 3) * 4", 20), ("7 / 2", 3), ("-7 % 4", -3), ("1 << 4 | 3", 19), ("0xF0 >> 4 & 6", 6), ("~5 & 0xFF", 250), ("$1F ^ 0b11", 28), ("10 - 3 - 2", 5), ("'A' + 1", 66), ("--3", 3), ("7 Mod 4", 3), ("255 + 1", 256)] {
            assert_eq!(p.int(text), want, "{text}");
        }
        for (text, want) in [("1 < 2 && 3 >= 3", true), ("1 == 2 || !0", true), ("pt.y < 0", true), ("1.5 > 1", true), ("0.1 + 0.2 < 0.4", true), ("2 <> 2", false), ("3 = 3 And 4 = 5", false), ("Not 3 = 4", true), ("true && pc == 0x1234", true), ("cycles > 4000000000", true)] {
            assert_eq!(p.is(text), want, "{text}");
        }
        assert_eq!(p.int("6 And 3"), 2, "And works on the bits of whole numbers, as in BASIC");
        assert!(p.is("1 == 2 && 1 / 0") == false, "the right side is not computed when the left decides");
    }
}

#[test]
fn registers_their_fields_and_bits() {
    let [mut a, mut b] = <[Part; 2]>::try_from(parts()).ok().unwrap();
    for (p, reg, field) in [(&mut a, "PIR0", "TMR0IF"), (&mut b, "PIR0", "TMR0IF")] {
        let s = p.dev.find_sfr(reg).unwrap().clone();
        let f = s.fields.iter().find(|f| f.name == field).unwrap().clone();
        p.mem[s.addr as usize] = 1 << f.pos;
        assert_eq!(p.int(&format!("{reg}.{field}")), 1);
        assert_eq!(p.int(&format!("{}.{}", reg.to_lowercase(), f.pos)), 1, "a bit by number; registers ignore case");
        assert_eq!(p.int(&format!("{reg}.{}", f.pos ^ 1)), 0);
        assert_eq!(p.int(reg), 1 << f.pos);
        assert!(p.err(&format!("{reg}.NOPE")).contains("no bit field NOPE"));
    }
}

#[test]
fn mistakes_are_found_when_the_expression_is_compiled() {
    let p = &parts()[0];
    let names = Names { debug: &p.debug, dev: &p.dev, func: None, pc: None };
    for (text, want) in [
        ("nosuch > 1", "unknown name nosuch"),
        ("pt.z", "no member z"),
        ("sh.tag[3]", "no element 3"),
        ("pts[pt.x].q", "no member q"),
        ("pt[0]", "is not an array"),
        ("5.x", "unexpected `.`"),
        ("1 +", "incomplete"),
        ("(1", "`)` is missing"),
        ("1 2", "unexpected `2`"),
        ("p->x", "pointers are not followed"),
        ("*p", "pointers are not followed"),
        ("", "incomplete"),
        ("0x", "is not a number"),
        ("99999999999999999999999999999999999999999", "is not a number"),
        ("#", "unexpected `#`"),
        ("µ", "unexpected `µ`"),
    ] {
        match Expr::compile(text, &names) {
            Err(e) => assert!(e.contains(want), "{text}: {e}"),
            Ok(x) => panic!("{text}: {x:?} instead of an error"),
        }
    }
    let deep = "(".repeat(100_000) + "1" + &")".repeat(100_000);
    assert!(Expr::parse(&deep).unwrap_err().contains("nested too deeply"));
    assert!(Expr::parse(&("-".repeat(100_000) + "1")).unwrap_err().contains("nested too deeply"));
    assert!(Expr::parse(&("Not ".repeat(100_000) + "1")).unwrap_err().contains("nested too deeply"));
}

#[test]
fn mistakes_that_depend_on_the_data_are_errors_when_computed() {
    for p in parts() {
        assert_eq!(p.err("1 / (sh.origin.x - 3)"), "division by zero");
        assert_eq!(p.err("1 % 0"), "division by zero");
        assert!(p.err("sh.tag[sh.origin.x]").contains("no element 3"));
        assert!(p.err("sh.tag[pt.y]").contains("no element -300"));
        assert!(p.err("pt == 1").contains("pt is not a number"));
        assert!(p.err("1 << 64").contains("cannot shift by 64"));
        assert!(p.err("1.5 & 1").contains("whole numbers"));
        assert!(p.err("0x7FFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF * 2").contains("too large"));
    }
}

/// Names of a program whose language ignores case (from a COFF file): a local hides a global however either is written.
#[test]
fn a_local_hides_a_global_of_another_case_in_a_language_without_case() {
    let p = &parts()[0];
    let mut d = p.debug.clone();
    let mut local = d.vars.iter().find(|v| v.scope.is_none()).unwrap().clone();
    let mut global = local.clone();
    (local.name, local.addr, local.scope) = ("Count".into(), 0x111, Some(0));
    (global.name, global.addr) = ("count".into(), 0x222);
    d.vars.extend([global, local]);
    let place = |d: &picsim::debuginfo::DebugInfo| Names { debug: d, dev: &p.dev, func: Some(0), pc: None }.variable("count").unwrap().unwrap().place;
    assert_eq!(place(&d), picsim::debuginfo::Place::At(0x222), "C: the exact name");
    d.ignore_case = true;
    assert_eq!(place(&d), picsim::debuginfo::Place::At(0x111));
}

#[test]
fn the_program_s_own_names_come_before_a_register_of_two_bytes() {
    for mut p in parts() {
        let low = p.dev.find_sfr("TMR1L").unwrap().addr as usize;
        (p.mem[low], p.mem[low + 1]) = (0x34, 0x12);
        assert_eq!(p.int("TMR1"), 0x1234, "two registers read as one");
        let means = |p: &Part, n: &str| Names { debug: &p.debug, dev: &p.dev, func: None, pc: None }.means_register(n);
        assert!(means(&p, "TMR1") && means(&p, "TMR1L") && means(&p, "T1CON.ON") && !means(&p, "TMR9"));
        assert_eq!(p.int("tmr1 >> 8"), 0x12);
        // enum { RED, TMR1 = 5, BLUE }
        let col = p.debug.vars.iter_mut().find(|v| v.name == "col").unwrap();
        let Form::Enum(names) = &mut col.layout.form else { panic!("{:?}", col.layout.form) };
        names.iter_mut().find(|n| n.1 == "GREEN").unwrap().1 = "TMR1".into();
        assert!(p.is("col == TMR1"), "the enumerator");
        assert_eq!(p.int("TMR1L"), 0x34);
        assert!(!means(&p, "TMR1") && means(&p, "TMR1L"));
        col_as(&mut p, "tmr1");
        assert_eq!(p.int("TMR1"), 5, "a variable, however it is written");
        p.debug.vars.iter_mut().find(|v| v.name == "tmr1").unwrap().name = "t1con".into();
        assert!(!means(&p, "T1CON.ON"), "the field of a register that a variable hides");
    }
}

/// The variable `col` under another name.
fn col_as(p: &mut Part, name: &str) {
    p.debug.vars.iter_mut().find(|v| v.name == "col").unwrap().name = name.into();
}
