//! `let P = e else { .. };` (docs/tryst.md section 18) and `let` with any
//! pattern (section 16), compiled and run or refused: what is bound and for
//! how long, what is dropped where the pattern does not match, and how the
//! `else` block may leave.

mod common;

use common::*;

const PRE: &str = "
struct Point { x: Word, y: Word }
enum E { A, B(Word), C { v: Word, s: Point } }
const LIMIT: Word = 7;
fn point(x: Word, y: Word) -> Point { Point { x: x, y: y } }
fn sign(k: Word) -> Trit { if k > 0 { Trit::Pos } else if k < 0 { Trit::Neg } else { Trit::Zero } }
fn some(k: Word) -> Option[Word] { if k > 0 { Some(k) } else { None } }
fn ok(k: Word) -> Result[Word, Word] { if k > 0 { Ok(k) } else { Err(-k) } }
fn e(k: Word) -> E {
    if k == 0 { E::A } else if k == 1 { E::B(10) } else { E::C { v: k, s: Point { x: k, y: 2 * k } } }
}
";

/// What the function `f`, whose body is `body` and which takes `k`,
/// returns for each of `ks`, a run of its own each.
#[track_caller]
fn gives(body: &str, cases: &[(i64, i64)]) {
    for &(k, want) in cases {
        let src =
            format!("{PRE}fn f(k: Word) -> Word {{ {body} }}\nfn main() -> Word {{ f({k}) }}");
        assert_eq!(exit(&src), want, "f({k}) of {body}");
    }
}

fn main_of(body: &str) -> String {
    format!("{PRE}fn main() -> Word {{ let k = 1; {body} }}")
}

/// Helpers for the tests that watch drops.
const MORE: &str = "
struct Two { a: Noisy, b: Option[Noisy] }
fn eat(sink x: Noisy) {}
fn has(yes: bool, id: Word) -> Option[Noisy] { if yes { Some(n(id)) } else { None } }
fn either(yes: bool) -> Result[Noisy, Noisy] { if yes { Ok(n(1)) } else { Err(n(2)) } }
fn look(x: Noisy) -> Option[Word] { if x.id > 5 { Some(x.id) } else { None } }
";

// --- what is bound ------------------------------------------------------------

#[test]
fn the_names_are_bound_after_it() {
    gives("let Some(x) = some(k) else { return -1; }; x + 1", &[(4, 5), (0, -1)]);
    gives("let Ok(x) = ok(k) else { return -1; }; x * 2", &[(4, 8), (-3, -1)]);
    gives("let Err(x) = ok(k) else { return -1; }; x * 2", &[(4, -1), (-3, 6)]);
}

#[test]
fn a_struct_a_nested_pattern_and_alternatives() {
    gives(
        "let E::C { v, s: Point { x, .. } } = e(k) else { return -1; }; v * 100 + x",
        &[(3, 303), (1, -1), (0, -1)],
    );
    gives(
        "let E::B(v) | E::C { v, .. } = e(k) else { return -1; }; v",
        &[(3, 3), (1, 10), (0, -1)],
    );
    gives(
        "let (Some(x), true) = (some(k), k < 5) else { return -1; }; x",
        &[(3, 3), (6, -1), (0, -1)],
    );
    gives("let Point { x: 3, y } = point(k, 9) else { return -1; }; y", &[(3, 9), (4, -1)]);
}

#[test]
fn numbers_ranges_and_the_small_types() {
    gives("let 3 = k else { return -1; }; 1", &[(3, 1), (4, -1)]);
    gives("let -2..=2 = k else { return -1; }; 1", &[(-2, 1), (2, 1), (3, -1), (-3, -1)]);
    gives("let 1 | 5 = k else { return -1; }; 1", &[(1, 1), (5, 1), (3, -1)]);
    gives("let true = k > 2 else { return -1; }; 1", &[(3, 1), (2, -1)]);
    gives("let false = k > 2 else { return -1; }; 1", &[(3, -1), (2, 1)]);
    gives("let Trit::Pos = sign(k) else { return -1; }; 1", &[(3, 1), (0, -1), (-3, -1)]);
}

#[test]
fn an_earlier_name_is_hidden_after_it_and_not_in_the_else_block() {
    gives("let x = 70; let Some(x) = some(k) else { return x; }; x", &[(4, 4), (0, 70)]);
    // The value reads the old one too.
    gives("let x = k + 1; let Some(x) = some(x) else { return x; }; x", &[(4, 5), (-1, 0)]);
}

