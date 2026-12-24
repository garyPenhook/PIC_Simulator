//! The front-end object for the PIC16 enhanced mid-range core, the counterpart of `Machine` (which is PIC18 only).
//! Symbols are word addresses for code and data addresses for variables, as `;SYM` and `equ` give them.

use crate::debuginfo::DebugInfo;
use crate::hex::Image;
use crate::machine::{parse_asm_symbols, LineStep, Stop};
use crate::pic16::Pic16;
use devdesc::Device;
use std::collections::BTreeMap;

pub struct Machine16 {
    pub cpu: Pic16,
    pub dev: Device,
    pub syms: BTreeMap<String, u32>,
    pub breakpoints: Vec<u32>,
    pub debugger: crate::debugger::Debugger,
    /// Routines, typed variables and source lines from the ELF (`basil -g`); empty without one. Program addresses in it are
    /// word addresses, as the PIC16 PC and the `;SYM` labels are.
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

impl Machine16 {
    pub fn new(dev: Device) -> Result<Machine16, String> {
        let cpu = Pic16::new(&dev)?;
        Ok(Machine16 { cpu, dev, syms: BTreeMap::new(), breakpoints: Vec::new(), debugger: crate::debugger::Debugger::default(), debug: DebugInfo::default(), image: Image::default(), stimulus: None, until_routine: false, strict: false, load_notes: Vec::new() })
    }

    pub fn load_hex(&mut self, text: &str) -> Result<(), String> {
        let img = Image::parse(text).map_err(|e| e.to_string())?;
        self.cpu.load(&img);
        self.note_load(crate::hex::stray_note(&self.dev, &img));
        self.image.bytes.extend(img.bytes); // reset() reloads everything loaded so far, as the running machine has it
        // Across every hex loaded so far: a second file may hold only the configuration words.
        let empty = crate::hex::empty_note(&self.dev, &self.image);
        self.load_notes.retain(|n| Some(n) != empty.as_ref());
        match empty {
            Some(n) => self.note_load(Some(n)),
            None => {
                self.cpu.notes.retain(|n| !n.starts_with("the hex file has no program bytes"));
            }
        }
        Ok(())
    }

    /// Drive the part as a stimulus file says (see `stimulus.rs`); on a PIC16 part `[[uart]]`, `[[adc]]` and `[[pin]]`/`[[port]]` are modelled.
    pub fn load_stimulus(&mut self, text: &str) -> Result<(), String> {
        let st = crate::stimulus::Stimulus::parse(text)?;
        st.apply16(&self.dev, &mut self.cpu)?;
        self.stimulus = Some(text.to_string());
        Ok(())
    }

    /// Power-on reset: the core and memory return to their reset state and the program is loaded again.
    pub fn reset(&mut self) -> Result<(), String> {
        let mut c = Pic16::new(&self.dev)?;
        c.load(&self.image);
        if let Some(t) = &self.stimulus {
            crate::stimulus::Stimulus::parse(t)?.apply16(&self.dev, &mut c)?; // it applied once on this device, so it applies again
        }
        c.set_board(self.cpu.board.fresh()); // the parts stay wired, back at power-on
        self.cpu = c;
        self.cpu.notes.extend(self.load_notes.iter().cloned());
        self.watch_entries();
        self.debugger.reset();
        Ok(())
    }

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
        self.load_debug(DebugInfo::from_cof(&bytes, true, dir).map_err(|e| format!("{}: {e}", path.display()))?);
        Ok(())
    }

    /// Where the program ends: `__halt`, when the code there jumps to itself. When the program's body never ends the compiler
    /// writes no such jump, and the label lies on the first instruction of the next routine.
    pub fn halt(&self) -> Option<u32> {
        let at = self.syms.get("__halt").copied()?;
        let w = self.cpu.fetch(at);
        ((w == 0x33FF || w == 0x2800 | (at & 0x7FF) as u16) && !self.debug.routine_after_main(at)).then_some(at)
    }

    /// Takes the debug information of an ELF: routines (and `__halt`) and global variables become symbols too,
    /// without replacing any that the assembly listing already gave.
    pub fn load_debug(&mut self, mut d: DebugInfo) {
        d.set_word_addressed();
        d.linear_end = Some(self.cpu.linear_end());
        d.fsr1l = self.dev.find_sfr("FSR1L").map(|s| s.addr);
        for f in &d.funcs {
            self.syms.entry(f.name.clone()).or_insert(f.low);
        }
        for v in d.vars.iter().filter(|v| v.scope.is_none() && !v.rom) {
            self.syms.entry(v.name.clone()).or_insert(v.addr);
        }
        self.debug = d;
        self.watch_entries();
    }

    /// Where each routine with a pending return is, innermost first: the CALL (the word before a return address), or for an
    /// interrupt (`Pic16::entry_irq`) the instruction it will resume at.
    pub fn call_sites(&self) -> Vec<u32> {
        (0..self.levels()).rev().map(|i| if self.cpu.entry_irq[i + 1] { self.cpu.stack_entry(i) } else { self.cpu.stack_entry(i).saturating_sub(1) }).collect()
    }

    /// Return-stack levels in use, within the 16 the part has.
    fn levels(&self) -> usize {
        (self.cpu.depth() as usize).min(16)
    }

