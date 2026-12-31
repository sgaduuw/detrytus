//! Compiled code must do exactly what the interpreter does: the same
//! output, exit, step count and registers, for every example and for
//! code that rewrites itself, on each RAM layout the JIT has a lowering
//! for (`TryteRam`, and `PackedRam` as `run --ram packed` uses it).

use std::cell::Cell;
use std::rc::Rc;

use detrytus_core::accel::{Accelerator, JitMemory};
use detrytus_core::bus::Bus;
use detrytus_core::hart::Hart;
use detrytus_core::memory::{Context, Memory};
use detrytus_core::packed::PackedRam;
use detrytus_core::ram::Ram;
use detrytus_core::{Machine, Outcome};
use detrytus_jit::Jit;

/// The JIT, counting the instructions it ran, and keeping its counts of
/// blocks compiled and dropped in BLOCKS.
struct Counting<M = Bus>(Jit<M>, Rc<Cell<u64>>);

impl<M: JitMemory> Accelerator<M> for Counting<M>
where
    Jit<M>: Accelerator<M>,
{
    fn run(&mut self, hart: &mut Hart, bus: &mut M, budget: u64) -> u64 {
        let ran = self.0.run(hart, bus, budget);
        self.1.set(self.1.get() + ran);
        BLOCKS.with(|b| b.set((self.0.compiles(), self.0.drops())));
        ran
    }

    fn refused(&self) -> bool {
        self.0.refused()
    }
}

/// The RAM layouts compiled code runs on.
#[derive(Clone, Copy, Debug)]
enum Layout {
    Tryte,
    Packed,
}

const LAYOUTS: [Layout; 2] = [Layout::Tryte, Layout::Packed];

/// A machine of 729 pages on `layout`, handed to `then`, which is given
/// each layout's instance.
macro_rules! on_layout {
    ($layout:expr, |$m:ident| $then:expr) => {
        match $layout {
            Layout::Tryte => {
                let $m = Machine::new(729, 1);
                $then
            }
            Layout::Packed => {
                let $m = Machine::with_ram(729, 1, 1, PackedRam::new(729));
                $then
            }
        }
    };
}

/// The JIT, compiling from the first visit and counting into COMPILED.
fn counting<R: Ram + 'static>() -> Box<dyn Accelerator<Bus<R>>>
where
    Bus<R>: JitMemory,
    Jit<Bus<R>>: Accelerator<Bus<R>>,
{
    Box::new(Counting(Jit::<Bus<R>>::with_threshold(1), COMPILED.with(Rc::clone)))
}

/// Instructions compiled code ran during `f`.
fn compiled_in<T>(f: impl FnOnce() -> T) -> (T, u64) {
    let before = COMPILED.with(|c| c.get());
    let out = f();
    (out, COMPILED.with(|c| c.get()) - before)
}

thread_local! {
    static COMPILED: Rc<Cell<u64>> = Rc::new(Cell::new(0));
    /// The last JIT's blocks compiled and blocks dropped, as of its last
    /// run (`Counting`).
    static BLOCKS: Cell<(u64, u64)> = const { Cell::new((0, 0)) };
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

type Run = (Outcome, String, [i64; 27]);

fn run_file(source: &str, file: Option<&str>, input: &str, jit: bool, layout: Layout) -> Run {
    let image = detrytus_asm::assembler::assemble(source, file).expect("assembles");
    on_layout!(layout, |m| {
        let mut m = m;
        for (&addr, &tryte) in &image.trytes {
            m.bus.poke(addr, tryte);
        }
        m.bus.console.feed(input);
        m.bus.console.closed = true;
        if jit {
            m.set_accelerator(Some(counting()));
        }
        let outcome = m.run(10_000_000);
        (outcome, m.bus.console.text(), m.boot_hart().regs())
    })
}

fn run(source: &str, input: &str, jit: bool, layout: Layout) -> Run {
    run_file(source, None, input, jit, layout)
}

/// The program compiled, on `layout`, as the interpreter runs it there,
/// and as the JIT runs it on `TryteRam`: how many instructions ran
/// compiled, and the run.
fn same_on(
    name: &str,
    source: &str,
    file: Option<&str>,
    input: &str,
    layout: Layout,
) -> (u64, Run) {
    let plain = run_file(source, file, input, false, layout);
    let (compiled, ran) = compiled_in(|| run_file(source, file, input, true, layout));
    assert_eq!(plain, compiled, "{name} on {layout:?}");
    let tryte = run_file(source, file, input, true, Layout::Tryte);
    assert_eq!(compiled, tryte, "{name}: {layout:?} against Tryte");
    (ran, compiled)
}

fn same(name: &str, source: &str, file: Option<&str>, input: &str) {
    for layout in LAYOUTS {
        same_on(name, source, file, input, layout);
    }
}

#[test]
fn compiled_code_matches_the_interpreter() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples");
    for name in ["hello.s", "bsearch.s", "echo.s", "paging.s", "sections.s"] {
        let path = format!("{root}/{name}");
        let source = std::fs::read_to_string(&path).unwrap();
        same(name, &source, Some(&path), "Setun, 1958\n");
    }
    for layout in LAYOUTS {
        let (ran, _) = same_on("loop", LOOP, None, "", layout);
        assert!(ran > 2000, "the loop ran compiled on {layout:?} ({ran} instructions)");
    }
}

