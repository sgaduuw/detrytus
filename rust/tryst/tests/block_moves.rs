//! A block, a branch of an `if` and an arm of a `match` move their value
//! out, whatever uses it then: a capture so moved makes the closure
//! `FnOnce`, and no element is. With them, what a `?`, a function passed
//! as a value and a receiver do with a value.

mod common;

use common::*;

/// The ways to give `x` as a block's value.
fn as_values(x: &str) -> [String; 5] {
    [
        format!("{{ {x} }}"),
        format!("unsafe {{ {x} }}"),
        format!("if true {{ {x} }} else {{ n(9) }}"),
        format!("if let Some(y) = Some(1) {{ {x} }} else {{ n(9) }}"),
        format!("match 1 {{ 1 => {x}, _ => n(9) }}"),
    ]
}

/// The ways to use `x`, none of which takes it.
fn uses(x: &str) -> [String; 4] {
    [
        format!("id({x})"),
        format!("({x}).me()"),
        format!("({x}).id"),
        format!("match ({x}) {{ z => z.id }}"),
    ]
}

const ID: &str = "fn id(x: Noisy) -> Word { x.id }
impl Noisy { fn me(self) -> Word { self.id } }
";

#[test]
fn a_capture_a_blocks_value_moves_is_dropped_once() {
    for x in as_values("a") {
        for u in uses(&x) {
            assert_eq!(log_with(ID, &format!("let a = n(1); let f = fn() {u}; f();")), 1, "{u}");
            let twice = format!(
                "{NOISY}{ID}fn main() -> Word {{ let a = n(1); let f = fn() {u}; f(); f() }}"
            );
            assert!(refused(&twice).contains("used after"), "{u}");
        }
    }
}

#[test]
fn no_element_is_moved_by_a_blocks_value() {
    for of in ["a[1]", "[n(1), n(2)][0]", "v[0]", "*b", "p.0[1]"] {
        for x in as_values(of) {
            for u in uses(&x) {
                let src = format!(
                    "{NOISY}{ID}fn main() -> Word {{ let a = [n(3), n(4)]; let p = ([n(5), n(6)], 1);
let mut v: Vec[Noisy] = Vec::new(); v.push(n(1)); let b = Box::new(n(2)); {u} }}"
                );
                assert!(refused(&src).contains("cannot be moved out of"), "{u}");
            }
        }
    }
    // Used where they are, or copied, they may be.
    assert_eq!(log_with(ID, "let a = [n(3), n(4)]; id(a[1]);"), 34);
    assert_eq!(
        exit("fn main() -> Word { let a = [[1, 2], [3, 4]]; let k = ({ a[1] })[0]; k + a[1][1] }"),
        7
    );
}

/// An `Err` a `?` returns holds borrows as any returned value does.
#[test]
fn try_returns_no_borrow_of_a_local() {
    let pre = "struct W { rows: [Word] }
fn g(s: [Word]) -> Result[Word, W] from s { if s[0] == 0 { Ok(5) } else { Err(W { rows: s }) } }
fn main() -> Word { let v = [7, 8]; match f(v[..]) { Ok(k) => k, Err(w) => w.rows[1] } }
";
    for (from, made) in [(" from v", "[1, 2, 3]"), ("", "[1, 2, 3]")] {
        let e = refused(&format!(
            "{pre}fn f(v: [Word]) -> Result[Word, W]{from} {{ let a = {made}; let k = g(a[..])?; Ok(k) }}"
        ));
        assert!(e.contains("cannot be returned"), "{e}");
    }
    let of_v = "fn f(v: [Word]) -> Result[Word, W] from v { let k = g(v)?; Ok(k) }";
    assert_eq!(exit(&format!("{pre}{of_v}")), 8);
    // An `Ok` that holds one stays in the function.
    let ok = "struct W { rows: [Word] }
fn g(s: [Word]) -> Result[W, Word] from s { Ok(W { rows: s }) }
fn f() -> Result[Word, Word] { let a = [1, 2, 3]; let w = g(a[..])?; Ok(w.rows[2]) }
fn main() -> Word { match f() { Ok(k) => k, Err(e) => e } }";
    assert_eq!(exit(ok), 3);
}

