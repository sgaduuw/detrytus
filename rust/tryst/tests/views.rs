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
