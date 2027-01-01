// The tokens of an operand (`token` in expr.rs), from its text alone.

use text;
use text::is_digit;
use text::is_name_char;
use text::is_name_start;
use text::run;

pub enum Token {
    Number(DWord),
    Name,
    Op(Tryte),
    Cmp(Word),          // one of the six below
    Local,              // 1b or 1f
    Bad,                // nothing that can be read
}

pub const EQ: Word = 0;
pub const NE: Word = 1;
pub const LE: Word = 2;
pub const GE: Word = 3;
pub const LT: Word = 4;
pub const GT: Word = 5;

// How one of them is written.
pub fn comparison(c: Word) -> String {
    String::of(match c {
        EQ => "==",
        NE => "!=",
        LE => "<=",
        GE => ">=",
        LT => "<",
        _ => ">",
    })
}

// Where the digits at `at` end if they and the b or f after them refer
// to a local label, or else `at`. The Rust replaces every 1b and 1f in
// an operand before it reads any token, so this looks at the text around
// them and not at the tokens: 0t+0b ends in one, 'a'1b does not.
pub fn local_end(t: [Tryte], at: Word) -> Word {
    // First, so that a walk over a run of digits reads it once.
    if at > 0 && !text::inside(t, at - 1) && (is_name_char(t[at - 1]) || t[at - 1] == '\'') {
        return at;
    }
    let end = run(t, at, is_digit);
    if end == at || end == t.len() || t[end] != 'b' && t[end] != 'f' { return at; }
    if end + 1 < t.len() && is_name_char(t[end + 1]) { return at; }
    end
}

// The first reference from `at` on: where it is, and its digits' end.
pub fn find_local(t: [Tryte], at: Word) -> Option[(Word, Word)] {
    let mut i = at;
    while i < t.len() {
        let end = local_end(t, i);
        if end > i { return Some((i, end)); }
        i += if t[i] < 0 { 2 } else { 1 };
    }
    None
}

pub fn escape(c: Tryte) -> Option[Tryte] {
    match c {
        'n' => Some('\n'),
        't' => Some('\t'),
        '0' => Some('\0'),
        '\\' | '\'' | '"' => Some(c),
        _ => None,
    }
}

pub fn is_hex(c: Tryte) -> bool { is_digit(c) || c >= 'a' && c <= 'f' || c >= 'A' && c <= 'F' }

pub fn is_trit(c: Tryte) -> bool { c == '-' || c == '0' || c == '+' }

// The number `t` writes, or None past what a DWord holds.
pub fn digits(t: [Tryte], radix: DWord) -> Option[DWord] {
    let mut v: DWord = 0;
    for c in t {
        let d = match c {
            '0'..='9' => c - '0',
            'a'..='f' => c - 'a' + 10,
            'A'..='F' => c - 'A' + 10,
            '+' => 1,
            _ => -1,            // '-', a trit
        };
        v = v.checked_mul(radix)?.checked_add(d as DWord)?;
    }
    Some(v)
}

fn number(v: Option[DWord], end: Word) -> (Token, Word) {
    match v {
        Some(v) => (Token::Number(v), end),
        None => (Token::Bad, end),
    }
}

// The token at `at`, where there is a character and no blank, and where
// it ends.
pub fn next(t: [Tryte], at: Word) -> (Token, Word) {
    let c = t[at];
    let after = if at + 1 < t.len() { t[at + 1] } else { 0 };
    if is_digit(c) {
        if c == '0' && after == 't' {
            let end = trits_end(t, at + 2);
            if end > at + 2 { return number(digits(t[at + 2..end], 3), end); }
        }
        if c == '0' && after == 'x' {
            let end = run(t, at + 2, is_hex);
            if end > at + 2 { return number(digits(t[at + 2..end], 16), end); }
        }
        let end = local_end(t, at);
        if end > at { return (Token::Local, end + 1); }
        let end = run(t, at, is_digit);
        return number(digits(t[at..end], 10), end);
    }
    if is_name_start(c) { return (Token::Name, run(t, at, is_name_char)); }
    match c {
        '\'' => character(t, at),
        '=' if after == '=' => (Token::Cmp(EQ), at + 2),
        '!' if after == '=' => (Token::Cmp(NE), at + 2),
        '<' if after == '=' => (Token::Cmp(LE), at + 2),
        '>' if after == '=' => (Token::Cmp(GE), at + 2),
        '<' => (Token::Cmp(LT), at + 1),
        '>' => (Token::Cmp(GT), at + 1),
        '-' | '+' | '*' | '/' | '%' | '(' | ')' => (Token::Op(c), at + 1),
        _ => (Token::Bad, at),
    }
}

