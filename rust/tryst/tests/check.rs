//! Type checking (docs/tryst.md sections 3 to 7 and 9). Each test writes
//! a small program to a temp dir, loads it and checks it.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use detrytus_tryst::check::{Typed, check};
use detrytus_tryst::load;
use detrytus_tryst::resolve::{Def, ItemId};
use detrytus_tryst::syntax::*;
use detrytus_tryst::types::Ty;

static COUNT: AtomicUsize = AtomicUsize::new(0);

fn project(files: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "detrytus-tryst-check-{}-{}",
        std::process::id(),
        COUNT.fetch_add(1, Ordering::SeqCst)
    ));
    for (name, text) in files {
        let path = dir.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    dir.join(files[0].0)
}

fn run(files: &[(&str, &str)]) -> Result<Typed, String> {
    let root = project(files);
    let loaded = load(&root);
    // The files are read; the directory is not needed past here.
    std::fs::remove_dir_all(root.parent().unwrap()).unwrap();
    // Loading must succeed: these tests are about the checker.
    let p = loaded.unwrap_or_else(|e| panic!("not resolved: {e}"));
    check(p).map_err(|e| e.to_string())
}

fn checked(src: &str) -> Typed {
    run(&[("main.tst", src)]).unwrap_or_else(|e| panic!("refused: {e}"))
}

/// The program is refused, with `msg` in the error.
fn refused(src: &str, msg: &str) {
    match run(&[("main.tst", src)]) {
        Ok(_) => panic!("accepted, but should be refused with {msg:?}:\n{src}"),
        Err(e) => assert!(e.contains(msg), "error {e:?} does not say {msg:?}"),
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

/// The type of a function's tail expression.
fn tail_ty(t: &Typed, f: &str) -> Ty {
    let e = func(t, f).body.tail.as_ref().expect("a tail");
    t.types[&e.id].clone()
}

/// The initialiser of the `n`th statement of `f`, a `let`.
fn let_init<'a>(t: &'a Typed, f: &str, n: usize) -> &'a Expr {
    match &func(t, f).body.stmts[n] {
        Stmt::Let { init: Some(e), .. } => e,
        other => panic!("not a let with a value: {other:?}"),
    }
}

#[test]
fn literal_takes_expected_type() {
    let t = checked("fn main() { let t: Tryte = 9841; let w = 9842; }");
    assert_eq!(t.types[&let_init(&t, "main", 0).id], Ty::Tryte);
    assert_eq!(t.types[&let_init(&t, "main", 1).id], Ty::Word);
    refused("fn main() { let t: Tryte = 9842; }", "does not fit a tryte");
    refused("fn main() { let t: Tryte = -9842; }", "does not fit a tryte");
    refused("fn main() { let t: Tryte = '𝄞'; }", "does not fit a tryte");
}

/// Each literal is held to its expected type, not to a word (R39): a
/// DWord literal may pass a word, a Word literal may not, wherever it
/// stands, and the error names its line.
#[test]
fn literals_are_held_to_their_type() {
    let top = "29074868501520029845195084";
    let t = checked(&format!("fn main() {{ let d: DWord = {top}; let e: DWord = -{top}; }}"));
    assert_eq!(t.types[&let_init(&t, "main", 0).id], Ty::DWord);
    checked("fn f(d: DWord) {} fn main() { f(3812798742494); }");
    checked("static D: DWord = 7625597484987; fn main() {}");
    checked("fn f(d: DWord) -> Word { match d { 3812798742494 => 1, _ => 0 } } fn main() {}");
    let Err(e) = run(&[("main.tst", "fn main() {\n    let w = 3812798742494;\n}")]) else {
        panic!("a Word literal past a word was taken");
    };
    assert!(e.ends_with("main.tst:2: 3812798742494 does not fit a word"), "{e}");
    refused("fn main() { let w: Word = -3812798742494; }", "3812798742494 does not fit a word");
    refused("const C: Word = 3812798742494; fn main() {}", "does not fit a word");
    refused("static S: Word = 3812798742494; fn main() {}", "does not fit a word");
    refused(
        "fn f(w: Word) -> Word { match w { 3812798742494 => 1, _ => 0 } } fn main() {}",
        "does not fit a word",
    );
    refused("fn f(w: Word) {} fn main() { f(3812798742494); }", "does not fit a word");
    checked("fn main() { let w: Word = -3812798742493; }");
}

#[test]
fn no_implicit_conversion() {
    refused("fn f(w: Word, t: Tryte) -> Word { w + t }", "convert one with `as`");
    let t = checked("fn f(w: Word, t: Tryte) -> Word { w + t as Word }");
    assert_eq!(tail_ty(&t, "f"), Ty::Word);
    refused("fn f(f: Float) -> Float { f + 1 }", "convert one with `as`");
    refused("fn f(t: Tryte) -> Word { t }", "expected `Word`, found `Tryte`");
    // A literal on the left takes the type of the right.
    let t = checked("fn f(t: Tryte) -> Tryte { 1 + t }");
    assert_eq!(tail_ty(&t, "f"), Ty::Tryte);
}

#[test]
fn condition_must_be_bool() {
    refused("fn main() { if 1 {} }", "a condition is a bool, not `Word`");
    refused("fn f(t: Trit, u: Trit) { if t <=> u {} }", "a Trit is not a bool: match on it");
    refused("fn f(t: Trit) { while t {} }", "a Trit is not a bool: match on it");
    checked("fn f(a: Word, b: Word) { if a < b {} else if a == b {} }");
}

#[test]
fn logic_on_bool_only() {
    refused("fn f(x: bool) -> bool { Trit::Pos && x }", "`&&` takes bools");
    refused("fn f(x: bool) -> bool { !Trit::Pos }", "`!` takes a bool");
    refused("fn f(x: bool, y: bool) -> bool { x & y }", "use `&&`");
    refused("fn f(x: bool, y: bool) -> bool { x | y }", "use `||`");
    let t = checked("fn f(a: Trit, b: Trit) -> Trit { a & b | -a }");
    assert_eq!(tail_ty(&t, "f"), Ty::Trit);
}

