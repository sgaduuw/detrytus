//! Compiled code on a memory that acts as parallel mode's `Port` does
//! where compiled code can tell, on one thread so the results are
//! fixed (#114, stage 5, PR 4): a store that clears an epoch wakes the
//! harts in `wrs`, whichever path made it. The Port itself, on hart
//! threads, is tested in detrytus-parallel.

use detrytus_core::accel::{Accelerator, JitMemory, RamView};
use detrytus_core::bus::{Access, Bus, BusError};
use detrytus_core::hart::Hart;
use detrytus_core::memory::{Context, Memory};
use detrytus_core::packed::PackedRam;
use detrytus_core::ram::RamId;
use detrytus_jit::Jit;

/// The centre of RAM page 2, a data page.
const D: i64 = 39366;

/// A bus on packed RAM that, like a `Port`, wakes the harts in `wrs`
/// after a store that cleared an epoch, counting the wakes.
struct PortLike {
    bus: Bus<PackedRam>,
    /// Wakes, as `Port::after_store` and `Port`'s `cleared` give them.
    wakes: u32,
    /// Each `fence`'s sets, pred and succ, as the memory was given them.
    fences: Vec<(i64, i64)>,
    /// Like a Port that missed another hart's store over decoded code
    /// (platform.md, Code written at run time: the count is a best
    /// effort): its count of code writes never moves.
    misses: bool,
    /// Like a Port while another hart is part way through a code write
    /// (`PackedRam::hit_code`): it has counted it on page `.0`, but not
    /// yet on the RAM, whose count reads `.1` still, nor as settled on
    /// the page, which reads `.2`.
    in_flight: Option<(i64, u64, u64)>,
    /// The host's clock, as a read of `time` takes it (`Memory::time`);
    /// None for one that has not moved since the hart's copy was set.
    clock: Option<i64>,
}

impl PortLike {
    fn new(source: &str) -> (Self, detrytus_asm::assembler::Image) {
        let image = detrytus_asm::assembler::assemble(source, None).expect("assembles");
        let mut bus = Bus::with_ram(9, &[0, 1], PackedRam::new(9));
        for (&addr, &tryte) in &image.trytes {
            bus.poke(addr, tryte);
        }
        let memory = PortLike {
            bus,
            wakes: 0,
            fences: Vec::new(),
            misses: false,
            in_flight: None,
            clock: None,
        };
        (memory, image)
    }

    /// After a store the core made: a wake if it broke a reservation.
    fn after_store(&mut self, ctx: &Context, broken: u64) {
        if ctx.broken() != broken {
            self.wakes += 1;
        }
    }
}

