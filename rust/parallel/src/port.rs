//! How a hart's thread reaches memory and the devices in parallel mode:
//! its [`Port`], the `Memory` its interpreter runs on (memory.rs).
//!
//! A port holds a bus of its own over the shared `PackedRam`. Its RAM is
//! everyone's; its devices are dead but for the binary floating point
//! coprocessor, which computes only for the hart using it, so it is this
//! hart's own and needs no lock. Everything a hart's access can reach
//! without a machine device (RAM, the boot page for a load, the
//! coprocessor: `Memory::is_memory`, which is also the JIT's notion of
//! "not a device") goes to that bus, lock-free; every other access takes
//! the one lock on the machine's bus and its devices. Reusing a whole
//! `Bus` keeps one memory map and one place for the checks that atomics
//! and `sc` make (`Bus::atomic_word`), which the conformance suite holds.

use std::sync::Arc;
use std::sync::atomic::Ordering::{Acquire, Release, SeqCst};
use std::sync::atomic::fence;

use super::{Devices, Ended, Shared};
use detrytus_core::accel::{JitMemory, RamView};
use detrytus_core::bus::{Access, Bus, BusError};
use detrytus_core::fpu::Fpu;
use detrytus_core::harts::RUNNING;
use detrytus_core::memory::{Context, Memory};
use detrytus_core::packed::PackedRam;
use detrytus_core::ram::{Ram, RamId};
use detrytus_core::trits::field;

/// One hart thread's way to memory and the devices.
pub(crate) struct Port {
    local: Bus<Arc<PackedRam>>,
    shared: Arc<Shared>,
    /// The RAM's pages, 1 to this, for compiled code (`ram_page`).
    pages: i64,
    /// Set by the access that stopped the hart, under the devices' lock.
    stopped: bool,
}

/// `fence`'s sets (isa.md 7.12): one trit each, `+` to include.
const READS: u32 = 0;
const WRITES: u32 = 1;
const INPUT: u32 = 2;
const OUTPUT: u32 = 3;

/// Whether set `s` includes any of `trits`.
fn includes(s: i64, trits: &[u32]) -> bool {
    trits.iter().any(|&t| field(s, t, 1) == 1)
}

impl Port {
    /// A port for a hart whose coprocessor holds `fpu`, as its last life
    /// left it.
    pub(crate) fn new(shared: Arc<Shared>, fpu: Fpu) -> Self {
        let ram = Arc::clone(&shared.ram);
        let pages = ram.ram_pages().expect("a PackedRam knows its pages");
        let mut local = Bus::with_ram(pages, &[], ram);
        local.fpu = fpu;
        Port { local, shared, pages, stopped: false }
    }

    /// Whether the hart stopped itself (a write to its own CONTROL): its
    /// thread ends after the step.
    pub(crate) fn stopped(&self) -> bool {
        self.stopped
    }

    /// After a store, an AMO or a block run: wake any hart sleeping in
    /// `wrs` if it cleared an epoch (`ctx.broken()` moved), as the epoch may
    /// have been that hart's.
    #[inline]
    fn after_store(&self, ctx: &Context, broken: u64) {
        if ctx.broken() != broken {
            self.shared.signals.cleared();
        }
    }

    /// An access to a machine device, under the lock: the devices move on
    /// to now first, and afterwards the machine catches up with what the
    /// access did: a buffer it armed takes a frame that waits, a hart it
    /// started is left for the device thread to give a thread, which is
    /// woken if the access brought its next wake forward. Once the
    /// machine has halted, any access acts as power-off, so nothing
    /// observable happens after it.
    fn device<T>(
        &mut self,
        ctx: &mut Context,
        access: impl FnOnce(&mut Bus<Arc<PackedRam>>, &mut Context) -> Result<T, BusError>,
    ) -> Result<T, BusError> {
        let shared = &self.shared;
        let mut guard = shared.lock();
        let d: &mut Devices = &mut guard;
        if d.ended.is_some() {
            return Err(BusError::Halt(0));
        }
        let now = shared.now();
        shared.catch_up(d, now);
        let result = access(&mut d.bus, ctx);
        if let Err(BusError::Halt(code)) = result {
            shared.record(d, Ended::Exit(code));
            return result;
        }
        let h = ctx.hart();
        if !self.stopped && d.bus.harts.state(h) != RUNNING {
            // It stopped itself. Its count of epochs is kept here, under
            // the lock that the stop was made under, so a start of the
            // same number, which takes the lock, cannot begin from an
            // older count and revive a reservation a store broke (#114).
            d.epochs[super::slot(h)] = ctx.epochs();
            self.local.take_reservation(ctx);
            d.fpus.insert(h, std::mem::take(&mut self.local.fpu));
            self.stopped = true;
        }
        // Stops are read from the state above; the controller's queue of
        // them is rounds mode's, and is emptied so it cannot grow.
        d.bus.harts.take_stops();
        // Again at the same time, which moves nothing that takes time: a
        // buffer the access armed takes a frame that waits.
        shared.catch_up(d, now);
        d.starts.extend(d.bus.harts.take_starts());
        shared.publish(d);
        if d.bus.harts.running().is_empty() {
            shared.record(d, Ended::AllStopped);
        }
        shared.wake_devices(d);
        result
    }
}