#[test]
fn const_wraps() {
    // The brief's 7625597484987 is 3^27, past a Word literal's range, so
    // the lexer refuses it; H27 + 1 is the wrap the test is after.
    let t = checked(
        "const C: Word = 3812798742493 + 1;\n\
         const T: Tryte = 9841 + 1;\n\
         const N: Tryte = 9842 as Tryte;\n\
         const D: DWord = 3812798742493 as DWord * 3812798742493 as DWord;",
    );
    assert_eq!(t.consts[&item(&t, "C")], -3_812_798_742_493);
    assert_eq!(t.consts[&item(&t, "T")], -9841);
    assert_eq!(t.consts[&item(&t, "N")], -9841);
    assert_eq!(t.consts[&item(&t, "D")], 3_812_798_742_493i128 * 3_812_798_742_493);
    refused("const A: Word = B;\nconst B: Word = A;", "depends on itself");
    refused("const Z: Word = 1 / 0;", "division by zero");
    refused("fn f(x: Word) -> Word { x }\nconst Y: Word = f(1);", "not a constant");
}

/// However it is named, and in an operand nothing evaluates.
#[test]
fn a_constant_does_not_depend_on_itself() {
    for (value, other) in [
        ("A", "1"),
        ("B", "A"),
        ("1 + (0 as *const [Word; A]) as Word", "1"),
        ("(0 as *const [[Word; B]; 2]) as Word", "A"),
        ("(0 as *mut (Word, Option[[[Word; 2]; B]])) as Word", "-A"),
    ] {
        let text = format!("const A: Word = {value};\nconst B: Word = {other};");
        refused(&text, "main.tst:1: constant `A` depends on itself");
    }
    refused("const A: bool = true || A;", "constant `A` depends on itself");
    checked("const A: Word = B + B * C + B;\nconst B: Word = C + C;\nconst C: Word = 2;");
    checked("const A: Word = C + B;\nconst B: Word = C;\nconst C: Word = 2;");
}

/// A `Float` constant may name, in a cast's type, one declared after it.
#[test]
fn a_float_constant_names_a_later_constant_in_a_length() {
    for a in ["1", "B + 1"] {
        let rest = format!("const A: Word = {a};\nconst B: Word = 2;");
        refused(
            &format!("const F: Float = (0 as *const [Word; A]) as Word as Float;\n{rest}"),
            "main.tst:1: computing a `Float`",
        );
        refused(
            &format!("const F: Float = 0 as *const Option[[Word; A]];\n{rest}"),
            "main.tst:1: expected `Float`, found",
        );
    }
    refused(
        "const F: Float = (0 as *const [Word; A]) as Word as Float;\nconst A: Word = A;",
        "constant `A` depends on itself",
    );
}

/// A static's initialiser is held to what a constant's is.
#[test]
fn a_static_in_an_operand_nothing_evaluates_is_refused() {
    refused("static T: Word = 1;\nconst A: bool = true || T == 1;", "`T` is not a constant");
    refused("static T: Word = 1;\nstatic A: bool = true || T == 1;", "`T` is not a constant");
}

/// Nothing in any other type is read: an array's length may be that very
/// constant.
#[test]
fn a_constant_is_of_a_primitive_type() {
    let not = "main.tst:1: a constant is a bool, a Trit, an integer or a Float: use a `static` for";
    for ty in
        ["[Word; A]", "[Word; B]", "()", "*mut Word", "(Word, Word)", "E", "Option", "Vec[Word]"]
    {
        refused(&format!("const A: {ty} = 1;\nconst B: [Word; A] = 1;\nenum E {{ A }}"), not);
    }
    refused("const B: Word = 1;\nconst A: [Word; A] = B;", "main.tst:2: a constant is a bool");
}

/// What a constant names is looked at before its type, which for a length
/// is asked for while the types of the program are still being read.
#[test]
fn a_constant_names_only_constants() {
    let e = "enum E[X] where H[X]: Copy { A, B(X) }\nstruct H[X] { x: X }\n";
    let length = |l: &str| format!("{e}static T: E[Word] = E::A;\nstruct S {{ a: [Word; {l}] }}");
    refused(&length("T == E::A"), "main.tst:4: `T` is not a constant");
    refused(&length("E::A"), "main.tst:4: `E::A` is not a constant");
    refused("fn f() {}\nconst A: Word = -f;", "main.tst:2: `f` is not a constant");
    refused("static F: Float = 1.5;\nconst A: Float = F;", "main.tst:2: `F` is not a constant");
    refused("fn f() -> Float { 1.0 }\nconst A: Float = f();", "not a constant expression");
    checked("const A: Trit = Trit::Pos;\nconst B: Float = -1.5;");
}

#[test]
fn unsafe_needed() {
    refused("fn f(p: *const Word) -> Word { *p }", "dereferencing a raw pointer needs `unsafe`");
    checked("fn f(p: *const Word) -> Word { unsafe { *p } }");
    refused("static mut COUNT: Word = 0;\nfn f() -> Word { COUNT }", "needs `unsafe`");
    checked("static mut COUNT: Word = 0;\nfn f() { unsafe { COUNT += 1; } }");
    refused("fn f() -> Word { builtin::sys(1) }", "`builtin::sys` needs `unsafe`");
    checked("fn f() -> Word { unsafe { builtin::sys(1, 2) } }");
    refused("extern fn putc(c: Word);\nfn f() { putc(65); }", "needs `unsafe`");
    checked("extern fn putc(c: Word);\nfn f() { unsafe { putc(65); } }");
}

#[test]
fn binary_is_builtin() {
    let t = checked("fn f(a: Word, b: Word) -> Word { builtin::band(a, b) }");
    assert_eq!(tail_ty(&t, "f"), Ty::Word);
    refused("fn f(a: Word) -> Word { builtin::band(a) }", "takes 2 arguments");
    refused("fn f(a: Tryte, b: Word) -> Word { builtin::band(a, b) }", "expected `Word`");
    refused("fn f(a: Word, n: Word) -> Word { builtin::tex(a, n, 3) }", "not a constant");
}

