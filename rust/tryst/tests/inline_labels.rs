//! A function inlined into a caller that is itself inlined keeps its
//! labels its own: the back end renames the labels of every copy, so a
//! chain of three levels links (docs/tryst.md section 13's example).

mod common;
use common::*;

#[test]
fn a_chain_of_inlined_calls_links() {
    let src = "
        fn mx(a: Word, b: Word) -> Word { if a < b { b } else { a } }
        fn big(a: Word, b: Word, c: Word) -> Word { mx(mx(a, b), c) }
        fn main() -> Word { big(1, 5, 2) }";
    assert_eq!(exit(src), 5);
}

#[test]
fn section_13_s_example_runs() {
    let src = "
        fn max[T: Ord + Copy](a: T, b: T) -> T { if a < b { b } else { a } }
        struct Pair[A, B] { first: A, second: B }
        fn biggest[T](a: T, b: T, c: T) -> T where T: Ord + Copy { max(max(a, b), c) }
        fn main() -> Word {
            let p = Pair { first: 3, second: 9 };
            let a = max(p.first, p.second);
            let b = max[Tryte](1, 2) as Word;
            let n: Option[Word] = Option[Word]::None;
            a + b + biggest(1, 5, 2)
        }";
    assert_eq!(exit(src), 9 + 2 + 5);
}
