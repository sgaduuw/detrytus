//! An `sc` is a store (isa.md 7.9): one that succeeds breaks every other
//! hart's reservation on its word, even when it writes the value already
//! there. Two harts sharing one `lr`'s word (A1 on `PackedRam`) are the
//! case where only the epoch can tell.

use detrytus_core::bus::PAGE;
use detrytus_core::memory::Context;
use detrytus_core::packed::PackedRam;
use detrytus_core::ram::{Ram, TryteRam};

const W: i64 = 2 * PAGE;

fn same_value_sc_breaks_the_sharer<R: Ram>(mut ram: R, layout: &str) {
    let (mut a, mut b) = (Context::new(1), Context::new(2));
    ram.store(&mut Context::new(0), W, 3, 42);
    assert_eq!(ram.load_reserved(&mut a, W), 42);
    assert_eq!(ram.load_reserved(&mut b, W), 42);
    assert!(ram.store_conditional(&mut a, W, 42), "{layout}: the first sc wins");
    assert!(!ram.holds_reservation(&b), "{layout}: the first sc broke the other's");
    assert!(!ram.store_conditional(&mut b, W, 7), "{layout}: the second sc fails");
    assert_eq!(ram.word(W), 42, "{layout}");
}

#[test]
fn an_sc_of_the_value_already_there_breaks_the_other_harts_reservation() {
    same_value_sc_breaks_the_sharer(TryteRam::default(), "TryteRam");
    same_value_sc_breaks_the_sharer(PackedRam::new(5), "PackedRam");
}
