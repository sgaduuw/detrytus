//! One hart: registers, the fetch loop and what each instruction does.
//! Traps, CSRs and interrupts are in `privileged.rs`.
//!
//! Every integer, logic, memory, atomic, control and system instruction
//! (docs/isa.md 7), ported from the original Python core, and compressed
//! bundles (6.1), whose slots run as the full instructions they expand
//! to. Floating point (7.11) is `float.rs`; this file reads the
//! rounding mode and records the flags in `fcsr`. The block operations
//! (7.14) are `hart/block_ops.rs`.
//!
//! The machine steps harts one instruction at a time with no store
//! buffering, so memory is sequentially consistent and fences are
//! no-ops. The machine also keeps the clock and decides when a hart
//! waiting in `wfi` runs again; an `lr` reservation is lost to a trap,
//! a later `sc`, or another hart's store (kept by the bus). Each hart
//! passes its own [`Context`] with every access.

use crate::fastmap::FastMap as HashMap;
use std::sync::atomic::{Ordering::Acquire, fence};

mod block_ops;

use crate::accel::JitMemory;
use crate::alu;
use crate::bus::{Access, BusError, PAGE, page_of};
use crate::compressed;
use crate::entropy::Entropy;
use crate::float::{self, Rounding};
use crate::isa::{self, Decoded, Kind};
use crate::memory::{Context, Memory};
use crate::mmu::{self, Mmu, Ptbr};
use crate::trits::{TRYTE_TRITS, WORD_TRITS, field, low, pow3, set_trit, wrap};

/// Why the hart stopped running.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stop {
    /// The program powered off with this exit code.
    Halt(i64),
    /// A trap reached a ring with no handler (`tvec` = 0).
    Unhandled { cause: i64, tval: i64, pc: i64, ring: i64 },
    /// Something this core does not implement yet.
    Unsupported(String),
}

/// What interrupts an instruction.
pub(crate) enum Exception {
    Trap { cause: i64, tval: i64 },
    Stop(Stop),
}

pub(crate) type Exec = Result<(), Exception>;

pub(crate) fn trap(cause: i64, tval: i64) -> Exception {
    Exception::Trap { cause, tval }
}

/// Something neither core implements yet; the message is the Python
/// core's, word for word.
fn unsupported(message: &str) -> Exception {
    Exception::Stop(Stop::Unsupported(message.to_string()))
}

/// What a data access did, for a debugger's watchpoints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccessKind {
    Read,
    Write,
    /// An atomic read-modify-write.
    Update,
}

/// Something that happened during a step, recorded when
/// [`Hart::events`] is on: what a debugger needs to stop at
/// watchpoints and caught traps, and to trace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// An instruction was fetched and decoded at pc, about to run. For
    /// a slot of a bundle, word is the full instruction it expands to.
    Execute { pc: i64, word: i64 },
    /// A completed data access, at a virtual address.
    Access { addr: i64, width: u32, kind: AccessKind },
    /// A trap was entered (or found no handler).
    Trap { cause: i64, tval: i64, tpc: i64 },
}

/// An instruction fetched and decoded at a physical address: what
/// `execute` needs to run it again without fetching.
#[derive(Clone, Copy)]
struct Fetched {
    /// As `run` takes it: for a slot, `word` is the bundle's.
    d: Decoded,
    /// The full instruction, as [`Event::Execute`] reports it.
    full: i64,
    /// How far pc moves on: 3, or 1 + slot within a bundle.
    advance: i64,
}

/// The virtual page fetches last came from, and how it translated.
/// Valid while the ring, ptbr and the MMU's generation are as they were,
/// which is exactly as long as the MMU itself would give the same page.
#[derive(Clone, Copy)]
struct Window {
    vpn: i64,
    ring: i64,
    ptbr: Ptbr,
    generation: u64,
    /// The physical page, and its index in `CodeCache::pages`.
    page: i64,
    slots: usize,
}

/// Decoded code: per physical page, for each tryte a fetch may start
/// at, its index in `fetched` plus one (0 for none yet). The bus counts stores
/// to any word cached here, and by default the whole cache is dropped
/// when that count moves, so it never runs code that has since changed;
/// under strict (`Memory::strict_fence_i`) it is kept until the hart's
/// `fence.i` or the cap.
#[derive(Default)]
struct CodeCache {
    window: Option<Window>,
    pages: HashMap<i64, usize>,
    slots: Vec<Box<[u32]>>,
    fetched: Vec<Fetched>,
    /// The bus's `code_writes` when this cache was last known good.
    writes: u64,
}

/// Drop the cache past this many instructions, to bound its memory.
const CODE_CACHE_MAX: usize = 1 << 20;

impl CodeCache {
    fn clear(&mut self) {
        self.window = None;
        self.pages.clear();
        self.slots.clear();
        self.fetched.clear();
    }

    /// The index of a physical page's slots, made if new.
    fn slots_for(&mut self, page: i64) -> usize {
        let slots = &mut self.slots;
        *self.pages.entry(page).or_insert_with(|| {
            slots.push(vec![0; PAGE as usize].into_boxed_slice());
            slots.len() - 1
        })
    }
}

// Parallel mode runs each hart on a host thread of its own (#114).
const _: () = {
    const fn can_move<T: Send>() {}
    can_move::<Hart>()
};

pub struct Hart {
    regs: [i64; 27],
    pub pc: i64,
    pub(crate) next_pc: i64,
    pub ring: i64,
    pub instret: i64,
    /// The shared clock, as the machine last set it.
    pub time: i64,
    /// Who this hart's accesses are for, and what they did that the
    /// machine must see; it also holds the hart's number.
    pub(crate) context: Context,
    /// Set by `wfi` and `wrs`: the machine runs the hart again once an
    /// interrupt is pending.
    pub(crate) waiting: bool,
    /// Set by `wrs`, with `waiting`: the hart also runs again once its
    /// reservation is gone, or `time` reaches the deadline.
    pub(crate) watching: bool,
    pub(crate) deadline: Option<i64>,
    /// Interrupt lines from the hart controller, set by the machine:
    /// software (the mailbox) and external (hot-plug events).
    pub(crate) doorbell: bool,
    pub(crate) external: bool,
    /// The trap banks of rings 0 and +1, indexed by ring.
    pub(crate) banks: [[i64; isa::BANK.len()]; 2],
    /// CSRs that are plain storage.
    pub(crate) csrs: HashMap<i64, i64>,
    pub(crate) ptbr: Ptbr,
    pub(crate) mmu: Mmu,
    pub(crate) reservation: Option<i64>,
    /// The bank to trap into after one more instruction (single step).
    pub(crate) step_ring: Option<i64>,
    /// Set by a block operation (isa.md 7.14) that stopped part-way to
    /// let an interrupt in: pc stays on it and it does not retire.
    unfinished: bool,
    pub(crate) entropy: Entropy,
    cache: HashMap<i64, Result<Decoded, isa::Illegal>>,
    /// Slots by bundle and slot (word × 2 + slot), expanded and
    /// decoded; None for an illegal slot.
    slot_cache: HashMap<i64, Option<Decoded>>,
    /// Decoded code by physical address, for fetches that skip the
    /// translation, the bus and the decode caches.
    code: CodeCache,
    /// How many times `fence.i` made the hart drop its decoded code
    /// ([`code_drops`](Self::code_drops)).
    code_drops: u64,
    /// When Some, every [`Event`] is appended here; a debugger drains it
    /// after each step. None (the default) costs nothing.
    pub events: Option<Vec<Event>>,
}

