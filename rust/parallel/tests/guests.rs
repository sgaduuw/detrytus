//! Parallel mode (#114, stage 3): guest programs whose harts run on host
//! threads. Each asserts only what no schedule can change (a sum, an
//! exit code, the order of one hart's output, who trapped), and each
//! run is bounded in wall time, which only turns a hang into a failure:
//! a lost wake-up or a missed halt shows as one. Each test was seen to
//! fail against a broken variant of this crate (CONTEXT.md,
//! #114 stage 3, PRs 2 and 3).
//!
//! Every test runs twice: interpreted, and with each hart's thread
//! compiling its code from the first visit (`interpreted::` and
//! `compiled::`; #114, stage 5, PR 4).

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;

use detrytus_asm::assemble;
use detrytus_core::block::{Disk, MemoryDisk};
use detrytus_core::latency::DeviceLatency;
use detrytus_core::machine::Hotplug;
use detrytus_core::net::{Loopback, Ready};
use detrytus_parallel::{Ended, Parallel, Report};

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

thread_local! {
    /// With the JIT, its threshold: set by `compiled::`'s tests.
    static JIT: Cell<Option<u32>> = const { Cell::new(None) };
}

/// A machine of `harts` harts, compiling as this test runs (`JIT`).
fn machine(harts: i64) -> Parallel {
    let mut m = Parallel::new(PAGES, 1958, harts);
    if let Some(hot) = JIT.get() {
        m.use_jit(hot);
    }
    m
}

/// Assemble `program` (after the prelude) and run it on `harts` harts:
/// the report, the console, and the machine for its RAM.
fn run(program: &str, harts: i64) -> (Report, String, Parallel) {
    run_on(program, harts, |_| ())
}

/// As `run`, with `setup` given the machine first: a disk, a link, a
/// hot-plug schedule.
fn run_on(
    program: &str,
    harts: i64,
    setup: impl FnOnce(&mut Parallel),
) -> (Report, String, Parallel) {
    let source = format!("{PRELUDE}{program}");
    load_and_run_on(&source, None, harts, setup)
}

fn load_and_run(source: &str, file: Option<&str>, harts: i64) -> (Report, String, Parallel) {
    load_and_run_on(source, file, harts, |_| ())
}

