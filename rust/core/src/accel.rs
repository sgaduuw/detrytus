//! What an accelerator, such as a JIT compiler, plugs into: the hart's
//! side of running compiled code (CONTEXT.md, "A JIT on Cranelift",
//! says why it is shaped so).
//!
//! The core stays free of dependencies: it names the trait and gives
//! compiled code the narrow access it needs, and the compiler lives in
//! its own crate. Compiled code must behave exactly as the interpreter
//! would, one round and one instruction at a time, so the machine only
//! hands it runs of rounds in which nothing outside the hart can change
//! (see `Machine::fast_rounds`) and no interrupt can become pending
//! ([`Hart::quiet_steps`]). Anything else, or anything compiled code
//! is unsure of, it leaves to the interpreter by stopping before it.

use crate::bus::Bus;
use crate::hart::Hart;
use crate::isa::{self, Decoded, Kind};
use crate::memory::Memory;
use crate::ram::{RamId, TryteRam};

/// Runs compiled code for a hart on a memory `M`: rounds mode's bus on
/// its own RAM by default.
///
/// The JIT implements this for memories whose RAM it can load from and
/// store to directly, those that are [`JitMemory`] on a layout it has a
/// lowering for, and for no other: a machine on another memory cannot
/// be given it, which the compiler checks rather than a test at run
/// time.
pub trait Accelerator<M: Memory = Bus<TryteRam>> {
    /// Run the hart from its pc for at most `budget` instructions,
    /// leaving pc at the next one, and say how many ran (0: the
    /// interpreter should run the next one). The machine counts the
    /// rounds and the instructions retired. A run ends after an
    /// instruction that broke another hart's reservation
    /// ([`Hart::reservations_broken`]), as that hart may be waiting in
    /// `wrs` and wake in this round.
    ///
    /// `bus` may be another memory than the last call's: nothing
    /// compiled code kept from one memory reaches another
    /// ([`JitMemory::ram_id`]).
    fn run(&mut self, hart: &mut Hart, bus: &mut M, budget: u64) -> u64;
}

/// How many instructions the interpreter runs after the accelerator
/// declines one, at the least, before asking it again.
const DECLINED_STEPS: u32 = 8;

/// Trytes in a line of code: 243 instructions, about what the JIT
/// compiles in one piece.
const LINE: i64 = 729;

/// When the interpreter asks the accelerator to go on: at once while it
/// runs code, and once it declined, after `DECLINED_STEPS` and then where
/// a jump lands or the pc comes to another line of `LINE` trytes. A pc
/// asked for often is compiled, with the code after it, so the pcs asked
/// for must be few. Those are the same each time round; where a count of
/// steps ends is anywhere in a long run without a jump, and compiled that
/// run from nearly each of its instructions.
#[derive(Clone, Copy, Debug, Default)]
pub struct Declined {
    steps: u32,
    waits: bool,
}

impl Declined {
    /// Whether to interpret the next instruction without asking.
    pub fn waits(&self) -> bool {
        self.waits
    }

    /// The accelerator declined the next instruction.
    pub fn declined(&mut self) {
        *self = Declined { steps: DECLINED_STEPS, waits: true };
    }

    /// The interpreter ran one instruction, or took an interrupt, which
    /// moved the pc. A jump of no more than an instruction's length
    /// forward is taken for none.
    pub fn stepped(&mut self, from: i64, to: i64) {
        if !self.waits {
            return;
        }
        self.steps = self.steps.saturating_sub(1);
        let jumped = !(1..=3).contains(&(to - from));
        let line = |pc: i64| pc.div_euclid(LINE);
        self.waits = self.steps > 0 || !(jumped || line(from) != line(to));
    }
}

