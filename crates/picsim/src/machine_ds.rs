//! The front-end object for the dsPIC33 core, the counterpart of `Machine` (PIC18) and `Machine16` (PIC16).
//! Symbols and breakpoints are program addresses as the PC shows them (two per instruction) and data addresses.

use crate::debuginfo::DebugInfo;
use crate::dspic::Dspic;
use crate::hex::Image;
use crate::machine::{LineStep, Stop};
use devdesc::Device;
use std::collections::BTreeMap;

pub struct MachineDs {
    pub cpu: Dspic,
    pub dev: Device,
    pub syms: BTreeMap<String, u32>,
    pub breakpoints: Vec<u32>,
    pub debugger: crate::debugger::Debugger,
    /// Routines, typed variables and source lines from the ELF (`basil -g`); empty without one.
    pub debug: DebugInfo,
    image: Image,
    /// Stimulus file text, applied again after every reset (the peripherals are rebuilt then).
    stimulus: Option<String>,
    /// `run` stops at its `until` address even when the PC gets there by a CALL (`basil-sim --until ROUTINE`).
    pub until_routine: bool,
    /// Stop after an instruction touches an SFR without a model.
    pub strict: bool,
    /// Notes about the files loaded, given to the core again after every reset.
    load_notes: Vec<String>,
    /// `run_over`: the `until` address counts only with W15 at or below this (back in the caller's frame)
    over_sp: Option<u16>,
}

impl MachineDs {
    pub fn new(dev: Device) -> Result<MachineDs, String> {
        let cpu = Dspic::new(&dev)?;
        Ok(MachineDs { cpu, dev, syms: BTreeMap::new(), breakpoints: Vec::new(), debugger: crate::debugger::Debugger::default(), debug: DebugInfo::default(), image: Image::default(), stimulus: None, until_routine: false, strict: false, load_notes: Vec::new(), over_sp: None })
    }

