//! Generic code, traits and derive in the checker (docs/tryst.md sections
//! 13 to 16 and 20): a generic body is checked once against its bounds,
//! type arguments are inferred per call, and a bound an argument fails is
//! an error at the call. Each test writes a program to a temp dir, loads
//! it and checks it.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use detrytus_tryst::check::{Typed, check};
use detrytus_tryst::resolve::{Def, ItemId};
use detrytus_tryst::syntax::*;
use detrytus_tryst::types::{Derived, Ty};
use detrytus_tryst::{compile, load};

static COUNT: AtomicUsize = AtomicUsize::new(0);

fn project(src: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "detrytus-tryst-traits-{}-{}",
        std::process::id(),
        COUNT.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("main.tst"), src).unwrap();
    dir.join("main.tst")
}

fn run(src: &str) -> Result<Typed, String> {
    let root = project(src);
    let loaded = load(&root);
    std::fs::remove_dir_all(root.parent().unwrap()).unwrap();
    let p = loaded.unwrap_or_else(|e| panic!("not resolved: {e}"));
    check(p).map_err(|e| e.to_string())
}

fn checked(src: &str) -> Typed {
    run(src).unwrap_or_else(|e| panic!("refused: {e}\n{src}"))
}

/// The program is refused, with `msg` in the error.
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

fn tail<'a>(t: &'a Typed, f: &str) -> &'a Expr {
    func(t, f).body.tail.as_ref().expect("a tail")
}

fn tail_ty(t: &Typed, f: &str) -> Ty {
    t.types[&tail(t, f).id].clone()
}

/// The type the `n`th statement of `f`, a `let`, gives its local.
fn let_ty(t: &Typed, f: &str, n: usize) -> Ty {
    match &func(t, f).body.stmts[n] {
        Stmt::Let { id, .. } => t.locals[t.program.bindings[id].0 as usize].ty.clone(),
        other => panic!("not a let: {other:?}"),
    }
}

fn option(t: &Typed, of: Ty) -> Ty {
    Ty::Adt(item(t, "prelude.Option"), vec![of])
}

const STORE: &str = "enum Error { Missing, Full }
trait Store {
    type Key;
    fn load(inout self, b: Word) -> Result[Word, Error];
    fn key_of(self, b: Word) -> Self::Key;
    fn grow(inout self) -> Result[(), Error] { Err(Error::Full) }
}
struct MemStore { blocks: [Word; 9], used: Word }
impl Store for MemStore {
    type Key = Word;
    fn load(inout self, b: Word) -> Result[Word, Error] {
        if b < 0 || b >= self.used { return Err(Error::Missing); }
        Ok(self.blocks[b])
    }
    fn key_of(self, b: Word) -> Word { b * 2 }
}
";

// --- generic bodies are checked once, against their bounds ---------------------

#[test]
fn generic_body_checked_once() {
    let t = checked("fn id[T](x: T) -> T { x }");
    let id = item(&t, "id");
    assert_eq!(tail_ty(&t, "id"), Ty::Param(id, 0));
    refused("fn f[T](x: T) -> T { x + x }", "`T` has no `+`");
    refused("fn f[T](x: T) -> bool { x == x }", "`T` has no `==`");
    refused("fn f[T: Eq](x: T) -> bool { x < x }", "`T` has no `<`");
    // What the bounds give, a body may use; `Ord` gives `==` too (ruling J).
    checked("fn f[T: Eq](x: T, y: T) -> bool { x == y && x != y }");
    checked("fn f[T: Ord](x: T, y: T) -> Trit { if x == y { x <=> y } else { Trit::Pos } }");
    checked("fn max[T: Ord + Copy](a: T, b: T) -> T { if a < b { b } else { a } }");
    // A body is checked even if nothing calls it.
    refused("fn f[T](x: T) -> Word { x }", "expected `Word`, found `T`");
}

#[test]
fn a_bound_in_a_where_clause_is_a_bound() {
    checked("fn f[T](x: T, y: T) -> bool where T: Eq { x == y }");
    // `T: Copy` lets `[x; N]` repeat a value of `T`.
    checked("fn f[T](x: T) -> [T; 3] where T: Copy { [x; 3] }");
    refused("fn f[T](x: T) -> [T; 3] { [x; 3] }", "is not Copy");
    // A bound on a type without parameters is checked where it is written.
    checked("fn f() where Word: Copy {}");
    refused("struct S {}\nfn f() where S: Copy {}", "the bound `S: Copy` does not hold");
}

