//! `Vec` (docs/tryst.md section 30, src/library/vec.tst): every method at
//! a word, a tryte and a type that logs its drops, and `v[i]`, `v[a..b]`
//! as places.

mod common;

use common::*;

const ROWS: &str = "
fn ids(v: [Noisy]) -> Word { let mut t = 0; for x in v { t = t * 10 + x.id; } t }
fn upto(k: Word) -> Vec[Noisy] {
    let mut v: Vec[Noisy] = Vec::new();
    for i in 1..k + 1 { v.push(n(i)); }
    v
}
";

/// What `main` with this body gives.
fn main_of(b: &str) -> i64 {
    exit(&format!("{NOISY}{ROWS}fn main() -> Word {{ {b} }}"))
}

fn log(b: &str) -> i64 {
    log_with(ROWS, b)
}

fn says(b: &str, msg: &str) {
    common::says(&format!("{NOISY}{ROWS}{b}"), msg);
}

// --- the methods --------------------------------------------------------------

/// The same body with `T` a word and a tryte. Both types take every
/// method, and only a row of trytes shows a stride or an address that is
/// a word's.
fn at_both(body: &str, want: i64) {
    for ty in ["Word", "Tryte"] {
        let src = format!(
            "fn digits(v: [{ty}]) -> Word {{
                 let mut t = 0;
                 for x in v {{ t = t * 10 + x as Word; }}
                 t
             }}
             fn main() -> Word {{ {} }}",
            body.replace("TY", ty)
        );
        assert_eq!(exit(&src), want, "at {ty}: {body}");
    }
}

#[test]
fn new_len_push_and_pop() {
    at_both(
        "let mut v: Vec[TY] = Vec::new();
         assert(v.is_empty());
         assert_eq(v.len(), 0);
         assert(v.pop().is_none());
         for i in 0..100 { v.push((i % 10) as TY); }
         assert_eq(v.len(), 100);
         for i in 0..100 { assert_eq(v[i] as Word, i % 10); }
         for i in 0..96 { assert_eq(v.pop().unwrap() as Word, 9 - i % 10); }
         assert(!v.is_empty());
         digits(v[..]) + v.len()",
        123 + 4,
    );
}

#[test]
fn of_last_and_append() {
    at_both(
        "let a: [TY; 3] = [1, 2, 3];
         let mut v = Vec::of(a[..]);
         assert_eq(v.last().unwrap() as Word, 3);
         v.append(a[1..]);
         v.append(a[0..0]);
         let e: Vec[TY] = Vec::of(a[0..0]);
         assert(e.last().is_none());
         digits(v[..])",
        12_323,
    );
}

#[test]
fn insert_and_remove() {
    at_both(
        "let mut v: Vec[TY] = Vec::new();
         v.insert(0, 3);
         v.insert(0, 1);
         v.insert(1, 2);
         v.insert(3, 4);
         v.insert(2, 9);
         assert_eq(digits(v[..]), 12934);
         assert_eq(v.remove(2) as Word, 9);
         assert_eq(v.remove(0) as Word, 1);
         assert_eq(v.remove(2) as Word, 4);
         digits(v[..])",
        23,
    );
}

#[test]
fn truncate_and_retain() {
    at_both(
        "let a: [TY; 8] = [1, 2, 3, 4, 5, 6, 7, 8];
         let mut v = Vec::of(a[..]);
         v.truncate(9);
         v.truncate(7);
         assert_eq(digits(v[..]), 1234567);
         let mut seen = 0;
         v.retain(fn(x) { seen += 1; x as Word % 2 == 1 });
         assert_eq(seen, 7);
         assert_eq(digits(v[..]), 1357);
         v.retain(fn(x) true);
         v.truncate(2);
         assert_eq(digits(v[..]), 13);
         v.retain(fn(x) false);
         v.len()",
        0,
    );
}

