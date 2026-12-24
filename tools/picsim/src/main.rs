//! `basil-sim prog.hex|prog.elf|prog.cof --device 18F16Q41 [--asm prog.S] [--until __halt] [--dump T_R1:2,T_R2] [--bp SYM,SYM] [--bp-max N] [--config] [--stim FILE]`
//! `--speed max|R` limits the run to a fraction R of real time (`1` = real time, `0.5`, `1/10`...) at `--fosc MHZ` (default derived from firmware oscillator settings); the default is `max`.
//! `--bp` prints the cycle count each time one of the symbols is reached (at most `--bp-max`, default 20).

use picsim::log::Log;
use picsim::pace::{parse_ratio, Pace};
use picsim::periph::I2cEv;
use picsim::{Machine, Stop};
use std::path::PathBuf;
use std::process::ExitCode;

/// The text `--help` prints; the usage error on a missing program prints its synopsis lines.
const HELP: &str = "\
usage: basil-sim prog.hex|prog.elf|prog.cof [--device PART] [--devices DIR]
                 [--asm prog.S] [--until SYMBOL] [--max-cycles N]
                 [--stim FILE] [--dump NAME[:BYTES],...]
                 [--bp SYMBOL,...] [--bp-max N]
                 [--strict] [--trace FROM-TO] [--trace-regs NAME,...] [--config]
                 [--speed max|RATIO] [--fosc MHZ]
       basil-sim --help | --version

  --device PART         the part, a file in the devices folder without .toml (default: the part
                        the ELF or a COFF build names, else 18F27Q10)
  --devices DIR         folder holding the device files (else $PICSIM_DEVICES, devices/ beside
                        the executable, ../share/picsim/devices, then the build workspace)
  --asm FILE            assembly listing to take symbols from (default <hex>.S)
  --until SYMBOL        stop when the PC reaches SYMBOL (default __halt)
  --max-cycles N        stop after N instruction cycles (default 2000000000)
  --stim FILE           stimulus file
  --dump NAME[:N],...   after the run print these symbols, SFRs or addresses (0x20), N bytes (1..65536) each
  --bp SYMBOL,...       print a line each time one of these is reached
  --bp-max N            stop after N breakpoint hits (default 20)
  --trace FROM-TO       print every instruction from cycle FROM to TO (FROM <= TO), then exit
  --trace-regs NAME,... the registers each --trace line shows
  --strict              fail on the first access to an unmodelled SFR (exit 3)
  --config              print the configuration words (PIC18 only)
  --speed max|R         run at a fraction R of real time (default max)
  --fosc MHZ            override firmware Fosc, up to the family's highest (32 MHz PIC16,
                        64 MHz PIC18, 200 MHz dsPIC33); default follows firmware
  -h, --help            print this help and exit
  -V, --version         print the version and exit
";

fn main() -> ExitCode {
    match run() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("basil-sim: {e}");
            ExitCode::from(2)
        }
    }
}

