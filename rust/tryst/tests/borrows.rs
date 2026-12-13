//! Moves, initialisation and exclusivity (docs/tryst.md sections 5, 7
//! and 8). Each test writes a small program to a temp dir, loads and
//! checks it, then runs the move check and the exclusivity check.

use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};

use detrytus_tryst::check::{Typed, check};
use detrytus_tryst::exclusive::check_exclusive;
use detrytus_tryst::load;
use detrytus_tryst::moves::check_moves;

static COUNT: AtomicUsize = AtomicUsize::new(0);

fn typed(src: &str) -> Typed {
    let dir = std::env::temp_dir().join(format!(
        "detrytus-tryst-borrows-{}-{}",
        std::process::id(),
        COUNT.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("main.tst"), src).unwrap();
    let loaded = load(&dir.join("main.tst"));
    std::fs::remove_dir_all(&dir).unwrap();
    let p = loaded.unwrap_or_else(|e| panic!("not resolved: {e}\n{src}"));
    check(p).unwrap_or_else(|e| panic!("not checked: {e}\n{src}"))
}

/// Both checks' verdict: the names of the locals that may be moved, or
/// the first error as printed.
fn run(src: &str) -> Result<HashSet<String>, String> {
    let t = typed(src);
    let info = check_moves(&t).map_err(|e| e.to_string())?;
    check_exclusive(&t).map_err(|e| e.to_string())?;
    Ok(info.maybe_moved.iter().map(|l| t.program.locals[l.0 as usize].name.clone()).collect())
}

fn ok(src: &str) -> HashSet<String> {
    run(src).unwrap_or_else(|e| panic!("refused: {e}\n{src}"))
}

/// Refused with an error on `line` that says `msg`.
fn refused(src: &str, line: usize, msg: &str) {
    match run(src) {
        Ok(_) => panic!("accepted, but should be refused with {msg:?}:\n{src}"),
        Err(e) => {
            assert!(e.contains(msg), "error {e:?} does not say {msg:?}\n{src}");
            assert!(e.contains(&format!("main.tst:{line}: ")), "error {e:?} is not on line {line}");
        }
    }
}

const S: &str = "struct S { x: Word, inner: In }\nstruct In { v: Word }\n\
                 fn eat(sink s: S) {}\nfn eat_in(sink i: In) {}\nfn read(s: S) {}\n\
                 fn make() -> S { S { x: 1, inner: In { v: 2 } } }\n";

fn with_s(body: &str) -> String {
    format!("{S}{body}")
}

// --- moves ---------------------------------------------------------------------

#[test]
fn use_after_move() {
    refused(
        &with_s("fn f() {\n let s = make();\n eat(s);\n read(s);\n}"),
        10,
        "`s` is used after it was moved on line 9",
    );
    // Copy values are copied, never moved.
    ok("fn take(sink w: Word) {}\nfn f() { let w = 3; take(w); take(w); }");
    // A move into a binding, an assignment, a literal and a return.
    refused(
        &with_s("fn f() {\n let s = make();\n let t = s;\n read(s);\n}"),
        10,
        "moved on line 9",
    );
    refused(
        &with_s("fn f() {\n let s = make();\n let mut t = make();\n t = s;\n read(s);\n}"),
        11,
        "moved on line 10",
    );
    refused(
        &with_s(
            "struct W { s: S }\nfn f() {\n let s = make();\n let w = W { s: s };\n read(s);\n}",
        ),
        11,
        "moved on line 10",
    );
    // Assigning again makes it usable.
    ok(&with_s("fn f() { let mut s = make(); eat(s); s = make(); read(s); }"));
    // A `sink self` receiver moves.
    refused(
        &with_s(
            "impl S { fn eat(sink self) {} }\nfn f() {\n let s = make();\n s.eat();\n read(s);\n}",
        ),
        11,
        "moved on line 10",
    );
}

#[test]
fn partial_moves() {
    // Moving a field leaves the others usable and the whole unusable.
    ok(&with_s("fn f() { let s = make(); let i = s.inner; let x = s.x; eat_in(i); }"));
    refused(
        &with_s("fn f() {\n let s = make();\n let i = s.inner;\n read(s);\n}"),
        10,
        "`s` is used after `s.inner` was moved on line 9",
    );
    refused(
        &with_s("fn f() {\n let s = make();\n eat_in(s.inner);\n let v = s.inner.v;\n}"),
        10,
        "`s.inner.v` is used after `s.inner` was moved on line 9",
    );
    // Assigning the moved field back restores the whole.
    ok(&with_s("fn f() { let mut s = make(); eat_in(s.inner); s.inner = In { v: 3 }; read(s); }"));
    // A part of a moved whole cannot be assigned.
    refused(
        &with_s("fn f() {\n let mut s = make();\n eat(s);\n s.x = 3;\n}"),
        10,
        "`s` was moved on line 9",
    );
    // Matching an owned local moves the parts its bindings name.
    refused(
        &with_s(
            "enum E { A(In), B }\nfn f() {\n let e = E::A(In { v: 1 });\n match e { E::A(i) => eat_in(i), E::B => {} }\n let e2 = e;\n}",
        ),
        11,
        "`e` is used after",
    );
}

#[test]
fn move_in_one_branch() {
    refused(
        &with_s("fn f(c: bool) {\n let s = make();\n if c { eat(s); }\n read(s);\n}"),
        10,
        "`s` is used after it was moved on line 9",
    );
    let moved = ok(&with_s("fn f(c: bool) { let s = make(); if c { eat(s); } }"));
    assert!(moved.contains("s"), "{moved:?}");
    // Moved on every path: no flag is needed.
    let moved = ok(&with_s("fn f(c: bool) { let s = make(); if c { eat(s); } else { eat(s); } }"));
    assert!(moved.is_empty(), "{moved:?}");
    // Never moved, and Copy locals never need one.
    let moved = ok(&with_s("fn f(c: bool) { let s = make(); let w = 1; read(s); }"));
    assert!(moved.is_empty(), "{moved:?}");
    // A match arm moves on its path only.
    refused(
        &with_s(
            "fn f(t: Trit) {\n let s = make();\n match t { Trit::Neg => eat(s), _ => {} }\n read(s);\n}",
        ),
        10,
        "moved on line 9",
    );
    // A path that returns does not reach the use.
    ok(&with_s("fn f(c: bool) { let s = make(); if c { eat(s); return; } read(s); }"));
    // A local given its value on one path needs a flag too.
    let moved = ok(&with_s("fn f(c: bool) { let s: S; if c { s = make(); } }"));
    assert!(moved.contains("s"), "{moved:?}");
}

#[test]
fn moves_in_loops() {
    // The second round would use what the first moved.
    refused(
        &with_s("fn f() {\n let s = make();\n loop {\n eat(s);\n }\n}"),
        10,
        "moved on line 10",
    );
    refused(
        &with_s("fn f(n: Word) {\n let s = make();\n for i in 0..n {\n eat(s);\n }\n}"),
        10,
        "moved on line 10",
    );
    refused(
        &with_s("fn f(c: bool) {\n let s = make();\n while c {\n eat(s);\n }\n}"),
        10,
        "moved on line 10",
    );
    // Leaving the loop right after the move is fine, as is moving a
    // value made inside it.
    ok(&with_s("fn f() { let s = make(); loop { eat(s); break; } }"));
    ok(&with_s("fn f(c: bool) { let s = make(); while c { eat(s); return; } }"));
    ok(&with_s("fn f(n: Word) { for i in 0..n { let s = make(); eat(s); } }"));
    // Assigning again before the next round is fine.
    ok(&with_s("fn f(c: bool) { let mut s = make(); while c { eat(s); s = make(); } read(s); }"));
    // `continue` carries the moved state to the next round.
    refused(
        &with_s(
            "fn f(c: bool) {\n let s = make();\n loop {\n if c { eat(s); continue; }\n break;\n }\n}",
        ),
        10,
        "moved on line 10",
    );
}

#[test]
fn move_out_of_borrow_refused() {
    refused(
        &with_s("fn f(s: S) {\n let i = s.inner;\n}"),
        8,
        "`s` is borrowed, so `s.inner` cannot be moved out of it",
    );
    refused(&with_s("fn f(s: S) -> S {\n s\n}"), 8, "`s` is borrowed");
    refused(&with_s("fn f(inout s: S) {\n eat(s);\n}"), 8, "`s` is borrowed");
    // A Copy field is copied out of a borrow.
    ok(&with_s("fn f(s: S) -> Word { let x = s.x; x }"));
    // A `sink` parameter is owned.
    ok(&with_s("fn f(sink s: S) { let i = s.inner; eat_in(i); }"));
    // Matching a borrowed place binds projections, which cannot move.
    refused(
        &with_s("fn f(s: S) {\n match s { S { inner, .. } => eat_in(inner) }\n}"),
        8,
        "`inner` is a borrow, so it cannot be moved",
    );
    // A raw pointer's target is not owned either.
    refused(
        &with_s("fn f(p: *const S) {\n let s = unsafe { *p };\n}"),
        8,
        "cannot be moved out of",
    );
}

#[test]
fn read_before_init() {
    refused(
        "fn g(x: Word) {}\nfn f() {\n let x: Word;\n g(x);\n}",
        4,
        "`x` is read before it is assigned",
    );
    refused(
        "fn g(x: Word) {}\nfn f(c: bool) {\n let x: Word;\n if c { x = 1; }\n g(x);\n}",
        5,
        "`x` is read before it is assigned on every path",
    );
    ok("fn g(x: Word) {}\nfn f(c: bool) { let x: Word; if c { x = 1; } else { x = 2; } g(x); }");
    ok("fn g(x: Word) {}\nfn f(c: bool) { let x: Word; if c { x = 1; } else { return; } g(x); }");
    // Never read, never needed.
    ok("fn f() { let x: Word; }");
    // A part cannot be assigned before the whole.
    refused(
        &with_s("fn f() {\n let mut s: S;\n s.x = 1;\n}"),
        9,
        "`s.x` is assigned before `s` is",
    );
}

#[test]
fn let_without_mut_is_assigned_once() {
    // R33: once on every path, by plain `=`.
    refused("fn f() {\n let x: Word;\n x = 1;\n x = 2;\n}", 4, "`x` is assigned twice");
    refused(
        "fn f(c: bool) {\n let x: Word;\n if c { x = 1; }\n x = 2;\n}",
        4,
        "`x` is assigned twice",
    );
    refused("fn f() {\n let x: Word;\n loop {\n x = 1;\n }\n}", 4, "`x` is assigned twice");
    ok("fn f(c: bool) -> Word { let x: Word; if c { x = 1; } else { x = 2; } x }");
    ok("fn f() { let mut x: Word; x = 1; x = 2; }");
}

// --- exclusivity -----------------------------------------------------------------

const SWAP: &str = "fn swap(inout a: Word, inout b: Word) {}\n";

#[test]
fn same_place_twice() {
    refused(
        &format!("{SWAP}fn f() {{\n let mut a = 1;\n swap(inout a, inout a);\n}}"),
        4,
        "`a` is already passed `inout` to this call",
    );
    refused(
        &format!("{SWAP}fn f() {{\n let mut a = [1, 2];\n swap(inout a[0], inout a[0]);\n}}"),
        4,
        "cannot pass `a[0]` `inout`",
    );
    ok(&format!("{SWAP}fn f() {{ let mut a = [1, 2]; swap(inout a[0], inout a[1]); }}"));
    // Constants count as constant indices; anything else may overlap.
    ok(&format!(
        "{SWAP}const I: Word = 1;\nfn f() {{ let mut a = [1, 2]; swap(inout a[0], inout a[I]); }}"
    ));
    refused(
        &format!(
            "{SWAP}fn f(i: Word) {{\n let mut a = [1, 2];\n swap(inout a[0], inout a[i]);\n}}"
        ),
        4,
        "already passed `inout`",
    );
    // Different fields do not overlap; a field and its whole do.
    let p = "struct P { x: Word, y: Word }\n";
    ok(&format!(
        "{SWAP}{p}fn f() {{ let mut s = P {{ x: 1, y: 2 }}; swap(inout s.x, inout s.y); }}"
    ));
    refused(
        &format!(
            "fn g(inout a: P, inout b: Word) {{}}\n{p}fn f() {{\n let mut s = P {{ x: 1, y: 2 }};\n g(inout s, inout s.x);\n}}"
        ),
        5,
        "already passed `inout`",
    );
}

#[test]
fn inout_and_read() {
    let p = "struct P { x: Word, y: Word }\nfn f(inout s: P, x: Word) {}\n";
    refused(
        &format!("{p}fn g() {{\n let mut s = P {{ x: 1, y: 2 }};\n f(inout s, s.x);\n}}"),
        5,
        "cannot read `s.x`",
    );
    // Read first, then borrowed: the read is over before the borrow.
    ok(&format!(
        "{p}fn h(x: Word, inout s: P) {{}}\nfn g() {{ let mut s = P {{ x: 1, y: 2 }}; h(s.x, inout s); }}"
    ));
    // A shared borrow lasts the call, so order does not save it.
    refused(
        &format!(
            "{p}fn h(t: P, inout s: P) {{}}\nfn g() {{\n let mut s = P {{ x: 1, y: 2 }};\n h(s, inout s);\n}}"
        ),
        6,
        "is borrowed by this call",
    );
    ok(&format!(
        "{SWAP}struct Q {{ x: Word, y: Word }}\nfn k(inout x: Word, y: Word) {{}}\nfn g() {{ let mut s = Q {{ x: 1, y: 2 }}; k(inout s.x, s.y); }}"
    ));
    // An `inout self` receiver may be read by the arguments (as Rust's
    // two-phase borrows), but not borrowed by them.
    let m = "struct M { x: Word, n: N }\nstruct N { v: Word }\n\
             impl M { fn set(inout self, v: Word) {} fn put(inout self, n: N) {} }\n";
    ok(&format!("{m}fn g(sink mut s: M) {{ s.set(s.x); }}"));
    refused(&format!("{m}fn g(sink mut s: M) {{\n s.put(s.n);\n}}"), 5, "`inout self`");
}

#[test]
fn slice_alive_across_inout() {
    let fns = "fn g(inout a: [Word; 4]) {}\nfn h(v: [Word]) {}\n";
    refused(
        &format!(
            "{fns}fn f() {{\n let mut a = [1, 2, 3, 4];\n let v = a[0..3];\n g(inout a);\n h(v);\n}}"
        ),
        6,
        "`v` (line 5) borrows `a[..]` and is used later",
    );
    // The slice is dead once it is last used.
    ok(&format!("{fns}fn f() {{ let mut a = [1, 2, 3, 4]; let v = a[0..3]; h(v); g(inout a); }}"));
    ok(&format!("{fns}fn f() {{ let mut a = [1, 2, 3, 4]; let v = a[0..3]; g(inout a); }}"));
    // Writing or moving the array while the slice lives is refused too.
    refused(
        &format!(
            "{fns}fn f() {{\n let mut a = [1, 2, 3, 4];\n let v = a[0..3];\n a[0] = 5;\n h(v);\n}}"
        ),
        6,
        "cannot assign to `a[0]`",
    );
    // A use in a later round of a loop keeps it alive.
    refused(
        &format!(
            "{fns}fn f(c: bool) {{\n let mut a = [1, 2, 3, 4];\n let v = a[0..3];\n while c {{\n h(v);\n g(inout a);\n }}\n}}"
        ),
        8,
        "`v` (line 5)",
    );
    // A slice of a slice reaches the array too.
    refused(
        &format!(
            "{fns}fn f() {{\n let mut a = [1, 2, 3, 4];\n let v = a[0..3];\n let w = v[0..1];\n g(inout a);\n h(w);\n}}"
        ),
        7,
        "`w` (line 6)",
    );
    // Passing the slice and the array in one call.
    refused(
        "fn k(v: [Word], inout a: [Word; 4]) {}\nfn f() {\n let mut a = [1, 2, 3, 4];\n let v = a[0..3];\n k(v, inout a);\n}",
        5,
        "is borrowed by this call",
    );
}

#[test]
fn inout_match_bindings_are_exclusive() {
    let p = "struct P { x: Word, y: Word }\n";
    ok(&format!("{p}fn f(inout s: P) {{ match s {{ P {{ x, .. }} => {{ s.y = 1; x += 1; }} }} }}"));
    refused(
        &format!(
            "{p}fn f(inout s: P) {{\n match s {{ P {{ x, .. }} => {{\n s.x = 1;\n x += 1;\n }} }}\n}}"
        ),
        4,
        "`x` (line 3) borrows `s.x` and is used later",
    );
    refused(
        &format!(
            "{p}fn f(inout s: P) {{\n match s {{ P {{ x, .. }} => {{\n let y = s.x;\n x += y;\n }} }}\n}}"
        ),
        4,
        "cannot read `s.x`",
    );
    // Once the binding is last used, the place is free again.
    ok(&format!("{p}fn f(inout s: P) {{ match s {{ P {{ x, .. }} => {{ x += 1; s.x = 2; }} }} }}"));
}

#[test]
fn slice_cannot_escape() {
    // A slice type cannot be returned or stored at all: the type check
    // refuses it before this pass runs (R18).
    // A projection made by a pattern cannot be returned or stored.
    let t = "struct In { v: Word }\nstruct S { inner: In }\nstruct W { i: In }\n";
    refused(
        &format!("{t}fn f(s: S) -> In {{\n match s {{ S {{ inner }} => inner }}\n}}"),
        5,
        "a borrow cannot outlive its block",
    );
    refused(
        &format!("{t}fn f(s: S) -> W {{\n match s {{ S {{ inner }} => W {{ i: inner }} }}\n}}"),
        5,
        "a borrow cannot outlive its block",
    );
    refused(
        &format!(
            "{t}fn f(s: S) {{\n let mut out = In {{ v: 0 }};\n match s {{ S {{ inner }} => out = inner }}\n}}"
        ),
        6,
        "a borrow cannot outlive its block",
    );
}

/// Expression depth is capped at 1000 (R30, detrytus #164), so the
/// passes may recurse on it; statements and `else if` chains are lists
/// and must not recurse. Run on the main thread's 8 MB, as the command is.
/// (500: deeper, the type check before these passes runs out of stack in
/// a debug build, #164.)
#[test]
fn deep_nesting_does_not_overflow() {
    std::thread::Builder::new()
        .stack_size(8 << 20)
        .spawn(|| {
            let sum = format!("fn f() -> Word {{ {} }}", vec!["1"; 500].join(" + "));
            ok(&sum);
            let mut chain = String::from("fn f(n: Word) -> Word { if n == 0 { 0 }");
            for i in 1..3000 {
                chain.push_str(&format!(" else if n == {i} {{ {i} }}"));
            }
            chain.push_str(" else { 1 } }");
            ok(&chain);
            let stmts = format!("fn f() {{ let mut x = 0; {} }}", "x += 1; ".repeat(20_000));
            ok(&stmts);
        })
        .unwrap()
        .join()
        .unwrap();
}
