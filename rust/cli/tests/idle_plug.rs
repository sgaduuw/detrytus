//! A hot-plug change due the round after every hart starts waiting in
//! real time wakes a hart that round: the machine must not report itself
//! idle, waiting on the outside world (#192, Granny's review).

use detrytus_asm::assemble;
use detrytus_core::{Hotplug, Idle, Machine, Outcome};

const PLUG_WAITER: &str = "
        .equ  LOCAL, -78732
        .equ  POWER, -39366
        .equ  EVENT, -33
        li    t0, 0t+00           # ie trit 2: an external interrupt ends a wfi
        csrw  mie, t0
        li    s1, LOCAL
1:      wfi
        lw    a0, EVENT(s1)
        beqz  a0, 1b
        li    t6, POWER
        sw    a0, 0(t6)
";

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

fn loaded() -> Machine {
    let mut m = Machine::new(729, 1);
    for (addr, tryte) in assemble(PLUG_WAITER, None).unwrap().trytes {
        m.bus.poke(addr, tryte);
    }
    m
}

#[test]
fn a_plug_due_the_round_after_every_hart_waits_is_not_waited_on_from_outside() {
    let mut probe = loaded();
    while !probe.boot_hart().waiting() {
        assert!(probe.step().is_none());
    }
    let waits_from = probe.time;
    let mut m = loaded();
    m.schedule(waits_from + 1, Hotplug::Add(1)).unwrap();
    m.bus.net.link = Some(Box::new(Silent));
    assert!(m.bus.listen(std::sync::Arc::new(|| {})));
    m.set_real_time(true);
    for _ in 0..100 {
        let (outcome, _) = m.run_until_stalled(1000);
        if !matches!(outcome, Outcome::StepLimit) {
            assert!(matches!(outcome, Outcome::Exit { code: 4, .. }), "{outcome:?}");
            return;
        }
        m.take_stalled();
        match m.idle() {
            Some(Idle::Outside) => panic!(
                "waits on the outside world at {} with hart 0 {}",
                m.time,
                if m.boot_hart().waiting() { "waiting" } else { "running" }
            ),
            Some(Idle::Until(_)) => m.pass_idle(i64::MAX),
            None => {}
        }
    }
    panic!("never finished");
}
