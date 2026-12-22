//! Iteration compiled and run on the bare machine (docs/tryst.md section
//! 25): `for` over a slice, binding a `let` borrow of each element, and
//! `for inout`, an `inout` one, with the slice borrowed for the whole
//! loop; and what such a loop refuses.

mod common;

use common::*;

const DEV: &str = "struct Dev { id: Word, free: bool }\n";

fn with_dev(body: &str) -> String {
    format!("{DEV}{body}")
}

#[test]
fn for_over_a_slice_reads_each_element_in_place() {
    let src = with_dev(
        "fn ids(devs: [Dev]) -> Word {
            let mut t = 0;
            for d in devs { t = t * 10 + d.id; }
            t
        }
        fn main() -> Word {
            let devs = [Dev { id: 1, free: true }, Dev { id: 2, free: false }, Dev { id: 3, free: true }];
            ids(devs[..])
        }",
    );
    assert_eq!(exit(&src), 123);
}

#[test]
fn for_over_a_part_of_a_slice_of_words() {
    let src = "
        fn main() -> Word {
            let v = [4, 5, 6, 7];
            let mut t = 0;
            for x in v[1..3] { t += x; }
            t
        }";
    assert_eq!(exit(src), 11);
}

#[test]
fn for_inout_changes_each_element() {
    let src = "
        fn bump(inout v: [Word]) { for inout x in v { x += 1; } }
        fn main() -> Word {
            let mut v = [0, 1, 2];
            bump(inout v[..]);
            v[0] + v[1] + v[2]
        }";
    assert_eq!(exit(src), 6);
}

#[test]
fn for_inout_changes_a_field_of_each_struct() {
    let src = with_dev(
        "fn claim(inout devs: [Dev], id: Word) {
            for inout d in devs {
                if d.id == id { d.free = false; }
            }
        }
        fn main() -> Word {
            let mut devs = [Dev { id: 1, free: true }, Dev { id: 2, free: true }];
            claim(inout devs[..], 2);
            let mut n = 0;
            for d in devs[..] { if d.free { n += d.id; } else { n += 10 * d.id; } }
            n
        }",
    );
    assert_eq!(exit(&src), 21);
}

#[test]
fn for_inout_passes_each_element_on_inout() {
    let src = "
        fn twice(inout x: Word) { x *= 2; }
        fn main() -> Word {
            let mut v = [1, 2, 3];
            for inout x in v[..] { twice(inout x); }
            v[0] + v[1] + v[2]
        }";
    assert_eq!(exit(src), 12);
}

#[test]
fn break_and_continue_in_a_for_over_a_slice() {
    let src = "
        fn main() -> Word {
            let v = [1, 2, 3, 4, 5, 6];
            let mut t = 0;
            for x in v[..] {
                if x == 2 { continue; }
                if x == 5 { break; }
                t += x;
            }
            t
        }";
    assert_eq!(exit(src), 8);
}

#[test]
fn the_first_example_of_section_25() {
    let src = with_dev(
        "fn count_free(devs: [Dev]) -> Word {
            let mut n = 0;
            for d in devs {
                if d.free { n += 1; }
            }
            n
        }
        fn claim(inout devs: [Dev], id: Word) {
            for inout d in devs {
                if d.id == id { d.free = false; }
            }
        }
        fn tail_ids(devs: [Dev]) -> Word {
            let mut t = 0;
            for d in devs[1..] { t += d.id; }
            t
        }
        fn main() -> Word {
            let mut devs = [
                Dev { id: 1, free: true },
                Dev { id: 2, free: true },
                Dev { id: 3, free: false },
            ];
            claim(inout devs[..], 2);
            count_free(devs[..]) + tail_ids(devs[..])
        }",
    );
    assert_eq!(exit(&src), 6);
}

#[test]
fn for_inout_refuses_another_use_of_the_slice() {
    let msg = refused(&with_dev(
        "fn bad(inout devs: [Dev]) {
            for inout d in devs { devs.len(); }
        }
        fn main() {}",
    ));
    assert!(msg.contains("cannot read `devs`") && msg.contains("`for inout`"), "{msg}");
}

#[test]
fn for_refuses_a_write_to_the_slice() {
    let msg = refused(
        "fn bad2(inout v: [Word]) {
            for d in v { v[0] = 1; }
        }
        fn main() {}",
    );
    assert!(msg.contains("cannot assign to `v[0]`") && msg.contains("`for`"), "{msg}");
}

