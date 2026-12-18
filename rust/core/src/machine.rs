//! The emulated platform: a bus with its devices and the harts, run in
//! lock step (docs/platform.md, Time).
//!
//! Each step is a round: the clock advances by one, then every running
//! hart takes one step, in hart-number order. A hart waiting in `wfi`
//! sits a round out until an interrupt is pending for it; when every
//! running hart is waiting, the clock skips ahead to the earliest moment
//! one could wake. With one hart this is exactly the single-hart
//! machine: one instruction per step, and `wfi` skipping to the timer.

use std::collections::BTreeMap;

use crate::accel::Accelerator;
use crate::bus::Bus;
use crate::entropy::Entropy;
use crate::hart::{Event, Hart, Stop};
use crate::harts::{self, RUNNING};
use crate::image::Segment;
use crate::memory::Memory;
use crate::privileged::{advance, reached};
use crate::ram::{Ram, TryteRam};

/// How a run ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The program powered off. `steps` counts the step that did it.
    Exit { code: i64, steps: u64 },
    /// Still running after the step limit.
    StepLimit,
    /// A trap reached a ring with no handler, on hart `hart`.
    Unhandled { hart: i64, cause: i64, tval: i64, pc: i64, ring: i64 },
    /// The program needed something this core does not implement yet.
    Unsupported(String),
}

/// What an idle machine waits for in real time (`Machine::set_real_time`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Idle {
    /// A timer compare, a `wrs` deadline, a hot-plug change or the
    /// link's next look: the clock may pass up to this time
    /// (`Machine::pass_idle`), and the round after it wakes a hart.
    Until(i64),
    /// Nothing inside the machine: only a frame the link announces, or
    /// a key, can wake a hart.
    Outside,
}

/// A hot-plug change the platform makes at a set time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hotplug {
    Add(i64),
    Remove(i64),
}

/// The machine, on RAM laid out as `R`: rounds mode's [`TryteRam`] unless
/// named.
pub struct Machine<R: Ram = TryteRam> {
    pub bus: Bus<R>,
    /// Every hart that has run, by number, including stopped ones, whose
    /// last state stays here for tools to read.
    harts: BTreeMap<i64, Hart>,
    /// The shared clock.
    pub time: i64,
    /// Seeds the entropy source of each hart started after reset.
    seeds: Entropy,
    /// Hot-plug changes still to come, by time.
    schedule: Vec<(i64, Hotplug)>,
    /// The harts to step this round, kept to save allocating each step.
    order: Vec<i64>,
    /// Set when every running hart waited with nothing to wake one.
    stalled: bool,
    /// The most ticks one skip over idle time may move the clock (see
    /// `set_pace`); None to skip to the next wake-up at once.
    pace: Option<i64>,
    /// Set when a skip stopped at that limit, short of the wake-up.
    paced: bool,
    /// Idle time is waited for in real time by the caller rather than
    /// skipped (`set_real_time`).
    real_time: bool,
    /// What the machine waits for, while every hart waits in real time.
    idle: Option<Idle>,
    /// The caller passed idle time up to what the machine waited for
    /// (`pass_idle`): the next round is the wake-up, with no skip.
    passed: bool,
    /// Compiled code, if a compiler is attached (`set_accelerator`).
    accel: Option<Box<dyn Accelerator<Bus<R>>>>,
    /// Ticks skipped since the last skip stopped at the limit: short
    /// skips add up to a paced one, so a link polled every few ticks is
    /// paced too.
    skipped: i64,
    /// Each hart number's count of fresh reservation epochs
    /// (`Context::epochs`, packed.rs), as its hart last left it: kept
    /// when a hart stops or is unplugged and given back when one starts,
    /// so that a hart started again does not make its epochs over from
    /// the first and revive a reservation a store broke (#114).
    epochs: Vec<u32>,
}

/// How many instructions the interpreter runs after the accelerator
/// declines one, before asking it again.
const DECLINED_STEPS: u32 = 8;

