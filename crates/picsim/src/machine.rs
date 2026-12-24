//! A part loaded with a program: core, memory, symbols, and the run loop.

use crate::debuginfo::DebugInfo;
use crate::hex::Image;
use crate::pic18::Pic18;
use devdesc::Device;
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    /// The PC reached the halt address.
    Halt,
    /// The cycle budget ran out.
    Cycles,
    /// Strict mode encountered an SFR without a peripheral model.
    Unmodelled,
    /// SLEEP with nothing that can wake the part.
    Sleep,
    /// A breakpoint address was reached.
    Breakpoint(u32),
    /// A watched data byte changed during the last instruction.
    Watchpoint(crate::debugger::DataChange),
    /// A conditional breakpoint (index in `Debugger::conditions`) was satisfied; `value` is what it read.
    Condition { index: usize, value: u32 },
}

/// State of a source-line step that runs over several calls of `Machine::line_step`.
#[derive(Clone, Debug)]
pub struct LineStep {
    pub(crate) over: bool,
    pub(crate) out: bool,
    pub(crate) here: Option<(std::path::PathBuf, u32)>,
    pub(crate) d0: u8,
}

pub struct Machine {
    pub cpu: Pic18,
    pub dev: Device,
    pub syms: BTreeMap<String, u32>,
    pub breakpoints: Vec<u32>,
    pub debugger: crate::debugger::Debugger,
    /// Routines, typed variables and source lines from the ELF (`basil -g`); empty without one.
    pub debug: DebugInfo,
    image: Image,
    /// Stimulus file text, applied again after every reset (the peripherals are rebuilt then).
    stimulus: Option<String>,
    /// `run` stops at its `until` address even when the PC gets there by a CALL: the address is the entry of a routine
    /// (`basil-sim --until ROUTINE`), not basil's `__halt`, which may be the first address of a routine that follows the program.
    pub until_routine: bool,
    /// Stop after an instruction touches an SFR without a model.
    pub strict: bool,
    /// Notes about the files loaded (a hex or ELF for another part, C2), given to the core again after every reset.
    load_notes: Vec<String>,
}

impl Machine {
    pub fn new(dev: Device) -> Result<Machine, String> {
        if dev.device.family != "pic18" {
            return Err(format!("{}: family {} is not simulated yet", dev.device.name, dev.device.family));
        }
        let cpu = Pic18::new(&dev)?;
        Ok(Machine { cpu, dev, syms: BTreeMap::new(), breakpoints: Vec::new(), debugger: crate::debugger::Debugger::default(), debug: DebugInfo::default(), image: Image::default(), stimulus: None, until_routine: false, strict: false, load_notes: Vec::new() })
    }

    pub fn load_hex(&mut self, text: &str) -> Result<(), String> {
        let img = Image::parse(text).map_err(|e| e.to_string())?;
        self.cpu.load(&img);
        self.note_load(crate::hex::stray_note(&self.dev, &img));
        self.note_load(crate::hex::empty_note(&self.dev, &img));
        self.image = img;
        Ok(())
    }

    /// Drive the part as a stimulus file says (see `stimulus.rs`).
    pub fn load_stimulus(&mut self, text: &str) -> Result<(), String> {
        let st = crate::stimulus::Stimulus::parse(text)?;
        let mclr = st.mclr.clone();
        st.apply(&self.dev, &self.cpu.m, &mut self.cpu.p)?;
        self.cpu.set_mclr_events(mclr);
        self.stimulus = Some(text.to_string());
        self.cpu.stim = self.stimulus.clone();
        Ok(())
    }

    /// Power-on reset: the core and memory return to their reset state and the program is loaded again.
    pub fn reset(&mut self) {
        if let Ok(mut c) = Pic18::new(&self.dev) {
            c.load(&self.image);
            // It applied once on this device, so it should apply again; if it does not, say so rather than run without it.
            let mut bad = None;
            if let Some(t) = &self.stimulus {
                match crate::stimulus::Stimulus::parse(t) {
                    Ok(st) => {
                        c.set_mclr_events(st.mclr.clone());
                        bad = st.apply(&self.dev, &c.m, &mut c.p).err();
                    }
                    Err(e) => bad = Some(e),
                }
            }
            c.p.set_board(self.cpu.p.board.fresh());
            c.stim = self.stimulus.clone();
            self.cpu = c;
            self.cpu.notes.extend(self.load_notes.iter().cloned());
            if let Some(e) = bad {
                self.cpu.notes.insert(format!("the stimulus no longer applies after the reset: {e}"));
            }
            self.watch_entries();
            self.debugger.reset();
        }
    }