#[test]
fn an_index_past_the_end_panics() {
    for b in [
        "v[2]",
        "v[-1]",
        "v[..3].len()",
        "v[2..1].len()",
        "v.remove(2)",
        "v.remove(-1)",
        "{ v.insert(3, 1); 0 }",
        "{ v.insert(-1, 1); 0 }",
        "{ v.truncate(-1); 0 }",
        "{ v.pop(); v[1] }",
    ] {
        let (_, out) = run(&format!(
            "fn main() -> Word {{ let mut v: Vec[Word] = Vec::new(); v.push(5); v.push(6); {b} }}"
        ));
        assert!(out.contains("index out of bounds"), "{b}: {out:?}");
    }
}

#[test]
fn more_than_memory_panics() {
    let src = "fn main() -> Word {
            let mut v: Vec[[Word; 1000]] = Vec::new();
            loop { v.push([0; 1000]); }
        }";
    let (_, out) = run(src);
    assert!(out.contains("out of memory"), "{out:?}");
}

#[test]
fn try_reserve_makes_room_for_what_is_pushed() {
    // With no memory left for anything else, what was asked for is there:
    // `n` pushes, and an `append` of as many.
    for (before, n) in [(0, 1), (0, 300), (3, 1), (3, 300)] {
        for add in ["for i in 0..N { v.push(i); }", "v.append(more[..]);"] {
            let src = format!(
                "const N: Word = {n};
                 fn main() -> Word {{
                     let more = [1; N];
                     let mut v: Vec[Word] = Vec::new();
                     for i in 0..{before} {{ v.push(i); }}
                     assert(v.try_reserve(N));
                     assert_eq(v.len(), {before});
                     let mut all: Vec[Tryte] = Vec::new();
                     let mut kept: Vec[Vec[Tryte]] = Vec::new();
                     assert(kept.try_reserve(40));
                     let mut size = 60000;
                     while size > 0 {{
                         let mut w: Vec[Tryte] = Vec::new();
                         if w.try_reserve(size) {{ kept.push(w); }} else {{ size /= 2; }}
                     }}
                     assert(!all.try_reserve(1));
                     {add}
                     v.len()
                 }}"
            );
            assert_eq!(run_on(&src, 3, STEPS), (before + n, String::new()), "{before} {n} {add}");
        }
    }
}

#[test]
fn try_reserve_says_no_and_changes_nothing() {
    // More than there is, more than an address reaches, and as many as
    // take more than a Word to count in trytes: from an empty one and from
    // one that would have to move.
    for ty in ["Word", "Tryte"] {
        for n in ["100000", "1900000000000", "1900000000001", "3812798742493"] {
            let src = format!(
                "fn main() -> Word {{
                     let mut none: Vec[{ty}] = Vec::new();
                     assert(!none.try_reserve({n}));
                     let mut v: Vec[{ty}] = Vec::new();
                     for i in 1..6 {{ v.push(i as {ty}); }}
                     let wall = Box::new(9);
                     assert(!v.try_reserve({n}));
                     // The heap still works, and v is what it was.
                     none.push(7);
                     v.push(6);
                     let mut t = none[0] as Word;
                     for x in v[..] {{ t = t * 10 + x as Word; }}
                     t + *wall
                 }}"
            );
            assert_eq!(run_on(&src, 3, STEPS), (7_123_465, String::new()), "{ty} {n}");
        }
    }
}

#[test]
fn try_reserve_of_what_needs_no_memory() {
    // None asked for, less than none, what there is room for, and values
    // of no size.
    assert_eq!(
        main_of(
            "let mut v = upto(2); if v.try_reserve(0) && v.try_reserve(-5) { v.len() } else { 9 }"
        ),
        2
    );
    let none = "struct Nothing {}
        fn main() -> Word { let mut v: Vec[Nothing] = Vec::new(); if v.try_reserve(1000000) { 1 } else { 0 } }";
    assert_eq!(exit(none), 1);
}

