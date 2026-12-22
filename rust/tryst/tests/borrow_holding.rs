//! Borrow-holding types (docs/tryst.md section 26): a struct, enum or
//! tuple that holds a slice, or a value that does, lives in a local to
//! the end of its block, keeps what it borrows borrowed while it is used,
//! and is refused where the borrow could outlive what it borrows.

mod common;

use common::*;
use detrytus_tryst::check::check;
use detrytus_tryst::compile;
use detrytus_tryst::types::{Ty, as_written, holds_borrow};

/// Refused with an error on `line` that says `msg`. A program without a
/// `main` gets one after its last line.
fn refused_at(src: &str, line: usize, msg: &str) {
    let src =
        &if src.contains("fn main") { src.to_string() } else { format!("{src}fn main() {{}}\n") };
    match with_file(src, |p| compile(p)) {
        Ok(_) => panic!("compiled, but should be refused with {msg:?}:\n{src}"),
        Err(f) => {
            let e = &f.error;
            assert!(e.message.contains(msg), "error {e:?} does not say {msg:?}\n{src}");
            assert_eq!(e.line, line, "error {e:?} is not on line {line}\n{src}");
        }
    }
}

const WINDOW: &str = "struct Window { rows: [Word], at: Word }
impl Window {
    fn get(self) -> Word { self.rows[self.at] }
}
";

fn with_window(body: &str) -> String {
    format!("{WINDOW}{body}")
}

#[test]
fn a_struct_with_a_slice_field_lives_in_a_block() {
    // Section 26's own example, less what needs the prelude's `copied`.
    let src = with_window(
        "fn read(v: [Word]) -> Word {
    let w = Window { rows: v[1..4], at: 0 };
    w.get()
}
fn main() -> Word {
    let v = [1, 2, 3, 4, 5];
    let w = Window { rows: v[..], at: 4 };
    read(v[..]) * 10 + w.get()
}
",
    );
    assert_eq!(exit(&src), 25);
    // A variant may hold one too, and a tuple.
    let src = with_window(
        "enum Part { Empty, Win(Window), Raw([Word]) }
fn len(p: Part) -> Word {
    match p { Part::Empty => 0, Part::Win(w) => w.get(), Part::Raw(_) => 1 }
}
fn main() -> Word {
    let a = [7, 8, 9];
    let p = Part::Win(Window { rows: a[..], at: 1 });
    let t = (Part::Raw(a[1..3]), 4);
    len(p) * 10 + len(t.0) + t.1
}
",
    );
    assert_eq!(exit(&src), 85);
}

#[test]
fn borrow_holding_is_inferred() {
    let src = with_window(
        "struct Outer { w: Window, n: Word }
struct Plain { n: Word, a: [Word; 2] }
struct Ptr { p: *const [Word; 2] }
fn main() {}
",
    );
    let p = with_file(&src, |p| detrytus_tryst::load(p)).unwrap();
    let t = check(p).unwrap();
    let id = |name: &str| {
        let i = t.program.items.iter().position(|(path, _)| path.last().unwrap() == name);
        detrytus_tryst::resolve::ItemId(i.unwrap_or_else(|| panic!("no {name}")))
    };
    let adt = |name| Ty::Adt(id(name), Vec::new());
    let holds = |ty: &Ty| holds_borrow(ty, &t.adts, &as_written);
    assert!(holds(&Ty::Slice(Box::new(Ty::Word))));
    assert!(holds(&adt("Window")));
    assert!(holds(&adt("Outer")), "a field that holds one makes the struct hold one");
    assert!(!holds(&adt("Plain")));
    assert!(!holds(&adt("Ptr")), "a raw pointer is not a borrow");
    assert!(holds(&Ty::Tuple(vec![Ty::Word, adt("Window")])));
    let option = |a: Ty| Ty::Adt(id("Option"), vec![a]);
    assert!(holds(&option(adt("Window"))), "a type argument that holds one");
    assert!(!holds(&option(Ty::Word)));
    assert!(!holds(&Ty::Param(id("Window"), 0)), "a generic body's parameter is its instances'");
}