impl Hart {
    /// Hart 0 at reset: ring +1, pc 0. `seed` seeds the entropy CSR.
    pub fn new(seed: u32) -> Self {
        Self::start(seed, 0, 0, 0)
    }

    /// Hart `hartid` in its reset state, starting at `pc` with `arg` in
    /// a0 (docs/isa.md 5.4, 5.6).
    pub fn start(seed: u32, hartid: i64, pc: i64, arg: i64) -> Self {
        let mut regs = [0; 27];
        regs[(isa::reg_number("a0").unwrap() + 13) as usize] = arg;
        Hart {
            regs,
            pc,
            next_pc: pc,
            ring: 1,
            instret: 0,
            time: 0,
            context: Context::new(hartid),
            waiting: false,
            watching: false,
            deadline: None,
            doorbell: false,
            external: false,
            banks: [[0; isa::BANK.len()]; 2],
            csrs: isa::stored_csrs().map(|n| (n, 0)).collect(),
            ptbr: Ptbr::decode(0),
            mmu: Mmu::default(),
            reservation: None,
            step_ring: None,
            unfinished: false,
            entropy: Entropy::new(seed),
            cache: HashMap::default(),
            slot_cache: HashMap::default(),
            code: CodeCache::default(),
            code_drops: 0,
            events: None,
        }
    }

    /// How many of this hart's stores have broken another hart's
    /// reservation: one may end a `wrs`, so compiled code ends its run
    /// after one. (For the JIT, outside this crate; the machine reads
    /// the context.)
    pub fn reservations_broken(&self) -> u64 {
        self.context.broken
    }

    // --- registers ---------------------------------------------------------

    pub fn x(&self, r: i64) -> i64 {
        self.regs[(r + 13) as usize]
    }

    fn set_x(&mut self, r: i64, value: i64) {
        if r != 0 {
            self.regs[(r + 13) as usize] = value;
        }
    }

    /// A register by any of its names: `a0`, `r1`, `sp`, ...
    pub fn reg(&self, name: &str) -> Option<i64> {
        isa::reg_number(name).map(|r| self.x(r))
    }

    // --- state, for tools and for comparing cores ------------------------------

    /// Registers r-13 to r13, in order.
    pub fn regs(&self) -> [i64; 27] {
        self.regs
    }

    /// A trap bank (ring 0 or +1), in the order of [`isa::BANK`]. The
    /// stored ip, without the timer trit computed from time.
    pub fn bank(&self, ring: i64) -> [i64; isa::BANK.len()] {
        self.banks[ring as usize]
    }

    /// The CSRs held as plain storage, by number, in number order.
    pub fn stored_csrs(&self) -> Vec<(i64, i64)> {
        let mut csrs: Vec<(i64, i64)> = self.csrs.iter().map(|(&n, &v)| (n, v)).collect();
        csrs.sort_unstable();
        csrs
    }

    /// Whether the hart is waiting, in `wfi` or `wrs`.
    pub fn waiting(&self) -> bool {
        self.waiting
    }

    /// Whether the hart is waiting in `wrs`, for its reserved word.
    pub fn watching(&self) -> bool {
        self.watching
    }

    pub fn reservation(&self) -> Option<i64> {
        self.reservation
    }

    /// The deadline of a `wrs` with one, in the hart's time.
    /// For detrytus-parallel, not a stable interface.
    #[doc(hidden)]
    pub fn deadline(&self) -> Option<i64> {
        self.deadline
    }

    /// Set the hart's doorbell and external interrupt lines, as the
    /// machine does before each step.
    /// For detrytus-parallel, not a stable interface.
    #[doc(hidden)]
    pub fn set_lines(&mut self, doorbell: bool, external: bool) {
        self.doorbell = doorbell;
        self.external = external;
    }

    /// Draw the hart's entropy from the host, as for a machine with no
    /// seed. For detrytus-parallel, not a stable interface.
    #[doc(hidden)]
    pub fn use_host_entropy(&mut self) {
        self.entropy = Entropy::host();
    }

    /// Give a hart that starts again the count of epochs it stopped with
    /// (`Context::epochs`). For detrytus-parallel, not a stable interface.
    #[doc(hidden)]
    pub fn set_epochs(&mut self, epochs: crate::memory::Epochs) {
        self.context.epochs = epochs.0;
    }

    /// The context the hart's accesses carry: what a tool hands the bus
    /// to ask whether the hart's reservation still holds
    /// (`Memory::holds_reservation`), on either RAM layout.
    pub fn context(&self) -> &Context {
        &self.context
    }

    /// The address space the hart's accesses are translated in: the page
    /// `ptbr` names as the root, or None while translation is off (ring +1,
    /// or paging not enabled), when addresses are physical.
    pub fn space(&self) -> Option<i64> {
        (self.ring <= 0 && self.ptbr.mode == 1).then_some(self.ptbr.root)
    }

    pub fn step_ring(&self) -> Option<i64> {
        self.step_ring
    }

    // --- for compiled code (accel.rs) ---------------------------------------

    /// How many of the next steps are sure to take no interrupt, from
    /// the timer alone, while the hart's lines and CSRs stay as they
    /// are: 0 if one could be taken now.
    pub fn quiet_steps(&self) -> u64 {
        if self.step_ring.is_some() || self.events.is_some() {
            return 0;
        }
        let mut quiet = u64::MAX;
        for ring in [1, 0] {
            let bank = &self.banks[ring as usize];
            if bank[isa::IE] == 0 || !self.interruptible(ring) {
                continue;
            }
            if bank[isa::IP] != 0 || self.external || self.doorbell {
                return 0;
            }
            // A step at time t takes the timer once the clock has reached
            // the compare value (`reached`).
            let left = crate::privileged::timer_at(bank) - self.time - 1;
            quiet = quiet.min(left.max(0) as u64);
        }
        quiet
    }

    /// Where the instruction at pc is in physical memory, if a fetch
    /// would succeed in reaching it: the key compiled code is kept by.
    pub fn code_address(&mut self, bus: &mut impl Memory, pc: i64) -> Option<i64> {
        let slot = low(pc, 1);
        if slot == -1 {
            return None;
        }
        self.fetch(bus, pc, slot).ok()?;
        let w = self.code.window?;
        Some(w.page * PAGE + (pc - w.vpn * PAGE))
    }

    /// The instruction at pc, for compiling, or None where a fetch
    /// would trap.
    pub fn jit_fetch(&mut self, bus: &mut impl Memory, pc: i64) -> Option<crate::accel::Insn> {
        let slot = low(pc, 1);
        if slot == -1 {
            return None;
        }
        let f = self.fetch(bus, pc, slot).ok()?;
        Some(crate::accel::Insn { d: f.d, advance: f.advance })
    }

    /// Where the registers live, r-13 to r13, for compiled code to read
    /// and write (r0, at index 13, must stay 0). Compiled code keeps the
    /// pointer while each helper it calls borrows the hart as `&mut`
    /// (#173), so it is made from `hart` by naming the field, with no
    /// `&mut` between: it carries `hart`'s own provenance, which a later
    /// `&mut *hart` leaves valid. One made through a `&mut self` method
    /// would be invalidated by that borrow (tests/jit_pointers.rs, under
    /// Miri).
    ///
    /// # Safety
    ///
    /// `hart` must point to a live `Hart`.
    pub unsafe fn regs_ptr(hart: *mut Hart) -> *mut i64 {
        // SAFETY: the caller's.
        unsafe { (&raw mut (*hart).regs).cast() }
    }

