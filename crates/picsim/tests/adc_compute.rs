//! The computation unit of the ADCC: accumulator, filter, repeat count, threshold test and double sampling on a PIC18 Q10, a
//! Q41 and the PIC16 parts (DS40002043F 33.5, DS40002214G 40.5, DS40002343F 33.4, DS40002325C ch.31), `[A181]`-`[A184]`.

use devdesc::Device;
use picsim::machine16::Machine16;
use picsim::Machine;
use std::path::Path;

const PARTS: [&str; 6] = ["18F27Q10", "18F16Q41", "16F17146", "16F13145", "16F13245", "16F18056"];

enum Core {
    P18(Box<Machine>),
    P16(Box<Machine16>),
}

struct Adc {
    core: Core,
    dev: Device,
}

impl Adc {
    /// The converter on, right justified, single ended, ADCLK = 0, with the codes of channels 0, 1, 2 ...
    fn new(part: &str, codes: &[u16]) -> Adc {
        let dev = Device::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../devices/{part}.toml"))).unwrap();
        let stim: String = codes.iter().enumerate().map(|(i, v)| format!("[[adc]]\nchannel = {i}\nvalue = {v}\n")).collect();
        let core = if part.starts_with("18") {
            let mut m = Machine::new(dev.clone()).unwrap();
            m.load_stimulus(&stim).unwrap();
            Core::P18(Box::new(m))
        } else {
            let mut m = Machine16::new(dev.clone()).unwrap();
            m.load_stimulus(&stim).unwrap();
            Core::P16(Box::new(m))
        };
        let mut a = Adc { core, dev };
        a.set("ADCON0", 0x84);
        a
    }
    fn addr(&self, n: &str) -> u32 {
        self.dev.find_sfr(n).unwrap_or_else(|| panic!("no {n}")).addr
    }
    fn set(&mut self, n: &str, v: u8) {
        let a = self.addr(n);
        match &mut self.core {
            Core::P18(m) => m.cpu.write(a, v),
            Core::P16(m) => m.cpu.write(a, v),
        }
    }
    fn set16(&mut self, n: &str, v: i32) {
        self.set(&format!("{n}H"), (v >> 8) as u8);
        self.set(&format!("{n}L"), v as u8);
    }
    fn get(&mut self, n: &str) -> u8 {
        let a = self.addr(n);
        match &mut self.core {
            Core::P18(m) => m.cpu.read(a),
            Core::P16(m) => m.cpu.read(a),
        }
    }
    fn get16(&mut self, n: &str) -> u16 {
        u16::from(self.get(&format!("{n}H"))) << 8 | u16::from(self.get(&format!("{n}L")))
    }
    fn acc(&mut self) -> u32 {
        let up = if self.dev.find_sfr("ADACCU").is_some() { u32::from(self.get("ADACCU")) } else { 0 };
        up << 16 | u32::from(self.get16("ADACC"))
    }
    /// The interrupt flag `n`, cleared after the look.
    fn flag(&mut self, n: &str) -> bool {
        let (r, bit) = self.dev.sfr.iter().filter(|s| s.name.starts_with("PIR")).find_map(|s| s.fields.iter().find(|f| f.name == n).map(|f| (s.name.clone(), 1u8 << f.pos))).unwrap();
        let v = self.get(&r);
        self.set(&r, v & !bit);
        v & bit != 0
    }
    fn step(&mut self) {
        match &mut self.core {
            Core::P18(m) => { m.cpu.step(); }
            Core::P16(m) => { m.cpu.step(); }
        }
    }
    fn go(&mut self) {
        let v = self.get("ADCON0");
        self.set("ADCON0", v | 1);
    }
    /// One trigger on channel `ch`; waits until GO is clear.
    fn convert(&mut self, ch: u8) {
        self.set("ADPCH", ch);
        self.go();
        for _ in 0..200_000 {
            if self.get("ADCON0") & 1 == 0 {
                return;
            }
            self.step();
        }
        panic!("GO never cleared");
    }
    fn notes(&self) -> String {
        let n = match &self.core { Core::P18(m) => &m.cpu.notes, Core::P16(m) => &m.cpu.notes };
        n.iter().cloned().collect::<Vec<_>>().join("\n")
    }
    fn bits12(&self) -> bool {
        matches!(self.dev.device.name.as_str(), "PIC18F16Q41" | "PIC16F17146")
    }
}

