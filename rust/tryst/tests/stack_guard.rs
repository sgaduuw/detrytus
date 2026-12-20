//! The stack's guard (docs/tryst.md section 9) against frames bigger than
//! a page: an overflow must stop with an access fault in the boot page,
//! never run on into the device pages below it (console at -1, power
//! control at -2, the hart controller at -3 and -4).

mod common;

use common::*;
use detrytus_core::Outcome;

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