    /// Run a [`Class::Compute`](crate::accel::Class) instruction at
    /// pc: false, changing nothing, if it would trap.
    pub fn jit_compute(&mut self, d: &Decoded, pc: i64) -> bool {
        self.pc = pc;
        matches!(self.compute(d), Some(Ok(())))
    }

    /// Run `fence` (`d`) as the interpreter does: hand the memory its
    /// sets. For compiled code that keeps a fence in place rather than
    /// leaving it to the interpreter (the JIT on `PackedRam`).
    pub fn jit_fence(bus: &mut impl Memory, d: &Decoded) {
        let (pred, succ) = fence_sets(d);
        bus.fence(pred, succ);
    }

    /// Run a [`Class::System`](crate::accel::Class) instruction at pc,
    /// as the step after `ran` others compiled code has run since the
    /// machine last set the clock: the pc to go on from, or None,
    /// changing nothing, if it would trap or reach anything but RAM.
    /// The clock it sees is the machine's at that step: in rounds mode
    /// `ran + 1` ticks on, put back after, as the machine sets it after
    /// the run; on the host's clock ([`JitMemory::HOST_CLOCK`]) as the
    /// hart has it, keeping a fresher time a read of `time` took.
    /// It may change what the machine must know before the next step
    /// (interrupt enables, the timer, the ring, `ptbr`, reservations),
    /// so compiled code returns to it next.
    pub fn jit_system<M: JitMemory>(
        &mut self,
        bus: &mut M,
        d: &Decoded,
        pc: i64,
        next: i64,
        ran: u64,
    ) -> Option<i64> {
        match d.op.kind {
            Kind::Amoswap
            | Kind::Amoadd
            | Kind::Amomin
            | Kind::Amomax
            | Kind::Amotlut
            | Kind::Cas
            | Kind::Lr
            | Kind::Sc => {
                // Every way these trap comes before they change anything
                // but these checks: so check first.
                let addr = self.amo_addr(d).ok()?;
                let access = match d.op.kind {
                    Kind::Lr => mmu::Access::Load,
                    Kind::Sc => mmu::Access::Store,
                    _ => mmu::Access::Amo,
                };
                let physical = self.translate(bus, addr, access).ok()?;
                if !bus.is_ram(physical) {
                    return None;
                }
                self.pc = pc;
                let src = self.x(d.rs2);
                self.atomic(bus, d, src).ok()?;
                Some(next)
            }
            Kind::Csrrw | Kind::Csrrtmax | Kind::Csrrtmin => {
                let number = low(d.imm, 9);
                if !self.csr_readable(number) || (d.rs1 != 0 && !isa::csr_writable(number)) {
                    return None;
                }
                // What `time`, `cycle` and `instret` read at this step,
                // as the machine would have set them.
                let (time, instret) = (self.time, self.instret);
                if !M::HOST_CLOCK {
                    self.time = crate::privileged::advance(self.time, ran as i64 + 1);
                }
                self.instret += ran as i64;
                self.pc = pc;
                let done = self.system(bus, d);
                self.instret = instret;
                if !M::HOST_CLOCK {
                    self.time = time;
                }
                done.ok()?;
                Some(next)
            }
            Kind::Tret => {
                self.pc = pc;
                self.tret(d).ok()?;
                Some(self.next_pc)
            }
            _ => None,
        }
    }

    /// A load as compiled code makes it: None, changing nothing the
    /// interpreter would not, where it would trap or reach a device.
    pub fn jit_load(&mut self, bus: &mut impl Memory, addr: i64, width: u32) -> Option<i64> {
        Self::aligned(addr, width).ok()?;
        let physical = self.translate(bus, addr, mmu::Access::Load).ok()?;
        if !bus.is_memory(physical, false) {
            return None;
        }
        bus.read(&mut self.context, physical, width, Access::Load).ok()
    }

    /// A store as compiled code makes it: None, having stored nothing,
    /// where it would trap or reach a device. Stores the low tryte of
    /// value for width 1.
    pub fn jit_store(
        &mut self,
        bus: &mut impl Memory,
        addr: i64,
        width: u32,
        value: i64,
    ) -> Option<()> {
        Self::aligned(addr, width).ok()?;
        let physical = self.translate(bus, addr, mmu::Access::Store).ok()?;
        if !bus.is_memory(physical, true) {
            return None;
        }
        let value = if width == 1 { low(value, TRYTE_TRITS) } else { value };
        bus.write(&mut self.context, physical, width, value).ok()
    }

    /// The physical addresses of a binary access's trytes, for compiled
    /// code: None, having touched nothing, where any of them would trap
    /// or reach a device.
    fn jit_span<const N: usize>(
        &mut self,
        bus: &mut impl Memory,
        addr: i64,
        store: bool,
    ) -> Option<[i64; N]> {
        let walk = if store { mmu::Access::Store } else { mmu::Access::Load };
        let mut span = [0; N];
        for (k, physical) in span.iter_mut().enumerate() {
            *physical = self.translate(bus, wrap(addr + k as i64), walk).ok()?;
            if !bus.is_memory(*physical, store) {
                return None;
            }
        }
        Some(span)
    }

    /// `bld` (or `blds`, `signed`) as compiled code makes it: None where
    /// it would trap or reach a device.
    pub fn jit_binary_load(
        &mut self,
        bus: &mut impl Memory,
        addr: i64,
        signed: bool,
    ) -> Option<i64> {
        let t = self.jit_binary_read::<{ isa::BINARY_TRYTES }>(bus, addr)?;
        Some(alu::binary_join(t, signed))
    }

    /// `bst` as compiled code makes it: None, having stored nothing,
    /// where it would trap or reach a device.
    pub fn jit_binary_store(&mut self, bus: &mut impl Memory, addr: i64, value: i64) -> Option<()> {
        self.jit_binary_write(bus, addr, alu::binary_split(value))
    }

    /// `bldn` (4 trytes) or `bldnh` (2) as compiled code makes it: None
    /// where it would trap or reach a device.
    pub fn jit_network_load(
        &mut self,
        bus: &mut impl Memory,
        addr: i64,
        trytes: usize,
    ) -> Option<i64> {
        Some(match trytes {
            2 => alu::network_join(&self.jit_binary_read::<2>(bus, addr)?),
            _ => alu::network_join(&self.jit_binary_read::<4>(bus, addr)?),
        })
    }

    /// `bstn` (4 trytes) or `bstnh` (2) as compiled code makes it: None,
    /// having stored nothing, where it would trap or reach a device.
    pub fn jit_network_store(
        &mut self,
        bus: &mut impl Memory,
        addr: i64,
        trytes: usize,
        value: i64,
    ) -> Option<()> {
        match trytes {
            2 => self.jit_binary_write(bus, addr, alu::network_split::<2>(value)),
            _ => self.jit_binary_write(bus, addr, alu::network_split::<4>(value)),
        }
    }