#[test]
fn for_inout_needs_a_mutable_slice() {
    let msg = refused(
        "fn bad(v: [Word]) { for inout x in v { x = 0; } }
        fn main() {}",
    );
    assert!(msg.contains("`v` is not mutable"), "{msg}");
}

#[test]
fn a_for_binding_is_read_only() {
    let msg = refused(
        "fn bad(inout v: [Word]) { for x in v { x = 0; } }
        fn main() {}",
    );
    assert!(msg.contains("`x` is not mutable") && msg.contains("for inout"), "{msg}");
}

#[test]
fn a_for_binding_cannot_be_moved() {
    let msg = refused(&with_dev(
        "fn take(sink d: Dev) {}
        fn bad(devs: [Dev]) { for d in devs { take(d); } }
        fn main() {}",
    ));
    assert!(msg.contains("`d` is a borrow"), "{msg}");
}

#[test]
fn a_closure_runs_a_for_inout_over_what_it_captures() {
    // The closure changes `v` through the loop, so it captures it `inout`.
    let src = "
        fn main() -> Word {
            let mut v = [1, 2, 3];
            let mut bump = fn() { for inout x in v[..] { x += 1; } };
            bump();
            bump();
            v[0] + v[1] + v[2]
        }";
    assert_eq!(exit(src), 12);
}

#[test]
fn option_helpers() {
    let src = "
        fn half(sink x: Word) -> Option[Word] { if x % 2 == 0 { Some(x / 2) } else { None } }
        fn main() -> Word {
            let a = Some(4).map(fn(x) x + 1).unwrap_or(0);              // 5
            let b = Some(8).and_then(half).and_then(half).unwrap_or(0);  // 2
            let c = Some(3).and_then(half).unwrap_or(-1);                // -1
            let n: Option[Word] = None;
            let d = if n.is_none_or(fn(x) x > 100) { 10 } else { 0 };    // 10
            let e = if Some(7).is_none_or(fn(x) x > 100) { 1 } else { 20 }; // 20
            let f = n.unwrap_or_else(fn() 300);                          // 300
            let g = if Some(5).is_some_and(fn(x) x == 5) { 4000 } else { 0 };
            let h = Some(6).filter(fn(x) x > 10).unwrap_or(50000);
            let i = n.ok_or_else(fn() 2).unwrap_or(0);
            a + b + c + d + e + f + g + h + i
        }";
    assert_eq!(exit(src), 5 + 2 - 1 + 10 + 20 + 300 + 4000 + 50000);
}

#[test]
fn option_helpers_borrow_a_struct_payload() {
    let src = &with_dev(
        "fn main() -> Word {
            let d = Some(Dev { id: 7, free: true });
            let a = if d.is_some_and(fn(x) x.free) { 1 } else { 0 };
            let b = if d.is_none_or(fn(x) x.id == 7) { 10 } else { 0 };
            let c = d.filter(fn(x) x.id > 3).map(fn(x) x.id).unwrap_or(0);
            a + b + 100 * c
        }",
    );
    assert_eq!(exit(src), 711);
}

#[test]
fn result_map_err() {
    let src = "
        fn check(x: Word) -> Result[Word, Word] { if x > 0 { Ok(x) } else { Err(x) } }
        fn main() -> Word {
            let a = check(-3).map_err(fn(e) e * 2).unwrap_or_else(fn(e) e);    // -6
            let b = check(4).map(fn(x) x * 10).unwrap_or(0);                  // 40
            let c = check(5).and_then(fn(x) check(x - 9)).map_err(fn(e) e - 1)
                .unwrap_or_else(fn(e) e * 100);                               // -500
            a + b + c
        }";
    assert_eq!(exit(src), -6 + 40 - 500);
}

#[test]
fn position_finds_a_struct_by_field() {
    let src = &with_dev(
        "fn main() -> Word {
            let devs = [Dev { id: 4, free: false }, Dev { id: 5, free: false }, Dev { id: 6, free: true }];
            let first = devs[..].position(fn(d) d.free).unwrap_or(-1);
            let last = devs[..].rposition(fn(d) !d.free).unwrap_or(-1);
            let none = devs[..].position(fn(d) d.id > 10).unwrap_or(-1);
            first * 100 + last * 10 + none
        }",
    );
    assert_eq!(exit(src), 2 * 100 + 10 - 1);
}

