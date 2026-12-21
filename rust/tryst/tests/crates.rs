//! Crates named to the compiler (docs/tryst.md section 27): a program
//! reaches a crate's `pub` items by the crate's name, a crate's symbols
//! carry its name, and a crate that is not named is refused by name.

mod common;

use common::*;
use detrytus_core::Outcome;
use detrytus_tryst::{Failure, Options, Output, compile_with};
use std::path::PathBuf;

/// `files` written out, the first the program's root, compiled with
/// each of `crates` (its name, and its root among `files`).
fn build(files: &[(&str, &str)], crates: &[(&str, &str)], tests: bool) -> Result<Output, Failure> {
    with_files(files, |root| {
        let dir = root.parent().unwrap();
        let crates: Vec<(String, PathBuf)> =
            crates.iter().map(|(name, file)| (name.to_string(), dir.join(file))).collect();
        compile_with(root, &crates, &Options { tests, section: None })
    })
}

fn assembly(files: &[(&str, &str)], crates: &[(&str, &str)]) -> String {
    build(files, crates, false).unwrap_or_else(|e| panic!("does not compile: {e}")).assembly
}

/// The exit status and console output of running the program, and its
/// assembly.
fn runs(files: &[(&str, &str)], crates: &[(&str, &str)]) -> (i64, String) {
    let assembly = assembly(files, crates);
    let image = detrytus_asm::assemble(&assembly, Some("main.s"))
        .unwrap_or_else(|e| panic!("does not assemble: {e}\n{assembly}"));
    let mut machine = machine(image);
    match machine.run(STEPS) {
        Outcome::Exit { code, .. } => (code, assembly),
        other => panic!("{other:?}\n{assembly}"),
    }
}

fn refusal(files: &[(&str, &str)], crates: &[(&str, &str)]) -> String {
    match build(files, crates, false) {
        Ok(_) => panic!("compiled, but should not have"),
        Err(e) => e.error.to_string(),
    }
}

fn says(files: &[(&str, &str)], crates: &[(&str, &str)], want: &str) {
    let got = refusal(files, crates);
    assert!(got.contains(want), "want: {want}\ngot:  {got}");
}

/// A label the assembly defines.
fn defines(assembly: &str, symbol: &str) -> bool {
    assembly.lines().any(|l| l.split_whitespace().next() == Some(&format!("{symbol}:")))
}

#[test]
fn a_program_uses_a_crates_pub_fn() {
    let files = [
        ("main.tst", "use c::twice;\nfn main() -> Word { twice(20) + c::inc(1) + c::m::three() }"),
        (
            "c/lib.tst",
            "pub mod m;\npub fn twice(x: Word) -> Word { x * 2 }\npub fn inc(x: Word) -> Word { x + 1 }\npub fn unused() -> Word { 5 }",
        ),
        ("c/m.tst", "pub fn three() -> Word { 3 }"),
    ];
    let (code, asm) = runs(&files, &[("c", "c/lib.tst")]);
    assert_eq!(code, 45);
    // A crate's symbols carry its name and `$` (section 27).
    assert!(defines(&asm, "c$twice"), "{asm}");
    assert!(defines(&asm, "c$m.three"), "{asm}");
    // A crate's functions are code where they are called, as the
    // prelude's are.
    assert!(!asm.contains("c$unused"), "{asm}");
}

#[test]
fn a_crates_private_item_is_refused() {
    let lib = "fn x() -> Word { 1 }\npub fn y() -> Word { x() }\npub struct P { v: Word }\npub fn p() -> P { P { v: 2 } }";
    let crates = [("c", "c/lib.tst")];
    for main in ["fn main() -> Word { c::x() }", "use c::x;\nfn main() -> Word { x() }"] {
        says(&[("main.tst", main), ("c/lib.tst", lib)], &crates, "`c::x` is private to crate `c`");
    }
    says(
        &[("main.tst", "fn main() -> Word { c::p().v }"), ("c/lib.tst", lib)],
        &crates,
        "field `v` of `c::P` is private",
    );
    // Inside the crate, its private items are its own.
    let (code, _) =
        runs(&[("main.tst", "fn main() -> Word { c::y() }"), ("c/lib.tst", lib)], &crates);
    assert_eq!(code, 1);
}

/// The program and two crates each define `fn find`, `struct Node` and
/// `static K`, and use them: each name reaches its own.
#[test]
fn two_crates_define_the_same_names() {
    let crate_src = |find: i64, k: i64| {
        format!(
            "pub struct Node {{ pub v: Word }}
             pub static K: Word = {k};
             pub fn find() -> Word {{ {find} }}
             pub fn probe() -> Word {{ let n = Node {{ v: K }}; find() * 10 + n.v }}"
        )
    };
    let main = "
        struct Node { v: Word }
        static K: Word = 2;
        fn find() -> Word { 1 }
        fn main() -> Word {
            let n = Node { v: K };
            let m = c::Node { v: c::K };
            find() + n.v * 10 + c::find() * 100 + m.v * 1000 + d::probe() * 10000
        }";
    let (c, d) = (crate_src(3, 4), crate_src(5, 6));
    let files = [("main.tst", main), ("c/lib.tst", c.as_str()), ("d/lib.tst", d.as_str())];
    let (code, asm) = runs(&files, &[("c", "c/lib.tst"), ("d", "d/lib.tst")]);
    assert_eq!(code, 1 + 20 + 300 + 4000 + 560_000);
    for symbol in ["find", "c$find", "d$find", "K", "c$K", "d$K"] {
        assert!(defines(&asm, symbol), "{symbol}\n{asm}");
    }
}

