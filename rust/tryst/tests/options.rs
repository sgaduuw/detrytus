//! `Option` and `Result` from the prelude, `?`, `if let` and `while let`
//! (docs/tryst.md sections 17 and 18): each program loaded and checked,
//! and its matches checked for coverage, then compiled and run on the
//! machine.

mod common;

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use detrytus_tryst::check::{Typed, check};
use detrytus_tryst::exhaust::check_matches;
use detrytus_tryst::load;
use detrytus_tryst::resolve::ItemId;
use detrytus_tryst::syntax::*;
use detrytus_tryst::types::Ty;

static COUNT: AtomicUsize = AtomicUsize::new(0);

fn project(src: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "detrytus-tryst-options-{}-{}",
        std::process::id(),
        COUNT.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("main.tst"), src).unwrap();
    dir.join("main.tst")
}

/// The program checked, then its matches.
fn run(src: &str) -> Result<(Typed, Vec<String>), String> {
    let root = project(src);
    let loaded = load(&root);
    std::fs::remove_dir_all(root.parent().unwrap()).unwrap();
    let p = loaded.unwrap_or_else(|e| panic!("not resolved: {e}"));
    let t = check(p).map_err(|e| e.to_string())?;
    let warnings = check_matches(&t).map_err(|e| e.to_string())?;
    Ok((t, warnings))
}

/// Accepted with no warnings.
fn checked(src: &str) -> Typed {
    let (t, w) = run(src).unwrap_or_else(|e| panic!("refused: {e}\n{src}"));
    assert!(w.is_empty(), "unexpected warnings: {w:?}\n{src}");
    t
}

fn refused(src: &str, msg: &str) -> String {
    match run(src) {
        Ok(_) => panic!("accepted, but should be refused with {msg:?}:\n{src}"),
        Err(e) => {
            assert!(e.contains(msg), "error {e:?} does not say {msg:?}");
            e
        }
    }
}

fn item(t: &Typed, path: &str) -> ItemId {
    ItemId(
        t.program
            .items
            .iter()
            .position(|(q, _)| q.join(".") == path)
            .unwrap_or_else(|| panic!("no item {path}")),
    )
}

fn func<'a>(t: &'a Typed, path: &str) -> &'a FnDef {
    match &t.program.items[item(t, path).0].1 {
        Item::Fn(f) => f,
        other => panic!("{path} is not a fn: {other:?}"),
    }
}

/// The type the `n`th statement of `f`, a `let`, gives its local.
fn let_ty(t: &Typed, f: &str, n: usize) -> Ty {
    match &func(t, f).body.stmts[n] {
        Stmt::Let { id, .. } => t.locals[t.program.bindings[id].0 as usize].ty.clone(),
        other => panic!("not a let: {other:?}"),
    }
}

/// The type of the program's local named `name` (the only one so named).
fn local_ty(t: &Typed, name: &str) -> Ty {
    // The library is loaded last, so its locals come after the program's.
    let own = t.program.locals.len() - checked("").program.locals.len();
    let locals = &t.program.locals[..own];
    let mut found = locals.iter().enumerate().filter(|(_, l)| l.name == name);
    let (i, _) = found.next().unwrap_or_else(|| panic!("no local {name}"));
    assert!(found.next().is_none(), "two locals named {name}");
    t.locals[i].ty.clone()
}

fn option(t: &Typed, of: Ty) -> Ty {
    Ty::Adt(item(t, "prelude.Option"), vec![of])
}

fn result(t: &Typed, ok: Ty, err: Ty) -> Ty {
    Ty::Adt(item(t, "prelude.Result"), vec![ok, err])
}

const ERRORS: &str = "#[derive(Copy, Clone)]\nenum A { X }\n#[derive(Copy, Clone)]\nenum B { Y }\n";

// --- `?` -----------------------------------------------------------------------

#[test]
fn try_on_a_result_gives_its_ok_value_and_needs_the_same_error_type() {
    let t = checked(&format!(
        "{ERRORS}fn get(w: Word) -> Result[Word, A] {{ if w < 0 {{ Err(A::X) }} else {{ Ok(w) }} }}
fn twice(w: Word) -> Result[Word, A] {{ let v = get(w)?; Ok(v * 2) }}"
    ));
    assert_eq!(let_ty(&t, "twice", 0), Ty::Word);
    let e = refused(
        &format!(
            "{ERRORS}fn get(w: Word) -> Result[Word, A] {{ Ok(w) }}
fn twice(w: Word) -> Result[Word, B] {{ let v = get(w)?; Ok(v * 2) }}"
        ),
        "`?` needs the same error type",
    );
    // Both types are named.
    assert!(e.contains("`Result[Word, A]`") && e.contains("`Result[Word, B]`"), "{e}");
}

