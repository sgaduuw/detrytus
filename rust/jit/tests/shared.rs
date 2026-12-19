//! Harts sharing one store of compiled code (#203): a block one JIT
//! compiled runs for another without being compiled again; a module is
//! freed once nothing holds it, a JIT's lookaside included (#206); and a
//! set made before a write to its page is neither compiled into nor run
//! from after it, by a JIT that has seen the write counted.
//!
//! Each JIT runs on rounds mode's bus, one after another, on one thread:
//! what is checked is what the harts share, not how they race. There a
//! set older than a write is always caught when a JIT takes it from the
//! store, so a claim's own check of the page's count is never what
//! declines; port_like.rs covers that, with counts it scripts.

use std::sync::Arc;
use std::sync::atomic::Ordering::SeqCst;

use detrytus_core::accel::Accelerator;
use detrytus_core::bus::{Access, Bus};
use detrytus_core::hart::Hart;
use detrytus_core::memory::{Context, Memory};
use detrytus_jit::{CodeStore, Jit};

/// A loop on RAM page 1, adding 3 to t0 200 times, to a `wfi` that
/// compiled code leaves to the interpreter.
const LOOP: &str = r#"
        .org  19683
top:    li    t0, 0
        li    t1, 200
loop:   addi  t0, t0, 3
        addi  t1, t1, -1
        bne   t1, r0, loop
end:    wfi
"#;

/// One instruction on RAM page 1, then a `wfi`.
const STEP: &str = r#"
        .org  19683
top:    addi  a0, a0, 1
end:    wfi
"#;

/// A bus of 9 pages holding `source`'s code, and its labels `top`,
/// `end` and, if it has one, `loop`.
fn bus_with(source: &str) -> (Bus, impl Fn(&str) -> i64) {
    let image = detrytus_asm::assembler::assemble(source, None).expect("assembles");
    let mut bus = Bus::new(9);
    for (&addr, &tryte) in &image.trytes {
        bus.poke(addr, tryte);
    }
    (bus, move |label: &str| image.labels[label] as i64)
}

/// The word `insn` assembles to.
fn word_of(insn: &str) -> i64 {
    let image = detrytus_asm::assembler::assemble(insn, None).expect("assembles");
    let mut scratch = Bus::new(1);
    for (&addr, &tryte) in &image.trytes {
        scratch.poke(addr, tryte);
    }
    scratch.read(&mut Context::new(0), 0, 3, Access::Load).expect("RAM")
}

/// Write `word` at `addr` as a hart's store would, counting a code
/// write if the word was decoded.
fn write(bus: &mut Bus, addr: i64, word: i64) {
    bus.write(&mut Context::new(0), addr, 3, word).expect("RAM");
}

/// Run `hart` from `top` to `end`, compiled where the JIT has the code
/// and interpreted where it has not, as the machine does: how many
/// instructions ran compiled.
fn drive(jit: &mut Jit, hart: &mut Hart, bus: &mut Bus, top: i64, end: i64) -> u64 {
    hart.pc = top;
    let mut compiled = 0;
    while hart.pc != end {
        let ran = jit.run(hart, bus, 1000);
        compiled += ran;
        if ran == 0 {
            hart.step(bus).expect("steps");
        }
    }
    compiled
}

/// The second JIT finds the first's blocks in the store: it compiles
/// nothing, and runs the loop compiled to the same end.
#[test]
fn two_jits_on_one_store_compile_a_loop_once() {
    let (mut bus, at) = bus_with(LOOP);
    let (top, end) = (at("top"), at("end"));
    // Compiled from the first visit, so the first JIT compiles every
    // block the loop runs through.
    let store = Arc::new(CodeStore::<Bus>::new(1));
    let mut first = Jit::sharing(Arc::clone(&store));
    let mut second = Jit::sharing(Arc::clone(&store));
    let (mut one, mut two) = (Hart::new(0), Hart::new(0));
    assert!(drive(&mut first, &mut one, &mut bus, top, end) > 0);
    assert!(first.compiles() > 0, "the first JIT compiled the loop");
    let ran = drive(&mut second, &mut two, &mut bus, top, end);
    assert_eq!(second.compiles(), 0, "the second compiled nothing: the store had it");
    assert!(ran > 0, "the second ran the loop compiled");
    assert_eq!(one.reg("t0"), Some(600));
    assert_eq!(two.reg("t0"), one.reg("t0"));
    assert_eq!(two.reg("t1"), one.reg("t1"));
}

