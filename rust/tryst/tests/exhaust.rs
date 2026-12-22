//! Match exhaustiveness (docs/tryst.md section 5). Each test writes a
//! small program to a temp dir, loads and checks it, then checks its
//! matches.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use detrytus_tryst::check::check;
use detrytus_tryst::exhaust::check_matches;
use detrytus_tryst::load;

mod common;
use common::exit;

static COUNT: AtomicUsize = AtomicUsize::new(0);

fn project(src: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "detrytus-tryst-exhaust-{}-{}",
        std::process::id(),
        COUNT.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("main.tst"), src).unwrap();
    dir.join("main.tst")
}

/// The match check's result: its warnings, or the error as printed.
fn run(src: &str) -> Result<Vec<String>, String> {
    let root = project(src);
    let loaded = load(&root);
    std::fs::remove_dir_all(root.parent().unwrap()).unwrap();
    let p = loaded.unwrap_or_else(|e| panic!("not resolved: {e}"));
    let t = check(p).unwrap_or_else(|e| panic!("not checked: {e}"));
    check_matches(&t).map_err(|e| e.to_string())
}

/// Accepted, with no warnings.
fn ok(src: &str) {
    match run(src) {
        Ok(w) => assert!(w.is_empty(), "unexpected warnings: {w:?}\n{src}"),
        Err(e) => panic!("refused: {e}\n{src}"),
    }
}

fn refused(src: &str, msg: &str) {
    match run(src) {
        Ok(_) => panic!("accepted, but should be refused with {msg:?}:\n{src}"),
        Err(e) => assert!(e.contains(msg), "error {e:?} does not say {msg:?}"),
    }
}

fn warns(src: &str, msg: &str) -> Vec<String> {
    match run(src) {
        Ok(w) => {
            assert!(w.iter().any(|x| x.contains(msg)), "{w:?} does not say {msg:?}");
            w
        }
        Err(e) => panic!("refused: {e}\n{src}"),
    }
}

#[test]
fn trit_needs_three() {
    ok("fn f(t: Trit) -> Word { match t { Trit::Neg => -1, Trit::Zero => 0, Trit::Pos => 1 } }");
    refused(
        "fn f(t: Trit) -> Word { match t { Trit::Neg => -1, Trit::Pos => 1 } }",
        "Trit::Zero not covered",
    );
    refused("fn f(t: Trit) -> Word { match t { Trit::Zero => 0 } }", "Trit::Neg not covered");
    ok("fn f(t: Trit) -> Word { match t { Trit::Zero => 0, _ => 1 } }");
}

#[test]
fn bool_needs_two() {
    ok("fn f(b: bool) -> Word { match b { true => 1, false => 0 } }");
    refused("fn f(b: bool) -> Word { match b { true => 1 } }", "false not covered");
    refused("fn f(b: bool) -> Word { match b { false => 1 } }", "true not covered");
    ok("fn f(b: bool) -> Word { match b { true => 1, _ => 0 } }");
}

const SHAPES: &str = "enum Shape { Dot, Circle(Word), Ring { r: Word, w: Word } }\n";

#[test]
fn enum_needs_every_variant() {
    ok(&format!(
        "{SHAPES}fn f(s: Shape) -> Word {{ match s {{ Shape::Dot => 0, Shape::Circle(r) => r, \
         Shape::Ring {{ r, .. }} => r }} }}"
    ));
    refused(
        &format!(
            "{SHAPES}fn f(s: Shape) -> Word {{ match s {{ Shape::Dot => 0, Shape::Circle(r) => r }} }}"
        ),
        "Shape::Ring { .. } not covered",
    );
    refused(
        &format!(
            "{SHAPES}fn f(s: Shape) -> Word {{ match s {{ Shape::Dot => 0, Shape::Ring {{ r, .. }} => r }} }}"
        ),
        "Shape::Circle(..) not covered",
    );
    refused(
        &format!(
            "{SHAPES}fn f(s: Shape) -> Word {{ match s {{ Shape::Circle(r) => r, Shape::Ring {{ r, .. }} => r }} }}"
        ),
        "Shape::Dot not covered",
    );
}

