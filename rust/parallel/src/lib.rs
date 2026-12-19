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
//! With the JIT ([`Parallel::use_jit`]) each hart's thread has a JIT of
//! its own (`detrytus_jit::Jit<Port>`), a lookaside over one store of
//! compiled code (`CodeStore`) that every hart and every hart life
//! shares, so code one hart compiled the others run (#203). It runs
//! hot code in runs of at most `RUN_STEPS` instructions, as many as no
//! interrupt from the timer can come in ([`Hart::quiet_steps`]); the
//! lines and the halt are loaded before each run, so the cap bounds how
//! late they are, and compiled steps count toward `CLOCK_STEPS`
//! (CONTEXT.md, #114 stage 5, PR 4).
//!
//! A thread of its own serves the devices that take time (CONTEXT.md,
//! #114 stage 3): it sleeps until the first thing due (a block command
//! or a send finishing, the link's next look, a hot-plug change, a hart
//! to start) and then, under the lock, moves the devices on to now,
//! makes the hot-plug changes due, starts the harts asked for and sets
//! the lines, so a hart sleeping in `wfi` for a device's interrupt is
//! woken. A hart's device access does the same catching up first, and
//! after it the part that needs no time (a buffer just armed takes a
//! frame that waits); it wakes the device thread only when the access
//! brought the next thing due forward. The devices' clock counts host
//! microseconds here, so their latency is parallel mode's own figures,
//! a fast drive's and a gigabit link's, not rounds mode's (`TimeBase`,
//! CONTEXT.md #192 PR 4). The link is looked at whenever a send
//! finishes, and besides that when it announces that frames wait
//! (`Link::wake_with`), or, for a link that does not announce, every
//! `POLL_ROUNDS` microseconds (#192).
//!
//! The first outcome recorded under the lock is the run's; recording it
//! halts every hart, and any device access after it acts as power-off.
//! A thread that panics records an outcome too, so the rest never wait
//! for it. Time is microseconds of the host's monotonic clock since the
//! run began.
//!
//! The command's `run --threads` (rust/cli/src/threads.rs) keeps the
//! console from its own thread through [`Parallel::run_with`].

mod port;
mod signals;

use std::any::Any;
use std::collections::BTreeMap;
use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering::{Acquire, Relaxed, Release};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::{self, JoinHandle, Thread};
use std::time::{Duration, Instant};

use detrytus_core::accel::Accelerator;
use detrytus_core::advance;
use detrytus_core::block::BLOCK_READ;
use detrytus_core::bus::Bus;
use detrytus_core::entropy::Entropy;
use detrytus_core::fpu::Fpu;
use detrytus_core::hart::{Hart, Stop};
use detrytus_core::harts::{self, MAX_HART, Start};
use detrytus_core::latency::TimeBase;
use detrytus_core::machine::{Hotplug, can_wake, hart_numbers, wake};
use detrytus_core::memory::{Epochs, Memory};
use detrytus_core::net::POLL_ROUNDS;
use detrytus_core::packed::PackedRam;
use detrytus_jit::{CodeStore, Jit};
use port::Port;
use signals::{DOORBELL, EXTERNAL, HALT, Signals};

/// Steps a hart takes between reads of the host clock: about 9 µs
/// interpreted, so a timer interrupt is late by at most that. Compiled
/// steps count too.
const CLOCK_STEPS: u64 = 256;

/// The most instructions one run of compiled code may take (survey
/// decision 10): the hart's lines and the halt are loaded only between
/// runs, so a doorbell, a device interrupt or a halt is late by at most
/// this many compiled steps, a few microseconds, about what
/// `CLOCK_STEPS` gives the interpreter (CONTEXT.md, #114 stage 5, PR 4,
/// measured).
const RUN_STEPS: u64 = 4096;

/// Instructions interpreted after the JIT declined, before it is asked
/// again, as in rounds mode (machine.rs's `DECLINED_STEPS`).
const DECLINED_STEPS: u32 = 8;

