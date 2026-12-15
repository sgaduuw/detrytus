//! The pointers compiled code keeps into a `PackedRam` (#114, stage 5,
//! PR 3), modelled without the JIT so that Miri can judge them (`cargo
//! miri test -p detrytus-core --test packed_jit_pointers`), as
//! jit_pointers.rs does for `TryteRam`'s.
//!
//! On packed RAM the JIT keeps `Hart::jit_page`'s pointer to a page's
//! first word in a table across calls, loading and storing whole host
//! words through it, swapping one by compare-and-swap, and reading the
//! page's code marks; meanwhile the interpreter, the helpers, loaders
//! and devices reach the same RAM through the bus, and the machine
//! holding it may move. These tests do what compiled code does through
//! the same pointers. Natively they pass either way; under Miri, a
//! pointer that a later borrow or move invalidated is undefined
//! behaviour.

use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering::Relaxed;

use detrytus_core::bus::{Access, Bus, PAGE};
use detrytus_core::hart::Hart;
use detrytus_core::memory::{Context, Memory};
use detrytus_core::packed::{PackedRam, jit};

type PackedBus = Bus<PackedRam>;

/// The page these tests keep a pointer into: page 3. `AT`, its centre,
/// is its word 3,280.
const AT: i64 = 3 * PAGE;
const AT_WORD: usize = (PAGE as usize / 3) / 2;

/// A bus of 4 pages on packed RAM, and the pointer compiled code would
/// keep for a store at `AT`: the page's first word.
fn kept() -> (PackedBus, *mut u64) {
    let mut bus = Bus::with_ram(4, &[0, 1], PackedRam::new(4));
    let mut hart = Hart::new(0);
    let p = hart.jit_page(&mut bus, AT, true).expect("RAM, so a page");
    (bus, p.cast())
}

/// The host word holding the word centred on `AT + 3 k`, as compiled
/// code reads it.
fn host(p: *mut u64, k: usize) -> u64 {
    // SAFETY: the word is in the page p points to, which lives as long
    // as the RAM.
    unsafe { p.add(AT_WORD + k).read() }
}

/// The word centred on `AT + 3 k`, as compiled code reads it: three
/// 15-bit lanes, low first.
fn word(p: *mut u64, k: usize) -> i64 {
    let w = host(p, k);
    let lane = |l: u32| ((w << (49 - 15 * l)) as i64) >> 49;
    lane(0) + lane(1) * 19_683 + lane(2) * 19_683 * 19_683
}

/// Store the word 0 t 0 (no epoch) at `AT + 3 k`, as compiled code's
/// plain store does.
fn store(p: *mut u64, k: usize, t: u64) {
    // SAFETY: as for `host`.
    unsafe { p.add(AT_WORD + k).write(t << 15) }
}

/// Swap the middle lane of the word at `AT + 3 k` to t, as compiled
/// code's tryte store does.
fn swap_middle(p: *mut u64, k: usize, t: u64) {
    // SAFETY: as for `host`; compiled code's compare-and-swap is an
    // atomic access, as this is.
    let cell = unsafe { AtomicU64::from_ptr(p.add(AT_WORD + k)) };
    let old = cell.load(Relaxed);
    let new = (old & !(0x7fff << 15) & ((1 << 45) - 1)) | t << 15;
    cell.compare_exchange(old, new, Relaxed, Relaxed).expect("no other thread");
}

fn read(bus: &mut PackedBus, addr: i64) -> i64 {
    bus.read(&mut Context::new(0), addr, 3, Access::Load).unwrap()
}

/// The bus's stores, word and tryte, and compiled code's, plain and
/// swapped, each seen by the other.
#[test]
fn stores_through_the_bus_and_a_kept_page_see_each_other() {
    let (mut bus, p) = kept();
    let ctx = &mut Context::new(0);
    bus.write(ctx, AT, 3, 1_234_567).unwrap();
    assert_eq!(word(p, 0), 1_234_567);
    store(p, 1, 5);
    assert_eq!(read(&mut bus, AT + 3), 5 * 19_683);
    bus.write(ctx, AT + 6, 1, 7).unwrap();
    swap_middle(p, 2, 8);
    assert_eq!(read(&mut bus, AT + 6), 8 * 19_683);
    bus.poke(AT + 9, 9);
    assert_eq!(word(p, 3), 9 * 19_683);
}

/// Block runs, an `lr` and `sc`, code marks and a second pointer to the
/// page between compiled code's accesses.
#[test]
fn the_rams_own_accesses_leave_a_kept_page_good() {
    let (mut bus, p) = kept();
    let ctx = &mut Context::new(0);
    assert!(bus.fill_trytes(ctx, AT - 1, 6, 4));
    assert_eq!(word(p, 0), 4 + 4 * 19_683 + 4 * 19_683 * 19_683);
    store(p, 2, 3);
    assert!(bus.copy_trytes(ctx, AT + 5, AT + 11, 3, false));
    assert_eq!(word(p, 4), 3 * 19_683);
    let mut reserver = Context::new(1);
    bus.load_reserved(&mut reserver, AT).unwrap();
    assert!(host(p, 0) >> 45 != 0, "the epoch, seen through the kept page");
    assert!(bus.store_conditional(&mut reserver, AT, 6).unwrap());
    assert_eq!(word(p, 0), 6);
    bus.mark_code(AT + 3);
    let mut hart = Hart::new(0);
    let q: *mut u64 = hart.jit_page(&mut bus, AT, false).expect("a page").cast();
    assert_eq!(q, p, "one page, one address");
    store(p, 5, 2);
    assert_eq!(read(&mut bus, AT + 15), 2 * 19_683);
}

/// A bus moved, as a machine holding it may be between calls, and then
/// stored through: a kept page stays good, and its code marks and their
/// count read through it are the RAM's.
#[test]
fn a_kept_page_survives_a_move() {
    let (mut bus, p) = kept();
    bus.mark_code(AT + 3);
    bus.write(&mut Context::new(0), AT + 3, 3, 11).unwrap();
    assert_eq!(bus.code_writes(), 1, "a store over decoded code");
    let mut moved = Box::new(std::convert::identity(bus));
    store(p, 2, 6);
    assert_eq!(read(&mut moved, AT + 6), 6 * 19_683);
    moved.mark_code(AT + 6);
    // SAFETY: the page lives as long as the RAM; its marks are at
    // packed::jit's offsets from its first word.
    let (at, bits) = unsafe {
        let page = p.cast::<u8>();
        let at = page.add(jit::CODE_AT as usize).cast::<u64>().read();
        let bits = page.add(jit::CODE as usize).cast::<u64>().add((AT_WORD + 2) / 64).read();
        (at, bits)
    };
    assert_eq!(at, moved.code_writes(), "the marks are current");
    assert_ne!(bits & 1 << ((AT_WORD + 2) % 64), 0, "word AT + 6 is marked");
    assert_eq!(word(p, 1), 11);
}
