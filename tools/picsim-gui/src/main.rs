//! `pic-sim [prog.hex] [--device 18F16Q41|16F18056]`: run, step and inspect a program on a simulated PIC18 or PIC16 (enhanced mid-range).

mod terminal;
mod monitor;
mod debugger;
use terminal::Terminal;

use eframe::egui;
use picsim::lines::LineMap;
use picsim::periph::{Board, Bus, Led, Oled, Pin, pin_name};
use picsim::machine16::Machine16;
use picsim::machine_ds::MachineDs;
use picsim::{Machine, Stop, disasm::disasm};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// A step that runs over several frames so the window stays responsive; Pause cancels it.
enum Job {
    Line(picsim::LineStep),
    /// Run to a program address (Step over a call). On a dsPIC, with W15 at the call: the address counts only back in
    /// that frame, not when a deeper, recursive call returns to it (`MachineDs::run_over`).
    Until(u32, Option<u16>),
}

/// A stopwatch on the simulated instruction-cycle counter: it measures simulated time, so it is exact however fast
/// the simulation runs. Start/Stop/Lap/Clear; the counter itself is never touched.
#[derive(Default)]
struct Stopwatch {
    /// Cycle count when the elapsed time was last zeroed (adjusted on Stop/Start so a stopped interval is not counted).
    base: u64,
    /// Cycle count at which it was stopped; `None` while counting.
    stopped: Option<u64>,
    counting: bool,
    /// Elapsed cycles at each Lap press.
    laps: Vec<u64>,
}

impl Stopwatch {
    fn elapsed(&self, now: u64) -> u64 {
        if !self.counting && self.stopped.is_none() {
            return 0; // idle (never started, or cleared)
        }
        self.stopped.unwrap_or(now).saturating_sub(self.base)
    }
    fn start(&mut self, now: u64) {
        if let Some(s) = self.stopped.take() {
            self.base += now.saturating_sub(s); // resume: leave out the time it was stopped
        } else {
            self.base = now;
        }
        self.counting = true;
    }
    fn stop(&mut self, now: u64) {
        self.stopped = Some(now);
        self.counting = false;
    }
    fn clear(&mut self) {
        *self = Stopwatch::default();
    }
}

/// Stopwatch controls and readout under the CPU registers. `now` is the part's cycle count.
fn stopwatch_ui(ui: &mut egui::Ui, sw: &mut Stopwatch, time: &mut Stopwatch, now: u64, ns: u64) {
    let us = |t: u64| t as f64 / 1000.0;
    // A reset of the CPU rewinds the cycle counter: the interval no longer means anything.
    if now < sw.base || sw.stopped.is_some_and(|s| s > now) {
        sw.clear();
        time.clear();
    }
    ui.separator();
    ui.heading("Stopwatch");
    ui.horizontal(|ui| {
        if sw.counting {
            if ui.button("Stop").clicked() {
                sw.stop(now);
                time.stop(ns);
            }
        } else if ui.button("Start").clicked() {
            sw.start(now);
            time.start(ns);
        }
        if ui.add_enabled(sw.counting, egui::Button::new("Lap")).clicked() {
            sw.laps.push(sw.elapsed(now));
            time.laps.push(time.elapsed(ns));
        }
        if ui.button("Clear").clicked() {
            sw.clear();
            time.clear();
        }
    });
    let e = sw.elapsed(now);
    ui.monospace(format!("{e} cycles"));
    ui.monospace(format!("{:.3} us", us(time.elapsed(ns))));
    let mut prev = 0;
    for (i, &l) in time.laps.iter().enumerate() {
        ui.monospace(format!("Lap {}: {:.3} us  (+{:.3})", i + 1, us(l), us(l - prev)));
        prev = l;
    }
}

struct App {
    devices_dir: PathBuf,
    devices: Vec<String>,
    device: String,
    hex_path: String,
    m: Option<Machine>,
    /// The loaded program when the part is a PIC16 (`m` and `m16` are never both set).
    m16: Option<Machine16>,
    /// The loaded program when the part is a dsPIC33 (`m`, `m16` and `mds` are never two of them set).
    mds: Option<MachineDs>,
    /// The device box's name and the path of the program in `m`, `m16` or `mds`; the box and the path field may have moved on.
    loaded: Option<(String, String)>,
    msg: String,
    running: bool,
    speed: f32, // log10 of cycles per frame (used at "Max" run speed)
    /// Run speed as a fraction of real time (`picsim::pace::SPEEDS`; index 0 = no limit) and its clock.
    speed_idx: usize,
    pace: picsim::pace::Pace,
    fosc_mhz: f32,
    view_addr: u32,
    follow: bool,
    /// Source view: while the PC is in a library routine, show the line of the program that called it.
    stay_home: bool,
    tab: usize,
    mem_filter: String,
    watch: Vec<(String, usize)>,
    watch_in: String,
    goto_in: String,
    labels: BTreeMap<u32, String>,
    last_stop: Option<Stop>,
    stim_path: String,
    /// LEDs and OLED wired in the Board tab, kept when another program is loaded.
    board_cfg: Board,
    pre_pins: (String, Vec<Pin>),
    led_duty: Vec<f32>,
    /// Address -> BASIC source line, from the ELF beside the hex (built with `basil -g`).
    lines: LineMap,
    /// Directory of the ELF: where a source file is looked for when its recorded path is gone.
    elf_dir: PathBuf,
    sources: std::collections::HashMap<PathBuf, Vec<String>>,
    /// Show the BASIC source instead of the disassembly.
    src_view: bool,
    /// The last source line the PC was on (generated code has none; the view stays there).
    last_src: Option<(PathBuf, u32)>,
    /// Data memory when the last Step/Run began: variables that differ are marked as changed.
    snap: Option<Vec<u8>>,
    /// The calls when `snap` was taken: a variable on the software stack is compared with it only in the same frame.
    snap_frames: Vec<picsim::debuginfo::Frame>,
    /// What the Memory, SFRs, Peripherals and Pins views showed when the last Step/Run began (by address; peripheral-computed
    /// registers such as PORTx are read through `peek`, so a pin change is a change too), for change highlighting.
    view_snap: Option<Vec<u8>>,
    pin_snap: std::collections::HashMap<Pin, bool>,
    /// SFRs tab: list only the registers that changed since the last Step/Run began.
    only_changed: bool,
    fire: monitor::Fire,
    job: Option<Job>,
    /// (time, cycles) at the last rate sample, and the measured simulated cycles per second.
    rate: (std::time::Instant, u64, f64),
    sw: Stopwatch,
    sw_time: Stopwatch,
    terminal: Terminal,
    debugger_tools: debugger::Tools,
}

fn list_devices(dir: &PathBuf) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.ends_with(".toml") && !n.ends_with(".expect.toml"))
        .map(|n| n.trim_end_matches(".toml").to_string())
        .filter(|n| ["18F", "18LF", "16F", "16LF", "DSPIC"].iter().any(|p| n.starts_with(p)))
        .collect();
    v.sort();
    v
}

