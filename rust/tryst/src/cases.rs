//! With `TRYST_CASES=DIR` set, every program the compiler loads, and
//! every text given to `lex::tokens` by itself, is also written to DIR:
//! the programs of the compiler's own tests, for comparing another
//! compiler with this one. A case is one file, named by its contents, so
//! one met twice is kept once:
//!
//! ```text
//! tests                   each option that is set
//! checks
//! section PREFIX
//! crate NAME PATH
//! root PATH
//! file BYTES PATH         each file read, then its text and a line end
//! ```
//!
//! or `text BYTES FILE` and the text. A path in the root's directory is
//! given from there, since tests work in a directory that is gone after.
//! A file that could not be read has no entry.

use std::ffi::OsString;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

use crate::Options;

/// A program being loaded, written when loading it ends, well or not.
pub(crate) struct Case {
    dir: Option<OsString>,
    beside: PathBuf,
    text: String,
}

fn dir() -> Option<OsString> {
    std::env::var_os("TRYST_CASES")
}

impl Case {
    pub(crate) fn new(root: &Path, crates: &[(String, PathBuf)], opts: &Options) -> Case {
        let beside = root.parent().unwrap_or(Path::new("")).to_path_buf();
        let mut case = Case { dir: dir(), beside, text: String::new() };
        if case.dir.is_none() {
            return case;
        }
        let mut head = String::new();
        if opts.tests {
            head.push_str("tests\n");
        }
        if opts.checks {
            head.push_str("checks\n");
        }
        if let Some(prefix) = &opts.section {
            head.push_str(&format!("section {prefix}\n"));
        }
        for (name, path) in crates {
            head.push_str(&format!("crate {name} {}\n", case.shown(path)));
        }
        head.push_str(&format!("root {}\n", case.shown(root)));
        case.text = head;
        case
    }

    pub(crate) fn file(&mut self, path: &Path, text: &str) {
        if self.dir.is_some() {
            let entry = format!("file {} {}\n{text}\n", text.len(), self.shown(path));
            self.text.push_str(&entry);
        }
    }

    fn shown(&self, path: &Path) -> String {
        path.strip_prefix(&self.beside).unwrap_or(path).display().to_string()
    }
}

impl Drop for Case {
    fn drop(&mut self) {
        if let Some(dir) = &self.dir {
            write(dir, &self.text);
        }
    }
}

/// Keeps `text`, lexed by itself as the file `file`.
pub(crate) fn text(text: &str, file: &str) {
    if let Some(dir) = dir() {
        write(&dir, &format!("text {} {file}\n{text}\n", text.len()));
    }
}

fn write(dir: &OsString, case: &str) {
    let mut hash = DefaultHasher::new();
    case.hash(&mut hash);
    let path = Path::new(dir).join(format!("{:016x}", hash.finish()));
    std::fs::write(&path, case).unwrap_or_else(|e| panic!("TRYST_CASES: {}: {e}", path.display()));
}