fn load_and_run_on(
    source: &str,
    file: Option<&str>,
    harts: i64,
    setup: impl FnOnce(&mut Parallel),
) -> (Report, String, Parallel) {
    let image = assemble(source, file).expect("assembles");
    let mut m = machine(harts);
    for (&addr, &tryte) in &image.trytes {
        m.bus().poke(addr, tryte);
    }
    setup(&mut m);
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

/// A hart that never reads `time` or waits, only spins, still takes its
/// timer interrupt: its thread reads the clock every 256 steps
/// (platform.md, Time).
fn the_timer_interrupts_a_spinning_hart() {
    let program = r#"
        la    t0, handler
        csrw  mtvec, t0
        csrr  s0, time
        li    t0, 2000
        add   s0, s0, t0
        csrw  mtimecmp, s0
        li    t0, 0t+0            # ie trit 1, and interrupts on
        csrw  mie, t0
        csrw  mtstatus, t0
1:      addi  s1, s1, 1
        j     1b
handler:
        li    a0, 7
        li    t6, POWER
        sw    a0, 0(t6)
"#;
    let (report, _, _) = run(program, 1);
    assert_eq!(report.ended, Ended::Exit(7));
}

/// Hart 0 reserves a word and waits in `wrs` with no deadline; hart 1
/// stores to it by `amoswap` some 2 ms after hart 0 says it reserved it.
/// Hart 0 must wake and go on. Its 50 µs re-check alone would pass this
/// too; that the store's own wake comes at once is checked in
/// src/tests.rs, `a_store_that_clears_an_epoch_wakes_a_wrs_sleeper`.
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
/// so the run ends rather than wait for ever (CONTEXT.md, #114 stage 3).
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

/// The block device and the interrupt controller, for the tests below.
const BLOCK: &str = r#"
        .equ  BLK, -275562
        .equ  LIST, 0
        .equ  COMMAND, 3
        .equ  STATUS, 6
        .equ  ACK, 9
        .equ  IRQ, -255879
        .equ  CLAIM, -3
        .equ  COMPLETE, 0
        .equ  ENABLE1, 9
        .equ  ENABLE2, 18
        .equ  ENABLE3, 27
"#;

/// Hart 0 writes a page to block 0 and reads it back into another, and
/// for each command sleeps in `wfi` until its interrupt, touching no
/// device meanwhile: the device thread alone can finish the command and
/// wake it. The second command is given after the device thread has
/// planned its sleep with nothing to do, so the command's store must
/// wake it to plan again.
fn a_block_command_wakes_a_hart_in_wfi(latency: DeviceLatency) -> Report {
    let program = format!(
        r#"{BLOCK}
        li    t0, 0t+00           # ie trit 2: an external interrupt ends a wfi
        csrw  mie, t0
        li    s0, IRQ
        li    t0, 1
        sw    t0, ENABLE2(s0)
        li    t0, 4242
        li    t1, DATA
        sw    t0, 0(t1)           # page 1's centre
        li    s1, BLK
        la    t0, out
        sw    t0, LIST(s1)
        li    t0, -1              # write page 1 to block 0
        call  block
        la    t0, in
        sw    t0, LIST(s1)
        li    t0, 1               # read block 0 into page 2
        call  block
        li    t1, DATA + 19683    # page 2's centre
        lw    a0, 0(t1)
        li    t6, POWER
        sw    a0, 0(t6)
block:  sw    t0, COMMAND(s1)
1:      wfi
        lw    t0, CLAIM(s0)
        beqz  t0, 1b
        sw    zero, ACK(s1)
        sw    t0, COMPLETE(s0)
        lw    t0, STATUS(s1)
        bnez  t0, fail
        ret
fail:   li    t6, POWER
        li    a0, 1
        sw    a0, 0(t6)
out:    .word 1
in:     .word 2
"#
    );
    let (report, _, _) = run_on(&program, 1, |m| {
        m.bus().block.disk = Some(Box::new(MemoryDisk::new(1)));
        m.bus().latency = latency;
    });
    assert_eq!(report.ended, Ended::Exit(4242), "{latency:?}");
    report
}

fn a_block_command_wakes_a_hart_in_wfi_with_no_device_latency() {
    a_block_command_wakes_a_hart_in_wfi(DeviceLatency::Dropped);
}

/// At parallel mode's figures (platform.md, Time and devices): 30 us
/// for a one-block command, so the run's two take at least 60 us.
fn a_block_command_wakes_a_hart_in_wfi_at_realistic_latency() {
    let report = a_block_command_wakes_a_hart_in_wfi(DeviceLatency::Realistic);
    assert!(report.wall >= Duration::from_micros(60), "{:?}", report.wall);
}

/// Over the loopback link, hart 0 sends a frame of 20 octets and only
/// then, 10 ms later, arms a buffer. The link has been looked at by then
/// (a device access at least 1 ms after the send looks if no one has),
/// so the frame waits: arming must hand it the frame. Then hart 0
/// sleeps in `wfi` until the receive's interrupt. The 10 ms leave a
/// wake the device thread planned for that look long past, which would
/// deliver the frame too if it came after the arming.
fn a_frame_that_waits_is_delivered_when_a_buffer_is_armed() {
    let program = format!(
        r#"{BLOCK}
        .equ  NET, -314928
        .equ  TX_ADDR, -12
        .equ  TX_LEN, -9
        .equ  TX_COMMAND, -6
        .equ  TX_STATUS, -3
        .equ  TX_ACK, 0
        .equ  RX_ADDR, 3
        .equ  RX_SIZE, 6
        .equ  RX_COMMAND, 9
        .equ  RX_STATUS, 12
        .equ  RX_LEN, 15
        li    s1, NET
        li    t0, DATA            # the frame: octets 1 to 20
        li    t1, 1
        li    t2, 21
1:      st    t1, 0(t0)
        addi  t0, t0, 1
        addi  t1, t1, 1
        blt   t1, t2, 1b
        li    t0, DATA
        sw    t0, TX_ADDR(s1)
        li    t0, 20
        sw    t0, TX_LEN(s1)
        li    t0, 1
        sw    t0, TX_COMMAND(s1)
2:      lw    t0, TX_STATUS(s1)   # busy until it is on the link
        bgtz  t0, 2b
        bnez  t0, fail
        sw    zero, TX_ACK(s1)
        csrr  t1, time
        li    t2, 10000
        add   t2, t1, t2
3:      csrr  t1, time
        blt   t1, t2, 3b
        lw    t0, RX_STATUS(s1)   # 10 ms on: the link has been looked at
        li    t0, 0t+00           # ie trit 2: an external interrupt ends a wfi
        csrw  mie, t0
        li    s0, IRQ
        li    t0, 1
        sw    t0, ENABLE3(s0)
        li    t0, DATA + 19683
        sw    t0, RX_ADDR(s1)
        li    t0, 100
        sw    t0, RX_SIZE(s1)
        li    t0, 1
        sw    t0, RX_COMMAND(s1)
4:      wfi
        lw    t0, CLAIM(s0)
        beqz  t0, 4b
        lw    t0, RX_STATUS(s1)
        bnez  t0, fail
        lw    a0, RX_LEN(s1)
        li    t6, POWER
        sw    a0, 0(t6)
fail:   li    t6, POWER
        li    a0, -1
        sw    a0, 0(t6)
"#
    );
    let (report, _, mut m) = run_on(&program, 1, |m| {
        m.bus().net.link = Some(Box::new(Loopback::default()));
    });
    assert_eq!(report.ended, Ended::Exit(20));
    let frame: Vec<i64> = (0..20).map(|i| m.bus().peek(2 * 19683 + i, 1).unwrap()).collect();
    assert_eq!(frame, (1..=20).collect::<Vec<i64>>());
}

/// A link with one frame for every look, 20 octets of 7, that does not
/// announce them: the machine looks every 1,000 microseconds.
#[derive(Default)]
struct Steady {
    gave: bool,
}

impl detrytus_core::net::Link for Steady {
    fn send(&mut self, _frame: &[u8]) {}

    fn receive(&mut self) -> Option<Vec<u8>> {
        self.gave = !self.gave;
        self.gave.then(|| vec![7; 20])
    }

    fn may_receive(&self) -> bool {
        true
    }
}

/// A reset takes a receive buffer back for good, whenever it comes. Each
/// round hart 0 gives a buffer, waits 0 to 1,900 microseconds while the
/// link brings a frame every 1,000, resets, and at once uses the
/// buffer's memory for a word of its own, as a kernel does with a page it
/// freed. Then it gives a second buffer: the next frame must go there,
/// and leave the word alone. DATA + 3 and DATA + 6 count the rounds whose
/// buffer was still given, and already filled, at the reset: both must
/// have happened, or the waits covered one side only.
fn a_reset_takes_a_buffer_back_whenever_it_comes() {
    const N: i64 = 100;
    let program = format!(
        r#"
        .equ  NET, -314928
        .equ  RX_ADDR, 3
        .equ  RX_SIZE, 6
        .equ  RX_COMMAND, 9
        .equ  RX_STATUS, 12
        .equ  RESET, 21
        .equ  FIRST, DATA + 19683
        .equ  SECOND, DATA + 2 * 19683
        li    s1, NET
        li    s0, DATA
        li    s2, 0               # the round
        li    s3, 1
        li    s4, FIRST
        li    s5, SECOND
        li    s6, -5000000        # no frame holds this
        li    t0, 100
round:  sw    zero, RESET(s1)     # no frame waits from the last round
        sw    t0, RX_SIZE(s1)
        sw    s4, RX_ADDR(s1)
        sw    s3, RX_COMMAND(s1)
        li    t0, 20
        rem   t0, s2, t0
        li    t1, 100
        mul   t0, t0, t1
        csrr  t1, time
        add   t1, t1, t0
1:      csrr  t2, time
        blt   t2, t1, 1b
        li    t3, 3               # still given: DATA + 3
        lw    t0, RX_STATUS(s1)
        bgtz  t0, 2f
        bnez  t0, fail
        li    t3, 6               # filled: DATA + 6
2:      add   t3, t3, s0
        lw    t0, 0(t3)
        addi  t0, t0, 1
        sw    t0, 0(t3)
        sw    zero, RESET(s1)
        lw    t0, RESET(s1)
        bnez  t0, fail
        fence i, rw
        sw    s6, 3(s4)           # the memory is hart 0's again
        st    zero, 0(s5)
        li    t0, 100
        sw    t0, RX_SIZE(s1)
        sw    s5, RX_ADDR(s1)
        fence rw, o
        sw    s3, RX_COMMAND(s1)
3:      lw    t0, RX_STATUS(s1)
        bgtz  t0, 3b
        bnez  t0, fail
        fence i, rw
        lw    t0, 3(s4)
        bne   t0, s6, fail
        lt    t0, 0(s5)
        li    t1, 7
        bne   t0, t1, fail
        li    t0, 100
        addi  s2, s2, 1
        li    t1, {N}
        blt   s2, t1, round
        li    t6, POWER
        sw    zero, 0(t6)
fail:   li    t6, POWER
        li    a0, 1
        sw    a0, 0(t6)
"#
    );
    let (report, _, mut m) = run_on(&program, 1, |m| {
        m.bus().net.link = Some(Box::new(Steady::default()));
    });
    assert_eq!(report.ended, Ended::Exit(0));
    let (given, filled) = (word(&mut m, 19686), word(&mut m, 19689));
    assert_eq!(given + filled, N);
    assert!(given > 0 && filled > 0, "{given} given, {filled} filled");
}

/// The same for a disk read: each round hart 0 reads block 0 (nines) into
/// a page, waits 0 to 59 microseconds of the 30 the read takes, resets,
/// and at once stores a word of its own there. 80 microseconds on, past
/// the read's time, the word is still there and nothing has finished.
/// DATA + 3 and DATA + 6 count the reads dropped and done at the reset.
fn a_reset_drops_a_disk_read_whenever_it_comes() {
    const N: i64 = 600;
    let program = format!(
        r#"{BLOCK}
        .equ  RESET, 21
        .equ  PENDING2, 15
        li    s1, BLK
        li    s0, DATA
        li    s2, 0               # the round
        li    s3, 1
        li    s4, DATA + 19683    # the page the read fills
        li    s5, IRQ
        li    s6, 12345           # not what the block holds
round:  sw    zero, 0(s4)
        la    t0, list
        sw    t0, LIST(s1)
        fence rw, o
        sw    s3, COMMAND(s1)
        li    t0, 60
        rem   t0, s2, t0
        csrr  t1, time
        add   t1, t1, t0
1:      csrr  t2, time
        blt   t2, t1, 1b
        sw    zero, RESET(s1)
        lw    t0, RESET(s1)
        bnez  t0, fail
        fence i, rw
        lw    t0, 0(s4)           # 0 if the read was dropped
        sw    s6, 0(s4)           # the page is hart 0's again
        li    t3, 3
        beqz  t0, 2f
        li    t3, 6
2:      add   t3, t3, s0
        lw    t0, 0(t3)
        addi  t0, t0, 1
        sw    t0, 0(t3)
        csrr  t1, time
        addi  t1, t1, 80
3:      csrr  t2, time
        blt   t2, t1, 3b
        lw    t0, STATUS(s1)
        bnez  t0, fail
        lw    t0, PENDING2(s5)
        bnez  t0, fail
        lw    t0, 0(s4)
        bne   t0, s6, fail
        addi  s2, s2, 1
        li    t1, {N}
        blt   s2, t1, round
        li    t6, POWER
        sw    zero, 0(t6)
fail:   li    t6, POWER
        li    a0, 1
        sw    a0, 0(t6)
list:   .word 2
"#
    );
    let (report, _, mut m) = run_on(&program, 1, |m| {
        let mut disk = MemoryDisk::new(1);
        disk.write(0, &[9; 19683]);
        m.bus().block.disk = Some(Box::new(disk));
    });
    assert_eq!(report.ended, Ended::Exit(0));
    let (dropped, done) = (word(&mut m, 19686), word(&mut m, 19689));
    assert_eq!(dropped + done, N);
    assert!(dropped > 0 && done > 0, "{dropped} dropped, {done} done");
}

/// Hot-plug at host times (#175 included): hart 1 is plugged in at
/// 0, hart 0 starts it, its removal is asked for at 0.5 s while it runs,
/// and it is plugged in again at 1 s, which is announced only when it
/// stops. Hart 0 notes each event, lets hart 1 stop at 1.5 s, and then
/// finds it stopped, not absent, and starts it again: it powers off.
/// That hart 0 started hart 1 before 0.5 s is the one thing a host could
/// upset, by holding hart 0's thread that long; the run says so.
fn hot_plug_keeps_a_hart_plugged_in_again_while_its_removal_waits() {
    let program = r#"
        .equ  EVENT, -33
        .equ  NOTES, DATA + 3
        li    s0, SLOTS + 27      # hart 1's slot
        li    s1, LOCAL
        li    s2, NOTES
1:      lw    t0, STATE(s0)       # plugged in at 0
        bltz  t0, 1b
        lw    t0, EVENT(s1)       # ADDED + 3 * 1
        sw    t0, 0(s2)
        la    t0, worker
        sw    t0, START_PC(s0)
        li    t0, 1
        sw    t0, CONTROL(s0)
        csrr  t0, time
        li    t1, 500000
        bge   t0, t1, late
2:      lw    t0, EVENT(s1)       # its removal asked for, at 0.5 s
        beqz  t0, 2b
        sw    t0, 3(s2)
3:      csrr  t0, time            # plugged in again at 1 s
        li    t1, 1500000
        blt   t0, t1, 3b
        lw    t0, EVENT(s1)       # not announced while it runs: 0
        sw    t0, 6(s2)
        li    t0, DATA
        li    t1, 1
        sw    t1, 0(t0)           # hart 1 may stop
4:      lw    t0, STATE(s0)       # until it has
        bgtz  t0, 4b
        sw    t0, 9(s2)           # STOPPED (0), not ABSENT (-1)
        lw    t0, EVENT(s1)       # ADDED + 3 * 1, at its stop
        sw    t0, 12(s2)
        la    t0, again
        sw    t0, START_PC(s0)
        li    t0, 1
        sw    t0, CONTROL(s0)
5:      j     5b
late:   li    t6, POWER
        li    a0, -1
        sw    a0, 0(t6)

worker: li    t0, DATA
1:      lw    t1, 0(t0)
        beqz  t1, 1b
        li    t1, LOCAL
        li    t0, -1
        sw    t0, CONTROL(t1)
again:  li    t6, POWER
        li    a0, 7
        sw    a0, 0(t6)
"#;
    let (report, _, mut m) = run_on(program, 1, |m| {
        m.schedule(0, Hotplug::Add(1)).unwrap();
        m.schedule(500_000, Hotplug::Remove(1)).unwrap();
        m.schedule(1_000_000, Hotplug::Add(1)).unwrap();
    });
    assert_ne!(report.ended, Ended::Exit(-1), "the host held hart 0 for 0.5 s: no verdict");
    assert_eq!(report.ended, Ended::Exit(7));
    let notes: Vec<i64> = (1..=5).map(|i| word(&mut m, 19683 + 3 * i)).collect();
    // ADDED + 3h is 4, REMOVAL_REQUESTED + 3h is 2.
    assert_eq!(notes, [4, 2, 0, 0, 4], "events and the state after the stop");
    assert!(report.instret.keys().eq(&[0, 1]), "{:?}", report.instret);
}

/// A hart plugged in at 3 ms raises hart 0's external interrupt with its
/// event (EVENT_HART is 0): hart 0, asleep in `wfi` with nothing else to
/// wake it, must be woken by the device thread making the change.
fn a_hot_plug_event_wakes_a_hart_in_wfi() {
    let program = r#"
        .equ  EVENT, -33
        li    t0, 0t+00           # ie trit 2: an external interrupt ends a wfi
        csrw  mie, t0
        li    s1, LOCAL
1:      wfi
        lw    a0, EVENT(s1)
        beqz  a0, 1b
        li    t6, POWER
        sw    a0, 0(t6)
"#;
    let (report, _, _) = run_on(program, 1, |m| m.schedule(3000, Hotplug::Add(1)).unwrap());
    assert_eq!(report.ended, Ended::Exit(4), "ADDED + 3 * 1");
    assert!(report.wall >= Duration::from_millis(3), "{:?}", report.wall);
}

/// The command's thread keeps the console (`Parallel::run_with`): hart 0
/// sleeps in `wfi` for console input, which the test's thread feeds some
/// 5 ms on; the feed must wake it. Once the run has ended, the console
/// is no longer the command's to touch.
fn console_input_fed_by_the_running_thread_wakes_a_hart_in_wfi() {
    let program = format!(
        r#"{BLOCK}
        li    t0, 0t+00           # ie trit 2: an external interrupt ends a wfi
        csrw  mie, t0
        li    s0, IRQ
        li    t0, 1
        sw    t0, ENABLE1(s0)
1:      wfi
        lw    t0, CLAIM(s0)
        beqz  t0, 1b
        li    t1, CONSOLE + 3     # the input
        lw    a0, 0(t1)
        li    t6, POWER
        sw    a0, 0(t6)
"#
    );
    let image = assemble(&format!("{PRELUDE}{program}"), None).expect("assembles");
    let mut m = machine(1);
    for (&addr, &tryte) in &image.trytes {
        m.bus().poke(addr, tryte);
    }
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let report = m.run_with(|tend| {
            thread::sleep(Duration::from_millis(5));
            assert_eq!(tend.devices(|bus| bus.console.feed("A")), Some(()));
            while tend.devices(|_| ()).is_some() {
                thread::sleep(Duration::from_millis(1));
            }
        });
        let _ = tx.send(report);
    });
    let report = rx.recv_timeout(GIVE_UP).expect("the run ended in time");
    assert_eq!(report.ended, Ended::Exit('A' as i64));
}