impl App {
    fn new(hex: Option<String>, device: Option<String>) -> App {
        let devices_dir = devdesc::devices_dir(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../devices"));
        let devices = list_devices(&devices_dir);
        let mut a = App {
            devices_dir,
            device: device.or_else(|| devices.iter().find(|d| d.starts_with("18F")).or(devices.first()).cloned()).unwrap_or_default(),
            devices,
            hex_path: hex.clone().unwrap_or_default(),
            m: None,
            m16: None,
            mds: None,
            loaded: None,
            msg: String::new(),
            running: false,
            speed: 6.0,
            speed_idx: 0,
            pace: picsim::pace::Pace::new(0.0, 64.0),
            fosc_mhz: 0.0,
            view_addr: 0,
            follow: true,
            stay_home: true,
            tab: 0,
            mem_filter: String::new(),
            watch: Vec::new(),
            watch_in: String::new(),
            goto_in: String::new(),
            labels: BTreeMap::new(),
            last_stop: None,
            stim_path: String::new(),
            board_cfg: Board::default(),
            pre_pins: (String::new(), Vec::new()),
            led_duty: Vec::new(),
            lines: LineMap::default(),
            elf_dir: PathBuf::new(),
            sources: std::collections::HashMap::new(),
            src_view: true,
            last_src: None,
            snap: None,
            snap_frames: Vec::new(),
            view_snap: None,
            pin_snap: std::collections::HashMap::new(),
            only_changed: false,
            fire: monitor::Fire::default(),
            job: None,
            rate: (std::time::Instant::now(), 0, 0.0),
            sw: Stopwatch::default(),
            sw_time: Stopwatch::default(),
            terminal: Terminal::default(),
            debugger_tools: debugger::Tools::default(),
        };
        if hex.is_some() {
            a.load();
        }
        a
    }

    /// Opens a program given as a .hex, or as a .elf or .cof (the .hex built with it is loaded; the ELF or COFF gives the source lines).
    fn open_program(&mut self, f: &std::path::Path) {
        self.hex_path = f.display().to_string();
        self.load();
    }

    /// Browse and Load stay enabled while a program runs or a step job is under way, so `load` must stop both before it
    /// touches anything: keep the first statements below first (runs and jobs go on in `logic`, on this same thread,
    /// so nothing runs between them and the new program).
    fn load(&mut self) {
        self.running = false;
        self.job = None; // a step over from the previous program must not run on the new one
        self.last_stop = None; // the status line shows it after `msg`, which is about this load from here on
        // The part the ELF was built for wins over the device box (the wrong part has the wrong SFRs and pins).
        let mut dev_note = String::new();
        if let Some(e) = picsim::debuginfo::elf_for(std::path::Path::new(self.hex_path.trim()))
            && let Ok(b) = std::fs::read(&e)
            && let Some(d) = picsim::debuginfo::device_of(&b)
            && let Some(x) = self.devices.iter().find(|x| x.eq_ignore_ascii_case(&d))
            && *x != self.device
        {
            dev_note = format!(" - device set to {x} from the ELF (was {})", self.device);
            self.device = x.clone();
        }
        // A program from a PIC BASIC compiler that writes a COFF file names its part in its build log.
        let hex = std::path::Path::new(self.hex_path.trim());
        if picsim::debuginfo::elf_for(hex).is_none()
            && let Some(d) = picsim::cofinfo::device_of_listing(hex)
            && let Some(x) = self.devices.iter().find(|x| x.eq_ignore_ascii_case(&d))
            && *x != self.device
        {
            dev_note = format!(" - device set to {x} from the build log (was {})", self.device);
            self.device = x.clone();
        }
        let family = devdesc::Device::load(&self.devices_dir.join(format!("{}.toml", self.device))).map(|d| d.device.family).unwrap_or_default();
        let res = match family.as_str() {
            "dspic33" => self.load_ds(&dev_note),
            "pic16e" => self.load16(&dev_note),
            _ => self.load18(&dev_note),
        };
        match res {
            Ok(()) => self.loaded = Some((self.device.clone(), self.hex_path.clone())),
            // The program loaded before stays, paused (G4). The device box, like the path fields, keeps what was asked
            // for, so that Load can be tried again; the toolbar shows the loaded part beside it while they differ.
            Err(e) => match &self.loaded {
                Some((device, hex)) => self.msg = format!("{e}{dev_note} - not loaded; {hex} ({device}) is still loaded"),
                None => self.msg = format!("{e}{dev_note}"),
            },
        }
    }

    /// Drops the loaded program and what the window keeps about it. Called once the next one has loaded without an error.
    fn drop_program(&mut self) {
        self.m = None;
        self.m16 = None;
        self.mds = None;
        self.sw.clear();
        self.sw_time.clear();
        self.terminal.clear();
        self.labels.clear();
        self.sources.clear();
        self.last_src = None;
        self.snap = None;
        self.view_snap = None;
        self.pin_snap.clear();
        self.lines = LineMap::default();
    }

    /// Loads a program for a PIC18 part. As `load16` and `load_ds`, an error leaves the window as it was.
    fn load18(&mut self, dev_note: &str) -> Result<(), String> {
        let mut stim_fosc = None;
        let res = (|| -> Result<(Machine, String), String> {
            let dev = devdesc::Device::load(&self.devices_dir.join(format!("{}.toml", self.device))).map_err(|e| e.to_string())?;
            let mut m = Machine::new(dev)?;
            let p = picsim::lines::program_hex(std::path::Path::new(self.hex_path.trim()))?; // a .elf or .cof loads its .hex
            m.load_hex(&std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?)?;
            for ext in ["S", "_basil.S"] {
                let asm = if ext == "S" { p.with_extension("S") } else { p.with_file_name(format!("{}_basil.S", p.file_stem().unwrap_or_default().to_string_lossy())) };
                if let Ok(t) = std::fs::read_to_string(asm) {
                    m.load_symbols_from_asm(&t);
                    break;
                }
            }
            if !self.stim_path.trim().is_empty() {
                let f = PathBuf::from(self.stim_path.trim());
                let text = std::fs::read_to_string(&f).map_err(|e| format!("{}: {e}", f.display()))?;
                m.load_stimulus(&text).map_err(|e| format!("{}: {e}", f.display()))?;
                // The file's clock goes into the Fosc box, which sets the board's clock every frame (G1).
                stim_fosc = picsim::stimulus::Stimulus::parse(&text).ok().and_then(|s| s.fosc_given.then_some(s.board.fosc_mhz));
            }
            // Routines, variables and source lines from the ELF: <stem>.elf beside the hex, or one folder up (basil writes the hex into dist/).
            let note = match picsim::debuginfo::elf_for(std::path::Path::new(self.hex_path.trim())) {
                Some(e) => match m.load_elf(&e) {
                    Ok(()) => {
                        self.elf_dir = e.parent().map(PathBuf::from).unwrap_or_default();
                        if m.debug.lines.source_files().is_empty() { " - ELF has no source lines (build with basil -g or xc8-cc -g)".to_string() } else { String::new() }
                    }
                    Err(er) => format!(" - {er}"),
                },
                None => match picsim::cofinfo::cof_for(std::path::Path::new(self.hex_path.trim())) {
                    Some(c) => match m.load_cof(&c) {
                        Ok(()) => {
                            self.elf_dir = c.parent().map(PathBuf::from).unwrap_or_default();
                            if m.debug.lines.source_files().is_empty() { " - the COFF file has no source lines".to_string() } else { String::new() }
                        }
                        Err(er) => format!(" - {er}"),
                    },
                    None => " - no .elf or .cof beside the hex: no source view or variables".to_string(),
                },
            };
            Ok((m, format!("{dev_note}{note}")))
        })();
        match res {
            Ok((m, note)) => {
                self.drop_program();
                for (n, a) in &m.syms {
                    if m.cpu.prog.get(*a as usize).is_some_and(|b| *b != 0xFF) && !n.starts_with("T_") && !m.debug.vars.iter().any(|v| v.scope.is_none() && v.name == *n) {
                        self.labels.entry(*a).or_insert_with(|| n.clone());
                    }
                }
                // syms holds one address per name: a static routine that two files define is labelled from the ELF, with its file.
                for (i, f) in m.debug.funcs.iter().enumerate().filter(|(_, f)| f.high > f.low && m.debug.is_ambiguous(&f.name)) {
                    self.labels.insert(f.low, m.debug.func_label(i));
                }
                let mut m = m;
                if m.cpu.p.board.is_empty() {
                    m.cpu.p.set_board(self.board_cfg.fresh()); // keep the parts wired in an earlier session
                } else {
                    self.board_cfg = m.cpu.p.board.fresh(); // the stimulus file wired them
                }
                // BASIC lines only: an ELF built without -g has just the assembly's lines.
                self.lines = if m.debug.lines.source_files().is_empty() { LineMap::default() } else { m.debug.lines.clone() };
                if !m.debug.vars.is_empty() {
                    self.tab = 4; // the Variables tab
                }
                if let Some(f) = stim_fosc {
                    self.fosc_mhz = f as f32;
                }
                self.msg = format!("loaded {} ({} symbols, {} variables){note}", self.hex_path, m.syms.len(), m.debug.vars.len());
                self.m = Some(m);
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    /// Loads a program for a PIC16 part: the hex, the assembly listing's labels, the stimulus file and the ELF beside the hex
    /// (routines, variables and source lines; its addresses are words, like the PC).
    fn load16(&mut self, dev_note: &str) -> Result<(), String> {
        let mut stim_fosc = None;
        let res = (|| -> Result<(Machine16, BTreeMap<u32, String>, String), String> {
            let dev = devdesc::Device::load(&self.devices_dir.join(format!("{}.toml", self.device))).map_err(|e| e.to_string())?;
            let mut m = Machine16::new(dev)?;
            let p = picsim::lines::program_hex(std::path::Path::new(self.hex_path.trim()))?;
            m.load_hex(&std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?)?;
            let mut labels = BTreeMap::new();
            if let Ok(t) = std::fs::read_to_string(p.with_extension("S")) {
                m.load_symbols_from_asm(&t);
                // Only the `;SYM` lines are code labels (an `equ` is a variable's data address).
                for l in t.lines().filter_map(|l| l.strip_prefix(";SYM ")) {
                    let mut it = l.split_whitespace();
                    if let (Some(n), Some(a)) = (it.next(), it.next().and_then(|a| a.strip_prefix("0x")).and_then(|h| u32::from_str_radix(h, 16).ok())) {
                        labels.entry(a).or_insert_with(|| n.to_string());
                    }
                }
            }
            if !self.stim_path.trim().is_empty() {
                let f = PathBuf::from(self.stim_path.trim());
                let text = std::fs::read_to_string(&f).map_err(|e| format!("{}: {e}", f.display()))?;
                m.load_stimulus(&text).map_err(|e| format!("{}: {e}", f.display()))?;
                // The file's clock goes into the Fosc box, which sets the board's clock every frame (G1).
                stim_fosc = picsim::stimulus::Stimulus::parse(&text).ok().and_then(|s| s.fosc_given.then_some(s.board.fosc_mhz));
            }
            let note = match picsim::debuginfo::elf_for(std::path::Path::new(self.hex_path.trim())) {
                Some(e) => match m.load_elf(&e) {
                    Ok(()) => {
                        self.elf_dir = e.parent().map(PathBuf::from).unwrap_or_default();
                        if m.debug.lines.source_files().is_empty() { " - ELF has no source lines (build with basil -g or xc8-cc -g)".to_string() } else { String::new() }
                    }
                    Err(er) => format!(" - {er}"),
                },
                None => match picsim::cofinfo::cof_for(std::path::Path::new(self.hex_path.trim())) {
                    Some(c) => match m.load_cof(&c) {
                        Ok(()) => {
                            self.elf_dir = c.parent().map(PathBuf::from).unwrap_or_default();
                            if m.debug.lines.source_files().is_empty() { " - the COFF file has no source lines".to_string() } else { String::new() }
                        }
                        Err(er) => format!(" - {er}"),
                    },
                    None => " - no .elf or .cof beside the hex: no source view or variables".to_string(),
                },
            };
            Ok((m, labels, note))
        })();
        match res {
            Ok((mut m, labels, note)) => {
                self.drop_program();
                let mut labels = labels;
                for f in &m.debug.funcs {
                    labels.entry(f.low).or_insert_with(|| f.name.clone());
                }
                if m.cpu.board.is_empty() {
                    m.cpu.set_board(self.board_cfg.fresh()); // keep the parts wired in an earlier session
                } else {
                    self.board_cfg = m.cpu.board.fresh(); // the stimulus file wired them
                }
                self.lines = if m.debug.lines.source_files().is_empty() { LineMap::default() } else { m.debug.lines.clone() };
                self.src_view = !self.lines.is_empty();
                self.tab = if m.debug.vars.is_empty() { 0 } else { 4 }; // the Variables tab
                self.msg = format!("loaded {} ({} labels, {} variables){dev_note}{note}", self.hex_path, labels.len(), m.debug.vars.len());
                self.labels = labels;
                self.fosc_mhz = stim_fosc.map_or(self.fosc_mhz.min(m.dev.fosc_max_mhz() as f32), |f| f as f32);
                self.m16 = Some(m);
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    /// Loads a program for a dsPIC33 part: the hex, the symbols of the listing and map, the stimulus file and the ELF beside the hex.
    fn load_ds(&mut self, dev_note: &str) -> Result<(), String> {
        let mut stim_fosc = None;
        let res = (|| -> Result<(MachineDs, String), String> {
            let dev = devdesc::Device::load(&self.devices_dir.join(format!("{}.toml", self.device))).map_err(|e| e.to_string())?;
            let mut m = MachineDs::new(dev)?;
            let p = picsim::lines::program_hex(std::path::Path::new(self.hex_path.trim()))?;
            m.load_hex(&std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?)?;
            if let Ok(t) = std::fs::read_to_string(p.with_extension("S")) {
                m.load_symbols_from_asm(&t);
            }
            if let Ok(t) = std::fs::read_to_string(p.with_extension("map")) {
                m.load_symbols_from_map(&t);
            }
            if !self.stim_path.trim().is_empty() {
                let f = PathBuf::from(self.stim_path.trim());
                let text = std::fs::read_to_string(&f).map_err(|e| format!("{}: {e}", f.display()))?;
                m.load_stimulus(&text).map_err(|e| format!("{}: {e}", f.display()))?;
                // the file's clock goes into the Fosc box, which is the override from then on
                stim_fosc = picsim::stimulus::Stimulus::parse_for(&text, &m.dev).ok().and_then(|s| s.fosc_given.then_some(s.board.fosc_mhz));
            }
            let note = match picsim::debuginfo::elf_for(std::path::Path::new(self.hex_path.trim())) {
                Some(e) => match m.load_elf(&e) {
                    Ok(()) => {
                        self.elf_dir = e.parent().map(PathBuf::from).unwrap_or_default();
                        if m.debug.lines.source_files().is_empty() { " - ELF has no source lines (build with basil -g)".to_string() } else { String::new() }
                    }
                    Err(er) => format!(" - {er}"),
                },
                None => " - no .elf beside the hex: no source view or variables".to_string(),
            };
            Ok((m, note))
        })();
        match res {
            Ok((m, note)) => {
                self.drop_program();
                let mut labels = BTreeMap::new();
                for (n, a) in &m.syms {
                    if m.debug.func_at(*a).is_some() || n.starts_with("__") || n.chars().next().is_some_and(char::is_lowercase) {
                        labels.entry(*a).or_insert_with(|| n.clone());
                    }
                }
                self.lines = if m.debug.lines.source_files().is_empty() { LineMap::default() } else { m.debug.lines.clone() };
                self.src_view = !self.lines.is_empty();
                self.tab = if m.debug.vars.is_empty() { 0 } else { 4 };
                self.msg = format!("loaded {} ({} symbols, {} variables){dev_note}{note}", self.hex_path, m.syms.len(), m.debug.vars.len());
                self.labels = labels;
                // the stimulus file's clock, else the firmware's (0): a value left from another program would replace
                // this one's oscillator and PLL set-up
                self.fosc_mhz = stim_fosc.map_or(0.0, |f| f as f32);
                self.mds = Some(m);
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    /// Fosc clocks per instruction cycle of the loaded part: 2 on a dsPIC33 (Fcy = Fosc/2), 4 on the PIC16/PIC18.
    fn clocks_per_cycle(&self) -> f64 {
        if self.mds.is_some() { 2.0 } else { 4.0 }
    }

    /// Effective firmware or overridden clock of the loaded part.
    fn effective_fosc_mhz(&self) -> f64 {
        self.m.as_ref().map(|m| m.cpu.p.board.effective_fosc_mhz())
            .or_else(|| self.m16.as_ref().map(|m| m.cpu.board.effective_fosc_mhz()))
            .or_else(|| self.mds.as_ref().map(|m| m.cpu.fosc_mhz()))
            .unwrap_or(64.0)
    }

    /// Instruction cycles executed so far by whichever part is loaded.
    fn cycles(&self) -> u64 {
        self.m.as_ref().map(|m| m.cpu.cycles).or_else(|| self.m16.as_ref().map(|m| m.cpu.cycles)).or_else(|| self.mds.as_ref().map(|m| m.cpu.cycles)).unwrap_or(0)
    }

    fn snapshot(&mut self) {
        // the Variables tab compares with this: memory as the CPU reads it (`peek`), as it shows the live values
        self.snap = self.m.as_ref().map(|m| m.peek(0, m.cpu.m.mem.len())).or_else(|| self.m16.as_ref().map(|m| m.peek(0, m.cpu.mem.len()))).or_else(|| self.mds.as_ref().map(|m| m.peek(0, m.cpu.mem.len())));
        self.snap_frames = self.m.as_ref().map(|m| m.frames()).or_else(|| self.m16.as_ref().map(|m| m.frames())).or_else(|| self.mds.as_ref().map(|m| m.frames())).unwrap_or_default();
        if let Some(m) = &self.m {
            self.view_snap = Some((0..m.cpu.m.size).map(|a| m.cpu.peek(a)).collect());
            self.pin_snap = m.cpu.p.pin_overview(&m.cpu.m, m.cpu.cycles).iter().map(|p| (p.pin, p.high)).collect();
        } else if let Some(m) = &self.mds {
            // as the views read it: the CPU registers and computed SFRs are not in `mem`
            self.view_snap = Some((0..m.cpu.mem.len() as u32).map(|a| m.cpu.peek(a)).collect());
        } else if let Some(m) = &self.m16 {
            self.view_snap = Some((0..m.cpu.implemented.len() as u32).map(|a| m.cpu.peek(a)).collect());
            self.pin_snap = m.cpu.pin_overview().iter().map(|p| (p.pin, p.high)).collect();
        }
    }

    /// Steps to the next BASIC line. `over` runs calls (and interrupts) to completion; `out` runs until the current
    /// routine returns. Stops early at a breakpoint, at `__halt`, or after a million instructions.
    fn step_line(&mut self, over: bool, out: bool) {
        self.snapshot();
        if let Some(m) = &self.m {
            self.job = Some(Job::Line(m.begin_line_step(over, out)));
        } else if let Some(m) = &self.m16 {
            self.job = Some(Job::Line(m.begin_line_step(over, out)));
        } else if let Some(m) = &self.mds {
            self.job = Some(Job::Line(m.begin_line_step(over, out)));
        }
    }

    fn advance(&mut self, cycles: u64) {
        if let Some(m) = &mut self.mds {
            let halt = m.syms.get("__halt").copied();
            match m.run(halt, cycles) {
                Stop::Cycles => {}
                s => {
                    self.running = false;
                    self.last_stop = Some(s);
                }
            }
        }
        if let Some(m) = &mut self.m16 {
            let halt = m.syms.get("__halt").copied();
            match m.run(halt, cycles) {
                Stop::Cycles => {}
                s => {
                    self.running = false;
                    self.last_stop = Some(s);
                }
            }
        }
        if let Some(m) = &mut self.m {
            let halt = m.syms.get("__halt").copied();
            let stop = m.run(halt, cycles);
            match stop {
                Stop::Cycles => {}
                s => {
                    self.running = false;
                    self.last_stop = Some(s);
                }
            }
        }
    }
}

fn hex_u32(s: &str) -> Option<u32> {
    let s = s.trim();
    s.strip_prefix("0x").map_or_else(|| s.parse().ok(), |h| u32::from_str_radix(h, 16).ok())
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Work in slices of about 30 ms, so a long step or a fast Run never freezes the window.
        let t0 = std::time::Instant::now();
        let slice = std::time::Duration::from_millis(30);
        if let Some(job) = self.job.take() {
            let mut keep = Some(job);
            if let Some(m) = self.mds.as_mut() {
                while let Some(j) = keep.as_ref() {
                    let finished: Option<Option<Stop>> = match j {
                        Job::Line(s) => m.line_step(s, 20_000),
                        Job::Until(t, sp) => {
                            let stop = match *sp {
                                Some(sp) => m.run_over(*t, sp, 20_000),
                                None => m.run(Some(*t), 20_000),
                            };
                            match stop {
                                Stop::Cycles => None,
                                Stop::Halt => Some(None),
                                s => Some(Some(s)),
                            }
                        }
                    };
                    if let Some(r) = finished {
                        self.last_stop = r;
                        keep = None;
                    } else if t0.elapsed() > slice {
                        break;
                    }
                }
            } else if let Some(m) = self.m16.as_mut() {
                while let Some(j) = keep.as_ref() {
                    // None: not finished. Some(None): arrived. Some(Some(stop)): a breakpoint or the halt came first.
                    let finished: Option<Option<Stop>> = match j {
                        Job::Line(s) => m.line_step(s, 20_000),
                        Job::Until(t, _) => match m.run(Some(*t), 20_000) {
                            Stop::Cycles => None,
                            Stop::Halt => Some(None), // the target address
                            s => Some(Some(s)),
                        },
                    };
                    if let Some(r) = finished {
                        self.last_stop = r;
                        keep = None;
                    } else if t0.elapsed() > slice {
                        break;
                    }
                }
            } else if let Some(m) = self.m.as_mut() {
                while let Some(j) = keep.as_ref() {
                    // None: not finished. Some(None): arrived. Some(Some(stop)): a breakpoint or the halt came first.
                    let finished: Option<Option<Stop>> = match j {
                        Job::Line(s) => m.line_step(s, 20_000),
                        Job::Until(t, _) => match m.run(Some(*t), 20_000) {
                            Stop::Cycles => None,
                            Stop::Halt => Some(None), // the target address
                            s => Some(Some(s)),
                        },
                    };
                    if let Some(r) = finished {
                        self.last_stop = r;
                        keep = None;
                    } else if t0.elapsed() > slice {
                        break;
                    }
                }
            } else {
                keep = None;
            }
            if keep.is_some() {
                ctx.request_repaint();
            }
            self.job = keep;
        }
        if self.running {
            // A changed speed or Fosc re-bases the clock (it would otherwise jump); the Run button does the same.
            let ratio = picsim::pace::SPEEDS[self.speed_idx].1;
            if ratio != self.pace.ratio || self.effective_fosc_mhz() != self.pace.fosc_mhz || self.clocks_per_cycle() != self.pace.clocks_per_cycle {
                self.pace.ratio = ratio;
                self.pace.fosc_mhz = self.effective_fosc_mhz();
                self.pace.clocks_per_cycle = self.clocks_per_cycle();
                let c = self.cycles();
                self.pace.restart(c);
            }
            let n = if self.pace.is_max() {
                10f64.powf(f64::from(self.speed)) as u64
            } else {
                let c = self.cycles();
                self.pace.due(c)
            };
            let mut left = n;
            while left > 0 && self.running {
                let chunk = left.min(20_000);
                self.advance(chunk);
                left -= chunk;
                if t0.elapsed() > slice {
                    break;
                }
            }
            ctx.request_repaint();
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if self.job.is_some() {
            ui.ctx().request_repaint(); // keep the slices coming
        }
        // A file dropped on the window: .hex loads as the program, .toml is the stimulus.
        let dropped: Vec<PathBuf> = ui.ctx().input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        for f in dropped {
            match f.extension().and_then(|e| e.to_str()).map(str::to_lowercase).as_deref() {
                Some("hex" | "elf" | "cof") => {
                    if !self.running {
                        self.open_program(&f);
                    }
                }
                Some("toml") => self.stim_path = f.display().to_string(),
                _ => {}
            }
        }
        egui::Panel::top("top").show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                let mut picked = false;
                egui::ComboBox::from_id_salt("dev").selected_text(&self.device).show_ui(ui, |ui| {
                    for d in self.devices.clone() {
                        picked |= ui.selectable_value(&mut self.device, d.clone(), d).changed();
                    }
                });
                if let Some((d, hex)) = self.loaded.as_ref().filter(|l| l.0 != self.device) {
                    ui.colored_label(ui.visuals().warn_fg_color, format!("loaded: {d}")).on_hover_text(format!("The last Load failed: {hex} is still loaded, on the {d}"));
                }
                // G3: the box names the part that runs, except after a failed load (above). Another part chosen with a program loaded loads it again on that
                // part (load stops a run and drops a step job first); with nothing loaded the choice waits for Load.
                if picked && (self.m.is_some() || self.m16.is_some() || self.mds.is_some()) {
                    self.load();
                }
                ui.add(egui::TextEdit::singleline(&mut self.hex_path).hint_text("path to .hex, .elf or .cof").desired_width(320.0));
                ui.add(egui::TextEdit::singleline(&mut self.stim_path).hint_text("stimulus .toml (optional)").desired_width(180.0))
                    .on_hover_text("Optional. A stimulus file you write to feed the program serial input, ADC values, pin levels, LEDs or an OLED. Leave empty to run without one.");
                // Start the dialogs in the program's folder, not wherever the desktop last was.
                let dir_of = |p: &str| std::path::Path::new(p.trim()).parent().filter(|d| d.is_dir()).map(PathBuf::from);
                let prog_dir = dir_of(&self.hex_path);
                if ui.button("Browse hex/elf/cof…").clicked() {
                    let mut d = rfd::FileDialog::new().add_filter("hex, ELF or COFF", &["hex", "elf", "cof"]);
                    if let Some(dir) = &prog_dir {
                        d = d.set_directory(dir);
                    }
                    if let Some(f) = d.pick_file() {
                        self.open_program(&f);
                    }
                }
                if ui.button("Stim…").on_hover_text("Choose a stimulus .toml. The dialog opens in the stimulus file's folder, else the program's folder, else the examples in tests/sim.").clicked() {
                    let examples = self.devices_dir.join("../tests/sim");
                    let mut d = rfd::FileDialog::new().add_filter("stimulus", &["toml"]);
                    if let Some(dir) = dir_of(&self.stim_path).or(prog_dir).or_else(|| examples.is_dir().then_some(examples)) {
                        d = d.set_directory(dir);
                    }
                    if let Some(f) = d.pick_file() {
                        self.stim_path = f.display().to_string();
                    }
                }
                if !self.stim_path.is_empty() && ui.small_button("x").on_hover_text("Run without a stimulus file").clicked() {
                    self.stim_path.clear();
                }
                if ui.button("Load").clicked() {
                    self.load();
                }
                ui.separator();
                let loaded = self.m.is_some() || self.m16.is_some() || self.mds.is_some();
                let idle = !self.running && self.job.is_none();
                if ui.add_enabled(loaded && idle, egui::Button::new("Run")).clicked() {
                    self.snapshot();
                    self.rate = (std::time::Instant::now(), self.cycles(), 0.0);
                    self.pace.ratio = picsim::pace::SPEEDS[self.speed_idx].1;
                    self.pace.fosc_mhz = self.effective_fosc_mhz();
                    self.pace.clocks_per_cycle = self.clocks_per_cycle();
                    let c = self.cycles();
                    self.pace.restart(c);
                    self.running = true;
                    self.last_stop = None;
                }
                if ui.add_enabled(!idle, egui::Button::new("Pause")).clicked() {
                    self.running = false;
                    self.job = None;
                }
                if ui.add_enabled(loaded && idle, egui::Button::new("Step")).clicked() {
                    self.snapshot();
                    if let Some(m) = &mut self.m {
                        self.last_stop = m.step();
                    }
                    if let Some(m) = &mut self.m16 {
                        self.last_stop = m.step();
                    }
                    if let Some(m) = &mut self.mds {
                        self.last_stop = m.step();
                    }
                }
                if ui.add_enabled(loaded && idle, egui::Button::new("Step over")).clicked() {
                    self.snapshot();
                    if let Some(m) = &mut self.mds {
                        // CALL (two words) and RCALL step over; everything else is one step
                        let pc = m.cpu.pc;
                        let next = match picsim::dspic_isa::decode(m.cpu.fetch(pc), m.cpu.fetch(pc + 2)).map(|d| d.inst) {
                            Some(picsim::dspic_isa::Inst::Call { .. }) => Some(pc + 4),
                            Some(picsim::dspic_isa::Inst::Rcall { .. } | picsim::dspic_isa::Inst::CallW { .. } | picsim::dspic_isa::Inst::RcallW { .. }) => Some(pc + 2),
                            _ => None,
                        };
                        match next {
                            Some(t) => self.job = Some(Job::Until(t, Some(m.cpu.w[15]))),
                            None => self.last_stop = m.step(),
                        }
                    }
                    if let Some(m) = &mut self.m16 {
                        // CALL and CALLW step over (one word each); everything else is one step.
                        let w = m.cpu.fetch(m.cpu.pc);
                        if w >> 11 == 4 || w == 0x000A {
                            self.job = Some(Job::Until((m.cpu.pc + 1) % (m.cpu.prog.len() as u32 / 2), None));
                        } else {
                            self.last_stop = m.step();
                        }
                    }
                    if let Some(m) = &mut self.m {
                        let w = u16::from(m.cpu.prog[m.cpu.pc as usize]) | u16::from(m.cpu.prog[m.cpu.pc as usize + 1]) << 8;
                        // CALL (two words) and RCALL step over; everything else is one step
                        let next = match w >> 8 {
                            0xEC | 0xED => Some(m.cpu.pc + 4),
                            0xD8..=0xDF => Some(m.cpu.pc + 2),
                            _ => None,
                        };
                        match next {
                            Some(t) => self.job = Some(Job::Until(t, None)),
                            None => {
                                self.last_stop = m.step();
                            }
                        }
                    }
                }
                let has_src = loaded && !self.lines.is_empty();
                if ui.add_enabled(has_src && idle, egui::Button::new("Line")).on_hover_text("step to the next BASIC line, into calls").clicked() {
                    self.step_line(false, false);
                }
                if ui.add_enabled(has_src && idle, egui::Button::new("Line over")).on_hover_text("step to the next BASIC line, over calls").clicked() {
                    self.step_line(true, false);
                }
                if ui.add_enabled(has_src && idle, egui::Button::new("Out")).on_hover_text("run until this routine returns").clicked() {
                    self.step_line(false, true);
                }
                if ui.add_enabled(loaded, egui::Button::new("Reset")).clicked() {
                    self.running = false;
                    self.last_stop = None;
                    self.job = None;
                    self.snap = None;
                    self.view_snap = None;
                    self.pin_snap.clear();
                    self.sw.clear();
                    self.sw_time.clear();
                    self.terminal.clear();
                    if let Some(m) = &mut self.m {
                        m.reset();
                    }
                    if let Some(m) = &mut self.m16
                        && let Err(e) = m.reset()
                    {
                        self.msg = e;
                    }
                    if let Some(m) = &mut self.mds
                        && let Err(e) = m.reset()
                    {
                        self.msg = e;
                    }
                }
                egui::ComboBox::from_id_salt("speed").selected_text(format!("Speed: {}", picsim::pace::SPEEDS[self.speed_idx].0)).show_ui(ui, |ui| {
                    for (i, (name, _)) in picsim::pace::SPEEDS.iter().enumerate() {
                        ui.selectable_value(&mut self.speed_idx, i, *name);
                    }
                });
                if self.speed_idx == 0 {
                    ui.add(egui::Slider::new(&mut self.speed, 0.0..=7.0).text("cycles/frame (10^x)"));
                }
                ui.label("Fosc override MHz (0 = firmware)");
                // the family's highest clock (G2): 32 MHz on a PIC16, 64 on a PIC18
                let fmax = self.mds.as_ref().map(|m| m.dev.fosc_max_mhz()).or(self.m16.as_ref().map(|m| m.dev.fosc_max_mhz())).or(self.m.as_ref().map(|m| m.dev.fosc_max_mhz())).unwrap_or(64.0);
                ui.add(egui::DragValue::new(&mut self.fosc_mhz).range(0.0..=fmax as f32));
            });
            // Simulated cycles per second while running, against what the part does at the chosen Fosc.
            if self.running {
                let cycles = self.cycles();
                let dt = self.rate.0.elapsed().as_secs_f64();
                if dt >= 0.5 {
                    self.rate = (std::time::Instant::now(), cycles, cycles.saturating_sub(self.rate.1) as f64 / dt);
                }
            }
            let real = self.effective_fosc_mhz() * 1e6 / self.clocks_per_cycle();
            ui.label(match (&self.last_stop, self.running) {
                (_, true) => format!("running at {:.1}% of real time ({:.2} Mcycles/s); a wait on a UART or timer flag shows as one line for a long time", 100.0 * self.rate.2 / real, self.rate.2 / 1e6),
                _ if self.job.is_some() => "stepping... (Pause cancels)".to_string(),
                (Some(Stop::Watchpoint(c)), _) => format!("{} — data watchpoint at 0x{:04X}: {:02X} → {:02X}", self.msg, c.addr, c.before, c.after),
                (Some(Stop::Condition { index, value }), _) => {
                    let what = self.m.as_ref().and_then(|m| m.debugger.conditions.get(*index).map(|c| c.describe())).or_else(|| self.mds.as_ref().and_then(|m| m.debugger.conditions.get(*index).map(|c| c.describe()))).or_else(|| self.m16.as_ref().and_then(|m| m.debugger.conditions.get(*index).map(|c| c.describe()))).unwrap_or_default();
                    format!("{} — condition met: {what} (value 0x{value:X})", self.msg)
                }
                (Some(s), _) => format!("{} — stopped: {s:?}", self.msg),
                _ => self.msg.clone(),
            });
        });
        if self.mds.is_some() {
            self.ui_ds(ui);
            return;
        }
        if self.m16.is_some() {
            self.ui16(ui);
            return;
        }
        let Some(m) = self.m.as_mut() else {
            // No program yet: still let the LEDs and OLED be wired; they are kept for the next Load.
            if self.pre_pins.0 != self.device {
                let pins = devdesc::Device::load(&self.devices_dir.join(format!("{}.toml", self.device)))
                    .ok()
                    .and_then(|d| if d.device.family == "pic16e" { Machine16::new(d).ok().map(|m| m.cpu.pins()) } else { Machine::new(d).ok().map(|m| m.cpu.p.pins(&m.cpu.m)) })
                    .unwrap_or_default();
                self.pre_pins = (self.device.clone(), pins);
            }
            egui::Panel::right("data").default_size(360.0).show(ui, |ui| {
                ui.heading("Board");
                if self.pre_pins.1.is_empty() {
                    ui.label("Pick a device to wire LEDs and an OLED.");
                } else if board_ui(ui, &mut self.board_cfg, &self.pre_pins.1) {
                    self.board_cfg = self.board_cfg.fresh();
                }
            });
            egui::CentralPanel::default().show(ui, |ui| {
                ui.label("Enter the path of a .hex file built by basil and press Load. LEDs and an OLED can be wired in the Board panel first.");
            });
            return;
        };
        let pc = m.cpu.pc;
        m.cpu.p.board.fosc_mhz = f64::from(self.fosc_mhz);
        if !m.cpu.p.board.is_empty() {
            let duty = m.cpu.p.board.take_window();
            self.led_duty = duty;
            egui::Panel::bottom("board").show(ui, |ui| board_strip(ui, &m.cpu.p.board, &self.led_duty));
        }
        egui::Panel::left("regs").default_size(230.0).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.heading("CPU");
                if ui.small_button("Edit…").clicked() { self.tab = 6; }
            });
            let r = m.cpu.m.regs.clone();
            let mem = &m.cpu.m.mem;
            let g = |a: u32| mem[a as usize];
            let fsr = |a: u32| u32::from(g(a + 1)) << 8 | u32::from(g(a));
            let st = g(r.status);
            egui::Grid::new("regs").num_columns(2).show(ui, |ui| {
                let row = |ui: &mut egui::Ui, n: &str, v: String| {
                    ui.label(n);
                    ui.monospace(v);
                    ui.end_row();
                };
                row(ui, "PC", format!("{pc:06X}"));
                row(ui, "WREG", format!("{:02X}  ({})", g(r.wreg), g(r.wreg)));
                row(ui, "BSR", format!("{:02X}", g(r.bsr)));
                row(ui, "STATUS", format!("{st:02X}  {}", ["N", "OV", "Z", "DC", "C"].iter().zip([16u8, 8, 4, 2, 1]).map(|(n, b)| if st & b != 0 { (*n).to_string() } else { "-".repeat(n.len()) }).collect::<Vec<_>>().join(" ")));
                for i in 0..3 {
                    row(ui, &format!("FSR{i}"), format!("{:04X}", fsr(r.fsr[i])));
                }
                row(ui, "PROD", format!("{:02X}{:02X}", g(r.prodh), g(r.prodl)));
                row(ui, "TBLPTR", format!("{:06X}", u32::from(g(r.tblptr + 2)) << 16 | fsr(r.tblptr)));
                row(ui, "TABLAT", format!("{:02X}", g(r.tablat)));
                row(ui, "STKPTR", format!("{:02X}", g(r.stkptr)));
                row(ui, "Cycles", m.cpu.cycles.to_string());
                row(ui, "Instr", m.cpu.icount.to_string());
                row(ui, "Fosc", format!("{} MHz", m.cpu.p.board.effective_fosc_mhz()));
                row(ui, "Time", format!("{:.3} ms", m.cpu.p.board.time_ns(m.cpu.cycles) / 1e6));
            });
            stopwatch_ui(ui, &mut self.sw, &mut self.sw_time, m.cpu.cycles, m.cpu.p.board.time_ns(m.cpu.cycles) as u64);
            ui.separator();
            ui.heading(if m.debug.funcs.is_empty() { "Return stack" } else { "Call stack" });
            let sp = (m.cpu.stack_level() as usize).min(m.cpu.stack.len() - 1); // STKPTR without its flag bits
            let sites = m.call_sites(); // innermost first: level sp, sp - 1, ...
            let dbg = &m.debug;
            // Routine and BASIC line of a program address.
            let loc = |a: u32| -> String {
                let f = dbg.func_at(a).map_or("?".to_string(), |i| dbg.func_label(i));
                match dbg.lines.lookup(a) {
                    Some((p, l)) => format!("{f}  {}:{l}", p.file_name().unwrap_or_default().to_string_lossy()),
                    None => f.to_string(),
                }
            };
            if !dbg.funcs.is_empty() {
                ui.monospace(format!("> {}", loc(pc)));
            }
            for i in (1..=sp).rev().take(12) {
                // The return address follows the CALL; look at the instruction before it.
                let ret = m.cpu.stack[i];
                if dbg.funcs.is_empty() {
                    ui.monospace(format!("{i:>3}  {ret:06X}"));
                } else {
                    // The CALL before the return address, or the instruction an interrupt resumes at.
                    ui.monospace(format!("{i:>3}  {}", loc(sites[sp - i])));
                }
            }
            if !m.cpu.m.unmodelled.is_empty() || !m.cpu.notes.is_empty() {
                ui.separator();
                ui.heading("Notes");
                for n in &m.cpu.notes {
                    ui.label(n);
                }
                if !m.cpu.m.unmodelled.is_empty() {
                    ui.label(format!("unmodelled SFRs touched: {}", m.cpu.m.unmodelled.iter().cloned().collect::<Vec<_>>().join(" ")));
                }
            }
        });
        egui::Panel::right("data").default_size(360.0).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (i, t) in monitor::TABS.iter().enumerate() {
                    ui.selectable_value(&mut self.tab, i, *t);
                }
            });
            ui.separator();
            match self.tab {
                0 => {
                    let rows = (m.cpu.m.size / 16) as usize;
                    egui::ScrollArea::vertical().show_rows(ui, 14.0, rows, |ui, range| {
                        for row in range {
                            let a = row * 16;
                            let cells: [Option<u8>; 16] = std::array::from_fn(|i| Some(m.cpu.peek((a + i) as u32)));
                            monitor::memory_row(ui, a, &cells, self.view_snap.as_deref());
                        }
                    });
                }
                1 => {
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut self.mem_filter).hint_text("filter"));
                        ui.checkbox(&mut self.only_changed, "changed only").on_hover_text("only registers that changed since the last Step or Run began");
                    });
                    let prev = self.view_snap.as_deref();
                    let is_changed = |a: u32, v: u8| prev.and_then(|p| p.get(a as usize)).is_some_and(|&p| p != v);
                    let f = self.mem_filter.to_uppercase();
                    let mut list: Vec<(u32, String)> = m.cpu.m.names.iter().enumerate().filter_map(|(a, n)| n.as_ref().map(|n| (a as u32, n.clone()))).filter(|(_, n)| f.is_empty() || n.to_uppercase().contains(&f)).filter(|(a, _)| !self.only_changed || is_changed(*a, m.cpu.peek(*a))).collect();
                    list.sort_by(|x, y| x.1.cmp(&y.1));
                    egui::ScrollArea::vertical().show_rows(ui, 20.0, list.len(), |ui, range| {
                        for (a, n) in &list[range] {
                            let mut v = m.cpu.peek(*a);
                            ui.horizontal(|ui| {
                                let col = if is_changed(*a, v) { monitor::CHANGED } else { ui.visuals().text_color() };
                                let r = ui.add(egui::Label::new(egui::RichText::new(format!("{n:<14} {a:04X}")).monospace().color(col)).sense(egui::Sense::click())).on_hover_text("right-click: trace in Waves");
                                if monitor::trace_menu(&r, n, m.debugger.can_edit_signals()) {
                                    self.msg = monitor::trace_byte(&mut m.debugger, n, *a);
                                }
                                if ui.add_enabled(!self.running && self.job.is_none(), egui::DragValue::new(&mut v).hexadecimal(2, false, true)).on_hover_text("Edit hex value; normal register write semantics apply").changed() {
                                    m.cpu.write(*a, v);
                                    m.cpu.settle();
                                }
                                ui.label(egui::RichText::new(format!("{v:08b}")).monospace().color(col));
                            });
                        }
                    });
                }
                3 => {
                    let pins = m.cpu.p.pins(&m.cpu.m);
                    if board_ui(ui, &mut m.cpu.p.board, &pins) {
                        // A pin or address changed: re-attach the parts (the OLED starts blank, as after a power-up).
                        let b = m.cpu.p.board.clone();
                        m.cpu.p.set_board(b);
                        self.board_cfg = m.cpu.p.board.fresh();
                    }
                }
                4 => variables_ui(ui, &m.debug, pc, &m.frames(), &m.peek(0, m.cpu.m.mem.len()), &m.cpu.prog, self.snap.as_ref().map(|s| (s, self.snap_frames.as_slice()))),
                6 => {
                    let pins = m.cpu.p.pins(&m.cpu.m);
                    let idle = !self.running && self.job.is_none();
                    let actions = egui::ScrollArea::vertical().show(ui, |ui| {
                        self.debugger_tools.show(ui, &mut m.debugger, idle, &pins,
                            |n| debugger_addr(&m.debug, &m.syms, &m.dev, n, m.cpu.pc).filter(|&a| a < m.cpu.m.size),
                            |a| m.cpu.peek(a), m.cpu.pc)
                    }).inner;
                    for action in actions {
                        match action {
                            debugger::Action::Write(a, v) => { m.cpu.write(a, v); m.cpu.settle(); }
                            debugger::Action::Pc(pc) => {
                                m.cpu.pc = (pc & !1) % m.cpu.prog.len() as u32;
                                m.cpu.note_entry();
                            }
                            debugger::Action::Pin((letter, bit), high) => {
                                let ok = m.cpu.p.pin_feed(letter, m.cpu.cycles, 1 << bit, u8::from(high) << bit);
                                self.debugger_tools.input_result(ok);
                            }
                            debugger::Action::Adc(ch, code) => {
                                let ok = m.cpu.p.adc_feed(ch, m.cpu.cycles, code);
                                self.debugger_tools.input_result(ok);
                            }
                        }
                    }
                }
                5 => {
                    let ports: Vec<u8> = (1..=3).filter(|&n| m.cpu.p.has_uart(n)).collect();
                    if let Some((port, stream)) = self.terminal.ui(ui, &m.cpu.p.tx, &ports, m.cpu.cycles) {
                        m.cpu.p.rx_send(port, stream);
                    }
                }
                7 => {
                    let idle = !self.running && self.job.is_none();
                    let pins = m.cpu.p.pin_overview(&m.cpu.m, m.cpu.cycles);
                    match monitor::pins_ui(ui, &pins, idle, m.debugger.can_edit_signals(), &self.pin_snap) {
                        Some(monitor::PinAction::Drive((letter, bit), high)) => {
                            m.cpu.p.pin_feed(letter, m.cpu.cycles, 1 << bit, u8::from(high) << bit);
                        }
                        Some(monitor::PinAction::Trace(pin)) => self.msg = monitor::trace_pin(&mut m.debugger, &m.dev, pin),
                        None => {}
                    }
                }
                8 => {
                    let idle = !self.running && self.job.is_none();
                    if let Some(req) = monitor::periph_ui(ui, &m.dev, &|a| m.cpu.peek(a), self.view_snap.as_deref(), &mut self.fire, idle) {
                        for (a, v) in monitor::fire_writes(&m.dev, &|a| m.cpu.peek(a), &req) {
                            m.cpu.write(a, v);
                        }
                        m.cpu.settle();
                        self.msg = monitor::fire_report(&m.dev, &|a| m.cpu.peek(a), &req);
                    }
                }
                9 => {
                    let idle = !self.running && self.job.is_none();
                    self.debugger_tools.waves(ui, &mut m.debugger, idle);
                }
                _ => {
                    let (syms, dev, debug, pc) = (&m.syms, &m.dev, &m.debug, m.cpu.pc);
                    watch_ui(ui, &mut self.watch, &mut self.watch_in, |n| watch_addr(debug, syms, dev, n, pc), |a, l, rom| if rom { debug.rom_bytes(&m.cpu.prog, a, l) } else { m.peek(a, l) });
                }
            }
        });
        egui::CentralPanel::default().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.heading("Program");
                if !self.lines.is_empty() {
                    ui.selectable_value(&mut self.src_view, true, "Source");
                    ui.selectable_value(&mut self.src_view, false, "Disassembly");
                }
                ui.checkbox(&mut self.follow, "follow PC");
                if self.src_view && !self.lines.is_empty() {
                    ui.checkbox(&mut self.stay_home, "stay in my code").on_hover_text("while the PC is in a library routine (DelaySeconds ...), show the line of your program that called it");
                }
                ui.add(egui::TextEdit::singleline(&mut self.goto_in).hint_text("goto 0x…").desired_width(80.0));
                if ui.button("Go").clicked() {
                    if let Some(a) = hex_u32(&self.goto_in) {
                        self.view_addr = a & !1;
                        self.follow = false;
                    }
                }
            });
            if self.lines.is_empty() {
                ui.colored_label(egui::Color32::from_rgb(255, 150, 80), "No source line information in this build. Build with basil -g or xc8-cc -g (VS Code: Build Debug, Ctrl+F7; F7 has no line information) and load dist/<name>.hex or .elf: then Source, Variables, Line stepping and the call stack work.");
            }
            if self.src_view && !self.lines.is_empty() {
                let home = std::path::Path::new(self.loaded.as_ref().map_or("", |l| l.1.trim())).file_stem().map(|s| s.to_string_lossy().trim_end_matches("_debug").to_ascii_lowercase());
                let callers = m.call_sites();
                source_pane(ui, &self.lines, &self.elf_dir, &mut self.sources, &mut self.last_src, &mut m.breakpoints, &callers, pc, self.follow, if self.stay_home { home } else { None });
                return;
            }
            let prog = &m.cpu.prog;
            let word = |a: u32| -> u16 { prog.get(a as usize).map_or(0xFF, |b| u16::from(*b)) | prog.get(a as usize + 1).map_or(0xFF, |b| u16::from(*b)) << 8 };
            // Decode forward from the window start; start the window a few instructions before the PC so that
            // the listing stays aligned (it is aligned from the reset vector's instruction boundaries when
            // starting at a label or at the PC itself).
            let start = if self.follow { pc } else { self.view_addr };
            let wide = m.cpu.m.implemented[m.cpu.m.regs.fsr[0] as usize + 1] > 0x0F;
            let mut a = start;
            let lines = ((ui.available_height() / 15.0) as usize).clamp(8, 80);
            let mut bp_toggle = None;
            let mut next_view = start;
            for i in 0..lines {
                let (text, n) = disasm(a, word(a), word(a + 2), word(a + 4), wide);
                if i == 8.min(lines - 1) {
                    next_view = a;
                }
                if let Some(l) = self.labels.get(&a) {
                    ui.colored_label(egui::Color32::from_rgb(120, 170, 255), format!("{l}:"));
                }
                let has_bp = m.breakpoints.contains(&a);
                let line = format!("{} {a:06X}  {:04X}  {text}", if has_bp { "●" } else { " " }, word(a));
                let mut rt = egui::RichText::new(line).monospace();
                if a == pc {
                    rt = rt.background_color(egui::Color32::from_rgb(70, 90, 20)).color(egui::Color32::WHITE);
                } else if has_bp {
                    rt = rt.color(egui::Color32::from_rgb(255, 110, 110));
                }
                if ui.add(egui::Label::new(rt).sense(egui::Sense::click())).clicked() {
                    bp_toggle = Some(a);
                }
                a += 2 * n;
            }
            let _ = next_view;
            if let Some(b) = bp_toggle {
                if let Some(p) = m.breakpoints.iter().position(|x| *x == b) {
                    m.breakpoints.remove(p);
                } else {
                    m.breakpoints.push(b);
                }
            }
            ui.label("click an instruction to toggle a breakpoint");
        });
    }
}