/// The float builtins have one signature each, and none needs `unsafe`.
#[test]
fn float_builtins_are_typed() {
    for (src, ty) in [
        ("fn f(x: Float) -> Float { builtin::fsqrt(x) }", Ty::Float),
        ("fn f(x: Float) -> Float { builtin::fma(x, x, x) }", Ty::Float),
        ("fn f(x: Float) -> Float { builtin::fmin(x, x) }", Ty::Float),
        ("fn f(x: Float) -> Float { builtin::fmax(x, x) }", Ty::Float),
        ("fn f(x: Float) -> Word { builtin::fclass(x) }", Ty::Word),
        ("fn f(x: Float) -> Word { builtin::fround(x) }", Ty::Word),
        ("fn f(x: Float) -> Word { builtin::trits(x) }", Ty::Word),
        ("fn f(w: Word) -> Float { builtin::float(w) }", Ty::Float),
    ] {
        assert_eq!(tail_ty(&checked(src), "f"), ty, "{src}");
    }
    refused("fn f(w: Word) -> Float { builtin::fsqrt(w) }", "expected `Float`");
    refused("fn f(x: Float) -> Float { builtin::fma(x, x) }", "takes 3 arguments");
    refused("fn f(x: Float) -> Float { builtin::fmin(x, 1) }", "expected `Float`");
    refused("fn f(x: Float) -> Word { builtin::fclass(x, x) }", "takes 1 arguments");
    refused("fn f(x: Float) -> Float { builtin::fround(x) }", "expected `Float`");
    refused("fn f(x: Float) -> Word { builtin::float(x) }", "expected `Word`");
    refused("fn f(w: Word) -> Word { builtin::trits(w) }", "expected `Float`");
    refused("fn f(x: Float) -> Word { builtin::trits(inout x) }", "no `inout` argument");
    // Not overloaded: the Word builtins stay Word's.
    refused("fn f(x: Float) -> Float { builtin::min(x, x) }", "expected `Word`");
    refused("fn f(x: Float) -> Float { builtin::abs(x) }", "expected `Word`");
}

#[test]
fn methods_resolve() {
    let t = checked(
        "struct P { x: Word, y: Word }\n\
         impl P {\n\
             fn origin() -> P { P { x: 0, y: 0 } }\n\
             fn norm(self) -> Word { builtin::abs(self.x) + builtin::abs(self.y) }\n\
             fn shift(inout self, dx: Word) { self.x += dx; }\n\
         }\n\
         fn main() -> Word { let mut p = P::origin(); p.shift(3); p.norm() }",
    );
    let tail = func(&t, "main").body.tail.as_ref().unwrap();
    assert_eq!(t.types[&tail.id], Ty::Word);
    let imp = item(&t, "P");
    let imp = ItemId(
        (0..t.program.items.len())
            .find(|&i| t.program.impl_type.get(&ItemId(i)) == Some(&imp))
            .expect("the impl"),
    );
    assert_eq!(t.methods[&tail.id], Def::Method(imp, 1));
    refused(
        "struct P { x: Word }\nimpl P { fn shift(inout self) { self.x += 1; } }\n\
         fn main() { let p = P { x: 0 }; p.shift(); }",
        "`p` is not mutable",
    );
    refused(
        "struct P { x: Word }\nimpl P { fn origin() -> P { P { x: 0 } } }\n\
         fn main() { let p = P { x: 0 }; p.origin(); }",
        "call it as `P::origin(..)`",
    );
    // Stage 2 has methods on primitives (tests/traits.rs); not this one.
    refused("fn main() { let w = 3; w.magnitude(); }", "`Word` has no method `magnitude`");
}

#[test]
fn inout_needs_mut_place() {
    let f = "fn f(inout x: Word) { x += 1; }\n";
    refused(&format!("{f}fn main() {{ f(inout 3); }}"), "not a place");
    refused(&format!("{f}fn main() {{ let x = 1; f(inout x); }}"), "`x` is not mutable");
    checked(&format!("{f}fn main() {{ let mut x = 1; f(inout x); }}"));
    refused(&format!("{f}fn main() {{ let mut x = 1; f(x); }}"), "write `inout`");
    refused("fn g(x: Word) {}\nfn main() { let mut x = 1; g(inout x); }", "is not one");
}

#[test]
fn assignment_needs_mut_place() {
    refused("fn main() { let x = 1; x = 2; }", "declare it `let mut x`");
    checked("fn main() { let mut x = 1; x = 2; x += 3; x <<= 1; }");
    let p = "struct P { x: Word }\n";
    refused(&format!("{p}fn f(p: P) {{ p.x = 1; }}"), "take it `inout p`");
    checked(&format!("{p}fn f(inout p: P) {{ p.x = 1; }}"));
    refused(&format!("{p}fn f(sink p: P) {{ p.x = 1; }}"), "declare it `sink mut p`");
    checked(&format!("{p}fn f(sink mut p: P) {{ p.x = 1; }}"));
    refused("static S: Word = 1;\nfn f() { S = 2; }", "immutable static");
    refused("fn f(p: *const Word) { unsafe { *p = 1; } }", "use a `*mut`");
    checked("fn f(p: *mut Word) { unsafe { *p = 1; } }");
    refused("fn f() { for i in 0..3 { i = 1; } }", "loop's variable");
    refused("fn f(a: [Word; 3]) { a[0] = 1; }", "take it `inout a`");
    checked("fn f(inout a: [Word; 3]) { a[0] = 1; }");
    refused("fn f(inout s: [Word]) { s = s; }", "not assigned as a whole");
}

#[test]
fn match_bindings_from_inout_write_through() {
    // Section 5's `bump`: a binding from an inout place is mutable.
    let t = checked(
        "struct Point { x: Word, y: Word }\n\
         fn bump(inout s: Point) { match s { Point { x, .. } => x += 1, } }",
    );
    let x = t.locals.iter().find(|l| l.mutable && l.ty == Ty::Word);
    assert!(x.is_some(), "the binding is mutable: {:?}", t.locals);
    refused(
        "struct Point { x: Word, y: Word }\n\
         fn bump(s: Point) { match s { Point { x, .. } => x += 1, } }",
        "not `inout`",
    );
    refused(
        "struct Point { x: Word, y: Word }\n\
         fn bump() { let mut s = Point { x: 1, y: 2 }; match s { Point { x, .. } => x += 1, } }",
        "not `inout`",
    );
}

