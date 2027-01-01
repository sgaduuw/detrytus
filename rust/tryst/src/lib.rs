//! The Tryst compiler (docs/tryst.md): Tryst source to detrytus
//! assembly that follows docs/abi.md.
//!
//! `compile`, `compile_tests` and `compile_with` are the interface, and run every pass
//! on a stack large enough for the deepest expression. The public
//! modules are public only so the integration tests (tests/) can run a
//! pass on its own; they are internal and may change.

mod cases;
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
mod strip;
pub mod syntax;
pub mod types;
pub(crate) mod walk;

use std::path::{Path, PathBuf};

use detrytus_tc::alloc::watch::{Seen, watched};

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

/// A program that did not compile: the error, and the warnings the
/// checks gave before it, for the caller to show first. They travel
/// beside the error, not in it: every pass returns `Error`, and a larger
/// one costs stack in each level of the recursion on expressions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub error: Error,
    pub warnings: Vec<String>,
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        self.error.fmt(f)
    }
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Failure { error, warnings: Vec::new() }
    }
}

/// The stack `compile` runs on: the main thread's 8 MB (detrytus #164),
/// which a debug build's passes fit an expression in as deep as the
/// parser allows, 1,000 levels (R30), because the functions they recurse
/// through keep their frames small (tests/deep.rs). Public for that test.
pub const STACK: usize = 8 << 20;

/// How to compile: a test image or a program, with or without its debug
/// asserts, and (for a server's code, docs/tryst.md section 28) the
/// section's prefix.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Options {
    /// The test image (section 11): its start runs each `#[test]`
    /// function in source order and `main` is not needed. It runs the
    /// debug asserts too, whatever `checks` says.
    pub tests: bool,
    /// `--checks`: run `debug_assert` and `debug_assert_eq` (section 9).
    /// Without it they are checked, then left out of the output.
    pub checks: bool,
    /// `--section PREFIX`: the assembly as a section of a host program
    /// (section 28): no start code, no test runner, every symbol the
    /// program defines under the prefix and `$`.
    pub section: Option<String>,
}

/// Compiles the program whose root module is the file at `path`, for
/// the bare machine: load, check, exhaustiveness, moves, exclusivity,
/// then lowering, on a thread with room for the deepest expression.
pub fn compile(path: &Path) -> Result<Output, Failure> {
    compile_with(path, &[], &Options::default())
}

/// The same program as a test image (section 11).
pub fn compile_tests(path: &Path) -> Result<Output, Failure> {
    compile_with(path, &[], &Options { tests: true, ..Options::default() })
}

/// Compiles the program at `path` with the crates `crates` names (each
/// a name and its root file, section 27), as `opts` asks.
pub fn compile_with(
    path: &Path,
    crates: &[(String, PathBuf)],
    opts: &Options,
) -> Result<Output, Failure> {
    on_a_thread(path, crates, opts, pipeline)
}

/// The same, and what the back end was given for it and made of that, for
/// holding another back end to this one: also when it refuses the program,
/// as far as it got.
pub fn compile_watched(
    path: &Path,
    crates: &[(String, PathBuf)],
    opts: &Options,
) -> Result<(Result<Output, Failure>, Vec<Seen>), Failure> {
    on_a_thread(path, crates, opts, |path, crates, opts| {
        Ok(watched(|| pipeline(path, crates, opts)))
    })
}

/// What compiles a program once it has the stack for it.
type Run<T> = fn(&Path, &[(String, PathBuf)], Options) -> Result<T, Failure>;

fn on_a_thread<T: Send + 'static>(
    path: &Path,
    crates: &[(String, PathBuf)],
    opts: &Options,
    run: Run<T>,
) -> Result<T, Failure> {
    let section = match &opts.section {
        Some(prefix) => Some(section_prefix(path, prefix, opts.tests)?),
        None => None,
    };
    let owned = path.to_path_buf();
    let crates = crates.to_vec();
    let opts = Options { section, ..opts.clone() };
    let worker = std::thread::Builder::new()
        .name("tryst".into())
        .stack_size(STACK)
        .spawn(move || run(&owned, &crates, opts))
        .map_err(|e| {
            let file = path.display().to_string();
            Failure::from(Error::new(&file, 0, format!("cannot start the compiler's thread: {e}")))
        })?;
    worker.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

/// The prefix of a section (section 28): a name, which a symbol can
/// begin with, and no test image, which has start code.
fn section_prefix(path: &Path, prefix: &str, tests: bool) -> Result<String, Failure> {
    let file = path.display().to_string();
    let fail = |message: String| Failure::from(Error::new(&file, 0, message));
    let mut chars = prefix.chars();
    let name = chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !name {
        return Err(fail(format!(
            "--section needs a name (letters, digits and `_`, not starting with a digit), not `{prefix}`"
        )));
    }
    if prefix == "tryst" {
        return Err(fail(
            "--section: `tryst` begins the compiler's own symbols (`tryst$ddiv`): a section may not take its name".into(),
        ));
    }
    if tests {
        return Err(fail(
            "--section and --test do not go together: a test image needs start code".into(),
        ));
    }
    Ok(prefix.to_string())
}

fn pipeline(path: &Path, crates: &[(String, PathBuf)], opts: Options) -> Result<Output, Failure> {
    let mut typed = check::check(load::load_for(path, crates, &opts)?)?;
    // A test image runs the debug asserts (section 11).
    let checks = opts.checks || opts.tests;
    typed.section = opts.section;
    let warnings = exhaust::check_matches(&typed)?;
    let mut rest = || {
        typed.moves = moves::check_moves(&typed)?;
        exclusive::check_exclusive(&typed)?;
        // Every check has seen the debug asserts; a build that does not
        // run them lowers a program without them. What is dropped where is
        // then asked again: what an assert made or moved, it no longer does.
        if !checks && strip::debug_asserts(&mut typed) {
            typed.moves = moves::check_moves(&typed)?;
        }
        emit::module(&typed, opts.tests)
    };
    match rest() {
        Ok(assembly) => Ok(Output { assembly, warnings }),
        // The warnings still reach the caller, with the error.
        Err(error) => Err(Failure { error, warnings }),
    }
}