    pub fn load_hex(&mut self, text: &str) -> Result<(), String> {
        let img = Image::parse(text).map_err(|e| e.to_string())?;
        self.cpu.load(&img);
        self.note_load(crate::hex::stray_note(&self.dev, &img));
        self.image.bytes.extend(img.bytes);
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

    /// Drive the part as a stimulus file says (see `stimulus.rs`).
    pub fn load_stimulus(&mut self, text: &str) -> Result<(), String> {
        let st = crate::stimulus::Stimulus::parse_for(text, &self.dev)?;
        st.apply_dspic(&self.dev, &mut self.cpu)?;
        self.stimulus = Some(text.to_string());
        Ok(())
    }

    /// Power-on reset: the core and memory return to their reset state and the program is loaded again. A clock
    /// override in force (`--fosc`, the window's box, the stimulus) stays.
    pub fn reset(&mut self) -> Result<(), String> {
        let mut c = Dspic::new(&self.dev)?;
        c.load(&self.image);
        if let Some(t) = &self.stimulus {
            crate::stimulus::Stimulus::parse_for(t, &self.dev)?.apply_dspic(&self.dev, &mut c)?;
        }
        if let Some(f) = self.cpu.p.fosc_override {
            c.set_fosc_override(f);
        }
        self.cpu = c;
        self.cpu.notes.extend(self.load_notes.iter().cloned());
        self.debugger.reset();
        Ok(())
    }

    fn note_load(&mut self, n: Option<String>) {
        if let Some(n) = n {
            self.cpu.notes.insert(n.clone());
            self.load_notes.push(n);
        }
    }

    /// The symbols of the assembly listing basil writes for a dsPIC33 (`.equ NAME, 0xADDR` for variables) and of the link
    /// map (`0xADDR  name` for routines and labels).
    pub fn load_symbols_from_asm(&mut self, asm: &str) {
        for l in asm.lines() {
            let l = l.trim();
            if let Some(r) = l.strip_prefix(".equ ") {
                let mut it = r.splitn(2, ',');
                if let (Some(n), Some(rest)) = (it.next(), it.next()) {
                    let a = rest.split(';').next().unwrap_or("").trim();
                    if let Some(v) = a.strip_prefix("0x").and_then(|h| u32::from_str_radix(h, 16).ok()) {
                        self.syms.entry(n.trim().to_string()).or_insert(v);
                    }
                }
            }
        }
    }

    pub fn load_symbols_from_map(&mut self, map: &str) {
        for l in map.lines() {
            let mut it = l.split_whitespace();
            if let (Some(a), Some(n), None) = (it.next(), it.next(), it.next())
                && let Some(v) = a.strip_prefix("0x").and_then(|h| u32::from_str_radix(h, 16).ok())
                && !n.starts_with('.')
                && !n.contains('=')
            {
                self.syms.entry(n.to_string()).or_insert(v);
            }
        }
    }

    /// Where the program ends: `__halt`. The dsPIC compilers always write a jump to itself there.
    pub fn halt(&self) -> Option<u32> {
        self.syms.get("__halt").copied()
    }

    pub fn load_elf(&mut self, path: &std::path::Path) -> Result<(), String> {
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        self.load_debug(DebugInfo::from_elf(&bytes).map_err(|e| format!("{}: {e}", path.display()))?);
        self.note_load(crate::hex::elf_part_note(&self.dev, &bytes));
        Ok(())
    }

    /// A COFF file is not written for a dsPIC33 program.
    pub fn load_cof(&mut self, _path: &std::path::Path) -> Result<(), String> {
        Err("COF files are not supported for dsPIC33 parts".into())
    }

    pub fn load_debug(&mut self, d: DebugInfo) {
        for f in &d.funcs {
            self.syms.entry(f.name.clone()).or_insert(f.low);
        }
        for v in d.vars.iter().filter(|v| v.scope.is_none() && !v.rom) {
            self.syms.entry(v.name.clone()).or_insert(v.addr);
        }
        self.debug = d;
    }

    /// Where each live call is, innermost first: the address of the CALL/RCALL instruction that made it.
    pub fn call_sites(&self) -> Vec<u32> {
        self.cpu.return_addresses().into_iter().map(|ra| self.cpu.call_before(ra)).collect()
    }

    /// The live calls with their frame bases, innermost first. XC-DSC places a routine's parameters and locals at offsets
    /// from W14, which the routine's `LNK` sets: `LNK` pushes the caller's W14 and points W14 at the new frame, so the
    /// caller's frame pointer is the word just below the frame (DS70000157G, LNK). A routine has its frame once its
    /// first instruction, the `LNK`, has run and until its `ULNK` has (at the `RETURN` after it); a routine without
    /// `LNK` leaves W14 to its caller.
    pub fn frames(&self) -> Vec<crate::debuginfo::Frame> {
        let pcs: Vec<u32> = std::iter::once(self.cpu.pc).chain(self.call_sites()).collect();
        let word = |a: u16| u16::from(self.cpu.peek(u32::from(a))) | u16::from(self.cpu.peek(u32::from(a) + 1)) << 8;
        let inst = |a: u32| crate::dspic_isa::decode(self.cpu.fetch(a), self.cpu.fetch(a + 2)).map(|d| d.inst);
        let mut w14 = Some(self.cpu.w[14]);
        let mut out = Vec::with_capacity(pcs.len());
        for (k, &at) in pcs.iter().enumerate() {
            use crate::dspic_isa::Inst;
            let func = self.debug.func_at(at);
            let low = func.map(|i| self.debug.funcs[i].low);
            let links = low.is_some_and(|l| matches!(inst(l), Some(Inst::Lnk { .. })));
            // the innermost routine: not before its LNK, nor between its ULNK and the RETURN; a caller is inside its call
            let unlinked = at >= 2 && matches!(inst(at), Some(Inst::Return | Inst::Retfie)) && matches!(inst(at - 2), Some(Inst::Ulnk));
            let linked = links && (k > 0 || (Some(at) != low && !unlinked));
            let base = if linked { w14 } else { None };
            out.push(crate::debuginfo::Frame { func, base: base.map(u32::from) });
            if linked {
                w14 = w14.and_then(|b| b.checked_sub(2)).map(word);
            }
            // the frames further out are not known below a routine without debug information (it may have done its own
            // LNK) and below an interrupt handler (the routine it interrupted is no call, so not in `pcs`, and the W14
            // the handler saved is that routine's, not the next listed frame's)
            if func.is_none_or(|i| self.is_handler(i)) {
                w14 = None;
            }
        }
        out
    }

    /// True when routine `i` is an interrupt or trap handler: it returns with `RETFIE` (whichever vector table, the IVT
    /// or the alternate one, points at it).
    fn is_handler(&self, i: usize) -> bool {
        let f = &self.debug.funcs[i];
        let mut a = f.low;
        while a < f.high {
            match crate::dspic_isa::decode(self.cpu.fetch(a), self.cpu.fetch(a + 2)) {
                Some(d) if matches!(d.inst, crate::dspic_isa::Inst::Retfie) => return true,
                Some(d) => a += 2 * u32::from(d.words),
                None => a += 2,
            }
        }
        false
    }

    /// Starts a source-line step (see `line_step`).
    pub fn begin_line_step(&self, over: bool, out: bool) -> LineStep {
        LineStep { over, out, here: self.debug.lines.lookup(self.cpu.pc).map(|(f, l)| (f.clone(), l)), d0: self.cpu.call_depth.clamp(0, 255) as u8 }
    }

    /// Runs a source-line step for at most `budget` instructions: `None` not finished, `Some(None)` on a new line (or, for
    /// `out`, after the routine returned), `Some(Some(stop))` a breakpoint or `__halt` came first.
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
            let before = self.cpu.call_depth;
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
                return Some(Some(Stop::Sleep));
            }
            let pc = self.cpu.pc;
            if Some(pc) == halt && self.cpu.call_depth <= before {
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
            let d = self.cpu.call_depth;
            if s.out {
                if d < i32::from(s.d0) {
                    return Some(None);
                }
                continue;
            }
            if s.over && d > i32::from(s.d0) {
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

    /// Run until `until` (a program address), a breakpoint, SLEEP with nothing to wake it, or `max_cycles` more cycles.
    pub fn run(&mut self, until: Option<u32>, max_cycles: u64) -> Stop {
        if self.strict && !self.cpu.unmodelled.is_empty() {
            return Stop::Unmodelled;
        }
        let limit = self.cpu.cycles.saturating_add(max_cycles);
        // asleep, a step jumps to the next peripheral event, but not past the end of this run; not with a watchpoint,
        // condition or recording, which must see every value an SFR counting by itself (TMR1) goes through
        self.cpu.sleep_horizon = if self.debugger.active() { u64::MAX } else { limit };
        let stop = self.run_to(until, limit);
        self.cpu.sleep_horizon = u64::MAX;
        stop
    }

    /// Step over a call: runs to the return address `to` of the call made with W15 = `sp`. A deeper (recursive) call
    /// that returns to the same address has W15 above `sp` and does not count; breakpoints and conditions there do.
    pub fn run_over(&mut self, to: u32, sp: u16, max_cycles: u64) -> Stop {
        self.over_sp = Some(sp);
        let stop = self.run(Some(to), max_cycles);
        self.over_sp = None;
        stop
    }

    fn run_to(&mut self, until: Option<u32>, limit: u64) -> Stop {
        let mut first = true;
        let mut waiting = false; // halted over the whole last step
        let mut depth = self.cpu.call_depth;
        while self.cpu.cycles < limit {
            let pc = self.cpu.pc;
            let d = self.cpu.call_depth;
            let called = d > depth;
            depth = d;
            if Some(pc) == until && (!called || self.until_routine) && self.over_sp.is_none_or(|sp| self.cpu.w[15] <= sp) {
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

    /// Execute one instruction, observing data changes when enabled.
    pub fn step(&mut self) -> Option<Stop> {
        if !self.debugger.active() {
            self.cpu.step();
            return None;
        }
        let before = self.debugger.snapshot(|a| self.cpu.peek(a));
        let cond_before = self.debugger.cond_state(|a| self.cpu.peek(a));
        self.debugger.sample(self.cpu.time_ns() as u64, |a| self.cpu.peek(a));
        self.cpu.step();
        self.debugger.sample(self.cpu.time_ns() as u64, |a| self.cpu.peek(a));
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