    /// Reads the debug information from an ELF file.
    pub fn load_elf(&mut self, path: &std::path::Path) -> Result<(), String> {
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        self.load_debug(DebugInfo::from_elf(&bytes).map_err(|e| format!("{}: {e}", path.display()))?);
        self.note_load(crate::hex::elf_part_note(&self.dev, &bytes));
        Ok(())
    }

    /// Reads the debug information from the COFF file (`prog.cof`) of a PIC BASIC compiler that writes one, with the source it names.
    pub fn load_cof(&mut self, path: &std::path::Path) -> Result<(), String> {
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let dir = path.parent().unwrap_or(std::path::Path::new("."));
        self.load_debug(DebugInfo::from_cof(&bytes, false, dir).map_err(|e| format!("{}: {e}", path.display()))?);
        Ok(())
    }

    /// Where the program ends: `__halt`, when the code there jumps to itself. When the program's body never ends the compiler
    /// writes no such jump, and the label lies on the first instruction of the next routine.
    pub fn halt(&self) -> Option<u32> {
        let at = self.syms.get("__halt").copied()?;
        let (w, next) = (self.cpu.fetch(at), self.cpu.fetch(at.wrapping_add(2)));
        let goto = w & 0xFF00 == 0xEF00 && next >> 12 == 0xF && (u32::from(next & 0xFFF) << 8 | u32::from(w & 0xFF)) << 1 == at;
        ((w == 0xD7FF || goto) && !self.debug.routine_after_main(at)).then_some(at)
    }

    /// Takes the debug information of an ELF: routines (and `__halt`) and global variables become symbols too,
    /// without replacing any that the assembly listing already gave.
    pub fn load_debug(&mut self, mut d: DebugInfo) {
        let reg = |n: &str| self.dev.find_sfr(n).map(|s| s.addr);
        d.fsr1l = reg("FSR1L");
        if let (Some(fsr1h), Some(postinc1), Some(postdec1)) = (reg("FSR1H"), reg("POSTINC1"), reg("POSTDEC1")) {
            d.stack_regs = Some(crate::debuginfo::StackRegs { fsr1h, postinc1, postdec1 });
        }
        for f in &d.funcs {
            self.syms.entry(f.name.clone()).or_insert(f.low);
        }
        for v in d.vars.iter().filter(|v| v.scope.is_none() && !v.rom) {
            self.syms.entry(v.name.clone()).or_insert(v.addr);
        }
        self.debug = d;
        self.watch_entries();
    }

    /// Symbols from the assembly listing basil writes next to the hex: `;SYM name 0xADDR` for code labels and
    /// `name equ 0xADDR` for variables.
    /// Record a note about a loaded file, in the core's notes now and again after every reset.
    fn note_load(&mut self, n: Option<String>) {
        if let Some(n) = n {
            self.cpu.notes.insert(n.clone());
            self.load_notes.push(n);
        }
    }

    pub fn load_symbols_from_asm(&mut self, asm: &str) {
        self.syms.extend(parse_asm_symbols(asm));
    }

    /// Where each routine with a pending return is, innermost first: the CALL instruction before a return address, or for
    /// an interrupt (`Pic18::entry_irq`) the instruction it will resume at.
    pub fn call_sites(&self) -> Vec<u32> {
        (1..=self.levels()).rev().map(|i| if self.cpu.entry_irq[i] { self.cpu.stack[i] } else { self.cpu.stack[i].saturating_sub(2) }).collect()
    }

    /// Return-stack levels in use (STKPTR without its flag bits), within the stack the model keeps.
    fn levels(&self) -> usize {
        (self.cpu.stack_level() as usize).min(self.cpu.stack.len() - 1)
    }