#[test]
fn a_lone_name_is_a_unit_variant_or_a_constant() {
    gives("let None = some(k) else { return -1; }; 5", &[(0, 5), (4, -1)]);
    gives("let LIMIT = k else { return -1; }; 5", &[(7, 5), (6, -1)]);
    gives("let E::A = e(k) else { return -1; }; 5", &[(0, 5), (1, -1)]);
}

#[test]
fn a_type_may_be_written() {
    gives("let Some(x): Option[Word] = some(k) else { return -1; }; x", &[(4, 4), (0, -1)]);
    // It is what the value is worked out for, as in any `let`.
    gives("let Some(3): Option[Tryte] = Some(3) else { return -1; }; 1", &[(0, 1)]);
}

#[test]
fn a_plain_let_stays_one() {
    gives("let x = if k > 0 { 1 } else { 2 }; x", &[(1, 1), (0, 2)]);
    gives("let x = if let Some(y) = some(k) { y } else { 2 }; x", &[(9, 9), (0, 2)]);
    // Without an `else` a lone name is a new local, whatever else has it.
    gives("let LIMIT = k; LIMIT", &[(3, 3)]);
    gives("let None = k; None", &[(3, 3)]);
}

#[test]
fn a_let_takes_any_pattern_that_matches_every_value() {
    gives("let p = Point { x: k, y: 2 }; let Point { x, y } = p; x * 10 + y", &[(3, 32)]);
    gives("let Point { x, .. } = Point { x: k, y: 2 }; x", &[(3, 3)]);
    gives("let Point { x: a, y: _ } = Point { x: k, y: 2 }; a", &[(3, 3)]);
    let src = format!(
        "{PRE}struct One {{ v: Word }}
        enum Only {{ It(Word) }}
        fn main() -> Word {{
            let One {{ v }} = One {{ v: 4 }};
            let Only::It(w) = Only::It(5);
            let _ = 6;
            v * 10 + w
        }}"
    );
    assert_eq!(exit(&src), 45);
}

// --- how the else block leaves ------------------------------------------------

#[test]
fn it_may_break_and_continue() {
    gives(
        "let mut t = 0; for i in 0..6 {
            let 1 | 2 | 4 = i else { if i == 5 { break; } continue; };
            t = t * 10 + i;
        } t",
        &[(0, 124)],
    );
    // An `else` that both ways of an `if` leave.
    gives(
        "let mut t = 0; let mut i = k; loop {
            i -= 1;
            let Some(x) = some(i) else { if t > 5 { return t; } else { break; } };
            t += x;
        } -t",
        &[(4, 6), (3, -3)],
    );
}

#[test]
fn it_may_panic_or_never_end() {
    let src = main_of("let Some(x) = some(k - 1) else { panic(\"none here\") }; x");
    let (code, text) = run(&src);
    assert!(code != 0 && text.contains("none here"), "{code} {text}");
    // With a `;` after it, which such a block may have.
    let src = main_of("let Some(x) = some(k) else { panic(\"none here\"); }; x");
    assert_eq!(exit(&src), 1);
    let forever = main_of("let Some(x) = some(k - 1) else { loop {} }; x");
    let steps = matches!(stop(&forever), detrytus_core::Outcome::StepLimit);
    assert!(steps, "{:?}", stop(&forever));
    let forever = main_of("let Some(x) = some(k) else { loop {} }; x + 1");
    assert_eq!(exit(&forever), 2);
}

/// A build without debug asserts takes them out of the block too.
#[test]
fn a_debug_assert_in_the_else_block() {
    gives("let Some(x) = some(k) else { debug_assert(k > 0); return 3; }; x", &[(0, 3)]);
}

#[test]
fn a_question_mark_in_the_value_and_in_the_else_block() {
    let src = |a: i64, b: i64| {
        format!(
            "{PRE}fn f(a: Word, b: Word) -> Option[Word] {{
                let 1..=9 = some(a)? else {{ return Some(some(b)? + 100); }};
                Some(a)
            }}
            fn main() -> Word {{ match f({a}, {b}) {{ Some(x) => x, None => -1 }} }}"
        )
    };
    assert_eq!(exit(&src(4, 0)), 4);
    assert_eq!(exit(&src(0, 1)), -1);
    assert_eq!(exit(&src(20, 5)), 105);
    assert_eq!(exit(&src(20, 0)), -1);
}