const OPT: &str = "enum Opt { Some(Trit), None }\n";

#[test]
fn nested_enum() {
    ok(&format!(
        "{OPT}fn f(o: Opt) -> Word {{ match o {{ Opt::Some(Trit::Neg) => -1, \
         Opt::Some(Trit::Zero) => 0, Opt::Some(Trit::Pos) => 1, Opt::None => 2 }} }}"
    ));
    refused(
        &format!(
            "{OPT}fn f(o: Opt) -> Word {{ match o {{ Opt::Some(Trit::Neg) => -1, \
             Opt::Some(Trit::Pos) => 1, Opt::None => 2 }} }}"
        ),
        "Opt::Some(Trit::Zero) not covered",
    );
    // A wildcard inside covers the rest of that variant only.
    refused(
        &format!("{OPT}fn f(o: Opt) -> Word {{ match o {{ Opt::Some(_) => 1 }} }}"),
        "Opt::None not covered",
    );
    // Through a struct, and two columns.
    refused(
        "struct P { a: bool, b: Trit }\n\
         fn f(p: P) -> Word { match p { P { a: true, .. } => 1, P { b: Trit::Neg, .. } => 2, \
         P { a: false, b: Trit::Pos } => 3 } }",
        "P { a: false, b: Trit::Zero } not covered",
    );
}

#[test]
fn integer_needs_wildcard() {
    refused(
        "fn f(w: Word) -> Word { match w { 1 => 1, 2 => 2 } }",
        "Word values not covered: add `_`",
    );
    refused(
        "fn f(w: Tryte) -> Word { match w { 1..=5 => 1 } }",
        "Tryte values not covered: add `_`",
    );
    refused("fn f(w: DWord) -> Word { match w { 0 => 1 } }", "DWord values not covered: add `_`");
    ok("fn f(w: Word) -> Word { match w { 1 => 1, _ => 2 } }");
    ok("fn f(w: Word) -> Word { match w { 1 => 1, x => x } }");
    ok("fn f(w: Word) -> Word { match w { 'a' => 1, 'b'..='z' => 2, _ => 3 } }");
    // Under an enum the hole is named with `_`.
    refused(
        "enum E { A(Word), B }\nfn f(e: E) -> Word { match e { E::A(1) => 1, E::B => 2 } }",
        "E::A(-3812798742493..=0) not covered",
    );
}

#[test]
fn ranges_that_cover_the_type_are_exhaustive() {
    // Tryte is +-9841.
    ok("fn f(t: Tryte) -> Word { match t { -9841..=-1 => 1, 0 => 2, 1..=9841 => 3 } }");
    refused(
        "fn f(t: Tryte) -> Word { match t { -9841..=-1 => 1, 1..=9841 => 3 } }",
        "Tryte values not covered",
    );
    refused(
        "fn f(t: Tryte) -> Word { match t { -9841..=-1 => 1, 0 => 2, 1..=9840 => 3 } }",
        "Tryte values not covered",
    );
    ok("fn f(w: Word) -> Word { match w { -3812798742493..=0 => 1, 1..=3812798742493 => 2 } }");
}

#[test]
fn unreachable_arm_warns() {
    let w = warns(
        "fn f(w: Word) -> Word {\n    match w {\n        _ => 0,\n        1 => 1,\n    }\n}",
        "unreachable",
    );
    assert_eq!(w.len(), 1);
    assert!(w[0].contains("main.tst:4: warning: "), "{}", w[0]);
    warns(
        "fn f(t: Trit) -> Word { match t { Trit::Neg => 0, Trit::Neg => 1, _ => 2 } }",
        "unreachable",
    );
    // Covered by earlier ranges.
    warns("fn f(w: Word) -> Word { match w { 1..=9 => 0, 3..=4 => 1, _ => 2 } }", "unreachable");
    // A wildcard after every case is itself unreachable.
    warns("fn f(b: bool) -> Word { match b { true => 0, false => 1, _ => 2 } }", "unreachable");
    // Not unreachable: partly new.
    ok("fn f(w: Word) -> Word { match w { 1..=5 => 0, 3..=9 => 1, _ => 2 } }");
}