/// The command's thread hands a frame to the network device itself
/// (`Tend::devices`) once hart 0 has armed a buffer, and then leaves the
/// devices alone: the frame must go into the buffer within that call, as
/// when a hart's access arms the buffer, since nothing else will look
/// (no link, no device thread wake planned, hart 0 in `wfi`).
fn a_frame_the_running_thread_hands_in_fills_an_armed_buffer() {
    let program = format!(
        r#"{BLOCK}
        .equ  NET, -314928
        .equ  RX_ADDR, 3
        .equ  RX_SIZE, 6
        .equ  RX_COMMAND, 9
        .equ  RX_STATUS, 12
        .equ  RX_LEN, 15
        li    s1, NET
        li    t0, 0t+00           # ie trit 2: an external interrupt ends a wfi
        csrw  mie, t0
        li    s0, IRQ
        li    t0, 1
        sw    t0, ENABLE3(s0)
        li    t0, DATA
        sw    t0, RX_ADDR(s1)
        li    t0, 100
        sw    t0, RX_SIZE(s1)
        li    t0, 1
        sw    t0, RX_COMMAND(s1)
1:      wfi
        lw    t0, CLAIM(s0)
        beqz  t0, 1b
        lw    t0, RX_STATUS(s1)
        bnez  t0, fail
        lw    a0, RX_LEN(s1)
        li    t6, POWER
        sw    a0, 0(t6)
fail:   li    t6, POWER
        li    a0, -1
        sw    a0, 0(t6)
"#
    );
    let image = assemble(&format!("{PRELUDE}{program}"), None).expect("assembles");
    let mut m = machine(1);
    for (&addr, &tryte) in &image.trytes {
        m.bus().poke(addr, tryte);
    }
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let report = m.run_with(|tend| {
            while tend.devices(|bus| bus.net.armed.is_none()) == Some(true) {
                thread::sleep(Duration::from_millis(1));
            }
            tend.devices(|bus| bus.net.arrive((1..=20).collect()));
        });
        let _ = tx.send(report);
    });
    let report = rx.recv_timeout(GIVE_UP).expect("the run ended in time");
    assert_eq!(report.ended, Ended::Exit(20));
}