    /// The live calls with their frame bases (`DebugInfo::frames`), innermost first: FSR1 at each call or entry from `Pic18::entry_sp`.
    pub fn frames(&self) -> Vec<crate::debuginfo::Frame> {
        let entries: Vec<Option<u32>> = (0..=self.levels()).rev().map(|l| self.cpu.entry_sp.get(l).copied().flatten()).collect();
        self.debug.frames(self.cpu.pc, &self.call_sites(), &entries, &self.cpu.prog)
    }

    /// Has the core note FSR1 when `main` or a routine with a stack frame is entered (`Pic18::entry_watch`); after loading
    /// debug information and a Reset.
    fn watch_entries(&mut self) {
        self.cpu.entry_watch = self.debug.entry_points();
        self.cpu.note_entry(); // the PC may already be at one
    }

    /// Hardware stack depth (STKPTR without its flag bits, `Pic18::stack_level`).
    pub fn stack_depth(&self) -> u8 {
        self.cpu.stack_level() as u8
    }

    /// Starts a source-line step (see `line_step`).
    pub fn begin_line_step(&self, over: bool, out: bool) -> LineStep {
        LineStep { over, out, here: self.debug.lines.lookup(self.cpu.pc).map(|(f, l)| (f.clone(), l)), d0: self.stack_depth() }
    }

    /// Runs a source-line step for at most `budget` instructions. `None`: not finished, call again. `Some(None)`: stopped on
    /// a new line (or, for `out`, after the routine returned). `Some(Some(stop))`: a breakpoint or `__halt` came first, or
    /// SLEEP with nothing to wake the part (`Stop::Sleep`).
    /// `over` runs calls and interrupts to completion; `out` runs until the current routine returns.
    pub fn line_step(&mut self, s: &LineStep, budget: u32) -> Option<Option<Stop>> {
        self.line_step_if(s, budget, &mut |_, _| true)
    }

    /// As `line_step`, but a breakpoint, watchpoint or condition ends the step only when `stops` says so. One that does not is
    /// passed as if it were not there: the step still ends on the new line it may be on.
    pub fn line_step_if(&mut self, s: &LineStep, budget: u32, stops: &mut dyn FnMut(&Self, &Stop) -> bool) -> Option<Option<Stop>> {
        if self.strict && !self.cpu.m.unmodelled.is_empty() {
            return Some(Some(Stop::Unmodelled));
        }
        let halt = self.halt();
        for _ in 0..budget {
            let before = self.stack_depth();
            let (was_asleep, from) = (self.cpu.asleep(), self.cpu.pc);
            if let Some(stop) = self.step()
                && stops(self, &stop)
            {
                return Some(Some(stop));
            }
            if self.strict && !self.cpu.m.unmodelled.is_empty() {
                return Some(Some(Stop::Unmodelled));
            }
            if self.cpu.sleep_dead() {
                return Some(Some(Stop::Sleep)); // nothing can wake the part: the step would never finish
            }
            let pc = self.cpu.pc;
            // arriving there by a CALL is a call, not the end of the program
            if Some(pc) == halt && self.stack_depth() <= before {
                return Some(Some(Stop::Halt));
            }
            if was_asleep && self.cpu.asleep() {
                continue;
            }
            // the step that only wakes the part does not arrive anywhere: this address was looked at when it went to sleep
            let arrived = !was_asleep || pc != from;
            if arrived && self.breakpoints.contains(&pc) && stops(self, &Stop::Breakpoint(pc)) {
                return Some(Some(Stop::Breakpoint(pc)));
            }
            if arrived
                && let Some((index, value)) = self.debugger.cond_hit_at(pc, |a| self.cpu.peek(a))
                && stops(self, &Stop::Condition { index, value })
            {
                return Some(Some(Stop::Condition { index, value }));
            }
            let d = self.stack_depth();
            if s.out {
                if d < s.d0 {
                    return Some(None);
                }
                continue;
            }
            if s.over && d > s.d0 {
                continue;
            }
            if let Some((f, l)) = self.debug.lines.lookup(pc)
                && s.here.as_ref().is_none_or(|(hf, hl)| hf != f || *hl != l)
            {
                return Some(None);
            }
        }
        None
    }

    /// A source-line step in one go, giving up after `limit` instructions (`Stop::Cycles`).
    pub fn step_line(&mut self, over: bool, out: bool, limit: u32) -> Option<Stop> {
        let s = self.begin_line_step(over, out);
        self.line_step(&s, limit).unwrap_or(Some(Stop::Cycles))
    }

