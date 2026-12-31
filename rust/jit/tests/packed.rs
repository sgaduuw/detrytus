//! Compiled code on `PackedRam` (`run --ram packed`; #114, stage 5,
//! PR 3): the lanes a tryte store writes, stores at a page's edges,
//! and what the inline path must leave to the core, a word holding a
//! reservation's epoch and a decoded word, so that a store compiled or
//! not breaks the same reservations and counts the same code writes.

use std::cell::Cell;
use std::rc::Rc;

use detrytus_core::accel::Accelerator;
use detrytus_core::bus::{Access, Bus};
use detrytus_core::hart::Hart;
use detrytus_core::memory::{Context, Memory};
use detrytus_core::packed::PackedRam;
use detrytus_core::ram::Ram;
use detrytus_core::{Machine, Outcome};
use detrytus_jit::Jit;

type PackedBus = Bus<PackedRam>;

/// The centre of RAM page 2, a data page.
const D: i64 = 39366;

/// A bus on a packed RAM of 9 pages, harts 0 and 1, holding `source`.
fn bus_with(source: &str) -> (PackedBus, detrytus_asm::assembler::Image) {
    let image = detrytus_asm::assembler::assemble(source, None).expect("assembles");
    let mut bus = Bus::with_ram(9, &[0, 1], PackedRam::new(9));
    for (&addr, &tryte) in &image.trytes {
        bus.poke(addr, tryte);
    }
    (bus, image)
}

fn word(bus: &mut impl Memory, addr: i64) -> i64 {
    bus.read(&mut Context::new(0), addr, 3, Access::Load).expect("RAM")
}

/// Hart 0 from pc 0, compiled from the first visit, until it reaches
/// what compiled code leaves to the interpreter or ends the run: how
/// many instructions ran, and the hart.
fn run_compiled(bus: &mut PackedBus) -> (u64, Hart) {
    let mut hart = Hart::new(0);
    let mut jit = Jit::<PackedBus>::with_threshold(1);
    let ran = jit.run(&mut hart, bus, 100_000);
    (ran, hart)
}

/// Stores to words beside a decoded one, in a hot loop that keeps the
/// page's store slot, then `last`: a store that does or does not reach
/// the decoded word, D + 3 (trytes D + 2 to D + 4).
fn around_code(last: &str) -> String {
    format!(
        r#"
        li    t0, {D}
        li    t1, 50
loop:   sw    t1, 0(t0)
        sw    t1, 9(t0)
        st    t1, 6(t0)
        st    t1, 5(t0)
        bst   t1, -7(t0)
        addi  t1, t1, -1
        bne   t1, r0, loop
        li    t1, 7
        {last}
        wfi
"#
    )
}

/// A compiled store over a word some hart decoded counts a code write,
/// whatever its width and lane, as the core's store does; stores beside
/// it, compiled in place on the same page, count none.
#[test]
fn a_compiled_store_over_decoded_code_counts_a_code_write() {
    let cases = [
        ("addi t1, t1, 0", 0),
        ("sw t1, 6(t0)", 0),
        ("st t1, 5(t0)", 0),
        ("sw t1, 3(t0)", 1),
        ("st t1, 2(t0)", 1),
        ("st t1, 3(t0)", 1),
        ("st t1, 4(t0)", 1),
        ("bst t1, -1(t0)", 1),
        ("bstnh t1, 4(t0)", 1),
    ];
    for (last, writes) in cases {
        let (mut bus, _) = bus_with(&around_code(last));
        bus.mark_code(D + 3);
        assert_eq!(bus.code_writes(), 0, "{last}: no code write yet");
        let (ran, _) = run_compiled(&mut bus);
        assert!(ran > 300, "{last}: the loop ran compiled ({ran})");
        assert_eq!(bus.code_writes(), writes, "{last}");
        assert_eq!(word(&mut bus, D + 9), 1, "{last}: the loop's last word store");
    }
}

/// The same once the RAM has counted a code write and the word was
/// decoded again: the marks compiled code checks are current against
/// the count as it stands, not as it began.
#[test]
fn a_compiled_store_checks_marks_against_the_count_now() {
    for (last, writes) in [("addi t1, t1, 0", 1), ("sw t1, 3(t0)", 2), ("st t1, 4(t0)", 2)] {
        let (mut bus, _) = bus_with(&around_code(last));
        bus.mark_code(D + 3);
        bus.write(&mut Context::new(0), D + 3, 3, 5).expect("RAM");
        assert_eq!(bus.code_writes(), 1, "{last}: a code write before the run");
        bus.mark_code(D + 3);
        let (ran, _) = run_compiled(&mut bus);
        assert!(ran > 300, "{last}: the loop ran compiled ({ran})");
        assert_eq!(bus.code_writes(), writes, "{last}");
    }
}

