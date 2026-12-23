//! Expressions over a program's variables and registers, for breakpoint conditions, log messages and the watch panel of an
//! editor: `count == 10 && PORTB.5`, `pts[i].y < -3`, `state == ERROR`.
//!
//! `Expr::parse` checks the syntax. `Expr::bind` replaces every name by what it stands for (a variable of the routine the
//! breakpoint is in, a global, a register, an enumerator), so that a wrong name is found when a breakpoint is set and not
//! when it is reached, and so that a hit only reads memory. `Expr::eval` computes a bound expression, `Expr::item` finds the variable it names.
//!
//! The operators and their precedence are those of C. The words and signs of BASIC work too: `=` and `<>` compare, `And`,
//! `Or`, `Xor` and `Not` bind less tightly than a comparison and act on the bits of whole numbers, `Mod` is the remainder.
//! Nothing can be assigned. Whole numbers are not cut to the size of a variable: 255 + 1 is 256.

use crate::debuginfo::{DebugInfo, Form, Item, Local, Place, Ty, Var, split_file};
use devdesc::Device;

/// The value of an expression.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Int(i128),
    Float(f64),
    /// A 4-byte `float` of the program: what is computed with it and a constant is rounded as the program would, so that
    /// `f == 0.1` holds after `f = 0.1`.
    Single(f32),
    Bool(bool),
    /// One bit (`PORTB.3`, a bit-field one bit wide): the number 0 or 1, of which BASIC's `Not` is the other one.
    Bit(bool),
}

impl Value {
    pub fn truth(&self) -> bool {
        match self {
            Value::Int(v) => *v != 0,
            Value::Float(v) => *v != 0.0,
            Value::Single(v) => *v != 0.0,
            Value::Bool(v) | Value::Bit(v) => *v,
        }
    }

    /// The whole number it is; `None` for a fraction and for `true` and `false`.
    pub fn whole(&self) -> Option<i128> {
        match self {
            Value::Int(v) => Some(*v),
            Value::Bit(v) => Some(i128::from(*v)),
            _ => None,
        }
    }

    fn int(&self, op: &str) -> Result<i128, String> {
        match self {
            Value::Int(v) => Ok(*v),
            Value::Bool(v) | Value::Bit(v) => Ok(i128::from(*v)),
            Value::Float(_) | Value::Single(_) => Err(format!("{op} needs whole numbers")),
        }
    }

    fn float(&self) -> f64 {
        match self {
            Value::Int(v) => *v as f64,
            Value::Bool(v) | Value::Bit(v) => f64::from(u8::from(*v)),
            Value::Float(v) => *v,
            Value::Single(v) => f64::from(*v),
        }
    }
}

impl std::fmt::Display for Value {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Value::Int(v) => write!(f, "{v}"),
            Value::Float(v) => write!(f, "{v}"),
            Value::Single(v) => write!(f, "{v}"),
            Value::Bool(v) => write!(f, "{v}"),
            Value::Bit(v) => write!(f, "{}", u8::from(*v)),
        }
    }
}

/// What an expression reads: the part as it is now. All reads are without side effects.
pub trait Memory {
    fn pc(&self) -> u32;
    fn cycles(&self) -> u64;
    /// The bytes of `item`, whose `Place::Frame` offsets are from the frame base of the call the expression is for.
    fn bytes(&self, item: &Item) -> Result<Vec<u8>, String>;
}