/// The calls that get a "caller" section, as indices into `frames` (`DebugInfo::frames`: the current routine first, then each
/// pending CALL, innermost first). A routine without parameters or locals gets none. A routine whose variables
/// all have fixed addresses gets one section, and none when it is the current routine, as every call of it shows the same
/// bytes; a routine with variables on XC8's software stack gets one per call, so each level of a recursion shows its own.
fn caller_frames(debug: &picsim::debuginfo::DebugInfo, frames: &[picsim::debuginfo::Frame]) -> Vec<usize> {
    let cur = frames.first().and_then(|f| f.func);
    let mut out: Vec<usize> = Vec::new();
    for (k, f) in frames.iter().enumerate().skip(1) {
        let Some(i) = f.func else { continue };
        let scoped = || debug.vars.iter().filter(move |v| v.scope == Some(i));
        if scoped().next().is_none() {
            continue;
        }
        if scoped().any(|v| v.frame.is_some()) || (Some(i) != cur && !out.iter().any(|&o| frames[o].func == Some(i))) {
            out.push(k);
        }
    }
    out
}

/// The Variables tab: the globals and the parameters and locals of the routine the PC is in, with their values in `mem`;
/// those that differ from `snap` (data memory and the calls when the last Step or Run began) are marked; a variable on the
/// software stack only when its call is the same one, at the same frame base, as then (`same_call`). `live` are the calls with their
/// frame bases (`Machine::frames`), innermost first; the callers get sections below the current routine's (see
/// `caller_frames`). Variables on XC8's software stack are read at the frame base of their call.
fn variables_ui(ui: &mut egui::Ui, debug: &picsim::debuginfo::DebugInfo, pc: u32, live: &[picsim::debuginfo::Frame], mem: &[u8], prog: &[u8], snap: Option<(&Vec<u8>, &[picsim::debuginfo::Frame])>) {
    if debug.vars.is_empty() {
        ui.label("No variable information. Build with basil -g or xc8-cc -g and keep the .elf beside the .hex.");
        return;
    }
    let f = debug.func_at(pc);
    ui.label(match f {
        Some(i) => format!("in {}", debug.func_label(i)),
        None => "in start-up code (globals only)".to_string(),
    });
    let rom = debug.rom_image(prog);
    let frames = caller_frames(debug, live);
    // On a PIC16 a frame is at a linear address (2000h up): read through the linear view of data memory.
    let data = debug.data_view(mem);
    let (snap, then) = (snap.map(|s| debug.data_view(s.0)), snap.map_or(&[][..], |s| s.1));
    egui::ScrollArea::vertical().show(ui, |ui| {
        let row = |ui: &mut egui::Ui, v: &picsim::debuginfo::Var, k: usize| {
            let base = live.get(k).and_then(|f| f.base);
            let at = v.place(base);
            let comparable = v.frame.is_none() || same_call(then, live, k);
            let changed = !v.rom && comparable && at.is_some_and(|a| snap.as_ref().is_some_and(|s| s.get(a as usize..(a + v.bytes) as usize) != data.get(a as usize..(a + v.bytes) as usize)));
            let col = if changed { egui::Color32::from_rgb(255, 170, 60) } else { ui.visuals().text_color() };
            ui.colored_label(col, format!("{}{}", debug.var_label(v), if v.param { " (arg)" } else { "" }));
            ui.weak(match (at, v.frame) {
                (Some(a), _) => format!("{} @{a:03X}", v.ty),
                (None, Some(off)) => format!("{} @frame{off:+}", v.ty),
                (None, None) => v.ty.clone(),
            });
            ui.add(egui::Label::new(egui::RichText::new(v.show_framed(&data, &rom, debug, base)).monospace().color(col)).wrap());
            ui.end_row();
        };
        egui::Grid::new("vars").num_columns(3).striped(true).show(ui, |ui| {
            for v in debug.visible(f) {
                row(ui, v, 0);
            }
        });
        for (n, &k) in frames.iter().enumerate() {
            let i = live[k].func.unwrap_or_default();
            ui.separator();
            ui.label(format!("caller: {}", debug.func_label(i)));
            egui::Grid::new(format!("vars_caller{n}")).num_columns(3).striped(true).show(ui, |ui| {
                for v in debug.vars.iter().filter(|v| v.scope == Some(i)) {
                    row(ui, v, k);
                }
            });
        }
    });
    ui.label("orange: changed since the last Step or Run");
}

