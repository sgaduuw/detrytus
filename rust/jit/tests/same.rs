//! Compiled code must do exactly what the interpreter does: the same
//! output, exit, step count and registers, for every example and for
//! code that rewrites itself.

use std::cell::Cell;
use std::rc::Rc;

use detrytus_core::accel::Accelerator;
use detrytus_core::bus::Bus;
use detrytus_core::hart::Hart;
use detrytus_core::memory::{Context, Memory};
use detrytus_core::{Machine, Outcome};
use detrytus_jit::Jit;

/// The JIT, counting the instructions it ran.
struct Counting(Jit, Rc<Cell<u64>>);

impl Accelerator for Counting {
    fn run(&mut self, hart: &mut Hart, bus: &mut Bus, budget: u64) -> u64 {
        let ran = self.0.run(hart, bus, budget);
        self.1.set(self.1.get() + ran);
        ran
    }
}

thread_local! {
    static COMPILED: Rc<Cell<u64>> = Rc::new(Cell::new(0));
}

const SELF_MODIFYING: &str = r#"
        li    t0, 19683
        li    t5, 0
again:  li    t2, first
        lw    t1, 0(t2)
        sw    t1, 0(t0)
        lw    t1, 3(t2)
        sw    t1, 3(t0)
        li    t3, 50
warm:   jalr  ra, 0(t0)          # hot: compiled
        addi  t3, t3, -1
        bne   t3, r0, warm
        add   t5, t5, a0
        li    t2, second
        lw    t1, 0(t2)
        sw    t1, 0(t0)          # rewrite the compiled code
        fence.i
        jalr  ra, 0(t0)
        add   a0, a0, t5
        li    t6, -39366
        sw    a0, 0(t6)
first:  addi  a0, r0, 1
        jalr  r0, 0(ra)
second: addi  a0, r0, 20
"#;

const LOOP: &str = r#"
        li    t0, 39366          # sum memory words in a loop, with calls
        li    t1, 0
        li    t2, 300
fill:   sw    t2, 0(t0)
        addi  t0, t0, 3
        addi  t2, t2, -1
        bne   t2, r0, fill
        li    t0, 39366
        li    t2, 300
        li    a0, 0
sum:    lw    t3, 0(t0)
        jal   ra, add3
        addi  t0, t0, 3
        addi  t2, t2, -1
        bgt   t2, r0, sum
        mul   a0, a0, a0
        li    t6, -39366
        sw    a0, 0(t6)
add3:   add   a0, a0, t3
        cmp   t4, a0, t3
        sel   t4, t4, a0, t3
        jalr  r0, 0(ra)
"#;

/// Loads and stores of trytes and words, with values too wide for a
/// tryte, ending in a misaligned load that traps; and the arithmetic
/// compiled inline, at the edges of the word range. (Stores to decoded
/// code: SELF_MODIFYING.)
const MEMORY: &str = r#"
        li    t0, 59049          # a data page
        li    t1, 3800000000000  # beyond a tryte, near the word's top
        li    t2, 40
        li    a0, 0
fill:   sw    t1, 0(t0)
        st    t1, 3(t0)          # keeps the low tryte
        st    t2, 4(t0)
        lw    t3, 0(t0)
        lt    t4, 3(t0)
        lt    t5, 4(t0)
        add   a0, a0, t3
        add   a0, a0, t4
        sub   a0, a0, t5
        mul   t3, t1, t3         # wraps
        mul   t4, t3, t2
        add   a0, a0, t4
        div   t4, t3, t2
        rem   t5, t3, t2
        add   a0, a0, t4
        add   a0, a0, t5
        band  t4, t3, t1
        bor   t5, t3, t2
        add   a0, a0, t4
        add   a0, a0, t5
        sub   t6, r0, t3
        bxor  t4, t6, t1
        add   a0, a0, t4
        tlut  t4, t3, t1, tmin
        add   a0, a0, t4
        tlut  t4, t1, t3, tabs
        add   a0, a0, t4
        addi  t0, t0, 6
        addi  t1, t1, -12345678
        addi  t2, t2, -1
        bne   t2, r0, fill
        li    t6, 59049
        lw    t4, -2(t6)         # misaligned: left to the interpreter
"#;

/// Division in a hot loop whose divisor is zero every third pass: div,
/// rem, divr and remr each trap there (cause +10) with rd untouched, and
/// the handler counts the trap and resumes after it. Then, with no
/// handler, a last division by zero stops the machine.
const DIVISION: &str = r#"
        la    t0, handler
        csrw  mtvec, t0
        li    s1, 0              # the sum
        li    s2, 0              # traps taken
        li    s3, 90