#[test]
fn any_and_all_over_structs() {
    let src = &with_dev(
        "fn main() -> Word {
            let devs = [Dev { id: 1, free: true }, Dev { id: 2, free: false }];
            let mut r = 0;
            if devs[..].any(fn(d) d.free) { r += 1; }
            if devs[..].all(fn(d) d.free) { r += 10; }
            if devs[..].all(fn(d) d.id > 0) { r += 100; }
            if devs[..0].any(fn(d) d.free) { r += 1000; }
            if devs[..0].all(fn(d) d.free) { r += 10000; }
            r + 100000 * devs[..].count(fn(d) d.id < 5)
        }",
    );
    assert_eq!(exit(src), 1 + 100 + 10000 + 200000);
}

#[test]
fn for_each_and_for_each_mut() {
    let src = &with_dev(
        "fn main() -> Word {
            let mut devs = [Dev { id: 1, free: false }, Dev { id: 2, free: true }];
            devs[..].for_each_mut(fn(d) d.free = !d.free);
            let mut t = 0;
            devs[..].for_each(fn(d) if d.free { t += d.id; });
            t
        }",
    );
    assert_eq!(exit(src), 1);
}

#[test]
fn for_over_a_range_and_over_copied_and_indices_agree() {
    let src = "
        fn main() -> Word {
            let v = [0, 1, 2, 3, 4];
            let mut a = 0;
            let mut b = 0;
            let mut c = 0;
            for i in 0..5 { a += i * i; }
            for x in v[..].copied() { b += x * x; }
            for i in v[..].indices() { c += v[i] * i; }
            let d = (0..5).map(fn(i) i * i).sum();
            if a == b && b == c && c == d { a } else { -1 }
        }";
    assert_eq!(exit(src), 30);
}

#[test]
fn map_filter_sum_over_copied() {
    let src = "
        fn main() -> Word {
            let v = [1, 2, 3, 4, 5, 6];
            v[..].copied().filter(fn(x) x % 2 == 0).map(fn(x) x * 5 / 2).sum()
        }";
    assert_eq!(exit(src), 30);
}

#[test]
fn enumerate_and_take() {
    let src = "
        fn main() -> Word {
            let v = [7, 8, 9, 10];
            let mut t = 0;
            for p in v[..].copied().enumerate().take(3) { t += p.0 * p.1; }
            t + 1000 * v[..].copied().take(2).count()
        }";
    assert_eq!(exit(src), 8 + 18 + 2000);
}

#[test]
fn the_iterator_adapters_that_stop_early() {
    let src = "
        fn main() -> Word {
            let v = [3, 150, 9, 200];
            let mut it = v[..].copied();
            let big = it.find(fn(x) x > 100).unwrap_or(0);      // 150, leaves 9, 200
            let rest = it.count();                              // 2
            // These take the iterator `inout`, so it is a place.
            let mut squares = (0..10).map(fn(i) i * i);
            let p = squares.position(fn(s) s > 20).unwrap_or(-1);     // 5
            let after = squares.next().unwrap_or(0);                  // 36
            let mut r = 0;
            let mut small = (0..4).take(9);
            if small.all(fn(i) i < 4) { r += 1; }
            if small.any(fn(i) i == 9) { r += 10; }
            big + 1000 * rest + 10000 * p + 100000 * r + 1000000 * after
        }";
    assert_eq!(exit(src), 150 + 2000 + 50000 + 100000 + 36000000);
}

#[test]
fn max_and_min() {
    let src = "
        fn main() -> Word {
            let v = [4, -2, 9, 1];
            v[..].copied().max().unwrap_or(0) * 10 + v[..].copied().min().unwrap_or(0)
                + v[..0].copied().max().unwrap_or(500)
        }";
    assert_eq!(exit(src), 90 - 2 + 500);
}

#[test]
fn a_program_iterator_in_a_for() {
    let src = "
        struct Countdown { n: Word }
        impl Iterator for Countdown {
            type Item = Word;
            fn next(inout self) -> Option[Word] {
                if self.n == 0 { return None; }
                self.n -= 1;
                Some(self.n)
            }
        }
        fn main() -> Word {
            let c = Countdown { n: 4 };
            let mut t = 0;
            for x in c { t += x; }
            t + 10 * Countdown { n: 3 }.map(fn(x) x + 1).sum()
        }";
    assert_eq!(exit(src), 6 + 60);
}

#[test]
fn a_program_sum() {
    let src = "
        #[derive(Copy, Clone)]
        struct P { x: Word, y: Word }
        impl Sum for P {
            fn zero() -> P { P { x: 0, y: 0 } }
            fn add(self, other: P) -> P { P { x: self.x + other.x, y: self.y + other.y } }
        }
        fn main() -> Word {
            let ps = [P { x: 1, y: 2 }, P { x: 3, y: 4 }];
            let s = ps[..].copied().sum();
            s.x * 10 + s.y
        }";
    assert_eq!(exit(src), 46);
}

