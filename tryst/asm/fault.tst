// An error (error.rs): what is wrong, and the line it is on. And text in
// quotes for one (pyrepr.rs).

use source::File;
use text;

pub struct Fault {
    pub message: String,
    pub file: String,           // empty for source with no file
    pub line: Word,
    pub source: String,         // the line, without the blanks around it
}

impl Fault {
    // About the line of `file` that begins at `at`.
    pub fn new(sink message: String, file: File, at: Word) -> Fault {
        let t = file.text[..];
        let mut line = 1;
        let mut i = 0;
        while i < at {
            i = text::next_line(t, text::line_end(t, i));
            line += 1;
        }
        let t = t[..text::line_end(t, at)];
        let start = text::skip(t, at);
        Fault {
            message: message,
            file: String::of(file.name[..]),
            line: line,
            source: String::of(t[start..text::trim_end(t, start)]),
        }
    }
}

// `s` in quotes: what does not show is written as an escape.
pub fn repr(s: [Tryte]) -> String {
    let mut single = false;
    let mut double = false;
    for i in 0..s.len() {
        if text::inside(s, i) { continue; }
        if s[i] == '\'' { single = true; }
        if s[i] == '"' { double = true; }
    }
    let quote: Tryte = if single && !double { '"' } else { '\'' };
    let mut out = String::new();
    out.push(quote as Word);
    let hex = "0123456789abcdef";
    let mut i = 0;
    while i < s.len() {
        let c = s[i];
        if c < 0 {
            out.append(s[i..i + 2]);
            i += 2;
            continue;
        }
        match c {
            '\n' => out.append("\\n"),
            '\t' => out.append("\\t"),
            13 => out.append("\\r"),
            '\\' => out.append("\\\\"),
            _ if c == quote => { out.append("\\"); out.push(c as Word); }
            _ if c < 32 || c == 127 => {
                out.append("\\x");
                out.push(hex[c as Word / 16] as Word);
                out.push(hex[c as Word % 16] as Word);
            }
            _ => out.push(c as Word),
        }
        i += 1;
    }
    out.push(quote as Word);
    out
}

impl Show for Fault {
    fn show[W: Writer](self, inout w: W) {
        if self.file.is_empty() { w.write("line "); } else { write(inout w, "{}:", self.file); }
        write(inout w, "{}: {}\n    {}", self.line, self.message, self.source);
    }
}

#[test]
fn quotes_and_escapes() {
    assert(repr("abc")[..].same("'abc'"));
    assert(repr("it's")[..].same("\"it's\""));
    assert(repr("'\"")[..].same("'\\'\"'"));
    assert(repr("a\\b\n\t")[..].same("'a\\\\b\\n\\t'"));
    let odd: [Tryte; 3] = [1, 127, 13];
    assert(repr(odd[..])[..].same("'\\x01\\x7f\\r'"));
    // Its second tryte is a quote's number.
    assert(repr("⚙")[..].same("'⚙'"));
}
