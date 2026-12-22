//! A static of the prelude or of a crate is part of the output only where
//! emitted code names it, as the functions are (docs/tryst.md sections 6,
//! 27 and 28); the program's own statics are always emitted. A server
//! section holds a static of zeros as its own data, so a crate's test
//! model that the server never touches must cost it nothing.

mod common;

use common::*;
use detrytus_core::Outcome;
use detrytus_tryst::{Failure, Options, compile_with};

/// `files` compiled with the crate `fs` (root `lib.tst`), the first file
/// the program's root, as a section or as a normal build.
fn build(files: &[(&str, &str)], section: bool) -> Result<String, Failure> {
    with_files(files, |root| {
        let dir = root.parent().unwrap();
        let crates = vec![("fs".to_string(), dir.join("lib.tst"))];
        let options = Options { tests: false, section: section.then(|| "srv".into()) };
        compile_with(root, &crates, &options).map(|o| o.assembly)
    })
}

fn assembly(files: &[(&str, &str)], section: bool) -> String {
    build(files, section).unwrap_or_else(|e| panic!("does not compile: {e}"))
}

/// A label the assembly defines.
fn defines(assembly: &str, symbol: &str) -> bool {
    assembly.lines().any(|l| l.split_whitespace().next() == Some(&format!("{symbol}:")))
}

/// Whether the assembly names `symbol` at all, as a label or a map entry.
fn names(assembly: &str, symbol: &str) -> bool {
    assembly.contains(&format!(" {symbol},")) || defines(assembly, symbol)
}

/// 3^16 words, 3^17 trytes (about 130M): the size of a crate's in-memory
/// test disk, which no server section has room for.
const HUGE: u64 = 3u64.pow(16);

/// The crate: a disk of zeros no function of the program reaches, a
/// counter some of its functions do, and a function that reaches a static
/// and is small enough to be copied into its callers.
fn lib() -> String {
    format!(
        "pub static mut DISK: [Word; {HUGE}] = [0; {HUGE}];
         pub static mut COUNT: Word = 0;
         pub static mut TALLY: [Word; 2] = [0; 2];
         pub static KNOWN: Word = 7;
         pub fn bump() -> Word {{ unsafe {{ COUNT += 1; COUNT }} }}
         pub fn known() -> Word {{ KNOWN }}
         pub fn write(i: Word, v: Word) {{ unsafe {{ DISK[i] = v; }} }}"
    )
}

const HOST: &str = "
        .equ  POWER_OFF, -39366
        .section reset, 0
        li    sp, 49206
        call  srv$serve
        li    t0, POWER_OFF
        sw    a0, 0(t0)

tryst_panic:
        li    t0, POWER_OFF
        li    a0, 99
        sw    a0, 0(t0)

        .section program, 118098
";

#[test]
fn an_unreached_crate_static_is_not_in_a_section() {
    let files = [("main.tst", "pub fn serve() -> Word { fs::known() }"), ("lib.tst", &lib())];
    let asm = assembly(&files, true);
    assert!(!asm.contains("DISK"), "{asm}");
    assert!(!asm.contains("COUNT"), "{asm}");
    // KNOWN is reached; the section holds exactly what code uses.
    assert!(defines(&asm, "srv$fs$KNOWN"), "{asm}");
}

#[test]
fn a_section_without_the_crates_disk_assembles_in_a_host() {
    let files = [("main.tst", "pub fn serve() -> Word { fs::known() }"), ("lib.tst", &lib())];
    let assembly = format!("{HOST}\n{}\n", assembly(&files, true));
    let image = detrytus_asm::assemble(&assembly, Some("host.s"))
        .unwrap_or_else(|e| panic!("does not assemble: {e}\n{assembly}"));
    let mut machine = machine(image);
    match machine.run(STEPS) {
        Outcome::Exit { code, .. } => assert_eq!(code, 7, "{assembly}"),
        other => panic!("{other:?}\n{assembly}"),
    }
}