/// Hart 0 first waits in `wfi` for a block command, so the device thread
/// has run and planned its sleep with nothing due. A buffer is armed,
/// and then hart 0 sends a frame to itself over the loopback link and
/// sleeps in `wfi`, touching no device but to take each interrupt: the
/// device thread alone must wake for the send's end, and look at the
/// link as the send ends (#192), so the frame fills the armed buffer
/// with no scheduled look, which a loopback link does not get.
fn the_device_thread_finishes_a_send_and_looks_at_the_link_for_a_hart_in_wfi() {
    let program = format!(
        r#"{BLOCK}
        .equ  NET, -314928
        .equ  TX_ADDR, -12
        .equ  TX_LEN, -9
        .equ  TX_COMMAND, -6
        .equ  TX_ACK, 0
        .equ  RX_ADDR, 3
        .equ  RX_SIZE, 6
        .equ  RX_COMMAND, 9
        .equ  RX_STATUS, 12
        .equ  RX_LEN, 15
        .equ  RX_ACK, 18
        li    s1, NET
        li    t0, DATA            # the frame: octets 1 to 20
        li    t1, 1
        li    t2, 21
1:      st    t1, 0(t0)
        addi  t0, t0, 1
        addi  t1, t1, 1
        blt   t1, t2, 1b
        li    t0, 0t+00           # ie trit 2: an external interrupt ends a wfi
        csrw  mie, t0
        li    s0, IRQ
        li    t0, 1
        sw    t0, ENABLE2(s0)
        sw    t0, ENABLE3(s0)
        li    s2, BLK
        la    t0, list
        sw    t0, LIST(s2)
        li    t0, -1              # write page 1 to block 0
        sw    t0, COMMAND(s2)
0:      wfi
        lw    t0, CLAIM(s0)
        beqz  t0, 0b
        sw    zero, ACK(s2)
        sw    t0, COMPLETE(s0)
        li    t0, DATA + 19683
        sw    t0, RX_ADDR(s1)
        li    t0, 100
        sw    t0, RX_SIZE(s1)
        li    t0, 1
        sw    t0, RX_COMMAND(s1)  # armed: no frame waits
        li    t0, DATA
        sw    t0, TX_ADDR(s1)
        li    t0, 20
        sw    t0, TX_LEN(s1)
        li    t0, 1
        sw    t0, TX_COMMAND(s1)
3:      wfi
        lw    t0, CLAIM(s0)
        beqz  t0, 3b
        sw    zero, TX_ACK(s1)
        sw    t0, COMPLETE(s0)
        lw    t0, RX_STATUS(s1)
        bgtz  t0, 3b              # the frame has not come yet
        bnez  t0, fail
        lw    a0, RX_LEN(s1)
        li    t6, POWER
        sw    a0, 0(t6)
fail:   li    t6, POWER
        li    a0, -1
        sw    a0, 0(t6)
list:   .word 1
"#
    );
    let (report, _, _) = run_on(&program, 1, |m| {
        m.bus().block.disk = Some(Box::new(MemoryDisk::new(1)));
        m.bus().net.link = Some(Box::new(Loopback::default()));
        m.bus().latency = DeviceLatency::Dropped;
    });
    assert_eq!(report.ended, Ended::Exit(20));
}

