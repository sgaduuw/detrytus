//! Assembler expressions: integers, symbols, and + - * / % with
//! parentheses (docs/assembler.md), ported from the original Python
//! tools; comparisons, and in `.assert` `defined(NAME)`, came after.
//!
//! Number forms: decimal (42), balanced ternary (0t+0-), hexadecimal
//! (0x2a) and character literals ('a'). '.' is the current address.
//! A value fits 54 trits, a Tryst `DWord`; past that is an error.
//!
//! Assembling an object (docs/linker.md), some values are not known
//! until the linker places sections and finds external symbols. Those
//! are [`Linear`]: a constant plus whole multiples of named bases.

use std::collections::{HashMap, HashSet};

use crate::pyrepr::repr;
use crate::text::is_space;

pub type Value = i128;

/// The largest value an expression may meet: 54 trits, all `+`.
const VALUE_MAX: Value = (3i128.pow(54) - 1) / 2;
/// How deep parentheses and signs may nest.
const MAX_DEPTH: usize = 100;

/// v, or None past what a value may be: every literal, sum and product
/// comes through here.
fn in_range(v: Option<Value>) -> Option<Value> {
    v.filter(|v| (-VALUE_MAX..=VALUE_MAX).contains(v))
}

pub type Symbols = HashMap<String, Value>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExprError {
    /// A symbol the expression needs is not defined (yet).
    Undefined(String),
    Other(String),
}

impl ExprError {
    pub fn message(&self) -> &str {
        match self {
            ExprError::Undefined(m) | ExprError::Other(m) => m,
        }
    }
}

/// A value the linker finishes: `constant` plus each base times its
/// coefficient. A base is a section of the object being assembled,
/// written `[name]`, or an external symbol by its name. A value with no
/// terms is an ordinary constant.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Linear {
    pub constant: Value,
    /// (base, coefficient), sorted by base, no coefficient 0.
    pub terms: Vec<(String, Value)>,
}

impl Linear {
    pub fn constant(v: Value) -> Self {
        Linear { constant: v, terms: Vec::new() }
    }

    /// v plus one of base.
    pub fn based(v: Value, base: Option<&str>) -> Self {
        let terms = base.map(|b| vec![(b.to_string(), 1)]).unwrap_or_default();
        Linear { constant: v, terms }
    }

    pub fn as_constant(&self) -> Option<Value> {
        self.terms.is_empty().then_some(self.constant)
    }

    /// self + k·other, or None out of range. k is 1 or -1, or self is 0.
    pub fn add_scaled(&self, other: &Linear, k: Value) -> Option<Linear> {
        let sum = |a: Value, b: Value| in_range(a.checked_add(b.checked_mul(k)?));
        let constant = sum(self.constant, other.constant)?;
        let mut terms = self.terms.clone();
        for (base, c) in &other.terms {
            match terms.iter_mut().find(|(b, _)| b == base) {
                Some(slot) => slot.1 = sum(slot.1, *c)?,
                None => terms.push((base.clone(), sum(0, *c)?)),
            }
        }
        terms.retain(|(_, c)| *c != 0);
        terms.sort();
        Some(Linear { constant, terms })
    }

    fn scale(&self, k: Value) -> Option<Linear> {
        Linear::default().add_scaled(self, k)
    }

    /// The bases added and subtracted, when the linker can do it: at most
    /// one of each, each once.
    pub fn split(&self) -> Option<(Option<&str>, Option<&str>)> {
        let (mut plus, mut minus) = (None, None);
        for (base, c) in &self.terms {
            let slot = match c {
                1 => &mut plus,
                -1 => &mut minus,
                _ => return None,
            };
            if slot.is_some() {
                return None;
            }
            *slot = Some(base.as_str());
        }
        Some((plus, minus))
    }
}

/// What assembling an object adds to the symbol table: which symbols
/// lie in a section the linker places (their values are offsets from
/// it), and which names the file defines, so that any other is
/// external rather than not defined yet.
#[derive(Debug, Default, Clone)]
pub struct Relocatable {
    pub bases: HashMap<String, String>,
    pub defined: HashSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Token {
    Number(Value),
    Name(String),
    Op(char),
    /// A comparison: == != < <= > >=.
    Cmp(&'static str),
}

const COMPARISONS: [&str; 6] = ["==", "!=", "<=", ">=", "<", ">"];

fn is_name_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_' || c == '.'
}

fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '$'
}

