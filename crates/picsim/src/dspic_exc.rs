//! Exceptions of the dsPIC33 core: the interrupt controller's choice of the next interrupt, trap and interrupt entry,
//! and Sleep / Idle.

use crate::dspic::*;

/// Interrupt flag, enable and priority registers (IFSx at 0x800, IECx at 0x820, IPCx at 0x840): IRQ `n` is bit `n % 16`
/// of IFS`n / 16`, with its priority in the nibble `(n % 4) * 4` of IPC`n / 4`.
pub const IFS_BASE: usize = 0x800;
pub const IEC_BASE: usize = 0x820;
pub const IPC_BASE: usize = 0x840;
pub const INTCON1: usize = 0x8C0;
pub const INTCON2: usize = 0x8C2;
pub const INTCON3: usize = 0x8C4;
pub const RCON: usize = 0xF80;
pub const INTTREG: usize = 0x8C8;
/// IRQ numbers go up to the last IFS register the part has (IFS11 at 0x816 -> IRQ 191)
pub const IRQ_MAX: usize = 192;

impl Dspic {
    fn mem16(&self, a: usize) -> u16 {
        u16::from(self.mem[a]) | u16::from(self.mem[a + 1]) << 8
    }

    /// The highest priority pending interrupt that the CPU would take now: `(irq, priority)`.
    pub fn irq_ready(&self) -> Option<(usize, u8)> {
        if self.mem16(INTCON2) & 0x8000 == 0 {
            return None; // GIE
        }
        let best = self.irq_best()?;
        let ipl = self.ipl();
        // DISI blocks priorities 1..6
        if self.disicnt > 0 && best.1 < 7 {
            return None;
        }
        if best.1 > ipl { Some(best) } else { None }
    }

    /// The highest priority pending (flag and enable set) interrupt with a non-zero priority.
    pub fn irq_best(&self) -> Option<(usize, u8)> {
        let mut best: Option<(usize, u8)> = None;
        for r in 0..(IRQ_MAX / 16) {
            let f = self.mem16(IFS_BASE + 2 * r);
            let e = self.mem16(IEC_BASE + 2 * r);
            let mut pend = f & e;
            if pend == 0 {
                continue;
            }
            while pend != 0 {
                let bit = pend.trailing_zeros() as usize;
                pend &= pend - 1;
                let irq = r * 16 + bit;
                let ipc = self.mem16(IPC_BASE + 2 * (irq / 4));
                let pri = ((ipc >> ((irq % 4) * 4)) & 7) as u8;
                if pri == 0 {
                    continue;
                }
                if best.is_none_or(|(_, p)| pri > p) {
                    best = Some((irq, pri));
                }
            }
        }
        best
    }

    /// Any interrupt with its flag and enable set, whatever its priority: what wakes the part from Sleep or Idle.
    pub(crate) fn irq_wake(&self) -> bool {
        (0..IRQ_MAX / 16).any(|r| self.mem16(IFS_BASE + 2 * r) & self.mem16(IEC_BASE + 2 * r) != 0)
    }

    /// Takes a pending trap or interrupt. Returns true when it did (the entry took its cycles).
    pub fn take_exception(&mut self) -> bool {
        if self.trap_pending.is_none() && self.stack_deferred && self.ipl() < 12 {
            self.stack_deferred = false;
            self.trap_pending = Some(Trap::Stack);
        }
        if let Some(t) = self.trap_pending.take() {
            // a stack error found while stacking a trap: above the math error trap (stack 12, math 11) it is taken at
            // once; below the generic soft trap (13) and the hard traps (13-15) it waits until their handler is done
            // (DS70000600E sections 3.1, 3.1.4, 3.2.1). The stack error trap's own entry does not raise it again.
            let overrun = self.enter(t.vector(), 15, t.number(), 4);
            if overrun && t == Trap::Math {
                self.stack_error();
            } else if overrun && t != Trap::Stack {
                self.mem[INTCON1] |= 0x04; // STKERR
                self.stack_deferred = true;
            }
            return true;
        }
        if let Some((irq, pri)) = self.irq_ready() {
            let vec = 0x14 + 2 * irq as u32;
            if self.enter(vec, pri, irq as u8 + 8, 4) {
                self.stack_error();
            }
            return true;
        }
        false
    }

