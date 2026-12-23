//! Strict `fence.i` (`Bus::strict_fence_i`, `run --strict-fence-i`): a
//! hart keeps the code it decoded, whoever wrote over it, until its own
//! `fence.i`. A word it never decoded it reads from RAM, new at once.
//!
//! Each case runs on both RAM layouts, which count code writes their own
//! way (`TryteRam` and `PackedRam`). The hart is the real one, stepped on
//! a real `Bus`: words are written with `Bus::write`, as a store would,
//! and `hart.pc` is set to the word to run.

use detrytus_core::bus::{Bus, PAGE};
use detrytus_core::hart::Hart;
use detrytus_core::isa;
use detrytus_core::memory::{Context, Memory};
use detrytus_core::packed::PackedRam;
use detrytus_core::ram::{Ram, TryteRam};

/// Where the words are: RAM page 2, a word apart.
const X: i64 = 2 * PAGE;
const FENCE: i64 = X + 3;
const Y: i64 = X + 6;

/// `addi a0, a0, imm`.
fn addi(imm: i64) -> i64 {
    let a0 = isa::reg_number("a0").expect("a register");
    let op = isa::by_name("addi").expect("an instruction");
    isa::encode(op, &[("rd", a0), ("rs1", a0), ("imm", imm)]).expect("fits")
}

/// `fence.i`.
fn fence_i() -> i64 {
    isa::encode(isa::by_name("fence.i").expect("an instruction"), &[]).expect("fits")
}

/// A bus on `ram` with harts 0 and 1, strict or not, holding a `fence.i`
/// at `FENCE`, and hart 0 to step.
fn machine<R: Ram>(ram: R, strict: bool) -> (Bus<R>, Hart) {
    let mut bus = Bus::with_ram(5, &[0, 1], ram);
    bus.strict_fence_i = strict;
    bus.write(&mut Context::new(0), FENCE, 3, fence_i()).unwrap();
    (bus, Hart::new(0))
}

/// Store `word` at `addr` as hart `by`.
fn store<R: Ram>(bus: &mut Bus<R>, by: i64, addr: i64, word: i64) {
    bus.write(&mut Context::new(by), addr, 3, word).unwrap();
}

/// Step the instruction at `pc` and give a0.
fn run<R: Ram>(hart: &mut Hart, bus: &mut Bus<R>, pc: i64) -> i64 {
    hart.pc = pc;
    hart.step(bus).expect("a step");
    hart.reg("a0").unwrap()
}

/// A store by `by` over a decoded word: the old word runs until the hart's
/// own `fence.i`, and then the new one.
fn keeps_decoded_word<R: Ram>(ram: R, by: i64) {
    let (mut bus, mut hart) = machine(ram, true);
    store(&mut bus, 0, X, addi(1));
    assert_eq!(run(&mut hart, &mut bus, X), 1);
    store(&mut bus, by, X, addi(100));
    assert_eq!(bus.code_writes(), 1, "a code write, though the hart keeps its copy");
    assert_eq!(run(&mut hart, &mut bus, X), 2, "the old word");
    assert_eq!(run(&mut hart, &mut bus, X), 3, "the old word again");
    run(&mut hart, &mut bus, FENCE);
    assert_eq!(run(&mut hart, &mut bus, X), 103, "the new word after fence.i");
}

#[test]
fn a_strict_hart_keeps_a_word_it_decoded_across_its_own_store() {
    keeps_decoded_word(TryteRam::default(), 0);
    keeps_decoded_word(PackedRam::new(5), 0);
}

#[test]
fn a_strict_hart_keeps_a_word_it_decoded_across_another_harts_store() {
    keeps_decoded_word(TryteRam::default(), 1);
    keeps_decoded_word(PackedRam::new(5), 1);
}

/// Y is on the page of X, and never decoded: a store over it is no code
/// write, and one over X is; the hart, which keeps X, reads the new Y.
fn reads_undecoded_word_new<R: Ram>(ram: R) {
    let (mut bus, mut hart) = machine(ram, true);
    store(&mut bus, 0, X, addi(1));
    store(&mut bus, 0, Y, addi(5));
    assert_eq!(run(&mut hart, &mut bus, X), 1);
    store(&mut bus, 1, Y, addi(7));
    assert_eq!(bus.code_writes(), 0, "Y was never decoded");
    store(&mut bus, 1, X, addi(100));
    assert_eq!(bus.code_writes(), 1);
    assert_eq!(run(&mut hart, &mut bus, Y), 8, "the new Y, no fence.i needed");
}

#[test]
fn a_strict_hart_reads_a_word_it_never_decoded_new_at_once() {
    reads_undecoded_word_new(TryteRam::default());
    reads_undecoded_word_new(PackedRam::new(5));
}

/// A `fence.i` drops what the hart decoded, so a second store before it
/// fetches again is read, not the first.
fn reads_ram_after_fence_i<R: Ram>(ram: R) {
    let (mut bus, mut hart) = machine(ram, true);
    store(&mut bus, 0, X, addi(1));
    assert_eq!(run(&mut hart, &mut bus, X), 1);
    store(&mut bus, 1, X, addi(100));
    run(&mut hart, &mut bus, FENCE);
    store(&mut bus, 1, X, addi(7));
    assert_eq!(run(&mut hart, &mut bus, X), 8, "the second store's word");
}

#[test]
fn a_strict_hart_reads_ram_after_its_fence_i() {
    reads_ram_after_fence_i(TryteRam::default());
    reads_ram_after_fence_i(PackedRam::new(5));
}

/// The same as the first case with the flag off, which pins the rule
/// strict changes: a store over decoded code is seen by the next fetch.
fn sees_store_at_once<R: Ram>(ram: R) {
    let (mut bus, mut hart) = machine(ram, false);
    store(&mut bus, 0, X, addi(1));
    assert_eq!(run(&mut hart, &mut bus, X), 1);
    store(&mut bus, 0, X, addi(100));
    assert_eq!(run(&mut hart, &mut bus, X), 101, "the new word, no fence.i");
}

#[test]
fn without_strict_a_store_over_decoded_code_is_seen_at_once() {
    sees_store_at_once(TryteRam::default());
    sees_store_at_once(PackedRam::new(5));
}

fn bus_says<R: Ram>(ram: R, strict: bool) -> (bool, bool) {
    let (mut bus, _) = machine(ram, strict);
    (bus.fence_i(), bus.strict_fence_i())
}

#[test]
fn bus_fence_i_says_drop_only_under_strict() {
    for strict in [false, true] {
        assert_eq!(bus_says(TryteRam::default(), strict), (strict, strict));
        assert_eq!(bus_says(PackedRam::new(5), strict), (strict, strict));
    }
}
