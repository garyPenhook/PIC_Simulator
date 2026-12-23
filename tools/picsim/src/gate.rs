//! What decides whether a breakpoint that was reached stops the program: a condition, a hit count and a log message, as the
//! Debug Adapter Protocol gives them with a source, instruction or data breakpoint.
use picsim::expr::{Expr, Memory, Names};
use serde_json::Value;

/// `hitCondition`: which hits count.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Hits {
    /// A plain number, or `>=`: this hit and every later one, as `hit` in the simulator's own window.
    From(u64),
    After(u64),
    Only(u64),
    Before(u64),
    UpTo(u64),
    Every(u64),
}

impl Hits {
    fn parse(text: &str) -> Result<Hits, String> {
        let t = text.trim();
        let digits = t.find(|c: char| c.is_ascii_digit()).unwrap_or(t.len());
        let bad = || format!("hit count `{t}`: write a number, or one after ==, >, >=, <, <= or %");
        let n: u64 = t[digits..].parse().map_err(|_| bad())?;
        Ok(match t[..digits].trim() {
            "" | ">=" => Hits::From(n),
            ">" => Hits::After(n),
            "=" | "==" => Hits::Only(n),
            "<" => Hits::Before(n),
            "<=" => Hits::UpTo(n),
            "%" if n > 0 => Hits::Every(n),
            _ => return Err(bad()),
        })
    }

    fn counts(self, hit: u64) -> bool {
        match self {
            Hits::From(n) => hit >= n,
            Hits::After(n) => hit > n,
            Hits::Only(n) => hit == n,
            Hits::Before(n) => hit < n,
            Hits::UpTo(n) => hit <= n,
            Hits::Every(n) => hit.is_multiple_of(n),
        }
    }
}

/// A piece of a log message: text, or an expression in braces (`,x` after it: in hex).
#[derive(Clone, Debug, PartialEq)]
enum Piece {
    Text(String),
    Value { of: Expr, hex: bool },
}

/// `count is {count}, port {PORTB,x}`; `{{` and `}}` are the braces themselves.
fn message(text: &str, names: &Names<'_>) -> Result<Vec<Piece>, String> {
    let mut out = Vec::new();
    let mut plain = String::new();
    let mut it = text.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '{' | '}' if it.peek() == Some(&c) => {
                it.next();
                plain.push(c);
            }
            '{' => {
                let mut e = String::new();
                loop {
                    match it.next() {
                        Some('}') => break,
                        Some(c) => e.push(c),
                        None => return Err("the message has a `{` without its `}` (write `{{` for a brace)".into()),
                    }
                }
                let (body, hex) = match e.rsplit_once(',') {
                    Some((body, f)) if f.trim().eq_ignore_ascii_case("x") => (body, true),
                    _ => (e.as_str(), false),
                };
                let of = Expr::compile(body, names).map_err(|m| format!("{{{e}}}: {m}"))?;
                if !plain.is_empty() {
                    out.push(Piece::Text(std::mem::take(&mut plain)));
                }
                out.push(Piece::Value { of, hex });
            }
            c => plain.push(c),
        }
    }
    if !plain.is_empty() {
        out.push(Piece::Text(plain));
    }
    Ok(out)
}

/// What reaching a breakpoint comes to.
#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    Pass,
    /// Stop; the text says why when it is not simply the breakpoint (a condition that cannot be computed).
    Stop(String),
    /// Print this and go on.
    Log(String),
}

#[derive(Clone, Debug, Default)]
pub struct Gate {
    condition: Option<Expr>,
    hit: Option<Hits>,
    log: Option<Vec<Piece>>,
    /// The three as they were given: a breakpoint set again unchanged keeps its count (an editor sends all the breakpoints of
    /// a file whenever one of them changes).
    text: [String; 3],
    hits: u64,
}