/// How long a hart in `wrs` sleeps before it looks at its word again,
/// in case a store cleared the epoch without waking it (platform.md,
/// Waiting).
const RECHECK: Duration = Duration::from_micros(50);

/// How long a hart's thread in `wrs` keeps looking at its word, its
/// lines and the halt before it parks (platform.md, Waiting). Measured
/// on trylobite's httpd at 6 harts (#201): 20 gave 1.11 to 1.17 times
/// the requests a second of parking at once; 5 gave less, and looking in
/// `wfi` too (at 5, 20 or 50) no more on the whole, for more host CPU.
const POLL_WRS: Duration = Duration::from_micros(20);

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
    /// none, so it ends here (the command exits 124, as for a step limit;
    /// CONTEXT.md, #114 stage 3).
    AllStopped,
    /// The host failed the machine: a thread panicked (an emulator bug)
    /// or could not be started.
    Host(String),
    /// The command stopped the run (`Tend::stop`): Ctrl-] on a live
    /// console.
    Stopped,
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
/// (CONTEXT.md, #114 stage 3), and how many of those ran compiled
/// (#114 stage 5, PR 5): a check that the JIT ran. Then how many blocks
/// its JIT compiled and how many compiled blocks it dropped, its own or
/// another hart's (#203), which show what a code write cost each hart.
#[derive(Clone, Debug)]
pub struct Report {
    pub ended: Ended,
    pub wall: Duration,
    pub instret: BTreeMap<i64, i64>,
    /// The same hart numbers as `instret`; all 0 without the JIT, as
    /// are the next two.
    pub compiled: BTreeMap<i64, i64>,
    /// `Jit::compiles`, summed over the hart number's lives.
    pub compiles: BTreeMap<i64, i64>,
    /// `Jit::drops`, likewise.
    pub drops: BTreeMap<i64, i64>,
}

/// One life of a hart, from its start to its stop or the halt.
struct Life {
    hart: i64,
    instret: i64,
    /// Of `instret`, the instructions compiled code ran.
    compiled: i64,
    /// Its JIT's blocks compiled, and compiled blocks dropped.
    compiles: i64,
    drops: i64,
}

impl Life {
    /// A life that ran nothing: a thread whose hart never started.
    fn none(hart: i64) -> Self {
        Life { hart, instret: 0, compiled: 0, compiles: 0, drops: 0 }
    }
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
    /// When the link is next looked at for frames, if it does not
    /// announce them.
    next_poll: i64,
    /// The link announces its frames (`Link::wake_with`), so it is never
    /// looked at on a schedule.
    announces: bool,
    /// Hot-plug changes still to come, by time (`Parallel::schedule`).
    schedule: Vec<(i64, Hotplug)>,
    /// Harts a CONTROL write started, for the device thread to give
    /// threads.
    starts: Vec<Start>,
    /// When the device thread wakes next, if nothing wakes it first;
    /// `i64::MAX` while it sleeps until woken.
    wake_at: i64,
}

impl Devices {
    /// Move the devices on to `now`, host microseconds (never back),
    /// looking at the link if it has announced frames (`ready`), if a
    /// send finishes (a frame may come straight back: loopback's, or a
    /// reply the link made as it took the frame), and, for a link that
    /// does not announce, every `POLL_ROUNDS` of them (CONTEXT.md, #114
    /// stage 3; #192): whether a block read or a frame landed in RAM.
    fn advance(&mut self, now: i64, ready: bool) -> bool {
        self.bus.now = self.bus.now.max(now);
        let sent = self.bus.net.done_at().is_some_and(|t| t <= self.bus.now);
        let due = !self.announces && self.bus.now >= self.next_poll;
        if due {
            self.next_poll = self.bus.now + POLL_ROUNDS;
        }
        let reading = self.bus.block.transfer.as_ref().is_some_and(|t| t.command == BLOCK_READ);
        let armed = self.bus.net.armed.is_some();
        self.bus.advance_devices(ready || sent || due);
        reading && self.bus.block.transfer.is_none() || armed && self.bus.net.armed.is_none()
    }

