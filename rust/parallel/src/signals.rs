//! What tells a hart's thread to look up from its steps: its interrupt
//! lines and the halt, in one byte per hart number that the thread loads
//! before every step, and how a sleeping thread is woken when they
//! change or when a store ends its `wrs` (platform.md, Waiting).
//!
//! The lines are written only by whoever holds the devices' lock, so
//! they need no read-modify-write between writers; the halt is set under
//! the lock too. A thread sleeps with `park`, whose token makes an
//! `unpark` between its last look and its `park` return at once, so a
//! line raised in that gap is not lost.

use std::sync::atomic::Ordering::{Acquire, Relaxed, Release, SeqCst};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, fence};
use std::sync::{Mutex, PoisonError, RwLock};
use std::thread::Thread;

use detrytus_core::harts::{HARTS, MAX_HART};

/// The hart's software interrupt line: its mailbox holds a message.
pub(crate) const DOORBELL: u8 = 1;
/// The hart's external interrupt line: a device source or a hot-plug event.
pub(crate) const EXTERNAL: u8 = 2;
/// The machine has halted: the thread ends.
pub(crate) const HALT: u8 = 4;
const LINES: u8 = DOORBELL | EXTERNAL;

/// One hart number's signals, kept across its lives.
#[derive(Default)]
struct Slot {
    bits: AtomicU8,
    /// Set while the hart sleeps in `wrs`.
    watching: AtomicBool,
    /// The thread running the hart's current life. A leaf lock.
    thread: Mutex<Option<Thread>>,
}

impl Slot {
    fn unpark(&self) {
        if let Some(t) = &*self.thread.lock().unwrap_or_else(PoisonError::into_inner) {
            t.unpark();
        }
    }
}

/// Every hart number's signals.
pub(crate) struct Signals {
    slots: Box<[Slot]>,
    /// The numbers that can run: those whose sleep a store may end. It
    /// only grows, under the devices' lock (`list`); a number stays when
    /// its hart is removed, as nothing of an absent hart watches.
    present: RwLock<Vec<i64>>,
    /// How many harts sleep in `wrs`: a store need look no further when
    /// none does.
    watchers: AtomicUsize,
}

impl Signals {
    pub(crate) fn new(present: &[i64]) -> Self {
        Signals {
            slots: (0..HARTS).map(|_| Slot::default()).collect(),
            present: RwLock::new(present.to_vec()),
            watchers: AtomicUsize::new(0),
        }
    }

    fn slot(&self, h: i64) -> &Slot {
        &self.slots[(h + MAX_HART) as usize]
    }

    /// Hart h's lines and halt, as the thread reads them before a step.
    /// Relaxed: what a line announces (a message, a device's state) is
    /// read under the devices' lock, which orders it.
    #[inline]
    pub(crate) fn bits(&self, h: i64) -> u8 {
        self.slot(h).bits.load(Relaxed)
    }

    /// Hart h is present: a hot-plugged hart, so that a store can wake it
    /// from `wrs` (and not only its re-check). Under the devices' lock
    /// only.
    pub(crate) fn list(&self, h: i64) {
        let mut present = self.present.write().unwrap_or_else(PoisonError::into_inner);
        if !present.contains(&h) {
            present.push(h);
        }
    }

    /// The thread now running hart h, to be woken from here on.
    pub(crate) fn attach(&self, h: i64, thread: Thread) {
        *self.slot(h).thread.lock().unwrap_or_else(PoisonError::into_inner) = Some(thread);
    }

    /// Set hart h's lines, `DOORBELL` and `EXTERNAL` of `lines`, and wake
    /// its thread if one rose. Under the devices' lock only.
    pub(crate) fn set_lines(&self, h: i64, lines: u8) {
        let slot = self.slot(h);
        let old = slot.bits.load(Relaxed);
        let new = old & !LINES | lines;
        if new != old {
            slot.bits.store(new, Release);
        }
        if lines & !old != 0 {
            slot.unpark();
        }
    }

    /// Halt every hart: its halt bit, and its thread woken. Under the
    /// devices' lock only, once.
    pub(crate) fn halt(&self) {
        for slot in self.slots.iter() {
            slot.bits.fetch_or(HALT, Release);
            slot.unpark();
        }
    }

    /// Sleep in `wrs` as hart h: `held` says whether its reservation still
    /// holds, and `sleep` parks the thread. A store that clears the epoch
    /// after `held` looked wakes it (`cleared`); one before, `held` sees.
    pub(crate) fn watch(&self, h: i64, held: impl FnOnce() -> bool, sleep: impl FnOnce()) {
        let slot = self.slot(h);
        slot.watching.store(true, Relaxed);
        // Release, with the store above: a store that reads this count
        // with Acquire finds the flag set.
        self.watchers.fetch_add(1, SeqCst);
        // Pairs with the fence in `cleared`: either that store's reader
        // of the count sees this hart, or `held` sees that store.
        fence(SeqCst);
        if held() {
            sleep();
        }
        self.watchers.fetch_sub(1, Relaxed);
        slot.watching.store(false, Relaxed);
    }

    /// After a store that cleared a reservation's epoch: wake every hart
    /// sleeping in `wrs`, whose word it may have been. The barrier is paid
    /// only by such stores.
    #[inline]
    pub(crate) fn cleared(&self) {
        fence(SeqCst);
        if self.watchers.load(Acquire) != 0 {
            self.wake_watchers();
        }
    }

    #[cold]
    fn wake_watchers(&self) {
        for &h in self.present.read().unwrap_or_else(PoisonError::into_inner).iter() {
            let slot = self.slot(h);
            if slot.watching.load(Relaxed) {
                slot.unpark();
            }
        }
    }
}
