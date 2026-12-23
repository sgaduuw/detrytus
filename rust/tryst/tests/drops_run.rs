//! Values dropped, on the bare machine (docs/tryst.md section 29). Each
//! program's `Noisy` appends its id to a log as it is dropped, a digit
//! each, so a test asserts what was dropped, how often and in what order.

mod common;

use common::*;
use detrytus_core::Outcome;

const MORE: &str = "
fn log() -> Word { unsafe { LOG } }
fn eat(sink x: Noisy) {}
fn id(x: Noisy) -> Word { x.id }
struct Pair { left: Noisy, right: Noisy }
fn pair(a: Word, b: Word) -> Pair { Pair { left: n(a), right: n(b) } }
fn maybe(ok: bool, d: Word) -> Option[Word] { if ok { Some(d) } else { None } }
";

/// The log once `work`, the function `src` gives, has returned.
fn logged(src: &str) -> i64 {
    exit(&format!("{NOISY}{MORE}{src}\nfn main() -> Word {{ work(); log() }}"))
}

/// The log of a `work` with this body.
fn body(b: &str) -> i64 {
    logged(&format!("fn work() {{ {b} }}"))
}

// --- values dropped whole ---------------------------------------------------

#[test]
fn a_local_is_dropped_at_the_end_of_its_scope() {
    assert_eq!(body("{ let a = n(1); note(2); } note(3);"), 213);
}

#[test]
fn locals_drop_last_declared_first() {
    assert_eq!(body("let a = n(1); let b = n(2); { let c = n(3); let d = n(4); }"), 4321);
}

#[test]
fn fields_drop_after_their_struct_in_order() {
    let src = "
        struct Outer { a: Noisy, w: Word, b: Noisy }
        impl Drop for Outer { fn drop(inout self) { note(self.w); } }
        fn work() { let o = Outer { b: n(2), w: 9, a: n(1) }; }";
    assert_eq!(logged(src), 912);
}

#[test]
fn a_tuple_an_array_and_a_live_variant_drop_their_parts() {
    let src = "
        enum E { None, One(Noisy), Two { x: Noisy, w: Word, y: Noisy } }
        fn work() {
            let t = (n(1), 5, n(2));
            let a = [n(3), n(4), n(5)];
            let e = E::Two { x: n(6), w: 1, y: n(7) };
            let f = E::One(n(8));
            let g = E::None;
        }";
    assert_eq!(logged(src), 86_734_512);
}

#[test]
fn return_break_and_continue_drop_what_they_leave() {
    let src = "
        fn early(yes: bool) -> Word {
            let a = n(1);
            if yes { let b = n(2); return id(b); }
            let c = n(3);
            4
        }
        fn work() {
            note(early(true));
            note(early(false));
            let mut i = 0;
            loop {
                let d = n(5);
                i += 1;
                if i == 1 { let e = n(6); continue; }
                let f = n(7);
                break;
            }
            while i < 3 { let g = n(8); i += 1; }
        }";
    assert_eq!(logged(src), 21_231_465_758);
}

#[test]
fn a_question_mark_drops_what_it_leaves() {
    let src = "
        fn try_it(ok: bool) -> Option[Word] {
            let a = n(1);
            let w = { let b = n(2); maybe(ok, 7)? };
            let c = n(3);
            Some(w)
        }
        fn work() { try_it(false); note(9); note(try_it(true).unwrap()); }";
    assert_eq!(logged(src), 2_192_317);
}

#[test]
fn an_error_that_needs_dropping_leaves_through_a_question_mark() {
    let src = "
        fn fails() -> Result[Noisy, Noisy] { Err(n(1)) }
        fn try_it() -> Result[Word, Noisy] { let a = n(2); let x = fails()?; Ok(3) }
        fn work() {
            match try_it() { Ok(w) => note(w), Err(e) => note(e.id + 4) }
        }";
    assert_eq!(logged(src), 251);
}

