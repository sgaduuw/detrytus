//! Reservations as the machine keeps them where isa.md 7.9 leaves a
//! choice: what a program sees of them that the spec does not settle,
//! so the conformance suite cannot hold it.

use detrytus_asm::assemble;
use detrytus_core::{Machine, Outcome};

/// Run `access` in ring -1 after an `lr` of a word in page 50, with
/// pages 50 and 51 mapped read-only, `t1` in page 51 and 5 in `t2`.
fn run(access: &str) -> Machine {
    let program = format!(
        r#"
        .include "user.s"
        li    t0, 50 * PAGE + 3
        li    t1, 51 * PAGE + 3
        li    t2, 5
        lr    a3, (t0)
        {access}
        sys
        .org  LEAF0 + 3 * 50
        .word LEAF + R + U + A + 50 * PAGE
        .org  LEAF0 + 3 * 51
        .word LEAF + R + U + A + 51 * PAGE
    "#
    );
    // A name in the paging cases' directory, so `.include` finds them.
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../../conformance/paging/sc.s");
    let image = assemble(&program, Some(file)).expect("assembles");
    let mut m = Machine::new(729, 1);
    for (&addr, &tryte) in &image.trytes {
        m.bus.poke(addr, tryte);
    }
    m
}

/// isa.md does not say whether an `sc` that fails may fault where its
/// store would. detrytus decides an `sc` from the reservation first and
/// translates for the store only when it will store, so one that fails
/// never faults. Here the `sc` names a read-only page it holds no
/// reservation on.
#[test]
fn a_failing_sc_never_translates_for_its_store() {
    // The page is read-only: a store there takes a store page fault (8).
    let mut m = run("sw    t2, 0(t1)");
    assert!(matches!(m.run(10_000), Outcome::Exit { code: 8, .. }), "a store faults");
    let mut m = run("sc    a4, t2, (t1)");
    // The program's own `sys` (cause 4) ends it, not a page fault.
    assert!(matches!(m.run(10_000), Outcome::Exit { code: 4, .. }), "the sc did not fault");
    assert_eq!(m.boot_hart().reg("a4"), Some(1), "the sc failed");
}