fn run() -> Result<ExitCode, String> {
    let mut args = std::env::args().skip(1);
    let mut trace: Option<(u64, u64)> = None;
    let mut trace_regs = None::<Vec<String>>;
    let (mut bps, mut bp_max) = (Vec::<String>::new(), 20usize);
    let mut show_cfg = false;
    let mut strict = false;
    let mut device_given = false;
    let (mut speed, mut fosc) = (0.0f64, None::<f64>);
    let mut stim = None::<PathBuf>;
    let mut until_given = false;
    let (mut hex, mut device, mut asm, mut until, mut dump, mut max) =
        (None::<PathBuf>, String::from("18F27Q10"), None::<PathBuf>, Some(String::from("__halt")), Vec::new(), 2_000_000_000u64);
    let mut root = devdesc::devices_dir(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../devices"));
    while let Some(a) = args.next() {
        let mut val = |n: &str| args.next().ok_or(format!("{n} needs a value"));
        match a.as_str() {
            "--version" | "-V" => {
                println!("basil-sim {}", env!("CARGO_PKG_VERSION"));
                return Ok(ExitCode::SUCCESS);
            }
            "--help" | "-h" => {
                print!("{HELP}");
                return Ok(ExitCode::SUCCESS);
            }
            "--device" => {
                device = val("--device")?;
                device_given = true;
            }
            "--devices" => root = PathBuf::from(val("--devices")?),
            "--asm" => asm = Some(PathBuf::from(val("--asm")?)),
            "--until" => {
                until = Some(val("--until")?);
                until_given = true;
            }
            "--dump" => dump = val("--dump")?.split(',').map(String::from).collect(),
            "--trace" => {
                let v = val("--trace")?;
                let (a, b) = v.split_once('-').ok_or("--trace FROM-TO (cycles)")?;
                let (a, b): (u64, u64) = (a.parse().map_err(|_| "bad --trace")?, b.parse().map_err(|_| "bad --trace")?);
                if a > b {
                    return Err(format!("--trace {v}: FROM must not be after TO"));
                }
                trace = Some((a, b));
            }
            "--trace-regs" => trace_regs = Some(val("--trace-regs")?.split(',').map(String::from).collect()),
            "--strict" => strict = true,
            "--config" => show_cfg = true,
            "--speed" => speed = parse_ratio(&val("--speed")?)?,
            "--fosc" => {
                let f: f64 = val("--fosc")?.parse().map_err(|_| "bad --fosc (MHz)")?;
                // the part's own limit is checked once the device is known (32, 64 or 200 MHz)
                if !(f > 0.0 && f.is_finite()) {
                    return Err("--fosc must be a positive number of MHz".into());
                }
                fosc = Some(f);
            }
            "--stim" => stim = Some(PathBuf::from(val("--stim")?)),
            "--bp" => bps = val("--bp")?.split(',').map(String::from).collect(),
            "--bp-max" => bp_max = val("--bp-max")?.parse().map_err(|_| "bad --bp-max")?,
            "--max-cycles" => max = val("--max-cycles")?.parse().map_err(|_| "bad --max-cycles")?,
            s if s.starts_with('-') && s.len() > 1 => return Err(format!("unknown option {s} (see --help)")),
            _ => match &hex {
                Some(h) => return Err(format!("two programs given: {} and {a} (give one)", h.display())),
                None => hex = Some(PathBuf::from(a)),
            },
        }
    }
    let hex = hex.ok_or_else(|| HELP.split("\n\n").next().unwrap_or(HELP).to_string() + "\n(see --help)")?;
    // Without --device the part comes from the program's ELF, as in pic-sim and the debug adapter, or from a COFF build's
    // log; the default part is only for a bare hex.
    let mut detected = false;
    if !device_given
        && let Some(p) = picsim::debuginfo::elf_for(&hex).and_then(|e| std::fs::read(e).ok()).and_then(|b| picsim::debuginfo::device_of(&b))
    {
        if root.join(format!("{p}.toml")).is_file() {
            (device, detected) = (p, true);
        } else {
            eprintln!("note: the ELF names the {p}, which has no device file: running on the {device} (--device picks the part)");
        }
    } else if !device_given && let Some(p) = picsim::cofinfo::device_of_listing(&hex) {
        // a program built by a BASIC compiler that writes a COFF file: its build log or listing names the part
        (device, detected) = (p, true);
    }
    let path = root.join(format!("{device}.toml"));
    let found = if detected { " (the part the program names; --device picks another)" } else { "" };
    let dev = devdesc::Device::load(&path).map_err(|e| format!("{}: {e}{found}", path.display()))?;
    // Explicit clocks are limited to the device maximum; otherwise follow firmware.
    if fosc.is_some_and(|f| f > dev.fosc_max_mhz()) {
        return Err(format!("--fosc {}: the {} runs at most at {} MHz", fosc.unwrap(), dev.device.name, dev.fosc_max_mhz()));
    }
    let mut pace = if speed > 0.0 { Some(Pace::new(speed, fosc.unwrap_or(dev.fosc_max_mhz()))) } else { None };
    if dev.device.family == "pic16e" {
        if show_cfg {
            return Err("--config is not supported for PIC16 parts yet".into());
        }
        return run16(dev, &hex, asm, stim, until, until_given, &dump, max, trace, trace_regs, &bps, bp_max, &mut pace, strict, fosc);
    }
    if dev.device.family == "dspic33" {
        if show_cfg {
            return Err("--config is not supported for dsPIC33 parts yet".into());
        }
        return run_ds(dev, &hex, asm, stim, until, until_given, &dump, max, trace, trace_regs, &bps, bp_max, &mut pace, strict, fosc);
    }
    let mut m = Machine::new(dev)?;
    m.strict = strict;
    let given = hex.clone();
    let hex = picsim::lines::program_hex(&hex)?;
    m.load_hex(&std::fs::read_to_string(&hex).map_err(|e| format!("{}: {e}", hex.display()))?)?;
    if show_cfg {
        let line: Vec<String> = m.cpu.cfg.fields().map(|(k, v)| format!("{k}={v}")).collect();
        println!("config: {}", line.join(" "));
        for n in ["OSCCON1", "OSCCON2", "OSCFRQ", "WDTCON0", "WDTCON1"] {
            if let Some(s) = m.dev.find_sfr(n) {
                println!("  {n} = {:#04x}", m.cpu.m.mem[s.addr as usize]);
            }
        }
    }
    if let Some(f) = &stim {
        m.load_stimulus(&std::fs::read_to_string(f).map_err(|e| format!("{}: {e}", f.display()))?).map_err(|e| format!("{}: {e}", f.display()))?;
    }
    if let Some(f) = fosc { m.cpu.p.board.fosc_mhz = f; }
    let asm = asm.unwrap_or_else(|| hex.with_extension("S"));
    if let Ok(t) = std::fs::read_to_string(&asm) {
        m.load_symbols_from_asm(&t);
    }
    // Routines, variables and `__halt` from the ELF when there is one (basil -g); the listing's symbols win.
    if let Some(e) = picsim::debuginfo::elf_for(&given) {
        if let Err(e) = m.load_elf(&e) {
            eprintln!("note: {e}");
        }
    } else if let Some(c) = picsim::cofinfo::cof_for(&given) {
        if let Err(e) = m.load_cof(&c) {
            eprintln!("note: {e}");
        }
    }
    let until = default_until(until, until_given, m.syms.contains_key("__halt"));
    let stop_at = match &until {
        _ if !until_given => m.halt(),
        Some(s) => Some(sym(&m.syms, &m.debug, s)?.ok_or(format!("symbol {s} not found (no {})", asm.display()))?),
        None => None,
    };
    m.until_routine = until_given && stop_at.is_some_and(|a| m.debug.is_routine_entry(a));
    if let Some((from, to)) = trace {
        let regs = trace_columns(&m.dev, trace_regs, &["TMR0L", "PIR0", "INTCON0", "INTCON"])?;
        m.run(None, from);
        if strict && !m.cpu.m.unmodelled.is_empty() {
            return Ok(strict_failure(&m.cpu.m.unmodelled));
        }
        while m.cpu.cycles < to {
            let pc = m.cpu.pc;
            let (w, w2, w3) = (m.cpu.fetch(pc), m.cpu.fetch(pc + 2), m.cpu.fetch(pc + 4));
            let (text, _) = picsim::disasm::disasm(pc, w, w2, w3, true);
            let c0 = m.cpu.cycles;
            m.cpu.step();
            let cols: String = regs.iter().map(|(n, a)| format!(" {n}={:02X}", m.peek(*a, 1)[0])).collect();
            println!("{:>8} {:06X}  {:<28} +{} {cols}", c0, pc, text, m.cpu.cycles - c0);
            if strict && !m.cpu.m.unmodelled.is_empty() {
                return Ok(strict_failure(&m.cpu.m.unmodelled));
            }
        }
        return Ok(ExitCode::SUCCESS);
    }
    for b in &bps {
        let a = sym(&m.syms, &m.debug, b)?.ok_or(format!("symbol {b} not found"))?;
        m.breakpoints.push(a);
    }
    check_dump(&m.debug, &dump)?;
    if let Some(p) = pace.as_mut() {
        p.restart(m.cpu.cycles);
    }
    let mut stop = paced_run(&mut pace, max, &mut m, |m| (m.cpu.cycles, m.cpu.p.board.effective_fosc_mhz()), |m, n| m.run(stop_at, n));
    let mut n = 0;
    while let Stop::Breakpoint(pc) = stop {
        n += 1;
        let name = m.syms.iter().find(|(_, v)| **v == pc).map_or("?", |(k, _)| k.as_str());
        let r = |nm: &str| m.dev.find_sfr(nm).map_or(0, |x| m.cpu.m.mem[x.addr as usize]);
        println!("bp {n} {name} cycles {} tos {:#06X} TMR0L {} TMR0H {}", m.cpu.cycles, m.cpu.tos(), r("TMR0L"), r("TMR0H"));
        if n >= bp_max {
            break;
        }
        let left = max.saturating_sub(m.cpu.cycles);
        stop = paced_run(&mut pace, left, &mut m, |m| (m.cpu.cycles, m.cpu.p.board.effective_fosc_mhz()), |m, n| m.run(stop_at, n));
    }
    println!("stop: {stop:?}  cycles: {}  instructions: {}", m.cpu.cycles, m.cpu.icount);
    for d in &dump {
        let (name, len) = dump_spec(d)?;
        let addr = match num_addr(name) {
            Some(a) => a,
            None => sym(&m.syms, &m.debug, name)?.or_else(|| m.dev.find_sfr(name).map(|s| s.addr)).ok_or(format!("unknown symbol {name}"))?,
        };
        let b = m.peek(addr, len);
        let v: u64 = b.iter().rev().fold(0, |a, x| a << 8 | u64::from(*x));
        println!("{name} = {v}  ({})", b.iter().map(|x| format!("{x:02X}")).collect::<Vec<_>>().join(" "));
    }
    for n in m.cpu.p.tx.iter().map(|t| t.0).collect::<std::collections::BTreeSet<u8>>() {
        let bytes: Vec<u8> = m.cpu.p.tx.iter().filter(|t| t.0 == n).map(|t| t.2).collect();
        if !bytes.is_empty() {
            println!("tx{n}: {}", String::from_utf8_lossy(&bytes).escape_debug());
        }
    }
    report_traffic(&m.cpu.p.spi_tx, &m.cpu.p.i2c_log, &m.cpu.p.pin_log, &m.cpu.p.board, m.cpu.cycles);
    for n in &m.cpu.notes {
        eprintln!("note: {n}");
    }
    if !m.cpu.m.unmodelled.is_empty() {
        eprintln!("note: unmodelled SFRs touched: {}", m.cpu.m.unmodelled.iter().cloned().collect::<Vec<_>>().join(" "));
    }
    if stop == Stop::Unmodelled {
        return Ok(ExitCode::from(3));
    }
    Ok(if stop == Stop::Halt || until.is_none() { ExitCode::SUCCESS } else { ExitCode::from(1) })
}

/// The `spi`, `i2c`, `pins`, `led` and `oled` lines of the report, the same for the PIC18 and the PIC16.
fn report_traffic(spi: &Log<(u8, u64, u8)>, i2c: &Log<(u8, u64, I2cEv)>, pins: &Log<(u64, u8, u8, bool)>, board: &picsim::periph::Board, cycles: u64) {
    for n in 1..=2u8 {
        let bytes: Vec<String> = spi.iter().filter(|t| t.0 == n).map(|t| format!("{:02X}", t.2)).collect();
        if !bytes.is_empty() {
            println!("spi{n}: {}", bytes.join(" "));
        }
    }
    for n in 1..=2u8 {
        let ev: Vec<String> = i2c
            .iter()
            .filter(|t| t.0 == n)
            .map(|t| match t.2 {
                I2cEv::Start => "S".to_string(),
                I2cEv::Restart => "Sr".to_string(),
                I2cEv::Stop => "P".to_string(),
                I2cEv::Addr(b, ack) => format!("{:02X}{}{}", b >> 1, if b & 1 != 0 { 'R' } else { 'W' }, if ack { "" } else { "!" }),
                I2cEv::Write(b, ack) | I2cEv::Read(b, ack) => format!("{b:02X}{}", if ack { "" } else { "!" }),
            })
            .collect();
        if !ev.is_empty() {
            println!("i2c{n}: {}", ev.join(" "));
        }
    }
    if !pins.is_empty() {
        // Peripheral-driven pins (RxyPPS): time in Fosc ticks (4 per instruction cycle) and the new level.
        let ev: Vec<String> = pins.iter().map(|t| format!("R{}{}={}@{}", t.1 as char, t.2, u8::from(t.3), t.0)).collect();
        println!("pins: {}", ev.join(" "));
    }
    for l in &board.leds {
        let ev: Vec<String> = l.changes.iter().take(40).map(|(c, on)| format!("{}@{c}", u8::from(*on))).collect();
        println!(
            "led {} ({}, active {}): {}, on {} of {} cycles, {} changes{}{}",
            l.name,
            picsim::periph::pin_name(l.pin),
            if l.active_high { "high" } else { "low" },
            if l.on { "ON" } else { "off" },
            l.on_cycles,
            cycles,
            l.total_changes,
            if ev.is_empty() { "" } else { ": " },
            ev.join(" ")
        );
    }
    for (i, o) in board.oleds.iter().enumerate() {
        println!(
            "oled{} SSD1306 {:#04x} on SCL {} SDA {} ({}): {}, {} data bytes{}",
            i + 1,
            o.address,
            picsim::periph::pin_name(o.scl),
            picsim::periph::pin_name(o.sda),
            match o.bus {
                picsim::periph::Bus::Gpio => "bit-banged".to_string(),
                picsim::periph::Bus::I2c(n) => format!("I2C{n}"),
            },
            if o.on { "display on" } else { "display off" },
            o.writes,
            if o.status.is_empty() { String::new() } else { format!("; NOT WIRED: {}", o.status) }
        );
        if o.on {
            print!("{}", o.ascii());
        }
    }
}

/// The PIC16 enhanced mid-range path (docs/SIMULATOR-PLAN.md).
#[allow(clippy::too_many_arguments)]
fn run16(
    dev: devdesc::Device,
    hex: &std::path::Path,
    asm: Option<PathBuf>,
    stim: Option<PathBuf>,
    until: Option<String>,
    until_given: bool,
    dump: &[String],
    max: u64,
    trace: Option<(u64, u64)>,
    trace_regs: Option<Vec<String>>,
    bps: &[String],
    bp_max: usize,
    pace: &mut Option<Pace>,
    strict: bool,
    fosc: Option<f64>,
) -> Result<ExitCode, String> {
    let mut m = picsim::machine16::Machine16::new(dev)?;
    m.strict = strict;
    let given = hex.to_path_buf();
    let hex = picsim::lines::program_hex(hex)?;
    m.load_hex(&std::fs::read_to_string(&hex).map_err(|e| format!("{}: {e}", hex.display()))?)?;
    if let Some(f) = &stim {
        m.load_stimulus(&std::fs::read_to_string(f).map_err(|e| format!("{}: {e}", f.display()))?).map_err(|e| format!("{}: {e}", f.display()))?;
    }
    if let Some(f) = fosc { m.cpu.board.fosc_mhz = f; }
    let asm = asm.unwrap_or_else(|| hex.with_extension("S"));
    if let Ok(t) = std::fs::read_to_string(&asm) {
        m.load_symbols_from_asm(&t);
    }
    // Routines, variables and `__halt` from the ELF when there is one (basil -g, xc8-cc -g); the listing's symbols win.
    if let Some(e) = picsim::debuginfo::elf_for(&given) {
        if let Err(e) = m.load_elf(&e) {
            eprintln!("note: {e}");
        }
    } else if let Some(c) = picsim::cofinfo::cof_for(&given) {
        if let Err(e) = m.load_cof(&c) {
            eprintln!("note: {e}");
        }
    }
    let until = default_until(until, until_given, m.syms.contains_key("__halt"));
    let stop_at = match &until {
        _ if !until_given => m.halt(),
        Some(s) => Some(sym(&m.syms, &m.debug, s)?.ok_or(format!("symbol {s} not found (no {})", asm.display()))?),
        None => None,
    };
    m.until_routine = until_given && stop_at.is_some_and(|a| m.debug.is_routine_entry(a));
    if let Some((from, to)) = trace {
        let regs = trace_columns(&m.dev, trace_regs, &["WREG", "STATUS"])?;
        m.run(None, from);
        if strict && !m.cpu.unmodelled.is_empty() {
            return Ok(strict_failure(&m.cpu.unmodelled));
        }
        while m.cpu.cycles < to {
            let pc = m.cpu.pc;
            let c0 = m.cpu.cycles;
            let text = m.cpu.disasm(m.cpu.fetch(pc));
            m.cpu.step();
            let cols: String = regs.iter().map(|(n, a)| format!(" {n}={:02X}", m.peek(*a, 1)[0])).collect();
            println!("{:>8} {:04X}  {:<28} +{} {cols}", c0, pc, text, m.cpu.cycles - c0);
            if strict && !m.cpu.unmodelled.is_empty() {
                return Ok(strict_failure(&m.cpu.unmodelled));
            }
        }
        return Ok(ExitCode::SUCCESS);
    }
    for b in bps {
        m.breakpoints.push(sym(&m.syms, &m.debug, b)?.ok_or(format!("symbol {b} not found"))?);
    }
    check_dump(&m.debug, dump)?;
    if let Some(p) = pace.as_mut() {
        p.restart(m.cpu.cycles);
    }
    let mut stop = paced_run(pace, max, &mut m, |m| (m.cpu.cycles, m.cpu.board.effective_fosc_mhz()), |m, n| m.run(stop_at, n));
    let mut n = 0;
    while let Stop::Breakpoint(pc) = stop {
        n += 1;
        let name = m.syms.iter().find(|(_, v)| **v == pc).map_or("?", |(k, _)| k.as_str());
        println!("bp {n} {name} cycles {} tos {:#06X}", m.cpu.cycles, m.cpu.tos());
        if n >= bp_max {
            break;
        }
        let left = max.saturating_sub(m.cpu.cycles);
        stop = paced_run(pace, left, &mut m, |m| (m.cpu.cycles, m.cpu.board.effective_fosc_mhz()), |m, n| m.run(stop_at, n));
    }
    println!("stop: {stop:?}  cycles: {}  instructions: {}", m.cpu.cycles, m.cpu.icount);
    for d in dump {
        let (name, len) = dump_spec(d)?;
        let addr = match num_addr(name) {
            Some(a) => a,
            None => sym(&m.syms, &m.debug, name)?.or_else(|| m.dev.find_sfr(name).map(|s| s.addr)).ok_or(format!("unknown symbol {name}"))?,
        };
        let b = m.peek(addr, len);
        let v: u64 = b.iter().rev().fold(0, |a, x| a << 8 | u64::from(*x));
        println!("{name} = {v}  ({})", b.iter().map(|x| format!("{x:02X}")).collect::<Vec<_>>().join(" "));
    }
    for n in m.cpu.tx.iter().map(|t| t.0).collect::<std::collections::BTreeSet<u8>>() {
        let bytes: Vec<u8> = m.cpu.tx.iter().filter(|t| t.0 == n).map(|t| t.2).collect();
        if !bytes.is_empty() {
            println!("tx{n}: {}", String::from_utf8_lossy(&bytes).escape_debug());
        }
    }
    report_traffic(&m.cpu.spi_log, &m.cpu.i2c_log, &m.cpu.pin_log, &m.cpu.board, m.cpu.cycles);
    for n in &m.cpu.notes {
        eprintln!("note: {n}");
    }
    if !m.cpu.unmodelled.is_empty() {
        eprintln!("note: unmodelled SFRs touched: {}", m.cpu.unmodelled.iter().cloned().collect::<Vec<_>>().join(" "));
    }
    if stop == Stop::Unmodelled {
        return Ok(ExitCode::from(3));
    }
    Ok(if stop == Stop::Halt || until.is_none() { ExitCode::SUCCESS } else { ExitCode::from(1) })
}

/// The dsPIC33 path: the 16-bit core with its DSP engine and the peripherals of the dsPIC33CK.
#[allow(clippy::too_many_arguments)]
fn run_ds(
    dev: devdesc::Device,
    hex: &std::path::Path,
    asm: Option<PathBuf>,
    stim: Option<PathBuf>,
    until: Option<String>,
    until_given: bool,
    dump: &[String],
    max: u64,
    trace: Option<(u64, u64)>,
    trace_regs: Option<Vec<String>>,
    bps: &[String],
    bp_max: usize,
    pace: &mut Option<Pace>,
    strict: bool,
    fosc: Option<f64>,
) -> Result<ExitCode, String> {
    let mut m = picsim::machine_ds::MachineDs::new(dev)?;
    m.strict = strict;
    let given = hex.to_path_buf();
    let hex = picsim::lines::program_hex(hex)?;
    m.load_hex(&std::fs::read_to_string(&hex).map_err(|e| format!("{}: {e}", hex.display()))?)?;
    if let Some(f) = &stim {
        m.load_stimulus(&std::fs::read_to_string(f).map_err(|e| format!("{}: {e}", f.display()))?).map_err(|e| format!("{}: {e}", f.display()))?;
    }
    if let Some(f) = fosc {
        m.cpu.set_fosc_override(f);
    }
    let asm = asm.unwrap_or_else(|| hex.with_extension("S"));
    if let Ok(t) = std::fs::read_to_string(&asm) {
        m.load_symbols_from_asm(&t);
    }
    if let Ok(t) = std::fs::read_to_string(hex.with_extension("map")) {
        m.load_symbols_from_map(&t);
    }
    if let Some(e) = picsim::debuginfo::elf_for(&given) {
        if let Err(e) = m.load_elf(&e) {
            eprintln!("note: {e}");
        }
    }
    let until = default_until(until, until_given, m.syms.contains_key("__halt"));
    let stop_at = match &until {
        _ if !until_given => m.halt(),
        Some(s) => Some(sym(&m.syms, &m.debug, s)?.ok_or(format!("symbol {s} not found (no {})", asm.display()))?),
        None => None,
    };
    m.until_routine = until_given && stop_at.is_some_and(|a| m.debug.is_routine_entry(a));
    if let Some((from, to)) = trace {
        let regs = trace_columns(&m.dev, trace_regs, &["SR", "CORCON"])?;
        m.run(None, from);
        if strict && !m.cpu.unmodelled.is_empty() {
            return Ok(strict_failure(&m.cpu.unmodelled));
        }
        while m.cpu.cycles < to {
            let pc = m.cpu.pc;
            let c0 = m.cpu.cycles;
            let (w0, w1) = (m.cpu.fetch(pc), m.cpu.fetch(pc + 2));
            let text = picsim::dspic_isa::decode(w0, w1).map_or("?".to_string(), |d| picsim::dspic_isa::format(&d.inst, pc, false));
            m.cpu.step();
            let w: Vec<String> = (0..16).map(|i| format!("{:04X}", m.cpu.w[i])).collect();
            let cols: String = regs.iter().map(|(n, a)| format!(" {n}={:04X}", u16::from_le_bytes([m.peek(*a, 1)[0], m.peek(*a + 1, 1)[0]]))).collect();
            println!("{:>8} {:06X}  {:<34} +{} W={}{cols}", c0, pc, text, m.cpu.cycles - c0, w.join(" "));
            if strict && !m.cpu.unmodelled.is_empty() {
                return Ok(strict_failure(&m.cpu.unmodelled));
            }
        }
        return Ok(ExitCode::SUCCESS);
    }
    for b in bps {
        m.breakpoints.push(sym(&m.syms, &m.debug, b)?.ok_or(format!("symbol {b} not found"))?);
    }
    check_dump(&m.debug, dump)?;
    if let Some(p) = pace.as_mut() {
        p.clocks_per_cycle = 2.0; // Fcy = Fosc/2 (DS70005399D section 9.2)
        p.restart(m.cpu.cycles);
    }
    let fosc_of = |m: &picsim::machine_ds::MachineDs| (m.cpu.cycles, m.cpu.fosc_mhz());
    let mut stop = paced_run(pace, max, &mut m, fosc_of, |m, n| m.run(stop_at, n));
    let mut n = 0;
    while let Stop::Breakpoint(pc) = stop {
        n += 1;
        let name = m.syms.iter().find(|(_, v)| **v == pc).map_or("?", |(k, _)| k.as_str());
        println!("bp {n} {name} cycles {} sp {:#06X}", m.cpu.cycles, m.cpu.w[15]);
        if n >= bp_max {
            break;
        }
        let left = max.saturating_sub(m.cpu.cycles);
        stop = paced_run(pace, left, &mut m, fosc_of, |m, n| m.run(stop_at, n));
    }
    println!("stop: {stop:?}  cycles: {}  instructions: {}", m.cpu.cycles, m.cpu.icount);
    for d in dump {
        let (name, len) = dump_spec(d)?;
        let addr = match num_addr(name) {
            Some(a) => a,
            None => sym(&m.syms, &m.debug, name)?.or_else(|| m.dev.find_sfr(name).map(|s| s.addr)).ok_or(format!("unknown symbol {name}"))?,
        };
        let b = m.peek(addr, len);
        let v: u64 = b.iter().take(8).rev().fold(0, |a, x| a << 8 | u64::from(*x));
        println!("{name} = {v}  ({})", b.iter().map(|x| format!("{x:02X}")).collect::<Vec<_>>().join(" "));
    }
    m.cpu.report(&mut std::io::stdout());
    for n in &m.cpu.notes {
        eprintln!("note: {n}");
    }
    if !m.cpu.unmodelled.is_empty() {
        eprintln!("note: unmodelled SFRs touched: {}", m.cpu.unmodelled.iter().cloned().collect::<Vec<_>>().join(" "));
    }
    if stop == Stop::Unmodelled {
        return Ok(ExitCode::from(3));
    }
    Ok(if stop == Stop::Halt || until.is_none() { ExitCode::SUCCESS } else { ExitCode::from(1) })
}

/// The address of symbol `name`. `name@file.c` is the routine or global of that file the ELF describes; a name that is a
/// routine or global of more than one file (a `static` in each) is an error, rather than one of them picked silently.
fn sym(syms: &std::collections::BTreeMap<String, u32>, d: &picsim::debuginfo::DebugInfo, name: &str) -> Result<Option<u32>, String> {
    if let Some(e) = d.ambiguous(name) {
        return Err(e);
    }
    if picsim::debuginfo::split_file(name).1.is_some() {
        // A data address for --dump (not a constant in program memory, not a frame offset).
        return Ok(d.routine(name).map(|i| d.funcs[i].low).or_else(|| d.global(name, None).filter(|v| !v.rom && v.frame.is_none()).map(|v| v.addr)));
    }
    Ok(syms.get(name).copied())
}

/// Refuses, before the run, a `--dump` name that `sym` would refuse after it.
fn check_dump(d: &picsim::debuginfo::DebugInfo, dump: &[String]) -> Result<(), String> {
    for x in dump {
        dump_spec(x)?;
    }
    dump.iter().filter_map(|x| d.ambiguous(x.split_once(':').map_or(x.as_str(), |p| p.0))).next().map_or(Ok(()), Err)
}

/// A `--dump` name that is a data address: `0x` and hex digits, or decimal digits.
fn num_addr(name: &str) -> Option<u32> {
    match name.strip_prefix("0x").or_else(|| name.strip_prefix("0X")) {
        Some(h) => u32::from_str_radix(h, 16).ok(),
        None if name.bytes().all(|c| c.is_ascii_digit()) => name.parse().ok(),
        None => None,
    }
}

/// Longest `--dump NAME:LEN`: more than any PIC data space, small enough to allocate (C1).
const DUMP_MAX: usize = 65536;

/// A `--dump` entry `NAME` or `NAME:LEN` as (name, length in bytes); a length that is not a number from 1 to `DUMP_MAX` is an error.
fn dump_spec(d: &str) -> Result<(&str, usize), String> {
    let Some((name, l)) = d.split_once(':') else { return Ok((d, 1)) };
    match l.parse::<usize>() {
        Ok(n) if (1..=DUMP_MAX).contains(&n) => Ok((name, n)),
        _ => Err(format!("--dump {d}: the length must be a number from 1 to {DUMP_MAX}")),
    }
}

/// The symbol to stop at. Unless `--until` named one, that is `__halt`, which a basil program has; a C program built with XC8 has none, so
/// it runs for `--max-cycles` instead (and `--until` can name any routine, such as a function the program calls when it is done).
fn default_until(until: Option<String>, given: bool, has_halt: bool) -> Option<String> {
    if !given && !has_halt {
        eprintln!("note: no __halt symbol (a C program?): running for --max-cycles; --until ROUTINE stops when a routine is entered");
        return None;
    }
    until
}

/// `run(budget)` limited to the `--speed` fraction of real time: the budget is spent in slices as the clock allows. Stops as `run` does
/// (halt, breakpoint, ...) or with `Stop::Cycles` when `budget` cycles have run.
fn paced_run<M>(pace: &mut Option<Pace>, budget: u64, m: &mut M, cycles: impl Fn(&M) -> (u64, f64), mut run: impl FnMut(&mut M, u64) -> Stop) -> Stop {
    let Some(p) = pace.as_mut() else {
        return run(m, budget);
    };
    let start = cycles(m).0;
    if p.is_max() {
        return run(m, budget);
    }
    loop {
        let left = budget.saturating_sub(cycles(m).0 - start);
        if left == 0 {
            return Stop::Cycles;
        }
        let (now, fosc) = cycles(m);
        if p.fosc_mhz != fosc { p.fosc_mhz = fosc; p.restart(now); }
        let due = p.due(now).min(left).min(20_000);
        if due == 0 {
            std::thread::sleep(std::time::Duration::from_millis(1));
            continue;
        }
        match run(m, due) {
            Stop::Cycles => {}
            s => return s,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_lists_every_option() {
        let src = include_str!("main.rs");
        let arms = src.split("match a.as_str()").nth(1).unwrap().split("s if s.starts_with").next().unwrap();
        let mut n = 0;
        let pats = arms.lines().filter_map(|l| l.trim().split_once(" =>")).map(|(p, _)| p);
        for opt in pats.flat_map(|p| p.split(" | ")).map(|o| o.trim_matches('"')).filter(|o| o.starts_with('-')) {
            assert!(HELP.contains(opt), "--help does not list {opt}");
            n += 1;
        }
        assert!(n >= 18, "found only {n} options");
    }

    #[test]
    fn dump_takes_numeric_addresses() {
        assert_eq!(num_addr("0x20"), Some(0x20));
        assert_eq!(num_addr("0X4FF"), Some(0x4FF));
        assert_eq!(num_addr("32"), Some(32));
        for n in ["WREG", "0x", "0xZZ", "", "x20"] {
            assert_eq!(num_addr(n), None, "{n}");
        }
    }

    #[test]
    fn dump_lengths_are_bounded() {
        assert_eq!(dump_spec("WREG"), Ok(("WREG", 1)));
        assert_eq!(dump_spec("buf:64"), Ok(("buf", 64)));
        assert_eq!(dump_spec("buf:65536"), Ok(("buf", DUMP_MAX)));
        for bad in ["WREG:99999999999", "WREG:65537", "WREG:0", "WREG:x", "WREG:"] {
            assert!(dump_spec(bad).is_err(), "{bad}");
        }
    }
}

/// The registers a `--trace` line shows, with their addresses. Names the user gave must all be SFRs of the
/// part (an error before the run otherwise); of the default list, those the part does not have are left out.
fn trace_columns(dev: &devdesc::Device, given: Option<Vec<String>>, default: &[&str]) -> Result<Vec<(String, u32)>, String> {
    match given {
        Some(names) => names
            .into_iter()
            .map(|n| dev.find_sfr(&n).map(|s| s.addr).ok_or(format!("--trace-regs: no register {n} on this part")).map(|a| (n, a)))
            .collect(),
        None => Ok(default.iter().filter_map(|n| dev.find_sfr(n).map(|s| (n.to_string(), s.addr))).collect()),
    }
}

/// Strict trace failures use the same exit status and register diagnostics as a normal run.
fn strict_failure(names: &std::collections::BTreeSet<String>) -> ExitCode {
    eprintln!("strict: unmodelled SFRs touched: {}", names.iter().cloned().collect::<Vec<_>>().join(" "));
    ExitCode::from(3)
}