#[test]
fn it_cannot_be_returned_unless_projected() {
    refused_at(
        &with_window("fn leak(v: [Word]) -> Window {\n    Window { rows: v, at: 0 }\n}\n"),
        6,
        "`Window` holds a borrow of `v`, so it cannot be returned",
    );
    refused_at(
        &with_window(
            "fn leak(v: [Word]) -> Window {\n    let w = Window { rows: v[1..], at: 0 };\n    w\n}\n",
        ),
        7,
        "`w` holds a borrow of `v`, so it cannot be returned",
    );
    refused_at(
        &with_window(
            "fn leak() -> Window {\n    let a = [1, 2];\n    return Window { rows: a[..], at: 0 };\n}\n",
        ),
        7,
        "`Window` holds a borrow of `a`, so it cannot be returned",
    );
    // `from` names the parameter, and the caller's result borrows the
    // argument as a view would.
    let src = with_window(
        "fn window(v: [Word], at: Word) -> Window from v {
    let w = Window { rows: v[1..], at: at };
    if at > 0 { w } else { Window { rows: v, at: 0 } }
}
fn main() -> Word {
    let a = [1, 2, 3];
    let w = window(a[..], 1);
    w.get() + window(a[..], 0).get()
}
",
    );
    assert_eq!(exit(&src), 4);
    // A `from` that names another parameter does not cover it.
    refused_at(
        &with_window(
            "fn window(v: [Word], u: [Word]) -> Window from v {\n    Window { rows: u, at: 0 }\n}\n",
        ),
        6,
        "`Window` holds a borrow of `u`, so it cannot be returned",
    );
    // The result of a call that views a temporary cannot be kept.
    refused_at(
        &with_window(
            "fn window(v: [Word]) -> Window from v { Window { rows: v, at: 0 } }
fn make() -> [Word; 2] { [1, 2] }
fn main() -> Word {
    let w = window(make()[..]);
    w.get()
}
",
        ),
        8,
        "would view a temporary",
    );
    // `from` still needs a result that holds what it names.
    refused_at("fn f(v: [Word]) -> Word from v { 1 }", 1, "is not a slice and holds no borrow");
}

#[test]
fn it_cannot_be_a_field_of_a_plain_struct() {
    // A struct with a borrow-holding field is borrow-holding itself
    // (section 26), so no plain struct holds one: the rule is about where
    // the outer struct may go, and its errors name it.
    let src = with_window(
        "struct Outer { w: Window, n: Word }
fn main() -> Word {
    let a = [5, 6];
    let o = Outer { w: Window { rows: a[..], at: 1 }, n: 1 };
    o.w.get() + o.n
}
",
    );
    assert_eq!(exit(&src), 7);
    refused_at(
        &with_window(
            "struct Outer { w: Window }\nfn leak(v: [Word]) -> Outer {\n    let w = Window { rows: v, at: 0 };\n    Outer { w: w }\n}\n",
        ),
        8,
        "`Outer` holds a borrow of `v`, so it cannot be returned",
    );
    refused_at(
        &with_window(
            "struct Outer { w: Window }\nstatic O: Outer = Outer { w: Window { rows: \"\", at: 0 } };\n",
        ),
        6,
        "a borrow cannot be a static: `Outer` holds one",
    );
}

#[test]
fn a_borrow_holding_type_argument_makes_the_instance_borrow_holding() {
    let src = with_window(
        "fn main() -> Word {
    let a = [3, 4];
    let o = Some(Window { rows: a[..], at: 1 });
    if let Some(w) = o { w.get() } else { 0 }
}
",
    );
    assert_eq!(exit(&src), 4);
    // `Option[Window]` held in a field makes that struct borrow-holding,
    // and returning it is refused naming the borrow.
    refused_at(
        &with_window(
            "struct Keep { o: Option[Window] }\nfn leak(v: [Word]) -> Keep {\n    let o = Some(Window { rows: v, at: 0 });\n    Keep { o: o }\n}\n",
        ),
        8,
        "`Keep` holds a borrow of `v`, so it cannot be returned",
    );
    // The value bound out of it holds what it held.
    refused_at(
        &with_window(
            "fn main() -> Word {\n    let mut a = [3, 4];\n    let o = Some(Window { rows: a[..], at: 1 });\n    if let Some(w) = o {\n        a[0] = 1;\n        return w.get();\n    }\n    0\n}\n",
        ),
        9,
        "cannot assign to `a[0]`",
    );
}

