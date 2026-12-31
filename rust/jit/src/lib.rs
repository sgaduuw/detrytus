//! A JIT compiler for detrytus: runs of ternary instructions compiled
//! to host code with Cranelift, for whatever host this is built for
//! (x86-64, arm64, ...), using the CPU features found at run time.
//!
//! A block is the run of instructions from a pc up to and including
//! the first jump or branch, stopping short of anything compiled code
//! leaves to the interpreter (atomics, system instructions, a fetch that
//! would trap) and at the end of the page. Blocks are kept by virtual
//! pc and the physical address it fetches from, so each is built from
//! one physical page's words, and are grouped by that page into sets,
//! each page's compiled into a Cranelift module of its own. The sets
//! are kept in a store (`CodeStore`), one per machine, which every
//! hart's JIT may share (`Jit::sharing`): code one hart compiled
//! another runs, and each hart keeps a lookaside of the blocks it found
//! there. A store over decoded code retires the set of the page it hit,
//! its blocks, visits and module, and no other page's
//! (`JitMemory::code_writes_on`, #203); a `fence.i` that drops the
//! hart's decoded code drops only that hart's lookaside, and a block it
//! finds in the store afterwards is checked against the code it fetches
//! before it runs. A module is freed with the last thing holding it:
//! its set, and each block made from it, in the store or in a hart's
//! lookaside (#206).
//!
//! Compiled code does exactly what the interpreter would. Integer
//! arithmetic, compares, selects and control flow are compiled inline;
//! other register-only instructions call back into the core
//! (`Hart::jit_compute`).
//!
//! Loads and stores to RAM are compiled inline too, through a small
//! direct-mapped table from virtual page to where the RAM page lives in
//! host memory (`Hart::jit_page`), kept while the hart's view of memory
//! (`Hart::jit_view`) is unchanged. An access the table misses calls
//! back into the core (`Hart::jit_load`, `Hart::jit_store`), which
//! refuses devices and anything that would trap, and fills the table
//! if the page qualifies. A refusal ends the block before that
//! instruction, and the interpreter runs it. A store that breaks
//! another hart's reservation ends the run after it, as that hart may
//! be waiting in `wrs`. On `TryteRam` such a store never takes the
//! inline path: no page qualifies for stores while another hart holds
//! a reservation. On `PackedRam` a word store to a word holding an
//! epoch is left to the core, and a tryte store clears the epoch in
//! the access that writes it, then calls `helper_cleared` and ends the
//! run (`lower::packed`).
//!
//! The JIT is generic over the memory it runs on: everything but those
//! inline accesses is the same for every memory, and they are lowered
//! per RAM layout (`lower`), so it is an `Accelerator<M>` for each
//! memory `M` that is a `JitMemory` on a layout with a lowering, and for
//! nothing else. Rounds mode's bus on its own RAM, `TryteRam`, is one,
//! and a machine on it takes the JIT:
//!
//! ```
//! let mut machine = detrytus_core::Machine::new(1, 1);
//! machine.set_accelerator(Some(Box::new(detrytus_jit::Jit::new())));
//! ```
//!
//! and so is one on parallel mode's layout, `PackedRam`, which has a
//! lowering of its own (`run --ram packed`):
//!
//! ```
//! use detrytus_core::{Machine, packed::PackedRam};
//! let mut machine = Machine::with_ram(1, 1, 1, PackedRam::new(1));
//! machine.set_accelerator(Some(Box::new(detrytus_jit::Jit::new())));
//! ```
//!
//! A machine on a memory without a lowering cannot be given it; the
//! compiler refuses, as here for any `R`:
//!
//! ```compile_fail,E0277
//! use detrytus_core::{Machine, ram::Ram};
//! fn give<R: Ram>(machine: &mut Machine<R>) {
//!     machine.set_accelerator(Some(Box::new(detrytus_jit::Jit::new())));
//! }
//! ```
//!
//! and for a layout of its own, which has none (stable rustdoc does not
//! check a `compile_fail`'s error code: it is `Bus<Other>: JitMemory`
//! not satisfied, E0277):
//!
//! ```compile_fail
//! # use detrytus_core::bus::Bus;
//! # use detrytus_core::hart::{Hart, Stop};
//! # use detrytus_core::memory::Context;
//! # use detrytus_core::ram::{Ram, TryteRam};
//! struct Other(TryteRam);
//! # impl Ram for Other {
//! #     fn ram_pages(&self) -> Option<i64> { self.0.ram_pages() }
//! #     fn get(&self, a: i64) -> i64 { self.0.get(a) }
//! #     fn word(&self, a: i64) -> i64 { self.0.word(a) }
//! #     fn store(&mut self, c: &mut Context, a: i64, w: u32, v: i64) { self.0.store(c, a, w, v) }
//! #     fn update(&mut self, c: &mut Context, a: i64, f: impl Fn(i64) -> i64) -> i64 { self.0.update(c, a, f) }
//! #     fn load_reserved(&mut self, c: &mut Context, a: i64) -> i64 { self.0.load_reserved(c, a) }
//! #     fn store_conditional(&mut self, c: &mut Context, a: i64, v: i64) -> bool { self.0.store_conditional(c, a, v) }
//! #     fn holds_reservation(&self, c: &Context) -> bool { self.0.holds_reservation(c) }
//! #     fn take_reservation(&mut self, c: &mut Context) -> bool { self.0.take_reservation(c) }
//! #     fn copy_trytes(&mut self, c: &mut Context, f: i64, t: i64, k: i64, d: bool) -> bool { self.0.copy_trytes(c, f, t, k, d) }
//! #     fn fill_trytes(&mut self, c: &mut Context, t: i64, k: i64, v: i64) -> bool { self.0.fill_trytes(c, t, k, v) }
//! #     fn read_trytes<const N: usize>(&mut self, f: i64, n: i64, e: impl FnMut(&[i16; N])) -> bool { self.0.read_trytes(f, n, e) }
//! #     fn poke(&mut self, a: i64, t: i64) { self.0.poke(a, t) }
//! #     fn dma_page_in(&mut self, p: i64, t: &[i16]) { self.0.dma_page_in(p, t) }
//! #     fn dma_page_out(&self, p: i64, o: &mut Vec<i16>) { self.0.dma_page_out(p, o) }
//! #     fn dma_in(&mut self, a: i64, t: impl ExactSizeIterator<Item = i64>) { self.0.dma_in(a, t) }
//! #     fn mark_code(&mut self, a: i64) { self.0.mark_code(a) }
//! #     fn code_writes(&self) -> u64 { self.0.code_writes() }
//! #     fn code_writes_on(&self, p: i64) -> u64 { self.0.code_writes_on(p) }
//! #     fn code_writes_settled_on(&self, p: i64) -> u64 { self.0.code_writes_settled_on(p) }
//! #     fn step(h: &mut Hart, b: &mut Bus<Self>) -> Result<(), Stop> { h.step(b) }
//! # }
//! fn give(machine: &mut detrytus_core::Machine<Other>) {
//!     machine.set_accelerator(Some(Box::new(detrytus_jit::Jit::new())));
//! }
//! ```
//!
//! while a machine on that layout, without the JIT, compiles:
//!
//! ```
//! # use detrytus_core::bus::Bus;
//! # use detrytus_core::hart::{Hart, Stop};
//! # use detrytus_core::memory::Context;
//! # use detrytus_core::ram::{Ram, TryteRam};
//! struct Other(TryteRam);
//! # impl Ram for Other {
//! #     fn ram_pages(&self) -> Option<i64> { self.0.ram_pages() }
//! #     fn get(&self, a: i64) -> i64 { self.0.get(a) }
//! #     fn word(&self, a: i64) -> i64 { self.0.word(a) }
//! #     fn store(&mut self, c: &mut Context, a: i64, w: u32, v: i64) { self.0.store(c, a, w, v) }
//! #     fn update(&mut self, c: &mut Context, a: i64, f: impl Fn(i64) -> i64) -> i64 { self.0.update(c, a, f) }
//! #     fn load_reserved(&mut self, c: &mut Context, a: i64) -> i64 { self.0.load_reserved(c, a) }
//! #     fn store_conditional(&mut self, c: &mut Context, a: i64, v: i64) -> bool { self.0.store_conditional(c, a, v) }
//! #     fn holds_reservation(&self, c: &Context) -> bool { self.0.holds_reservation(c) }
//! #     fn take_reservation(&mut self, c: &mut Context) -> bool { self.0.take_reservation(c) }
//! #     fn copy_trytes(&mut self, c: &mut Context, f: i64, t: i64, k: i64, d: bool) -> bool { self.0.copy_trytes(c, f, t, k, d) }
//! #     fn fill_trytes(&mut self, c: &mut Context, t: i64, k: i64, v: i64) -> bool { self.0.fill_trytes(c, t, k, v) }
//! #     fn read_trytes<const N: usize>(&mut self, f: i64, n: i64, e: impl FnMut(&[i16; N])) -> bool { self.0.read_trytes(f, n, e) }
//! #     fn poke(&mut self, a: i64, t: i64) { self.0.poke(a, t) }
//! #     fn dma_page_in(&mut self, p: i64, t: &[i16]) { self.0.dma_page_in(p, t) }
//! #     fn dma_page_out(&self, p: i64, o: &mut Vec<i16>) { self.0.dma_page_out(p, o) }
//! #     fn dma_in(&mut self, a: i64, t: impl ExactSizeIterator<Item = i64>) { self.0.dma_in(a, t) }
//! #     fn mark_code(&mut self, a: i64) { self.0.mark_code(a) }
//! #     fn code_writes(&self) -> u64 { self.0.code_writes() }
//! #     fn code_writes_on(&self, p: i64) -> u64 { self.0.code_writes_on(p) }
//! #     fn code_writes_settled_on(&self, p: i64) -> u64 { self.0.code_writes_settled_on(p) }
//! #     fn step(h: &mut Hart, b: &mut Bus<Self>) -> Result<(), Stop> { h.step(b) }
//! # }
//! let machine = detrytus_core::Machine::with_ram(1, 1, 1, Other(TryteRam::default()));
//! # drop(machine);
//! ```
//!
//! Nothing it keeps from one memory reaches another: compiled code is
//! dropped, and pages found are kept apart, by the RAM's id
//! (`JitMemory::ram_id`), so a JIT run on another machine's bus runs as
//! a new one would.

use std::collections::hash_map::Entry;
use std::marker::PhantomData;
use std::mem;
use std::sync::atomic::{Ordering::Acquire, fence};
use std::sync::{Arc, PoisonError};

use cranelift_codegen::ir::condcodes::IntCC;
use cranelift_codegen::ir::{
    AbiParam, BlockArg, FuncRef, InstBuilder, MemFlagsData, Type, Value, types,
};
use cranelift_codegen::isa::OwnedTargetIsa;
use cranelift_codegen::settings::{self, Configurable};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{FuncId, Linkage, Module, default_libcall_names};

