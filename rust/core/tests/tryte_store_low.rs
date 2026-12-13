//! `Ram::store` of width 1 stores "the low tryte of value" (ram.rs), on
//! every layout, whatever the caller hands it; likewise a fill's tryte.

use detrytus_core::bus::PAGE;
use detrytus_core::memory::Context;
use detrytus_core::packed::PackedRam;
use detrytus_core::ram::{Ram, TryteRam};

const W: i64 = 2 * PAGE;

fn low_tryte_stored<R: Ram>(mut ram: R, layout: &str) {
    let ctx = &mut Context::new(0);
    // 3^9 + 5: its low tryte is 5.
    ram.store(ctx, W, 1, 19_683 + 5);
    assert_eq!(ram.get(W), 5, "{layout}: a tryte store");
    ram.store(ctx, W + 1, 1, -19_683 - 7);
    assert_eq!(ram.get(W + 1), -7, "{layout}: a negative one");
}

#[test]
fn a_tryte_store_keeps_the_low_tryte_on_both_layouts() {
    low_tryte_stored(TryteRam::default(), "TryteRam");
    low_tryte_stored(PackedRam::new(5), "PackedRam");
}