#[test]
fn a_crate_static_its_called_function_uses_is_there_and_reads() {
    let main = "pub fn serve() -> Word { fs::bump(); fs::bump(); fs::bump() }";
    let files = [("main.tst", main), ("lib.tst", &lib())];
    let asm = assembly(&files, true);
    assert!(defines(&asm, "srv$fs$COUNT"), "{asm}");
    // Its neighbours that nothing reaches are not.
    assert!(!asm.contains("DISK"), "{asm}");
    assert!(!asm.contains("TALLY"), "{asm}");
    let assembly = format!("{HOST}\n{asm}\n");
    let image = detrytus_asm::assemble(&assembly, Some("host.s"))
        .unwrap_or_else(|e| panic!("does not assemble: {e}\n{assembly}"));
    match machine(image).run(STEPS) {
        Outcome::Exit { code, .. } => assert_eq!(code, 3, "{assembly}"),
        other => panic!("{other:?}\n{assembly}"),
    }
}

#[test]
fn a_static_reached_through_an_inlined_copy_is_still_emitted() {
    // `known` is one load: small enough to be copied into `serve`, which
    // then names KNOWN itself.
    let files = [("main.tst", "pub fn serve() -> Word { fs::known() }"), ("lib.tst", &lib())];
    let asm = assembly(&files, true);
    assert!(defines(&asm, "srv$fs$KNOWN"), "{asm}");
    // The precondition: serve has the copy, not a call.
    assert!(!asm.contains("call  srv$fs$known"), "{asm}");
}

#[test]
fn the_programs_own_statics_are_kept_in_a_section() {
    // Whatever the program defines is emitted, used or not.
    let main = "static mut MINE: [Word; 4] = [0; 4];\nstatic ONE: Word = 1;\n\
                pub fn serve() -> Word { 0 }";
    let files = [("main.tst", main), ("lib.tst", &lib())];
    let asm = assembly(&files, true);
    assert!(defines(&asm, "srv$MINE"), "{asm}");
    assert!(defines(&asm, "srv$ONE"), "{asm}");
}

#[test]
fn the_programs_own_unused_static_is_still_emitted_in_a_normal_build() {
    let main = "static mut MINE: [Word; 4] = [0; 4];\nstatic ONE: Word = 1;\n\
                fn main() -> Word { 0 }";
    let files = [("main.tst", main), ("lib.tst", &lib())];
    let asm = assembly(&files, false);
    assert!(names(&asm, "MINE"), "{asm}");
    assert!(defines(&asm, "ONE"), "{asm}");
}

#[test]
fn a_normal_builds_map_lists_only_the_reached_crate_statics() {
    let main = "fn main() -> Word { fs::bump(); fs::bump() }";
    let files = [("main.tst", main), ("lib.tst", &lib())];
    let asm = assembly(&files, false);
    assert!(names(&asm, "fs$COUNT"), "{asm}");
    assert!(!asm.contains("fs$DISK"), "{asm}");
    assert!(!asm.contains("fs$TALLY"), "{asm}");
    // And the program runs, with the disk it never reserved.
    let image = detrytus_asm::assemble(&asm, Some("main.s"))
        .unwrap_or_else(|e| panic!("does not assemble: {e}\n{asm}"));
    match machine(image).run(STEPS) {
        Outcome::Exit { code, .. } => assert_eq!(code, 2, "{asm}"),
        other => panic!("{other:?}\n{asm}"),
    }
}

#[test]
fn a_reached_disk_is_still_reserved_and_written() {
    let main = "fn main() -> Word { fs::write(5, 4); 4 }";
    let files = [("main.tst", main), ("lib.tst", &small_disk())];
    let asm = assembly(&files, false);
    assert!(names(&asm, "fs$DISK"), "{asm}");
}

/// A crate whose disk is reachable and fits.
fn small_disk() -> String {
    "pub static mut DISK: [Word; 64] = [0; 64];
     pub fn write(i: Word, v: Word) { unsafe { DISK[i] = v; } }"
        .to_string()
}