#[test]
fn rewritten_code_runs_as_rewritten() {
    for layout in LAYOUTS {
        let ((outcome, _, _), ran) = compiled_in(|| run(SELF_MODIFYING, "", true, layout));
        assert_eq!(outcome, run(SELF_MODIFYING, "", false, layout).0, "{layout:?}");
        assert!(matches!(outcome, Outcome::Exit { code: 21, .. }), "{layout:?}: {outcome:?}");
        assert!(ran > 100, "{layout:?}: ran compiled ({ran} instructions)");
    }
}

/// Six rounds, each writing P's first instruction (one round `addi a0,
/// r0, 1`, the next `addi a0, r0, 20`), then calling P and Q 30 times
/// each, hot: P on RAM page 1, Q on page 2, this loop on page 0. From
/// the second round on, the write is over decoded code, a code write on
/// P's page alone. a0 sums what P returned, a1 counts Q's calls, s2 sums
/// both, and the machine powers off with s2.
const TWO_PAGES: &str = r#"
        .equ  P, 19683
        .equ  Q, 39366
        li    s1, 6
        li    s2, 0
        li    s3, 1
again:  la    t0, one
        bgt   s3, r0, 1f
        la    t0, twenty
1:      lw    t1, 0(t0)
        li    t2, P
        sw    t1, 0(t2)          # P's code for this round
        sub   s3, r0, s3
        li    t3, 30
warm:   li    t2, P
        jalr  ra, 0(t2)
        add   s2, s2, a0
        li    t4, Q
        jalr  ra, 0(t4)
        add   s2, s2, a1
        addi  t3, t3, -1
        bne   t3, r0, warm
        addi  s1, s1, -1
        bne   s1, r0, again
        li    t6, -39366
        sw    s2, 0(t6)
one:    addi  a0, r0, 1
twenty: addi  a0, r0, 20
        .org  P
        addi  a0, r0, 1
        jalr  r0, 0(ra)
        .org  Q
        addi  a1, a1, 1
        jalr  r0, 0(ra)
"#;

/// TWO_PAGES, but Q is reached first and jumps on into P, which returns
/// to the loop: a block on Q that leaves for P after P was rewritten.
const INTO_THE_WRITTEN_PAGE: &str = r#"
        .equ  P, 19683
        .equ  Q, 39366
        li    s1, 6
        li    s2, 0
        li    s3, 1
again:  la    t0, one
        bgt   s3, r0, 1f
        la    t0, twenty
1:      lw    t1, 0(t0)
        li    t2, P
        sw    t1, 0(t2)          # P's code for this round
        sub   s3, r0, s3
        li    t3, 30
warm:   li    t4, Q
        jalr  ra, 0(t4)
        add   s2, s2, a0
        add   s2, s2, a1
        addi  t3, t3, -1
        bne   t3, r0, warm
        addi  s1, s1, -1
        bne   s1, r0, again
        li    t6, -39366
        sw    s2, 0(t6)
one:    addi  a0, r0, 1
twenty: addi  a0, r0, 20
        .org  P
        addi  a0, r0, 1
        jalr  r0, 0(ra)
        .org  Q
        addi  a1, a1, 1
        li    t5, P
        jalr  r0, 0(t5)
"#;

/// What either program powers off with: P gives 1 for three rounds of
/// 30 calls and 20 for three, and Q's count goes 1 to 180.
const TWO_PAGES_SUM: i64 = 3 * 30 + 3 * 30 * 20 + 180 * 181 / 2;

/// A write over code on one page drops only the blocks compiled from
/// that page (#203): each of the five rounds that rewrote P's decoded
/// code dropped P's one block, and nothing else, so Q's block and the
/// loop's were compiled once; and P ran its new code each round,
/// compiled and interpreted agreeing, on both layouts. That covers a
/// frame rewritten with other code at the same addresses, the same key,
/// and a block on Q jumping into P once P was rewritten.
#[test]
fn a_code_write_drops_only_its_own_pages_blocks() {
    for (name, source) in
        [("two pages", TWO_PAGES), ("into the written page", INTO_THE_WRITTEN_PAGE)]
    {
        for layout in LAYOUTS {
            let plain = run(source, "", false, layout);
            let compiled = run(source, "", true, layout);
            let (compiles, drops) = BLOCKS.with(Cell::get);
            assert_eq!(plain, compiled, "{name} on {layout:?}");
            let outcome = compiled.0;
            assert!(
                matches!(outcome, Outcome::Exit { code: TWO_PAGES_SUM, .. }),
                "{name} on {layout:?}: {outcome:?}"
            );
            assert_eq!(drops, 5, "{name} on {layout:?}: P's block, once a round after the first");
            assert!(compiles > drops + 2, "{name} on {layout:?}: {compiles} compiled");
        }
    }
}

