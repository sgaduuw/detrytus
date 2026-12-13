//! The compiler's error: `file:line: message`, the shape of
//! `detrytus_tc::Error`, so the command prints both alike.

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub file: String,
    pub line: usize,
    pub message: String,
    /// Warnings an earlier pass gave before this error stopped a later
    /// one (`file:line: warning: ...`), for the caller to show first.
    /// Not part of the message.
    pub warnings: Vec<String>,
}

impl Error {
    pub fn new(file: &str, line: usize, message: String) -> Self {
        Error { file: file.to_string(), line, message, warnings: Vec::new() }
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