/// The outside world: a link on which one frame of 20 octets turns up
/// once `come` is set, whether anyone looks or not. It does not announce
/// the frame, so the machine must look for it on a schedule.
struct Later {
    come: Arc<AtomicBool>,
    frame: Option<Vec<u8>>,
}

impl detrytus_core::net::Link for Later {
    fn send(&mut self, _: &[u8]) {}
    fn receive(&mut self) -> Option<Vec<u8>> {
        if !self.come.load(Ordering::Acquire) {
            return None;
        }
        self.frame.take()
    }
    fn may_receive(&self) -> bool {
        true
    }
}

/// The outside world as a link that announces its frames (#192): as
/// `Later`, but it hands the machine's `ready` to the test, which calls
/// it once the frame has come, and it counts the looks made before the
/// frame came. A machine that is told of frames needs only one of those,
/// the look at the start for frames that came before it asked.
struct Announced {
    later: Later,
    ready: Arc<Mutex<Option<Ready>>>,
    early: Arc<AtomicUsize>,
}

impl detrytus_core::net::Link for Announced {
    fn send(&mut self, _: &[u8]) {}
    fn receive(&mut self) -> Option<Vec<u8>> {
        if !self.later.come.load(Ordering::Acquire) {
            self.early.fetch_add(1, Ordering::Relaxed);
        }
        self.later.receive()
    }
    fn may_receive(&self) -> bool {
        true
    }
    fn wake_with(&mut self, ready: Ready) -> bool {
        *self.ready.lock().unwrap() = Some(ready);
        true
    }
}