/// A memory whose RAM compiled code loads from and stores to directly,
/// through pointers into its pages that it keeps across calls: what the
/// JIT needs of a memory beyond [`Memory`].
///
/// An implementation is `unsafe impl`: safe code (`Accelerator::run`)
/// dereferences the pointers it gives. Without `unsafe` it is refused:
///
/// ```compile_fail
/// # use detrytus_core::accel::{JitMemory, RamView};
/// # use detrytus_core::bus::{Access, Bus, BusError};
/// # use detrytus_core::memory::{Context, Memory};
/// # use detrytus_core::ram::{RamId, TryteRam};
/// struct Unchecked(Bus);
/// # impl Memory for Unchecked {
/// #     fn read(&mut self, c: &mut Context, a: i64, w: u32, x: Access) -> Result<i64, BusError> { self.0.read(c, a, w, x) }
/// #     fn write(&mut self, c: &mut Context, a: i64, w: u32, v: i64) -> Result<(), BusError> { self.0.write(c, a, w, v) }
/// #     fn walk_read(&self, a: i64, w: u32) -> Result<i64, BusError> { self.0.walk_read(a, w) }
/// #     fn update(&mut self, c: &mut Context, a: i64, f: impl Fn(i64) -> i64) -> Result<i64, BusError> { self.0.update(c, a, f) }
/// #     fn check(&self, a: i64, x: Access) -> Result<(), BusError> { self.0.check(a, x) }
/// #     fn is_ram(&self, a: i64) -> bool { self.0.is_ram(a) }
/// #     fn is_memory(&self, a: i64, s: bool) -> bool { self.0.is_memory(a, s) }
/// #     fn copy_trytes(&mut self, c: &mut Context, f: i64, t: i64, k: i64, d: bool) -> bool { self.0.copy_trytes(c, f, t, k, d) }
/// #     fn fill_trytes(&mut self, c: &mut Context, t: i64, k: i64, v: i64) -> bool { self.0.fill_trytes(c, t, k, v) }
/// #     fn read_trytes<const N: usize>(&mut self, f: i64, n: i64, e: impl FnMut(&[i16; N])) -> bool { self.0.read_trytes(f, n, e) }
/// #     fn load_reserved(&mut self, c: &mut Context, a: i64) -> Result<i64, BusError> { self.0.load_reserved(c, a) }
/// #     fn store_conditional(&mut self, c: &mut Context, a: i64, v: i64) -> Result<bool, BusError> { self.0.store_conditional(c, a, v) }
/// #     fn holds_reservation(&self, c: &Context) -> bool { self.0.holds_reservation(c) }
/// #     fn take_reservation(&mut self, c: &mut Context) -> bool { self.0.take_reservation(c) }
/// #     fn mark_code(&mut self, a: i64) { self.0.mark_code(a) }
/// #     fn code_writes(&self) -> u64 { self.0.code_writes() }
/// #     fn fence(&mut self, p: i64, s: i64) { self.0.fence(p, s) }
/// #     fn fence_i(&mut self) -> bool { self.0.fence_i() }
/// #     fn time(&self, c: i64) -> i64 { self.0.time(c) }
/// # }
/// impl JitMemory for Unchecked {
///     type Layout = TryteRam;
///     const HOST_CLOCK: bool = false;
///     const STALE_CODE: bool = false;
///     fn ram_id(&self) -> RamId { self.0.ram_id() }
///     fn ram_page(&mut self, _: i64, _: Option<i64>) -> Option<*mut u8> {
///         Some(0x1000 as *mut u8) // compiled code would load through this
///     }
///     fn ram_view(&self, h: i64) -> RamView { self.0.ram_view(h) }
///     fn code_writes_on(&self, p: i64) -> u64 { self.0.code_writes_on(p) }
///     fn code_writes_settled_on(&self, p: i64) -> u64 { self.0.code_writes_settled_on(p) }
///     fn cleared(&mut self) {}
/// }
/// ```
///
/// With `unsafe` the same impl compiles (should `Memory` gain a method,
/// this one breaks, where the one above would go on failing for that):
///
/// ```
/// # use detrytus_core::accel::{JitMemory, RamView};
/// # use detrytus_core::bus::{Access, Bus, BusError};
/// # use detrytus_core::memory::{Context, Memory};
/// # use detrytus_core::ram::{RamId, TryteRam};
/// struct Checked(Bus);
/// # impl Memory for Checked {
/// #     fn read(&mut self, c: &mut Context, a: i64, w: u32, x: Access) -> Result<i64, BusError> { self.0.read(c, a, w, x) }
/// #     fn write(&mut self, c: &mut Context, a: i64, w: u32, v: i64) -> Result<(), BusError> { self.0.write(c, a, w, v) }
/// #     fn walk_read(&self, a: i64, w: u32) -> Result<i64, BusError> { self.0.walk_read(a, w) }
/// #     fn update(&mut self, c: &mut Context, a: i64, f: impl Fn(i64) -> i64) -> Result<i64, BusError> { self.0.update(c, a, f) }
/// #     fn check(&self, a: i64, x: Access) -> Result<(), BusError> { self.0.check(a, x) }
/// #     fn is_ram(&self, a: i64) -> bool { self.0.is_ram(a) }
/// #     fn is_memory(&self, a: i64, s: bool) -> bool { self.0.is_memory(a, s) }
/// #     fn copy_trytes(&mut self, c: &mut Context, f: i64, t: i64, k: i64, d: bool) -> bool { self.0.copy_trytes(c, f, t, k, d) }
/// #     fn fill_trytes(&mut self, c: &mut Context, t: i64, k: i64, v: i64) -> bool { self.0.fill_trytes(c, t, k, v) }
/// #     fn read_trytes<const N: usize>(&mut self, f: i64, n: i64, e: impl FnMut(&[i16; N])) -> bool { self.0.read_trytes(f, n, e) }
/// #     fn load_reserved(&mut self, c: &mut Context, a: i64) -> Result<i64, BusError> { self.0.load_reserved(c, a) }
/// #     fn store_conditional(&mut self, c: &mut Context, a: i64, v: i64) -> Result<bool, BusError> { self.0.store_conditional(c, a, v) }
/// #     fn holds_reservation(&self, c: &Context) -> bool { self.0.holds_reservation(c) }
/// #     fn take_reservation(&mut self, c: &mut Context) -> bool { self.0.take_reservation(c) }
/// #     fn mark_code(&mut self, a: i64) { self.0.mark_code(a) }
/// #     fn code_writes(&self) -> u64 { self.0.code_writes() }
/// #     fn fence(&mut self, p: i64, s: i64) { self.0.fence(p, s) }
/// #     fn fence_i(&mut self) -> bool { self.0.fence_i() }
/// #     fn time(&self, c: i64) -> i64 { self.0.time(c) }
/// # }
/// // SAFETY: it does not hold (0x1000); nothing uses this impl, which
/// // is here only to show that it compiles.
/// unsafe impl JitMemory for Checked {
///     type Layout = TryteRam;
///     const HOST_CLOCK: bool = false;
///     const STALE_CODE: bool = false;
///     fn ram_id(&self) -> RamId { self.0.ram_id() }
///     fn ram_page(&mut self, _: i64, _: Option<i64>) -> Option<*mut u8> {
///         Some(0x1000 as *mut u8) // compiled code would load through this
///     }
///     fn ram_view(&self, h: i64) -> RamView { self.0.ram_view(h) }
///     fn code_writes_on(&self, p: i64) -> u64 { self.0.code_writes_on(p) }
///     fn code_writes_settled_on(&self, p: i64) -> u64 { self.0.code_writes_settled_on(p) }
///     fn cleared(&mut self) {}
/// }
/// ```
///
/// # Safety
///
/// `Layout` describes the memory `ram_page`'s pointer points into.
/// That pointer, in `Layout`'s form, is valid for every access compiled
/// code makes to its page for as long as the RAM `ram_id` names lives,
/// and no access that RAM makes invalidates it. No two RAMs ever share
/// a `ram_id`.
///
/// On a RAM one thread uses, compiled code's accesses never overlap any
/// other access to it. On a RAM threads share they can, and that is a
/// data race in Rust's memory model: a plain store compiled code makes
/// may meet a Rust atomic on the same host word on another thread.
/// Such a memory is sound only by the host's guarantee for code Rust
/// does not compile: every access to a tryte, Rust's and compiled
/// code's, must be one aligned access to the one host word holding it,
/// single-copy atomic on the host (Cranelift at `opt_level` "none"
/// emits each plain load and store as one instruction, and each CAS as
/// one atomic access: one instruction with LSE or `lock cmpxchg`, an
/// exclusive loop without), and compiled code's stores must
/// keep the RAM's own rules for the word's other trytes and its
/// epoch.
pub unsafe trait JitMemory: Memory {
    /// How the RAM's pages are laid out in host memory, which decides
    /// how compiled code reads and writes them: the JIT has a lowering
    /// of loads and stores per layout.
    type Layout;

