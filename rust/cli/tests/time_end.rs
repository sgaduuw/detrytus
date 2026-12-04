//! The clock and the compare past what the emulator counts (TIME_END = 3^39).
//! docs/isa.md 8.2: "A machine may count fewer than 54 trits, but it must
//! stop rather than wrap, and a compare value beyond what it counts is
//! never reached." A guest reaches 3^39 in a handful of steps by letting
//! wfi skip to a reachable compare just below it.
use detrytus_core::{Machine, Outcome};

const PROGRAM: &str = r#"
        .equ  POWER, -39366
        .equ  H27, 3812798742493
        la    t0, handler
        csrw  mtvec, t0
        li    t0, 531441            # 3^12: compare = 3^39 - 2, reachable
        csrw  mtimecmph, t0
        li    t0, -2
        csrw  mtimecmp, t0
        li    t0, 0t+0
        csrw  mie, t0
        csrw  mtstatus, t0
        wfi
1:      j     1b
handler:
        li    t0, H27               # (H27, H27): far beyond 3^39
        csrw  mtimecmph, t0
        csrw  mtimecmp, t0
        csrr  a3, timeh
        csrr  a4, time
        csrr  a2, mip
        tex   a0, a2, 1, 1          # 1 = timer pending
        li    t6, POWER
        sw    a0, 0(t6)
"#;

#[test]
fn a_compare_beyond_what_the_clock_counts_is_never_reached() {
    let image = detrytus_asm::assembler::assemble(PROGRAM, None).expect("assembles");
    let mut m = Machine::new(729, 1);
    for (&addr, &tryte) in &image.trytes {
        m.bus.poke(addr, tryte);
    }
    let outcome = m.run(10_000);
    let hart = m.boot_hart();
    let (high, low) = (hart.reg("a3").unwrap(), hart.reg("a4").unwrap());
    let w: i128 = 7_625_597_484_987;
    let read = high as i128 * w + low as i128;
    let time_end: i128 = 4_052_555_153_018_976_267; // 3^39
    // Precondition: the guest did drive the clock up to 3^39.
    assert!(read >= time_end - 10, "clock read {read}, setup did not reach 3^39");
    assert_eq!(read, time_end - 1, "the clock stops at 3^39 - 1 instead of passing it");
    let Outcome::Exit { code, .. } = outcome else { panic!("{outcome:?}") };
    assert_eq!(code, 0, "timer pending for a compare value beyond what the clock counts");
}