impl Memory for Port {
    #[inline]
    fn read(
        &mut self,
        ctx: &mut Context,
        addr: i64,
        width: u32,
        access: Access,
    ) -> Result<i64, BusError> {
        if self.local.is_memory(addr, false) {
            return self.local.read(ctx, addr, width, access);
        }
        self.device(ctx, |bus, ctx| bus.read(ctx, addr, width, access))
    }

    #[inline]
    fn write(
        &mut self,
        ctx: &mut Context,
        addr: i64,
        width: u32,
        value: i64,
    ) -> Result<(), BusError> {
        if self.local.is_memory(addr, true) {
            let broken = ctx.broken();
            let done = self.local.write(ctx, addr, width, value);
            self.after_store(ctx, broken);
            return done;
        }
        self.device(ctx, |bus, ctx| bus.write(ctx, addr, width, value))
    }

    /// A page table entry's load: Acquire (`PackedRam::walk_load`).
    fn walk_read(&self, addr: i64, width: u32) -> Result<i64, BusError> {
        self.local.check(addr, Access::Walk)?;
        Ok(self.shared.ram.walk_load(addr, width))
    }

    fn update(
        &mut self,
        ctx: &mut Context,
        addr: i64,
        f: impl Fn(i64) -> i64,
    ) -> Result<i64, BusError> {
        let broken = ctx.broken();
        let old = self.local.update(ctx, addr, f);
        self.after_store(ctx, broken);
        old
    }

    #[inline]
    fn check(&self, addr: i64, access: Access) -> Result<(), BusError> {
        self.local.check(addr, access)
    }

    #[inline]
    fn is_ram(&self, addr: i64) -> bool {
        self.local.is_ram(addr)
    }

    #[inline]
    fn is_memory(&self, addr: i64, store: bool) -> bool {
        self.local.is_memory(addr, store)
    }

    fn copy_trytes(&mut self, ctx: &mut Context, from: i64, to: i64, k: i64, down: bool) -> bool {
        let broken = ctx.broken();
        let done = self.local.copy_trytes(ctx, from, to, k, down);
        self.after_store(ctx, broken);
        done
    }

    fn fill_trytes(&mut self, ctx: &mut Context, to: i64, k: i64, tryte: i64) -> bool {
        let broken = ctx.broken();
        let done = self.local.fill_trytes(ctx, to, k, tryte);
        self.after_store(ctx, broken);
        done
    }

    fn read_trytes<const N: usize>(
        &mut self,
        first: i64,
        chunks: i64,
        each: impl FnMut(&[i16; N]),
    ) -> bool {
        self.local.read_trytes(first, chunks, each)
    }

    /// A full barrier first, as an `lr` with `rl` needs (isa.md 5.5 rule
    /// 4): on a word that already carries an epoch the RAM's `lr` is one
    /// SeqCst load, which an earlier Relaxed store may pass. This trait
    /// is not told `aq` or `rl`, so every `lr` pays for it.
    fn load_reserved(&mut self, ctx: &mut Context, addr: i64) -> Result<i64, BusError> {
        fence(SeqCst);
        self.local.load_reserved(ctx, addr)
    }

    fn store_conditional(
        &mut self,
        ctx: &mut Context,
        addr: i64,
        value: i64,
    ) -> Result<bool, BusError> {
        let broken = ctx.broken();
        let stored = self.local.store_conditional(ctx, addr, value);
        self.after_store(ctx, broken);
        stored
    }

    #[inline]
    fn holds_reservation(&self, ctx: &Context) -> bool {
        self.local.holds_reservation(ctx)
    }

    #[inline]
    fn take_reservation(&mut self, ctx: &mut Context) -> bool {
        self.local.take_reservation(ctx)
    }

