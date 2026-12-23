//! Physical memory and the devices as a hart reaches them: the
//! [`Memory`] trait, and what each hart's accesses carry with them,
//! [`Context`].
//!
//! The hart, its page walk and its block operations are written against
//! the trait and compiled for each implementation, so rounds mode keeps
//! its own code paths. Rounds mode's implementation is the bus
//! (`bus.rs`) on its default RAM, `TryteRam` (`ram.rs`): one `i16` per
//! tryte, reservations in a table. The bus is generic over its RAM
//! layout (`Ram`), and parallel mode (#114) is to add a second layout,
//! shared between host threads, with each word packed in one host
//! atomic; the operations below that must be one access there (an AMO,
//! `lr`, `sc`) are one call here.
//!
//! The trait's contract is the ISA's and platform.md's (Rounds and
//! parallel mode), which every implementation keeps. Where the bus gives
//! more, the docs say "rounds mode": software must not rely on it.

use crate::bus::{Access, BusError};

/// Tryte-addressed physical memory with the devices behind it, as one
/// hart reaches it. Addresses are physical; translation is the hart's.
///
/// A word is the three trytes centred on its address, and its alignment
/// is the caller's to check. Accesses that `ctx` comes with are made for
/// that hart: devices with a register per hart answer for it, and what
/// the access did that the machine must see is recorded in it.
pub trait Memory {
    /// Read a tryte (width 1) or a word (width 3): RAM, the boot page, or
    /// a device register for a load.
    fn read(
        &mut self,
        ctx: &mut Context,
        addr: i64,
        width: u32,
        access: Access,
    ) -> Result<i64, BusError>;

    /// Write a tryte (width 1, the low tryte of value) or a word. A store
    /// to RAM breaks every other hart's reservation on any word it
    /// touches, and may break the storing hart's own (isa.md 7.9,
    /// platform.md Reservations). Rounds mode keeps the storing hart's
    /// own; parallel mode will not.
    fn write(
        &mut self,
        ctx: &mut Context,
        addr: i64,
        width: u32,
        value: i64,
    ) -> Result<(), BusError>;

    /// Read a tryte or a word of RAM or the boot page on no hart's
    /// behalf: for the page walk, which reads page table entries, and for
    /// debuggers. Never a device (an error there), so nothing is recorded.
    /// In parallel mode this is where a page table entry's load gets its
    /// ordering.
    fn walk_read(&self, addr: i64, width: u32) -> Result<i64, BusError>;

    /// Read a word and write `f` of it back, as one access: an AMO. The
    /// old value. `f` may be called more than once. RAM only: anywhere
    /// else is an access fault before anything is read (isa.md 7.9).
    fn update(
        &mut self,
        ctx: &mut Context,
        addr: i64,
        f: impl Fn(i64) -> i64,
    ) -> Result<i64, BusError>;

    /// Whether an access would reach anything, without making it.
    fn check(&self, addr: i64, access: Access) -> Result<(), BusError>;

    /// Whether addr is in RAM, where an access has no effect but on
    /// memory.
    fn is_ram(&self, addr: i64) -> bool;

    /// Whether compiled code may load (or store) at addr: RAM, the boot
    /// page for a load, and the binary floating point coprocessor, which
    /// only computes for the hart using it. Never another device.
    fn is_memory(&self, addr: i64, store: bool) -> bool;

    // --- block operations (isa.md 7.14) -------------------------------
    //
    // A run is at least one tryte and lies within one page. These are
    // safe methods, so an implementation checks that itself and refuses
    // (does nothing, says false) a run that is empty or leaves its page;
    // the caller then goes a unit at a time. A run that breaks another
    // hart's reservation counts in `ctx.broken`, as a store does: the
    // bus refuses such a run, but a layout that keeps reservations
    // beside the words may carry it out.

    /// Copy k trytes from `from` to `to`, both in RAM and each run within
    /// its page, upward from each, or downward (`down`, both then the
    /// highest), exactly as one tryte at a time in that order would. Or,
    /// where only single accesses will do (the run's store would do more
    /// than write), do nothing and say false.
    fn copy_trytes(&mut self, ctx: &mut Context, from: i64, to: i64, k: i64, down: bool) -> bool;

    /// Store tryte k times from `to` up, a run in RAM within its page; or
    /// do nothing and say false, as `copy_trytes`.
    fn fill_trytes(&mut self, ctx: &mut Context, to: i64, k: i64, tryte: i64) -> bool;