use detrytus_core::accel::{self, Accelerator, Class, Insn, JitMemory, MemoryView};
use detrytus_core::alu::TlutGroups;
use detrytus_core::bus::{Bus, PAGE, page_of};
use detrytus_core::fastmap::FastMap;
use detrytus_core::hart::Hart;
use detrytus_core::isa::{self, Kind};
use detrytus_core::ram::RamId;
use detrytus_core::trits::{WORD_MAX, WORD_MOD, low, pow3, wrap};

mod code;
mod lower;
mod store;
pub use code::CodeStore;
use code::{Code, Set, sync_instructions};
use lower::Lower;
use store::Visit;

/// The most instructions in one compiled function.
const REGION_MAX: usize = 256;

/// Visits before code at a pc is compiled, unless the JIT was made
/// with another threshold (`Jit::with_threshold`).
pub const HOT: u32 = 1000;

/// Drop everything compiled past this many blocks, to bound memory.
const BLOCKS_MAX: usize = 1 << 16;

/// The most visits to a cold key a hart counts on its own before it
/// takes them to the key's set (`Jit::run`): the set's lock, its maps
/// and the `Arc` of it cost a visit to cold code some hundred host
/// instructions, against two lookups when each JIT counted its own,
/// and cold visits are a third of the lookups in trylobite's benchmark
/// (#203). A key another hart compiled meanwhile is found this many
/// visits late at most.
const VISIT_BATCH: u32 = 64;

/// What a load helper returns when it refuses: no word is this small.
const REFUSED: i64 = i64::MIN;

/// The width compiled code gives the load and store helpers for a
/// binary access (isa.md 7.8), and for `blds` its signed form. Words
/// and trytes are 3 and 1.
const BINARY: i64 = detrytus_core::isa::BINARY_TRYTES as i64;
const BINARY_SIGNED: i64 = -BINARY;

/// Added to the trytes of a network-order access (4 or 2) for the
/// width the load and store helpers are given.
const NETWORK: i64 = 16;

/// Slots in each page table (a power of 3 would not help: slots are
/// picked by the page number's low bits).
const PAGE_SLOTS: usize = 256;

/// A page table slot: a virtual page number and where the RAM page it
/// maps to lives in host memory, in the layout's form
/// (`JitMemory::ram_page`; `TryteRam`: its centre tryte), or `EMPTY`.
#[repr(C)]
#[derive(Clone, Copy)]
struct Slot {
    vpage: i64,
    host: *mut u8,
}

const SLOT_BYTES: i64 = 16;
const SLOT_HOST: i32 = 8;

/// No page number is this small.
const EMPTY: Slot = Slot { vpage: i64::MIN, host: std::ptr::null_mut() };

/// Pages compiled code loads from and stores to directly, by virtual
/// page number, found while the hart's view of memory was `view`.
struct Pages {
    view: Option<MemoryView>,
    load: Box<[Slot]>,
    store: Box<[Slot]>,
}

impl Pages {
    fn new() -> Self {
        Pages {
            view: None,
            load: vec![EMPTY; PAGE_SLOTS].into(),
            store: vec![EMPTY; PAGE_SLOTS].into(),
        }
    }
}

/// Views kept at once: a kernel and the program it runs alternate, and
/// each keeps its pages across the switch.
const VIEWS: usize = 4;

/// The pages found in the last few views, most recent first.
struct Views(Vec<Pages>);

impl Views {
    fn new() -> Self {
        Views((0..VIEWS).map(|_| Pages::new()).collect())
    }

    /// The pages for a view: those found in it earlier, or none. A view
    /// that differs in anything (a fence, newly decoded code) shares
    /// nothing with an older one, which is never current again.
    ///
    /// Each entry to compiled code asks, nearly always for the view it
    /// asked for last: that case stays inline in `run`, which LLVM no
    /// longer inlined the whole of once two memories had a JIT.
    #[inline]
    fn get(&mut self, view: MemoryView) -> &mut Pages {
        if self.0[0].view == Some(view) {
            return &mut self.0[0];
        }
        self.switch(view)
    }

    /// `get` for a view other than the last one.
    #[cold]
    #[inline(never)]
    fn switch(&mut self, view: MemoryView) -> &mut Pages {
        let i = match self.0.iter().position(|p| p.view == Some(view)) {
            Some(i) => i,
            None => {
                let oldest = self.0.last_mut().expect("VIEWS > 0");
                oldest.load.fill(EMPTY);
                oldest.store.fill(EMPTY);
                oldest.view = Some(view);
                VIEWS - 1
            }
        };
        self.0[..=i].rotate_right(1);
        &mut self.0[0]
    }
}

fn slot_of(vpage: i64) -> usize {
    (vpage as usize) & (PAGE_SLOTS - 1)
}

/// Splitting a value into a multiple of PAGE (a tryte's range) and the
/// balanced remainder, without a division: v + SPLIT_BIAS is never
/// negative and stays below 2^46, and for such t,
/// floor(t / PAGE) = umulhi(t, SPLIT_MAGIC) >> SPLIT_SHIFT.
const SPLIT_STEPS: i64 = 1 << 30;
const SPLIT_BIAS: i64 = PAGE / 2 + PAGE * SPLIT_STEPS;
const SPLIT_SHIFT: i64 = 14;
const SPLIT_MAGIC: u64 = ((1u128 << (64 + SPLIT_SHIFT)) / PAGE as u128 + 1) as u64;

/// The multiplicative inverse of 3 modulo 2^64: x is a multiple of 3
/// exactly when x * INV3 <= u64::MAX / 3.
const INV3: u64 = 0xAAAA_AAAA_AAAA_AAAB;

/// What compiled code is called with. Its layout is fixed: compiled
/// code reads `regs` and `insns` and writes `next_pc` at these offsets.
#[repr(C)]
struct Ctx<M> {
    regs: *mut i64,
    hart: *mut Hart,
    bus: *mut M,
    insns: *const Insn,
    next_pc: i64,
    /// The most instructions the call may run.
    budget: i64,
    /// `Pages::load` and `Pages::store`.
    load_pages: *mut Slot,
    store_pages: *mut Slot,
    /// Instructions run by earlier calls in this `run`, for the clock a
    /// system instruction reads.
    before: i64,
    /// Set by a system instruction, or a store that broke another hart's
    /// reservation: return to the machine.
    stop: i64,
    /// The view of memory `load_pages` and `store_pages` belong to: the
    /// one the call began in.
    view: MemoryView,
}

impl<M> Ctx<M> {
    /// The context for one call of compiled code: the one place its
    /// pointers are made, `run`'s and the tests'. Every pointer to the
    /// hart comes from one raw pointer, and `regs` from that one through
    /// `Hart::regs_ptr`, so each helper's `&mut *ctx.hart` leaves `regs`
    /// valid (#173). `next_pc` starts at pc, where the call begins.
    #[allow(clippy::too_many_arguments)] // one per field the caller decides
    fn new(
        hart: &mut Hart,
        bus: &mut M,
        insns: &[Insn],
        pages: &mut Pages,
        view: MemoryView,
        pc: i64,
        budget: i64,
        before: i64,
    ) -> Ctx<M> {
        let hart: *mut Hart = hart;
        Ctx {
            // SAFETY: hart comes from a live &mut Hart.
            regs: unsafe { Hart::regs_ptr(hart) },
            hart,
            bus,
            insns: insns.as_ptr(),
            next_pc: pc,
            budget,
            load_pages: pages.load.as_mut_ptr(),
            store_pages: pages.store.as_mut_ptr(),
            before,
            stop: 0,
            view,
        }
    }
}

const CTX_REGS: i32 = 0;
const CTX_NEXT_PC: i32 = 32;
const CTX_BUDGET: i32 = 40;
const CTX_LOAD_PAGES: i32 = 48;
const CTX_STORE_PAGES: i32 = 56;

/// A compiled block: returns how many of its instructions ran, having
/// written the pc to go on from into `next_pc`.
type BlockFn<M> = unsafe extern "C" fn(*mut Ctx<M>) -> i64;

struct Block<M> {
    f: BlockFn<M>,
    /// The function's instructions, for helpers that run one.
    insns: Box<[Insn]>,
    /// The pc of each of `insns`, to check the block against the code a
    /// hart fetches there now (`Jit::current`).
    pcs: Box<[i64]>,
    /// Truth tables its `tlut`s use, which compiled code points at.
    _tables: Vec<TlutGroups>,
    /// The module `f` is in, kept as long as the block is.
    _code: Arc<Code>,
}

/// A block's key: (virtual pc, physical address).
type Key = (i64, i64);

/// The set a JIT took a page's blocks from, and the keys it visited in
/// it, each once, in its lookaside or counted cold: every block is
/// built from one page's words (`gather`), so a code write on the page
/// makes exactly these stale.
struct Local<M> {
    set: Arc<Set<M>>,
    keys: Vec<Key>,
}

/// A cold key's visits, as a hart counts them on its own.
struct Tally {
    /// Visits since the last one taken to the set.
    held: u32,
    /// The set's count of visits as of that one.
    seen: u32,
}

/// The JIT, for memory `M`: a hart's lookaside of compiled blocks, found
/// or compiled in its store.
pub struct Jit<M = Bus> {
    /// The host's instruction set, found once, for every page's module.
    isa: OwnedTargetIsa,
    builder: FunctionBuilderContext,
    /// Compiled code by physical page, this JIT's own or shared.
    store: Arc<CodeStore<M>>,
    /// The blocks found or compiled, by key; None where nothing
    /// compiles. Every key is in its page's `local` keys.
    look: FastMap<Key, Option<Arc<Block<M>>>>,
    /// By physical page, the set its keys came from.
    local: FastMap<i64, Local<M>>,
    /// Keys visited and still cold: visits not yet taken to the key's
    /// set, and the set's count as last answered. Every key is in its
    /// page's `local` keys, and not in `look`.
    cold: FastMap<Key, Tally>,
    /// The store's `hot`.
    hot: u32,
    /// The RAM the blocks were made from, once there is one.
    ram: Option<RamId>,
    /// Its `code_writes` when the pages were last looked at: set only by
    /// `refresh`, after its Acquire fence (`miss` relies on it).
    writes: u64,
    /// The hart's `code_drops` when they were made: a `fence.i` that
    /// dropped its decoded code drops the lookaside too, and blocks then
    /// found in the store are checked against the hart's code (#114,
    /// stage 5, PR 4; #203 PR 3).
    /// Per hart: under threads each hart has a JIT of its own; in
    /// rounds mode, where one serves every hart, it never moves.
    code_drops: u64,
    /// Blocks this JIT compiled, and blocks compiled by it or another
    /// that it dropped from its lookaside since (`compiles`, `drops`).
    compiled: u64,
    dropped: u64,
    /// What `Accelerator::refused` answers.
    refused: bool,
    pages: Views,
    /// Compiled code and the helpers it calls take an `M`.
    memory: PhantomData<fn(&mut M)>,
}

