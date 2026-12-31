//! The JIT on hart threads (#114, stage 5, PR 4): what compiled code
//! must keep where harts run at once. Each program counts what it must
//! never see and powers off with the count, and each run is bounded in
//! wall time. Every hart compiles its code from the first visit.

use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use detrytus_asm::assemble;
use detrytus_core::bus::Bus;
use detrytus_core::packed::PackedRam;
use detrytus_core::{Machine, Outcome};
use detrytus_jit::Jit;
use detrytus_parallel::{Ended, Parallel, Report};

/// How long a run may take before the test fails.
const GIVE_UP: Duration = Duration::from_secs(60);

const PAGES: i64 = 10;

/// The hart controller, power, console, and RAM pages for data.
const PRELUDE: &str = r#"
        .equ  SLOTS, -59049       # hart h's slot is centred on SLOTS + 27*h
        .equ  LOCAL, -78732       # the accessing hart's own slot
        .equ  START_PC, -9
        .equ  CONTROL, -3
        .equ  POWER, -39366
        .equ  DATA, 19683         # RAM page 1's centre
"#;

/// Hart 0 starts harts +1 and -1 at `work`, then works itself.
const START_TWO: &str = r#"
        la    t1, work
        li    t2, 1
        li    s0, SLOTS + 27
        sw    t1, START_PC(s0)
        sw    t2, CONTROL(s0)
        li    s0, SLOTS - 27
        sw    t1, START_PC(s0)
        sw    t2, CONTROL(s0)
"#;

/// Assemble `program` after the prelude and run it on `harts` harts,
/// compiled from the first visit (`jit`) or interpreted.
fn run(program: &str, harts: i64, jit: bool) -> (Report, String) {
    let image = assemble(&format!("{PRELUDE}{program}"), None).expect("assembles");
    let mut m = Parallel::new(PAGES, 1958, harts);
    if jit {
        m.use_jit(1);
    }
    for (&addr, &tryte) in &image.trytes {
        m.bus().poke(addr, tryte);
    }
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let report = m.run();
        let console = m.bus().console.text();
        let _ = tx.send((report, console));
    });
    rx.recv_timeout(GIVE_UP).expect("the run ended in time")
}

/// Three harts store to their own lane of the same words at once, a
/// tryte each with `st` and four with `bst` over spans that share their
/// end words, and read each store back: no store may be lost, which a
/// compare-and-swap that failed taken for one that stored would do
/// (isa.md 5.5: a tryte store never loses a neighbour's). Hart h's lane
/// is h from each word's centre; its span starts 4 (h + 1) past SPANS.
#[test]
fn harts_storing_to_lanes_of_the_same_words_lose_no_store() {
    const N: i64 = 60_000;
    let program = format!(
        r#"
        .equ  WORDS, DATA          # 9 words, harts on lanes -1, 0 and +1
        .equ  SPANS, DATA + 81     # 12 trytes, a 4-tryte span a hart
        .equ  LOST, DATA + 243     # stores read back changed
        .equ  DONE, DATA + 324     # harts done
{START_TWO}
work:   csrr  s1, hartid
        li    s2, {N}
        li    s5, 9001
        li    t5, 1
        add   s6, s1, s1           # this hart's span: SPANS + 4 h + 4
        add   s6, s6, s6
        li    t6, SPANS + 4
        add   s6, s6, t6
1:      rem   t0, s2, s5           # this round's tryte
        li    s3, WORDS
        add   s3, s3, s1
        li    s4, 9
2:      st    t0, 0(s3)
        lt    t3, 0(s3)
        beq   t3, t0, 3f
        li    t4, LOST
        amoadd t4, t5, (t4)
3:      addi  s3, s3, 3
        addi  s4, s4, -1
        bnez  s4, 2b
        li    t1, 7                # this round's 32 bits: 7 N + h
        mul   t1, t1, s2
        add   t1, t1, s1
        addi  t1, t1, 1
        bst   t1, 0(s6)
        bld   t3, 0(s6)
        beq   t3, t1, 4f
        li    t4, LOST
        amoadd t4, t5, (t4)
4:      addi  s2, s2, -1
        bnez  s2, 1b
        li    t4, DONE
        amoadd t4, t5, (t4)
        bnez  s1, stop
5:      li    t4, DONE
        lw    t4, 0(t4)
        li    t3, 3
        bne   t4, t3, 5b
        li    t4, LOST
        lw    a0, 0(t4)
        li    t6, POWER
        sw    a0, 0(t6)
stop:   li    t1, LOCAL
        li    t0, -1
        sw    t0, CONTROL(t1)
"#
    );
    let (report, _) = run(&program, 3, true);
    assert_eq!(report.ended, Ended::Exit(0), "stores read back changed");
    for h in [-1, 0, 1] {
        assert!(report.instret[&h] > N * 40, "hart {h} ran its rounds: {:?}", report.instret);
    }
}

