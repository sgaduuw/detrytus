//! A JIT run on one memory and then on another (#114, stage 5): what it
//! kept from the first, compiled code and the pages it reached
//! directly, must not reach the second. Nothing in the machine moves a
//! JIT between memories, but `Accelerator::run` takes any.

use detrytus_core::accel::Accelerator;
use detrytus_core::bus::{Access, Bus};
use detrytus_core::hart::Hart;
use detrytus_core::memory::{Context, Memory};
use detrytus_jit::Jit;

/// Copy the word at 19683 (page 1) to 19686, then stop at a `wfi`,
/// which compiled code leaves to the interpreter.
const COPY: &str = r#"
        li    t0, 19683
        lw    a0, 0(t0)
        sw    a0, 3(t0)
        wfi
"#;

/// A bus of 9 pages holding `source`'s code, and `word` at 19683.
fn bus_with(source: &str, word: i64) -> Bus {
    let image = detrytus_asm::assembler::assemble(source, None).expect("assembles");
    let mut bus = Bus::new(9);
    for (&addr, &tryte) in &image.trytes {
        bus.poke(addr, tryte);
    }
    let c = &mut Context::new(0);
    bus.write(c, 19683, 3, word).expect("RAM");
    bus
}

fn word(bus: &mut Bus, addr: i64) -> i64 {
    bus.read(&mut Context::new(0), addr, 3, Access::Load).expect("RAM")
}

/// Run the code at 0 on a fresh hart, compiled from the first visit.
fn run(jit: &mut Jit, bus: &mut Bus) -> u64 {
    let mut hart = Hart::new(0);
    jit.run(&mut hart, bus, 100)
}

/// The pages the JIT reached directly on one bus are not the other's,
/// though the two harts' views of memory are alike in every other way:
/// the second run must load and store the second bus's words.
#[test]
fn pages_found_on_one_memory_are_not_used_on_another() {
    let mut jit = Jit::with_threshold(1);
    let mut first = bus_with(COPY, 111);
    assert_eq!(run(&mut jit, &mut first), 3);
    assert_eq!(word(&mut first, 19686), 111);
    let mut second = bus_with(COPY, 222);
    assert_eq!(run(&mut jit, &mut second), 3);
    assert_eq!(word(&mut second, 19686), 222, "the second bus's word, copied on it");
    assert_eq!(word(&mut first, 19686), 111, "the first bus untouched");
}

/// Code compiled on one bus is not run for another's, though it is at
/// the same address and neither saw a store to code.
#[test]
fn code_compiled_on_one_memory_is_not_run_on_another() {
    let mut jit = Jit::with_threshold(1);
    let mut first = bus_with(COPY, 111);
    assert_eq!(run(&mut jit, &mut first), 3);
    let other = COPY.replace("3(t0)", "6(t0)");
    let mut second = bus_with(&other, 222);
    assert_eq!(run(&mut jit, &mut second), 3);
    assert_eq!(word(&mut second, 19689), 222, "the second bus's own code ran");
    assert_eq!(word(&mut second, 19686), 0, "not the first's");
}
