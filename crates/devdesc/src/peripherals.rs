//! The special function registers grouped by the peripheral they belong to, for a register list in a debugger.
//!
//! The device files do not say which peripheral a register belongs to (`Sfr::module` is the name of the silicon block, and many
//! registers have none), so the group comes from the register's name. The names follow one scheme per family, and the patterns
//! below cover all of them; a register they do not know is listed under `Other`.

use crate::{Device, Field, Joined, Sfr};

/// Pattern and group. `#` stands for a number and `@` for one capital letter: what they match takes the place of the same sign in the
/// group's name. A `*` at the end (or the start) stands for anything. The first pattern that fits counts.
const GROUPS: &[(&str, &str)] = &[
    ("*PPS", "Pin select (PPS)"),
    ("PPSLOCK", "Pin select (PPS)"),
    ("CLBPPSCON#", "Pin select (PPS)"),
    ("RPINR#", "Pin select (PPS)"),
    ("RPOR#", "Pin select (PPS)"),
    ("RPCON", "Pin select (PPS)"),
    // CPU
    ("STATUS*", "CPU"),
    ("WREG*", "CPU"),
    ("BSR*", "CPU"),
    ("PC", "CPU"),
    ("PCLKCON", "PWM"),
    ("PCL*", "CPU"),
    ("PCH", "CPU"),
    ("FSR#*", "CPU"),
    ("PROD*", "CPU"),
    ("TOS*", "CPU"),
    ("STKPTR", "CPU"),
    ("TBLPTR*", "CPU"),
    ("TABLAT", "CPU"),
    ("SHADCON", "CPU"),
    ("SR", "CPU"),
    ("CORCON", "CPU"),
    ("ACC@*", "CPU"),
    ("SPLIM", "CPU"),
    ("DSRPAG", "CPU"),
    ("DSWPAG", "CPU"),
    ("RCOUNT", "CPU"),
    ("DCOUNT", "CPU"),
    ("DOSTART*", "CPU"),
    ("DOEND*", "CPU"),
    ("MODCON", "CPU"),
    ("XMOD*", "CPU"),
    ("YMOD*", "CPU"),
    ("XBREV", "CPU"),
    ("DISICNT", "CPU"),
    ("TBLPAG", "CPU"),
    ("YPAG", "CPU"),
    ("MSTRPR", "CPU"),
    ("CTXTSTAT", "CPU"),
    ("DPC@", "CPU"),
    ("FEX*", "CPU"),
    ("VISI", "CPU"),
    ("APP@", "CPU"),
    ("STRO*", "CPU"),
    ("PCTRAP@", "CPU"),
    // interrupts
    ("INTCON*", "Interrupts"),
    ("INTTREG", "Interrupts"),
    ("PIR#", "Interrupts"),
    ("PIE#", "Interrupts"),
    ("IPR#", "Interrupts"),
    ("IVT*", "Interrupts"),
    ("IFS#", "Interrupts"),
    ("IEC#", "Interrupts"),
    ("IPC#", "Interrupts"),
    // ports
    ("PORT@", "Port @"),
    ("LAT@", "Port @"),
    ("TRIS@", "Port @"),
    ("ANSEL@", "Port @"),
    ("WPU@", "Port @"),
    ("ODC@", "Port @"),
    ("ODCON@", "Port @"),
    ("SLRCON@", "Port @"),
    ("INLVL@", "Port @"),
    ("IOC@", "Port @"),
    ("IOC@@", "Port @"),
    ("R@#I#C", "Port @"),
    ("CNCON@", "Port @"),
    ("CNEN#@", "Port @"),
    ("CNF@", "Port @"),
    ("CNPD@", "Port @"),
    ("CNPU@", "Port @"),
    ("CNSTAT@", "Port @"),
    ("SLRCON", "Ports"),
    ("CCDCON", "Ports"),
    // clocks, reset, power
    ("OSC*", "Oscillator"),
    ("ACTCON", "Oscillator"),
    ("FSCMCON", "Oscillator"),
    ("CLKDIV", "Oscillator"),
    ("PLL*", "Oscillator"),
    ("DCO*", "Oscillator"),
    ("CLKR*", "Reference clock"),
    ("REFO*", "Reference clock"),
    ("PCON#", "Reset and power"),
    ("RCON", "Reset and power"),
    ("BORCON", "Reset and power"),
    ("VREGCON", "Reset and power"),
    ("CPUDOZE", "Reset and power"),
    ("PMD*", "Module disable (PMD)"),
    ("WDT*", "Watchdog"),
    ("DMT*", "Deadman timer"),
    // timers, compare, PWM
    ("TMR#*", "Timer #"),
    ("PR#", "Timer #"),
    ("T#*", "Timer #"),
    ("CCP#*", "CCP #"),
    ("CCPR#*", "CCP #"),
    ("ECCP#AS", "CCP #"),
    ("PSTR#CON", "CCP #"),
    ("CCPTMRS*", "CCP"),
    ("PWM#*", "PWM #"),
    ("PWM*", "PWM"),
    ("PG#*", "PWM #"),
    ("FSCL", "PWM"),
    ("FSMINPER", "PWM"),
    ("LFSR", "PWM"),
    ("MDC", "PWM"),
    ("MPER", "PWM"),
    ("MPHASE", "PWM"),
    ("CMBTRIG@", "PWM"),
    ("LOGCON@", "PWM"),
    ("CWG#*", "CWG #"),
    ("NCO#*", "NCO #"),
    ("SMT#*", "SMT #"),
    ("QEI#*", "QEI #"),
    ("POS#*", "QEI #"),
    ("VEL#*", "QEI #"),
    ("INDX#*", "QEI #"),
    ("INT#*", "QEI #"),
    // serial
    ("RC#REG", "UART #"),
    ("RC#STA", "UART #"),
    ("TX#REG", "UART #"),
    ("TX#STA", "UART #"),
    ("SP#BRG*", "UART #"),
    ("BAUD#CON", "UART #"),
    ("RCREG#", "UART #"),
    ("RCSTA#", "UART #"),
    ("TXREG#", "UART #"),
    ("TXSTA#", "UART #"),
    ("SPBRG#", "UART #"),
    ("SPBRGH#", "UART #"),
    ("BAUDCON#", "UART #"),
    ("U#*", "UART #"),
    ("SSP#*", "MSSP #"),
    ("SPI#*", "SPI #"),
    ("I2C#*", "I2C #"),
    ("SENT#*", "SENT #"),
    // analog
    ("AD*", "ADC"),
    ("CM#*", "Comparator #"),
    ("CMOUT", "Comparators"),
    ("DAC#*", "DAC #"),
    ("SLP#*", "DAC #"),
    ("DACCON#", "DAC"),
    ("DACCTRL*", "DAC"),
    ("VREFCON0", "Fixed voltage reference"),
    ("VREFCON#", "DAC"),
    ("FVRCON", "Fixed voltage reference"),
    ("OPA#*", "Op amp #"),
    ("AMPCON*", "Op amps"),
    ("HLVDCON*", "HLVD"),
    ("ZCDCON", "Zero-cross detection"),
    ("CPCON", "Charge pump"),
    ("CTMU*", "CTMU"),
    ("BIASCON", "Current bias"),
    ("IBIASCON@", "Current bias"),
    // the rest
    ("CLC#*", "CLC #"),
    ("CLC*", "CLC"),
    ("CLB*", "CLB"),
    ("SRCON#", "SR latch"),
    ("MD*", "Modulator"),
    ("SCANPR", "System arbiter"),
    ("ISRPR", "System arbiter"),
    ("MAINPR", "System arbiter"),
    ("DMA#PR", "System arbiter"),
    ("PRLOCK", "System arbiter"),
    ("CRC*", "CRC"),
    ("SCAN*", "CRC"),
    ("NVM*", "NVM"),
    ("EE*", "NVM"),
    ("DMACH#", "DMA #"),
    ("DMACNT#", "DMA #"),
    ("DMASRC#", "DMA #"),
    ("DMADST#", "DMA #"),
    ("DMAINT#", "DMA #"),
    ("DMA*", "DMA"),
    ("PTG*", "PTG"),
    ("ECC*", "ECC"),
    ("MBISTCON", "Memory self-test"),
    ("ICSP*", "Programming (ICSP)"),
];