/// Coherence across a binary store that meets another hart's `lr`
/// part-way (Granny's I2 on PR 3). Hart 0 makes one `bst` a round over
/// words W1 and W2, X its first tryte, in W1, writing round r's value
/// to X exactly once; first it stores to W2's other end, clearing the
/// epoch there. Hart -1 reserves W2 again and again. Hart +1 waits to
/// see round r's value at X, then `lt r1, X` (it), `st X, b`,
/// `lt r2, X`: r2 may not be r's value, and once both are done X must
/// hold b, as hart 0's one write came before b. A store redone after a
/// mid-store epoch writes X twice and can break either.
#[test]
fn a_binary_store_writes_each_tryte_once_while_another_hart_reserves() {
    const ROUNDS: i64 = 30_000;
    let program = format!(
        r#"
        .equ  X, DATA - 1          # W1's first tryte; W1 is DATA
        .equ  W2, DATA + 3
        .equ  ACK, DATA + 81       # rounds hart +1 has done
        .equ  BAD, DATA + 162      # what no round may see
        .equ  STOP, DATA + 243
        .equ  DONE, DATA + 324
{START_TWO}
        li    s2, 1                # the round
        li    s3, {ROUNDS}
        li    t5, 1
        li    s5, 256
1:      li    t0, W2
        st    s2, 1(t0)            # W2's last tryte: clears its epoch
        rem   t1, s2, s5           # X's byte this round, never last round's
        li    t0, X
        bst   t1, 0(t0)
        li    t4, ACK
2:      lw    t2, 0(t4)
        bne   t2, s2, 2b
        fence r, r                 # hart +1's store to X, before its ACK
        lt    t2, 0(t0)            # hart +1's b, not this round's value
        bne   t2, t1, 3f
        li    t4, BAD
        amoadd t4, t5, (t4)
3:      addi  s2, s2, 1
        addi  s3, s3, -1
        bnez  s3, 1b
        li    t4, STOP
        sw    t5, 0(t4)
4:      li    t4, DONE
        lw    t4, 0(t4)
        li    t3, 2
        bne   t4, t3, 4b
        li    t4, BAD
        lw    a0, 0(t4)
        li    t6, POWER
        sw    a0, 0(t6)

work:   csrr  s1, hartid
        li    t5, 1
        li    t4, STOP
        li    t0, W2
        bgtz  s1, observe
5:      lr    t1, (t0)             # hart -1: reserve W2, again and again
        lw    t2, 0(t4)
        beqz  t2, 5b
        j     done

observe:
        li    s2, 1
        li    s3, {ROUNDS}
        li    s5, 256
        li    t0, X
6:      rem   t1, s2, s5
        li    s6, -1
        sub   s6, s6, t1           # b: negative, never a byte
7:      lt    t2, 0(t0)            # wait for this round's value
        bne   t2, t1, 7b
        lt    t2, 0(t0)            # r1
        st    s6, 0(t0)
        lt    t3, 0(t0)            # r2
        bne   t2, t1, 8f
        bne   t3, t2, 8f
        li    t4, BAD
        amoadd t4, t5, (t4)
8:      li    t4, ACK
        fence w, w                 # the store to X first
        sw    s2, 0(t4)
        addi  s2, s2, 1
        addi  s3, s3, -1
        bnez  s3, 6b

done:   li    t4, DONE
        amoadd t4, t5, (t4)
        li    t1, LOCAL
        li    t0, -1
        sw    t0, CONTROL(t1)
"#
    );
    let (report, _) = run(&program, 3, true);
    assert_eq!(report.ended, Ended::Exit(0), "a tryte of a binary store written twice");
    assert!(report.instret[&1] > ROUNDS * 8, "hart +1 ran its rounds: {:?}", report.instret);
}