    /// Whether the hart's clock is the host's (parallel mode): set by
    /// the hart's thread from the host between runs, and taken fresh by
    /// a read of `time` (`Memory::time`). Otherwise it is rounds mode's,
    /// a tick a step, which the machine sets after each run. A system
    /// instruction compiled code runs sees the clock as the machine
    /// would have it at its step ([`Hart::jit_system`]).
    const HOST_CLOCK: bool;

    /// Whether code another hart wrote may be stale until the hart's
    /// `fence.i`, which [`Memory::fence_i`] then answers true (parallel
    /// mode's Port). Compiled code is then dropped whenever the hart's
    /// `fence.i` drops its decoded code ([`Hart::code_drops`]), so it
    /// must be true for any memory whose `fence_i` can be. False, the
    /// JIT does not look, and rounds mode pays nothing for the look.
    const STALE_CODE: bool;

    /// Which RAM this is. A pointer from [`ram_page`](Self::ram_page)
    /// is valid only while that RAM lives, and no other RAM ever has
    /// its id, so compiled code keeps its pointers by it
    /// ([`MemoryView`]), as it does its code.
    fn ram_id(&self) -> RamId;

    /// Where a RAM page lives in host memory, for compiled code to load
    /// and store directly, in the layout's own form (`TryteRam`: the
    /// `i16` tryte at the page's centre). None for a page outside RAM.
    ///
    /// For a store, by hart `store_by`, None where such a store must do
    /// more than write: on `TryteRam`, where the page holds decoded code
    /// or another hart holds a reservation.
    ///
    /// The pointer is valid as long as the RAM, and no access the RAM
    /// makes, to that page or another, invalidates it (#173).
    fn ram_page(&mut self, page: i64, store_by: Option<i64>) -> Option<*mut u8>;