#[test]
fn a_closure_given_to_an_adapter_may_look_at_a_borrowed_slice() {
    let src = "
        fn above(v: [Word], w: [Word]) -> Word {
            v.copied().filter(fn(x) x > w[0]).count()
        }
        fn main() -> Word {
            let v = [3, 150, 9];
            above(v[..], v[..1])
        }";
    assert_eq!(exit(src), 2);
}

#[test]
fn a_copied_iterator_cannot_be_returned() {
    let msg = refused(
        "fn leak(v: [Word]) -> Copied[Word] { v.copied() }
        fn main() {}",
    );
    assert!(msg.contains("holds a borrow"), "{msg}");
}

/// A `for` over an iterator that holds a borrow keeps it for the whole
/// loop, as a `for` over a slice does (sections 25 and 26): the body
/// cannot write what the iterator reads.
#[test]
fn a_for_over_a_borrowing_iterator_refuses_a_write_to_its_source() {
    let msg = refused(
        "fn main() -> Word {
            let mut a = [1, 2, 3];
            let mut t = 0;
            for x in a[..].copied() { a[2] = 100; t += x; }
            t
        }",
    );
    assert!(msg.contains("cannot assign to `a[2]`"), "{msg}");
}

/// The same when the iterator was bound first: moving it into the loop
/// does not end the borrows it holds.
#[test]
fn a_for_over_a_bound_borrowing_iterator_refuses_a_write_to_its_source() {
    let msg = refused(
        "fn main() -> Word {
            let mut a = [1, 2, 3];
            let mut t = 0;
            let it = a[..].copied();
            for x in it { a[2] = 100; t += x; }
            t
        }",
    );
    assert!(msg.contains("cannot assign to `a[2]`"), "{msg}");
}

#[test]
fn a_for_over_a_borrowing_iterator_refuses_an_inout_borrow_of_its_source() {
    let msg = refused(
        "fn main() -> Word {
            let mut a = [1, 2, 3];
            let mut t = 0;
            for x in a[..].copied() { for inout y in a[..] { y += 1; } t += x; }
            t
        }",
    );
    assert!(msg.contains("borrow"), "{msg}");
}

/// An adapter's closure that changes a capture holds it `inout` for as
/// long as the loop runs the adapter: the body can neither write nor
/// read it (section 7).
#[test]
fn a_for_over_an_adapter_refuses_a_write_to_what_its_closure_changes() {
    let msg = refused(
        "fn main() -> Word {
            let mut n = 0;
            let mut t = 0;
            for x in (0..3).map(fn(i) { n += 1; i }) { n = 100; t += x; }
            n + t
        }",
    );
    assert!(msg.contains("cannot assign to `n`"), "{msg}");
}

#[test]
fn a_for_over_an_adapter_refuses_a_read_of_what_its_closure_changes() {
    let msg = refused(
        "fn main() -> Word {
            let mut n = 0;
            let mut t = 0;
            for x in (0..3).map(fn(i) { n += 1; i }) { t += n + x; }
            t
        }",
    );
    assert!(msg.contains("cannot read `n`"), "{msg}");
}

/// What the loop's borrows allow: a shared read of the source in the
/// body, and the captured place once the loop is over.
#[test]
fn a_for_over_a_borrowing_iterator_allows_reads_and_use_after() {
    let src = "
        fn main() -> Word {
            let mut a = [1, 2, 3];
            let mut n = 0;
            let mut t = 0;
            for x in a[..].copied() { t += a[0] + x; }
            for x in (0..3).map(fn(i) { n += 1; i }) { t += x; }
            a[0] = 10;
            t + n + a[0]
        }";
    assert_eq!(exit(src), 9 + 3 + 3 + 10);
}

/// An iterator a caller gave holds the caller's borrows, which nothing
/// in the function can reach: the loop over it keeps none of its own.
#[test]
fn a_for_over_an_iterator_parameter_that_holds_a_borrow() {
    let src = "
        fn total(sink it: Copied[Word]) -> Word {
            let mut t = 0;
            for x in it { t += x; }
            t
        }
        fn main() -> Word {
            let a = [4, 5, 6];
            total(a[..].copied())
        }";
    assert_eq!(exit(src), 15);
}