#[test]
fn basic_mode_moves_adres_to_adprev_and_leaves_the_accumulator_alone() {
    for p in PARTS {
        let mut a = Adc::new(p, &[100, 700]);
        a.set("ADCON2", 8); // ACLR reads 0 at once
        assert_eq!(a.get("ADCON2"), 0, "{p}");
        a.set("ADCON3", 0x07); // CALC = 0: ADRES - ADPREV, always interrupt
        a.convert(0);
        assert_eq!((a.get16("ADRES"), a.get16("ADPREV"), a.get16("ADERR")), (100, 0, 100), "{p}");
        a.convert(1);
        assert_eq!((a.get16("ADRES"), a.get16("ADPREV"), a.get16("ADERR")), (700, 100, 600), "{p}");
        assert_eq!((a.acc(), a.get("ADCNT")), (0, 0), "{p}: Table 31-2, unchanged");
        assert_eq!(a.get("ADSTAT") & 0x10, 0x10, "{p}: MATH");
        assert!(a.flag("ADIF") && a.flag("ADTIF"), "{p}");
        a.convert(0);
        assert_eq!(a.get16("ADERR") as i16, -600, "{p}");
    }
}

#[test]
fn accumulate_adds_shifts_and_counts() {
    for p in PARTS {
        let mut a = Adc::new(p, &[800, 900, 245]);
        a.set("ADCON2", 0x19); // CRS = 1, ACLR, MD = 1
        let mut sum = 0;
        for (n, (ch, v)) in [(0, 800), (1, 900), (2, 245), (0, 800)].into_iter().enumerate() {
            a.convert(ch);
            sum += v;
            assert_eq!((a.acc(), u32::from(a.get16("ADFLTR")), a.get("ADCNT")), (sum, sum >> 1, n as u8 + 1), "{p}");
        }
        a.set("ADCON2", 0x19);
        assert_eq!((a.acc(), a.get("ADCNT")), (0, 0), "{p}: ACLR");
    }
}

#[test]
fn the_accumulator_works_on_right_justified_results() {
    for p in PARTS {
        let mut a = Adc::new(p, &[800, 900]);
        a.set("ADCON0", 0x80); // FM = 0
        a.set("ADCON2", 0x19);
        a.set("ADCON3", 0x17); // ADRES - ADSTPT
        a.set16("ADSTPT", 300);
        a.convert(0);
        a.convert(1);
        let sh = if a.bits12() { 4 } else { 6 };
        assert_eq!((a.get16("ADRES"), a.get16("ADPREV")), (900 << sh, 800 << sh), "{p}: both are shown left justified");
        assert_eq!((a.acc(), a.get16("ADFLTR"), a.get16("ADERR")), (1700, 850, 600), "{p}");
    }
}

#[test]
fn average_mode_tests_after_adrpt_samples_and_then_starts_again() {
    for p in PARTS {
        let mut a = Adc::new(p, &[100, 200]);
        a.set("ADRPT", 2);
        a.set("ADCON2", 0x1A); // CRS = 1, ACLR, average
        a.set("ADCON3", 0x57); // ADFLTR - ADSTPT, always
        a.set16("ADSTPT", 50);
        for round in 0..3 {
            a.convert(0);
            assert_eq!((a.acc(), a.get("ADCNT")), (100, 1), "{p} {round}: the trigger after ADRPT samples clears");
            assert!(a.flag("ADIF") && !a.flag("ADTIF"), "{p}: no test before ADRPT samples");
            a.convert(1);
            assert_eq!((a.acc(), a.get("ADCNT"), a.get16("ADFLTR"), a.get16("ADERR")), (300, 2, 150, 100), "{p}");
            assert!(a.flag("ADIF") && a.flag("ADTIF"), "{p}");
        }
    }
}

#[test]
fn a_burst_repeats_by_itself_and_averages() {
    for p in PARTS {
        let mut a = Adc::new(p, &[816, 404]);
        a.set("ADRPT", 16);
        a.set("ADCON2", 0x4B); // CRS = 4, burst average
        a.set("ADCON3", 0x57);
        for v in [816u16, 404] {
            a.convert(u8::from(v == 404));
            assert_eq!((a.acc(), a.get("ADCNT"), a.get16("ADFLTR")), (u32::from(v) * 16, 16, v), "{p}: each trigger clears first");
            assert!(a.flag("ADTIF"), "{p}");
        }
        assert_eq!(a.get("ADSTAT") & 7, 0, "{p}");
    }
}