/// A compiled loop on RAM page 1 (the boot page takes no stores) that
/// stores over a later instruction on its own page (`patch`), with
/// `addi s2, s2, 1` and `addi s2, s2, 5` by turns: each store drops the
/// loop's own blocks, and it runs as the interpreter does, 20 of each.
const PATCHES_ITSELF: &str = r#"
        li    t0, 19683
        jalr  r0, 0(t0)
        .org  19683
        li    s1, 40
        li    s2, 0
        li    s3, 1
        la    t0, patch
loop:   la    t1, add1
        bgt   s3, r0, 1f
        la    t1, add5
1:      lw    t3, 0(t1)
        sw    t3, 0(t0)
        sub   s3, r0, s3
patch:  addi  s2, s2, 1
        addi  s1, s1, -1
        bne   s1, r0, loop
        li    t6, -39366
        sw    s2, 0(t6)
add1:   addi  s2, s2, 1
add5:   addi  s2, s2, 5
"#;

#[test]
fn a_compiled_loop_that_patches_its_own_page_runs_as_interpreted() {
    for layout in LAYOUTS {
        let (ran, (outcome, _, _)) = same_on("patches itself", PATCHES_ITSELF, None, "", layout);
        assert!(matches!(outcome, Outcome::Exit { code: 120, .. }), "{layout:?}: {outcome:?}");
        assert!(ran > 100, "{layout:?}: ran compiled ({ran} instructions)");
    }
}

#[test]
fn memory_and_arithmetic_match_the_interpreter() {
    for layout in LAYOUTS {
        let (ran, (outcome, _, _)) = same_on("memory", MEMORY, None, "", layout);
        assert!(matches!(outcome, Outcome::Unhandled { cause: 2, .. }), "{outcome:?}");
        assert!(ran > 1000, "{layout:?}: the loop ran compiled ({ran} instructions)");
    }
}

#[test]
fn division_by_zero_traps_as_in_the_interpreter() {
    for layout in LAYOUTS {
        let (ran, (compiled, _, regs)) = same_on("division", DIVISION, None, "", layout);
        assert!(matches!(compiled, Outcome::Unhandled { cause: 10, .. }), "{compiled:?}");
        // regs() runs from r-13 to r13.
        let s2 = (detrytus_core::isa::reg_number("s2").unwrap() + 13) as usize;
        assert_eq!(regs[s2], 120, "four traps on each of 30 passes");
        assert!(ran > 1000, "{layout:?}: the loop ran compiled ({ran} instructions)");
    }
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
    for layout in LAYOUTS {
        let (ran, (compiled, _, _)) = same_on("binary", BINARY, None, "", layout);
        assert!(
            matches!(compiled, Outcome::Unhandled { cause: 3, tval: 14358749, .. }),
            "{compiled:?}"
        );
        assert!(ran > 2000, "{layout:?}: the loop ran compiled ({ran} instructions)");
    }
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
    for layout in LAYOUTS {
        let (ran, (compiled, _, _)) = same_on("isa 0.15", ISA_0_15, None, "", layout);
        assert!(
            matches!(compiled, Outcome::Unhandled { cause: 3, tval: 14358749, .. }),
            "{compiled:?}"
        );
        assert!(ran > 3000, "{layout:?}: the loop ran compiled ({ran} instructions)");
    }
}