#[test]
fn its_source_stays_borrowed_until_the_block_ends() {
    // Refused while the value that holds the borrow is still used.
    refused_at(
        &with_window(
            "fn main() -> Word {
    let mut a = [1, 2, 3];
    let mut t = 0;
    {
        let w = Window { rows: a[..], at: 2 };
        a[2] = 9;
        t = w.get();
    }
    t
}
",
        ),
        10,
        "cannot assign to `a[2]`: `w` (line 9) borrows `a[..]` and is used later",
    );
    refused_at(
        &with_window(
            "fn bump(inout a: [Word; 3]) { a[0] += 1; }
fn main() -> Word {
    let mut a = [1, 2, 3];
    let w = Window { rows: a[..], at: 2 };
    bump(inout a);
    w.get()
}
",
        ),
        9,
        "cannot pass `a` `inout`",
    );
    // Moved into another, the borrow goes with it.
    refused_at(
        &with_window(
            "fn main() -> Word {
    let mut a = [1, 2, 3];
    let w = Window { rows: a[..], at: 2 };
    let v = w;
    a[2] = 9;
    v.get()
}
",
        ),
        9,
        "`v` (line 8) borrows `a[..]` and is used later",
    );
    // After the block, and after the last use, the source is free.
    let src = with_window(
        "fn main() -> Word {
    let mut a = [1, 2, 3];
    let mut t = 0;
    {
        let w = Window { rows: a[..], at: 2 };
        t = w.get();
        a[0] = 10;
    }
    a[2] = 9;
    t + a[2] + a[0]
}
",
    );
    assert_eq!(exit(&src), 22);
}

/// A hand-written iterator over a slice, as the prelude's `Copied` will
/// be.
const ITER: &str = "struct Iter { s: [Word], i: Word }
impl Iter {
    fn next(inout self) -> Option[Word] {
        if self.i >= self.s.len() { return None; }
        self.i += 1;
        Some(self.s[self.i - 1])
    }
}
fn iter(v: [Word]) -> Iter from v { Iter { s: v, i: 0 } }
struct Holder { it: Iter, n: Word }
fn wrap(sink it: Iter) -> Holder { Holder { it: it, n: 1 } }
";

fn with_iter(body: &str) -> String {
    format!("{ITER}{body}")
}

#[test]
fn an_iterator_over_a_local_does_not_escape() {
    let src = with_iter(
        "fn main() -> Word {
    let a = [1, 2, 3, 4];
    let mut h = wrap(iter(a[1..]));
    let mut t = 0;
    while let Some(x) = h.it.next() { t += x; }
    t + h.n
}
",
    );
    assert_eq!(exit(&src), 10);
    // Returned from the function whose local it iterates.
    refused_at(
        &with_iter("fn leak() -> Iter {\n    let a = [1, 2, 3];\n    iter(a[..])\n}\n"),
        14,
        "`Iter` holds a borrow of `a`, so it cannot be returned",
    );
    refused_at(
        &with_iter(
            "fn leak() -> Holder {\n    let a = [1, 2, 3];\n    let it = iter(a[..]);\n    wrap(it)\n}\n",
        ),
        15,
        "`Holder` holds a borrow of `a`, so it cannot be returned",
    );
    // Stored in a struct field that outlives the block.
    refused_at(
        &with_iter(
            "fn main() -> Word {
    let a = [1, 2, 3];
    let mut h = wrap(iter(a[..]));
    {
        let b = [4, 5];
        h.it = iter(b[..]);
    }
    h.n
}
",
        ),
        17,
        "`Iter` holds a borrow of `b`, so it cannot be assigned to a binding declared outside its block",
    );
    // A parameter outlives the call, and its caller cannot see what is
    // put in it.
    refused_at(
        &with_iter("fn swap_in(inout h: Holder, v: [Word]) {\n    h.it = iter(v);\n}\n"),
        13,
        "`Iter` holds a borrow of `v`, so it cannot be assigned to a parameter",
    );
    // Put in a collection.
    refused_at(
        &with_iter(
            "fn main() -> Word {\n    let a = [1, 2, 3];\n    let it = iter(a[..]);\n    let all = [it];\n    0\n}\n",
        ),
        15,
        "`it` holds a borrow of `a`, so it cannot go into a collection",
    );
    refused_at(
        &with_iter("fn f(its: [Iter; 2]) {}\n"),
        12,
        "`Iter` holds a borrow, so it cannot go into a collection",
    );
    // Passed through a `sink` parameter, the borrow comes back with the
    // new value: the caller's source stays borrowed.
    refused_at(
        &with_iter(
            "fn main() -> Word {\n    let mut a = [1, 2, 3];\n    let h = wrap(iter(a[..]));\n    a[0] = 0;\n    h.n\n}\n",
        ),
        15,
        "`h` (line 14) borrows `a[..]` and is used later",
    );
}

