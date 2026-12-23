//! `builtin::bsum` (docs/tryst.md section 9): the Internet checksum of a
//! slice of octets, one `bsum` (isa.md 7.14).

mod common;

use common::*;

/// The exit status of a `main` that gives `value` after `body`.
fn sum(body: &str, value: &str) -> i64 {
    exit(&format!("fn main() -> Word {{ {body} {value} }}"))
}

/// RFC 1071 section 3's octets: they sum to 2ddf0, folded to ddf2.
const RFC: &str = "let a: [Tryte; 8] = [0, 1, 242, 3, 244, 245, 246, 247];";

#[test]
fn it_is_the_internet_checksums_sum() {
    assert_eq!(sum(RFC, "builtin::bsum(0, a[..])"), 0xddf2);
    // A last odd octet is the high one of its pair.
    assert_eq!(sum(RFC, "builtin::bsum(0, a[..3])"), 1 + 0xf200);
    // It goes on from the sum it is given, folding that too.
    assert_eq!(sum(RFC, "builtin::bsum(65535, a[..2])"), 1);
    assert_eq!(sum(RFC, "builtin::bsum(65536 * 5 + 7, a[..2])"), 13);
}

#[test]
fn a_tryte_counts_modulo_256() {
    let a = "let a: [Tryte; 4] = [-1, 256, 9841, -9841];";
    let pairs = 0xff00 + ((9841 % 256) << 8) + (-9841i64).rem_euclid(256);
    assert_eq!(sum(a, "builtin::bsum(0, a[..])"), (pairs & 0xffff) + (pairs >> 16));
}

#[test]
fn an_empty_slice_leaves_the_sum_as_it_was() {
    for s in [0, 7, 65_535, 1_000_000, -5] {
        let is = format!("if builtin::bsum({s}, a[3..3]) == {s} {{ 1 }} else {{ 0 }}");
        assert_eq!(sum(RFC, &is), 1, "{s}");
    }
}

/// Against the sum worked out a pair at a time, at every length of a
/// buffer and in two pieces, the first of an even length.
#[test]
fn it_agrees_with_a_loop_whole_and_in_pieces() {
    let src = "
        fn slow(octets: [Tryte]) -> Word {
            let mut s = 0;
            for i in 0..octets.len() {
                let o = octets[i] as Word;
                s += if i % 2 == 0 { o * 256 } else { o };
                if s > 65535 { s -= 65535; }
            }
            s
        }
        fn main() -> Word {
            let mut a: [Tryte; 41] = [0; 41];
            for i in 0..41 { a[i] = ((i * 89 + 170) % 256) as Tryte; }
            for n in 1..42 {
                let whole = builtin::bsum(0, a[..n]);
                assert_eq(whole, slow(a[..n]));
                for half in 0..n / 2 + 1 {
                    let first = builtin::bsum(0, a[..half * 2]);
                    assert_eq(builtin::bsum(first, a[half * 2..n]), whole);
                }
            }
            1
        }";
    assert_eq!(exit(src), 1);
}

/// The instruction moves its registers on; the sum, the slice and its
/// length are still what they were, for a parameter as for a local.
#[test]
fn its_operands_are_not_changed() {
    let src = "
        fn f(s: Word, octets: [Tryte]) -> Word {
            let a = builtin::bsum(s, octets);
            let b = builtin::bsum(s, octets);
            assert_eq(a, b);
            assert_eq(octets[0] as Word, 1);
            assert_eq(octets.len(), 3);
            assert_eq(s, 3);
            // The sum is the length too: three registers all the same.
            assert_eq(builtin::bsum(octets.len(), octets), a);
            a
        }
        fn main() -> Word { let a: [Tryte; 3] = [1, 2, 3]; f(3, a[..]) }";
    assert_eq!(exit(src), 0x0102 + 0x0300 + 3);
}

/// A store before it is seen, and it is one instruction.
#[test]
fn it_is_one_instruction() {
    let src = "
        fn main() -> Word {
            let mut a: [Tryte; 2] = [1, 2];
            let x = builtin::bsum(0, a[..]);
            a[1] = 4;
            builtin::bsum(0, a[..]) - x
        }";
    assert_eq!(exit(src), 2);
    let asm = compiled("fn main() -> Word { let a: [Tryte; 2] = [1, 2]; builtin::bsum(0, a[..]) }")
        .assembly;
    let ops = asm.lines().filter(|l| l.split_whitespace().next() == Some("bsum")).count();
    assert_eq!(ops, 1, "{asm}");
}

#[test]
fn what_it_refuses() {
    let main = |x: &str| format!("fn main() -> Word {{ {RFC} let w = [1, 2]; {x} }}");
    says(&main("builtin::bsum(a[..])"), "`builtin::bsum` takes 2 arguments, but 1 are given");
    says(&main("builtin::bsum(0, w[..])"), "[Tryte]");
    says(&main("builtin::bsum(1.0, a[..])"), "Word");
    says(&main("builtin::bsum(0, 5)"), "[Tryte]");
}