#[test]
fn many_after_each_other_and_inside_each_other() {
    // Each is a statement, so a run of them is no deeper than one.
    let mut run = String::from("let x = k;");
    for _ in 0..600 {
        run.push_str("let Some(x) = some(x) else { return -1; };");
    }
    let src = format!("{PRE}fn f(k: Word) -> Word {{ {run} x }}\nfn main() -> Word {{ f(5) }}");
    assert_eq!(exit(&src), 5);
    // One in another's `else` is as deep as any block in a block.
    let nested = |deep: usize| {
        let open = "let Some(x) = some(k) else {".repeat(deep);
        let close = "return x; };".repeat(deep - 1);
        format!(
            "{PRE}fn f(k: Word) -> Word {{ {open} return -1; }}; {close} x }}\nfn main() -> Word {{ f(5) }}"
        )
    };
    assert_eq!(exit(&nested(60)), 5);
    says(&nested(3000), "nested too deeply");
}

// --- places: moves, views and drops -------------------------------------------

#[test]
fn an_inout_place_is_written_through() {
    let src = format!(
        "{PRE}fn bump(inout o: Option[Word]) -> Word {{
            let Some(x) = o else {{ return -1; }};
            x += 1;
            x
        }}
        fn main() -> Word {{
            let mut a = some(4);
            let r = bump(inout a);
            let mut b = some(0);
            let s = bump(inout b);
            match a {{ Some(x) => x * 100 + r * 10 + s, None => 0 }}
        }}"
    );
    assert_eq!(exit(&src), 549);
}

#[test]
fn a_borrowed_place_is_viewed_to_the_end_of_the_block() {
    let pre = "fn len(o: Option[String]) -> Word {
            let Some(s) = o else { return -1; };
            let n = s.len();
            n * 10 + s.len()
        }";
    let src =
        format!("{pre}fn main() -> Word {{ len(Some(String::of(\"abc\"))) * 100 + len(None) }}");
    assert_eq!(exit(&src), 3299);
    // It stays borrowed as long as the name is used, and no longer.
    let body = |last: &str| {
        format!(
            "fn cut(inout v: Vec[Option[String]]) -> Word {{
                let Some(s) = v[0] else {{ return -1; }};
                let n = s.len();
                {last}
            }}
            fn main() -> Word {{ 0 }}"
        )
    };
    says(&body("v.truncate(0); n + s.len()"), "`v`");
    compiled(&body("v.truncate(0); n"));
}