    fn jit_binary_read<const N: usize>(
        &mut self,
        bus: &mut impl Memory,
        addr: i64,
    ) -> Option<[i64; N]> {
        let span = self.jit_span::<N>(bus, addr, false)?;
        let mut t = [0; N];
        for (tryte, &physical) in t.iter_mut().zip(&span) {
            *tryte = bus.read(&mut self.context, physical, 1, Access::Load).ok()?;
        }
        Some(t)
    }

    fn jit_binary_write<const N: usize>(
        &mut self,
        bus: &mut impl Memory,
        addr: i64,
        bytes: [i64; N],
    ) -> Option<()> {
        let span = self.jit_span::<N>(bus, addr, true)?;
        for (byte, &physical) in bytes.into_iter().zip(&span) {
            bus.write(&mut self.context, physical, 1, byte).ok()?;
        }
        Some(())
    }

    /// Run a [`Class::Memory`](crate::accel::Class) instruction at pc
    /// whole, as the interpreter would in one step: false, having
    /// changed nothing, where it would trap, reach a device, or (a
    /// block operation) not finish in one step. Every page it would
    /// touch is translated and checked first, which has no effect the
    /// interpreter's run would not have.
    pub fn jit_memory(&mut self, bus: &mut impl Memory, d: &Decoded, pc: i64) -> bool {
        let Some(ranges) = self.memory_ranges(d) else { return false };
        for (lo, len, store) in ranges.into_iter().flatten() {
            let walk = if store { mmu::Access::Store } else { mmu::Access::Load };
            let mut offset = 0;
            while offset < len {
                let at = wrap(lo + offset);
                let Ok(physical) = self.translate(bus, at, walk) else { return false };
                if !bus.is_memory(physical, store) {
                    return false;
                }
                offset += block_ops::room_up(at);
            }
        }
        self.pc = pc;
        let done = match d.op.kind {
            Kind::Lwm | Kind::Swm => self.multiple(bus, d).is_ok(),
            _ => matches!(self.block_op(bus, d), Ok(true)),
        };
        debug_assert!(done, "checked before it ran");
        done
    }

    /// What compiled code's own map of pages (`jit_page`) depends on:
    /// while it stays the same, a page found earlier is still where an
    /// access would go, and still allowed. The hart's translations
    /// change only with its ring, `ptbr`, SUA or a `fence.vm`, none of
    /// which compiled code runs; the RAM's part is the RAM's to say
    /// (`JitMemory::ram_view`: on `TryteRam`, a store's page stops
    /// qualifying once code is decoded in it or another hart reserves a
    /// word). It names the RAM, as pages found in one are not another's.
    ///
    /// Compiled code's every entry builds one: `#[inline]` keeps it in
    /// the JIT's `run` once two memories have a JIT (#114, stage 5,
    /// PR 3), where LLVM stopped inlining it unasked.
    #[inline]
    pub fn jit_view<M: JitMemory>(&self, bus: &M) -> crate::accel::MemoryView {
        crate::accel::MemoryView {
            hart: self.context.hart,
            ring: self.ring,
            ptbr: self.ptbr,
            sua: field(self.banks[0][isa::TSTATUS], isa::ST_SUA, 1) == 1,
            generation: self.mmu.generation(),
            ram: bus.ram_id(),
            layout: bus.ram_view(self.context.hart),
        }
    }

    /// The RAM page that a load (or store) at addr reaches, for compiled
    /// code to read (or write) directly while `jit_view` is unchanged:
    /// where it lives in host memory, in the layout's form
    /// (`JitMemory::ram_page`). None where the access would trap, or
    /// reaches anything but plain RAM. Call it only for an access just
    /// made, so the translation adds nothing the interpreter would not
    /// have.
    pub fn jit_page<M: JitMemory>(
        &mut self,
        bus: &mut M,
        addr: i64,
        store: bool,
    ) -> Option<*mut u8> {
        let access = if store { mmu::Access::Store } else { mmu::Access::Load };
        let physical = self.translate(bus, addr, access).ok()?;
        bus.ram_page(page_of(physical), store.then_some(self.context.hart))
    }

    /// A store compiled code made in place cleared a reservation's
    /// epoch: count the break, as the core's own store does
    /// ([`reservations_broken`](Self::reservations_broken)), and tell the
    /// memory ([`JitMemory::cleared`]). The run ends after the store.
    pub fn jit_cleared<M: JitMemory>(&mut self, bus: &mut M) {
        self.context.broken += 1;
        bus.cleared();
    }

    /// How many times `fence.i` made the hart drop its decoded code, on
    /// a memory where code another hart wrote may be stale until then
    /// (`Memory::fence_i`: parallel mode's). Compiled code from this
    /// hart's code is stale with it, so an accelerator drops its own
    /// when this moves (isa.md 7.12). It never moves on rounds mode's
    /// bus, where every hart sees a code write at once, unless strict
    /// (`Memory::strict_fence_i`).
    pub fn code_drops(&self) -> u64 {
        self.code_drops
    }

    /// Count instructions compiled code ran.
    pub fn retire(&mut self, n: u64) {
        self.instret += n as i64;
    }

    // --- the fetch loop ----------------------------------------------------

    /// Run one instruction, or take an interrupt, at the time the
    /// machine has set.
    pub fn step(&mut self, bus: &mut impl Memory) -> Result<(), Stop> {
        let stepping = self.step_ring.take();
        if self.take_interrupt()? {
            return Ok(());
        }
        let pc = self.pc;
        match self.execute(bus, pc) {
            Ok(()) => {
                // A block operation retires once, when it completes.
                if !std::mem::take(&mut self.unfinished) {
                    self.instret += 1;
                }
                match stepping {
                    Some(ring) => self.enter_trap(isa::SINGLE_STEP, self.pc, self.pc, Some(ring)),
                    None => Ok(()),
                }
            }
            Err(Exception::Trap { cause, tval }) => {
                self.unfinished = false;
                self.enter_trap(cause, tval, pc, None)
            }
            Err(Exception::Stop(stop)) => Err(stop),
        }
    }

    /// Fetch and run the instruction at pc. pc's low trit picks the slot
    /// of a bundle: 0 is a full instruction or slot A, `+` slot B of the
    /// word at pc - 1, and `-` is reserved (docs/isa.md 6.1).
    fn execute(&mut self, bus: &mut impl Memory, pc: i64) -> Exec {
        let slot = low(pc, 1);
        if slot == -1 {
            return Err(trap(isa::MISALIGNED, pc));
        }
        let f = self.fetch(bus, pc, slot)?;
        self.record(Event::Execute { pc, word: f.full });
        self.next_pc = wrap(pc + f.advance);
        self.run(bus, &f.d)?;
        self.pc = self.next_pc;
        Ok(())
    }

    /// The instruction at pc, from the code cache when it holds it.
    /// Faults are never cached: a fetch that faults takes the full path
    /// each time.
    ///
    /// The cache hit is inlined into every caller, the rest is not
    /// (`fetch_miss`): with the JIT's callers (`code_address`,
    /// `jit_fetch`) beside the interpreter's, LLVM put all of it out of
    /// line, and on a hart thread every interpreted step paid for the
    /// call, 5% more host instructions (CONTEXT.md, #114 stage 5, PR 4).
    #[inline(always)]
    fn fetch(&mut self, bus: &mut impl Memory, pc: i64, slot: i64) -> Result<Fetched, Exception> {
        let code = &self.code;
        if code.writes == bus.code_writes()
            && code.fetched.len() < CODE_CACHE_MAX
            && let Some(w) = code.window
            && w.vpn == page_of(pc)
            && w.ring == self.ring
            && w.ptbr == self.ptbr
            && w.generation == self.mmu.generation()
        {
            let i = code.slots[w.slots][(pc - w.vpn * PAGE + PAGE / 2) as usize];
            if i != 0 {
                return Ok(code.fetched[i as usize - 1]);
            }
        }
        self.fetch_miss(bus, pc, slot)
    }