#[derive(Clone, Copy)]
struct Helpers {
    load: FuncId,
    store: FuncId,
    compute: FuncId,
    tlut: FuncId,
    system: FuncId,
    memory: FuncId,
    /// Called only by some lowerings' code (`Gen::cleared`, `Gen::fence`).
    cleared: FuncId,
    fence: FuncId,
}

/// The host's instruction set, with the features this CPU has, and the
/// flags every module is built with.
fn host_isa() -> OwnedTargetIsa {
    let mut flags = settings::builder();
    // Not only for compile time: a lowering's plain loads and stores of
    // host words that other threads may store to at once (PackedRam's)
    // rest on each staying one aligned 64-bit access, in program order,
    // as a `Relaxed` atomic's does. At `none` Cranelift neither splits
    // nor merges such an access, hoists a load out of a loop, nor turns
    // a branch into a select (survey decision 7). Raise it only with a
    // lowering that uses atomics for those.
    flags.set("opt_level", "none").unwrap();
    // The verifier checks Cranelift itself, at a cost of compile time.
    flags.set("enable_verifier", "false").unwrap();
    flags.set("regalloc_algorithm", "single_pass").unwrap();
    flags.set("use_colocated_libcalls", "false").unwrap();
    flags.set("is_pic", "false").unwrap();
    cranelift_native::builder()
        .expect("Cranelift supports this host")
        .finish(settings::Flags::new(flags))
        .expect("the host's flags are valid")
}

/// A module on `isa` whose compiled code calls the helpers for memory
/// `M`. The instruction set is shared, not found again: a page's module
/// is made each time the page's code is compiled after a write to it.
fn new_module<M: JitMemory>(isa: &OwnedTargetIsa) -> (JITModule, Helpers) {
    let mut jb = JITBuilder::with_isa(isa.clone(), default_libcall_names());
    jb.symbol("detrytus_load", helper_load::<M> as *const u8);
    jb.symbol("detrytus_store", helper_store::<M> as *const u8);
    jb.symbol("detrytus_compute", helper_compute::<M> as *const u8);
    jb.symbol("detrytus_tlut", helper_tlut as *const u8);
    jb.symbol("detrytus_system", helper_system::<M> as *const u8);
    jb.symbol("detrytus_memory", helper_memory::<M> as *const u8);
    jb.symbol("detrytus_cleared", helper_cleared::<M> as *const u8);
    jb.symbol("detrytus_fence", helper_fence::<M> as *const u8);
    let mut module = JITModule::new(jb);
    let ptr = module.target_config().pointer_type();
    let sig = |params: &[Type], ret: bool| {
        let mut s = module.make_signature();
        s.params.extend(params.iter().map(|&t| AbiParam::new(t)));
        if ret {
            s.returns.push(AbiParam::new(types::I64));
        }
        s
    };
    let load_sig = sig(&[ptr, types::I64, types::I64], true);
    let store_sig = sig(&[ptr, types::I64, types::I64, types::I64], true);
    let compute_sig = sig(&[ptr, types::I64, types::I64], true);
    let tlut_sig = sig(&[ptr, types::I64, types::I64], true);
    let system_sig = sig(&[ptr, types::I64, types::I64, types::I64], true);
    let cleared_sig = sig(&[ptr], false);
    let fence_sig = sig(&[ptr, types::I64], false);
    let helpers = Helpers {
        load: module.declare_function("detrytus_load", Linkage::Import, &load_sig).unwrap(),
        store: module.declare_function("detrytus_store", Linkage::Import, &store_sig).unwrap(),
        compute: module
            .declare_function("detrytus_compute", Linkage::Import, &compute_sig)
            .unwrap(),
        tlut: module.declare_function("detrytus_tlut", Linkage::Import, &tlut_sig).unwrap(),
        system: module.declare_function("detrytus_system", Linkage::Import, &system_sig).unwrap(),
        memory: module.declare_function("detrytus_memory", Linkage::Import, &compute_sig).unwrap(),
        cleared: module
            .declare_function("detrytus_cleared", Linkage::Import, &cleared_sig)
            .unwrap(),
        fence: module.declare_function("detrytus_fence", Linkage::Import, &fence_sig).unwrap(),
    };
    (module, helpers)
}

// --- helpers compiled code calls -------------------------------------------

/// Note the page an access at addr just reached, if compiled code may
/// reach it directly from now on.
fn remember<M: JitMemory>(ctx: &mut Ctx<M>, hart: &mut Hart, bus: &mut M, addr: i64, store: bool) {
    // What holds in another view is not for the one the tables belong
    // to, which can come back. (A store that broke another hart's
    // reservation changed the view, but returns before it gets here.)
    if hart.jit_view(bus) != ctx.view {
        return;
    }
    if let Some(host) = hart.jit_page(bus, addr, store) {
        let vpage = page_of(addr);
        let table = if store { ctx.store_pages } else { ctx.load_pages };
        // SAFETY: the table has PAGE_SLOTS slots and outlives the call.
        unsafe { *table.add(slot_of(vpage)) = Slot { vpage, host } };
    }
}

/// A load: the value, or REFUSED.
extern "C" fn helper_load<M: JitMemory>(ctx: *mut Ctx<M>, addr: i64, width: i64) -> i64 {
    // SAFETY: compiled code passes the Ctx `run` made, whose pointers
    // are live for the call; nothing else touches the hart or bus then.
    let ctx = unsafe { &mut *ctx };
    let (hart, bus) = unsafe { (&mut *ctx.hart, &mut *ctx.bus) };
    let loaded = match width {
        BINARY => hart.jit_binary_load(bus, addr, false),
        BINARY_SIGNED => hart.jit_binary_load(bus, addr, true),
        w if w > NETWORK => hart.jit_network_load(bus, addr, (w - NETWORK) as usize),
        w => hart.jit_load(bus, addr, w as u32),
    };
    match loaded {
        Some(v) => {
            remember(ctx, hart, bus, addr, false);
            v
        }
        None => REFUSED,
    }
}

/// A store: 0 done, 1 refused, 2 done but the block must end after it:
/// it changed decoded code (so the block, and every other, may be
/// stale), or it broke another hart's reservation, which may end that
/// hart's `wrs`, so the run ends too and the machine finishes the round.
extern "C" fn helper_store<M: JitMemory>(
    ctx: *mut Ctx<M>,
    addr: i64,
    width: i64,
    value: i64,
) -> i64 {
    // SAFETY: as for helper_load.
    let ctx = unsafe { &mut *ctx };
    let (hart, bus) = unsafe { (&mut *ctx.hart, &mut *ctx.bus) };
    let (before, broken) = (bus.code_writes(), hart.reservations_broken());
    let stored = match width {
        BINARY => hart.jit_binary_store(bus, addr, value),
        w if w > NETWORK => hart.jit_network_store(bus, addr, (w - NETWORK) as usize, value),
        w => hart.jit_store(bus, addr, w as u32, value),
    };
    match stored {
        None => 1,
        Some(()) if hart.reservations_broken() != broken => {
            ctx.stop = 1;
            2
        }
        Some(()) if bus.code_writes() != before => 2,
        Some(()) => {
            remember(ctx, hart, bus, addr, true);
            0
        }
    }
}

/// `tlut` with a table spread by `TlutGroups`, which never traps.
extern "C" fn helper_tlut(groups: *const [u8; 729], a: i64, b: i64) -> i64 {
    // SAFETY: compiled code passes `groups()` of one of its block's own
    // tables, which live as long as the block.
    TlutGroups::apply_groups(unsafe { &*groups }, a, b)
}

/// Run instruction `index` of the block, at pc: 0 done, 1 it would trap.
/// Run system instruction `index` of the block, at pc, after `n` of
/// the block's instructions: the pc to go on from, or REFUSED if it
/// would trap. Either way the run ends after it.
extern "C" fn helper_system<M: JitMemory>(ctx: *mut Ctx<M>, index: i64, pc: i64, n: i64) -> i64 {
    // SAFETY: as for helper_load; insns has the block's instructions.
    let ctx = unsafe { &mut *ctx };
    let (hart, bus, insn) =
        unsafe { (&mut *ctx.hart, &mut *ctx.bus, &*ctx.insns.add(index as usize)) };
    let next = wrap(pc + insn.advance);
    match hart.jit_system(bus, &insn.d, pc, next, (ctx.before + n) as u64) {
        Some(to) => {
            ctx.stop = 1;
            to
        }
        None => REFUSED,
    }
}

/// Run memory instruction `index` of the block (`Class::Memory`), at
/// pc, whole: as `helper_store` answers, 0 done, 1 refused (nothing
/// changed), 2 done but the block, or the run, must end after it.
extern "C" fn helper_memory<M: JitMemory>(ctx: *mut Ctx<M>, index: i64, pc: i64) -> i64 {
    // SAFETY: as for helper_load; insns has the block's instructions.
    let ctx = unsafe { &mut *ctx };
    let (hart, bus, insn) =
        unsafe { (&mut *ctx.hart, &mut *ctx.bus, &*ctx.insns.add(index as usize)) };
    let (before, broken) = (bus.code_writes(), hart.reservations_broken());
    if !hart.jit_memory(bus, &insn.d, pc) {
        return 1;
    }
    if hart.reservations_broken() != broken {
        ctx.stop = 1;
        2
    } else if bus.code_writes() != before {
        2
    } else {
        0
    }
}

/// A store compiled code made in place cleared a reservation's epoch
/// (lower/packed.rs): count the break and tell the memory
/// (`Hart::jit_cleared`). Compiled code then ends the block after the
/// store, and the run ends here, as after a store the core made that
/// broke a reservation (`helper_store`).
extern "C" fn helper_cleared<M: JitMemory>(ctx: *mut Ctx<M>) {
    // SAFETY: as for helper_load.
    let ctx = unsafe { &mut *ctx };
    let (hart, bus) = unsafe { (&mut *ctx.hart, &mut *ctx.bus) };
    hart.jit_cleared(bus);
    ctx.stop = 1;
}

/// Run `fence`, instruction `index` of the block, as the interpreter
/// does (`Hart::jit_fence`): compiled code goes on after it.
extern "C" fn helper_fence<M: JitMemory>(ctx: *mut Ctx<M>, index: i64) {
    // SAFETY: as for helper_load; insns has the block's instructions.
    let ctx = unsafe { &mut *ctx };
    let (bus, insn) = unsafe { (&mut *ctx.bus, &*ctx.insns.add(index as usize)) };
    Hart::jit_fence(bus, &insn.d);
}