/// A function's `let` parameter takes a `Copy` value where a bound says
/// `sink`, and the call copies it, as for a closure.
#[test]
fn a_let_function_called_through_a_sink_bound_gets_the_value_passed() {
    let src = "fn g(a: [Word; 2], k: Word) -> Word { a[0] * 10 + a[1] + k }
        fn ch(inout a: [Word; 2]) -> Word { a = [9, 9]; 0 }
        fn ap[F: Fn(sink [Word; 2], Word) -> Word](f: F) -> Word { let mut a = [1, 2]; f(a, ch(inout a)) }
        fn main() -> Word { ap(g) }";
    assert_eq!(exit(src), 12);
}

#[test]
fn a_let_function_called_through_a_sink_bound_does_not_read_a_freed_element() {
    let src = "fn g(a: [Word; 2], k: Word) -> Word { a[0] * 10 + a[1] + k }
        fn mk(k: Word) -> Vec[[Word; 2]] { let mut v: Vec[[Word; 2]] = Vec::new(); v.push([k, k]); v }
        fn ch(inout v: Vec[[Word; 2]]) -> Word { v = Vec::new(); let q = mk(8); 0 }
        fn ap[F: Fn(sink [Word; 2], Word) -> Word](f: F) -> Word { let mut v = mk(1); f(v[0], ch(inout v)) }
        fn main() -> Word { ap(g) }";
    assert_eq!(exit(src), 11);
}

#[test]
fn an_inout_self_method_on_a_scalar_local_compiles() {
    let src = "trait Bump { fn bump(inout self); }
        impl Bump for Word { fn bump(inout self) { self += 1; } }
        fn main() -> Word { let mut k = 4; k.bump(); k }";
    assert_eq!(exit(src), 5);
}

const HELD: &str = "struct W { rows: [Word], at: Word }
fn ofw(s: [Word]) -> W from s { W { rows: s, at: 0 } }
fn see(s: [Word]) -> Word { let mut t = 0; for x in s { t = t * 10 + x; } t }
";

/// A slice held in a field is a view: as a block's value it moves nothing,
/// in a closure or out of one.
#[test]
fn a_blocks_value_of_a_held_slice_does_not_move_its_holder() {
    let src = "fn main() -> Word { let a = [1, 2]; let w = ofw(a[..]); see({ w.rows }) + see({ w.rows }) }";
    assert_eq!(exit(&format!("{HELD}{src}")), 24);
}

#[test]
fn a_closure_that_gives_a_held_slice_as_a_blocks_value_is_called_twice() {
    let src = "fn main() -> Word { let a = [1, 2]; let w = ofw(a[..]);
        let f = fn(k: Word) see(if k == 1 { w.rows } else { w.rows[1..] }); f(1) + f(2) }";
    assert_eq!(exit(&format!("{HELD}{src}")), 14);
}

#[test]
fn a_closure_in_a_method_gives_a_slice_of_self_as_a_blocks_value() {
    let src = "impl W { fn go(self) -> Word { Some(1).map(fn(k) see(match k { 1 => self.rows, _ => self.rows[1..] })).unwrap_or(0) } }
        fn main() -> Word { let a = [1, 2]; ofw(a[..]).go() }";
    assert_eq!(exit(&format!("{HELD}{src}")), 12);
}

#[test]
fn a_holder_is_used_after_a_closure_gives_its_slice_as_a_blocks_value() {
    let src = "fn main() -> Word { let a = [1, 2]; let w = ofw(a[..]); let f = fn() see({ w.rows }); f() + w.at }";
    assert_eq!(exit(&format!("{HELD}{src}")), 12);
}
