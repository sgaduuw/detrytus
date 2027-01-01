//! Sizes at the limits: a type's, all the zero statics' together and a
//! frame's.

mod common;

use common::*;

#[test]
fn a_frame_larger_than_the_ram_is_refused_at_its_function() {
    // Each page of a frame costs three lines of probes, so this once ran
    // for minutes.
    let src = "
        fn fine() -> Word { 1 }
        fn big() -> Word { let a: [Word; 2000000000000 / 2] = [0; 1000000000000]; a[1] }
        fn main() -> Word { fine() + big() }";
    let got = within(20, || refused_at(src)).expect("in time");
    assert_eq!(got.0, 3, "{got:?}");
    assert!(
        got.1.starts_with("the function's locals need 3000000000006 trytes of stack"),
        "{got:?}"
    );
}

#[test]
fn an_instance_with_a_frame_larger_than_the_ram_is_refused() {
    let src = "
        fn wide[T: Copy](x: T) -> Word { let a = [x; 1000000]; 0 }
        fn main() -> Word { let b = [1; 1000]; wide(b) }";
    let got = within(20, || refused_at(src)).expect("in time");
    assert_eq!(got.0, 2, "{got:?}");
    assert!(got.1.contains("of stack, more than 1162261467, 59049 pages"), "{got:?}");
}

#[test]
fn zero_statics_past_a_word_together_are_refused_at_the_one_too_many() {
    let src = "
        static A: [Word; 1000000000000] = [0; 1000000000000];
        static B: [Word; 1000000000000] = [0; 1000000000000];
        fn main() -> Word { A[1] + B[1] }";
    let (line, message) = refused_at(src);
    assert_eq!(line, 3, "{message}");
    assert_eq!(
        message,
        "the statics of zeros come to more than a word can count, 3812798742493 trytes, with `B`"
    );
    // One of them has an address, if more than any RAM holds.
    compiled("static A: [Word; 1000000000000] = [0; 1000000000000];\nfn main() -> Word { A[1] }");
}