#[test]
fn capacity_is_what_needs_no_more_memory() {
    // None at first; then what was asked for at least, and unmoved by the
    // pushes that fill it and by a `truncate`.
    let src = "let mut v: Vec[Word] = Vec::new();
        assert_eq(v.capacity(), 0);
        assert(v.try_reserve(5));
        let had = v.capacity();
        assert(had >= 5);
        for i in 0..had { v.push(i); }
        assert_eq(v.capacity(), had);
        v.push(9);
        assert(v.capacity() > had);
        let had = v.capacity();
        v.truncate(0);
        assert_eq(v.capacity(), had);
        v.len()";
    assert_eq!(main_of(src), 0);
}

#[test]
fn capacity_of_values_of_no_size_is_never_less_than_len() {
    let src = "fn main() -> Word {
            let mut v: Vec[()] = Vec::new();
            for i in 0..50 { v.push(()); }
            if v.capacity() - v.len() >= 1 { 1 } else { v.capacity() - v.len() }
        }";
    assert_eq!(run_on(src, 3, STEPS), (1, String::new()));
}

#[test]
fn growing_by_one_makes_room_for_twice_as_many() {
    let src = "fn main() -> Word {
            let mut v: Vec[Word] = Vec::new();
            assert(v.try_reserve(100));
            let had = v.capacity();
            for i in 0..had { v.push(i); }
            assert(v.try_reserve(1));
            assert(v.capacity() >= 2 * had);
            for i in had..v.capacity() { v.push(i); }
            let had = v.capacity();
            v.push(1);
            assert(v.capacity() >= 2 * had);
            1
        }";
    assert_eq!(run_on(src, 3, STEPS), (1, String::new()));
}

#[test]
fn a_block_grows_over_free_memory_that_ends_the_heap() {
    // The same memory is there, in one piece, whether or not `w` ever was.
    for other in ["", "{ let mut w: Vec[Tryte] = Vec::new(); assert(w.try_reserve(10000)); }"] {
        let src = format!(
            "fn main() -> Word {{
                 let mut v: Vec[Tryte] = Vec::new();
                 assert(v.try_reserve(26000));
                 {other}
                 if v.try_reserve(52000) {{ 1 }} else {{ 0 }}
             }}"
        );
        assert_eq!(run_on(&src, 3, STEPS), (1, String::new()), "{other}");
    }
}

/// What a refused one looked at is free again for the next.
#[test]
fn a_refused_try_reserve_keeps_no_memory() {
    let src = "fn main() -> Word {
            let mut n = 0;
            for i in 0..200 {
                let mut v: Vec[Tryte] = Vec::new();
                if v.try_reserve(40000) { n += 1; }
                if v.try_reserve(90000) { n += 1000; }
            }
            n
        }";
    assert_eq!(run_on(src, 3, STEPS), (200, String::new()));
}

// --- drops --------------------------------------------------------------------

#[test]
fn each_method_drops_what_it_should_and_no_more() {
    for (b, want) in [
        // The end of its scope: each, the first first.
        ("let v = upto(3); note(9);", 9_123),
        // `pop` and `remove` give the value up.
        ("let mut v = upto(3); let x = v.pop(); note(9);", 9_312),
        ("let mut v = upto(3); v.pop(); note(9);", 3_912),
        ("let mut v = upto(3); let x = v.remove(0); note(9);", 9_123),
        ("let mut v = upto(3); v.remove(1); note(9);", 2_913),
        ("let mut v = upto(4); v.truncate(2); note(9);", 34_912),
        ("let mut v = upto(4); v.retain(fn(x) x.id % 2 == 0); note(9);", 13_924),
        // Overwriting drops the old one, once the new one is made.
        ("let mut v = upto(3); v[1] = n(7); note(9);", 29_173),
        ("let mut v = upto(2); v.insert(1, n(7)); note(9);", 9_172),
        // Growing moves them, and drops none.
        ("let mut v = upto(9); note(0); v.truncate(0);", 123_456_789),
        ("let v: Vec[Noisy] = Vec::new(); note(9);", 9),
        ("let v = upto(2); drop(v); note(9);", 129),
        ("let v = upto(2); let w = v; note(9);", 912),
    ] {
        assert_eq!(log(b), want, "{b}");
    }
}