/// Where names are looked up: the routine the expression belongs to, its file's statics, the globals, the registers.
pub struct Names<'a> {
    pub debug: &'a DebugInfo,
    pub dev: &'a Device,
    /// The routine whose locals and parameters are visible (index into `DebugInfo::funcs`).
    pub func: Option<usize>,
    /// The address the expression is for: which of several blocks of the routine it is in, when they declare the same name.
    pub pc: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Op {
    Mul,
    Div,
    Rem,
    Add,
    Sub,
    Shl,
    Shr,
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Ne,
    BitAnd,
    BitXor,
    BitOr,
    And,
    Or,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Un {
    Neg,
    /// `!`: true when the operand is zero.
    Not,
    /// `~`: every bit inverted.
    Inv,
    /// BASIC's `Not`: `!` of a comparison, the other value of one bit, `~` of a whole number.
    Word,
}

#[derive(Clone, Debug, PartialEq)]
enum Node {
    Const(Value),
    Pc,
    Cycles,
    Name(String),
    Member(Box<Node>, String),
    Index(Box<Node>, Box<Node>),
    /// `PORTB.5`: one bit of a whole number.
    BitNo(Box<Node>, u8),
    Item(Box<Item>),
    Unary(Un, Box<Node>),
    Binary(Op, Box<Node>, Box<Node>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Expr {
    root: Node,
}

// ----- syntax -------------------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Num(Value),
    Name(String),
    Sym(&'static str),
}

/// Longest first, so that `<=` is not read as `<` and `=`.
const SYMBOLS: [&str; 26] = [
    "&&", "||", "==", "!=", "<>", "<=", ">=", "<<", ">>", "=", "<", ">", "+", "-", "*", "/", "%", "&", "|", "^", "!", "~", "(", ")", "[", "]",
];

/// Nested parentheses, indexes and unary signs deeper than this are refused, so that no expression exhausts the stack.
const DEPTH: usize = 64;

fn lex(text: &str) -> Result<Vec<Tok>, String> {
    let b = text.as_bytes();
    let mut out: Vec<Tok> = Vec::new();
    let mut i = 0;
    'next: while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if c.is_ascii_digit() || c == b'$' {
            let start = i;
            let radix = match (c, b.get(i + 1)) {
                (b'$', _) => 16,
                (b'0', Some(b'x' | b'X')) => 16,
                (b'0', Some(b'b' | b'B')) => 2,
                _ => 10,
            };
            i += match radix {
                10 => 0,
                _ if c == b'$' => 1,
                _ => 2,
            };
            let digits = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            // `1.5`, not the `.5` of `PORTB.5` (that follows a name) and not `1.x`
            if radix == 10 && b.get(i) == Some(&b'.') && b.get(i + 1).is_some_and(u8::is_ascii_digit) {
                i += 1;
                while i < b.len() && b[i].is_ascii_alphanumeric() {
                    i += 1;
                }
                if matches!(b[i - 1], b'e' | b'E') && matches!(b.get(i), Some(b'+' | b'-')) {
                    i += 1;
                    while i < b.len() && b[i].is_ascii_digit() {
                        i += 1;
                    }
                }
                let v: f64 = text[start..i].parse().map_err(|_| format!("{} is not a number", &text[start..i]))?;
                out.push(Tok::Num(Value::Float(v)));
                continue;
            }
            let v = i128::from_str_radix(&text[digits..i], radix).map_err(|_| format!("{} is not a number", &text[start..i]))?;
            out.push(Tok::Num(Value::Int(v)));
            continue;
        }
        if c.is_ascii_alphabetic() || c == b'_' {
            let start = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            // `name@file.c` is the global of that file (`debuginfo::split_file`)
            if b.get(i) == Some(&b'@') {
                i += 1;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || matches!(b[i], b'_' | b'.' | b'-')) {
                    i += 1;
                }
            }
            out.push(Tok::Name(text[start..i].to_string()));
            continue;
        }
        if c == b'\'' {
            if b.len() > i + 2 && b[i + 1].is_ascii() && b[i + 1] != b'\\' && b[i + 2] == b'\'' {
                out.push(Tok::Num(Value::Int(i128::from(b[i + 1]))));
                i += 3;
                continue;
            }
            return Err("a character is written 'c'".into());
        }
        if c == b'.' {
            // a member or a bit number: `.` and what follows it, as one name token
            let start = i + 1;
            i = start;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            if i == start {
                return Err("a member name or bit number must follow `.`".into());
            }
            out.push(Tok::Sym("."));
            out.push(Tok::Name(text[start..i].to_string()));
            continue;
        }
        if text[i..].starts_with("->") {
            return Err("pointers are not followed (`->`)".into());
        }
        for s in SYMBOLS {
            if text[i..].starts_with(s) {
                out.push(Tok::Sym(s));
                i += s.len();
                continue 'next;
            }
        }
        return Err(format!("unexpected `{}`", text[i..].chars().next().unwrap_or(' ')));
    }
    Ok(out)
}

