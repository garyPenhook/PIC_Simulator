//! The Registers scope: the part's registers by peripheral, each with its bit fields. The tree is the same for the whole session, so
//! its references stay good; only the values are read anew.

use devdesc::{Device, Entry, Sfr};
use picsim::debuginfo::{Item, Place, Ty};
use std::collections::HashMap;

/// `variablesReference` of the scope; those of its groups and registers follow. The references of the variables are all below.
pub const REGS: u64 = 1 << 30;

/// A line of the tree.
pub struct Line {
    pub label: String,
    /// The register or field; `None` for a peripheral.
    pub item: Option<Item>,
    /// The reference it opens with, or 0.
    pub opens: u64,
}

#[derive(Default)]
pub struct Registers {
    nodes: Vec<Vec<Line>>,
    by_name: HashMap<String, u64>,
}

impl Registers {
    pub fn new(dev: &Device) -> Registers {
        let mut r = Registers { nodes: vec![Vec::new()], by_name: HashMap::new() };
        for g in dev.peripherals() {
            let lines = g.entries.iter().map(|e| r.entry(e)).collect();
            let opens = r.node(lines);
            r.nodes[0].push(Line { label: g.name, item: None, opens });
        }
        r
    }

    fn node(&mut self, lines: Vec<Line>) -> u64 {
        if lines.is_empty() {
            return 0;
        }
        self.nodes.push(lines);
        REGS + self.nodes.len() as u64 - 1
    }

    fn entry(&mut self, e: &Entry) -> Line {
        let (item, lines) = match e {
            Entry::Register(s) => (register(&s.name, s.addr, bytes(s)), fields(s)),
            Entry::Joined(j, members) => (
                register(&j.name, j.addr, members.iter().map(|s| bytes(s)).sum()),
                members.iter().map(|s| self.entry(&Entry::Register(s))).collect(),
            ),
        };
        let opens = self.node(lines);
        self.by_name.insert(item.name.clone(), opens);
        Line { label: item.name.clone(), item: Some(item), opens }
    }

    /// What opens with `reference`.
    pub fn lines(&self, reference: u64) -> Option<&[Line]> {
        self.nodes.get(usize::try_from(reference.checked_sub(REGS)?).ok()?).map(Vec::as_slice)
    }

    /// The reference the register `name` opens with into its fields, or 0.
    pub fn opens(&self, name: &str) -> u64 {
        self.by_name.get(name).copied().unwrap_or(0)
    }

    /// The value of `item`, whose bytes are `raw`: a register in hex with the fields that are not 0, a field as a number.
    pub fn show(&self, item: &Item, raw: &[u8]) -> String {
        let all = number(raw);
        if let Some((lsb, width)) = item.bits {
            let v = part(all, lsb, width);
            return match width {
                1 => v.to_string(),
                2..=7 => format!("{v} (0b{v:0w$b})", w = width as usize),
                _ => format!("{v} (0x{v:X})"),
            };
        }
        let hex = format!("0x{all:0w$X}", w = 2 * raw.len());
        let lines = self.lines(self.opens(&item.name)).unwrap_or_default();
        let bits: Vec<_> = lines.iter().filter_map(|l| Some((&l.label, l.item.as_ref()?.bits?))).collect();
        if bits.is_empty() {
            return if all > 9 { format!("{hex} ({all})") } else { hex };
        }
        let set = bits.iter().filter_map(|&(name, (lsb, width))| match (width, part(all, lsb, width)) {
            (_, 0) => None,
            (1, _) => Some(name.clone()),
            (_, v) => Some(format!("{name}={v}")),
        });
        let set: Vec<String> = set.collect();
        if set.is_empty() { hex } else { format!("{hex} {}", set.join(" ")) }
    }
}

fn bytes(s: &Sfr) -> u32 {
    u32::from(s.width).div_ceil(8).max(1)
}

fn register(name: &str, addr: u32, bytes: u32) -> Item {
    Item { sfr: true, ..Item::new(name.into(), Place::At(addr), false, Ty::unsigned(bytes)) }
}

fn fields(s: &Sfr) -> Vec<Line> {
    let field = |f: &devdesc::Field| {
        let item = Item { bits: Some((f.pos.into(), f.width.into())), sfr: false, ..register(&format!("{}.{}", s.name, f.name), s.addr, bytes(s)) };
        Line { label: f.name.clone(), item: Some(item), opens: 0 }
    };
    s.shown_fields().into_iter().map(field).collect()
}

fn number(raw: &[u8]) -> u64 {
    raw.iter().rev().fold(0, |v, b| v << 8 | u64::from(*b))
}

fn part(v: u64, lsb: u32, width: u32) -> u64 {
    (v >> lsb) & ((1u64 << width.min(63)) - 1)
}

/// The bytes of a register that is `raw` now once `text` is written to it, or to the field `bits` of it. Of a value as the list shows it
/// (`0x84 EN MODE=4`) the number counts.
pub fn encode(text: &str, bits: Option<(u32, u32)>, raw: &[u8]) -> Result<Vec<u8>, String> {
    let (lsb, width) = bits.unwrap_or((0, 8 * raw.len() as u32));
    let word = text.split_whitespace().next().unwrap_or("").to_ascii_lowercase();
    let v = match word.as_str() {
        "true" | "on" if width == 1 => Some(1),
        "false" | "off" if width == 1 => Some(0),
        w => match (w.strip_prefix("0x").or(w.strip_prefix('$')), w.strip_prefix("0b").or(w.strip_prefix('%'))) {
            (Some(h), _) => u64::from_str_radix(h, 16).ok(),
            (_, Some(b)) => u64::from_str_radix(b, 2).ok(),
            _ => w.parse().ok(),
        },
    };
    let v = v.ok_or_else(|| format!("{text} is not a number (decimal, 0x hex or 0b binary)"))?;
    let mask = part(u64::MAX, 0, width);
    if v > mask {
        return Err(format!("{word} does not fit in {width} bit{}", if width == 1 { "" } else { "s" }));
    }
    let new = number(raw) & !(mask << lsb) | v << lsb;
    Ok(new.to_le_bytes()[..raw.len()].to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_is_written_to_a_register_or_to_its_field() {
        assert_eq!(encode("0x84 EN MODE=4", None, &[0]), Ok(vec![0x84]));
        assert_eq!(encode("300", None, &[0, 0]), Ok(vec![0x2C, 1]));
        assert_eq!(encode("0b101", Some((4, 3)), &[0x8F]), Ok(vec![0xDF]));
        assert_eq!(encode("0", Some((7, 1)), &[0x8F]), Ok(vec![0x0F]));
        assert_eq!(encode("on", Some((9, 1)), &[0, 0]), Ok(vec![0, 2]));
        for (text, bits, len) in [("256", None, 1), ("8", Some((4, 3)), 1), ("2", Some((0, 1)), 1), ("", None, 1), ("-1", None, 1), ("abc", None, 1), ("on", None, 1)] {
            assert!(encode(text, bits, &vec![0; len]).is_err(), "{text}");
        }
    }
}