    /// Stacks the PC and `SRL`/IPL3, raises the priority level and loads the PC from the vector table. Returns true when
    /// a push went past `SPLIM` (once a word has been written to it): an interrupt that occurs with W15 above the limit is
    /// a stack error (DS70005158C section 5.3 note). The frame is written all the same, so the handler can return.
    fn enter(&mut self, vector: u32, new_ipl: u8, number: u8, cycles: u64) -> bool {
        let pc = self.pc;
        let sr_low = self.sr_read() & 0xFF;
        let lo = (pc as u16 & 0xFFFE) | u16::from(self.sfa);
        let ipl3 = u16::from(self.corcon & CC_IPL3 != 0);
        let hi = (sr_low << 8) | (ipl3 << 7) | ((pc >> 16) & 0x7F) as u16;
        let overrun = self.splim_set && (self.w[15] > self.splim || self.w[15].wrapping_add(2) > self.splim);
        self.push_raw(lo);
        self.push_raw(hi);
        self.sfa = false;
        self.ra = false;
        self.set_ipl(new_ipl);
        let target = self.fetch(vector) & 0x7F_FFFE;
        self.pc = target;
        self.cycles += cycles;
        // INTTREG: vector number and level
        let v = u16::from(number) | (u16::from(new_ipl & 15) << 8);
        self.mem[INTTREG] = v as u8;
        self.mem[INTTREG + 1] = (v >> 8) as u8;
        self.sleeping = None;
        self.call_depth += 1;
        self.context_enter(new_ipl);
        overrun
    }

    fn push_raw(&mut self, v: u16) {
        let sp = self.w[15];
        self.mem_write16(sp, v);
        self.w[15] = sp.wrapping_add(2);
    }

    fn mem_write16(&mut self, a: u16, v: u16) {
        // the stack is always in RAM; a stack in the SFR space is caught by the stack error trap
        self.wr16(a, v);
    }

    /// Interrupt entry at priority `ipl`: the alternate register context assigned to that level becomes the active one;
    /// with none assigned the context in use stays (DS70005158C section 4.2, DS70000600E section 3.4.2).
    pub(crate) fn context_enter(&mut self, ipl: u8) {
        if let Some(n) = self.context_for_ipl(ipl) {
            self.switch_context(n);
        }
    }

    pub(crate) fn on_pwrsav(&mut self, k: u8) {
        // RCON: WDTO, SLEEP, IDLE
        self.mem[RCON] &= !0x1C;
        self.mem[RCON] |= if k == 0 { 0x08 } else { 0x04 };
        // the watchdog is cleared on entry to Sleep and to Idle (DS70005399D sections 27.2.1, 27.2.2)
        self.p.wdt_count = 0;
    }

    /// True when a peripheral's clock is stopped by the power-saving mode: in Sleep the system clock is off, so every
    /// module clocked from it stops unless it has its own way to run (`runs_in_sleep`, a UART's SLPEN); in Idle a module
    /// stops when its Stop-in-Idle bit (`sidl`) is set (DS70005399D sections 27.2.1, 27.2.2).
    pub(crate) fn clock_off(&self, sidl: bool, runs_in_sleep: bool) -> bool {
        match self.sleeping {
            Some(0) => !runs_in_sleep,
            Some(_) => sidl,
            None => false,
        }
    }

    pub(crate) fn check_wake(&mut self) {
        if self.sleeping.is_none() {
            return;
        }
        if self.irq_wake() || self.trap_pending.is_some() || self.p.wdt_woke() {
            self.sleeping = None;
        }
    }

    /// True when the part sleeps and nothing can wake it: no interrupt pending, no watchdog, and either no interrupt
    /// enabled or no peripheral with anything under way or still to come that could raise one.
    pub fn sleep_dead(&self) -> bool {
        self.sleeping.is_some() && !self.irq_wake() && !self.wdt_enabled() && (self.periph_quiet() || !self.irq_enabled())
    }

    /// Any interrupt enabled (IECx), pending or not.
    fn irq_enabled(&self) -> bool {
        (0..IRQ_MAX / 16).any(|r| self.mem16(IEC_BASE + 2 * r) != 0)
    }

    /// The first cycle after `p.last` at which a peripheral can change anything while the CPU sleeps: the watchdog
    /// time-out, a Timer1 match, a stimulus pin change, a UART character, the end of an ADC conversion or of a clock
    /// switch. `u64::MAX` when nothing is to come. Stepping straight to it loses nothing: each model catches up
    /// over a gap in one go.
    pub(crate) fn sleep_next_event(&self) -> u64 {
        let mut t = self.uart_next();
        if self.wdt_enabled() {
            let left = self.wdt_period_cycles().max(1).saturating_sub(self.p.wdt_count);
            t = t.min(self.p.last.saturating_add(left));
        }
        for x in [self.timer1_next(), self.p.pin_events.first().map(|e| e.1), self.p.adc.conv.map(|c| c.0), self.clock.switch_at] {
            t = t.min(x.unwrap_or(u64::MAX));
        }
        t
    }

    /// True when no peripheral has anything under way or still to come that runs while the CPU sleeps (Timer1 stopped or
    /// off, no pin change or UART character due, no conversion, no clock switch): only the watchdog can then change anything.
    fn periph_quiet(&self) -> bool {
        self.uart_next() == u64::MAX
            && self.timer1_next().is_none()
            && self.p.pin_events.is_empty()
            && self.p.adc.conv.is_none()
            && self.clock.switch_at.is_none()
    }
}