/// Hart 0 arms a buffer and sleeps in `wfi` with no device touched;
/// `link`'s frame turns up once the buffer is armed and `arrive` has
/// been called on the test's thread, which then leaves the devices
/// alone: only the device thread can bring the frame in and wake the
/// hart. The run's report.
fn a_hart_in_wfi_waits_for_a_frame_from(
    link: impl detrytus_core::net::Link + 'static,
    arrive: impl FnOnce() + Send + 'static,
) -> Report {
    let program = format!(
        r#"{BLOCK}
        .equ  NET, -314928
        .equ  RX_ADDR, 3
        .equ  RX_SIZE, 6
        .equ  RX_COMMAND, 9
        .equ  RX_STATUS, 12
        .equ  RX_LEN, 15
        li    s1, NET
        li    t0, 0t+00           # ie trit 2: an external interrupt ends a wfi
        csrw  mie, t0
        li    s0, IRQ
        li    t0, 1
        sw    t0, ENABLE3(s0)
        li    t0, DATA
        sw    t0, RX_ADDR(s1)
        li    t0, 100
        sw    t0, RX_SIZE(s1)
        li    t0, 1
        sw    t0, RX_COMMAND(s1)
1:      wfi
        lw    t0, CLAIM(s0)
        beqz  t0, 1b
        lw    t0, RX_STATUS(s1)
        bnez  t0, fail
        lw    a0, RX_LEN(s1)
        li    t6, POWER
        sw    a0, 0(t6)
fail:   li    t6, POWER
        li    a0, -1
        sw    a0, 0(t6)
"#
    );
    let image = assemble(&format!("{PRELUDE}{program}"), None).expect("assembles");
    let mut m = machine(1);
    for (&addr, &tryte) in &image.trytes {
        m.bus().poke(addr, tryte);
    }
    m.bus().net.link = Some(Box::new(link));
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let report = m.run_with(|tend| {
            while tend.devices(|bus| bus.net.armed.is_none()) == Some(true) {
                thread::sleep(Duration::from_millis(1));
            }
            arrive();
        });
        let _ = tx.send(report);
    });
    rx.recv_timeout(GIVE_UP).expect("the run ended in time")
}