again:  li    t1, 3
        rem   t2, s3, t1         # the divisor: 0 every third pass
        li    t3, 77
        div   t3, s3, t2
        add   s1, s1, t3
        li    t3, 77
        rem   t3, s3, t2
        add   s1, s1, t3
        li    t3, 77
        divr  t3, s3, t2
        add   s1, s1, t3
        li    t3, 77
        remr  t3, s3, t2
        add   s1, s1, t3
        addi  s3, s3, -1
        bne   s3, r0, again
        li    t0, 0
        csrw  mtvec, t0
        div   t3, s1, r0
handler:
        addi  s2, s2, 1
        csrr  t4, mtpc
        addi  t4, t4, 3
        csrw  mtpc, t4
        tret
"#;

/// The kernel's kind of code: CSR reads of the clock and counters,
/// swaps, `tret`, and atomics, in a loop, ending in a write to a
/// read-only CSR that traps. The clock and counters must read as they
/// do in the interpreter, step for step.
const SYSTEM: &str = r#"
        li    t0, 19683
        li    s1, 0
        li    s2, 60
again:  csrr  t1, time
        add   s1, s1, t1
        csrr  t1, instret
        add   s1, s1, t1
        csrrw t2, mscratch, s2
        add   s1, s1, t2
        lr    t3, (t0)
        addi  t3, t3, 7
        sc    t4, t3, (t0)
        add   s1, s1, t4
        sc    t4, t3, (t0)       # no reservation now: fails
        add   s1, s1, t4
        amoadd t5, s2, (t0)
        add   s1, s1, t5
        li    t5, 3
        cas   t5, s2, (t0)
        add   s1, s1, t5
        amoswap t5, s1, (t0)
        add   s1, s1, t5
        li    t6, after
        csrw  mtpc, t6
        li    t6, 1              # tstatus.PR = +1: tret stays in ring +1
        csrw  mtstatus, t6
        tret
        addi  s1, s1, 1000       # skipped
after:  csrr  t1, cycle
        add   s1, s1, t1
        addi  s2, s2, -1
        bne   s2, r0, again
        csrw  time, s1           # read-only: traps
"#;

fn run_file(
    source: &str,
    file: Option<&str>,
    input: &str,
    jit: bool,
) -> (Outcome, String, [i64; 27]) {
    let image = detrytus_asm::assembler::assemble(source, file).expect("assembles");
    let mut m = Machine::new(729, 1);
    for (&addr, &tryte) in &image.trytes {
        m.bus.poke(addr, tryte);
    }
    m.bus.console.feed(input);
    m.bus.console.closed = true;
    if jit {
        let count = COMPILED.with(Rc::clone);
        m.set_accelerator(Some(Box::new(Counting(Jit::with_threshold(1), count))));
    }
    let outcome = m.run(10_000_000);
    (outcome, m.bus.console.text(), m.boot_hart().regs())
}

fn run(source: &str, input: &str, jit: bool) -> (Outcome, String, [i64; 27]) {
    run_file(source, None, input, jit)
}

fn same(name: &str, source: &str, file: Option<&str>, input: &str) {
    let plain = run_file(source, file, input, false);
    let compiled = run_file(source, file, input, true);
    assert_eq!(plain, compiled, "{name}");
}

#[test]
fn compiled_code_matches_the_interpreter() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples");
    for name in ["hello.s", "bsearch.s", "echo.s", "paging.s", "sections.s"] {
        let path = format!("{root}/{name}");
        let source = std::fs::read_to_string(&path).unwrap();
        same(name, &source, Some(&path), "Setun, 1958\n");
    }
    let before = COMPILED.with(|c| c.get());
    same("loop", LOOP, None, "");
    let ran = COMPILED.with(|c| c.get()) - before;
    assert!(ran > 2000, "the loop ran compiled ({ran} instructions)");
}

#[test]
fn rewritten_code_runs_as_rewritten() {
    let (outcome, _, _) = run(SELF_MODIFYING, "", true);
    assert_eq!(outcome, run(SELF_MODIFYING, "", false).0);
    assert!(matches!(outcome, Outcome::Exit { code: 21, .. }), "{outcome:?}");
}

#[test]
fn memory_and_arithmetic_match_the_interpreter() {
    let (outcome, _, regs) = run(MEMORY, "", true);
    assert!(matches!(outcome, Outcome::Unhandled { cause: 2, .. }), "{outcome:?}");
    assert_eq!((outcome, regs), {
        let (o, _, r) = run(MEMORY, "", false);
        (o, r)
    });
}