#[test]
fn try_on_an_option_needs_a_function_that_returns_an_option() {
    let t = checked(
        "fn first(a: [Word]) -> Option[Word] { if a.len() > 0 { Some(a[0]) } else { None } }
fn twice(a: [Word]) -> Option[Tryte] { let v = first(a)?; Some(v as Tryte) }",
    );
    assert_eq!(let_ty(&t, "twice", 0), Ty::Word);
    // A function that returns a Word has nothing to return early.
    let e = refused(
        "fn f(o: Option[Word]) -> Word { o? }",
        "`?` on an `Option[Word]` needs a function that returns an `Option`",
    );
    assert!(e.contains("this one returns `Word`"), "{e}");
    refused(
        "fn f(r: Result[Word, bool]) -> Word { r? }",
        "`?` on a `Result[Word, bool]` needs a function that returns a `Result`",
    );
    // Mixing the two is an error naming both.
    let e = refused(
        "fn f(o: Option[Word]) -> Result[Word, bool] { Ok(o?) }",
        "`?` on an `Option[Word]` needs a function that returns an `Option`",
    );
    assert!(e.contains("this one returns `Result[Word, bool]`"), "{e}");
    refused(
        "fn f(r: Result[Word, bool]) -> Option[Word] { Some(r?) }",
        "needs a function that returns a `Result`",
    );
    // Only an Option or a Result can be asked.
    refused("fn f(w: Word) -> Option[Word] { Some(w?) }", "`?` takes an `Option` or a `Result`");
    // A test has no result to return through.
    refused(
        "#[test]\nfn t() { let o: Option[Word] = None; let v = o?; }",
        "`?` cannot be used in a test",
    );
}

#[test]
fn try_moves_its_operand_so_not_out_of_an_element() {
    // `?` takes its operand's value, as a `let` does (R33).
    refused(
        "struct S { a: Word }
fn f(a: [Option[S]; 2]) -> Option[Word] { let s = a[0]?; Some(1) }",
        "cannot be moved out of an array or slice by index",
    );
    checked("fn f(a: [Option[Word]; 2]) -> Option[Word] { let w = a[0]?; Some(w) }");
}

#[test]
fn try_takes_its_value_type_from_the_operand() {
    // A generic call's result: `?` gives its `T`, and a `?` whose value is
    // unused types too.
    let t = checked(
        "fn wrap[T](x: T) -> Option[T] { Some(x) }
fn f(t: Tryte) -> Option[Word] { let a = wrap(t)?; wrap(t)?; Some(a as Word) }",
    );
    assert_eq!(let_ty(&t, "f", 0), Ty::Tryte);
}

// --- `if let` and `while let` -----------------------------------------------------

#[test]
fn if_let_binds_the_pattern_names_in_its_block() {
    let t = checked(
        "fn f(o: Option[Word]) -> Word { if let Some(inner_word) = o { inner_word + 1 } else { 0 } }
fn g(o: Option[Tryte]) { if let Some(y) = o { let z = y; } }",
    );
    assert_eq!(local_ty(&t, "inner_word"), Ty::Word);
    assert_eq!(local_ty(&t, "y"), Ty::Tryte);
    let f = func(&t, "f");
    assert_eq!(t.types[&f.body.tail.as_ref().unwrap().id], Ty::Word);
    // The two blocks have one type; with no `else` the block gives `()`.
    refused(
        "fn f(o: Option[Word]) -> Word { if let Some(x) = o { x } else { true } }",
        "expected `Word`, found `bool`",
    );
    refused("fn f(o: Option[Word]) -> Word { if let Some(x) = o { x } }", "expected `()`");
    // The pattern is checked against the scrutinee's type.
    refused(
        "fn f(o: Option[Word]) -> Word { if let Ok(x) = o { x } else { 0 } }",
        "cannot match a value of type `Option[Word]`",
    );
}

#[test]
fn if_let_chains_with_else_if_and_else_if_let() {
    let t = checked(
        "fn f(a: Option[Word], b: Option[Word], c: bool) -> Word {
    if let Some(x) = a { x } else if c { 1 } else if let Some(y) = b { y } else { 0 }
}",
    );
    assert_eq!(local_ty(&t, "y"), Ty::Word);
}

