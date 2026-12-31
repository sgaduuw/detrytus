//! One hart running while the others wait: `Machine::run` runs such
//! rounds in a batch (with compiled code when a JIT is attached), and
//! the result must be what single rounds give (`Machine::step`), round
//! for round. Each program here has a different way for a waiting hart
//! to wake, and each is checked at many points a run can stop: the
//! clock, every hart, the hart controller, memory and the console. On
//! `PackedRam` too, interpreted and compiled, which must end where
//! `TryteRam` does.

use std::cell::Cell;
use std::rc::Rc;

use detrytus_asm::assemble;
use detrytus_core::accel::{Accelerator, JitMemory};
use detrytus_core::block::MemoryDisk;
use detrytus_core::bus::Bus;
use detrytus_core::hart::Hart;
use detrytus_core::latency::DeviceLatency;
use detrytus_core::machine::hart_numbers;
use detrytus_core::memory::Memory;
use detrytus_core::net::Loopback;
use detrytus_core::packed::PackedRam;
use detrytus_core::ram::{Ram, TryteRam};
use detrytus_core::{Hotplug, Machine, Outcome};
use detrytus_jit::Jit;

const PRELUDE: &str = "
        .equ  SLOTS, -59049
        .equ  LOCAL, -78732
        .equ  STATE, -12
        .equ  START_PC, -9
        .equ  START_ARG, -6
        .equ  CONTROL, -3
        .equ  SEND, 0
        .equ  RECEIVE, 3
        .equ  EVENT, -33
        .equ  POWER, -39366
        .equ  DATA, 19683
";

/// Hart 0 works and rings harts +1 and −1 now and then; they wait in
/// `wfi` for the doorbell and note when each message came. Hart +1
/// comes after hart 0 in a round, so it sees a message in the round it
/// was sent; hart −1 in the next.
const DOORBELL: &str = "
        la    s1, idle
        li    s2, 1
        li    t1, SLOTS + 27
        sw    s1, START_PC(t1)
        sw    s2, CONTROL(t1)
        li    t1, SLOTS - 27
        sw    s1, START_PC(t1)
        sw    s2, CONTROL(t1)
        li    s3, 20              # messages to each
work:   li    t0, 0
1:      addi  t0, t0, 1
        mul   t3, t0, t0
        add   s4, s4, t3
        li    t4, 1500
        blt   t0, t4, 1b
        li    t1, SLOTS + 27
        sw    s3, SEND(t1)
        li    t1, SLOTS - 27
        sw    s3, SEND(t1)
        addi  s3, s3, -1
        bne   s3, zero, work
        li    t0, 0               # let the last messages land
2:      addi  t0, t0, 1
        li    t4, 100
        blt   t0, t4, 2b
        li    t6, POWER
        sw    zero, 0(t6)
idle:   li    t0, 0t+000          # the doorbell ends wfi (tstatus.IE = 0: no trap)
        csrw  mie, t0
        li    s0, LOCAL
3:      wfi
        lw    t1, RECEIVE(s0)
        csrr  t2, time
        add   s3, s3, t2
        add   s4, s4, t1
        addi  s5, s5, 1
        j     3b
";

/// Hart 0 works; harts +1 and −1 wait in `wfi` for their own timers,
/// 777 and 1001 ticks apart, and note when each one woke them.
const TIMER: &str = "
        la    s1, tick
        li    s2, 1
        li    t1, SLOTS + 27
        li    t2, 777
        sw    t2, START_ARG(t1)
        sw    s1, START_PC(t1)
        sw    s2, CONTROL(t1)
        li    t1, SLOTS - 27
        li    t2, 1001
        sw    t2, START_ARG(t1)
        sw    s1, START_PC(t1)
        sw    s2, CONTROL(t1)
        li    t0, 0
1:      addi  t0, t0, 1
        mul   t3, t0, t0
        add   s4, s4, t3
        li    t4, 15000
        blt   t0, t4, 1b
        li    t6, POWER
        sw    zero, 0(t6)
tick:   li    t0, 0t+0            # the timer ends wfi
        csrw  mie, t0
2:      csrr  t1, time
        add   t1, t1, a0
        csrw  mtimecmp, t1
        wfi
        csrr  t2, time
        add   s3, s3, t2
        addi  s5, s5, 1
        j     2b
";

/// Harts +1 and −1 wait in `wrs`, with a deadline 1500 ticks on, on the
/// words at DATA + `plus` and DATA + `minus`. Hart 0 works and runs
/// `breaker` (s0 = DATA, s3 counting down from 30) every 1200 or so
/// ticks. Hart −1 comes before hart 0 in a round, hart +1 after it.
fn watched(plus: i64, minus: i64, breaker: &str) -> String {
    format!(
        "
        la    s1, watch
        li    s2, 1
        li    t1, SLOTS + 27
        li    t2, {plus}
        sw    t2, START_ARG(t1)
        sw    s1, START_PC(t1)
        sw    s2, CONTROL(t1)
        li    t1, SLOTS - 27
        li    t2, {minus}
        sw    t2, START_ARG(t1)
        sw    s1, START_PC(t1)
        sw    s2, CONTROL(t1)
        li    s0, DATA
        li    s3, 30
work:   li    t0, 0
1:      addi  t0, t0, 1
        add   s4, s4, t0
        li    t4, 300
        blt   t0, t4, 1b
        {breaker}
        addi  s3, s3, -1
        bne   s3, zero, work
        li    t6, POWER
        sw    zero, 0(t6)
watch:  li    s0, DATA            # a0: which word, from DATA
        add   s0, s0, a0
2:      lr    t0, (s0)
        csrr  t1, time
        addi  t1, t1, 1500
        wrs   t1
        csrr  t2, time
        add   s3, s3, t2
        addi  s5, s5, 1
        j     2b
"
    )
}