impl Memory for PortLike {
    fn read(&mut self, c: &mut Context, a: i64, w: u32, x: Access) -> Result<i64, BusError> {
        self.bus.read(c, a, w, x)
    }
    fn write(&mut self, c: &mut Context, a: i64, w: u32, v: i64) -> Result<(), BusError> {
        let broken = c.broken();
        let done = self.bus.write(c, a, w, v);
        self.after_store(c, broken);
        done
    }
    fn walk_read(&self, a: i64, w: u32) -> Result<i64, BusError> {
        self.bus.walk_read(a, w)
    }
    fn update(&mut self, c: &mut Context, a: i64, f: impl Fn(i64) -> i64) -> Result<i64, BusError> {
        let broken = c.broken();
        let old = self.bus.update(c, a, f);
        self.after_store(c, broken);
        old
    }
    fn check(&self, a: i64, x: Access) -> Result<(), BusError> {
        self.bus.check(a, x)
    }
    fn is_ram(&self, a: i64) -> bool {
        self.bus.is_ram(a)
    }
    fn is_memory(&self, a: i64, s: bool) -> bool {
        self.bus.is_memory(a, s)
    }
    fn copy_trytes(&mut self, c: &mut Context, f: i64, t: i64, k: i64, d: bool) -> bool {
        let broken = c.broken();
        let done = self.bus.copy_trytes(c, f, t, k, d);
        self.after_store(c, broken);
        done
    }
    fn fill_trytes(&mut self, c: &mut Context, t: i64, k: i64, v: i64) -> bool {
        let broken = c.broken();
        let done = self.bus.fill_trytes(c, t, k, v);
        self.after_store(c, broken);
        done
    }
    fn read_trytes<const N: usize>(&mut self, f: i64, n: i64, e: impl FnMut(&[i16; N])) -> bool {
        self.bus.read_trytes(f, n, e)
    }
    fn load_reserved(&mut self, c: &mut Context, a: i64) -> Result<i64, BusError> {
        self.bus.load_reserved(c, a)
    }
    fn store_conditional(&mut self, c: &mut Context, a: i64, v: i64) -> Result<bool, BusError> {
        let broken = c.broken();
        let stored = self.bus.store_conditional(c, a, v);
        self.after_store(c, broken);
        stored
    }
    fn holds_reservation(&self, c: &Context) -> bool {
        self.bus.holds_reservation(c)
    }
    fn take_reservation(&mut self, c: &mut Context) -> bool {
        self.bus.take_reservation(c)
    }
    fn mark_code(&mut self, a: i64) {
        self.bus.mark_code(a)
    }
    fn code_writes(&self) -> u64 {
        match self.in_flight {
            _ if self.misses => 0,
            Some((_, before, _)) => before,
            None => self.bus.code_writes(),
        }
    }
    fn fence(&mut self, p: i64, s: i64) {
        self.fences.push((p, s));
        self.bus.fence(p, s)
    }
    /// Drops decoded code, as a Port's does: it may be stale here.
    fn fence_i(&mut self) -> bool {
        true
    }
    fn time(&self, c: i64) -> i64 {
        self.clock.unwrap_or(c)
    }
}

// SAFETY: every method forwards to the bus's own, whose impl says why
// it holds; one thread runs it.
unsafe impl JitMemory for PortLike {
    type Layout = PackedRam;
    const HOST_CLOCK: bool = true;
    const STALE_CODE: bool = true;
    fn ram_id(&self) -> RamId {
        self.bus.ram_id()
    }
    fn ram_page(&mut self, page: i64, store_by: Option<i64>) -> Option<*mut u8> {
        self.bus.ram_page(page, store_by)
    }
    fn ram_view(&self, h: i64) -> RamView {
        self.bus.ram_view(h)
    }
    fn code_writes_on(&self, page: i64) -> u64 {
        if self.misses { 0 } else { self.bus.code_writes_on(page) }
    }
    fn code_writes_settled_on(&self, page: i64) -> u64 {
        match self.in_flight {
            _ if self.misses => 0,
            Some((on, _, settled)) if on == page => settled,
            _ => self.bus.code_writes_settled_on(page),
        }
    }
    fn cleared(&mut self) {
        self.wakes += 1;
    }
}

/// Hart 1 has reserved word D (trytes D - 1 to D + 1); hart 0 stores
/// beside it in a hot loop, then makes `last`.
fn around_a_reservation(last: &str) -> String {
    format!(
        r#"
        li    t0, {D}
        li    t1, 50
loop:   sw    t1, 9(t0)
        st    t1, 6(t0)
        bst   t1, 12(t0)
        addi  t1, t1, -1
        bne   t1, r0, loop
        li    t1, 7
        {last}
        wfi
"#
    )
}

