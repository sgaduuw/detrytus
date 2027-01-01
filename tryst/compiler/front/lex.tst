// The tokens of a file (lex.rs).
//
// A character may be two trytes, the first below 0, and the second may be
// any number, a quote's too. So this goes by characters.

use asm::decimal;
use asm::names::Names;
use asm::text::is_digit;
use asm::text::run;
use asm::token;
use fault::Fault;
use known;

#[derive(Copy, Clone)]
pub enum Tok {
    Ident(Word),        // a name
    Int(DWord),
    Float(Word),        // its text, as a name, until its type is known
    Str(Word),          // its trytes, as a name
    Char(Word),         // a code point
    Fixed(Word),        // a keyword or punctuation, by its number in `known`
}

#[derive(Copy, Clone)]
pub struct Token { pub tok: Tok, pub line: Word }

const DWORD_MAX: DWord = 29074868501520029845195084;

fn fail[T](line: Word, sink message: String) -> Result[T, Fault] {
    Err(Fault { line: line, message: message })
}

// The tryte at `i`, or 0 past the end, which is no character looked for.
fn at(s: [Tryte], i: Word) -> Tryte { if i < s.len() { s[i] } else { 0 } }

fn is_word(c: Tryte) -> bool {
    match c {
        'a'..='z' | 'A'..='Z' | '0'..='9' | '_' => true,
        _ => false,
    }
}

pub fn tokens(s: [Tryte], inout names: Names) -> Result[Vec[Token], Fault] {
    let mut out: Vec[Token] = Vec::new();
    let mut line = 1;
    let mut i = 0;
    while i < s.len() {
        let c = s[i];
        let next = at(s, i + 1);
        let tok = match c {
            '\n' => { line += 1; i += 1; continue; }
            ' ' | '\t' | 12 | 13 => { i += 1; continue; }
            '/' if next == '/' => { i = run(s, i, fn(c) c != '\n'); continue; }
            '/' if next == '*' => { i = comment(s, i, inout line)?; continue; }
            'a'..='z' | 'A'..='Z' | '_' => {
                let end = run(s, i, is_word);
                let n = names.id(s[i..end]);
                i = end;
                if known::is_keyword(n) { Tok::Fixed(n) } else { Tok::Ident(n) }
            }
            // A tuple's field: digits only, so that `t.0.1` is two fields.
            // A number past any tuple's is refused by the parser.
            '0'..='9' if after_dot(out) => {
                let end = run(s, i, is_digit);
                let n = token::digits(s[i..end], 10).unwrap_or(DWORD_MAX);
                i = end;
                Tok::Int(n)
            }
            '0'..='9' => match number(s, i, inout names) {
                Ok((tok, end)) => { i = end; tok }
                Err(message) => return fail(line, message),
            },
            '\'' => {
                if next == '\'' { return fail(line, String::of("empty character literal")); }
                let (c, end) = if next == '\n' { (0, i + 1) } else {
                    match character(s, i + 1) {
                        Ok(c) => c,
                        Err(message) => return fail(line, message),
                    }
                };
                if at(s, end) != '\'' {
                    return fail(line, String::of("character literal not closed"));
                }
                i = end + 1;
                Tok::Char(c)
            }
            '"' => {
                let text = string(s, inout i, line)?;
                Tok::Str(names.id(text[..]))
            }
            _ => {
                let Some(n) = punct(s[i..], names) else {
                    return fail(line, format("unexpected character {}", shown(s, i, "'")));
                };
                i += names.text(n).len();
                Tok::Fixed(n)
            }
        };
        out.push(Token { tok: tok, line: line });
    }
    Ok(out)
}

fn after_dot(out: Vec[Token]) -> bool {
    match out.last() {
        Some(Token { tok: Tok::Fixed(n), .. }) => n == known::DOT,
        _ => false,
    }
}

// The longest punctuation `s` begins with.
fn punct(s: [Tryte], names: Names) -> Option[Word] {
    let mut n = s.len().min(3);
    while n > 0 {
        let id = names.find(s[..n]);
        if known::is_punct(id) { return Some(id); }
        n -= 1;
    }
    None
}

// Where the comment at `i` ends. Comments nest.
fn comment(s: [Tryte], i: Word, inout line: Word) -> Result[Word, Fault] {
    let start = line;
    let mut depth = 1;
    let mut i = i + 2;
    while depth > 0 {
        if i >= s.len() { return fail(start, String::of("comment not closed")); }
        let next = at(s, i + 1);
        match s[i] {
            '*' if next == '/' => { depth -= 1; i += 2; }
            '/' if next == '*' => { depth += 1; i += 2; }
            '\n' => { line += 1; i += 1; }
            c => i += if c < 0 { 2 } else { 1 },
        }
    }
    Ok(i)
}

