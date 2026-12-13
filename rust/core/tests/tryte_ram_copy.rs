//! `TryteRam`'s block copy within one page, the case where source and
//! target share a host page. The copy took a pointer to the source page,
//! then a fresh `&mut` to the same page for the target, and read through
//! the first pointer after the second had invalidated it: undefined
//! behaviour that only Miri sees (`cargo miri test -p detrytus-core
//! --test tryte_ram_copy`). Natively these tests pass either way; they
//! pin the result, and under Miri the aliasing.

use detrytus_core::bus::PAGE;
use detrytus_core::memory::Context;
use detrytus_core::ram::{Ram, TryteRam};

const W: i64 = 2 * PAGE;

/// A RAM whose trytes around W are each their own address mod 9000.
fn filled(ctx: &mut Context) -> TryteRam {
    let mut t = TryteRam::default();
    for a in W - 60..W + 80 {
        t.store(ctx, a, 1, a % 9000);
    }
    t
}

/// The same copy, one tryte at a time, in the copy's own order.
fn by_trytes(t: &mut TryteRam, ctx: &mut Context, from: i64, to: i64, k: i64, down: bool) {
    for j in 0..k {
        let (s, d) = if down { (from - j, to - j) } else { (from + j, to + j) };
        let v = t.get(s);
        t.store(ctx, d, 1, v);
    }
}

#[test]
fn a_copy_within_one_page_is_the_copy_a_tryte_at_a_time_makes() {
    let runs: [(i64, i64, i64, bool); 6] = [
        (W - 20, W + 40, 17, false), // apart, up
        (W + 40, W - 20, 17, true),  // apart, down
        (W, W + 2, 30, false),       // overlapping, up
        (W + 2, W, 30, false),
        (W, W + 2, 30, true), // overlapping, down
        (W + 30, W + 31, 31, true),
    ];
    for (from, to, k, down) in runs {
        let ctx = &mut Context::new(0);
        let (mut got, mut want) = (filled(ctx), filled(ctx));
        assert!(got.copy_trytes(ctx, from, to, k, down), "{from} to {to}: refused");
        by_trytes(&mut want, ctx, from, to, k, down);
        for a in W - 60..W + 80 {
            assert_eq!(got.get(a), want.get(a), "{from} to {to}, {k} down {down}: at {a}");
        }
    }
}

#[test]
fn a_copy_within_one_page_of_code_is_refused_and_changes_nothing() {
    let ctx = &mut Context::new(0);
    let mut t = filled(ctx);
    t.mark_code(W + 40);
    assert!(!t.copy_trytes(ctx, W - 20, W + 40, 17, false));
    for a in W - 60..W + 80 {
        assert_eq!(t.get(a), a % 9000, "at {a}");
    }
}

/// Across pages, from a source page not yet allocated: its `page_ptr`,
/// taken after the target's, inserts into the page map, through every
/// size from 1 to 16 pages, and the target pointer stays valid (Miri).
#[test]
fn a_copy_from_a_new_page_after_the_target_pointer_is_taken() {
    for n in 1..=16i64 {
        let ctx = &mut Context::new(0);
        let mut t = TryteRam::default();
        for p in 1..=n {
            t.store(ctx, p * PAGE, 1, p);
        }
        assert!(t.copy_trytes(ctx, 100 * PAGE - 5, PAGE - 5, 11, false), "n={n}");
        for a in PAGE - 5..PAGE + 6 {
            assert_eq!(t.get(a), 0, "n={n} at {a}");
        }
        t.store(ctx, 100 * PAGE, 1, 77);
        assert!(t.copy_trytes(ctx, 100 * PAGE + 3, n * PAGE + 3, 4, true));
        assert_eq!(t.get(n * PAGE), 77, "n={n}");
    }
}
