//! Parallel mode (#114, stage 3): each running hart on a host thread of
//! its own, over one shared `PackedRam`, with the machine's devices
//! behind one lock (docs/platform.md, Rounds and parallel mode).
//!
//! A hart's thread steps it through its [`Port`](port::Port): RAM and
//! its own floating point coprocessor without a lock, every other device
//! under the lock. Whoever holds the lock moves the devices on to the
//! host's time, carries out what the access did (a hart starting or
//! stopping, a power-off) and sets every running hart's interrupt lines,
//! waking a thread whose line rose (signals.rs). Before each step a
//! thread loads its lines and the halt; it reads the host clock every
//! `CLOCK_STEPS` steps, on each read of `time`, after a step that retired
//! nothing (an unfinished block operation, a trap) and around each
//! sleep. `wfi` and `wrs` park the thread.
//!
//! The first outcome recorded under the lock is the run's; recording it
//! halts every hart, and any device access after it acts as power-off.
//! A thread that panics records an outcome too, so the rest never wait
//! for it. Time is microseconds of the host's monotonic clock since the
//! run began.
//!
//! Not here yet: a thread for the devices (timed completions move on
//! only when a hart touches a device), hot-plug, and the command's
//! `run --threads` (#114, stage 3, PRs 3 and 4).

mod port;
mod signals;

use std::collections::BTreeMap;
use std::panic::{self, AssertUnwindSafe};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use detrytus_core::advance;
use detrytus_core::bus::Bus;
use detrytus_core::entropy::Entropy;
use detrytus_core::fpu::Fpu;
use detrytus_core::hart::{Hart, Stop};
use detrytus_core::harts::{self, MAX_HART, Start};
use detrytus_core::machine::{can_wake, hart_numbers, wake};
use detrytus_core::memory::{Epochs, Memory};
use detrytus_core::net::POLL_ROUNDS;
use detrytus_core::packed::PackedRam;
use port::Port;
use signals::{DOORBELL, EXTERNAL, HALT, Signals};

/// Steps a hart takes between reads of the host clock: about 9 µs
/// interpreted, so a timer interrupt is late by at most that.
const CLOCK_STEPS: u32 = 256;

/// How long a hart in `wrs` sleeps before it looks at its word again,
/// in case a store cleared the epoch without waking it (platform.md,
/// Waiting).
const RECHECK: Duration = Duration::from_micros(50);

/// How a parallel run ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ended {
    /// The program powered off with this exit code.
    Exit(i64),
    /// A trap reached a ring with no handler, on hart `hart`.
    Unhandled { hart: i64, cause: i64, tval: i64, pc: i64, ring: i64 },
    /// The program needed something this core does not implement yet.
    Unsupported(String),
    /// Every hart stopped itself, so none can run again and nothing will
    /// power off. Rounds mode runs on to its step limit; parallel mode has
    /// none, so it ends here (decision D9: the command exits 124, as for
    /// a step limit).
    AllStopped,
    /// The host failed the machine: a thread panicked (an emulator bug)
    /// or could not be started.
    Host(String),
}

impl Ended {
    fn of(hart: i64, stop: Stop) -> Self {
        match stop {
            Stop::Halt(code) => Ended::Exit(code),
            Stop::Unhandled { cause, tval, pc, ring } => {
                Ended::Unhandled { hart, cause, tval, pc, ring }
            }
            Stop::Unsupported(what) => Ended::Unsupported(what),
        }
    }
}

/// What a run reports: how it ended, how long it took, and how many
/// instructions each hart number retired, summed over its lives
/// (decision D10).
#[derive(Clone, Debug)]
pub struct Report {
    pub ended: Ended,
    pub wall: Duration,
    pub instret: BTreeMap<i64, i64>,
}

/// One life of a hart, from its start to its stop or the halt.
struct Life {
    hart: i64,
    instret: i64,
}

/// What the devices' lock guards.
struct Devices {
    bus: Bus<Arc<PackedRam>>,
    /// The first outcome recorded: the run's.
    ended: Option<Ended>,
    /// Each hart number's count of fresh reservation epochs, as its last
    /// life left it (`Machine::keep_epochs`).
    epochs: Vec<Epochs>,
    /// Each hart number's coprocessor bank, as its last life left it:
    /// rounds mode's bus keeps it across a restart too.
    fpus: BTreeMap<i64, Fpu>,
    /// Seeds the entropy source of each hart started.
    seeds: Entropy,
    /// Every hart thread started, for the run to join.
    lives: Vec<JoinHandle<Life>>,
    /// When the link is next looked at for frames.
    next_poll: i64,
}