/// A store that clears another hart's epoch wakes the harts in `wrs`
/// once, whether compiled code made it in place (`JitMemory::cleared`)
/// or left it to the core (the memory's own store); one beside the
/// word wakes none.
#[test]
fn a_compiled_store_that_clears_an_epoch_wakes_once() {
    let cases = [
        ("st t1, 3(t0)", 0),
        ("sw t1, 0(t0)", 1),
        ("st t1, -1(t0)", 1),
        ("st t1, 1(t0)", 1),
        ("bst t1, -2(t0)", 1),
        ("bstnh t1, 1(t0)", 1),
    ];
    for (last, wakes) in cases {
        let (mut memory, _) = PortLike::new(&around_a_reservation(last));
        let mut reserver = Context::new(1);
        memory.load_reserved(&mut reserver, D).expect("RAM");
        let mut hart = Hart::new(0);
        let ran = Jit::<PortLike>::with_threshold(1).run(&mut hart, &mut memory, 100_000);
        assert!(ran > 200, "{last}: the loop ran compiled ({ran})");
        assert_eq!(memory.wakes, wakes, "{last}: wakes");
        assert_eq!(memory.holds_reservation(&reserver), wakes == 0, "{last}: the reservation");
    }
}

/// `fence`'s sets, one trit each (isa.md 7.12).
const R: i64 = 1;
const W: i64 = 3;
const O: i64 = 27;

/// Compiled code keeps each `fence` where the guest put it: a call of
/// the memory's own, with its sets as written, inside the block, which
/// goes on after it (survey decision 8). A loop of 20 runs whole in
/// one call, every fence reaching the memory in order.
#[test]
fn a_compiled_fence_calls_the_memorys_own_in_place() {
    let source = format!(
        r#"
        li    t0, {D}
        li    t1, 20
loop:   sw    t1, 0(t0)
        fence w, r
        lw    t2, 3(t0)
        fence rw, o
        addi  t1, t1, -1
        bne   t1, r0, loop
        wfi
"#
    );
    let (mut memory, _) = PortLike::new(&source);
    let mut hart = Hart::new(0);
    let ran = Jit::<PortLike>::with_threshold(1).run(&mut hart, &mut memory, 100_000);
    assert_eq!(ran, 2 + 20 * 6, "the loop ran in one call, to the wfi");
    let want: Vec<(i64, i64)> = (0..20).flat_map(|_| [(W, R), (R + W, O)]).collect();
    assert_eq!(memory.fences, want);
}

/// Code another hart wrote is seen after this hart's `fence.i` (isa.md
/// 7.12), compiled code included, even where the count of code writes
/// missed the store: `fence.i` drops the hart's decoded code, and the
/// JIT its blocks with it (`Hart::code_drops`).
#[test]
fn fence_i_drops_compiled_code_the_best_effort_missed() {
    let source = r#"
top:    addi  a0, a0, 1
        fence.i
        wfi
"#;
    let (mut memory, image) = PortLike::new(source);
    memory.misses = true;
    let (top, fence) = (image.labels["top"] as i64, image.labels["top"] as i64 + 3);
    let mut hart = Hart::new(0);
    let mut jit = Jit::<PortLike>::with_threshold(1);
    assert_eq!(jit.run(&mut hart, &mut memory, 100), 1, "compiled, up to the fence.i");
    // Another hart's store over the decoded word, missed by the count.
    let new = detrytus_asm::assembler::assemble("addi a0, a0, 100", None).expect("assembles");
    for (&addr, &tryte) in &new.trytes {
        memory.bus.poke(top + addr, tryte);
    }
    hart.pc = top;
    assert_eq!(jit.run(&mut hart, &mut memory, 100), 1);
    assert_eq!(hart.reg("a0"), Some(2), "the old code ran: the best effort missed the store");
    assert_eq!(hart.pc, fence);
    hart.step(&mut memory).expect("fence.i");
    // The old block, found unlike the code the hart now fetches, is left
    // to the interpreter this time.
    run_top(&mut jit, &mut hart, &mut memory, top);
    assert_eq!(hart.reg("a0"), Some(102), "after fence.i the new code ran");
}

