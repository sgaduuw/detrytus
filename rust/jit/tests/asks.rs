//! Where the machine asks the JIT for code: a pc it asks for often is
//! compiled, with up to 256 instructions after it, so asking at every
//! pc of a long run without a jump compiles that run over and over.

use std::cell::Cell;
use std::rc::Rc;

use detrytus_core::Machine;
use detrytus_core::accel::Accelerator;
use detrytus_core::bus::Bus;
use detrytus_core::hart::Hart;
use detrytus_jit::Jit;

/// The JIT, telling how many blocks it compiled and how many
/// instructions ran in them.
struct Counting(Jit<Bus>, Rc<Cell<(u64, u64)>>);

impl Accelerator for Counting {
    fn run(&mut self, hart: &mut Hart, bus: &mut Bus, budget: u64) -> u64 {
        let ran = self.0.run(hart, bus, budget);
        self.1.set((self.0.compiles(), self.1.get().1 + ran));
        ran
    }

    fn refused(&self) -> bool {
        self.0.refused()
    }
}

/// A machine with `source` at 0 and a JIT that compiles what it is asked
/// for `hot` times, and that JIT's counts.
fn machine(source: &str, hot: u32) -> (Machine, Rc<Cell<(u64, u64)>>) {
    let image = detrytus_asm::assemble(source, None).expect("assembles");
    let mut machine = Machine::new(9, 1);
    for (&addr, &tryte) in &image.trytes {
        machine.bus.poke(addr, tryte);
    }
    let counts = Rc::new(Cell::new((0, 0)));
    machine.set_accelerator(Some(Box::new(Counting(Jit::with_threshold(hot), counts.clone()))));
    (machine, counts)
}

/// Instructions in a row in the loop's body.
const ROW: usize = 3000;

/// A loop whose body is one long row, cut at a step that is another
/// place in it each time, as a timer cuts a program's: compiled code
/// that does not fit in what is left before the cut is declined there.
/// The row takes about ROW / 256 blocks; it took one for nearly every
/// instruction while the machine asked again every eight steps.
#[test]
fn a_long_row_is_not_compiled_from_each_of_its_instructions() {
    let row = "        addi  a0, a0, 1\n".repeat(ROW);
    let source = format!("loop:\n{row}        j     loop\n");
    let (mut machine, counts) = machine(&source, 20);
    const CUTS: i64 = 3000;
    const SLICE: u64 = 997;
    for _ in 0..CUTS {
        machine.run(SLICE);
        let (compiles, _) = counts.get();
        assert!(compiles <= 100, "{compiles} blocks for a row of {ROW} instructions");
    }
    let (_, hart) = machine.harts().next().expect("one hart");
    // The row ran as often as the steps say, a jump each time round.
    let (steps, round) = (CUTS * SLICE as i64, ROW as i64 + 1);
    assert_eq!(hart.reg("a0"), Some(steps - steps / round));
    let (compiles, _) = counts.get();
    assert!(compiles >= ROW as u64 / 256, "the row was compiled: {compiles} blocks");
}

/// The code after an instruction the JIT never runs, here a `fence`, is
/// asked for though no jump lands there, or it would be interpreted for
/// good: this loop's one jump lands on the `fence`.
#[test]
fn a_loop_that_starts_with_a_fence_runs_compiled_after_it() {
    let row = "        addi  a0, a0, 1\n".repeat(100);
    let (mut machine, counts) =
        machine(&format!("loop:   fence rw, rw\n{row}        j     loop\n"), 20);
    const STEPS: u64 = 200_000;
    machine.run(STEPS);
    let (_, ran) = counts.get();
    assert!(ran * 2 > STEPS, "{ran} of {STEPS} steps compiled");
}
