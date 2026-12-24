//! The harness the run tests share: Tryst programs compiled with the
//! start code (src/start.s), assembled and run on the bare machine.

// Each test crate that includes this module uses only part of it.
#![allow(dead_code)]

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use detrytus_core::{Machine, Outcome};
use detrytus_tryst::{Options, Output, compile, compile_with};

static COUNT: AtomicUsize = AtomicUsize::new(0);

/// `src` written to `main.tst` in a fresh directory, which `f` gets the
/// path of; the directory is removed after.
pub fn with_file<T>(src: &str, f: impl FnOnce(&PathBuf) -> T) -> T {
    with_files(&[("main.tst", src)], f)
}

/// The same with more files beside it, the first the root. A name may
/// hold directories (`c/lib.tst`), for a crate's files.
pub fn with_files<T>(files: &[(&str, &str)], f: impl FnOnce(&PathBuf) -> T) -> T {
    let dir = std::env::temp_dir().join(format!(
        "detrytus-tryst-run-{}-{}",
        std::process::id(),
        COUNT.fetch_add(1, Ordering::SeqCst)
    ));
    for (name, text) in files {
        let path = dir.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let r = f(&dir.join(files[0].0));
    std::fs::remove_dir_all(&dir).unwrap();
    r
}

pub fn compiled(src: &str) -> Output {
    with_file(src, |p| compile(p)).unwrap_or_else(|e| panic!("does not compile: {e}"))
}

pub fn refused(src: &str) -> String {
    match with_file(src, |p| compile(p)) {
        Ok(_) => panic!("compiled, but should not have"),
        Err(e) => e.error.message,
    }
}

/// Asserts that `src` is refused with a message that has `msg` in it.
#[track_caller]
pub fn says(src: &str, msg: &str) {
    let e = refused(src);
    assert!(e.contains(msg), "error {e:?} does not say {msg:?}\n{src}");
}

/// The line of `src` its refusal points at, and what it says.
pub fn refused_at(src: &str) -> (usize, String) {
    match with_file(src, |p| compile(p)) {
        Ok(_) => panic!("compiled, but should not have\n{src}"),
        Err(e) => {
            assert!(e.error.file.ends_with("main.tst"), "{:?}", e.error);
            (e.error.line, e.error.message)
        }
    }
}

/// `n(id)` is a value that appends its id to a log as it is dropped, a
/// digit each, and `note` appends one.
pub const NOISY: &str = "
static mut LOG: Word = 0;
struct Noisy { id: Word }
impl Drop for Noisy {
    fn drop(inout self) { unsafe { LOG = LOG * 10 + self.id; } }
}
fn n(id: Word) -> Noisy { Noisy { id: id } }
fn note(d: Word) { unsafe { LOG = LOG * 10 + d; } }
";

/// The log of a `work` with the body `b`, its scope's end included, with
/// the items `more` beside it.
pub fn log_with(more: &str, b: &str) -> i64 {
    exit(&format!(
        "{NOISY}{more}fn work() {{ {b} }}\nfn main() -> Word {{ work(); unsafe {{ LOG }} }}"
    ))
}

/// A machine with `src` compiled into memory, and the assembly.
pub fn load(src: &str) -> (Machine, String) {
    load_with(src, "")
}

/// The same with `extra` assembly after the program's (for `extern fn`s).
pub fn load_with(src: &str, extra: &str) -> (Machine, String) {
    let assembly = format!("{}\n{extra}\n", compiled(src).assembly);
    let image = detrytus_asm::assemble(&assembly, Some("main.s"))
        .unwrap_or_else(|e| panic!("does not assemble: {e}\n{assembly}"));
    (machine(image), assembly)
}

/// The RAM pages `image` needs: up to the page of its highest tryte,
/// which is the program's, above the stack and the statics of zeros
/// (docs/tryst.md section 9).
pub fn pages_needed(image: &detrytus_asm::Image) -> i64 {
    let (&top, _) = image.trytes.last_key_value().expect("an image holds something");
    (top + PAGE / 2).div_euclid(PAGE)
}

pub const PAGE: i64 = 19683;

/// A machine with `image` in memory and the RAM it needs.
pub fn machine(image: detrytus_asm::Image) -> Machine {
    machine_of(pages_needed(&image), image)
}

/// A machine of `pages` RAM pages with `image` in memory, as much of it
/// as there is RAM for.
pub fn machine_of(pages: i64, image: detrytus_asm::Image) -> Machine {
    let mut machine = Machine::with_harts(pages, 1, 1);
    for (addr, tryte) in image.trytes {
        machine.bus.poke(addr, tryte);
    }
    machine
}

/// The image of `src`, as `detrytus tryst -o FILE.dti` writes it.
pub fn image(src: &str) -> detrytus_asm::Image {
    let assembly = compiled(src).assembly;
    detrytus_asm::assemble(&assembly, Some("main.s"))
        .unwrap_or_else(|e| panic!("does not assemble: {e}"))
}

/// What `f` gives on a thread of its own, or a timeout after `secs`
/// seconds: work that grows faster than it should fails, not hangs.
pub fn within<T: Send + 'static>(
    secs: u64,
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<T, std::sync::mpsc::RecvTimeoutError> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || tx.send(f()));
    rx.recv_timeout(std::time::Duration::from_secs(secs))
}

