//! A live machine's wait on the outside world is decided before a round
//! runs, so the round may wake a hart the decision did not see. These
//! pin that the machine is idle only if every hart running after the
//! round still waits with nothing to wake it (#192, PR 3; Granny's
//! re-review): a hart a key wakes may stop and go within the round, or
//! wait again at once with its wake still pending.

use detrytus_asm::assemble;
use detrytus_core::{Hotplug, Idle, Machine, Outcome};

/// Hart 0 starts hart -1, then sleeps until a timer a second away and
/// powers off with hart -1's STATE + 2 (ABSENT is -1, so 1). Hart -1
/// takes the console's interrupt, waits for a key and, the key come,
/// stops itself. Its removal is asked for while it waits, so it goes
/// when it stops.
const STOPS_ON_A_KEY: &str = "
        .equ  SLOTS, -59049
        .equ  LOCAL, -78732
        .equ  STATE, -12
        .equ  START_PC, -9
        .equ  CONTROL, -3
        .equ  POWER, -39366
        .equ  IRQ, -255879
        la    s1, child
        li    s2, 1
        li    t1, SLOTS - 27
        sw    s1, START_PC(t1)
        sw    s2, CONTROL(t1)
        li    t0, 0t0+0           # ie: the timer only
        csrw  mie, t0
        li    t2, 0
        csrw  mtimecmph, t2
        csrr  t0, time
        li    t1, 1000000
        add   t0, t0, t1
        csrw  mtimecmp, t0
        wfi
        li    t1, SLOTS - 27
        lw    a0, STATE(t1)
        addi  a0, a0, 2
        li    t6, POWER
        sw    a0, 0(t6)
child:  li    s0, IRQ
        li    t0, -1
        sw    t0, 12(s0)          # ROUTE(1): the console to this hart
        li    t0, 1
        sw    t0, 9(s0)           # ENABLE(1)
        li    t0, 0t+00           # ie: external
        csrw  mie, t0
        li    s1, LOCAL
        li    t0, -1
2:      wfi
        sw    t0, CONTROL(s1)     # the key came: stop, and go
        j     2b
";

/// Waits for a key with two `wfi`s in a row: the hart a key wakes waits
/// again in the same round, the key still unread.
const WAITS_TWICE: &str = "
        .equ  POWER, -39366
        .equ  IRQ, -255879
        .equ  CONSOLE_IN, -19680
        li    s0, IRQ
        li    t0, 1
        sw    t0, 9(s0)           # ENABLE(1): the console
        li    t0, 0t+00           # ie: external
        csrw  mie, t0
        li    s1, CONSOLE_IN
2:      wfi
        wfi
        lw    a0, 0(s1)
        bltz  a0, 2b              # CONSOLE_EMPTY: wait again
        li    t6, POWER
        sw    a0, 0(t6)
";

/// A link from the outside world that announces its frames and never brings one.
struct Silent;
impl detrytus_core::net::Link for Silent {
    fn send(&mut self, _: &[u8]) {}
    fn receive(&mut self) -> Option<Vec<u8>> {
        None
    }
    fn may_receive(&self) -> bool {
        true
    }
    fn wake_with(&mut self, _: detrytus_core::net::Ready) -> bool {
        true
    }
}

fn loaded(source: &str, harts: i64) -> Machine {
    let mut m = Machine::with_harts(729, 1, harts);
    for (addr, tryte) in assemble(source, None).unwrap().trytes {
        m.bus.poke(addr, tryte);
    }
    m.set_real_time(true);
    m
}

#[test]
fn a_hart_a_key_wakes_that_stops_and_goes_leaves_the_machine_running() {
    let mut m = loaded(STOPS_ON_A_KEY, 2);
    m.schedule(200, Hotplug::Remove(-1)).unwrap();
    let mut typed = false;
    for _ in 0..100 {
        let (outcome, _) = m.run_until_stalled(1000);
        if !matches!(outcome, Outcome::StepLimit) {
            assert!(matches!(outcome, Outcome::Exit { code: 1, .. }), "{outcome:?}");
            return;
        }
        m.take_stalled();
        match m.idle() {
            // The timer: a key 300 microseconds into the wait, as `live::turn` feeds it.
            Some(Idle::Until(t)) if !typed && t > 100_000 => {
                m.pass_idle(300);
                m.bus.console.feed("x");
                typed = true;
            }
            Some(Idle::Until(_)) => m.pass_idle(i64::MAX),
            Some(Idle::Outside) => panic!("waits on the outside world"),
            None => {}
        }
    }
    panic!("never finished");
}

#[test]
fn a_hart_a_key_wakes_that_waits_again_at_once_is_not_waited_on_from_outside() {
    let mut m = loaded(WAITS_TWICE, 1);
    m.bus.net.link = Some(Box::new(Silent));
    assert!(m.bus.listen(std::sync::Arc::new(|| {})));
    let mut typed = false;
    for _ in 0..100 {
        let (outcome, _) = m.run_until_stalled(1000);
        if !matches!(outcome, Outcome::StepLimit) {
            assert!(matches!(outcome, Outcome::Exit { code: 120, .. }), "{outcome:?}");
            return;
        }
        m.take_stalled();
        match m.idle() {
            Some(Idle::Outside) if !typed => {
                m.pass_idle(300);
                m.bus.console.feed("x");
                typed = true;
            }
            Some(Idle::Outside) => panic!(
                "waits on the outside world at {} with the key {} and hart 0 {}",
                m.time,
                if m.bus.console.input.is_empty() { "read" } else { "unread" },
                if m.boot_hart().waiting() { "waiting" } else { "running" }
            ),
            Some(Idle::Until(_)) => m.pass_idle(i64::MAX),
            None => {}
        }
    }
    panic!("never finished");
}
