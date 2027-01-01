// Source text to statements (source.rs): comments, labels, includes and
// operands. Each line is read once, into numbers. Its text is read again
// for what is no expression, and for an error.
//
// A place in the source is one number, whichever file it is in: the
// files lie one after another, each from its `base`.

use fault::Fault;
use files::Files;
use names;
use names::Names;
use text;
use text::is_digit;
use text::is_name_char;
use text::is_name_start;
use text::run;
use text::skip;
use text::trim_end;
use token;
use token::Token;

const MAX_INCLUDE_DEPTH: Word = 32;

// What a statement is made of, in one word: a kind, in two trits, and a
// number. First its labels, then each operand: ARG and its tokens, of
// which only the last may be UNREAD. An operand that is text has none.
pub const NUMBER: Word = 0;     // the value
pub const NAME: Word = 1;       // the name
pub const OP: Word = 2;         // the character
pub const CMP: Word = 3;        // which (token.tst)
pub const WIDE: Word = 4;       // a value: the two words after, low first
pub const LABEL: Word = -1;     // the name
pub const ARG: Word = -2;       // where it starts; the word after: its end
pub const TEXT: Word = -3;      // the same, for one that is text
pub const UNREAD: Word = -4;    // no token: where the last one ended

pub fn item(kind: Word, n: Word) -> Word { (n << 2) + kind }
pub fn kind(t: Word) -> Word { builtin::remr(t, 9) }
pub fn number(t: Word) -> Word { t >> 2 }

pub fn push_value(inout items: Vec[Word], v: DWord) {
    let low = v as Word;
    if low as DWord == v && number(item(NUMBER, low)) == low {
        items.push(item(NUMBER, low));
    } else {
        items.append([item(WIDE, 0), low, (v >> 27) as Word][..]);
    }
}

// The value of the WIDE at `at`.
pub fn wide(items: [Word], at: Word) -> DWord { (items[at + 2] as DWord << 27) + items[at + 1] as DWord }

// Its line's start, its mnemonic in lower case (NONE for a line of
// labels), and its first item: they end where the next one's begin.
#[derive(Copy, Clone)]
pub struct Stmt { pub at: Word, pub mnemonic: Word, pub first: Word }

// What is wrong with a statement.
pub struct Bad { pub stmt: Word, pub message: String }

pub struct File { pub name: String, pub text: String, pub base: Word }

// A numeric label's definition: its number's name, and the statement.
#[derive(Copy, Clone)]
struct Def { number: Word, stmt: Word }

pub struct Source {
    pub files: Vec[File],
    pub stmts: Vec[Stmt],
    pub items: Vec[Word],
    pub names: Names,
    defs: Vec[Def],     // by number, and then by statement
}

// A file being read: how far, and its real name.
struct Open { file: Word, at: Word, path: String }

// A reference to a local label.
#[derive(Copy, Clone)]
struct Ref { stmt: Word, at: Word }

static NO_REF: Ref = Ref { stmt: -1, at: 0 };

// A numeric label so far: how often it was defined, and the first
// reference forward since.
#[derive(Copy, Clone)]
struct Local { count: Word, ahead: Ref }

struct Reader {
    stmts: Vec[Stmt],
    items: Vec[Word],
    names: Names,
    defs: Vec[Def],
    base: Word,                     // of the file being read
    locals: OrdMap[Word, Local],    // by the number's name
    lost: Ref,                      // the first to nothing
}

// Where a comment starts, or with `comma` a ',' outside parentheses,
// neither inside quotes: `strip_comment` and `split_operands`.
fn cut(t: [Tryte], at: Word, comma: bool) -> Word {
    let mut quote: Tryte = 0;
    let mut prev: Tryte = 0;
    let mut depth = 0;
    let mut i = at;
    while i < t.len() {
        let c = t[i];
        match c {
            _ if c < 0 => i += 1,
            _ if quote != 0 => { if c == quote && prev != '\\' { quote = 0; } }
            '"' | '\'' => quote = c,
            '#' | ';' if !comma => return i,
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if comma && depth == 0 => return i,
            _ => {}
        }
        prev = c;
        i += 1;
    }
    i
}