    /// The first time the device thread has something to do: a hart to
    /// start (at once), a block command or send finishing, the link's
    /// next scheduled look if a frame could come (a link that announces
    /// has none: its announcement wakes the thread), a hot-plug change.
    /// `i64::MAX` for nothing.
    fn next_event(&self) -> i64 {
        if !self.starts.is_empty() {
            return i64::MIN;
        }
        let net = &self.bus.net;
        let scheduled = net.link.as_ref().filter(|l| !self.announces && l.may_receive());
        let poll = scheduled.map(|_| self.next_poll);
        let plug = self.schedule.first().map(|&(t, _)| t);
        [poll, self.bus.block.done_at(), net.done_at(), plug]
            .into_iter()
            .flatten()
            .min()
            .unwrap_or(i64::MAX)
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
    /// The device thread, to wake. Set under the lock, read under it.
    device_thread: OnceLock<Thread>,
    /// The link has announced frames since the devices were last caught
    /// up (`Shared::listen`). Set by the link from any thread, without
    /// the lock; taken under it.
    link_ready: Arc<AtomicBool>,
    /// With the JIT, the store of compiled code every hart's JIT shares
    /// (`Parallel::use_jit`).
    jit: Option<Arc<CodeStore<Port>>>,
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
            if let Some(devices) = self.device_thread.get() {
                devices.unpark();
            }
            self.done.notify_all();
        }
    }

    /// Record an outcome, taking the lock.
    fn end(&self, ended: Ended) {
        let mut d = self.lock();
        self.record(&mut d, ended);
    }

    /// Bring the devices and the hot-plug schedule to `now`: what a device
    /// access sees first, and what the device thread does when it wakes.
    /// A block read or a frame put in RAM clears the epochs it wrote
    /// over, so it wakes the harts in `wrs` as a store does. Under the
    /// lock.
    fn catch_up(&self, d: &mut Devices, now: i64) {
        // Loaded first, so that the flag's cache line is written only
        // when the flag was set.
        let ready = self.link_ready.load(Relaxed) && self.link_ready.swap(false, Acquire);
        if d.advance(now, ready) {
            self.signals.cleared();
        }
        if d.schedule.first().is_some_and(|&(t, _)| t <= d.bus.now) {
            self.apply_hotplug(d);
        }
    }

    /// Make the hot-plug changes due by now, as `Machine::apply_hotplug`.
    /// A plug always leaves the hart's slot present: an absent hart
    /// arrives stopped, and one plugged in again while its removal waits
    /// stays, to be announced when it stops (#175). So every plug lists
    /// the hart for the stores that wake harts in `wrs`. Under the lock.
    fn apply_hotplug(&self, d: &mut Devices) {
        let due = d.schedule.partition_point(|&(t, _)| t <= d.bus.now);
        for (_, change) in d.schedule.drain(..due) {
            match change {
                Hotplug::Add(h) => {
                    d.bus.harts.add(h);
                    self.signals.list(h);
                }
                Hotplug::Remove(h) => {
                    d.bus.harts.request_removal(h);
                }
            }
        }
    }

    /// Wake the device thread if something is now due before it was to
    /// wake. Under the lock, which it reads its next wake under too, so
    /// no change is missed; its park keeps an unpark made before it.
    fn wake_devices(&self, d: &mut Devices) {
        let next = d.next_event();
        if next < d.wake_at {
            d.wake_at = next;
            if let Some(devices) = self.device_thread.get() {
                devices.unpark();
            }
        }
    }

    /// Ask the link to announce its frames (`Link::wake_with`): its
    /// `ready` sets `link_ready`, then unparks `devices`, the device
    /// thread, which looks at the link when it next catches up, as
    /// whoever catches up first does. Set before the unpark, and the
    /// unpark's token kept by a thread not yet parked, so no
    /// announcement is missed. A link that announces is looked at once
    /// at the start too, for frames that came before it had a `ready`
    /// to call. Under the lock, before the device thread first takes it,
    /// so it plans its first sleep knowing, and the lock orders the
    /// flag before the first catch-up. The link's own code runs here,
    /// outside any thread's `guarded`, so a panic in it is recorded here
    /// as `guarded` would: under the lock, which `guarded` would take.
    fn listen(&self, d: &mut Devices, devices: &Thread) {
        let (ready, devices) = (Arc::clone(&self.link_ready), devices.clone());
        let Some(link) = &mut d.bus.net.link else {
            return;
        };
        let asked = panic::catch_unwind(AssertUnwindSafe(|| {
            link.wake_with(Arc::new(move || {
                ready.store(true, Release);
                devices.unpark();
            }))
        }));
        match asked {
            Ok(announces) => d.announces = announces,
            Err(panic) => self.record(d, Ended::Host(panicked("the link", &panic))),
        }
        if d.announces {
            self.link_ready.store(true, Relaxed);
        }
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
        let thread = thread::Builder::new().name(format!("hart {h}")).spawn(move || {
            let life = guarded(&shared, &format!("hart {h}'s thread"), || live(&shared, hart, fpu));
            life.unwrap_or(Life::none(h))
        });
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

/// Run `work` on this thread, `who`, recording an outcome if it panics,
/// so the other threads and the run never wait for one that is gone:
/// the panic is returned then.
fn guarded<T>(shared: &Shared, who: &str, work: impl FnOnce() -> T) -> thread::Result<T> {
    panic::catch_unwind(AssertUnwindSafe(work))
        .inspect_err(|panic| shared.end(Ended::Host(panicked(who, panic))))
}

/// What a run that `who`'s panic ended says: who, and the panic's
/// message if it has one.
fn panicked(who: &str, panic: &Box<dyn Any + Send>) -> String {
    let what = panic
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_default();
    format!("{who} panicked: {what}")
}

/// The device thread: sleep until the first thing due, then bring the
/// devices to now, start the harts asked for and set the lines, until
/// the machine halts. It never waits for another thread under the lock
/// (a spawn does not wait), so no thread can wait for it there.
fn serve(shared: &Arc<Shared>) {
    loop {
        let wait = {
            let mut d = shared.lock();
            if d.ended.is_some() {
                return;
            }
            let now = shared.now();
            shared.catch_up(&mut d, now);
            for start in std::mem::take(&mut d.starts) {
                if d.ended.is_none() {
                    shared.start(&mut d, start);
                }
            }
            shared.publish(&d);
            d.wake_at = d.next_event();
            (d.wake_at != i64::MAX).then(|| Duration::from_micros((d.wake_at - now).max(0) as u64))
        };
        match wait {
            Some(wait) => thread::park_timeout(wait),
            None => thread::park(),
        }
    }
}

/// Step `hart` until it stops itself, the program stops it, or the
/// machine halts: with the JIT, compiled where its code is hot.
fn live(shared: &Arc<Shared>, mut hart: Hart, fpu: Fpu) -> Life {
    let h = hart.context().hart();
    let mut port = Port::new(Arc::clone(shared), fpu);
    // Made on this thread: the lookaside is this life's alone, the code
    // in the store every hart's.
    let mut jit = shared.jit.as_ref().map(|store| Jit::sharing(Arc::clone(store)));
    // Steps since the clock was read, and steps to interpret before the
    // JIT is asked again.
    let (mut steps, mut declined): (u64, u32) = (0, 0);
    // Instructions compiled code ran: the JIT's own count of each run,
    // summed once a run, for the report.
    let mut compiled: u64 = 0;
    loop {
        let bits = shared.signals.bits(h);
        if bits & HALT != 0 {
            break;
        }
        hart.set_lines(bits & DOORBELL != 0, bits & EXTERNAL != 0);
        if steps >= CLOCK_STEPS {
            hart.time = shared.now();
            steps = 0;
        }
        if let Some(jit) = &mut jit
            && declined == 0
        {
            let budget = hart.quiet_steps().min(RUN_STEPS);
            if budget > 1 {
                let ran = jit.run(&mut hart, &mut port, budget);
                if ran > 0 {
                    hart.retire(ran);
                    steps += ran;
                    compiled += ran;
                    continue;
                }
                declined = DECLINED_STEPS;
            }
        }
        declined = declined.saturating_sub(1);
        steps += 1;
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
    let (compiles, drops) = jit.map_or((0, 0), |jit| (jit.compiles(), jit.drops()));
    Life {
        hart: h,
        instret: hart.instret,
        compiled: compiled as i64,
        compiles: compiles as i64,
        drops: drops as i64,
    }
}

/// Sleep while the hart waits in `wfi` or `wrs`, until something wakes
/// it (`can_wake`): false if the machine halted instead.
fn sleep(shared: &Shared, hart: &mut Hart, port: &Port) -> bool {
    let poll = poll_for(hart);
    sleep_with(shared, hart, port, poll, |wait| match wait {
        Some(wait) => thread::park_timeout(wait),
        None => thread::park(),
    })
}

/// How long a waiting hart's thread looks again before it parks. A
/// `wrs` most often waits on a lock another hart holds for a few
/// microseconds, where a park costs a host wake of tens (#201); a `wfi`
/// most often waits far longer, so looking would only spend a host core.
fn poll_for(hart: &Hart) -> Duration {
    if hart.watching() { POLL_WRS } else { Duration::ZERO }
}

/// `sleep`, looking again for `poll` before the thread parks, and
/// parking by `park` (with how long at most, or None for no bound).
fn sleep_with(
    shared: &Shared,
    hart: &mut Hart,
    port: &Port,
    poll: Duration,
    mut park: impl FnMut(Option<Duration>),
) -> bool {
    let h = hart.context().hart();
    let parks_at = Instant::now() + poll;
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
        if Instant::now() < parks_at {
            std::hint::spin_loop();
            continue;
        }
        // A deadline is only ever set while watching.
        let due = hart.timer_deadline().into_iter().chain(hart.deadline()).min();
        let wait = due.map(|t| Duration::from_micros((t - hart.time).max(1) as u64));
        if hart.watching() {
            let wait = wait.map_or(RECHECK, |w| w.min(RECHECK));
            let held = || port.holds_reservation(hart.context());
            shared.signals.watch(h, held, || park(Some(wait)));
        } else {
            park(wait);
        }
    }
}

/// A machine whose harts run on host threads, on `PackedRam`.
pub struct Parallel {
    shared: Arc<Shared>,
    seed: u32,
    /// Hart 0 reads `entropy` from the host (`use_host_entropy`).
    host_entropy: bool,
}

impl Parallel {
    /// A machine with `n` harts present (1 to 729), numbered outward from
    /// 0, and `ram_pages` pages of RAM; hart 0 runs and the others wait to
    /// be started. `seed` seeds the entropy CSR as `Machine::with_ram`'s.
    pub fn new(ram_pages: i64, seed: u32, n: i64) -> Self {
        assert!((1..=harts::HARTS).contains(&n), "a machine has 1 to 729 harts");
        let present = hart_numbers(n);
        let ram = Arc::new(PackedRam::new(ram_pages));
        let mut bus = Bus::with_ram(ram_pages, &present, Arc::clone(&ram));
        // The devices' clock counts host microseconds here, so
        // `realistic` means parallel mode's figures (#192 PR 4).
        bus.time_base = TimeBase::Microseconds;
        let devices = Devices {
            bus,
            ended: None,
            epochs: vec![Epochs::first_life(); harts::HARTS as usize],
            fpus: BTreeMap::new(),
            seeds: Entropy::new(seed.wrapping_add(1)),
            lives: Vec::new(),
            next_poll: 0,
            announces: false,
            schedule: Vec::new(),
            starts: Vec::new(),
            wake_at: i64::MAX,
        };
        let shared = Shared {
            devices: Mutex::new(devices),
            done: Condvar::new(),
            signals: Signals::new(&present),
            ram,
            start: OnceLock::new(),
            device_thread: OnceLock::new(),
            link_ready: Arc::new(AtomicBool::new(false)),
            jit: None,
        };
        Parallel { shared: Arc::new(shared), seed, host_entropy: false }
    }

    /// The devices, before the run or after it.
    fn devices(&mut self) -> &mut Devices {
        let shared = Arc::get_mut(&mut self.shared).expect("no hart thread is running");
        shared.devices.get_mut().unwrap_or_else(PoisonError::into_inner)
    }

    /// The machine's bus, before the run or after it: to load a program,
    /// give it a disk, read the console.
    pub fn bus(&mut self) -> &mut Bus<Arc<PackedRam>> {
        &mut self.devices().bus
    }

    /// Read the `entropy` CSR from the host's random source on every
    /// hart, rather than the seeded stream, as `Machine::use_host_entropy`.
    /// Before the run.
    pub fn use_host_entropy(&mut self) {
        self.devices().seeds = Entropy::host();
        self.host_entropy = true;
    }

    /// Run hot code compiled: each hart's thread with a JIT of its own
    /// (`detrytus_jit::Jit`), all of them on one store of compiled code,
    /// compiling code once it has been asked for `hot` times
    /// (`detrytus_jit::HOT` as the JIT has it, 1 for at once in tests).
    /// Without this every instruction is interpreted. Before the run.
    pub fn use_jit(&mut self, hot: u32) {
        let store = Arc::new(CodeStore::new(hot));
        Arc::get_mut(&mut self.shared).expect("no hart thread is running").jit = Some(store);
    }

    /// Plug a hart in, or ask for one to go, when the clock reaches
    /// `time` microseconds, as `Machine::schedule` in rounds. Hart 0
    /// cannot be removed. Before the run.
    pub fn schedule(&mut self, time: i64, change: Hotplug) -> Result<(), String> {
        let h = match change {
            Hotplug::Add(h) | Hotplug::Remove(h) => h,
        };
        if !harts::valid(h) {
            return Err(format!("no hart {h}: harts are numbered -364 to 364"));
        }
        if change == Hotplug::Remove(0) {
            return Err("hart 0 cannot be removed".into());
        }
        let schedule = &mut self.devices().schedule;
        let at = schedule.partition_point(|(t, _)| *t <= time);
        schedule.insert(at, (time, change));
        Ok(())
    }

    /// Run until the program powers off, a hart stops with a trap or
    /// something not implemented, every hart has stopped, or a thread
    /// fails; then join every thread. A machine runs once.
    pub fn run(&mut self) -> Report {
        self.run_with(|_| ())
    }

    /// Run as `run`, calling `main` on this thread once the harts and the
    /// device thread are under way: the command keeps the console from
    /// there (`Tend`). The run ends when the outcome is recorded and
    /// `main` has returned. If `main` panics, the run ends with
    /// `Ended::Host` as for any thread's panic, and the panic goes on up
    /// once every thread of the machine has been joined.
    pub fn run_with(&mut self, main: impl FnOnce(&Tend)) -> Report {
        let shared = &self.shared;
        let start = Instant::now();
        assert!(shared.start.set(start).is_ok(), "a machine runs once");
        let devices = {
            let mut d = shared.lock();
            let mut hart = Hart::new(self.seed);
            if self.host_entropy {
                hart.use_host_entropy();
            }
            shared.spawn(&mut d, hart, Fpu::default());
            let serving = Arc::clone(shared);
            let devices = thread::Builder::new().name("devices".into()).spawn(move || {
                let _ = guarded(&serving, "the device thread", || serve(&serving));
            });
            match devices {
                Ok(devices) => {
                    shared.listen(&mut d, devices.thread());
                    let _ = shared.device_thread.set(devices.thread().clone());
                    Some(devices)
                }
                Err(e) => {
                    shared.record(&mut d, Ended::Host(format!("no device thread: {e}")));
                    None
                }
            }
        };
        // A panic here ends the run as any thread's does, so the
        // machine's threads are joined before it goes on up.
        let commanded = guarded(shared, "the command's thread", || main(&Tend { shared }));
        let ended = {
            let mut d = shared.lock();
            // A loop, not `wait_while`: a wait that returns poisoned is
            // taken as it is, and the check must run again after it.
            while d.ended.is_none() {
                d = shared.done.wait(d).unwrap_or_else(PoisonError::into_inner);
            }
            d.ended.clone().expect("waited for it")
        };
        // Never joined under the lock: a thread may be waiting for it.
        // The device thread first: once it has gone, no hart is started.
        if let Some(devices) = devices {
            devices.join().expect("the device thread's panic is caught");
        }
        let lives = std::mem::take(&mut shared.lock().lives);
        let (mut instret, mut compiled) = (BTreeMap::new(), BTreeMap::new());
        let (mut compiles, mut drops) = (BTreeMap::new(), BTreeMap::new());
        for life in lives {
            // `guarded` returns even from a panic.
            let life = life.join().expect("a hart thread's panic is caught");
            *instret.entry(life.hart).or_insert(0) += life.instret;
            *compiled.entry(life.hart).or_insert(0) += life.compiled;
            *compiles.entry(life.hart).or_insert(0) += life.compiles;
            *drops.entry(life.hart).or_insert(0) += life.drops;
        }
        if let Err(panic) = commanded {
            panic::resume_unwind(panic);
        }
        Report { ended, wall: start.elapsed(), instret, compiled, compiles, drops }
    }
}

/// What the thread that runs the machine may do while it runs
/// (`Parallel::run_with`): the command's console.
pub struct Tend<'a> {
    shared: &'a Arc<Shared>,
}