#[test]
fn the_low_pass_filter_settles_on_the_input() {
    for p in PARTS {
        let mut a = Adc::new(p, &[819, 983, 245]);
        a.set("ADRPT", 2);
        a.set("ADCON2", 0x1C); // CRS = 1, low-pass
        a.set("ADCON3", 0x07);
        // ADACC += S - ADACC / 2; MDB makes the same sums on the PIC18F27Q10 (scripts/adc_diff.py)
        for (n, (ch, want)) in [(0, 0x333), (1, 0x571), (2, 0x3AE), (0, 0x50A), (1, 0x65C), (2, 0x423)].into_iter().enumerate() {
            a.convert(ch);
            assert_eq!((a.acc(), a.get16("ADFLTR")), (want, want as u16 >> 1), "{p}");
            assert_eq!(a.flag("ADTIF"), n >= 1, "{p}: tested from ADRPT samples on, at every one");
        }
        for _ in 0..20 {
            a.convert(1);
        }
        assert!((982..=983).contains(&a.get16("ADFLTR")), "{p}: gain 1, {}", a.get16("ADFLTR"));
    }
}

#[test]
fn error_calculations() {
    for p in PARTS {
        // (CALC, ADERR): ADRES 700, ADPREV 100, ADFLTR 400 (sum 800 / 2), ADSTPT 250
        let q10 = p == "18F27Q10";
        for (calc, want) in [(0u8, 600), (1, 450), (2, 300), (3, 77), (4, -300), (5, 150), (6, if q10 { 700 } else { 77 }), (7, if q10 { 400 } else { 77 })] {
            let mut a = Adc::new(p, &[100, 700]);
            a.set("ADCON2", 0x19);
            a.set("ADCON3", calc << 4);
            a.set16("ADSTPT", 250);
            a.convert(0);
            a.set16("ADERR", 77);
            a.convert(1);
            assert_eq!(a.get16("ADERR") as i16, want, "{p}: CALC = {calc}");
            assert!(!a.flag("ADTIF"), "{p}: TMD = 0 never interrupts");
        }
        let mut a = Adc::new(p, &[100, 700]);
        a.set("ADCON2", 0x99); // PSIS: ADPREV takes the last ADFLTR
        a.convert(0);
        a.convert(1);
        assert_eq!((a.get16("ADPREV"), a.get16("ADFLTR")), (50, 400), "{p}");
    }
}

#[test]
fn the_threshold_test_is_signed_and_each_mode_selects_its_side() {
    for p in PARTS {
        // ADERR = 300 - ADSTPT; limits -100 and 100
        for (stpt, err) in [(500, -200), (400, -100), (300, 0), (200, 100), (100, 200)] {
            let (lo, hi) = (err < -100, err > 100);
            for tmd in 0..8u8 {
                let mut a = Adc::new(p, &[300]);
                a.set("ADCON3", 0x10 | tmd);
                a.set16("ADSTPT", stpt);
                a.set16("ADLTH", -100);
                a.set16("ADUTH", 100);
                a.convert(0);
                let want = [false, lo, !lo, err > -100 && err < 100, lo || hi, !hi, hi, true][usize::from(tmd)];
                assert_eq!(a.flag("ADTIF"), want, "{p}: ADERR = {err}, TMD = {tmd}");
                assert_eq!(a.get("ADSTAT") & 0x60, u8::from(hi) << 6 | u8::from(lo) << 5, "{p}: ADERR = {err}");
            }
        }
    }
}

#[test]
fn double_sampling_makes_one_computation_of_two_triggers() {
    for p in PARTS {
        let mut a = Adc::new(p, &[600, 250]);
        a.set("ADCON1", 1); // DSEN
        a.set("ADCON2", 0x19);
        a.set("ADCON3", 0x07);
        a.convert(0);
        let between = if p == "18F27Q10" { 0 } else { 4 };
        assert_eq!(a.get("ADSTAT") & 0x17, 0x10 | between, "{p}: MATH, and STAT between the samples");
        assert!(a.flag("ADIF") && !a.flag("ADTIF"), "{p}");
        assert_eq!(a.get("ADCNT"), 0, "{p}");
        a.set("ADSTAT", 0);
        assert_eq!(a.get("ADSTAT") & 0x10, if between == 4 { 0x10 } else { 0 }, "{p}: MATH cannot be cleared there");
        a.convert(1);
        assert_eq!((a.get16("ADRES"), a.get16("ADPREV"), a.get16("ADERR") as i16), (250, 600, -350), "{p}");
        assert_eq!((a.get("ADCNT"), a.get16("ADFLTR") as i16), (1, -175), "{p}");
        let bits = if p == "18F27Q10" { 16 } else if p == "18F16Q41" { 24 } else { 18 };
        assert_eq!(a.acc(), -350i32 as u32 & ((1 << bits) - 1), "{p}: the sign is copied into the upper bits");
        assert!(a.flag("ADIF") && a.flag("ADTIF"), "{p}");
        assert_eq!(a.get("ADSTAT") & 7, 0, "{p}");
        a.convert(1);
        a.convert(0);
        assert_eq!((a.get16("ADERR") as i16, a.get("ADCNT"), a.acc()), (350, 2, 0), "{p}: 350 - 350");
        a.convert(0);
        a.set("ADCON1", 0); // DSEN off between the samples: no second one is awaited
        a.step();
        assert_eq!(a.get("ADSTAT") & 7, 0, "{p}");
    }
}