    /// Hand `each` the trytes from `first` up, `chunks` runs of N, all in
    /// RAM within one page; or do nothing and say false.
    fn read_trytes<const N: usize>(
        &mut self,
        first: i64,
        chunks: i64,
        each: impl FnMut(&[i16; N]),
    ) -> bool;

    // --- reservations (isa.md 7.9) ------------------------------------
    //
    // A hart holds at most one reservation. It ends when the hart uses it
    // up (`sc`, `take_reservation`), takes another, or a store breaks it:
    // a hart's (`write`, the block runs) or a device's into RAM (a block
    // read, a received frame), which comes through the devices, not this
    // trait. A trap ends it at the hart; the hart then never relies on it
    // again. Which physical word it was on is the implementation's to
    // keep.

    /// `lr`: read the word and reserve it for `ctx`'s hart, as one access,
    /// in place of any reservation the hart held. RAM only: anywhere
    /// else is an access fault, reserving nothing (isa.md 7.9).
    fn load_reserved(&mut self, ctx: &mut Context, addr: i64) -> Result<i64, BusError>;

    /// `sc`: store the word at `addr` if `ctx`'s hart still holds its
    /// reservation, as one access; whether it stored. The reservation is
    /// used up either way.
    ///
    /// `addr` is where the `sc` translated to, which the hart has not
    /// compared with the word its `lr` reserved; it compares only the
    /// virtual addresses. isa.md 7.9 lets an `sc` fail when it reaches
    /// a physical word other than the reserved one: after `lr` of x, a
    /// change of page table that moves x, and `sc` of x. Rounds mode
    /// does not compare them and stores to the new word, which that
    /// "may" allows; parallel mode (platform.md Reservations) fails it,
    /// as one compare-and-swap of the reserved word.
    ///
    /// Like `lr` and the AMOs, an `sc` on anything but RAM is an access
    /// fault (isa.md 7.9), if its reservation holds, and before any
    /// store. One that fails never faults.
    fn store_conditional(
        &mut self,
        ctx: &mut Context,
        addr: i64,
        value: i64,
    ) -> Result<bool, BusError>;

    /// Whether `ctx`'s hart still holds a reservation, without using it
    /// up.
    fn holds_reservation(&self, ctx: &Context) -> bool;

    /// Use `ctx`'s hart's reservation up: whether it still held.
    fn take_reservation(&mut self, ctx: &mut Context) -> bool;

    // --- decoded code -------------------------------------------------

    /// Note that a hart has decoded the word centred on `addr` (aligned,
    /// in RAM or the boot page), so that a store to it is seen.
    fn mark_code(&mut self, addr: i64);

    /// How many code writes there have been, one for each page a store
    /// over decoded code hit: code decoded before the count last moved
    /// may be stale.
    fn code_writes(&self) -> u64;

    // --- ordering and time (platform.md, Fences) -----------------------
    //
    // Rounds mode is sequentially consistent and has one clock, which the
    // machine sets before each step, so on the bus these do nothing. They
    // are where parallel mode puts its host barriers and reads the host
    // clock.

    /// `fence pred, succ`: order the accesses in `pred` before those in
    /// `succ`. Each set is four trits, RAM reads, RAM writes, MMIO input
    /// and MMIO output, `+` to include (isa.md 7.12); `fence.vm` orders
    /// every set (`isa::FENCE_ALL`).
    fn fence(&mut self, pred: i64, succ: i64);

    /// `fence.i`, after the hart's earlier accesses: whether the hart must
    /// drop the code it decoded. False where a store over decoded code is
    /// seen at once (`code_writes`), so nothing can be stale; true where
    /// the hart may have kept stale code (parallel mode, or strict:
    /// `strict_fence_i`).
    fn fence_i(&mut self) -> bool;

    /// Whether a hart keeps the code it decoded across code writes, until
    /// its own `fence.i` or the decode cache's cap, rather than dropping
    /// it when the count of code writes moves. Read only on the hart's
    /// cold fetch path (`Hart::fetch_miss`). False unless the memory
    /// models a stale instruction fetch.
    fn strict_fence_i(&self) -> bool {
        false
    }