#[test]
fn a_vec_of_vecs() {
    assert_eq!(
        log("let mut vv: Vec[Vec[Noisy]] = Vec::new();
             vv.push(upto(2));
             vv.push(upto(3));
             vv[0].push(n(7));
             vv[1][0] = n(8);
             note(9);
             vv.remove(0);
             note(9);"),
        // 1 overwritten; the first row; the second.
        191_279_823
    );
}

// --- places -------------------------------------------------------------------

#[test]
fn an_element_is_matched_and_changed_in_place() {
    let src = "
        enum Shape { Dot, Line(Word), Box2 { w: Word, h: Word } }
        struct Item { t: Tryte, n: Word, s: Shape }
        fn grow(inout w: Word) { w += 1; }
        fn longer(inout s: Shape) { match s { Shape::Line(k) => { k += 1; } _ => {} } }
        fn all(inout s: [Item]) { for inout i in s { i.n += 100; } }
        fn main() -> Word {
            let mut v: Vec[Item] = Vec::new();
            v.push(Item { t: 1, n: 10, s: Shape::Dot });
            v.push(Item { t: 2, n: 20, s: Shape::Line(5) });
            v.push(Item { t: 3, n: 30, s: Shape::Box2 { w: 1, h: 2 } });
            v[0].n += 4;
            grow(inout v[1].n);
            all(inout v[1..]);
            v[2].t = 9;
            longer(inout v[1].s);
            v[0].s = Shape::Line(1);
            let mut t = 0;
            for i in v[..] {
                t = t * 10 + match i.s {
                    Shape::Dot => 0,
                    Shape::Line(k) => k,
                    Shape::Box2 { w, h } => w + h,
                };
            }
            assert_eq(t, 163);
            assert_eq(v[0].t as Word + v[1].t as Word + v[2].t as Word, 12);
            v[0].n * 1000000 + v[1].n * 1000 + v[2].n
        }";
    assert_eq!(exit(src), 14_121_130);
}

#[test]
fn a_value_that_changes_the_vec_is_stored_after() {
    // The value is worked out first, and its push moves the row: the
    // place is read from the `Vec` only then.
    assert_eq!(
        exit(
            "fn more(inout v: Vec[Word]) -> Word { for i in 0..20 { v.push(i); } 7 }
             fn main() -> Word {
                 let mut v: Vec[Word] = Vec::new();
                 v.push(1);
                 v[0] = more(inout v);
                 v[1] += more(inout v);
                 v[1] * 1000 + v[0] * 100 + v.len()
             }"
        ),
        7_741
    );
}

#[test]
fn a_view_stops_push_move_and_drop() {
    for (b, msg) in [
        ("let s = v[..]; v.push(n(1)); ids(s);", "borrows `v["),
        ("let s = v[0..1]; let w = v; ids(s);", "borrows `v["),
        ("let s = v[..]; drop(v); ids(s);", "borrows `v["),
        ("let s = v[..]; v[0] = n(1); ids(s);", "borrows `v["),
        ("for x in v[..] { v.push(n(1)); }", "is borrowed by the `for` loop"),
    ] {
        says(&format!("fn main() {{ let mut v = upto(2); {b} }}"), msg);
    }
    assert_eq!(log("let mut v = upto(2); let s = v[..]; note(ids(s) % 10); v.push(n(3));"), 2_123);
}

#[test]
fn an_element_does_not_move_out() {
    let msg = "cannot be moved out of";
    says("fn main() { let v = upto(2); let x = v[0]; }", msg);
    says("fn main() { let v = upto(2); drop(v[0]); }", msg);
    says("struct H { n: Noisy } fn f(v: Vec[H]) { let x = v[0].n; } fn main() {}", msg);
    says("fn f(v: Vec[Option[Noisy]]) -> Noisy { v[0].unwrap() } fn main() {}", msg);
}

#[test]
fn a_vec_of_a_borrow_is_refused() {
    let msg = "holds a borrow, so it cannot go into a collection";
    says("fn f(v: Vec[[Word]]) {} fn main() {}", "a borrow cannot be a type argument");
    says("struct View { s: [Word] } fn f(v: Vec[View]) {} fn main() {}", msg);
    says("struct View { s: [Word] } struct S { v: Vec[View] } fn main() {}", msg);
    says("fn main() { let v: Vec[[Tryte]] = Vec::new(); }", "a borrow cannot be a type argument");
    says(
        "struct View { s: [Word] }
         fn main() { let a = [1]; let mut v: Vec[View] = Vec::new(); v.push(View { s: a[..] }); }",
        msg,
    );
}

#[test]
fn a_programs_own_vec_is_its_own() {
    let own = "struct Vec[T] { at: T, len: Word }\n";
    assert_eq!(exit(&format!("{own}fn main() -> Word {{ Vec {{ at: 3, len: 4 }}.len }}")), 4);
    let e = refused(&format!("{own}fn main() -> Word {{ let v = Vec {{ at: 3, len: 4 }}; v[0] }}"));
    assert!(e.contains("only arrays and slices are indexed"), "{e}");
}

#[test]
fn zero_size_elements() {
    assert_eq!(
        main_of(
            "let mut v: Vec[()] = Vec::new();
             for i in 0..50 { v.push(()); }
             v.pop();
             v.remove(3);
             v.insert(48, ());
             v.truncate(30);
             let mut runs = 0;
             for x in v[..] { runs += 1; }
             let mut keep = 0;
             v.retain(fn(x) { keep += 1; keep <= 20 });
             v[0] = ();
             v[..].len() * 10000 + v[5..].len() * 100 + runs"
        ),
        201_530
    );
}

#[test]
fn for_over_a_vec_says_to_write_a_view() {
    says("fn main() { let v = upto(2); for x in v {} }", "write `v[..]`");
    says("fn main() { let v = upto(2); ids(v); }", "write `x[..]`");
}

/// In `unsafe` code the index can change the `Vec` it indexes: the row is
/// read once the index is known.
#[test]
fn an_index_that_grows_the_vec_through_a_pointer() {
    assert_eq!(
        exit(
            "fn more(p: *mut Vec[Word]) -> Word {
                 unsafe { for i in 0..20 { (*p).push(i + 100); } }
                 15
             }
             fn main() -> Word {
                 let mut v: Vec[Word] = Vec::new();
                 v.push(1);
                 unsafe {
                     let p = builtin::addr_mut(v);
                     (*p)[more(p)] * 10 + (*p)[more(p)..].len() - 41 + 15
                 }
             }"
        ),
        1_140
    );
}

