//! The pointers compiled code keeps (#173), modelled without the JIT so
//! that Miri can judge them (`cargo miri test -p detrytus-core --test
//! jit_pointers`).
//!
//! The JIT keeps `Hart::jit_page`'s pointer into a `TryteRam` page in a
//! table across calls, and loads and stores through it, while the
//! interpreter, the JIT's helpers, loaders and devices store to the
//! same page through the bus. It also keeps a pointer to the hart's
//! registers while each helper it calls borrows the hart as `&mut`,
//! and embeds a pointer to each `tlut`'s spread table in its code,
//! taken before the table moves into the block.
//! These tests do what compiled code does, with plain reads and writes
//! through the same pointers. Natively they pass either way; under
//! Miri, a pointer that a later borrow invalidated is undefined
//! behaviour.

use detrytus_core::alu::TlutGroups;
use detrytus_core::block::{BLOCK_READ, MemoryDisk, block_addr};
use detrytus_core::bus::{Access, Bus, PAGE};
use detrytus_core::hart::Hart;
use detrytus_core::isa;
use detrytus_core::memory::{Context, Memory};
use detrytus_core::net::{Buffer, FRAME_MIN};
use detrytus_core::trits::TRYTE_MOD;

/// The page these tests keep a pointer into: page 3's centre.
const AT: i64 = 3 * PAGE;

/// A bus of 4 pages, a hart in its reset state (ring +1, no paging),
/// and the pointer compiled code would keep for a load at `AT`: on
/// `TryteRam`, to the page's centre tryte.
fn kept() -> (Bus, Hart, *mut i16) {
    let mut bus = Bus::new(4);
    let mut hart = Hart::new(0);
    let p = hart.jit_page(&mut bus, AT, false).expect("RAM, so a page");
    (bus, hart, p.cast())
}

/// The tryte at addr on `AT`'s page, read as compiled code reads it.
fn tryte(p: *mut i16, addr: i64) -> i64 {
    // SAFETY: addr is on the page p points into; the page lives as
    // long as the bus.
    unsafe { *p.offset((addr - AT) as isize) as i64 }
}

/// The word centred on addr, read as compiled code reads it.
fn word(p: *mut i16, addr: i64) -> i64 {
    tryte(p, addr - 1) + tryte(p, addr) * TRYTE_MOD + tryte(p, addr + 1) * TRYTE_MOD * TRYTE_MOD
}

/// A tryte stored as compiled code stores it.
fn store(p: *mut i16, addr: i64, tryte: i16) {
    // SAFETY: as for `tryte`.
    unsafe { *p.offset((addr - AT) as isize) = tryte }
}

fn read(bus: &mut Bus, addr: i64, width: u32) -> i64 {
    bus.read(&mut Context::new(0), addr, width, Access::Load).unwrap()
}

/// The interpreter's word and tryte stores (a helper's slow path), and
/// compiled code's own stores, each seen by the other.
#[test]
fn stores_through_the_bus_and_a_kept_page_see_each_other() {
    let (mut bus, _, p) = kept();
    let ctx = &mut Context::new(0);
    bus.write(ctx, AT + 3, 3, 1_234_567).unwrap();
    assert_eq!(word(p, AT + 3), 1_234_567);
    store(p, AT + 6, -77);
    assert_eq!(read(&mut bus, AT + 6, 1), -77);
    bus.write(ctx, AT + 9, 1, 5).unwrap();
    assert_eq!(tryte(p, AT + 9), 5);
    store(p, AT + 9, 6);
    assert_eq!(read(&mut bus, AT + 9, 1), 6);
}

/// A loader's `poke` to the page.
#[test]
fn a_poke_is_seen_through_a_kept_page() {
    let (mut bus, _, p) = kept();
    bus.poke(AT - 40, 321);
    assert_eq!(tryte(p, AT - 40), 321);
    store(p, AT - 40, 322);
    bus.poke(AT - 41, 1);
    assert_eq!(tryte(p, AT - 40), 322);
}

/// A second `jit_page` for the same page, the store slot after the
/// load slot: both pointers stay good.
#[test]
fn a_second_pointer_to_the_page_leaves_the_first_good() {
    let (mut bus, mut hart, p) = kept();
    let q = hart.jit_page(&mut bus, AT + 30, true).expect("no code, no reservation").cast();
    store(q, AT + 30, 11);
    assert_eq!(tryte(p, AT + 30), 11);
    store(p, AT + 31, 12);
    assert_eq!(tryte(q, AT + 31), 12);
    assert_eq!(read(&mut bus, AT + 31, 1), 12);
}