#[test]
fn a_slice_held_in_a_field_is_read_only() {
    // Whatever holds it, the view is shared: nothing writes through it.
    refused_at(
        &with_window(
            "fn main() -> Word {\n    let a = [1, 2];\n    let mut w = Window { rows: a[..], at: 0 };\n    w.rows[0] = 5;\n    w.get()\n}\n",
        ),
        8,
        "a slice held in a field is read-only, so it cannot be assigned to",
    );
    refused_at(
        &with_window(
            "fn clear(inout s: [Word]) { s[0] = 0; }\nfn main() -> Word {\n    let a = [1, 2];\n    let mut w = Window { rows: a[..], at: 0 };\n    clear(inout w.rows);\n    w.get()\n}\n",
        ),
        9,
        "a slice held in a field is read-only",
    );
    refused_at(
        &with_window("fn set(inout w: Window) {\n    match w.rows[0] { x => { x = 3; } }\n}\n"),
        6,
        "`x` is not mutable, so it cannot be assigned to",
    );
    // The value's own fields are its own.
    let src = with_window(
        "fn main() -> Word {\n    let a = [1, 2];\n    let mut w = Window { rows: a[..], at: 0 };\n    w.at = 1;\n    w.get()\n}\n",
    );
    assert_eq!(exit(&src), 2);
}

#[test]
fn a_generic_array_of_them_is_a_collection() {
    refused_at(
        &with_iter(
            "fn pair[T](sink a: T, sink b: T) -> [T; 2] { [a, b] }\nfn main() -> Word {\n    let a = [1, 2, 3];\n    let p = pair(iter(a[..]), iter(a[1..]));\n    0\n}\n",
        ),
        15,
        "`Iter` holds a borrow of `a`, so it cannot go into a collection",
    );
}

#[test]
fn a_temporary_matched_hands_its_borrows_to_the_bindings() {
    refused_at(
        &with_window(
            "fn main() -> Word {\n    let mut a = [3, 4];\n    if let Some(w) = Some(Window { rows: a[..], at: 1 }) {\n        a[1] = 0;\n        return w.get();\n    }\n    0\n}\n",
        ),
        8,
        "cannot assign to `a[1]`: `w` (line 7) borrows `a[..]` and is used later",
    );
}

#[test]
fn passed_to_a_call_it_keeps_its_borrows_to_the_call() {
    refused_at(
        &with_window(
            "fn both(w: Window, inout a: [Word; 3]) { a[0] = w.get(); }\nfn main() -> Word {\n    let mut a = [1, 2, 3];\n    let w = Window { rows: a[..], at: 2 };\n    both(w, inout a);\n    a[0]\n}\n",
        ),
        9,
        "cannot pass `a` `inout`: `w` (line 8) borrows `a[..]` and is used later",
    );
}

#[test]
fn a_slice_bound_by_let_does_not_view_a_temporary() {
    refused_at(
        "fn make() -> [Word; 3] { [1, 2, 3] }\nfn main() -> Word {\n    let s = make()[..];\n    s[1]\n}\n",
        3,
        "`s` would view a temporary, which ends with its statement",
    );
    refused_at(
        "fn main() -> Word {\n    let t = [4, 5, 6][1..];\n    t[0]\n}\n",
        2,
        "`t` would view a temporary",
    );
    // A string literal is static data, and a slice of a local is fine.
    assert_eq!(
        exit(
            "fn main() -> Word {\n    let s = \"ab\";\n    let a = [4, 5];\n    let v = a[1..];\n    s.len() + v[0]\n}\n"
        ),
        7
    );
}

#[test]
fn a_block_does_not_hand_a_call_a_view_of_its_own_binding() {
    // Passed straight to a call, the value is still used after the block
    // that made it, and what it views, ends.
    refused_at(
        &with_window(
            "fn g(w: Window) -> Word { w.get() }\nfn main() -> Word {\n    g({ let a = [1, 2]; Window { rows: a[..], at: 1 } })\n}\n",
        ),
        7,
        "holds a borrow of `a`, which cannot outlive its block",
    );
    refused_at(
        "fn first(v: [Word]) -> Word { v[0] }\nfn main() -> Word {\n    first({ let a = [1, 2]; a[..] })\n}\n",
        3,
        "holds a borrow of `a`, which cannot outlive its block",
    );
    refused_at(
        &with_iter(
            "fn main() -> Word {\n    let h = wrap({ let b = [4, 5]; iter(b[..]) });\n    h.n\n}\n",
        ),
        13,
        "holds a borrow of `b`, which cannot outlive its block",
    );
    // A block that views an outer binding may hand it on.
    let ok = with_window(
        "fn g(w: Window) -> Word { w.get() }\nfn main() -> Word {\n    let a = [1, 2];\n    g({ let i = 1; Window { rows: a[..], at: i } })\n}\n",
    );
    assert_eq!(exit(&ok), 2);
}