/// True when call `k` of `now` (innermost first) is the call at the same depth of `then`, from the bottom of the stack, with
/// the same routine and frame base: only then do the bytes of its frame in the snapshot belong to it.
fn same_call(then: &[picsim::debuginfo::Frame], now: &[picsim::debuginfo::Frame], k: usize) -> bool {
    let Some(j) = now.len().checked_sub(k + 1) else { return false };
    then.len() > j && now.get(k) == then.get(then.len() - 1 - j)
}

/// Where Watch finds `name`: a global that several files define `static` as C sees it from the routine at `pc` (or the one
/// `name@file.c` names), else as before, a symbol (the listing's win over the ELF's), a global or `const` from the ELF, an
/// SFR. The flag: a program address. The text: the file of the copy taken, for a name several files define.
fn watch_addr(debug: &picsim::debuginfo::DebugInfo, syms: &std::collections::BTreeMap<String, u32>, dev: &devdesc::Device, name: &str, pc: u32) -> Option<(u32, bool, Option<String>)> {
    let (_, file) = picsim::debuginfo::split_file(name);
    if debug.is_ambiguous(name) || file.is_some() {
        let p = debug.path_ref_at(name, Some(pc))?;
        let (base, _) = picsim::debuginfo::split_file(name);
        let end = base.find(['.', '[']).unwrap_or(base.len());
        let from = debug.global(&base[..end], Some(pc)).filter(|_| file.is_none()).map(|v| debug.unit_file(v.unit).to_string());
        return Some((p.0, p.2, from));
    }
    let at = |p: (u32, u32, bool)| (p.0, p.2, None);
    syms.get(name).map(|&a| (a, false, None)).or_else(|| debug.path_ref_at(name, Some(pc)).map(at)).or_else(|| dev.find_sfr(name).map(|s| (s.addr, false, None)))
}