struct Parser {
    toks: Vec<Tok>,
    at: usize,
    depth: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.at)
    }

    fn eat(&mut self, s: &str) -> bool {
        let hit = matches!(self.peek(), Some(Tok::Sym(t)) if *t == s);
        self.at += usize::from(hit);
        hit
    }

    /// The binary operator next, with its precedence (higher binds tighter).
    fn op(&self) -> Option<(Op, u8)> {
        Some(match self.peek()? {
            Tok::Sym(s) => match *s {
                "*" => (Op::Mul, 13),
                "/" => (Op::Div, 13),
                "%" => (Op::Rem, 13),
                "+" => (Op::Add, 12),
                "-" => (Op::Sub, 12),
                "<<" => (Op::Shl, 11),
                ">>" => (Op::Shr, 11),
                "<" => (Op::Lt, 10),
                "<=" => (Op::Le, 10),
                ">" => (Op::Gt, 10),
                ">=" => (Op::Ge, 10),
                "==" | "=" => (Op::Eq, 9),
                "!=" | "<>" => (Op::Ne, 9),
                "&" => (Op::BitAnd, 8),
                "^" => (Op::BitXor, 7),
                "|" => (Op::BitOr, 6),
                "&&" => (Op::And, 3),
                "||" => (Op::Or, 2),
                _ => return None,
            },
            Tok::Name(n) => match n.to_ascii_lowercase().as_str() {
                "mod" => (Op::Rem, 13),
                "and" => (Op::BitAnd, 3),
                "or" => (Op::BitOr, 2),
                "xor" => (Op::BitXor, 2),
                _ => return None,
            },
            Tok::Num(_) => return None,
        })
    }

    fn deeper(&mut self) -> Result<(), String> {
        self.depth += 1;
        if self.depth > DEPTH { Err("the expression is nested too deeply".into()) } else { Ok(()) }
    }

    fn binary(&mut self, min: u8) -> Result<Node, String> {
        self.deeper()?;
        let mut left = self.unary()?;
        while let Some((op, p)) = self.op().filter(|(_, p)| *p >= min) {
            self.at += 1;
            let right = self.binary(p + 1)?;
            left = Node::Binary(op, Box::new(left), Box::new(right));
        }
        self.depth -= 1;
        Ok(left)
    }

    fn unary(&mut self) -> Result<Node, String> {
        let un = match self.peek() {
            Some(Tok::Sym("-")) => Un::Neg,
            Some(Tok::Sym("!")) => Un::Not,
            Some(Tok::Sym("~")) => Un::Inv,
            Some(Tok::Sym("+")) => {
                self.at += 1;
                return self.nested_unary();
            }
            Some(Tok::Name(n)) if n.eq_ignore_ascii_case("not") => {
                self.at += 1;
                // as in BASIC, `Not a = b` is `Not (a = b)`
                let of = self.binary(4)?;
                return Ok(Node::Unary(Un::Word, Box::new(of)));
            }
            Some(Tok::Sym("*" | "&")) => return Err("pointers are not followed and addresses not taken".into()),
            _ => return self.postfix(),
        };
        self.at += 1;
        Ok(Node::Unary(un, Box::new(self.nested_unary()?)))
    }

    fn nested_unary(&mut self) -> Result<Node, String> {
        self.deeper()?;
        let n = self.unary()?;
        self.depth -= 1;
        Ok(n)
    }

    fn postfix(&mut self) -> Result<Node, String> {
        let mut n = match self.toks.get(self.at).cloned() {
            None => return Err("the expression is incomplete".into()),
            Some(Tok::Num(v)) => {
                self.at += 1;
                return Ok(Node::Const(v));
            }
            Some(Tok::Name(n)) => {
                self.at += 1;
                Node::Name(n)
            }
            Some(Tok::Sym("(")) => {
                self.at += 1;
                let n = self.binary(0)?;
                if !self.eat(")") {
                    return Err("`)` is missing".into());
                }
                n
            }
            Some(Tok::Sym(s)) => return Err(format!("unexpected `{s}`")),
        };
        loop {
            if self.eat("[") {
                let i = self.binary(0)?;
                if !self.eat("]") {
                    return Err("`]` is missing".into());
                }
                n = Node::Index(Box::new(n), Box::new(i));
            } else if self.eat(".") {
                let Some(Tok::Name(m)) = self.toks.get(self.at).cloned() else { return Err("a member name must follow `.`".into()) };
                self.at += 1;
                n = if m.as_bytes()[0].is_ascii_digit() {
                    Node::BitNo(Box::new(n), m.parse().ok().filter(|b| *b < 64).ok_or(format!("`.{m}` is not a bit number"))?)
                } else {
                    Node::Member(Box::new(n), m)
                };
            } else {
                return Ok(n);
            }
        }
    }
}

