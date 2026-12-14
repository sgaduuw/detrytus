//! Parallel mode (#114, stage 3): guest programs whose harts run on host
//! threads. Each asserts only what no schedule can change (a sum, an
//! exit code, the order of one hart's output, who trapped), and each
//! run is bounded in wall time, which only turns a hang into a failure:
//! a lost wake-up or a missed halt shows as one. Each test was seen to
//! fail against a broken variant of the parallel module (CONTEXT.md,
//! #114 stage 3, PR 2).

use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use detrytus_asm::assemble;
use detrytus_core::parallel::{Ended, Parallel, Report};

/// How long a run may take before the test fails.
const GIVE_UP: Duration = Duration::from_secs(20);

const PAGES: i64 = 10;

/// The hart controller, power and console, and a RAM page for data.
const PRELUDE: &str = r#"
        .equ  SLOTS, -59049       # hart h's slot is centred on SLOTS + 27*h
        .equ  LOCAL, -78732       # the accessing hart's own slot
        .equ  STATE, -12
        .equ  START_PC, -9
        .equ  CONTROL, -3
        .equ  POWER, -39366
        .equ  CONSOLE, -19683
        .equ  DATA, 19683         # RAM page 1's centre
"#;

/// Assemble `program` (after the prelude) and run it on `harts` harts:
/// the report, the console, and the machine for its RAM.
fn run(program: &str, harts: i64) -> (Report, String, Parallel) {
    let source = format!("{PRELUDE}{program}");
    load_and_run(&source, None, harts)
}

fn load_and_run(source: &str, file: Option<&str>, harts: i64) -> (Report, String, Parallel) {
    let image = assemble(source, file).expect("assembles");
    let mut m = Parallel::new(PAGES, 1958, harts);
    for (&addr, &tryte) in &image.trytes {
        m.bus().poke(addr, tryte);
    }
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let report = m.run();
        let console = m.bus().console.text();
        let _ = tx.send((report, console, m));
    });
    rx.recv_timeout(GIVE_UP).expect("the run ended in time")
}

/// The word at a physical address after the run.
fn word(m: &mut Parallel, addr: i64) -> i64 {
    m.bus().peek(addr, 3).expect("RAM")
}

/// Three harts count to 3N together, each N times by `lr`/`sc` on one
/// word and by `amoadd` on the next: no update is lost.
#[test]
fn harts_on_threads_count_exactly_with_lr_sc_and_amoadd() {
    const N: i64 = 20_000;
    let program = format!(
        r#"
        la    t1, count
        li    t2, 1
        li    s0, SLOTS + 27
        sw    t1, START_PC(s0)
        sw    t2, CONTROL(s0)
        li    s0, SLOTS - 27
        sw    t1, START_PC(s0)
        sw    t2, CONTROL(s0)
count:  li    s0, DATA            # counted by lr/sc
        li    s1, DATA + 3        # counted by amoadd
        li    s3, DATA + 6        # harts done
        li    s2, {N}
        li    t3, 1
1:      lr    t0, (s0)
        addi  t0, t0, 1
        sc    t1, t0, (s0)
        bnez  t1, 1b
        amoadd t0, t3, (s1)
        addi  s2, s2, -1
        bnez  s2, 1b
        amoadd t0, t3, (s3)
        csrr  t0, hartid
        bnez  t0, stop
2:      lw    t0, 0(s3)
        li    t1, 3
        bne   t0, t1, 2b
        li    t6, POWER
        sw    zero, 0(t6)
stop:   li    t1, LOCAL
        li    t0, -1
        sw    t0, CONTROL(t1)
"#
    );
    let (report, _, mut m) = run(&program, 3);
    assert_eq!(report.ended, Ended::Exit(0));
    assert_eq!(word(&mut m, 19683), 3 * N, "lr/sc");
    assert_eq!(word(&mut m, 19686), 3 * N, "amoadd");
    assert!(report.instret.keys().eq(&[-1, 0, 1]), "{:?}", report.instret);
}

/// examples/harts.s: the boot hart sleeps in `wfi` until a worker's
/// message rings its doorbell, twice; the greetings come in whichever
/// order the messages did.
#[test]
fn a_mailbox_message_wakes_a_hart_in_wfi() {
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/harts.s");
    let source = std::fs::read_to_string(file).unwrap();
    let (report, console, _) = load_and_run(&source, Some(file), 3);
    assert_eq!(report.ended, Ended::Exit(0));
    let (a, b) = ("hart -1 says hello\n", "hart +1 says hello\n");
    assert!(console == format!("{a}{b}") || console == format!("{b}{a}"), "{console:?}");
}

