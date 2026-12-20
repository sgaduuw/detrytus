//! The compiler's error: `file:line: message`, the shape of
//! `detrytus_tc::Error`, so the command prints both alike.

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub file: String,
    pub line: usize,
    pub message: String,
}

/// Why a match arm for stage 2 syntax cannot be reached: name resolution
/// notes the first construct the checker cannot handle yet
/// (`Program::unsupported`) and `check` refuses it before it looks at
/// anything; what the checker and the checks after it take and lowering
/// does not yet, the checker notes in `Typed::not_lowered`, which
/// `compile` refuses before lowering. So no later pass sees one. The arms stay so the match is
/// exhaustive and a construct a task teaches is found by the compiler,
/// not by a test.
pub(crate) const REFUSED_BEFORE_CHECK: &str = "stage 2 syntax reached a pass that cannot handle it, but check or the not-lowered gate refuses it first";

impl Error {
    pub fn new(file: &str, line: usize, message: String) -> Self {
        Error { file: file.to_string(), line, message }
    }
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