/// Another hart's code write, caught between counting on its page and
/// on the RAM: this hart's decoded code is still current by the RAM's
/// count, so a block gathered now is built from the old words. Once the
/// write counts on the RAM the block must go, as everything did before
/// pages kept their code apart: the new code runs, with no `fence.i`.
#[test]
fn a_block_gathered_while_a_code_write_is_half_counted_is_dropped_once_it_lands() {
    let source = r#"
top:    addi  a0, a0, 1
        wfi
"#;
    let (mut memory, image) = PortLike::new(source);
    let top = image.labels["top"] as i64;
    let mut hart = Hart::new(0);
    // Decoded, so marked, and in the hart's decoded code.
    hart.step(&mut memory).expect("addi");
    assert_eq!(hart.reg("a0"), Some(1));
    // Another hart's store over the decoded word, counted on its page
    // and not yet on the RAM.
    let page = detrytus_core::bus::page_of(top);
    let before = (memory.code_writes(), memory.code_writes_settled_on(page));
    let new = detrytus_asm::assembler::assemble("addi a0, a0, 100", None).expect("assembles");
    for (&addr, &tryte) in &new.trytes {
        memory.bus.poke(top + addr, tryte);
    }
    assert_eq!(memory.code_writes_on(page), before.1 + 1, "counted on its page");
    memory.in_flight = Some((page, before.0, before.1));
    let mut jit = Jit::<PortLike>::with_threshold(1);
    hart.pc = top;
    assert_eq!(jit.run(&mut hart, &mut memory, 100), 1, "compiled, up to the wfi");
    assert_eq!(hart.reg("a0"), Some(2), "the old code: the write is not yet seen");
    // The write lands on the RAM's count.
    memory.in_flight = None;
    hart.pc = top;
    assert_eq!(jit.run(&mut hart, &mut memory, 100), 1);
    assert_eq!(hart.reg("a0"), Some(102), "the new code, once the RAM counted the write");
}

/// A claim on a set made before a code write to its page declines,
/// though the hart's own look has not seen the write: the RAM's count
/// it loaded is the old one (it loaded it before the write landed), so
/// `refresh` does not walk the set, and the set is the JIT's own, so no
/// check on taking it applies. The claim reads the page's settled count
/// itself, finds it moved past the set's, compiles nothing from words
/// its decoded code may still hold, and retires the set; once the write
/// has landed, the page's next set compiles the new code.
#[test]
fn a_claim_on_a_set_made_before_a_settled_write_declines() {
    let source = r#"
top:    addi  a0, a0, 1
        wfi
"#;
    let (mut memory, image) = PortLike::new(source);
    let top = image.labels["top"] as i64;
    let page = detrytus_core::bus::page_of(top);
    let mut hart = Hart::new(0);
    let mut jit = Jit::<PortLike>::with_threshold(2);
    // The first visit makes the page's set, and is cold: interpreted,
    // which decodes the word.
    hart.pc = top;
    assert_eq!(jit.run(&mut hart, &mut memory, 100), 0, "cold");
    hart.step(&mut memory).expect("addi");
    assert_eq!(hart.reg("a0"), Some(1));
    // Another hart's store over the decoded word, counted on its page
    // and settled there, while this hart's load of the RAM's count is
    // still the old one.
    let before = (memory.code_writes(), memory.code_writes_settled_on(page));
    let new = detrytus_asm::assembler::assemble("addi a0, a0, 100", None).expect("assembles");
    for (&addr, &tryte) in &new.trytes {
        memory.bus.poke(top + addr, tryte);
    }
    assert_eq!(memory.code_writes_on(page), before.1 + 1, "counted on its page");
    memory.in_flight = Some((page, before.0, before.1 + 1));
    // The second visit makes the key hot: the claim declines.
    hart.pc = top;
    assert_eq!(jit.run(&mut hart, &mut memory, 100), 0, "declined, not compiled");
    assert_eq!(jit.compiles(), 0);
    assert_eq!(hart.reg("a0"), Some(1), "no block from the old words ran");
    // The write lands on the RAM's count: a new set, cold once, then
    // compiled from the new words.
    memory.in_flight = None;
    let mut ran = 0;
    for _ in 0..3 {
        hart.pc = top;
        ran = jit.run(&mut hart, &mut memory, 100);
        if ran > 0 {
            break;
        }
        hart.step(&mut memory).expect("addi");
    }
    assert_eq!(ran, 1, "compiled");
    assert_eq!(jit.compiles(), 1);
    assert_eq!(hart.reg("a0"), Some(201), "the new code, interpreted once, then compiled");
}