#[test]
fn or_patterns_cover() {
    ok("fn f(t: Trit) -> Word { match t { Trit::Neg | Trit::Pos => 1, Trit::Zero => 0 } }");
    refused(
        "fn f(t: Trit) -> Word { match t { Trit::Neg | Trit::Pos => 1 } }",
        "Trit::Zero not covered",
    );
    ok(&format!(
        "{OPT}fn f(o: Opt) -> Word {{ match o {{ Opt::Some(Trit::Neg | Trit::Zero) => 1, \
         Opt::Some(Trit::Pos) | Opt::None => 2 }} }}"
    ));
    warns(
        "fn f(t: Trit) -> Word { match t { Trit::Neg | Trit::Zero | Trit::Pos => 1, Trit::Zero => 0 } }",
        "unreachable",
    );
}

#[test]
fn constants_and_unit_variants_by_name() {
    ok("const A: Word = 3;\nfn f(w: Word) -> Word { match w { A => 1, _ => 0 } }");
    refused("const A: Word = 3;\nfn f(w: Word) -> Word { match w { A => 1 } }", "add `_`");
    warns(
        "const A: Word = 3;\nfn f(w: Word) -> Word { match w { 3 => 1, A => 2, _ => 0 } }",
        "unreachable",
    );
    ok("const T: bool = true;\nfn f(b: bool) -> Word { match b { T => 1, false => 0 } }");
    refused(
        "const T: bool = true;\nfn f(b: bool) -> Word { match b { T => 1 } }",
        "false not covered",
    );
    // A name that is a unit variant in scope matches it; it is no wildcard.
    let e = "enum C { Red, Green }\nuse C::Red;\n";
    refused(&format!("{e}fn f(c: C) -> Word {{ match c {{ Red => 1 }} }}"), "C::Green not covered");
    ok(&format!("{e}fn f(c: C) -> Word {{ match c {{ Red => 1, other => 2 }} }}"));
}

#[test]
fn finds_matches_everywhere() {
    let bad = "match t { Trit::Neg => 1 }";
    let r = "Trit::Zero not covered";
    refused(
        &format!(
            "fn f(t: Trit) -> Word {{ if true {{ 1 }} else if false {{ 2 }} else {{ {bad} }} }}"
        ),
        r,
    );
    refused(&format!("fn f(t: Trit) -> Word {{ let x = {bad}; x }}"), r);
    refused(&format!("fn f(t: Trit) {{ while true {{ {bad}; }} }}"), r);
    refused(&format!("fn f(t: Trit, u: Trit) -> Word {{ match u {{ _ => {bad} }} }}"), r);
    refused(&format!("fn f(t: Trit) -> Word {{ unsafe {{ {bad} }} }}"), r);
    refused(
        &format!("struct S {{ a: Word }}\nimpl S {{ fn m(self, t: Trit) -> Word {{ {bad} }} }}"),
        r,
    );
    refused(&format!("fn f(t: Trit) -> Word {{ 1 + ({bad}) }}"), r);
    // The error names the match's line.
    let e = run("fn f(t: Trit) -> Word {\n\n    match t { Trit::Neg => 1 }\n}").unwrap_err();
    assert!(e.contains("main.tst:3: "), "{e}");
}

#[test]
fn long_else_if_chain_and_wide_struct() {
    // The else-if chain is a list: a long one is no deep recursion.
    let mut src = String::from("fn f(w: Word, t: Trit) -> Word {\n if w == 0 { 0 }");
    for i in 1..3000 {
        src.push_str(&format!(" else if w == {i} {{ {i} }}"));
    }
    src.push_str(" else { match t { Trit::Neg => 1, Trit::Zero => 2, Trit::Pos => 3 } }\n}");
    ok(&src);
    // Many columns, all wildcards but one.
    let n = 4000;
    let fields: String = (0..n).map(|i| format!("f{i}: Trit, ")).collect();
    let src = format!(
        "struct W {{ {fields} }}\nfn f(w: W) -> Word {{ match w {{ W {{ f{}: Trit::Neg, .. }} => 1, _ => 2 }} }}",
        n - 1
    );
    ok(&src);
}

