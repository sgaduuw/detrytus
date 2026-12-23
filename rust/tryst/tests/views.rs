//! What a view leads to stays borrowed however it is written (docs/tryst.md
//! section 7): through a call's result, a block, an `if`, a part of any of
//! them. Most of these would read freed memory if they were accepted.

mod common;

use common::*;

const PRE: &str = "
fn vec(k: Word) -> Vec[Word] { let mut v: Vec[Word] = Vec::new(); for i in 1..k + 1 { v.push(i); } v }
fn rows() -> Vec[Vec[Word]] { let mut r: Vec[Vec[Word]] = Vec::new(); r.push(vec(3)); r.push(vec(2)); r }
fn see(s: [Word]) -> Word { let mut t = 0; for x in s { t += x; } t }
fn first(s: [Word]) -> [Word] from s { s[1..] }
fn whole(v: [Vec[Word]]) -> [Vec[Word]] from v { v }
fn plus(s: [Word], k: Word) -> Word { see(s) + k }
fn row(x: Vec[Word], k: Word) -> Word { see(x[..]) + k }
fn change(inout a: Vec[Word]) -> Word { a = vec(1); 0 }
fn empty(inout r: Vec[Vec[Word]]) -> Word { r.truncate(0); 0 }
struct W { rows: [Word], at: Word }
impl W { fn all(self) -> [Word] from self { self.rows } }
fn wholem(inout v: [Vec[Word]]) -> [Vec[Word]] from v { v }
fn wsee(w: W, k: Word) -> Word { see(w.rows) + k }
fn callf[F: Fn() -> Word](f: F, k: Word) -> Word { f() + k }
fn id(sink w: W) -> W { w }
fn eat(sink v: Vec[Word]) { }
fn ofv(v: Vec[Word]) -> [Word] from v { v[..] }
fn mid(m: [[Word; 2]]) -> [[Word; 2]] from m { m }
fn wipe(inout m: [[Word; 2]; 2]) -> [Word; 2] { m = [[9, 9], [9, 9]]; [9, 9] }
fn firstm(inout s: [Word]) -> [Word] from s { s[1..] }
fn set(inout s: [Word], k: Word) -> Word { s[0] = k; s[0] }
";

/// Views of two things at once, one of which may be a temporary.
const X: &str = "struct X { s: [Vec[Word]], q: [Vec[Word]] }";

fn main_of(b: &str) -> String {
    format!("{PRE}fn main() -> Word {{ {b} }}")
}