/// Data names and numeric addresses for mutation/capture; ROM symbols cannot be written.
fn debugger_addr(debug: &picsim::debuginfo::DebugInfo, syms: &BTreeMap<String, u32>, dev: &devdesc::Device, name: &str, pc: u32) -> Option<u32> {
    hex_u32(name).or_else(|| watch_addr(debug, syms, dev, name, pc).filter(|(_, rom, _)| !rom).map(|(a, _, _)| a))
        .filter(|&a| a < if dev.device.family == "pic18" { 0x10000 } else { 0x3000 })
}

/// The Watch tab: symbols (or SFR names) with a byte count, shown as unsigned, signed and hex. `addr` resolves a name,
/// `peek` reads bytes without side effects.
fn watch_ui(ui: &mut egui::Ui, watch: &mut Vec<(String, usize)>, input: &mut String, addr: impl Fn(&str) -> Option<(u32, bool, Option<String>)>, peek: impl Fn(u32, usize, bool) -> Vec<u8>) {
    ui.horizontal(|ui| {
        ui.add(egui::TextEdit::singleline(input).hint_text("symbol[:bytes]"));
        if ui.button("Add").clicked() {
            let (n, l) = input.split_once(':').map_or((input.as_str(), 1), |(n, l)| (n, l.parse().unwrap_or(1)));
            watch.push((n.trim().to_string(), l.clamp(1, 8)));
            input.clear();
        }
    });
    let mut del = None;
    for (i, (n, l)) in watch.iter().enumerate() {
        ui.horizontal(|ui| {
            match addr(n) {
                Some((a, rom, from)) => {
                    let v: u64 = peek(a, *l, rom).iter().rev().fold(0, |x, y| x << 8 | u64::from(*y));
                    let signed = if *l < 8 { ((v << (64 - 8 * l)) as i64) >> (64 - 8 * l) } else { v as i64 };
                    let n = from.map_or(n.clone(), |f| format!("{n} ({f})")); // which file's copy, for a name two files define
                    ui.monospace(format!("{n}[{l}] @{}{a:04X} = {v} ({signed}) 0x{v:X}", if rom { "prog " } else { "" }));
                }
                None => {
                    ui.monospace(format!("{n}: unknown"));
                }
            }
            if ui.small_button("x").clicked() {
                del = Some(i);
            }
        });
    }
    if let Some(i) = del {
        watch.remove(i);
    }
}

