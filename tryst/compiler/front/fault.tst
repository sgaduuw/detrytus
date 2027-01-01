// An error (error.rs): what is wrong and its line. Whoever reads the file
// knows its name.

use asm::text;

pub struct Fault { pub line: Word, pub message: String }

// One with its file. Line 0 is the file as a whole.
pub struct Error { pub file: String, pub line: Word, pub message: String }

impl Show for Error {
    fn show[W: Writer](self, inout w: W) {
        if self.line == 0 { write(inout w, "{}: {}", self.file, self.message); }
        else { write(inout w, "{}:{}: {}", self.file, self.line, self.message); }
    }
}

pub fn refuse[T](line: Word, sink message: String) -> Result[T, Fault] {
    Err(Fault { line: line, message: message })
}

// The refusal of a feature Tryst does not have yet (docs/tryst.md
// section 12), which waits on `when`.
pub fn not_yet(what: [Tryte], when: [Tryte]) -> String {
    format("{} is not supported yet ({})", what, when)
}

// What a name that is not in scope stands for, if it is a feature Tryst
// does not have.
pub fn missing_name(name: [Tryte]) -> Option[String] {
    let traits = "Add Sub Mul Div Rem Neg Not Shl Shr BitAnd BitOr Index IndexMut AddAssign SubAssign MulAssign DivAssign RemAssign ShlAssign ShrAssign BitAndAssign BitOrAssign";
    if text::has_word(traits, name) {
        return Some(not_yet(format("the operator trait `{}`", name)[..], "no stage planned"));
    }
    if name.same("Send") { return Some(not_yet("`Send`", "no stage planned")); }
    if name.same("std") || name.same("core") || name.same("alloc") {
        return Some(another_crate(name, "in scope"));
    }
    if name.same("prelude") { Some(prelude_unnamed()) } else { None }
}

pub fn prelude_unnamed() -> String {
    String::of("`prelude` is not a module a program names: the prelude's names are in scope without a `use` or a path (section 17)")
}

// A path that starts at a name that is neither found in `place` nor a
// crate's (docs/tryst.md section 27).
pub fn another_crate(name: [Tryte], place: [Tryte]) -> String {
    format("`{}`: there is no `{}` {}, and no crate named `{}`; a crate is named with `--crate NAME=PATH`", name, name, place, name)
}