/// One hart's work, the same in any schedule: word, tryte, binary and
/// network loads and stores, arithmetic, AMOs, `lr`/`sc`, fences, reads
/// of `instret`, and code it rewrites, `fence.i`, and runs. It powers
/// off with its checksum.
const ONE_HART: &str = r#"
        .equ  SLOT, 39366           # RAM page 2: code written at run time
        li    s0, DATA
        li    s1, 300
        li    s2, 0
        li    s5, 9001
1:      mul   t0, s1, s1            # words
        rem   t0, t0, s5
        li    t3, 27
        mv    t4, s0
2:      sw    t0, 0(t4)
        lw    t1, 0(t4)
        add   s2, s2, t1
        addi  t4, t4, 3
        addi  t3, t3, -1
        bnez  t3, 2b
        st    s1, 100(s0)           # trytes, every lane
        st    t0, 101(s0)
        lt    t1, 100(s0)
        add   s2, s2, t1
        lt    t1, 99(s0)
        add   s2, s2, t1
        bst   t0, 121(s0)           # binary and network order
        bld   t1, 120(s0)
        add   s2, s2, t1
        bstn  s1, 131(s0)
        bldnh t1, 132(s0)
        add   s2, s2, t1
        li    t4, DATA + 300        # atomics, fences
        amoadd t1, s1, (t4)
        add   s2, s2, t1
        addi  t4, t4, 3
        lr    t1, (t4)
        addi  t1, t1, 2
        sc    t2, t1, (t4)
        add   s2, s2, t2
        fence w, r
        csrr  t1, instret
        add   s2, s2, t1
        fence
        addi  s1, s1, -1
        bnez  s1, 1b
        li    s3, 40                # code: run, rewrite, fence.i, run
3:      la    t0, SLOT
        jalr  ra, 0(t0)
        addi  s3, s3, -1
        bnez  s3, 3b
        la    t0, tmpl
        lw    t1, 0(t0)
        la    t0, SLOT
        sw    t1, 0(t0)
        fence.i
        li    s3, 40
4:      la    t0, SLOT
        jalr  ra, 0(t0)
        addi  s3, s3, -1
        bnez  s3, 4b
        li    t6, POWER
        sw    s2, 0(t6)
tmpl:   addi  s2, s2, 5
        .org  SLOT
        addi  s2, s2, 1
        jalr  r0, 0(ra)
"#;

/// What a run of ONE_HART leaves: its exit code, hart 0's instructions,
/// and the data it wrote.
type Left = (i64, i64, Vec<i64>);

fn data(peek: impl FnMut(i64) -> i64) -> Vec<i64> {
    (19_683 - 3..19_683 + 310).chain(39_366 - 3..39_366 + 6).map(peek).collect()
}

/// ONE_HART on one hart's thread, compiled or interpreted.
fn on_a_thread(jit: bool) -> Left {
    let image = assemble(&format!("{PRELUDE}{ONE_HART}"), None).expect("assembles");
    let mut m = Parallel::new(PAGES, 1958, 1);
    if jit {
        m.use_jit(1);
    }
    for (&addr, &tryte) in &image.trytes {
        m.bus().poke(addr, tryte);
    }
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let report = m.run();
        let data = data(|a| m.bus().peek(a, 1).unwrap());
        let _ = tx.send((report, data));
    });
    let (report, data) = rx.recv_timeout(GIVE_UP).expect("the run ended in time");
    let Ended::Exit(code) = report.ended else { panic!("ended {:?}", report.ended) };
    (code, report.instret[&0], data)
}

/// The same deterministic program gives the same result on one hart's
/// thread, compiled, as in rounds mode on packed RAM, compiled, and as
/// on the thread interpreted: exit code, instructions retired, memory.
#[test]
fn one_hart_compiled_on_its_thread_agrees_with_rounds_mode() {
    let image = assemble(&format!("{PRELUDE}{ONE_HART}"), None).expect("assembles");
    let mut m = Machine::with_ram(PAGES, 1958, 1, PackedRam::new(PAGES));
    m.set_accelerator(Some(Box::new(Jit::<Bus<PackedRam>>::with_threshold(1))));
    for (&addr, &tryte) in &image.trytes {
        m.bus.poke(addr, tryte);
    }
    let Outcome::Exit { code, .. } = m.run(10_000_000) else { panic!("rounds mode did not exit") };
    let rounds = (code, m.boot_hart().instret, data(|a| m.bus.peek(a, 1).unwrap()));
    assert!(rounds.1 > 40_000, "it ran ({})", rounds.1);
    let compiled = on_a_thread(true);
    assert_eq!(compiled, rounds, "compiled on a thread against rounds mode");
    assert_eq!(on_a_thread(false), rounds, "interpreted on a thread against rounds mode");
}