#[test]
fn slices_appear_in_three_places() {
    let t = checked(
        "fn sum(v: [Word]) -> Word { v[0] + v.len() }\n\
         fn main() -> Word { let a = [1, 2, 3]; let v = a[1..3]; let s = \"hi\"; sum(v) + sum(a[..]) }",
    );
    assert_eq!(t.types[&let_init(&t, "main", 1).id], Ty::Slice(Box::new(Ty::Word)));
    assert_eq!(t.types[&let_init(&t, "main", 2).id], Ty::Slice(Box::new(Ty::Tryte)));
    // A field may hold one, which makes its type borrow-holding (section
    // 26, tests/borrow_holding.rs).
    checked("struct S { v: [Word] }\nenum E { A([Word]) }");
    refused("fn f(v: [Word]) -> [Word] { v }", "cannot return a slice");
    refused("fn f(sink v: [Word]) {}", "`sink` parameter");
    refused("static S: [Word] = \"\";", "a slice cannot be a static");
    refused("fn f(a: [[Word]]) {}", "a slice's element");
    refused("fn f(a: [[Word]; 2]) {}", "an array's element");
    refused("fn f(v: [Word]) { let w = v; }", "only from a slice expression");
    refused("fn f(a: [Word; 3]) { let mut w = a[..]; }", "cannot be `mut`");
    refused("fn f(v: [Word]) {}\nfn g(a: [Word; 3]) { f(a); }", "write `x[..]`");
    refused("fn f(v: [Word]) { v[0] = 1; }", "take it `inout v`");
}

#[test]
fn struct_literals_name_every_field() {
    let s = "struct P { x: Word, y: Tryte }\n";
    checked(&format!("{s}fn f() -> P {{ P {{ y: 1, x: 2 }} }}"));
    refused(&format!("{s}fn f() -> P {{ P {{ x: 1 }} }}"), "field `y` of `P` is not given");
    refused(&format!("{s}fn f() -> P {{ P {{ x: 1, y: 2, z: 3 }} }}"), "has no field `z`");
    refused(&format!("{s}fn f() -> P {{ P {{ x: 1, x: 1, y: 2 }} }}"), "given twice");
    refused(&format!("{s}fn f() -> P {{ P {{ x: 1, y: 9842 }} }}"), "does not fit a tryte");
    refused(&format!("{s}fn f(p: P) -> Word {{ p.z }}"), "has no field `z`");
    let shape = "enum Shape { Dot, Circle(Word), Rect { w: Word, h: Word } }\n";
    checked(&format!(
        "{shape}fn f() -> Shape {{ let a = Shape::Dot; let b = Shape::Circle(3); Shape::Rect {{ w: 1, h: 2 }} }}"
    ));
    refused(&format!("{shape}fn f() -> Shape {{ Shape::Circle }}"), "carries data");
    refused(&format!("{shape}fn f() -> Shape {{ Shape::Circle(1, 2) }}"), "takes 1 arguments");
    refused(
        &format!("{shape}fn f() -> Shape {{ Shape::Rect(1, 2) }}"),
        "not a variant with a list",
    );
}

#[test]
fn private_fields_stay_in_their_module() {
    let geo = "pub struct P { pub x: Word, y: Word }\n\
               pub fn make() -> P { P { x: 1, y: 2 } }\n";
    run(&[("main.tst", "mod geo;\nfn f() -> Word { geo::make().x }"), ("geo.tst", geo)])
        .unwrap_or_else(|e| panic!("refused: {e}"));
    for (body, msg) in [
        ("fn f() -> Word { geo::make().y }", "field `y` of `geo::P` is private"),
        ("fn f() -> geo::P { geo::P { x: 1, y: 2 } }", "field `y` of `geo::P` is private"),
    ] {
        let e = run(&[("main.tst", &format!("mod geo;\n{body}")), ("geo.tst", geo)])
            .err()
            .unwrap_or_else(|| panic!("accepted: {body}"));
        assert!(e.contains(msg), "{e}");
    }
    // A variant's fields are as visible as its enum (section 3).
    run(&[
        (
            "main.tst",
            "mod geo;\nfn f(s: geo::S) -> Word { match s { geo::S::R { w, .. } => w } }\n\
             fn g() -> geo::S { geo::S::R { w: 1, h: 2 } }",
        ),
        ("geo.tst", "pub enum S { R { w: Word, h: Word } }"),
    ])
    .unwrap_or_else(|e| panic!("refused: {e}"));
    let e = run(&[
        ("main.tst", "mod geo;\nfn f(p: geo::P) -> Word { p.norm() }"),
        ("geo.tst", "pub struct P { pub x: Word }\nimpl P { fn norm(self) -> Word { self.x } }"),
    ])
    .err()
    .expect("a private method");
    assert!(e.contains("`geo::P::norm` is private"), "{e}");
}

#[test]
fn patterns_match_their_type() {
    let t = checked(
        "fn f(t: Trit) -> Word { match t { Trit::Neg => -1, Trit::Zero => 0, Trit::Pos => 1 } }",
    );
    assert_eq!(tail_ty(&t, "f"), Ty::Word);
    refused("fn f(t: Tryte) -> Word { match t { 9842 => 1, _ => 0 } }", "does not fit a tryte");
    refused("fn f(t: Tryte) -> Word { match t { 5..=1 => 1, _ => 0 } }", "is empty");
    refused("fn f(t: Trit) -> Word { match t { 1 => 1, _ => 0 } }", "an integer cannot match");
    refused(
        "fn f(b: bool) -> Word { match b { Trit::Pos => 1, _ => 0 } }",
        "a Trit value cannot match",
    );
    let e = "enum R { Missing, Value(Word, Tryte), Named { a: Word } }\n";
    checked(&format!(
        "{e}fn f(r: R) -> Word {{ match r {{ R::Missing => 0, R::Value(v, ..) => v, R::Named {{ a }} => a }} }}"
    ));
    refused(
        &format!("{e}fn f(r: R) -> Word {{ match r {{ R::Value(v) => v, _ => 0 }} }}"),
        "carries 2 values",
    );
    refused(
        &format!("{e}fn f(r: R) -> Word {{ match r {{ R::Named {{ b }} => b, _ => 0 }} }}"),
        "no field `b`",
    );
    refused(
        &format!("{e}fn f(r: R) -> Word {{ match r {{ R::Named {{}} => 1, _ => 0 }} }}"),
        "add `..`",
    );
    refused(
        &format!("{e}fn f(r: R) -> Word {{ match r {{ R::Value => 1, _ => 0 }} }}"),
        "carries data",
    );
    refused(
        &format!(
            "{e}fn f(r: R) -> Word {{ match r {{ R::Value(_, x) | R::Named {{ a: x }} => 1, _ => 0 }} }}"
        ),
        "a `Tryte` in one alternative",
    );
    refused(
        &format!(
            "{e}fn f(r: R) -> Tryte {{ match r {{ R::Value(_, t) => t, _ => 0, R::Missing => 9842 }} }}"
        ),
        "does not fit a tryte",
    );
    // A const in a pattern matches its value, and its type must agree.
    checked("const LIMIT: Word = 9;\nfn f(w: Word) -> Word { match w { LIMIT => 1, _ => 0 } }");
    refused(
        "const LIMIT: Tryte = 9;\nfn f(w: Word) -> Word { match w { LIMIT => 1, _ => 0 } }",
        "constant `LIMIT`",
    );
}