// A label at the start of the text: where it is, and what follows it.
fn leading_label(t: [Tryte], at: Word) -> Option[(Word, Word, Word)] {
    let start = skip(t, at);
    if start == t.len() { return None; }
    let end = match t[start] {
        c if is_digit(c) => run(t, start, is_digit),
        c if is_name_start(c) => run(t, start, is_name_char),
        _ => return None,
    };
    let colon = skip(t, end);
    if colon == t.len() || t[colon] != ':' { return None; }
    Some((start, end, colon + 1))
}

// The name a numeric label gets: the third 1: is .L1.2.
fn local_name(number: [Tryte], n: Word) -> String { format(".L{}.{}", number, n) }

impl Reader {
    // For a source of `len` trytes.
    fn new(len: Word) -> Reader {
        let mut r = Reader {
            stmts: Vec::new(), items: Vec::new(), names: Names::new(), defs: Vec::new(), base: 0,
            locals: OrdMap::new(), lost: NO_REF,
        };
        // Room for all of it at once, since a Vec that grows leaves its old
        // memory behind: compiled code has an item for 4.4 trytes and a
        // statement for 30. By length, not lines, so that blank ones do not
        // take what an included file needs. Where there is no room, growing
        // says so. The larger first: it may fit where the file was read to.
        r.items.try_reserve(len / 4);
        r.stmts.try_reserve(len / 24);
        r
    }

    // The statement of a line, which starts at `line` and ends with `t`.
    // For an .include, where its operand is: empty if it is not one.
    fn statement(inout self, t: [Tryte], line: Word) -> Option[(Word, Word)] {
        let t = t[..cut(t, line, false)];
        let first = self.items.len();
        let mut at = line;
        while let Some((start, end, rest)) = leading_label(t, at) {
            let name = self.define(t[start..end]);
            self.items.push(item(LABEL, name));
            at = rest;
        }
        at = skip(t, at);
        let end = text::word_end(t, at);
        let word = t[at..end];
        let mnemonic =
            if text::has_upper(word) { self.names.id(text::lower(word)[..]) } else { self.names.id(word) };
        at = skip(t, end);
        // Labels on an include line name what follows it.
        let labels = mnemonic == names::NONE || mnemonic == names::INCLUDE;
        if !labels || self.items.len() > first {
            let mnemonic = if labels { names::NONE } else { mnemonic };
            self.stmts.push(Stmt { at: self.base + line, mnemonic: mnemonic, first: first });
        }
        if mnemonic == names::INCLUDE {
            let comma = cut(t, at, true);
            let one = comma == t.len() || skip(t, comma + 1) == t.len();
            return Some((at, if one { trim_end(t[..comma], at) } else { at }));
        }
        let text = mnemonic == names::STRING || mnemonic == names::ASCII;
        while at < t.len() {
            let comma = cut(t, at, true);
            let end = trim_end(t[..comma], at);
            let start = skip(t[..end], at);
            // A last operand that is empty is none.
            if start < end || comma < t.len() { self.operand(t[..end], start, text); }
            at = comma + 1;
        }
        None
    }

    // The statement being read is the last one there is.
    fn operand(inout self, t: [Tryte], start: Word, text: bool) {
        let text = text || start < t.len() && t[start] == '"';
        self.items.push(item(if text { TEXT } else { ARG }, self.base + start));
        self.items.push(self.base + t.len());
        if text { return; }
        let mut at = start;
        while at < t.len() {
            let mut start = skip(t, at);
            let (tok, end) = token::next(t, start);
            match tok {
                Token::Number(v) => push_value(inout self.items, v),
                Token::Name => {
                    let name = self.names.id(t[start..end]);
                    self.items.push(item(NAME, name));
                }
                Token::Local => {
                    let name = self.refer(t, start, end - 1);
                    self.items.push(item(NAME, name));
                }
                Token::Op(c) => self.items.push(item(OP, c as Word)),
                Token::Cmp(c) => self.items.push(item(CMP, c)),
                Token::Bad => {
                    self.items.push(item(UNREAD, self.base + at));
                    // A reference in the rest must still lead somewhere.
                    while let Some((digits, end)) = token::find_local(t, start) {
                        self.refer(t, digits, end);
                        start = end;
                    }
                    return;
                }
            }
            at = end;
        }
    }