/// Hart 0 stores to hart +1's word, an ordinary store, never to hart
/// −1's: only the deadline wakes hart −1.
fn wrs() -> String {
    watched(0, 3, "sw    s3, 0(s0)")
}

/// Hart 0 starts hart +1 for a turn of work and waits for its doorbell;
/// hart +1 rings hart 0 (before it in a round) and hart −1, then stops
/// itself, and hart 0 starts it again. Hart −1 waits throughout.
const START_STOP: &str = "
        li    t0, 0t+000
        csrw  mie, t0
        la    s1, park
        li    s2, 1
        li    t1, SLOTS - 27
        sw    s1, START_PC(t1)
        sw    s2, CONTROL(t1)
        li    s0, LOCAL
        li    s6, 12              # turns
turn:   la    s1, brief
        li    t1, SLOTS + 27
        sw    s6, START_ARG(t1)
        sw    s1, START_PC(t1)
        sw    s2, CONTROL(t1)
        wfi                       # until hart +1 rings
        lw    t1, RECEIVE(s0)
        csrr  t2, time
        add   s3, s3, t2
        add   s4, s4, t1
1:      li    t1, SLOTS + 27      # until it has stopped
        lw    t2, STATE(t1)
        bne   t2, zero, 1b
        addi  s6, s6, -1
        bne   s6, zero, turn
        li    t6, POWER
        sw    zero, 0(t6)
brief:  li    t0, 0               # a0: the turn
2:      addi  t0, t0, 1
        mul   t3, t0, a0
        add   s4, s4, t3
        li    t4, 400
        blt   t0, t4, 2b
        li    t1, SLOTS
        sw    a0, SEND(t1)
        li    t1, SLOTS - 27
        sw    a0, SEND(t1)
        li    t1, LOCAL
        li    t2, -1
        sw    t2, CONTROL(t1)     # stop
park:   li    t0, 0t+000
        csrw  mie, t0
        li    s0, LOCAL
3:      wfi
        lw    t1, RECEIVE(s0)
        csrr  t2, time
        add   s3, s3, t2
        addi  s5, s5, 1
        j     3b
";

/// Hart 0 starts hart +1, which works forever, and waits in `wfi` for
/// hot-plug events (the external interrupt); harts are plugged in at
/// times the test sets.
const HOTPLUG: &str = "
        li    t0, 0t+00           # external: hot-plug events
        csrw  mie, t0
        la    s1, busy
        li    s2, 1
        li    t1, SLOTS + 27
        sw    s1, START_PC(t1)
        sw    s2, CONTROL(t1)
        li    s0, LOCAL
        li    s6, 2
1:      wfi
        lw    t1, EVENT(s0)
        csrr  t2, time
        add   s3, s3, t2
        add   s4, s4, t1
        addi  s6, s6, -1
        bne   s6, zero, 1b
        li    t6, POWER
        sw    zero, 0(t6)
busy:   addi  t0, t0, 1
        mul   t3, t0, t0
        add   s4, s4, t3
        j     busy
";

/// Harts +1 and −1 wait in `wfi` with no interrupt enabled, so nothing
/// wakes them, while hart 0 runs a long loop and powers off.
const PARKED: &str = "
        la    s1, park
        li    s2, 1
        li    t1, SLOTS + 27
        sw    s1, START_PC(t1)
        sw    s2, CONTROL(t1)
        li    t1, SLOTS - 27
        sw    s1, START_PC(t1)
        sw    s2, CONTROL(t1)
        li    t0, 0
1:      addi  t0, t0, 1
        mul   t3, t0, t0
        add   s4, s4, t3
        li    t4, 100000
        blt   t0, t4, 1b
        li    t6, POWER
        sw    zero, 0(t6)
park:   wfi
        j     park
";

/// Declines every offer to run compiled code, counting them: the machine
/// only offers in a batch of rounds, so a count above 0 shows a batch
/// ran. Declining leaves everything to the interpreter.
struct Offered(Rc<Cell<u64>>);

impl<M: Memory> Accelerator<M> for Offered {
    fn run(&mut self, _: &mut Hart, _: &mut M, _: u64) -> u64 {
        self.0.set(self.0.get() + 1);
        0
    }

    fn refused(&self) -> bool {
        true
    }
}

/// The JIT, counting the instructions it ran.
struct Counting<M = Bus>(Jit<M>, Rc<Cell<u64>>);

impl<M: JitMemory> Accelerator<M> for Counting<M>
where
    Jit<M>: Accelerator<M>,
{
    fn run(&mut self, hart: &mut Hart, bus: &mut M, budget: u64) -> u64 {
        let ran = self.0.run(hart, bus, budget);
        self.1.set(self.1.get() + ran);
        ran
    }

    fn refused(&self) -> bool {
        self.0.refused()
    }
}

/// The JIT on layout R, compiling from the first visit, counting into
/// `ran`.
fn compiled<R: Layout + 'static>(ran: &Rc<Cell<u64>>) -> Box<dyn Accelerator<Bus<R>>>
where
    Bus<R>: JitMemory,
    Jit<Bus<R>>: Accelerator<Bus<R>>,
{
    Box::new(Counting(Jit::<Bus<R>>::with_threshold(1), ran.clone()))
}

/// A RAM layout the tests run on, fresh for a machine of 9 pages.
trait Layout: Ram + Sized {
    fn fresh() -> Self;
}

