//! A server section (docs/tryst.md section 28): assembly with no start
//! code and no test runner, every symbol the program defines under the
//! section's prefix, the host's names (`extern fn`, `extern static`,
//! `tryst_panic`) as written, and a root `pub fn` kept as an entry.

mod common;

use common::*;
use detrytus_core::Outcome;
use detrytus_tryst::{Failure, Options, compile_with};
use std::path::PathBuf;

fn section_options(prefix: &str) -> Options {
    Options { tests: false, checks: false, section: Some(prefix.into()) }
}

fn build(files: &[(&str, &str)], crates: &[(&str, &str)], prefix: &str) -> Result<String, Failure> {
    with_files(files, |root| {
        let dir = root.parent().unwrap();
        let crates: Vec<(String, PathBuf)> =
            crates.iter().map(|(name, file)| (name.to_string(), dir.join(file))).collect();
        compile_with(root, &crates, &section_options(prefix)).map(|o| o.assembly)
    })
}

fn section(src: &str, prefix: &str) -> String {
    build(&[("main.tst", src)], &[], prefix).unwrap_or_else(|e| panic!("does not compile: {e}"))
}

/// The labels `asm` defines: a name, then `:`, at the start of a line or
/// after its indentation (the emitted code puts them at column 0, but a
/// label that moved would still be seen).
fn labels(asm: &str) -> Vec<String> {
    asm.lines()
        .map(str::trim_start)
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split_once(':'))
        .map(|(name, _)| name.to_string())
        .filter(|n| !n.is_empty() && !n.contains(char::is_whitespace) && !n.contains(','))
        .collect()
}

/// The labels `asm` defines and the symbols of the functions it notes as
/// copied into every caller: every symbol the section names as its own.
fn named(asm: &str) -> Vec<String> {
    let copied = asm.lines().filter_map(|l| l.split_once(": copied into every caller, as "));
    labels(asm).into_iter().chain(copied.map(|(_, s)| s.to_string())).collect()
}

/// A program with every kind of symbol: functions, a static of data, one
/// of zeros, a string, a `DWord` division (a helper), a method.
const PROGRAM: &str = r#"
extern fn host_add(a: Word, b: Word) -> Word;
extern static HOST_CELL: [Word; 2];
static TABLE: [Word; 3] = [1, 2, 4];
static mut TALLY: [Word; 4] = [0; 4];

struct Counter { n: Word }
impl Counter {
    fn bump(inout self) -> Word { self.n += 1; self.n }
}

fn twice(x: Word) -> Word { x * 2 }
fn private_unused() -> Word { 99 }

fn quotient(a: DWord, b: DWord) -> DWord { a / b }

pub fn entry() -> Word {
    let mut c = Counter { n: 0 };
    c.bump();
    if quotient(100 as DWord, 7 as DWord) != (14 as DWord) { panic("division"); }
    unsafe {
        TALLY[1] = twice(TABLE[2]);
        HOST_CELL[0] = 5;
        host_add(TALLY[1], HOST_CELL[1]) - 4 - c.n + 1
    }
}

pub fn unused_entry() -> Word { 1 }
fn main() -> Word { 0 }
"#;

#[test]
fn a_section_has_no_start_code_and_prefixes_its_symbols() {
    let asm = section(PROGRAM, "fs");
    for gone in [
        "_start",
        "putc:",
        "tryst_panic:",
        "tryst$entry",
        "tryst$end",
        ".section",
        "tryst$stack_pages",
        "tryst$program",
    ] {
        assert!(!asm.contains(gone), "`{gone}` is in a section:\n{asm}");
    }
    let defined = named(&asm);
    for want in [
        "fs$entry",
        "fs$twice",
        "fs$Counter.bump",
        "fs$TABLE",
        "fs$TALLY",
        "fs$tryst$ddiv",
        ".fs$tryst$str$1",
    ] {
        assert!(defined.iter().any(|l| l == want), "no `{want}` in {defined:?}\n{asm}");
    }
    // Every symbol the section defines is under its prefix; the compiler's
    // own labels and the data labels too.
    for label in &defined {
        let name = label.strip_prefix('.').unwrap_or(label);
        assert!(name.starts_with("fs$"), "`{label}` is not under the prefix:\n{asm}");
    }
}

#[test]
fn extern_names_are_left_as_written() {
    let asm = section(PROGRAM, "fs");
    assert!(asm.contains("call  host_add"), "{asm}");
    assert!(asm.contains("la    ") && asm.contains(", HOST_CELL"), "{asm}");
    assert!(asm.contains("tryst_panic"), "{asm}");
    for label in ["host_add", "HOST_CELL", "tryst_panic"] {
        assert!(!labels(&asm).iter().any(|l| l == label), "the section defines `{label}`");
        assert!(!asm.contains(&format!("fs${label}")), "`{label}` was prefixed:\n{asm}");
    }
}