/// The block operations (a helper's `tmove` and `tfill`).
#[test]
fn block_operations_are_seen_through_a_kept_page() {
    let (mut bus, _, p) = kept();
    let ctx = &mut Context::new(0);
    assert!(bus.fill_trytes(ctx, AT + 100, 9, 4));
    assert_eq!(tryte(p, AT + 108), 4);
    store(p, AT + 100, -4);
    assert!(bus.copy_trytes(ctx, AT + 100, AT + 200, 9, false));
    assert_eq!(tryte(p, AT + 200), -4);
    assert_eq!(tryte(p, AT + 208), 4);
}

/// A received frame, a device's store of trytes (`dma_in`).
#[test]
fn a_received_frame_is_seen_through_a_kept_page() {
    let (mut bus, _, p) = kept();
    let at = AT + 300;
    bus.net.arm(Buffer { addr: at, size: FRAME_MIN as i64 });
    bus.net.arrive((0..FRAME_MIN as u8).map(|i| 200 + i).collect());
    bus.advance();
    assert_eq!(tryte(p, at), 200);
    assert_eq!(tryte(p, at + FRAME_MIN as i64 - 1), 200 + FRAME_MIN as i64 - 1);
}

/// A block read, a device's store of a whole page (`dma_page_in`).
#[test]
fn a_block_read_is_seen_through_a_kept_page() {
    let (mut bus, _, p) = kept();
    let ctx = &mut Context::new(0);
    store(p, AT + 500, 9);
    bus.block.disk = Some(Box::new(MemoryDisk::new(2)));
    bus.write(ctx, PAGE, 3, 3).unwrap(); // the list: page 3
    bus.write(ctx, block_addr(0), 3, PAGE).unwrap(); // LIST
    bus.write(ctx, block_addr(-3), 3, 1).unwrap(); // COUNT
    bus.write(ctx, block_addr(3), 3, BLOCK_READ).unwrap(); // COMMAND
    bus.now = 100_000;
    bus.advance();
    assert!(bus.block.finished, "the read finished");
    assert_eq!(tryte(p, AT + 500), 0, "the disk's zeros over it");
}

/// Compiled code's registers (`Ctx.regs`) across a helper, which
/// borrows the hart as `&mut` (`helper_compute` and the others).
#[test]
fn a_helper_borrowing_the_hart_leaves_the_registers_pointer_good() {
    // add r1, r2, r-3: registers 14, 15 and 10 of the 27.
    let add = isa::by_name("add").unwrap();
    let add = isa::decode(isa::encode(add, &[("rd", 1), ("rs1", 2), ("rs2", -3)]).unwrap());
    let add = add.unwrap();
    let mut hart = Hart::new(0);
    let hart_ptr: *mut Hart = &mut hart;
    // SAFETY: hart_ptr comes from a live &mut Hart, as in the JIT's `run`.
    let regs = unsafe { Hart::regs_ptr(hart_ptr) };
    // SAFETY: regs points at the hart's 27 registers, which outlive it.
    unsafe {
        *regs.add(15) = 40;
        *regs.add(10) = 2;
    }
    // SAFETY: as in `helper_compute`: nothing else uses the hart meanwhile.
    assert!(unsafe { &mut *hart_ptr }.jit_compute(&add, 0));
    // SAFETY: as above.
    unsafe {
        assert_eq!(*regs.add(14), 42);
        *regs.add(16) = -1;
    }
    assert_eq!(hart.regs()[14..17], [42, 40, -1]);
}

/// The pointer the JIT embeds for a `tlut` table, taken before the table
/// moves into the block, stays good (jit lib.rs, Kind::Tlut).
#[test]
fn a_tlut_tables_pointer_survives_its_move_into_the_block() {
    let mut tables: Vec<TlutGroups> = Vec::new();
    let groups = TlutGroups::new(1234);
    let at = groups.groups().as_ptr() as *const [u8; 729];
    tables.push(groups);
    // SAFETY: at points at the table, which lives in `tables`.
    let got = TlutGroups::apply_groups(unsafe { &*at }, 5, -7);
    assert_eq!(got, TlutGroups::apply_groups(tables[0].groups(), 5, -7));
}