/// Registers whose address only stands for the one an FSR points to.
const INDIRECT: &[&str] = &["INDF#", "POSTINC#", "POSTDEC#", "PREINC#", "PLUSW#"];

/// The number and the letter `#` and `@` stand for when `pattern` fits `name`.
fn fits(pattern: &str, name: &str) -> Option<(String, String)> {
    if let Some(end) = pattern.strip_prefix('*') {
        return name.ends_with(end).then(Default::default);
    }
    let (mut number, mut letter) = (String::new(), String::new());
    let mut rest = name;
    for c in pattern.chars() {
        match c {
            '*' => return Some((number, letter)),
            '#' => {
                let n = rest.bytes().take_while(u8::is_ascii_digit).count();
                if n == 0 {
                    return None;
                }
                if number.is_empty() {
                    number = rest[..n].into();
                }
                rest = &rest[n..];
            }
            '@' => {
                let l = rest.chars().next().filter(char::is_ascii_uppercase)?;
                if letter.is_empty() {
                    letter.push(l);
                }
                rest = &rest[1..];
            }
            c => rest = rest.strip_prefix(c)?,
        }
    }
    rest.is_empty().then_some((number, letter))
}

/// Names in the order a person expects: `PIR2` before `PIR10`.
fn natural(name: &str) -> Vec<(u64, char)> {
    let mut out = Vec::new();
    let mut chars = name.chars().peekable();
    while let Some(c) = chars.next() {
        match c.to_digit(10) {
            Some(d) => {
                let mut n = u64::from(d);
                while let Some(d) = chars.peek().and_then(|c| c.to_digit(10)) {
                    n = n.saturating_mul(10).saturating_add(u64::from(d));
                    chars.next();
                }
                out.push((n, '0'));
            }
            None => out.push((0, c.to_ascii_uppercase())),
        }
    }
    // numbers before letters
    out.into_iter().map(|(n, c)| if c == '0' { (n, c) } else { (u64::MAX, c) }).collect()
}

