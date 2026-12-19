//! The JIT's compiled code, kept in a store (`store.rs`) that the JITs
//! of one machine's harts may share (#203): by physical page, a set of
//! blocks compiled into one Cranelift module. A module is freed with
//! the last thing holding it (#206): its set, and each block made from
//! it, wherever that block is kept, in the store or a hart's lookaside.

use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, PoisonError};

use cranelift_jit::JITModule;

use crate::store::{PageSet, Store};
use crate::{Block, Helpers};

/// One page's module, shared by its set and every block made from it.
pub(crate) struct Code {
    /// Locked only to compile, by a claim, which holds no other lock
    /// meanwhile: two keys of one page compiled at once take turns here.
    /// `None` only for tests' stand-ins, which have no Cranelift.
    pub(crate) module: Mutex<Option<(JITModule, Helpers)>>,
    /// The store's count of `Code` not yet freed.
    live: Arc<AtomicUsize>,
}

impl Code {
    pub(crate) fn new(module: Option<(JITModule, Helpers)>, live: &Arc<AtomicUsize>) -> Arc<Code> {
        live.fetch_add(1, Relaxed);
        Arc::new(Code { module: Mutex::new(module), live: Arc::clone(live) })
    }
}

impl Drop for Code {
    fn drop(&mut self) {
        let module = self.module.get_mut().unwrap_or_else(PoisonError::into_inner).take();
        if let Some((module, _)) = module {
            // SAFETY: this is the last `Arc` to the `Code`, and every
            // block made from the module holds one (`Block::_code`), so
            // none is reachable, and none running: a call runs a block
            // through its hart's lookaside, which holds it.
            unsafe { module.free_memory() };
        }
        self.live.fetch_sub(1, Relaxed);
    }
}

/// What a set compiles its blocks with: its module, made by the first
/// claim that compiles, kept from claim to claim.
pub(crate) type Kit = Option<Arc<Code>>;

/// A page's set of blocks.
pub(crate) type Set<M> = PageSet<Block<M>, Kit>;

/// Compiled code by physical page, for one machine's harts on memory
/// `M`: one JIT's own, or shared by every hart's (`Jit::sharing`).
pub struct CodeStore<M> {
    pub(crate) sets: Store<Block<M>, Kit>,
    /// `Code` not yet freed: each holds it.
    live: Arc<AtomicUsize>,
}

impl<M> CodeStore<M> {
    /// A store whose code is compiled once it has been asked for `hot`
    /// times (1, or 0: at once).
    pub fn new(hot: u32) -> Self {
        CodeStore { sets: Store::new(hot.max(1)), live: Arc::default() }
    }

    /// Modules not yet freed, the store's and any made from it that a
    /// hart still holds.
    pub fn live_modules(&self) -> usize {
        self.live.load(Relaxed)
    }

    /// The count `live_modules` reads, for a test to read once the
    /// store is gone.
    #[doc(hidden)]
    pub fn live_counter(&self) -> Arc<AtomicUsize> {
        Arc::clone(&self.live)
    }

    pub(crate) fn live(&self) -> &Arc<AtomicUsize> {
        &self.live
    }
}

/// Before the first call of a block compiled by another call, perhaps
/// on another thread: Cranelift made its code visible to instruction
/// fetch there, but this thread's core may already have fetched past
/// the point it learnt of the block, so it synchronises its own
/// instruction stream once (spec, memory ordering, PR 2, step 5).
pub(crate) fn sync_instructions() {
    #[cfg(target_arch = "aarch64")]
    // SAFETY: `isb` only discards what the core fetched ahead; it reads
    // and writes no memory, registers or flags.
    unsafe {
        core::arch::asm!("isb", options(nostack, preserves_flags));
    }
    #[cfg(target_arch = "x86_64")]
    {
        // `cpuid` serialises instruction fetch, as Intel's manual asks
        // of code that runs instructions another thread wrote. Safe to
        // call: every x86-64 has it.
        let _ = core::arch::x86_64::__cpuid(0);
    }
    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

/// Harts on other threads share a store and the blocks in it, so both
/// must be `Send` and `Sync`, for every memory. They are without an
/// `unsafe impl`: a block's code and tables are not written after it is
/// published, and its `tlut` tables are its own (#173). Checked here, so
/// a field that is neither fails the build rather than the sharing.
const _: () = {
    const fn shared<T: Send + Sync>() {}
    const fn sent<T: Send>() {}
    sent::<JITModule>();
    shared::<Code>();
    shared::<CodeStore<crate::Bus>>();
};

/// The same for any memory, as harts of parallel mode use their own.
fn _shared_for_every_memory<M>() {
    fn shared<T: Send + Sync>() {}
    shared::<Block<M>>();
    shared::<CodeStore<M>>();
}