#[test]
fn division_by_zero_traps_as_in_the_interpreter() {
    let before = COMPILED.with(|c| c.get());
    let (compiled, _, regs) = run(DIVISION, "", true);
    let ran = COMPILED.with(|c| c.get()) - before;
    assert!(matches!(compiled, Outcome::Unhandled { cause: 10, .. }), "{compiled:?}");
    // regs() runs from r-13 to r13.
    let s2 = (detrytus_core::isa::reg_number("s2").unwrap() + 13) as usize;
    assert_eq!(regs[s2], 120, "four traps on each of 30 passes");
    assert!(ran > 1000, "the loop ran compiled ({ran} instructions)");
    let (plain, _, plain_regs) = run(DIVISION, "", false);
    assert_eq!((compiled, regs), (plain, plain_regs));
}

/// Binary loads and stores (isa.md 7.8) in a hot loop: every residue
/// mod 3, starting on either side of the page edge at 29524 so some
/// accesses span two pages, with values whose bytes differ and top
/// bytes on both sides of 128. Then a store whose last tryte is past
/// the end of RAM, which must fault with nothing written.
const BINARY: &str = r#"
        li    s1, 0
        li    s2, 0
        li    s3, 0
        li    s4, 29400          # page 1 ends at 29524
        li    s5, 250
again:  add   t0, s4, s5
        li    t1, 16777259
        mul   t1, t1, s5
        addi  t1, t1, -100
        bst   t1, 0(t0)
        bld   a1, 0(t0)
        blds  a2, 0(t0)
        lt    a3, 3(t0)
        add   s1, s1, a1
        add   s2, s2, a2
        add   s3, s3, a3
        addi  s5, s5, -1
        bne   s5, r0, again
        li    t0, 14358746       # RAM ends at 729 * 19683 + 9841
        li    t1, 7
        st    t1, 0(t0)
        bst   s1, 0(t0)
"#;

#[test]
fn binary_loads_and_stores_match_the_interpreter() {
    let before = COMPILED.with(|c| c.get());
    let (compiled, _, regs) = run(BINARY, "", true);
    let ran = COMPILED.with(|c| c.get()) - before;
    assert!(
        matches!(compiled, Outcome::Unhandled { cause: 3, tval: 14358749, .. }),
        "{compiled:?}"
    );
    assert!(ran > 2000, "the loop ran compiled ({ran} instructions)");
    let (plain, _, plain_regs) = run(BINARY, "", false);
    assert_eq!((compiled, regs), (plain, plain_regs));
}

/// The ISA 0.15 additions in a hot loop: network-order loads and
/// stores (inline, and across a page through the core), `lwm`/`swm`,
/// and block operations small enough to run whole, one long enough to
/// take several steps (left to the interpreter), and one that rewrites
/// code already run. Each ends at a fault past the end of RAM.
const ISA_0_15: &str = r#"
        li    s4, 39366
        li    s5, 120
        li    s1, 0
        li    s2, 0
        li    s3, 0
again:  add   t0, s4, s5
        li    t1, 16777259
        mul   t1, t1, s5
        bstn  t1, 0(t0)
        bldn  a1, 0(t0)
        bstnh t1, 5(t0)
        bldnh a2, 5(t0)
        li    t2, 29523          # across the top of page 1
        bstn  t1, 0(t2)
        bldn  a3, 0(t2)
        add   s1, s1, a1
        add   s1, s1, a2
        add   s1, s1, a3
        li    t2, 59049
        swm   a1, a3, (t2)
        lwm   t3, t5, (t2)
        add   s2, s2, t5
        mv    a1, t2
        li    a2, 1000000
        mv    a3, s5
        tmove a2, a1, a3         # small: run whole
        li    a1, 0
        li    a2, 1000000
        mv    a3, s5
        bsum  a1, a2, a3
        add   s3, s3, a1
        li    a1, 3
        li    a2, 59049
        li    a3, 4
        wsum  a1, a2, a3
        add   s3, s3, a1
        li    a1, 2000000
        mv    a2, s5
        li    a3, 30
        tfill a1, a2, a3
        addi  s5, s5, -1
        bne   s5, r0, again
        li    a1, 3000000
        li    a2, 39366
        li    a3, 50000          # several steps
        tmove a1, a2, a3
        li    a1, 19682          # code in RAM (words centred on 19683 and up)
        li    a2, first - 1
        li    a3, 6
        tmove a1, a2, a3
        li    t0, 19683
        jalr  ra, 0(t0)
        li    a1, 19682
        li    a2, second - 1
        li    a3, 3
        tmove a1, a2, a3         # rewrites code already run
        jalr  ra, 0(t0)
        li    a1, 14358740       # RAM ends at 14358748
        li    a2, 7
        li    a3, 20
        tfill a1, a2, a3
first:  addi  s3, s3, 1000
        jalr  r0, 0(ra)
second: addi  s3, s3, 7
"#;