    /// `fetch`, past a cache hit: the same steps from the start, so the
    /// cache is checked and kept as before the split. Cold as well as out
    /// of line: without `#[cold]`, rounds mode ran up to 3% more cycles
    /// than e229643 in some measurements (CONTEXT.md, #114 stage 5, PR 4).
    #[cold]
    #[inline(never)]
    fn fetch_miss(
        &mut self,
        bus: &mut impl Memory,
        pc: i64,
        slot: i64,
    ) -> Result<Fetched, Exception> {
        let code = &mut self.code;
        let writes = bus.code_writes();
        if code.writes != writes {
            // Under strict `fence.i` the hart keeps what it decoded until
            // its own `fence.i` (`Memory::strict_fence_i`, isa.md 7.12),
            // or the cache's cap, which still applies; it adopts the
            // count either way, so later fetches hit.
            if !bus.strict_fence_i() || code.fetched.len() >= CODE_CACHE_MAX {
                code.clear();
            }
            code.writes = writes;
            // The count was read Relaxed. A code write stores its words,
            // then moves the count with Release (`PackedRam::hit_code`);
            // having read it moved, the hart reads the words after this,
            // so it decodes that store's word, not the old one (#203).
            // Only here: a count that has not moved needs no new order.
            fence(Acquire);
        } else if code.fetched.len() >= CODE_CACHE_MAX {
            code.clear();
        }
        let vpn = page_of(pc);
        let offset = (pc - vpn * PAGE + PAGE / 2) as usize;
        let current = |w: &Window| {
            w.vpn == vpn
                && w.ring == self.ring
                && w.ptbr == self.ptbr
                && w.generation == self.mmu.generation()
        };
        let window = match self.code.window {
            Some(w) if current(&w) => w,
            _ => {
                let physical = self.translate(bus, pc, mmu::Access::Fetch)?;
                let page = page_of(physical);
                let slots = self.code.slots_for(page);
                let w = Window {
                    vpn,
                    ring: self.ring,
                    ptbr: self.ptbr,
                    generation: self.mmu.generation(),
                    page,
                    slots,
                };
                self.code.window = Some(w);
                w
            }
        };
        let i = self.code.slots[window.slots][offset];
        if i != 0 {
            return Ok(self.code.fetched[i as usize - 1]);
        }
        let physical = window.page * PAGE + (pc - vpn * PAGE);
        let f = self.fetch_slow(bus, physical, slot)?;
        bus.mark_code(physical - slot);
        self.code.fetched.push(f);
        self.code.slots[window.slots][offset] = self.code.fetched.len() as u32;
        Ok(f)
    }

    /// Read and decode the instruction at a physical address.
    fn fetch_slow(
        &mut self,
        bus: &mut impl Memory,
        physical: i64,
        slot: i64,
    ) -> Result<Fetched, Exception> {
        let word =
            bus.read(&mut self.context, physical - slot, 3, Access::Fetch).map_err(
                |e| match e {
                    BusError::Fault(addr) => trap(isa::ACCESS_FAULT, addr),
                    BusError::Halt(code) => Exception::Stop(Stop::Halt(code)),
                },
            )?;
        let (mut d, advance) = if compressed::is_bundle(word) {
            // After slot A comes slot B (a + 1); after slot B, a + 3.
            (self.decode_slot(word, slot)?, 1 + slot)
        } else if slot == 1 {
            return Err(trap(isa::ILLEGAL, word));
        } else {
            (self.decode(word)?, 3)
        };
        let full = d.word;
        // An illegal expansion (a bad tex field, a tret that may not
        // return) reports the bundle, as an illegal slot does.
        d.word = word;
        Ok(Fetched { d, full, advance })
    }

    fn decode(&mut self, word: i64) -> Result<Decoded, Exception> {
        match self.cache.entry(word).or_insert_with(|| isa::decode(word)) {
            Ok(d) => Ok(*d),
            Err(_) => Err(trap(isa::ILLEGAL, word)),
        }
    }

    /// Slot A (0) or B (1) of a bundle, decoded as the full instruction
    /// it expands to; an illegal slot traps with the bundle.
    fn decode_slot(&mut self, word: i64, slot: i64) -> Result<Decoded, Exception> {
        // Keyed by bundle and slot, so a hit skips splitting the word.
        let d = self.slot_cache.entry(word * 2 + slot).or_insert_with(|| {
            let s = compressed::slots(word)[slot as usize];
            compressed::expand(s).and_then(|w| isa::decode(w).ok())
        });
        d.ok_or_else(|| trap(isa::ILLEGAL, word))
    }

    /// The address branch and jump offsets count from: the bundle's, for
    /// either slot (6.1).
    fn base(&self) -> i64 {
        self.pc - low(self.pc, 1)
    }

    // --- memory ------------------------------------------------------------

    /// Virtual to physical. Ring +1 is never translated (docs/isa.md 8.1).
    fn translate(
        &mut self,
        bus: &mut impl Memory,
        addr: i64,
        access: mmu::Access,
    ) -> Result<i64, Exception> {
        if self.ring > 0 || self.ptbr.mode != 1 {
            return Ok(addr);
        }
        let sua = field(self.banks[0][isa::TSTATUS], isa::ST_SUA, 1) == 1;
        let (ring, ptbr) = (self.ring, self.ptbr);
        self.mmu.translate(bus, addr, access, ring, sua, ptbr).map_err(|(c, v)| trap(c, v))
    }

    fn aligned(addr: i64, width: u32) -> Exec {
        if width == 3 && low(addr, 1) != 0 {
            return Err(trap(isa::MISALIGNED, addr));
        }
        Ok(())
    }

    fn bus_error(addr: i64) -> impl Fn(BusError) -> Exception {
        move |e| match e {
            BusError::Fault(_) => trap(isa::ACCESS_FAULT, addr),
            BusError::Halt(code) => Exception::Stop(Stop::Halt(code)),
        }
    }

    pub(crate) fn record(&mut self, event: Event) {
        if let Some(events) = &mut self.events {
            events.push(event);
        }
    }

    fn load(&mut self, bus: &mut impl Memory, addr: i64, width: u32) -> Result<i64, Exception> {
        Self::aligned(addr, width)?;
        let physical = self.translate(bus, addr, mmu::Access::Load)?;
        let value = bus
            .read(&mut self.context, physical, width, Access::Load)
            .map_err(Self::bus_error(addr))?;
        self.record(Event::Access { addr, width, kind: AccessKind::Read });
        Ok(value)
    }

    fn store(&mut self, bus: &mut impl Memory, addr: i64, width: u32, value: i64) -> Exec {
        Self::aligned(addr, width)?;
        let physical = self.translate(bus, addr, mmu::Access::Store)?;
        bus.write(&mut self.context, physical, width, value).map_err(Self::bus_error(addr))?;
        self.record(Event::Access { addr, width, kind: AccessKind::Write });
        Ok(())
    }