impl Layout for TryteRam {
    fn fresh() -> Self {
        TryteRam::default()
    }
}

impl Layout for PackedRam {
    fn fresh() -> Self {
        PackedRam::new(9)
    }
}

/// A machine's setup on each layout: one generic fn, given twice, so
/// each is the instance its layout needs.
#[derive(Clone, Copy)]
struct Setup(fn(&mut Machine), fn(&mut Machine<PackedRam>));

fn machine<R: Layout>(program: &str, setup: fn(&mut Machine<R>)) -> Machine<R> {
    let mut m = Machine::with_ram(9, 1, 3, R::fresh());
    for (addr, tryte) in assemble(&format!("{PRELUDE}{program}"), None).unwrap().trytes {
        m.bus.poke(addr, tryte);
    }
    setup(&mut m);
    m
}

#[derive(Debug, PartialEq)]
struct HartState {
    h: i64,
    pc: i64,
    ring: i64,
    instret: i64,
    time: i64,
    regs: [i64; 27],
    waiting: bool,
    watching: bool,
    reservation: Option<i64>,
    /// Whether the bus still holds the hart's reservation.
    held: bool,
    banks: [[i64; detrytus_core::isa::BANK.len()]; 2],
    csrs: Vec<(i64, i64)>,
    /// `mip` and `sip` as a tool reads them: they show the hart's
    /// doorbell and external lines as the machine last refreshed them.
    ip: (Option<i64>, Option<i64>),
}

/// What a tool can see of the machine between steps.
#[derive(Debug, PartialEq)]
struct Snapshot {
    time: i64,
    console: String,
    harts: Vec<HartState>,
    /// Every slot that could be present: state, doorbell, external.
    slots: Vec<(i64, i64, bool, bool)>,
    data: Vec<Option<i64>>,
}

fn snapshot<R: Ram>(m: &mut Machine<R>) -> Snapshot {
    let numbers: Vec<i64> = m.harts().map(|(h, _)| h).collect();
    let held: Vec<bool> =
        m.harts().map(|(_, hart)| m.bus.holds_reservation(hart.context())).collect();
    let ips: Vec<(Option<i64>, Option<i64>)> = numbers
        .iter()
        .map(|&h| {
            let hart = m.hart_mut(h).unwrap();
            (hart.csr("mip"), hart.csr("sip"))
        })
        .collect();
    let harts = m
        .harts()
        .zip(ips.into_iter().zip(held))
        .map(|((h, hart), (ip, held))| HartState {
            h,
            pc: hart.pc,
            ring: hart.ring,
            instret: hart.instret,
            time: hart.time,
            regs: hart.regs(),
            waiting: hart.waiting(),
            watching: hart.watching(),
            reservation: hart.reservation(),
            held,
            banks: [hart.bank(0), hart.bank(1)],
            csrs: hart.stored_csrs(),
            ip,
        })
        .collect();
    let slots = hart_numbers(5)
        .into_iter()
        .map(|h| (h, m.bus.harts.state(h), m.bus.harts.doorbell(h), m.bus.external_pending(h)))
        .collect();
    let data = (-1..3).map(|i| m.bus.peek(19683 + 3 * i, 3)).collect();
    Snapshot { time: m.time, console: m.bus.console.text(), harts, slots, data }
}

/// Where two snapshots differ, hart by hart, for a failure to show.
fn differences(a: &Snapshot, b: &Snapshot) -> String {
    let mut out = Vec::new();
    if (a.time, &a.console, &a.slots, &a.data) != (b.time, &b.console, &b.slots, &b.data) {
        out.push(format!("time {} vs {}", a.time, b.time));
        out.push(format!("slots {:?}\n   vs {:?}", a.slots, b.slots));
        out.push(format!("data {:?} vs {:?}", a.data, b.data));
    }
    if a.harts.len() != b.harts.len() {
        out.push(format!("{} harts vs {}", a.harts.len(), b.harts.len()));
    }
    for (x, y) in a.harts.iter().zip(&b.harts).filter(|(x, y)| x != y) {
        out.push(format!("{x:?}\n   vs {y:?}"));
    }
    out.join("\n")
}

/// Up to `n` single rounds, with the outcome as `run` would give it.
fn step_up_to<R: Ram>(m: &mut Machine<R>, n: u64) -> Outcome {
    for i in 1..=n {
        match m.step() {
            None => {}
            Some(Outcome::Exit { code, .. }) => return Outcome::Exit { code, steps: i },
            Some(other) => return other,
        }
    }
    Outcome::StepLimit
}

/// Run `program` in chunks of `chunk` steps with `accel` attached, and a
/// copy one round at a time beside it, checking they agree after each
/// chunk; the run's machine at the end.
fn lockstep<R: Layout>(
    program: &str,
    setup: fn(&mut Machine<R>),
    accel: Box<dyn Accelerator<Bus<R>>>,
    chunk: u64,
) -> Machine<R> {
    let mut ran = machine(program, setup);
    ran.set_accelerator(Some(accel));
    let mut stepped = machine(program, setup);
    let mut steps = 0;
    loop {
        let outcome = ran.run(chunk);
        assert_eq!(outcome, step_up_to(&mut stepped, chunk), "the outcome after {steps} steps");
        let (a, b) = (snapshot(&mut ran), snapshot(&mut stepped));
        assert!(a == b, "after {steps}+{chunk} steps, batched vs single:\n{}", differences(&a, &b));
        if outcome != Outcome::StepLimit {
            assert_eq!(outcome, Outcome::Exit { code: 0, steps: outcome_steps(&outcome) });
            return ran;
        }
        steps += chunk;
        assert!(steps < 2_000_000, "never finished");
    }
}