#[test]
fn or_pattern_behind_a_wildcard_column() {
    // Columns nobody looks at are dropped; the alternatives behind them
    // must still count.
    ok(
        "enum E { M(bool, Trit) }\nfn f(p: E) -> Word { match p { E::M(_, Trit::Neg | Trit::Zero) => 0, E::M(_, Trit::Pos) => 1 } }",
    );
    ok("enum E { M(Word, bool) }\nfn f(p: E) -> Word { match p { E::M(n, true | false) => n } }");
    ok(
        "struct P { a: bool, b: Trit }\nfn f(p: P) -> Word { match p { P { a: _, b: Trit::Neg | Trit::Zero } => 0, P { b: Trit::Pos, .. } => 1 } }",
    );
    warns(
        "enum E { M(bool, Trit) }\nfn f(p: E) -> Word { match p { E::M(_, Trit::Neg | Trit::Zero) => 0, E::M(_, Trit::Pos) => 1, E::M(_, Trit::Neg) => 2 } }",
        "main.tst:2: warning: this arm is unreachable",
    );
}

#[test]
fn witnesses_keep_irrelevant_fields_open() {
    // `b` plays no part in what is missing.
    refused(
        "struct P { a: Word, b: bool }\nfn f(p: P) -> Word { match p { P { a: 0, b } => 0 } }",
        "P { a: -3812798742493..=-1, .. } not covered",
    );
    // A match with no arms names a first case at the top only.
    refused("fn f(t: Trit) -> Word { match t {} }", "Trit::Neg not covered");
}

#[test]
fn empty_enum_match_is_exhaustive() {
    ok("enum N {}\nfn f(n: N) -> Word { match n {} }");
}

#[test]
fn partly_covered_integer_shows_its_range() {
    refused(
        "enum E { A(Word), B }\nfn f(e: E) -> Word { match e { E::A(1) => 1, E::B => 2 } }",
        "E::A(-3812798742493..=0) not covered",
    );
    refused(
        "enum E { A(Tryte), B }\nfn f(e: E) -> Word { match e { E::A(-9841..=9840) => 1, E::B => 2 } }",
        "E::A(9841) not covered",
    );
}

// --- generic enums and tuples (stage 2) -------------------------------------------

#[test]
fn a_generic_enum_is_matched_at_its_type_arguments() {
    // `Option[Trit]`'s `Some` carries a Trit, so its three values count.
    let some = "Some(Trit::Neg) => 1, Some(Trit::Pos) => 2";
    refused(
        &format!("fn f(o: Option[Trit]) -> Word {{ match o {{ {some}, None => 0 }} }}"),
        "Some(Trit::Zero) not covered",
    );
    ok(&format!(
        "fn f(o: Option[Trit]) -> Word {{ match o {{ {some}, Some(Trit::Zero) => 3, None => 0 }} }}"
    ));
    refused(
        "fn f(r: Result[bool, Trit]) -> Word { match r { Ok(true) => 1, Err(_) => 2 } }",
        "Ok(false) not covered",
    );
    refused("fn f(o: Option[bool]) -> Word { match o { Some(_) => 1 } }", "None not covered");
    // A program's own generic enum and struct, at their arguments.
    refused(
        "enum Two[A, B] { L(A), R(B) }
fn f(t: Two[Word, bool]) -> Word { match t { Two::L(_) => 0, Two::R(true) => 1 } }",
        "Two::R(false) not covered",
    );
    refused(
        "struct P[T] { v: T }
fn f(p: P[bool]) -> Word { match p { P { v: true } => 1 } }",
        "P { v: false } not covered",
    );
    // Inside a generic body a parameter's values are not known: only `_`
    // or a binding covers them.
    ok("fn f[T](o: Option[T]) -> Word { match o { Some(_) => 1, None => 0 } }");
}