    /// Run until `until` (a program address), a breakpoint, SLEEP, or `max_cycles` more cycles.
    pub fn run(&mut self, until: Option<u32>, max_cycles: u64) -> Stop {
        if self.strict && !self.cpu.m.unmodelled.is_empty() {
            return Stop::Unmodelled;
        }
        self.cpu.lazy = true;
        let limit = self.cpu.cycles.saturating_add(max_cycles);
        self.cpu.sleep_horizon = limit;
        let stop = self.run_lazy(until, limit);
        self.cpu.sleep_horizon = u64::MAX;
        self.cpu.settle();
        stop
    }

    fn run_lazy(&mut self, until: Option<u32>, limit: u64) -> Stop {
        let mut first = true;
        let mut waiting = false; // halted over the whole last step
        let mut depth = self.stack_depth();
        while self.cpu.cycles < limit {
            let pc = self.cpu.pc;
            // `__halt` is the address after the program body, where a routine may start: reaching it by a CALL
            // (the stack grew) is a call, not the end of the program.
            let d = self.stack_depth();
            let called = d > depth;
            depth = d;
            if Some(pc) == until && (!called || self.until_routine) {
                return Stop::Halt;
            }
            if !first && !waiting && self.breakpoints.contains(&pc) {
                return Stop::Breakpoint(pc);
            }
            if !first && !waiting && let Some((index, value)) = self.debugger.cond_hit_at(pc, |a| self.cpu.peek(a)) {
                return Stop::Condition { index, value };
            }
            first = false;
            let was_asleep = self.cpu.asleep();
            if let Some(stop) = self.step() {
                return stop;
            }
            if self.strict && !self.cpu.m.unmodelled.is_empty() {
                return Stop::Unmodelled;
            }
            waiting = was_asleep && self.cpu.asleep();
            if self.cpu.sleep_dead() {
                return Stop::Sleep;
            }
        }
        Stop::Cycles
    }

    /// Execute one instruction, observing data changes and recording waveforms when enabled.
    pub fn step(&mut self) -> Option<Stop> {
        if !self.debugger.active() {
            self.cpu.step();
            return None;
        }
        self.cpu.settle();
        let before = self.debugger.snapshot(|a| self.cpu.peek(a));
        let cond_before = self.debugger.cond_state(|a| self.cpu.peek(a));
        self.debugger.sample(self.cpu.p.board.time_ns(self.cpu.cycles) as u64, |a| self.cpu.peek(a));
        self.cpu.step();
        self.cpu.settle();
        self.debugger.sample(self.cpu.p.board.time_ns(self.cpu.cycles) as u64, |a| self.cpu.peek(a));
        if let Some(c) = self.debugger.changed(&before, |a| self.cpu.peek(a)) {
            return Some(Stop::Watchpoint(c));
        }
        self.debugger.cond_hit_data(&cond_before, |a| self.cpu.peek(a)).map(|(index, value)| Stop::Condition { index, value })
    }

    /// Bytes of a variable (little endian) as the CPU would read them, without side effects.
    pub fn peek(&self, addr: u32, len: usize) -> Vec<u8> {
        (0..len).map(|i| self.cpu.peek(addr + i as u32)).collect()
    }
}

/// The symbols of an assembly listing basil writes: `;SYM name 0xADDR` for code labels and `name equ 0xADDR` for variables.
pub fn parse_asm_symbols(asm: &str) -> Vec<(String, u32)> {
    let hex = |a: &str| a.strip_prefix("0x").and_then(|h| u32::from_str_radix(h, 16).ok());
    let mut out = Vec::new();
    for l in asm.lines() {
        if let Some(r) = l.strip_prefix(";SYM ") {
            let mut it = r.split_whitespace();
            if let (Some(n), Some(a)) = (it.next(), it.next())
                && let Some(v) = hex(a)
            {
                out.push((n.to_string(), v));
            }
        } else {
            let mut it = l.split_whitespace();
            if let (Some(n), Some("equ"), Some(a)) = (it.next(), it.next(), it.next())
                && let Some(v) = hex(a)
            {
                out.push((n.to_string(), v));
            }
        }
    }
    out
}
