// The value of an operand (`Parser` in expr.rs), from its tokens. What is
// wrong with one is kept as a kind, and put in words only for an error:
// layout asks for values not known yet, and goes on without them.

use fault::repr;
use names;
use names::Names;
use source;
use source::CMP;
use source::NAME;
use source::NUMBER;
use source::OP;
use source::UNREAD;
use source::WIDE;
use text;
use token;
use token::EQ;
use token::GE;
use token::LE;
use token::LT;
use token::NE;

const MAX_DEPTH: Word = 100;

// What each name stands for, by its number.
pub struct Symbols { values: Vec[Option[DWord]] }

impl Symbols {
    pub fn new() -> Symbols { Symbols { values: Vec::new() } }

    pub fn get(self, name: Word) -> Option[DWord] {
        if name >= 0 && name < self.values.len() { self.values[name] } else { None }
    }

    pub fn set(inout self, name: Word, v: DWord) {
        while self.values.len() <= name { self.values.push(None); }
        self.values[name] = Some(v);
    }

    // All undefined again.
    pub fn clear(inout self) { for i in 0..self.values.len() { self.values[i] = None; } }

    pub fn len(self) -> Word { self.values.len() }
}

#[derive(Copy, Clone)]
pub enum Wrong {
    Undefined(Word),        // the name
    NoHere,
    Unread(Word),           // where the last token that can be read ends
    Empty,
    End,
    Trailing,
    Deep,
    Large,
    Chained,
    ByZero,
    Unclosed,
    Unexpected(Word),       // the item
    NotDefined,             // defined(), where it is not for use
    DefinedOne,
}

struct Parser { at: Word, depth: Word, here: Option[DWord], check: bool }

// The value of `items`, with `here` for '.' if it has an address. In a
// `check`, an .assert's, there is defined(NAME). It is itself `depth`
// deep.
pub fn value(items: [Word], symbols: Symbols, here: Option[DWord], check: bool, depth: Word) -> Result[DWord, Wrong] {
    let mut p = Parser { at: 0, depth: depth, here: here, check: check };
    let v = p.all(items, symbols);
    if v.is_err() {
        // What cannot be read comes before anything else.
        let mut at = 0;
        while at < items.len() {
            match source::kind(items[at]) {
                UNREAD => return Err(Wrong::Unread(source::number(items[at]))),
                WIDE => at += 3,
                _ => at += 1,
            }
        }
    }
    v
}

impl Parser {
    fn all(inout self, t: [Word], symbols: Symbols) -> Result[DWord, Wrong] {
        if t.len() == 0 { return Err(Wrong::Empty); }
        let v = self.comparison(t, symbols)?;
        if self.at < t.len() { return Err(Wrong::Trailing); }
        Ok(v)
    }

    fn is(self, t: [Word], kind: Word) -> bool { self.at < t.len() && source::kind(t[self.at]) == kind }

    // The operator that is next, or 0.
    fn op(self, t: [Word]) -> Word { if self.is(t, OP) { source::number(t[self.at]) } else { 0 } }

    fn comparison(inout self, t: [Word], symbols: Symbols) -> Result[DWord, Wrong] {
        let a = self.sum(t, symbols)?;
        if !self.is(t, CMP) { return Ok(a); }
        let which = source::number(t[self.at]);
        self.at += 1;
        let b = self.sum(t, symbols)?;
        if self.is(t, CMP) { return Err(Wrong::Chained); }
        let d = a.checked_sub(b).ok_or(Wrong::Large)?;
        let holds = match which {
            EQ => d == 0,
            NE => d != 0,
            LE => d <= 0,
            GE => d >= 0,
            LT => d < 0,
            _ => d > 0,
        };
        Ok(if holds { 1 } else { 0 })
    }

    fn sum(inout self, t: [Word], symbols: Symbols) -> Result[DWord, Wrong] {
        let mut v = self.product(t, symbols)?;
        loop {
            let op = self.op(t);
            if op != '+' as Word && op != '-' as Word { return Ok(v); }
            self.at += 1;
            let b = self.product(t, symbols)?;
            v = (if op == '+' as Word { v.checked_add(b) } else { v.checked_sub(b) }).ok_or(Wrong::Large)?;
        }
    }