extern "C" fn helper_compute<M>(ctx: *mut Ctx<M>, index: i64, pc: i64) -> i64 {
    // SAFETY: as for helper_load; insns has the block's instructions.
    let ctx = unsafe { &mut *ctx };
    let (hart, insn) = unsafe { (&mut *ctx.hart, &*ctx.insns.add(index as usize)) };
    if hart.jit_compute(&insn.d, pc) { 0 } else { 1 }
}

impl<M: JitMemory> Default for Jit<M> {
    fn default() -> Self {
        Self::new()
    }
}

impl<M: JitMemory> Jit<M> {
    /// A JIT with a store of its own.
    pub fn new() -> Self {
        Self::with_threshold(HOT)
    }

    /// A JIT with a store of its own that compiles code once it has been
    /// asked for it `hot` times (1: at once), rather than the default,
    /// for tests.
    pub fn with_threshold(hot: u32) -> Self {
        Self::sharing(Arc::new(CodeStore::new(hot)))
    }

    /// A JIT on `store`, which the JITs of the machine's other harts may
    /// share: code one of them compiled, the others find there and run.
    /// Every JIT on a store runs on one RAM, its machine's.
    pub fn sharing(store: Arc<CodeStore<M>>) -> Self {
        let hot = store.sets.hot();
        Jit {
            isa: host_isa(),
            builder: FunctionBuilderContext::new(),
            store,
            look: FastMap::default(),
            local: FastMap::default(),
            cold: FastMap::default(),
            hot,
            ram: None,
            writes: 0,
            code_drops: 0,
            compiled: 0,
            dropped: 0,
            refused: false,
            pages: Views::new(),
            memory: PhantomData,
        }
    }

    /// How many blocks it has compiled: each a function made, so a block
    /// dropped and compiled again counts twice. A key where nothing
    /// compiles counts none, as does a block another JIT on its store
    /// compiled.
    pub fn compiles(&self) -> u64 {
        self.compiled
    }

    /// How many compiled blocks it has since dropped from its lookaside,
    /// its own and those it found in its store.
    pub fn drops(&self) -> u64 {
        self.dropped
    }

    /// Drop the page's keys from the lookaside, and the set they came
    /// from, which is returned.
    fn forget(&mut self, page: i64) -> Option<Arc<Set<M>>> {
        let local = self.local.remove(&page)?;
        for key in &local.keys {
            if let Some(Some(_)) = self.look.remove(key) {
                self.dropped += 1;
            }
            self.cold.remove(key);
        }
        Some(local.set)
    }

    /// Drop the lookaside, every page's keys and cold tallies with it.
    /// The store is not touched: its sets and blocks stay, for this
    /// JIT's next miss and for the other harts'.
    fn forget_all(&mut self) {
        self.dropped += self.look.values().flatten().count() as u64;
        self.look.clear();
        self.local.clear();
        self.cold.clear();
    }

    /// Retire every page's set in the store, and drop the lookaside.
    fn retire_all(&mut self) {
        self.store.sets.retire_all();
        self.forget_all();
    }

    /// Before a block, where the RAM's count of code writes has moved to
    /// `now` or the lookaside has reached `BLOCKS_MAX`: drop the blocks
    /// of every page written since its set was made, and retire the set,
    /// and past `BLOCKS_MAX` retire them all. Out of `run`'s line, as it
    /// is rare.
    #[cold]
    #[inline(never)]
    fn refresh(&mut self, bus: &M, now: u64) {
        if now != self.writes {
            // `now` was read Relaxed. A code write counts on its page,
            // then on the RAM with Release; if `now` is that write's (or
            // a later one's: a release sequence of RMWs), this fence
            // synchronises with it, so every page count read after is at
            // least what it left. An older `now` leaves it for a later
            // look: the best effort platform.md promises, no more. A set
            // may have been made by another hart's JIT; its count is the
            // page's when it was made all the same (`miss`), so a page
            // count unlike it is a write since.
            fence(Acquire);
            let written: Vec<i64> = (self.local.iter())
                .filter(|&(&page, local)| bus.code_writes_on(page) != local.set.writes)
                .map(|(&page, _)| page)
                .collect();
            for page in written {
                let set = self.forget(page).expect("just found");
                self.store.sets.retire(&set);
            }
            self.writes = now;
        }
        if self.look.len() >= BLOCKS_MAX {
            self.retire_all();
        }
    }

    /// The code reachable from pc without leaving its page: through
    /// fall-throughs and branch and jump targets, stopping at what
    /// compiled code leaves to the interpreter. Instructions in address
    /// order, with their pcs.
    fn gather(hart: &mut Hart, bus: &mut M, pc: i64) -> Vec<(i64, Insn)>
    where
        M::Layout: Lower,
    {
        let page = page_of(pc);
        let mut found: FastMap<i64, Insn> = FastMap::default();
        let mut work = vec![pc];
        let mut refused = FastMap::default();
        while let Some(at) = work.pop() {
            if found.len() >= REGION_MAX {
                break;
            }
            if page_of(at) != page || found.contains_key(&at) || refused.contains_key(&at) {
                continue;
            }
            let Some(insn) = hart.jit_fetch(bus, at) else {
                refused.insert(at, ());
                continue;
            };
            if accel::class(&insn.d) == Class::Other
                && !(M::Layout::FENCE && insn.d.op.kind == Kind::Fence)
            {
                refused.insert(at, ());
                continue;
            }
            found.insert(at, insn);
            let d = &insn.d;
            let next = wrap(at + insn.advance);
            let base = at - low(at, 1);
            match d.op.kind {
                Kind::Jal => work.push(wrap(base + 3 * d.imm)),
                Kind::Jalr => {}
                _ if accel::class(d) == Class::System => {}
                Kind::B => work.extend([next, wrap(base + 3 * d.off)]),
                Kind::Br3 => work.extend([next, wrap(base + 3 * d.offn), wrap(base + 3 * d.offp)]),
                _ => work.push(next),
            }
        }
        let mut code: Vec<(i64, Insn)> = found.into_iter().collect();
        code.sort_unstable_by_key(|(at, _)| *at);
        code
    }

    /// Whether `block` is the code `hart` fetches at its pcs now: Some(true)
    /// if every instruction's word and advance are alike, Some(false) at
    /// the first unlike, None at the first pc that does not fetch.
    fn current(hart: &mut Hart, bus: &mut M, block: &Block<M>) -> Option<bool> {
        for (&at, insn) in block.pcs.iter().zip(&block.insns) {
            let now = hart.jit_fetch(bus, at)?;
            if now.d.word != insn.d.word || now.advance != insn.advance {
                return Some(false);
            }
        }
        Some(true)
    }

    /// `key` is not in the lookaside: take this hart's `visits` to it to
    /// its page's set, and keep its block if the set has one or this
    /// visit compiles it, or count it cold if neither. True
    /// if the lookaside has the key now; false to leave this pc to the
    /// interpreter. Out of `run`'s line: it is rare, and inlined there
    /// its setup cost every call `run` declines.
    #[cold]
    #[inline(never)]
    fn miss(&mut self, hart: &mut Hart, bus: &mut M, key: Key, visits: u32) -> bool
    where
        M::Layout: Lower,
    {
        if self.store.sets.blocks() >= BLOCKS_MAX {
            self.retire_all();
        }
        let page = page_of(key.1);
        // A new set notes the page's count of settled code writes, read
        // under the store's lock before any of its code is gathered.
        //
        // Settled, not the page's count of code writes: a write counts
        // on its page before the RAM, and a hart keeps its decoded code
        // by the RAM's count, so a page's count can include a write whose
        // old words a gather still decodes from its hart's cache; noted,
        // that block would outlive the write. A settled write was counted
        // on the RAM before the read, so a hart that reads the same count
        // with Acquire before it gathers finds its words (the claim's
        // check, below). A write not yet settled, here or racing a
        // gather, leaves the noted count short of the page's, and the
        // block is dropped at the next look. That look comes: the write
        // counts on the RAM before it settles.
        let set = match self.local.get(&page) {
            Some(local) => Arc::clone(&local.set),
            None => {
                let mut made = false;
                let set = self.store.sets.set(page, || {
                    made = true;
                    bus.code_writes_settled_on(page)
                });
                // A set another hart made may be older than a write this
                // hart has seen counted, that hart not having looked
                // since (an exec into recycled frames, run by a hart new
                // to them): take none. This page count includes every
                // write whose RAM count this hart has acted on: `writes`
                // is only set by `refresh`, after its Acquire fence, and
                // `run` calls `refresh` before the lookup that leads
                // here, in the same pass, whenever the count it loaded
                // moved. A new RAM whose count equals the old one's skips
                // that fence but misses nothing: a store serves one RAM
                // (`Jit::sharing`), so a JIT that changes RAM has its
                // store to itself, emptied by `retire_all`, and every set
                // in it since is one this JIT made. Unlike, the set is
                // stale, or a write is not yet settled; either way retire
                // it and interpret this time, with no retry, which a
                // write in flight would only repeat. A set made by this
                // call is left to the claim's check and the next look, as
                // before the store was shared: its count was read just
                // now, and any block this hart gathers into it is fetched
                // after that fence. A block another hart compiles into it
                // is checked when found (`Visit::Found`, below).
                if !made && bus.code_writes_on(page) != set.writes {
                    self.store.sets.retire(&set);
                    return false;
                }
                let local = Local { set: Arc::clone(&set), keys: Vec::new() };
                self.local.insert(page, local);
                set
            }
        };
        match set.visit(key, visits) {
            Visit::Found(block) => {
                // Another hart may have compiled it, from its decoded
                // code, when its look had not yet seen a write this
                // hart has (one not yet settled when this hart made the
                // set): take no block from a set older than the page's
                // count as this hart reads it, after its fence. The
                // adopt check, above, covers a set another hart made;
                // this covers a block another hart compiled into any
                // set, this hart's own included.
                if bus.code_writes_on(page) != set.writes {
                    self.forget(page);
                    self.store.sets.retire(&set);
                    return false;
                }
                if let Some(found) = &block {
                    // The block may be from words this hart no longer
                    // fetches: compiled before its own `fence.i`, or by
                    // another hart from code it decoded before a write
                    // this hart has fetched past, where the count missed
                    // the write (the best effort). Checked against what
                    // this hart fetches now, it is exact for isa.md 7.12:
                    // after a `fence.i` the hart's decoded code is empty,
                    // so each fetch decodes from RAM, after the fence's
                    // Acquire, and reads what the interpreter would; a
                    // block whose words all match is the code the hart
                    // would run. Unlike: the page's set is stale for
                    // this hart, so retire it, counting no code write
                    // (the other harts have not fenced), and the page's
                    // next set compiles from current code. The fetches
                    // mark their words as code; on a mismatch the words
                    // before the unlike one are marked though the new
                    // code may not reach them, at worst one more
                    // counted write each, a cost and not a fault. A pc
                    // that does not fetch is left to the interpreter,
                    // which raises what it raises; the set stays.
                    match Self::current(hart, bus, found) {
                        Some(true) => {}
                        Some(false) => {
                            self.forget(page);
                            self.store.sets.retire(&set);
                            return false;
                        }
                        None => return false,
                    }
                    sync_instructions();
                }
                self.keep(page, key, block);
                true
            }
            Visit::Cold(seen) => {
                match self.cold.entry(key) {
                    Entry::Occupied(tally) => tally.into_mut().seen = seen,
                    Entry::Vacant(first) => {
                        first.insert(Tally { held: 0, seen });
                        let local =
                            self.local.get_mut(&page).expect("the page's set was just visited");
                        local.keys.push(key);
                    }
                }
                false
            }
            Visit::Retired => {
                // Another hart retired it: the page was written, a block
                // in it was unlike that hart's code, or the store was
                // full. Its blocks here go too, as a later look would
                // find them against the next set.
                self.forget(page);
                false
            }
            Visit::Claim(claim) => {
                // The set's count may have been read by another hart,
                // whose Acquire ordered its own reads, not this hart's:
                // this hart's decoded code may still hold words a write
                // that count includes replaced, and a block gathered from
                // them would carry a count no look finds stale. Read here,
                // with Acquire, the same count orders this hart's gather
                // after every write it includes. A count that moved since
                // the set was made means a write the set predates: compile
                // nothing into it; retire it, and the page's next set is
                // made after the write.
                if bus.code_writes_settled_on(page) != set.writes {
                    claim.decline();
                    self.forget(page);
                    self.store.sets.retire(&set);
                    return false;
                }
                let code = Self::gather(hart, bus, key.0);
                // Outside the set's lock, so the page's other keys are
                // found, counted and claimed meanwhile; compiles into the
                // page's module take turns on its own lock (`compile`).
                // The page's first module is made outside it too, and
                // only put in under it: a claim on another key that put
                // one in first wins, and this spare is dropped.
                let block = if code.is_empty() {
                    None
                } else {
                    let kit = match claim.kit(|kit| kit.clone()) {
                        Some(kit) => kit,
                        None => {
                            let fresh = self.code();
                            claim.kit(|kit| Arc::clone(kit.get_or_insert(fresh)))
                        }
                    };
                    self.compile(&kit, code, key.0)
                };
                self.compiled += u64::from(block.is_some());
                let Some(block) = claim.publish(block) else {
                    // Retired while it compiled: the block is not run,
                    // and the page is looked up again next time.
                    self.forget(page);
                    return false;
                };
                self.keep(page, key, block);
                true
            }
        }
    }

