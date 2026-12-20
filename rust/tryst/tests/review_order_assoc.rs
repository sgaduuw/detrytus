//! An `Order` parameter behind an associated type (Task 10 review,
//! ruling AJ). Ruling E makes an `Order` parameter a constant at each
//! instance, and a call knows that only from the signature it sees: the
//! trait's, for a trait method. So an impl method parameter that is an
//! `Order` is refused unless the trait writes it as `Order` itself; the
//! trait writing `Order` and the impl `Self::O` is fine. Neither ever
//! panics the compiler.

mod common;

use common::*;

const CELL: &str = "
cell:   la    a0, the_cell
        ret
the_cell:
        .words 1
        .word 0
";

const TRAIT: &str = "extern fn cell() -> *mut Word;
trait Get {
    type O;
    fn get(self, p: *mut Word, o: Self::O) -> Word;
}
struct S { x: Word }
impl Get for S {
    type O = Order;
    fn get(self, p: *mut Word, o: Order) -> Word { unsafe { builtin::amoadd(p, 1, o) } }
}
";

/// The refusal ruling AJ makes, where the impl is.
const REFUSAL: &str = "the impl of `Get` for `S` changes the signature of `get`: `o` is a constant `Order` parameter (section 22), and the trait writes its `o` as `Self::O`: write `Order` there";

#[test]
fn an_order_parameter_behind_an_associated_type_is_refused() {
    let src = format!(
        "{TRAIT}fn main() -> Word {{
    let s = S {{ x: 0 }};
    let p = unsafe {{ cell() }};
    s.get(p, Order::Acquire);
    s.get(p, Order::Acquire) * 10 + unsafe {{ *p }}
}}"
    );
    let msg = refused(&src);
    assert!(msg.contains(REFUSAL), "{msg}");
}

#[test]
fn a_non_constant_order_behind_an_associated_type_is_refused() {
    let src = format!(
        "{TRAIT}fn main() -> Word {{
    let s = S {{ x: 0 }};
    let o = Order::Release;
    s.get(unsafe {{ cell() }}, o)
}}"
    );
    let msg = refused(&src);
    assert!(msg.contains("constant `Order`"), "{msg}");
}

/// The generic route: `X::O` is the impl's `Order`, and a `let` of one
/// must never reach `amoadd` as though it were a constant.
#[test]
fn a_non_constant_order_through_a_generic_is_refused() {
    let src = format!(
        "{TRAIT}fn g[X: Get](x: X, p: *mut Word, o: X::O) -> Word {{ x.get(p, o) }}
fn main() -> Word {{
    let o = Order::Release;
    g(S {{ x: 0 }}, unsafe {{ cell() }}, o)
}}"
    );
    let msg = refused(&src);
    assert!(msg.contains("constant `Order`"), "{msg}");
    assert!(msg.contains(REFUSAL), "{msg}");
}

/// The trait writes `Order` and the impl `Self::O`, which is `Order`:
/// the signatures are the same (ruling K), and each value makes its own
/// instance.
#[test]
fn the_impl_may_write_an_order_as_its_associated_type() {
    let src = "extern fn cell() -> *mut Word;
trait Get {
    type O;
    fn get(self, p: *mut Word, o: Order) -> Word;
}
struct S { x: Word }
impl Get for S {
    type O = Order;
    fn get(self, p: *mut Word, o: Self::O) -> Word { unsafe { builtin::amoadd(p, 1, o) } }
}
fn main() -> Word {
    let s = S { x: 0 };
    let p = unsafe { cell() };
    s.get(p, Order::Acquire);
    s.get(p, Order::Release) * 10 + unsafe { *p }
}";
    let asm = compiled(src).assembly;
    assert!(asm.contains("amoadd.aq "), "the Acquire instance:\n{asm}");
    assert!(asm.contains("amoadd.rl "), "the Release instance:\n{asm}");
    assert_eq!(run_with(src, CELL).0, 12);
}