/// What a backslash escape in a character or string literal stands for.
/// Any other escape is refused, so a typo like `\b` is an error rather
/// than a silent `b`.
pub(crate) fn escape(c: char) -> Option<char> {
    Some(match c {
        'n' => '\n',
        't' => '\t',
        '0' => '\0',
        '\\' | '\'' | '"' => c,
        _ => return None,
    })
}

pub(crate) fn unknown_escape(c: char) -> String {
    format!("unknown escape \\{c}: the escapes are \\n \\t \\0 \\\\ \\' \\\"")
}

fn too_large(text: &str) -> ExprError {
    ExprError::Other(format!("number too large: {}", repr(text)))
}

/// One token at the start of s (whitespace already skipped): the token
/// and its length in bytes, trying the forms in the Python regex's order.
/// Every form but a character literal is ASCII, so its length in
/// characters is its length in bytes.
fn token(s: &str) -> Result<Option<(Token, usize)>, ExprError> {
    let chars: Vec<char> = s.chars().collect();
    let run = |from: usize, ok: &dyn Fn(char) -> bool| -> usize {
        chars[from..].iter().take_while(|c| ok(**c)).count()
    };
    let bytes = |n: usize| -> usize { chars[..n].iter().map(|c| c.len_utf8()).sum() };
    if s.starts_with("0t") {
        let n = run(2, &|c| matches!(c, '-' | '0' | '+'));
        if n > 0 {
            let mut v: Value = 0;
            for &c in &chars[2..2 + n] {
                let t = match c {
                    '-' => -1,
                    '+' => 1,
                    _ => 0,
                };
                v = in_range(v.checked_mul(3).map(|v| v + t)).ok_or_else(|| too_large(s))?;
            }
            return Ok(Some((Token::Number(v), 2 + n)));
        }
    }
    if s.starts_with("0x") {
        let n = run(2, &|c| c.is_ascii_hexdigit());
        if n > 0 {
            let digits: String = chars[2..2 + n].iter().collect();
            let v = in_range(Value::from_str_radix(&digits, 16).ok());
            let v = v.ok_or_else(|| too_large(&digits))?;
            return Ok(Some((Token::Number(v), 2 + n)));
        }
    }
    let n = run(0, &|c| c.is_ascii_digit());
    if n > 0 {
        let digits: String = chars[..n].iter().collect();
        let v = in_range(digits.parse().ok()).ok_or_else(|| too_large(&digits))?;
        return Ok(Some((Token::Number(v), n)));
    }
    if chars.first() == Some(&'\'') {
        // '(?P<char>[^'\\]|\\.)'
        let value = match (chars.get(1), chars.get(2), chars.get(3)) {
            (Some('\\'), Some(&e), Some('\'')) if e != '\n' => {
                Some((escape(e).ok_or_else(|| ExprError::Other(unknown_escape(e)))?, 4))
            }
            (Some(&c), Some('\''), _) if c != '\'' && c != '\\' => Some((c, 3)),
            _ => None,
        };
        if let Some((c, len)) = value {
            return Ok(Some((Token::Number(c as Value), bytes(len))));
        }
    }
    if chars.first().is_some_and(|c| is_name_start(*c)) {
        let n = 1 + run(1, &is_name_char);
        let name: String = chars[..n].iter().collect();
        return Ok(Some((Token::Name(name), n)));
    }
    if let Some(cmp) = COMPARISONS.iter().find(|c| s.starts_with(**c)) {
        return Ok(Some((Token::Cmp(cmp), cmp.len())));
    }
    if let Some(&c) = chars.first()
        && "-+*/%()".contains(c)
    {
        return Ok(Some((Token::Op(c), 1)));
    }
    Ok(None)
}

/// The tokens of text up to one that cannot be read, and where in text
/// what follows the last good one begins, with what is wrong with it.
pub fn read_tokens(text: &str) -> (Vec<Token>, Option<(usize, ExprError)>) {
    let text = text.trim_end_matches(is_space);
    let mut out = Vec::new();
    let mut pos = 0;
    while pos < text.len() {
        let skipped = text[pos..].len() - text[pos..].trim_start_matches(is_space).len();
        let wrong = match token(&text[pos + skipped..]) {
            Ok(Some((tok, len))) => {
                out.push(tok);
                pos += skipped + len;
                continue;
            }
            Ok(None) => ExprError::Other(format!("cannot parse {}", repr(&text[pos..]))),
            Err(e) => e,
        };
        return (out, Some((pos, wrong)));
    }
    (out, None)
}