// ----- names --------------------------------------------------------------------------------------------------------

fn register_bytes(s: &devdesc::Sfr) -> u32 {
    u32::from(s.width).div_ceil(8).max(1)
}

fn register_item(name: &str, addr: u32, bytes: u32) -> Item {
    Item { sfr: true, ..Item::new(name.into(), Place::At(addr), false, Ty::unsigned(bytes)) }
}

impl Names<'_> {
    /// The variable `name`, or `name@file.c` for the global of that file. An exact name wins over one that differs in case only
    /// (BASIC ignores case, C does not), and a local hides a global. An error when the routine declares it in several blocks and
    /// which one is meant cannot be told.
    pub fn variable(&self, name: &str) -> Result<Option<Item>, String> {
        let d = self.debug;
        let local = |same: &dyn Fn(&str) -> bool| match d.local(self.func, self.pc, same) {
            Local::None => Ok(None),
            Local::One(v) => Ok(Some(v.item())),
            Local::Unsure => Err(format!("{name} is declared in more than one block of this routine, and the debug information does not tell which one is meant here")),
        };
        if let Some(i) = local(&|n| n == name)? {
            return Ok(Some(i));
        }
        let any_case = |n: &str| n.eq_ignore_ascii_case(name);
        // in a language that ignores case, a local hides a global however either is written
        if d.ignore_case && let Some(i) = local(&any_case)? {
            return Ok(Some(i));
        }
        if let Some(v) = d.global(name, self.func.map(|f| d.funcs[f].low)) {
            let i = v.item();
            // the file stays in the name, for the expressions that are made from it
            return Ok(Some(if split_file(name).1.is_some() { Item { name: d.full_name(v), ..i } } else { i }));
        }
        if let Some(i) = local(&any_case)? {
            return Ok(Some(i));
        }
        let mut same = d.vars.iter().filter(|v| v.scope.is_none() && any_case(&v.name));
        Ok(same.next().filter(|_| same.next().is_none()).map(Var::item))
    }

    fn register(&self, name: &str) -> Option<Item> {
        self.dev.find_sfr(name).map(|s| register_item(&s.name, s.addr, register_bytes(s)))
    }

    /// Several registers with one name: `TMR1` = `TMR1L`, `TMR1H`.
    fn joined(&self, name: &str) -> Option<Item> {
        let j = self.dev.joined.iter().find(|j| j.name.eq_ignore_ascii_case(name))?;
        let members: Option<Vec<u32>> = j.members.iter().map(|m| self.dev.find_sfr(m).map(register_bytes)).collect();
        Some(register_item(&j.name, j.addr, members?.iter().sum()))
    }

    /// `name` (`TMR1`, or a field, `T1CON.ON`) means the register in every routine: no variable of the program goes by it, in whatever
    /// letters, and no enumerator that `bind` finds first.
    pub fn means_register(&self, name: &str) -> bool {
        let name = name.split('.').next().unwrap_or(name);
        !self.debug.vars.iter().any(|v| v.name.eq_ignore_ascii_case(name))
            && (self.register(name).is_some() || self.enumerator(name).is_none() && self.joined(name).is_some())
    }

    /// The value of an enumerator of any enumeration the program's variables use.
    fn enumerator(&self, name: &str) -> Option<i64> {
        fn find(t: &Ty, name: &str) -> Option<i64> {
            match &t.form {
                Form::Enum(names) => names.iter().find(|(_, n)| n == name).map(|(v, _)| *v),
                Form::Array { of, .. } => find(of, name),
                Form::Struct { members, .. } => members.iter().find_map(|m| find(&m.ty, name)),
                _ => None,
            }
        }
        self.debug.vars.iter().find_map(|v| find(&v.layout, name))
    }

    /// The named bits of a register (`PIR0.TMR0IF`): (position, width).
    fn field(&self, sfr: &str, name: &str) -> Option<(u32, u32)> {
        let s = self.dev.find_sfr(sfr)?;
        s.fields.iter().chain(&s.legacy).find(|f| f.name.eq_ignore_ascii_case(name)).map(|f| (u32::from(f.pos), u32::from(f.width)))
    }
}