/// A link that does not announce its frames (`Later`): only the device
/// thread's look at it every `POLL_ROUNDS` microseconds can bring the
/// frame in.
fn the_device_thread_looks_at_a_link_that_does_not_announce_for_a_hart_in_wfi() {
    let come = Arc::new(AtomicBool::new(false));
    let later = Later { come: Arc::clone(&come), frame: Some((1..=20).collect()) };
    let report = a_hart_in_wfi_waits_for_a_frame_from(later, move || {
        come.store(true, Ordering::Release);
    });
    assert_eq!(report.ended, Ended::Exit(20));
}

/// A link that announces its frames (`Announced`) is looked at when it
/// says a frame has come, and not on a schedule: the frame comes 5 ms
/// after the buffer is armed, five scheduled looks' worth, and none of
/// them may be made; only the one look at the start (#192).
fn the_device_thread_looks_at_a_link_when_it_announces_a_frame_for_a_hart_in_wfi() {
    let come = Arc::new(AtomicBool::new(false));
    let ready = Arc::new(Mutex::new(None::<Ready>));
    let early = Arc::new(AtomicUsize::new(0));
    let link = Announced {
        later: Later { come: Arc::clone(&come), frame: Some((1..=20).collect()) },
        ready: Arc::clone(&ready),
        early: Arc::clone(&early),
    };
    let report = a_hart_in_wfi_waits_for_a_frame_from(link, move || {
        thread::sleep(Duration::from_millis(5));
        come.store(true, Ordering::Release);
        if let Some(ready) = ready.lock().unwrap().as_ref() {
            ready();
        }
    });
    assert_eq!(report.ended, Ended::Exit(20));
    let early = early.load(Ordering::Relaxed);
    assert_eq!(early, 1, "looked at {early} times before it announced a frame, not once");
}

/// The command's closure panics (`run_with`): the run must still end and
/// join every thread of the machine, as when any other thread panics, so
/// none is left behind; the machine's bus is then the caller's again.
fn a_panic_in_run_with_leaves_no_thread_of_the_machine_running() {
    let source = format!("{PRELUDE}1:      wfi\n        j     1b\n");
    let image = assemble(&source, None).expect("assembles");
    let mut m = machine(1);
    for (&addr, &tryte) in &image.trytes {
        m.bus().poke(addr, tryte);
    }
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let run = std::panic::AssertUnwindSafe(|| m.run_with(|_| panic!("the command failed")));
        let _ = std::panic::catch_unwind(run);
        let free = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            m.bus();
        }));
        let _ = tx.send(free.is_ok());
    });
    let free = rx.recv_timeout(GIVE_UP).expect("run_with returned or unwound in time");
    assert!(free, "a thread of the machine still holds it");
}

/// Assemble `program` (after the prelude) on one hart and run it with
/// `main` keeping it from the command's side (`run_with`): the report.
fn run_tended(
    program: &str,
    main: impl FnOnce(&detrytus_parallel::Tend) + Send + 'static,
) -> Report {
    let image = assemble(&format!("{PRELUDE}{program}"), None).expect("assembles");
    let mut m = machine(1);
    for (&addr, &tryte) in &image.trytes {
        m.bus().poke(addr, tryte);
    }
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(m.run_with(main));
    });
    rx.recv_timeout(GIVE_UP).expect("the run ended in time")
}

/// `Tend::wait` waits out its time while the run goes on, and `stop`
/// ends a run that would never end itself, as Ctrl-] does.
fn tend_stop_ends_a_run_that_waits_said_was_going_on() {
    let (tx, rx) = mpsc::channel();
    let report = run_tended("1:      j     1b\n", move |tend| {
        let _ = tx.send(tend.wait(Duration::from_millis(20)));
        tend.stop();
        let _ = tx.send(tend.wait(GIVE_UP));
    });
    assert_eq!(report.ended, Ended::Stopped);
    assert!(!rx.recv().unwrap(), "wait said a spinning run had ended");
    assert!(rx.recv().unwrap(), "wait did not see the stop");
}