// Where the trits from `at` end: before the zeros of a 0b or 00f.
fn trits_end(t: [Tryte], at: Word) -> Word {
    let end = run(t, at, is_trit);
    let mut zeros = end;
    while zeros > at && t[zeros - 1] == '0' { zeros -= 1; }
    if zeros > at && local_end(t, zeros) > zeros { zeros } else { end }
}

// 'c' or '\n': the character's number.
fn character(t: [Tryte], at: Word) -> (Token, Word) {
    let get = fn(i: Word) if at + i < t.len() { t[at + i] } else { 0 };
    match (get(1), get(2), get(3)) {
        ('\\', e, '\'') => match escape(e) {
            Some(v) => (Token::Number(v as DWord), at + 4),
            None => (Token::Bad, at),
        },
        (lead, low, '\'') if lead < 0 => {
            (Token::Number((-1 - lead as DWord) * 9842 + low as DWord + 9842), at + 4)
        }
        (c, '\'', _) if c >= 0 && c != '\'' && c != '\\' => (Token::Number(c as DWord), at + 3),
        _ => (Token::Bad, at),
    }
}

// Why there is no token at `at`: a number too large, by the text that
// says so, or a character after a backslash that is no escape, by where
// it ends.
pub enum Fault { Number(Word, Word), Escape(Word), Other }

pub fn fault(t: [Tryte], at: Word) -> Fault {
    if at == t.len() { return Fault::Other; }
    let after = if at + 1 < t.len() { t[at + 1] } else { 0 };
    if is_digit(t[at]) {
        // The Rust quotes all that follows for trits, and else the digits.
        if t[at] == '0' && after == 't' { return Fault::Number(at, t.len()); }
        if t[at] == '0' && after == 'x' { return Fault::Number(at + 2, run(t, at + 2, is_hex)); }
        return Fault::Number(at, run(t, at, is_digit));
    }
    if t[at] == '\'' && after == '\\' && at + 2 < t.len() {
        let end = at + (if t[at + 2] < 0 { 4 } else { 3 });
        if end < t.len() && t[end] == '\'' { return Fault::Escape(end); }
    }
    Fault::Other
}

pub fn unknown_escape(c: [Tryte]) -> String {
    format("unknown escape \\{}: the escapes are \\n \\t \\0 \\\\ \\' \\\"", c)
}

fn is(t: [Tryte], v: DWord) -> bool {
    match next(t, 0) {
        (Token::Number(n), end) => n == v && end == t.len(),
        _ => false,
    }
}

fn is_bad(t: [Tryte]) -> bool {
    match next(t, 0) {
        (Token::Bad, _) => true,
        _ => false,
    }
}

#[test]
fn numbers_in_three_bases_up_to_54_trits() {
    let most: DWord = 29074868501520029845195084;
    assert(is("42", 42) && is("007", 7) && is("0t+0-", 8) && is("0t-", -1) && is("0x2aF", 687));
    assert(is("29074868501520029845195084", most) && is("0x180cd7c79aad1080fa894c", most));
    assert(is("0t++++++++++++++++++++++++++++++++++++++++++++++++++++++", most));
    assert(is_bad("29074868501520029845195085"));
    assert(is_bad("0x180cd7c79aad1080fa894d"));
    assert(is_bad("0t+000000000000000000000000000000000000000000000000000000"));
}

#[test]
fn a_character_is_a_number() {
    assert(is("'a'", 97) && is("'\\n'", 10) && is("'\\''", 39) && is("'\"'", 34));
    assert(is("'⚒'", 0x2692));
    assert(is_bad("'\\b'") && is_bad("'''") && is_bad("'\\'") && is_bad("'ab'") && is_bad("'"));
    assert(is_bad("'\\⚒'"));
}

#[test]
fn local_references_are_found_in_the_text() {
    // Where the token ends if it is a reference, and -1 if it is not.
    let end = fn(t: [Tryte], at: Word) {
        match next(t, at) {
            (Token::Local, end) => end,
            _ => -1,
        }
    };
    assert_eq(end("1b", 0), 2);
    assert_eq(end("12f+1", 0), 3);
    assert_eq(end("0b", 0), 2);
    assert_eq(end("1bx", 0), -1);
    assert_eq(end("0x1b", 0), -1);
    assert_eq(end("'a'1b", 3), -1);
    // 0t+ and 0b, but 0t0, 1 and b.
    let (_, plus) = next("0t+0b", 0);
    assert_eq(plus, 3);
    assert_eq(end("0t+0b", 3), 5);
    assert_eq(end("0t01b", 3), -1);
}