impl Gate {
    /// The gate of the breakpoint `bp` of a request; an error says what is wrong with it, for the editor to show there.
    pub fn new(bp: &Value, names: &Names<'_>) -> Result<Gate, String> {
        let text = Gate::text(bp)?;
        let given = |s: &'_ String| !s.trim().is_empty();
        Ok(Gate {
            condition: given(&text[0]).then(|| Expr::compile(&text[0], names)).transpose()?,
            hit: given(&text[1]).then(|| Hits::parse(&text[1])).transpose()?,
            log: given(&text[2]).then(|| message(&text[2], names)).transpose()?,
            text,
            hits: 0,
        })
    }

    fn text(bp: &Value) -> Result<[String; 3], String> {
        let field = |k: &str| match &bp[k] {
            Value::Null => Ok(String::new()),
            Value::String(s) => Ok(s.clone()),
            _ => Err(format!("{k} must be a string")),
        };
        Ok([field("condition")?, field("hitCondition")?, field("logMessage")?])
    }

    /// The gate was made from what `bp` says.
    pub fn is_of(&self, bp: &Value) -> bool {
        Gate::text(bp).is_ok_and(|t| t == self.text)
    }

    /// For a data breakpoint, which is reached from any routine: `Expr::freeze`.
    pub fn freeze(mut self, base: Option<u32>) -> Result<Gate, String> {
        self.condition = self.condition.map(|c| c.freeze(base)).transpose()?;
        for p in self.log.iter_mut().flatten() {
            if let Piece::Value { of, .. } = p {
                *of = of.clone().freeze(base)?;
            }
        }
        Ok(self)
    }

    pub fn same_as(&self, o: &Gate) -> bool {
        self.text == o.text
    }

    pub fn take_count(&mut self, o: &Gate) {
        self.hits = o.hits;
    }

    /// A Reset starts the counts again.
    pub fn reset(&mut self) {
        self.hits = 0;
    }

    /// The breakpoint is reached. Only a hit whose condition holds is counted. `show` gives a variable as text.
    pub fn reached(&mut self, m: &dyn Memory, show: &dyn Fn(&picsim::debuginfo::Item) -> String) -> Verdict {
        if let Some(c) = &self.condition {
            match c.eval(m) {
                Ok(v) if v.truth() => {}
                Ok(_) => return Verdict::Pass,
                // a condition nobody can compute must not be passed in silence
                Err(e) => return Verdict::Stop(format!("condition `{}`: {e}", self.text[0].trim())),
            }
        }
        self.hits = self.hits.saturating_add(1);
        if self.hit.is_some_and(|h| !h.counts(self.hits)) {
            return Verdict::Pass;
        }
        let Some(pieces) = &self.log else { return Verdict::Stop(String::new()) };
        let mut out = String::new();
        for p in pieces {
            match p {
                Piece::Text(t) => out.push_str(t),
                Piece::Value { of, hex } => out.push_str(&value(of, *hex, m, show).unwrap_or_else(|e| format!("<{e}>"))),
            }
        }
        Verdict::Log(out)
    }
}