#[test]
fn a_sink_parameter_drops_in_the_callee() {
    let src = "
        fn two(sink a: Noisy, sink b: Noisy) { note(3); }
        fn work() { let x = n(1); two(x, n(2)); note(4); }";
    assert_eq!(logged(src), 3214);
}

#[test]
fn a_method_drops_its_sink_receiver_last() {
    let src = "
        impl Noisy { fn with(sink self, sink b: Noisy) { note(3); } }
        fn work() { n(1).with(n(2)); }";
    assert_eq!(logged(src), 321);
}

#[test]
fn a_panic_drops_nothing() {
    // A drop here would print, and the panic's message is all there is.
    let src = format!(
        "{PUTC}struct Loud {{ id: Word }}
         impl Drop for Loud {{ fn drop(inout self) {{ put('!' as Word); }} }}
         fn main() {{ let a = Loud {{ id: 1 }}; panic(\"stop\"); }}"
    );
    let (mut machine, _) = load(&src);
    let out = machine.run(STEPS);
    assert!(!matches!(out, Outcome::Exit { code: 0, .. }), "{out:?}");
    let text = machine.bus.console.text();
    assert!(text.contains("stop") && !text.contains('!'), "{text}");
}

#[test]
fn a_static_is_never_dropped() {
    let src = "
        static KEPT: Noisy = Noisy { id: 5 };
        fn work() { note(id(KEPT)); }";
    assert_eq!(logged(src), 5);
}

#[test]
fn a_type_of_no_size_is_dropped() {
    let src = "
        struct Guard {}
        impl Drop for Guard { fn drop(inout self) { note(7); } }
        fn work() { let g = Guard {}; note(1); }";
    assert_eq!(logged(src), 17);
}

// --- moved values -------------------------------------------------------------

#[test]
fn what_was_moved_is_not_dropped_again() {
    assert_eq!(
        body("let a = n(1); let b = a; eat(b); note(2); let c = n(3); drop(c); note(4);"),
        1234
    );
}

#[test]
fn a_value_moved_in_one_arm_is_dropped_on_the_other() {
    let src = "
        fn f(yes: bool) { let a = n(1); if yes { eat(a); } note(2); }
        fn g(w: Word) { let a = n(3); match w { 0 => eat(a), 1 => {} _ => note(9) } note(4); }
        fn work() { f(true); f(false); g(0); g(1); }";
    assert_eq!(logged(src), 12_213_443);
}

#[test]
fn a_value_moved_in_a_loop_that_then_breaks() {
    let src = "
        fn f(stop: Word) {
            let a = n(1);
            let mut i = 0;
            loop {
                if i == stop { eat(a); break; }
                if i == 2 { break; }
                i += 1;
            }
            note(2);
        }
        fn work() { f(1); f(5); }";
    assert_eq!(logged(src), 1221);
}

#[test]
fn a_value_moved_before_a_question_mark() {
    let src = "
        fn f(yes: bool, ok: bool) -> Option[Word] {
            let a = n(1);
            if yes { eat(a); }
            let w = maybe(ok, 5)?;
            note(w);
            Some(w)
        }
        fn work() { f(true, false); note(7); f(false, false); note(7); f(false, true); }";
    assert_eq!(logged(src), 171_751);
}

#[test]
fn a_value_moved_by_part_drops_what_is_left() {
    let src = "
        fn f(yes: bool) {
            let p = pair(1, 2);
            if yes { eat(p.left); } else { eat(p.right); }
            note(3);
        }
        fn g() { let p = pair(4, 5); eat(p.right); note(6); }
        fn work() { f(true); f(false); g(); }";
    assert_eq!(logged(src), 132_231_564);
}

#[test]
fn a_part_moved_out_is_put_back() {
    assert_eq!(body("let mut p = pair(1, 2); eat(p.left); p.left = n(3); note(4);"), 1432);
}

#[test]
fn a_local_given_its_value_on_one_path() {
    let src = "
        fn f(yes: bool) { let a: Noisy; if yes { a = n(1); note(id(a)); } note(2); }
        fn work() { f(true); f(false); }";
    assert_eq!(logged(src), 1212);
}

#[test]
fn a_loop_resets_its_flags() {
    // Round 0 moves `a`, round 1 does not; `b` has a value in round 0
    // only, and a flag left over from it would drop `b` again.
    let src = "
        fn work() {
            let mut i = 0;
            while i < 3 {
                let a = n(1);
                let b: Noisy;
                if i == 0 { eat(a); b = n(2); }
                note(5);
                i += 1;
            }
        }";
    assert_eq!(logged(src), 1_525_151);
}

#[test]
fn a_generic_function_drops_at_the_types_that_need_it() {
    let src = "
        fn f[T](sink x: T, yes: bool) -> Option[T] { if yes { return Some(x); } None }
        fn work() {
            f(n(1), false);
            note(2);
            f(n(3), true);
            f(4, false);
        }";
    assert_eq!(logged(src), 123);
}

#[test]
fn a_generic_function_at_a_copy_type_has_no_trace_of_dropping() {
    let f = "fn f[T](sink x: T, yes: bool) -> Option[T] { if yes { return Some(x); } None }
             fn main() -> Word { f(4, true).unwrap() }";
    let with = compiled(&format!(
        "struct Noisy {{ id: Word }} impl Drop for Noisy {{ fn drop(inout self) {{}} }}\n{f}"
    ));
    let without = compiled(&format!("struct Noisy {{ id: Word }}\n{f}"));
    // The program's own functions, as lines of code, without the comments,
    // which name the file: all but the one `Drop` method, which is first.
    let from = |s: &str| {
        let ours = &s[s.find("\n# fn f").expect("f is there")..];
        ours.lines().map(|l| l.split('#').next().unwrap().to_string()).collect::<Vec<_>>()
    };
    assert_eq!(from(&with.assembly), from(&without.assembly));
}

#[test]
fn a_pattern_takes_its_parts_and_the_rest_is_dropped() {
    let src = "
        fn f(sink o: Option[Noisy]) { match o { Some(_) => note(1), None => note(2) } note(3); }
        fn g(sink o: Option[Noisy]) { match o { Some(x) => note(1), None => note(2) } note(3); }
        fn h(sink p: Pair) { match p { Pair { left: a, right: _ } => note(3) } }
        fn work() { f(Some(n(4))); f(None); g(Some(n(5))); g(None); h(pair(6, 7)); }";
    assert_eq!(logged(src), 1_342_315_323_367);
}

#[test]
fn a_part_moved_from_one_variant_leaves_the_others() {
    let src = "
        enum E { A(Noisy, Noisy), B(Noisy) }
        fn f(sink e: E) { match e { E::A(x, _) => note(1), E::B(_) => note(2) } note(3); }
        fn g(sink e: E) { match e { E::A(x, _) | E::B(x) => note(id(x)) } note(3); }";
    let run = |work: &str| logged(&format!("{src} fn work() {{ {work} }}"));
    assert_eq!(run("f(E::A(n(4), n(5))); f(E::B(n(6)));"), 1_435_236);
    assert_eq!(run("g(E::A(n(7), n(8))); g(E::B(n(9)));"), 7_738_993);
}

// --- assignment -----------------------------------------------------------------

#[test]
fn an_assignment_drops_the_old_value_after_the_new_is_made() {
    let src = "
        fn made(d: Word) -> Noisy { note(8); n(d) }
        fn work() { let mut a = n(1); a = made(2); note(3); }";
    assert_eq!(logged(src), 8132);
}

#[test]
fn an_assignment_from_the_old_value_drops_it_as_it_was_used() {
    let src = "
        fn next(sink x: Noisy) -> Noisy { let d = x.id + 1; n(d) }
        fn look(x: Noisy) -> Noisy { note(8); n(x.id + 1) }
        fn work() { let mut a = n(1); a = next(a); note(5); a = look(a); note(6); }";
    assert_eq!(logged(src), 158_263);
}

#[test]
fn assignments_through_fields_elements_pointers_and_inout() {
    let src = "
        fn set(inout x: Noisy) { x = n(7); }
        fn work() {
            let mut p = pair(1, 2);
            p.left = n(3);
            let mut a = [n(4), n(5)];
            let i = 1;
            a[i] = n(6);
            set(inout a[0]);
            let q = unsafe { builtin::addr_mut(p) };
            unsafe { (*q).right = n(8); }
            note(9);
        }";
    assert_eq!(logged(src), 154_297_638);
}

#[test]
fn a_static_mut_drops_what_it_held() {
    let src = "
        static mut S: Noisy = Noisy { id: 1 };
        fn work() { unsafe { S = n(2); } note(3); unsafe { S = n(4); } }";
    assert_eq!(logged(src), 132);
}

#[test]
fn an_assignment_to_a_place_with_no_value_drops_nothing() {
    assert_eq!(body("let mut a: Noisy; a = n(1); eat(a); a = n(2); note(3);"), 132);
}

#[test]
fn an_assignment_whose_place_leaves_early_drops_the_new_value() {
    let src = "
        fn f(ok: bool) -> Option[Word] {
            let mut a = [n(1), n(2)];
            a[maybe(ok, 1)?] = n(3);
            Some(4)
        }
        fn work() { f(false); note(5); f(true); }";
    assert_eq!(logged(src), 3_125_213);
}

// --- temporaries ------------------------------------------------------------------

#[test]
fn temporaries_drop_at_the_end_of_their_statement_last_first() {
    let src = "
        fn sum(a: Noisy, b: Noisy) -> Word { a.id + b.id }
        fn work() { let w = sum(n(1), n(2)); note(w); note(id(n(4))); }";
    assert_eq!(logged(src), 21_344);
}

#[test]
fn a_condition_drops_its_temporaries_before_the_branch() {
    let src = "
        fn work() {
            if id(n(1)) == 1 { note(2); }
            let mut i = 0;
            while id(n(3)) > i { note(4); i += 2; }
        }";
    assert_eq!(logged(src), 1_234_343);
}

#[test]
fn a_subject_drops_its_temporaries_after_the_arm() {
    let src = "
        fn some(x: Noisy, yes: bool) -> Option[Word] { if yes { Some(x.id) } else { None } }
        fn work() {
            match id(n(1)) { 1 => note(2), _ => note(9) }
            if let Some(w) = some(n(3), true) { note(4); }
            if let Some(w) = some(n(5), false) { note(9); } else { note(6); }
            let mut go = true;
            while let Some(w) = some(n(7), go) { note(8); go = false; }
        }";
    assert_eq!(logged(src), 214_365_877);
}

#[test]
fn a_while_let_drops_its_subject_once_on_every_way_out() {
    let src = "
        fn some(x: Noisy) -> Option[Word] { Some(x.id) }
        fn work() {
            let mut i = 0;
            while let Some(w) = some(n(1)) {
                i += 1;
                if i == 1 { continue; }
                note(2);
                break;
            }
            note(3);
        }";
    assert_eq!(logged(src), 1213);
}

#[test]
fn a_tail_drops_its_temporaries_before_the_locals() {
    let src = "
        fn f() -> Word { let a = n(1); id(n(2)) }
        fn work() { note(f()); }";
    assert_eq!(logged(src), 212);
}

#[test]
fn an_early_return_drops_the_arguments_and_parts_made() {
    let src = "
        fn two(sink a: Noisy, b: Word) {}
        fn f(ok: bool) -> Option[Word] { two(n(1), maybe(ok, 2)?); note(3); Some(4) }
        struct S { a: Noisy, b: Noisy, w: Word }
        fn g(ok: bool) -> Option[S] { Some(S { a: n(5), b: n(6), w: maybe(ok, 2)? }) }
        fn work() { f(false); f(true); g(false); note(8); g(true); }";
    assert_eq!(logged(src), 11_365_856);
}

#[test]
fn a_return_inside_a_literal_does_not_spoil_the_parts_made() {
    // The parts and the value returned both belong where the caller
    // asked for the result.
    let src = "
        fn f(yes: bool) -> Pair { Pair { left: n(1), right: if yes { return pair(2, 3); } else { n(4) } } }
        fn work() { let p = f(true); note(id(p.left)); let q = f(false); note(id(q.left)); }";
    assert_eq!(logged(src), 1_211_423);
}

#[test]
fn a_value_not_used_is_dropped_at_once() {
    assert_eq!(body("n(1); note(2); let _ = n(3); note(4); let a = n(5); a; note(6);"), 123_456);
    // A place too: it is moved from.
    assert_eq!(body("let a = n(1); let _ = a; note(2);"), 12);
}

#[test]
fn a_part_read_or_moved_from_a_temporary() {
    assert_eq!(body("note(pair(1, 2).left.id); let a = pair(3, 4).left; note(5);"), 112_453);
    // A part of a part, which leaves the rest of both.
    assert_eq!(body("eat((n(1), pair(2, 3)).1.left); note(4);"), 2134);
}

#[test]
fn a_temporary_made_on_one_side_of_an_and() {
    let src = "
        fn f(yes: bool) { let b = yes && id(n(1)) == 1; note(2); }
        fn work() { let mut i = 0; while i < 2 { f(i == 0); i += 1; } }";
    assert_eq!(logged(src), 122);
}

// --- closures and loops -------------------------------------------------------------

#[test]
fn a_closure_that_took_a_value_drops_it_once() {
    let src = "
        fn call[F: FnOnce()](sink f: F) { f(); }
        fn pass[F: FnOnce()](sink f: F) { call(f); }
        fn never[F: FnOnce()](sink f: F) { note(9); }
        fn work() {
            let a = n(1); let f = fn() eat(a); f(); note(5);
            let b = n(2); pass(fn() eat(b)); note(5);
            let c = n(3); never(fn() eat(c)); note(5);
            let d = n(4); let g = fn() eat(d); note(5);
        }";
    assert_eq!(logged(src), 152_593_554);
}

#[test]
fn a_closure_drops_what_its_body_leaves() {
    let src = "
        fn call[F: FnOnce(bool)](sink f: F, yes: bool) { f(yes); }
        fn work() {
            let a = n(1); call(fn(yes) if yes { eat(a); }, true); note(5);
            let b = n(2); call(fn(yes) if yes { eat(b); }, false); note(5);
        }";
    assert_eq!(logged(src), 1525);
}

#[test]
fn a_closure_borrows_without_dropping() {
    let src = "
        fn call[F: Fn() -> Word](f: F) -> Word { f() }
        fn change[F: FnMut()](inout f: F) { f(); }
        fn work() {
            let mut a = n(1);
            note(call(fn() a.id + 1));
            change(fn() a = n(3));
            note(4);
        }";
    assert_eq!(logged(src), 2143);
}

#[test]
fn a_for_loop_drops_its_items_and_its_iterator() {
    let src = "
        struct Count { at: Word, own: Noisy }
        impl Iterator for Count {
            type Item = Noisy;
            fn next(inout self) -> Option[Noisy] {
                if self.at == 3 { return None; }
                self.at += 1;
                Some(n(self.at))
            }
        }
        fn work() {
            for x in (Count { at: 0, own: n(8) }) { note(5); }
            for x in (Count { at: 0, own: n(9) }) { if x.id == 2 { break; } }
        }";
    assert_eq!(logged(src), 5_152_538_129);
}

// --- every path ---------------------------------------------------------------------

/// A program that moves a value, or does not, in one of many ways, in a
/// `work` run with every pair of conditions: the makes less the drops.
fn left_over(ways: &str, checks: bool) -> i64 {
    let src = format!(
        "static mut LIVE: Word = 0;
         struct C {{ id: Word }}
         impl Drop for C {{ fn drop(inout self) {{ unsafe {{ LIVE -= 1; }} }} }}
         fn c() -> C {{ unsafe {{ LIVE += 1; }} C {{ id: 1 }} }}
         fn eat(sink x: C) -> bool {{ true }}
         fn see(x: C) -> bool {{ x.id == 1 }}
         struct P {{ l: C, r: C }}
         fn maybe(ok: bool) -> Option[bool] {{ if ok {{ Some(true) }} else {{ None }} }}
         fn work(p: bool, q: bool) -> Option[bool] {{ {ways} Some(true) }}
         fn balance() -> Word {{
             let mut bad = 0;
             let mut i = 0;
             while i < 4 {{
                 work(i == 0 || i == 1, i == 0 || i == 2);
                 unsafe {{ if LIVE != 0 {{ bad = bad * 100 + 10 * i + LIVE; LIVE = 0; }} }}
                 i += 1;
             }}
             bad
         }}
         fn main() -> Word {{ balance() }}
         #[test] fn balanced() {{ assert_eq(balance(), 0); }}"
    );
    if checks {
        let (code, text) = run_tests(&[("main.tst", &src)]);
        assert!(text.contains("ok"), "{text}\n{src}");
        code
    } else {
        exit(&src)
    }
}

#[test]
fn every_path_drops_each_value_once() {
    let moves = ["eat(x);", "let y = x;", "see(x);", "", "x;"];
    let around = [
        "if p { @ }",
        "if p { @ } else { see(c()); }",
        "match p { true => { @ } false => {} }",
        "loop { if q { break; } @ break; }",
        "while p { @ if q { break; } return None; }",
        "if p { @ } maybe(q)?;",
        "if p { @ maybe(q)?; }",
        "let b = p && { @ q };",
        "let b = p || { @ q };",
        "let b = p && see(c()) && { @ maybe(q)? } && see(c());",
        "debug_assert(p || !p && { @ true });",
        "debug_assert({ @ true }); maybe(p)?;",
        "let z = P { l: c(), r: if p { @ return None; } else { c() } };",
    ];
    for a in around {
        for m in moves {
            let src = format!("let x = c(); {}", a.replace('@', m));
            for checks in [false, true] {
                assert_eq!(left_over(&src, checks), 0, "checks {checks}: {src}");
            }
        }
    }
    // By part, and of a value assigned again.
    for src in [
        "let x = P { l: c(), r: c() }; if p { eat(x.l); } if q { eat(x.r); }",
        "let x = P { l: c(), r: c() }; if p { eat(x.l); } else if q { let y = x; }",
        "let mut x = P { l: c(), r: c() }; if p { eat(x.l); } x = P { l: c(), r: c() };",
        "let mut x = P { l: c(), r: c() }; if p { eat(x.l); } x.l = c(); maybe(q)?;",
        "let mut x = c(); if p { eat(x); } x = c(); if q { eat(x); }",
        "let mut x = c(); loop { eat(x); if p { return None; } x = c(); if q { break; } return None; }",
        "let x = Some(c()); match x { Some(y) => { if p { eat(y); } } None => {} } maybe(q)?;",
        "let x = (Some(c()), Some(c())); if p { match x { (Some(y), _) => {} _ => {} } } maybe(q)?;",
    ] {
        for checks in [false, true] {
            assert_eq!(left_over(src, checks), 0, "checks {checks}: {src}");
        }
    }
}

/// A build that leaves the debug asserts out drops what one would have
/// made or taken as if it were not there.
#[test]
fn a_debug_assert_left_out_takes_nothing() {
    for (b, want) in [
        ("debug_assert_eq(id(n(1)), 1); note(2);", 2),
        ("let a = n(1); debug_assert_eq({ eat(a); 1 }, 1); note(2);", 21),
        ("let p = pair(1, 2); debug_assert_eq({ eat(p.left); 1 }, 1); note(3);", 312),
        ("for i in 0..2 { if i == 1 { debug_assert(id(n(4)) == 4); } note(3); }", 33),
    ] {
        assert_eq!(body(b), want, "{b}");
    }
}
