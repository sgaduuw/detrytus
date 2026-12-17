//! A key typed while every hart waits in real time (a live console,
//! `Machine::set_real_time`) wakes a hart in the round it is fed: the
//! machine must not then report itself idle and wait on, for the next
//! frame or the timer (#192, Granny's review).

use detrytus_asm::assemble;
use detrytus_core::{Idle, Machine, Outcome};

const KEY_WAITER: &str = "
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
        lw    a0, 0(s1)
        bltz  a0, 2b              # CONSOLE_EMPTY: wait again
        li    t6, POWER
        sw    a0, 0(t6)
";

const KEY_OR_TIMER_WAITER: &str = "
        .equ  POWER, -39366
        .equ  IRQ, -255879
        .equ  CONSOLE_IN, -19680
        li    s0, IRQ
        li    t0, 1
        sw    t0, 9(s0)           # ENABLE(1): the console
        li    t0, 0t++0           # ie: external and the timer
        csrw  mie, t0
        li    t2, 0
        csrw  mtimecmph, t2
        csrr  t0, time
        li    t1, 1000000
        add   t0, t0, t1
        csrw  mtimecmp, t0
        li    s1, CONSOLE_IN
2:      wfi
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

fn loaded(source: &str) -> Machine {
    let mut m = Machine::new(729, 1);
    for (addr, tryte) in assemble(source, None).unwrap().trytes {
        m.bus.poke(addr, tryte);
    }
    m.set_real_time(true);
    m
}

#[test]
fn a_key_typed_while_waiting_on_the_outside_is_read_before_the_next_wait() {
    let mut m = loaded(KEY_WAITER);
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
            // As `live::turn` does: a key 300 microseconds into the wait.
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

#[test]
fn a_key_typed_while_waiting_for_a_timer_is_read_before_the_timer() {
    let mut m = loaded(KEY_OR_TIMER_WAITER);
    let mut typed = false;
    for _ in 0..100 {
        let (outcome, _) = m.run_until_stalled(1000);
        if !matches!(outcome, Outcome::StepLimit) {
            assert!(matches!(outcome, Outcome::Exit { code: 120, .. }), "{outcome:?}");
            return;
        }
        m.take_stalled();
        match m.idle() {
            Some(Idle::Until(_)) if !typed => {
                m.pass_idle(300);
                m.bus.console.feed("x");
                typed = true;
            }
            Some(Idle::Until(t)) => panic!(
                "waits until {t} at {} with the key {} and hart 0 {}",
                m.time,
                if m.bus.console.input.is_empty() { "read" } else { "unread" },
                if m.boot_hart().waiting() { "waiting" } else { "running" }
            ),
            Some(Idle::Outside) => panic!("waits on the outside world"),
            None => {}
        }
    }
    panic!("never finished");
}