    /// The clock for a read of `time` or `timeh`, given the hart's copy,
    /// which the machine set before the step: so two harts' reads keep
    /// the order of real time (isa.md 5.6).
    fn time(&self, cached: i64) -> i64;
}

/// One hart's side of its accesses. The hart owns it and passes it to
/// every access, so memory and the devices keep no notion of whose turn
/// it is: in rounds mode the harts take turns on one bus, and in
/// parallel mode (platform.md, Rounds and parallel mode) each hart's
/// thread will carry its own.
///
/// What goes here and what goes in the `Memory` value (`&mut self`):
/// state that belongs to the hart lives here, whichever thread runs it,
/// and the machine may look at it between steps (whether the hart
/// touched a device, broke a reservation, still holds one). The
/// `Memory` value is the means of access and holds no hart's state: in
/// rounds mode the one bus; in parallel mode a handle per hart thread
/// onto the shared RAM and the devices' lock. So the reservation as the
/// hart saw it, on parallel mode's layout (`PackedRam`), comes here,
/// beside the hart's number: the word and what `lr` left in it, for
/// `sc`'s compare-and-swap, and the hart's count of epochs. `TryteRam`
/// keeps reservations in its table, where another hart's store finds
/// them, and leaves these fields alone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Context {
    /// The hart making the accesses: the devices with a register per
    /// hart (the hart controller's own slot, the interrupt controller's
    /// CLAIM, the floating point coprocessor, the clock's latches)
    /// answer for it, and in rounds mode its own stores keep its
    /// reservation.
    pub(crate) hart: i64,
    /// Set by an access to a device page that may change what the
    /// machine looks at between steps (interrupt lines, harts started
    /// or stopped, transfers begun): the machine's fast loop
    /// (`Machine::fast_rounds`) stops at once. Cleared by the machine.
    pub(crate) touched_device: bool,
    /// How many of the hart's stores have broken another hart's
    /// reservation: a hart waiting in `wrs` may wake, so a batch of
    /// rounds, or a run of compiled code, ends after one.
    pub(crate) broken: u64,
    /// On `PackedRam`: the word the hart's last `lr` reserved, by
    /// physical address, and the host word `lr` left there, trytes and
    /// epoch, which `sc` swaps only if they are still there. A host
    /// representation, not the ISA's (packed.rs).
    pub(crate) reserved: Option<(i64, u64)>,
    /// On `PackedRam`: how many fresh epochs the hart's `lr`s have put
    /// in words, modulo the epochs a hart has (packed.rs, `epoch_for`).
    /// The machine keeps it across the hart's stops, starts and hot-plug
    /// (`Machine::keep_epochs`).
    pub(crate) epochs: u32,
}

impl Context {
    /// The context of hart `hart`, before any access.
    pub fn new(hart: i64) -> Self {
        Context { hart, ..Context::default() }
    }

    /// The hart making the accesses.
    /// For detrytus-parallel, not a stable interface.
    #[doc(hidden)]
    pub fn hart(&self) -> i64 {
        self.hart
    }

    /// How many of the hart's stores have broken a reservation (`broken`).
    /// For detrytus-parallel, not a stable interface.
    #[doc(hidden)]
    pub fn broken(&self) -> u64 {
        self.broken
    }

    /// The hart's count of epochs (`epochs`), to keep across a stop.
    /// For detrytus-parallel, not a stable interface.
    #[doc(hidden)]
    pub fn epochs(&self) -> Epochs {
        Epochs(self.epochs)
    }
}

/// A hart's count of fresh reservation epochs (`Context::epochs`), kept
/// across a stop. Opaque: outside the core there are only
/// `Epochs::first_life` and counts read from `Context::epochs`, so a
/// count handed to `Hart::set_epochs` is never past the epochs a hart
/// has (packed.rs, `epoch_for`). Handing a hart its own latest count,
/// not an older one or another hart's, stays the caller's job.
/// For detrytus-parallel, not a stable interface.
///
/// Only the constructor's privacy stops this (E0603); the path itself
/// is good, as `first_life`'s example shows:
///
/// ```compile_fail,E0603
/// let _ = detrytus_core::memory::Epochs(719);
/// ```
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Epochs(pub(crate) u32);

impl Epochs {
    /// The count of a hart's first life: none made yet.
    ///
    /// ```
    /// let _ = detrytus_core::memory::Epochs::first_life();
    /// ```
    pub fn first_life() -> Self {
        Epochs(0)
    }
}