// ----- evaluation ---------------------------------------------------------------------------------------------------

impl Expr {
    pub fn parse(text: &str) -> Result<Expr, String> {
        let mut p = Parser { toks: lex(text)?, at: 0, depth: 0 };
        let root = p.binary(0)?;
        match p.peek() {
            None => Ok(Expr { root }),
            Some(Tok::Sym(s)) => Err(format!("unexpected `{s}`")),
            Some(Tok::Name(n)) => Err(format!("unexpected `{n}`")),
            Some(Tok::Num(v)) => Err(format!("unexpected `{v}`")),
        }
    }

    /// `parse` and `bind`.
    pub fn compile(text: &str, names: &Names<'_>) -> Result<Expr, String> {
        Expr::parse(text)?.bind(names)
    }

    /// Replaces each name by what it stands for; an unknown name, member or an index outside its array is an error.
    pub fn bind(self, names: &Names<'_>) -> Result<Expr, String> {
        Ok(Expr { root: bind(self.root, names)? })
    }

    /// Fixes the variables of a software-stack frame at where they are now (`base` is that frame's base), for an expression
    /// that is computed later from another routine.
    pub fn freeze(self, base: Option<u32>) -> Result<Expr, String> {
        fn walk(n: Node, base: Option<u32>) -> Result<Node, String> {
            let sub = |n: Box<Node>| walk(*n, base).map(Box::new);
            Ok(match n {
                Node::Item(mut i) => {
                    i.place = Place::At(i.place.address(base).ok_or_else(|| format!("{} is not in a live frame", i.name))?);
                    Node::Item(i)
                }
                Node::Member(of, m) => Node::Member(sub(of)?, m),
                Node::Index(of, at) => Node::Index(sub(of)?, sub(at)?),
                Node::BitNo(of, b) => Node::BitNo(sub(of)?, b),
                Node::Unary(u, a) => Node::Unary(u, sub(a)?),
                Node::Binary(op, a, b) => Node::Binary(op, sub(a)?, sub(b)?),
                n => n,
            })
        }
        Ok(Expr { root: walk(self.root, base)? })
    }

    /// The variable, register, member or element the expression is, when it is just that; an index is computed now.
    pub fn item(&self, m: &dyn Memory) -> Result<Option<Item>, String> {
        item(&self.root, m)
    }

    /// The expression is the program counter and nothing else.
    pub fn is_pc(&self) -> bool {
        self.root == Node::Pc
    }

    /// The expression is the cycle counter and nothing else.
    pub fn is_cycles(&self) -> bool {
        self.root == Node::Cycles
    }

    pub fn eval(&self, m: &dyn Memory) -> Result<Value, String> {
        eval(&self.root, m)
    }
}