/// Each round frees all it allocated: 300 rounds of values of 300 trytes
/// would need many times the RAM there is.
#[test]
fn the_memory_is_used_again() {
    for round in [
        "v.push(a);",
        "v.push(a); v.push(a); v.append(three[..]);",
        "v.push(a); v.push(a); v.pop(); v.truncate(0);",
        "let w = v;",
    ] {
        let src = format!(
            "fn work(a: [Word; 100], three: [[Word; 100]; 3]) {{
                 let mut v: Vec[[Word; 100]] = Vec::new();
                 {round}
             }}
             fn main() -> Word {{
                 let a = [1; 100];
                 let three = [a; 3];
                 for i in 0..300 {{ work(a, three); }}
                 7
             }}"
        );
        assert_eq!(run_on(&src, 1, STEPS), (7, String::new()), "{round}");
    }
}

#[test]
fn a_slices_method_on_a_vec_or_a_string_says_to_view_it() {
    says(
        "fn main() { let mut v = Vec::of([2, 1][..]); v.sort_by(fn(a, b) a <=> b); }",
        "`Vec[Word]` has no method `sort_by`, but a slice of it, `x[..]`, has",
    );
    says(
        "fn main() { let s = String::of(\"ab\"); s.position(fn(c) c == 'b'); }",
        "`String` has no method `position`, but a slice of it, `x[..]`, has",
    );
    says("fn main() { let v = Vec::of([2, 1][..]); v.sorted(); }", "has no method `sorted`");
}