impl Devices {
    /// Move the devices on to `now`, host microseconds (never back),
    /// looking at the link every `POLL_ROUNDS` of them (decision D6).
    fn advance(&mut self, now: i64) {
        self.bus.now = self.bus.now.max(now);
        let poll = self.bus.now >= self.next_poll;
        if poll {
            self.next_poll = self.bus.now + POLL_ROUNDS;
        }
        self.bus.advance_devices(poll);
    }
}

/// What every hart thread shares.
struct Shared {
    devices: Mutex<Devices>,
    /// Notified when the outcome is recorded.
    done: Condvar,
    signals: Signals,
    ram: Arc<PackedRam>,
    /// When the run began: time 0.
    start: OnceLock<Instant>,
}

/// Where hart number h's count of epochs is kept.
fn slot(h: i64) -> usize {
    (h + MAX_HART) as usize
}

impl Shared {
    /// The devices, even from a lock poisoned by a thread that panicked
    /// holding it. Nothing is recorded here: that thread's own guard
    /// ends the run with its panic's message, and a record here could
    /// come first and win with none.
    fn lock(&self) -> MutexGuard<'_, Devices> {
        self.devices.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The host's microseconds since the run began.
    fn now(&self) -> i64 {
        let us = self.start.get().map_or(0, |s| s.elapsed().as_micros());
        advance(0, us.min(i64::MAX as u128) as i64)
    }

    /// Record the run's outcome, unless one was recorded first, and halt
    /// every hart. Under the lock.
    fn record(&self, d: &mut Devices, ended: Ended) {
        if d.ended.is_none() {
            d.ended = Some(ended);
            self.signals.halt();
            self.done.notify_all();
        }
    }

    /// Record an outcome, taking the lock.
    fn end(&self, ended: Ended) {
        let mut d = self.lock();
        self.record(&mut d, ended);
    }

    /// Start a hart a CONTROL write asked for, as `Machine::start_and_stop`
    /// does, on a thread of its own. Under the lock.
    fn start(self: &Arc<Self>, d: &mut Devices, start: Start) {
        let seed = d.seeds.next_seed();
        let mut hart = Hart::start(seed.unwrap_or(0), start.hart, start.pc, start.arg);
        if seed.is_none() {
            hart.use_host_entropy();
        }
        hart.set_epochs(d.epochs[slot(start.hart)]);
        let fpu = d.fpus.remove(&start.hart).unwrap_or_default();
        self.spawn(d, hart, fpu);
    }

    /// Run `hart` on a new thread. Under the lock, which the thread takes
    /// for its first device access; nothing here waits for it.
    fn spawn(self: &Arc<Self>, d: &mut Devices, mut hart: Hart, fpu: Fpu) {
        let h = hart.context().hart();
        hart.time = self.now();
        let shared = Arc::clone(self);
        let thread = thread::Builder::new()
            .name(format!("hart {h}"))
            .spawn(move || guarded(&shared, h, || live(&shared, hart, fpu)));
        match thread {
            Ok(thread) => {
                self.signals.attach(h, thread.thread().clone());
                d.lives.push(thread);
            }
            Err(e) => self.record(d, Ended::Host(format!("no thread for hart {h}: {e}"))),
        }
    }

    /// Set every running hart's interrupt lines as the devices now have
    /// them, waking a hart whose line rose. Under the lock, after every
    /// device access: a mailbox send, an interrupt controller write, a
    /// device finishing, a hart's own RECEIVE.
    fn publish(&self, d: &Devices) {
        for &h in d.bus.harts.running() {
            let doorbell = if d.bus.harts.doorbell(h) { DOORBELL } else { 0 };
            let external = if d.bus.external_pending(h) { EXTERNAL } else { 0 };
            self.signals.set_lines(h, doorbell | external);
        }
    }
}

/// Run `life` on this thread, recording an outcome if it panics, so the
/// other harts and the run never wait for a thread that is gone.
fn guarded(shared: &Shared, h: i64, life: impl FnOnce() -> Life) -> Life {
    panic::catch_unwind(AssertUnwindSafe(life)).unwrap_or_else(|panic| {
        let what = panic
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| panic.downcast_ref::<String>().cloned())
            .unwrap_or_default();
        shared.end(Ended::Host(format!("hart {h}'s thread panicked: {what}")));
        Life { hart: h, instret: 0 }
    })
}

