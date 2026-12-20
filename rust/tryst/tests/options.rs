//! `Option` and `Result` from the prelude, `?`, `if let` and `while let`
//! (docs/tryst.md sections 17 and 18), in the checker. Running them on the
//! machine waits for monomorphisation (Task 7); here each program is
//! loaded and checked, and its matches checked for coverage.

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

/// The type of the local named `name` (the only one so named).
fn local_ty(t: &Typed, name: &str) -> Ty {
    let mut found = t.program.locals.iter().enumerate().filter(|(_, l)| l.name == name);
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
        "fn f(o: Option[Word]) -> Word { if let Some(x) = o { x + 1 } else { 0 } }
fn g(o: Option[Tryte]) { if let Some(y) = o { let z = y; } }",
    );
    assert_eq!(local_ty(&t, "x"), Ty::Word);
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
    // The ones the closures of stage 3 would bring are not there.
    refused("fn f(o: Option[Word]) { o.map(1); }", "has no method `map`");
    refused("fn f(r: Result[Word, bool]) { r.map_err(1); }", "has no method `map_err`");
    // `unwrap_or`'s default is the payload's type.
    refused("fn f(o: Option[Word]) -> Word { o.unwrap_or(true) }", "expected `Word`, found `bool`");
    let _ = option(&t, Ty::Word);
}

#[test]
fn a_stage_1_program_compiles_and_runs_with_the_whole_prelude_present() {
    // The prelude's generic bodies are checked, and nothing of them is
    // lowered: no instance asks for them yet (Task 7).
    let src = "fn main() -> Word { let a = [3, 4]; a[0] * 10 + a[1] }";
    assert_eq!(common::exit(src), 34);
    let asm = common::compiled(src).assembly;
    assert!(!asm.contains("unwrap"), "a prelude method was lowered:\n{asm}");
}