impl App {
    /// The window body for a dsPIC33 part: CPU registers and call stack, Memory / SFRs / Variables / Terminal, the program.
    fn ui_ds(&mut self, ui: &mut egui::Ui) {
        let Some(m) = self.mds.as_mut() else { return };
        let pc = m.cpu.pc;
        // the Fosc box is the override: 0 goes back to the firmware's clock
        let want = (self.fosc_mhz > 0.0).then(|| f64::from(self.fosc_mhz));
        if m.cpu.p.fosc_override != want {
            match want {
                Some(f) => m.cpu.set_fosc_override(f),
                None => m.cpu.clear_fosc_override(),
            }
        }
        egui::Panel::left("regs").default_size(260.0).show(ui, |ui| {
            ui.heading("CPU");
            let sr = m.cpu.sr_read();
            egui::Grid::new("regsds").num_columns(2).show(ui, |ui| {
                let row = |ui: &mut egui::Ui, n: &str, v: String| {
                    ui.label(n);
                    ui.monospace(v);
                    ui.end_row();
                };
                row(ui, "PC", format!("{pc:06X}"));
                for i in 0..16 {
                    row(ui, &format!("W{i}"), format!("{:04X}  ({})", m.cpu.w[i], m.cpu.w[i] as i16));
                }
                let flags = [("OA", picsim::dspic::OA), ("OB", picsim::dspic::OB), ("SA", picsim::dspic::SA), ("SB", picsim::dspic::SB), ("DA", picsim::dspic::DA), ("DC", picsim::dspic::DC), ("RA", picsim::dspic::RA), ("N", picsim::dspic::N), ("OV", picsim::dspic::OV), ("Z", picsim::dspic::Z), ("C", picsim::dspic::C)];
                row(ui, "SR", format!("{sr:04X}  IPL {}", m.cpu.ipl()));
                row(ui, "", flags.iter().map(|(n, b)| if sr & b != 0 { (*n).to_string() } else { "-".repeat(n.len()) }).collect::<Vec<_>>().join(" "));
                row(ui, "ACCA", format!("{:010X}", m.cpu.acc[0] as u64 & 0xFF_FFFF_FFFF));
                row(ui, "ACCB", format!("{:010X}", m.cpu.acc[1] as u64 & 0xFF_FFFF_FFFF));
                row(ui, "CORCON", format!("{:04X}", m.cpu.peek(0x44) as u16 | u16::from(m.cpu.peek(0x45)) << 8));
                row(ui, "Cycles", m.cpu.cycles.to_string());
                row(ui, "Instr", m.cpu.icount.to_string());
                row(ui, "Fosc", format!("{} MHz", m.cpu.fosc_mhz()));
                row(ui, "Time", format!("{:.3} ms", m.cpu.time_ns() / 1e6));
            });
            stopwatch_ui(ui, &mut self.sw, &mut self.sw_time, m.cpu.cycles, m.cpu.time_ns() as u64);
            ui.separator();
            ui.heading("Call stack");
            let dbg = &m.debug;
            let loc = |a: u32| -> String {
                let f = dbg.func_at(a).map_or("?".to_string(), |i| dbg.func_label(i));
                match dbg.lines.lookup(a) {
                    Some((p, l)) => format!("{f}  {}:{l}", p.file_name().unwrap_or_default().to_string_lossy()),
                    None => f,
                }
            };
            ui.monospace(format!("> {}", if dbg.funcs.is_empty() { format!("{pc:06X}") } else { loc(pc) }));
            for (i, site) in m.call_sites().iter().enumerate() {
                let near = self.labels.range(..=*site).next_back().map_or(String::new(), |(a, n)| format!("  {n}+{}", site - a));
                ui.monospace(format!("{:>3}  {}", i + 1, if dbg.funcs.is_empty() { format!("{site:06X}{near}") } else { loc(*site) }));
            }
            if !m.cpu.unmodelled.is_empty() || !m.cpu.notes.is_empty() {
                ui.separator();
                ui.heading("Notes");
                for n in &m.cpu.notes {
                    ui.label(n);
                }
                if !m.cpu.unmodelled.is_empty() {
                    ui.label(format!("unmodelled SFRs touched: {}", m.cpu.unmodelled.iter().cloned().collect::<Vec<_>>().join(" ")));
                }
            }
        });
        egui::Panel::right("data").default_size(360.0).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (i, t) in [(0, "Memory"), (1, "SFRs"), (4, "Variables"), (5, "Terminal")] {
                    ui.selectable_value(&mut self.tab, i, t);
                }
            });
            ui.separator();
            match self.tab {
                1 => {
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut self.mem_filter).hint_text("filter"));
                        ui.checkbox(&mut self.only_changed, "changed only");
                    });
                    let f = self.mem_filter.to_uppercase();
                    let word = |a: u32| u16::from(m.cpu.peek(a)) | u16::from(m.cpu.peek(a + 1)) << 8;
                    let prev = self.view_snap.as_deref();
                    let pw = |a: u32| prev.map(|p| u16::from(p[a as usize]) | u16::from(p[a as usize + 1]) << 8);
                    let mut list: Vec<(String, u32)> = m.dev.sfr.iter().filter(|s| f.is_empty() || s.name.to_uppercase().contains(&f)).filter(|s| !self.only_changed || pw(s.addr).is_some_and(|p| p != word(s.addr))).map(|s| (s.name.clone(), s.addr)).collect();
                    list.sort_by_key(|x| x.1);
                    egui::ScrollArea::vertical().show_rows(ui, 20.0, list.len(), |ui, range| {
                        for (n, a) in &list[range] {
                            let v = word(*a);
                            let col = if pw(*a).is_some_and(|p| p != v) { monitor::CHANGED } else { ui.visuals().text_color() };
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new(format!("{a:03X} {n:<12} {v:04X}  {v:016b}")).monospace().color(col));
                            });
                        }
                    });
                }
                4 => variables_ui(ui, &m.debug, pc, &m.frames(), &m.peek(0, m.cpu.mem.len()), &m.cpu.prog_b, self.snap.as_ref().map(|s| (s, self.snap_frames.as_slice()))),
                5 => {
                    let ports: Vec<u8> = (1..=3).filter(|&n| m.cpu.p.has_uart[usize::from(n) - 1]).collect();
                    if let Some((port, stream)) = self.terminal.ui(ui, &m.cpu.p.tx, &ports, m.cpu.cycles) {
                        m.cpu.uart_feed(port, stream);
                    }
                }
                _ => {
                    egui::ScrollArea::vertical().show_rows(ui, 14.0, 0x3000 / 16, |ui, range| {
                        for row in range {
                            let a = row * 16;
                            let cells: [Option<u8>; 16] = std::array::from_fn(|i| Some(m.cpu.peek((a + i) as u32)));
                            monitor::memory_row(ui, a, &cells, self.view_snap.as_deref());
                        }
                    });
                }
            }
        });
        egui::CentralPanel::default().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.heading("Program");
                if !self.lines.is_empty() {
                    ui.selectable_value(&mut self.src_view, true, "Source");
                    ui.selectable_value(&mut self.src_view, false, "Disassembly");
                }
                ui.checkbox(&mut self.follow, "follow PC");
                ui.add(egui::TextEdit::singleline(&mut self.goto_in).hint_text("goto 0x…").desired_width(100.0));
                if ui.button("Go").clicked()
                    && let Some(a) = hex_u32(&self.goto_in)
                {
                    self.view_addr = a & 0x7F_FFFE;
                    self.follow = false;
                }
            });
            if self.src_view && !self.lines.is_empty() {
                let callers = m.call_sites();
                source_pane(ui, &self.lines, &self.elf_dir, &mut self.sources, &mut self.last_src, &mut m.breakpoints, &callers, pc, self.follow, None);
                return;
            }
            let start = if self.follow { pc.saturating_sub(8) & !1 } else { self.view_addr & !1 };
            let lines = ((ui.available_height() / 15.0) as usize).clamp(8, 80);
            let mut bp_toggle = None;
            let mut a = start;
            for _ in 0..lines {
                let (w, w2) = (m.cpu.fetch(a), m.cpu.fetch(a + 2));
                if let Some(l) = self.labels.get(&a) {
                    ui.colored_label(egui::Color32::from_rgb(120, 170, 255), format!("{l}:"));
                }
                let d = picsim::dspic_isa::decode(w, w2);
                let text = d.map_or("?".to_string(), |d| picsim::dspic_isa::format(&d.inst, a, false));
                let has_bp = m.breakpoints.contains(&a);
                let mut rt = egui::RichText::new(format!("{} {a:06X}  {w:06X}  {text}", if has_bp { "●" } else { " " })).monospace();
                if a == pc {
                    rt = rt.background_color(egui::Color32::from_rgb(70, 90, 20)).color(egui::Color32::WHITE);
                } else if has_bp {
                    rt = rt.color(egui::Color32::from_rgb(255, 110, 110));
                }
                if ui.add(egui::Label::new(rt).sense(egui::Sense::click())).clicked() {
                    bp_toggle = Some(a);
                }
                a += 2 * u32::from(d.map_or(1, |d| d.words));
            }
            if let Some(b) = bp_toggle {
                if let Some(p) = m.breakpoints.iter().position(|x| *x == b) {
                    m.breakpoints.remove(p);
                } else {
                    m.breakpoints.push(b);
                }
            }
            ui.label("click an instruction to toggle a breakpoint");
        });
    }

    /// The window body for a PIC16 part: core registers and return stack, Memory / SFRs / Watch, and the disassembly.
    fn ui16(&mut self, ui: &mut egui::Ui) {
        let Some(m) = self.m16.as_mut() else { return };
        let pc = m.cpu.pc;
        m.cpu.board.fosc_mhz = f64::from(self.fosc_mhz);
        if !m.cpu.board.is_empty() {
            self.led_duty = m.cpu.board.take_window();
            egui::Panel::bottom("board").show(ui, |ui| board_strip(ui, &m.cpu.board, &self.led_duty));
        }
        egui::Panel::left("regs").default_size(230.0).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.heading("CPU");
                if ui.small_button("Edit…").clicked() { self.tab = 6; }
            });
            let g = |a: usize| m.cpu.mem[a];
            // Core registers sit at the same addresses on every enhanced mid-range part: STATUS 03h, FSR0 04h/05h, FSR1 06h/07h, BSR 08h, WREG 09h, PCLATH 0Ah, INTCON 0Bh.
            let st = g(3);
            egui::Grid::new("regs16").num_columns(2).show(ui, |ui| {
                let row = |ui: &mut egui::Ui, n: &str, v: String| {
                    ui.label(n);
                    ui.monospace(v);
                    ui.end_row();
                };
                row(ui, "PC", format!("{pc:04X}"));
                row(ui, "WREG", format!("{:02X}  ({})", g(9), g(9)));
                row(ui, "BSR", format!("{:02X}", g(8)));
                row(ui, "STATUS", format!("{st:02X}  {}", [("Z", picsim::pic16::Z), ("DC", picsim::pic16::DC), ("C", picsim::pic16::C)].iter().map(|(n, b)| if st & b != 0 { (*n).to_string() } else { "-".repeat(n.len()) }).collect::<Vec<_>>().join(" ")));
                row(ui, "PCLATH", format!("{:02X}", g(10)));
                row(ui, "INTCON", format!("{:02X}", g(11)));
                row(ui, "FSR0", format!("{:02X}{:02X}", g(5), g(4)));
                row(ui, "FSR1", format!("{:02X}{:02X}", g(7), g(6)));
                row(ui, "Cycles", m.cpu.cycles.to_string());
                row(ui, "Instr", m.cpu.icount.to_string());
                row(ui, "Fosc", format!("{} MHz", m.cpu.board.effective_fosc_mhz()));
                row(ui, "Time", format!("{:.3} ms", m.cpu.board.time_ns(m.cpu.cycles) / 1e6));
            });
            stopwatch_ui(ui, &mut self.sw, &mut self.sw_time, m.cpu.cycles, m.cpu.board.time_ns(m.cpu.cycles) as u64);
            ui.separator();
            let dbg = &m.debug;
            ui.heading(if dbg.funcs.is_empty() { "Return stack" } else { "Call stack" });
            // Routine and BASIC line of a program (word) address.
            let loc = |a: u32| -> String {
                let f = dbg.func_at(a).map_or("?".to_string(), |i| dbg.func_label(i));
                match dbg.lines.lookup(a) {
                    Some((p, l)) => format!("{f}  {}:{l}", p.file_name().unwrap_or_default().to_string_lossy()),
                    None => f.to_string(),
                }
            };
            if !dbg.funcs.is_empty() {
                ui.monospace(format!("> {}", loc(pc)));
            }
            let depth = m.cpu.depth() as usize;
            let sites = m.call_sites(); // innermost first: slot depth - 1, depth - 2, ...
            for i in (0..depth.min(16)).rev() { // STKPTR keeps counting after an overflow with STVREN = 0, but only 16 entries exist
                let ret = m.cpu.stack_entry(i);
                if dbg.funcs.is_empty() {
                    // The entry is the address after the CALL (or the interrupted instruction): name the label at or before it.
                    let near = self.labels.range(..=ret.saturating_sub(1)).next_back().map_or(String::new(), |(a, n)| format!("  {n}+{}", ret.saturating_sub(1) - a));
                    ui.monospace(format!("{:>3}  {ret:04X}{near}", i + 1));
                } else {
                    // The CALL is the word before the return address; an interrupt resumes at it.
                    ui.monospace(format!("{:>3}  {}", i + 1, loc(sites[depth.min(16) - 1 - i])));
                }
            }
            if !m.cpu.unmodelled.is_empty() || !m.cpu.notes.is_empty() {
                ui.separator();
                ui.heading("Notes");
                for n in &m.cpu.notes {
                    ui.label(n);
                }
                if !m.cpu.unmodelled.is_empty() {
                    ui.label(format!("unmodelled SFRs touched: {}", m.cpu.unmodelled.iter().cloned().collect::<Vec<_>>().join(" ")));
                }
            }
        });
        egui::Panel::right("data").default_size(360.0).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (i, t) in monitor::TABS.iter().enumerate() {
                    ui.selectable_value(&mut self.tab, i, *t);
                }
            });
            ui.separator();
            match self.tab {
                0 => {
                    // Up to the last address that has any bit; an address with none (unimplemented, or an alias of another bank's core registers) shows --.
                    let top = m.cpu.implemented.iter().rposition(|b| *b != 0).map_or(0, |i| i + 1);
                    egui::ScrollArea::vertical().show_rows(ui, 14.0, top.div_ceil(16), |ui, range| {
                        for row in range {
                            let a = row * 16;
                            let has = |i: usize| m.cpu.implemented.get(a + i).is_some_and(|b| *b != 0);
                            let cells: [Option<u8>; 16] = std::array::from_fn(|i| has(i).then(|| m.cpu.peek((a + i) as u32)));
                            monitor::memory_row(ui, a, &cells, self.view_snap.as_deref());
                        }
                    });
                }
                1 => {
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut self.mem_filter).hint_text("filter"));
                        ui.checkbox(&mut self.only_changed, "changed only").on_hover_text("only registers that changed since the last Step or Run began");
                    });
                    let prev = self.view_snap.as_deref();
                    let is_changed = |a: u32, v: u8| prev.and_then(|p| p.get(a as usize)).is_some_and(|&p| p != v);
                    let f = self.mem_filter.to_uppercase();
                    let mut list: Vec<(String, u32)> = m.dev.sfr.iter().filter(|s| f.is_empty() || s.name.to_uppercase().contains(&f)).filter(|s| !self.only_changed || is_changed(s.addr, m.cpu.peek(s.addr))).map(|s| (s.name.clone(), s.addr)).collect();
                    list.sort();
                    egui::ScrollArea::vertical().show_rows(ui, 20.0, list.len(), |ui, range| {
                        for (n, a) in &list[range] {
                            let mut v = m.cpu.peek(*a);
                            ui.horizontal(|ui| {
                                let col = if is_changed(*a, v) { monitor::CHANGED } else { ui.visuals().text_color() };
                                let r = ui.add(egui::Label::new(egui::RichText::new(format!("{n:<14} {a:04X}")).monospace().color(col)).sense(egui::Sense::click())).on_hover_text("right-click: trace in Waves");
                                if monitor::trace_menu(&r, n, m.debugger.can_edit_signals()) {
                                    self.msg = monitor::trace_byte(&mut m.debugger, n, *a);
                                }
                                if ui.add_enabled(!self.running && self.job.is_none(), egui::DragValue::new(&mut v).hexadecimal(2, false, true)).on_hover_text("Edit hex value; normal register write semantics apply").changed() {
                                    m.cpu.write(*a, v);
                                    m.cpu.settle();
                                }
                                ui.label(egui::RichText::new(format!("{v:08b}")).monospace().color(col));
                            });
                        }
                    });
                }
                3 => {
                    let pins = m.cpu.pins();
                    if board_ui(ui, &mut m.cpu.board, &pins) {
                        // A pin or address changed: re-attach the parts (the OLED starts blank, as after a power-up).
                        let b = m.cpu.board.clone();
                        m.cpu.set_board(b);
                        self.board_cfg = m.cpu.board.fresh();
                    }
                }
                4 => variables_ui(ui, &m.debug, pc, &m.frames(), &m.peek(0, m.cpu.mem.len()), &m.cpu.prog, self.snap.as_ref().map(|s| (s, self.snap_frames.as_slice()))),
                6 => {
                    let pins = m.cpu.pins();
                    let idle = !self.running && self.job.is_none();
                    let actions = egui::ScrollArea::vertical().show(ui, |ui| {
                        self.debugger_tools.show(ui, &mut m.debugger, idle, &pins,
                            |n| debugger_addr(&m.debug, &m.syms, &m.dev, n, m.cpu.pc).and_then(|a| {
                                if (0x2000..m.cpu.linear_end()).contains(&a) { Some(picsim::pic16::linear_to_data(a - 0x2000) as u32) }
                                else if a < 0x2000 { let offset = a & 0x7f; Some(if offset < 12 || offset >= 0x70 { offset } else { a }) }
                                else { None }
                            }),
                            |a| m.cpu.peek(a), m.cpu.pc)
                    }).inner;
                    for action in actions {
                        match action {
                            debugger::Action::Write(a, v) => { m.cpu.write(a, v); m.cpu.settle(); }
                            debugger::Action::Pc(pc) => {
                                m.cpu.pc = pc % (m.cpu.prog.len() as u32 / 2);
                                m.cpu.note_entry();
                            }
                            debugger::Action::Pin((letter, bit), high) => {
                                let ok = m.cpu.pin_feed(letter, m.cpu.cycles, 1 << bit, u8::from(high) << bit);
                                self.debugger_tools.input_result(ok);
                            }
                            debugger::Action::Adc(ch, code) => {
                                let ok = m.cpu.adc_feed(ch, m.cpu.cycles, code);
                                self.debugger_tools.input_result(ok);
                            }
                        }
                    }
                }
                5 => {
                    let ports: Vec<u8> = (1..=3).filter(|&n| m.cpu.has_uart(n)).collect();
                    if let Some((port, stream)) = self.terminal.ui(ui, &m.cpu.tx, &ports, m.cpu.cycles) {
                        m.cpu.rx_send(port, stream);
                    }
                }
                7 => {
                    let idle = !self.running && self.job.is_none();
                    let pins = m.cpu.pin_overview();
                    match monitor::pins_ui(ui, &pins, idle, m.debugger.can_edit_signals(), &self.pin_snap) {
                        Some(monitor::PinAction::Drive((letter, bit), high)) => {
                            m.cpu.pin_feed(letter, m.cpu.cycles, 1 << bit, u8::from(high) << bit);
                        }
                        Some(monitor::PinAction::Trace(pin)) => self.msg = monitor::trace_pin(&mut m.debugger, &m.dev, pin),
                        None => {}
                    }
                }
                8 => {
                    let idle = !self.running && self.job.is_none();
                    if let Some(req) = monitor::periph_ui(ui, &m.dev, &|a| m.cpu.peek(a), self.view_snap.as_deref(), &mut self.fire, idle) {
                        for (a, v) in monitor::fire_writes(&m.dev, &|a| m.cpu.peek(a), &req) {
                            m.cpu.write(a, v);
                        }
                        m.cpu.settle();
                        self.msg = monitor::fire_report(&m.dev, &|a| m.cpu.peek(a), &req);
                    }
                }
                9 => {
                    let idle = !self.running && self.job.is_none();
                    self.debugger_tools.waves(ui, &mut m.debugger, idle);
                }
                _ => {
                    let (syms, dev, debug, pc) = (&m.syms, &m.dev, &m.debug, m.cpu.pc);
                    watch_ui(ui, &mut self.watch, &mut self.watch_in, |n| watch_addr(debug, syms, dev, n, pc), |a, l, rom| if rom { debug.rom_bytes(&m.cpu.prog, a, l) } else { m.peek(a, l) });
                }
            }
        });
        egui::CentralPanel::default().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.heading("Program");
                if !self.lines.is_empty() {
                    ui.selectable_value(&mut self.src_view, true, "Source");
                    ui.selectable_value(&mut self.src_view, false, "Disassembly");
                }
                ui.checkbox(&mut self.follow, "follow PC");
                if self.src_view && !self.lines.is_empty() {
                    ui.checkbox(&mut self.stay_home, "stay in my code").on_hover_text("while the PC is in a library routine (DelaySeconds ...), show the line of your program that called it");
                }
                ui.add(egui::TextEdit::singleline(&mut self.goto_in).hint_text("goto 0x… (word)").desired_width(100.0));
                if ui.button("Go").clicked()
                    && let Some(a) = hex_u32(&self.goto_in)
                {
                    self.view_addr = a & 0x7FFF; // the program counter is 15 bits wide; a larger value would overflow the listing's range
                    self.follow = false;
                }
            });
            if self.lines.is_empty() {
                ui.colored_label(egui::Color32::from_rgb(255, 150, 80), "No source line information for this program. Source, Line stepping and the call stack with lines need an ELF with source lines beside the .hex (build with basil -g or xc8-cc -g).");
            }
            if self.src_view && !self.lines.is_empty() {
                let home = std::path::Path::new(self.loaded.as_ref().map_or("", |l| l.1.trim())).file_stem().map(|s| s.to_string_lossy().trim_end_matches("_debug").to_ascii_lowercase());
                let callers = m.call_sites();
                source_pane(ui, &self.lines, &self.elf_dir, &mut self.sources, &mut self.last_src, &mut m.breakpoints, &callers, pc, self.follow, if self.stay_home { home } else { None });
                return;
            }
            // Every instruction is one 14-bit word at a word address, so the listing can start a few words before the PC.
            let start = if self.follow { pc.saturating_sub(4) } else { self.view_addr };
            let lines = ((ui.available_height() / 15.0) as usize).clamp(8, 80);
            let mut bp_toggle = None;
            for a in start..start + lines as u32 {
                let w = m.cpu.fetch(a);
                if let Some(l) = self.labels.get(&a) {
                    ui.colored_label(egui::Color32::from_rgb(120, 170, 255), format!("{l}:"));
                }
                let has_bp = m.breakpoints.contains(&a);
                let mut rt = egui::RichText::new(format!("{} {a:04X}  {w:04X}  {}", if has_bp { "●" } else { " " }, m.cpu.disasm(w))).monospace();
                if a == pc {
                    rt = rt.background_color(egui::Color32::from_rgb(70, 90, 20)).color(egui::Color32::WHITE);
                } else if has_bp {
                    rt = rt.color(egui::Color32::from_rgb(255, 110, 110));
                }
                if ui.add(egui::Label::new(rt).sense(egui::Sense::click())).clicked() {
                    bp_toggle = Some(a);
                }
            }
            if let Some(b) = bp_toggle {
                if let Some(p) = m.breakpoints.iter().position(|x| *x == b) {
                    m.breakpoints.remove(p);
                } else {
                    m.breakpoints.push(b);
                }
            }
            ui.label("click an instruction to toggle a breakpoint");
        });
    }
}