/// A hart in `wfi` with only its timer enabled wakes when the host's
/// clock reaches the compare, 3 ms on.
#[test]
fn the_timer_wakes_a_hart_in_wfi() {
    let program = r#"
        csrr  s0, time
        li    t0, 3000
        add   s0, s0, t0
        csrw  mtimecmp, s0
        li    t0, 0t+0            # ie trit 1: the timer ends a wfi
        csrw  mie, t0
1:      wfi
        csrr  t0, time
        blt   t0, s0, 1b          # early, as wfi may be
        li    t6, POWER
        li    a0, 5
        sw    a0, 0(t6)
"#;
    let (report, _, _) = run(program, 1);
    assert_eq!(report.ended, Ended::Exit(5));
    assert!(report.wall >= Duration::from_millis(3), "{:?}", report.wall);
}

/// Hart 0 reserves a word and waits in `wrs` with no deadline; hart 1
/// stores to it by `amoswap` some 2 ms after hart 0 says it reserved it.
/// Hart 0 must wake and go on. Its 50 µs re-check alone would pass this
/// too; that the store's own wake comes at once is checked in
/// core's `a_store_that_clears_an_epoch_wakes_a_wrs_sleeper`.
#[test]
fn a_store_wakes_a_hart_in_wrs() {
    let program = r#"
        li    s0, DATA            # the word
        li    s1, DATA + 3        # set once hart 0 has reserved it
        li    t1, SLOTS + 27
        la    t2, writer
        sw    t2, START_PC(t1)
        li    t2, 1
        sw    t2, CONTROL(t1)
        lr    t0, (s0)
        sw    t2, 0(s1)
1:      bnez  t0, 2f
        wrs   zero
        lr    t0, (s0)
        j     1b
2:      li    t6, POWER
        sw    t0, 0(t6)

writer: li    s0, DATA
        li    s1, DATA + 3
1:      lw    t0, 0(s1)
        beqz  t0, 1b
        csrr  t1, time
        li    t2, 2000
        add   t2, t1, t2
2:      csrr  t1, time
        blt   t1, t2, 2b
        li    t0, 7
        amoswap t1, t0, (s0)
3:      j     3b
"#;
    let (report, _, _) = run(program, 3);
    assert_eq!(report.ended, Ended::Exit(7));
}

/// Two harts print at once, hart 0 the alphabet in small letters 20
/// times, hart 1 in capitals: each hart's letters come out in its order.
#[test]
fn each_harts_console_output_keeps_its_order() {
    let program = r#"
        li    t1, SLOTS + 27
        la    t2, print
        sw    t2, START_PC(t1)
        li    t2, 1
        sw    t2, CONTROL(t1)
print:  csrr  s4, hartid
        li    s0, 'a'
        beqz  s4, 1f
        li    s0, 'A'
1:      li    s1, 20
        li    s2, CONSOLE
2:      li    s3, 0
3:      add   t0, s0, s3
        sw    t0, 0(s2)
        addi  s3, s3, 1
        li    t0, 26
        blt   s3, t0, 3b
        addi  s1, s1, -1
        bnez  s1, 2b
        li    t3, 1
        li    t1, DATA
        amoadd t0, t3, (t1)
        bnez  s4, 5f
4:      lw    t0, 0(t1)
        li    t2, 2
        bne   t0, t2, 4b
        li    t6, POWER
        sw    zero, 0(t6)
5:      j     5b
"#;
    let (report, console, _) = run(program, 3);
    assert_eq!(report.ended, Ended::Exit(0));
    let small: String = console.chars().filter(char::is_ascii_lowercase).collect();
    let capitals: String = console.chars().filter(char::is_ascii_uppercase).collect();
    assert_eq!(small, "abcdefghijklmnopqrstuvwxyz".repeat(20));
    assert_eq!(capitals, "ABCDEFGHIJKLMNOPQRSTUVWXYZ".repeat(20));
}

/// A trap with no handler on hart −1 ends the run and names hart −1,
/// while hart 0 runs on.
#[test]
fn an_unhandled_trap_names_its_hart() {
    let program = r#"
        li    t1, SLOTS - 27
        la    t2, bad
        sw    t2, START_PC(t1)
        li    t2, 1
        sw    t2, CONTROL(t1)
1:      j     1b
bad:    brk
"#;
    let (report, _, _) = run(program, 3);
    match report.ended {
        Ended::Unhandled { hart, cause, .. } => assert_eq!((hart, cause), (-1, 5)),
        other => panic!("ended {other:?}"),
    }
}