fn bind(n: Node, names: &Names<'_>) -> Result<Node, String> {
    let sub = |n: Box<Node>| bind(*n, names).map(Box::new);
    Ok(match n {
        Node::Name(n) => {
            // the program's own `cycles` comes before the simulator's
            if let Some(i) = names.variable(&n)? {
                Node::Item(Box::new(i))
            } else if n.eq_ignore_ascii_case("pc") {
                Node::Pc
            } else if n.eq_ignore_ascii_case("cycles") {
                Node::Cycles
            } else if let Some(i) = names.register(&n) {
                Node::Item(Box::new(i))
            } else if let Some(v) = names.enumerator(&n) {
                Node::Const(Value::Int(i128::from(v)))
            } else if let Some(i) = names.joined(&n) {
                Node::Item(Box::new(i))
            } else if n.eq_ignore_ascii_case("true") || n.eq_ignore_ascii_case("false") {
                Node::Const(Value::Bool(n.eq_ignore_ascii_case("true")))
            } else {
                return Err(format!("unknown name {n}"));
            }
        }
        Node::Member(of, name) => match *sub(of)? {
            Node::Item(i) if i.sfr => match names.field(&i.name, &name) {
                Some(bits) => Node::Item(Box::new(Item { name: format!("{}.{name}", i.name), bits: Some(bits), sfr: false, ..*i })),
                None => return Err(format!("{} has no bit field {name}", i.name)),
            },
            Node::Item(i) => Node::Item(Box::new(i.member(&name).ok_or_else(|| format!("{} has no member {name}", i.name))?)),
            // an element whose index is computed at each hit: the member is checked on element 0 now
            Node::Index(of, at) => {
                let first = element_type(&Node::Index(of.clone(), at.clone())).ok_or("only a variable has members")?;
                first.member(&name).ok_or_else(|| format!("{} has no member {name}", first.name))?;
                Node::Member(Box::new(Node::Index(of, at)), name)
            }
            n @ Node::Member(..) => {
                let first = element_type(&n).ok_or("only a variable has members")?;
                first.member(&name).ok_or_else(|| format!("{} has no member {name}", first.name))?;
                Node::Member(Box::new(n), name)
            }
            _ => return Err("only a variable has members".into()),
        },
        Node::Index(of, at) => {
            let (of, at) = (sub(of)?, sub(at)?);
            let array = element_type(&of).ok_or("only an array has elements")?;
            array.element(0).ok_or_else(|| format!("{} is not an array", array.name))?;
            if let (Node::Item(i), Node::Const(v)) = (&*of, &*at) {
                let k = v.int("an index")?;
                let e = u32::try_from(k).ok().and_then(|k| i.element(k));
                Node::Item(Box::new(e.ok_or_else(|| format!("{} has no element {k}", i.name))?))
            } else {
                Node::Index(of, at)
            }
        }
        Node::BitNo(of, b) => Node::BitNo(sub(of)?, b),
        Node::Unary(u, a) => Node::Unary(u, sub(a)?),
        Node::Binary(op, a, b) => Node::Binary(op, sub(a)?, sub(b)?),
        n => n,
    })
}

/// What a bound path is, taking element 0 for an index that is computed at each hit: for checking members and indexes.
fn element_type(n: &Node) -> Option<Item> {
    match n {
        Node::Item(i) => Some((**i).clone()),
        Node::Index(of, _) => element_type(of)?.element(0),
        Node::Member(of, name) => element_type(of)?.member(name),
        _ => None,
    }
}

fn item(n: &Node, m: &dyn Memory) -> Result<Option<Item>, String> {
    Ok(match n {
        Node::Item(i) => Some((**i).clone()),
        Node::Index(of, at) => {
            let Some(i) = item(of, m)? else { return Ok(None) };
            let k = eval(at, m)?.int("an index")?;
            Some(u32::try_from(k).ok().and_then(|k| i.element(k)).ok_or_else(|| format!("{} has no element {k}", i.name))?)
        }
        Node::Member(of, name) => match item(of, m)? {
            Some(i) => Some(i.member(name).ok_or_else(|| format!("{} has no member {name}", i.name))?),
            None => None,
        },
        _ => None,
    })
}

/// Made of numbers only, so that it has the precision of what it is computed with.
fn is_constant(n: &Node) -> bool {
    match n {
        Node::Const(_) => true,
        Node::Unary(_, a) => is_constant(a),
        Node::Binary(_, a, b) => is_constant(a) && is_constant(b),
        _ => false,
    }
}