/// A page's module is freed once nothing holds it (#206): not while
/// another JIT's lookaside still holds a block from it after a write
/// to the page, but once that JIT lets go; and every module once the
/// JITs and their store are gone.
#[test]
fn code_is_freed_when_its_last_holder_lets_go() {
    let (mut bus, at) = bus_with(LOOP);
    let (top, end) = (at("top"), at("end"));
    let store = Arc::new(CodeStore::<Bus>::new(1));
    let live = store.live_counter();
    let mut first = Jit::sharing(Arc::clone(&store));
    let mut second = Jit::sharing(Arc::clone(&store));
    let mut hart = Hart::new(0);
    drive(&mut first, &mut hart, &mut bus, top, end);
    drive(&mut second, &mut hart, &mut bus, top, end);
    assert_eq!(store.live_modules(), 1, "one page's code, in one module");

    // The loop's step becomes 5: a code write on its page.
    let before = bus.code_writes();
    write(&mut bus, at("loop"), word_of("addi t0, t0, 5"));
    assert_eq!(bus.code_writes(), before + 1, "a write over decoded code");
    assert!(drive(&mut first, &mut hart, &mut bus, top, end) > 0);
    assert_eq!(hart.reg("t0"), Some(1000), "the new code ran");
    assert_eq!(store.live_modules(), 2, "the old module, still in the second's lookaside");
    assert!(drive(&mut second, &mut hart, &mut bus, top, end) > 0);
    assert_eq!(hart.reg("t0"), Some(1000), "the new code ran");
    assert_eq!(second.compiles(), 0, "the first's new blocks, found in the store");
    assert_eq!(store.live_modules(), 1, "the old module, freed by its last holder");

    drop((first, second, bus));
    assert_eq!(store.live_modules(), 1, "the store keeps the page's code");
    drop(store);
    assert_eq!(live.load(SeqCst), 0, "every module freed with the store");
}

/// A set made before a write to its page, its count the page's then, is
/// not compiled into after the write. Here the JIT whose visit makes the
/// key hot is new to the page, so it finds the set stale on taking it
/// from the store, retires it and declines; were the set its own, the
/// claim's check of the page's count would (port_like.rs,
/// `a_claim_on_a_set_made_before_a_settled_write_declines`). Either way
/// the next set is made after the write, and its code compiled is the
/// new code.
#[test]
fn a_set_made_before_a_write_is_not_compiled_into_after_it() {
    let (mut bus, at) = bus_with(STEP);
    let top = at("top");
    let store = Arc::new(CodeStore::<Bus>::new(2));
    let mut first = Jit::sharing(Arc::clone(&store));
    let mut second = Jit::sharing(Arc::clone(&store));
    let (mut one, mut two) = (Hart::new(0), Hart::new(0));

    // The first visit makes the page's set, and is cold: interpreted,
    // which decodes the word.
    one.pc = top;
    assert_eq!(first.run(&mut one, &mut bus, 100), 0, "cold");
    one.step(&mut bus).expect("addi");
    assert_eq!(one.reg("a0"), Some(1));

    let before = bus.code_writes();
    write(&mut bus, top, word_of("addi a0, a0, 100"));
    assert_eq!(bus.code_writes(), before + 1, "a write over decoded code");

    // The second visit, by a JIT new to the page, finds the set made
    // before the write: declined, so interpreted.
    two.pc = top;
    assert_eq!(second.run(&mut two, &mut bus, 100), 0, "declined, not compiled");
    assert_eq!(second.compiles(), 0);
    two.step(&mut bus).expect("addi");
    assert_eq!(two.reg("a0"), Some(100), "the new code, interpreted");

    // A new set, made after the write: cold once, then compiled.
    let mut ran = 0;
    for _ in 0..3 {
        two.pc = top;
        ran = second.run(&mut two, &mut bus, 100);
        if ran > 0 {
            break;
        }
        two.step(&mut bus).expect("addi");
    }
    assert_eq!(ran, 1, "compiled");
    assert_eq!(second.compiles(), 1);
    assert_eq!(two.reg("a0"), Some(300), "the new code, compiled");
}