/// A JIT that has seen a code write counted on the RAM, and so runs the
/// new code, does not afterwards take an older block from a set it made
/// itself while the write was not yet settled on its page. Here JIT A
/// has seen the RAM's count move, interprets the new word, and makes
/// the page's set while the page's settled count is still the old one.
/// JIT D, like a hart that has not yet seen the write (its counts still
/// the old ones, its decoded code the old word), takes that set, makes
/// the key hot and compiles its old word into it. A's next visit must
/// not find D's block: A ran the new instruction already, and nothing
/// since (no `fence.i`, no later write) lets it go back to the old one.
#[test]
fn a_jit_takes_no_block_older_than_a_write_it_has_seen_from_a_set_it_made() {
    use detrytus_jit::CodeStore;
    use std::sync::Arc;

    let source = r#"
top:    addi  a0, a0, 1
        wfi
"#;
    let (mut memory, image) = PortLike::new(source);
    let top = image.labels["top"] as i64;
    let page = detrytus_core::bus::page_of(top);
    let mut d = Hart::new(0);
    d.pc = top;
    d.step(&mut memory).expect("addi");
    assert_eq!(d.reg("a0"), Some(1));
    let settled = memory.code_writes_settled_on(page);
    let new = detrytus_asm::assembler::assemble("addi a0, a0, 100", None).expect("assembles");
    for (&addr, &tryte) in &new.trytes {
        memory.bus.poke(top + addr, tryte);
    }
    assert_eq!(memory.code_writes_on(page), settled + 1, "counted on its page");
    memory.in_flight = Some((page, memory.bus.code_writes(), settled));

    let store = Arc::new(CodeStore::<PortLike>::new(2));
    let mut jit_a = Jit::sharing(Arc::clone(&store));
    let mut jit_d = Jit::sharing(Arc::clone(&store));

    let mut a = Hart::new(1);
    a.pc = top;
    assert_eq!(jit_a.run(&mut a, &mut memory, 100), 0, "cold");
    a.step(&mut memory).expect("addi");
    assert_eq!(a.reg("a0"), Some(100), "A ran the new code");

    memory.misses = true;
    d.pc = top;
    let ran = jit_d.run(&mut d, &mut memory, 100);
    if ran == 0 {
        d.step(&mut memory).expect("addi");
    }
    assert_eq!(jit_d.compiles(), 1, "D compiled its old word into A's set");

    memory.misses = false;
    memory.in_flight = None;
    a.pc = top;
    if jit_a.run(&mut a, &mut memory, 100) == 0 {
        a.step(&mut memory).expect("addi");
    }
    assert_eq!(a.reg("a0"), Some(200), "A ran the new code again, not the old block D compiled");
}

