//! The compiler's error: `file:line: message`, the shape of
//! `detrytus_tc::Error`, so the command prints both alike.

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub file: String,
    pub line: usize,
    pub message: String,
}

impl Error {
    pub fn new(file: &str, line: usize, message: String) -> Self {
        Error { file: file.to_string(), line, message }
    }
}

/// When the features tryst.md section 12 lists come: a stage, or what
/// the design waits on where it names no stage.
pub const STAGE_3: &str = "stage 3";
pub const MACROS_LATER: &str = "whether macros come at all is a later decision";
pub const NO_STAGE: &str = "no stage planned";

/// The refusal of a feature Tryst does not have yet, in the one form
/// section 12 gives: `WHAT is not supported yet (WHEN)`.
pub fn not_yet(what: &str, when: &str) -> String {
    format!("{what} is not supported yet ({when})")
}

/// What a name the program leaves unknown stands for, when it is a
/// feature section 12 lists: its refusal. A program's own item of the
/// name is found before this is asked.
pub fn missing_name(name: &str) -> Option<String> {
    const OPERATOR_TRAITS: [&str; 22] = [
        "Add",
        "Sub",
        "Mul",
        "Div",
        "Rem",
        "Neg",
        "Not",
        "Shl",
        "Shr",
        "BitAnd",
        "BitOr",
        "Index",
        "IndexMut",
        "AddAssign",
        "SubAssign",
        "MulAssign",
        "DivAssign",
        "RemAssign",
        "ShlAssign",
        "ShrAssign",
        "BitAndAssign",
        "BitOrAssign",
    ];
    Some(match name {
        "Drop" => not_yet("`Drop`", STAGE_3),
        "Send" => not_yet("`Send`", NO_STAGE),
        "Vec" | "Box" | "String" => not_yet(&format!("`{name}`, which needs the heap,"), STAGE_3),
        _ if OPERATOR_TRAITS.contains(&name) => {
            not_yet(&format!("the operator trait `{name}`"), NO_STAGE)
        }
        "std" | "core" | "alloc" => another_crate(name, "in scope"),
        "prelude" => PRELUDE_UNNAMED.to_string(),
        _ => return None,
    })
}

/// A path that starts at `prelude`: the loader names the prelude's
/// module so, but a program reaches its names without it (section 17).
pub const PRELUDE_UNNAMED: &str = "`prelude` is not a module a program names: the prelude's names are in scope without a `use` or a path (section 17)";

/// What a refusal of a crate that is not named says (section 27): a
/// program does not declare its crates, the command names them.
pub const CRATE_NAMED: &str = "a crate is named with `--crate NAME=PATH`";

/// A path that starts at a name not found in `place` (a crate's root
/// module, for a `use`) and not the name of a crate given to the compiler.
pub fn another_crate(name: &str, place: &str) -> String {
    format!("`{name}`: there is no `{name}` {place}, and no crate named `{name}`; {CRATE_NAMED}")
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        if self.line == 0 {
            write!(f, "{}: {}", self.file, self.message)
        } else {
            write!(f, "{}:{}: {}", self.file, self.line, self.message)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn displays_like_tc() {
        let e = Error::new("a.tst", 3, "bad".into());
        assert_eq!(e.to_string(), "a.tst:3: bad");
        let e = Error::new("a.tst", 0, "bad".into());
        assert_eq!(e.to_string(), "a.tst: bad");
    }
}