pub const STEPS: u64 = 5_000_000;

/// The exit status and console output of running `src`.
pub fn run(src: &str) -> (i64, String) {
    run_with(src, "")
}

pub fn run_with(src: &str, extra: &str) -> (i64, String) {
    let (mut machine, assembly) = load_with(src, extra);
    match machine.run(STEPS) {
        Outcome::Exit { code, .. } => (code, machine.bus.console.text()),
        other => panic!("{other:?}\n{assembly}"),
    }
}

/// What a run of `src` stops on.
pub fn stop(src: &str) -> Outcome {
    load(src).0.run(STEPS)
}

/// The exit status and output of `src` on a machine with `spare` pages
/// of RAM past the ones the program is in.
pub fn run_on(src: &str, spare: i64, steps: u64) -> (i64, String) {
    let image = image(src);
    let mut machine = machine_of(pages_needed(&image) + spare, image);
    match machine.run(steps) {
        Outcome::Exit { code, .. } => (code, machine.bus.console.text()),
        other => panic!("{other:?}"),
    }
}

pub fn exit(src: &str) -> i64 {
    run(src).0
}

pub const H27: i64 = 3_812_798_742_493;

pub const PUTC: &str = "extern fn putc(c: Word);\nfn put(c: Word) { unsafe { putc(c); } }\n";

/// The exit status and console output of running the tests of `files`
/// (the first the root), built as `detrytus tryst --test` builds them.
pub fn run_tests(files: &[(&str, &str)]) -> (i64, String) {
    let (code, text, _) = run_tests_with(files, "", STEPS);
    (code, text)
}

/// The same with `extra` assembly after the program's (for `extern
/// fn`s) and up to `max_steps`, with the steps the run took.
pub fn run_tests_with(files: &[(&str, &str)], extra: &str, max_steps: u64) -> (i64, String, u64) {
    let output = with_files(files, |p| detrytus_tryst::compile_tests(p))
        .unwrap_or_else(|e| panic!("does not compile: {e}"));
    let assembly = format!("{}\n{extra}\n", output.assembly);
    let image = detrytus_asm::assemble(&assembly, Some("main.s"))
        .unwrap_or_else(|e| panic!("does not assemble: {e}\n{assembly}"));
    let mut machine = machine(image);
    match machine.run(max_steps) {
        Outcome::Exit { code, steps } => (code, machine.bus.console.text(), steps),
        // The console names the test that was running; the assembly
        // (over 100 KB for trynum's model) would bury it.
        other => panic!("{other:?}\nconsole:\n{}", machine.bus.console.text()),
    }
}

/// The assembly of a server section, its symbols under `k$`, made of `src`.
pub fn section(src: &str) -> String {
    let options = Options { tests: false, checks: false, section: Some("k".into()) };
    with_file(src, |p| compile_with(p, &[], &options))
        .unwrap_or_else(|e| panic!("does not compile: {e}\n{src}"))
        .assembly
}
