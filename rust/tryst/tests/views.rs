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
fn ofv(v: Vec[Word]) -> [Word] from v { v[..] }
fn mid(m: [[Word; 2]]) -> [[Word; 2]] from m { m }
fn wipe(inout m: [[Word; 2]; 2]) -> [Word; 2] { m = [[9, 9], [9, 9]]; [9, 9] }
fn firstm(inout s: [Word]) -> [Word] from s { s[1..] }
fn set(inout s: [Word], k: Word) -> Word { s[0] = k; s[0] }
";

fn main_of(b: &str) -> String {
    format!("{PRE}fn main() -> Word {{ {b} }}")
}

/// Each of `bodies` is refused, with one of `why` in the error.
fn all_refused(bodies: &[&str], why: &[&str]) {
    let errors = bodies.iter().map(|b| (b, refused(&main_of(b))));
    let wrong: Vec<_> = errors.filter(|(_, e)| !why.iter().any(|w| e.contains(w))).collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn what_a_view_leads_to_is_not_changed_while_it_is_used() {
    let bodies = [
        "let mut r = rows(); match whole(r[..])[0] { x => { empty(inout r); return see(x[..]); } }",
        "let mut a = vec(3); if let Some(v) = Some(first(a[..])) { change(inout a); see(v) } else { 0 }",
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
    all_refused(&bodies, &["while", "borrow"]);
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