/// A number plainly (`-3`, `0xFED4`); a structure, array, enumeration or pointer as the variables panel shows it.
fn value(of: &Expr, hex: bool, m: &dyn Memory, show: &dyn Fn(&picsim::debuginfo::Item) -> String) -> Result<String, String> {
    use picsim::debuginfo::Form;
    let item = of.item(m)?;
    if hex {
        let v = of.eval(m)?.whole().ok_or("not a whole number")?;
        // a negative number in the width of its variable; one that is computed has no width
        let width = item.map_or(0, |i| i.bits.map_or(8 * i.ty.bytes, |b| b.1));
        return Ok(match width {
            1..=64 => format!("0x{:0w$X}", v & ((1i128 << width) - 1), w = width.div_ceil(4) as usize),
            _ if v < 0 => format!("-0x{:X}", -v),
            _ => format!("0x{v:X}"),
        });
    }
    match item {
        Some(i) if i.bits.is_none() && !matches!(i.ty.form, Form::Scalar | Form::Bit { .. }) => Ok(show(&i)),
        _ => of.eval(m).map(|v| v.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use picsim::debuginfo::{DebugInfo, Item};
    use serde_json::json;

    struct At(u64);
    impl Memory for At {
        fn pc(&self) -> u32 {
            0x20
        }
        fn cycles(&self) -> u64 {
            self.0
        }
        fn bytes(&self, i: &Item) -> Result<Vec<u8>, String> {
            Ok(vec![0xF5; i.ty.bytes as usize])
        }
    }

    fn gate(bp: Value) -> Result<Gate, String> {
        let dev = devdesc::Device::load(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../devices/18F27Q10.toml")).unwrap();
        Gate::new(&bp, &Names { debug: &DebugInfo::default(), dev: &dev, func: None, pc: None })
    }

    /// The hits out of ten that stop, or log.
    fn stops(bp: Value) -> Vec<u64> {
        let mut g = gate(bp).unwrap();
        (1..=10).filter(|n| g.reached(&At(*n), &|_| String::new()) != Verdict::Pass).collect()
    }

    #[test]
    fn hit_counts() {
        for (text, want) in [("8", vec![8, 9, 10]), (">= 8", vec![8, 9, 10]), ("> 8", vec![9, 10]), ("== 3", vec![3]), ("=3", vec![3]), ("<3", vec![1, 2]), ("<= 3", vec![1, 2, 3]), ("% 4", vec![4, 8]), ("", (1..=10).collect()), ("  ", (1..=10).collect())] {
            assert_eq!(stops(json!({"hitCondition":text})), want, "{text}");
        }
        for bad in ["x", "%0", "3 4", "-1", "!3", ">", "99999999999999999999999"] {
            assert!(gate(json!({"hitCondition":bad})).unwrap_err().starts_with("hit count"), "{bad}");
        }
        assert!(gate(json!({"hitCondition":3})).is_err(), "a number that is not a string is no hitCondition");
    }

    #[test]
    fn only_hits_whose_condition_holds_are_counted() {
        assert_eq!(stops(json!({"condition":"cycles % 2 == 0"})), [2, 4, 6, 8, 10]);
        assert_eq!(stops(json!({"condition":"cycles % 2 == 0", "hitCondition":"3"})), [6, 8, 10]);
    }

    #[test]
    fn a_condition_that_cannot_be_computed_stops_and_says_why() {
        let mut g = gate(json!({"condition":"1 / (cycles - 2)"})).unwrap();
        assert_eq!(g.reached(&At(1), &|_| String::new()), Verdict::Stop(String::new()));
        assert_eq!(g.reached(&At(2), &|_| String::new()), Verdict::Stop("condition `1 / (cycles - 2)`: division by zero".into()));
        assert!(gate(json!({"condition":"nosuch"})).unwrap_err().contains("unknown name nosuch"));
    }

    #[test]
    fn log_messages() {
        let log = |t: &str| gate(json!({"logMessage":t})).unwrap().reached(&At(300), &|_| String::new());
        assert_eq!(log("at {cycles}: {cycles / 100} {{raw}}"), Verdict::Log("at 300: 3 {raw}".into()));
        assert_eq!(log("{cycles,x} {LATB} {LATB,x} {LATB.0} {cycles > 5}"), Verdict::Log("0x12C 245 0xF5 1 true".into()));
        assert_eq!(log("{1 / 0}!"), Verdict::Log("<division by zero>!".into()));
        assert!(gate(json!({"logMessage":"{cycles"})).unwrap_err().contains("without its"));
        assert!(gate(json!({"logMessage":"{nosuch}"})).unwrap_err().contains("unknown name"));
        assert!(gate(json!({"logMessage":"{}"})).unwrap_err().contains("incomplete"));
        assert_eq!(stops(json!({"logMessage":"x", "condition":"cycles > 7"})), [8, 9, 10], "a condition holds for the message too");
    }

    #[test]
    fn a_count_survives_only_an_unchanged_breakpoint() {
        let (a, b) = (gate(json!({"hitCondition":"3"})).unwrap(), gate(json!({"hitCondition":"4"})).unwrap());
        assert!(a.same_as(&a.clone()) && !a.same_as(&b));
    }
}