    /// The physical addresses of the N trytes a binary load or store
    /// moves from addr, every one translated and checked, lowest first,
    /// before any is touched: the access is all or nothing, and a fault
    /// names the lowest tryte that fails (isa.md 7.8, 9.6).
    fn binary_span<const N: usize>(
        &mut self,
        bus: &mut impl Memory,
        addr: i64,
        store: bool,
    ) -> Result<[i64; N], Exception> {
        let (walk, access) = if store {
            (mmu::Access::Store, Access::Store)
        } else {
            (mmu::Access::Load, Access::Load)
        };
        let mut span = [0; N];
        for (k, physical) in span.iter_mut().enumerate() {
            let at = wrap(addr + k as i64);
            *physical = self.translate(bus, at, walk)?;
            bus.check(*physical, access).map_err(Self::bus_error(at))?;
        }
        Ok(span)
    }

    /// The N trytes of a binary load from addr, lowest address first.
    fn binary_read<const N: usize>(
        &mut self,
        bus: &mut impl Memory,
        addr: i64,
    ) -> Result<[i64; N], Exception> {
        let span = self.binary_span::<N>(bus, addr, false)?;
        let mut t = [0; N];
        for (tryte, &physical) in t.iter_mut().zip(&span) {
            *tryte = bus
                .read(&mut self.context, physical, 1, Access::Load)
                .map_err(Self::bus_error(addr))?;
        }
        self.record(Event::Access { addr, width: N as u32, kind: AccessKind::Read });
        Ok(t)
    }

    /// Store the N bytes of a binary store at addr, lowest address first.
    fn binary_write<const N: usize>(
        &mut self,
        bus: &mut impl Memory,
        addr: i64,
        bytes: [i64; N],
    ) -> Exec {
        let span = self.binary_span::<N>(bus, addr, true)?;
        for (byte, &physical) in bytes.into_iter().zip(&span) {
            bus.write(&mut self.context, physical, 1, byte).map_err(Self::bus_error(addr))?;
        }
        self.record(Event::Access { addr, width: N as u32, kind: AccessKind::Write });
        Ok(())
    }

    /// `lwm` and `swm` (isa.md 7.8): every word translated and checked,
    /// lowest first, before any moves, so a fault names the lowest word
    /// that fails and changes nothing.
    fn multiple(&mut self, bus: &mut impl Memory, d: &Decoded) -> Exec {
        let base = self.x(d.rs1);
        if low(base, 1) != 0 {
            return Err(trap(isa::MISALIGNED, base));
        }
        let store = d.op.kind == Kind::Swm;
        let (walk, access) = if store {
            (mmu::Access::Store, Access::Store)
        } else {
            (mmu::Access::Load, Access::Load)
        };
        let n = (d.rs2 - d.rd + 1) as usize;
        let mut span = [0; 27];
        for (k, physical) in span[..n].iter_mut().enumerate() {
            let at = wrap(base + 3 * k as i64);
            *physical = self.translate(bus, at, walk)?;
            bus.check(*physical, access).map_err(Self::bus_error(at))?;
        }
        let mut values = [0; 27];
        for (k, &physical) in span[..n].iter().enumerate() {
            let at = wrap(base + 3 * k as i64);
            let r = d.rd + k as i64;
            if store {
                let v = self.x(r);
                bus.write(&mut self.context, physical, 3, v).map_err(Self::bus_error(at))?;
                self.record(Event::Access { addr: at, width: 3, kind: AccessKind::Write });
            } else {
                values[k] = bus
                    .read(&mut self.context, physical, 3, Access::Load)
                    .map_err(Self::bus_error(at))?;
                self.record(Event::Access { addr: at, width: 3, kind: AccessKind::Read });
            }
        }
        // Loaded only once every word is read: rs1 may be in the range.
        if !store {
            for (k, &v) in values[..n].iter().enumerate() {
                self.set_x(d.rd + k as i64, v);
            }
        }
        Ok(())
    }

    /// Where addr points for the current ring, without side effects: no
    /// permission check, nothing cached, None where nothing is mapped.
    /// For debuggers.
    pub fn probe(&self, bus: &mut impl Memory, addr: i64) -> Option<i64> {
        if self.ring > 0 || self.ptbr.mode != 1 {
            return Some(addr);
        }
        mmu::probe(bus, addr, self.ptbr)
    }

    /// Atomic read-modify-write of a word; returns the old value. One
    /// translation covers both halves and needs read and write
    /// permission, so a read-only page faults as a store would.
    fn rmw(
        &mut self,
        bus: &mut impl Memory,
        addr: i64,
        update: impl Fn(i64) -> i64,
    ) -> Result<i64, Exception> {
        Self::aligned(addr, 3)?;
        let physical = self.translate(bus, addr, mmu::Access::Amo)?;
        let old = bus.update(&mut self.context, physical, update).map_err(Self::bus_error(addr))?;
        self.record(Event::Access { addr, width: 3, kind: AccessKind::Update });
        Ok(old)
    }

    /// `sc`'s store, to the word its reservation still holds: whether
    /// it stored. The reservation is used up either way, by a fault too.
    fn store_conditional(
        &mut self,
        bus: &mut impl Memory,
        addr: i64,
        value: i64,
    ) -> Result<bool, Exception> {
        let physical = match self.translate(bus, addr, mmu::Access::Store) {
            Ok(physical) => physical,
            Err(e) => {
                bus.take_reservation(&mut self.context);
                return Err(e);
            }
        };
        let stored = bus
            .store_conditional(&mut self.context, physical, value)
            .map_err(Self::bus_error(addr))?;
        if stored {
            self.record(Event::Access { addr, width: 3, kind: AccessKind::Write });
        }
        Ok(stored)
    }

    fn amo_addr(&self, d: &Decoded) -> Result<i64, Exception> {
        let addr = self.x(d.rs1);
        if low(addr, 1) != 0 {
            return Err(trap(isa::MISALIGNED, addr));
        }
        Ok(addr)
    }

    // --- instructions ------------------------------------------------------

    fn run(&mut self, bus: &mut impl Memory, d: &Decoded) -> Exec {
        match self.compute(d) {
            Some(done) => done,
            None => {
                let (a, b) = (self.x(d.rs1), self.x(d.rs2));
                self.memory_or_control(bus, d, a, b)
            }
        }
    }

    /// An instruction that only reads and writes this hart's registers
    /// (and `fcsr`), or None for any other.
    fn compute(&mut self, d: &Decoded) -> Option<Exec> {
        let (a, b) = (self.x(d.rs1), self.x(d.rs2));
        if (40..=54).contains(&d.op.opcode) {
            return Some(self.float(d, a, b));
        }
        if let Some(value) = Self::arithmetic(d, a, b) {
            self.set_x(d.rd, value);
            return Some(Ok(()));
        }
        self.compute_rest(d, a, b)
    }

