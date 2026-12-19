//! A hart that sees another hart's code write decodes the new word
//! (#203), modelled so that Miri can judge it (`cargo miri test -p
//! detrytus-core --test fetch_after_code_write`).
//!
//! A code write stores the word, then moves the RAM's count of code
//! writes with Release (`PackedRam::hit_code`). A hart keeps its decoded
//! code by that count, which its fetch loads Relaxed; once it sees the
//! count moved it drops what it decoded and reads the words again
//! (`Hart::fetch_miss`), and must read them after an Acquire fence, or
//! nothing orders the store before them and it may decode the old word.
//!
//! Here the hart is the real one and only the memory is modelled: its
//! one instruction word is a plain cell, not an atomic, so a read the
//! store does not happen before is a data race, which Miri reports.
//! Natively it passes either way; RAM's words are atomics, and there the
//! same missing order would only let the old word be read.

use std::cell::UnsafeCell;
use std::hint::spin_loop;
use std::sync::atomic::Ordering::{Acquire, Relaxed, Release};
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::thread;

use detrytus_core::bus::{Access, BusError};
use detrytus_core::hart::Hart;
use detrytus_core::isa;
use detrytus_core::memory::{Context, Memory};

/// What the two harts share: the instruction word at address 0, the
/// count of code writes, and that the reader has decoded the word.
struct Shared {
    word: UnsafeCell<i64>,
    writes: AtomicU64,
    decoded: AtomicBool,
}

// SAFETY: `word` is read and written only as the test orders, through
// `decoded` and `writes`; that order is what Miri checks.
unsafe impl Sync for Shared {}

/// `addi a0, a0, imm`.
fn addi(imm: i64) -> i64 {
    let a0 = isa::reg_number("a0").expect("a register");
    let op = isa::by_name("addi").expect("an instruction");
    isa::encode(op, &[("rd", a0), ("rs1", a0), ("imm", imm)]).expect("fits")
}

/// One hart's view of the memory: the word at 0, which it only fetches.
struct Fetching<'a>(&'a Shared);

impl Memory for Fetching<'_> {
    fn read(&mut self, _: &mut Context, a: i64, w: u32, x: Access) -> Result<i64, BusError> {
        assert_eq!((a, w, x), (0, 3, Access::Fetch), "only the word at 0 is fetched");
        // SAFETY: a plain read, so that one the store does not happen
        // before is a data race under Miri (the module's doc).
        Ok(unsafe { *self.0.word.get() })
    }
    fn write(&mut self, _: &mut Context, _: i64, _: u32, _: i64) -> Result<(), BusError> {
        unreachable!("no stores")
    }
    fn walk_read(&self, _: i64, _: u32) -> Result<i64, BusError> {
        unreachable!("no paging")
    }
    fn update(&mut self, _: &mut Context, _: i64, _: impl Fn(i64) -> i64) -> Result<i64, BusError> {
        unreachable!("no atomics")
    }
    fn check(&self, _: i64, _: Access) -> Result<(), BusError> {
        Ok(())
    }
    fn is_ram(&self, _: i64) -> bool {
        true
    }
    fn is_memory(&self, _: i64, _: bool) -> bool {
        true
    }
    fn copy_trytes(&mut self, _: &mut Context, _: i64, _: i64, _: i64, _: bool) -> bool {
        false
    }
    fn fill_trytes(&mut self, _: &mut Context, _: i64, _: i64, _: i64) -> bool {
        false
    }
    fn read_trytes<const N: usize>(&mut self, _: i64, _: i64, _: impl FnMut(&[i16; N])) -> bool {
        false
    }
    fn load_reserved(&mut self, _: &mut Context, _: i64) -> Result<i64, BusError> {
        unreachable!("no reservations")
    }
    fn store_conditional(&mut self, _: &mut Context, _: i64, _: i64) -> Result<bool, BusError> {
        unreachable!("no reservations")
    }
    fn holds_reservation(&self, _: &Context) -> bool {
        false
    }
    fn take_reservation(&mut self, _: &mut Context) -> bool {
        false
    }
    fn mark_code(&mut self, _: i64) {}
    fn code_writes(&self) -> u64 {
        self.0.writes.load(Relaxed)
    }
    fn fence(&mut self, _: i64, _: i64) {}
    fn fence_i(&mut self) -> bool {
        false
    }
    fn time(&self, cached: i64) -> i64 {
        cached
    }
}

/// One hart decodes `addi a0, a0, 1` and runs it; another stores
/// `addi a0, a0, 100` over it and counts the code write; the first, once
/// it sees the count moved, runs the word again: the new one, read after
/// the store. Its wait for the count is Relaxed, so only the fetch's own
/// order makes the store happen before the read.
#[test]
fn a_hart_that_sees_another_harts_code_write_decodes_the_new_word() {
    let shared = Shared {
        word: UnsafeCell::new(addi(1)),
        writes: AtomicU64::new(0),
        decoded: AtomicBool::new(false),
    };
    // By reference, moved whole: the writer shares the struct, which is
    // `Sync`, not its word.
    let shared = &shared;
    thread::scope(|s| {
        s.spawn(move || {
            while !shared.decoded.load(Acquire) {
                spin_loop();
            }
            // SAFETY: the reader's only read so far happened before this
            // (`decoded`); its next waits for the count below.
            unsafe { *shared.word.get() = addi(100) };
            shared.writes.fetch_add(1, Release);
        });
        let mut memory = Fetching(shared);
        let mut hart = Hart::new(0);
        hart.step(&mut memory).expect("addi");
        assert_eq!(hart.reg("a0"), Some(1));
        shared.decoded.store(true, Release);
        while shared.writes.load(Relaxed) == 0 {
            spin_loop();
        }
        hart.pc = 0;
        hart.step(&mut memory).expect("addi");
        assert_eq!(hart.reg("a0"), Some(101), "the new word");
    });
}