#[test]
fn a_burst_of_pairs_needs_one_trigger() {
    for p in PARTS {
        let mut a = Adc::new(p, &[600]);
        a.set("ADCON1", 1);
        a.set("ADRPT", 4);
        a.set("ADCON2", 0x2B);
        a.set("ADCON3", 0x07);
        a.convert(0);
        assert_eq!((a.get("ADCNT"), a.acc(), a.get16("ADERR")), (4, 0, 0), "{p}");
        assert_eq!(a.notes().contains("1.4.2"), p == "18F27Q10", "{p}: the errata sheet of the Q10");
    }
}

#[test]
fn continuous_conversions_stop_on_the_threshold_interrupt() {
    for p in PARTS {
        let mut a = Adc::new(p, &[300]);
        a.set("ADCON0", 0xC4); // CONT
        a.set("ADCON2", 0x19);
        a.set("ADCON3", 0x5E); // ADFLTR - ADSTPT, SOI, above ADUTH
        a.set16("ADUTH", 1000);
        a.convert(0); // sums 300, 600 ... 2100 / 2 = 1050
        assert_eq!((a.get("ADCNT"), a.acc()), (7, 2100), "{p}");
        assert!(a.flag("ADTIF"), "{p}");
        a.set("ADCON3", 0x56); // without SOI it goes on
        a.go();
        for _ in 0..400 {
            a.step();
        }
        assert_eq!(a.get("ADCON0") & 1, 1, "{p}");
        assert!(a.get("ADCNT") > 9, "{p}");
    }
}

#[test]
fn a_full_accumulator_overflows() {
    for p in PARTS {
        let full = if matches!(p, "18F16Q41" | "16F17146") { 4095u16 } else { 1023 };
        let mut a = Adc::new(p, &[full]);
        // 64 full-scale samples fit: 1023 * 64 = 65472 in 16 bits, 4095 * 64 = 262080 in 18
        a.set("ADRPT", 64);
        a.set("ADCON2", 0x6B);
        a.set("ADCON3", 0x56);
        a.set16("ADUTH", 0x7FFF);
        a.convert(0);
        assert_eq!((a.acc(), a.get16("ADFLTR"), a.get("ADSTAT") & 0x80), (u32::from(full) * 64, full, 0), "{p}");
        assert!(!a.flag("ADTIF"), "{p}");
        a.set("ADCON2", 0x61); // accumulate on
        let limit: u32 = if p == "18F27Q10" { 65535 } else { 262143 };
        let mut sum = u32::from(full) * 64;
        while sum + u32::from(full) <= limit {
            a.convert(0);
            sum += u32::from(full);
            assert_eq!(a.get("ADSTAT") & 0x80, 0, "{p}: {sum}");
        }
        a.convert(0);
        assert_eq!((a.acc(), a.get("ADSTAT") & 0x80), (sum + u32::from(full) - limit - 1, 0x80), "{p}");
        assert!(a.flag("ADTIF"), "{p}: an overflow signals the threshold interrupt");
        a.set("ADSTAT", 0x70);
        assert_eq!(a.get("ADSTAT") & 0x80, 0, "{p}: AOV is cleared by writing 0");
        a.set("ADSTAT", 0x80);
        assert_eq!(a.get("ADSTAT") & 0x80, 0, "{p}: and cannot be set");
    }
}

