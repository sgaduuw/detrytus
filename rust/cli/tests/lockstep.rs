//! One hart running while the others wait: `Machine::run` runs such
//! rounds in a batch (with compiled code when a JIT is attached), and
//! the result must be what single rounds give (`Machine::step`), round
//! for round. Each program here has a different way for a waiting hart
//! to wake, and each is checked at many points a run can stop: the
//! clock, every hart, the hart controller, memory and the console.

use std::cell::Cell;
use std::rc::Rc;

use detrytus_asm::assemble;
use detrytus_core::accel::Accelerator;
use detrytus_core::bus::Bus;
use detrytus_core::hart::Hart;
use detrytus_core::machine::hart_numbers;
use detrytus_core::net::Loopback;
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

/// Harts +1 and −1 wait in `wrs`, with a deadline 1500 ticks on, on a
/// word each. Hart 0 works and stores to hart +1's word every 1200 or so
/// ticks, an ordinary store, never to hart −1's: only the deadline wakes
/// hart −1.
const WRS: &str = "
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
        li    s3, 30
work:   li    t0, 0
1:      addi  t0, t0, 1
        add   s4, s4, t0
        li    t4, 300
        blt   t0, t4, 1b
        sw    s3, 0(s0)           # breaks hart +1's reservation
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
";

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

impl Accelerator for Offered {
    fn run(&mut self, _: &mut Hart, _: &mut Bus, _: u64) -> u64 {
        self.0.set(self.0.get() + 1);
        0
    }
}

/// The JIT, counting the instructions it ran.
struct Counting(Jit, Rc<Cell<u64>>);

impl Accelerator for Counting {
    fn run(&mut self, hart: &mut Hart, bus: &mut Bus, budget: u64) -> u64 {
        let ran = self.0.run(hart, bus, budget);
        self.1.set(self.1.get() + ran);
        ran
    }
}

fn machine(program: &str, setup: fn(&mut Machine)) -> Machine {
    let mut m = Machine::with_harts(9, 1, 3);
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
    banks: [[i64; 9]; 2],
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

fn snapshot(m: &mut Machine) -> Snapshot {
    let numbers: Vec<i64> = m.harts().map(|(h, _)| h).collect();
    let ips: Vec<(Option<i64>, Option<i64>)> = numbers
        .iter()
        .map(|&h| {
            let hart = m.hart_mut(h).unwrap();
            (hart.csr("mip"), hart.csr("sip"))
        })
        .collect();
    let harts = m
        .harts()
        .zip(ips)
        .map(|((h, hart), ip)| HartState {
            h,
            pc: hart.pc,
            ring: hart.ring,
            instret: hart.instret,
            time: hart.time,
            regs: hart.regs(),
            waiting: hart.waiting(),
            watching: hart.watching(),
            reservation: hart.reservation(),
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
fn step_up_to(m: &mut Machine, n: u64) -> Outcome {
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
fn lockstep(
    program: &str,
    setup: fn(&mut Machine),
    accel: Box<dyn Accelerator>,
    chunk: u64,
) -> Machine {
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
/// odd points and running through: the machine from each.
fn check(program: &str, setup: fn(&mut Machine)) -> Vec<Machine> {
    let mut out = Vec::new();
    for chunk in [997, 10_000_000] {
        let offers = Box::new(Offered(Rc::new(Cell::new(0))));
        out.push(lockstep(program, setup, offers, chunk));
        let compiled = Box::new(Counting(Jit::with_threshold(1), Rc::new(Cell::new(0))));
        out.push(lockstep(program, setup, compiled, chunk));
    }
    out
}

/// Assert that `program` ran in batches, by how often the machine offered
/// compiled code: it offers only in a batch, at least once every 9 of
/// its rounds once declined (`DECLINED_STEPS`), never in single rounds.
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

fn reg(m: &Machine, h: i64, name: &str) -> i64 {
    m.hart(h).unwrap().reg(name).unwrap()
}

fn nothing(_: &mut Machine) {}

#[test]
fn a_doorbell_wakes_a_waiting_hart_in_the_round_it_rings() {
    for m in &check(DOORBELL, nothing) {
        assert_eq!((reg(m, 1, "s5"), reg(m, -1, "s5")), (20, 20), "every message seen");
    }
    assert_batched(DOORBELL, nothing);
}

#[test]
fn a_waiting_harts_timer_ends_a_batch() {
    for m in &check(TIMER, nothing) {
        assert!(reg(m, 1, "s5") > 50 && reg(m, -1, "s5") > 50, "the timers woke them");
    }
    assert_batched(TIMER, nothing);
}

/// An idle loopback link never brings a frame, so it does not cut a
/// batch short at a poll round; batched runs stay what single rounds give.
#[test]
fn an_idle_loopback_link_leaves_batches_and_single_rounds_the_same() {
    fn loopback(m: &mut Machine) {
        m.bus.net.link = Some(Box::new(Loopback::default()));
    }
    for program in [DOORBELL, TIMER] {
        check(program, loopback);
        assert_batched(program, loopback);
    }
}

#[test]
fn a_store_to_a_watched_word_wakes_its_watcher_in_the_round_it_lands() {
    for m in &check(WRS, nothing) {
        assert!(reg(m, 1, "s5") >= 29, "hart 0's stores woke hart +1");
        assert!(reg(m, -1, "s5") > 5, "the deadline woke hart -1");
    }
}

#[test]
fn harts_started_and_stopped_by_the_running_hart_agree() {
    for m in &check(START_STOP, nothing) {
        assert_eq!(reg(m, -1, "s5"), 12, "hart -1 saw every turn");
        assert_eq!(reg(m, 0, "s6"), 0, "every turn ran");
    }
    assert_batched(START_STOP, nothing);
}

#[test]
fn a_hot_plug_event_ends_a_batch() {
    fn plug(m: &mut Machine) {
        m.schedule(4000, Hotplug::Add(2)).unwrap();
        m.schedule(9000, Hotplug::Add(-2)).unwrap();
    }
    for m in &check(HOTPLUG, plug) {
        assert_eq!(reg(m, 0, "s6"), 0, "hart 0 saw both events");
    }
    assert_batched(HOTPLUG, plug);
}

/// The point of batching: with harts parked, the running one runs
/// compiled, as it would alone.
#[test]
fn one_hart_running_among_waiting_ones_runs_compiled() {
    let mut m = machine(PARKED, nothing);
    let compiled = Rc::new(Cell::new(0));
    m.set_accelerator(Some(Box::new(Counting(Jit::new(), compiled.clone()))));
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
        lockstep(RING_OFTEN, nothing, offers, chunk);
        let compiled = Box::new(Counting(Jit::with_threshold(1), Rc::new(Cell::new(0))));
        let m = lockstep(RING_OFTEN, nothing, compiled, chunk);
        assert_eq!((reg(&m, 1, "s5"), reg(&m, -1, "s5")), (6, 6), "every message seen");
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
    for m in &check(LR_WFI, nothing) {
        assert_eq!(reg(m, 1, "s5"), 10, "every ring seen");
        assert_eq!(reg(m, 1, "s4"), 10, "every sc failed");
    }
}