    fn compute_rest(&mut self, d: &Decoded, a: i64, b: i64) -> Option<Exec> {
        match d.op.kind {
            Kind::Sel => {
                let value = match a.signum() {
                    -1 => b,
                    1 => self.x(d.rs3),
                    _ => 0,
                };
                self.set_x(d.rd, value);
            }
            Kind::Tex => {
                let (pos, len) = match Self::field_args(d) {
                    Ok(f) => f,
                    Err(e) => return Some(Err(e)),
                };
                self.set_x(d.rd, field(a, pos, len));
            }
            Kind::Tins => {
                let (pos, len) = match Self::field_args(d) {
                    Ok(f) => f,
                    Err(e) => return Some(Err(e)),
                };
                self.set_x(d.rd, alu::trit_insert(self.x(d.rd), a, pos, len));
            }
            Kind::Auipc => self.set_x(d.rd, wrap(self.pc + d.imm * pow3(8))),
            Kind::Div | Kind::Rem | Kind::Divr | Kind::Remr => {
                let rounded = matches!(d.op.kind, Kind::Divr | Kind::Remr);
                let parts = if rounded { alu::div_round(a, b) } else { alu::div_trunc(a, b) };
                // A zero divisor traps with rd untouched (isa.md 7.1).
                let Some((q, r)) = parts else {
                    return Some(Err(trap(isa::DIVISION_BY_ZERO, d.word)));
                };
                self.set_x(d.rd, if matches!(d.op.kind, Kind::Div | Kind::Divr) { q } else { r });
            }
            _ => return None,
        }
        Some(Ok(()))
    }

    /// A floating point instruction: the result in rd, the flags it
    /// raises added to `fcsr` (7.11, 8.2).
    fn float(&mut self, d: &Decoded, a: i64, b: i64) -> Exec {
        let fcsr = self.csrs[&isa::FCSR];
        let code = if d.fn_ == float::DYNAMIC { field(fcsr, 5, 2) } else { low(d.fn_, 2) };
        let mode = match Rounding::from_code(code) {
            Some(mode) => mode,
            // A dynamic mode in fcsr that is itself dynamic or reserved.
            None if d.op.rounds() => return Err(trap(isa::ILLEGAL, d.word)),
            None => Rounding::Nearest,
        };
        let mut flags = 0u8;
        let fl = &mut flags;
        let value = match d.op.kind {
            Kind::Fadd => float::add(a, b, mode, fl),
            Kind::Fsub => float::sub(a, b, mode, fl),
            Kind::Fmul => float::mul(a, b, mode, fl),
            Kind::Fdiv => float::div(a, b, mode, fl),
            Kind::Fsqrt => float::sqrt(a, mode, fl),
            Kind::Fma => float::fma(a, b, self.x(d.rs3), mode, fl),
            Kind::Fmin => float::min(a, b),
            Kind::Fmax => float::max(a, b),
            Kind::Fcmp => float::cmp(a, b),
            Kind::Fclass => float::class(a),
            Kind::FcvtFI => float::from_int(a, mode, fl),
            Kind::FcvtIF => float::to_int(a, mode, fl),
            Kind::Feq => float::eq(a, b, fl),
            Kind::Flt => float::lt(a, b, fl),
            Kind::Fle => float::le(a, b, fl),
            _ => unreachable!("opcodes 40..54 are floating point"),
        };
        if flags != 0 {
            let raised = (0..5).filter(|i| flags & 1 << i != 0);
            let fcsr = raised.fold(fcsr, |v, i| set_trit(v, i, 1));
            self.csrs.insert(isa::FCSR, fcsr);
        }
        self.set_x(d.rd, value);
        Ok(())
    }

    /// rd from rs1, rs2 and the immediate alone, for the instructions
    /// that are nothing more.
    fn arithmetic(d: &Decoded, a: i64, b: i64) -> Option<i64> {
        Some(match d.op.kind {
            Kind::Add => wrap(a + b),
            Kind::Sub => wrap(a - b),
            Kind::Mul => alu::mul_parts(a, b).1,
            Kind::Mulh => alu::mul_parts(a, b).0,
            Kind::Cmp => (a - b).signum(),
            Kind::Min => a.min(b),
            Kind::Max => a.max(b),
            Kind::Abs => a.abs(),
            Kind::Sh => alu::shift(a, b),
            Kind::Rot => alu::rotate(a, b),
            Kind::Shi => alu::shift(a, d.imm),
            Kind::Roti => alu::rotate(a, d.imm),
            Kind::Lzt => alu::leading_zero_trits(a),
            Kind::Tzt => alu::trailing_zero_trits(a),
            Kind::Nzt => alu::nonzero_trits(a),
            Kind::Tlut => alu::tlut(a, b, d.fn_),
            Kind::Band => wrap(a & b),
            Kind::Bor => wrap(a | b),
            Kind::Bxor => wrap(a ^ b),
            Kind::Bsh => alu::binary_shift(a, b),
            Kind::Addi => wrap(a + d.imm),
            Kind::Cmpi => (a - d.imm).signum(),
            Kind::Lui => d.imm * pow3(8),
            _ => return None,
        })
    }

    fn field_args(d: &Decoded) -> Result<(u32, u32), Exception> {
        let (pos, len) = (low(d.imm, 4), field(d.imm, 4, 4));
        if pos < 0 || len < 1 || pos + len > WORD_TRITS as i64 {
            return Err(trap(isa::ILLEGAL, d.word));
        }
        Ok((pos as u32, len as u32))
    }

    fn memory_or_control(&mut self, bus: &mut impl Memory, d: &Decoded, a: i64, b: i64) -> Exec {
        let addr = wrap(a + d.imm);
        match d.op.kind {
            Kind::Lt => {
                let v = self.load(bus, addr, 1)?;
                self.set_x(d.rd, v);
            }
            Kind::Lw => {
                let v = self.load(bus, addr, 3)?;
                self.set_x(d.rd, v);
            }
            Kind::St => self.store(bus, addr, 1, low(b, TRYTE_TRITS))?,
            Kind::Sw => self.store(bus, addr, 3, b)?,
            Kind::Bld | Kind::Blds => {
                let t = self.binary_read::<{ isa::BINARY_TRYTES }>(bus, addr)?;
                self.set_x(d.rd, alu::binary_join(t, d.op.kind == Kind::Blds));
            }
            Kind::Bst => self.binary_write(bus, addr, alu::binary_split(b))?,
            Kind::Bldn => {
                let t = self.binary_read::<4>(bus, addr)?;
                self.set_x(d.rd, alu::network_join(&t));
            }
            Kind::Bldnh => {
                let t = self.binary_read::<2>(bus, addr)?;
                self.set_x(d.rd, alu::network_join(&t));
            }
            Kind::Bstn => self.binary_write(bus, addr, alu::network_split::<4>(b))?,
            Kind::Bstnh => self.binary_write(bus, addr, alu::network_split::<2>(b))?,
            Kind::Lwm | Kind::Swm => self.multiple(bus, d)?,
            Kind::Tmove | Kind::Tfill | Kind::Bsum | Kind::Wsum => {
                if !self.block_op(bus, d)? {
                    self.unfinished = true;
                    self.next_pc = self.pc;
                }
            }
            Kind::Jal => {
                self.set_x(d.rd, self.next_pc);
                self.next_pc = wrap(self.base() + 3 * d.imm);
            }
            Kind::Jalr => {
                if low(addr, 1) == -1 {
                    return Err(trap(isa::MISALIGNED, addr));
                }
                self.set_x(d.rd, self.next_pc);
                self.next_pc = addr;
            }
            Kind::B => {
                if isa::cond_taken(d.cond, (a - b).signum()) == Some(true) {
                    self.next_pc = wrap(self.base() + 3 * d.off);
                }
            }
            Kind::Br3 => match a.signum() {
                -1 => self.next_pc = wrap(self.base() + 3 * d.offn),
                1 => self.next_pc = wrap(self.base() + 3 * d.offp),
                _ => {}
            },
            _ => return self.atomic(bus, d, b),
        }
        Ok(())
    }