/// Whether a hart, waiting, may run: an interrupt pending and enabled
/// ends `wfi` and `wrs`; a lost reservation or a deadline reached also
/// ends `wrs`.
/// For detrytus-parallel too, not a stable interface.
#[doc(hidden)]
pub fn can_wake(hart: &Hart, bus: &impl Memory) -> bool {
    hart.wakeable()
        || hart.watching
            && (!bus.holds_reservation(&hart.context)
                || hart.deadline.is_some_and(|d| reached(hart.time, d)))
}

/// Stop waiting, as the hart runs again.
/// For detrytus-parallel too, not a stable interface.
#[doc(hidden)]
pub fn wake(hart: &mut Hart) {
    hart.waiting = false;
    hart.watching = false;
    hart.deadline = None;
}

/// The first `n` hart numbers outward from 0: 0, −1, +1, −2, +2, ...
pub fn hart_numbers(n: i64) -> Vec<i64> {
    (0..n).map(|i| if i % 2 == 1 { -(i + 1) / 2 } else { i / 2 }).collect()
}

impl Machine {
    /// A machine with one hart and `ram_pages` pages of RAM; `seed`
    /// seeds the entropy CSR.
    pub fn new(ram_pages: i64, seed: u32) -> Self {
        Self::with_harts(ram_pages, seed, 1)
    }

    /// A machine with `n` harts present (1 to 729), numbered outward
    /// from 0. Hart 0 runs; the others wait to be started.
    pub fn with_harts(ram_pages: i64, seed: u32, n: i64) -> Self {
        Self::with_ram(ram_pages, seed, n, TryteRam::default())
    }
}

impl<R: Ram> Machine<R> {
    /// As `with_harts`, on `ram`, which holds the boot page and
    /// `ram_pages` pages of RAM (`Bus::with_ram`).
    pub fn with_ram(ram_pages: i64, seed: u32, n: i64, ram: R) -> Self {
        assert!((1..=harts::HARTS).contains(&n), "a machine has 1 to 729 harts");
        let mut harts = BTreeMap::new();
        harts.insert(0, Hart::new(seed));
        Machine {
            bus: Bus::with_ram(ram_pages, &hart_numbers(n), ram),
            harts,
            time: 0,
            seeds: Entropy::new(seed.wrapping_add(1)),
            schedule: Vec::new(),
            order: Vec::new(),
            stalled: false,
            pace: None,
            paced: false,
            real_time: false,
            idle: None,
            passed: false,
            accel: None,
            skipped: 0,
            epochs: vec![0; harts::HARTS as usize],
        }
    }

    /// Read the `entropy` CSR from the host's random source on every
    /// hart, now and as they start, rather than the seeded stream: for
    /// programs that make keys (entropy.rs).
    pub fn use_host_entropy(&mut self) {
        self.seeds = Entropy::host();
        for hart in self.harts.values_mut() {
            hart.entropy = Entropy::host();
        }
    }

    pub fn load(&mut self, segments: &[Segment]) {
        for s in segments {
            for (addr, &tryte) in (s.start..).zip(&s.trytes) {
                self.bus.poke(addr, tryte);
            }
        }
    }

    /// Hart `h`, if it has ever run.
    pub fn hart(&self, h: i64) -> Option<&Hart> {
        self.harts.get(&h)
    }

    pub fn hart_mut(&mut self, h: i64) -> Option<&mut Hart> {
        self.harts.get_mut(&h)
    }

    /// Hart 0, which is always there.
    pub fn boot_hart(&self) -> &Hart {
        &self.harts[&0]
    }

    pub fn boot_hart_mut(&mut self) -> &mut Hart {
        self.harts.get_mut(&0).unwrap()
    }

    /// Where addr points for hart `h`'s current ring, without side
    /// effects (see [`Hart::probe`]); None if unmapped or no such hart.
    pub fn probe(&mut self, h: i64, addr: i64) -> Option<i64> {
        self.harts.get(&h)?.probe(&mut self.bus, addr)
    }

    /// Every hart that has run, in number order.
    pub fn harts(&self) -> impl Iterator<Item = (i64, &Hart)> {
        self.harts.iter().map(|(&h, hart)| (h, hart))
    }