#[test]
fn system_instructions_match_the_interpreter() {
    for layout in LAYOUTS {
        let (ran, (outcome, _, _)) = same_on("system", SYSTEM, None, "", layout);
        assert!(matches!(outcome, Outcome::Unhandled { cause: 1, .. }), "{outcome:?}");
        assert!(ran > 1000, "{layout:?}: ran compiled ({ran} instructions)");
    }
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
///
/// On `PackedRam` the reservation is an epoch in the word, which every
/// page's store slot reaches: compiled code must see it and leave the
/// store to the core, which clears it and counts the break.
#[test]
fn a_compiled_store_breaks_another_harts_reservation() {
    breaks_a_reservation(Bus::with_harts(9, &[0, 1]));
    breaks_a_reservation(Bus::with_ram(9, &[0, 1], PackedRam::new(9)));
}

fn breaks_a_reservation<R: Ram>(mut bus: Bus<R>)
where
    Bus<R>: JitMemory,
    Jit<Bus<R>>: Accelerator<Bus<R>>,
{
    let image = detrytus_asm::assembler::assemble(STORES, None).expect("assembles");
    for (&addr, &tryte) in &image.trytes {
        bus.poke(addr, tryte);
    }
    // Hart 0 runs the stores; hart 1 reserves.
    let mut hart = Hart::new(0);
    let mut jit = Jit::<Bus<R>>::with_threshold(1);
    let second = image.labels["second"] as i64;
    for run in 0..2 {
        let mut reserver = Context::new(1);
        bus.load_reserved(&mut reserver, 19683).expect("RAM");
        assert!(bus.holds_reservation(&reserver), "run {run}: reserved");
        hart.pc = 0;
        let ran = jit.run(&mut hart, &mut bus, 20);
        assert!(ran >= 3, "run {run}: the first store ran compiled ({ran})");
        assert!(
            !bus.holds_reservation(&reserver),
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
    let run_wide = |jit: bool, layout: Layout| {
        let image = detrytus_asm::assembler::assemble(WIDE_TIME, None).expect("assembles");
        on_layout!(layout, |m| {
            let mut m = m;
            for (&addr, &tryte) in &image.trytes {
                m.bus.poke(addr, tryte);
            }
            // 200 ticks before the last word, so the loop crosses it early.
            m.time = word_max - 200;
            m.bus.now = m.time;
            if jit {
                m.set_accelerator(Some(counting()));
            }
            (m.run(1_000_000), m.boot_hart().regs())
        })
    };
    for layout in LAYOUTS {
        let (compiled, ran) = compiled_in(|| run_wide(true, layout));
        assert!(ran > 3500, "{layout:?}: the loop ran compiled ({ran} instructions)");
        assert_eq!(compiled, run_wide(false, layout), "{layout:?}");
        // Precondition: the loop did read a high word of 1, as the exit code.
        let Outcome::Exit { code, .. } = compiled.0 else { panic!("{:?}", compiled.0) };
        assert!((100..=400).contains(&code), "timeh read as 1 on {code} iterations");
    }
}

/// TWO_PAGES with both pages rewritten each round, P first, then Q, by
/// compiled stores in the loop on page 0: P's code write must leave Q's
/// marks current, so the store over Q's decoded word that follows counts
/// a code write on Q too, and Q runs its new code. Were Q's marks stale
/// RAM-wide while the JIT kept Q's block, Q's store would count nothing
/// and Q's old block would run (the spec's "Why page marks must change
/// with the JIT").
const BOTH_PAGES: &str = r#"
        .equ  P, 19683
        .equ  Q, 39366
        li    s1, 6
        li    s2, 0
        li    s3, 1
again:  la    t0, one
        la    t5, two
        bgt   s3, r0, 1f
        la    t0, twenty
        la    t5, forty
1:      lw    t1, 0(t0)
        li    t2, P
        sw    t1, 0(t2)          # P's code for this round
        lw    t1, 0(t5)
        li    t2, Q
        sw    t1, 0(t2)          # then Q's: Q's marks still current
        sub   s3, r0, s3
        li    t3, 30
warm:   li    t2, P
        jalr  ra, 0(t2)
        add   s2, s2, a0
        li    t4, Q
        jalr  ra, 0(t4)
        add   s2, s2, a1
        addi  t3, t3, -1
        bne   t3, r0, warm
        addi  s1, s1, -1
        bne   s1, r0, again
        li    t6, -39366
        sw    s2, 0(t6)
one:    addi  a0, r0, 1
twenty: addi  a0, r0, 20
two:    addi  a1, r0, 2
forty:  addi  a1, r0, 40
        .org  P
        addi  a0, r0, 1
        jalr  r0, 0(ra)
        .org  Q
        addi  a1, r0, 2
        jalr  r0, 0(ra)
"#;

/// P and Q give 1 and 2 for three rounds of 30 calls, 20 and 40 for three.
const BOTH_PAGES_SUM: i64 = 3 * 30 * (1 + 2) + 3 * 30 * (20 + 40);

#[test]
fn a_code_write_on_one_page_leaves_the_next_pages_store_counted() {
    for layout in LAYOUTS {
        let plain = run(BOTH_PAGES, "", false, layout);
        let compiled = run(BOTH_PAGES, "", true, layout);
        let (_, drops) = BLOCKS.with(Cell::get);
        assert_eq!(plain, compiled, "{layout:?}");
        let outcome = compiled.0;
        assert!(
            matches!(outcome, Outcome::Exit { code: BOTH_PAGES_SUM, .. }),
            "{layout:?}: {outcome:?}"
        );
        assert_eq!(drops, 10, "{layout:?}: P's block and Q's, once a round after the first");
    }
}