#[test]
fn a_methods_where_clause_bounds_its_impls_parameter_in_that_method_only() {
    let src = "struct W[T] { v: T }
impl[T] W[T] {
    fn rep(self) -> [T; 2] where T: Copy { [self.v; 2] }
    fn get(self) -> W[T] { W { v: self.v } }
}
fn main() -> Word { let w = W { v: 3 }; w.rep()[0] }";
    checked(src);
    refused(
        "struct W[T] { v: T }
impl[T] W[T] {
    fn rep(self) -> [T; 2] where T: Copy { [self.v; 2] }
    fn bad(self) -> [T; 2] { [self.v; 2] }
}",
        "is not Copy",
    );
    // The bound is checked at the call, against the impl's argument.
    let e = refused(
        "struct S {}
struct W[T] { v: T }
impl[T] W[T] { fn rep(self) -> [T; 2] where T: Copy { [self.v; 2] } }
fn main() { let w = W { v: S {} };
    w.rep(); }",
        "`S`",
    );
    assert!(e.contains("main.tst:5:") && e.contains("Copy"), "{e}");
}

// --- traits ----------------------------------------------------------------------

#[test]
fn bound_allows_method() {
    // `?` is Task 5's; the call itself is what this checks.
    let t = checked(&format!(
        "{STORE}fn g[S: Store](inout s: S) -> Result[Word, Error] {{ s.load(1) }}"
    ));
    let store = item(&t, "Store");
    let call = tail(&t, "g");
    assert_eq!(t.methods[&call.id], Def::TraitMethod(store, 1));
    let g = item(&t, "g");
    assert_eq!(t.calls[&call.id].type_args.last(), Some(&Ty::Param(g, 0)));
    refused(&format!("{STORE}fn g[S](inout s: S) {{ s.load(1); }}"), "`S` has no method `load`");
    // A concrete type finds the method through its impl.
    checked(&format!("{STORE}fn h(inout m: MemStore) -> Result[Word, Error] {{ m.load(0) }}"));
    // The trait's default method is there too, and `Trait::m(x)` names it.
    checked(&format!(
        "{STORE}fn h[S: Store](inout s: S) -> Result[(), Error] {{ Store::grow(inout s) }}"
    ));
    refused(
        &format!("{STORE}fn h[S: Store](inout s: S) {{ Store::load(s, 1); }}"),
        "write `inout`",
    );
}

#[test]
fn assoc_type_resolves() {
    let t = checked(&format!(
        "{STORE}fn first_key[S: Store](s: S) -> S::Key {{ s.key_of(0) }}
fn main() -> Word {{
    let m = MemStore {{ blocks: [0; 9], used: 0 }};
    first_key(m)
}}"
    ));
    let store = item(&t, "Store");
    let fk = item(&t, "first_key");
    assert_eq!(tail_ty(&t, "first_key"), Ty::Assoc(Box::new(Ty::Param(fk, 0)), store, 0));
    assert_eq!(tail_ty(&t, "main"), Ty::Word);
    refused(
        &format!("{STORE}fn first_key[S: Store](s: S) -> Word {{ s.key_of(0) }}"),
        "expected `Word`, found `S::Key`",
    );
}

#[test]
fn an_impls_signature_is_compared_with_the_traits_after_its_associated_types() {
    // ruling K: `-> Self::Key` with `type Key = Word` is `-> Word`.
    checked(STORE);
    let wrong =
        STORE.replace("fn key_of(self, b: Word) -> Word", "fn key_of(self, b: Word) -> Tryte");
    let e = refused(&wrong, "`key_of`");
    assert!(e.contains("`Store`") && e.contains("main.tst:15:"), "{e}");
    let wrong =
        STORE.replace("fn key_of(self, b: Word) -> Word", "fn key_of(self, b: Tryte) -> Word");
    refused(&wrong, "`key_of`");
    // The trait's `load` only.
    let wrong = STORE.replacen(
        "fn load(inout self, b: Word) -> Result",
        "fn load(self, b: Word) -> Result",
        1,
    );
    refused(&wrong, "`load`");
    let wrong = STORE
        .replace("fn key_of(self, b: Word) -> Word { b * 2 }", "fn key_of(self) -> Word { 0 }");
    refused(&wrong, "`key_of`");
}

