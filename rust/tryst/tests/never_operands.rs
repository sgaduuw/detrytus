//! An operator whose two operands both never finish (`!` on each side)
//! is accepted by the checker, as Rust accepts it; lowering must compile
//! it rather than panic, and the left operand, evaluated first, decides.

mod common;

use common::*;

#[test]
fn a_comparison_of_two_never_operands_compiles() {
    let src = "fn f() -> Word { if (return 7) == (return 8) { 1 } else { 2 } }
               fn main() -> Word { f() }";
    assert_eq!(exit(src), 7);
}

#[test]
fn arithmetic_on_two_never_operands_compiles() {
    let src = "fn f() -> Word { (return 7) + (return 8) }
               fn main() -> Word { f() }";
    assert_eq!(exit(src), 7);
}

#[test]
fn a_three_way_comparison_of_two_never_operands_compiles() {
    let src = "fn f() -> Trit { (return Trit::Pos) <=> (return Trit::Neg) }
               fn main() -> Word { f() as Word }";
    assert_eq!(exit(src), 1);
}

#[test]
fn two_never_operands_as_a_unit_arm_compile() {
    let src = "fn f(c: bool) -> Word { if c { (return 7) + (return 8) } else { } 9 }
               fn main() -> Word { f(true) * 10 + f(false) }";
    assert_eq!(exit(src), 79);
}

/// `assert_eq` takes a primitive type, which `!` is not, so lowering
/// never meets two such operands there: the checker refuses them.
#[test]
fn assert_eq_of_two_never_operands_is_refused() {
    let e = refused(
        "fn f() -> Word { assert_eq((return 7), (return 8)); 9 } fn main() -> Word { f() }",
    );
    assert!(e.contains("one primitive type, not `!`"), "{e}");
}
