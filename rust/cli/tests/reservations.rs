//! Reservations as the machine keeps them where isa.md 7.9 leaves a
//! choice: what a program sees of them that the spec does not settle,
//! so the conformance suite cannot hold it, and where the two RAM
//! layouts may part.

use detrytus_asm::assemble;
use detrytus_core::packed::PackedRam;
use detrytus_core::ram::Ram;
use detrytus_core::{Machine, Outcome};

/// isa.md 7.9 lets an `sc` fail when a page table change has moved its
/// word to another physical word; rounds mode on `TryteRam` does not: it
/// stores to the new word (platform.md Reservations). Virtual page 50
/// maps to RAM page 60 for the `lr`, then to page 61 for the `sc`.
#[test]
fn an_sc_whose_word_moved_to_other_ram_still_stores_in_rounds_mode() {
    let m = moved_word(Machine::new(729, 1));
    assert_eq!(m.boot_hart().reg("a4"), Some(0), "the sc stored");
    assert_eq!(m.boot_hart().reg("a5"), Some(5), "to the new word");
}

/// On `PackedRam` the same `sc` fails, as 7.9 lets it: its reservation is
/// the word `lr` reserved, by physical address, and the `sc` reaches
/// another (platform.md Reservations). The one place rounds mode's
/// layouts may part, and no program relies on it.
#[test]
fn on_packed_ram_an_sc_whose_word_moved_fails() {
    let m = moved_word(Machine::with_ram(729, 1, 1, PackedRam::new(729)));
    assert_eq!(m.boot_hart().reg("a4"), Some(1), "the sc failed");
    assert_eq!(m.boot_hart().reg("a5"), Some(0), "the new word as it was");
}

/// Run the moved-word program on `m`: it ends in `sys` (code 4).
fn moved_word<R: Ram>(mut m: Machine<R>) -> Machine<R> {
    let program = r#"
        .include "kernel.s"
        li    t0, 50 * PAGE + 3
        li    t2, 5
        lr    a2, (t0)
        li    t1, LEAF0 + 3 * 50
        li    t3, LEAF + R + W + A + D + 61 * PAGE
        sw    t3, 0(t1)
        fence.vm zero, zero
        sc    a4, t2, (t0)
        lw    a5, 0(t0)
        sys
        .org  LEAF0 + 3 * 50
        .word LEAF + R + W + A + D + 60 * PAGE
        .org  LEAF0 + 3 * 103
        .word LEAF + R + W + A + D + 103 * PAGE
    "#;
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../../conformance/paging/sc.s");
    let image = assemble(program, Some(file)).expect("assembles");
    for (&addr, &tryte) in &image.trytes {
        m.bus.poke(addr, tryte);
    }
    assert!(matches!(m.run(10_000), Outcome::Exit { code: 4, .. }));
    m
}