    /// Keep `key`'s block, from its page's set, in the lookaside.
    fn keep(&mut self, page: i64, key: Key, block: Option<Arc<Block<M>>>) {
        if self.cold.remove(&key).is_none() {
            let local = self.local.get_mut(&page).expect("the page's set was just visited");
            local.keys.push(key);
        }
        let old = self.look.insert(key, block);
        debug_assert!(old.is_none(), "a key is kept once");
    }

    /// A page's module, new, for its set's kit.
    fn code(&self) -> Arc<Code> {
        Code::new(Some(new_module::<M>(&self.isa)), self.store.live())
    }

    /// Compile the code found from pc into one function entered at pc,
    /// in its page's module, `kit`, whose lock it holds meanwhile: one
    /// compile at a time into a module, without the set's lock. Jumps
    /// within it are jumps in host code; leaving it returns.
    fn compile(&mut self, kit: &Arc<Code>, code: Vec<(i64, Insn)>, entry: i64) -> Option<Block<M>>
    where
        M::Layout: Lower,
    {
        if code.is_empty() {
            return None;
        }
        let mut module = kit.module.lock().unwrap_or_else(PoisonError::into_inner);
        let (module, helpers) = module.as_mut().expect("a kit's module, until it is freed");
        let helpers = *helpers;
        let index: FastMap<i64, usize> =
            code.iter().enumerate().map(|(i, (at, _))| (*at, i)).collect();
        // Leaders: where a run of instructions can be entered other than
        // from the one before it. Each checks the budget for its run.
        let mut leader = vec![false; code.len()];
        leader[index[&entry]] = true;
        for (i, (at, insn)) in code.iter().enumerate() {
            let d = &insn.d;
            let base = at - low(*at, 1);
            let targets: &[i64] = match d.op.kind {
                Kind::Jal => &[wrap(base + 3 * d.imm)],
                Kind::B => &[wrap(base + 3 * d.off)],
                Kind::Br3 => &[wrap(base + 3 * d.offn), wrap(base + 3 * d.offp)],
                _ => &[],
            };
            for t in targets {
                if let Some(&j) = index.get(t) {
                    leader[j] = true;
                }
            }
            if matches!(accel::class(d), Class::Control | Class::System) && i + 1 < code.len() {
                leader[i + 1] = true;
            }
            // A run also starts after a gap in the code.
            let next = wrap(at + insn.advance);
            if i + 1 < code.len() && code[i + 1].0 != next {
                leader[i + 1] = true;
            }
        }
        // The length of the run each leader starts.
        let mut run_len = vec![0i64; code.len()];
        for i in (0..code.len()).rev() {
            let (at, insn) = &code[i];
            let falls = !matches!(accel::class(&insn.d), Class::Control | Class::System)
                && i + 1 < code.len()
                && code[i + 1].0 == wrap(at + insn.advance)
                && !leader[i + 1];
            run_len[i] = 1 + if falls { run_len[i + 1] } else { 0 };
        }

        let target = module.target_config();
        let ptr = target.pointer_type();
        let mut ctx = module.make_context();
        ctx.func.signature.params.push(AbiParam::new(ptr));
        ctx.func.signature.returns.push(AbiParam::new(types::I64));
        let insns: Vec<Insn> = code.iter().map(|(_, insn)| *insn).collect();
        let pcs: Vec<i64> = code.iter().map(|(at, _)| *at).collect();
        let mut tables: Vec<TlutGroups> = Vec::new();
        {
            let mut b = FunctionBuilder::new(&mut ctx.func, &mut self.builder);
            let start = b.create_block();
            b.append_block_params_for_function_params(start);
            let blocks: Vec<_> = code.iter().map(|_| b.create_block()).collect();
            b.switch_to_block(start);
            let cx = b.block_params(start)[0];
            let load = module.declare_func_in_func(helpers.load, b.func);
            let store = module.declare_func_in_func(helpers.store, b.func);
            let compute = module.declare_func_in_func(helpers.compute, b.func);
            let tlut = module.declare_func_in_func(helpers.tlut, b.func);
            let system = module.declare_func_in_func(helpers.system, b.func);
            let memory = module.declare_func_in_func(helpers.memory, b.func);
            let trusted = MemFlagsData::trusted();
            let n = b.declare_var(types::I64);
            // Every way out: (count, pc).
            let exit = b.create_block();
            b.append_block_param(exit, types::I64);
            b.append_block_param(exit, types::I64);
            let mut g = Gen {
                b,
                module,
                helpers,
                cleared: None,
                fence: None,
                trusted,
                n,
                ptr,
                regs: cx,
                budget: cx,
                load_pages: cx,
                store_pages: cx,
                exit,
            };
            g.regs = g.b.ins().load(ptr, trusted, cx, CTX_REGS);
            g.budget = g.b.ins().load(types::I64, trusted, cx, CTX_BUDGET);
            g.load_pages = g.b.ins().load(ptr, trusted, cx, CTX_LOAD_PAGES);
            g.store_pages = g.b.ins().load(ptr, trusted, cx, CTX_STORE_PAGES);
            let zero = g.b.ins().iconst(types::I64, 0);
            g.b.def_var(n, zero);
            g.b.ins().jump(blocks[index[&entry]], &[]);
            // Where control goes to pc: a block of this function, or out.
            let go = |g: &mut Gen, pc: i64| match index.get(&pc) {
                Some(&j) => {
                    g.b.ins().jump(blocks[j], &[]);
                }
                None => {
                    let to = g.b.ins().iconst(types::I64, pc);
                    g.finish(to);
                }
            };
            for (i, (pc, insn)) in code.iter().enumerate() {
                let pc = *pc;
                g.b.switch_to_block(blocks[i]);
                if leader[i] {
                    // Run on only if the whole run fits the budget.
                    let count = g.b.use_var(n);
                    let after = g.b.ins().iadd_imm_s(count, run_len[i]);
                    let over = g.b.ins().icmp(IntCC::SignedGreaterThan, after, g.budget);
                    g.exit_if(over, 0, pc);
                }
                let d = &insn.d;
                let next = wrap(pc + insn.advance);
                let base = pc - low(pc, 1);
                let regs = g.regs;
                match d.op.kind {
                    Kind::Add | Kind::Sub => {
                        let (a, c) = (g.reg(regs, d.rs1), g.reg(regs, d.rs2));
                        let v = if d.op.kind == Kind::Add {
                            g.b.ins().iadd(a, c)
                        } else {
                            g.b.ins().isub(a, c)
                        };
                        let v = g.reduce(v);
                        g.set(regs, d.rd, v);
                    }
                    Kind::Addi => {
                        let a = g.reg(regs, d.rs1);
                        let v = g.b.ins().iadd_imm_s(a, d.imm);
                        let v = g.reduce(v);
                        g.set(regs, d.rd, v);
                    }
                    Kind::Lui => {
                        let v = g.b.ins().iconst(types::I64, d.imm * pow3(8));
                        g.set(regs, d.rd, v);
                    }
                    Kind::Auipc => {
                        let v = g.b.ins().iconst(types::I64, wrap(pc + d.imm * pow3(8)));
                        g.set(regs, d.rd, v);
                    }
                    Kind::Cmp | Kind::Cmpi => {
                        let a = g.reg(regs, d.rs1);
                        let c = if d.op.kind == Kind::Cmp {
                            g.reg(regs, d.rs2)
                        } else {
                            g.b.ins().iconst(types::I64, d.imm)
                        };
                        let v = g.sign_of(a, c);
                        g.set(regs, d.rd, v);
                    }
                    Kind::Min | Kind::Max => {
                        let (a, c) = (g.reg(regs, d.rs1), g.reg(regs, d.rs2));
                        let v = if d.op.kind == Kind::Min {
                            g.b.ins().smin(a, c)
                        } else {
                            g.b.ins().smax(a, c)
                        };
                        g.set(regs, d.rd, v);
                    }
                    _ if accel::class(d) == Class::System => {
                        let index = g.b.ins().iconst(types::I64, i as i64);
                        let at = g.b.ins().iconst(types::I64, pc);
                        let count = g.b.use_var(n);
                        let call = g.b.ins().call(system, &[cx, index, at, count]);
                        let to = g.b.inst_results(call)[0];
                        let refused = g.b.ins().icmp_imm_s(IntCC::Equal, to, REFUSED);
                        g.exit_if(refused, 0, pc);
                        g.count();
                        g.finish(to);
                        continue;
                    }
                    Kind::Tlut => {
                        // The spread table stays put, and this pointer
                        // valid, when its owner moves into the Block
                        // (`TlutGroups::groups`).
                        let groups = TlutGroups::new(d.fn_);
                        let at = g.b.ins().iconst(ptr, groups.groups().as_ptr() as i64);
                        tables.push(groups);
                        let (a, c) = (g.reg(regs, d.rs1), g.reg(regs, d.rs2));
                        let call = g.b.ins().call(tlut, &[at, a, c]);
                        let v = g.b.inst_results(call)[0];
                        g.set(regs, d.rd, v);
                    }
                    Kind::Mul => {
                        let (a, c) = (g.reg(regs, d.rs1), g.reg(regs, d.rs2));
                        let v = g.mul_low(a, c);
                        g.set(regs, d.rd, v);
                    }
                    Kind::Div | Kind::Rem => {
                        // C-style, as alu::div_trunc. A zero divisor is
                        // left to the interpreter, which decides it.
                        let (a, c) = (g.reg(regs, d.rs1), g.reg(regs, d.rs2));
                        let zero = g.b.ins().icmp_imm_s(IntCC::Equal, c, 0);
                        g.exit_if(zero, 0, pc);
                        let v = if d.op.kind == Kind::Div {
                            g.b.ins().sdiv(a, c)
                        } else {
                            g.b.ins().srem(a, c)
                        };
                        g.set(regs, d.rd, v);
                    }
                    Kind::Band | Kind::Bor | Kind::Bxor => {
                        // On the two's complement forms, wrapped back
                        // into the word range: never more than one
                        // modulus out, as |a op c| < 2^42.
                        let (a, c) = (g.reg(regs, d.rs1), g.reg(regs, d.rs2));
                        let v = match d.op.kind {
                            Kind::Band => g.b.ins().band(a, c),
                            Kind::Bor => g.b.ins().bor(a, c),
                            _ => g.b.ins().bxor(a, c),
                        };
                        let v = g.reduce(v);
                        g.set(regs, d.rd, v);
                    }
                    Kind::Sel => {
                        let (a, neg, pos) =
                            (g.reg(regs, d.rs1), g.reg(regs, d.rs2), g.reg(regs, d.rs3));
                        let zero = g.b.ins().iconst(types::I64, 0);
                        let is_neg = g.b.ins().icmp_imm_s(IntCC::SignedLessThan, a, 0);
                        let is_pos = g.b.ins().icmp_imm_s(IntCC::SignedGreaterThan, a, 0);
                        let v = g.b.ins().select(is_pos, pos, zero);
                        let v = g.b.ins().select(is_neg, neg, v);
                        g.set(regs, d.rd, v);
                    }
                    _ if matches!(accel::class(d), Class::Load(_) | Class::Store(_)) => {
                        M::Layout::access(&mut g, cx, load, store, d, pc, next);
                    }
                    Kind::Fence => {
                        // Gathered only where the layout keeps it
                        // (`Lower::FENCE`): the memory's barrier, in place.
                        let fence = g.fence();
                        let index = g.b.ins().iconst(types::I64, i as i64);
                        g.b.ins().call(fence, &[cx, index]);
                    }
                    _ if accel::class(d) == Class::Memory => {
                        // Run whole by the core, or left to the
                        // interpreter where it would trap, reach a
                        // device or take more than a step.
                        let index = g.b.ins().iconst(types::I64, i as i64);
                        let at = g.b.ins().iconst(types::I64, pc);
                        let call = g.b.ins().call(memory, &[cx, index, at]);
                        let status = g.b.inst_results(call)[0];
                        let refused = g.b.ins().icmp_imm_s(IntCC::Equal, status, 1);
                        g.exit_if(refused, 0, pc);
                        let ends = g.b.ins().icmp_imm_s(IntCC::Equal, status, 2);
                        g.exit_if(ends, 1, next);
                    }
                    Kind::Jal => {
                        let v = g.b.ins().iconst(types::I64, next);
                        g.set(regs, d.rd, v);
                        g.count();
                        go(&mut g, wrap(base + 3 * d.imm));
                        continue;
                    }
                    Kind::Jalr => {
                        let a = g.reg(regs, d.rs1);
                        let addr = g.b.ins().iadd_imm_s(a, d.imm);
                        let addr = g.reduce(addr);
                        // A target whose low trit is − traps: leave it to
                        // the interpreter. low(x, 1) = −1 when x mod 3 = 2.
                        let r = g.b.ins().srem_imm_s(addr, 3);
                        let r3 = g.b.ins().iadd_imm_s(r, 3);
                        let m = g.b.ins().srem_imm_s(r3, 3);
                        let bad = g.b.ins().icmp_imm_s(IntCC::Equal, m, 2);
                        g.exit_if(bad, 0, pc);
                        let v = g.b.ins().iconst(types::I64, next);
                        g.set(regs, d.rd, v);
                        g.count();
                        g.finish(addr);
                        continue;
                    }
                    Kind::B => {
                        let (a, c) = (g.reg(regs, d.rs1), g.reg(regs, d.rs2));
                        let taken = g.condition(d.cond, a, c);
                        g.count();
                        let (yes, no) = (g.b.create_block(), g.b.create_block());
                        g.b.ins().brif(taken, yes, &[], no, &[]);
                        g.b.switch_to_block(yes);
                        go(&mut g, wrap(base + 3 * d.off));
                        g.b.switch_to_block(no);
                        go(&mut g, next);
                        continue;
                    }
                    Kind::Br3 => {
                        let a = g.reg(regs, d.rs1);
                        g.count();
                        let (neg, rest, pos, zero) = (
                            g.b.create_block(),
                            g.b.create_block(),
                            g.b.create_block(),
                            g.b.create_block(),
                        );
                        let is_neg = g.b.ins().icmp_imm_s(IntCC::SignedLessThan, a, 0);
                        g.b.ins().brif(is_neg, neg, &[], rest, &[]);
                        g.b.switch_to_block(rest);
                        let is_pos = g.b.ins().icmp_imm_s(IntCC::SignedGreaterThan, a, 0);
                        g.b.ins().brif(is_pos, pos, &[], zero, &[]);
                        g.b.switch_to_block(neg);
                        go(&mut g, wrap(base + 3 * d.offn));
                        g.b.switch_to_block(pos);
                        go(&mut g, wrap(base + 3 * d.offp));
                        g.b.switch_to_block(zero);
                        go(&mut g, next);
                        continue;
                    }
                    _ => {
                        // Register-only, run by the core.
                        let index = g.b.ins().iconst(types::I64, i as i64);
                        let at = g.b.ins().iconst(types::I64, pc);
                        let call = g.b.ins().call(compute, &[cx, index, at]);
                        let status = g.b.inst_results(call)[0];
                        let trapped = g.b.ins().icmp_imm_s(IntCC::Equal, status, 1);
                        g.exit_if(trapped, 0, pc);
                    }
                }
                g.count();
                go(&mut g, next);
            }
            g.b.switch_to_block(exit);
            let (count, pc) = (g.b.block_params(exit)[0], g.b.block_params(exit)[1]);
            g.b.ins().store(trusted, pc, cx, CTX_NEXT_PC);
            g.b.ins().return_(&[count]);
            g.b.seal_all_blocks();
            g.b.finalize(target);
        }
        #[cfg(test)]
        clif::capture(&ctx.func);
        let id = module.declare_anonymous_function(&ctx.func.signature).ok()?;
        module.define_function(id, &mut ctx).ok()?;
        module.clear_context(&mut ctx);
        module.finalize_definitions().ok()?;
        let code = module.get_finalized_function(id);
        // SAFETY: the function was built with exactly BlockFn's signature.
        let f = unsafe { std::mem::transmute::<*const u8, BlockFn<M>>(code) };
        Some(Block {
            f,
            insns: insns.into_boxed_slice(),
            pcs: pcs.into_boxed_slice(),
            _tables: tables,
            _code: Arc::clone(kit),
        })
    }
}