/// The LEDs (brightness 0..1 in `duty`) and OLEDs of the board, drawn.
fn board_strip(ui: &mut egui::Ui, b: &Board, duty: &[f32]) {
                ui.horizontal_wrapped(|ui| {
                    for (l, d) in b.leds.iter().zip(duty) {
                        ui.vertical(|ui| {
                            let (r, _) = ui.allocate_exact_size(egui::vec2(26.0, 26.0), egui::Sense::hover());
                            let v = (60.0 + 195.0 * d.clamp(0.0, 1.0)) as u8;
                            ui.painter().circle_filled(r.center(), 11.0, egui::Color32::from_rgb(v, (f32::from(v) * 0.15) as u8, (f32::from(v) * 0.1) as u8));
                            ui.label(format!("{} {}", l.name, pin_name(l.pin)));
                        });
                    }
                    for o in &b.oleds {
                        ui.vertical(|ui| {
                            let h = usize::from(o.height);
                            let (r, _) = ui.allocate_exact_size(egui::vec2(128.0 * 3.0, h as f32 * 3.0), egui::Sense::hover());
                            ui.painter().rect_filled(r, 0.0, egui::Color32::BLACK);
                            let on = egui::Color32::from_rgb(120, 200, 255);
                            for y in 0..h {
                                for x in 0..128 {
                                    if o.pixel(x, y) {
                                        let p = r.min + egui::vec2(x as f32 * 3.0, y as f32 * 3.0);
                                        ui.painter().rect_filled(egui::Rect::from_min_size(p, egui::vec2(3.0, 3.0)), 0.0, on);
                                    }
                                }
                            }
                            let st = if o.status.is_empty() { String::new() } else { format!(" - NOT WIRED: {}", o.status) };
                            ui.label(format!("OLED {} SCL {} SDA {}{st}", match o.bus { Bus::Gpio => "GPIO".to_string(), Bus::I2c(n) => format!("I2C{n}") }, pin_name(o.scl), pin_name(o.sda)));
                        });
                    }
                });
}

/// The BASIC source with the line the PC is on highlighted; a click toggles a breakpoint on that line.
#[allow(clippy::too_many_arguments)]
fn source_pane(ui: &mut egui::Ui, lines: &LineMap, dir: &std::path::Path, cache: &mut std::collections::HashMap<PathBuf, Vec<String>>, last: &mut Option<(PathBuf, u32)>, breakpoints: &mut Vec<u32>, callers: &[u32], pc: u32, follow: bool, home: Option<String>) {
    let mut here = lines.lookup(pc).map(|(f, l)| (f.clone(), l));
    // In a library routine: the nearest caller on the return stack that is in the user's own file.
    if let (Some(h), Some((f, _))) = (&home, &here) {
        let is_home = |p: &PathBuf| p.file_stem().is_some_and(|s| s.to_string_lossy().eq_ignore_ascii_case(h));
        if !is_home(f) && lines.source_files().into_iter().any(|p| is_home(p)) {
            if let Some(c) = callers.iter().find_map(|a| lines.lookup(*a).filter(|(p, _)| is_home(p)).map(|(p, l)| (p.clone(), l))) {
                here = Some(c);
            }
        }
    }
    if let Some(h) = &here {
        *last = Some(h.clone());
    }
    let on_line = here.is_some();
    let Some((file, cur)) = last.clone() else {
        ui.label("The PC is in generated start-up code, not on a BASIC line yet. Step or Run.");
        return;
    };
    if !cache.contains_key(&file) {
        let name = file.file_name().unwrap_or_default();
        let found = [file.clone(), dir.join(name), dir.join("..").join(name)].into_iter().find_map(|p| std::fs::read_to_string(p).ok());
        cache.insert(file.clone(), found.map_or_else(|| vec![format!("(source {} not found)", file.display())], |t| t.lines().map(str::to_string).collect()));
    }
    let src = &cache[&file];
    let bp_lines: Vec<u32> = breakpoints.iter().filter_map(|a| lines.lookup(*a).filter(|(f, _)| **f == file).map(|(_, l)| l)).collect();
    ui.horizontal(|ui| {
        ui.monospace(format!("{}:{cur}", file.file_name().unwrap_or_default().to_string_lossy()));
        if !on_line {
            ui.weak("(PC is in generated code; showing the last source line)");
        }
    });
    let mut toggle = None;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        for (i, t) in src.iter().enumerate() {
            let n = i as u32 + 1;
            let bp = bp_lines.contains(&n);
            let mut rt = egui::RichText::new(format!("{} {n:>4}  {t}", if bp { "●" } else { " " })).monospace();
            if n == cur {
                rt = rt.background_color(egui::Color32::from_rgb(70, 90, 20)).color(egui::Color32::WHITE);
            } else if bp {
                rt = rt.color(egui::Color32::from_rgb(255, 110, 110));
            }
            let r = ui.add(egui::Label::new(rt).sense(egui::Sense::click()));
            if n == cur && follow {
                r.scroll_to_me(Some(egui::Align::Center));
            }
            if r.clicked() {
                toggle = Some(n);
            }
        }
    });
    if let Some(n) = toggle {
        match lines.first_addr(&file, n) {
            Some(a) => {
                if let Some(p) = breakpoints.iter().position(|x| lines.lookup(*x).is_some_and(|(f, l)| *f == file && l == n)) {
                    breakpoints.remove(p);
                } else {
                    breakpoints.push(a);
                }
            }
            None => {} // a comment or blank line: no code there
        }
    }
}