/// A block in a set older than a write counted on its page is not
/// taken, though the block's words are the words this hart fetches:
/// the found check reads the page's count, not the words, and the
/// revalidation (`current`) does not stand in for it. As in the test
/// above, hart A makes the page's set while a write is not yet settled
/// and hart D compiles into it; but the write stores the word that was
/// there, so A's decoded word and D's block alike, `current` passes,
/// and only the page's count, one more than the set's, shows the write.
#[test]
fn a_found_block_in_a_set_older_than_a_counted_write_is_not_taken_though_its_words_match() {
    use detrytus_jit::CodeStore;
    use std::sync::Arc;

    let source = r#"
top:    addi  a0, a0, 1
        wfi
"#;
    let (mut memory, image) = PortLike::new(source);
    let top = image.labels["top"] as i64;
    let page = detrytus_core::bus::page_of(top);
    let mut d = Hart::new(0);
    d.pc = top;
    d.step(&mut memory).expect("addi");
    let settled = memory.code_writes_settled_on(page);
    write_code(&mut memory, top, "addi a0, a0, 1");
    assert_eq!(memory.code_writes_on(page), settled + 1, "counted on its page");
    memory.in_flight = Some((page, memory.bus.code_writes(), settled));

    let store = Arc::new(CodeStore::<PortLike>::new(2));
    let mut jit_a = Jit::sharing(Arc::clone(&store));
    let mut jit_d = Jit::sharing(Arc::clone(&store));

    let mut a = Hart::new(1);
    a.pc = top;
    assert_eq!(jit_a.run(&mut a, &mut memory, 100), 0, "cold");
    a.step(&mut memory).expect("addi");

    memory.misses = true;
    d.pc = top;
    run_top(&mut jit_d, &mut d, &mut memory, top);
    assert_eq!(jit_d.compiles(), 1, "D compiled into A's set");

    memory.misses = false;
    memory.in_flight = None;
    assert!(a.jit_fetch(&mut memory, top).is_some(), "A fetches the same word");
    a.pc = top;
    assert_eq!(jit_a.run(&mut a, &mut memory, 100), 0, "a set older than the write: not taken");
    assert_eq!(jit_a.compiles(), 0, "A compiled nothing");
}

/// A hart new to a page does not adopt a set another hart made before a
/// write counted on the page and not yet settled there: the adopt check
/// on its own, as the claim check, reading the settled count, would let
/// the claim through. Hart A makes the set, its first visit cold; hart
/// B's visit would make the key hot. Without the check B compiles into
/// the set: its words are current, so no old code runs, but the block
/// is kept under a count the page has passed, a compile a later look,
/// or another hart's found check, throws away. With it B retires the
/// set and interprets.
#[test]
fn a_set_another_hart_made_before_an_unsettled_write_is_not_adopted() {
    use detrytus_jit::CodeStore;
    use std::sync::Arc;

    let source = r#"
top:    addi  a0, a0, 1
        wfi
"#;
    let (mut memory, image) = PortLike::new(source);
    let top = image.labels["top"] as i64;
    let page = detrytus_core::bus::page_of(top);
    let store = Arc::new(CodeStore::<PortLike>::new(2));
    let mut jit_a = Jit::sharing(Arc::clone(&store));
    let mut jit_b = Jit::sharing(Arc::clone(&store));

    let mut a = Hart::new(0);
    a.pc = top;
    assert_eq!(jit_a.run(&mut a, &mut memory, 100), 0, "cold: hart a made the set");
    assert_eq!(jit_a.compiles(), 0);
    let settled = memory.code_writes_settled_on(page);
    write_code(&mut memory, top, "addi a0, a0, 100");
    assert_eq!(memory.code_writes_on(page), settled + 1, "counted on its page");
    memory.in_flight = Some((page, memory.bus.code_writes(), settled));
    assert_eq!(memory.code_writes_settled_on(page), settled, "not settled: a claim would pass");

    let mut b = Hart::new(1);
    b.pc = top;
    assert_eq!(jit_b.run(&mut b, &mut memory, 100), 0, "not adopted: interpreted");
    assert_eq!(jit_b.compiles(), 0, "nothing compiled into the older set");
}

/// `top`, then a `fence.i`: the source of
/// `fence_i_drops_compiled_code_the_best_effort_missed`.
const FENCED: &str = r#"
top:    addi  a0, a0, 1
        fence.i
        wfi
"#;

/// Write `source`'s code at `at`, as another hart's store would.
fn write_code(memory: &mut PortLike, at: i64, source: &str) {
    let new = detrytus_asm::assembler::assemble(source, None).expect("assembles");
    for (&addr, &tryte) in &new.trytes {
        memory.bus.poke(at + addr, tryte);
    }
}

/// Run `top` once, compiled or, where the JIT leaves it, interpreted.
fn run_top(jit: &mut Jit<PortLike>, hart: &mut Hart, memory: &mut PortLike, top: i64) {
    hart.pc = top;
    if jit.run(hart, memory, 100) == 0 {
        hart.step(memory).expect("addi");
    }
}