fn outcome_steps(outcome: &Outcome) -> u64 {
    match outcome {
        Outcome::Exit { steps, .. } => *steps,
        _ => 0,
    }
}

/// Check `program` in lock step, interpreted and compiled, stopping at
/// odd points and running through: the machine from each. On `PackedRam`
/// too, interpreted and compiled, each of which must end where
/// `TryteRam` does.
fn check(program: &str, setup: Setup) -> Vec<Machine> {
    let mut out = Vec::new();
    for chunk in [997, 10_000_000] {
        let offers = Box::new(Offered(Rc::new(Cell::new(0))));
        let mut tryte = lockstep(program, setup.0, offers, chunk);
        let offers = Box::new(Offered(Rc::new(Cell::new(0))));
        let mut packed = lockstep(program, setup.1, offers, chunk);
        let (a, b) = (snapshot(&mut tryte), snapshot(&mut packed));
        assert!(a == b, "in chunks of {chunk}, TryteRam vs PackedRam:\n{}", differences(&a, &b));
        out.push(tryte);
        let ran = Rc::new(Cell::new(0));
        let mut tryte = lockstep(program, setup.0, compiled(&ran), chunk);
        let ran_packed = Rc::new(Cell::new(0));
        let mut packed = lockstep(program, setup.1, compiled(&ran_packed), chunk);
        let (a, b) = (snapshot(&mut tryte), snapshot(&mut packed));
        assert!(
            a == b,
            "in chunks of {chunk}, compiled, TryteRam vs PackedRam:\n{}",
            differences(&a, &b)
        );
        assert_eq!(ran.get(), ran_packed.get(), "as many instructions ran compiled on each");
        out.push(tryte);
    }
    out
}

/// Assert that `program` ran in batches, by how often the machine offered
/// compiled code: it offers only in a batch, there before every round
/// as `Offered` refuses each, never in single rounds.
/// This is a density of offers that only batching gives, not a share of
/// rounds: a run with no batch while harts wait gets 1 or 2 offers in
/// all, from hart 0 alone before it starts the others.
fn assert_batched(program: &str, setup: fn(&mut Machine)) {
    let mut m = machine(program, setup);
    let offers = Rc::new(Cell::new(0));
    m.set_accelerator(Some(Box::new(Offered(offers.clone()))));
    let Outcome::Exit { steps, .. } = m.run(10_000_000) else { panic!("no power-off") };
    assert!(offers.get() * 20 > steps, "{} offers in {steps} rounds", offers.get());
}

fn reg<R: Ram>(m: &Machine<R>, h: i64, name: &str) -> i64 {
    m.hart(h).unwrap().reg(name).unwrap()
}

fn nothing<R: Ram>(_: &mut Machine<R>) {}

#[test]
fn a_doorbell_wakes_a_waiting_hart_in_the_round_it_rings() {
    for m in &check(DOORBELL, Setup(nothing, nothing)) {
        assert_eq!((reg(m, 1, "s5"), reg(m, -1, "s5")), (20, 20), "every message seen");
    }
    assert_batched(DOORBELL, nothing);
}

#[test]
fn a_waiting_harts_timer_ends_a_batch() {
    for m in &check(TIMER, Setup(nothing, nothing)) {
        assert!(reg(m, 1, "s5") > 50 && reg(m, -1, "s5") > 50, "the timers woke them");
    }
    assert_batched(TIMER, nothing);
}

/// `TIMER`, with deadlines set as the two words they are, so the waiting
/// harts keep their timers across +H27 (a low-only compare would be in
/// the past for good once the clock passed it).
const TIMER_WIDE: &str = "
        la    s1, tick
        li    s2, 1
        li    t1, SLOTS + 27
        li    t2, 777
        sw    t2, START_ARG(t1)
        sw    s1, START_PC(t1)
        sw    s2, CONTROL(t1)
        li    t1, SLOTS - 27
        li    t2, 1001
        sw    t2, START_ARG(t1)
        sw    s1, START_PC(t1)
        sw    s2, CONTROL(t1)
        li    t0, 0
1:      addi  t0, t0, 1
        mul   t3, t0, t0
        add   s4, s4, t3
        li    t4, 15000
        blt   t0, t4, 1b
        li    t6, POWER
        sw    zero, 0(t6)
tick:   li    t0, 0t+0            # the timer ends wfi
        csrw  mie, t0
2:      csrr  t3, timeh
        csrr  t1, time
        csrr  t5, timeh
        bne   t3, t5, 2b
        add   t4, t1, a0
        bge   t4, t1, 4f          # the low word wrapped: carry into the high
        addi  t3, t3, 1
4:      csrw  mtimecmph, t3
        csrw  mtimecmp, t4
        wfi
        csrr  t2, time
        add   s3, s3, t2
        addi  s5, s5, 1
        j     2b
";

/// A clock 20,000 ticks short of +H27, so a run crosses it.
fn near_the_end_of_a_word<R: Ram>(m: &mut Machine<R>) {
    m.time = detrytus_core::trits::WORD_MAX - 20_000;
    m.bus.now = m.time;
}

#[test]
fn waiting_harts_keep_their_timers_across_plus_h27() {
    for m in &check(TIMER_WIDE, Setup(near_the_end_of_a_word, near_the_end_of_a_word)) {
        assert!(m.time > detrytus_core::trits::WORD_MAX, "the run crossed +H27");
        assert!(reg(m, 1, "s5") > 50 && reg(m, -1, "s5") > 50, "the timers woke them");
    }
    assert_batched(TIMER_WIDE, near_the_end_of_a_word);
}