/// Each of `bodies` is refused, with one of `why` in the error.
fn all_refused(bodies: &[&str], why: &[&str]) {
    let errors = bodies.iter().map(|b| (b, refused(&main_of(b))));
    let wrong: Vec<_> = errors.filter(|(_, e)| !why.iter().any(|w| e.contains(w))).collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// How a change of what is still viewed is refused.
const KEPT: &[&str] = &["cannot pass", "cannot assign", "cannot move"];

#[test]
fn what_a_view_leads_to_is_not_changed_while_it_is_used() {
    let bodies = [
        "let mut r = rows(); match whole(r[..])[0] { x => { empty(inout r); return see(x[..]); } }",
        "let mut a = vec(3); let s = first({ a[..] }); change(inout a); see(s)",
        "let mut r = rows(); let s = whole(r[..])[0][..]; empty(inout r); see(s)",
        "let mut r = rows(); whole(r[..])[0][{ empty(inout r); 0 }]",
        "let mut a = vec(3); let mut b = vec(3); let mut t = 0; for x in if true { a[..] } else { b[..] } { change(inout b); t += x; } t",
        "let mut r = rows(); let mut t = 0; for x in whole(r[..])[0][..] { empty(inout r); t += x; } t",
        "let mut r = rows(); row(whole(r[..])[0], empty(inout r))",
        "let mut r = rows(); match whole(r[..])[0] { x => { empty(inout r); see(x[..]) } }",
        "let mut a = vec(3); plus(W { rows: a[..], at: 0 }.all(), change(inout a))",
        "let mut a = vec(3); plus(first({ a[..] }), change(inout a))",
        "let mut a = vec(3); let mut t = 0; for x in { a[..] } { change(inout a); t += x; } t",
        "let mut a = vec(3); let mut t = 0; for x in first(a[..])[0..] { change(inout a); t += x; } t",
        "let mut a = vec(3); let mut t = 0; for x in { a[..] }.copied() { change(inout a); t += x; } t",
        "let mut a = vec(3); let mut b = vec(3); let mut t = 0; for x in if true { a[..] } else { b[..] } { change(inout a); t += x; } t",
        "let mut r = rows(); let mut q = rows(); match (if true { r[..] } else { q[..] })[0] { x => { empty(inout q); see(x[..]) } }",
        "let mut r = rows(); plus(ofv(whole(r[..])[0]), empty(inout r))",
        "let mut m = [[1, 2], [3, 4]]; if mid(m[..])[0] == wipe(inout m) { 1 } else { 0 }",
    ];
    all_refused(&bodies, KEPT);
}

#[test]
fn a_view_by_way_of_a_blocks_own_view_is_kept() {
    let bodies = [
        "let mut a = vec(3); wsee(W { rows: { let z = a[..]; z }, at: 0 }, change(inout a))",
        "let mut a = vec(3); wsee({ let z = a[..]; W { rows: z, at: 0 } }, change(inout a))",
        "let mut a = vec(3); W { rows: { let z = a[..]; z }, at: change(inout a) }.rows[1]",
        "let mut a = vec(3); first({ let z = a[..]; z })[{ change(inout a); 1 }]",
        "let mut a = vec(3); callf({ let z = a[..]; fn() see(z) }, change(inout a))",
        "let mut a = vec(3); let mut t = 0; for x in { let z = a[..]; z.copied() } { change(inout a); t += x; } t",
        "let mut a = [vec(3)]; let mut t = 0; for x in match a[0] { z => z[..].copied() } { change(inout a[0]); t += x; } t",
        "let mut a = vec(3); let b = vec(3); let mut t = 0; for x in if false { b[..] } else { let z = a[..]; z } { change(inout a); t += x; } t",
        "let mut r = rows(); let mut t = 0; for x in match r[0] { x => x[..].copied() } { empty(inout r); t += x; } t",
        "let mut a = vec(3); wsee({ let y = a[..]; { let z = y[1..]; W { rows: z, at: 0 } } }, change(inout a))",
        "let mut a = vec(3); let b = vec(3); wsee({ let z = first(if true { a[..] } else { b[..] }); W { rows: z, at: 0 } }, change(inout a))",
        "let mut a = vec(3); let mut b = vec(3); wsee({ let z = first(if true { a[..] } else { b[..] }); W { rows: z, at: 0 } }, change(inout b))",
        "let mut a = vec(3); wsee(if true { let z = a[..]; W { rows: z, at: 0 } } else { change(inout a); W { rows: a[..], at: 0 } }, change(inout a))",
    ];
    all_refused(&bodies, KEPT);
}

/// A call's view is of some part of its argument, and which is not known.
#[test]
fn a_blocks_view_of_an_unnamed_part_is_of_the_whole() {
    let src = |b: &str| {
        format!(
            "{}\nstruct H {{ list: Vec[Vec[Word]], n: Word }}\nfn all(h: H) -> [Vec[Word]] from h {{ h.list[..] }}",
            main_of(&format!("let mut h = H {{ list: rows(), n: 0 }}; {b}"))
        )
    };
    let e = refused(&src("plus({ let z = all(h); z[0][..] }, empty(inout h.list))"));
    assert!(e.contains("cannot pass `h.list`"), "{e}");
    assert_eq!(exit(&src("plus({ let z = all(h); z[0][..] }, h.n)")), 6);
    // `x` is in either field, so a change of one of them may be its own.
    let src = |k: &str| {
        let f = "fn f(inout t: (W3, W3, Word)) -> Word { plus(match t { (x, _, 1) | (_, x, _) => x.v[..] }, KK) }";
        let main = main_of("let mut t = (W3 { v: vec(3) }, W3 { v: vec(3) }, 2); f(inout t)");
        format!("{main}\nstruct W3 {{ v: Vec[Word] }}\n{}", f.replace("KK", k))
    };
    let e = refused(&src("change(inout t.1.v)"));
    assert!(e.contains("cannot pass `t.1.v`"), "{e}");
    assert_eq!(exit(&src("t.2")), 8);
}

/// An arm's value is read in the arm: after it, what the arm viewed may
/// be out of scope, not set, or moved, on the path of another arm.
#[test]
fn an_arm_may_give_what_another_does_not_have() {
    for (want, b) in [
        (7, "let a = [1, 2, 3]; plus(if true { let z = a[..]; z } else { a[..] }, 1)"),
        (
            6,
            "let a = [1, 2, 3]; let mut t = 0; for x in if true { let z = a[..]; z } else { a[..] } { t += x; } t",
        ),
        (
            5,
            "let a = [1, 2, 3]; see(match Some(1) { Some(k) => { let z = a[k..]; z }, None => a[..] })",
        ),
        (
            6,
            "let a = [1, 2, 3]; let w = W { rows: if true { let z = a[..]; z } else { a[..] }, at: 0 }; see(w.rows)",
        ),
        (6, "let v = vec(3); let d = vec(2); plus(if false { eat(v); d[..] } else { v[..] }, 0)"),
        (3, "let v = vec(3); let d = vec(2); plus(if true { eat(v); d[..] } else { v[..] }, 0)"),
        (
            6,
            "let v = vec(3); let d = vec(2); let mut t = 0; for x in if false { eat(v); d[..] } else { v[..] } { t += x; } t",
        ),
        (
            6,
            "let v = vec(3); let d = vec(2); let w = W { rows: if false { eat(v); d[..] } else { v[..] }, at: 0 }; see(w.rows)",
        ),
        (
            6,
            "let mut a = vec(3); wsee(if false { let z = a[..]; W { rows: z, at: 0 } } else { a = vec(3); W { rows: a[..], at: 0 } }, 0)",
        ),
    ] {
        assert_eq!(exit(&main_of(b)), want, "{b}");
    }
    let option = "fn pick(o: Option[W2], d: [Word]) -> Word { see(match o { Some(x) => x.d[..], None => d }) }
struct W2 { d: [Word; 3] }
fn show(x: Option[String]) { print(\"{}\", match x { Some(n) => n[..], None => \"none\" }); }";
    let body = "let a = [1, 2]; show(Some(String::of(\"ab\"))); show(None); pick(Some(W2 { d: [1, 2, 3] }), a[..])";
    assert_eq!(run(&format!("{}{option}", main_of(body))), (6, "abnone".to_string()));
}

/// What was moved or not set is still an error where it is read.
#[test]
fn a_view_of_what_is_gone_is_refused() {
    let bodies = [
        "let v = vec(3); eat(v); plus(v[..], 0)",
        "let v = vec(3); eat(v); plus({ v[..] }, 0)",
        "let v = vec(3); eat(v); wsee(W { rows: v[..], at: 0 }, 0)",
        "let v = vec(3); if true { eat(v); } plus(if true { v[..] } else { \"\"; v[..] }, 0)",
        "let v = vec(3); wsee(W { rows: { let z = v[..]; z }, at: { eat(v); 0 } }, 0)",
        "let v = vec(3); wsee({ let z = v[..]; W { rows: z, at: 0 } }, { eat(v); 0 })",
    ];
    all_refused(&bodies, &["was moved on line", "cannot move"]);
}

/// A `sink` parameter ends with the function, and so does what it owns.
#[test]
fn no_view_of_what_a_sink_parameter_owns_is_returned() {
    for f in [
        "fn f(sink h: H) -> W { W { rows: h.v[..], at: 0 } }",
        "fn f(sink h: H) -> W { W { rows: ofv(h.v), at: 0 } }",
        "fn f(sink h: H) -> W { W { rows: { let z = ofv(h.v); z }, at: 0 } }",
        "fn f(sink h: H) -> W { let w = W { rows: ofv(h.v), at: 0 }; w }",
    ] {
        let main = main_of("let w = f(H { v: vec(3) }); see(w.rows)");
        let e = refused(&format!("{main}\nstruct H {{ v: Vec[Word] }}\n{f}"));
        assert!(e.contains("cannot be returned"), "{f}: {e}");
    }
    let through = "fn f(sink w: W) -> W { W { rows: w.rows, at: 1 } }";
    let main = main_of("let a = vec(3); let w = f(W { rows: a[..], at: 0 }); see(w.rows) + w.at");
    assert_eq!(exit(&format!("{main}\n{through}")), 7);
}

/// What `w = id(w)` holds is what it held, not twice that.
#[test]
fn a_holder_assigned_to_itself_holds_no_more() {
    let again = "w = id(w); ".repeat(40);
    let b = format!("let a = vec(3); let mut w = W {{ rows: a[..], at: 0 }}; {again}see(w.rows)");
    let src = main_of(&b);
    let done = within(20, move || with_file(&src, |p| detrytus_tryst::compile(p)).is_ok());
    assert_eq!(done, Ok(true));
}

#[test]
fn a_blocks_value_does_not_view_its_temporaries() {
    let bodies = [
        "see({ vec(3)[..] })",
        "let a = vec(3); see(if true { vec(3)[..] } else { a[..] })",
        "let a = vec(3); see(if let Some(n) = Some(1) { vec(3)[..] } else { a[..] })",
        "let a = vec(3); see(match 1 { 1 => vec(3)[..], _ => a[..] })",
        "see(unsafe { vec(3)[..] })",
        "let n = { vec(3)[..].copied() }.sum(); n",
        "let mut t = 0; for x in { vec(3)[..] } { t += x; } t",
        "see(first({ vec(3)[..] }))",
        "see({ first(vec(3)[..]) })",
        "let w = W { rows: { vec(3)[..] }, at: 0 }; see(w.rows)",
        "see(W { rows: { vec(3)[..] }, at: 0 }.rows)",
        "let n = { rows()[0][..] }[0]; n",
        "print(\"{}\", { String::of(\"abc\")[..] }); 0",
        "match { rows()[..] }[0] { x => see(x[..]) }",
        "if { vec(3)[..].copied() }.sum() == 6 { 1 } else { 0 }",
    ];
    all_refused(&bodies, &["dropped at the end of its block", "would view a temporary"]);
}

#[test]
fn a_blocks_value_does_not_view_its_locals() {
    let bodies = [
        "let mut t = 0; for x in { let b = vec(3); b[..] } { t += x; } t",
        "see({ let b = vec(3); b[..] })",
        "match { let b = rows(); b[..] }[0] { x => see(x[..]) }",
        "row({ let b = rows(); b[..] }[0], 0)",
        "let n = { let b = rows(); b[..] }[0][1]; n",
        "match { let b = vec(3); W { rows: b[..], at: 0 } } { w => see(w.rows) }",
    ];
    all_refused(&bodies, &["cannot outlive its block"]);
}

#[test]
fn an_element_through_a_slice_is_the_element_itself() {
    let bodies = [
        "let mut m = [[1, 2], [3, 4]]; let s = m[..][0][..]; m[0][1] = 9; s[1]",
        "let mut v: Vec[Vec[Vec[Word]]] = Vec::new(); v.push(rows()); let s = v[..][0][1][..]; v[0][1] = vec(1); see(s)",
        "let mut m = [[1, 2], [3, 4]]; swap(inout m[..][0][1], inout m[0][1]); 0",
        "let mut m = [[1, 2], [3, 4]]; let v = m[..]; let s = v[0][..]; m[1][0] = 9; s[1]",
        "let mut m = [[1, 2], [3, 4]]; swap(inout m[..][..][0][1], inout m[1][1]); 0",
    ];
    all_refused(&bodies, &["while", "borrow", "already passed"]);
    // The slice covers every row, and the columns are apart.
    let apart = "let mut m = [[1, 2], [3, 4]]; swap(inout m[..][0][1], inout m[1][0]); m[0][1]";
    assert_eq!(exit(&main_of(apart)), 3);
}

#[test]
fn a_view_is_free_once_it_is_used() {
    for (want, b) in [
        (6, "see(vec(3)[..])"),
        (5, "see(first(vec(3)[..]))"),
        (5, "let a = vec(3); see({ a[1..] })"),
        (3, "see({ [1, 2][..] })"),
        (5, "let a = vec(3); let s = first({ a[..] }); see(s)"),
        (3, "let r = rows(); let s = whole(r[..])[1][..]; see(s)"),
        (6, "let r = rows(); let mut t = 0; for x in whole(r[..])[0][..] { t += x; } t"),
        (
            6,
            "let a = vec(3); let b = vec(3); let mut t = 0; for x in if true { a[..] } else { b[..] } { t += x; } t",
        ),
        (6, "let r = rows(); match whole(r[..])[0] { x => see(x[..]) }"),
        (
            6,
            "let mut r = rows(); let n = match whole(r[..])[0] { x => see(x[..]) }; empty(inout r); n",
        ),
        (2, "let mut m = [[1, 2], [3, 4]]; let s = m[..][0][..]; let n = s[1]; m[0][1] = 9; n"),
        (9, "let mut m = [[1, 2], [3, 4]]; let s = m[0][..]; m[1][1] = 9; see(s) + 6"),
        (1, "let m = [[1, 2], [3, 4]]; if mid(m[..])[0] == [1, 2] { 1 } else { 0 }"),
        (4, "let mut a = vec(3); let s = first(firstm(inout a[..])); let n = a[0]; see(s) + n"),
    ] {
        assert_eq!(exit(&main_of(b)), want, "{b}");
    }
}

/// `x` is a part of either `rows()`, a temporary that ends with the
/// `match`, or of `r`. The first is forgotten, so `x` counts as a view of
/// `r` alone and its view leaves the `match`.
#[test]
fn a_binding_that_may_view_a_temporary_does_not_leave_its_match() {
    let arm = "(X { s: rows()[..], q: r[..] }).s[0]";
    for body in [
        format!(
            "let r = rows(); let w = match {arm} {{ x => W {{ rows: x[..], at: 0 }} }}; let j = vec(1); see(w.rows)"
        ),
        format!(
            "let r = rows(); let f = match {arm} {{ x => fn() see(x[..]) }}; let j = vec(1); f()"
        ),
        format!(
            "let r = rows(); let s = first(match {arm} {{ x => x[..] }}); let j = vec(1); see(s)"
        ),
    ] {
        let e = refused(&format!("{PRE}{X}\nfn main() -> Word {{ {body} }}"));
        assert!(e.contains("temporary") || e.contains("cannot"), "{body}: {e}");
    }
}

/// The same out of a function: the caller is given a view of memory that
/// was freed, or of the callee's frame.
#[test]
fn a_view_that_may_be_of_a_temporary_is_not_returned() {
    for f in [
        "fn f(r: [Vec[Word]]) -> [Word] from r { match (X { s: rows()[..], q: r }).s[0] { x => x[..] } }",
        "fn f(r: [Vec[Word]]) -> [Word] from r { for x in (X { s: rows()[..], q: r }).s { return x[..]; } r[0][..] }",
    ] {
        let e = refused(&format!(
            "{PRE}{X}\n{f}\nfn main() -> Word {{ let r = rows(); see(f(r[..])) }}"
        ));
        assert!(e.contains("returns a view of `r`"), "{f}: {e}");
    }
    let frame = "struct N { v: [Word; 3] }
struct A { s: [N], q: [N] }
fn mk() -> [N; 1] { [N { v: [1, 2, 3] }] }
fn f(r: [N]) -> [Word] from r { match (A { s: mk()[..], q: r }).s[0] { x => x.v[..] } }
fn main() -> Word { let r = [N { v: [4, 5, 6] }]; see(f(r[..])) }";
    let e = refused(&format!("{PRE}{frame}"));
    assert!(e.contains("returns a view of `r`"), "{e}");
}

/// What a call views of a slice a `sink` parameter holds is the caller's,
/// as the slice is: `first({ w.rows })` is accepted.
#[test]
fn a_view_through_a_slice_a_sink_parameter_holds_is_passed_on() {
    for (want, f, body) in [
        (
            5,
            "fn f(sink w: W) -> W { W { rows: first(w.rows), at: 1 } }",
            "see(f(W { rows: a[..], at: 0 }).rows)",
        ),
        (
            6,
            "fn f(sink w: W) -> Copied[Word] { w.rows.copied() }",
            "let mut t = 0; for x in f(W { rows: a[..], at: 0 }) { t += x; } t",
        ),
        (
            5,
            "struct S { rows: [Word] } impl S { fn skip(sink self) -> S { S { rows: first(self.rows) } } }",
            "see(S { rows: a[..] }.skip().rows)",
        ),
    ] {
        let src = format!("{PRE}{X}\n{f}\nfn main() -> Word {{ let a = [1, 2, 3]; {body} }}");
        assert_eq!(exit(&src), want, "{f}");
    }
    // What a method gives of the whole may be the parameter's own.
    let own = |of: &str| {
        format!(
            "{PRE}struct V {{ s: [Word], own: [Word; 2] }}
impl V {{ fn all(self) -> [Word] from self {{ self.own[..] }} }}
fn f(sink v: V) -> W {{ W {{ rows: {of}, at: 0 }} }}
fn main() -> Word {{ let a = [1, 2, 3]; see(f(V {{ s: a[..], own: [4, 5] }}).rows) }}"
        )
    };
    assert!(refused(&own("v.all()")).contains("cannot be returned"));
    assert!(refused(&own("first(v.own[..])")).contains("cannot be returned"));
    assert_eq!(exit(&own("first(v.s)")), 5);
}

/// A pattern's `let` drops its temporaries at the end of its statement,
/// and what it bound inside one is used after.
#[test]
fn a_let_pattern_does_not_bind_a_part_of_a_temporary() {
    let pairs = "fn prs() -> Vec[(Vec[Word], Word)] { let mut r: Vec[(Vec[Word], Word)] = Vec::new(); r.push((vec(3), 0)); r }
fn all(v: [(Vec[Word], Word)]) -> [(Vec[Word], Word)] from v { v }
struct N { v: [Word; 2] }
fn boxed() -> Box[(Vec[Word], Word)] { Box::new((vec(3), 0)) }";
    for init in ["prs()[0]", "prs()[..][0]", "all(prs()[..])[0]", "*boxed()"] {
        let body = format!("let (x, n) = {init}; let j = vec(1); see(x[..])");
        let e = refused(&format!("{PRE}{pairs}\nfn main() -> Word {{ {body} }}"));
        assert!(e.contains("`x` would view a temporary"), "{init}: {e}");
    }
    for (want, body) in [
        (6, "match prs()[0] { (x, n) => see(x[..]) }"),
        (6, "match *boxed() { (x, n) => see(x[..]) }"),
        (6, "let p = prs(); let (x, n) = all(p[..])[0]; see(x[..])"),
        (0, "let (_, n) = prs()[0]; n"),
        (6, "let (x, n) = (prs(), 1); see(x[0].0[..])"),
        (3, "let (x, n) = [([1, 2], 1)][0]; let k = [7, 7]; see(x[..])"),
        // Nothing is dropped, so it has the function's frame (as `{ [1, 2][..] }`).
        (3, "let (x, n) = [(N { v: [1, 2] }, 1)][0]; let k = [7, 7]; see(x.v[..])"),
    ] {
        assert_eq!(exit(&format!("{PRE}{pairs}\nfn main() -> Word {{ {body} }}")), want, "{body}");
    }
}

/// A block's own view of static data views nothing that ends.
#[test]
fn a_blocks_view_of_a_static_leaves_it() {
    let src =
        "static TAB: [Word; 3] = [1, 2, 3];\nfn main() -> Word { see({ let z = TAB[..]; z }) }";
    assert_eq!(exit(&format!("{PRE}{src}")), 6);
    let text = "fn show(s: [Tryte]) { print(\"{}\", s); }\nfn main() -> Word { show({ let z = \"abc\"; z[1..] }); 0 }";
    assert_eq!(run(text), (0, "bc".to_string()));
}

/// A view from `inout` may be written, and a slice in a field may not: its
/// type does not say whether what it views may.
#[test]
fn a_read_only_field_is_not_returned_from_inout() {
    let src = |f: &str| {
        let main = main_of(
            "let a = [1, 2, 3]; let mut w = W { rows: a[..], at: 0 }; let z = f(inout w); z[0] = 9; a[0]",
        );
        format!("{main}\n{f}")
    };
    for of in [
        "w.rows",
        "w.rows[1..]",
        "first(w.rows)",
        "w.all()",
        "{ let z = w.rows[..]; z }",
        "first({ let z = w.rows[..]; z })",
        "let z = first(w.rows); z",
        "let z = w.rows[..]; let y = z[1..]; y",
        "if true { w.rows } else { w.rows }",
        "match w { x => x.rows }",
        "return w.rows;",
    ] {
        let e = refused(&src(&format!("fn f(inout w: W) -> [Word] from w {{ {of} }}")));
        assert!(e.contains("read-only"), "{of}: {e}");
    }
    for of in [
        "q.v[0].d[..]",
        "match q.v[0] { x => x.d[..] }",
        "for x in q.v { return x.d[..]; } q.own[..]",
    ] {
        let part = "struct Q { v: [N3], own: [Word; 2] } struct N3 { d: [Word; 2] }";
        let f = format!("fn f(inout q: Q) -> [Word] from q {{ {of} }}");
        let e = refused(&format!("{}\n{part}\n{f}", main_of("0")));
        assert!(e.contains("read-only"), "{of}: {e}");
    }
    // What the parameter owns may be, by any of these ways.
    for (want, of) in [
        (9, "v[..]"),
        (9, "{ let z = v[..]; z }"),
        (1, "firstm(inout v[..])"),
        (9, "wholev(inout v)"),
    ] {
        let main = main_of("let mut a = vec(3); let z = f(inout a); z[0] = 9; a[0]");
        let f = format!(
            "fn wholev(inout v: Vec[Word]) -> [Word] from v {{ v[..] }}\nfn f(inout v: Vec[Word]) -> [Word] from v {{ {of} }}"
        );
        assert_eq!(exit(&format!("{main}\n{f}")), want, "{of}");
    }
}

/// The view a call gives of a value that holds one is kept for the call.
#[test]
fn a_view_of_a_holder_is_kept_while_the_call_changes_it() {
    let src = main_of("let r = [vec(3)]; let mut x = H { s: r[..], n: 0 }; h(inout x)")
        + "\nstruct H { s: [Vec[Word]], n: Word }
impl H { fn al(self) -> [Vec[Word]] from self { self.s } }
fn kv(inout x: H) -> Word { x.n = 1; 0 }
fn h(inout x: H) -> Word { plus(x.al()[0][..], kv(inout x)) }";
    let e = refused(&src);
    assert!(e.contains("cannot pass `x`"), "{e}");
}

/// What `inout` may give of several things is read-only if one of them is,
/// by whatever name, and what may be one in some instance is one.
#[test]
fn a_view_from_inout_is_of_nothing_read_only() {
    let pre = r#"fn first(s: [Word]) -> [Word] from s { s[1..] }
fn whole(v: [N]) -> [N] from v { v }
struct N { d: [Word; 3] }
struct W { rows: [Word] }
impl W { fn all(self) -> [Word] from self { self.rows } }
struct L { s: [Word], own: [Word; 3] }
impl L { fn o(self) -> [Word] from self { self.own[..] } }
static T: [Word; 3] = [1, 2, 3];
static X: [N; 1] = [N { d: [1, 2, 3] }];
fn wrap(v: N) -> W from v { W { rows: T[..] } }"#;
    let src = |f: &str, main: &str| format!("{pre}\n{f}\nfn main() -> Word {{ {main} }}");
    let refusals = [
        (
            "fn f(inout v: N) -> [Word] from v { let z = first(if v.d[0] == 5 { v.d[..] } else { first(T[..]) }); z }",
            "0",
        ),
        (
            "fn ft(s: [Tryte]) -> [Tryte] from s { s[1..] }
fn f(inout v: [Tryte]) -> [Tryte] from v { let z = ft(if v[0] == 1 { v } else { \"abc\" }); z }",
            "0",
        ),
        (
            "struct P { n: String } fn wp(v: [P]) -> [P] from v { v }
fn f(inout v: [P]) -> [Tryte] from v { wp(v)[0].n[..] }",
            "0",
        ),
        (
            "fn ws(v: [String]) -> [String] from v { v } fn tx(s: String) -> [Tryte] from s { s[..] }
fn f(inout v: [String]) -> [Tryte] from v { tx(ws(v)[0]) }",
            "0",
        ),
        (
            "fn f(inout v: N) -> [Word] from v { let z = first(if v.d[0] == 5 { v.d[..] } else { T[..] }); z }",
            "let mut v = N { d: [4, 5, 6] }; let z = f(inout v); z[0] = 9; T[1]",
        ),
        (
            "fn f(inout v: [N]) -> [Word] from v { for x in whole(if v[0].d[0] == 5 { v } else { X[..] }) { return x.d[..]; } v[0].d[..] }",
            "let mut v = [N { d: [4, 5, 6] }]; let z = f(inout v[..]); z[0] = 9; X[0].d[0]",
        ),
        (
            "fn f(inout v: [N]) -> [Word] from v { match whole(if v[0].d[0] == 5 { v } else { X[..] })[0] { x => x.d[..] } }",
            "let mut v = [N { d: [4, 5, 6] }]; let z = f(inout v[..]); z[0] = 9; X[0].d[0]",
        ),
        (
            "fn t(v: [String]) -> [Tryte] from v { v[0][..] } fn f(inout v: Vec[String]) -> [Tryte] from v { t(v[..]) }",
            "let mut v: Vec[String] = Vec::new(); v.push(String::of(\"x\")); let z = f(inout v); z[0] = 5; v.len()",
        ),
        (
            "trait Tr { fn view(self) -> [Word] from self; } impl Tr for W { fn view(self) -> [Word] from self { self.rows } } struct G[A] { t: A } fn f[A: Tr](inout g: G[A]) -> [Word] from g { g.t.view() }",
            "let a = [1, 2, 3]; let mut g = G { t: W { rows: a[..] } }; let z = f(inout g); z[0] = 9; a[0]",
        ),
        (
            "fn f(inout v: String) -> [Tryte] from v { v[..] }",
            "let mut v = String::of(\"x\"); let z = f(inout v); z[0] = 5; v.len()",
        ),
        (
            "struct S { n: String } impl S { fn t(self) -> [Tryte] from self { self.n[..] } } fn f(inout v: S) -> [Tryte] from v { v.t() }",
            "let mut v = S { n: String::of(\"x\") }; let z = f(inout v); z[0] = 5; v.n.len()",
        ),
        (
            "fn f(inout v: N) -> [Word] from v { wrap(v).rows }",
            "let mut v = N { d: [4, 5, 6] }; let z = f(inout v); z[0] = 9; T[0]",
        ),
        (
            "fn f(inout w: L) -> [Word] from w { let z = first(if w.own[0] == 5 { w.own[..] } else { w.s }); z }",
            "let a = [1, 2, 3]; let mut w = L { s: a[..], own: [4, 5, 6] }; let z = f(inout w); z[0] = 9; a[1]",
        ),
        (
            "struct Q { v: [N], own: [N; 1] } fn f(inout w: Q) -> [Word] from w { match whole(if w.own[0].d[0] == 5 { w.own[..] } else { w.v })[0] { y => y.d[..] } }",
            "0",
        ),
        (
            "struct Q { v: [N], own: [N; 1] } fn f(inout w: Q) -> [Word] from w { for y in whole(if w.own[0].d[0] == 5 { w.own[..] } else { w.v }) { return y.d[..]; } w.own[0].d[..] }",
            "0",
        ),
        (
            "trait Tr { fn view(self) -> [Word] from self; fn mm(inout self) -> [Word] from self { self.view() } }",
            "0",
        ),
        (
            "fn f(inout v: [N]) -> [Word] from v { match whole({ let z = X[..]; if v[0].d[0] == 5 { v } else { z } })[0] { x => x.d[..] } }",
            "0",
        ),
    ];
    for (f, main) in refusals {
        let e = refused(&src(f, main));
        assert!(e.contains("read-only"), "{f}: {e}");
    }
    // What the parameter owns is written through the view.
    let owned = [
        (
            9,
            "fn id[A](s: [A]) -> [A] from s { s } fn f[A](inout v: [A]) -> [A] from v { id(v) }",
            "let mut v = [1, 2]; let z = f(inout v[..]); z[0] = 9; v[0]",
        ),
        (
            9,
            "fn ro[A](v: Vec[A]) -> [A] from v { v[..] } fn f[A](inout v: Vec[A]) -> [A] from v { ro(v) }",
            "let mut v: Vec[Word] = Vec::new(); v.push(1); let z = f(inout v); z[0] = 9; v[0]",
        ),
        (
            9,
            "fn f(inout w: L) -> [Word] from w { w.own[..] }",
            "let a = [1, 2, 3]; let mut w = L { s: a[..], own: [4, 5, 6] }; let z = f(inout w); z[0] = 9; w.own[0]",
        ),
        (
            9,
            "struct K { v: [N; 1], s: [Word] } fn f(inout w: K) -> [Word] from w { for x in w.v[..] { return x.d[..]; } w.v[0].d[..] }",
            "let a = [1, 2, 3]; let mut w = K { v: [N { d: [4, 5, 6] }], s: a[..] }; let z = f(inout w); z[0] = 9; w.v[0].d[0]",
        ),
        (
            9,
            "fn f(inout v: N) -> [Word] from v { if v.d[0] == 5 { v.d[..] } else { v.d[1..] } }",
            "let mut v = N { d: [4, 5, 6] }; let z = f(inout v); z[0] = 9; v.d[1]",
        ),
        (
            9,
            "fn f(inout w: M2) -> [Word] from w { for x in whole(if w.a[0].d[0] == 5 { w.a[..] } else { w.b[..] }) { return x.d[..]; } w.a[0].d[..] } struct M2 { a: [N; 1], b: [N; 1] }",
            "let mut w = M2 { a: [N { d: [4, 5, 6] }], b: [N { d: [7, 8, 9] }] }; let z = f(inout w); z[1] = 9; w.b[0].d[1]",
        ),
    ];
    for (want, f, main) in owned {
        assert_eq!(exit(&src(f, main)), want, "{f}");
    }
    // A reader that moves on gives its view in a struct.
    let next = "struct Cur { t: [Word], at: Word }
impl Cur { fn next(inout self) -> W from self { self.at += 1; W { rows: self.t[self.at..] } } }";
    let main =
        "let a = [1, 2, 3]; let mut c = Cur { t: a[..], at: 0 }; let w = c.next(); w.rows[0]";
    assert_eq!(exit(&src(next, main)), 2);
}

/// A `for`'s name reaches every view of what it runs over.
#[test]
fn a_loops_name_is_not_returned_when_one_view_is_of_a_local() {
    let pre = "struct N { d: [Word; 3] }
fn whole(v: [N]) -> [N] from v { v }
fn main() -> Word { 0 }";
    for of in ["if k == 0 { v } else { b[..] }", "whole(if k == 0 { v } else { b[..] })"] {
        for (to, give, end) in [
            ("[Word]", "x.d[..]", "v[0].d[..]"),
            ("W", "W { rows: x.d[..] }", "W { rows: v[0].d[..] }"),
        ] {
            let e = refused(&format!(
                "{pre}
struct W {{ rows: [Word] }}
fn f(v: [N], k: Word) -> {to} from v {{
    let b = [N {{ d: [4, 5, 6] }}];
    for x in {of} {{ return {give}; }}
    {end}
}}"
            ));
            assert!(e.contains("returned") || e.contains("returns a view"), "{of}, {to}: {e}");
        }
    }
}

const PARTS: &str = "struct Y { d: [Word; 2], n: Word }
struct B { y: Y, k: Word }
struct S { s: [Word] }
fn wy(v: [Y]) -> [Y] from v { v }
fn wb(v: [B]) -> [B] from v { v }
fn wd(v: [[Word; 2]]) -> [[Word; 2]] from v { v }
fn wv(v: [Vec[Word]]) -> [Vec[Word]] from v { v }
fn wx(v: [Box[Y]]) -> [Box[Y]] from v { v }
fn gd(y: Y) -> [Word] from y { y.d[..] }
impl Y { fn all(self) -> [Word] from self { self.d[..] } }
fn y(k: Word) -> Y { Y { d: [k, k + 1], n: 0 } }
fn vw() -> Vec[Word] { let mut v: Vec[Word] = Vec::new(); v.push(1); v.push(2); v }
fn junk(k: Word) -> Word { let a = [k; 40]; let mut t = 0; for x in a[..] { t += x; } t }
fn set(inout v: [Y]) -> Word { v[0].d[0] = 9; 0 }
fn clr(inout v: Vec[Vec[Word]]) -> Word { v[0] = Vec::new(); let k = vw(); 0 }
fn sum(a: Vec[Word], k: Word) -> Word { a[0] + a[1] + k }
fn eq(a: Y, k: Word) -> Word { a.d[0] * 10 + k }
";

/// A part of what a call's view reaches is used where it is: a view of a
/// copy would be of the function's own frame.
#[test]
fn a_part_of_a_calls_view_is_not_copied() {
    for (of, made, parts) in [
        (
            "[Y]",
            "[y(1)]",
            &[
                "wy(v)[0].d[..]",
                "wy(v)[k].d[..]",
                "gd(wy(v)[0])",
                "wy(v)[0].all()",
                "match wy(v)[0] { x => x.d[..] }",
            ][..],
        ),
        ("[B]", "[B { y: y(1), k: 3 }]", &["wb(v)[0].y.d[..]", "gd(wb(v)[k].y)"]),
        ("[[Word; 2]]", "[[1, 2]]", &["wd(v)[0][..]"]),
        ("[Vec[Word]]", "[vw()]", &["wv(v)[0][..]"]),
        ("[Box[Y]]", "[Box::new(y(1))]", &["(*wx(v)[0]).d[..]", "gd(*wx(v)[0])"]),
    ] {
        for part in parts {
            for (to, give, read) in
                [("[Word]", (*part).to_string(), "z"), ("S", format!("S {{ s: {part} }}"), "z.s")]
            {
                let src = format!(
                    "{PARTS}fn f(v: {of}, k: Word) -> {to} from v {{ {give} }}
fn main() -> Word {{ let v = {made}; let z = f(v[..], 0); let j = junk(7); {read}[0] * 10 + {read}[1] }}"
                );
                assert_eq!(exit(&src), 12, "{give}");
            }
        }
    }
}

/// So nothing changes it meanwhile, and a pattern that binds one borrows
/// it, unless it is a scalar, which is copied.
#[test]
fn a_part_used_where_it_is_does_not_change_meanwhile() {
    let ys = "let mut v = [y(1), y(2)];";
    let vs = "let mut v: Vec[Vec[Word]] = Vec::new(); v.push(vw());";
    let src = |made: &str, e: &str| format!("{PARTS}fn main() -> Word {{ {made} {e} }}");
    for (made, e) in [
        (ys, "eq(wy(v[..])[0], set(inout v[..]))"),
        (ys, "if wy(v[..])[0].d == { set(inout v[..]); [9, 2] } { 1 } else { 0 }"),
        (ys, "match wy(v[..])[0] { Y { d, .. } => { set(inout v[..]); d[0] } }"),
        (ys, "match v[0] { Y { d, .. } => { set(inout v[..]); d[0] } }"),
        (vs, "wv(v[..])[0][clr(inout v)]"),
        (vs, "sum(wv(v[..])[0], clr(inout v))"),
        (
            "let mut v: Vec[Y] = Vec::new(); v.push(y(1));",
            "match v[0] { Y { d, .. } => { v = Vec::new(); d[0] } }",
        ),
    ] {
        let e2 = refused(&src(made, e));
        assert!(e2.contains("borrow"), "{e}: {e2}");
    }
    // To the function it is a copy all the same, and not the caller's.
    let e = refused(&format!(
        "{PARTS}fn f(v: [Y]) -> [Word] from v {{ match wy(v)[0] {{ Y {{ d, .. }} => d[..] }} }}
fn main() -> Word {{ 0 }}"
    ));
    assert!(e.contains("a slice of `v`"), "{e}");
    for (want, e) in [
        (0, "match v[0] { Y { n, .. } => { v[0].n = 9; n } }"),
        (1, "match v[0] { Y { d, .. } => { let q = d; set(inout v[..]); q[0] } }"),
        (1, "let d = wy(v[..])[0].d; set(inout v[..]); d[0]"),
        (20, "eq([y(2)][0], 0)"),
        (2, "let q = y(1); match q { Y { d, .. } => d[0] + q.d[0] }"),
    ] {
        assert_eq!(exit(&src(ys, e)), want, "{e}");
    }
}