/// A `fence.i` drops only the fencing hart's own lookaside: the store
/// keeps every block, so the hart finds its block there again, checked
/// against its code, and another hart finds it too. Nothing compiles
/// twice.
#[test]
fn a_fence_i_keeps_the_store() {
    use detrytus_jit::CodeStore;
    use std::sync::Arc;

    let (mut memory, image) = PortLike::new(FENCED);
    let top = image.labels["top"] as i64;
    let store = Arc::new(CodeStore::<PortLike>::new(1));
    let mut jit_a = Jit::<PortLike>::sharing(Arc::clone(&store));
    let mut a = Hart::new(0);
    a.pc = top;
    assert_eq!(jit_a.run(&mut a, &mut memory, 100), 1, "compiled, up to the fence.i");
    assert_eq!(jit_a.compiles(), 1);
    let drops = a.code_drops();
    a.step(&mut memory).expect("fence.i");
    assert_eq!(a.code_drops(), drops + 1, "the fence.i dropped hart a's decoded code");
    a.pc = top;
    assert_eq!(jit_a.run(&mut a, &mut memory, 100), 1, "compiled, again");
    assert_eq!(a.reg("a0"), Some(2), "hart a's a0 went up by 1 a run");

    let mut jit_b = Jit::<PortLike>::sharing(Arc::clone(&store));
    let mut b = Hart::new(1);
    b.pc = top;
    assert_eq!(jit_b.run(&mut b, &mut memory, 100), 1, "compiled");
    assert_eq!(b.reg("a0"), Some(1), "hart b's a0 went up by 1");
    assert_eq!(jit_a.compiles(), 1, "hart a found its block in the store after its fence.i");
    assert_eq!(jit_b.compiles(), 0, "hart b found hart a's block");
}

/// A block whose words changed under a count that missed the store
/// (the best-effort test's case) is not taken after the hart's
/// `fence.i`: it no longer matches what the hart fetches, so its set
/// goes, and the page's next set compiles the new code.
#[test]
fn a_block_whose_words_changed_uncounted_is_not_taken_after_fence_i() {
    use detrytus_jit::CodeStore;
    use std::sync::Arc;

    let (mut memory, image) = PortLike::new(FENCED);
    memory.misses = true;
    let top = image.labels["top"] as i64;
    let store = Arc::new(CodeStore::<PortLike>::new(1));
    let mut jit = Jit::<PortLike>::sharing(Arc::clone(&store));
    let mut hart = Hart::new(0);
    hart.pc = top;
    assert_eq!(jit.run(&mut hart, &mut memory, 100), 1, "compiled, up to the fence.i");
    write_code(&mut memory, top, "addi a0, a0, 100");
    hart.pc = top;
    assert_eq!(jit.run(&mut hart, &mut memory, 100), 1);
    assert_eq!(hart.reg("a0"), Some(2), "the old code ran: the best effort missed the store");
    hart.step(&mut memory).expect("fence.i");
    run_top(&mut jit, &mut hart, &mut memory, top);
    assert_eq!(hart.reg("a0"), Some(102), "after fence.i the new code ran");
    run_top(&mut jit, &mut hart, &mut memory, top);
    assert_eq!(hart.reg("a0"), Some(202), "and again");
    assert_eq!(jit.compiles(), 2, "the new code was compiled");
}

