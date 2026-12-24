//! Moves, initialisation and exclusivity (docs/tryst.md sections 5, 7
//! and 8). Each test writes a small program to a temp dir, loads and
//! checks it, then runs the move check and the exclusivity check.

use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};

use detrytus_tryst::check::{Typed, check};
use detrytus_tryst::exclusive::check_exclusive;
use detrytus_tryst::load;
use detrytus_tryst::moves::check_moves;
use detrytus_tryst::resolve::Def;

static COUNT: AtomicUsize = AtomicUsize::new(0);

/// The checked program, or the type check's refusal as printed.
fn typed(src: &str) -> Result<Typed, String> {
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
    check(p).map_err(|e| e.to_string())
}

/// Both checks' verdict: the names of the locals with a drop flag, or the
/// first error as printed (the type check's included).
fn run(src: &str) -> Result<HashSet<String>, String> {
    let t = typed(src)?;
    let info = check_moves(&t).map_err(|e| e.to_string())?;
    check_exclusive(&t).map_err(|e| e.to_string())?;
    // The prelude's own are not the test's.
    let ours = |def: &Def| match def {
        Def::Fn(i) | Def::Method(i, _) | Def::TraitMethod(i, _) => {
            t.program.meta[i.0].file.ends_with("main.tst")
        }
        _ => unreachable!("a body is a function's"),
    };
    let flagged = info.flagged().filter(|(def, _)| ours(def));
    Ok(flagged.map(|(_, l)| t.program.locals[l.0 as usize].name.clone()).collect())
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

const S: &str = "struct S { x: Word, inner: In }\nstruct In { v: Word } impl Drop for In { fn drop(inout self) {} }\n\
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

// --- review fixes (Task 7 review 1) --------------------------------------------

/// C1: `v[k]` on a slice `v = a[i..j]` names an element at the slice's
/// own level of `a`, not one level further in: a write anywhere in what
/// a live slice views is refused.
#[test]
fn indexing_a_slice_stays_at_its_level() {
    let h = "fn h(v: [Word]) {}\n";
    // w is a[1][0..3]; a[1][1] is inside it.
    refused(
        &format!(
            "{h}fn f() {{\n let mut a = [[0; 3]; 4];\n let v = a[1..3];\n let w = v[0][0..3];\n a[1][1] = 5;\n h(w);\n}}"
        ),
        6,
        "cannot assign to `a[1][1]`",
    );
    // The same through an `inout` slice parameter.
    refused(
        &format!(
            "{h}fn f(inout a: [[Word; 3]]) {{\n let v = a[0..2];\n let w = v[1][0..3];\n a[1][2] = 7;\n h(w);\n}}"
        ),
        5,
        "cannot assign to `a[1][2]`",
    );
    // A binding made by matching a slice's element: x is a[0].x.
    refused(
        "struct In { p: Word, q: Word }\nstruct S { x: In, y: In }\nfn h(i: In) {}\nfn f() {\n \
         let mut a = [S { x: In { p: 0, q: 0 }, y: In { p: 0, q: 0 } }];\n let v = a[0..1];\n \
         match v[0] {\n S { x, .. } => {\n a[0].x.q = 5;\n h(x);\n }\n }\n}",
        9,
        "cannot assign to `a[0].x.q`",
    );
    // A slice of a slice stays at its level too.
    refused(
        &format!(
            "{h}fn f() {{\n let mut a = [1, 2, 3, 4];\n let v = a[1..4];\n let w = v[0..2];\n a[3] = 5;\n h(w);\n}}"
        ),
        6,
        "cannot assign to `a[3]`",
    );
}

/// C1, the same care for a binding an or-pattern cuts short: a place
/// reached through it is taken to be all of it.
#[test]
fn a_binding_cut_short_stays_whole() {
    let src = "struct In { p: Word, q: Word }\nenum E { A(In), B(In) }\nstruct W { e: E, k: Word }\n\
               fn h(i: In) {}\nfn f(inout w: W) {\n match w {\n W { e: E::A(x) | E::B(x), .. } => {\n \
               w.k = 1;\n h(x);\n }\n }\n}";
    // x is somewhere in w.e: w.k is apart from it, w.e is not.
    ok(src);
    refused(
        &src.replace("w.k = 1;", "w.e = E::A(In { p: 0, q: 0 });"),
        8,
        "cannot assign to `w.e`",
    );
}

/// I1: nothing moves out of an element by index (section 8), an
/// expression statement included (Rust's E0508).
#[test]
fn an_element_does_not_move_in_a_statement() {
    refused(
        "struct S { v: Word }\nfn f() {\n let a = [S { v: 1 }];\n a[0];\n}",
        4,
        "cannot be moved out of an array or slice by index",
    );
}

/// M1, M2: a conflict names each place as written, and a run-time index
/// is not slice syntax.
#[test]
fn conflicts_name_places_as_written() {
    refused(
        &format!(
            "{SWAP}struct P {{ x: Word }}\nfn f(inout s: P) {{\n match s {{ P {{ x }} => swap(inout x, inout s.x) }}\n}}"
        ),
        4,
        "cannot pass `s.x` `inout`: `x` is already passed `inout` to this call",
    );
    refused(
        &format!(
            "{SWAP}fn f(i: Word) {{\n let mut a = [1, 2];\n swap(inout a[i], inout a[0]);\n}}"
        ),
        4,
        "cannot pass `a[0]` `inout`: `a[_]` is already passed `inout` to this call",
    );
}

/// M3: assigning a part of a moved part names the part that moved.
#[test]
fn assigning_into_a_moved_part_names_it() {
    refused(
        &with_s("fn f() {\n let mut s = make();\n eat_in(s.inner);\n s.inner.v = 3;\n}"),
        10,
        "`s.inner` was moved on line 9, so `s.inner.v` cannot be assigned: assign `s.inner` whole",
    );
}

/// M4: moving a borrow into a binding of its own block is refused as a
/// move, not as an escape.
#[test]
fn a_borrow_assigned_within_its_block() {
    let t = "struct In { v: Word }\nstruct S { inner: In }\n";
    refused(
        &format!(
            "{t}fn f(s: S) {{\n match s {{ S {{ inner }} => {{\n let mut y = In {{ v: 0 }};\n y = inner;\n }} }}\n}}"
        ),
        6,
        "`inner` is a borrow, so it cannot be moved",
    );
}

#[test]
fn a_generic_body_is_checked_and_listed_as_written() {
    // Moving a `T` twice is refused in the body as written.
    refused(
        "fn f[T](sink x: T) {\n let a = x;\n let b = x;\n}",
        3,
        "`x` is used after it was moved",
    );
    // Moved on one path: a flag, which an instance at a type that needs no
    // dropping leaves out (tests/drops_run.rs).
    let src = "struct S { a: Word } impl Drop for S { fn drop(inout self) {} }\nfn eat(sink s: S) {}\nfn take[T](sink t: T) {}\n";
    let moved = ok(&format!("{src}fn f(c: bool, sink s: S) {{ if c {{ eat(s); }} }}"));
    assert!(moved.contains("s"), "{moved:?}");
    let moved = ok(&format!("{src}fn g[T](c: bool, sink t: T) {{ if c {{ take(t); }} }}"));
    assert!(moved.contains("t"), "{moved:?}");
}

// --- stage 2: projections, tuples, generics, `?`, `if let`, `while let` --------

/// Ten lines: a type with views of itself (section 19), a function that
/// views its slice parameter, and helpers.
const K: &str = "struct K { data: [Word; 4], len: Word }\n\
                 impl K {\n\
                 \x20fn words(self) -> [Word] from self { self.data[0..self.len] }\n\
                 \x20fn words_mut(inout self) -> [Word] from self { self.data[0..self.len] }\n\
                 \x20fn grow(inout self) { self.len += 1; }\n\
                 }\n\
                 fn total(s: [Word]) -> Word { s[0] }\n\
                 fn make_k() -> K { K { data: [0; 4], len: 1 } }\n\
                 fn head(s: [Word]) -> [Word] from s { s[0..1] }\n\
                 fn eat_k(sink k: K) {}\n";

fn with_k(body: &str) -> String {
    format!("{K}{body}")
}

/// The program compiled as the command does: its error as printed.
fn compile_error(src: &str) -> String {
    let dir = std::env::temp_dir().join(format!(
        "detrytus-tryst-borrows-{}-{}",
        std::process::id(),
        COUNT.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("main.tst"), src).unwrap();
    let got = detrytus_tryst::compile(&dir.join("main.tst"));
    std::fs::remove_dir_all(&dir).unwrap();
    got.expect_err("accepted").to_string()
}

#[test]
fn a_projection_borrows_its_parameter_for_its_block() {
    refused(
        &with_k("fn f(inout k: K) -> Word {\n let w = k.words();\n k.grow();\n w[0]\n}"),
        13,
        "cannot pass `k` `inout`: `w` (line 12) borrows `k` and is used later",
    );
    // Once `w` is last used, `k` is free again.
    ok(&with_k("fn f(inout k: K) -> Word { let w = k.words(); let x = w[0]; k.grow(); x }"));
    // Passed straight to a call, it is borrowed for that call.
    ok(&with_k("fn f(inout k: K) -> Word { k.grow(); total(k.words()) }"));
    refused(
        &with_k("fn g(inout k: K, s: [Word]) {}\nfn f(inout k: K) {\n g(inout k, k.words());\n}"),
        13,
        "`k` is already passed `inout` to this call",
    );
    // The view stays borrowed until the call, past its own call's end.
    refused(
        &with_k("fn g(s: [Word], inout k: K) {}\nfn f(inout k: K) {\n g(k.words(), inout k);\n}"),
        13,
        "cannot pass `k` `inout`: `k` is borrowed by this call",
    );
    // A view from `inout self` is exclusive, and writes through.
    ok(&with_k("fn f(inout k: K) -> Word { let w = k.words_mut(); w[0] = 1; k.len }"));
    refused(
        &with_k("fn f(inout k: K) {\n let w = k.words_mut();\n let n = k.len;\n w[0] = n;\n}"),
        13,
        "cannot read `k.len`: `w` (line 12) borrows `k` and is used later",
    );
    // A view of a view holds the first one's place.
    refused(
        &with_k(
            "fn f(inout k: K) -> Word {\n let w = k.words();\n let h = head(w);\n k.grow();\n h[0]\n}",
        ),
        14,
        "`h` (line 13) borrows `w` and is used later",
    );
    // What is viewed cannot move.
    refused(
        &with_k("fn f(sink k: K) -> Word {\n let w = k.words();\n eat_k(k);\n w[0]\n}"),
        13,
        "cannot move `k`: `w` (line 12) borrows `k`",
    );
    // A pattern on an element of an exclusive view binds exclusively.
    let h = "struct In { v: Word }\nstruct H { a: [In; 2] }\n\
             impl H { fn all(inout self) -> [In] from self { self.a[..] } fn ro(self) -> [In] from self { self.a[..] } }\n";
    ok(&format!("{h}fn f(inout h: H) {{ let w = h.all(); match w[0] {{ In {{ v }} => v = 1 }} }}"));
    refused(
        &format!("{h}fn f(h: H) {{\n let w = h.ro();\n match w[0] {{ In {{ v }} => v = 1 }}\n}}"),
        6,
        "a pattern binds it from a place that is not `inout`",
    );
    // A view of a temporary would outlive it.
    refused(&with_k("fn f() -> Word {\n let w = make_k().words();\n w[0]\n}"), 12, "a temporary");
}

#[test]
fn from_names_a_let_or_inout_parameter_and_gives_a_slice() {
    let k = "struct K { d: [Word; 2] }\n";
    refused(
        &format!("{k}fn f(sink k: K) -> [Word] from k {{ k.d[..] }}"),
        2,
        "`from` names `k`, a `sink` parameter",
    );
    refused(
        &format!("{k}impl K {{\n fn w(sink self) -> [Word] from self {{ self.d[..] }}\n}}"),
        3,
        "`from` names `self`, a `sink` parameter",
    );
    refused(&format!("{k}fn f(k: K) -> Word from k {{ 1 }}"), 2, "is not a slice");
    refused("fn f(v: [Word]) -> [Word] { v }", 1, "`-> [T] from p`");
    // An impl's method has the trait's `from`.
    refused(
        &format!(
            "{k}trait V {{ fn w(self, o: [Word]) -> [Word] from o; }}\nimpl V for K {{\n fn w(self, o: [Word]) -> [Word] from self {{ self.d[..] }}\n}}"
        ),
        4,
        "changes the signature of `w`",
    );
    // A trait's view, through a bound.
    ok(
        "trait V { fn w(self) -> [Word] from self; }\nfn f[T: V](inout t: T) -> Word { let v = t.w(); v[0] }",
    );
}

#[test]
fn a_projection_returns_a_slice_of_its_parameter() {
    ok("fn f(a: [Word], b: [Word]) -> [Word] from a { if b.len() > 0 { a[0..1] } else { a } }");
    ok(&with_k("fn f(k: K) -> [Word] from k { let v = k.data[0..2]; v[1..2] }"));
    ok(&with_k("fn f(k: K) -> [Word] from k { head(k.words()) }"));
    refused("fn f(a: [Word], b: [Word]) -> [Word] from a {\n b\n}", 2, "a slice of `a`");
    // A `let` copies a Copy field, and so does a pattern: neither is `k`.
    refused(
        &with_k("fn f(k: K) -> [Word] from k {\n let d = k.data;\n d[0..1]\n}"),
        13,
        "a slice of `k`",
    );
    refused(
        &with_k("fn f(k: K) -> [Word] from k {\n match k { K { data, .. } => data[0..1] }\n}"),
        12,
        "a slice of `k`",
    );
    refused(
        &with_k("fn f(k: K) -> [Word] from k {\n return make_k().words();\n}"),
        12,
        "a slice of `k`",
    );
    refused("fn f(a: [Word]) -> [Tryte] from a {\n \"abc\"\n}", 2, "a slice of `a`");
}

/// Review Focus: a borrow smuggled into a value is refused as stored.
#[test]
fn a_borrow_is_never_stored() {
    refused(
        "fn f(a: [Word; 4]) {\n let t = (a[0..2], 1);\n}",
        2,
        "a borrow cannot be a tuple element",
    );
    refused(
        &with_k("fn f(k: K) {\n let t = (k.words(), 1);\n}"),
        12,
        "a borrow cannot be a tuple element",
    );
    refused(
        &with_k("fn f(k: K) {\n let o = Some(k.words());\n}"),
        12,
        "a borrow cannot be a type argument",
    );
    refused(
        "fn id[T](sink x: T) -> T { x }\nfn f(a: [Word; 4]) {\n let v = id(a[0..2]);\n}",
        3,
        "a borrow cannot be a type argument",
    );
    refused(
        &with_k("fn look[T](x: T) {}\nfn f(k: K) {\n look(k.words());\n}"),
        13,
        "a borrow cannot be a type argument",
    );
    refused(
        &with_k("fn f(k: K) {\n let a = [k.words(), k.words()];\n}"),
        12,
        "a slice cannot be an array's element",
    );
}

#[test]
fn a_tuple_element_moves_on_its_own() {
    ok(&with_s("fn f() { let t = (make(), make()); eat(t.0); read(t.1); }"));
    refused(
        &with_s("fn f() {\n let t = (make(), make());\n eat(t.0);\n read(t.0);\n}"),
        10,
        "`t.0` is used after it was moved on line 9",
    );
    refused(
        &with_s("fn f() {\n let t = (make(), make());\n eat(t.0);\n let u = t;\n}"),
        10,
        "`t` is used after `t.0` was moved on line 9",
    );
    ok(&with_s("fn f() { let mut t = (make(), make()); eat(t.0); t.0 = make(); let u = t; }"));
    // A tuple pattern moves the parts it binds.
    refused(
        &with_s("fn f() {\n let t = (make(), 1);\n let (s, n) = t;\n eat(s);\n read(t.0);\n}"),
        11,
        "`t.0` is used after it was moved on line 9",
    );
    ok(&with_s("fn f(sink t: (S, S)) { match t { (a, _) => eat(a) } read(t.1); }"));
    // A tuple literal moves its elements.
    refused(
        &with_s("fn f() {\n let s = make();\n let t = (s, 1);\n read(s);\n}"),
        10,
        "moved on line 9",
    );
    // A pattern on a borrowed tuple binds projections, which do not move.
    refused(
        &with_s("fn f(t: (S, Word)) {\n let (s, n) = t;\n eat(s);\n}"),
        9,
        "`s` is a borrow, so it cannot be moved",
    );
}

#[test]
fn a_type_parameter_moves_unless_it_is_copy() {
    refused(
        "fn f[T](sink x: T) -> (T, T) {\n (x, x)\n}",
        2,
        "`x` is used after it was moved on line 2",
    );
    ok("fn f[T: Copy](x: T) -> (T, T) { (x, x) }");
    ok("fn f[T: Copy](sink x: T) { let a = x; let b = x; }");
    refused("fn f[T](x: T) -> T {\n x\n}", 2, "`x` is borrowed, so it cannot be moved");
    ok("fn f[T: Copy](x: T) -> T { x }");
    refused(
        "struct B[T] { v: T }\nimpl[T] B[T] {\n fn two(sink self) -> (T, T) {\n (self.v, self.v)\n }\n}",
        4,
        "`self.v` is used after it was moved",
    );
}

#[test]
fn a_generic_program_gets_its_move_and_borrow_errors_before_lowering() {
    let e = compile_error("fn dup[T](sink x: T) -> (T, T) {\n (x, x)\n}\nfn main() -> Word { 0 }");
    assert!(e.contains("main.tst:2: `x` is used after it was moved"), "{e}");
    let e = compile_error(
        "fn sw[T](inout a: T, inout b: T) {}\nfn f[T](inout x: T) {\n sw(inout x, inout x);\n}\nfn main() -> Word { 0 }",
    );
    assert!(e.contains("main.tst:3: cannot pass `x` `inout`"), "{e}");
    // A generic program with neither compiles, and its unused generic
    // emits nothing.
    let dir = std::env::temp_dir().join(format!(
        "detrytus-tryst-borrows-{}-{}",
        std::process::id(),
        COUNT.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("main.tst"), "fn id[T](sink x: T) -> T { x }\nfn main() -> Word { 0 }")
        .unwrap();
    let got = detrytus_tryst::compile(&dir.join("main.tst"));
    std::fs::remove_dir_all(&dir).unwrap();
    let asm = got.expect("compiles").assembly;
    assert!(!asm.contains("id$"), "{asm}");
}

#[test]
fn try_moves_its_operand() {
    refused(
        &with_s(
            "fn f(sink r: Option[S]) -> Option[Word] {\n let s = r?;\n eat(s);\n let t = r?;\n Some(1)\n}",
        ),
        10,
        "`r` is used after it was moved on line 8",
    );
    ok(&with_s("fn f(o: Option[Word], sink s: S) -> Option[Word] { let x = o?; eat(s); Some(x) }"));
    // A `None` leaves at the `?`, where `s` may be moved: a drop flag;
    // past it `s` is given again and surely moved, which needs none.
    let moved = ok(&with_s(
        "fn f(c: bool, o: Option[Word], sink mut s: S) -> Option[Word] { if c { eat(s); } let x = o?; s = make(); eat(s); Some(x) }",
    ));
    assert!(moved.contains("s"), "{moved:?}");
    refused(
        &with_s("fn f(r: Option[S]) -> Option[Word] {\n let s = r?;\n Some(1)\n}"),
        8,
        "`r` is borrowed, so it cannot be moved",
    );
}

#[test]
fn if_let_branches_and_while_let_loops() {
    refused(
        &with_s(
            "fn f(o: Option[Word], sink s: S) {\n if let Some(x) = o { eat(s); }\n read(s);\n}",
        ),
        9,
        "`s` is used after it was moved on line 8",
    );
    let moved = ok(&with_s("fn f(o: Option[Word], sink s: S) { if let Some(x) = o { eat(s); } }"));
    assert!(moved.contains("s"), "{moved:?}");
    let moved = ok(&with_s(
        "fn f(o: Option[Word], sink s: S) { if let Some(x) = o { eat(s); } else { eat(s); } }",
    ));
    assert!(moved.is_empty(), "{moved:?}");
    // The binding moves the part it names out of an owned scrutinee.
    refused(
        &with_s("fn f(sink o: Option[S]) {\n if let Some(x) = o { eat(x); }\n let p = o;\n}"),
        9,
        "`o` is used after it was moved on line 8",
    );
    // From an `inout` place the binding is exclusive.
    refused(
        &with_s(
            "fn peek(o: Option[S]) {}\nfn f(inout o: Option[S]) {\n if let Some(x) = o {\n peek(o);\n x.x = 1;\n }\n}",
        ),
        10,
        "cannot read `o`: `x` (line 9) borrows `o`",
    );
    // `while let` runs its block again: a move in it meets the last round's.
    let next =
        "fn next(inout n: Word) -> Option[Word] { n -= 1; if n > 0 { Some(n) } else { None } }\n";
    refused(
        &with_s(&format!(
            "{next}fn f(sink s: S) {{\n let mut n = 3;\n while let Some(i) = next(inout n) {{\n eat(s);\n }}\n}}"
        )),
        11,
        "`s` is used after it was moved on line 11",
    );
    let moved = ok(&with_s(&format!(
        "{next}fn f(sink s: S) {{ let mut n = 3; while let Some(i) = next(inout n) {{ eat(s); break; }} }}"
    )));
    assert!(moved.contains("s"), "{moved:?}");
    refused(
        &with_s("fn f(sink o: Option[S]) {\n while let Some(x) = o {\n eat(x);\n }\n}"),
        8,
        "`o` is used after it was moved on line 8",
    );
}

#[test]
fn trait_default_bodies_are_checked() {
    refused(
        "trait Tr {\n fn twice(sink self) {\n let a = self;\n let b = self;\n }\n}",
        4,
        "`self` is used after it was moved on line 3",
    );
    refused(
        "fn sw[T](inout a: T, inout b: T) {}\ntrait Tr {\n fn g(inout self) {\n sw(inout self, inout self);\n }\n}",
        4,
        "cannot pass `self` `inout`",
    );
    // Listed as written: an instance leaves out what needs no dropping.
    let moved = ok("trait Tr {\n fn g(sink self, c: bool) { if c { let a = self; } }\n}");
    assert!(moved.contains("self"), "{moved:?}");
}

#[test]
fn a_trait_method_called_by_path_takes_its_receivers_mode() {
    let tr = "trait Tr { fn gone(sink self); fn poke(inout self, w: Word); }\n\
              impl Tr for S { fn gone(sink self) {} fn poke(inout self, w: Word) {} }\n";
    refused(
        &with_s(&format!("{tr}fn f(sink s: S) {{\n Tr::gone(s);\n read(s);\n}}")),
        11,
        "`s` is used after it was moved on line 10",
    );
    refused(
        &with_s(&format!("{tr}fn f(inout s: S) {{\n Tr::poke(inout s, s.x);\n}}")),
        10,
        "`s` is already passed `inout` to this call",
    );
}

#[test]
fn a_method_on_a_primitive_reads_its_arguments() {
    refused(
        "fn f() -> Word {\n let y: Word;\n let w = 3;\n w.max(y)\n}",
        4,
        "`y` is read before it is assigned",
    );
}

/// A comparison reads its operands (sections 8 and 15): it is none of
/// the moves section 8 lists, so a non-`Copy` `Eq` or `Ord` value, or a
/// `T: Eq` or `T: Ord`, is still usable after it, borrowed or owned.
#[test]
fn a_comparison_reads_its_operands() {
    let p = "#[derive(Eq, Ord)]\nstruct P { a: Word }\n";
    ok(&format!("{p}fn f(p: P, q: P) -> bool {{ p == q }}"));
    ok(&format!("{p}fn f(p: P, q: P) -> Trit {{ p <=> q }}"));
    ok(&format!("{p}fn f(sink p: P, sink q: P) -> bool {{ let b = p == q; p < q }}"));
    ok("fn f[T: Eq](a: T, b: T) -> bool { a == b }");
    ok("fn f[T: Ord](sink a: T, sink b: T) -> bool { let x = a < b; a >= b }");
}

/// A comparison's read still meets an `inout` borrow of the same place.
#[test]
fn a_comparison_reads_under_an_inout_borrow() {
    let p = "#[derive(Eq)]\nstruct P { a: Word }\nfn g(inout p: P, b: bool) {}\n";
    refused(
        &format!("{p}fn f(inout p: P, q: P) {{\n g(inout p, p == q);\n}}"),
        5,
        "cannot read `p`: `p` is already passed `inout` to this call",
    );
}

// --- a place stays borrowed until it is used -----------------------------------

/// `P` is `Copy` and passed by its address; `change` writes the array.
const KEPT: &str = "#[derive(Copy, Clone, Eq)]\nstruct P { v: Word, w: Word }\n\
                    struct W { v: [P], n: Word }\nstruct Q { p: P, n: Word }\n\
                    struct G { v: [[P; 2]; 2] }\n\
                    impl P { fn see(self, n: Word) -> Word { self.v + n } }\n\
                    fn see(p: P, n: Word) -> Word { p.v + n }\n\
                    fn change(inout a: [P; 2]) -> Word { a[0].v = 9; 1 }\n\
                    fn grow(inout g: G) -> Word { 0 }\n\
                    fn other(inout a: [P; 2]) -> P { a[0] }\n";

/// `body`, in a function with `a`, `g` and `i`, is refused on its line,
/// naming the place kept and the change.
fn kept(body: &str, change: &str, place: &str) {
    let src = format!("{KEPT}fn f(inout a: [P; 2], inout g: G, i: Word) {{\n {body}\n}}");
    let msg = format!("cannot pass `{change}` `inout`: `{place}` is borrowed by this");
    refused(&src, 12, &msg);
}

#[test]
fn an_argument_is_kept_while_later_ones_run() {
    kept("see(a[i], change(inout a));", "a", "a[_]");
    kept("see(a[0], change(inout a));", "a", "a[0]");
}

#[test]
fn a_receiver_is_kept_while_its_arguments_run() {
    kept("a[0].see(change(inout a));", "a", "a[0]");
}

#[test]
fn a_closures_argument_is_kept_too() {
    kept("let c = fn(p: P, n: Word) p.v + n; c(a[0], change(inout a));", "a", "a[0]");
}

#[test]
fn an_operand_of_a_comparison_is_kept() {
    kept("let b = a[0] == other(inout a);", "a", "a[0]");
}

#[test]
fn a_view_in_a_literal_is_kept() {
    kept("let w = W { v: a[..], n: change(inout a) };", "a", "a[..]");
    kept("W { v: a[..], n: change(inout a) };", "a", "a[..]");
}

/// A borrow-holding value put in a literal, or passed `sink`, keeps what
/// it holds borrowed though its own local is done.
#[test]
fn a_moved_holder_keeps_its_borrows() {
    let x = "struct X { w: W, n: Word }\nfn eat(sink w: W, n: Word) {}\n";
    for body in [
        "let x = X { w: w, n: change(inout a) };",
        "let t = (w, change(inout a));",
        "eat(w, change(inout a));",
    ] {
        refused(
            &format!(
                "{KEPT}{x}fn f(inout a: [P; 2]) {{\n let w = W {{ v: a[..], n: 1 }};\n {body}\n}}"
            ),
            15,
            "cannot pass `a` `inout`: `a[..]` is borrowed by this",
        );
    }
}

/// A view that comes out of an `if` is a view all the same.
#[test]
fn a_view_from_a_branch_is_kept_by_the_call() {
    let h = "fn h(v: [P], n: Word) {}\n";
    refused(
        &format!(
            "{KEPT}{h}fn f(inout a: [P; 2], b: bool) {{\n h(if b {{ a[..1] }} else {{ a[1..] }}, change(inout a));\n}}"
        ),
        13,
        "cannot pass `a` `inout`: `a[..]` is borrowed by this call",
    );
}

#[test]
fn a_path_is_kept_while_its_index_runs() {
    kept("let p = g.v[0][grow(inout g)];", "g", "g.v[0]");
    kept("see(g.v[0][grow(inout g)], 1);", "g", "g.v[0]");
    kept("let v = g.v[0][..grow(inout g)];", "g", "g.v[0]");
    kept("let v = g.v[0][grow(inout g)..];", "g", "g.v[0]");
    kept("g.v[0][grow(inout g)] = P { v: 1, w: 0 };", "g", "g.v[0]");
}

/// The same of a `Vec`'s elements: here the change can also move them.
#[test]
fn every_kept_place_is_refused_on_a_vec_too() {
    let v = "#[derive(Copy, Clone, Eq)]\nstruct P { v: Word, w: Word }\n\
             struct W { v: [P], n: Word }\nstruct G { v: Vec[Vec[P]] }\n\
             impl P { fn see(self, n: Word) -> Word { self.v + n } }\n\
             fn see(p: P, n: Word) -> Word { p.v + n }\n\
             fn change(inout a: Vec[P]) -> Word { a.push(P { v: 1, w: 0 }); 1 }\n\
             fn grow(inout g: G) -> Word { 0 }\n\
             fn other(inout a: Vec[P]) -> P { a[0] }\n";
    for (body, change, place) in [
        ("see(a[i], change(inout a));", "a", "a[_]"),
        ("see(a[0], change(inout a));", "a", "a[0]"),
        ("a[0].see(change(inout a));", "a", "a[0]"),
        ("a[0].see(a.len() + a.pop().unwrap().v);", "a", "a[0]"),
        ("let b = a[0] == other(inout a);", "a", "a[0]"),
        ("let w = W { v: a[..], n: change(inout a) };", "a", "a[..]"),
        ("see(g.v[0][grow(inout g)], 1);", "g", "g.v[0]"),
        ("let v = g.v[0][..grow(inout g)];", "g", "g.v[0]"),
        ("g.v[0][grow(inout g)] = P { v: 1, w: 0 };", "g", "g.v[0]"),
    ] {
        let src = format!("{v}fn f(inout a: Vec[P], inout g: G, i: Word) {{\n {body}\n}}");
        let msg = format!("cannot pass `{change}` `inout`: `{place}` is borrowed by this");
        refused(&src, 11, &msg);
    }
}

/// And of what a `Box` holds: here the change can free it.
#[test]
fn and_on_a_box() {
    let b = "#[derive(Copy, Clone, Eq)]\nstruct P { v: Word, w: Word }\n\
             struct W { v: [Word], n: Word }\n\
             impl P { fn see(self, n: Word) -> Word { self.v + n } }\n\
             fn see(p: P, n: Word) -> Word { p.v + n }\n\
             fn change(inout b: Box[P]) -> Word { b = Box::new(P { v: 1, w: 0 }); 1 }\n\
             fn other(inout b: Box[P]) -> P { *b }\n\
             fn grow(inout r: Box[[Word; 2]]) -> Word { r = Box::new([1, 2]); 1 }\n";
    for (body, change, place) in [
        ("see(*b, change(inout b));", "b", "*b"),
        ("(*b).see(change(inout b));", "b", "*b"),
        ("let c = *b == other(inout b);", "b", "*b"),
        ("let w = W { v: (*r)[..], n: grow(inout r) };", "r", "(*r)[..]"),
        ("let x = (*r)[grow(inout r)];", "r", "*r"),
    ] {
        let src = format!("{b}fn f(inout b: Box[P], inout r: Box[[Word; 2]]) {{\n {body}\n}}");
        let msg = format!("cannot pass `{change}` `inout`: `{place}` is borrowed by this");
        refused(&src, 10, &msg);
    }
}

/// In generic code a `Copy` parameter may be an aggregate at an instance.
#[test]
fn a_generic_operand_is_kept() {
    refused(
        "fn see[T](t: T, n: Word) {}\nfn put[T: Copy](inout t: T, u: T) -> Word { t = u; 1 }\n\
         fn f[T: Copy](inout t: T, u: T) {\n see(t, put(inout t, u));\n}",
        4,
        "cannot pass `t` `inout`: `t` is borrowed by this call",
    );
}

/// The code of an `FnOnce` value runs from the value's own place, so it
/// is there until the call.
#[test]
fn a_value_called_once_is_kept_until_the_call() {
    let g = "fn g[F: FnOnce(Word) -> Word](sink mut f: F, sink h: F) -> Word {\n";
    refused(
        &format!("{g} f({{ f = h; 1 }})\n}}"),
        2,
        "cannot assign to `f`: `f` is borrowed by this call",
    );
    ok(&format!("{g} f(1) + h(2)\n}}"));
    refused(&format!("{g} f(1);\n f(2)\n}}"), 3, "a call uses it up");
}

#[test]
fn a_scalar_operand_is_read_at_once() {
    ok("fn see(x: Word, n: Word) {}\nfn change(inout a: [Word; 2]) -> Word { a[0] = 9; 1 }\n\
        fn f(inout a: [Word; 2]) { see(a[0], change(inout a)); let b = a[0] == change(inout a); }");
}

#[test]
fn a_struct_copied_into_a_literal_is_not_kept() {
    ok(&format!(
        "{KEPT}fn f(inout a: [P; 2]) {{ let q = Q {{ p: a[0], n: change(inout a) }}; \
         let t = (a[0], change(inout a)); }}"
    ));
}

/// The value of an assignment is worked out before its place.
#[test]
fn an_assigned_value_may_change_the_place() {
    ok("fn change(inout a: [Word; 2]) -> Word { a[0] = 9; 1 }\n\
        fn f(inout a: [Word; 2], i: Word) { a[i] = change(inout a); a[i] += change(inout a); }");
}

/// An index that only reads leaves the path alone.
#[test]
fn an_index_may_read_the_path() {
    ok("fn at(a: [Word; 2]) -> Word { a[0] }\n\
        fn f(inout a: [Word; 2]) { let x = a[a[a[0]]]; a[at(a)] = a[at(a)]; }");
}

const HOLDER: &str = "struct W { rows: [Word], own: [Word; 2], n: Word }\n\
                      struct M { rows: [Word] }\nfn eat(sink w: W) -> Word { 1 }\n";

/// A borrow of a borrow-holding parameter is not one of what it holds,
/// which is the caller's.
#[test]
fn a_borrow_of_a_holding_parameter_is_kept() {
    for made in ["let c = fn() w.n;", "let c = M { rows: w.own[..] };"] {
        let used = if made.contains("fn()") { "c()" } else { "c.rows[0]" };
        refused(
            &format!("{HOLDER}fn f(sink w: W) -> Word {{\n {made}\n eat(w);\n {used}\n}}"),
            6,
            "cannot move `w`: `c` (line 5) borrows `w",
        );
    }
    ok(&format!(
        "{HOLDER}fn f(sink w: W) -> Word {{ let c = M {{ rows: w.rows[1..] }}; eat(w); c.rows[0] }}"
    ));
    ok("struct A { v: [Word; 2] }\nstruct W { rows: [A] }\nstruct M { rows: [Word] }\n\
        fn eat(sink w: W) {}\n\
        fn f(sink w: W) -> Word { let c = M { rows: w.rows[0].v[..] }; eat(w); c.rows[0] }");
}

#[test]
fn a_holding_parameter_moves_into_an_argument() {
    ok(&format!(
        "{HOLDER}struct X {{ w: W, k: Word }}\nfn eatx(sink x: X, k: Word) {{}}\n\
         fn f(sink w: W) {{ eatx(X {{ w: w, k: 1 }}, 2); }}"
    ));
}

#[test]
fn a_returned_holder_borrows_its_argument_once() {
    ok("struct M { rows: [Word] }\nstruct A { v: [Word; 3] }\n\
        impl A { fn all(inout self) -> M from self { M { rows: self.v[..] } } }\n\
        fn see(m: M, n: Word) {}\nfn f(inout a: A) { see(a.all(), 1); }");
}
