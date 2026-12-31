// An error (error.rs): what is wrong, and the line it is on.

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

impl Show for Fault {
    fn show[W: Writer](self, inout w: W) {
        if self.file.is_empty() { w.write("line "); } else { write(inout w, "{}:", self.file); }
        write(inout w, "{}: {}\n    {}", self.line, self.message, self.source);
    }
}