fn tokens(text: &str) -> Result<Vec<Token>, ExprError> {
    match read_tokens(text) {
        (tokens, None) => Ok(tokens),
        (_, Some((_, wrong))) => Err(wrong),
    }
}

struct Parser<'a> {
    text: &'a str,
    toks: Vec<Token>,
    pos: usize,
    symbols: &'a Symbols,
    reloc: Option<&'a Relocatable>,
    here: Option<Linear>,
    /// How many parentheses and signs are open.
    depth: usize,
    /// Whether `defined(NAME)` may be used: only where every symbol is
    /// known, so its answer cannot depend on where it is asked.
    defined: bool,
}

impl Parser<'_> {
    fn peek_op(&self, ops: &str) -> Option<char> {
        match self.toks.get(self.pos) {
            Some(Token::Op(c)) if ops.contains(*c) => Some(*c),
            _ => None,
        }
    }

    fn take(&mut self) -> Result<Token, ExprError> {
        let tok = self.toks.get(self.pos).cloned();
        let tok =
            tok.ok_or_else(|| ExprError::Other(format!("unexpected end of {}", repr(self.text))))?;
        self.pos += 1;
        Ok(tok)
    }

    fn overflow(&self) -> ExprError {
        ExprError::Other(format!("value too large in {}", repr(self.text)))
    }

    fn parse(&mut self) -> Result<Linear, ExprError> {
        if self.toks.is_empty() {
            return Err(ExprError::Other("empty expression".into()));
        }
        let v = self.comparison()?;
        if self.pos != self.toks.len() {
            return Err(ExprError::Other(format!("trailing input in {}", repr(self.text))));
        }
        Ok(v)
    }

    /// The constant an operation needs: a value the linker still has to
    /// finish cannot be multiplied by another, divided or compared.
    fn known(&self, v: &Linear, what: &str) -> Result<Value, ExprError> {
        v.as_constant().ok_or_else(|| {
            ExprError::Other(format!(
                "cannot {what} an address the linker places in {}",
                repr(self.text)
            ))
        })
    }

    /// One comparison at most, below every arithmetic operator: 1 when
    /// it holds, 0 when not.
    fn comparison(&mut self) -> Result<Linear, ExprError> {
        let v = self.sum()?;
        let Some(Token::Cmp(cmp)) = self.toks.get(self.pos).cloned() else { return Ok(v) };
        self.take()?;
        let rhs = self.sum()?;
        if let Some(Token::Cmp(_)) = self.toks.get(self.pos) {
            let message = format!("comparisons do not chain in {}", repr(self.text));
            return Err(ExprError::Other(message));
        }
        // Two addresses in the same section compare by their distance.
        let diff = v.add_scaled(&rhs, -1).ok_or_else(|| self.overflow())?;
        let d = self.known(&diff, "compare")?;
        let holds = match cmp {
            "==" => d == 0,
            "!=" => d != 0,
            "<" => d < 0,
            "<=" => d <= 0,
            ">" => d > 0,
            _ => d >= 0,
        };
        Ok(Linear::constant(holds as Value))
    }

    fn sum(&mut self) -> Result<Linear, ExprError> {
        let mut v = self.product()?;
        while let Some(op) = self.peek_op("+-") {
            self.take()?;
            let rhs = self.product()?;
            let k = if op == '+' { 1 } else { -1 };
            v = v.add_scaled(&rhs, k).ok_or_else(|| self.overflow())?;
        }
        Ok(v)
    }

    fn product(&mut self) -> Result<Linear, ExprError> {
        let mut v = self.atom()?;
        while let Some(op) = self.peek_op("*/%") {
            self.take()?;
            let rhs = self.atom()?;
            if op == '*' {
                v = match (v.as_constant(), rhs.as_constant()) {
                    (Some(k), _) => rhs.scale(k),
                    (_, Some(k)) => v.scale(k),
                    _ => return Err(self.known(&rhs, "multiply").unwrap_err()),
                }
                .ok_or_else(|| self.overflow())?;
                continue;
            }
            let (a, b) = (self.known(&v, "divide")?, self.known(&rhs, "divide")?);
            if b == 0 {
                return Err(ExprError::Other(format!("division by zero in {}", repr(self.text))));
            }
            let q = a / b; // Rust divides toward zero, as the Python helper does
            v = Linear::constant(if op == '/' { q } else { a - q * b });
        }
        Ok(v)
    }

    /// What a parenthesis or a sign opens, one level deeper.
    fn nested(
        &mut self,
        inner: fn(&mut Self) -> Result<Linear, ExprError>,
    ) -> Result<Linear, ExprError> {
        if self.depth == MAX_DEPTH {
            let message = format!("nested more than {MAX_DEPTH} deep in {}", repr(self.text));
            return Err(ExprError::Other(message));
        }
        self.depth += 1;
        let v = inner(self)?;
        self.depth -= 1;
        Ok(v)
    }

    fn atom(&mut self) -> Result<Linear, ExprError> {
        match self.take()? {
            Token::Number(v) => Ok(Linear::constant(v)),
            Token::Name(name) if name == "defined" && self.peek_op("(").is_some() => {
                self.defined_call().map(Linear::constant)
            }
            Token::Name(name) => self.symbol(&name),
            Token::Op('(') => {
                let v = self.nested(Self::comparison)?;
                if self.peek_op(")").is_none() {
                    return Err(ExprError::Other(format!("missing ')' in {}", repr(self.text))));
                }
                self.take()?;
                Ok(v)
            }
            Token::Op(c) if c == '+' || c == '-' => {
                let v = self.nested(Self::atom)?;
                if c == '-' { v.scale(-1).ok_or_else(|| self.overflow()) } else { Ok(v) }
            }
            Token::Op(c) => Err(ExprError::Other(format!(
                "unexpected {} in {}",
                repr(&c.to_string()),
                repr(self.text)
            ))),
            Token::Cmp(c) => {
                Err(ExprError::Other(format!("unexpected {} in {}", repr(c), repr(self.text))))
            }
        }
    }

    /// `defined(NAME)`, the '(' next: 1 if NAME is a symbol, else 0.
    fn defined_call(&mut self) -> Result<Value, ExprError> {
        if !self.defined {
            return Err(ExprError::Other("defined() works only in .assert".into()));
        }
        self.take()?;
        let name = match (self.take()?, self.peek_op(")")) {
            (Token::Name(name), Some(_)) => name,
            _ => {
                let message = format!("defined() takes one name in {}", repr(self.text));
                return Err(ExprError::Other(message));
            }
        };
        self.take()?;
        Ok(self.symbols.contains_key(&name) as Value)
    }

    fn symbol(&self, name: &str) -> Result<Linear, ExprError> {
        if name == "." {
            return self
                .here
                .clone()
                .ok_or_else(|| ExprError::Undefined("'.' has no address here".into()));
        }
        if let Some(&v) = self.symbols.get(name) {
            let base = self.reloc.and_then(|r| r.bases.get(name));
            return Ok(Linear::based(v, base.map(String::as_str)));
        }
        match self.reloc {
            // A name the object does not define is the linker's to find.
            Some(r) if !r.defined.contains(name) => Ok(Linear::based(0, Some(name))),
            _ => Err(ExprError::Undefined(format!("undefined symbol {}", repr(name)))),
        }
    }
}