// The trytes of the string at `i`, which moves past it.
fn string(s: [Tryte], inout i: Word, line: Word) -> Result[String, Fault] {
    let mut out = String::new();
    i += 1;
    loop {
        if i >= s.len() || s[i] == '\n' || s[i] == '\\' && i + 1 == s.len() {
            return fail(line, String::of("string not closed"));
        }
        if s[i] == '"' { break; }
        if s[i] == '\\' {
            match character(s, i) {
                Ok((c, end)) => { out.push(c); i = end; }
                Err(message) => return fail(line, message),
            }
        } else {
            let end = run(s, i, fn(c) c != '"' && c != '\\' && c != '\n');
            out.append(s[i..end]);
            i = end;
        }
    }
    i += 1;
    Ok(out)
}

// The code point at `i`, where there is a character, and where it ends.
fn code_point(s: [Tryte], i: Word) -> (Word, Word) {
    if s[i] >= 0 { return (s[i] as Word, i + 1); }
    ((-1 - s[i] as Word) * 9842 + s[i + 1] as Word + 9842, i + 2)
}

// One character of a literal, with the escapes.
fn character(s: [Tryte], i: Word) -> Result[(Word, Word), String] {
    if i >= s.len() { return Err(String::of("literal not closed")); }
    if s[i] != '\\' { return Ok(code_point(s, i)); }
    if i + 1 == s.len() { return Err(String::of("literal not closed")); }
    match token::escape(s[i + 1]) {
        Some(c) => Ok((c as Word, i + 2)),
        None => Err(format("unknown escape \\{}", shown(s, i + 1, ""))),
    }
}

// The character at `i` for a message, in quotes: a control character as
// its escape, and one past ASCII with its number, since many of those look
// like another or like nothing.
fn shown(s: [Tryte], i: Word, quote: [Tryte]) -> String {
    let (c, end) = code_point(s, i);
    let mut out = String::of(quote);
    match c {
        0 => out.append("\\0"),
        '\t' => out.append("\\t"),
        '\n' => out.append("\\n"),
        13 => out.append("\\r"),
        1..=31 | 127..=159 => {
            out.append("\\u{");
            hex(inout out, c, 1, "0123456789abcdef");
            out.append("}");
        }
        _ => out.append(s[i..end]),
    }
    out.append(quote);
    if c > 159 {
        out.append(" (U+");
        hex(inout out, c, 4, "0123456789ABCDEF");
        out.append(")");
    }
    out
}

// `n` in base 16, in at least `width` digits.
fn hex(inout out: String, n: Word, width: Word, digits: [Tryte]) {
    if n > 15 || width > 1 { hex(inout out, n / 16, width - 1, digits); }
    out.push(digits[n % 16] as Word);
}

// The number at `i`, and where it ends.
fn number(s: [Tryte], i: Word, inout names: Names) -> Result[(Tok, Word), String] {
    let next = at(s, i + 1);
    let (tok, end) = if s[i] == '0' && (next == 't' || next == 'T') {
        let end = run(s, i + 2, fn(c) c == '+' || c == '0' || c == '-');
        if end == i + 2 { return Err(String::of("0t needs trits")); }
        (integer(s[i + 2..end], 3), end)
    } else if s[i] == '0' && (next == 'x' || next == 'X') {
        let end = run(s, i + 2, fn(c) is_digit(c) || c >= 'a' && c <= 'f' || c >= 'A' && c <= 'F');
        if end == i + 2 { return Err(String::of("bad hexadecimal literal")); }
        (integer(s[i + 2..end], 16), end)
    } else {
        let end = run(s, i, is_digit);
        // A point makes a float only before a digit: `0..5` and `1.x` are
        // an integer, then punctuation.
        if at(s, end) == '.' && is_digit(at(s, end + 1)) {
            let mut end = run(s, end + 1, is_digit);
            if at(s, end) == 'e' || at(s, end) == 'E' {
                let signed = at(s, end + 1) == '+' || at(s, end + 1) == '-';
                let digits = end + (if signed { 2 } else { 1 });
                end = run(s, digits, is_digit);
                if end == digits { return Err(String::of("bad number")); }
            }
            let text = s[i..end];
            (match decimal::from_decimal(text) {
                Some(_) => Ok(Tok::Float(names.id(text))),
                None => Err(String::of("float literal's exponent is too large")),
            }, end)
        } else {
            (integer(s[i..end], 10), end)
        }
    };
    if is_word(at(s, end)) { return Err(String::of("bad number")); }
    // That a number is too large is said only of one that is well formed.
    Ok((tok?, end))
}

fn integer(digits: [Tryte], radix: DWord) -> Result[Tok, String] {
    match token::digits(digits, radix) {
        Some(n) => Ok(Tok::Int(n)),
        None => Err(String::of("literal does not fit a dword")),
    }
}