/// A hart new to a page does not take a block another hart compiled
/// from words since replaced, though the count missed the store: the
/// block is checked against what this hart fetches.
#[test]
fn a_block_another_hart_compiled_from_old_words_is_not_taken() {
    use detrytus_jit::CodeStore;
    use std::sync::Arc;

    let (mut memory, image) = PortLike::new(FENCED);
    memory.misses = true;
    let top = image.labels["top"] as i64;
    let store = Arc::new(CodeStore::<PortLike>::new(1));
    let mut jit_a = Jit::<PortLike>::sharing(Arc::clone(&store));
    let mut a = Hart::new(0);
    a.pc = top;
    assert_eq!(jit_a.run(&mut a, &mut memory, 100), 1, "compiled, up to the fence.i");
    assert_eq!(jit_a.compiles(), 1);
    write_code(&mut memory, top, "addi a0, a0, 100");

    let mut jit_b = Jit::<PortLike>::sharing(Arc::clone(&store));
    let mut b = Hart::new(1);
    run_top(&mut jit_b, &mut b, &mut memory, top);
    assert_eq!(b.reg("a0"), Some(100), "hart b ran the new code, not hart a's block");
}

/// A block found in the store, one of whose pcs no longer fetches for
/// this hart (its word, replaced under a count that missed the store,
/// does not decode), is left to the interpreter, which raises what it
/// raises; the set is kept, and the hart that compiled the block finds
/// it there again once its words are back.
#[test]
fn a_found_block_whose_code_no_longer_fetches_is_left_to_the_interpreter() {
    use detrytus_jit::CodeStore;
    use std::sync::Arc;

    let source = r#"
top:    addi  a0, a0, 1
        addi  a0, a0, 1
        fence.i
        wfi
"#;
    let (mut memory, image) = PortLike::new(source);
    memory.misses = true;
    let top = image.labels["top"] as i64;
    let store = Arc::new(CodeStore::<PortLike>::new(1));
    let mut jit_a = Jit::<PortLike>::sharing(Arc::clone(&store));
    let mut a = Hart::new(0);
    a.pc = top;
    assert_eq!(jit_a.run(&mut a, &mut memory, 100), 2, "compiled, up to the fence.i");
    assert_eq!(jit_a.compiles(), 1);

    // The block's second word, made one that does not decode (a block
    // operation needs three different registers; traps/illegal.toml).
    let second = top + 3;
    write_code(&mut memory, second, ".word -45 + 2*243 + 2*6561 + 4*177147");
    let mut jit_b = Jit::<PortLike>::sharing(Arc::clone(&store));
    let mut b = Hart::new(1);
    b.pc = top;
    assert!(b.jit_fetch(&mut memory, top).is_some(), "the entry fetches");
    assert!(b.jit_fetch(&mut memory, second).is_none(), "the second pc does not");
    assert_eq!(jit_b.run(&mut b, &mut memory, 100), 0, "left to the interpreter");
    assert_eq!(jit_b.compiles(), 0);

    // The words back, hart a fences and finds its block in the kept set.
    write_code(&mut memory, second, "addi a0, a0, 1");
    a.step(&mut memory).expect("fence.i");
    a.pc = top;
    assert_eq!(jit_a.run(&mut a, &mut memory, 100), 2, "compiled");
    assert_eq!(jit_a.compiles(), 1, "hart a's block, still in the store");
}

/// On the host's clock a CSR access compiled code makes sees the clock
/// as the hart's thread keeps it: not moved a tick a step, as rounds
/// mode's is, and, after a read of `time` took it from the host, that
/// fresher time kept, not the older copy put back.
#[test]
fn a_compiled_time_read_takes_the_hosts_clock_and_keeps_it() {
    let source = r#"
        addi  t0, t0, 1
        addi  t0, t0, 1
        csrr  a0, time
        wfi
"#;
    for (clock, read, after) in [(None, 1000, 1000), (Some(5000), 5000, 5000)] {
        let (mut memory, _) = PortLike::new(source);
        memory.clock = clock;
        let mut hart = Hart::new(0);
        hart.time = 1000;
        let ran = Jit::<PortLike>::with_threshold(1).run(&mut hart, &mut memory, 100);
        assert_eq!(ran, 3, "{clock:?}: compiled, to the csrr");
        assert_eq!(hart.reg("a0"), Some(read), "{clock:?}: the time read");
        assert_eq!(hart.time, after, "{clock:?}: the hart's clock after");
    }
}