/// An idle loopback link never brings a frame, so it does not cut a
/// batch short at a poll round; batched runs stay what single rounds give.
#[test]
fn an_idle_loopback_link_leaves_batches_and_single_rounds_the_same() {
    fn loopback<R: Ram>(m: &mut Machine<R>) {
        m.bus.net.link = Some(Box::new(Loopback::default()));
    }
    for program in [DOORBELL, TIMER] {
        check(program, Setup(loopback, loopback));
        assert_batched(program, loopback);
    }
}

#[test]
fn a_store_to_a_watched_word_wakes_its_watcher_in_the_round_it_lands() {
    for m in &check(&wrs(), Setup(nothing, nothing)) {
        assert!(reg(m, 1, "s5") >= 29, "hart 0's stores woke hart +1");
        assert!(reg(m, -1, "s5") > 5, "the deadline woke hart -1");
    }
    assert_batched(&wrs(), nothing);
}

#[test]
fn harts_started_and_stopped_by_the_running_hart_agree() {
    for m in &check(START_STOP, Setup(nothing, nothing)) {
        assert_eq!(reg(m, -1, "s5"), 12, "hart -1 saw every turn");
        assert_eq!(reg(m, 0, "s6"), 0, "every turn ran");
    }
    assert_batched(START_STOP, nothing);
}

#[test]
fn a_hot_plug_event_ends_a_batch() {
    fn plug<R: Ram>(m: &mut Machine<R>) {
        m.schedule(4000, Hotplug::Add(2)).unwrap();
        m.schedule(9000, Hotplug::Add(-2)).unwrap();
    }
    for m in &check(HOTPLUG, Setup(plug, plug)) {
        assert_eq!(reg(m, 0, "s6"), 0, "hart 0 saw both events");
    }
    assert_batched(HOTPLUG, plug);
}

/// The point of batching: with harts parked, the running one runs
/// compiled, as it would alone.
#[test]
fn one_hart_running_among_waiting_ones_runs_compiled() {
    runs_compiled::<TryteRam>();
    runs_compiled::<PackedRam>();
}

fn runs_compiled<R: Layout + 'static>()
where
    Bus<R>: JitMemory,
    Jit<Bus<R>>: Accelerator<Bus<R>>,
{
    let mut m = machine::<R>(PARKED, nothing);
    let compiled = Rc::new(Cell::new(0));
    m.set_accelerator(Some(Box::new(Counting(Jit::<Bus<R>>::new(), compiled.clone()))));
    let Outcome::Exit { code: 0, steps } = m.run(10_000_000) else { panic!("no power-off") };
    assert!(m.hart(1).unwrap().waiting() && m.hart(-1).unwrap().waiting(), "both parked");
    assert!(compiled.get() > steps * 9 / 10, "{} of {steps} steps compiled", compiled.get());
}

/// Hart 0 rings hart -1 (before it in a round) and hart +1 (after it)
/// between short stretches of work: stopped every 2 to 24 rounds, so some
/// stops fall in the round a batch ended by ringing, and the next run
/// starts with a hart able to wake. (A run of 1 round never batches.)
const RING_OFTEN: &str = "
        la    s1, idle
        li    s2, 1
        li    t1, SLOTS + 27
        sw    s1, START_PC(t1)
        sw    s2, CONTROL(t1)
        li    t1, SLOTS - 27
        sw    s1, START_PC(t1)
        sw    s2, CONTROL(t1)
        li    s3, 6
work:   li    t0, 0
1:      addi  t0, t0, 1
        li    t4, 40
        blt   t0, t4, 1b
        li    t1, SLOTS - 27
        sw    s3, SEND(t1)
        li    t0, 0
2:      addi  t0, t0, 1
        li    t4, 40
        blt   t0, t4, 2b
        li    t1, SLOTS + 27
        sw    s3, SEND(t1)
        addi  s3, s3, -1
        bne   s3, zero, work
        li    t0, 0
5:      addi  t0, t0, 1
        li    t4, 40
        blt   t0, t4, 5b
        li    t6, POWER
        sw    zero, 0(t6)
idle:   li    t0, 0t+000
        csrw  mie, t0
        li    s0, LOCAL
3:      wfi
        lw    t1, RECEIVE(s0)
        csrr  t2, time
        add   s3, s3, t2
        addi  s5, s5, 1
        j     3b
";

#[test]
fn stopping_at_any_round_agrees() {
    for chunk in 2..=24 {
        let offers = Box::new(Offered(Rc::new(Cell::new(0))));
        lockstep::<TryteRam>(RING_OFTEN, nothing, offers, chunk);
        let offers = Box::new(Offered(Rc::new(Cell::new(0))));
        lockstep::<PackedRam>(RING_OFTEN, nothing, offers, chunk);
        let ran = Rc::new(Cell::new(0));
        let mut m = lockstep(RING_OFTEN, nothing, compiled::<TryteRam>(&ran), chunk);
        assert_eq!((reg(&m, 1, "s5"), reg(&m, -1, "s5")), (6, 6), "every message seen");
        let mut p = lockstep(RING_OFTEN, nothing, compiled::<PackedRam>(&ran), chunk);
        let (a, b) = (snapshot(&mut m), snapshot(&mut p));
        assert!(
            a == b,
            "chunks of {chunk}, compiled, TryteRam vs PackedRam:\n{}",
            differences(&a, &b)
        );
    }
}

