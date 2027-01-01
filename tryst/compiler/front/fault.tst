// An error (error.rs): what is wrong and its line. Whoever reads the file
// knows its name.

pub struct Fault { pub line: Word, pub message: String }

// The refusal of a feature Tryst does not have yet (docs/tryst.md
// section 12), which waits on `when`.
pub fn not_yet(what: [Tryte], when: [Tryte]) -> String {
    format("{} is not supported yet ({})", what, when)
}