    /// The live calls with their frame bases (`DebugInfo::frames`), innermost first: FSR1 at each call or entry from `Pic16::entry_sp`.
    pub fn frames(&self) -> Vec<crate::debuginfo::Frame> {
        // Past 16 levels (an overflow with STVREN = 0) the 17th push overwrote level 1, so no level noted by a push can be
        // trusted; level 0 (main, noted on entry) still can.
        let full = self.cpu.depth() > 16;
        let entries: Vec<Option<u32>> = (0..=self.levels()).rev().map(|l| self.cpu.entry_sp[l].filter(|_| l == 0 || !full)).collect();
        self.debug.frames(self.cpu.pc, &self.call_sites(), &entries, &self.cpu.prog)
    }

    /// Has the core note FSR1 when `main` or a routine with a stack frame is entered (`Pic16::entry_watch`); after loading
    /// debug information and a Reset.
    fn watch_entries(&mut self) {
        self.cpu.entry_watch = self.debug.entry_points();
        self.cpu.note_entry(); // the PC may already be at one
    }

    /// Starts a source-line step (see `line_step`).
    pub fn begin_line_step(&self, over: bool, out: bool) -> LineStep {
        LineStep { over, out, here: self.debug.lines.lookup(self.cpu.pc).map(|(f, l)| (f.clone(), l)), d0: self.cpu.depth() as u8 }
    }

    /// Runs a source-line step for at most `budget` instructions, as `Machine::line_step` does: `None` not finished, `Some(None)`
    /// on a new line (or, for `out`, after the routine returned), `Some(Some(stop))` a breakpoint or `__halt` came first. An
    /// interrupt entry pushes the return stack like a call, so `over` runs the handler to completion too.
    pub fn line_step(&mut self, s: &LineStep, budget: u32) -> Option<Option<Stop>> {
        self.line_step_if(s, budget, &mut |_, _| true)
    }

    /// As `line_step`, but a breakpoint, watchpoint or condition ends the step only when `stops` says so. One that does not is
    /// passed as if it were not there: the step still ends on the new line it may be on.
    pub fn line_step_if(&mut self, s: &LineStep, budget: u32, stops: &mut dyn FnMut(&Self, &Stop) -> bool) -> Option<Option<Stop>> {
        if self.strict && !self.cpu.unmodelled.is_empty() {
            return Some(Some(Stop::Unmodelled));
        }
        let halt = self.halt();
        for _ in 0..budget {
            let before = self.cpu.depth();
            let (was_asleep, from) = (self.cpu.asleep(), self.cpu.pc);
            if let Some(stop) = self.step()
                && stops(self, &stop)
            {
                return Some(Some(stop));
            }
            if self.strict && !self.cpu.unmodelled.is_empty() {
                return Some(Some(Stop::Unmodelled));
            }
            if self.cpu.sleep_dead() {
                return Some(Some(Stop::Sleep)); // nothing can wake the part: the step would never finish
            }
            let pc = self.cpu.pc;
            // arriving there by a CALL is a call, not the end of the program
            if Some(pc) == halt && self.cpu.depth() <= before {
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
            let d = self.cpu.depth();
            if s.out {
                if d < u32::from(s.d0) {
                    return Some(None);
                }
                continue;
            }
            if s.over && d > u32::from(s.d0) {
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

    /// Run until `until` (a word address), a breakpoint, SLEEP with nothing to wake it, or `max_cycles` more cycles.
    /// Reaching `until` by a CALL (the stack grew) is a call into the routine that starts there, not the end.
    pub fn run(&mut self, until: Option<u32>, max_cycles: u64) -> Stop {
        if self.strict && !self.cpu.unmodelled.is_empty() {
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
        let mut depth = self.cpu.depth();
        while self.cpu.cycles < limit {
            let pc = self.cpu.pc;
            let d = self.cpu.depth();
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
            if self.strict && !self.cpu.unmodelled.is_empty() {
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
        self.debugger.sample(self.cpu.board.time_ns(self.cpu.cycles) as u64, |a| self.cpu.peek(a));
        self.cpu.step();
        self.cpu.settle();
        self.debugger.sample(self.cpu.board.time_ns(self.cpu.cycles) as u64, |a| self.cpu.peek(a));
        if let Some(c) = self.debugger.changed(&before, |a| self.cpu.peek(a)) {
            return Some(Stop::Watchpoint(c));
        }
        self.debugger.cond_hit_data(&cond_before, |a| self.cpu.peek(a)).map(|(index, value)| Stop::Condition { index, value })
    }

    /// Bytes of a variable (little endian) as the CPU would read them, without side effects. An address in the part's linear
    /// data region (2000h up, where XC8 puts what does not fit a bank) is translated byte by byte, as an FSR would be.
    pub fn peek(&self, addr: u32, len: usize) -> Vec<u8> {
        let linear = 0x2000..self.cpu.linear_end();
        (0..len as u32)
            .map(|i| addr.saturating_add(i))
            .map(|a| self.cpu.peek(if linear.contains(&a) { crate::pic16::linear_to_data(a - 0x2000) as u32 } else { a }))
            .collect()
    }
}
