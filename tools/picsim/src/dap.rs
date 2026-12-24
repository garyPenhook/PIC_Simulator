//! Debug Adapter Protocol over stdin/stdout. Stdout contains protocol frames only.
mod gate;
mod regs;

use gate::{Gate, Verdict};
use regs::{REGS, Registers};
use picsim::{
    LineStep, Machine, Stop,
    debugger::DataChange,
    debuginfo::{DebugInfo, Form, Frame, Item, Local, Place, Var},
    expr::{Expr, Memory, Names},
    machine16::Machine16,
    machine_ds::MachineDs,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, BufRead, Write},
    path::{Path, PathBuf},
    sync::mpsc,
    time::Duration,
};

enum Target {
    P18(Machine),
    P16(Machine16),
    Ds(MachineDs),
}
macro_rules! target {
    ($s:expr, $m:ident, $e:expr) => {
        match $s {
            Target::P18($m) => $e,
            Target::P16($m) => $e,
            Target::Ds($m) => $e,
        }
    };
}
/// What showing variables and computing conditions reads of a machine, without side effects.
trait Core {
    fn debug(&self) -> &DebugInfo;
    fn dev(&self) -> &devdesc::Device;
    fn pc(&self) -> u32;
    fn cycles(&self) -> u64;
    fn prog(&self) -> &[u8];
    fn mem(&self) -> &[u8];
    fn peek(&self, addr: u32, len: usize) -> Vec<u8>;
    fn timer_count(&self, low: u32) -> Option<u16>;
    fn frames(&self) -> Vec<Frame>;
    /// Every watched byte the last instruction changed.
    fn changes(&self) -> &[DataChange];
    /// What the simulator has to say about the program: things that are not modelled, or that do not work on the part.
    fn notes(&self) -> &BTreeSet<String>;
    /// The registers without a model that the program used.
    fn unmodelled(&self) -> &BTreeSet<String>;
}
macro_rules! core {
    ($t:ty, $m:ident, $prog:expr, $mem:expr, $unmodelled:expr, |$low:pat_param| $count:expr) => {
        impl Core for $t {
            fn debug(&self) -> &DebugInfo {
                &self.debug
            }
            fn dev(&self) -> &devdesc::Device {
                &self.dev
            }
            fn pc(&self) -> u32 {
                self.cpu.pc
            }
            fn cycles(&self) -> u64 {
                self.cpu.cycles
            }
            fn prog(&self) -> &[u8] {
                let $m = self;
                &$prog
            }
            fn mem(&self) -> &[u8] {
                let $m = self;
                &$mem
            }
            fn peek(&self, addr: u32, len: usize) -> Vec<u8> {
                <$t>::peek(self, addr, len)
            }
            fn timer_count(&self, $low: u32) -> Option<u16> {
                let $m = self;
                let _ = $m;
                $count
            }
            fn frames(&self) -> Vec<Frame> {
                <$t>::frames(self)
            }
            fn changes(&self) -> &[DataChange] {
                &self.debugger.changes
            }
            fn notes(&self) -> &BTreeSet<String> {
                &self.cpu.notes
            }
            fn unmodelled(&self) -> &BTreeSet<String> {
                let $m = self;
                &$unmodelled
            }
        }
    };
}
core!(Machine, m, m.cpu.prog, m.cpu.m.mem, m.cpu.m.unmodelled, |low| m.cpu.timer_count(low));
core!(Machine16, m, m.cpu.prog, m.cpu.mem, m.cpu.unmodelled, |low| m.cpu.timer_count(low));
core!(MachineDs, m, m.cpu.prog_b, m.cpu.mem, m.cpu.unmodelled, |_| None);

impl dyn Core + '_ {
    /// The whole data memory as the CPU reads it (`peek`: computed SFRs such as `PORTx` or a dsPIC UART status), for
    /// showing variables; the raw `mem` array holds the stored bytes only.
    fn view(&self) -> Vec<u8> {
        self.peek(0, self.mem().len())
    }
    /// The data address of each byte of `v` in the frame whose base is `base`, as the CPU's memory has it, checked to lie inside
    /// data memory. A PIC16 frame on XC8's software stack is at linear addresses (from 2000h), translated byte by byte to banked
    /// ones: the bytes of a variable that crosses from one bank to the next are not at consecutive banked addresses.
    fn data_places(&self, v: &Item, base: Option<u32>) -> Result<Vec<u32>, String> {
        if v.rom {
            return Err("a constant in program memory cannot be changed".into());
        }
        let a = v.place.address(base).ok_or("the variable is not in a live frame")?;
        let mem = self.mem().len() as u32;
        let linear = self.debug().word_addressed && mem <= 0x2000 && a >= 0x2000;
        let bytes = v.ty.bytes;
        let places: Vec<u32> = (0..bytes).map(|i| if linear { picsim::pic16::linear_to_data(a - 0x2000 + i) as u32 } else { a.saturating_add(i) }).collect();
        if bytes == 0 || places.iter().any(|&p| p >= mem) {
            return Err("the variable is outside data memory".into());
        }
        Ok(places)
    }
    /// The bytes at `places`; of the two of a 16-bit timer, its count, not the buffer that its high byte is.
    fn read_bytes(&self, places: &[u32]) -> Vec<u8> {
        if let [low, high] = *places
            && high == low + 1
            && let Some(count) = self.timer_count(low)
        {
            return count.to_le_bytes().to_vec();
        }
        places.iter().flat_map(|&a| self.peek(a, 1)).collect()
    }
}

/// The machine as an expression reads it from the call `frame` (0 is the innermost).
struct Now<'a> {
    core: &'a dyn Core,
    frame: usize,
}
impl Now<'_> {
    fn base(&self, i: &Item) -> Option<u32> {
        match i.place {
            Place::At(_) => None,
            Place::Frame(_) => self.core.frames().get(self.frame).and_then(|f| f.base),
        }
    }
    fn show(&self, i: &Item) -> String {
        let d = self.core.debug();
        let mut view = self.core.view();
        if i.sfr && let Ok(p) = self.core.data_places(i, None) {
            for (&a, b) in p.iter().zip(self.core.read_bytes(&p)) {
                view[a as usize] = b;
            }
        }
        d.show_item(i, &d.data_view(&view), &d.rom_image(self.core.prog()), self.base(i))
    }
}
impl Memory for Now<'_> {
    fn pc(&self) -> u32 {
        self.core.pc()
    }
    fn cycles(&self) -> u64 {
        self.core.cycles()
    }
    fn bytes(&self, i: &Item) -> Result<Vec<u8>, String> {
        let base = self.base(i);
        if i.rom {
            let a = i.place.address(base).ok_or("the variable is not in a live frame")?;
            return Ok(self.core.debug().rom_bytes(self.core.prog(), a, i.ty.bytes as usize));
        }
        self.core.data_places(i, base).map(|p| self.core.read_bytes(&p)).map_err(|e| format!("{}: {e}", i.name))
    }
}

impl Target {
    fn core(&self) -> &dyn Core {
        target!(self, m, m)
    }
    fn debug(&self) -> &DebugInfo {
        self.core().debug()
    }
    fn pc(&self) -> u32 {
        self.core().pc()
    }
    /// Where call `frame` (0 is the innermost) is: the PC, or the call instruction it is waiting on.
    fn frame_pc(&self, frame: usize) -> Option<u32> {
        if frame == 0 { Some(self.pc()) } else { self.sites().get(frame - 1).copied() }
    }
    fn cycles(&self) -> u64 {
        self.core().cycles()
    }
    fn debugger(&mut self) -> &mut picsim::debugger::Debugger {
        target!(self, m, &mut m.debugger)
    }
    fn write_bytes(&mut self, places: &[u32], bytes: &[u8]) {
        self.by_hand(|t| {
            target!(t, m, {
                for (&a, &b) in places.iter().zip(bytes) {
                    m.cpu.write(a, b);
                }
                m.cpu.settle();
            })
        });
    }
    /// The user's own access: the registers without a model that it touches are not the program's.
    fn by_hand(&mut self, access: impl FnOnce(&mut Self)) {
        let used = self.core().unmodelled().clone();
        access(self);
        match self {
            Self::P18(m) => m.cpu.m.unmodelled = used,
            Self::P16(m) => m.cpu.unmodelled = used,
            Self::Ds(m) => m.cpu.unmodelled = used,
        }
    }
    /// A register at `places` becomes `bytes`, written as the program would: on a dsPIC a word at a time, otherwise the high byte
    /// first, which goes into a buffer where a register has one (`TMR1H`) until the low byte is written.
    fn write_register(&mut self, places: &[u32], bytes: &[u8]) {
        if matches!(self, Self::Ds(_)) {
            return self.by_hand(|t| {
                let Self::Ds(m) = t else { return };
                for (a, b) in places.as_chunks::<2>().0.iter().zip(bytes.as_chunks::<2>().0).rev() {
                    m.cpu.wr16(a[0] as u16, u16::from_le_bytes([b[0], b[1]]));
                }
                m.cpu.settle();
            });
        }
        let (mut places, mut bytes) = (places.to_vec(), bytes.to_vec());
        places.reverse();
        bytes.reverse();
        self.write_bytes(&places, &bytes);
    }
    fn sites(&self) -> Vec<u32> {
        target!(self, m, m.call_sites())
    }
    fn frames(&self) -> Vec<Frame> {
        self.core().frames()
    }
    fn step(&mut self) -> Option<Stop> {
        target!(self, m, m.step())
    }
    fn asleep(&self) -> bool {
        target!(self, m, m.cpu.asleep())
    }
    fn sleep_dead(&self) -> bool {
        target!(self, m, m.cpu.sleep_dead())
    }
    /// True when the program ends at `pc`. Asked after every instruction: the address first, it is nearly always another.
    fn ends_at(&self, pc: u32) -> bool {
        target!(self, m, m.syms.get("__halt") == Some(&pc) && m.halt().is_some())
    }
    fn depth(&self) -> u8 {
        match self {
            Self::P18(m) => m.stack_depth(),
            Self::P16(m) => m.cpu.depth() as u8,
            Self::Ds(m) => m.cpu.call_depth.clamp(0, 255) as u8,
        }
    }
    fn bps(&mut self) -> &mut Vec<u32> {
        target!(self, m, &mut m.breakpoints)
    }
    fn begin(&self, over: bool, out: bool) -> LineStep {
        target!(self, m, m.begin_line_step(over, out))
    }
    fn line(&mut self, s: &LineStep, points: &mut Points) -> Option<Option<Stop>> {
        target!(self, m, m.line_step_if(s, 256, &mut |m, stop| points.stops(m, stop)))
    }
    /// One instruction, then whatever stops a run where that leads: a watched change, a Sleep nothing ends, the
    /// end of the program, a breakpoint.
    fn step_to(&mut self, points: &mut Points) -> Option<Stop> {
        let (before, was_asleep, from) = (self.depth(), self.asleep(), self.pc());
        if let Some(s) = self.step()
            && points.stops(self.core(), &s)
        {
            return Some(s);
        }
        if self.sleep_dead() {
            return Some(Stop::Sleep);
        }
        let pc = self.pc();
        if self.depth() <= before && self.ends_at(pc) {
            return Some(Stop::Halt);
        }
        // asleep, and in the step that only wakes the part, the PC stays where it is: the breakpoint there was looked at when
        // the part went to sleep
        let arrived = !was_asleep || pc != from;
        (arrived && self.breakpoint_stops(points)).then_some(Stop::Breakpoint(pc))
    }
    /// Look at the breakpoints on the instruction the PC is at.
    fn breakpoint_stops(&mut self, points: &mut Points) -> bool {
        let pc = self.pc();
        self.bps().contains(&pc) && points.stops(self.core(), &Stop::Breakpoint(pc))
    }
}