/// The value of text, with '.' standing for here when it is known.
pub fn evaluate(text: &str, symbols: &Symbols, here: Option<Value>) -> Result<Value, ExprError> {
    let here = here.map(Linear::constant);
    Ok(evaluate_linear(text, symbols, None, here)?.constant)
}

/// The value of text in an object being assembled: symbols in a section
/// the linker places, and names the object does not define, give terms.
/// With no `reloc`, the result is always a constant.
pub fn evaluate_linear(
    text: &str,
    symbols: &Symbols,
    reloc: Option<&Relocatable>,
    here: Option<Linear>,
) -> Result<Linear, ExprError> {
    let toks = tokens(text)?;
    Parser { text, toks, pos: 0, symbols, reloc, here, depth: 0, defined: false }.parse()
}

/// The value of an `.assert` condition: as `evaluate`, with every
/// symbol known, so `defined(NAME)` may be asked. A check has no
/// address of its own, so '.' is not defined in one.
pub fn evaluate_check(
    text: &str,
    symbols: &Symbols,
    reloc: Option<&Relocatable>,
) -> Result<Value, ExprError> {
    let toks = tokens(text)?;
    let v = Parser { text, toks, pos: 0, symbols, reloc, here: None, depth: 0, defined: true }
        .parse()?;
    v.as_constant().ok_or_else(|| {
        ExprError::Other(format!("{} depends on where the linker puts things", repr(text)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval(text: &str) -> Result<Value, ExprError> {
        let symbols: Symbols = [("x".to_string(), 10)].into_iter().collect();
        evaluate(text, &symbols, Some(100))
    }

    #[test]
    fn numbers_in_every_form() {
        assert_eq!(eval("42"), Ok(42));
        assert_eq!(eval("0t+0-"), Ok(8));
        assert_eq!(eval("0x2a"), Ok(42));
        assert_eq!(eval("'a'"), Ok(97));
        assert_eq!(eval("'\\n'"), Ok(10));
        assert_eq!(eval("'é'"), Ok(233));
    }

    #[test]
    fn precedence_and_division() {
        assert_eq!(eval("1 + 2 * 3"), Ok(7));
        assert_eq!(eval("(1 + 2) * 3"), Ok(9));
        assert_eq!(eval("-7 / 2"), Ok(-3));
        assert_eq!(eval("-7 % 2"), Ok(-1));
        assert_eq!(eval("x * 2 + ."), Ok(120));
        assert_eq!(eval("- -3"), Ok(3));
    }

    #[test]
    fn errors_read_as_in_python() {
        let msg = |t: &str| eval(t).unwrap_err().message().to_string();
        assert_eq!(msg("y"), "undefined symbol 'y'");
        assert!(matches!(eval("y"), Err(ExprError::Undefined(_))));
        assert_eq!(msg("1 @ 2"), "cannot parse ' @ 2'");
        assert_eq!(msg("1 / 0"), "division by zero in '1 / 0'");
        assert_eq!(msg("(1"), "missing ')' in '(1'");
        assert_eq!(msg("1 +"), "unexpected end of '1 +'");
        assert_eq!(msg("1 2"), "trailing input in '1 2'");
        assert_eq!(msg(")"), "unexpected ')' in ')'");
        assert_eq!(msg(""), "empty expression");
        let undefined = evaluate(".", &Symbols::new(), None).unwrap_err();
        assert_eq!(undefined, ExprError::Undefined("'.' has no address here".into()));
    }

    #[test]
    fn comparisons_give_one_or_zero_below_arithmetic() {
        assert_eq!(eval("x == 10"), Ok(1));
        assert_eq!(eval("x != 10"), Ok(0));
        assert_eq!(eval("x * 2 > 19"), Ok(1));
        assert_eq!(eval("x <= 9"), Ok(0));
        assert_eq!(eval("x <= 10"), Ok(1));
        assert_eq!(eval("x < 10"), Ok(0));
        assert_eq!(eval("x > 10"), Ok(0));
        assert_eq!(eval("x >= 11"), Ok(0));
        assert_eq!(eval("x >= 10"), Ok(1));
        assert_eq!(eval("1 < 2"), Ok(1));
        assert_eq!(eval("(1 < 2) + (3 < 2)"), Ok(1));
        let msg = |t: &str| eval(t).unwrap_err().message().to_string();
        assert_eq!(msg("1 < 2 < 3"), "comparisons do not chain in '1 < 2 < 3'");
        assert_eq!(msg("== 1"), "unexpected '==' in '== 1'");
    }

    #[test]
    fn defined_asks_whether_a_symbol_exists_but_only_in_a_check() {
        let symbols: Symbols = [("x".to_string(), 10)].into_iter().collect();
        let check = |t: &str| evaluate_check(t, &symbols, None);
        assert_eq!(check("defined(x)"), Ok(1));
        assert_eq!(check("defined(y) == 0"), Ok(1));
        assert_eq!(check("defined(x) * x"), Ok(10));
        let msg = check("defined(1)").unwrap_err().message().to_string();
        assert_eq!(msg, "defined() takes one name in 'defined(1)'");
        let msg = eval("defined(x)").unwrap_err().message().to_string();
        assert_eq!(msg, "defined() works only in .assert");
        // Without the parenthesis it is an ordinary name.
        assert_eq!(
            check("defined"),
            Err(ExprError::Undefined("undefined symbol 'defined'".into()))
        );
    }

    #[test]
    fn fallbacks_follow_the_regex_order() {
        // "0x" without digits is 0 then the name "x"; "0t" likewise.
        assert_eq!(eval("0x"), Err(ExprError::Other("trailing input in '0x'".into())));
        assert_eq!(eval("0t"), Err(ExprError::Other("trailing input in '0t'".into())));
    }
}