/// Building one function's code.
struct Gen<'a> {
    b: FunctionBuilder<'a>,
    /// For the helpers only some lowerings call, which are declared in
    /// a function the first time it calls one (`cleared`), so that a
    /// function calling none, every one on TryteRam, is built as before
    /// (tests/clif/tryte.clif).
    module: &'a mut JITModule,
    helpers: Helpers,
    cleared: Option<FuncRef>,
    fence: Option<FuncRef>,
    /// Flags for the context and register accesses: aligned, never trap.
    trusted: MemFlagsData,
    /// Instructions run so far.
    n: Variable,
    ptr: Type,
    regs: Value,
    budget: Value,
    load_pages: Value,
    store_pages: Value,
    /// The shared way out, taking (count, pc).
    exit: cranelift_codegen::ir::Block,
}

impl Gen<'_> {
    /// `helper_cleared`, declared in this function at its first use.
    fn cleared(&mut self) -> FuncRef {
        if let Some(f) = self.cleared {
            return f;
        }
        let f = self.module.declare_func_in_func(self.helpers.cleared, self.b.func);
        self.cleared = Some(f);
        f
    }

    /// `helper_fence`, declared in this function at its first use.
    fn fence(&mut self) -> FuncRef {
        if let Some(f) = self.fence {
            return f;
        }
        let f = self.module.declare_func_in_func(self.helpers.fence, self.b.func);
        self.fence = Some(f);
        f
    }

    /// Return the count plus `extra`, going on at pc.
    fn leave(&mut self, extra: i64, pc: i64) {
        let n = self.b.use_var(self.n);
        let n = if extra == 0 { n } else { self.b.ins().iadd_imm_s(n, extra) };
        let to = self.b.ins().iconst(types::I64, pc);
        self.b.ins().jump(self.exit, &[BlockArg::Value(n), BlockArg::Value(to)]);
    }

    fn reg(&mut self, regs: Value, r: i64) -> Value {
        if r == 0 {
            return self.b.ins().iconst(types::I64, 0);
        }
        self.b.ins().load(types::I64, self.trusted, regs, (r + 13) as i32 * 8)
    }

    fn set(&mut self, regs: Value, r: i64, v: Value) {
        if r != 0 {
            self.b.ins().store(self.trusted, v, regs, (r + 13) as i32 * 8);
        }
    }

    /// A sum or difference of two words, or a word and a small
    /// immediate, wrapped back into the word range.
    fn reduce(&mut self, v: Value) -> Value {
        let high = self.b.ins().icmp_imm_s(IntCC::SignedGreaterThan, v, WORD_MAX);
        let down = self.b.ins().iadd_imm_s(v, -WORD_MOD);
        let v = self.b.ins().select(high, down, v);
        let lowv = self.b.ins().icmp_imm_s(IntCC::SignedLessThan, v, -WORD_MAX);
        let up = self.b.ins().iadd_imm_s(v, WORD_MOD);
        self.b.ins().select(lowv, up, v)
    }

    /// −1, 0 or +1 as a < c, a = c, a > c.
    fn sign_of(&mut self, a: Value, c: Value) -> Value {
        let gt = self.b.ins().icmp(IntCC::SignedGreaterThan, a, c);
        let lt = self.b.ins().icmp(IntCC::SignedLessThan, a, c);
        let gt = self.b.ins().uextend(types::I64, gt);
        let lt = self.b.ins().uextend(types::I64, lt);
        self.b.ins().isub(gt, lt)
    }

    /// Whether a branch on cond is taken for operands a and c.
    fn condition(&mut self, cond: i64, a: Value, c: Value) -> Value {
        let mut taken = self.b.ins().iconst(types::I8, 0);
        for (sign, cc) in
            [(-1, IntCC::SignedLessThan), (0, IntCC::Equal), (1, IntCC::SignedGreaterThan)]
        {
            if isa::cond_taken(cond, sign) == Some(true) {
                let t = self.b.ins().icmp(cc, a, c);
                taken = self.b.ins().bor(taken, t);
            }
        }
        taken
    }

    /// The low word of the product a * c (`alu::mul_parts`): the
    /// product modulo 3^27, without 128-bit arithmetic. The quotient
    /// estimated in floating point is within 1 of the right one, and
    /// the remainder taken with it, computed modulo 2^64, is exact as
    /// it is far smaller than 2^63; `reduce` corrects the last step.
    fn mul_low(&mut self, a: Value, c: Value) -> Value {
        let af = self.b.ins().fcvt_from_sint(types::F64, a);
        let cf = self.b.ins().fcvt_from_sint(types::F64, c);
        let p = self.b.ins().fmul(af, cf);
        let inv = self.b.ins().f64const(1.0 / WORD_MOD as f64);
        let q = self.b.ins().fmul(p, inv);
        let q = self.b.ins().nearest(q);
        let q = self.b.ins().fcvt_to_sint_sat(types::I64, q);
        let p = self.b.ins().imul(a, c);
        let whole = self.b.ins().imul_imm_s(q, WORD_MOD);
        let r = self.b.ins().isub(p, whole);
        self.reduce(r)
    }

    /// v split as q * PAGE + r with r in a tryte's balanced range:
    /// (q, r), as `split_high` and `low` would give.
    fn split(&mut self, v: Value) -> (Value, Value) {
        let t = self.b.ins().iadd_imm_s(v, SPLIT_BIAS);
        let magic = self.b.ins().iconst(types::I64, SPLIT_MAGIC as i64);
        let q = self.b.ins().umulhi(t, magic);
        let q = self.b.ins().ushr_imm_s(q, SPLIT_SHIFT);
        let whole = self.b.ins().imul_imm_s(q, PAGE);
        let r = self.b.ins().isub(t, whole);
        let r = self.b.ins().iadd_imm_s(r, -(PAGE / 2));
        let q = self.b.ins().iadd_imm_s(q, -SPLIT_STEPS);
        (q, r)
    }

    /// One more instruction has run.
    fn count(&mut self) {
        let n = self.b.use_var(self.n);
        let n = self.b.ins().iadd_imm_s(n, 1);
        self.b.def_var(self.n, n);
    }

    /// Return the count, going on at pc.
    fn finish(&mut self, pc: Value) {
        let n = self.b.use_var(self.n);
        self.b.ins().jump(self.exit, &[BlockArg::Value(n), BlockArg::Value(pc)]);
    }

    /// If cond holds, return the count plus `extra`, going on at pc.
    fn exit_if(&mut self, cond: Value, extra: i64, pc: i64) {
        let on = self.b.create_block();
        let n = self.b.use_var(self.n);
        let n = if extra == 0 { n } else { self.b.ins().iadd_imm_s(n, extra) };
        let to = self.b.ins().iconst(types::I64, pc);
        let args = [BlockArg::Value(n), BlockArg::Value(to)];
        self.b.ins().brif(cond, self.exit, &args, on, &[]);
        self.b.switch_to_block(on);
    }
}