/// Hart +1 runs a routine until it is compiled; hart 0 then rewrites
/// its first instruction and raises a flag; hart +1 sees the flag, runs
/// `fence.i`, and calls the routine again: it must run the new code,
/// not the compiled old (isa.md 7.12). The RAM's count of code writes
/// sees hart 0's store here; `fence.i` drops compiled code even where
/// that count missed one (`Hart::code_drops`; the miss itself is made
/// in jit/tests/port_like.rs).
#[test]
fn fence_i_after_another_harts_code_write_runs_the_new_code() {
    let program = format!(
        r#"
        .equ  SLOT, 39366          # RAM page 2: the routine
        .equ  FLAG, DATA
        .equ  READY, DATA + 3
        .equ  RESULT, DATA + 6
        .equ  DONE, DATA + 9
{START_TWO}
        li    t4, READY
1:      lw    t1, 0(t4)
        beqz  t1, 1b
        la    t0, new
        lw    t1, 0(t0)
        la    t0, SLOT
        sw    t1, 0(t0)
        fence w, w
        li    t4, FLAG
        li    t1, 1
        sw    t1, 0(t4)
        li    t4, DONE
2:      lw    t1, 0(t4)
        beqz  t1, 2b
        li    t4, RESULT
        lw    a0, 0(t4)
        li    t6, POWER
        sw    a0, 0(t6)

work:   csrr  t1, hartid
        bltz  t1, stop
        li    s3, 2000
3:      la    t0, SLOT
        jalr  ra, 0(t0)
        addi  s3, s3, -1
        bnez  s3, 3b
        li    t4, READY
        li    t1, 1
        sw    t1, 0(t4)
        li    t4, FLAG
4:      lw    t1, 0(t4)
        beqz  t1, 4b
        fence.i
        addi  t2, t2, 1
        addi  t2, t2, 1
        addi  t2, t2, 1
        addi  t2, t2, 1
        addi  t2, t2, 1
        addi  t2, t2, 1
        addi  t2, t2, 1
        addi  t2, t2, 1
        addi  t2, t2, 1
        addi  t2, t2, 1
        addi  t2, t2, 1
        addi  t2, t2, 1
        la    t0, SLOT          # past the steps interpreted after fence.i
        jalr  ra, 0(t0)
        li    t4, RESULT
        sw    a0, 0(t4)
        li    t4, DONE
        li    t1, 1
        sw    t1, 0(t4)
stop:   li    t1, LOCAL
        li    t0, -1
        sw    t0, CONTROL(t1)
new:    addi  a0, zero, 2
        .org  SLOT
        addi  a0, zero, 1
        jalr  r0, 0(ra)
"#
    );
    let (report, _) = run(&program, 3, true);
    assert_eq!(report.ended, Ended::Exit(2), "the old code ran after fence.i");
}

