//! The bus's block runs are safe methods of a public trait, so a run
//! they are handed that would leave its page, or is empty, must be
//! refused (say false, change nothing), never carried out on raw
//! pointers: the bounds are the bus's to keep, not every caller's.
//!
//! Before the fix, `a_run_past_its_page_is_refused` writes one tryte past
//! a page's allocation (undefined behaviour) and then fails its assert;
//! `an_empty_downward_copy_is_harmless` panics on `k - 1` in a debug build.

use detrytus_core::bus::{Bus, PAGE};
use detrytus_core::memory::{Context, Memory};

/// The last tryte of RAM page 1.
const TOP: i64 = PAGE + PAGE / 2;

#[test]
fn a_run_past_its_page_is_refused() {
    let mut bus = Bus::new(2);
    let mut ctx = Context::new(0);
    assert!(!bus.fill_trytes(&mut ctx, TOP, 2, 1), "a fill across the page end ran");
    assert!(!bus.copy_trytes(&mut ctx, PAGE, TOP, 2, false), "a copy across the page end ran");
    assert!(!bus.read_trytes::<2>(TOP, 1, |_| {}), "a read across the page end ran");
}

#[test]
fn an_empty_downward_copy_is_harmless() {
    let mut bus = Bus::new(2);
    let mut ctx = Context::new(0);
    // Nothing to copy: whether it says true or false, it must not fault.
    let _ = bus.copy_trytes(&mut ctx, PAGE + 5, PAGE + 9, 0, true);
}