#[test]
fn a_part_read_off_a_block_does_not_view_its_own_binding() {
    refused_at(
        &with_window(
            "fn main() -> Word {\n    let x = ({ let a = [1, 2]; Window { rows: a[..], at: 1 } }).rows[1];\n    x\n}\n",
        ),
        6,
        "holds a borrow of `a`, which cannot outlive its block",
    );
    refused_at(
        "fn main() -> Word {\n    ({ let a = [1, 2]; a[..] })[1]\n}\n",
        2,
        "holds a borrow of `a`, which cannot outlive its block",
    );
    // Read off a block that views an outer binding, it is fine.
    let ok = with_window(
        "fn main() -> Word {\n    let a = [1, 2];\n    let x = ({ let i = 1; Window { rows: a[..], at: i } }).rows[1];\n    x + ({ let j = 0; a[..] })[j_or(0)]\n}\nfn j_or(n: Word) -> Word { n }\n",
    );
    assert_eq!(exit(&ok), 3);
}

#[test]
fn a_returned_slice_of_either_view_views_only_its_from() {
    refused_at(
        "fn pick(v: [Word], c: bool) -> [Word] from v {\n    let a = [1, 2, 3];\n    let s = (if c { v[..] } else { a[..] })[1..];\n    s\n}\n",
        4,
        "what it returns must be a slice of `v`",
    );
    let ok = "fn pick(v: [Word], c: bool) -> [Word] from v {\n    let s = (if c { v[..] } else { v[1..] })[1..];\n    s\n}\nfn main() -> Word {\n    let a = [1, 2, 3, 4];\n    pick(a[..], false)[0]\n}\n";
    assert_eq!(exit(ok), 3);
}

#[test]
fn a_from_return_follows_every_hop() {
    // A view of a view of a view, each local only as good as the one it
    // was made from: `s` may view `u`, so `t` and `w` may too.
    refused_at(
        "fn pick(v: [Word], u: [Word], c: bool) -> [Word] from v {\n    let s = (if c { v[..] } else { u[..] })[1..];\n    let t = s[1..];\n    let w = t[..];\n    w\n}\n",
        5,
        "what it returns must be a slice of `v`",
    );
    // A call that returns a view of what it is given views `t`, so `u`.
    refused_at(
        "fn mid(v: [Word]) -> [Word] from v { v[..] }\nfn pick(v: [Word], u: [Word], c: bool) -> [Word] from v {\n    let s = (if c { v[..] } else { u[..] })[1..];\n    let t = s[1..];\n    mid(t)\n}\n",
        5,
        "what it returns must be a slice of `v`",
    );
    // A holder holding a holder holding `s`.
    refused_at(
        &with_window(
            "struct Outer { w: Window }\nfn pick(v: [Word], u: [Word], c: bool) -> Outer from v {\n    let s = (if c { v[..] } else { u[..] })[1..];\n    let w = Window { rows: s[1..], at: 0 };\n    Outer { w: w }\n}\n",
        ),
        9,
        "`Outer` holds a borrow of `u`, so it cannot be returned",
    );
    // A holder is no view: its own storage dies with it, whatever it holds.
    refused_at(
        "struct Pair { rows: [Word], own: [Word; 2] }\nfn pick(v: [Word]) -> [Word] from v {\n    let p = Pair { rows: v, own: [7, 8] };\n    p.own[..]\n}\n",
        4,
        "what it returns must be a slice of `v`",
    );
    // Every hop a view of `v`.
    let ok = "fn pick(v: [Word], c: bool) -> [Word] from v {\n    let s = (if c { v[..] } else { v[1..] })[1..];\n    let t = s[1..];\n    let w = t[..];\n    w\n}\nfn main() -> Word {\n    let a = [1, 2, 3, 4, 5];\n    pick(a[..], false)[0]\n}\n";
    assert_eq!(exit(ok), 4);
    let ok = with_window(
        "struct Outer { w: Window }\nfn pick(v: [Word], c: bool) -> Outer from v {\n    let s = (if c { v[..] } else { v[1..] })[1..];\n    let w = Window { rows: s[1..], at: 0 };\n    Outer { w: w }\n}\nfn main() -> Word {\n    let a = [1, 2, 3, 4, 5];\n    let o = pick(a[..], false);\n    o.w.get()\n}\n",
    );
    assert_eq!(exit(&ok), 4);
}