#[test]
fn a_crate_uses_a_crate() {
    let files = [
        ("main.tst", "fn main() -> Word { b::top() }"),
        ("a/lib.tst", "pub mod m;\npub fn base() -> Word { 40 }"),
        ("a/m.tst", "pub fn more() -> Word { 2 }"),
        ("b/lib.tst", "use a::base;\npub fn top() -> Word { base() + a::m::more() }"),
    ];
    let (code, _) = runs(&files, &[("a", "a/lib.tst"), ("b", "b/lib.tst")]);
    assert_eq!(code, 42);
}

#[test]
fn an_unknown_crate_is_refused_by_name() {
    let named = "a crate is named with `--crate NAME=PATH`";
    says(
        &[("main.tst", "use tryfs::fs::Fs;\nfn main() {}")],
        &[],
        &format!(
            "main.tst:1: `tryfs`: there is no `tryfs` in the root module, and no crate named `tryfs`; {named}"
        ),
    );
    // Another crate is named, but not this one.
    says(
        &[("main.tst", "use d::x;\nfn main() {}"), ("c/lib.tst", "pub fn x() {}")],
        &[("c", "c/lib.tst")],
        "`d`: there is no `d` in the root module, and no crate named `d`",
    );
    // A crate's own `use` starts at its own root.
    says(
        &[("main.tst", "fn main() { c::x(); }"), ("c/lib.tst", "use zz::y;\npub fn x() {}")],
        &[("c", "c/lib.tst")],
        "lib.tst:1: `zz`: there is no `zz` in crate `c`, and no crate named `zz`",
    );
    says(
        &[("main.tst", "fn main() -> Word { core::cmp::max(1, 2) }")],
        &[],
        &format!("`core`: there is no `core` in scope, and no crate named `core`; {named}"),
    );
    says(
        &[("main.tst", "extern crate tryfs;\nfn main() {}")],
        &[],
        &format!("`extern crate tryfs`: {named}, not declared in the program"),
    );
}

#[test]
fn generic_code_from_a_crate_is_instanced_in_the_user() {
    let files = [
        (
            "main.tst",
            "#[derive(Clone, Copy, Eq, Ord)]
             struct P { v: Word }
             fn main() -> Word {
                 let p = c::max(P { v: 3 }, P { v: 7 });
                 let q = c::max(c::Q { v: 9 }, c::Q { v: 4 });
                 c::max(30, 20) + p.v * 100 + q.v * 1000
             }",
        ),
        (
            "c/lib.tst",
            "pub fn max[T: Ord + Copy](a: T, b: T) -> T { if a < b { b } else { a } }
             #[derive(Clone, Copy, Eq, Ord)]
             pub struct Q { pub v: Word }",
        ),
    ];
    let (code, asm) = runs(&files, &[("c", "c/lib.tst")]);
    assert_eq!(code, 30 + 700 + 9000);
    // One instance per type, each under the crate's name; a crate's type
    // in an instance's types is spelled with `$8` for its `$`.
    for symbol in ["c$max$Word", "c$max$P", "c$max$c$8Q"] {
        assert!(defines(&asm, symbol), "{symbol}\n{asm}");
    }
}

#[test]
fn a_crate_name_is_checked() {
    let files = [("main.tst", "mod c;\nfn main() {}"), ("c.tst", ""), ("lib.tst", "")];
    says(
        &files,
        &[("c", "lib.tst")],
        "main.tst:1: `c` names both this item and the crate given as `--crate c=",
    );
    let files = [("main.tst", "fn c() {}\nfn main() {}"), ("lib.tst", "")];
    says(&files, &[("c", "lib.tst")], "main.tst:1: `c` names both this item and the crate");
    let files = [("main.tst", "fn main() {}"), ("lib.tst", "")];
    for (name, why) in [
        ("fn", "`fn` is a keyword"),
        ("9x", "`9x` is not a name"),
        ("prelude", "`prelude` is the library"),
        ("builtin", "`builtin` names the builtins"),
    ] {
        says(&files, &[(name, "lib.tst")], why);
    }
    says(&files, &[("c", "lib.tst"), ("c", "lib.tst")], "the crate `c` is named twice");
}

#[test]
fn a_crates_type_gets_methods_in_its_own_crate() {
    let files = [
        ("main.tst", "impl c::P { fn more(self) -> Word { 1 } }\nfn main() {}"),
        ("c/lib.tst", "pub struct P { pub v: Word }"),
    ];
    says(
        &files,
        &[("c", "c/lib.tst")],
        "an impl belongs with its type: `c::P` is declared in crate `c`",
    );
}

#[test]
fn only_the_programs_tests_run() {
    let files = [
        ("main.tst", "#[test]\nfn mine() { assert_eq(c::one(), 1); }"),
        ("c/lib.tst", "pub fn one() -> Word { 1 }\n#[test]\nfn theirs() { assert_eq(one(), 2); }"),
    ];
    let output = build(&files, &[("c", "c/lib.tst")], true)
        .unwrap_or_else(|e| panic!("does not compile: {e}"));
    let image = detrytus_asm::assemble(&output.assembly, Some("main.s"))
        .unwrap_or_else(|e| panic!("does not assemble: {e}\n{}", output.assembly));
    let mut machine = machine(image);
    assert!(matches!(machine.run(STEPS), Outcome::Exit { code: 0, .. }));
    assert_eq!(machine.bus.console.text(), "test mine ... ok\n");
}