/// Harts +1 and -1 call a routine on RAM page 2 until it is compiled,
/// then run a loop on page 0, compiled; hart 0 rewrites the routine's
/// first word, as an exec writes a program's frames, while they wait,
/// then lets them go on. The write drops only the blocks compiled from
/// page 2 (#203): each of harts +1 and -1 drops its lookaside's one
/// block of the routine and no other, and runs its loop compiled. Hart
/// 0 compiled nothing from page 2 and drops nothing. Each hart's `fence
/// r, r` after seeing the flag orders its later look at the RAM's count
/// after hart 0's write, so no hart can finish before it sees the write.
///
/// The harts share one store of compiled code, so which hart compiles
/// each of page 2's blocks, and when, is a matter of timing. So hart -1
/// starts only once hart +1 has called the routine, and hart 0's code
/// and the harts' wait are on pages of their own: hart -1 finds the
/// routine's one block compiled.
///
/// A hart's wait spins count toward its `instret` too, so the test
/// bounds every instruction the hart interpreted, spins included, not
/// the loop's alone: under the loop's 150,000 steps, the loop cannot
/// have run interpreted.
#[test]
fn a_code_write_on_one_page_keeps_other_harts_code_from_other_pages() {
    let program = r#"
        .equ  SLOT, 39366          # RAM page 2: the routine
        .equ  MAIN, 59049          # RAM page 3: hart 0's code
        .equ  WAIT, 78732          # RAM page 4: where harts +1 and -1 wait
        .equ  FLAG, DATA
        .equ  READY, DATA + 3
        .equ  DONE, DATA + 6
        la    t0, main
        jalr  r0, 0(t0)

work:   li    s3, 50
3:      li    t0, SLOT
        jalr  ra, 0(t0)
        addi  s3, s3, -1
        bnez  s3, 3b
        li    t4, READY
        li    t5, 1
        amoadd t3, t5, (t4)
        la    t0, wait
        jalr  r0, 0(t0)
loop:   li    s3, 50000
5:      addi  t0, t0, 1
        addi  s3, s3, -1
        bnez  s3, 5b
        li    t4, DONE
        amoadd t3, t5, (t4)
        li    t1, LOCAL
        li    t0, -1
        sw    t0, CONTROL(t1)
new:    addi  a0, zero, 2

        .org  SLOT
        addi  a0, zero, 1
        jalr  r0, 0(ra)

        .org  MAIN
main:   la    t1, work             # hart +1, then once it is ready, hart -1
        li    t2, 1
        li    s0, SLOTS + 27
        sw    t1, START_PC(s0)
        sw    t2, CONTROL(s0)
        li    t4, READY
1:      lw    t3, 0(t4)
        bne   t3, t2, 1b
        li    s0, SLOTS - 27
        sw    t1, START_PC(s0)
        sw    t2, CONTROL(s0)
        li    t2, 2
2:      lw    t3, 0(t4)
        bne   t3, t2, 2b
        la    t0, new
        lw    t1, 0(t0)
        li    t0, SLOT
        sw    t1, 0(t0)
        fence w, w
        li    t4, FLAG
        li    t1, 1
        sw    t1, 0(t4)
        li    t4, DONE
6:      lw    t1, 0(t4)
        bne   t1, t2, 6b
        li    t6, POWER
        sw    zero, 0(t6)

        .org  WAIT
wait:   li    t4, FLAG
4:      lw    t1, 0(t4)
        beqz  t1, 4b
        fence r, r
        la    t0, loop
        jalr  r0, 0(t0)
"#;
    let (report, _) = run(program, 3, true);
    assert_eq!(report.ended, Ended::Exit(0), "{report:?}");
    for h in [-1, 1] {
        assert_eq!(report.drops[&h], 1, "hart {h} dropped only the routine's block: {report:?}");
        let interpreted = report.instret[&h] - report.compiled[&h];
        assert!(interpreted < 150_000, "hart {h} ran its 150,000-step loop compiled: {report:?}");
    }
    assert_eq!(report.drops[&0], 0, "hart 0 compiled nothing from page 2: {report:?}");
}

/// The report counts, per hart number, the instructions compiled code
/// ran, of those it retired: nearly all of a loop with the JIT, none
/// without. The guest litmus tests rest on this to know their shapes
/// ran compiled (#114 stage 5, PR 5).
#[test]
fn the_report_counts_each_harts_compiled_instructions() {
    let program = r#"
        .equ  DONE, DATA
        la    t1, work
        li    t2, 1
        li    s0, SLOTS - 27
        sw    t1, START_PC(s0)
        sw    t2, CONTROL(s0)
work:   li    s2, 50000
        li    t5, 1
1:      addi  t0, t0, 1
        addi  s2, s2, -1
        bnez  s2, 1b
        li    t4, DONE
        amoadd t3, t5, (t4)
        csrr  s1, hartid
        bnez  s1, stop
        li    t0, 2
2:      lw    t3, 0(t4)
        bne   t3, t0, 2b
        li    t6, POWER
        sw    zero, 0(t6)
stop:   li    t1, LOCAL
        li    t0, -1
        sw    t0, CONTROL(t1)
"#;
    let (report, _) = run(program, 2, true);
    assert_eq!(report.ended, Ended::Exit(0));
    assert!(report.compiled.keys().eq(report.instret.keys()), "{report:?}");
    for (h, &n) in &report.instret {
        let compiled = report.compiled[h];
        assert!(n > 150_000, "hart {h} ran its loop: {report:?}");
        assert!(compiled <= n && compiled * 10 >= n * 9, "hart {h}, compiled: {report:?}");
    }
    let (report, _) = run(program, 2, false);
    assert_eq!(report.ended, Ended::Exit(0));
    assert!(report.compiled.keys().eq(report.instret.keys()), "{report:?}");
    assert!(report.compiled.values().all(|&n| n == 0), "interpreted: {report:?}");
}