/// Words with a tryte in each lane, the others kept, as the
/// interpreter stores them: three words filled whole, then each of
/// their nine trytes stored alone, with values wider than a tryte and
/// negative ones, then read back by trytes and words.
const LANES: &str = r#"
        li    t0, 39366
        li    s1, 0
        li    s5, 40
again:  li    t1, 3812798742493
        sw    t1, -3(t0)
        sub   t1, r0, t1
        sw    t1, 0(t0)
        li    t1, 1234567890
        sw    t1, 3(t0)
        li    t2, 9
        li    t3, -4
lanes:  add   t4, t0, t3
        mul   t5, t3, s5
        li    t6, 1000003
        mul   t5, t5, t6
        st    t5, 0(t4)
        lt    t6, 0(t4)
        add   s1, s1, t6
        addi  t3, t3, 1
        addi  t2, t2, -1
        bne   t2, r0, lanes
        lw    t1, -3(t0)
        add   s1, s1, t1
        lw    t1, 0(t0)
        add   s1, s1, t1
        lw    t1, 3(t0)
        add   s1, s1, t1
        addi  s5, s5, -1
        bne   s5, r0, again
        li    t6, -39366
        sw    s1, 0(t6)
"#;

/// Word, tryte and binary stores and loads at both sides of the edge
/// between pages 1 and 2 (29524 | 29525): the last and first words, the
/// last and first trytes, and binary accesses inside a page and across
/// the edge (left to the core), in a hot loop.
const EDGE: &str = r#"
        li    s1, 0
        li    s5, 40
again:  li    t1, 16777259
        mul   t1, t1, s5
        sub   t2, r0, t1
        li    t0, 29523
        sw    t1, 0(t0)
        sw    t2, 3(t0)
        st    t2, 1(t0)
        st    t1, 2(t0)
        lw    a0, 0(t0)
        lw    a1, 3(t0)
        lt    a2, 1(t0)
        lt    a3, 2(t0)
        add   s1, s1, a0
        add   s1, s1, a1
        add   s1, s1, a2
        add   s1, s1, a3
        bst   t1, -2(t0)
        bld   a0, -2(t0)
        bst   t1, -1(t0)
        blds  a1, -1(t0)
        bstn  t2, 0(t0)
        bldn  a2, 0(t0)
        bstnh t1, 1(t0)
        bldnh a3, 1(t0)
        bstnh t2, 0(t0)
        bldnh a4, 0(t0)
        add   s1, s1, a0
        add   s1, s1, a1
        add   s1, s1, a2
        add   s1, s1, a3
        add   s1, s1, a4
        lw    a0, -3(t0)
        lw    a1, 3(t0)
        lw    a2, 0(t0)
        add   s1, s1, a0
        add   s1, s1, a1
        add   s1, s1, a2
        addi  s5, s5, -1
        bne   s5, r0, again
        li    t6, -39366
        sw    s1, 0(t6)
"#;

/// The words a run leaves from 29514 to 29535 and from D - 9 to D + 9,
/// with its outcome and registers, and how many instructions ran compiled.
fn finish<R: Ram + 'static>(
    mut m: Machine<R>,
    source: &str,
    jit: Option<Box<dyn Accelerator<Bus<R>>>>,
) -> (Outcome, [i64; 27], Vec<Option<i64>>) {
    let image = detrytus_asm::assembler::assemble(source, None).expect("assembles");
    for (&addr, &tryte) in &image.trytes {
        m.bus.poke(addr, tryte);
    }
    m.set_accelerator(jit);
    let outcome = m.run(1_000_000);
    let regs = m.boot_hart().regs();
    let words = (29514..29536).chain(D - 9..=D + 9).map(|a| m.bus.peek(a, 1)).collect();
    (outcome, regs, words)
}

/// The JIT on M, counting the instructions it ran into `ran`.
struct Counting<M>(Jit<M>, Rc<Cell<u64>>);

impl<M: detrytus_core::accel::JitMemory> Accelerator<M> for Counting<M>
where
    Jit<M>: Accelerator<M>,
{
    fn run(&mut self, hart: &mut Hart, bus: &mut M, budget: u64) -> u64 {
        let ran = self.0.run(hart, bus, budget);
        self.1.set(self.1.get() + ran);
        ran
    }

    fn refused(&self) -> bool {
        self.0.refused()
    }
}