    /// The RAM's part of hart h's view of memory ([`MemoryView`]): what,
    /// besides the hart's translations, decides which pages compiled
    /// code may reach directly.
    fn ram_view(&self, h: i64) -> RamView;

    /// How many code writes have hit physical page `page`
    /// ([`Ram::code_writes_on`](crate::ram::Ram::code_writes_on)): code
    /// compiled from the page is stale once it has moved, and only that
    /// code. Read once [`Memory::code_writes`] has moved, after an
    /// Acquire fence: a code write counts on its page first, then on the
    /// RAM with Release, so the page's count read is no older than the
    /// RAM's.
    fn code_writes_on(&self, page: i64) -> u64;

    /// How many of those have been counted on the RAM too
    /// ([`Ram::code_writes_settled_on`](crate::ram::Ram::code_writes_settled_on)),
    /// read with Acquire: what the JIT notes for a page before it gathers
    /// any of its code. Every write counted here moved
    /// [`Memory::code_writes`] first, so the hart's decoded code, which
    /// it keeps by that count, holds none of the old words; a write not
    /// yet counted here is counted by `code_writes_on`, so the code
    /// gathered is dropped at the JIT's next look.
    fn code_writes_settled_on(&self, page: i64) -> u64;

    /// A store compiled code made in place cleared a reservation's
    /// epoch ([`Hart::jit_cleared`], which counts the break): do what
    /// the memory's own store does then beyond the store. On a RAM
    /// threads share, wake the harts waiting in `wrs`, as the epoch may
    /// have been one's; on rounds mode's bus nothing, as the machine
    /// sees the hart's count of breaks after the run.
    fn cleared(&mut self);
}

