//! `Box` (docs/tryst.md section 30, src/library/boxed.tst): `new`,
//! `into_inner`, and `*b` as a place in the box.

mod common;

use common::*;

const NOISY: &str = "
static mut LOG: Word = 0;
struct Noisy { id: Word }
impl Drop for Noisy {
    fn drop(inout self) { unsafe { LOG = LOG * 10 + self.id; } }
}
fn n(id: Word) -> Noisy { Noisy { id: id } }
fn note(d: Word) { unsafe { LOG = LOG * 10 + d; } }
";

fn log(b: &str) -> i64 {
    exit(&format!("{NOISY}fn work() {{ {b} }}\nfn main() -> Word {{ work(); unsafe {{ LOG }} }}"))
}

fn says(b: &str, msg: &str) {
    let e = refused(&format!("{NOISY}{b}"));
    assert!(e.contains(msg), "error {e:?} does not say {msg:?}\n{b}");
}

#[test]
fn a_boxs_contents_are_read_and_changed_in_place() {
    let src = "
        struct P { t: Tryte, x: Word, a: [Word; 3] }
        fn up(inout w: Word) { w += 1; }
        fn sum(s: [Word]) -> Word { let mut t = 0; for x in s { t += x; } t }
        fn main() -> Word {
            let mut b = Box::new(P { t: 1, x: 2, a: [3, 4, 5] });
            (*b).x += 10;
            up(inout (*b).x);
            (*b).a[1] = 40;
            up(inout (*b).a[2]);
            let mut t: Box[Tryte] = Box::new(7);
            *t = *t + 1;
            let mut u = Box::new(());
            *u = ();
            let mut bb = Box::new(Box::new(5));
            **bb = **bb * 2;
            assert_eq(sum((*b).a[..]), 49);
            (*b).x * 1000 + *t as Word * 100 + **bb + (*b).t as Word
        }";
    assert_eq!(exit(src), 13_811);
}

#[test]
fn a_box_drops_what_it_holds_once() {
    for (b, want) in [
        ("let b = Box::new(n(1)); note(9);", 91),
        ("let b = Box::new(n(1)); let x = b.into_inner(); note(9);", 91),
        ("let b = Box::new(n(1)); b.into_inner(); note(9);", 19),
        ("let mut b = Box::new(n(1)); *b = n(2); note(9);", 192),
        ("let mut b = Box::new(n(1)); b = Box::new(n(2)); note(9);", 192),
        ("let b = Box::new(n(1)); drop(b); note(9);", 19),
        ("let b = Box::new(Box::new(n(1))); note(9);", 91),
        ("let mut b = Box::new((n(1), n(2))); (*b).0 = n(3); note(9);", 1_932),
    ] {
        assert_eq!(log(b), want, "{b}");
    }
}

#[test]
fn a_boxs_contents_do_not_move_out() {
    let msg = "`into_inner()` gives up the box";
    says("fn main() { let b = Box::new(n(1)); let x = *b; }", msg);
    says("fn main() { let b = Box::new(n(1)); drop(*b); }", msg);
    says("fn main() { let b = Box::new((n(1), 2)); let x = (*b).0; }", msg);
    says("fn f(b: Box[Option[Noisy]]) -> Noisy { (*b).unwrap() } fn main() {}", msg);
    // A match borrows the parts instead.
    assert_eq!(
        log("let b = Box::new(Some(n(4)));
             match *b { Some(x) => note(x.id), None => {} }
             note(9);"),
        494
    );
}

#[test]
fn a_box_is_borrowed_as_a_field_is() {
    says(
        "fn main() { let mut b = Box::new([1, 2]); let s = (*b)[..]; *b = [3, 4]; s[0]; }",
        "borrows `(*b)[..]`",
    );
    says(
        "fn main() { let b = Box::new([1, 2]); let s = (*b)[..]; drop(b); s[0]; }",
        "borrows `(*b)[..]`",
    );
    says("fn main() { let b = Box::new(1); *b = 2; }", "declare it `let mut b`");
    says("fn f(b: Box[Word]) { *b = 2; } fn main() {}", "take it `inout b`");
    // Two fields of it are two places.
    assert_eq!(
        exit(
            "fn both(inout a: Word, inout b: Word) { a += 1; b += 2; }
             fn main() -> Word {
                 let mut b = Box::new((1, 2));
                 both(inout (*b).0, inout (*b).1);
                 (*b).0 * 10 + (*b).1
             }"
        ),
        24
    );
}

#[test]
fn a_box_of_a_borrow_is_refused() {
    says("fn f(b: Box[[Word]]) {} fn main() {}", "a borrow cannot be a type argument");
    let msg = "holds a borrow, so it cannot go into a collection";
    says("struct View { s: [Word] } fn f(b: Box[View]) {} fn main() {}", msg);
    says(
        "struct View { s: [Word] }
         fn main() { let a = [1]; let b = Box::new(View { s: a[..] }); }",
        "go into a collection",
    );
}

#[test]
fn a_raw_pointer_still_needs_unsafe() {
    says("fn f(p: *const Word) -> Word { *p } fn main() {}", "unsafe");
}

#[test]
fn a_closure_changes_what_a_box_holds() {
    assert_eq!(
        exit(
            "fn main() -> Word {
                 let mut b = Box::new(1);
                 let mut up = fn() { *b += 1; };
                 up();
                 up();
                 *b
             }"
        ),
        3
    );
}