/// Each hart's work in `harts_running_one_loop_compile_it_once`: a loop
/// of calls, so that it is many blocks (a call's return is entered
/// afresh), then a count of harts done; hart 0 waits for every hart and
/// powers off. With more than one hart, hart 0 starts the others first.
fn one_loop(harts: i64) -> String {
    loop_program(harts, "")
}

/// `one_loop`, with `fence.i` before the count steps down: every pass
/// of the loop fences.
fn fencing_loop(harts: i64) -> String {
    loop_program(harts, "fence.i")
}

/// The loop of `one_loop`, with `fence` (an instruction or nothing)
/// before `addi s2, s2, -1`.
fn loop_program(harts: i64, fence: &str) -> String {
    let start = if harts > 1 { START_TWO } else { "" };
    let calls: String = (1..=12).map(|n| format!("        jal   ra, f{n}\n")).collect();
    let functions: String =
        (1..=12).map(|n| format!("f{n}:    addi  t0, t0, {n}\n        ret\n")).collect();
    format!(
        r#"
        .equ  DONE, DATA
{start}
work:   li    s2, 50000
        li    t5, 1
1:
{calls}
        {fence}
        addi  s2, s2, -1
        bnez  s2, 1b
        li    t4, DONE
        amoadd t3, t5, (t4)
        csrr  s1, hartid
        bnez  s1, stop
        li    t0, {harts}
2:      lw    t3, 0(t4)
        bne   t3, t0, 2b
        li    t6, POWER
        sw    zero, 0(t6)
stop:   li    t1, LOCAL
        li    t0, -1
        sw    t0, CONTROL(t1)
{functions}
"#
    )
}

/// Three harts run the same loop, compiled: the code is compiled once,
/// by whichever hart comes to each block first, and the others run it
/// (#203). Their compiles, summed, are one hart's for the same program,
/// plus the code where their paths part (hart 0's start of the others
/// and its wait, the others' entry at `work` and their stop). A hart
/// that comes to a block another is compiling waits for it, so each is
/// compiled once; which hart compiles it is a matter of timing, so the
/// bound is under two harts' worth: a hart compiling a copy of its own,
/// as each did before #203, makes about three (85 against one hart's 28
/// on 2026-12-31; shared, 31 or 32). The loop makes enough calls that its
/// blocks outnumber those where the paths part.
#[test]
fn harts_running_one_loop_compile_it_once() {
    let (one, _) = run(&one_loop(1), 1, true);
    assert_eq!(one.ended, Ended::Exit(0), "{one:?}");
    let alone: i64 = one.compiles.values().sum();
    let (report, _) = run(&one_loop(3), 3, true);
    assert_eq!(report.ended, Ended::Exit(0), "{report:?}");
    for h in [-1, 0, 1] {
        assert!(report.compiled[&h] > 100_000, "hart {h} ran its loop compiled: {report:?}");
    }
    let together: i64 = report.compiles.values().sum();
    assert!(together < 2 * alone, "{together} compiles, one hart alone {alone}: {report:?}");
}