impl Tend<'_> {
    /// Wait until the run has ended, or `timeout` has passed: whether it
    /// has ended.
    pub fn wait(&self, timeout: Duration) -> bool {
        let d = self.shared.lock();
        let (d, _) = self
            .shared
            .done
            .wait_timeout_while(d, timeout, |d| d.ended.is_none())
            .unwrap_or_else(PoisonError::into_inner);
        d.ended.is_some()
    }

    /// End the run as stopped (`Ended::Stopped`), unless it has ended.
    pub fn stop(&self) {
        self.shared.end(Ended::Stopped);
    }

    /// Call `f` with the machine's bus under the devices' lock, as a
    /// hart's device access is made: the devices brought to now before
    /// and after (a buffer `f` arms takes a frame that waits), then the
    /// harts' lines set as `f` left the devices (console input raises
    /// one), and the device thread woken if `f` brought its next wake
    /// forward. None, and `f` not called, once the run has ended.
    pub fn devices<T>(&self, f: impl FnOnce(&mut Bus<Arc<PackedRam>>) -> T) -> Option<T> {
        let shared = self.shared;
        let mut guard = shared.lock();
        let d: &mut Devices = &mut guard;
        if d.ended.is_some() {
            return None;
        }
        let now = shared.now();
        shared.catch_up(d, now);
        let result = f(&mut d.bus);
        shared.catch_up(d, now);
        d.starts.extend(d.bus.harts.take_starts());
        shared.publish(d);
        shared.wake_devices(d);
        Some(result)
    }
}

#[cfg(test)]
mod tests;