#[test]
fn while_let_over_a_counter() {
    let t = checked(
        "fn next(inout n: Word) -> Option[Word] {
    if n == 5 { return None; }
    n += 1;
    Some(n)
}
fn total() -> Word {
    let mut n = 0;
    let mut sum = 0;
    while let Some(k) = next(inout n) { sum += k; }
    sum
}",
    );
    assert_eq!(local_ty(&t, "k"), Ty::Word);
    // The block of a `while let` gives `()`.
    refused("fn f(o: Option[Word]) { while let Some(k) = o { k } }", "expected `()`, found `Word`");
    // As for `while`, which loop a `break` in the scrutinee leaves is not
    // plain.
    refused(
        "fn f(o: Option[Word]) { loop { while let Some(k) = (if true { break } else { o }) {} } }",
        "`break` in the condition",
    );
}

#[test]
fn an_if_let_that_always_matches_is_a_warning() {
    let (_, w) = run("fn f(t: (Word, Word)) -> Word { if let (a, b) = t { a + b } else { 0 } }")
        .unwrap_or_else(|e| panic!("refused: {e}"));
    assert!(w.iter().any(|x| x.contains("this `if let` pattern always matches")), "{w:?}");
    let (_, w) = run("fn f(o: Option[Word]) { while let x = o { return; } }")
        .unwrap_or_else(|e| panic!("refused: {e}"));
    assert!(w.iter().any(|x| x.contains("this `while let` pattern always matches")), "{w:?}");
}

// --- the prelude's methods -------------------------------------------------------

#[test]
fn the_prelude_gives_option_and_result_their_methods() {
    let t = checked(&format!(
        "{ERRORS}fn f(o: Option[Word], r: Result[Tryte, A]) {{
    let a = o.is_some();
    let b = o.is_none();
    let c = o.unwrap();
    let d = o.expect(\"none\");
    let e = o.unwrap_or(5);
    let g = o.ok_or(A::X);
    let h = r.is_ok();
    let i = r.is_err();
    let j = r.unwrap();
    let k = r.expect(\"err\");
    let l = r.unwrap_or(-1);
}}"
    ));
    let a = item(&t, "A");
    let want = [
        Ty::Bool,
        Ty::Bool,
        Ty::Word,
        Ty::Word,
        Ty::Word,
        result(&t, Ty::Word, Ty::Adt(a, vec![])),
        Ty::Bool,
        Ty::Bool,
        Ty::Tryte,
        Ty::Tryte,
        Ty::Tryte,
    ];
    for (n, w) in want.iter().enumerate() {
        assert_eq!(&let_ty(&t, "f", n), w, "statement {n}");
    }
    // The helpers that take a closure (section 25) are there.
    checked("fn f(o: Option[Word]) -> Option[Word] { o.map(fn(v) v + 1) }");
    checked(
        "fn f(r: Result[Word, bool]) -> Result[Word, Word] { r.map_err(fn(b) if b { 1 } else { 0 }) }",
    );
    // `unwrap_or`'s default is the payload's type.
    refused("fn f(o: Option[Word]) -> Word { o.unwrap_or(true) }", "expected `Word`, found `bool`");
    let _ = option(&t, Ty::Word);
}

#[test]
fn a_stage_1_program_compiles_and_runs_with_the_whole_prelude_present() {
    // The prelude's generic bodies are checked, and nothing of them is
    // lowered: a program that calls none of them makes no instance.
    let src = "fn main() -> Word { let a = [3, 4]; a[0] * 10 + a[1] }";
    assert_eq!(common::exit(src), 34);
    let asm = common::compiled(src).assembly;
    assert!(!asm.contains("unwrap"), "a prelude method was lowered:\n{asm}");
}

// --- on the machine -----------------------------------------------------------

#[test]
fn try_propagates_through_three_calls() {
    let src = "
        fn check(x: Word) -> Result[Word, Word] { if x < 0 { Err(x) } else { Ok(x * 2) } }
        fn one(x: Word) -> Result[Word, Word] { let v = check(x)?; Ok(v + 1) }
        fn two(x: Word) -> Result[Word, Word] { let v = one(x)?; Ok(v + 10) }
        fn three(x: Word) -> Result[Word, Word] { Ok(two(x)? + 100) }
        fn code(r: Result[Word, Word]) -> Word { match r { Ok(v) => v, Err(e) => e * 1000 } }
        fn main() -> Word { code(three(5)) * 1000000 + code(three(-3)) }";
    assert_eq!(common::exit(src), 121 * 1_000_000 - 3000);
}