    // A label's name.
    fn define(inout self, s: [Tryte]) -> Word {
        let name = self.names.id(s);
        if !is_digit(s[0]) { return name; }
        self.defs.push(Def { number: name, stmt: self.stmts.len() });
        let i = self.locals.slot(name, Local { count: 0, ahead: NO_REF });
        let locals = self.locals.values_mut();
        let n = locals[i].count;
        locals[i] = Local { count: n + 1, ahead: NO_REF };
        self.names.id(local_name(s, n)[..])
    }

    // What 1b or 1f refers to: its digits are from `at` to `end`.
    fn refer(inout self, t: [Tryte], at: Word, end: Word) -> Word {
        let number = self.names.id(t[at..end]);
        let back = t[end] == 'b';
        let here = Ref { stmt: self.stmts.len() - 1, at: self.base + at };
        let i = self.locals.slot(number, Local { count: 0, ahead: NO_REF });
        let locals = self.locals.values_mut();
        let n = locals[i].count;
        if !back && locals[i].ahead.stmt < 0 { locals[i].ahead = here; }
        if back && n == 0 { self.lose(here); }
        self.names.id(local_name(t[at..end], if back { n - 1 } else { n })[..])
    }

    fn lose(inout self, r: Ref) {
        let l = self.lost;
        if l.stmt < 0 || r.stmt < l.stmt || r.stmt == l.stmt && r.at < l.at { self.lost = r; }
    }
}

// The file an .include names in `s`, or None if it names none.
fn include_path(s: [Tryte], includer: [Tryte]) -> Option[String] {
    if s.len() < 3 || s[0] != '"' || !ends_with(s, "\"") { return None; }
    let s = s[1..s.len() - 1];
    if find(s, "\"").is_some() { return None; }
    let mut path = String::new();
    // Beside the file it is in, or in the current directory.
    if s[0] != '/' { path.append(includer[..file_name(includer)]); }
    path.append(s);
    Some(path)
}

// Where the last part of a path starts.
pub fn file_name(path: [Tryte]) -> Word {
    let mut at = path.len();
    while at > 0 && (path[at - 1] != '/' || text::inside(path, at - 1)) { at -= 1; }
    at
}

impl Source {
    // The statements of `text`, from the file `name`, or from none if
    // that is empty: then includes start in the current directory.
    pub fn parse[F: Files](inout disk: F, sink text: String, name: [Tryte]) -> Result[Source, Fault] {
        let mut r = Reader::new(text.len());
        let named = name.len() > 0;
        let path = if named { disk.real(name) } else { String::new() };
        let mut files: Vec[File] = Vec::new();
        files.push(File { name: String::of(name), text: text, base: 0 });
        let mut open: Vec[Open] = Vec::new();
        open.push(Open { file: 0, at: 0, path: path });
        while !open.is_empty() {
            let top = open.len() - 1;
            let file = open[top].file;
            let line = open[top].at;
            let t = files[file].text[..];
            if line >= t.len() { open.pop(); continue; }
            let end = text::line_end(t, line);
            open[top].at = text::next_line(t, end);
            r.base = files[file].base;
            let Some((start, stop)) = r.statement(t[..end], line) else { continue; };
            let Some(path) = include_path(t[start..stop], open[top].path[..]) else {
                return Err(Fault::new(String::of(".include takes one \"path\""), files[file], line));
            };
            let path = disk.real(path[..]);
            if open[..].any(fn(o) o.path[..].same(path[..])) {
                let message = format("{} includes itself", path[file_name(path[..])..]);
                return Err(Fault::new(message, files[file], line));
            }
            // Text of no file is no level.
            if open.len() - (if named { 0 } else { 1 }) >= MAX_INCLUDE_DEPTH {
                return Err(Fault::new(String::of("includes nested too deeply"), files[file], line));
            }
            let text = match disk.read(path[..]) {
                Ok(text) => text,
                Err(why) => {
                    let message = format("cannot include {}: {}", path, why);
                    return Err(Fault::new(message, files[file], line));
                }
            };
            let last = files.len() - 1;
            let base = files[last].base + files[last].text.len();
            files.push(File { name: String::of(path[..]), text: text, base: base });
            open.push(Open { file: last + 1, at: 0, path: path });
        }
        for i in 0..r.locals.len() {
            let ahead = r.locals.values()[i].ahead;
            if ahead.stmt >= 0 { r.lose(ahead); }
        }
        let lost = r.lost;
        // They were met by statement, and a sort keeps that order.
        r.defs[..].sort_by(fn(a, b) a.number <=> b.number);
        let s = Source { files: files, stmts: r.stmts, items: r.items, names: r.names, defs: r.defs };
        if lost.stmt >= 0 { return Err(s.lost(lost)); }
        Ok(s)
    }