#[test]
fn branches_and_loops() {
    let t =
        checked("fn f(c: bool) -> Tryte { if c { 1 } else if !c { 2 } else { panic(\"no\") } }");
    assert_eq!(tail_ty(&t, "f"), Ty::Tryte);
    refused("fn f(c: bool) -> Word { if c { 1 } }", "expected `()`");
    refused("fn f(c: bool) -> Word { if c { 1 } else { true } }", "expected `Word`, found `bool`");
    checked("fn f() -> Word { loop {} }");
    checked("fn f() -> Word { return 3; }");
    refused("fn f() -> Word { loop { break; } }", "expected `Word`, found `()`");
    refused("fn f() { break; }", "`break` outside a loop");
    refused("fn f() { continue; }", "`continue` outside a loop");
    checked(
        "fn f() -> Word { let mut n = 0; for i in 0..10 { n += i; } while n > 3 { n -= 1; } n }",
    );
    refused("fn f(a: [Word; 3]) { for x in a {} }", "a `for` runs over a slice, not an array");
    refused("fn f() { for i in 0.. {} }", "a range `a..b`");
    refused("fn f() { let r = 0..3; }", "a range is written only");
    refused("fn f() -> Word { return; }", "return a value");
    refused("fn f() { if true { 1 } else { 2 } let x = 1; }", "expected `()`");
    refused("fn f() { let x; }", "needs a type");
}

#[test]
fn a_long_else_if_chain_is_flat() {
    let mut src = String::from("fn f(n: Word) -> Word { if n == 0 { 0 }");
    for i in 1..3000 {
        src.push_str(&format!(" else if n == {i} {{ {i} }}"));
    }
    src.push_str(" else { -1 } }");
    let t = checked(&src);
    assert_eq!(tail_ty(&t, "f"), Ty::Word);
}

#[test]
fn casts_convert_as_section_3_lists() {
    checked(
        "fn f(t: Trit, y: Tryte, w: Word, d: DWord, x: Float, p: *const Word) -> Word {\n\
         let a = t as Word; let b = y as DWord; let c = d as Tryte; let e = x as Word;\n\
         let g = w as Float; let h = p as Word; let i = w as *mut Word; let j = p as *const Tryte;\n\
         a }",
    );
    refused("fn f(b: bool) -> Word { b as Word }", "`bool` converts to nothing");
    refused("fn f(w: Word) -> bool { w as bool }", "`bool` converts to nothing");
    refused("fn f(y: Tryte) -> Float { y as Float }", "cannot convert `Tryte` to `Float`");
    refused("struct S {}\nfn f(s: S) -> Word { s as Word }", "cannot convert `S` to `Word`");
}

#[test]
fn operators_take_their_types() {
    checked(
        "fn f(a: Float, b: Float, w: Word, y: Tryte) -> bool {\n\
         let c = a / b - a * b; let t: Trit = a <=> b; let s = y << 2; let r = w % 7;\n\
         a < b && w != 0 || y >= 1 }",
    );
    refused("fn f(a: Float) -> Float { a % a }", "`%` does not take `Float`");
    refused("fn f(a: Float) -> Float { a << 1 }", "shifts an integer");
    refused("fn f(a: Word, n: Tryte) -> Word { a << n }", "a shift count is a `Word`");
    refused("fn f(t: Trit) -> Trit { t + t }", "`+` does not take `Trit`");
    refused("fn f(b: bool) -> bool { -b }", "`-` takes a number or a Trit");
    refused("struct S {}\nfn f(a: S, b: S) -> bool { a == b }", "compare it by `match`");
    refused("fn f(a: bool, b: bool) -> bool { a < b }", "`<` does not take `bool`");
    checked("fn f(p: *const Word, q: *const Word) -> bool { p == q }");
    checked("fn f(a: [Word; 2]) -> Word { a[0] & a[1] | -a[0] }");
    refused("fn f(a: [Word; 2]) -> Word { a[true] }", "expected `Word`, found `bool`");
    refused("fn f(w: Word) -> Word { w[0] }", "only arrays and slices are indexed");
}

#[test]
fn calls_check_arguments() {
    let f = "fn add(a: Word, b: Tryte) -> Word { a + b as Word }\n";
    checked(&format!("{f}fn main() -> Word {{ add(1, 2) }}"));
    refused(
        &format!("{f}fn main() -> Word {{ add(1) }}"),
        "`add` takes 2 arguments, but 1 are given",
    );
    refused(&format!("{f}fn main() -> Word {{ add(1, 9842) }}"), "does not fit a tryte");
    refused(
        &format!("{f}fn main() -> Word {{ let g = add; 0 }}"),
        "function pointers are not supported yet",
    );
    refused("fn main() { let x = 1; x(); }", "`x` is not a function");
    refused("fn main() { panic(3); }", "expected `[Tryte]`");
    checked("fn main() { assert(1 < 2); assert_eq(1, 2); }");
    refused("struct S {}\nfn main() { assert_eq(S {}, S {}); }", "one primitive type");
    refused("fn main() { let b = builtin::abs; }", "write `builtin::abs(..)`");
    refused(
        "fn main() -> Word { unsafe { builtin::sys(1, 2, 3, 4, 5, 6, 7) } }",
        "takes 1 to 6 arguments",
    );
    checked(
        "fn f(a: Word, b: Word) -> Word { builtin::tlut(a, b, 0t+0-+0-+0-) + builtin::tins(a, b, 3, 2) }",
    );
    refused(
        "struct P { x: Word }\nimpl P { fn norm(self) -> Word { self.x } }\nfn f(p: P) -> Word { P::norm(p) }",
        "call it as `x.norm(..)`",
    );
}