#[test]
fn tuple_patterns_are_checked_for_coverage() {
    refused(
        "fn f(a: bool, b: bool) -> Word { match (a, b) { (true, _) => 1, (false, true) => 2 } }",
        "(false, false) not covered",
    );
    ok("fn f(a: bool, b: bool) -> Word { match (a, b) { (true, _) => 1, (false, _) => 2 } }");
    // `..` stands for the elements it leaves out.
    ok("fn f(t: (bool, Word, Trit)) -> Word { match t { (true, ..) => 1, (false, ..) => 2 } }");
    refused(
        "fn f(t: (bool, Word, Trit)) -> Word { match t { (true, ..) => 1 } }",
        "(false, _, _) not covered",
    );
    // Tuples nest in variants and the other way round.
    refused(
        "fn f(o: Option[(bool, Trit)]) -> Word {
    match o { Some((true, _)) => 1, Some((false, Trit::Neg)) => 2, None => 0, Some((_, Trit::Pos)) => 3 }
}",
        "Some((false, Trit::Zero)) not covered",
    );
    let w = warns(
        "fn f(t: (bool, bool)) -> Word { match t { (_, _) => 1, (true, true) => 2 } }",
        "this arm is unreachable",
    );
    assert_eq!(w.len(), 1, "{w:?}");
}

#[test]
fn a_let_pattern_must_match_every_value() {
    ok("fn f(t: (Word, (bool, Trit))) -> Word { let (a, (b, c)) = t; a }");
    refused(
        "fn f(t: (Word, bool)) -> Word { let (a, true) = t; a }",
        "a `let` pattern must match every value: (_, false) is not covered",
    );
}

#[test]
fn a_trait_default_body_is_checked_generically() {
    // The default body is checked once, in the trait's `Self`, whether or
    // not any impl uses it.
    refused(
        "trait Pick { fn on(self) -> bool; fn pick(self) -> Word { match self.on() { true => 1 } } }",
        "false not covered",
    );
    refused(
        "trait Wrap { fn get(self) -> Option[Self]; fn at(self) -> Word { match self.get() { Some(_) => 1 } } }",
        "None not covered",
    );
    ok(
        "trait Pick { fn on(self) -> bool; fn pick(self) -> Word { match self.on() { true => 1, false => 0 } } }",
    );
}

/// A match that covers every variant reached through an associated
/// type is exhaustive, as the same match on the type itself is (#212).
#[test]
fn a_match_through_an_associated_type_field_covers_its_variants() {
    let src = "
        enum E { A, B, C }
        trait Tr { type K; }
        struct S {}
        impl Tr for S { type K = E; }
        struct W[T: Tr] { k: T::K, n: Word }
        fn f(w: W[S]) -> Word {
            match w {
                W { k: E::A, n: _ } => 1,
                W { k: E::B, n: _ } => 2,
                W { k: E::C, n: _ } => 3,
            }
        }
        fn main() -> Word { f(W { k: E::C, n: 0 }) }";
    assert_eq!(exit(src), 3);
}

/// One that leaves a value of the associated type out is still refused,
/// and the value left out is named as the type its own `impl` gives, not
/// another's.
#[test]
fn a_match_through_an_associated_type_field_still_names_what_it_misses() {
    let head = "
        enum E { A, B, C }
        trait Tr { type K; }
        struct S {}
        struct U {}
        impl Tr for S { type K = E; }
        impl Tr for U { type K = bool; }
        struct W[T: Tr] { k: T::K, n: Word }
";
    refused(
        &format!(
            "{head}fn f(w: W[S]) -> Word {{
                match w {{ W {{ k: E::A, n: _ }} => 1, W {{ k: E::B, n: _ }} => 2 }}
            }}"
        ),
        "W { k: E::C, .. } not covered",
    );
    refused(
        &format!("{head}fn f(w: W[U]) -> Word {{ match w {{ W {{ k: true, n: _ }} => 1 }} }}"),
        "W { k: false, .. } not covered",
    );
    ok(&format!(
        "{head}fn f(w: W[U]) -> Word {{ match w {{ W {{ k: true, n: _ }} => 1, W {{ k: false, n: _ }} => 0 }} }}"
    ));
}