    fn lost(self, r: Ref) -> Fault {
        let f = self.file(r.at);
        let t = self.files[f].text[..];
        let at = r.at - self.files[f].base;
        let end = run(t, at, is_digit);
        let side = String::of(if t[end] == 'b' { "before" } else { "after" });
        self.fault(Bad { stmt: r.stmt, message: format("no local label {} {} this line", t[at..end], side) })
    }

    // The file that the place `at` is in.
    pub fn file(self, at: Word) -> Word {
        let mut f = self.files.len() - 1;
        while self.files[f].base > at { f -= 1; }
        f
    }

    pub fn fault(self, sink bad: Bad) -> Fault {
        let at = self.stmts[bad.stmt].at;
        let f = self.file(at);
        Fault::new(bad.message, self.files[f], at - self.files[f].base)
    }

    // Where the items of statement `i` end.
    pub fn end(self, i: Word) -> Word {
        if i + 1 < self.stmts.len() { self.stmts[i + 1].first } else { self.items.len() }
    }

    // How many of `defs` are of a lower number, or of this one and not
    // after statement `i`.
    fn defs_to(self, number: Word, i: Word) -> Word {
        let mut low = 0;
        let mut high = self.defs.len();
        while low < high {
            let middle = (low + high) / 2;
            let d = self.defs[middle];
            if d.number < number || d.number == number && d.stmt <= i { low = middle + 1; } else { high = middle; }
        }
        low
    }

    // The operand of statement `i` that begins with item `arg`, from
    // `place` to its end, as an error quotes it: with the names 1b and
    // 1f refer to.
    pub fn operand(self, i: Word, arg: Word, place: Word) -> String {
        let f = self.file(place);
        let base = self.files[f].base;
        let t = self.files[f].text[..self.items[arg + 1] - base];
        let mut at = place - base;
        let mut out = String::new();
        if kind(self.items[arg]) == ARG {
            while let Some((digits, end)) = token::find_local(t, at) {
                let number = self.names.find(t[digits..end]);
                let n = self.defs_to(number, i) - self.defs_to(number, -1);
                out.append(t[at..digits]);
                out.append(local_name(t[digits..end], if t[end] == 'b' { n - 1 } else { n })[..]);
                at = end + 1;
            }
        }
        out.append(t[at..]);
        out
    }
}

#[test]
fn a_value_that_fits_is_one_word_and_any_other_three() {
    let mut items: Vec[Word] = Vec::new();
    push_value(inout items, 423644304721);          // 25 trits
    push_value(inout items, -423644304722);
    push_value(inout items, 29074868501520029845195084);
    assert_eq(items.len(), 7);
    assert_eq(items[0], item(NUMBER, 423644304721));
    assert_eq(items[1], item(WIDE, 0));
    assert_eq(wide(items[..], 1), -423644304722);
    assert_eq(wide(items[..], 4), 29074868501520029845195084);
}