/// Harts that run `fence.i` on every pass of a loop still compile it
/// once between them (#203, PR 3): a `fence.i` drops the fencing hart's
/// own lookaside and keeps the store, and a block it finds there is
/// checked against its code and kept. Before, each fence retired every
/// set, so each pass compiled the loop again, on every hart. One hart
/// fencing compiles under twice what it does without a fence; three
/// harts together compile under twice what one does alone (on 2026-12-31 18
/// to 20 against 13, and 45 to 47 with a store each).
#[test]
fn harts_that_fence_between_runs_of_a_loop_compile_it_once() {
    let (plain, _) = run(&one_loop(1), 1, true);
    assert_eq!(plain.ended, Ended::Exit(0), "{plain:?}");
    let plain: i64 = plain.compiles.values().sum();
    let (one, _) = run(&fencing_loop(1), 1, true);
    assert_eq!(one.ended, Ended::Exit(0), "{one:?}");
    let alone: i64 = one.compiles.values().sum();
    assert!(alone < 2 * plain, "{alone} compiles fencing, {plain} without: {one:?}");
    let (report, _) = run(&fencing_loop(3), 3, true);
    assert_eq!(report.ended, Ended::Exit(0), "{report:?}");
    for h in [-1, 0, 1] {
        assert!(report.compiled[&h] > 100_000, "hart {h} ran its loop compiled: {report:?}");
    }
    let together: i64 = report.compiles.values().sum();
    assert!(together < 2 * alone, "{together} compiles, one hart alone {alone}: {report:?}");
}

/// Hart 0 runs `work` until it is compiled, then starts hart +1 there:
/// hart +1 finds every block it runs compiled, in the store that every
/// hart and every life of one shares, and compiles none (#203).
///
/// Hart +1 runs only code hart 0 ran first, and nothing compiles on its
/// page while it does. Hart 0 goes on compiling as hart +1 starts, and
/// a block it compiles on hart +1's page could be one hart +1 comes to,
/// so hart 0's own code is on a page of its own. So is `poke`, which
/// makes every device store, hart +1's stop too: compiled code leaves a
/// device store to the interpreter, and the JIT is asked again past it.
#[test]
fn a_hart_started_after_another_ran_its_code_compiles_none_of_it() {
    let program = r#"
        .equ  MAIN, 39366           # RAM page 2: hart 0's code
        .equ  DONE, DATA
        la    t0, main
        jalr  r0, 0(t0)

work:   li    s2, 50000
2:      addi  t0, t0, 1
        addi  s2, s2, -1
        bnez  s2, 2b
        csrr  s1, hartid
        bnez  s1, 3f
        ret
3:      li    t4, DONE
        li    t5, 1
        sw    t5, 0(t4)
        li    a0, LOCAL + CONTROL
        li    a1, -1
        la    t0, poke
        jalr  ra, 0(t0)

        .org  MAIN
poke:   sw    a1, 0(a0)             # a1 to device address a0
        ret
main:   la    t0, work              # an entry of its own, as hart +1's
        jalr  ra, 0(t0)
        li    a0, SLOTS + 27 + START_PC
        la    a1, work
        la    t0, poke
        jalr  ra, 0(t0)
        li    a0, SLOTS + 27 + CONTROL
        li    a1, 1
        la    t0, poke
        jalr  ra, 0(t0)
        li    t4, DONE
1:      lw    t3, 0(t4)
        beqz  t3, 1b
        li    t6, POWER
        sw    zero, 0(t6)
"#;
    let (report, _) = run(program, 3, true);
    assert_eq!(report.ended, Ended::Exit(0), "{report:?}");
    assert!(report.compiled[&1] > 100_000, "hart +1 ran `work` compiled: {report:?}");
    assert_eq!(report.compiles[&1], 0, "hart +1 compiled none of it: {report:?}");
}