#[test]
fn try_carries_the_error_into_a_result_of_another_layout() {
    // `Result[Tryte, Tryte]` keeps its tag in a tryte, `Result[[Word; 3],
    // Tryte]` in a word: the error moves between the two.
    let src = "
        fn small(x: Word) -> Result[Tryte, Tryte] { if x < 0 { Err(x as Tryte) } else { Ok(x as Tryte) } }
        fn big(x: Word) -> Result[[Word; 3], Tryte] {
            let t = small(x)? as Word;
            Ok([t, t * 2, t * 3])
        }
        fn first(x: Word) -> Option[Word] {
            let a = small(x).unwrap_or(0) as Word;
            if a == 0 { return None; }
            Some(a)
        }
        fn opt(x: Word) -> Option[Word] { let v = first(x)?; Some(v + 1) }
        fn main() -> Word {
            let a = match big(4) { Ok(v) => v[2], Err(e) => e as Word };
            let b = match big(-7) { Ok(v) => v[0], Err(e) => e as Word };
            let c = opt(5).unwrap_or(-1) + opt(0).unwrap_or(-1) * 100;
            a + b * 100 + c * 10000
        }";
    assert_eq!(common::exit(src), 12 - 700 + (6 - 100) * 10000);
}

#[test]
fn the_prelude_methods_run() {
    let src = "
        fn main() -> Word {
            let s: Option[Word] = Some(4);
            let n: Option[Word] = None;
            let ok: Result[Word, bool] = Ok(3);
            let err: Result[Word, bool] = Err(true);
            let mut r = 0;
            if s.is_some() && n.is_none() { r += 1; }
            if ok.is_ok() && err.is_err() { r += 10; }
            r += s.unwrap() * 100 + n.unwrap_or(5) * 1000 + ok.unwrap() * 10000;
            r += err.unwrap_or(6) * 100000 + s.expect(\"set\") * 1000000;
            match n.ok_or(7) { Ok(_) => r, Err(e) => r + e * 10000000 }
        }";
    assert_eq!(common::exit(src), 11 + 400 + 5000 + 30000 + 600000 + 4_000_000 + 70_000_000);
    let unwrap_none = "fn main() -> Word { let n: Option[Word] = None; n.unwrap() }";
    assert_eq!(common::run(unwrap_none), (1, "panicked: unwrap on None\n".to_string()));
    let unwrap_err = "fn main() -> Word { let e: Result[Word, Word] = Err(1); e.unwrap() }";
    assert_eq!(common::run(unwrap_err), (1, "panicked: unwrap on Err\n".to_string()));
    let expect = "fn main() -> Word { let n: Option[Word] = None; n.expect(\"no value\") }";
    assert_eq!(common::run(expect), (1, "panicked: no value\n".to_string()));
}

#[test]
fn if_let_and_while_let_run() {
    let src = "
        struct Queue { items: [Word; 8], len: Word }
        impl Queue {
            fn pop(inout self) -> Option[Word] {
                if self.len == 0 { return None; }
                self.len -= 1;
                Some(self.items[self.len])
            }
        }
        fn first_even(a: [Word]) -> Option[Word] {
            for i in 0..a.len() { if a[i] % 2 == 0 { return Some(a[i]); } }
            None
        }
        fn describe(a: [Word]) -> Word {
            if let Some(v) = first_even(a) { v } else if let Some(w) = first_even(a[1..2]) { w } else { -1 }
        }
        fn bump(inout o: Option[Word]) { if let Some(v) = o { v += 1; } }
        fn main() -> Word {
            let mut q = Queue { items: [1, 2, 3, 4, 5, 6, 7, 8], len: 5 };
            let mut total = 0;
            while let Some(x) = q.pop() { total += x; }
            let mut o = Some(41);
            bump(inout o);
            let three = if let 3 = total - 12 { 1 } else { 0 };
            let a = [1, 3, 6];
            let b = [1, 3];
            total + describe(a[..]) * 100 + describe(b[..]) * 1000 + o.unwrap() * 100000 + three * 10000000
        }";
    assert_eq!(common::exit(src), 15 + 600 - 1000 + 42 * 100000 + 10_000_000);
}

#[test]
fn if_let_gives_an_aggregate() {
    let src = "
        fn pick(o: Option[Word]) -> (Word, Word) {
            if let Some(x) = o { (x, 1) } else { (0, 2) }
        }
        fn main() -> Word {
            let p = if let Some(x) = Some(7) { (x, 3) } else { (0, 0) };
            let q = pick(None);
            p.0 * 1000 + p.1 * 100 + q.0 * 10 + q.1
        }";
    assert_eq!(common::exit(src), 7302);
}