#[test]
fn a_program_cannot_add_methods_to_a_slice() {
    let msg = refused(
        "impl[T] [T] { fn second(self) -> Word { 2 } }
        fn main() {}",
    );
    assert!(
        msg.contains("a slice's methods are the prelude's: a program cannot add to them"),
        "{msg}"
    );
}

/// A named function taking a `Copy` value by `let` meets a bound that
/// asks for it by `sink`: the copy is what is passed (section 24).
#[test]
fn a_named_function_with_a_let_copy_parameter_meets_a_sink_bound() {
    let src = "
        fn double(x: Word) -> Word { x * 2 }
        fn main() -> Word {
            let a = (0..4).map(double).sum();
            let b = Some(5).map(double).unwrap_or(0);
            a + b
        }";
    assert_eq!(exit(src), 12 + 10);
}

#[test]
fn an_inout_self_adapter_on_a_temporary_says_to_bind_it() {
    let msg = refused(
        "fn main() -> Word {
            if (0..4).all(fn(i) i < 4) { 1 } else { 0 }
        }",
    );
    assert!(msg.contains("bind it with `let mut` first"), "{msg}");
}

/// Not so for a type that is not `Copy`: `sink` moves it in, and a
/// `let` parameter would only borrow it.
#[test]
fn a_named_function_with_a_let_parameter_of_a_moved_type_does_not_meet_a_sink_bound() {
    let msg = refused(&with_dev(
        "fn id_of(d: Dev) -> Word { d.id }
        fn main() -> Word { Some(Dev { id: 3, free: true }).map(id_of).unwrap_or(0) }",
    ));
    assert!(msg.contains("`id_of` is `fn(Dev) -> Word`"), "{msg}");
}

/// An iterator whose sources include a view of a temporary still keeps
/// its other borrows for the loop: the temporary's view lasts the loop,
/// and what the closure captures is the loop's too.
#[test]
fn a_for_over_an_iterator_of_a_temporary_keeps_its_closures_inout_borrow() {
    let msg = refused(
        "fn main() -> Word {
            let mut n = 0;
            let mut t = 0;
            for x in [1, 2, 3][..].copied().map(fn(i) { n += 1; i }) { n = 100; t += x; }
            t + n
        }",
    );
    assert!(msg.contains("cannot assign to `n`"), "{msg}");
}

#[test]
fn a_for_over_an_iterator_of_a_temporary_keeps_its_closures_let_borrow() {
    let msg = refused(
        "struct B { v: Word }
        fn main() -> Word {
            let mut b = B { v: 5 };
            let mut t = 0;
            for x in [1, 2, 3][..].copied().filter(fn(z) z < b.v) { b.v = 2; t += x; }
            t
        }",
    );
    assert!(msg.contains("cannot assign to `b.v`"), "{msg}");
}

/// What it still allows: reading the captured place in the body, and
/// writing it once the loop is over.
#[test]
fn a_for_over_an_iterator_of_a_temporary_allows_reads_and_use_after() {
    let src = "
        struct B { v: Word }
        fn main() -> Word {
            let mut b = B { v: 5 };
            let mut t = 0;
            for x in [1, 2, 3][..].copied().filter(fn(z) z < b.v) { t += x + b.v; }
            b.v = 2;
            t + b.v
        }";
    assert_eq!(exit(src), 6 + 15 + 2);
}

/// A call's argument that holds a view of a temporary keeps its other
/// borrows for the call: the closure's `inout` capture is not free to
/// be passed `inout` beside it.
#[test]
fn a_call_argument_of_a_temporary_keeps_its_closures_inout_borrow() {
    let msg = refused(
        "fn run[I: Iterator](sink it: I, inout n: Word) {}
        fn main() -> Word {
            let mut n = 0;
            run([1, 2, 3][..].copied().map(fn(i) { n += 1; i }), inout n);
            n
        }",
    );
    assert!(msg.contains("`n`"), "{msg}");
}

/// A block's value that views a temporary and captures one of the
/// block's own bindings is still refused for the binding: the
/// temporary's view does not hide it.
#[test]
fn a_block_value_of_a_temporary_still_cannot_outlive_its_bindings() {
    let msg = refused(
        "struct B { v: Word }
        fn run[I: Iterator](sink it: I) -> Word { it.count() }
        fn main() -> Word {
            run({ let b = B { v: 1 }; [3, 4][..].copied().map(fn(i) i + b.v) })
        }",
    );
    assert!(msg.contains("holds a borrow of `b`, which cannot outlive its block"), "{msg}");
}