/// A line of a group.
#[derive(Debug, Clone)]
pub enum Entry<'a> {
    Register(&'a Sfr),
    /// A register of several others (`TMR1` = `TMR1L`, `TMR1H`), least significant first.
    Joined(&'a Joined, Vec<&'a Sfr>),
}

impl Entry<'_> {
    pub fn name(&self) -> &str {
        match self {
            Entry::Register(s) => &s.name,
            Entry::Joined(j, _) => &j.name,
        }
    }
}

/// The registers of one peripheral, by name.
#[derive(Debug, Clone)]
pub struct Group<'a> {
    pub name: String,
    pub entries: Vec<Entry<'a>>,
}

impl Device {
    /// The registers of the part by peripheral, groups and registers in alphabetical order. The bytes of a joined register are in it
    /// only. The addresses that stand for indirect access (`INDF0`, `POSTINC0` ...) are left out: they are no registers of their own.
    pub fn peripherals(&self) -> Vec<Group<'_>> {
        // on the PIC18-K22 PWMxCON belongs to the enhanced CCP module x
        let eccp = self.sfr.iter().any(|s| fits("ECCP#AS", &s.name).is_some());
        let group = |name: &str| match GROUPS.iter().find_map(|(p, g)| fits(p, name).map(|m| (g, m))) {
            Some((&"PWM #", (n, _))) if eccp => format!("CCP {n}"),
            Some((g, (n, l))) => g.replace('#', &n).replace('@', &l),
            None => "Other".to_string(),
        };
        let mut joined: Vec<Entry> = Vec::new();
        for j in &self.joined {
            let members: Vec<&Sfr> = j.members.iter().filter_map(|m| self.sfr.iter().find(|s| s.name == *m)).collect();
            let taken = |s: &Sfr| joined.iter().any(|e| matches!(e, Entry::Joined(_, m) if m.iter().any(|x| x.addr == s.addr)));
            if members.len() == j.members.len() && !members.is_empty() && !members.iter().any(|s| taken(s)) {
                joined.push(Entry::Joined(j, members));
            }
        }
        let single = self.sfr.iter().filter(|s| !joined.iter().any(|e| matches!(e, Entry::Joined(_, m) if m.iter().any(|x| std::ptr::eq(*x, *s)))));
        let mut groups: Vec<Group> = Vec::new();
        for e in single.map(Entry::Register).chain(joined.iter().cloned()) {
            let first = match &e {
                Entry::Register(s) => &s.name,
                Entry::Joined(_, m) => &m[0].name,
            };
            if INDIRECT.iter().any(|p| fits(p, first).is_some()) {
                continue;
            }
            let name = group(first);
            match groups.iter_mut().find(|g| g.name == name) {
                Some(g) => g.entries.push(e),
                None => groups.push(Group { name, entries: vec![e] }),
            }
        }
        for g in &mut groups {
            g.entries.sort_by_cached_key(|e| natural(e.name()));
        }
        groups.sort_by_cached_key(|g| (g.name == "Other", natural(&g.name)));
        groups
    }
}