    fn product(inout self, t: [Word], symbols: Symbols) -> Result[DWord, Wrong] {
        let mut v = self.atom(t, symbols)?;
        loop {
            let op = self.op(t);
            if op != '*' as Word && op != '/' as Word && op != '%' as Word { return Ok(v); }
            self.at += 1;
            let b = self.atom(t, symbols)?;
            if op == '*' as Word {
                v = v.checked_mul(b).ok_or(Wrong::Large)?;
            } else if b == 0 {
                return Err(Wrong::ByZero);
            } else {
                v = if op == '/' as Word { v / b } else { v % b };
            }
        }
    }

    fn atom(inout self, t: [Word], symbols: Symbols) -> Result[DWord, Wrong] {
        if self.at == t.len() { return Err(Wrong::End); }
        let item = t[self.at];
        let n = source::number(item);
        self.at += 1;
        match source::kind(item) {
            NUMBER => Ok(n as DWord),
            WIDE => {
                self.at += 2;
                Ok(source::wide(t, self.at - 3))
            }
            NAME if n == names::DEFINED && self.op(t) == '(' as Word => self.defined(t, symbols),
            NAME if n == names::HERE => self.here.ok_or(Wrong::NoHere),
            NAME => symbols.get(n).ok_or(Wrong::Undefined(n)),
            OP if n == '(' as Word => {
                self.deeper()?;
                let v = self.comparison(t, symbols)?;
                self.depth -= 1;
                if self.op(t) != ')' as Word { return Err(Wrong::Unclosed); }
                self.at += 1;
                Ok(v)
            }
            OP if n == '+' as Word || n == '-' as Word => {
                self.deeper()?;
                let v = self.atom(t, symbols)?;
                self.depth -= 1;
                Ok(if n == '-' as Word { -v } else { v })
            }
            UNREAD => Err(Wrong::Unread(n)),
            _ => Err(Wrong::Unexpected(item)),
        }
    }

    // What a parenthesis or a sign opens is one level deeper.
    fn deeper(inout self) -> Result[(), Wrong] {
        if self.depth == MAX_DEPTH { return Err(Wrong::Deep); }
        self.depth += 1;
        Ok(())
    }

    // defined(NAME), the '(' next.
    fn defined(inout self, t: [Word], symbols: Symbols) -> Result[DWord, Wrong] {
        if !self.check { return Err(Wrong::NotDefined); }
        self.at += 1;
        if self.at == t.len() { return Err(Wrong::End); }
        let name = self.is(t, NAME);
        let n = source::number(t[self.at]);
        self.at += 1;
        if !name || self.op(t) != ')' as Word { return Err(Wrong::DefinedOne); }
        self.at += 1;
        Ok(if symbols.get(n).is_some() { 1 } else { 0 })
    }
}

// The message for `w` in the operand `t`. What cannot be read begins at
// `rest`.
pub fn message(w: Wrong, t: [Tryte], rest: Word, names: Names) -> String {
    let quoted = fn(what: [Tryte]) format("{}{}", what, repr(t));
    match w {
        Wrong::Undefined(name) => format("undefined symbol {}", repr(names.text(name))),
        Wrong::NoHere => String::of("'.' has no address here"),
        Wrong::Unread(_) => unread(t[rest..]),
        Wrong::Empty => String::of("empty expression"),
        Wrong::End => quoted("unexpected end of "),
        Wrong::Trailing => quoted("trailing input in "),
        Wrong::Deep => quoted("nested more than 100 deep in "),
        Wrong::Large => quoted("value too large in "),
        Wrong::Chained => quoted("comparisons do not chain in "),
        Wrong::ByZero => quoted("division by zero in "),
        Wrong::Unclosed => quoted("missing ')' in "),
        Wrong::NotDefined => String::of("defined() works only in .assert"),
        Wrong::DefinedOne => quoted("defined() takes one name in "),
        Wrong::Unexpected(item) => {
            let n = source::number(item);
            let c: [Tryte; 1] = [n as Tryte];
            let what = if source::kind(item) == CMP { token::comparison(n) } else { String::of(c[..]) };
            format("unexpected {} in {}", repr(what[..]), repr(t))
        }
    }
}

// Why no token can be read from `t`, after its blanks (`token` in expr.rs).
fn unread(t: [Tryte]) -> String {
    let at = text::skip(t, 0);
    match token::fault(t, at) {
        token::Fault::Number(start, end) => format("number too large: {}", repr(t[start..end])),
        token::Fault::Escape(end) => token::unknown_escape(t[at + 2..end]),
        token::Fault::Other => format("cannot parse {}", repr(t)),
    }
}
