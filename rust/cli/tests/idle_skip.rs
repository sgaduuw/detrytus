//! The idle skip (`Machine::skip_idle_time`) must not carry the clock
//! past the round a block command finishes in. When every hart waits
//! in the round just before, and a timer is due later, the skip looks
//! at what is left to wake them: the command's wake must not be lost to
//! the timer (#114).

use detrytus_asm::assemble;
use detrytus_core::block::MemoryDisk;
use detrytus_core::latency::DeviceLatency;
use detrytus_core::packed::PackedRam;
use detrytus_core::ram::{Ram, TryteRam};
use detrytus_core::{Machine, Outcome};

/// Starts a one-block read, spends `PAD` nops and a counted loop, then
/// waits in `wfi` for the command's interrupt, with a timer 5,000 rounds
/// out as the only other thing that could wake it. The handler notes the
/// time it first runs at (s5), and the time just before the command (s6).
fn program(pad: usize, loop_count: i64) -> String {
    format!(
        "
        .equ  BLK, -275562
        .equ  LIST, 0
        .equ  COMMAND, 3
        .equ  ACK, 9
        .equ  IRQ, -255879
        .equ  CLAIM, -3
        .equ  COMPLETE, 0
        .equ  ENABLE2, 18
        .equ  POWER, -39366
        la    t0, handler
        csrw  mtvec, t0
        li    t0, 0t++0           # ie: external and timer
        csrw  mie, t0
        li    s0, IRQ
        li    t0, 1
        sw    t0, ENABLE2(s0)
        li    t2, 0
        csrw  mtimecmph, t2
        csrr  t0, time
        li    t1, 5000
        add   t0, t0, t1
        csrw  mtimecmp, t0
        li    s1, BLK
        la    t0, list
        sw    t0, LIST(s1)
        li    t0, 1
        li    t1, 0t+0
        csrw  mtstatus, t1
        csrr  s6, time
        sw    t0, COMMAND(s1)     # the store is the next round
{nops}        li    t0, {loop_count}
1:      addi  t0, t0, -1
        bnez  t0, 1b
        wfi
idle:   j     idle
handler:
        csrr  s5, time
        li    t6, POWER
        sw    zero, 0(t6)
list:   .word 1
",
        nops = "        nop\n".repeat(pad)
    )
}

/// The round the handler first ran in, and the round before the command:
/// the same on both RAM layouts.
fn run(latency: DeviceLatency, pad: usize, loop_count: i64) -> (i64, i64) {
    let tryte = run_on(TryteRam::default(), latency, pad, loop_count);
    let packed = run_on(PackedRam::new(729), latency, pad, loop_count);
    assert_eq!(tryte, packed, "TryteRam vs PackedRam");
    tryte
}

fn run_on<R: Ram>(ram: R, latency: DeviceLatency, pad: usize, loop_count: i64) -> (i64, i64) {
    let mut m = Machine::with_ram(729, 1, 1, ram);
    for (addr, tryte) in assemble(&program(pad, loop_count), None).unwrap().trytes {
        m.bus.poke(addr, tryte);
    }
    m.bus.block.disk = Some(Box::new(MemoryDisk::new(2)));
    m.bus.latency = latency;
    let outcome = m.run(100_000);
    assert!(matches!(outcome, Outcome::Exit { code: 0, .. }), "{outcome:?}");
    let reg = |name: &str| m.hart(0).unwrap().reg(name).unwrap();
    (reg("s5"), reg("s6"))
}

/// The wfi lands in each round from two before the command is due to two
/// after (the store is in the round after `s6`, so the command is due
/// 1,100 rounds after that, and the wfi is `pad + 2 * loop_count + 2`
/// rounds after the store): the handler must run when the command
/// finishes, never at the timer.
#[test]
fn a_block_command_finishing_wakes_a_machine_that_began_to_wait_the_round_before() {
    for pad in 0..5 {
        let (handled, before) = run(DeviceLatency::Realistic, pad, 548);
        let due = before + 1 + 1100;
        assert!(
            (due..due + 10).contains(&handled),
            "pad {pad}: command due at {due}, handler ran at {handled}"
        );
    }
}

/// Under `none` the command finishes the round after its store, so the
/// interrupt comes while the program is still in its nops, before the
/// loop and the `wfi`, whatever the pad: the handler runs one round
/// after the command is due. (No round before the finish can find every
/// hart waiting, since the issuing hart runs its store in the round
/// before, so the skip is not in play here; this pins the timing only.)
#[test]
fn with_no_device_latency_the_interrupt_comes_before_the_loop() {
    for pad in 0..5 {
        let (handled, before) = run(DeviceLatency::Dropped, pad, 548);
        let due = before + 1 + 1;
        assert_eq!(handled, due + 1, "pad {pad}: command due at {due}");
    }
}