/// Hart +1 holds a reservation while it waits in `wfi` (not `wrs`) for
/// hart 0's doorbell, then tries `sc` and reserves again. Hart 0 stores
/// to the reserved word in a hot loop before each ring, an ordinary
/// store, so every `sc` must fail: the reservation is broken whether the
/// store is interpreted or compiled.
const LR_WFI: &str = "
        la    s1, hold
        li    s2, 1
        li    t1, SLOTS + 27
        sw    s1, START_PC(t1)
        sw    s2, CONTROL(t1)
        li    s0, DATA
        li    s3, 10              # rings
work:   li    t0, 0               # no stores until hart +1 is parked
2:      addi  t0, t0, 1
        li    t4, 200
        blt   t0, t4, 2b
        li    t0, 0
1:      addi  t0, t0, 1
        sw    t0, 0(s0)           # breaks hart +1's reservation
        li    t4, 3000
        blt   t0, t4, 1b
        li    t1, SLOTS + 27
        sw    s3, SEND(t1)
        addi  s3, s3, -1
        bne   s3, zero, work
        li    t0, 0
3:      addi  t0, t0, 1
        li    t4, 200
        blt   t0, t4, 3b
        li    t6, POWER
        sw    zero, 0(t6)
hold:   li    t0, 0t+000          # the doorbell ends wfi (tstatus.IE = 0: no trap)
        csrw  mie, t0
        li    s0, DATA
        li    s6, LOCAL
        li    s7, 7
        lr    t0, (s0)
4:      wfi
        lw    t1, RECEIVE(s6)
        sc    t2, s7, (s0)        # 1: failed, as it must
        add   s4, s4, t2
        addi  s5, s5, 1
        lr    t0, (s0)
        j     4b
";

#[test]
fn a_compiled_store_breaks_a_waiting_harts_reservation() {
    for m in &check(LR_WFI, Setup(nothing, nothing)) {
        assert_eq!(reg(m, 1, "s5"), 10, "every ring seen");
        assert_eq!(reg(m, 1, "s4"), 10, "every sc failed");
    }
}

/// A store wakes a watcher numbered before the runner (hart −1) in the
/// next round, as single rounds do; hart +1 has only its deadline.
#[test]
fn a_store_wakes_a_watcher_before_the_runner_in_the_next_round() {
    let program = watched(3, 0, "sw    s3, 0(s0)");
    for m in &check(&program, Setup(nothing, nothing)) {
        assert!(reg(m, -1, "s5") >= 29, "hart 0's stores woke hart -1");
        assert!(reg(m, 1, "s5") > 5, "the deadline woke hart +1");
    }
    assert_batched(&program, nothing);
}

/// Both harts watch one word, one before the runner and one after it:
/// one store wakes both.
#[test]
fn one_store_wakes_watchers_on_both_sides_of_the_runner() {
    let program = watched(0, 0, "sw    s3, 0(s0)");
    for m in &check(&program, Setup(nothing, nothing)) {
        assert!(reg(m, 1, "s5") >= 29 && reg(m, -1, "s5") >= 29, "both woke to every store");
    }
    assert_batched(&program, nothing);
}

/// Atomics break a watcher's reservation as a store does: `amoswap`, and
/// a successful `sc` of the runner's own (trylobite's lock is given back
/// by one and taken by the other). Compiled code runs both, then ends
/// its run.
#[test]
fn an_atomic_on_a_watched_word_wakes_its_watchers() {
    let breakers = [
        "amoswap t5, s3, (s0)",
        "lr    t5, (s0)
        sc    t5, s3, (s0)
        add   s6, s6, t5          # 0: every sc succeeded",
    ];
    for breaker in breakers {
        let program = watched(0, 0, breaker);
        for m in &check(&program, Setup(nothing, nothing)) {
            assert!(reg(m, 1, "s5") >= 29 && reg(m, -1, "s5") >= 29, "{breaker}: both woke");
            assert_eq!(reg(m, 0, "s6"), 0, "{breaker}: every sc succeeded");
        }
        assert_batched(&program, nothing);
    }
}

/// A lock as trylobite takes it: `lr`, `wrs zero` while it is held,
/// `sc` to take it, `amoswap` to give it back. All three harts take it
/// 40 times and add one to a count under it, holding it a few hundred
/// instructions; hart 0 then waits in `wrs` for the others to finish.
const LOCK: &str = "
        .equ  TURNS, 40
        la    s1, worker
        li    s2, 1
        li    t1, SLOTS + 27
        sw    s1, START_PC(t1)
        sw    s2, CONTROL(t1)
        li    t1, SLOTS - 27
        sw    s1, START_PC(t1)
        sw    s2, CONTROL(t1)
        jal   ra, turns
        li    s0, DATA + 6        # until both others are done
1:      lr    t0, (s0)
        li    t1, 2
        beq   t0, t1, 2f
        wrs   zero
        j     1b
2:      li    t6, POWER
        sw    zero, 0(t6)
worker: jal   ra, turns
        li    s0, DATA + 6
        li    t1, 1
        amoadd t0, t1, (s0)
3:      wfi
        j     3b
turns:  li    s0, DATA            # the lock; the count at DATA + 3
        li    s6, TURNS
        li    s7, 1
take:   lr    t0, (s0)
        beq   t0, zero, 4f
        wrs   zero
        addi  s5, s5, 1           # waits
        j     take
4:      sc    t0, s7, (s0)
        bne   t0, zero, take
        lw    t2, 3(s0)
        li    t3, 0
5:      addi  t3, t3, 1
        mul   t4, t3, t3
        add   s4, s4, t4
        li    t4, 100
        blt   t3, t4, 5b
        addi  t2, t2, 1
        sw    t2, 3(s0)
        amoswap zero, zero, (s0)  # give it back
        li    t3, 0