impl Sfr {
    /// The bit fields a list shows, from the most significant down: the ones with current names, and those with old names only where no
    /// other field has the bits. A field that is the whole register is left out.
    pub fn shown_fields(&self) -> Vec<&Field> {
        let bits = |f: &Field| ((1u64 << f.width.min(32)) - 1) << f.pos;
        let used: u64 = self.fields.iter().map(bits).fold(0, |a, b| a | b);
        let old = self.legacy.iter().filter(|f| bits(f) & used == 0);
        let mut out: Vec<&Field> = self.fields.iter().chain(old).filter(|f| f.width > 0 && f.width < self.width).collect();
        out.sort_by_key(|f| std::cmp::Reverse(f.pos));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    fn devices() -> Vec<PathBuf> {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../devices");
        let mut all: Vec<PathBuf> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|e| e == "toml") && !p.to_string_lossy().ends_with(".expect.toml")).collect();
        all.sort();
        all
    }
    fn device(part: &str) -> Device {
        Device::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../devices/{part}.toml"))).unwrap()
    }
    fn of(d: &Device, register: &str) -> String {
        let has = |e: &Entry| e.name() == register || matches!(e, Entry::Joined(_, m) if m.iter().any(|s| s.name == register));
        d.peripherals().into_iter().find(|g| g.entries.iter().any(has)).unwrap_or_else(|| panic!("no {register}")).name
    }

    #[test]
    fn every_register_of_every_part_is_listed_once_in_a_named_group() {
        let all = devices();
        assert!(all.len() > 80, "{}", all.len());
        for path in all {
            let d = Device::load(&path).unwrap();
            let mut listed: Vec<&str> = Vec::new();
            for g in d.peripherals() {
                assert!(!g.name.contains(['#', '@']) && !g.name.ends_with(' '), "{path:?}: {}", g.name);
                for e in &g.entries {
                    match e {
                        Entry::Register(s) => listed.push(&s.name),
                        Entry::Joined(_, m) => listed.extend(m.iter().map(|s| s.name.as_str())),
                    }
                    let known = ["UMTOA", "JDATA"].iter().any(|k| e.name().starts_with(k));
                    assert_eq!(g.name == "Other", known, "{path:?}: {} in {}", e.name(), g.name);
                }
            }
            let mut want: Vec<&str> = d.sfr.iter().map(|s| s.name.as_str()).filter(|n| !INDIRECT.iter().any(|p| fits(p, n).is_some())).collect();
            listed.sort_unstable();
            want.sort_unstable();
            assert_eq!(listed, want, "{path:?}");
        }
    }

    #[test]
    fn registers_go_to_their_peripheral() {
        for (part, pairs) in [
            ("18F27Q10", &[("T0CKIPPS", "Pin select (PPS)"), ("T0CON0", "Timer 0"), ("TMR1H", "Timer 1"), ("T2PR", "Timer 2"), ("PWM3CON", "PWM 3"), ("CCPTMRS", "CCP"), ("RC1STA", "UART 1"), ("IOCBF", "Port B"), ("PCON0", "Reset and power"), ("PCLATH", "CPU"), ("SCANCON0", "CRC"), ("MDSRC", "Modulator")][..]),
            ("18F25K22", &[("PWM2CON", "CCP 2"), ("ECCP2AS", "CCP 2"), ("PSTR2CON", "CCP 2"), ("PR4", "Timer 4"), ("SPBRGH2", "UART 2"), ("BAUDCON1", "UART 1"), ("VREFCON0", "Fixed voltage reference"), ("VREFCON1", "DAC"), ("IOCB", "Port B"), ("SLRCON", "Ports"), ("INTCON2", "Interrupts")][..]),
            ("18F16Q41", &[("I2C1CON0", "I2C 1"), ("U2CON1", "UART 2"), ("DMAnCON0", "DMA"), ("DMA1PR", "System arbiter"), ("CLCnSEL0", "CLC"), ("PWM1S1P1H", "PWM 1"), ("PWMEN", "PWM"), ("RB4I2C", "Port B"), ("IVTBASEL", "Interrupts"), ("MD1CON0", "Modulator"), ("STATUS_CSHAD", "CPU")][..]),
            ("16F17146", &[("INTPPS", "Pin select (PPS)"), ("OPA1CON0", "Op amp 1"), ("CPCON", "Charge pump"), ("PIE3", "Interrupts"), ("ADCG1A", "ADC")][..]),
            ("DSPIC33CK64MC105", &[("PCLKCON", "PWM"), ("PCL", "CPU"), ("PG2DC", "PWM 2"), ("CCP1CON1L", "CCP 1"), ("INT1TMRL", "QEI 1"), ("INTCON2", "Interrupts"), ("IPC12", "Interrupts"), ("RPINR3", "Pin select (PPS)"), ("MDC", "PWM"), ("DMACH2", "DMA 2"), ("DMACON", "DMA"), ("CNEN0B", "Port B"), ("WREG15", "CPU"), ("U1STAH", "UART 1"), ("DAC1DATH", "DAC 1"), ("RCON", "Reset and power")][..]),
        ] {
            let d = device(part);
            for (r, g) in pairs {
                assert_eq!(of(&d, r), *g, "{part} {r}");
            }
        }
    }

    #[test]
    fn groups_and_registers_are_in_natural_order_and_bytes_are_in_their_joined_register() {
        let d = device("18F16Q41");
        let groups = d.peripherals();
        let names: Vec<&str> = groups.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names[0], "ADC");
        assert!(names.windows(2).all(|w| natural(w[0]) < natural(w[1])), "{names:?}");
        let irq: Vec<&str> = groups.iter().find(|g| g.name == "Interrupts").unwrap().entries.iter().map(Entry::name).filter(|n| n.starts_with("PIR")).collect();
        assert_eq!(irq, (0..=10).map(|n| format!("PIR{n}")).collect::<Vec<_>>());
        let t1 = groups.iter().find(|g| g.name == "Timer 1").unwrap();
        assert!(t1.entries.iter().any(|e| matches!(e, Entry::Joined(j, m) if j.name == "TMR1" && m[0].name == "TMR1L" && m[1].name == "TMR1H")));
        assert!(!t1.entries.iter().any(|e| e.name() == "TMR1L"));
    }

    #[test]
    fn fields_are_shown_once_with_their_current_names() {
        let d = device("18F16Q41");
        let show = |r: &str| d.find_sfr(r).unwrap().shown_fields().iter().map(|f| f.name.clone()).collect::<Vec<_>>();
        assert_eq!(show("I2C1CON0"), ["EN", "RSEN", "S", "CSTR", "MDR", "MODE"]);
        assert_eq!(show("TMR1L"), [""; 0], "the whole register is no field");
        assert_eq!(show("PORTA"), ["RA5", "RA4", "RA3", "RA2", "RA1", "RA0"]);
        for path in devices() {
            let d = Device::load(&path).unwrap();
            for s in &d.sfr {
                let f = s.shown_fields();
                assert!(f.iter().all(|f| u32::from(f.pos) + u32::from(f.width) <= u32::from(s.width)), "{path:?} {}", s.name);
            }
        }
    }
}