/// The Board tab: LEDs and an OLED on chosen pins. Returns true when a part or pin changed.
fn board_ui(ui: &mut egui::Ui, board: &mut Board, pins: &[Pin]) -> bool {
            let mut changed = false;
            let mut del = None;
            let pin_box = |ui: &mut egui::Ui, id: String, p: &mut Pin| -> bool {
                let before = *p;
                egui::ComboBox::from_id_salt(id).width(64.0).selected_text(pin_name(*p)).show_ui(ui, |ui| {
                    for q in pins {
                        ui.selectable_value(p, *q, pin_name(*q));
                    }
                });
                *p != before
            };
            ui.heading("LEDs");
            for (i, l) in board.leds.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut l.name).desired_width(70.0));
                    changed |= pin_box(ui, format!("led{i}"), &mut l.pin);
                    changed |= ui.checkbox(&mut l.active_high, "active high").changed();
                    if ui.small_button("x").clicked() {
                        del = Some(i);
                    }
                });
            }
            if let Some(i) = del {
                board.leds.remove(i);
                changed = true;
            }
            if ui.button("Add LED").clicked() {
                let n = board.leds.len() + 1;
                let p = pins.first().copied().unwrap_or((b'A', 0));
                board.leds.push(Led::new(&format!("LED{n}"), p, true));
                changed = true;
            }
            ui.separator();
            ui.heading("OLED (SSD1306, I2C)");
            let mut remove = false;
            for (i, o) in board.oleds.iter_mut().enumerate() {
                egui::ComboBox::from_id_salt(format!("bus{i}")).selected_text(match o.bus { Bus::Gpio => "bit-banged GPIO".to_string(), Bus::I2c(n) => format!("hardware I2C{n}") }).show_ui(ui, |ui| {
                    for (b, t) in [(Bus::I2c(1), "hardware I2C1"), (Bus::I2c(2), "hardware I2C2"), (Bus::Gpio, "bit-banged GPIO")] {
                        if ui.selectable_value(&mut o.bus, b, t).changed() {
                            changed = true;
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("SCL");
                    changed |= pin_box(ui, format!("scl{i}"), &mut o.scl);
                    ui.label("SDA");
                    changed |= pin_box(ui, format!("sda{i}"), &mut o.sda);
                });
                ui.horizontal(|ui| {
                    ui.label("address");
                    let mut a = u32::from(o.address);
                    if ui.add(egui::DragValue::new(&mut a).range(0..=127).hexadecimal(2, false, true)).changed() {
                        o.address = a as u8;
                        changed = true;
                    }
                    for h in [64u8, 32] {
                        if ui.radio_value(&mut o.height, h, format!("{h} rows")).changed() {
                            changed = true;
                        }
                    }
                    if ui.small_button("remove").clicked() {
                        remove = true;
                    }
                });
                ui.horizontal(|ui| {
                    ui.checkbox(&mut o.external_vcc, "external VCC (no charge pump needed)");
                    if o.on && !o.powered() {
                        ui.colored_label(egui::Color32::from_rgb(255, 150, 80), "on, but dark: charge pump (8Dh 14h) not enabled");
                    }
                });
                if !o.status.is_empty() {
                    ui.colored_label(egui::Color32::from_rgb(255, 150, 80), format!("not answering: {}", o.status));
                }
            }
            if remove {
                board.oleds.clear();
                changed = true;
            }
            if board.oleds.is_empty() && ui.button("Add OLED").clicked() {
                let a = pins.iter().find(|p| **p == (b'C', 3)).copied().unwrap_or(pins[0]);
                let d = pins.iter().find(|p| **p == (b'C', 4)).copied().unwrap_or(pins[0]);
                board.oleds.push(Oled::new(Bus::I2c(1), a, d, 0x3C, 64));
                changed = true;
            }
            ui.label("The pins must be the ones the program uses. Hardware I2C also needs the program's PPS setup (SSPxCLKPPS/SSPxDATPPS and RxyPPS) to match.");
    changed
}

fn main() -> eframe::Result {
    let mut hex = None;
    let mut device = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        if a == "--version" || a == "-V" {
            println!("pic-sim {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        } else if a == "--device" {
            device = args.next();
        } else {
            hex = Some(a);
        }
    }
    let opts = eframe::NativeOptions { viewport: egui::ViewportBuilder::default().with_inner_size([1280.0, 800.0]).with_title(concat!("pic-sim ", env!("CARGO_PKG_VERSION"))), ..Default::default() };
    eframe::run_native("pic-sim", opts, Box::new(|_| Ok(Box::new(App::new(hex, device)))))
}


#[cfg(test)]
mod stopwatch_tests {
    use super::Stopwatch;

    #[test]
    fn counts_from_start_and_skips_the_stopped_interval() {
        let mut sw = Stopwatch::default();
        sw.start(100);
        assert_eq!(sw.elapsed(160), 60);
        sw.stop(160);
        assert_eq!(sw.elapsed(500), 60); // frozen while stopped
        sw.start(500);
        assert_eq!(sw.elapsed(540), 100); // 60 + 40; the 340 cycles stopped are left out
        sw.clear();
        assert_eq!(sw.elapsed(540), 0); // cleared
        assert!(!sw.counting);
    }
}

#[cfg(test)]
mod caller_frame_tests {
    use super::caller_frames;
    use picsim::debuginfo::{DebugInfo, Form, Frame, Func, Kind, Ty, Var};

    /// The routines of the calls as `DebugInfo::frames` lists them (no frame bases): `cur`, then each CALL address.
    fn calls(cur: Option<usize>, callers: &[u32]) -> Vec<Frame> {
        let d = info();
        std::iter::once(Frame { func: cur, base: None }).chain(callers.iter().map(|&c| Frame { func: d.func_at(c), base: None })).collect()
    }

    fn sections(cur: Option<usize>, callers: &[u32]) -> Vec<usize> {
        let fr = calls(cur, callers);
        caller_frames(&info(), &fr).into_iter().map(|k| fr[k].func.unwrap()).collect()
    }

    fn var(name: &str, addr: u32, scope: Option<usize>) -> Var {
        let layout = Ty { bytes: 1, elem: 1, kind: Kind::Unsigned, array: false, name: "unsigned char".into(), form: Form::Scalar };
        Var { name: name.into(), addr, bytes: 1, kind: Kind::Unsigned, elem: 1, array: false, ty: "unsigned char".into(), scope, param: false, rom: false, layout, frame: None, unit: 0, file_static: false, block: None }
    }

    /// main 0x100..0x200 and mid 0x200..0x300 and leaf 0x300..0x400 have variables; empty 0x400..0x500 has none.
    fn info() -> DebugInfo {
        let f = |n: &str, low, high| Func { name: n.into(), low, high, frame_reg: None, unit: 0 };
        DebugInfo {
            funcs: vec![f("main", 0x100, 0x200), f("mid", 0x200, 0x300), f("leaf", 0x300, 0x400), f("empty", 0x400, 0x500)],
            vars: vec![var("g", 0x20, None), var("m", 0x30, Some(0)), var("x", 0x31, Some(1)), var("y", 0x32, Some(2))],
            ..DebugInfo::default()
        }
    }

    #[test]
    fn callers_come_innermost_first_without_the_current_routine() {
        // In leaf, called from mid, called from main.
        assert_eq!(sections(Some(2), &[0x250, 0x150]), vec![1, 0]);
    }

    #[test]
    fn a_recursive_routine_and_the_current_one_appear_once_or_not_at_all() {
        // In mid, called from mid (recursion), called from main: mid is current, so only main is a caller.
        assert_eq!(sections(Some(1), &[0x250, 0x250, 0x150]), vec![0]);
        // In leaf, mid recursing twice: mid once.
        assert_eq!(sections(Some(2), &[0x250, 0x250, 0x150]), vec![1, 0]);
    }

    #[test]
    fn routines_without_variables_and_unknown_addresses_are_skipped() {
        assert_eq!(sections(Some(0), &[0x450, 0x900, 0x250]), vec![1]);
        assert!(sections(None, &[]).is_empty());
    }

    #[test]
    fn a_routine_with_stack_locals_gets_a_section_per_call_with_its_base() {
        let mut d = info();
        d.vars[2].frame = Some(-1); // mid's x is on the software stack
        let fr = |func, base| Frame { func: Some(func), base };
        // In mid at base 0x50, mid called at base 0x48, then main.
        let live = [fr(1, Some(0x50)), fr(1, Some(0x48)), fr(1, None), fr(0, Some(0x40)), fr(0, None)];
        assert_eq!(caller_frames(&d, &live), vec![1, 2, 3]);
    }

    #[test]
    fn a_frame_is_compared_with_the_snapshot_only_when_it_is_the_same_call() {
        use super::same_call;
        let fr = |func, base| Frame { func: Some(func), base: Some(base) };
        let then = [fr(1, 0x50), fr(0, 0x40)];
        // One call deeper since: the old frames, counted from the bottom, are still the same calls; the new one is not.
        let now = [fr(2, 0x58), fr(1, 0x50), fr(0, 0x40)];
        assert!(!same_call(&then, &now, 0));
        assert!(same_call(&then, &now, 1) && same_call(&then, &now, 2));
        // Returned and called again at another base: not the same call.
        assert!(!same_call(&then, &[fr(1, 0x52), fr(0, 0x40)], 0));
        assert!(!same_call(&then, &now, 3));
    }
}

#[cfg(test)]
mod watch_tests {
    use super::{App, PathBuf, Stop, list_devices, watch_addr};
    use picsim::debuginfo::{DebugInfo, Form, Func, Kind, Ty, Var};
    use std::collections::BTreeMap;

    fn var(name: &str, addr: u32, unit: usize, file_static: bool) -> Var {
        let layout = Ty { bytes: 1, elem: 1, kind: Kind::Unsigned, array: false, name: "unsigned char".into(), form: Form::Scalar };
        Var { name: name.into(), addr, bytes: 1, kind: Kind::Unsigned, elem: 1, array: false, ty: "unsigned char".into(), scope: None, param: false, rom: false, layout, frame: None, unit, file_static, block: None }
    }

    /// Two files, a.c (main 0x100..0x200) and b.c (bump 0x200..0x300), each with its own `static count`; `shared` is b.c's.
    fn info() -> DebugInfo {
        let f = |n: &str, low, high, unit| Func { name: n.into(), low, high, frame_reg: None, unit };
        DebugInfo {
            units: vec!["/p/a.c".into(), "/p/b.c".into()],
            funcs: vec![f("main", 0x100, 0x200, 0), f("bump", 0x200, 0x300, 1)],
            vars: vec![var("count", 0x21, 1, true), var("shared", 0x22, 1, false), var("count", 0x20, 0, true)],
            ..DebugInfo::default()
        }
    }

    #[test]
    fn a_static_two_files_define_is_the_current_files() {
        let dev = devdesc::Device::load(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../devices/18F27Q10.toml")).unwrap();
        let d = info();
        // The symbol table keeps one `count` (the first the ELF gave); Watch follows the routine the PC is in instead.
        let syms: BTreeMap<String, u32> = [("count".to_string(), 0x21), ("shared".to_string(), 0x22), ("T_R1".to_string(), 0x40)].into();
        let file = |f: &str| Some(f.to_string());
        assert_eq!(watch_addr(&d, &syms, &dev, "count", 0x150), Some((0x20, false, file("a.c"))), "in main (a.c)");
        assert_eq!(watch_addr(&d, &syms, &dev, "count", 0x250), Some((0x21, false, file("b.c"))), "in bump (b.c)");
        // From start-up code (no routine) the first copy, still named with its file; @file picks one wherever the PC is.
        assert_eq!(watch_addr(&d, &syms, &dev, "count", 0x10), Some((0x21, false, file("b.c"))));
        assert_eq!(watch_addr(&d, &syms, &dev, "count@b.c", 0x150), Some((0x21, false, None)));
        assert_eq!(watch_addr(&d, &syms, &dev, "count@a.c", 0x250), Some((0x20, false, None)));
        assert_eq!(watch_addr(&d, &syms, &dev, "count@c.c", 0x250), None);
        assert_eq!(watch_addr(&d, &syms, &dev, "shared", 0x150), Some((0x22, false, None)));
        assert_eq!(watch_addr(&d, &syms, &dev, "shared@b.c", 0x150), Some((0x22, false, None)));
        // Other names as before: a listing symbol, an SFR, nothing.
        assert_eq!(watch_addr(&d, &syms, &dev, "T_R1", 0x150), Some((0x40, false, None)));
        assert_eq!(watch_addr(&d, &syms, &dev, "TMR0L", 0x150), dev.find_sfr("TMR0L").map(|s| (s.addr, false, None)));
        assert_eq!(watch_addr(&d, &syms, &dev, "nothing", 0x150), None);
    }

    fn repo(p: &str) -> String {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(p).display().to_string()
    }

    #[test]
    fn the_device_box_lists_the_lf_parts() {
        let v = list_devices(&PathBuf::from(repo("devices")));
        for d in ["18F27Q10", "18LF46K22", "16F18346", "16LF18346", "16LF15313", "DSPIC33CK64MC105"] {
            assert!(v.iter().any(|x| x == d), "{d} is not listed");
        }
        assert!(!v.iter().any(|x| x.ends_with(".expect")));
    }

    #[test]
    fn a_failed_load_keeps_the_loaded_program() {
        let cases = [
            ("tests/sim/blink_q10.hex", "18F27Q10"),
            ("crates/picsim/tests/data/p16lines.hex", "16F17146"),
            ("tests/dspic/isr_timer1.hex", "DSPIC33CK64MC105"),
        ];
        // the failing load is for a part of each family, whatever is loaded
        for (hex, dev) in cases {
            for (other_hex, other) in cases {
                let mut a = App::new(Some(repo(hex)), Some(dev.into()));
                assert!(a.loaded.is_some(), "{}", a.msg);
                let loaded = a.loaded.clone();
                a.advance(1000);
                a.running = true;
                a.last_stop = Some(Stop::Breakpoint(0));
                let (cycles, labels) = (a.cycles(), a.labels.clone());
                assert!(cycles >= 1000);
                a.device = other.into();
                a.hex_path = repo(other_hex);
                a.stim_path = "/no/such/stimulus.toml".into();
                a.load();
                assert!(a.msg.contains("/no/such/stimulus.toml") && a.msg.contains("still loaded"), "{}", a.msg);
                assert_eq!((a.cycles(), &a.labels, &a.loaded), (cycles, &labels, &loaded), "the program and its state stay");
                assert_eq!(a.device, other, "the box keeps the part asked for, for another try");
                assert!(a.last_stop.is_none(), "the status line gives the load's error alone");
                assert_eq!([a.m.is_some(), a.m16.is_some(), a.mds.is_some()].iter().filter(|x| **x).count(), 1);
                assert!(!a.running && a.job.is_none(), "paused");
                // the mistake corrected, Load puts the new program on the part asked for
                a.stim_path.clear();
                a.load();
                assert!(a.msg.starts_with("loaded "), "{}", a.msg);
                assert_eq!(a.loaded.as_ref().map(|l| l.0.as_str()), Some(other));
                assert_eq!(a.cycles(), 0, "a good load starts afresh");
            }
        }
    }

    #[test]
    fn a_first_load_that_fails_leaves_nothing_loaded() {
        let a = App::new(Some("/no/such/prog.hex".into()), Some("18F27Q10".into()));
        assert!(a.loaded.is_none() && a.m.is_none());
        assert!(a.msg.contains("/no/such/prog.hex"), "{}", a.msg);
    }
}