#[test]
fn a_tree_of_boxes() {
    let src = "
        struct Node { key: Word, left: Option[Box[Node]], right: Option[Box[Node]] }
        fn add(inout at: Option[Box[Node]], key: Word) {
            match at {
                None => { at = Some(Box::new(Node { key: key, left: None, right: None })); }
                Some(b) => {
                    if key < (*b).key { add(inout (*b).left, key) }
                    else { add(inout (*b).right, key) }
                }
            }
        }
        fn walk(at: Option[Box[Node]], inout t: Word) {
            match at {
                None => {}
                Some(b) => {
                    walk((*b).left, inout t);
                    t = t * 10 + (*b).key;
                    walk((*b).right, inout t);
                }
            }
        }
        fn main() -> Word {
            let mut root: Option[Box[Node]] = None;
            let keys = [5, 2, 8, 1, 9, 3];
            for k in keys[..] { add(inout root, k); }
            let mut t = 0;
            walk(root, inout t);
            t
        }";
    assert_eq!(exit(src), 123_589);
}

#[test]
fn ten_thousand_boxes_drop() {
    let src = "
        static mut GONE: Word = 0;
        struct Link { next: Option[Box[Link]] }
        impl Drop for Link { fn drop(inout self) { unsafe { GONE += 1; } } }
        fn work() {
            let mut head: Option[Box[Link]] = None;
            for i in 0..10000 { head = Some(Box::new(Link { next: head })); }
        }
        fn main() -> Word { work(); unsafe { GONE } }";
    assert_eq!(run_on(src, 10, STEPS), (10_000, String::new()));
}

/// `*b` lasts as long as `b` does: of a temporary box, to the end of the
/// statement.
#[test]
fn a_temporary_boxs_contents_end_with_it() {
    let mk = "fn mk() -> Box[[Word; 2]] { Box::new([1, 2]) }\n";
    let msg = "temporary";
    says(&format!("{mk}fn main() {{ let s = (*mk())[..]; s[0]; }}"), msg);
    says(
        &format!(
            "{mk}struct W {{ v: [Word] }}\nfn main() {{ let w = W {{ v: (*mk())[..] }}; w.v[0]; }}"
        ),
        msg,
    );
    says("fn main() { let x = *Box::new(n(1)); }", "cannot be moved out of a `Box`");
    says("fn main() { *Box::new(1) = 2; }", "not a place");
    assert_eq!(
        exit(
            "#[derive(Copy, Clone)] struct P { a: Word, b: Word }
             fn see(p: P) -> Word { p.a * 10 + p.b }
             fn sum(s: [Word]) -> Word { s[0] + s[1] }
             fn main() -> Word {
                 let p = *Box::new(P { a: 1, b: 2 });
                 let q = (*Box::new(P { a: 3, b: 4 })).b;
                 see(*Box::new(p)) * 1000 + q * 100 + sum((*Box::new([5, 6]))[..])
             }"
        ),
        12_411
    );
    assert_eq!(
        log("match *Box::new(Some(n(4))) { Some(x) => note(x.id), None => {} } note(9);"),
        449
    );
}

/// 300 boxes of 300 trytes would need many times the RAM there is.
#[test]
fn the_memory_is_used_again() {
    for round in ["", "b.into_inner();", "let c = b;", "drop(b);"] {
        let src = format!(
            "fn work(a: [Word; 100]) {{ let b = Box::new(a); {round} }}
             fn main() -> Word {{ let a = [1; 100]; for i in 0..300 {{ work(a); }} 7 }}"
        );
        assert_eq!(run_on(&src, 1, STEPS), (7, String::new()), "{round}");
    }
}