/// Hart 0 rewrites a routine's first instruction again and again, to
/// `addi a0, zero, 1` and to `addi a0, zero, 2` in turn, while harts
/// +1 and -1 call it: each write is followed by `fence w, w` and a bump
/// of a generation word, and hart 0 writes again only once both have
/// seen the last. Every call must return 1 or 2, old code or new, as
/// the harts run no `fence.i` until the end (isa.md 7.12). Then each
/// reads the last generation, `fence r, r` and `fence.i`, and calls the
/// routine once more: it must run the last version written. An odd
/// number of writes leaves the routine other than it began. Compiled
/// code for the page is shared by the harts (#203), so one hart's
/// compiling, retiring and finding of it races the others'.
#[test]
fn a_page_rewritten_again_and_again_while_others_run_it() {
    const WRITES: i64 = 201;
    let program = format!(
        r#"
        .equ  SLOT, 39366          # RAM page 2: the routine
        .equ  GEN, DATA            # writes made
        .equ  SEEN, DATA + 81      # hart h's at SEEN + 3h: last GEN seen, plus 1
        .equ  RESULT, DATA + 162   # hart h's at RESULT + 3h
        .equ  BAD, DATA + 243      # calls that returned neither 1 nor 2
        .equ  DONE, DATA + 324
{START_TWO}
        la    t0, one
        lw    s4, 0(t0)
        la    t0, two
        lw    s5, 0(t0)
        li    s2, 0                # the generation
1:      addi  t2, s2, 1            # wait until both harts have seen it
        li    t4, SEEN - 3
2:      lw    t1, 0(t4)
        bne   t1, t2, 2b
        li    t4, SEEN + 3
3:      lw    t1, 0(t4)
        bne   t1, t2, 3b
        addi  s2, s2, 1
        li    t0, SLOT             # s5 is the version to write: 2 first
        sw    s5, 0(t0)
        mv    t1, s5
        mv    s5, s4
        mv    s4, t1
        fence w, w
        li    t4, GEN
        sw    s2, 0(t4)
        li    t2, {WRITES}
        bne   s2, t2, 1b
        li    t4, DONE
        li    t2, 2
5:      lw    t1, 0(t4)
        bne   t1, t2, 5b
        fence r, r
        li    t4, BAD
        lw    a0, 0(t4)
        li    t4, RESULT - 3       # the last version, 2, on both
        lw    t1, 0(t4)
        addi  t1, t1, -2
        beqz  t1, 6f
        addi  a0, a0, 1000
6:      li    t4, RESULT + 3
        lw    t1, 0(t4)
        addi  t1, t1, -2
        beqz  t1, 7f
        addi  a0, a0, 1000
7:      li    t6, POWER
        sw    a0, 0(t6)

work:   csrr  s1, hartid
        add   s6, s1, s1           # 3h
        add   s6, s6, s1
        li    t5, 1
8:      li    t0, SLOT
        jalr  ra, 0(t0)
        addi  t1, a0, -1           # (a0 - 1)(a0 - 2) is 0 for 1 and 2
        addi  t2, a0, -2
        mul   t1, t1, t2
        beqz  t1, 9f
        li    t4, BAD
        amoadd t3, t5, (t4)
9:      li    t4, GEN
        lw    t1, 0(t4)
        addi  t2, t1, 1
        li    t4, SEEN
        add   t4, t4, s6
        sw    t2, 0(t4)
        li    t2, {WRITES}
        bne   t1, t2, 8b
        fence r, r
        fence.i
        li    t0, SLOT
        jalr  ra, 0(t0)
        li    t4, RESULT
        add   t4, t4, s6
        sw    a0, 0(t4)
        li    t4, DONE
        amoadd t3, t5, (t4)
        li    t1, LOCAL
        li    t0, -1
        sw    t0, CONTROL(t1)
one:    addi  a0, zero, 1
two:    addi  a0, zero, 2
        .org  SLOT
        addi  a0, zero, 1
        jalr  r0, 0(ra)
"#
    );
    let (report, _) = run(&program, 3, true);
    assert_eq!(
        report.ended,
        Ended::Exit(0),
        "1000 a hart that ran old code after fence.i, \
         1 a call that returned neither version: {report:?}"
    );
    for h in [-1, 1] {
        assert!(report.compiled[&h] > 0, "hart {h} ran compiled: {report:?}");
        assert!(report.drops[&h] > 0, "hart {h} dropped retired shared code: {report:?}");
    }
}

/// A loop whose one jump lands on a load from a device, which compiled
/// code leaves to the interpreter: the code after it runs compiled.
#[test]
fn a_loop_that_starts_with_a_device_load_runs_compiled_after_it() {
    let row = "        addi  a0, a0, 1\n".repeat(100);
    let program = format!(
        r#"
        li    s0, LOCAL
        li    s2, 2000
1:      lw    t0, CONTROL(s0)
{row}
        addi  s2, s2, -1
        bnez  s2, 1b
        li    t6, POWER
        sw    zero, 0(t6)
"#
    );
    let (report, _) = run(&program, 1, true);
    assert_eq!(report.ended, Ended::Exit(0));
    assert!(report.instret[&0] > 200_000, "the loop ran: {report:?}");
    assert!(report.compiled[&0] * 2 > report.instret[&0], "{report:?}");
}
