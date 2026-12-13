//! The Tryst compiler (docs/tryst.md): Tryst source to detrytus
//! assembly that follows docs/abi.md.
//!
//! `compile` and `compile_tests` are the interface, and run every pass
//! on a stack large enough for the deepest expression. The public
//! modules are public only so the integration tests (tests/) can run a
//! pass on its own; they are internal and may change.

pub mod check;
pub(crate) mod consts;
mod emit;
mod error;
pub mod exclusive;
pub mod exhaust;
pub(crate) mod flow;
pub mod lex;
pub mod load;
mod lower;
pub mod moves;
pub mod parse;
pub mod resolve;
pub mod syntax;
pub mod types;
pub(crate) mod walk;

use std::path::Path;

pub use emit::START;
pub use error::Error;
pub use load::load;

/// A compiled program: its assembly, start code included, and the
/// warnings the checks gave (`file:line: warning: ...`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub assembly: String,
    pub warnings: Vec<String>,
}

/// The stack `compile` runs on. Every pass recurses on expression depth,
/// which the parser caps at 1,000 (R30), and in a debug build that is
/// more than the main thread's 8 MB holds (detrytus #164): a sum of
/// 1,000 terms overflows 8 MB and passes in 16 MB. This is sixteen times
/// that, address space reserved rather than memory committed, which the
/// thread touches only as deep as it goes.
const STACK: usize = 256 << 20;

/// Compiles the program whose root module is the file at `path`, for
/// the bare machine: load, check, exhaustiveness, moves, exclusivity,
/// then lowering, on a thread with room for the deepest expression.
pub fn compile(path: &Path) -> Result<Output, Error> {
    build(path, false)
}

/// The same program as a test image (section 11): its start runs each
/// `#[test]` function in source order and `main` is not needed.
pub fn compile_tests(path: &Path) -> Result<Output, Error> {
    build(path, true)
}

fn build(path: &Path, tests: bool) -> Result<Output, Error> {
    let owned = path.to_path_buf();
    let worker = std::thread::Builder::new()
        .name("tryst".into())
        .stack_size(STACK)
        .spawn(move || pipeline(&owned, tests))
        .map_err(|e| {
            let file = path.display().to_string();
            Error::new(&file, 0, format!("cannot start the compiler's thread: {e}"))
        })?;
    worker.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

fn pipeline(path: &Path, tests: bool) -> Result<Output, Error> {
    let typed = check::check(load(path)?)?;
    let warnings = exhaust::check_matches(&typed)?;
    let rest = || {
        // Stage 1 has no drops, so lowering needs nothing from the move
        // check but its verdict.
        moves::check_moves(&typed)?;
        exclusive::check_exclusive(&typed)?;
        emit::module(&typed, tests)
    };
    match rest() {
        Ok(assembly) => Ok(Output { assembly, warnings }),
        // The warnings still reach the caller, with the error.
        Err(e) => Err(Error { warnings, ..e }),
    }
}