#[test]
fn constants_and_lengths() {
    let t = checked(
        "const N: Word = 3 * 3;\nconst T: Trit = Trit::Pos;\nconst B: bool = N > 3 && !false;\n\
         const S: Word = N << 2 >> 1;\n\
         fn f(a: [Word; N]) -> Word { let b = [0; N]; a.len() + b.len() }",
    );
    assert_eq!(t.consts[&item(&t, "N")], 9);
    assert_eq!(t.consts[&item(&t, "T")], 1);
    assert_eq!(t.consts[&item(&t, "B")], 1);
    assert_eq!(t.consts[&item(&t, "S")], 27);
    let a = &func(&t, "f").params[0];
    assert_eq!(t.types[&a.ty.id], Ty::Array(Box::new(Ty::Word), 9));
    refused("const N: Word = 0 - 1;\nfn f(a: [Word; N]) {}", "cannot be negative");
    refused("const A: [Word; 2] = [1, 2];", "use a `static` for data");
    refused("const N: Word = 3;\nfn f() { let b = [0; N + 1.5]; }", "convert one with `as`");
    refused("struct S { x: Word }\nfn f() { let a = [S { x: 1 }; 3]; }", "repeats a Copy value");
}

#[test]
fn statics_are_built_from_constants() {
    let t = checked(
        "const N: Word = 2;\nenum E { A, B(Word) }\nstruct P { x: Word, e: E, f: Float }\n\
         static PS: [P; 2] = [P { x: N, e: E::A, f: 1.5 }, P { x: -N, e: E::B(N * 3), f: -0.5 }];\n\
         static mut COUNT: Word = 0;",
    );
    let ps = item(&t, "PS");
    assert_eq!(t.statics[&ps], Ty::Array(Box::new(Ty::Adt(item(&t, "P"), vec![])), 2));
    refused("static A: Word = 1;\nstatic B: Word = A;", "`A` is not a constant");
    refused("fn f() -> Word { 1 }\nstatic B: Word = f();", "not a constant expression");
    refused("static B: Word = 1 / 0;", "division by zero");
}

#[test]
fn items_with_fixed_signatures() {
    checked("fn main() {}");
    checked("fn main() -> Word { 0 }");
    refused("fn main() -> Tryte { 0 }", "`main` takes no parameters");
    refused("fn main(x: Word) {}", "`main` takes no parameters");
    checked("#[test]\nfn t() { assert(true); }");
    refused("#[test]\nfn t(x: Word) {}", "a test takes no parameters");
    refused("#[test]\nfn t() -> Word { 1 }", "a test takes no parameters");
    refused("struct S { s: S }", "`S` contains itself");
    refused("struct S { t: [T; 2] }\nenum T { A, B(S) }", "contains itself");
    checked("struct S { next: *const S }");
}

#[test]
fn locals_record_kind_and_hold() {
    use detrytus_tryst::check::{Hold, LocalKind};
    let t = checked(
        "enum R { V(Word) }\n\
         fn f(r: R, inout q: R, sink s: R) -> Word {\n\
         let a = match r { R::V(x) => x };\n\
         let b = match q { R::V(y) => y };\n\
         let c = match s { R::V(z) => z };\n\
         a + b + c }",
    );
    let by_name = |n: &str| {
        let i = t.program.locals.iter().position(|l| l.name == n).unwrap();
        &t.locals[i]
    };
    assert_eq!(by_name("r").kind, LocalKind::Param(Mode::Let));
    assert_eq!(by_name("x").kind, LocalKind::Pattern(Hold::Shared));
    assert_eq!(by_name("y").kind, LocalKind::Pattern(Hold::Exclusive));
    assert!(by_name("y").mutable && !by_name("x").mutable);
    assert_eq!(by_name("z").kind, LocalKind::Pattern(Hold::Owned));
    assert_eq!(by_name("a").kind, LocalKind::Let);
}

// Task 5 review regressions (I1 to I4).

// I1: an array length is checked while struct fields and signatures are
// typed, before every signature and struct is known. A call or struct
// literal there, directly or through a constant, must be refused with an
// error, never panic.
#[test]
fn lengths_checked_before_signatures_are_refused_not_a_panic() {
    refused("struct A { a: [Word; f()] }\nfn f() -> Word { 3 }", "not a constant");
    refused(
        "struct A { a: [Word; N] }\nconst N: Word = f();\nfn f() -> Word { 3 }",
        "not a constant",
    );
    refused("fn g(a: [Word; N]) {}\nconst N: Word = f();\nfn f() -> Word { 3 }", "not a constant");
    refused(
        "struct A { a: [Word; N] }\nconst N: Word = B { x: 1 }.x;\nstruct B { x: Word }",
        "not a constant",
    );
}

// I2: tryst.md 3, "`bool` converts to nothing". A bool cast to bool in a
// constant must be refused, not crash the constant evaluator.
#[test]
fn bool_cast_to_bool_is_refused() {
    refused("const B: bool = true as bool;", "converts to nothing");
}

// I3: tryst.md 7, "Passing `a[i..j]` straight to a call borrows it for
// that call, `let` or `inout`, as passing a field does".
#[test]
fn a_slice_of_a_mutable_place_is_passed_inout() {
    let f = "fn clear(inout s: [Word]) { s[0] = 0; }\n";
    checked(&format!("{f}fn main() {{ let mut a = [1, 2, 3]; clear(inout a[1..3]); }}"));
    refused(
        &format!("{f}fn main() {{ let a = [1, 2, 3]; clear(inout a[1..3]); }}"),
        "`a` is not mutable",
    );
}

// I4 (pending the owner's ruling): tryst.md 5's own example,
// `let y: Word;  // declared; assigned before it is read`, as Rust has it.
#[test]
fn a_declared_let_is_assigned_later() {
    checked("fn main() -> Word { let y: Word; y = 3; y }");
}