#[test]
fn a_root_pub_fn_is_kept_unused() {
    let asm = section(PROGRAM, "fs");
    let defined = labels(&asm);
    assert!(defined.iter().any(|l| l == "fs$unused_entry"), "{asm}");
    // A function that is not `pub` is code where it is called, and `main`
    // is no entry of a section.
    assert!(!defined.iter().any(|l| l == "fs$private_unused"), "{asm}");
    assert!(!defined.iter().any(|l| l == "fs$main"), "{asm}");
}

#[test]
fn a_section_needs_no_main() {
    let asm = section("pub fn serve() -> Word { 3 }", "fs");
    assert!(labels(&asm).iter().any(|l| l == "fs$serve"), "{asm}");
}

#[test]
fn a_crates_symbols_are_under_the_prefix_too() {
    let files = [
        (
            "main.tst",
            "use tryfs::fs::twice;\npub fn serve(x: Word) -> Word { twice(x) + tryfs::fs::K }",
        ),
        ("lib.tst", "pub mod fs;"),
        ("fs.tst", "pub fn twice(x: Word) -> Word { x + x }\npub static K: Word = 3;"),
    ];
    let asm = build(&files, &[("tryfs", "lib.tst")], "fs").unwrap_or_else(|e| panic!("{e}"));
    let defined = named(&asm);
    assert!(defined.iter().any(|l| l == "fs$tryfs$fs.twice"), "{defined:?}\n{asm}");
    assert!(defined.iter().any(|l| l == "fs$tryfs$fs.K"), "{defined:?}\n{asm}");
    assert!(defined.iter().all(|l| l.starts_with("fs$")), "{defined:?}");
}

#[test]
fn two_sections_and_a_host_do_not_clash() {
    let a = section(PROGRAM, "fs");
    let b = section(PROGRAM, "net");
    let host = format!("{HOST}\n{a}\n{b}\n");
    detrytus_asm::assemble(&host, Some("host.s")).unwrap_or_else(|e| panic!("{e}"));
}

#[test]
fn a_prefix_is_a_name() {
    for bad in ["", "9fs", "f s", "a$b", "fs.x"] {
        let e = build(&[("main.tst", "pub fn f() {}")], &[], bad)
            .expect_err(&format!("`{bad}` was taken"));
        assert!(e.error.to_string().contains("--section"), "{bad}: {e}");
    }
}

/// The host: it places the section, sets `sp`, calls the entry and
/// exits with its result; and it defines what the section reaches by
/// name.
const HOST: &str = "
        .equ  POWER_OFF, -39366
        .section reset, 0
        li    sp, 49206
        call  fs$entry
        li    t0, POWER_OFF
        sw    a0, 0(t0)

host_add:
        add   a0, a0, a1
        ret

tryst_panic:
        li    t0, POWER_OFF
        li    a0, 99
        sw    a0, 0(t0)

        .section data, 78732
HOST_CELL:
        .word 0, 3
        .section program, 118098
";

#[test]
fn a_section_assembles_inside_a_host_program() {
    let assembly = format!("{HOST}\n{}\n", section(PROGRAM, "fs"));
    let image = detrytus_asm::assemble(&assembly, Some("host.s"))
        .unwrap_or_else(|e| panic!("does not assemble: {e}\n{assembly}"));
    let mut machine = machine(image);
    match machine.run(STEPS) {
        Outcome::Exit { code, .. } => assert_eq!(code, 7, "{assembly}"),
        other => panic!("{other:?}\n{assembly}"),
    }
}

#[test]
fn a_section_is_not_a_test_image() {
    let opts = Options { tests: true, checks: false, section: Some("fs".into()) };
    let got = with_file("pub fn f() {}", |root| compile_with(root, &[], &opts));
    let e = got.expect_err("compiled").error.to_string();
    assert!(e.contains("--section") && e.contains("--test"), "{e}");
}

#[test]
fn a_generic_root_pub_fn_is_refused_not_dropped_from_a_section() {
    let src = "pub fn ident[T: Copy](x: T) -> T { x }\npub fn serve() -> Word { 2 }";
    let opts = Options { tests: false, checks: false, section: Some("fs".into()) };
    let got = with_file(src, |root| compile_with(root, &[], &opts));
    match got {
        Ok(out) => panic!(
            "compiled; the entry `ident` is silently absent (the host would not link):\n{}",
            out.assembly
        ),
        Err(e) => {
            let e = e.error.to_string();
            assert!(e.contains("`ident`") && e.contains("generic"), "{e}");
        }
    }
}