#[test]
fn a_second_impl_of_one_trait_for_one_type_is_refused() {
    let e = refused(
        "trait T { fn f(self); }
struct S {}
impl T for S { fn f(self) {} }
impl T for S { fn f(self) {} }",
        "a second impl of `T` for `S`",
    );
    assert!(e.contains("main.tst:4:") && e.contains("line 3"), "{e}");
    refused(
        "trait T { fn f(self); }
struct P[A] { a: A }
impl[A] T for P[A] { fn f(self) {} }
impl T for P[Word] { fn f(self) {} }",
        "a second impl of `T` for `P[Word]`",
    );
    checked(
        "trait T { fn f(self); }
struct P[A] { a: A }
impl T for P[Tryte] { fn f(self) {} }
impl T for P[Word] { fn f(self) {} }",
    );
}

#[test]
fn a_method_in_two_traits_asks_for_the_trait() {
    let src = "trait A { fn m(self) -> Word; }
trait B { fn m(self) -> Word; }
struct S {}
impl A for S { fn m(self) -> Word { 1 } }
impl B for S { fn m(self) -> Word { 2 } }
fn main() -> Word { let s = S {}; ";
    refused(&format!("{src}s.m() }}"), "`A::m(x)`");
    checked(&format!("{src}A::m(s) }}"));
}

#[test]
fn a_bound_on_an_impl_applies_when_it_is_used() {
    let src = "trait Big { fn big(self) -> bool; }
struct P[T] { a: T, b: T }
impl[T: Ord] Big for P[T] { fn big(self) -> bool { self.a < self.b } }
struct S {}
";
    checked(&format!("{src}fn f() -> bool {{ let p = P {{ a: 1, b: 2 }}; p.big() }}"));
    refused(
        &format!("{src}fn f() -> bool {{ let p = P {{ a: S {{}}, b: S {{}} }}; p.big() }}"),
        "`S` is not `Ord`",
    );
}

#[test]
fn self_in_a_trait_is_the_type_it_is_for() {
    checked(
        "trait Twice { fn one(self) -> Word; fn two(self) -> Word { self.one() + self.one() } }
struct S { a: Word }
impl Twice for S { fn one(self) -> Word { self.a } }
fn main() -> Word { let s = S { a: 2 }; s.two() }",
    );
    checked(
        "trait Make { fn make() -> Self; }
struct S {}
impl Make for S { fn make() -> Self { S {} } }
fn get[T: Make]() -> T { T::make() }
fn main() { let s: S = get(); }",
    );
}

#[test]
fn hand_written_eq_refused() {
    let root = project("struct P {}\nimpl Eq for P {}");
    let e = load(&root).expect_err("refused");
    std::fs::remove_dir_all(root.parent().unwrap()).unwrap();
    assert!(e.message.contains("#[derive(Eq)]"), "{e}");
}

#[test]
fn a_sync_bound_is_stage_2_still() {
    refused("fn f[T: Sync](x: T) {}", "`Sync` is not supported yet (stage 2)");
}

// --- calls: inferred and given type arguments ----------------------------------

const MAX: &str = "fn max[T: Ord + Copy](a: T, b: T) -> T { if a < b { b } else { a } }\n";

#[test]
fn type_arguments_are_inferred_from_the_arguments() {
    let t = checked(&format!(
        "{MAX}fn f(x: Tryte) -> Tryte {{ max(x, 1) }}\nfn g() -> Word {{ max(1, 2) }}"
    ));
    assert_eq!(tail_ty(&t, "f"), Ty::Tryte);
    assert_eq!(t.calls[&tail(&t, "f").id].type_args, vec![Ty::Tryte]);
    assert_eq!(t.calls[&tail(&t, "g").id].type_args, vec![Ty::Word]);
    refused(&format!("{MAX}fn f(x: Tryte, y: Word) -> Tryte {{ max(x, y) }}"), "expected `Tryte`");
}

#[test]
fn type_arguments_are_inferred_from_the_expected_result() {
    let t = checked(
        "fn none[T]() -> Option[T] { None }
fn f() -> Word { let n: Option[Tryte] = none(); let m: Option[Word] = None; 0 }",
    );
    assert_eq!(let_ty(&t, "f", 0), option(&t, Ty::Tryte));
    assert_eq!(let_ty(&t, "f", 1), option(&t, Ty::Word));
    let t = checked("fn f() -> Option[Tryte] { Some(1) }");
    assert_eq!(tail_ty(&t, "f"), option(&t, Ty::Tryte));
    let e = refused("fn none[T]() -> Option[T] { None }\nfn f() { let n = none(); }", "`T`");
    assert!(e.contains("main.tst:2:") && e.contains("none"), "{e}");
    refused("fn f() { let n = None; }", "`T`");
}

#[test]
fn type_arguments_may_be_given() {
    let t = checked(&format!("{MAX}fn f() -> Word {{ max[Tryte](1, 2) as Word }}"));
    let ExprKind::Cast { expr, .. } = &tail(&t, "f").kind else { panic!() };
    assert_eq!(t.types[&expr.id], Ty::Tryte);
    let t = checked("fn f() -> Word { let n = Option[Word]::None; 0 }");
    assert_eq!(let_ty(&t, "f", 0), option(&t, Ty::Word));
    refused(&format!("{MAX}fn f() -> Word {{ max[Word, Word](1, 2) }}"), "1 type argument");
    refused("fn f() { let n: Option[Word, Word] = None; }", "1 type argument");
    refused("fn f(o: Option) {}", "`Option` takes 1 type argument");
}

#[test]
fn missing_bound_at_call() {
    let e = refused(&format!("{MAX}struct S {{}}\nfn f() {{ max(S {{}}, S {{}}); }}"), "`S`");
    assert!(e.contains("`Ord`") && e.contains("main.tst:3:"), "{e}");
    // In a generic caller, the caller's bounds are what it has.
    refused(&format!("{MAX}fn f[T: Copy](a: T) -> T {{ max(a, a) }}"), "`Ord`");
    checked(&format!("{MAX}fn f[T: Ord + Copy](a: T) -> T {{ max(a, a) }}"));
}

#[test]
fn a_bound_that_fails_deep_inside_a_type_names_the_part() {
    // Review Focus: `x == y` where `x: Option[Pair[S, Word]]` and `S`
    // does not derive `Eq`.
    let src = "#[derive(Eq)]
struct Pair[A, B] { first: A, second: B }
struct S {}
fn f(x: Option[Pair[S, Word]], y: Option[Pair[S, Word]]) -> bool {
    x == y
}";
    let e = refused(src, "`S`");
    assert!(e.contains("`Eq`") && e.contains("main.tst:5:"), "{e}");
    let e = refused(&src.replace("struct S {}\nfn f(", "fn f[S]("), "`S`");
    assert!(e.contains("`Eq`") && e.contains("main.tst:4:"), "{e}");
    checked(&src.replace("struct S {}", "#[derive(Eq)]\nstruct S {}"));
}

#[test]
fn a_borrow_cannot_be_a_type_argument() {
    refused("fn f(o: Option[[Word]]) {}", "a borrow cannot be a type argument");
    refused(
        &format!("{MAX}fn f(a: [Word]) {{ max(a, a); }}"),
        "a borrow cannot be a type argument",
    );
}

// --- derive ------------------------------------------------------------------------

#[test]
fn derive_eq_needs_fields_eq() {
    let e = refused("#[derive(Eq)]\nstruct P { x: Word, f: Float }", "field `f`");
    assert!(e.contains("`Eq`") && e.contains("main.tst:2:"), "{e}");
    refused("#[derive(Eq)]\nenum L { A, B(Float) }", "field `0`");
    let t = checked("#[derive(Eq, Ord)]\nenum L { Low, Mid(Word), High { tag: Tryte } }");
    assert_eq!(t.derives[&item(&t, "L")], vec![Derived::Eq, Derived::Ord]);
    checked(
        "#[derive(Eq, Ord)]
struct P { x: Word }
fn f(a: P, b: P) -> bool { a == b && a < b && (a <=> b) == Trit::Zero }",
    );
    refused("struct P { x: Word }\nfn f(a: P, b: P) -> bool { a == b }", "derive `Eq`");
}

#[test]
fn copy_derive_needs_copy_fields() {
    let e = refused("struct Q { a: Word }\n#[derive(Copy, Clone)]\nstruct P { q: Q }", "field `q`");
    assert!(e.contains("`Copy`"), "{e}");
    // A Copy struct repeats.
    checked("#[derive(Copy, Clone)]\nstruct P { a: Word }\nfn f() { let a = [P { a: 1 }; 3]; }");
    // Clone is field by field: a Clone field is enough.
    checked(
        "#[derive(Clone)]\nstruct Q { a: Word }\n#[derive(Clone)]\nstruct P { q: Q }\n\
         fn f(p: P) -> P { p.clone() }",
    );
    refused("struct Q { a: Word }\nfn f(q: Q) -> Q { q.clone() }", "`Q` is not `Clone`");
}

#[test]
fn derive_is_checked_once_and_ord_needs_eq() {
    refused("#[derive(Copy, Copy)]\nstruct P { a: Word }", "`Copy` is derived twice");
    refused("#[derive(Ord)]\nstruct P { a: Word }", "`Ord` needs `Eq`");
    // The parser knows which traits can be derived.
    let root = project("#[derive(Hash)]\nstruct P { a: Word }");
    let e = load(&root).expect_err("refused");
    std::fs::remove_dir_all(root.parent().unwrap()).unwrap();
    assert!(e.message.contains("`Hash` cannot be derived"), "{e}");
}

#[test]
fn a_generic_types_derive_holds_when_its_arguments_have_it() {
    let src = "#[derive(Copy, Clone, Eq, Ord)]
struct Pair[A, B] { first: A, second: B }
";
    checked(&format!("{src}fn f(a: Pair[Word, Tryte]) -> bool {{ a == a }}"));
    refused(&format!("{src}fn f(a: Pair[Word, Float]) -> bool {{ a == a }}"), "`Float`");
    // The prelude's derive (ruling G).
    checked("fn f(a: Option[Word]) -> bool { a < a }");
    refused("fn f(a: Option[Float]) -> bool { a == a }", "`Float` is not `Eq`");
    checked("fn f(a: Result[Word, Tryte]) -> [Result[Word, Tryte]; 2] { [a; 2] }");
}

#[test]
fn a_type_that_holds_itself_through_a_generic_one_has_no_size() {
    refused("struct L { next: Option[L] }", "`L` contains itself");
    refused("struct L[T] { v: T, next: Option[L[T]] }", "`L` contains itself");
    // One that grows as it nests never repeats, and is refused too, at once.
    refused("struct N[T] { n: Option[N[(T, T)]] }", "`N` contains itself");
    checked("struct A[T] { t: T }\nstruct B { a: A[A[Word]], o: Option[Option[Word]] }");
}

// --- tuples and methods on primitives ----------------------------------------------

#[test]
fn tuple_types() {
    let t = checked("fn f() -> bool { let (a, b) = (1, true); let t = (a, b); t.1 }");
    assert_eq!(tail_ty(&t, "f"), Ty::Bool);
    assert_eq!(let_ty(&t, "f", 1), Ty::Tuple(vec![Ty::Word, Ty::Bool]));
    checked(
        "fn divmod(a: Word, b: Word) -> (Word, Word) { (a / b, a % b) }
fn main() -> Word {
    let (q, r) = divmod(17, 5);
    let t = (q, r > 1);
    match t { (3, true) => t.0 + 1, (_, ..) => 0 }
}",
    );
    checked("fn f(t: (Tryte, Word)) -> Tryte { let u: (Tryte, Word) = (1, 2); t.0 + u.0 }");
    refused("fn f() { let t = (1, 2); t.2; }", "no element 2");
    refused("fn f() { let (a, b, c) = (1, 2); }", "2 elements");
    refused("fn f(a: [Word]) { let t = (a, 1); }", "a borrow cannot be a tuple element");
    checked("fn f(a: (Word, Word)) -> bool { a < a && a == (1, 2) }");
    // An element of a mutable tuple is a mutable place.
    checked(
        "fn g(inout x: Word) {}\nfn f() -> Word { let mut t = (1, 2); t.0 = 3; g(inout t.1); t.0 }",
    );
    refused("fn f() { let t = (1, 2); t.0 = 3; }", "`t`");
}

#[test]
fn primitive_methods() {
    let t = checked("fn f(w: Word) -> Option[Word] { w.checked_add(1) }");
    assert_eq!(tail_ty(&t, "f"), option(&t, Ty::Word));
    let t = checked("fn f(w: Tryte) -> Tryte { w.wrapping_add(1).abs().min(9).max(-4) }");
    assert_eq!(tail_ty(&t, "f"), Ty::Tryte);
    let t = checked("fn f(w: DWord) -> Trit { w.signum() }");
    assert_eq!(tail_ty(&t, "f"), Ty::Trit);
    let t = checked("fn f(w: Word) -> Option[Tryte] { w.to_tryte() }");
    assert_eq!(tail_ty(&t, "f"), option(&t, Ty::Tryte));
    refused("fn f(w: Tryte) { w.to_tryte(); }", "`Tryte` has no method `to_tryte`");
    refused("fn f(w: Word) { w.checked_add(1, 2); }", "takes 1 argument");
    refused("fn f(w: Word, t: Tryte) { w.min(t); }", "expected `Word`, found `Tryte`");
    refused("fn f(w: Float) { w.abs(); }", "`Float` has no method `abs`");
}

// --- what the passes after checking cannot handle yet -------------------------------

#[test]
fn a_checked_generic_program_compiles_not_panicked_on() {
    // `None` for a program that compiles; primitive methods are still
    // refused before lowering (Task 8).
    let cases = [
        ("fn id[T](sink x: T) -> T { x }\nfn main() -> Word { id(1) }", None),
        ("fn main() -> Word { let t = (1, 2); t.0 }", None),
        ("fn main() -> Word { let w = 3; w.abs() }", Some("not lowered yet")),
        ("#[derive(Eq)]\nstruct P { a: Word }\nfn main() -> Word { 0 }", None),
        ("fn main() -> Word { let o = Some(1); 0 }", None),
    ];
    for (src, msg) in cases {
        let root = project(src);
        let got = std::panic::catch_unwind(|| compile(&root));
        std::fs::remove_dir_all(root.parent().unwrap()).unwrap();
        let got = got.unwrap_or_else(|_| panic!("{src:?}: the compiler panicked"));
        match msg {
            None => {
                got.unwrap_or_else(|e| panic!("{src:?}: {e}"));
            }
            Some(msg) => {
                let e = got.expect_err(src);
                assert!(e.error.message.contains(msg), "{src:?}: {e}");
            }
        }
    }
}

#[test]
fn what_later_tasks_own_is_still_refused_by_name() {
    // `?` is checked now (Task 5), and projections (Task 6); `unsafe impl`
    // waits.
    checked("fn f(o: Option[Word]) -> Option[Word] { let v = o?; Some(v) }");
    checked("struct R { d: [Word; 2] }\nimpl R { fn w(self) -> [Word] from self { self.d[..] } }");
    refused(
        "struct S {}\nunsafe impl Sync for S {}",
        "`unsafe impl` is not supported yet (stage 2)",
    );
}

// --- review round 1 (rulings Q and R; carried from the review probes) -------------

// --- ruling Q -------------------------------------------------------------------

#[test]
fn a_literal_argument_takes_its_type_from_the_whole_call() {
    // Ruling Q: `max(1, x)` with `x: Tryte` checks, T = Tryte.
    // No expected result: the call's own arguments decide.
    let t = checked(&format!("{MAX}fn f(x: Tryte) -> Word {{ max(1, x) as Word }}"));
    let ExprKind::Cast { expr, .. } = &tail(&t, "f").kind else { panic!("a cast") };
    assert_eq!(t.calls[&expr.id].type_args, vec![Ty::Tryte]);
}

#[test]
fn none_as_an_argument_takes_its_type_from_the_whole_call() {
    // Ruling Q: `None` is typed by the rest of the call.
    let t = checked(
        "fn or[T](o: Option[T], d: T) -> T { match o { Some(v) => v, None => d } }
fn f(x: Tryte) -> Word { or(None, x) as Word }",
    );
    let ExprKind::Cast { expr, .. } = &tail(&t, "f").kind else { panic!("a cast") };
    assert_eq!(t.calls[&expr.id].type_args, vec![Ty::Tryte]);
}

// --- ruling R -------------------------------------------------------------------

#[test]
fn a_copy_bound_gives_clone() {
    // Ruling R: `T: Copy` implies `Clone`.
    checked("fn f[T: Copy](x: T) -> T { x.clone() }");
}

#[test]
fn derive_copy_needs_clone() {
    // Ruling R: `derive(Copy)` requires `Clone` too.
    refused("#[derive(Copy)]\nstruct P { a: Word }", "Clone");
}

// --- what later tasks own: refused by name and stage, never a panic -------------

fn compile_message(src: &str) -> String {
    let root = project(src);
    let got = std::panic::catch_unwind(|| compile(&root));
    std::fs::remove_dir_all(root.parent().unwrap()).unwrap();
    match got {
        Err(_) => panic!("{src:?}: the compiler panicked"),
        Ok(Ok(_)) => panic!("{src:?}: accepted"),
        Ok(Err(e)) => e.error.message.clone(),
    }
}

#[test]
fn later_features_are_refused_by_name() {
    let cases = [
        ("fn main() -> Word { let x = 1; let p = unsafe { builtin::addr(x) }; 0 }", "addr"),
        ("fn main() -> Word { let x = 1; let p = unsafe { builtin::addr_mut(x) }; 0 }", "addr_mut"),
        ("const fn one() -> Word { 1 }\nfn main() -> Word { 0 }", "const fn"),
    ];
    let mut bad = Vec::new();
    for (src, what) in cases {
        let m = compile_message(src);
        if !(m.contains(what) && m.contains("stage 2")) {
            bad.push(format!("{src:?}\n    => {m}"));
        }
    }
    assert!(bad.is_empty(), "not refused naming the feature and stage 2:\n{}", bad.join("\n"));
}

// --- a concrete where bound on an impl declared later ---------------------------

#[test]
fn a_concrete_where_bound_may_lean_on_an_impl_declared_after_it() {
    // `P[Word]: Show` holds: the impl's own bound `Option[Word]: Copy`
    // does (ruling G). The impl comes after the function that asks.
    checked(
        "fn f() where P[Word]: Show {}
trait Show {}
struct P[T] { a: T }
impl[T] Show for P[T] where Option[T]: Copy {}",
    );
}

// --- ruling Q, residual: the whole call decides, whatever the argument order ----

const MAX2: &str = "fn max[T: Ord + Copy](a: T, b: T) -> T { if a < b { b } else { a } }\n";

#[test]
fn arithmetic_on_literals_and_a_char_take_their_type_from_the_whole_call() {
    // `flexible` in check.rs is the stage 1 notion: a literal, a character,
    // or arithmetic on them. `max(x, 1 + 1)` checks; so must `max(1 + 1, x)`.
    checked(&format!("{MAX2}fn f(x: Tryte) {{ let a = max(1 + 1, x); }}"));
    checked(&format!("{MAX2}fn f(x: Tryte) {{ let a = max('a', x); }}"));
}

#[test]
fn a_none_argument_does_not_depend_on_where_a_typed_some_stands() {
    // `pick(Some(x), None)` checks; `None` first must too (no expected result).
    let pick = "fn pick[T](a: Option[T], b: Option[T]) -> Option[T] { a }\n";
    checked(&format!("{pick}fn f(x: Tryte) {{ let a = pick(Some(x), None); }}"));
    checked(&format!("{pick}fn f(x: Tryte) {{ let a = pick(None, Some(x)); }}"));
    // A literal beside a `Some` of a typed value: T = Tryte.
    let two = "fn two[A](a: A, b: Option[A]) -> A { a }\n";
    checked(&format!("{two}fn f(x: Tryte) {{ let a = two(1, Some(x)); }}"));
}
