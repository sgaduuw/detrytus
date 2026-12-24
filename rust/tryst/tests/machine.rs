//! What code that drives the machine rests on (docs/tryst.md section 9):
//! `builtin::csrr`, and accesses through raw pointers, each kept, whole
//! and in order, since a device's registers may be behind them.

mod common;

use common::*;
use detrytus_core::Outcome;

/// The instructions of a section made of `src`, one a line, single-spaced.
fn code(src: &str) -> Vec<String> {
    section(src)
        .lines()
        .filter(|l| l.starts_with(' '))
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect()
}

/// The accesses of `src`'s code to memory through a pointer, in order:
/// `r` for a load and `w` for a store. The frame is not one.
fn accesses(src: &str) -> String {
    code(src)
        .iter()
        .filter(|l| !l.ends_with("(sp)") && !l.ends_with("(s0)"))
        .filter_map(|l| match l.split(' ').next().unwrap() {
            "lw" | "lt" => Some('r'),
            "sw" | "st" => Some('w'),
            _ => None,
        })
        .collect()
}

#[test]
fn csrr_reads_a_csr() {
    // `hartid`, then `cycle` twice.
    let src = "
        const CYCLE: Word = -8748;
        fn main() -> Word {
            unsafe {
                let first = builtin::csrr(CYCLE);
                let second = builtin::csrr(CYCLE);
                assert(second > first);
                builtin::csrr(4374)
            }
        }";
    assert_eq!(exit(src), 0);
}

#[test]
fn csrr_needs_unsafe() {
    says("fn main() -> Word { builtin::csrr(-8748) }", "`builtin::csrr` needs `unsafe`");
}

#[test]
fn csrr_takes_one_constant() {
    let main =
        |args: &str| format!("fn main(){{ let n = 1; unsafe {{ builtin::csrr({args}); }} }}");
    says(&main("n"), "constant");
    says(&main(""), "takes 1 arguments, but 0 are given");
}

#[test]
fn a_number_that_is_no_csr_is_refused() {
    for n in ["0", "2198", "-1", "3812798742493"] {
        let src = format!("fn main() {{ unsafe {{ builtin::csrr({n}); }} }}");
        says(&src, &format!("takes the number of a CSR, and {n} is none"));
    }
}

#[test]
fn csr_reads_are_neither_merged_nor_dropped() {
    let lines = code(
        "pub fn f() -> Word {
            unsafe {
                builtin::csrr(-2187);
                let a = builtin::csrr(-8744);
                let b = builtin::csrr(-8747);
                a + b + builtin::csrr(-8744)
            }
        }",
    );
    let read: Vec<&str> = lines
        .iter()
        .filter(|l| l.starts_with("csrr "))
        .map(|l| l.rsplit(' ').next().unwrap())
        .collect();
    assert_eq!(read, ["-2187", "-8744", "-8747", "-8744"]);
}

/// Each body with the accesses it makes: in a function of its own, and in
/// one copied into a caller that calls it twice.
#[test]
fn every_access_through_a_raw_pointer_is_made() {
    for (what, body, made) in [
        ("two reads of one place", "let a = *p; let b = *p; a - b", "rr"),
        ("a read not used", "*p; let a = *p; 0", "rr"),
        ("two writes of one value", "*p = 1; *p = 1; 0", "ww"),
        ("a read after a write", "*p = 1; *p", "wr"),
        ("a write of what was read", "let a = *p; *p = a; a", "rw"),
        ("two places, in order", "*q = 1; let a = *p; *q = 2; a", "wrw"),
    ] {
        for ty in ["Word", "Tryte"] {
            let f = format!("fn f(p: *mut {ty}, q: *mut {ty}) -> {ty} {{ unsafe {{ {body} }} }}");
            assert_eq!(accesses(&format!("pub {f}")), made, "{what}, {ty}");
            let twice =
                format!("{f}\npub fn g(p: *mut {ty}, q: *mut {ty}) -> {ty} {{ f(p, q); f(p, q) }}");
            assert!(!code(&twice).iter().any(|l| l.starts_with("call ")), "{what}: f is copied");
            assert_eq!(accesses(&twice), made.repeat(2), "{what}, {ty}, copied");
        }
    }
}

/// A `match` or an `if let` on `*p` reads it once to test it. A name bound
/// through a `*mut` is the place itself, so each use is an access too;
/// one bound through a `*const` is a copy.
#[test]
fn a_match_on_a_pointers_target_reads_it_once_to_test_it() {
    let one = "#[derive(Copy, Clone)] struct P { at: Word }";
    for (ty, body, through_mut) in [
        ("P", "match *p { P { at } => at }", "rr"),
        ("P", "if let P { at } = *p { at } else { 0 }", "rr"),
        ("P", "match *p { x => x.at }", "rr"),
        ("P", "match *p { P { at } => at + at }", "rrr"),
        ("Word", "match *p { n => n }", "rr"),
        ("Word", "match *p { 0 => 1, n => n }", "rr"),
        ("Word", "match *p { 0 => 1, _ => 2 }", "r"),
        ("Word", "let v = *p; match v { 0 => 1, n => n + n }", "r"),
    ] {
        let of = |ptr: &str| {
            accesses(&format!("{one} pub fn f(p: *{ptr} {ty}) -> Word {{ unsafe {{ {body} }} }}"))
        };
        assert_eq!(of("const"), "r", "*const {ty}: {body}");
        assert_eq!(of("mut"), through_mut, "*mut {ty}: {body}");
    }
    let write = "pub fn f(p: *mut Word) { unsafe { match *p { n => { n = 5; } } } }";
    assert_eq!(accesses(write), "rw");
}

/// Of an enum or a larger struct, each test reads the part it names.
#[test]
fn a_match_on_a_larger_target_reads_a_part_for_each_test() {
    let types = "#[derive(Copy, Clone)] struct S { n: Word, m: Word }
        #[derive(Copy, Clone)] enum E { A, B, C }";
    for (ty, body, made) in [
        ("E", "match *p { E::A => 1, E::B => 2, E::C => 3 }", "rrr"),
        ("S", "match *p { S { n: 1, .. } => 1, S { n: 2, .. } => 2, _ => 3 }", "rr"),
        ("S", "match *p { S { n: 1 | 2 | 3, .. } => 1, _ => 2 }", "rrr"),
        ("S", "match *p { _ => 1 }", ""),
        ("S", "let v = *p; match v { S { n: 1 | 2 | 3, .. } => 1, _ => 2 }", "rr"),
    ] {
        for ptr in ["const", "mut"] {
            let src = format!("{types} pub fn f(p: *{ptr} {ty}) -> Word {{ unsafe {{ {body} }} }}");
            assert_eq!(accesses(&src), made, "*{ptr} {ty}: {body}");
        }
    }
}

/// The place is read each time round: here it changes under the loop, as
/// a device's register would, once the loop has run for a while.
#[test]
fn a_loop_that_polls_reads_each_time() {
    // A page of the stack far below what the program uses.
    const AT: i64 = 2 * PAGE;
    let (mut machine, assembly) = load(&format!(
        "fn main() -> Word {{
            let p = {AT} as *const Tryte;
            unsafe {{ let old = *p; while *p == old {{}} *p as Word }}
        }}"
    ));
    let waits = machine.run(10_000);
    assert!(!matches!(waits, Outcome::Exit { .. }), "{waits:?}\n{assembly}");
    machine.bus.poke(AT, 7);
    let ends = machine.run(10_000);
    assert!(matches!(ends, Outcome::Exit { code: 7, .. }), "{ends:?}\n{assembly}");
}