// Fix round 1: the review's minors and R32.

#[test]
fn moving_out_by_index_is_refused() {
    // M1 (R33): no move out of an array element, as Rust's E0508.
    let s = "struct S { x: Word }\n";
    refused(
        &format!("{s}fn f(sink a: [S; 2]) -> S {{ a[0] }}"),
        "out of an array or slice by index",
    );
    refused(&format!("{s}fn f(sink a: [S; 2]) {{ let b = a[1]; }}"), "by index");
    refused(&format!("{s}fn g(sink s: S) {{}}\nfn f(sink a: [S; 2]) {{ g(a[1]); }}"), "by index");
    refused(
        &format!("{s}fn f(sink a: [S; 2], c: bool) -> S {{ if c {{ a[0] }} else {{ a[1] }} }}"),
        "by index",
    );
    // Reading through the element, or borrowing it, is fine.
    checked(&format!(
        "{s}fn h(s: S) -> Word {{ s.x }}\nfn f(sink a: [S; 2]) -> Word {{ h(a[0]) + a[1].x }}"
    ));
    checked("fn f(sink a: [Word; 2]) -> Word { let b = a[0]; b }");
    // Matching an element of an owned array cannot move out of it either.
    let t = checked(&format!(
        "{s}enum E {{ V(S) }}\nfn f(sink a: [E; 2]) -> Word {{ match a[0] {{ E::V(s) => s.x }} }}"
    ));
    let i = t.program.locals.iter().position(|l| l.name == "s").unwrap();
    assert_eq!(
        t.locals[i].kind,
        detrytus_tryst::check::LocalKind::Pattern(detrytus_tryst::check::Hold::Shared)
    );
}

#[test]
fn assert_eq_is_symmetric() {
    // M3: a literal takes the other side's type on either side.
    checked("fn f(t: Tryte) { assert_eq(1, t); assert_eq(t, 1); }");
}

#[test]
fn a_pattern_cannot_bind_a_slice() {
    // M4 (R33): slices stay in R18's positions.
    refused(
        "fn f(v: [Word]) -> Word { match v { w => w.len() } }",
        "a slice cannot be bound by a pattern",
    );
}

#[test]
fn a_type_larger_than_a_word_counts_is_refused() {
    // M5: a size is a `Word`.
    refused("fn f(a: [[Word; 3812798742493]; 3812798742493]) {}", "larger than a word can count");
    refused(
        "struct S { a: [Tryte; 3812798742493] }\nfn f(a: [S; 3]) {}",
        "larger than a word can count",
    );
    refused(
        "struct S { a: [Tryte; 3812798742493], b: [Tryte; 3812798742493], c: Tryte, d: Tryte }",
        "larger than a word can count",
    );
    refused("fn f() { let a = [[0; 3812798742493]; 3]; }", "larger than a word can count");
    checked("fn f(a: [Tryte; 3812798742493]) {}");
}

#[test]
fn float_constants_are_literals() {
    // R32: a Float const or static is a float literal or its negation.
    checked(
        "const F: Float = 1.5;\nconst G: Float = -0.25;\nstatic S: Float = -2.0;\nfn f() -> Float { F + G + S }",
    );
    refused("const F: Float = 1.5 + 1.0;", "not supported in stage 1");
    refused("static S: Float = 1.5 * 2.0;", "not supported in stage 1");
    refused("const F: Float = 1.5;\nconst N: Word = F as Word;", "not supported in stage 1");
    refused(
        "const F: Float = 1.5;\nfn f(x: Float) -> Word { match x { F => 1, _ => 0 } }",
        "a Float constant cannot be a pattern",
    );
    // Where it is used, not where it is declared.
    refused("const F: Float = 1.5;\nconst A: Word = F as Word;", "main.tst:2: computing a `Float`");
}

#[test]
fn a_declared_let_takes_only_a_plain_assignment() {
    // I4 (R33): `=` only; compound assignment and `inout` still need `mut`.
    refused("fn main() { let y: Word; y += 1; }", "declare it `let mut y`");
    refused(
        "fn f(inout x: Word) {}\nfn main() { let y: Word; f(inout y); }",
        "declare it `let mut y`",
    );
    refused("fn main() { let y = 1; y = 3; }", "declare it `let mut y`");
}

#[test]
fn identity_casts_only_within_convertible_types() {
    // I2 and M2: a type to itself only where `as` converts at all.
    checked(
        "fn f(w: Word, x: Float, t: Trit, p: *const Word) { let a = w as Word; let b = x as Float; let c = t as Trit; let d = p as *const Word; }",
    );
    refused("struct S {}\nfn f(s: S) -> S { s as S }", "cannot convert `S` to `S`");
    refused("fn f(a: [Word; 2]) -> [Word; 2] { a as [Word; 2] }", "cannot convert");
}

#[test]
fn sink_self_receiver_by_index_is_refused() {
    refused(
        "struct P { x: Word }\nimpl P { fn into_x(sink self) -> Word { self.x } }\n\
             fn main() -> Word { let a = [P { x: 1 }]; a[0].into_x() }",
        "moved out of an array",
    );
}

/// `break` and `continue` in a `while` condition are refused, as Rust
/// refuses them (E0590): which loop they would leave is not plain. In a
/// loop inside the condition they are that loop's, and fine.
#[test]
fn break_in_a_while_condition_is_refused() {
    let msg = "in the condition of a `while`";
    refused("fn main() { loop { while { break; true } {} } }", msg);
    refused("fn main() { loop { while { continue; true } {} } }", msg);
    refused("fn main() { while (break) {} }", msg);
    checked("fn main() { while { loop { break; } true } { break; } }");
    checked("fn main() { loop { while true { break; } break; } }");
}

// --- `Sync`, `addr` and `const fn` (sections 22 and 23) -----------------------

const SYNC: &str = "a static shared between threads must be Sync";

#[test]
fn a_static_cell_is_not_sync() {
    refused("static C: UnsafeCell[Word] = UnsafeCell::new(0);", SYNC);
    refused(
        "static C: UnsafeCell[Word] = UnsafeCell::new(0);",
        "`C` is `UnsafeCell[Word]`, which is not",
    );
    // A `static mut` is the program's to answer for (section 9).
    checked("static mut C: UnsafeCell[Word] = UnsafeCell::new(0);");
}

