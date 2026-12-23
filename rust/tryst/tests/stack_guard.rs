//! The stack's guard (docs/tryst.md section 9) against frames bigger than
//! a page: an overflow must stop with an access fault in the boot page,
//! never run on into the device pages below it (console at -1, power
//! control at -2, the hart controller at -3 and -4); and frames too big
//! for an immediate to reach across.

mod common;

use common::*;
use detrytus_core::Outcome;

/// The largest immediate of a load, a store or `addi` (isa.md 6: 16
/// trits).
const IMM_MAX: i64 = (43_046_721 - 1) / 2;

/// A frame of 7,200,000 words, past what an immediate reaches from `sp`
/// or `s0`, with `n` kept in a saved register across a call: the saved
/// register's place is past the immediate too.
const HUGE: &str = "
    fn keep(n: Word) -> Word { if n > 100 { keep(n - 1) } else { n } }
    fn big(n: Word) -> Word {
        let mut a = [0; 7200000];
        a[0] = n;
        a[7199999] = n + 1;
        let k = keep(n * 2);
        a[0] + a[7199999] + k + n
    }
    fn main() -> Word { big(5) }";

fn assert_guarded(src: String) {
    let (stopped, console) = within(120, move || {
        let mut machine = load(&src).0;
        let outcome = machine.run(50_000_000);
        (outcome, machine.bus.console.text())
    })
    .expect("stopped in time");
    let Outcome::Unhandled { cause, tval, .. } = stopped else {
        panic!("not a trap: {stopped:?}, console {console:?}")
    };
    assert_eq!(cause, 3, "{stopped:?}");
    assert!((-9841..=9841).contains(&tval), "the fault is not in the boot page: {stopped:?}");
}

/// A local of 16,777 words (2.6 pages) filled before the recursive call:
/// the fill reaches the power-off register and the machine exits cleanly
/// with the depth as its status.
#[test]
fn a_frame_of_several_pages_stops_at_the_boot_page() {
    assert_guarded(
        "fn down(n: Word) -> Word {
             let buf: [Word; 16777] = [n; 16777];
             buf[16776] + down(n + 1)
         }
         fn main() -> Word { down(0) }"
            .to_string(),
    );
}

/// A local of 7,924 words (1.2 pages) written after the recursive call:
/// sp steps from page 1 over the boot page, and the saves of later frames
/// land in the console, power and hart controller pages.
#[test]
fn a_frame_of_a_page_and_more_stops_at_the_boot_page() {
    assert_guarded(
        "fn down(n: Word) -> Word {
             let r = down(n + 1);
             let buf: [Word; 7924] = [n; 7924];
             r + buf[7923] - n + 1
         }
         fn main() -> Word { down(0) }"
            .to_string(),
    );
}

/// A frame under a page whose locals are written only after its call
/// leaves sp up to a page below its lowest store, so a callee of several
/// pages must not take its first probe a whole page below sp: here sp
/// ends in the boot page, and probes a page below it would step over the
/// boot page into the console, power and hart controller pages, faulting
/// only at the reserved page -5. The callee's sizes put sp in the boot
/// page at the overflow (two phases of the descent).
#[test]
fn a_small_frame_then_a_frame_of_pages_stops_at_the_boot_page() {
    for big in [33729, 33800] {
        assert_guarded(format!(
            "fn f(n: Word) -> Word {{
                 let r = g(n + 1);
                 let buf: [Word; 6000] = [r; 6000];
                 buf[5999]
             }}
             fn g(n: Word) -> Word {{
                 let big: [Word; {big}] = [n; {big}];
                 big[{last}] + f(n + 1)
             }}
             fn main() -> Word {{ f(0) }}",
            last = big - 1
        ));
    }
}

/// A call's stack arguments move sp too, by the caller, after a frame
/// under a page whose locals are written only after the call: stored
/// from the bottom up, the lowest ones skip the boot page and reach the
/// console and power-off registers before any lands in the boot page,
/// and the run ends with a clean exit. Stored from the top down, the
/// first is within a word of the caller's sp, as a frame's first save
/// is. The driver's sizes put the caller's sp low in page 1 at the
/// overflow.
#[test]
fn stack_arguments_stop_at_the_boot_page() {
    let s = 16400;
    let params: Vec<String> = (0..s + 6).map(|i| format!("p{i}: Word")).collect();
    let args = vec!["n"; s + 6].join(", ");
    for d in [19391, 20388] {
        assert_guarded(format!(
            "fn leaf({params}) -> Word {{ p0 }}
             fn edge(n: Word) -> Word {{
                 let r = leaf({args});
                 let buf: [Word; 6550] = [r; 6550];
                 buf[6549]
             }}
             fn down(n: Word) -> Word {{
                 let r = edge(n) + down(n + 1);
                 let big: [Word; {d}] = [r; {d}];
                 big[{last}]
             }}
             fn main() -> Word {{ down(65) }}",
            params = params.join(", "),
            last = d - 1
        ));
    }
}

/// A frame past the immediate's reach assembles, and on the bare machine's
/// stack, which cannot hold it, its probes stop at the boot page (#213).
#[test]
fn a_frame_past_the_immediate_stops_at_the_boot_page() {
    const { assert!(7_200_000 * 3 > IMM_MAX) };
    assert_guarded(HUGE.to_string());
}

/// The same frame on a stack that holds it runs: its prologue, the saved
/// register and the epilogue reach across it (#213).
#[test]
fn a_frame_past_the_immediate_runs_on_a_stack_that_holds_it() {
    let outcome = within(120, || {
        let assembly = compiled(HUGE).assembly;
        // The memory map with 1,200 stack pages: the program follows them,
        // as it follows the bare machine's 243 (there are no statics).
        let pages = 1200;
        let free = (pages + 1) * PAGE - PAGE / 2 + 1;
        let program = free + (3 - free.rem_euclid(3)) % 3;
        let mapped: Vec<String> = assembly
            .lines()
            .map(|l| {
                if l.contains(".equ  tryst$stack_pages,") {
                    format!("        .equ  tryst$stack_pages, {pages}")
                } else if l.contains(".equ  tryst$program,") {
                    format!("        .equ  tryst$program, {program}")
                } else {
                    l.to_string()
                }
            })
            .collect();
        assert_eq!(mapped.iter().filter(|l| l.contains("tryst$stack_pages, 1200")).count(), 1);
        let image = detrytus_asm::assemble(&mapped.join("\n"), Some("main.s"))
            .unwrap_or_else(|e| panic!("does not assemble: {e}"));
        machine(image).run(50_000_000)
    })
    .expect("ran in time");
    assert!(matches!(outcome, Outcome::Exit { code: 26, .. }), "{outcome:?}");
}