/// Step `hart` until it stops itself, the program stops it, or the
/// machine halts.
fn live(shared: &Arc<Shared>, mut hart: Hart, fpu: Fpu) -> Life {
    let h = hart.context().hart();
    let mut port = Port::new(Arc::clone(shared), fpu);
    let mut steps: u32 = 0;
    loop {
        let bits = shared.signals.bits(h);
        if bits & HALT != 0 {
            break;
        }
        hart.set_lines(bits & DOORBELL != 0, bits & EXTERNAL != 0);
        steps = steps.wrapping_add(1);
        if steps.is_multiple_of(CLOCK_STEPS) {
            hart.time = shared.now();
        }
        let retired = hart.instret;
        if let Err(stop) = hart.step(&mut port) {
            shared.end(Ended::of(h, stop));
            break;
        }
        if port.stopped() {
            break;
        }
        // A block operation stopped part-way (isa.md 7.14: it takes an
        // interrupt within a page of progress), or a trap or interrupt.
        if hart.instret == retired {
            hart.time = shared.now();
        }
        if hart.waiting() && !sleep(shared, &mut hart, &port) {
            break;
        }
    }
    Life { hart: h, instret: hart.instret }
}

/// Sleep while the hart waits in `wfi` or `wrs`, until something wakes
/// it (`can_wake`): false if the machine halted instead.
fn sleep(shared: &Shared, hart: &mut Hart, port: &Port) -> bool {
    let h = hart.context().hart();
    loop {
        let bits = shared.signals.bits(h);
        if bits & HALT != 0 {
            return false;
        }
        hart.set_lines(bits & DOORBELL != 0, bits & EXTERNAL != 0);
        hart.time = shared.now();
        if can_wake(hart, port) {
            wake(hart);
            return true;
        }
        // A deadline is only ever set while watching.
        let due = hart.timer_deadline().into_iter().chain(hart.deadline()).min();
        let wait = due.map(|t| Duration::from_micros((t - hart.time).max(1) as u64));
        if hart.watching() {
            let wait = wait.map_or(RECHECK, |w| w.min(RECHECK));
            let held = || port.holds_reservation(hart.context());
            shared.signals.watch(h, held, || thread::park_timeout(wait));
        } else {
            match wait {
                Some(wait) => thread::park_timeout(wait),
                None => thread::park(),
            }
        }
    }
}

/// A machine whose harts run on host threads, on `PackedRam`.
pub struct Parallel {
    shared: Arc<Shared>,
    seed: u32,
}

impl Parallel {
    /// A machine with `n` harts present (1 to 729), numbered outward from
    /// 0, and `ram_pages` pages of RAM; hart 0 runs and the others wait to
    /// be started. `seed` seeds the entropy CSR as `Machine::with_ram`'s.
    pub fn new(ram_pages: i64, seed: u32, n: i64) -> Self {
        assert!((1..=harts::HARTS).contains(&n), "a machine has 1 to 729 harts");
        let present = hart_numbers(n);
        let ram = Arc::new(PackedRam::new(ram_pages));
        let devices = Devices {
            bus: Bus::with_ram(ram_pages, &present, Arc::clone(&ram)),
            ended: None,
            epochs: vec![Epochs::first_life(); harts::HARTS as usize],
            fpus: BTreeMap::new(),
            seeds: Entropy::new(seed.wrapping_add(1)),
            lives: Vec::new(),
            next_poll: 0,
        };
        let shared = Shared {
            devices: Mutex::new(devices),
            done: Condvar::new(),
            signals: Signals::new(&present),
            ram,
            start: OnceLock::new(),
        };
        Parallel { shared: Arc::new(shared), seed }
    }

    /// The machine's bus, before the run or after it: to load a program,
    /// give it a disk, read the console.
    pub fn bus(&mut self) -> &mut Bus<Arc<PackedRam>> {
        let shared = Arc::get_mut(&mut self.shared).expect("no hart thread is running");
        &mut shared.devices.get_mut().unwrap_or_else(PoisonError::into_inner).bus
    }

    /// Run until the program powers off, a hart stops with a trap or
    /// something not implemented, every hart has stopped, or a thread
    /// fails; then join every hart thread. A machine runs once.
    pub fn run(&mut self) -> Report {
        let shared = &self.shared;
        let start = Instant::now();
        assert!(shared.start.set(start).is_ok(), "a machine runs once");
        let (ended, lives) = {
            let mut d = shared.lock();
            shared.spawn(&mut d, Hart::new(self.seed), Fpu::default());
            // A loop, not `wait_while`: a wait that returns poisoned is
            // taken as it is, and the check must run again after it.
            while d.ended.is_none() {
                d = shared.done.wait(d).unwrap_or_else(PoisonError::into_inner);
            }
            (d.ended.clone().expect("waited for it"), std::mem::take(&mut d.lives))
        };
        // Never joined under the lock: a thread may be waiting for it.
        let mut instret = BTreeMap::new();
        for life in lives {
            // `guarded` returns even from a panic.
            let life = life.join().expect("a hart thread's panic is caught");
            *instret.entry(life.hart).or_insert(0) += life.instret;
        }
        Report { ended, wall: start.elapsed(), instret }
    }
}

#[cfg(test)]
mod tests;