    fn atomic(&mut self, bus: &mut impl Memory, d: &Decoded, src: i64) -> Exec {
        let update: fn(i64, i64, i64) -> i64 = match d.op.kind {
            Kind::Amoswap => |_, src, _| src,
            Kind::Amoadd => |old, src, _| wrap(old + src),
            Kind::Amomin => |old, src, _| old.min(src),
            Kind::Amomax => |old, src, _| old.max(src),
            Kind::Amotlut => |old, src, table| alu::tlut(old, src, table),
            _ => return self.reserved_or_system(bus, d, src),
        };
        let addr = self.amo_addr(d)?;
        let table = d.fn_;
        let old = self.rmw(bus, addr, |old| update(old, src, table))?;
        self.set_x(d.rd, old);
        Ok(())
    }

    fn reserved_or_system(&mut self, bus: &mut impl Memory, d: &Decoded, src: i64) -> Exec {
        match d.op.kind {
            Kind::Lr => {
                let addr = self.amo_addr(d)?;
                let physical = self.translate(bus, addr, mmu::Access::Load)?;
                let v = bus
                    .load_reserved(&mut self.context, physical)
                    .map_err(Self::bus_error(addr))?;
                self.record(Event::Access { addr, width: 3, kind: AccessKind::Read });
                self.set_x(d.rd, v);
                self.reservation = Some(addr);
            }
            Kind::Sc => {
                let addr = self.amo_addr(d)?;
                // Only a reservation that still holds is worth translating
                // for, so a failing `sc` never faults.
                let ok = if self.reservation.take() == Some(addr)
                    && bus.holds_reservation(&self.context)
                {
                    self.store_conditional(bus, addr, src)?
                } else {
                    bus.take_reservation(&mut self.context);
                    false
                };
                self.set_x(d.rd, if ok { 0 } else { 1 });
            }
            Kind::Wrs => {
                // With no reservation there is nothing to wait for: the
                // word may already have changed.
                if self.reservation.is_some() && bus.holds_reservation(&self.context) {
                    self.waiting = true;
                    self.watching = true;
                    // r0 for both words means no deadline. Otherwise the
                    // deadline is `rs2 x 3^27 + rs1`; one the clock cannot
                    // reach is no deadline either, and one in the past
                    // clamps to a value that is already due.
                    self.deadline = (d.rs1 != 0 || d.rs2 != 0)
                        .then(|| crate::privileged::wide(self.x(d.rs2), self.x(d.rs1)))
                        .filter(|&at| at < crate::privileged::TIME_END);
                }
            }
            Kind::Cas => {
                let expected = self.x(d.rd);
                let addr = self.amo_addr(d)?;
                // A failed compare writes the old value back: it still
                // needs write permission, and leaves memory unchanged.
                let old = self.rmw(bus, addr, |old| if old == expected { src } else { old })?;
                self.set_x(d.rd, old);
            }
            _ => return self.system(bus, d),
        }
        Ok(())
    }

    // Out of line, as it was before it took the memory: inlined, it grew
    // `execute` until `execute` no longer inlined into `step`, and every
    // step paid for a call (CONTEXT.md, #114 stage 3, PR 1).
    #[inline(never)]
    fn system(&mut self, bus: &mut impl Memory, d: &Decoded) -> Exec {
        match d.op.kind {
            // tval is where the handler resumes, which tpc + 3 is not
            // for a slot (8.4).
            Kind::Sys => Err(trap(isa::SYSCALL, self.next_pc)),
            Kind::Brk => Err(trap(isa::BREAKPOINT, self.pc)),
            // The memory orders them (platform.md, Fences). In rounds mode
            // harts take turns one instruction at a time, with no data
            // caches, so these hold already: nothing is reordered, and
            // decoded code, kept by physical page and offset, is dropped by
            // every hart once a store hits a decoded word (`code_writes`),
            // so `fence.i` finds nothing stale, unless strict
            // (`Memory::strict_fence_i`).
            Kind::Fence => {
                let (pred, succ) = fence_sets(d);
                bus.fence(pred, succ);
                Ok(())
            }
            Kind::FenceI => {
                if bus.fence_i() {
                    self.code.clear();
                    self.code_drops += 1;
                }
                Ok(())
            }
            Kind::Cclean | Kind::Cflush => Ok(()),
            Kind::Cinval => self.privileged(),
            Kind::Tret => self.tret(d),
            Kind::FenceVm => {
                self.privileged()?;
                let va = (d.rs1 != 0).then(|| self.x(d.rs1));
                let asid = (d.rs2 != 0).then(|| self.x(d.rs2));
                bus.fence(isa::FENCE_ALL, isa::FENCE_ALL);
                self.mmu.fence(va, asid);
                Ok(())
            }
            Kind::Csrrw => self.csr_op(bus, d, |_, src| src),
            Kind::Csrrtmax => self.csr_op(bus, d, |old, src| alu::tlut(old, src, isa::TMAX)),
            Kind::Csrrtmin => self.csr_op(bus, d, |old, src| alu::tlut(old, src, isa::TMIN)),
            Kind::Wfi => {
                self.wfi();
                Ok(())
            }
            _ => Err(unsupported(d.op.name)),
        }
    }

    fn csr_op(&mut self, bus: &mut impl Memory, d: &Decoded, combine: fn(i64, i64) -> i64) -> Exec {
        let number = low(d.imm, 9);
        if matches!(number, isa::TIME | isa::TIMEH) {
            self.time = bus.time(self.time);
        }
        let old = self.read_csr(number)?;
        if d.rs1 != 0 {
            let src = self.x(d.rs1);
            self.write_csr(number, combine(old, src))?;
        }
        self.set_x(d.rd, old);
        Ok(())
    }
}

/// `fence`'s sets (isa.md 7.12), pred and succ, as written.
#[inline]
fn fence_sets(d: &Decoded) -> (i64, i64) {
    (low(d.imm, 4), field(d.imm, 4, 4))
}

#[cfg(test)]
mod strict_fence_i_tests {
    use super::*;
    use crate::bus::{Bus, PAGE};
    use crate::memory::Context;

    fn addi(imm: i64) -> i64 {
        let a0 = isa::reg_number("a0").unwrap();
        isa::encode(isa::by_name("addi").unwrap(), &[("rd", a0), ("rs1", a0), ("imm", imm)])
            .unwrap()
    }

    /// Under strict the miss that sees the count moved keeps the decoded
    /// code and adopts the count, so the next fetch of the kept word is a
    /// hit (`fetch`), not another trip through `fetch_miss`.
    #[test]
    fn a_strict_miss_adopts_the_code_write_count() {
        let at = 2 * PAGE;
        let mut bus = Bus::new(5);
        bus.strict_fence_i = true;
        bus.write(&mut Context::new(0), at, 3, addi(1)).unwrap();
        let mut hart = Hart::new(0);
        hart.pc = at;
        hart.step(&mut bus).unwrap();
        bus.write(&mut Context::new(0), at, 3, addi(100)).unwrap();
        assert_eq!(bus.code_writes(), 1);
        hart.pc = at;
        hart.step(&mut bus).unwrap();
        assert_eq!(hart.reg("a0").unwrap(), 2, "the old word");
        assert_eq!(hart.code.writes, bus.code_writes(), "the count adopted: later fetches hit");
    }
}