#[test]
fn a_raw_pointer_in_a_static_needs_the_marker() {
    let shared = "struct Shared { p: *mut Word }\n";
    let s = "static S: Shared = Shared { p: 0 as *mut Word };";
    refused(&format!("{shared}{s}"), "`S` is `Shared`, which holds `*mut Word`");
    checked(&format!("{shared}unsafe impl Sync for Shared {{}}\n{s}"));
    refused("static P: *const Word = 0 as *const Word;", SYNC);
}

#[test]
fn sync_is_looked_for_through_fields_and_type_arguments() {
    // Through an enum's variant, an array, a generic struct's argument
    // and a nested struct.
    refused("enum E { A(*const Word), B }\nstatic X: E = E::B;", "which holds `*const Word`");
    refused(
        "static X: [UnsafeCell[Word]; 2] = [UnsafeCell::new(1), UnsafeCell::new(2)];",
        "which holds `UnsafeCell[Word]`",
    );
    refused("static X: Option[*mut Word] = None;", "which holds `*mut Word`");
    refused(
        "struct In { c: UnsafeCell[Word] }\nstruct Out { i: In }\nstatic X: Out = Out { i: In { c: UnsafeCell::new(0) } };",
        "`X` is `Out`, which holds `UnsafeCell[Word]`",
    );
    // A type argument the fields do not use still counts.
    refused(
        "struct Tag[T] { n: Word }\nstatic X: Tag[*mut Word] = Tag { n: 0 };",
        "which holds `*mut Word`",
    );
}

#[test]
fn the_search_stops_at_a_marked_type() {
    // Ruling I: `AtomicWord` is marked, so a struct holding one is Sync.
    checked("static A: AtomicWord = AtomicWord::new(0);");
    checked(
        "struct Counter { hits: AtomicWord }\nstatic H: Counter = Counter { hits: AtomicWord::new(0) };",
    );
    checked(
        "struct Slot { cell: UnsafeCell[Word] }\nunsafe impl Sync for Slot {}\nstruct Wrap { s: Slot }\nstatic W: Wrap = Wrap { s: Slot { cell: UnsafeCell::new(0) } };",
    );
    checked(
        "struct Shared[T] { p: *mut T }\nunsafe impl[T] Sync for Shared[T] {}\nstatic S: Shared[Word] = Shared { p: 0 as *mut Word };",
    );
}

#[test]
fn the_address_of_a_place_needs_unsafe_and_a_place() {
    refused("fn f() { let x = 1; let p = builtin::addr(x); }", "`builtin::addr` needs `unsafe`");
    refused(
        "fn f() { let mut x = 1; let p = builtin::addr_mut(x); }",
        "`builtin::addr_mut` needs `unsafe`",
    );
    refused(
        "fn f() { let x = 1; let p = unsafe { builtin::addr_mut(x) }; }",
        "`x` is not mutable, so it cannot be given to `builtin::addr_mut`: declare it `let mut x`",
    );
    refused(
        "static K: Word = 1;\nfn f() { let p = unsafe { builtin::addr_mut(K) }; }",
        "`K` is an immutable static, so it cannot be given to `builtin::addr_mut`",
    );
    refused(
        "fn f(a: [Word; 2]) { let p = unsafe { builtin::addr_mut(a[0]) }; }",
        "`a` is not mutable",
    );
    refused("fn f() { let p = unsafe { builtin::addr(1 + 2) }; }", "`builtin::addr` takes a place");
    refused(
        "fn f(s: [Word]) { let p = unsafe { builtin::addr(s) }; }",
        "`builtin::addr` cannot take a slice",
    );
    refused("fn f() { let x = 1; let p = unsafe { builtin::addr(x, x) }; }", "takes 1 argument");
}

#[test]
fn the_address_has_the_place_s_type() {
    let t = checked(
        "struct P { a: Tryte }
fn f() -> Tryte { let mut p = P { a: 1 }; unsafe { let q: *mut Tryte = builtin::addr_mut(p.a); let r: *const P = builtin::addr(p); *q } }",
    );
    let _ = t;
    refused(
        "fn f() { let x = 1; let q: *mut Word = unsafe { builtin::addr(x) }; }",
        "expected `*mut Word`, found `*const Word`",
    );
}

#[test]
fn a_const_fn_body_is_one_literal() {
    let p = "struct P { a: Word, b: Word }\n";
    checked(&format!("{p}const fn mk(a: Word) -> P {{ P {{ a: a, b: 3 }} }}"));
    refused("const fn one() -> Word { 1 }", "a `const fn`'s body is one struct or enum literal");
    refused(
        &format!("{p}const fn mk(a: Word) -> P {{ let b = a; P {{ a: b, b: 3 }} }}"),
        "a `const fn`'s body is one struct or enum literal",
    );
    refused(
        &format!("{p}const fn mk(a: Word) -> P {{ P {{ a: a + 1, b: 3 }} }}"),
        "a field of a `const fn`'s literal is a constant, a parameter or a call of a `const fn`",
    );
    refused(
        &format!(
            "{p}fn two() -> Word {{ 2 }}\nconst fn mk(a: Word) -> P {{ P {{ a: a, b: two() }} }}"
        ),
        "a field of a `const fn`'s literal is a constant, a parameter or a call of a `const fn`",
    );
    // An enum's variant, with values or none.
    checked(
        "enum E { A(Word), B }\nconst fn a(w: Word) -> E { E::A(w) }\nconst fn b() -> E { E::B }",
    );
}

#[test]
fn a_static_calls_only_const_fns_with_constants() {
    let p = "struct P { a: Word }\n";
    checked(&format!("{p}const fn mk(a: Word) -> P {{ P {{ a: a }} }}\nstatic S: P = mk(1 + 2);"));
    refused(
        &format!("{p}fn mk(a: Word) -> P {{ P {{ a: a }} }}\nstatic S: P = mk(1);"),
        "this is not a constant expression",
    );
    refused(
        &format!(
            "{p}const fn mk(a: Word) -> P {{ P {{ a: a }} }}\nstatic K: Word = 1;\nstatic S: P = mk(K);"
        ),
        "`K` is not a constant",
    );
}
