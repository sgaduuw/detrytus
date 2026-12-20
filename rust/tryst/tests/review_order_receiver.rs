//! An `Order` that is a method's receiver (Task 10 re-review, fix round
//! 1). The checker takes `self` of type `Order` as a constant `Order`
//! parameter, but an instance keys only its non-receiver parameters, so
//! the program the checker accepts is then lost to an internal error.
//! A non-constant `Order` reaching `amoadd` this way must be refused as
//! the user's error, naming a constant `Order`, never as the compiler's.

mod common;

use common::*;

const USE: &str = "extern fn cell() -> *mut Word;
trait Use { fn go(self, p: *mut Word) -> Word; }
impl Use for Order {
    fn go(self, p: *mut Word) -> Word { unsafe { builtin::amoadd(p, 1, self) } }
}
";

#[test]
fn a_non_constant_order_as_a_receiver_is_refused() {
    let src =
        format!("{USE}fn main() -> Word {{ let o = Order::Release; o.go(unsafe {{ cell() }}) }}");
    let msg = refused(&src);
    assert!(!msg.contains("internal error"), "{msg}");
    assert!(msg.contains("constant `Order`"), "{msg}");
}

#[test]
fn a_non_constant_order_as_a_receiver_through_a_generic_is_refused() {
    let src = format!(
        "{USE}fn h[T: Use](t: T, p: *mut Word) -> Word {{ t.go(p) }}
fn main() -> Word {{ let o = Order::Release; h(o, unsafe {{ cell() }}) }}"
    );
    let msg = refused(&src);
    assert!(!msg.contains("internal error"), "{msg}");
    assert!(msg.contains("constant `Order`"), "{msg}");
}

/// A constant receiver: either the receiver is a constant `Order`
/// parameter, instanced per value, or the body's use of `self` is
/// refused. Never the compiler's internal error.
#[test]
fn a_constant_order_as_a_receiver_is_instanced_or_refused() {
    let src = format!("{USE}fn main() -> Word {{ Order::Acquire.go(unsafe {{ cell() }}) }}");
    let out = with_file(&src, |p| detrytus_tryst::compile(p));
    match out {
        Ok(o) => assert!(o.assembly.contains("amoadd.aq "), "{}", o.assembly),
        Err(e) => {
            assert!(!e.error.message.contains("internal error"), "{}", e.error.message);
            assert!(e.error.message.contains("constant `Order`"), "{}", e.error.message);
        }
    }
}