#[test]
fn an_owned_value_moves_into_the_names() {
    let more = MORE;
    assert_eq!(log_with(more, "let Some(x) = has(true, 1) else { return; }; note(5);"), 51);
    assert_eq!(
        log_with(more, "let o = has(true, 1); let Some(x) = o else { return; }; eat(x); note(5);"),
        15
    );
    // What no name takes is dropped with its owner.
    assert_eq!(
        log_with(
            more,
            "let t = Two { a: n(1), b: Some(n(2)) }; let Two { a, b: Some(_) } = t else { return; }; eat(a); note(5);"
        ),
        152
    );
    let src = "fn f(sink o: Option[String]) -> String { let Some(s) = o else { return String::of(\"no\"); }; s }
        fn main() -> Word { f(Some(String::of(\"four\"))).len() * 10 + f(None).len() }";
    assert_eq!(exit(src), 42);
}

#[test]
fn a_value_that_does_not_match_is_dropped_before_the_else_block() {
    // A temporary, its parts with it.
    assert_eq!(log_with(MORE, "let Ok(x) = either(false) else { note(5); return; }; note(6);"), 25);
    assert_eq!(log_with(MORE, "let Ok(x) = either(true) else { note(5); return; }; note(6);"), 61);
    // One made on the way to the value.
    assert_eq!(log_with(MORE, "let Some(x) = look(n(3)) else { note(5); return; }; note(x);"), 35);
    // On the way that matches, at the end of the statement.
    assert_eq!(log_with(MORE, "let Some(x) = look(n(7)) else { note(5); return; }; note(6);"), 76);
    // A local stays whole, and is dropped once, by the way out.
    assert_eq!(
        log_with(MORE, "let o = either(false); let Ok(x) = o else { note(5); return; }; note(6);"),
        52
    );
    // It is still there for the `else` block.
    assert_eq!(
        log_with(
            MORE,
            "let o = either(false); let Ok(x) = o else { let Err(y) = o else { return; }; eat(y); note(5); return; };"
        ),
        25
    );
}

#[test]
fn each_way_out_drops_once() {
    let body = |leave: &str| {
        format!(
            "let a = n(9); let mut i = 0; while i < 2 {{ i += 1; let b = n(i + 2);
                let Ok(x) = either(false) else {{ let c = n(5); {leave} }}; note(6); }} note(8);"
        )
    };
    assert_eq!(log_with(MORE, &body("return;")), 2539);
    assert_eq!(log_with(MORE, &body("break;")), 25389);
    assert_eq!(log_with(MORE, &body("continue;")), 25325489);
    // Inside a statement that has temporaries of its own open.
    assert_eq!(
        log_with(
            &format!("{MORE}fn two(sink a: Noisy, b: Word) {{ note(b); }}"),
            "two(n(1), { let Ok(x) = either(false) else { note(5); return; }; 7 });"
        ),
        251
    );
}

#[test]
fn in_a_closure_a_generic_function_and_a_loop() {
    let src = format!(
        "{PRE}fn apply[F: Fn(Word) -> Word](f: F, k: Word) -> Word {{ f(k) }}
        fn main() -> Word {{
            let base = 100;
            let other = 7;
            let f = fn(k: Word) {{ let Some(x) = some(k) else {{ return other; }}; x + base }};
            apply(f, 5) * 1000 + apply(f, 0)
        }}"
    );
    assert_eq!(exit(&src), 105_007);
    let generic =
        "fn or[T](sink o: Option[T], sink d: T) -> T { let Some(x) = o else { return d; }; x }";
    let src = format!(
        "{generic} fn main() -> Word {{ or(Some(4), 1) * 100 + or(Some(String::of(\"abc\")), String::new()).len() * 10 + or(None, 2) }}"
    );
    assert_eq!(exit(&src), 432);
    assert_eq!(
        log_with(
            &format!("{MORE}{generic}"),
            "let a = or(has(true, 1), n(2)); note(3); let b = or(has(false, 4), n(5)); note(6);"
        ),
        23651
    );
}

/// A closure captures what only an `else` block uses, by its use there.
#[test]
fn a_closure_captures_for_the_else_block() {
    let src = format!(
        "{PRE}fn call[F: FnOnce(Word) -> String](sink f: F, k: Word) -> String {{ f(k) }}
        fn main() -> Word {{
            let s = String::of(\"seven77\");
            call(fn(k: Word) {{ let Some(x) = some(k) else {{ return s; }}; String::new() }}, 0).len()
        }}"
    );
    assert_eq!(exit(&src), 7);
}

// --- refused ------------------------------------------------------------------

#[test]
fn an_else_block_that_ends_is_refused() {
    for block in ["{ }", "{ 5 }", "{ some(1); }", "{ if k > 0 { return 1; } }"] {
        let (line, e) = refused_at(&main_of(&format!("let Some(x) = some(k) else {block}; x")));
        assert_eq!(line, PRE.lines().count() + 1, "{block}");
        for word in ["`else`", "`return`", "`break`", "`continue`", "`panic`"] {
            assert!(e.contains(word), "{block}: {e}");
        }
    }
}

#[test]
fn the_names_are_not_in_scope_in_the_else_block() {
    says(&main_of("let Some(x) = some(k) else { return x; }; x"), "`x`");
}

#[test]
fn a_name_that_takes_every_value_with_an_else_is_refused() {
    for name in ["x", "_"] {
        let src = main_of(&format!("let {name} = some(k) else {{ return 1; }}; 0"));
        says(
            &src,
            &format!("`{name}` takes every value, so there is nothing for the `else` to catch"),
        );
    }
}

#[test]
fn a_longer_pattern_that_always_matches_is_a_warning() {
    let out = compiled(&main_of("let (a, b) = (k, 2) else { return 1; }; a + b"));
    let [only] = &out.warnings[..] else { panic!("{:?}", out.warnings) };
    assert!(only.ends_with("this pattern always matches, so the `else` never runs"), "{only}");
}

#[test]
fn mut_in_a_pattern_is_refused() {
    for body in [
        "let mut x = some(k) else { return 1; }; 0",
        "let Some(mut x) = some(k) else { return 1; }; 0",
        "match some(k) { Some(mut x) => x, None => 0 }",
        "let (mut x, b) = (k, 2); x",
    ] {
        says(&main_of(body), "write `let mut y = x;`");
    }
}

#[test]
fn a_value_ending_in_a_brace_needs_parentheses() {
    for value in
        ["match k { 1 => some(k), _ => None }", "{ some(k) }", "if k > 0 { some(1) } else { None }"]
    {
        for pat in ["Some(x)", "None"] {
            let src = main_of(&format!("let {pat} = {value} else {{ return 1; }}; 0"));
            says(&src, "in parentheses before `else`");
            compiled(&main_of(&format!("let {pat} = ({value}) else {{ return 1; }}; 0")));
        }
    }
    // A literal too, as in Rust.
    says(
        &main_of("let Point { x: 1, y } = Point { x: k, y: 2 } else { return 1; }; y"),
        "in parentheses before `else`",
    );
}

#[test]
fn a_pattern_that_may_fail_needs_an_else() {
    let why = "a `let` pattern must match every value: None is not covered; add an `else";
    says(&main_of("let Some(x) = some(k); x"), why);
    says(&main_of("let (true, x) = (k > 0, k); x"), "(false, _) is not covered");
    // One inside another's `else` block, or inside its value.
    says(&main_of("let Some(x) = some(k) else { let Some(y) = some(2); return y; }; x"), why);
    says(
        &main_of(
            "let Some(x) = (match k { _ => { let Some(y) = some(2); some(y) } }) else { return 1; }; x",
        ),
        why,
    );
}

#[test]
fn a_view_of_a_temporary_is_refused() {
    let pre = "struct S { o: Option[String] }
        fn made() -> Vec[Option[String]] { Vec::new() }";
    // As without an `else`.
    let e = refused(&format!(
        "{pre} fn main() -> Word {{ let Some(s) = made()[0] else {{ return 0; }}; s.len() }}"
    ));
    let plain = refused(
        "fn made() -> Vec[(Word, String)] { Vec::new() } fn main() -> Word { let (n, s) = made()[0]; s.len() }",
    );
    assert!(e.contains("temporary"), "{e}");
    assert_eq!(e.split('`').next(), plain.split('`').next(), "{e}\n{plain}");
}

#[test]
fn a_part_that_moved_is_not_used_again() {
    let pre = format!("{NOISY}{MORE}");
    let of = |b: &str| format!("{pre}fn main() -> Word {{ {b} }}");
    says(
        &of(
            "let o = has(true, 1); let Some(x) = o else { return 0; }; eat(x); match o { Some(y) => 1, None => 0 }",
        ),
        "moved",
    );
    says(
        &of("let o = has(true, 1); let Some(x) = o else { return 0; }; eat(x); eat(x); 0"),
        "moved",
    );
    // One the `else` block moved is not missed: it does not come back.
    compiled(&of("let a = n(1); let Some(x) = has(true, 2) else { eat(a); return 0; }; eat(a); 0"));
    // In a loop it does.
    says(
        &of(
            "let a = n(1); loop { let Some(x) = has(true, 2) else { eat(a); continue; }; return 0; }",
        ),
        "moved",
    );
}

/// `let P = e else { .. };` whose type is written and whose `e` never
/// gives a value: what follows cannot run, and compiles.
#[test]
fn a_let_else_whose_value_never_comes() {
    let of = |ty: &str, pat: &str, init: &str, after: &str| {
        format!(
            "struct P {{ x: Word }}
            fn f() -> Word {{ let {pat}: {ty} = {init} else {{ return 1; }}; {after} }}
            fn main() -> Word {{ f() }}"
        )
    };
    // Where the names are not used it compiles today.
    assert_eq!(exit(&of("Option[Word]", "Some(x)", "return 3", "2")), 3);
    for (ty, pat, init) in [
        ("Option[Word]", "Some(x)", "return 3"),
        ("Option[Word]", "Some(x)", "(if 1 > 2 { return 4; } else { return 3; })"),
        ("Result[Word, Word]", "Ok(x) | Err(x)", "return 3"),
        ("P", "P { x }", "return 3"),
    ] {
        assert_eq!(exit(&of(ty, pat, init, "x")), 3, "{pat} = {init}");
    }
    let (_, out) = run(&of("Option[Word]", "Some(x)", "panic(\"later\")", "x"));
    assert!(out.contains("later"), "{out}");
}

/// The same with a name that must be dropped, and by `continue`.
#[test]
fn a_let_else_whose_value_never_comes_drops_what_there_is() {
    let body = "for i in 0..2 { let z = n(i + 1); let Some(x): Option[Noisy] = continue else { return; }; note(x.id); }";
    assert_eq!(log_with("", body), 12);
}

/// `mut` before a pattern is refused as one inside it is, in words that
/// name the fix (docs/tryst.md sections 5 and 18).
#[test]
fn mut_before_a_pattern_says_what_to_write() {
    for body in [
        "let mut Some(x) = Some(1) else { return; };",
        "let mut (a, b) = (1, 2);",
        "let mut P { x } = P { x: 1 };",
    ] {
        says(
            &format!("struct P {{ x: Word }} fn main() {{ {body} }}"),
            "bind it without, then write `let mut y = x;`",
        );
    }
}