    fn mark_code(&mut self, addr: i64) {
        self.local.mark_code(addr);
    }

    #[inline]
    fn code_writes(&self) -> u64 {
        self.local.code_writes()
    }

    /// The host barrier `fence pred, succ` needs (platform.md, Fences):
    /// a store or output before a load or input needs a full barrier;
    /// otherwise, before stores and output only, Release; before loads
    /// and input, Acquire. A set left empty orders nothing.
    fn fence(&mut self, pred: i64, succ: i64) {
        const ANY: [u32; 4] = [READS, WRITES, INPUT, OUTPUT];
        if !includes(pred, &ANY) || !includes(succ, &ANY) {
            return;
        }
        if includes(pred, &[WRITES, OUTPUT]) && includes(succ, &[READS, INPUT]) {
            fence(SeqCst);
        } else if !includes(succ, &[READS, INPUT]) {
            fence(Release);
        } else {
            fence(Acquire);
        }
    }

    /// Decoded code may be stale here (platform.md, Code written at run
    /// time), so the hart drops it. Acquire: a store another hart made
    /// before the hand-over its own earlier load saw is then seen by the
    /// fetches after (isa.md 7.12).
    fn fence_i(&mut self) -> bool {
        fence(Acquire);
        true
    }

    /// The host clock, read now: so two harts' reads of `time` keep the
    /// order of real time (isa.md 5.6).
    fn time(&self, _cached: i64) -> i64 {
        self.shared.now()
    }
}

/// Compiled code on a hart's thread (#114, stage 5, PR 4): the JIT's
/// lowering for `PackedRam`, on the shared RAM, each hart's thread with
/// a JIT of its own.
// SAFETY: `ram_page` gives a page's first word (`PackedRam::jit_page`),
// the form PackedRam's lowering reads. Pages are freed only with the
// RAM, which every Port on it keeps alive (`Shared::ram`, an `Arc`),
// and Rust reaches them only through `&self`, to atomics, so no access
// invalidates the pointer. Several harts' threads may ask for a page
// not yet allocated at once: `jit_page` allocates it through
// `installed`, whose compare-and-swap publishes one page, so every
// thread gets the one pointer, and a thread that lost the race frees
// only its own box, which no other thread ever saw. The id is the
// RAM's own: every Port on one RAM gives the same, which is right, as
// it is one RAM, and no other RAM has it (`PackedRam::new`).
//
// The trait's clause for a RAM threads share applies here: compiled
// code on one hart's thread loads and stores host words that other
// harts' threads reach at once, through Rust atomics or their own
// compiled code. In Rust's memory model a plain access meeting an
// atomic on another thread is a data race; the accesses compiled code
// makes are foreign code, and sound by the host's guarantee instead,
// as atomics shared with C are. Each is one aligned 64-bit access to
// the one host word holding the tryte, single-copy atomic on x86-64
// and arm64, the instruction a `Relaxed` atomic compiles to: a load, a
// word store, or a compare-and-swap (Cranelift's `atomic_cas`, one
// `lock cmpxchg` or LSE `casal`), and Cranelift at `opt_level` "none"
// neither splits, merges nor moves them (jit/src/lib.rs, `new_module`).
// And compiled code keeps the RAM's rules: a word store goes to the
// core when the word holds an epoch (the load-then-store race with an
// `lr` is the core's own, platform.md, Waiting); a tryte store swaps its
// lane alone and clears an epoch in that same access, then tells this
// Port (`cleared`); a store over a current code mark goes to the core.
unsafe impl JitMemory for Port {
    type Layout = PackedRam;
    const HOST_CLOCK: bool = true;
    const STALE_CODE: bool = true;

    #[inline]
    fn ram_id(&self) -> RamId {
        self.shared.ram.jit_id()
    }

    fn ram_page(&mut self, page: i64, _store_by: Option<i64>) -> Option<*mut u8> {
        (1..=self.pages).contains(&page).then(|| self.shared.ram.jit_page(page))
    }

    #[inline]
    fn ram_view(&self, _: i64) -> RamView {
        RamView::NONE
    }

    fn code_writes_on(&self, page: i64) -> u64 {
        self.local.code_writes_on(page)
    }

    fn code_writes_settled_on(&self, page: i64) -> u64 {
        self.local.code_writes_settled_on(page)
    }

    /// A compiled store cleared an epoch: wake the harts in `wrs`, as
    /// `after_store` does after the core's.
    fn cleared(&mut self) {
        self.shared.signals.cleared();
    }
}