6:      addi  t3, t3, 1
        li    t4, 30
        blt   t3, t4, 6b
        addi  s6, s6, -1
        bne   s6, zero, take
        jalr  r0, 0(ra)
";

#[test]
fn harts_contending_for_a_lock_agree() {
    for m in &mut check(LOCK, Setup(nothing, nothing)) {
        assert_eq!(m.bus.peek(19683 + 3, 3), Some(120), "every turn counted");
        let waits: i64 = [0, 1, -1].iter().map(|&h| reg(m, h, "s5")).sum();
        assert!(waits > 40, "the harts waited for the lock ({waits} waits)");
    }
    assert_batched(LOCK, nothing);
}

/// A tryte store breaks a reservation on the word it is part of: at
/// r + 1 for hart +1's word, at r − 1 for hart −1's. The trytes just
/// outside each word (r − 2, r + 2) break nothing.
#[test]
fn a_tryte_store_inside_a_watched_word_wakes_its_watcher() {
    let program = watched(
        0,
        3,
        "st    s3, -2(s0)          # outside both words
        st    s3, 5(s0)
        st    s3, 1(s0)           # hart +1's word, r + 1
        st    s3, 2(s0)           # hart -1's word, r - 1",
    );
    for m in &check(&program, Setup(nothing, nothing)) {
        assert!(reg(m, 1, "s5") >= 29 && reg(m, -1, "s5") >= 29, "both woke to every store");
    }
    assert_batched(&program, nothing);
}

/// Hart 0 reads a block onto the page hart +1 watches, five times, and
/// computes while each read is in flight; the read breaks the
/// reservation in the round it finishes, a round no batch runs.
const DMA: &str = "
        .equ  BLK, -275562        # the block device's page centre
        .equ  BLK_LIST, 0
        .equ  BLK_COMMAND, 3
        .equ  BLK_ACK, 9
        .equ  WATCHED, 39366      # on page 2
        la    s1, watch
        li    s2, 1
        li    t1, SLOTS + 27
        sw    s1, START_PC(t1)
        sw    s2, CONTROL(t1)
        la    s1, park
        li    t1, SLOTS - 27
        sw    s1, START_PC(t1)
        sw    s2, CONTROL(t1)
        li    s0, DATA
        li    t0, 2
        sw    t0, 0(s0)           # the list: page 2
        li    s6, BLK
        sw    s0, BLK_LIST(s6)
        li    s3, 5
read:   sw    s2, BLK_COMMAND(s6) # block 0 onto page 2
        li    t0, 0
1:      addi  t0, t0, 1
        add   s4, s4, t0
        li    t4, 600
        blt   t0, t4, 1b
        sw    zero, BLK_ACK(s6)
        addi  s3, s3, -1
        bne   s3, zero, read
        li    t6, POWER
        sw    zero, 0(t6)
watch:  li    s0, WATCHED
2:      lr    t0, (s0)
        wrs   zero
        addi  s5, s5, 1
        j     2b
park:   wfi
        j     park
";

#[test]
fn a_block_read_onto_a_watched_word_wakes_its_watcher() {
    fn disk<R: Ram>(m: &mut Machine<R>) {
        m.bus.block.disk = Some(Box::new(MemoryDisk::new(2)));
    }
    for m in &check(DMA, Setup(disk, disk)) {
        assert_eq!(reg(m, 1, "s5"), 5, "every read woke hart +1");
    }
    assert_batched(DMA, disk);
}

/// The same reads with `--device-latency none`: each finishes in the
/// round after its store, so the batch before it is one round long, and
/// hart +1 is still woken by every read.
#[test]
fn a_block_read_with_no_device_latency_wakes_its_watcher_the_same_batched_or_not() {
    fn quick_disk<R: Ram>(m: &mut Machine<R>) {
        m.bus.block.disk = Some(Box::new(MemoryDisk::new(2)));
        m.bus.latency = DeviceLatency::Dropped;
    }
    for m in &check(DMA, Setup(quick_disk, quick_disk)) {
        assert_eq!(reg(m, 1, "s5"), 5, "every read woke hart +1");
    }
    assert_batched(DMA, quick_disk);
}

/// DMA with LIST stored again right before each COMMAND: the command is
/// then stored in a single round (the LIST store ended the batch before
/// it), so only `Bus::next_event` keeps the next batch from running the
/// round the command finishes in.
#[test]
fn a_command_stored_in_a_single_round_with_no_device_latency_agrees_batched() {
    fn quick_disk<R: Ram>(m: &mut Machine<R>) {
        m.bus.block.disk = Some(Box::new(MemoryDisk::new(2)));
        m.bus.latency = DeviceLatency::Dropped;
    }
    let program = DMA.replace(
        "read:   sw    s2, BLK_COMMAND(s6) # block 0 onto page 2",
        "read:   sw    s0, BLK_LIST(s6)\n        sw    s2, BLK_COMMAND(s6)",
    );
    assert_ne!(program, DMA);
    for m in &check(&program, Setup(quick_disk, quick_disk)) {
        assert_eq!(reg(m, 1, "s5"), 5, "every read woke hart +1");
    }
    assert_batched(&program, quick_disk);
}

