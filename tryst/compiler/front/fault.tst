// An error (error.rs): what is wrong and its line. Whoever reads the file
// knows its name.

pub struct Fault { pub line: Word, pub message: String }

// One with its file. Line 0 is the file as a whole.
pub struct Error { pub file: String, pub line: Word, pub message: String }

impl Show for Error {
    fn show[W: Writer](self, inout w: W) {
        if self.line == 0 { write(inout w, "{}: {}", self.file, self.message); }
        else { write(inout w, "{}:{}: {}", self.file, self.line, self.message); }
    }
}

// The refusal of a feature Tryst does not have yet (docs/tryst.md
// section 12), which waits on `when`.
pub fn not_yet(what: [Tryte], when: [Tryte]) -> String {
    format("{} is not supported yet ({})", what, when)
}