/// `source` compiled on packed RAM, as interpreted there, and as
/// compiled on tryte RAM.
fn agrees(name: &str, source: &str) {
    let packed = || Machine::with_ram(9, 1, 1, PackedRam::new(9));
    let ran = Rc::new(Cell::new(0));
    let jit = Counting(Jit::<PackedBus>::with_threshold(1), ran.clone());
    let compiled = finish(packed(), source, Some(Box::new(jit)));
    assert!(matches!(compiled.0, Outcome::Exit { .. }), "{name}: {:?}", compiled.0);
    assert!(ran.get() > 1000, "{name}: ran compiled ({})", ran.get());
    assert_eq!(compiled, finish(packed(), source, None), "{name}: against the interpreter");
    let tryte = finish(Machine::new(9, 1), source, Some(Box::new(Jit::<Bus>::with_threshold(1))));
    assert_eq!(compiled, tryte, "{name}: against TryteRam's JIT");
}

#[test]
fn tryte_stores_write_their_own_lane_and_keep_the_others() {
    agrees("lanes", LANES);
}

#[test]
fn stores_at_a_pages_edges_land_as_interpreted() {
    agrees("edge", EDGE);
}

/// Fences, kept in place by the packed lowering and left to the
/// interpreter on TryteRam: the same state either way.
#[test]
fn fences_kept_in_place_change_nothing_else() {
    let source = format!(
        r#"
        li    t0, {D}
        li    t1, 600
loop:   sw    t1, 0(t0)
        fence w, r
        lw    t2, 0(t0)
        add   t3, t3, t2
        fence
        addi  t1, t1, -1
        bne   t1, r0, loop
        sw    t3, 3(t0)
        li    t6, -39366
        sw    r0, 0(t6)
"#
    );
    agrees("fences", &source);
}

/// Hart 1 has reserved word D (trytes D - 1 to D + 1) before hart 0
/// runs: stores beside it in a hot loop, compiled in place on its page,
/// then `last`, after which the run ends if it broke the reservation.
fn around_a_reservation(last: &str) -> String {
    format!(
        r#"
        li    t0, {D}
        li    t1, 50
loop:   sw    t1, 3(t0)
        sw    t1, 9(t0)
        sw    t1, -3(t0)
        st    t1, 2(t0)
        st    t1, -2(t0)
        bst   t1, 2(t0)
        bstnh t1, -3(t0)
        addi  t1, t1, -1
        bne   t1, r0, loop
        li    t1, 7
        {last}
after:  addi  t2, t2, 1
        wfi
"#
    )
}

/// A compiled store to a word holding another hart's epoch clears it
/// and counts the break, and the run ends after it, whatever its width
/// and lane; stores beside the word, compiled in place, leave it.
#[test]
fn a_compiled_store_over_an_epoch_breaks_the_reservation_and_ends_the_run() {
    let cases = [
        ("addi t1, t1, 0", false),
        ("sw t1, 3(t0)", false),
        ("st t1, -2(t0)", false),
        ("sw t1, 0(t0)", true),
        ("st t1, -1(t0)", true),
        ("st t1, 0(t0)", true),
        ("st t1, 1(t0)", true),
        ("bst t1, -4(t0)", true),
        ("bstn t1, 1(t0)", true),
    ];
    for (last, breaks) in cases {
        let (mut bus, image) = bus_with(&around_a_reservation(last));
        let mut reserver = Context::new(1);
        bus.load_reserved(&mut reserver, D).expect("RAM");
        assert!(bus.holds_reservation(&reserver), "{last}: reserved");
        let (ran, hart) = run_compiled(&mut bus);
        assert!(ran > 300, "{last}: the loop ran compiled ({ran})");
        assert_eq!(bus.holds_reservation(&reserver), !breaks, "{last}: the reservation");
        assert_eq!(hart.reservations_broken() > 0, breaks, "{last}: the break counted");
        let after = image.labels["after"] as i64;
        let (pc, t2) = if breaks { (after, 0) } else { (after + 3, 1) };
        assert_eq!((hart.pc, hart.reg("t2").unwrap()), (pc, t2), "{last}: where the run ended");
        assert_eq!(word(&mut bus, D + 9), 1, "{last}: the loop's stores landed");
    }
}
