//! Big statics on the bare machine (docs/tryst.md section 9): a static
//! whose initialiser is all zeros is reserved, not stored, so a program
//! holds tryfs's in-memory disk, 243 blocks of 6,561 words, in an image
//! of a few kilobytes.

mod common;

use common::*;

const WORDS: i64 = 243 * 6561;

fn disk(init: &str) -> String {
    format!(
        "static mut DISK: [Word; {WORDS}] = {init};
         fn main() -> Word {{
             unsafe {{
                 DISK[{last}] = 7;
                 DISK[0] = 5;
                 DISK[{last}] * 10 + DISK[0]
             }}
         }}",
        last = WORDS - 1
    )
}

#[test]
fn a_disk_of_243_blocks_reads_back_at_both_ends() {
    let src = disk(&format!("[0; {WORDS}]"));
    assert_eq!(within(120, move || exit(&src)), Ok(75));
}

#[test]
fn a_zero_static_is_not_stored() {
    let src = disk(&format!("[0; {WORDS}]"));
    let image = within(120, move || image(&src)).expect("built in time");
    let at = image.symbols["DISK"] as i64;
    // Nothing of the image lies where the disk is: its words are RAM the
    // loader leaves zero.
    let span = at - 1..=at + 3 * WORDS - 2;
    assert_eq!(image.trytes.range(span).count(), 0);
    let bytes = image.to_bytes();
    assert!(bytes.len() < 100_000, "the image is {} bytes", bytes.len());
}

/// Zeros spelt every way the checker accepts are still zeros: nested
/// repeats, a struct of them, an enum's first variant, `Trit::Zero` and
/// 0.0. `false` is -1 (abi.md 1.1), so a static holding one is stored.
#[test]
fn zero_statics_of_every_shape_are_reserved() {
    let src = "
        struct Block { words: [Word; 6561], sign: Trit, t: Tryte }
        #[derive(Copy, Clone)]
        enum Slot { Free, Held(Word) }
        static mut BLOCKS: [[Word; 6561]; 3] = [[0; 6561]; 3];
        static mut META: Block = Block { words: [0; 6561], sign: Trit::Zero, t: 0 };
        static mut FLAGS: [bool; 3] = [false; 3];
        static mut SLOTS: [Slot; 9] = [Slot::Free; 9];
        static mut F: Float = 0.0;
        static mut ONE: Word = 1;
        fn main() -> Word {
            unsafe {
                BLOCKS[2][6560] = 4;
                META.words[6560] = 3;
                META.t = 2;
                SLOTS[8] = Slot::Held(1);
                let held = match SLOTS[8] { Slot::Held(w) => w, Slot::Free => 9 };
                let free = match SLOTS[0] { Slot::Held(_) => 9, Slot::Free => 0 };
                BLOCKS[2][6560] * 10000 + META.words[6560] * 1000 + META.t as Word * 100
                    + (held + free) * 10 + ONE + (F as Word) + META.sign as Word
                    + if FLAGS[2] { 100000 } else { 0 }
            }
        }";
    assert_eq!(exit(src), 43211);
    let image = image(src);
    for name in ["BLOCKS", "META", "SLOTS", "F"] {
        assert!(image.symbols.contains_key(name), "{name} is not reserved");
        assert!(!image.labels.contains_key(name), "{name} is stored");
    }
    // A static with something in it is stored as before.
    for name in ["ONE", "FLAGS"] {
        assert!(image.labels.contains_key(name), "{name} is not stored");
    }
}

/// The largest immediate of a load, a store or `addi` (isa.md 6: 16
/// trits).
const IMM_MAX: i64 = (43_046_721 - 1) / 2;

/// A constant index whose offset is past the immediate's range is built
/// in a register, as a runtime index is, and so is a field past a big
/// array (#213).
#[test]
fn a_constant_offset_past_the_immediate_is_built_in_a_register() {
    const { assert!(7_200_000 * 3 > IMM_MAX && 8_000_000 * 3 > IMM_MAX) };
    let src = "static mut A: [Word; 8000000] = [0; 8000000];
        fn main() -> Word { unsafe { A[7200000] = 1; A[7200000] } }";
    assert_eq!(within(120, move || exit(src)), Ok(1));
    let src = "struct B { a: [Word; 8000000], b: Word }
        static mut S: B = B { a: [0; 8000000], b: 0 };
        fn main() -> Word { unsafe { S.a[7999999] = 2; S.b = 3; S.b * 10 + S.a[7999999] } }";
    assert_eq!(within(120, move || exit(src)), Ok(32));
}