/// How compiled code may treat an instruction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// Reads and writes only the hart's registers: [`Hart::jit_compute`].
    Compute,
    /// A load of 1 or 3 trytes ([`Hart::jit_load`]), or the 4 of a
    /// binary load ([`Hart::jit_binary_load`]), or the 4 or 2 of one in
    /// network order ([`Hart::jit_network_load`]).
    Load(u32),
    /// A store of 1 or 3 trytes ([`Hart::jit_store`]), or the 4 of a
    /// binary store ([`Hart::jit_binary_store`]), or the 4 or 2 of one in
    /// network order ([`Hart::jit_network_store`]).
    Store(u32),
    /// Loads and stores the core makes whole, or not at all
    /// ([`Hart::jit_memory`]): `lwm`, `swm` and the block operations.
    Memory,
    /// A jump or branch: ends a block.
    Control,
    /// A CSR access, `tret` or an atomic: [`Hart::jit_system`]. Ends a
    /// block and the run, as it may change what bounds the run.
    System,
    /// Anything else (traps, waits, fences): left to the
    /// interpreter, so a block ends before it.
    Other,
}

pub fn class(d: &Decoded) -> Class {
    match d.op.kind {
        Kind::Lt => Class::Load(1),
        Kind::Lw => Class::Load(3),
        Kind::St => Class::Store(1),
        Kind::Sw => Class::Store(3),
        Kind::Bld | Kind::Blds => Class::Load(isa::BINARY_TRYTES as u32),
        Kind::Bst => Class::Store(isa::BINARY_TRYTES as u32),
        Kind::Bldn => Class::Load(4),
        Kind::Bldnh => Class::Load(2),
        Kind::Bstn => Class::Store(4),
        Kind::Bstnh => Class::Store(2),
        Kind::Lwm | Kind::Swm | Kind::Tmove | Kind::Tfill | Kind::Bsum | Kind::Wsum => {
            Class::Memory
        }
        Kind::Jal | Kind::Jalr | Kind::B | Kind::Br3 => Class::Control,
        Kind::Wrs
        | Kind::Sys
        | Kind::Brk
        | Kind::Fence
        | Kind::FenceI
        | Kind::Cclean
        | Kind::Cflush
        | Kind::Cinval
        | Kind::FenceVm
        | Kind::Wfi => Class::Other,
        Kind::Csrrw
        | Kind::Csrrtmax
        | Kind::Csrrtmin
        | Kind::Tret
        | Kind::Amoswap
        | Kind::Amoadd
        | Kind::Amomin
        | Kind::Amomax
        | Kind::Amotlut
        | Kind::Cas
        | Kind::Lr
        | Kind::Sc => Class::System,
        _ => Class::Compute,
    }
}

/// What a hart's map from virtual pages to RAM depends on
/// ([`Hart::jit_view`]): compiled code keeps pages it found only while
/// this is unchanged. It names the RAM, so pages found in one RAM are
/// never taken for another's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemoryView {
    pub(crate) hart: i64,
    pub(crate) ring: i64,
    pub(crate) ptbr: crate::mmu::Ptbr,
    pub(crate) sua: bool,
    pub(crate) generation: u64,
    pub(crate) ram: RamId,
    pub(crate) layout: RamView,
}

/// The RAM's part of a [`MemoryView`] ([`JitMemory::ram_view`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RamView {
    /// How many times a page first had a word decoded in it: on
    /// `TryteRam` a store slot is only for a page with no decoded code.
    pub(crate) code_pages: u64,
    /// Whether a hart other than the viewing one holds a reservation:
    /// on `TryteRam` no page takes stores directly then.
    pub(crate) reserved: bool,
}

impl RamView {
    /// The part of a RAM whose every page takes compiled code's loads
    /// and stores directly, which checks epochs and code marks on each
    /// store itself (`PackedRam`'s, on any memory): nothing.
    pub const NONE: RamView = RamView { code_pages: 0, reserved: false };
}

/// An instruction compiled code may run: decoded, and how far pc moves
/// past it.
#[derive(Clone, Copy, Debug)]
pub struct Insn {
    pub d: Decoded,
    pub advance: i64,
}