impl<M: JitMemory> Accelerator<M> for Jit<M>
where
    M::Layout: Lower,
{
    fn run(&mut self, hart: &mut Hart, bus: &mut M, budget: u64) -> u64 {
        // Code compiled from another RAM is not this one's, though it
        // may be at the same addresses: drop it. (Pages found in another
        // RAM are kept apart by the view, which names the RAM.)
        let ram = bus.ram_id();
        if self.ram != Some(ram) {
            if self.ram.is_some() {
                // `refresh` takes up the count, with its fence.
                self.retire_all();
            }
            self.ram = Some(ram);
        }
        // Looked at only where code may be stale (`STALE_CODE`), and
        // once a call, not before each block: only `fence.i` moves it,
        // which is never compiled (`gather`), so only the interpreter,
        // between calls. Before each block, on every memory, it cost
        // the tryte benchmark 0.12% more instructions once parallel
        // mode's Port was in the binary (CONTEXT.md, #114 stage 5, PR 4).
        // A memory whose `fence_i` can answer true must say so
        // (`JitMemory::STALE_CODE`), or this never looks.
        debug_assert!(
            M::STALE_CODE || hart.code_drops() == self.code_drops,
            "the hart dropped its decoded code on a memory without STALE_CODE"
        );
        if M::STALE_CODE && hart.code_drops() != self.code_drops {
            // The hart's `fence.i` dropped its decoded code: drop its
            // lookaside, and every page is new to it. Its next miss on
            // a page takes the page's set by the adopt check, and checks
            // any block found there against the code it fetches now
            // (`miss`, `Visit::Found`). The store keeps every set, for
            // the other harts, which have not fenced.
            self.forget_all();
            self.code_drops = hart.code_drops();
        }
        let mut total = 0;
        self.refused = false;
        loop {
            // One load and one compare a block, as before pages kept their
            // code apart: the walk is out of line, and only when it moved.
            let now = bus.code_writes();
            if now != self.writes || self.look.len() >= BLOCKS_MAX {
                self.refresh(bus, now);
            }
            let pc = hart.pc;
            let Some(physical) = hart.code_address(bus, pc) else { break };
            // Looking the code up may decode it, which marks it, but
            // never counts a code write.
            let key = (pc, physical);
            // A hit is one lookup in this hart's own map: no lock, no
            // atomic read-modify-write, no `Arc` cloned, no visit counted.
            // The store is only for a miss.
            let Some(found) = self.look.get(&key) else {
                // A key this hart found cold is counted here, one more
                // lookup, as when each JIT counted its own visits; the
                // set sees them in batches, and at once when they would
                // make the key hot by this hart's count of the set's.
                // So one hart alone makes a key hot on the same visit as
                // if it took the set every one.
                let visits = match self.cold.get_mut(&key) {
                    Some(tally) => {
                        tally.held += 1;
                        if tally.held < VISIT_BATCH
                            && tally.seen.saturating_add(tally.held) < self.hot
                        {
                            break;
                        }
                        mem::take(&mut tally.held)
                    }
                    None => 1,
                };
                if self.miss(hart, bus, key, visits) {
                    continue;
                }
                break;
            };
            let Some(block) = found else {
                self.refused = true;
                break;
            };
            let view = hart.jit_view(bus);
            let pages = self.pages.get(view);
            let mut ctx = Ctx::new(
                hart,
                bus,
                &block.insns,
                pages,
                view,
                pc,
                (budget - total) as i64,
                total as i64,
            );
            // SAFETY: the function was compiled for a Ctx like this one,
            // and hart and bus are not otherwise used during the call.
            let ran = unsafe { (block.f)(&mut ctx) } as u64;
            hart.pc = ctx.next_pc;
            total += ran;
            // Stopped at an instruction it leaves to the interpreter, at
            // the budget, or after a system instruction.
            if ran == 0 || total >= budget || ctx.stop != 0 {
                // No block is longer than REGION_MAX, so with more than
                // that to go it was not the budget that stopped it.
                self.refused = ran == 0 && budget - total >= REGION_MAX as u64;
                break;
            }
        }
        total
    }

    fn refused(&self) -> bool {
        self.refused
    }
}

#[cfg(test)]
mod clif;

#[cfg(test)]
mod tests {
    #[test]
    fn ctx_offsets_match_the_layout() {
        // The memory's type changes only what `bus` points to.
        type Ctx = super::Ctx<super::Bus>;
        assert_eq!(std::mem::offset_of!(Ctx, regs), super::CTX_REGS as usize);
        assert_eq!(std::mem::offset_of!(Ctx, next_pc), super::CTX_NEXT_PC as usize);
        assert_eq!(std::mem::offset_of!(Ctx, budget), super::CTX_BUDGET as usize);
        assert_eq!(std::mem::offset_of!(Ctx, load_pages), super::CTX_LOAD_PAGES as usize);
        assert_eq!(std::mem::offset_of!(Ctx, store_pages), super::CTX_STORE_PAGES as usize);
        assert_eq!(std::mem::size_of::<super::Slot>(), super::SLOT_BYTES as usize);
        assert_eq!(std::mem::offset_of!(super::Slot, host), super::SLOT_HOST as usize);
    }

    /// The split compiled code makes, done the same way on the host.
    fn split(v: i64) -> (i64, i64) {
        use super::*;
        let t = (v + SPLIT_BIAS) as u64;
        let q = (((t as u128 * SPLIT_MAGIC as u128) >> 64) as u64 >> SPLIT_SHIFT) as i64;
        (q - SPLIT_STEPS, t as i64 - q * PAGE - PAGE / 2)
    }

    #[test]
    fn splitting_matches_low_and_split_high() {
        use detrytus_core::trits::{WORD_MAX, low, split_high};
        let page = super::PAGE;
        let mut values = vec![0, 1, -1, WORD_MAX, -WORD_MAX, WORD_MAX - 1, -WORD_MAX + 1];
        for k in [-3i64, -2, -1, 0, 1, 2, 3, 12345, -98765] {
            for d in -2..=2 {
                values.push(k * page + page / 2 + d);
                values.push(k * page - page / 2 + d);
            }
        }
        let mut x: i64 = 1958;
        for _ in 0..100_000 {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            values.push((x >> 20) % WORD_MAX);
        }
        for v in values {
            assert_eq!(split(v), (split_high(v, 9), low(v, 9)), "{v}");
        }
    }