#[test]
fn isa_0_15_instructions_match_the_interpreter() {
    let before = COMPILED.with(|c| c.get());
    let (compiled, _, regs) = run(ISA_0_15, "", true);
    let ran = COMPILED.with(|c| c.get()) - before;
    assert!(
        matches!(compiled, Outcome::Unhandled { cause: 3, tval: 14358749, .. }),
        "{compiled:?}"
    );
    assert!(ran > 3000, "the loop ran compiled ({ran} instructions)");
    let (plain, _, plain_regs) = run(ISA_0_15, "", false);
    assert_eq!((compiled, regs), (plain, plain_regs));
}

#[test]
fn system_instructions_match_the_interpreter() {
    let before = COMPILED.with(|c| c.get());
    let (outcome, _, regs) = run(SYSTEM, "", true);
    let ran = COMPILED.with(|c| c.get()) - before;
    assert!(matches!(outcome, Outcome::Unhandled { cause: 1, .. }), "{outcome:?}");
    assert!(ran > 1000, "ran compiled ({ran} instructions)");
    assert_eq!((outcome, regs), {
        let (o, _, r) = run(SYSTEM, "", false);
        (o, r)
    });
}

/// Two stores to a word another hart has reserved, then a spin.
const STORES: &str = r#"
        li    s0, 19683
        li    t0, 5
        sw    t0, 0(s0)
second: sw    t0, 3(s0)
1:      j     1b
"#;

/// A store breaks another hart's reservation on its word, compiled or
/// not, and the run ends after it, as that hart may be waiting in `wrs`.
/// Compiled code keeps the pages it may store to directly per view of
/// memory, and whether another hart holds a reservation is part of the
/// view: a page found once the store had broken the reservation belongs
/// to the new view, not to the one the call began in, or the next time
/// that hart reserves, stores skip breaking it.
#[test]
fn a_compiled_store_breaks_another_harts_reservation() {
    let image = detrytus_asm::assembler::assemble(STORES, None).expect("assembles");
    let mut bus = Bus::with_harts(9, &[0, 1]);
    for (&addr, &tryte) in &image.trytes {
        bus.poke(addr, tryte);
    }
    let mut hart = Hart::new(1);
    let mut jit = Jit::with_threshold(1);
    let reserve = |bus: &mut Bus| bus.reserve(1, 19683);
    let second = image.labels["second"] as i64;
    for run in 0..2 {
        reserve(&mut bus);
        hart.pc = 0;
        let ran = jit.run(&mut hart, &mut bus, 20);
        assert!(ran >= 3, "run {run}: the first store ran compiled ({ran})");
        assert!(
            !bus.holds_reservation(&Context::new(1)),
            "run {run}: the store broke hart 1's reservation"
        );
        assert_eq!(hart.pc, second, "run {run}: the run ended after the store");
    }
}

/// Reads the high words of the clock, `cycle` and `instret` in a hot loop: a
/// block that reads one goes through `read_csr` like any CSR, so compiled code must see the
/// same count as the interpreter, across the step that passes +H27.
const WIDE_TIME: &str = r#"
        li    s0, 400
        li    s1, 0
        li    s2, 0
1:      csrr  t1, timeh
        csrr  t0, time
        csrr  t2, cycleh
        csrr  t3, instreth
        add   s1, s1, t1
        add   s2, s2, t0
        add   s2, s2, t2
        add   s2, s2, t3
        addi  s0, s0, -1
        bne   s0, r0, 1b
        li    t6, -39366
        sw    s1, 0(t6)
"#;

#[test]
fn the_wide_time_reads_the_same_compiled_across_plus_h27() {
    let word_max = 3_812_798_742_493;
    let run_wide = |jit: bool| {
        let image = detrytus_asm::assembler::assemble(WIDE_TIME, None).expect("assembles");
        let mut m = Machine::new(729, 1);
        for (&addr, &tryte) in &image.trytes {
            m.bus.poke(addr, tryte);
        }
        // 200 ticks before the last word, so the loop crosses it early.
        m.time = word_max - 200;
        m.bus.now = m.time;
        if jit {
            let count = COMPILED.with(Rc::clone);
            m.set_accelerator(Some(Box::new(Counting(Jit::with_threshold(1), count))));
        }
        (m.run(1_000_000), m.boot_hart().regs())
    };
    let before = COMPILED.with(|c| c.get());
    let compiled = run_wide(true);
    let ran = COMPILED.with(|c| c.get()) - before;
    assert!(ran > 3500, "the loop ran compiled ({ran} instructions)");
    assert_eq!(compiled, run_wide(false));
    // Precondition: the loop did read a high word of 1, as the exit code.
    let Outcome::Exit { code, .. } = compiled.0 else { panic!("{:?}", compiled.0) };
    assert!((100..=400).contains(&code), "timeh read as 1 on {code} iterations");
}