#[test]
fn a_block_does_not_give_out_its_own_binding_through_a_view_of_either() {
    // `s` views `a` or `b`, and `b` ends with the block.
    refused_at(
        &with_window(
            "fn main() -> Word {\n    let a = [1, 2, 3, 4];\n    let c = a[0] > 5;\n    let w = {\n        let b = [5, 6, 7, 8];\n        let s = (if c { a[..] } else { b[..] })[1..];\n        Window { rows: s, at: 0 }\n    };\n    w.get()\n}\n",
        ),
        8,
        "`w` holds a borrow of `b`, which cannot outlive its block",
    );
    refused_at(
        &with_window(
            "fn g(w: Window) -> Word { w.get() }\nfn main() -> Word {\n    let a = [1, 2, 3, 4];\n    let c = a[0] > 5;\n    g({\n        let b = [5, 6, 7, 8];\n        let s = (if c { a[..] } else { b[..] })[1..];\n        Window { rows: s, at: 0 }\n    })\n}\n",
        ),
        9,
        "`Window` holds a borrow of `b`, which cannot outlive its block",
    );
    // `b` outside the block.
    let ok = with_window(
        "fn main() -> Word {\n    let a = [1, 2, 3, 4];\n    let c = a[0] > 5;\n    let b = [5, 6, 7, 8];\n    let w = {\n        let s = (if c { a[..] } else { b[..] })[1..];\n        Window { rows: s, at: 0 }\n    };\n    w.get()\n}\n",
    );
    assert_eq!(exit(&ok), 6);
}

/// A borrow-holding value keeps its borrow from where it takes it: a
/// write to the source before then is no conflict, though the holder is
/// used before and after (#215). One after it, while the holder is used
/// later, is still refused.
#[test]
fn a_write_before_a_holder_takes_its_view_stands() {
    const W: &str = "struct W { v: [Word], n: Word }\n";
    // Through a generic call, which treats `w` as assigned the `sink` value.
    let put = "fn put[T](inout h: T, sink x: T) { h = x; }\n";
    let ok = format!(
        "{W}{put}fn main() -> Word {{
    let a = [1, 2, 3];
    let mut v = [1, 2, 3];
    v[0] = 5;
    let mut w = W {{ v: a[..], n: 0 }};
    put(inout w, W {{ v: v[..], n: 1 }});
    w.v[0]
}}
"
    );
    assert_eq!(exit(&ok), 5);
    // Through an assignment, `w` read before it takes the view of `v`.
    let ok = format!(
        "{W}fn main() -> Word {{
    let a = [1, 2, 3];
    let mut v = [1, 2, 3];
    let mut w = W {{ v: a[..], n: 0 }};
    v[0] = 5;
    let r = w.v[0];
    w = W {{ v: v[..], n: 1 }};
    w.v[0] + r
}}
"
    );
    assert_eq!(exit(&ok), 6);
    let msg = "cannot assign to `v[0]`: `w` (line 8) borrows `v[..]` and is used later";
    // The write moved after the view is taken.
    refused_at(
        &format!(
            "{W}fn main() -> Word {{
    let a = [1, 2, 3];
    let mut v = [1, 2, 3];
    let mut w = W {{ v: a[..], n: 0 }};
    let r = w.v[0];
    w = W {{ v: v[..], n: 1 }};
    v[0] = 5;
    w.v[0] + r
}}
"
        ),
        8,
        "cannot assign to `v[0]`: `w` (line 7) borrows `v[..]` and is used later",
    );
    refused_at(
        &format!(
            "{W}{put}fn main() -> Word {{
    let a = [1, 2, 3];
    let mut v = [1, 2, 3];
    let mut w = W {{ v: a[..], n: 0 }};
    put(inout w, W {{ v: v[..], n: 1 }});
    v[0] = 5;
    w.v[0]
}}
"
        ),
        8,
        msg.replace("line 8", "line 7").as_str(),
    );
}