    /// The product compiled code makes, done the same way on the host.
    fn mul_low(a: i64, c: i64) -> i64 {
        use detrytus_core::trits::{WORD_MAX, WORD_MOD};
        let q = (a as f64 * c as f64 * (1.0 / WORD_MOD as f64)).round_ties_even() as i64;
        let mut r = a.wrapping_mul(c).wrapping_sub(q.wrapping_mul(WORD_MOD));
        if r > WORD_MAX {
            r -= WORD_MOD;
        }
        if r < -WORD_MAX {
            r += WORD_MOD;
        }
        r
    }

    #[test]
    fn multiplying_matches_mul_parts() {
        use detrytus_core::alu::mul_parts;
        use detrytus_core::trits::WORD_MAX;
        let edges = [0, 1, -1, 2, WORD_MAX, -WORD_MAX, WORD_MAX - 1, WORD_MAX / 2, 3i64.pow(14)];
        let mut pairs: Vec<(i64, i64)> = Vec::new();
        for &a in &edges {
            for &c in &edges {
                pairs.push((a, c));
                pairs.push((-a, c));
            }
        }
        let mut x: i64 = 1958;
        let mut next = || {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (x >> 20) % WORD_MAX
        };
        for _ in 0..200_000 {
            pairs.push((next(), next()));
        }
        for (a, c) in pairs {
            assert_eq!(mul_low(a, c), mul_parts(a, c).1, "{a} * {c}");
        }
    }

    #[test]
    fn the_alignment_test_finds_multiples_of_three() {
        use super::*;
        for offset in -PAGE / 2..=PAGE / 2 {
            let x = ((offset + PAGE / 2 + 2) as u64).wrapping_mul(INV3);
            assert_eq!(x <= u64::MAX / 3, offset % 3 == 0, "{offset}");
        }
    }
}

/// The pointers compiled code keeps, through the real helpers and
/// `Ctx::new`, with a stand-in for compiled code that Miri can run
/// (`cargo miri test -p detrytus-jit --lib pointers_under_miri`; #173).
#[cfg(test)]
mod pointers_under_miri {
    use super::*;
    use detrytus_core::memory::Memory;

    const AT: i64 = 3 * PAGE;

    /// What compiled code does with its page slot, its registers and
    /// the helpers, in Rust.
    unsafe extern "C" fn fake_block(ctx: *mut Ctx<Bus>) -> i64 {
        // SAFETY: ctx is the one the test made, as `run` makes it.
        unsafe {
            assert_eq!(helper_store(ctx, AT, 1, 5), 0);
            let slot = *(*ctx).store_pages.add(slot_of(page_of(AT)));
            assert_eq!(slot.vpage, page_of(AT));
            let p = slot.host.cast::<i16>();
            *p.add(1) = 6;
            assert_eq!(helper_load(ctx, AT + 1, 1), 6);
            assert_eq!(helper_store(ctx, AT + 2, 1, 7), 0);
            assert_eq!(*p.add(2), 7);
            let regs = (*ctx).regs;
            *regs.add(15) = 40;
            *regs.add(10) = 2;
            assert_eq!(helper_compute(ctx, 0, 0), 0);
            assert_eq!(*regs.add(14), 42);
            *p.add(3) = *regs.add(14) as i16;
        }
        1
    }

    #[test]
    fn helpers_leave_compiled_codes_pointers_good() {
        // add r1, r2, r-3: registers 14, 15 and 10 of the 27.
        let add = isa::by_name("add").unwrap();
        let d = isa::encode(add, &[("rd", 1), ("rs1", 2), ("rs2", -3)]).unwrap();
        let insns: Box<[Insn]> = vec![Insn { d: isa::decode(d).unwrap(), advance: 3 }].into();
        let (mut bus, mut hart, mut views) = (Bus::new(4), Hart::new(0), Views::new());
        let (hart, bus) = (&mut hart, &mut bus);
        let view = hart.jit_view(bus);
        let pages = views.get(view);
        let mut ctx = Ctx::new(hart, bus, &insns, pages, view, 0, 10, 0);
        // SAFETY: fake_block takes the Ctx `run` would pass.
        assert_eq!(unsafe { fake_block(&mut ctx) }, 1);
        assert_eq!(hart.regs()[14], 42);
        let c = &mut detrytus_core::memory::Context::new(0);
        assert_eq!(bus.read(c, AT + 3, 1, detrytus_core::bus::Access::Load).unwrap(), 42);
    }

    /// What compiled code does for a tryte load at AT: through its page
    /// slot if the slot names AT's page, else through the helper.
    unsafe extern "C" fn load_at(ctx: *mut Ctx<Bus>) -> i64 {
        // SAFETY: ctx is the one the test made, as `run` makes it.
        unsafe {
            let slot = *(*ctx).load_pages.add(slot_of(page_of(AT)));
            if slot.vpage == page_of(AT) {
                *slot.host.cast::<i16>() as i64
            } else {
                helper_load(ctx, AT, 1)
            }
        }
    }

    /// One JIT's page slots, filled on one bus, then used with another
    /// after the first is gone, as `run` would use them with a hart
    /// whose view of memory is alike in every other way: the slots must
    /// not lead into the first bus's freed pages (#114, stage 5, PR 2).
    #[test]
    fn page_slots_from_a_dropped_bus_are_not_used() {
        let insns: Box<[Insn]> = Box::new([]);
        let mut views = Views::new();
        let mut call = |bus: &mut Bus| {
            let mut hart = Hart::new(0);
            let hart = &mut hart;
            let view = hart.jit_view(bus);
            let pages = views.get(view);
            let mut ctx = Ctx::new(hart, bus, &insns, pages, view, 0, 10, 0);
            // SAFETY: load_at takes the Ctx `run` would pass.
            unsafe { load_at(&mut ctx) }
        };
        let mut first = Bus::new(4);
        first.poke(AT, 5);
        assert_eq!(call(&mut first), 5);
        drop(first);
        let mut second = Bus::new(4);
        second.poke(AT, 9);
        assert_eq!(call(&mut second), 9);
    }

    type PackedBus = Bus<detrytus_core::packed::PackedRam>;

    /// What compiled code on packed RAM does with its page slot: stores
    /// through the helper, which fills the slot, then plain loads and
    /// stores of host words through it, and a load through the helper.
    unsafe extern "C" fn packed_block(ctx: *mut Ctx<PackedBus>) -> i64 {
        // SAFETY: ctx is the one the test made, as `run` makes it.
        unsafe {
            assert_eq!(helper_store(ctx, AT, 3, 5), 0);
            let slot = *(*ctx).store_pages.add(slot_of(page_of(AT)));
            assert_eq!(slot.vpage, page_of(AT));
            // Word AT is the page's middle one: 3,280.
            let w = slot.host.cast::<u64>().add(3280);
            assert_eq!(w.read(), 5);
            w.add(1).write(6 << 15);
            assert_eq!(helper_load(ctx, AT + 3, 3), 6 * 19_683);
            assert_eq!(helper_store(ctx, AT + 6, 1, 7), 0);
            assert_eq!(w.add(2).read(), 7 << 15, "the middle lane");
        }
        1
    }

    #[test]
    fn helpers_leave_a_packed_page_slot_good() {
        let insns: Box<[Insn]> = Box::new([]);
        let ram = detrytus_core::packed::PackedRam::new(4);
        let (mut bus, mut hart, mut views) =
            (Bus::with_ram(4, &[0], ram), Hart::new(0), Views::new());
        let (hart, bus) = (&mut hart, &mut bus);
        let view = hart.jit_view(bus);
        let pages = views.get(view);
        let mut ctx = Ctx::new(hart, bus, &insns, pages, view, 0, 10, 0);
        // SAFETY: packed_block takes the Ctx `run` would pass.
        assert_eq!(unsafe { packed_block(&mut ctx) }, 1);
        let c = &mut detrytus_core::memory::Context::new(0);
        assert_eq!(bus.read(c, AT + 3, 3, detrytus_core::bus::Access::Load).unwrap(), 6 * 19_683);
    }

    /// A `tlut`'s table pointer, taken as `compile` takes it and then
    /// moved into the block, read through `helper_tlut`.
    #[test]
    fn a_tlut_tables_pointer_survives_the_block_it_moves_into() {
        let groups = TlutGroups::new(1234);
        let at: *const [u8; 729] = groups.groups();
        let want = groups.apply(5, -7);
        let code = Code::new(None, &Arc::default());
        let block = Block {
            f: fake_block,
            insns: Box::new([]),
            pcs: Box::new([]),
            _tables: vec![groups],
            _code: code,
        };
        let blocks = vec![block];
        assert_eq!(helper_tlut(at, 5, -7), want);
        drop(blocks);
    }
}

#[cfg(test)]
mod marks_newer_than_the_call {
    use super::*;
    use detrytus_core::memory::{Context, Memory};
    use detrytus_core::packed::PackedRam;

    /// The centre of RAM page 2.
    const D: i64 = 2 * PAGE;

    /// Under threads the RAM's count can move during a call and a word
    /// be decoded again at the new count; a compiled store to it must
    /// still count a code write. State set up as it would be mid-call.
    #[test]
    fn a_store_over_code_decoded_after_the_call_began_counts_a_code_write() {
        let source = format!(
            "
        li    t0, {D}
        li    t1, 7
        sw    t1, 6(t0)
        sw    t1, 3(t0)
        wfi
"
        );
        let image = detrytus_asm::assembler::assemble(&source, None).expect("assembles");
        let mut bus = Bus::with_ram(9, &[0], PackedRam::new(9));
        for (&addr, &tryte) in &image.trytes {
            bus.poke(addr, tryte);
        }
        bus.mark_code(D + 3);
        let began = bus.code_writes();
        bus.write(&mut Context::new(1), D + 3, 3, 5).expect("RAM");
        bus.mark_code(D + 3);
        assert_eq!(bus.code_writes(), began + 1);
        let (mut hart, mut views) = (Hart::new(0), Views::new());
        let mut jit = Jit::<Bus<PackedRam>>::new();
        let code = Jit::gather(&mut hart, &mut bus, 0);
        let block = jit.compile(&jit.code(), code, 0).expect("compiles");
        let (hart, bus) = (&mut hart, &mut bus);
        let view = hart.jit_view(bus);
        let pages = views.get(view);
        let mut ctx = Ctx::new(hart, bus, &block.insns, pages, view, 0, 100, 0);
        // SAFETY: the block was compiled for this Ctx's memory.
        let ran = unsafe { (block.f)(&mut ctx) };
        assert_eq!(ran, 4, "both stores ran compiled, the block ending at wfi");
        let c = &mut Context::new(0);
        assert_eq!(bus.read(c, D + 3, 3, detrytus_core::bus::Access::Load).unwrap(), 7);
        assert_eq!(bus.code_writes(), began + 2, "the second store counted a code write");
    }
}
