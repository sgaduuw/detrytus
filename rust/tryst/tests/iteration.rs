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