/// Harts +1 and −1 wait in `wrs` with a deadline `ticks` after the time
/// they read, which `wrs` reaches a tick later; nobody stores. Hart 0
/// works. Hart −1 starts first, so its deadline comes first: a hart
/// before the runner wakes late if a batch runs past its deadline, where
/// one after it is still woken by the rest of the batch's last round.
fn deadline(ticks: i64) -> String {
    format!(
        "
        la    s1, watch
        li    s2, 1
        li    t1, SLOTS - 27
        sw    s1, START_PC(t1)
        sw    s2, CONTROL(t1)
        li    t1, SLOTS + 27
        sw    s1, START_PC(t1)
        sw    s2, CONTROL(t1)
        li    t0, 0
1:      addi  t0, t0, 1
        add   s4, s4, t0
        li    t4, 1000
        blt   t0, t4, 1b
        li    t6, POWER
        sw    zero, 0(t6)
watch:  li    s0, DATA
2:      lr    t0, (s0)
        csrr  t1, time
        addi  t1, t1, {ticks}
        wrs   t1
        csrr  t2, time
        add   s3, s3, t2
        addi  s5, s5, 1
        j     2b
"
    )
}

/// Deadlines at and around the round after `wrs`: already past, that
/// round, the next, and a few on, where a batch of one or two rounds
/// fits before the deadline.
#[test]
fn a_watchers_deadline_bounds_a_batch() {
    for ticks in [-5, 0, 1, 2, 3, 4, 5, 9, 50] {
        let program = deadline(ticks);
        for m in &check(&program, Setup(nothing, nothing)) {
            assert!(reg(m, 1, "s5") > 10 && reg(m, -1, "s5") > 10, "{ticks}: deadlines woke them");
        }
    }
    assert_batched(&deadline(50), nothing);
}

/// Harts +1 and −1 wait in `wrs zero` on a word nobody stores to, with
/// their timers enabled 777 and 1001 ticks on: only the timer wakes them.
const WRS_TIMER: &str = "
        la    s1, tick
        li    s2, 1
        li    t1, SLOTS + 27
        li    t2, 777
        sw    t2, START_ARG(t1)
        sw    s1, START_PC(t1)
        sw    s2, CONTROL(t1)
        li    t1, SLOTS - 27
        li    t2, 1001
        sw    t2, START_ARG(t1)
        sw    s1, START_PC(t1)
        sw    s2, CONTROL(t1)
        li    t0, 0
1:      addi  t0, t0, 1
        mul   t3, t0, t0
        add   s4, s4, t3
        li    t4, 15000
        blt   t0, t4, 1b
        li    t6, POWER
        sw    zero, 0(t6)
tick:   li    t0, 0t+0            # the timer ends wrs
        csrw  mie, t0
        li    s0, DATA
2:      csrr  t1, time
        add   t1, t1, a0
        csrw  mtimecmp, t1
        lr    t0, (s0)
        wrs   zero
        csrr  t2, time
        add   s3, s3, t2
        addi  s5, s5, 1
        j     2b
";

#[test]
fn a_watchers_timer_ends_a_batch() {
    for m in &check(WRS_TIMER, Setup(nothing, nothing)) {
        assert!(reg(m, 1, "s5") > 50 && reg(m, -1, "s5") > 50, "the timers woke them");
    }
    assert_batched(WRS_TIMER, nothing);
}

/// Hart 0 stores to hart −1's word (before it in a round) and hart +1's
/// (after it) between short stretches of work: stopped every 2 to 24
/// rounds, so some stops fall in the round a store ended a batch.
const WRS_OFTEN: &str = "
        la    s1, watch
        li    s2, 1
        li    t1, SLOTS + 27
        sw    zero, START_ARG(t1)
        sw    s1, START_PC(t1)
        sw    s2, CONTROL(t1)
        li    t1, SLOTS - 27
        li    t2, 3
        sw    t2, START_ARG(t1)
        sw    s1, START_PC(t1)
        sw    s2, CONTROL(t1)
        li    s0, DATA
        li    s3, 6
work:   li    t0, 0
1:      addi  t0, t0, 1
        li    t4, 40
        blt   t0, t4, 1b
        sw    s3, 3(s0)           # hart -1's word
        li    t0, 0
2:      addi  t0, t0, 1
        li    t4, 40
        blt   t0, t4, 2b
        sw    s3, 0(s0)           # hart +1's word
        addi  s3, s3, -1
        bne   s3, zero, work
        li    t0, 0
5:      addi  t0, t0, 1
        li    t4, 40
        blt   t0, t4, 5b
        li    t6, POWER
        sw    zero, 0(t6)
watch:  li    s0, DATA            # a0: which word, from DATA
        add   s0, s0, a0
3:      lr    t0, (s0)
        wrs   zero
        addi  s5, s5, 1
        j     3b
";

#[test]
fn stopping_at_any_round_with_watchers_agrees() {
    for chunk in 2..=24 {
        let offers = Box::new(Offered(Rc::new(Cell::new(0))));
        lockstep::<TryteRam>(WRS_OFTEN, nothing, offers, chunk);
        let offers = Box::new(Offered(Rc::new(Cell::new(0))));
        lockstep::<PackedRam>(WRS_OFTEN, nothing, offers, chunk);
        let ran = Rc::new(Cell::new(0));
        let mut m = lockstep(WRS_OFTEN, nothing, compiled::<TryteRam>(&ran), chunk);
        assert_eq!((reg(&m, 1, "s5"), reg(&m, -1, "s5")), (6, 6), "every store seen");
        let mut p = lockstep(WRS_OFTEN, nothing, compiled::<PackedRam>(&ran), chunk);
        let (a, b) = (snapshot(&mut m), snapshot(&mut p));
        assert!(
            a == b,
            "chunks of {chunk}, compiled, TryteRam vs PackedRam:\n{}",
            differences(&a, &b)
        );
    }
    assert_batched(WRS_OFTEN, nothing);
}