/// A JIT new to a page that was written since another compiled it does
/// not run the old code, though the page's old set is still in the
/// store: it has seen the write's count, so it takes no set older than
/// that (an exec into recycled frames, run by a hart that never ran
/// them). The JIT that compiled the old code runs the new code next.
#[test]
fn a_jit_new_to_a_written_page_does_not_run_its_old_code() {
    let (mut bus, at) = bus_with(STEP);
    let (top, end) = (at("top"), at("end"));
    let store = Arc::new(CodeStore::<Bus>::new(1));
    let mut first = Jit::sharing(Arc::clone(&store));
    let mut second = Jit::sharing(Arc::clone(&store));
    let (mut one, mut two) = (Hart::new(0), Hart::new(0));

    assert_eq!(drive(&mut first, &mut one, &mut bus, top, end), 1, "compiled");
    assert_eq!(one.reg("a0"), Some(1));

    let before = bus.code_writes();
    write(&mut bus, top, word_of("addi a0, a0, 100"));
    assert_eq!(bus.code_writes(), before + 1, "a write over decoded code");

    drive(&mut second, &mut two, &mut bus, top, end);
    assert_eq!(two.reg("a0"), Some(100), "the new code, not the old block");
    drive(&mut first, &mut one, &mut bus, top, end);
    assert_eq!(one.reg("a0"), Some(101), "the new code for the first JIT too");
}

/// One visit of `hart` to `top`: compiled if the JIT has it, else
/// interpreted. How many instructions ran compiled.
fn visit(jit: &mut Jit, hart: &mut Hart, bus: &mut Bus, top: i64) -> u64 {
    hart.pc = top;
    let ran = jit.run(hart, bus, 1);
    if ran == 0 {
        hart.step(bus).expect("steps");
    }
    ran
}

/// A JIT counts its visits to cold code on its own and takes them to
/// the key's set in batches (64 at most, `VISIT_BATCH`), and at once
/// when they would make the key hot: the key is still hot on the
/// store's `hot`th visit, and a JIT that found the key cold finds the
/// block another JIT compiled since within a batch of its own visits,
/// not only once its own count would have made the key hot (#203).
#[test]
fn a_jit_that_found_a_key_cold_finds_its_block_within_a_batch() {
    let (mut bus, at) = bus_with(STEP);
    let top = at("top");
    let store = Arc::new(CodeStore::<Bus>::new(500));
    let mut first = Jit::sharing(Arc::clone(&store));
    let mut second = Jit::sharing(Arc::clone(&store));
    let mut hart = Hart::new(0);
    assert_eq!(visit(&mut second, &mut hart, &mut bus, top), 0, "cold");
    let mut cold = 0;
    while visit(&mut first, &mut hart, &mut bus, top) == 0 {
        cold += 1;
        assert!(cold < 1000, "never compiled");
    }
    assert_eq!(first.compiles(), 1);
    assert_eq!(cold + 2, 500, "hot on the store's 500th visit, the second JIT's one included");
    let mut late = 1;
    while visit(&mut second, &mut hart, &mut bus, top) == 0 {
        late += 1;
        assert!(late < 1000, "never found");
    }
    assert!(late <= 64, "found {late} visits late");
    assert_eq!(second.compiles(), 0, "found in the store");
}