/// `Tend::wait` returns as the run ends, not when its time is up: a run
/// that powers off at once ends long before a wait of `GIVE_UP` would.
fn tend_wait_returns_when_the_run_ends() {
    let (tx, rx) = mpsc::channel();
    let report = run_tended("li t0, POWER\n li t1, 7\n sw t1, 0(t0)\n", move |tend| {
        let start = std::time::Instant::now();
        let ended = tend.wait(GIVE_UP);
        let _ = tx.send((ended, start.elapsed()));
    });
    assert_eq!(report.ended, Ended::Exit(7));
    let (ended, took) = rx.recv().unwrap();
    assert!(ended);
    assert!(took < GIVE_UP / 2, "wait took {took:?}");
}

/// `use_host_entropy`: hart 0's `entropy` reads come from the host, so
/// two runs with one seed read different words; without it they read
/// the same. (Two host reads of 27 random trits agreeing: 1 in 3^27.)
fn host_entropy_differs_between_runs_where_a_seed_repeats() {
    let program = "csrr t1, entropy\n li t0, DATA\n sw t1, 0(t0)\n li t0, POWER\n sw zero, 0(t0)\n";
    let read = |host: bool| {
        let (report, _, mut m) = run_on(program, 1, |m| {
            if host {
                m.use_host_entropy();
            }
        });
        assert_eq!(report.ended, Ended::Exit(0));
        word(&mut m, 19683)
    };
    assert_eq!(read(false), read(false), "a seed must repeat its stream");
    assert_ne!(read(true), read(true), "host entropy repeated a word");
}

/// `use_host_entropy` reaches a hart that hart 0 starts, as
/// `Machine::use_host_entropy` does for rounds mode: its reads differ
/// between runs where a seed repeats. Hart 0 waits for hart 1 to stop
/// (STATE 0) before it powers off; the stop is made under the devices'
/// lock after hart 1's store, so the store is seen.
fn host_entropy_reaches_a_started_hart() {
    let program = "
        li    s0, SLOTS + 27
        la    t2, reader
        sw    t2, START_PC(s0)
        li    t2, 1
        sw    t2, CONTROL(s0)
1:      lw    t0, STATE(s0)
        bnez  t0, 1b
        li    t0, POWER
        sw    zero, 0(t0)
reader: csrr  t1, entropy
        li    t0, DATA
        sw    t1, 0(t0)
        li    t0, -1
        li    t1, LOCAL
        sw    t0, CONTROL(t1)
";
    let read = |host: bool| {
        // Three harts, so that hart +1 is present (0, -1, +1).
        let (report, _, mut m) = run_on(program, 3, |m| {
            if host {
                m.use_host_entropy();
            }
        });
        assert_eq!(report.ended, Ended::Exit(0));
        word(&mut m, 19683)
    };
    assert_eq!(read(false), read(false), "a seed must repeat its stream");
    assert_ne!(read(true), read(true), "host entropy repeated a word");
}

/// Each test above, as one of `interpreted` and one of `compiled`.
macro_rules! both {
    ($($test:ident),* $(,)?) => {
        mod interpreted {
            $(#[test]
            fn $test() {
                super::$test();
            })*
        }
        mod compiled {
            $(#[test]
            fn $test() {
                super::JIT.set(Some(1));
                super::$test();
            })*
        }
    };
}

both!(
    harts_on_threads_count_exactly_with_lr_sc_and_amoadd,
    a_mailbox_message_wakes_a_hart_in_wfi,
    the_timer_wakes_a_hart_in_wfi,
    the_timer_interrupts_a_spinning_hart,
    a_store_wakes_a_hart_in_wrs,
    each_harts_console_output_keeps_its_order,
    an_unhandled_trap_names_its_hart,
    a_hart_restarted_at_once_makes_no_epoch_it_made_before,
    power_off_from_one_hart_ends_the_others,
    every_hart_stopped_ends_the_run,
    a_block_command_wakes_a_hart_in_wfi_with_no_device_latency,
    a_block_command_wakes_a_hart_in_wfi_at_realistic_latency,
    a_frame_that_waits_is_delivered_when_a_buffer_is_armed,
    a_reset_takes_a_buffer_back_whenever_it_comes,
    a_reset_drops_a_disk_read_whenever_it_comes,
    hot_plug_keeps_a_hart_plugged_in_again_while_its_removal_waits,
    a_hot_plug_event_wakes_a_hart_in_wfi,
    console_input_fed_by_the_running_thread_wakes_a_hart_in_wfi,
    a_frame_the_running_thread_hands_in_fills_an_armed_buffer,
    the_device_thread_finishes_a_send_and_looks_at_the_link_for_a_hart_in_wfi,
    the_device_thread_looks_at_a_link_that_does_not_announce_for_a_hart_in_wfi,
    the_device_thread_looks_at_a_link_when_it_announces_a_frame_for_a_hart_in_wfi,
    a_panic_in_run_with_leaves_no_thread_of_the_machine_running,
    tend_stop_ends_a_run_that_waits_said_was_going_on,
    tend_wait_returns_when_the_run_ends,
    host_entropy_differs_between_runs_where_a_seed_repeats,
    host_entropy_reaches_a_started_hart,
);