fn eval(n: &Node, m: &dyn Memory) -> Result<Value, String> {
    let checked = |v: Option<i128>| v.map(Value::Int).ok_or_else(|| "the number is too large".to_string());
    Ok(match n {
        Node::Const(v) => v.clone(),
        Node::Pc => Value::Int(i128::from(m.pc())),
        Node::Cycles => Value::Int(i128::from(m.cycles())),
        Node::Name(n) => return Err(format!("unknown name {n}")),
        Node::Item(_) | Node::Index(..) | Node::Member(..) => {
            let i = item(n, m)?.ok_or("not a variable")?;
            let raw = m.bytes(&i)?;
            i.value(&raw).ok_or_else(|| format!("{} is not a number", i.name))?
        }
        Node::BitNo(of, b) => Value::Bit(eval(of, m)?.int("a bit number")? >> b & 1 != 0),
        Node::Unary(u, a) => {
            let v = eval(a, m)?;
            match (u, &v) {
                (Un::Neg, Value::Float(f)) => Value::Float(-f),
                (Un::Neg, Value::Single(f)) => Value::Single(-f),
                (Un::Neg, _) => checked(v.int("-")?.checked_neg())?,
                (Un::Not, _) => Value::Bool(!v.truth()),
                (Un::Word, Value::Bool(b)) => Value::Bool(!b),
                (Un::Word, Value::Bit(b)) => Value::Bit(!b),
                (Un::Inv | Un::Word, _) => Value::Int(!v.int("Not")?),
            }
        }
        // the right side of these is not looked at when the left decides
        Node::Binary(Op::And, a, b) => Value::Bool(eval(a, m)?.truth() && eval(b, m)?.truth()),
        Node::Binary(Op::Or, a, b) => Value::Bool(eval(a, m)?.truth() || eval(b, m)?.truth()),
        Node::Binary(op, a, b) => {
            // an 8-byte number is the only thing that makes a sum with a `float` more precise than one
            let wide = |n: &Node, v: &Value| matches!(v, Value::Float(_)) && !is_constant(n);
            let (na, nb) = (a, b);
            let (a, b) = (eval(a, m)?, eval(b, m)?);
            let single = (matches!(a, Value::Single(_)) || matches!(b, Value::Single(_))) && !wide(na, &a) && !wide(nb, &b);
            let float = single || [&a, &b].iter().any(|v| matches!(v, Value::Float(_) | Value::Single(_)));
            if float && matches!(op, Op::Mul | Op::Div | Op::Add | Op::Sub | Op::Lt | Op::Le | Op::Gt | Op::Ge | Op::Eq | Op::Ne) {
                let (x, y) = (a.float(), b.float());
                // rounding what goes in and what comes out gives the single-precision result
                let round = |v: f64| if single { f64::from(v as f32) } else { v };
                let (x, y) = (round(x), round(y));
                let number = |v: f64| if single { Value::Single(v as f32) } else { Value::Float(v) };
                return Ok(match op {
                    Op::Mul => number(x * y),
                    Op::Div => number(x / y),
                    Op::Add => number(x + y),
                    Op::Sub => number(x - y),
                    Op::Lt => Value::Bool(x < y),
                    Op::Le => Value::Bool(x <= y),
                    Op::Gt => Value::Bool(x > y),
                    Op::Ge => Value::Bool(x >= y),
                    Op::Eq => Value::Bool(x == y),
                    _ => Value::Bool(x != y),
                });
            }
            // `(x = 5) And (y = 3)`: two comparisons give a comparison and two bits give a bit, not a number
            if let (Value::Bool(x) | Value::Bit(x), Value::Bool(y) | Value::Bit(y), Op::BitAnd | Op::BitOr | Op::BitXor) = (&a, &b, op) {
                let v = match op {
                    Op::BitAnd => x & y,
                    Op::BitOr => x | y,
                    _ => x ^ y,
                };
                return Ok(if matches!((&a, &b), (Value::Bit(_), Value::Bit(_))) { Value::Bit(v) } else { Value::Bool(v) });
            }
            let (x, y) = (a.int("this operator")?, b.int("this operator")?);
            let shift = || u32::try_from(y).ok().filter(|s| *s < 64).ok_or_else(|| format!("cannot shift by {y}"));
            match op {
                Op::Mul => checked(x.checked_mul(y))?,
                Op::Div | Op::Rem if y == 0 => return Err("division by zero".into()),
                Op::Div => checked(x.checked_div(y))?,
                Op::Rem => checked(x.checked_rem(y))?,
                Op::Add => checked(x.checked_add(y))?,
                Op::Sub => checked(x.checked_sub(y))?,
                Op::Shl => checked(x.checked_mul(1i128 << shift()?))?,
                Op::Shr => Value::Int(x >> shift()?),
                Op::Lt => Value::Bool(x < y),
                Op::Le => Value::Bool(x <= y),
                Op::Gt => Value::Bool(x > y),
                Op::Ge => Value::Bool(x >= y),
                Op::Eq => Value::Bool(x == y),
                Op::Ne => Value::Bool(x != y),
                Op::BitAnd => Value::Int(x & y),
                Op::BitXor => Value::Int(x ^ y),
                Op::BitOr => Value::Int(x | y),
                Op::And | Op::Or => unreachable!("handled above"),
            }
        }
    })
}