    /// Record events on every hart, present and future, or stop.
    pub fn record_events(&mut self, on: bool) {
        for hart in self.harts.values_mut() {
            hart.events = on.then(Vec::new);
        }
    }

    /// The events each hart recorded since the last call, by hart.
    pub fn take_events(&mut self) -> Vec<(i64, Event)> {
        let mut out = Vec::new();
        for (&h, hart) in &mut self.harts {
            if let Some(events) = &mut hart.events {
                out.extend(events.drain(..).map(|e| (h, e)));
            }
        }
        out
    }

    /// Run compiled code where it can stand in for the interpreter
    /// (accel.rs), or with None, interpret everything.
    pub fn set_accelerator(&mut self, accel: Option<Box<dyn Accelerator<Bus<R>>>>) {
        self.accel = accel;
    }

    /// Plug a hart in, or ask for one to go, when the clock reaches
    /// `time`. Hart 0 cannot be removed.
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
        let at = self.schedule.partition_point(|(t, _)| *t <= time);
        self.schedule.insert(at, (time, change));
        Ok(())
    }

    /// The harts that will run an instruction in the next step, after
    /// any time skip that step would make: for a debugger to check its
    /// breakpoints against before stepping.
    pub fn prepare_round(&mut self) -> Vec<i64> {
        let order = self.bus.harts.running().to_vec();
        if order.iter().all(|h| self.harts[h].waiting) {
            self.skip_idle_time(&order);
        }
        let time = advance(self.time, 1);
        order
            .into_iter()
            .filter(|&h| {
                let hart = self.harts.get_mut(&h).unwrap();
                let now = std::mem::replace(&mut hart.time, time);
                let runs = !hart.waiting || can_wake(hart, &self.bus);
                hart.time = now;
                runs
            })
            .collect()
    }

    /// Run until the program powers off, stops, or reaches `max_steps`.
    pub fn run(&mut self, max_steps: u64) -> Outcome {
        let mut steps = 0;
        while steps < max_steps {
            steps += 1;
            if let Some(outcome) = self.round(steps) {
                return outcome;
            }
            let (done, outcome) = self.fast_rounds(steps, max_steps - steps);
            steps += done;
            if let Some(outcome) = outcome {
                return outcome;
            }
        }
        Outcome::StepLimit
    }

    /// Run rounds in a tight loop while they need none of a round's
    /// bookkeeping: one hart running and not waiting, the others waiting
    /// with nothing to wake them (`lone_runner`), no events recorded by
    /// the runner, and no device, hot-plug change, waiting hart's timer or
    /// `wrs` deadline due. Each is still one round, one tick and one
    /// instruction, exactly as `round` would run it; the loop only skips
    /// work that would change nothing, as a hart that cannot wake sits a
    /// round out. It stops
    /// after an instruction that touched a device page, broke another
    /// hart's reservation (which may end a `wrs`) or began a wait, and
    /// finishes that round as `run_harts` would, so a hart after the
    /// runner wakes in the round that woke it. Returns the rounds run, and
    /// the outcome if the program stopped (counted from `steps`, the
    /// rounds already run).
    ///
    /// Called right after a round, whose end left every hart's interrupt
    /// lines current.
    fn fast_rounds(&mut self, steps: u64, max: u64) -> (u64, Option<Outcome>) {
        let Some((h, wake)) = self.lone_runner() else { return (0, None) };
        let plug = self.schedule.first().map_or(i64::MAX, |(t, _)| *t);
        let until = self.bus.next_event(self.time).min(plug).min(wake);
        if max == 0 || reached(advance(self.time, 1), until) {
            return (0, None);
        }
        let hart = self.harts.get_mut(&h).unwrap();
        let mut order = std::mem::take(&mut self.order);
        order.clear();
        order.extend_from_slice(self.bus.harts.running());
        let mut done = 0;
        hart.context.touched_device = false;
        let broken = hart.context.broken;
        // Instructions to interpret before asking the accelerator again,
        // after it declined.
        let mut declined = 0;
        while done < max && !reached(advance(self.time, 1), until) {
            if let Some(accel) = &mut self.accel
                && declined == 0
            {
                let budget =
                    (max - done).min((until - 1 - self.time) as u64).min(hart.quiet_steps());
                if budget > 1 {
                    let ran = accel.run(hart, &mut self.bus, budget);
                    if ran > 0 {
                        self.time = advance(self.time, ran as i64);
                        self.bus.now = self.time;
                        hart.time = self.time;
                        hart.retire(ran);
                        done += ran;
                        if hart.context.touched_device || hart.context.broken != broken {
                            break;
                        }
                        continue;
                    }
                    declined = DECLINED_STEPS;
                }
            }
            declined = declined.saturating_sub(1);
            self.time = advance(self.time, 1);
            self.bus.now = self.time;
            hart.time = self.time;
            done += 1;
            if let Err(stop) = R::step(hart, &mut self.bus) {
                self.sat_out(&order, h);
                self.order = order;
                return (done, Some(Self::outcome(h, stop, steps + done)));
            }
            if hart.context.touched_device || hart.context.broken != broken || hart.waiting {
                break;
            }
        }
        // The rest of the last round, as `run_harts` runs it: a hart after
        // this one may wake to what its last step did.
        self.sat_out(&order, h);
        self.start_and_stop();
        let after = order.partition_point(|&w| w <= h);
        let outcome = order[after..].iter().find_map(|&w| self.run_hart(w, steps + done));
        if outcome.is_none() {
            self.end_round();
        }
        self.order = order;
        (done, outcome)
    }

    /// The hart a batch of rounds can run: the one running hart that is
    /// not waiting, while every other running hart waits with nothing to
    /// wake it now; with the first time one of them could wake on its
    /// own, by its timer or its `wrs` deadline (i64::MAX if none can).
    /// None if the runner records events, which compiled code would not.
    /// A hart in `wrs` also wakes when its reservation breaks, which ends
    /// the batch (`fast_rounds`).
    fn lone_runner(&self) -> Option<(i64, i64)> {
        let mut runner = None;
        let mut wake = i64::MAX;
        for &h in self.bus.harts.running() {
            let hart = &self.harts[&h];
            if !hart.waiting {
                if runner.replace(h).is_some() || hart.events.is_some() {
                    return None;
                }
            } else if can_wake(hart, &self.bus) {
                return None;
            } else {
                // A deadline is only ever set while watching.
                let first = hart.timer_deadline().into_iter().chain(hart.deadline).min();
                wake = wake.min(first.unwrap_or(i64::MAX));
            }
        }
        Some((runner?, wake))
    }

    /// The other harts' clocks after a batch whose last round reached
    /// hart `h`'s turn: a hart's clock is set as its turn comes round,
    /// even one it sits out, so those before `h` (in number order) have
    /// the last round's time, and those after it the round before's.
    fn sat_out(&mut self, order: &[i64], h: i64) {
        for &w in order.iter().filter(|&&w| w != h) {
            self.harts.get_mut(&w).unwrap().time = if w < h { self.time } else { self.time - 1 };
        }
    }

    /// Whether, since the last call, every running hart has waited with
    /// nothing inside the machine to wake one (no timer set, no block
    /// command or send in flight, no frame that could arrive, no hot-plug
    /// change due): only the world outside,
    /// such as console input, could. A live console uses this to sleep
    /// until something is typed rather than spin. In real time, a link
    /// that announces its frames makes this `Idle::Outside` instead, and
    /// the harts keep waiting.
    pub fn take_stalled(&mut self) -> bool {
        std::mem::take(&mut self.stalled)
    }

    /// Limit each skip over idle time (when every hart waits for a timer,
    /// a `wrs` deadline, a hot-plug change or the disk) to `ticks`, so
    /// that a caller pacing the clock against real time, as a live
    /// console does, can wait between skips (`take_paced`). None, the
    /// default, skips to the wake-up at once.
    pub fn set_pace(&mut self, ticks: Option<i64>) {
        self.pace = ticks;
    }

    /// Whether, since the last call, a skip over idle time stopped at the
    /// pace limit (`set_pace`), short of the wake-up it was moving to.
    pub fn take_paced(&mut self) -> bool {
        std::mem::take(&mut self.paced)
    }

    /// Wait over idle time in real time, as a live console does: when
    /// every hart waits for a timer compare, a `wrs` deadline, a hot-plug
    /// change or a frame from outside, the clock does not move and the
    /// chunk ends (`run_until_stalled`); the caller waits for it, then
    /// says how long it waited (`pass_idle`). The machine's own work (a
    /// block command, a send) is still skipped to at once, and so is
    /// whatever falls due before it ends (a timer, a deadline, a hot-plug
    /// change, a look at the link). Takes the place of `set_pace`.
    pub fn set_real_time(&mut self, on: bool) {
        self.real_time = on;
    }

    /// What the machine waits for, if every hart waits in real time
    /// (`set_real_time`).
    pub fn idle(&self) -> Option<Idle> {
        self.idle
    }

    /// The caller waited `ticks` of real time for an idle machine
    /// (`idle`): move the clock on that far, but no further than it was
    /// waiting for, so a timer waited for is never early by more than the
    /// tick each idle round counts. Nothing if not idle.
    pub fn pass_idle(&mut self, ticks: i64) {
        let room = match self.idle.take() {
            None => return,
            Some(Idle::Until(t)) => (t - self.time).max(0),
            Some(Idle::Outside) => i64::MAX,
        };
        self.time = advance(self.time, ticks.clamp(0, room));
        // At the wake-up the next round must run as an unpaced skip's
        // would: skipping again there would find the deadline reached
        // and take the machine for stalled.
        self.passed = ticks >= room;
    }

    /// As `run`, but stop early, with `StepLimit`, once the machine stalls
    /// (`take_stalled`), a skip is paced (`take_paced`) or every hart
    /// waits in real time (`idle`); also gives the steps taken.
    pub fn run_until_stalled(&mut self, max_steps: u64) -> (Outcome, u64) {
        let mut steps = 0;
        while steps < max_steps {
            steps += 1;
            if let Some(outcome) = self.round(steps) {
                return (outcome, steps);
            }
            if self.stalled || self.paced || self.idle.is_some() {
                return (Outcome::StepLimit, steps);
            }
            // A fast round never skips idle time, so it neither stalls
            // nor paces.
            let (done, outcome) = self.fast_rounds(steps, max_steps - steps);
            steps += done;
            if let Some(outcome) = outcome {
                return (outcome, steps);
            }
        }
        (Outcome::StepLimit, max_steps)
    }

    /// One step (a round): None while the machine keeps running. A
    /// power-off counts this one step.
    pub fn step(&mut self) -> Option<Outcome> {
        self.round(1)
    }

    fn round(&mut self, steps: u64) -> Option<Outcome> {
        // Harts started during the round first run in the next one.
        let mut order = std::mem::take(&mut self.order);
        order.clear();
        order.extend_from_slice(self.bus.harts.running());
        let passed = std::mem::take(&mut self.passed);
        if !passed && order.iter().all(|h| self.harts[h].waiting) {
            self.skip_idle_time(&order);
        }
        self.time = advance(self.time, 1);
        self.bus.now = self.time;
        self.bus.advance();
        if self.schedule.first().is_some_and(|(t, _)| *t <= self.time) {
            self.apply_hotplug();
        }
        let outcome = self.run_harts(&order, steps);
        // The wait was decided before this round's devices, hot-plug
        // changes and harts: a key fed between chunks, or a plug due this
        // round, can wake a hart here, and the hart it woke may since have
        // stopped and gone, or waited again with its wake still pending.
        // So the machine is idle only if every hart running now still
        // waits with nothing to wake it.
        if self.idle.is_some()
            && !self.bus.harts.running().iter().all(|h| {
                self.harts.get(h).is_some_and(|hart| hart.waiting && !can_wake(hart, &self.bus))
            })
        {
            self.idle = None;
        }
        self.order = order;
        outcome
    }

    fn run_harts(&mut self, order: &[i64], steps: u64) -> Option<Outcome> {
        for &h in order {
            if let Some(outcome) = self.run_hart(h, steps) {
                return Some(outcome);
            }
        }
        self.end_round();
        None
    }

    /// Hart `h`'s turn in a round: one step, unless it stopped earlier in
    /// the round or waits with nothing to wake it.
    fn run_hart(&mut self, h: i64, steps: u64) -> Option<Outcome> {
        if self.bus.harts.state(h) != RUNNING {
            return None; // stopped earlier in this round
        }
        let hart = self.harts.get_mut(&h).unwrap();
        hart.time = self.time;
        hart.doorbell = self.bus.harts.doorbell(h);
        hart.external = self.bus.external_pending(h);
        if hart.waiting && !can_wake(hart, &self.bus) {
            return None;
        }
        wake(hart);
        if let Err(stop) = R::step(hart, &mut self.bus) {
            return Some(Self::outcome(h, stop, steps));
        }
        self.start_and_stop();
        None
    }

    /// After the last hart's turn: every hart's interrupt lines as the
    /// round left them, for tools and the next round.
    fn end_round(&mut self) {
        for (&h, hart) in &mut self.harts {
            hart.doorbell = self.bus.harts.doorbell(h);
            hart.external = self.bus.external_pending(h);
        }
    }

    /// When every running hart waits, move the clock to just before the
    /// first thing that could wake one: a timer, a hot-plug change, a
    /// block command or a send finishing, or the link being looked at for
    /// a frame that could arrive. If nothing could, wake them all, as `wfi` is allowed to return early.
    /// In real time (`set_real_time`) the machine's own work is skipped
    /// to, and whatever falls due before it ends: for the rest the clock
    /// stays, and the machine says what it waits for (`idle`), a frame
    /// from a link that announces its frames included, rather than waking
    /// the harts.
    /// (Stopped harts never wait: a hart is replaced when it starts.)
    fn skip_idle_time(&mut self, running: &[i64]) {
        let bus = &self.bus;
        let waiting: Vec<(i64, &mut Hart)> = self
            .harts
            .iter_mut()
            .filter(|(h, _)| running.contains(h))
            .map(|(&h, hart)| (h, hart))
            .collect();
        if !waiting.iter().all(|(_, hart)| hart.waiting)
            || waiting.iter().any(|(_, hart)| can_wake(hart, bus))
        {
            return;
        }
        let now = self.time;
        let timers = waiting.iter().filter_map(|(_, hart)| hart.timer_deadline());
        let deadlines =
            waiting.iter().filter_map(|(_, hart)| hart.deadline).filter(|&d| !reached(now, d));
        let plugs = self.schedule.iter().map(|(t, _)| t - 1).filter(|&t| t > now);
        let net = self.bus.net_wake(now);
        if net == Some(now) {
            return; // the next round moves a frame
        }
        // The disk and a send are the machine's own work: they finish when
        // they finish, with no real time to wait for, so skipping to them
        // is never paced, nor are the link's poll rounds on the way. A live
        // console paces only what the program asked to wait for, and the
        // outside world when nothing else is in flight.
        let own = self.bus.block_wake(now).into_iter().chain(self.bus.send_wake(now)).min();
        let asked = timers.chain(deadlines).chain(plugs).min();
        let skip = own.map(|t| net.map_or(t, |n| t.min(n)));
        if let Some(t) = skip
            && asked.is_none_or(|p| t <= p)
        {
            self.time = advance(now, t - now);
            return;
        }
        // In real time, what the program asked for that falls due before
        // the machine's own work ends takes no real time either: the
        // clock runs ahead of the host's while the machine works, as it
        // does while a hart runs, and waits only once nothing of its own
        // is in flight. (A pace still steps it: the web page's clock.)
        if self.real_time
            && skip.is_some()
            && let Some(p) = asked
        {
            self.time = advance(now, p - now);
            return;
        }
        let paced = asked.into_iter().chain(net).min();
        if self.real_time {
            match paced {
                // Nothing to wait for: the next round is the wake-up.
                Some(t) if t <= now => return,
                Some(t) => {
                    self.idle = Some(Idle::Until(t));
                    return;
                }
                // Only a frame the link announces, or a key, can come:
                // the harts keep waiting, as they would for a timer.
                None if self.bus.net.announces
                    && self.bus.net.link.as_ref().is_some_and(|l| l.may_receive()) =>
                {
                    self.idle = Some(Idle::Outside);
                    return;
                }
                None => {}
            }
        }
        match paced {
            Some(t) => match self.pace {
                Some(limit) if t - now > limit - self.skipped => {
                    self.time = advance(now, limit - self.skipped);
                    self.skipped = 0;
                    self.paced = true;
                }
                Some(_) => {
                    self.skipped += t - now;
                    self.time = advance(now, t - now);
                }
                None => self.time = advance(now, t - now),
            },
            None => {
                for (_, hart) in waiting {
                    wake(hart);
                }
                self.stalled = true;
            }
        }
    }

    fn apply_hotplug(&mut self) {
        let due = self.schedule.partition_point(|(t, _)| *t <= self.time);
        for (_, change) in self.schedule.drain(..due) {
            match change {
                Hotplug::Add(h) => {
                    self.bus.harts.add(h);
                }
                Hotplug::Remove(h) => {
                    // A stopped hart's count of epochs was kept when it
                    // stopped (`start_and_stop`).
                    if self.bus.harts.request_removal(h) && self.bus.harts.state(h) == harts::ABSENT
                    {
                        self.harts.remove(&h);
                    }
                }
            }
        }
    }

    /// Carry out the starts and stops the last step asked the controller
    /// for. A started hart begins afresh; a stopped one keeps its last
    /// state for tools, but runs no more and holds no reservation.
    fn start_and_stop(&mut self) {
        let starts = self.bus.harts.take_starts();
        // A hart started while harts record events records them too.
        let events = !starts.is_empty() && self.harts.get(&0).is_some_and(|h| h.events.is_some());
        for start in starts {
            let seed = self.seeds.next_seed();
            let mut hart = Hart::start(seed.unwrap_or(0), start.hart, start.pc, start.arg);
            if seed.is_none() {
                hart.entropy = Entropy::host();
            }
            hart.time = self.time;
            hart.events = events.then(Vec::new);
            hart.context.epochs = self.epochs[Self::slot(start.hart)];
            self.harts.insert(start.hart, hart);
        }
        for h in self.bus.harts.take_stops() {
            // A hart holds a reservation only from its own `lr`, so it is
            // here to give it up.
            if let Some(hart) = self.harts.get_mut(&h) {
                self.bus.take_reservation(&mut hart.context);
            }
            self.keep_epochs(h);
            if self.bus.harts.state(h) == harts::ABSENT {
                self.harts.remove(&h);
            }
        }
    }

    /// Keep hart h's count of epochs, if it is here, for its next start.
    fn keep_epochs(&mut self, h: i64) {
        if let Some(hart) = self.harts.get(&h) {
            self.epochs[Self::slot(h)] = hart.context.epochs;
        }
    }

    /// Where hart h's count is kept.
    fn slot(h: i64) -> usize {
        (h + harts::MAX_HART) as usize
    }

    fn outcome(hart: i64, stop: Stop, steps: u64) -> Outcome {
        match stop {
            Stop::Halt(code) => Outcome::Exit { code, steps },
            Stop::Unhandled { cause, tval, pc, ring } => {
                Outcome::Unhandled { hart, cause, tval, pc, ring }
            }
            Stop::Unsupported(what) => Outcome::Unsupported(what),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn harts_fill_outward_from_zero() {
        assert_eq!(hart_numbers(5), vec![0, -1, 1, -2, 2]);
        let nine = hart_numbers(9);
        assert!((-4..=4).all(|h| nine.contains(&h)));
    }

    #[test]
    fn hart_0_cannot_be_removed() {
        let mut m = Machine::new(1, 1);
        assert!(m.schedule(5, Hotplug::Remove(0)).is_err());
        assert!(m.schedule(5, Hotplug::Add(365)).is_err());
        assert!(m.schedule(5, Hotplug::Add(3)).is_ok());
    }
}