#[test]
fn adstat_shows_the_stage() {
    for p in PARTS {
        let mut a = Adc::new(p, &[5]);
        a.set("ADCLK", 7);
        a.set("ADPREL".trim_end_matches(if p == "18F27Q10" { "L" } else { "" }), 40);
        a.set("ADACQL".trim_end_matches(if p == "18F27Q10" { "L" } else { "" }), 60);
        a.go();
        let mut seen = vec![a.get("ADSTAT") & 7];
        while a.get("ADCON0") & 1 != 0 {
            a.step();
            let s = a.get("ADSTAT") & 7;
            if seen.last() != Some(&s) {
                seen.push(s);
            }
        }
        assert_eq!(seen, [1, 2, 3, 0], "{p}");
    }
}

#[test]
fn the_differential_mode_accumulates_with_its_sign() {
    let mut a = Adc::new("16F17146", &[100, 400]);
    a.set("ADCON0", 0x86); // IC = 1, right justified two's complement
    a.set("ADNCH", 1);
    a.set("ADRPT", 4);
    a.set("ADCON2", 0x2B); // CRS = 2, burst of 4
    a.set("ADCON3", 0x51); // ADFLTR - ADSTPT < ADLTH
    a.set16("ADLTH", -200);
    a.convert(0);
    assert_eq!((a.get16("ADRES") as i16, a.acc(), a.get16("ADFLTR") as i16, a.get16("ADERR") as i16), (-300, -1200i32 as u32 & 0x3FFFF, -300, -300));
    assert!(a.flag("ADTIF"));
}

#[test]
fn the_registers_of_the_unit_count_as_modelled() {
    for p in PARTS {
        let mut a = Adc::new(p, &[5]);
        for r in ["ADCON1", "ADCON2", "ADCON3", "ADCLK", "ADRPT", "ADPCH"] {
            a.set(r, 0);
        }
        a.set16("ADSTPT", 1);
        a.set16("ADLTH", 1);
        a.set16("ADUTH", 1);
        a.convert(0);
        for r in ["ADRES", "ADPREV", "ADFLTR", "ADERR", "ADACC"] {
            a.get16(r);
        }
        a.get("ADSTAT");
        a.get("ADCNT");
        let left = match &a.core { Core::P18(m) => &m.cpu.m.unmodelled, Core::P16(m) => &m.cpu.unmodelled };
        assert!(left.is_empty(), "{p}: {left:?}"); // `basil-sim --strict` stops on any
    }
}

/// Whether a pair overflows ADACC is a matter of the sum after both samples, not of the value between them.
#[test]
fn a_pair_overflows_by_its_difference() {
    for p in PARTS {
        // ADACC = the most negative number + 100
        for (s1, s2, over) in [(200u16, 300u16, false), (300, 100, true)] {
            let mut a = Adc::new(p, &[s1, s2]);
            a.set("ADCON1", 1);
            a.set("ADCON2", 0x69); // CRS = 6: ADFLTR stays small
            if p == "18F27Q10" {
                a.set16("ADACC", 0x8064);
            } else {
                a.set("ADACCU", 2);
                a.set16("ADACC", 100);
            }
            a.convert(0);
            a.convert(1);
            assert_eq!(a.get("ADSTAT") & 0x80 != 0, over, "{p}: {s2} - {s1}");
        }
    }
}

/// ADFLTR is a signed 16-bit number and its overflow sets AOV, except on the Q10 (DS40002043F 33.7.5: ADACC or ADERR only).
#[test]
fn the_filter_register_overflows_above_32767() {
    for p in PARTS {
        let mut a = Adc::new(p, &[1000]);
        a.set("ADCON2", 0x09); // CRS = 0: ADFLTR = ADACC
        for n in 1..=33u32 {
            a.convert(0);
            assert_eq!((a.acc(), a.get16("ADFLTR")), (n * 1000, n as u16 * 1000), "{p}");
            assert_eq!(a.get("ADSTAT") & 0x80 != 0, n == 33 && p != "18F27Q10", "{p}: {n}000");
        }
    }
}

/// Double samples without precharge and acquisition: errata DS80000901 1.1.2 (Q41) and DS80001009 1.1.1 (PIC16F17126/46).
#[test]
fn the_double_sample_erratum_is_noted() {
    for p in PARTS {
        let acq = if p == "18F27Q10" { "ADACQ" } else { "ADACQL" };
        for (dsen, n, noted) in [(1, 0, true), (1, 1, false), (0, 0, false)] {
            let mut a = Adc::new(p, &[5]);
            a.set("ADCON1", dsen);
            a.set(acq, n);
            a.convert(0);
            a.step();
            assert_eq!(a.notes().contains("maximum acquisition time"), noted && matches!(p, "18F16Q41" | "16F17146"), "{p} DSEN {dsen} ADACQ {n}: {}", a.notes());
        }
    }
}