#[test]
fn a_section_without_an_entry_is_refused() {
    for src in ["fn main() {}", "fn helper() {}\nmod m;", "pub fn f[T](x: T) {}"] {
        let got = build(&[("main.tst", src), ("m.tst", "pub fn g() {}")], &[], "fs");
        let e = got.expect_err("compiled").error.to_string();
        assert!(e.contains("no `pub fn`") || e.contains("generic"), "{src}: {e}");
    }
    // A `pub fn` in a module is not the root's.
    let got = build(&[("main.tst", "mod m;"), ("m.tst", "pub fn g() {}")], &[], "fs");
    let e = got.expect_err("compiled").error.to_string();
    assert!(e.contains("a section has no entry: no `pub fn` at its root"), "{e}");
}

#[test]
fn the_compilers_prefix_is_not_a_section_prefix() {
    let e = build(&[("main.tst", "pub fn f() {}")], &[], "tryst").expect_err("compiled");
    let e = e.error.to_string();
    assert!(e.contains("`tryst`") && e.contains("--section"), "{e}");
}

/// Every label a section defines is under the prefix, whatever the
/// program holds: a crate, a closure, an iterator chain, a float, a
/// generic function at two types, a method, a string and statics.
#[test]
fn every_label_of_a_wide_program_is_under_the_prefix() {
    let main = r#"
use lib::twice;
fn pick[T: Copy](a: T, b: T, first: bool) -> T { if first { a } else { b } }
struct Acc { n: Word }
impl Acc { fn add(inout self, d: Word) { self.n += d; } }
static NAMES: [Tryte; 2] = [1 as Tryte, 2 as Tryte];
pub fn serve(v: [Word]) -> Word {
    let k = twice(2);
    let total = v.copied().map(fn(x) x + k).sum();
    let mut a = Acc { n: 0 };
    a.add(total);
    let f = pick(1.5, 2.5, a.n > 3);
    if f > 2.0 { panic("big"); }
    pick(a.n, 0, true)
}
"#;
    let files = [("main.tst", main), ("lib.tst", "pub fn twice(x: Word) -> Word { x + x }")];
    let asm = build(&files, &[("lib", "lib.tst")], "fs").unwrap_or_else(|e| panic!("{e}"));
    let defined = labels(&asm);
    assert!(defined.len() > 8, "{defined:?}");
    for label in &defined {
        let name = label.strip_prefix('.').unwrap_or(label);
        assert!(name.starts_with("fs$"), "`{label}` is not under the prefix:\n{asm}");
    }
    // The host calls `serve`, not `entry`; it only has to assemble.
    let host = format!("{}\n{asm}\n", HOST.replace("fs$entry", "fs$serve"));
    detrytus_asm::assemble(&host, Some("host.s")).unwrap_or_else(|e| panic!("{e}\n{asm}"));
}

/// Statics of zeros are stored in a section: a tryte, a `DWord` and a
/// struct each name what they should, and the host reads zeros.
#[test]
fn zero_statics_of_each_kind_are_stored_and_read_as_zeros() {
    let src = "
struct P { a: Word, b: Tryte }
static mut T: Tryte = 0 as Tryte;
static mut D: DWord = 0 as DWord;
static mut S: P = P { a: 0, b: 0 as Tryte };
static mut W: Word = 0;
pub fn entry() -> Word {
    unsafe {
        S.a = 3;
        D = D + (4 as DWord);
        T = (T as Word + 1) as Tryte;
        W = 1;
        S.a + S.b as Word + (D as Word) + (T as Word) + W
    }
}";
    let asm = section(src, "fs");
    let defined = labels(&asm);
    for l in ["fs$T", "fs$D", "fs$S", "fs$W"] {
        assert!(defined.iter().any(|d| d == l), "no {l}: {defined:?}\n{asm}");
    }
    let assembly = format!("{HOST}\n{asm}\n");
    let image = detrytus_asm::assemble(&assembly, Some("host.s"))
        .unwrap_or_else(|e| panic!("does not assemble: {e}\n{assembly}"));
    // Each label is where its type wants it: words at a multiple of 3.
    for (l, aligned) in [("fs$D", true), ("fs$S", true), ("fs$W", true), ("fs$T", false)] {
        let at = image.symbols[l];
        assert!(!aligned || at % 3 == 0, "{l} is at {at}");
    }
    let mut m = machine(image);
    match m.run(STEPS) {
        Outcome::Exit { code, .. } => assert_eq!(code, 3 + 4 + 1 + 1, "{assembly}"),
        other => panic!("{other:?}\n{assembly}"),
    }
}
