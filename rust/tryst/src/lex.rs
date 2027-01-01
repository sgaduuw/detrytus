//! Tryst tokens (docs/tryst.md section 2).
//!
//! Public only for the crate's integration tests (tests/), which test it
//! directly; not a stable interface. `compile` is the entry.

use crate::Error;
pub use detrytus_tc::lex::{TRYTE_MAX, WORD_MAX};

/// The largest integer literal: a `DWord`'s, the widest integer type.
/// Below it the checker holds a literal to the type expected of it
/// (section 3, R39).
pub const DWORD_MAX: i128 = (3i128.pow(crate::types::DWORD_TRITS) - 1) / 2;

const TOO_BIG: &str = "literal does not fit a dword";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tok {
    Ident(String),
    Int(i128),
    /// A float literal's text, converted when its type is known
    /// (docs/tryst.md section 3).
    Float(String),
    /// A string literal as trytes (section 10).
    Str(Vec<i64>),
    /// A character literal's code point.
    Char(i64),
    /// A keyword, or a word reserved for a later stage, which the
    /// parser refuses by name.
    Keyword(&'static str),
    Punct(&'static str),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub tok: Tok,
    pub line: usize,
}

const KEYWORDS: &[&str] = &[
    "as", "break", "const", "continue", "else", "enum", "extern", "false", "fn", "for", "if",
    "impl", "in", "inout", "let", "loop", "match", "mod", "mut", "pub", "return", "self", "sink",
    "static", "struct", "trait", "true", "type", "unsafe", "use", "where", "while", "from",
    // Reserved, and never to be used (docs/tryst.md section 12).
    "async", "await", "dyn",
];

/// Longest first, so a prefix never hides a longer token. There is no
/// `~` or `^`: docs/tryst.md section 4. `?` is postfix, section 18.
const PUNCTS: &[&str] = &[
    "<<=", ">>=", "<=>", "..", "::", "->", "=>", "<<", ">>", "<=", ">=", "==", "!=", "&&", "||",
    "+=", "-=", "*=", "/=", "%=", "&=", "|=", "+", "-", "*", "/", "%", "<", ">", "=", "!", "&",
    "|", ":", ";", ",", ".", "?", "(", ")", "{", "}", "[", "]", "#",
];

/// The first code point that needs two trytes (the largest tryte value
/// plus one, which is also the divisor of the string encoding).
const ONE_TRYTE_END: i64 = TRYTE_MAX as i64 + 1;

/// The tokens of a text on its own.
pub fn tokens(src: &str, file: &str) -> Result<Vec<Token>, Error> {
    crate::cases::text(src, file);
    tokens_of(src, file)
}

/// The tokens of a file of the program.
pub(crate) fn tokens_of(src: &str, file: &str) -> Result<Vec<Token>, Error> {
    let chars: Vec<char> = src.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    let mut line = 1;
    let err = |line: usize, msg: String| Error::new(file, line, msg);
    while i < chars.len() {
        let c = chars[i];
        if c == '\n' {
            line += 1;
            i += 1;
        } else if c.is_ascii_whitespace() {
            i += 1;
        } else if c == '/' && chars.get(i + 1) == Some(&'/') {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && chars.get(i + 1) == Some(&'*') {
            let start = line;
            let mut depth = 1;
            i += 2;
            while depth > 0 {
                match (chars.get(i), chars.get(i + 1)) {
                    (None, _) => return Err(err(start, "comment not closed".into())),
                    (Some('*'), Some('/')) => {
                        depth -= 1;
                        i += 2;
                    }
                    (Some('/'), Some('*')) => {
                        depth += 1;
                        i += 2;
                    }
                    (Some('\n'), _) => {
                        line += 1;
                        i += 1;
                    }
                    _ => i += 1,
                }
            }
        } else if c.is_ascii_alphabetic() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            let tok = match KEYWORDS.iter().find(|k| **k == word) {
                Some(k) => Tok::Keyword(k),
                None => Tok::Ident(word),
            };
            out.push(Token { tok, line });
        } else if c.is_ascii_digit()
            && matches!(out.last(), Some(Token { tok: Tok::Punct("."), .. }))
        {
            // A tuple field, `t.0` (section 16): digits only, so `t.0.1`
            // is two fields and not the float `0.1`.
            let start = i;
            while chars.get(i).is_some_and(|c| c.is_ascii_digit()) {
                i += 1;
            }
            let digits: String = chars[start..i].iter().collect();
            // One past any tuple's is refused by the parser, which knows
            // that it is a field; the largest literal stands for it.
            let n = digits.parse().map_or(DWORD_MAX, |n: i128| n.min(DWORD_MAX));
            out.push(Token { tok: Tok::Int(n), line });
        } else if c.is_ascii_digit() {
            let (tok, next) = number(&chars, i).map_err(|m| err(line, m))?;
            out.push(Token { tok, line });
            i = next;
        } else if c == '\'' {
            if chars.get(i + 1) == Some(&'\'') {
                return Err(err(line, "empty character literal".into()));
            }
            if chars.get(i + 1) == Some(&'\n') {
                return Err(err(line, "character literal not closed".into()));
            }
            let (cp, next) = escaped(&chars, i + 1).map_err(|m| err(line, m))?;
            if chars.get(next) != Some(&'\'') {
                return Err(err(line, "character literal not closed".into()));
            }
            out.push(Token { tok: Tok::Char(cp), line });
            i = next + 1;
        } else if c == '"' {
            let mut text = Vec::new();
            i += 1;
            loop {
                match chars.get(i) {
                    None | Some('\n') => return Err(err(line, "string not closed".into())),
                    Some('\\') if chars.get(i + 1).is_none() => {
                        return Err(err(line, "string not closed".into()));
                    }
                    Some('"') => break,
                    _ => {
                        let (cp, next) = escaped(&chars, i).map_err(|m| err(line, m))?;
                        encode(cp, &mut text);
                        i = next;
                    }
                }
            }
            out.push(Token { tok: Tok::Str(text), line });
            i += 1;
        } else {
            let rest: String = chars[i..chars.len().min(i + 3)].iter().collect();
            let Some(p) = PUNCTS.iter().find(|p| rest.starts_with(**p)) else {
                return Err(err(line, format!("unexpected character {}", shown(c, "'"))));
            };
            out.push(Token { tok: Tok::Punct(p), line });
            i += p.chars().count();
        }
    }
    Ok(out)
}

/// A code point as trytes (docs/tryst.md section 10): one tryte up to
/// the largest, else a negative lead and a non-negative tail, so a
/// negative tryte always begins a character.
fn encode(cp: i64, out: &mut Vec<i64>) {
    if cp < ONE_TRYTE_END {
        out.push(cp);
    } else {
        let rest = cp - ONE_TRYTE_END;
        out.push(-(1 + rest / ONE_TRYTE_END));
        out.push(rest % ONE_TRYTE_END);
    }
}

/// An integer or float literal at `start`.
fn number(chars: &[char], start: usize) -> Result<(Tok, usize), String> {
    let mut i = start;
    let prefix = |c: char| chars.get(start + 1).is_some_and(|x| x.eq_ignore_ascii_case(&c));
    let digits_from = |mut j: usize| {
        while chars.get(j).is_some_and(|c| c.is_ascii_digit()) {
            j += 1;
        }
        j
    };
    let tok = if chars[start] == '0' && prefix('t') {
        i += 2;
        let mut v = Some(0i128);
        let digits = i;
        while let Some(d) = chars.get(i).and_then(|c| match c {
            '+' => Some(1),
            '0' => Some(0),
            '-' => Some(-1),
            _ => None,
        }) {
            v = v.and_then(|v| v.checked_mul(3)?.checked_add(d));
            i += 1;
        }
        if i == digits {
            return Err("0t needs trits".into());
        }
        integer(v)
    } else if chars[start] == '0' && prefix('x') {
        i += 2;
        let digits = i;
        while chars.get(i).is_some_and(|c| c.is_ascii_hexdigit()) {
            i += 1;
        }
        let text: String = chars[digits..i].iter().collect();
        if text.is_empty() {
            return Err("bad hexadecimal literal".into());
        }
        integer(i128::from_str_radix(&text, 16).ok())
    } else {
        i = digits_from(start);
        // A point makes a float only before a digit: `0..5` and `1.x`
        // are an integer, then punctuation.
        let is_float =
            chars.get(i) == Some(&'.') && chars.get(i + 1).is_some_and(|c| c.is_ascii_digit());
        if is_float {
            i = digits_from(i + 1);
            if chars.get(i).is_some_and(|c| c.eq_ignore_ascii_case(&'e')) {
                let mut j = i + 1;
                if matches!(chars.get(j), Some('+' | '-')) {
                    j += 1;
                }
                let end = digits_from(j);
                if end == j {
                    return Err("bad number".into());
                }
                i = end;
            }
            let text: String = chars[start..i].iter().collect();
            match readable(&text) {
                true => Ok(Tok::Float(text)),
                false => Err("float literal's exponent is too large".into()),
            }
        } else {
            let text: String = chars[start..i].iter().collect();
            integer(text.parse().ok())
        }
    };
    if chars.get(i).is_some_and(|c| c.is_ascii_alphanumeric() || *c == '_') {
        return Err("bad number".into());
    }
    // That a number is too large is said only of one that is well formed.
    Ok((tok?, i))
}

/// An integer literal of the value `v`, `None` if past an `i128`.
fn integer(v: Option<i128>) -> Result<Tok, String> {
    v.filter(|v| v.abs() <= DWORD_MAX).map(Tok::Int).ok_or(TOO_BIG.into())
}

/// A character for a message, in `quote`s: as it is, but a control
/// character as its escape, and with its number if it is past ASCII,
/// since many of those look like another or like nothing.
fn shown(c: char, quote: &str) -> String {
    match c {
        _ if c.is_control() => format!("{quote}{}{quote}", c.escape_debug()),
        _ if c.is_ascii() => format!("{quote}{c}{quote}"),
        _ => format!("{quote}{c}{quote} (U+{:04X})", c as u32),
    }
}

/// Whether the assembler's `.float`, which converts a float literal
/// (section 3), reads `text`. It reads every literal the lexer takes but
/// those with an exponent too large for it; using its own conversion
/// keeps the two in step.
fn readable(text: &str) -> bool {
    detrytus_asm::float_literal(text).is_ok()
}

/// One character of a literal at `i`, with Trice's escapes.
fn escaped(chars: &[char], i: usize) -> Result<(i64, usize), String> {
    match chars.get(i) {
        None => Err("literal not closed".into()),
        Some('\\') => {
            let v = match chars.get(i + 1) {
                Some('n') => '\n',
                Some('t') => '\t',
                Some('0') => '\0',
                Some('\\') => '\\',
                Some('\'') => '\'',
                Some('"') => '"',
                Some(other) => return Err(format!("unknown escape \\{}", shown(*other, ""))),
                None => return Err("literal not closed".into()),
            };
            Ok((v as i64, i + 2))
        }
        Some(c) => Ok((*c as i64, i + 1)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toks(src: &str) -> Vec<Tok> {
        tokens(src, "t.tst").unwrap().into_iter().map(|t| t.tok).collect()
    }
    fn err(src: &str) -> Error {
        tokens(src, "t.tst").unwrap_err()
    }
    fn id(s: &str) -> Tok {
        Tok::Ident(s.into())
    }

    #[test]
    fn lexes_items() {
        assert_eq!(
            toks("fn f(inout x: Word) -> Trit {}"),
            vec![
                Tok::Keyword("fn"),
                id("f"),
                Tok::Punct("("),
                Tok::Keyword("inout"),
                id("x"),
                Tok::Punct(":"),
                id("Word"),
                Tok::Punct(")"),
                Tok::Punct("->"),
                id("Trit"),
                Tok::Punct("{"),
                Tok::Punct("}"),
            ]
        );
    }

    #[test]
    fn balanced_literal() {
        assert_eq!(toks("0t+0-"), vec![Tok::Int(8)]);
    }

    /// The lexer keeps a literal's value; the checker holds it to the
    /// type expected of it (R39), so a `DWord` literal may pass a word.
    #[test]
    fn literals_keep_their_value() {
        assert_eq!(toks("7625597484988"), vec![Tok::Int(7_625_597_484_988)]);
        assert_eq!(toks("3812798742493"), vec![Tok::Int(3_812_798_742_493)]);
        let past = format!("0t-{}", "0".repeat(27));
        assert_eq!(toks(&past), vec![Tok::Int(-3i128.pow(27))]);
        let edge = format!("0t{}", "-".repeat(27));
        assert_eq!(toks(&edge), vec![Tok::Int(-WORD_MAX)]);
        let dword_edge = format!("0t{}", "+".repeat(54));
        assert_eq!(toks(&dword_edge), vec![Tok::Int((3i128.pow(54) - 1) / 2)]);
    }

    /// Past every integer type, whatever the base, the lexer refuses it.
    #[test]
    fn literals_past_a_dword_are_refused() {
        let e = err("let a = 1;\nlet b = 29074868501520029845195085;");
        assert_eq!((e.line, e.message.as_str()), (2, "literal does not fit a dword"));
        assert_eq!(toks("29074868501520029845195084"), vec![Tok::Int((3i128.pow(54) - 1) / 2)]);
        let past = format!("0t+{}", "0".repeat(54));
        assert_eq!(err(&past).message, "literal does not fit a dword");
        let huge = format!("0t{}", "+".repeat(100));
        assert_eq!(err(&huge).message, "literal does not fit a dword");
        assert_eq!(
            err("0xfffffffffffffffffffffffffffffffff").message,
            "literal does not fit a dword"
        );
        assert_eq!(
            err("999999999999999999999999999999999999999999").message,
            "literal does not fit a dword"
        );
        assert_eq!(err("0x").message, "bad hexadecimal literal");
    }

    /// A float literal the assembler's `.float` cannot read is refused
    /// at its line (M2); a merely huge one is an infinity, and fine.
    #[test]
    fn float_exponents_must_be_readable() {
        let e = err("let a = 1.0;\nlet b = 1.0e99999999999999999999;");
        assert_eq!((e.line, e.message.as_str()), (2, "float literal's exponent is too large"));
        assert_eq!(toks("1.0e99999"), vec![Tok::Float("1.0e99999".into())]);
        assert_eq!(toks("1.5e-3"), vec![Tok::Float("1.5e-3".into())]);
    }

    #[test]
    fn whitespace_is_ascii() {
        assert_eq!(toks("a \t\r\n b").len(), 2);
        assert_eq!(err("a\u{a0}b").message, "unexpected character '\u{a0}' (U+00A0)");
        assert_eq!(err("a\u{2028}b").message, "unexpected character '\u{2028}' (U+2028)");
    }

    #[test]
    fn literal_edge_cases() {
        // A raw newline is not a character; lines stay right after it.
        let e = err("'\n' x");
        assert_eq!(e.message, "character literal not closed");
        assert_eq!(err("\"\\").message, "string not closed");
        assert_eq!(err("'\\").message, "literal not closed");
        let e = err("\"\\\nx\"");
        assert!(!e.message.contains('\n'));
        assert_eq!(e.message, "unknown escape \\\\n");
    }

    #[test]
    fn strings_encode_trytes() {
        assert_eq!(
            toks("\"a\u{e9}\u{20ac}\u{1d11e}\""),
            vec![Tok::Str(vec![97, 233, 8364, -12, 966])]
        );
        // The edges: the largest one-tryte point, the first two-tryte
        // one, and the largest code point.
        assert_eq!(toks("\"\u{2671}\""), vec![Tok::Str(vec![9841])]);
        assert_eq!(toks("\"\u{2672}\""), vec![Tok::Str(vec![-1, 0])]);
        assert_eq!(toks("\"\u{10ffff}\""), vec![Tok::Str(vec![-113, 1965])]);
    }

    #[test]
    fn char_literal_beyond_tryte() {
        assert_eq!(toks("'\u{1d11e}'"), vec![Tok::Char(119_070)]);
        assert_eq!(toks("'a' '\\n' '\\''"), vec![Tok::Char(97), Tok::Char(10), Tok::Char(39)]);
    }

    #[test]
    fn bad_escape() {
        let e = err("\"\\q\"");
        assert_eq!(e.message, "unknown escape \\q");
        assert_eq!(toks("\"\\n\\t\\0\\\\\\'\\\"\""), vec![Tok::Str(vec![10, 9, 0, 92, 39, 34])]);
    }

    #[test]
    fn floats_and_ranges() {
        assert_eq!(
            toks("1.5 0.25e-3 2.0E+4"),
            vec![
                Tok::Float("1.5".into()),
                Tok::Float("0.25e-3".into()),
                Tok::Float("2.0E+4".into()),
            ]
        );
        // A point not followed by a digit is a range or a method.
        assert_eq!(toks("0..5"), vec![Tok::Int(0), Tok::Punct(".."), Tok::Int(5)]);
        assert_eq!(toks("1.x"), vec![Tok::Int(1), Tok::Punct("."), id("x")]);
        assert!(err("1.5e").message.contains("bad number"));
    }

    #[test]
    fn integer_forms() {
        assert_eq!(
            toks("42 0x2a 0t+0- 0T-"),
            vec![Tok::Int(42), Tok::Int(42), Tok::Int(8), Tok::Int(-1)]
        );
        assert!(err("12ab").message.contains("bad number"));
        assert!(err("0t").message.contains("0t needs trits"));
    }

    #[test]
    fn puncts_longest_match() {
        assert_eq!(
            toks("a<=>b <<= >>= :: => .. -> <= x::y"),
            vec![
                id("a"),
                Tok::Punct("<=>"),
                id("b"),
                Tok::Punct("<<="),
                Tok::Punct(">>="),
                Tok::Punct("::"),
                Tok::Punct("=>"),
                Tok::Punct(".."),
                Tok::Punct("->"),
                Tok::Punct("<="),
                id("x"),
                Tok::Punct("::"),
                id("y"),
            ]
        );
    }

    #[test]
    fn keywords_and_reserved() {
        assert_eq!(
            toks("extern trait dyn async await where type from"),
            vec![
                Tok::Keyword("extern"),
                Tok::Keyword("trait"),
                Tok::Keyword("dyn"),
                Tok::Keyword("async"),
                Tok::Keyword("await"),
                Tok::Keyword("where"),
                Tok::Keyword("type"),
                Tok::Keyword("from"),
            ]
        );
        // `test` is an ordinary name (the attribute is `#[test]`), and
        // `_` alone is an identifier for the wildcard pattern.
        assert_eq!(
            toks("#[test] test _ _x"),
            vec![
                Tok::Punct("#"),
                Tok::Punct("["),
                id("test"),
                Tok::Punct("]"),
                id("test"),
                id("_"),
                id("_x"),
            ]
        );
    }

    /// `?` is a token (section 18), and after a `.` digits are a tuple
    /// index (section 16), not the start of a float.
    #[test]
    fn question_mark_and_tuple_indexes() {
        assert_eq!(toks("a?"), vec![id("a"), Tok::Punct("?")]);
        assert_eq!(
            toks("t.0.1"),
            vec![id("t"), Tok::Punct("."), Tok::Int(0), Tok::Punct("."), Tok::Int(1)]
        );
        assert_eq!(toks("t.12"), vec![id("t"), Tok::Punct("."), Tok::Int(12)]);
        // Elsewhere a float and a range are what they were.
        assert_eq!(toks("0.1"), vec![Tok::Float("0.1".into())]);
        assert_eq!(toks("a..0"), vec![id("a"), Tok::Punct(".."), Tok::Int(0)]);
        // However large, the parser says that no tuple has it.
        for nines in [29, 42, 400] {
            let field = format!("t.{}", "9".repeat(nines));
            assert_eq!(toks(&field)[2], Tok::Int(DWORD_MAX), "{nines}");
        }
    }

    #[test]
    fn a_malformed_number_is_that_however_long() {
        for n in [1, 60, 400] {
            for text in
                ["9".repeat(n), format!("0x{}", "f".repeat(n)), format!("0t{}", "+".repeat(n))]
            {
                assert_eq!(err(&format!("{text}z")).message, "bad number", "{text}");
                if n > 1 {
                    assert_eq!(err(&text).message, TOO_BIG, "{text}");
                }
            }
        }
    }

    #[test]
    fn a_malformed_float_is_that_however_long() {
        for n in [1, 18, 19, 400] {
            let text = format!("1.5e{}", "9".repeat(n));
            assert_eq!(err(&format!("{text}z")).message, "bad number", "{n}");
        }
    }

    #[test]
    fn a_character_in_a_message_is_told_from_those_like_it() {
        let says = |src: &str, want: &str| assert_eq!(err(src).message, want);
        says("\\", "unexpected character '\\'");
        says("é", "unexpected character 'é' (U+00E9)");
        says("\u{301}", "unexpected character '\u{301}' (U+0301)");
        says("𝄞", "unexpected character '𝄞' (U+1D11E)");
        says("\u{7f}", "unexpected character '\\u{7f}'");
        says("\u{85}", "unexpected character '\\u{85}'");
        says("'\\é'", "unknown escape \\é (U+00E9)");
        says("\"\\\n\"", "unknown escape \\\\n");
    }

    #[test]
    fn comments_nest_and_lines_count() {
        let ts = tokens("a // x\n/* b /* c\n */ d */ e\n\"s\"", "t.tst").unwrap();
        let got: Vec<(Tok, usize)> = ts.into_iter().map(|t| (t.tok, t.line)).collect();
        assert_eq!(got, vec![(id("a"), 1), (id("e"), 3), (Tok::Str(vec![115]), 4)]);
        let e = err("x\n/* open\n");
        assert_eq!((e.line, e.message.as_str()), (2, "comment not closed"));
    }

    #[test]
    fn refusals() {
        assert_eq!(err("\"open").message, "string not closed");
        assert_eq!(err("'ab'").message, "character literal not closed");
        assert_eq!(err("''").message, "empty character literal");
        assert!(err("~").message.contains("unexpected character"));
        assert!(err("^").message.contains("unexpected character"));
        assert_eq!(err("a\n\nb $").line, 3);
        assert_eq!(err("a\n\"x\ny\"").line, 2);
    }

    #[test]
    fn error_names_file() {
        assert_eq!(err("\n$").to_string(), "t.tst:2: unexpected character '$'");
    }
}
