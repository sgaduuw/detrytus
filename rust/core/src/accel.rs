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

/// A memory whose RAM compiled code loads from and stores to directly,
/// through pointers into its pages that it keeps across calls: what the
/// JIT needs of a memory beyond [`Memory`].
pub trait JitMemory: Memory {
    /// How the RAM's pages are laid out in host memory, which decides
    /// how compiled code reads and writes them: the JIT has a lowering
    /// of loads and stores per layout.
    type Layout;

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

    /// A store compiled code made itself cleared a reservation epoch, on
    /// a layout that keeps them in the words: do what the memory does
    /// after such a store (on a `Port`, wake harts in `wrs`). Cold: such
    /// a store is rare.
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

/// An instruction compiled code may run: decoded, and how far pc moves
/// past it.
#[derive(Clone, Copy, Debug)]
pub struct Insn {
    pub d: Decoded,
    pub advance: i64,
}