fn read_message(r: &mut impl BufRead) -> Result<Option<Value>, String> {
    let mut length = None;
    let mut total = 0;
    loop {
        let mut line = String::new();
        if r.read_line(&mut line).map_err(|e| e.to_string())? == 0 {
            return if total == 0 {
                Ok(None)
            } else {
                Err("truncated DAP header".into())
            };
        }
        total += line.len();
        if total > 8192 {
            return Err("DAP header too large".into());
        }
        if line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((key, value)) = line.split_once(':') {
            if key.eq_ignore_ascii_case("Content-Length") {
                if length.is_some() {
                    return Err("duplicate Content-Length".into());
                }
                length = Some(
                    value
                        .trim()
                        .parse::<usize>()
                        .map_err(|_| "invalid Content-Length")?,
                );
            }
        }
    }
    let n = length.ok_or("missing Content-Length")?;
    if n > 4 * 1024 * 1024 {
        return Err("DAP message exceeds 4 MiB".into());
    }
    let mut bytes = vec![0; n];
    r.read_exact(&mut bytes).map_err(|e| e.to_string())?;
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|e| e.to_string())
}
struct Wire<W: Write> {
    out: W,
    seq: u64,
}
impl<W: Write> Wire<W> {
    fn send(&mut self, mut v: Value) -> io::Result<()> {
        self.seq += 1;
        v["seq"] = json!(self.seq);
        let bytes = serde_json::to_vec(&v)?;
        write!(self.out, "Content-Length: {}\r\n\r\n", bytes.len())?;
        self.out.write_all(&bytes)?;
        self.out.flush()
    }
    fn event(&mut self, event: &str, body: Value) -> io::Result<()> {
        self.send(json!({"type":"event", "event":event, "body":body}))
    }
    fn response(&mut self, req: &Value, result: Result<Value, String>) -> io::Result<()> {
        let mut v = json!({"type":"response", "request_seq":req["seq"], "command":req["command"], "success":result.is_ok()});
        match result {
            Ok(body) => v["body"] = body,
            Err(e) => v["message"] = json!(e),
        }
        self.send(v)
    }
}
enum Running {
    /// `start`: nothing has run yet; true when the breakpoint at the PC counts (a launch that does not stop on entry), false
    /// when the program was stopped there.
    Continue { start: Option<bool> },
    Line(LineStep),
    Instruction,
    Over { depth: u8 },
}
#[derive(Clone)]
struct CodePoint {
    addr: u32,
    gate: Gate,
}
struct DataPoint {
    addr: u32,
    len: u32,
    mask: u8,
    gate: Gate,
}
impl DataPoint {
    fn touched(&self, c: &DataChange) -> bool {
        (self.addr..self.addr + self.len).contains(&c.addr) && (c.before ^ c.after) & self.mask != 0
    }
}
/// The breakpoints the editor has set, with their conditions, counts and messages. The machine stops at their addresses
/// (`Adapter::rebuild_bps`); whether that is a stop is decided here.
#[derive(Default)]
struct Points {
    source: BTreeMap<PathBuf, Vec<CodePoint>>,
    instruction: Vec<CodePoint>,
    data: Vec<DataPoint>,
    /// Log messages to send: bodies of `output` events.
    output: Vec<Value>,
    /// Why the last stop was made, when that is more than the breakpoint.
    why: String,
}
impl Points {
    /// The machine has reached `stop`: whether that stops the program. Every breakpoint there is looked at, so each counts its
    /// hit and prints its message whatever the others say.
    fn stops(&mut self, core: &dyn Core, stop: &Stop) -> bool {
        let mut verdicts = Vec::new();
        let now = Now { core, frame: 0 };
        let mut look = |g: &mut Gate| verdicts.push(g.reached(&now, &|i| now.show(i)));
        match stop {
            Stop::Breakpoint(pc) => {
                let all = self.source.values_mut().flatten().chain(&mut self.instruction);
                all.filter(|p| p.addr == *pc).for_each(|p| look(&mut p.gate));
            }
            Stop::Watchpoint(_) => {
                let touched = self.data.iter_mut().filter(|p| core.changes().iter().any(|c| p.touched(c)));
                touched.for_each(|p| look(&mut p.gate));
            }
            _ => return true,
        }
        let mut stops = false;
        for v in verdicts {
            match v {
                Verdict::Pass => {}
                Verdict::Stop(why) => {
                    stops = true;
                    if self.why.is_empty() {
                        self.why = why;
                    }
                }
                Verdict::Log(text) => {
                    let mut o = json!({"category":"console", "output":text + "\n"});
                    if let Some((file, line)) = core.debug().lines.lookup(core.pc()) {
                        o["source"] = source(file);
                        o["line"] = json!(line);
                    }
                    self.output.push(o);
                }
            }
        }
        stops
    }
}
/// The counts of the breakpoints in `old` that `new` has again, unchanged.
fn keep_counts(new: &mut [CodePoint], old: &[CodePoint]) {
    for n in new {
        if let Some(o) = old.iter().find(|o| o.addr == n.addr && o.gate.same_as(&n.gate)) {
            n.gate.take_count(&o.gate);
        }
    }
}
/// `variablesReference` of the first entry of `Adapter::nodes`; the smaller ones are the scopes, two for each stack frame.
const NODES: u64 = 1 << 20;
#[derive(Default)]
struct Adapter {
    target: Option<Target>,
    running: Option<Running>,
    initialized: bool,
    configured: bool,
    stop_on_entry: bool,
    points: Points,
    /// The structures and arrays shown since the program stopped, each at its address (never a frame offset).
    nodes: Vec<Item>,
    registers: Registers,
    /// The notes and registers the Debug Console has had.
    told: BTreeSet<String>,
}
/// The description of `part` (`18F27Q10`, also with `PIC` before it) in the folder `root`: the file of that name, or else of that
/// name in capitals, as those that come with the simulator are.
fn device(part: &str, root: &Path) -> Result<devdesc::Device, String> {
    let upper = part.to_ascii_uppercase();
    let upper = upper.strip_prefix("PIC").unwrap_or(&upper);
    let written = part.trim_start_matches("PIC");
    let name = if root.join(format!("{written}.toml")).is_file() { written } else { upper };
    let file = root.join(format!("{name}.toml"));
    devdesc::Device::load(&file).map_err(|e| {
        if !root.is_dir() {
            format!("the device descriptions are not there: no folder {}", root.display())
        } else if !file.exists() {
            format!("unknown device {part}: there is no {name}.toml in {}", root.display())
        } else {
            format!("{}: {e}", file.display())
        }
    })
}
fn string<'a>(a: &'a Value, key: &str) -> Result<&'a str, String> {
    a[key]
        .as_str()
        .ok_or_else(|| format!("{key} must be a string"))
}
/// The bytes that `dataBreakpointInfo`'s id `address(hex):bytes:mask(hex)` watches. A mask other than FF watches only those bits
/// of the byte.
fn parse_data_id(id: &str, size: u32) -> Result<(u32, u32, u8), String> {
    let bad = || "unknown dataId".to_string();
    let mut it = id.split(':');
    let addr = u32::from_str_radix(it.next().ok_or_else(bad)?, 16).map_err(|_| bad())?;
    let len: u32 = it.next().ok_or_else(bad)?.parse().map_err(|_| bad())?;
    let mask = u8::from_str_radix(it.next().ok_or_else(bad)?, 16).map_err(|_| bad())?;
    if it.next().is_some() || len == 0 || mask == 0 || (mask != 0xFF && len != 1) || addr.checked_add(len).is_none_or(|e| e > size) {
        return Err(bad());
    }
    Ok((addr, len, mask))
}
fn address(v: &Value) -> Result<u32, String> {
    if let Some(n) = v.as_u64() {
        return u32::try_from(n).map_err(|_| "address out of range".into());
    }
    let s = v.as_str().ok_or("expected address")?;
    if let Some(s) = s.strip_prefix("0x") {
        u32::from_str_radix(s, 16)
    } else {
        s.parse()
    }
    .map_err(|_| "invalid address".into())
}
fn path(p: &str, cwd: &Path) -> PathBuf {
    let p = Path::new(p);
    let p = if p.is_absolute() {
        p.to_owned()
    } else {
        cwd.join(p)
    };
    p.canonicalize().unwrap_or(p)
}
/// `i` at its address, when the frame it is in is live.
fn at_address(mut i: Item, base: Option<u32>) -> Item {
    if let Some(a) = i.place.address(base) {
        i.place = Place::At(a);
    }
    i
}
fn source(p: &Path) -> Value {
    json!({"name":p.file_name().unwrap_or_default().to_string_lossy(), "path":p.to_string_lossy()})
}
impl Adapter {
    fn target(&self) -> Result<&Target, String> {
        self.target.as_ref().ok_or("launch a program first".into())
    }
    fn stopped(&self) -> Result<&Target, String> {
        if self.running.is_some() {
            Err("notStopped".into())
        } else {
            self.target()
        }
    }
    fn rebuild_bps(&mut self) {
        let mut bps: Vec<u32> = self.points.source.values().flatten().chain(&self.points.instruction).map(|p| p.addr).collect();
        bps.sort_unstable();
        bps.dedup();
        if let Some(t) = &mut self.target {
            *t.bps() = bps;
        }
    }
    /// The variables of a scope (`reference` = 2 x frame number, + 1 for the globals) with their labels, each at its address
    /// when it has one.
    fn scope(&self, reference: u64) -> Result<Vec<(String, Item)>, String> {
        let t = self.stopped()?;
        let frame = reference / 2;
        if frame == 0 || frame > 1 + t.sites().len() as u64 {
            return Err("invalid variablesReference".into());
        }
        let (d, frames) = (t.debug(), t.frames());
        let f = frames.get(frame as usize - 1);
        let base = f.and_then(|f| f.base);
        let (func, pc) = (f.and_then(|f| f.func), t.frame_pc(frame as usize - 1));
        if reference % 2 == 1 {
            // each goes by a name that an expression finds it by, here: its own, or with its file when that means another one
            let names = Names { debug: d, dev: t.core().dev(), func, pc };
            let item = |v: &Var| match names.variable(&v.name) {
                Ok(Some(i)) if i == v.item() => i,
                _ => Item { name: d.full_name(v), ..v.item() },
            };
            return Ok(d.vars.iter().filter(|v| v.scope.is_none()).map(|v| (d.var_label(v), at_address(item(v), base))).collect());
        }
        // of locals with one name in several blocks, the one that counts here; all of them, numbered, when that is not known
        let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
        let mut out = Vec::new();
        for v in d.vars.iter().filter(|v| v.scope.is_some() && v.scope == func) {
            let label = match d.local(func, pc, &|n| n == v.name) {
                Local::One(w) if std::ptr::eq(v, w) => v.name.clone(),
                Local::Unsure => {
                    let n = seen.entry(&v.name).or_default();
                    *n += 1;
                    format!("{} (block {n})", v.name)
                }
                _ => continue,
            };
            out.push((label, at_address(v.item(), base)));
        }
        Ok(out)
    }
    /// The variable, member or element labelled `name` under `reference`, as `variables` lists them.
    fn find(&self, reference: u64, name: &str) -> Result<Item, String> {
        if reference >= REGS {
            let lines = self.registers.lines(reference).ok_or("invalid variablesReference")?;
            return lines.iter().find(|l| l.label == name).and_then(|l| l.item.clone()).ok_or("unknown register".into());
        }
        if let Some(n) = reference.checked_sub(NODES) {
            let of = self.nodes.get(n as usize).ok_or("invalid variablesReference")?;
            // an element is found by its number, not by building every label of a long array
            let nth = name.strip_prefix('[').and_then(|s| s.strip_suffix(']')).and_then(|s| s.parse::<usize>().ok());
            let part = match nth {
                Some(n) => of.part(n),
                None => (0..of.parts()).filter_map(|n| of.part(n)).find(|(l, _)| l == name),
            };
            return part.map(|p| p.1).ok_or("unknown variable".into());
        }
        self.scope(reference)?.into_iter().find(|(l, _)| l == name).map(|p| p.1).ok_or("unknown variable".into())
    }
    /// One line of a variable tree: `item` is at its address. A structure or an array gets a reference to open it with.
    fn entry(&mut self, item: Item, text: String) -> Value {
        let (parts, array) = (item.parts(), matches!(item.ty.form, Form::Array { .. }));
        let mut v = json!({"value":text, "type":item.ty.name, "variablesReference":0, "evaluateName":item.name});
        if parts > 0 && matches!(item.place, Place::At(_)) {
            v["variablesReference"] = json!(NODES + self.nodes.len() as u64);
            if array {
                v["indexedVariables"] = json!(parts);
            }
            self.nodes.push(item);
        }
        v
    }
    /// The lines of the Registers scope that open with `reference`.
    fn register_lines(&self, reference: u64) -> Result<Vec<Value>, String> {
        let t = self.stopped()?;
        let core = t.core();
        let names = Names { debug: t.debug(), dev: core.dev(), func: None, pc: None };
        let lines = self.registers.lines(reference).ok_or("invalid variablesReference")?;
        Ok(lines
            .iter()
            .map(|l| {
                let mut v = json!({"name":l.label, "value":"", "variablesReference":l.opens});
                if let Some(i) = &l.item {
                    v["value"] = json!(self.show_register(core, i));
                    // a variable of the same name is what Watch would show
                    if names.means_register(&i.name) {
                        v["evaluateName"] = json!(i.name);
                    }
                }
                v
            })
            .collect())
    }
    fn show_register(&self, core: &dyn Core, i: &Item) -> String {
        match core.data_places(i, None) {
            Ok(p) => self.registers.show(i, &core.read_bytes(&p)),
            Err(e) => format!("({e})"),
        }
    }
    /// Write `text` to the register or field `name` under `reference`, as the program would.
    fn set_register(&mut self, reference: u64, name: &str, text: &str) -> Result<Value, String> {
        let i = self.find(reference, name)?;
        let core = self.stopped()?.core();
        let places = core.data_places(&i, None)?;
        // PCL alone, or in PC or PCLAT: writing it is a jump
        if ["PCL", "PCH"].iter().filter_map(|n| core.dev().find_sfr(n)).any(|s| places.contains(&s.addr)) {
            return Err("the program counter cannot be set here".into());
        }
        let new = regs::encode(text, i.bits, &core.read_bytes(&places))?;
        self.target.as_mut().ok_or("launch a program first")?.write_register(&places, &new);
        let opens = if i.sfr { self.registers.opens(&i.name) } else { 0 };
        Ok(json!({"value":self.show_register(self.target()?.core(), &i), "variablesReference":opens}))
    }
    /// `expression` in stack frame `a.frameId` (default: the innermost), with that frame's number counted from 0.
    fn compile(&self, expression: &str, a: &Value) -> Result<(Expr, usize), String> {
        let t = self.stopped()?;
        let frame = a["frameId"].as_u64().unwrap_or(1);
        if frame == 0 || frame > 1 + t.sites().len() as u64 {
            return Err("invalid frameId".into());
        }
        let frame = frame as usize - 1;
        let func = t.frames().get(frame).and_then(|f| f.func);
        Ok((Expr::compile(expression, &Names { debug: t.debug(), dev: t.core().dev(), func, pc: t.frame_pc(frame) })?, frame))
    }
    /// The variable an expression names, at its address.
    fn expression_item(&self, expression: &str, a: &Value) -> Result<Item, String> {
        let (e, frame) = self.compile(expression, a)?;
        let now = Now { core: self.target()?.core(), frame };
        let i = e.item(&now)?.ok_or("not a variable")?;
        let base = now.base(&i);
        Ok(at_address(i, base))
    }
    /// The global variable or register that `name` means wherever the program is.
    fn global(&self, name: &str) -> Result<Item, String> {
        let t = self.target()?;
        let e = Expr::compile(name, &Names { debug: t.debug(), dev: t.core().dev(), func: None, pc: None })?;
        let now = Now { core: t.core(), frame: 0 };
        let i = e.item(&now)?.ok_or("not a variable")?;
        Ok(at_address(i, None))
    }
    /// The name that finds the global or register `v`, which `watched` says is at `place`, again in another session. That of a
    /// `static` has its file: another file may have one of the same name, or get one in the next build.
    fn lasting_name(&self, v: &Item, place: (u32, u32, u8)) -> Option<String> {
        let d = self.target().ok()?.debug();
        let mut statics = d.vars.iter().filter(|g| g.scope.is_none() && g.file_static && !g.rom && (g.addr..g.addr + g.bytes).contains(&place.0));
        let with_file = statics.find_map(|g| {
            let rest = v.name.strip_prefix(&g.name)?;
            (rest.is_empty() || rest.starts_with(['.', '['])).then(|| d.full_name(g) + rest)
        });
        let name = with_file.unwrap_or_else(|| v.name.clone());
        self.global(&name).and_then(|g| self.watched(&g)).is_ok_and(|w| w == place).then_some(name)
    }
    /// What a data breakpoint on `v` watches: the address, the number of bytes, and the bits when it is only some of one byte.
    fn watched(&self, v: &Item) -> Result<(u32, u32, u8), String> {
        let p = self.target()?.core().data_places(v, None)?;
        if p.windows(2).any(|w| w[1] != w[0] + 1) {
            return Err("the variable crosses a memory bank".to_string());
        }
        Ok(match (&v.ty.form, v.bits) {
            (Form::Bit { bit }, _) => (p[0], 1, 1 << (bit & 7)),
            (_, Some((lsb, width))) if width > 0 && lsb % 8 + width <= 8 && lsb / 8 < v.ty.bytes => (p[0] + lsb / 8, 1, (((1u32 << width) - 1) << (lsb % 8)) as u8),
            _ => (p[0], v.ty.bytes, 0xFF),
        })
    }
    fn launch(&mut self, a: &Value) -> Result<Value, String> {
        if self.target.is_some() {
            return Err("disconnect before launching another program".into());
        }
        let cwd = a["cwd"]
            .as_str()
            .map(PathBuf::from)
            .unwrap_or(std::env::current_dir().map_err(|e| e.to_string())?);
        let program = path(string(a, "program")?, &cwd);
        let elf = if program.extension().is_some_and(|e| e.eq_ignore_ascii_case("elf")) {
            Some(program.clone())
        } else {
            picsim::debuginfo::elf_for(&program)
        };
        let hex = picsim::lines::program_hex(&program)?;
        let detected = elf
            .as_ref()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| picsim::debuginfo::device_of(&b));
        let listed = picsim::cofinfo::device_of_listing(&program);
        let part = a["device"]
            .as_str()
            .or(detected.as_deref())
            .or(listed.as_deref())
            .ok_or("device is required without a device-tagged ELF")?;
        if part.contains(['/', '\\']) || part.contains("..") {
            return Err("invalid device name".into());
        }
        let root = a["devices"]
            .as_str()
            .map(|s| path(s, &cwd))
            .unwrap_or_else(|| {
                devdesc::devices_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../devices"))
            });
        let dev = device(part, &root)?;
        let mut t = if dev.device.family == "pic18" {
            Target::P18(Machine::new(dev)?)
        } else if dev.device.family == "dspic33" {
            Target::Ds(MachineDs::new(dev)?)
        } else {
            Target::P16(Machine16::new(dev)?)
        };
        let text = std::fs::read_to_string(&hex).map_err(|e| format!("{}: {e}", hex.display()))?;
        target!(&mut t, m, m.load_hex(&text))?;
        let asm = a["asm"]
            .as_str()
            .map(|s| path(s, &cwd))
            .unwrap_or_else(|| hex.with_extension("S"));
        if let Ok(text) = std::fs::read_to_string(asm) {
            target!(&mut t, m, m.load_symbols_from_asm(&text));
        }
        if let Some(elf) = elf {
            target!(&mut t, m, m.load_elf(&elf))?;
        } else if let Some(cof) = picsim::cofinfo::cof_for(&hex) {
            target!(&mut t, m, m.load_cof(&cof))?;
        }
        if let Some(stim) = a["stimulus"].as_str() {
            let stim = path(stim, &cwd);
            let named = |e: String| format!("stimulus file {}: {e}", stim.display());
            let text = std::fs::read_to_string(&stim).map_err(|e| named(e.to_string()))?;
            target!(&mut t, m, m.load_stimulus(&text)).map_err(named)?;
        }
        self.registers = Registers::new(t.core().dev());
        self.target = Some(t);
        self.stop_on_entry = a["stopOnEntry"].as_bool().unwrap_or(true);
        self.configured = false;
        Ok(json!({}))
    }
    fn request(&mut self, command: &str, a: &Value) -> Result<Value, String> {
        if command != "initialize" && !self.initialized {
            return Err("initialize must be first".into());
        }
        match command {
            "initialize" => {
                if self.initialized {
                    return Err("already initialized".into());
                }
                if a["linesStartAt1"] == false
                    || a["columnsStartAt1"] == false
                    || a["pathFormat"].as_str().is_some_and(|s| s != "path")
                {
                    return Err("use one-based lines/columns and native paths".into());
                }
                self.initialized = true;
                Ok(
                    json!({"supportsConfigurationDoneRequest":true, "supportsSteppingGranularity":true,
                          "supportsInstructionBreakpoints":true, "supportsEvaluateForHovers":true,
                          "supportsTerminateRequest":true, "supportsLoadedSourcesRequest":true,
                          "supportsSetVariable":true, "supportsDataBreakpoints":true, "supportsConditionalBreakpoints":true,
                          "supportsHitConditionalBreakpoints":true, "supportsLogPoints":true}),
                )
            }
            "launch" => self.launch(a),
            "setBreakpoints" => {
                let t = self.target()?;
                let requested = PathBuf::from(string(&a["source"], "path")?);
                // both names from the same folder: one that is not there stays as it is written, and must still be the same
                let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
                let file = path(&requested.to_string_lossy(), &cwd);
                let actual = t
                    .debug()
                    .lines
                    .files
                    .iter()
                    .find(|p| path(&p.to_string_lossy(), &cwd) == file)
                    .cloned()
                    .unwrap_or(file.clone());
                let mut addresses = Vec::new();
                let mut replies = Vec::new();
                for bp in a["breakpoints"]
                    .as_array()
                    .ok_or("breakpoints must be an array")?
                {
                    let line = bp["line"]
                        .as_u64()
                        .and_then(|n| u32::try_from(n).ok())
                        .unwrap_or(0);
                    let point = t
                        .debug()
                        .lines
                        .first_addr(&actual, line)
                        .ok_or_else(|| "no code for this source line; build with -g".to_string())
                        .and_then(|addr| code_point(t, addr, bp));
                    replies.push(json!({"verified":point.is_ok(), "line":line, "source":source(&actual),
                        "message":point.as_ref().err().cloned().unwrap_or_default()}));
                    addresses.extend(point);
                }
                keep_counts(&mut addresses, self.points.source.get(&file).map_or(&[], Vec::as_slice));
                self.points.source.insert(file, addresses);
                self.rebuild_bps();
                Ok(json!({"breakpoints":replies}))
            }
            "setInstructionBreakpoints" => {
                let t = self.target()?;
                let limit = t.core().prog().len() as u64 / if matches!(t, Target::P16(_)) { 2 } else if matches!(t, Target::Ds(_)) { 2 } else { 1 };
                let mut addresses = Vec::new();
                let mut replies = Vec::new();
                for bp in a["breakpoints"]
                    .as_array()
                    .ok_or("breakpoints must be an array")?
                {
                    let addr = address(&bp["instructionReference"])
                        .ok()
                        .and_then(|n| (n as i64).checked_add(bp["offset"].as_i64().unwrap_or(0)))
                        .filter(|n| *n >= 0 && (*n as u64) < limit)
                        .map(|n| n as u32);
                    let point = addr
                        .filter(|n| matches!(t, Target::P16(_)) || n % 2 == 0)
                        .ok_or_else(|| "not the address of an instruction".to_string())
                        .and_then(|n| code_point(t, n, bp));
                    replies.push(json!({"verified":point.is_ok(), "instructionReference":addr.map(|n| format!("0x{n:X}")),
                        "message":point.as_ref().err().cloned().unwrap_or_default()}));
                    addresses.extend(point);
                }
                keep_counts(&mut addresses, &self.points.instruction);
                self.points.instruction = addresses;
                self.rebuild_bps();
                Ok(json!({"breakpoints":replies}))
            }
            "setExceptionBreakpoints" => Ok(json!({"breakpoints":[]})),
            "configurationDone" => {
                self.target()?;
                if self.configured {
                    return Err("already configured".into());
                }
                self.configured = true;
                Ok(json!({}))
            }
            "threads" => {
                self.target()?;
                Ok(json!({"threads":[{"id":1,"name":"PIC core"}]}))
            }
            "stackTrace" => {
                let t = self.stopped()?;
                let pcs: Vec<u32> = std::iter::once(t.pc()).chain(t.sites()).collect();
                let start = a["startFrame"].as_u64().unwrap_or(0) as usize;
                let count = a["levels"]
                    .as_u64()
                    .filter(|n| *n != 0)
                    .unwrap_or(pcs.len() as u64) as usize;
                let frames: Vec<Value> = pcs.iter().enumerate().skip(start).take(count).map(|(i, &pc)| {
                    let d = t.debug();
                    let mut f = json!({"id":i+1,"name":d.func_at(pc).map(|n| d.func_label(n)).unwrap_or(format!("0x{pc:X}")), "line":1,"column":1,"instructionPointerReference":format!("0x{pc:X}")});
                    if let Some((file, line)) = d.lines.lookup(pc) { f["source"] = source(file); f["line"] = json!(line); }
                    f
                }).collect();
                Ok(json!({"stackFrames":frames, "totalFrames":pcs.len()}))
            }
            "scopes" => {
                let t = self.stopped()?;
                let id = a["frameId"].as_u64().ok_or("frameId required")?;
                if id == 0 || id > 1 + t.sites().len() as u64 {
                    return Err("invalid frameId".into());
                }
                Ok(
                    json!({"scopes":[{"name":"Locals", "presentationHint":"locals", "variablesReference":id*2, "expensive":false},
                                     {"name":"Globals", "presentationHint":"globals", "variablesReference":id*2+1, "expensive":false},
                                     {"name":"Registers", "presentationHint":"registers", "variablesReference":REGS, "expensive":true}]}),
                )
            }
            "variables" => {
                self.stopped()?;
                let reference = a["variablesReference"]
                    .as_u64()
                    .ok_or("variablesReference required")?;
                if reference >= REGS {
                    return Ok(json!({"variables":self.register_lines(reference)?}));
                }
                let items = if let Some(n) = reference.checked_sub(NODES) {
                    let of = self.nodes.get(n as usize).ok_or("invalid variablesReference")?;
                    // the editor opens a long array a piece at a time
                    let indexed = matches!(of.ty.form, Form::Array { .. });
                    let wanted = a["filter"].as_str().is_none_or(|f| (f == "indexed") == indexed);
                    let start = a["start"].as_u64().unwrap_or(0) as usize;
                    let count = a["count"].as_u64().filter(|n| *n != 0).map_or(usize::MAX, |n| n as usize);
                    let end = if wanted { of.parts().min(start.saturating_add(count)) } else { 0 };
                    (start..end).filter_map(|n| of.part(n)).collect()
                } else {
                    self.scope(reference)?
                };
                let core = self.target()?.core();
                let (d, view) = (core.debug(), core.view());
                let (mem, rom) = (d.data_view(&view), d.rom_image(core.prog()));
                let shown: Vec<_> = items.into_iter().map(|(l, i)| (l, d.show_item(&i, &mem, &rom, None), i)).collect();
                let variables: Vec<Value> = shown
                    .into_iter()
                    .map(|(label, text, item)| {
                        let mut v = self.entry(item, text);
                        v["name"] = json!(label);
                        v
                    })
                    .collect();
                Ok(json!({"variables":variables}))
            }
            "setVariable" => {
                let reference = a["variablesReference"].as_u64().ok_or("variablesReference required")?;
                let t = self.stopped()?;
                if reference >= REGS {
                    return self.set_register(reference, string(a, "name")?, string(a, "value")?);
                }
                let v = self.find(reference, string(a, "name")?)?;
                if v.bits.is_some() {
                    return Err("a bit-field cannot be set".into());
                }
                let places = t.core().data_places(&v, None)?;
                if matches!(t, Target::Ds(_)) && places.iter().any(|&p| p >= 0x8000) {
                    return Err("a constant in program memory cannot be changed".into()); // seen through DSRPAG: a write does nothing
                }
                let new = v.ty.encode(string(a, "value")?, &t.core().read_bytes(&places))?;
                self.target.as_mut().ok_or("launch a program first")?.write_bytes(&places, &new);
                let text = Now { core: self.target()?.core(), frame: 0 }.show(&v);
                Ok(self.entry(v, text))
            }
            "dataBreakpointInfo" => {
                self.stopped()?;
                let name = string(a, "name")?;
                let found = match a["variablesReference"].as_u64().filter(|r| *r > 0) {
                    Some(r) => self.find(r, name),
                    None => self.expression_item(name, a),
                };
                Ok(match found.and_then(|v| Ok((self.watched(&v)?, v))) {
                    Ok(((at, len, mask), v)) => {
                        // A global or a register goes by its name: the editor keeps the breakpoint for the next session, also of a
                        // program built again, where the variable may be elsewhere. A local's address means something only now.
                        let lasting = self.lasting_name(&v, (at, len, mask));
                        let id = lasting.as_ref().map_or_else(|| format!("{at:x}:{len}:{mask:x}"), |n| format!("={n}"));
                        json!({"dataId":id, "description":v.name, "accessTypes":["write"], "canPersist":lasting.is_some()})
                    }
                    Err(e) => json!({"dataId":Value::Null, "description":e}),
                })
            }
            "setDataBreakpoints" => {
                let t = self.stopped()?;
                let size = t.core().mem().len() as u32;
                // its condition may use the locals there are now, at the addresses they have now, as the watch itself does
                let here = t.frames();
                let here = here.first();
                let names = Names { debug: t.debug(), dev: t.core().dev(), func: here.and_then(|f| f.func), pc: Some(t.pc()) };
                let base = here.and_then(|f| f.base);
                let mut points: Vec<DataPoint> = Vec::new();
                let mut out = Vec::new();
                for b in a["breakpoints"].as_array().ok_or("breakpoints required")? {
                    let parsed = if b["accessType"].as_str().is_some_and(|t| t != "write") {
                        Err("only write access can be watched".to_string())
                    } else {
                        let id = b["dataId"].as_str().unwrap_or("");
                        match id.strip_prefix('=') {
                            Some(name) => self.global(name).and_then(|v| self.watched(&v)),
                            None => parse_data_id(id, size),
                        }
                    };
                    let point = parsed.and_then(|(addr, len, mask)| {
                        // One that was there stays as it is, with its count: the editor sends the whole list again whenever one
                        // changes, from wherever the program is then, and there its names may mean something else.
                        let was = self.points.data.iter().find(|o| (o.addr, o.len, o.mask) == (addr, len, mask) && o.gate.is_of(b));
                        let gate = match was {
                            Some(o) => o.gate.clone(),
                            None => Gate::new(b, &names).and_then(|g| g.freeze(base)).map_err(|e| match names.func {
                                None => format!("{e}; no routine is active here: set a condition on a local again when its routine is"),
                                Some(_) => e,
                            })?,
                        };
                        Ok(DataPoint { addr, len, mask, gate })
                    });
                    out.push(match &point {
                        Ok(_) => json!({"verified":true}),
                        Err(e) => json!({"verified":false, "message":e}),
                    });
                    points.extend(point);
                }
                let mut bytes: Vec<u32> = points.iter().filter(|p| p.mask == 0xFF).flat_map(|p| p.addr..p.addr + p.len).collect();
                let mut bits: Vec<(u32, u8)> = points.iter().filter(|p| p.mask != 0xFF).map(|p| (p.addr, p.mask)).collect();
                bytes.sort_unstable();
                bytes.dedup();
                bits.sort_unstable();
                bits.dedup();
                self.points.data = points;
                let d = self.target.as_mut().ok_or("launch a program first")?.debugger();
                d.watchpoints = bytes;
                d.bit_watch = bits;
                Ok(json!({"breakpoints":out}))
            }
            "evaluate" => {
                let t = self.stopped()?;
                let expr = string(a, "expression")?;
                let (e, frame) = self.compile(expr, a)?;
                if e.is_pc() {
                    return Ok(json!({"result":format!("0x{:X}",t.pc()), "variablesReference":0}));
                }
                if e.is_cycles() {
                    return Ok(json!({"result":t.cycles().to_string(), "variablesReference":0}));
                }
                let now = Now { core: t.core(), frame };
                if let Some(i) = e.item(&now)? {
                    let text = now.show(&i);
                    let opens = if i.sfr { self.registers.opens(&i.name) } else { 0 };
                    let i = at_address(i.clone(), now.base(&i));
                    let mut v = self.entry(i, String::new());
                    if opens != 0 {
                        v["variablesReference"] = json!(opens); // into its bit fields
                    }
                    v["result"] = json!(text);
                    if let Some(o) = v.as_object_mut() {
                        o.remove("value"); // that is what a variable calls it
                    }
                    return Ok(v);
                }
                let text = match e.eval(&now)? {
                    picsim::expr::Value::Int(v) if v >= 0 => format!("{v} (0x{v:X})"),
                    v => v.to_string(),
                };
                Ok(json!({"result":text, "variablesReference":0}))
            }
            "loadedSources" => {
                let t = self.target()?;
                Ok(
                    json!({"sources":t.debug().lines.source_files().iter().map(|p| source(p)).collect::<Vec<_>>()}),
                )
            }
            "continue" | "next" | "stepIn" | "stepOut" => {
                let t = self.stopped()?;
                if !self.configured {
                    return Err("configurationDone required".into());
                }
                let run = if command == "continue" {
                    Running::Continue { start: Some(false) }
                } else if command == "next"
                    && (a["granularity"] == "instruction" || t.debug().lines.is_empty())
                {
                    Running::Over { depth: t.depth() }
                } else if command == "stepIn"
                    && (a["granularity"] == "instruction" || t.debug().lines.is_empty())
                {
                    Running::Instruction
                } else {
                    Running::Line(t.begin(command == "next", command == "stepOut"))
                };
                self.running = Some(run);
                self.nodes.clear(); // what was shown is only good while the program is stopped
                Ok(json!({"allThreadsContinued":true}))
            }
            "pause" => {
                self.target()?;
                self.running = None;
                Ok(json!({}))
            }
            "disconnect" | "terminate" => {
                self.running = None;
                Ok(json!({}))
            }
            _ => Err(format!("unsupported request: {command}")),
        }
    }
    /// Put the notes that are new into the Debug Console, and when the program has `stopped` also the registers without a model that
    /// it used since the last stop.
    fn tell(&mut self, stopped: bool) {
        let Some(core) = self.target.as_ref().map(Target::core) else { return };
        // looked at after every batch of instructions; a note can also go away, so their number tells nothing
        let new: Vec<String> = core.notes().iter().filter(|n| !self.told.contains(*n)).cloned().collect();
        for n in new {
            self.points.output.push(json!({"category":"console", "output":format!("note: {n}\n")}));
            self.told.insert(n);
        }
        if stopped {
            let new: Vec<&str> = core.unmodelled().iter().filter(|n| self.told.insert((*n).clone())).map(String::as_str).collect();
            if !new.is_empty() {
                self.points.output.push(json!({"category":"console", "output":format!("note: unmodelled SFRs touched: {}\n", new.join(" "))}));
            }
        }
    }
    fn advance(&mut self) -> Option<(&'static str, String)> {
        let run = self.running.as_mut()?;
        let t = self.target.as_mut()?;
        let points = &mut self.points;
        points.why.clear();
        let result = match run {
            // an instruction step ends after one instruction: only a watch or a breakpoint there is worth telling
            Running::Instruction => Some(t.step_to(points).filter(|s| matches!(s, Stop::Watchpoint(_) | Stop::Breakpoint(_)))),
            Running::Line(s) => t.line(s, points),
            Running::Over { depth } => (0..256).find_map(|_| match t.step_to(points) {
                Some(stop) => Some(Some(stop)),
                None => (t.depth() <= *depth).then_some(None),
            }),
            Running::Continue { start } => {
                let start = start.take();
                if start.is_some() && t.ends_at(t.pc()) {
                    Some(Some(Stop::Halt))
                } else if start == Some(true) && t.breakpoint_stops(points) {
                    Some(Some(Stop::Breakpoint(t.pc())))
                } else {
                    (0..256).find_map(|_| t.step_to(points).map(Some))
                }
            }
        };
        result.map(|stop| {
            self.running = None;
            if matches!(stop, Some(Stop::Watchpoint(_))) && !t.asleep() {
                // the run goes on from here without looking at this instruction again: a breakpoint on it counts now
                t.breakpoint_stops(points);
            }
            let why = std::mem::take(&mut points.why);
            match stop {
                None => ("step", String::new()),
                Some(Stop::Breakpoint(_)) => ("breakpoint", why),
                Some(Stop::Watchpoint(_)) => ("data breakpoint", why),
                Some(s) => (
                    "pause",
                    format!("{s:?}; PC 0x{:X}, cycles {}", t.pc(), t.cycles()),
                ),
            }
        })
    }
}
/// The breakpoint `bp` of a request at program address `addr`: its expressions see the locals of the routine there.
fn code_point(t: &Target, addr: u32, bp: &Value) -> Result<CodePoint, String> {
    let names = Names { debug: t.debug(), dev: t.core().dev(), func: t.debug().func_at(addr), pc: Some(addr) };
    Gate::new(bp, &names).map(|gate| CodePoint { addr, gate })
}
fn main() {
    if std::env::args().any(|s| s == "--help" || s == "-h") {
        println!("basil-sim-dap: Debug Adapter Protocol on stdin/stdout; see docs/DAP.md");
        return;
    }
    if let Err(e) = serve() {
        eprintln!("basil-sim-dap: {e}");
        std::process::exit(2);
    }
}
fn send_output(wire: &mut Wire<impl Write>, adapter: &mut Adapter) -> Result<(), String> {
    adapter.points.output.drain(..).try_for_each(|body| wire.event("output", body)).map_err(|e| e.to_string())
}
fn serve() -> Result<(), String> {
    let (tx, rx) = mpsc::sync_channel(32);
    std::thread::spawn(move || {
        let mut input = io::BufReader::new(io::stdin());
        loop {
            match read_message(&mut input) {
                Ok(Some(v)) => {
                    if tx.send(Ok(v)).is_err() {
                        break;
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    let _ = tx.send(Err(e));
                    break;
                }
            }
        }
    });
    let mut wire = Wire {
        out: io::stdout().lock(),
        seq: 0,
    };
    let mut adapter = Adapter::default();
    let mut ended = false; // `terminated` has been sent
    loop {
        let message = if adapter.running.is_some() {
            rx.try_recv().map_err(|e| match e {
                mpsc::TryRecvError::Empty => mpsc::RecvTimeoutError::Timeout,
                _ => mpsc::RecvTimeoutError::Disconnected,
            })
        } else {
            rx.recv_timeout(Duration::from_secs(60))
        };
        match message {
            Ok(Ok(req)) => {
                if req["type"] != "request" {
                    continue;
                }
                let command = req["command"].as_str().unwrap_or("");
                let result = if ended && matches!(command, "configurationDone" | "continue" | "next" | "stepIn" | "stepOut" | "pause") {
                    Err("the session has ended".into())
                } else {
                    adapter.request(command, &req["arguments"])
                };
                let ok = result.is_ok();
                wire.response(&req, result).map_err(|e| e.to_string())?;
                if ok {
                    if matches!(command, "configurationDone" | "pause") {
                        adapter.tell(true);
                        send_output(&mut wire, &mut adapter)?;
                    }
                    match command {
                        "launch" => wire.event("initialized", json!({})),
                        "configurationDone" if adapter.stop_on_entry => wire.event("stopped", json!({"reason":"entry", "threadId":1,"allThreadsStopped":true})),
                        "configurationDone" => { adapter.nodes.clear(); adapter.running = Some(Running::Continue { start: Some(true) }); Ok(()) },
                        "pause" => wire.event("stopped", json!({"reason":"pause", "threadId":1,"allThreadsStopped":true})),
                        // the editor says `disconnect` once it has seen the end, and waits for the answer
                        "terminate" if !ended => { ended = true; wire.event("terminated", json!({})) },
                        "disconnect" => {
                            if !ended {
                                wire.event("terminated", json!({})).map_err(|e| e.to_string())?;
                            }
                            break;
                        }
                        _ => Ok(()),
                    }.map_err(|e| e.to_string())?;
                }
            }
            Ok(Err(e)) => return Err(e),
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        let was_running = adapter.running.is_some();
        let stopped = adapter.advance();
        if was_running {
            adapter.tell(stopped.is_some());
        }
        // the messages of the breakpoints passed on the way come before the stop
        send_output(&mut wire, &mut adapter)?;
        if let Some((reason, description)) = stopped {
            wire.event("stopped", json!({"reason":reason,"description":description,"threadId":1,"allThreadsStopped":true})).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn framing_counts_utf8_bytes_and_reads_consecutive_frames() {
        let mut wire = Wire {
            out: Vec::new(),
            seq: 0,
        };
        wire.event("output", json!({"output":"µ PIC"})).unwrap();
        wire.event("terminated", json!({})).unwrap();
        let mut input = io::Cursor::new(wire.out);
        assert_eq!(read_message(&mut input).unwrap().unwrap()["seq"], 1);
        assert_eq!(read_message(&mut input).unwrap().unwrap()["seq"], 2);
        assert!(read_message(&mut input).unwrap().is_none());
    }
    #[test]
    fn bad_frames_are_errors() {
        for s in [
            "Content-Length: -1\r\n\r\n",
            "Content-Length: 4194305\r\n\r\n",
            "Content-Length: 5\r\n\r\n{}",
            "X: y\r\n\r\n",
            "Content-Length: 2\r\nContent-Length: 2\r\n\r\n{}",
        ] {
            assert!(read_message(&mut io::Cursor::new(s)).is_err());
        }
    }

    /// A session on a program of `crates/picsim/tests/data`, stopped on entry.
    fn session(name: &str, part: &str) -> Adapter {
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/picsim/tests/data");
        let mut a = Adapter::default();
        a.request("initialize", &json!({})).unwrap();
        a.request("launch", &json!({"program":data.join(name).to_string_lossy(), "device":part})).unwrap();
        a.request("configurationDone", &json!({})).unwrap();
        a
    }
    const TYPES: [(&str, &str); 2] = [("xc8_types_q10.elf", "18F27Q10"), ("xc8_types_p16.elf", "16F17146")];
    fn file(a: &mut Adapter) -> Value {
        a.request("loadedSources", &json!({})).unwrap()["sources"].as_array().unwrap().iter().find(|s| s["path"].as_str().unwrap().ends_with(".c")).unwrap()["path"].clone()
    }
    fn set(a: &mut Adapter, bps: Value) -> Value {
        let path = file(a);
        a.request("setBreakpoints", &json!({"source":{"path":path}, "breakpoints":bps})).unwrap()["breakpoints"].take()
    }
    /// Give `command`, then run until the program stops; the reason, the description and the messages printed on the way.
    fn go(a: &mut Adapter, command: &str) -> (&'static str, String, Vec<String>) {
        a.request(command, &json!({"threadId":1})).unwrap();
        for _ in 0..4000 {
            if let Some((reason, why)) = a.advance() {
                return (reason, why, a.points.output.drain(..).map(|o| o["output"].as_str().unwrap().to_string()).collect());
            }
        }
        panic!("the program did not stop");
    }
    fn show(a: &mut Adapter, e: &str) -> String {
        a.request("evaluate", &json!({"expression":e})).unwrap()["result"].as_str().unwrap().to_string()
    }
    fn line(a: &mut Adapter) -> u64 {
        a.request("stackTrace", &json!({})).unwrap()["stackFrames"][0]["line"].as_u64().unwrap()
    }

    // In xc8_types_*.c line 21 is `pt.x = 7;`, 22 `pt.y = -300;`, 28 `col = GREEN;`, 35 the `pt.x++;` of the endless loop.

    #[test]
    fn a_condition_on_a_typed_variable_decides_the_stop() {
        for (name, part) in TYPES {
            let mut a = session(name, part);
            let r = set(&mut a, json!([{"line":35, "condition":"pt.x == 20 && pt.y < 0 && col == GREEN"}]));
            assert_eq!(r[0]["verified"], true, "{part}: {r}");
            assert_eq!(go(&mut a, "continue").0, "breakpoint", "{part}");
            assert_eq!(show(&mut a, "pt.x"), "20 (0x14)", "{part}");
            // the same count, 256 later: a byte variable
            let before: u64 = show(&mut a, "cycles").parse().unwrap();
            go(&mut a, "continue");
            assert_eq!(show(&mut a, "pt.x"), "20 (0x14)", "{part}");
            assert!(show(&mut a, "cycles").parse::<u64>().unwrap() > before + 256, "{part}");
        }
    }

    #[test]
    fn hit_counts_count_only_true_conditions() {
        for (name, part) in TYPES {
            let mut a = session(name, part);
            let bps = json!([{"line":35, "condition":"pt.x % 2 == 0", "hitCondition":"== 3"}]);
            set(&mut a, bps);
            go(&mut a, "continue");
            assert_eq!(show(&mut a, "pt.x"), "12 (0x0C)", "{part}: 8, 10, 12");
        }
    }

    #[test]
    fn setting_another_breakpoint_keeps_the_counts_of_the_others() {
        let mut a = session(TYPES[0].0, TYPES[0].1);
        let counted = json!({"line":35, "hitCondition":"== 5"});
        set(&mut a, json!([counted, {"line":35, "condition":"pt.x == 9"}]));
        go(&mut a, "continue");
        assert_eq!(show(&mut a, "pt.x"), "9 (0x09)");
        set(&mut a, json!([counted, {"line":21}]));
        go(&mut a, "continue");
        assert_eq!(show(&mut a, "pt.x"), "11 (0x0B)", "7, 8 and 9 were counted before");
    }

    #[test]
    fn a_log_message_prints_and_does_not_stop() {
        for (name, part) in TYPES {
            let mut a = session(name, part);
            let r = set(&mut a, json!([{"line":35, "logMessage":"x={pt.x} y={pt.y,x} {col} {sh.origin}", "hitCondition":"<= 2"}, {"line":35, "condition":"pt.x == 11"}]));
            assert!(r[0]["verified"] == true && r[1]["verified"] == true, "{r}");
            let (reason, _, out) = go(&mut a, "continue");
            assert_eq!(reason, "breakpoint", "{part}");
            let want = |x: u8| format!("x={x} y=0xFED4 GREEN (5) {{x = 3 (0x03), y = 0 (0x0000)}}\n");
            assert_eq!(out, [want(7), want(8)], "{part}");
        }
    }

    #[test]
    fn mistakes_leave_the_breakpoint_unset_with_the_reason() {
        let mut a = session(TYPES[0].0, TYPES[0].1);
        let r = set(&mut a, json!([{"line":35, "condition":"nosuch == 1"}, {"line":35, "hitCondition":"often"}, {"line":35, "logMessage":"{pt.q}"}, {"line":4000}]));
        for (n, want) in ["unknown name nosuch", "hit count", "no member q", "no code for this source line"].iter().enumerate() {
            assert!(r[n]["verified"] == false && r[n]["message"].as_str().unwrap().contains(want), "{}", r[n]);
        }
        assert!(a.points.source.values().all(Vec::is_empty));
        let pc = show(&mut a, "pc");
        let r = a.request("setInstructionBreakpoints", &json!({"breakpoints":[{"instructionReference":pc, "condition":"1 +"}, {"instructionReference":"0x3", "condition":"1"}]})).unwrap();
        assert!(r["breakpoints"][0]["verified"] == false && r["breakpoints"][1]["verified"] == false, "{r}");
    }

    #[test]
    fn a_condition_that_cannot_be_computed_stops_and_says_so() {
        let mut a = session(TYPES[0].0, TYPES[0].1);
        set(&mut a, json!([{"line":35, "condition":"100 / (pt.x - 9) == 1000"}]));
        let (reason, why, _) = go(&mut a, "continue");
        assert!(reason == "breakpoint" && why.contains("division by zero"), "{why}");
        assert_eq!(show(&mut a, "pt.x"), "9 (0x09)");
    }

    /// main never ends, so `__halt` lies on count(), whose loop goes back to its first instruction.
    #[test]
    fn a_program_goes_on_in_the_routine_that_lies_at_halt() {
        for (program, part) in [("halt_loop_q10.elf", "18F27Q10"), ("halt_loop_p16.elf", "16F17146")] {
            let mut a = session(program, part);
            set(&mut a, json!([{"line":9}]));
            for i in 1..5 {
                assert_eq!((go(&mut a, "continue").0, line(&mut a)), ("breakpoint", 9), "{program}, {i}");
            }
            set(&mut a, json!([]));
            for i in 0..30 {
                assert_eq!(go(&mut a, ["stepIn", "next"][i % 2]).0, "step", "{program}, {i}");
            }
            set(&mut a, json!([{"line":7}]));
            go(&mut a, "continue");
            // from the first instruction of count() itself
            set(&mut a, json!([{"line":9}]));
            assert_eq!((go(&mut a, "continue").0, line(&mut a)), ("breakpoint", 9), "{program}");
        }
    }
    #[test]
    fn a_step_ends_on_its_line_whatever_the_breakpoint_there_says() {
        for (name, part) in TYPES {
            let mut a = session(name, part);
            set(&mut a, json!([{"line":21}, {"line":22, "condition":"pt.x == 99"}, {"line":23, "logMessage":"passed"}]));
            go(&mut a, "continue");
            assert_eq!(line(&mut a), 21, "{part}");
            assert_eq!(go(&mut a, "next").0, "step", "{part}: the condition does not hold: the end of a step");
            assert_eq!(line(&mut a), 22, "{part}: and not a line further");
            let (reason, _, out) = go(&mut a, "next");
            assert_eq!((reason, line(&mut a), out), ("step", 23, vec!["passed\n".to_string()]), "{part}");
            let (_, _, out) = go(&mut a, "next");
            assert!(out.is_empty(), "{part}: the message is not printed again when the program goes on from there");
        }
    }

    #[test]
    fn structures_and_arrays_open_and_their_parts_can_be_set_and_watched() {
        for (name, part) in TYPES {
            let mut a = session(name, part);
            set(&mut a, json!([{"line":35}]));
            go(&mut a, "continue");
            let open = |a: &mut Adapter, r: &Value| a.request("variables", &json!({"variablesReference":r})).unwrap()["variables"].take();
            let get = |v: &Value, n: &str| v.as_array().unwrap().iter().find(|x| x["name"] == n).unwrap_or_else(|| panic!("{n} in {v}")).clone();
            let globals = open(&mut a, &json!(3));
            assert_eq!(get(&globals, "col")["variablesReference"], 0, "{part}: a number does not open");
            let sh = open(&mut a, &get(&globals, "sh")["variablesReference"]);
            let origin = open(&mut a, &get(&sh, "origin")["variablesReference"]);
            assert_eq!((get(&origin, "x")["value"].as_str(), get(&origin, "x")["evaluateName"].as_str()), (Some("3 (0x03)"), Some("sh.origin.x")), "{part}");
            let tag = get(&sh, "tag");
            assert_eq!(tag["indexedVariables"], 3, "{part}");
            assert_eq!(get(&open(&mut a, &tag["variablesReference"]), "[1]")["value"], "107 (0x6B)", "{part}");
            let some = a.request("variables", &json!({"variablesReference":tag["variablesReference"], "filter":"indexed", "start":1, "count":1})).unwrap();
            assert_eq!((some["variables"].as_array().unwrap().len(), &some["variables"][0]["name"]), (1, &json!("[1]")), "{part}");
            let named = a.request("variables", &json!({"variablesReference":tag["variablesReference"], "filter":"named"})).unwrap();
            assert_eq!(named["variables"], json!([]), "{part}");

            // change an element and a member
            let r = a.request("setVariable", &json!({"variablesReference":tag["variablesReference"], "name":"[2]", "value":"0x41"})).unwrap();
            assert_eq!(r["value"], "65 (0x41)", "{part}");
            assert_eq!(show(&mut a, "sh.tag[2]"), "65 (0x41)", "{part}");
            let pt = get(&globals, "pt")["variablesReference"].clone();
            a.request("setVariable", &json!({"variablesReference":pt, "name":"y", "value":"-2"})).unwrap();
            assert_eq!(show(&mut a, "pt.y"), "-2 (0xFFFE)", "{part}");
            let fl = get(&globals, "fl")["variablesReference"].clone();
            assert_eq!(get(&open(&mut a, &fl), "b")["value"], "2", "{part}: a bit-field");
            assert!(a.request("setVariable", &json!({"variablesReference":fl, "name":"b", "value":"1"})).unwrap_err().contains("bit-field"));

            // watch a member, with a condition on it
            let id = a.request("dataBreakpointInfo", &json!({"variablesReference":pt, "name":"x"})).unwrap()["dataId"].clone();
            let r = a.request("setDataBreakpoints", &json!({"breakpoints":[{"dataId":id, "condition":"pt.x == 40"}, {"dataId":id, "condition":"zzz"}]})).unwrap();
            assert!(r["breakpoints"][0]["verified"] == true && r["breakpoints"][1]["verified"] == false, "{r}");
            set(&mut a, json!([]));
            assert_eq!(go(&mut a, "continue").0, "data breakpoint", "{part}");
            assert_eq!(show(&mut a, "pt.x"), "40 (0x28)", "{part}");
            assert!(a.request("variables", &json!({"variablesReference":pt})).is_err(), "{part}: a reference ends when the program goes on");
        }
    }

    #[test]
    fn a_data_breakpoint_on_a_global_lasts_and_one_on_a_local_does_not() {
        for (name, part) in TYPES {
            let mut a = session(name, part);
            set(&mut a, json!([{"line":35}]));
            go(&mut a, "continue");
            let info = |a: &mut Adapter, what: Value| a.request("dataBreakpointInfo", &what).unwrap();
            let global = info(&mut a, json!({"name":"pt.x"}));
            assert_eq!((&global["dataId"], &global["canPersist"]), (&json!("=pt.x"), &json!(true)), "{part}");
            let scope = info(&mut a, json!({"variablesReference":3, "name":"pt"}));
            assert_eq!(scope["dataId"], "=pt", "{part}: from the list");
            // the same bytes, by name and by address
            for id in ["=pt.x", "=LATC", "=nosuch", "=pt.x + 1", "", "=", "zz:1:ff", "10:0:ff", "10:2:1", "ffffffff:1:ff"] {
                let r = a.request("setDataBreakpoints", &json!({"breakpoints":[{"dataId":id}]})).unwrap();
                assert_eq!(r["breakpoints"][0]["verified"], ["=pt.x", "=LATC"].contains(&id), "{part} {id}: {r}");
            }
        }
        for (name, part) in EXPRS {
            let mut a = session(name, part);
            let late = a.request("setDataBreakpoints", &json!({"breakpoints":[{"dataId":"=total", "condition":"i == 1"}]})).unwrap();
            let why = late["breakpoints"][0]["message"].as_str().unwrap_or("");
            assert!(why.contains("unknown name i") && why.contains("no routine is active"), "{part}: {late}");
            set(&mut a, json!([{"line":20}]));
            go(&mut a, "continue");
            let local = a.request("scopes", &json!({"frameId":1})).unwrap()["scopes"][0]["variablesReference"].clone();
            let first = a.request("variables", &json!({"variablesReference":local})).unwrap()["variables"][0]["name"].clone();
            let info = a.request("dataBreakpointInfo", &json!({"variablesReference":local, "name":first})).unwrap();
            assert_eq!(info["canPersist"], false, "{part}: {info}");
            assert!(info["dataId"].as_str().is_some_and(|i| !i.starts_with('=')), "{part}: {info}");
        }
    }

    #[test]
    fn a_data_breakpoint_on_a_static_goes_with_its_file() {
        for (name, part) in [("xc8_multi_q10.elf", "18F27Q10"), ("xc8_multi_p16.elf", "16F17146")] {
            let mut a = session(name, part);
            let r = a.request("setInstructionBreakpoints", &json!({"breakpoints":[]})).unwrap();
            assert_eq!(r["breakpoints"], json!([]));
            // in bump() of util.c, where `count` alone is that file's
            let util = a.target().unwrap().debug().lines.source_files().iter().find(|f| f.ends_with("xc8_multi_util.c")).unwrap().to_path_buf();
            a.request("setBreakpoints", &json!({"source":{"path":util}, "breakpoints":[{"line":15}]})).unwrap();
            go(&mut a, "continue");
            for (what, id) in [("count", "=(count@xc8_multi_util.c)"), ("count@xc8_multi_main.c", "=(count@xc8_multi_main.c)"), ("shared", "=shared")] {
                let info = a.request("dataBreakpointInfo", &json!({"name":what})).unwrap();
                assert_eq!((&info["dataId"], &info["canPersist"]), (&json!(id), &json!(true)), "{part}: {info}");
                let r = a.request("setDataBreakpoints", &json!({"breakpoints":[{"dataId":id}]})).unwrap();
                assert_eq!(r["breakpoints"][0]["verified"], true, "{part} {id}: {r}");
            }
        }
    }

    #[test]
    fn a_description_is_found_as_written_and_else_in_capitals() {
        let dir = std::env::temp_dir().join(format!("basil-sim-dap-devices-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let known = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../devices/18F27Q10.toml");
        for n in ["18F27Q10.toml", "my_part.toml"] {
            std::fs::copy(&known, dir.join(n)).unwrap();
        }
        let found = ["18F27Q10", "PIC18F27Q10", "pic18f27q10", "my_part"].map(|p| device(p, &dir).is_ok());
        let unknown = device("18F27Q11", &dir).unwrap_err();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(found, [true; 4]);
        assert!(unknown.contains("unknown device 18F27Q11"), "{unknown}");
        assert!(device("18F27Q10", &dir).unwrap_err().contains("no folder"));
    }

    #[test]
    fn a_bit_field_is_watched_on_its_own_bits() {
        for (name, part) in TYPES {
            // `fl.a = 5; fl.b = 2;`: the write of a does not stop a watch on b
            for (field, others, value) in [("fl.a", "fl.b", "5"), ("fl.b", "fl.a", "2")] {
                let mut a = session(name, part);
                let id = a.request("dataBreakpointInfo", &json!({"name":field})).unwrap()["dataId"].clone();
                a.request("setDataBreakpoints", &json!({"breakpoints":[{"dataId":id}]})).unwrap();
                assert_eq!(go(&mut a, "continue").0, "data breakpoint", "{part} {field}");
                assert!(show(&mut a, field).starts_with(value), "{part} {field} = {}", show(&mut a, field));
                assert!(field != "fl.b" || show(&mut a, others).starts_with('5'), "{part}: b is written after a");
            }
        }
    }

    #[test]
    fn expressions_in_the_watch_panel() {
        for (name, part) in TYPES {
            let mut a = session(name, part);
            set(&mut a, json!([{"line":35}]));
            go(&mut a, "continue");
            assert_eq!(show(&mut a, "pt.x + 1"), "8 (0x8)", "{part}");
            assert_eq!(show(&mut a, "uw.w == 0x1234"), "true", "{part}");
            assert_eq!(show(&mut a, "pt"), "{x = 7 (0x07), y = -300 (0xFED4)}", "{part}");
            let r = a.request("evaluate", &json!({"expression":"sh"})).unwrap();
            assert!(r["variablesReference"].as_u64().unwrap() >= NODES, "{part}: opens in the watch panel too");
            assert!(a.request("evaluate", &json!({"expression":"pt.nope"})).unwrap_err().contains("no member"), "{part}");
        }
    }

    // xc8_stack_*.c: `rec(n, tag)` recurses with its locals on the software stack; line 25 is its `if (n == 0)`, 26 its return.
    #[test]
    fn locals_of_a_recursive_routine_are_those_of_the_call_that_is_reached() {
        for (name, part) in [("xc8_stack_q10.elf", "18F27Q10"), ("xc8_stack_p16.elf", "16F17146")] {
            let mut a = session(name, part);
            let r = set(&mut a, json!([{"line":25, "logMessage":"{n} {buf[3]} {p.y}"}, {"line":25, "condition":"n == 1 && buf[0] == n && p.x == -1"}]));
            assert!(r[0]["verified"] == true && r[1]["verified"] == true, "{part}: {r}");
            let (reason, why, out) = go(&mut a, "continue");
            assert_eq!((reason, why.as_str()), ("breakpoint", ""), "{part}");
            assert!(show(&mut a, "n").starts_with("1 "), "{part}: n = {}", show(&mut a, "n"));
            let last = out.last().unwrap();
            assert!(last.starts_with("1 ") && last.ends_with(" 1001\n") && out.len() > 1, "{part}: one line for each call: {out:?}");
            // the caller's own copy
            let outer = a.request("evaluate", &json!({"expression":"n", "frameId":2})).unwrap();
            assert!(outer["result"].as_str().unwrap().starts_with("2 "), "{part}: {outer}");
            // a condition of a watch keeps the variable of the call it was set in, also when a deeper call changes the data
            let id = a.request("dataBreakpointInfo", &json!({"name":"depth_seen"})).unwrap()["dataId"].clone();
            let r = a.request("setDataBreakpoints", &json!({"breakpoints":[{"dataId":id, "condition":"n == 1"}]})).unwrap();
            assert_eq!(r["breakpoints"][0]["verified"], true, "{part}: {r}");
            set(&mut a, json!([]));
            assert_eq!(go(&mut a, "continue").0, "data breakpoint", "{part}: n is still 1 there, though the routine running now has n = 0");
            assert!(show(&mut a, "n").starts_with("0 "), "{part}");
        }
    }

    // xcdsc_frames.c: line 9 is `int s = a + b;` of add(), called for i = 0..9 with the running total; 37 calls done().
    #[test]
    fn a_dspic_program_has_conditions_messages_and_structures_too() {
        let mut a = session("xcdsc_frames.elf", "DSPIC33CK64MC105");
        let r = set(&mut a, json!([{"line":9, "condition":"b % 4 == 0", "logMessage":"{a}+{b}"}, {"line":9, "condition":"b == 9 && total == 36"}]));
        assert!(r[0]["verified"] == true && r[1]["verified"] == true, "{r}");
        let (reason, _, out) = go(&mut a, "continue");
        assert_eq!((reason, out), ("breakpoint", ["0+0\n", "6+4\n", "28+8\n"].map(String::from).to_vec()));
        set(&mut a, json!([{"line":37}]));
        go(&mut a, "continue");
        let p = a.request("evaluate", &json!({"expression":"p"})).unwrap();
        let v = a.request("variables", &json!({"variablesReference":p["variablesReference"]})).unwrap();
        let values: Vec<_> = v["variables"].as_array().unwrap().iter().map(|x| (x["name"].as_str().unwrap(), x["value"].as_str().unwrap())).collect();
        assert_eq!(values, [("x", "7 (0x0007)"), ("y", "-300 (0xFED4)")]);
        assert_eq!(show(&mut a, "squares[3] + p.x"), "23 (0x17)", "a constant in program memory");
        let sq = a.request("evaluate", &json!({"expression":"squares"})).unwrap();
        let e = a.request("setVariable", &json!({"variablesReference":sq["variablesReference"], "name":"[0]", "value":"2"})).unwrap_err();
        assert!(e.contains("program memory"), "{e}");
    }

    // exprs.c: line 20 is the body of the first loop of work(), 22 that of the second, 17 all of done(), 15 the body of leaf().
    const EXPRS: [(&str, &str); 3] = [("exprs_q10.elf", "18F27Q10"), ("exprs_p16.elf", "16F17146"), ("exprs_ds.elf", "DSPIC33CK64MC105")];

    #[test]
    fn an_expression_reads_the_program_s_variables_as_the_program_does() {
        for (name, part) in EXPRS {
            // each of these is true in the program when it reaches done()
            let holds = ["st == ERR", "st < 0 && st != BAD", "f == 0.1", "f * 2 == 0.2", "f < 0.11 && f > 0.09", "fl.a == 1 && fl.b == 3 && fl.byte == 7", "m[1][2] == 12 && m[2][3] == 23", "cycles == 10", "Not (fl.a = 0)", "(Not fl.a) == 0"];
            for e in holds {
                let mut a = session(name, part);
                let r = set(&mut a, json!([{"line":17, "condition":e}]));
                assert_eq!(r[0]["verified"], true, "{part} {e}: {r}");
                assert_eq!(go(&mut a, "continue").0, "breakpoint", "{part}: {e}");
                assert_eq!(show(&mut a, "st"), "ERR (-1)", "{part}");
            }
            let mut a = session(name, part);
            set(&mut a, json!([{"line":17, "logMessage":"{f} {cycles} {fl.a} {Not fl.a} {st}"}, {"line":17}]));
            assert_eq!(go(&mut a, "continue").2, ["0.1 10 1 0 ERR (-1)\n"], "{part}");
            // plain char is unsigned with XC8 and signed with XC-DSC
            assert_eq!(show(&mut a, "ch < 0"), if part.starts_with("DSPIC") { "true" } else { "false" }, "{part}");
        }
    }

    #[test]
    fn a_breakpoint_is_set_in_a_program_whose_source_is_not_where_it_was_built() {
        for (name, part) in EXPRS {
            // the folder it was built in, replaced by one of the same length that does not exist
            let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/picsim/tests/data");
            let mut elf = std::fs::read(data.join(name)).unwrap();
            let mut moved = 0;
            // XC-DSC writes a zero after every byte of its debug sections
            for wide in [false, true] {
                let bytes = |s: &str| s.bytes().flat_map(|b| [b, 0].into_iter().take(1 + usize::from(wide))).collect::<Vec<u8>>();
                let (was, is) = (bytes("/home/gary/apps/picsim/"), bytes("/nowhere/at/all/picsim/"));
                for i in 0..elf.len() - was.len() {
                    if elf[i..].starts_with(&was) {
                        elf[i..i + is.len()].copy_from_slice(&is);
                        moved += 1;
                    }
                }
            }
            assert!(moved > 0, "{part}");
            let dir = std::env::temp_dir().join(format!("picsim-dap-moved-{part}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(name), elf).unwrap();
            let hex = Path::new(name).with_extension("hex");
            std::fs::copy(data.join(&hex), dir.join(&hex)).unwrap();
            let mut a = session(dir.join(name).to_str().unwrap(), part);
            let _ = std::fs::remove_dir_all(&dir);
            let r = set(&mut a, json!([{"line":17}]));
            assert_eq!(r[0]["verified"], true, "{part}: {r}");
            assert_eq!(go(&mut a, "continue").0, "breakpoint", "{part}");
            assert_eq!(line(&mut a), 17, "{part}");
        }
    }

    #[test]
    fn a_condition_in_a_loop_reads_the_counter_of_that_loop() {
        for (name, part) in EXPRS {
            let mut a = session(name, part);
            let r = set(&mut a, json!([{"line":20, "condition":"i == 2"}, {"line":22, "condition":"i == 11"}]));
            assert!(r[0]["verified"] == true && r[1]["verified"] == true, "{part}: {r}");
            for (at, i) in [(20, "2 "), (22, "11 ")] {
                assert_eq!(go(&mut a, "continue").0, "breakpoint", "{part}");
                assert_eq!(line(&mut a), at, "{part}");
                assert!(show(&mut a, "i").starts_with(i), "{part}: {}", show(&mut a, "i"));
                let locals = a.request("variables", &json!({"variablesReference":2})).unwrap()["variables"].take();
                let locals: Vec<_> = locals.as_array().unwrap().iter().map(|v| (v["name"].as_str().unwrap(), v["value"].as_str().unwrap())).collect();
                assert!(locals.len() == 1 && locals[0].0 == "i" && locals[0].1.starts_with(i), "{part}: {locals:?}");
            }
        }
    }

    #[test]
    fn a_table_of_two_dimensions_and_members_without_a_name_open() {
        for (name, part) in EXPRS {
            let mut a = session(name, part);
            set(&mut a, json!([{"line":17}]));
            go(&mut a, "continue");
            let open = |a: &mut Adapter, r: &Value| a.request("variables", &json!({"variablesReference":r["variablesReference"]})).unwrap()["variables"].take();
            let m = a.request("evaluate", &json!({"expression":"m"})).unwrap();
            assert_eq!((&m["type"], &m["indexedVariables"]), (&json!("int[3][4]"), &json!(3)), "{part}");
            let row = open(&mut a, &m)[1].clone();
            assert_eq!((&row["type"], &row["evaluateName"]), (&json!("int[4]"), &json!("m[1]")), "{part}");
            a.request("setVariable", &json!({"variablesReference":row["variablesReference"], "name":"[1]", "value":"99"})).unwrap();
            assert_eq!(show(&mut a, "m"), "{{0 (0x0000), 1 (0x0001), 2 (0x0002), 3 (0x0003)}, {10 (0x000A), 99 (0x0063), 12 (0x000C), 13 (0x000D)}, {20 (0x0014), 21 (0x0015), 22 (0x0016), 23 (0x0017)}}", "{part}");
            let fl = a.request("evaluate", &json!({"expression":"fl"})).unwrap();
            assert_eq!(fl["result"], "{{a = 1, b = 3}, byte = 7 (0x07)}", "{part}");
            let parts = open(&mut a, &fl);
            assert_eq!(parts[0]["name"], "(struct)", "{part}");
            let bits = open(&mut a, &parts[0]);
            assert_eq!((&bits[1]["name"], &bits[1]["value"], &bits[1]["evaluateName"]), (&json!("b"), &json!("3"), &json!("fl.b")), "{part}");
        }
    }

    #[test]
    fn a_watch_keeps_its_condition_when_the_list_is_sent_again_from_elsewhere() {
        for (name, part) in EXPRS {
            let mut a = session(name, part);
            set(&mut a, json!([{"line":15}]));
            go(&mut a, "continue"); // in leaf(3)
            let id = a.request("dataBreakpointInfo", &json!({"name":"g"})).unwrap()["dataId"].clone();
            let bps = json!({"breakpoints":[{"dataId":id, "condition":"q == 3"}]});
            assert_eq!(a.request("setDataBreakpoints", &bps).unwrap()["breakpoints"][0]["verified"], true, "{part}");
            set(&mut a, json!([]));
            assert_eq!(go(&mut a, "continue").0, "data breakpoint", "{part}");
            assert!(show(&mut a, "g").starts_with("3 "), "{part}");
            go(&mut a, "stepOut"); // to main(), which has no q, over the second write of g: another stop there or the end of the step
            if show(&mut a, "g").starts_with("4 ") && a.request("evaluate", &json!({"expression":"q"})).is_ok() {
                go(&mut a, "stepOut");
            }
            assert!(a.request("evaluate", &json!({"expression":"q"})).is_err(), "{part}: in main()");
            let r = a.request("setDataBreakpoints", &bps).unwrap();
            assert_eq!(r["breakpoints"][0]["verified"], true, "{part}: {r}");
            let r = a.request("setDataBreakpoints", &json!({"breakpoints":[{"dataId":id, "condition":"q == 4"}]})).unwrap();
            assert!(r["breakpoints"][0]["message"].as_str().unwrap().contains("unknown name q"), "{part}: a new one is of the routine here: {r}");
        }
    }

    #[test]
    fn a_static_of_two_files_goes_by_a_name_that_finds_it() {
        for (name, part) in [("xc8_multi_q10.elf", "18F27Q10"), ("xc8_multi_p16.elf", "16F17146")] {
            let mut a = session(name, part);
            let globals = a.request("variables", &json!({"variablesReference":3})).unwrap()["variables"].take();
            let mut twice = 0;
            for v in globals.as_array().unwrap() {
                let e = v["evaluateName"].as_str().unwrap();
                let r = a.request("evaluate", &json!({"expression":e})).unwrap_or_else(|m| panic!("{part} {e}: {m}"));
                assert_eq!(r["result"], v["value"], "{part} {e}");
                assert_eq!(r["evaluateName"], v["evaluateName"], "{part}: the file stays in the name");
                twice += usize::from(e.contains('@'));
            }
            assert!(twice >= 1, "{part}: {globals}");
        }
    }

    #[test]
    fn a_breakpoint_after_sleep_counts_once_for_each_time_the_part_sleeps() {
        // SLEEP, NOP, NOP, back to SLEEP; the watchdog of an erased configuration ends each Sleep
        for (part, words, nop) in [("18F27Q10", [0x0003u16, 0, 0, 0xD7FC], 2), ("16F17146", [0x0063, 0, 0, 0x2800], 1)] {
            let mut b = vec![8u8, 0, 0, 0];
            b.extend(words.iter().flat_map(|w| w.to_le_bytes()));
            b.push(b.iter().fold(0u8, |s, x| s.wrapping_add(*x)).wrapping_neg());
            let file = std::env::temp_dir().join(format!("picsim-dap-sleep-{part}-{}.hex", std::process::id()));
            std::fs::write(&file, format!(":{}\n:00000001FF\n", b.iter().map(|x| format!("{x:02X}")).collect::<String>())).unwrap();
            let mut a = session(file.to_str().unwrap(), part);
            let _ = std::fs::remove_file(&file);
            let at = |n: u32| format!("0x{:X}", n * nop);
            a.request("setInstructionBreakpoints", &json!({"breakpoints":[{"instructionReference":at(1), "logMessage":"slept"}, {"instructionReference":at(2), "hitCondition":"3"}]})).unwrap();
            let (reason, _, out) = go(&mut a, "continue");
            assert_eq!((reason, out.len()), ("breakpoint", 3), "{part}: {out:?}");
        }
    }

    const PARTS: [(&str, &str); 3] = [("xc8_types_q10.elf", "18F27Q10"), ("xc8_types_p16.elf", "16F17146"), ("xcdsc_frames.elf", "DSPIC33CK64MC105")];
    fn open(a: &mut Adapter, reference: &Value) -> Vec<Value> {
        a.request("variables", &json!({"variablesReference":reference})).unwrap()["variables"].as_array().unwrap().clone()
    }
    fn named(v: &[Value], name: &str) -> Value {
        v.iter().find(|x| x["name"] == name).unwrap_or_else(|| panic!("no {name} in {v:?}")).clone()
    }
    /// The registers of a peripheral.
    fn group(a: &mut Adapter, name: &str) -> (Value, Vec<Value>) {
        let scopes = a.request("scopes", &json!({"frameId":1})).unwrap();
        let s = &scopes["scopes"][2];
        assert_eq!((&s["name"], &s["presentationHint"], &s["expensive"]), (&json!("Registers"), &json!("registers"), &json!(true)));
        let all = open(a, &s["variablesReference"]);
        let r = named(&all, name)["variablesReference"].clone();
        let v = open(a, &r);
        (r, v)
    }
    fn put(a: &mut Adapter, reference: &Value, name: &str, value: &str) -> Result<Value, String> {
        a.request("setVariable", &json!({"variablesReference":reference, "name":name, "value":value}))
    }

    #[test]
    fn registers_open_by_peripheral_into_their_fields() {
        for (name, part) in PARTS {
            let mut a = session(name, part);
            let (r, regs) = group(&mut a, "Port C");
            let tris = named(&regs, "TRISC");
            assert_eq!(tris["evaluateName"], "TRISC", "{part}");
            // every register shows the value that Watch gives for the name
            let all = a.request("scopes", &json!({"frameId":1})).unwrap()["scopes"][2]["variablesReference"].clone();
            for g in open(&mut a, &all) {
                assert!(g["evaluateName"].is_null() && g["variablesReference"].as_u64() >= Some(REGS), "{g}");
                for x in open(&mut a, &g["variablesReference"]) {
                    let e = x["evaluateName"].as_str().unwrap();
                    let first = x["value"].as_str().unwrap().split(' ').next().unwrap().to_string();
                    let watch = a.request("evaluate", &json!({"expression":e})).unwrap();
                    if e != "PC" {
                        assert!(watch["result"].as_str().unwrap().contains(&first), "{part} {e}: {first}, {watch}");
                        assert_eq!(watch["variablesReference"], x["variablesReference"], "{part} {e}");
                    }
                    // the fields of a few of them: each evaluation reads the whole memory
                    if x["variablesReference"] != 0 && ["CPU", "Timer 1", "Port C"].iter().any(|n| g["name"] == *n) {
                        for f in open(&mut a, &x["variablesReference"]) {
                            let e = f["evaluateName"].as_str().unwrap();
                            let first = f["value"].as_str().unwrap().split(' ').next().unwrap().to_string();
                            if f["name"] != "PCL" && f["name"] != "PCH" {
                                assert!(show(&mut a, e).contains(&first), "{part} {e}: {first}");
                            }
                        }
                    }
                }
            }
            // a register, then one of its bits
            assert_eq!(put(&mut a, &r, "LATC", "0x05").unwrap()["value"], "0x05 LATC2 LATC0".replace("0x05", if part.starts_with("DS") { "0x0005" } else { "0x05" }), "{part}");
            let lat = put(&mut a, &r, "LATC", "0").unwrap()["variablesReference"].clone();
            assert_eq!(put(&mut a, &lat, "LATC1", "1").unwrap(), json!({"value":"1", "variablesReference":0}), "{part}");
            assert_eq!(show(&mut a, "LATC"), if part.starts_with("DS") { "2 (0x0002)" } else { "2 (0x02)" }, "{part}");
            for (r, name, value, why) in [(&r, "LATC", "0x10000", "does not fit"), (&lat, "LATC1", "2", "does not fit"), (&r, "LATC", "x", "not a number"), (&r, "LATQ", "1", "unknown register")] {
                let e = put(&mut a, r, name, value).unwrap_err();
                assert!(e.contains(why), "{part}: {e}");
            }
            // a bit of a register can be watched
            let id = a.request("dataBreakpointInfo", &json!({"variablesReference":lat, "name":"LATC1"})).unwrap();
            assert_eq!((&id["dataId"], &id["canPersist"]), (&json!("=LATC.LATC1"), &json!(true)), "{part}");
            // the list says nothing while the program runs; its references are good again afterwards
            a.request("continue", &json!({"threadId":1})).unwrap();
            assert_eq!(a.request("variables", &json!({"variablesReference":r})).unwrap_err(), "notStopped");
            assert_eq!(put(&mut a, &r, "LATC", "0").unwrap_err(), "notStopped");
            a.request("pause", &json!({})).unwrap();
            assert!(!open(&mut a, &r).is_empty(), "{part}");
            assert!(a.request("variables", &json!({"variablesReference":REGS + 100_000})).is_err());
        }
    }

    #[test]
    fn a_timer_is_set_as_a_whole_and_counts_on() {
        for (name, part) in PARTS {
            let mut a = session(name, part);
            let (r, regs) = group(&mut a, "Timer 1");
            let con = named(&regs, "T1CON")["variablesReference"].clone();
            if part.starts_with("DS") {
                put(&mut a, &r, "PR1", "0xFFFF").unwrap();
                put(&mut a, &con, "TON", "1").unwrap();
            } else {
                put(&mut a, &r, "T1CLK", "1").unwrap(); // Fosc/4
                put(&mut a, &con, "RD16", "1").unwrap(); // TMR1H is a buffer, written with TMR1L
                put(&mut a, &con, "ON", "1").unwrap();
            }
            assert_eq!(put(&mut a, &r, "TMR1", "0x12F0").unwrap()["value"], "0x12F0 (4848)", "{part}");
            assert!(named(&open(&mut a, &r), "T1CON")["value"].as_str().unwrap().contains("ON"), "{part}");
            let from: u64 = show(&mut a, "cycles").parse().unwrap();
            for _ in 0..12 {
                a.request("next", &json!({"threadId":1, "granularity":"instruction"})).unwrap();
                while a.advance().is_none() {}
            }
            let ran = show(&mut a, "cycles").parse::<u64>().unwrap() - from;
            let now = u64::from_str_radix(&named(&open(&mut a, &r), "TMR1")["value"].as_str().unwrap()[2..6], 16).unwrap();
            assert!(ran >= 12 && now.abs_diff(0x12F0 + ran) <= 2, "{part}: {now:X} after {ran} cycles");
            assert_eq!(show(&mut a, "TMR1 > 0x12F0"), "true", "{part}: TMR1 in an expression");
            assert!(show(&mut a, "TMR1").contains(&format!("(0x{now:04X})")), "{part}: {} in Watch", show(&mut a, "TMR1"));
        }
    }

    #[test]
    fn a_register_set_by_hand_is_not_told_as_the_program_s() {
        let mut a = session("xc8_types_q10.elf", "18F27Q10");
        let Some(Target::P18(m)) = &mut a.target else { panic!() };
        let clkrcon = m.dev.find_sfr("CLKRCON").unwrap().addr; // no model
        a.target.as_mut().unwrap().write_bytes(&[clkrcon], &[0x80]);
        a.tell(true);
        assert!(!a.points.output.iter().any(|o| o.to_string().contains("CLKRCON")), "{:?}", a.points.output);
        // the program uses it: now it is told
        let Some(Target::P18(m)) = &mut a.target else { panic!() };
        m.cpu.write(clkrcon, 0);
        a.tell(true);
        assert!(a.points.output.iter().any(|o| o.to_string().contains("CLKRCON")), "{:?}", a.points.output);
    }

    #[test]
    fn a_note_that_comes_as_another_goes_is_told_at_once() {
        let mut a = session("xc8_types_q10.elf", "18F27Q10");
        let notes = |a: &mut Adapter, old: &str, new: &str| {
            let Some(Target::P18(m)) = &mut a.target else { panic!() };
            m.cpu.notes.remove(old);
            m.cpu.notes.insert(new.into());
            a.points.output.clear();
            a.tell(false);
            a.points.output.iter().map(Value::to_string).collect::<String>()
        };
        assert!(notes(&mut a, "", "first").contains("first"));
        let told = notes(&mut a, "first", "second");
        assert!(told.contains("second") && !told.contains("first"), "{told}");
        assert_eq!(notes(&mut a, "second", "first"), "", "told before");
    }

    #[test]
    fn the_program_counter_is_shown_and_not_set() {
        for (name, part, outer, inner) in [("xc8_types_q10.elf", "18F27Q10", "PCLAT", "PCL"), ("xc8_types_p16.elf", "16F17146", "PCL", ""), ("xcdsc_frames.elf", "DSPIC33CK64MC105", "PC", "PCH")] {
            let mut a = session(name, part);
            let pc = show(&mut a, "pc");
            let (r, regs) = group(&mut a, "CPU");
            assert!(put(&mut a, &r, outer, "0x20").unwrap_err().contains("program counter"), "{part}");
            if !inner.is_empty() {
                let r = named(&regs, outer)["variablesReference"].clone();
                assert!(put(&mut a, &r, inner, "0x20").unwrap_err().contains("program counter"), "{part}");
            }
            assert_eq!(show(&mut a, "pc"), pc, "{part}");
        }
    }

    #[test]
    fn a_register_that_a_variable_hides_is_not_offered_to_watch() {
        for (name, part) in TYPES {
            let mut a = session(name, part);
            let rename = |a: &mut Adapter, to: &str| {
                let d = target!(a.target.as_mut().unwrap(), m, &mut m.debug);
                d.vars.iter_mut().find(|v| v.name == "col" || v.name == "status").unwrap().name = to.into();
            };
            let fields = |a: &mut Adapter| {
                let status = named(&group(a, "CPU").1, "STATUS");
                let z = named(&open(a, &status["variablesReference"]), "Z");
                (status, z)
            };
            let (status, z) = fields(&mut a);
            assert_eq!((&status["evaluateName"], &z["evaluateName"]), (&json!("STATUS"), &json!("STATUS.Z")), "{part}");
            rename(&mut a, "status");
            let (hidden, bit) = fields(&mut a);
            assert!(hidden["evaluateName"].is_null() && bit["evaluateName"].is_null(), "{part}: {hidden} {bit}");
            assert_eq!(hidden["value"], status["value"], "{part}: the register itself is still shown");
            rename(&mut a, "col");
            assert_eq!(fields(&mut a).0["evaluateName"], "STATUS", "{part}");
        }
    }
}