/// The A3 hazard under threads (CONTEXT.md, #114 stage 2): hart 1 reserves
/// a word, giving it a fresh epoch, and stops itself; hart 0 shares that
/// epoch by `lr`, clears it with a store of the same value, and restarts
/// hart 1 the moment it stops (hart 0 asks again and again, so it waits
/// on the devices' lock as the stop releases it), and hart 1's next `lr`
/// gives the word a fresh epoch again.
/// That must not be the one hart 0 saw, or hart 0's `sc` would succeed
/// across the store. 300 times; the exit code counts the `sc`s that did.
#[test]
fn a_hart_restarted_at_once_makes_no_epoch_it_made_before() {
    let program = r#"
        li    s0, DATA            # the word
        li    s1, DATA + 3        # how many lives reserved it
        li    s2, SLOTS + 27
        la    t0, life
        sw    t0, START_PC(s2)
        li    t2, 1
        sw    t2, CONTROL(s2)
        li    s3, 1               # the life to wait for
        li    s4, 300
        li    s5, 0               # sc that succeeded
1:      lw    t0, 0(s1)
        blt   t0, s3, 1b          # until it reserved the word
        lr    t1, (s0)            # its epoch, shared
        sw    t1, 0(s0)           # cleared, the value kept
        addi  s3, s3, 1
2:      sw    t2, CONTROL(s2)     # ignored while it runs: so restarted
        lw    t0, 0(s1)           # the moment it stops
        blt   t0, s3, 2b          # until its next life reserved the word
        sc    t4, t1, (s0)
        bnez  t4, 4f
        addi  s5, s5, 1
4:      addi  s4, s4, -1
        bnez  s4, 1b
        li    t6, POWER
        sw    s5, 0(t6)

life:   li    s0, DATA
        li    s1, DATA + 3
        li    t3, 1
        lr    t0, (s0)
        amoadd t0, t3, (s1)
        li    t1, LOCAL
        li    t0, -1
        sw    t0, CONTROL(t1)
"#;
    let (report, _, _) = run(program, 3);
    assert_eq!(report.ended, Ended::Exit(0), "sc succeeded across a store");
}

/// Hart +1 powers off while hart −1 spins on RAM alone and hart 0 sleeps
/// in `wfi` with nothing to wake it: both must end, and the run with +1's
/// code.
#[test]
fn power_off_from_one_hart_ends_the_others() {
    let program = r#"
        li    t2, 1
        li    t1, SLOTS - 27
        la    t0, spin
        sw    t0, START_PC(t1)
        sw    t2, CONTROL(t1)
        li    t1, SLOTS + 27
        la    t0, off
        sw    t0, START_PC(t1)
        sw    t2, CONTROL(t1)
1:      wfi
        j     1b
spin:   j     spin
off:    li    t1, DATA
        li    t0, 100000
2:      addi  t0, t0, -1          # a while, so the others are under way
        bnez  t0, 2b
        li    t6, POWER
        li    a0, 7
        sw    a0, 0(t6)
"#;
    let (report, _, _) = run(program, 3);
    assert_eq!(report.ended, Ended::Exit(7));
    assert!(report.instret.keys().eq(&[-1, 0, 1]), "{:?}", report.instret);
}

/// Hart 0 starts hart 1 and both stop themselves: no hart can run again,
/// so the run ends rather than wait for ever (decision D9).
#[test]
fn every_hart_stopped_ends_the_run() {
    let program = r#"
        li    t1, SLOTS + 27
        la    t2, stop
        sw    t2, START_PC(t1)
        li    t2, 1
        sw    t2, CONTROL(t1)
stop:   li    t1, LOCAL
        li    t0, -1
        sw    t0, CONTROL(t1)
"#;
    let (report, _, mut m) = run(program, 3);
    assert_eq!(report.ended, Ended::AllStopped);
    assert!(report.instret.keys().eq(&[0, 1]), "{:?}", report.instret);
    // Parallel mode reads a stop from the hart's state, under the lock;
    // the controller's queue of stops, rounds mode's, is drained, not
    // left to grow with every stop.
    assert_eq!(m.bus().harts.take_stops(), Vec::<i64>::new());
}
