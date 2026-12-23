//! A borrow-holding value (docs/tryst.md section 26) written into a
//! place its caller or maker owns, by code that cannot see the place's
//! own borrows: a generic body, where a type parameter holds no borrow
//! until it is instanced, and a closure's body, whose captures are its
//! maker's places. Each would leave the place viewing a binding that
//! ends first, or one written while it is viewed.

mod common;

use common::*;
use detrytus_tryst::compile;

const W: &str = "struct W { v: [Word] }
fn clobber() -> Word { let z = [40, 41, 42, 43]; z[0] + z[3] }
";

/// Refused, with an error that says each of `says`.
fn refused_saying(src: &str, says: &[&str]) {
    match with_file(src, |p| compile(p)) {
        Ok(_) => panic!("compiled, but should be refused:\n{src}"),
        Err(f) => {
            let m = &f.error.message;
            for s in says {
                assert!(m.contains(s), "error {m:?} does not say {s:?}\n{src}");
            }
        }
    }
}

#[test]
fn generic_code_does_not_write_a_held_borrow_into_an_inout_place() {
    let put = "fn put[T](inout h: T, sink x: T) { h = x; }\n";
    // Precondition: the generic function is sound at a type that holds
    // no borrow, and stays accepted.
    assert_eq!(
        exit(&format!("{put}fn main() -> Word {{ let mut n = 1; put(inout n, 5); n }}\n")),
        5
    );
    // `b` ends with the inner block, and `w` views it after.
    refused_saying(
        &format!(
            "{W}{put}fn main() -> Word {{
    let a = [1, 2];
    let mut w = W {{ v: a[..] }};
    {{
        let b = [7, 8];
        put(inout w, W {{ v: b[..] }});
    }}
    w.v[0]
}}
"
        ),
        &["borrow"],
    );
    // `b` is in `fill`'s frame; after the call `w` reads `clobber`'s.
    refused_saying(
        &format!(
            "{W}{put}fn fill(inout w: W) {{
    let b = [7, 8];
    put(inout w, W {{ v: b[..] }});
}}
fn main() -> Word {{
    let a = [1, 2];
    let mut w = W {{ v: a[..] }};
    fill(inout w);
    let k = clobber();
    w.v[0] + k - k
}}
"
        ),
        &["borrow"],
    );
}

#[test]
fn a_generic_method_does_not_write_a_held_borrow_into_its_receiver() {
    // An impl's type parameter, and a trait default body's `Self`.
    let holder = "struct Holder[T] { x: T }
impl[T] Holder[T] {
    fn set(inout self, sink x: T) { self.x = x; }
}
";
    refused_saying(
        &format!(
            "{W}{holder}fn fill(inout h: Holder[W]) {{
    let b = [7, 8];
    h.set(W {{ v: b[..] }});
}}
fn main() -> Word {{
    let a = [1, 2];
    let mut h = Holder {{ x: W {{ v: a[..] }} }};
    fill(inout h);
    let k = clobber();
    h.x.v[0] + k - k
}}
"
        ),
        &["borrow"],
    );
    let reset = "trait Reset {
    fn reset(inout self, sink o: Self) { self = o; }
}
impl Reset for W {}
";
    refused_saying(
        &format!(
            "{W}{reset}fn fill(inout w: W) {{
    let b = [7, 8];
    w.reset(W {{ v: b[..] }});
}}
fn main() -> Word {{
    let a = [1, 2];
    let mut w = W {{ v: a[..] }};
    fill(inout w);
    let k = clobber();
    w.v[0] + k - k
}}
"
        ),
        &["borrow"],
    );
}

#[test]
fn a_closure_does_not_write_a_held_borrow_into_its_capture() {
    // The closure changes `w`, its maker's: after the block `w` views
    // `b`, which has ended.
    refused_saying(
        &format!(
            "{W}fn main() -> Word {{
    let a = [1, 2];
    let mut w = W {{ v: a[..] }};
    {{
        let b = [7, 8];
        let mut f = fn(sink x: W) {{ w = x; }};
        f(W {{ v: b[..] }});
    }}
    w.v[0]
}}
"
        ),
        &["borrow"],
    );
    // And `b` is written while `w` views it.
    refused_saying(
        &format!(
            "{W}fn main() -> Word {{
    let a = [1, 2];
    let mut w = W {{ v: a[..] }};
    let mut b = [7, 8];
    {{
        let mut f = fn(sink x: W) {{ w = x; }};
        f(W {{ v: b[..] }});
    }}
    b[0] = 9;
    w.v[0]
}}
"
        ),
        &["borrow"],
    );
}

const PUT: &str = "fn put[T](inout h: T, sink x: T) { h = x; }\n";

#[test]
fn a_generic_write_whose_source_outlives_the_place_is_kept_and_runs() {
    // `b` lives as long as `w`: accepted, and `w` views `b` after.
    let src = format!(
        "{W}{PUT}fn main() -> Word {{
    let a = [1, 2];
    let b = [7, 8];
    let mut w = W {{ v: a[..] }};
    put(inout w, W {{ v: b[..] }});
    w.v[0]
}}
"
    );
    assert_eq!(exit(&src), 7);
    // And `w` holds `b` from the call on, so `b` is not written while
    // `w` is used.
    refused_saying(
        &format!(
            "{W}{PUT}fn main() -> Word {{
    let a = [1, 2];
    let mut b = [7, 8];
    let mut w = W {{ v: a[..] }};
    put(inout w, W {{ v: b[..] }});
    b[0] = 9;
    w.v[0]
}}
"
        ),
        &["cannot assign to `b[0]`", "`w`"],
    );
}

#[test]
fn a_value_called_through_an_fn_bound_does_not_write_a_held_borrow() {
    // `app` cannot tell what `g` is: here `put`, generic code that
    // stores `x` in `w`.
    refused_saying(
        &format!(
            "{W}{PUT}fn app[F: FnMut(inout W, sink W)](sink f: F, inout w: W, sink x: W) {{
    let mut g = f;
    g(inout w, x);
}}
fn fill(inout w: W) {{
    let b = [7, 8];
    app(put, inout w, W {{ v: b[..] }});
}}
fn main() -> Word {{
    let a = [1, 2];
    let mut w = W {{ v: a[..] }};
    fill(inout w);
    let k = clobber();
    w.v[0] + k - k
}}
"
        ),
        &["`x` holds a borrow", "`g` may store it in `w`"],
    );
}

#[test]
fn a_closure_of_code_that_is_not_generic_is_called_as_its_body_was_checked() {
    // Its body is checked at these types and stores nothing: `b` may end
    // before `w`.
    let src = format!(
        "{W}fn main() -> Word {{
    let a = [1, 2];
    let mut w = W {{ v: a[..] }};
    let mut n = 0;
    {{
        let b = [7, 8];
        let mut f = fn(inout h: W, sink x: W) {{ x.v[0] + h.v[0] }};
        n = f(inout w, W {{ v: b[..] }});
    }}
    n + w.v[1]
}}
"
    );
    assert_eq!(exit(&src), 10);
}

#[test]
fn a_generic_method_does_not_write_its_sink_receiver_into_an_inout_place() {
    refused_saying(
        &format!(
            "{W}trait Place {{
    fn place_in(sink self, inout h: Self) {{ h = self; }}
}}
impl Place for W {{}}
fn fill(inout w: W) {{
    let b = [7, 8];
    let n = W {{ v: b[..] }};
    n.place_in(inout w);
}}
fn main() -> Word {{
    let a = [1, 2];
    let mut w = W {{ v: a[..] }};
    fill(inout w);
    let k = clobber();
    w.v[0] + k - k
}}
"
        ),
        &["`n` holds a borrow of `b`", "`place_in` may store it in `w`"],
    );
}

/// A temporary passed `inout` outlives nothing: whatever the callee might
/// put in it ends with the call.
#[test]
fn a_temporary_inout_argument_is_not_a_place_a_sink_value_outlives() {
    let src = "fn fold[A, F: FnMut(sink A, Word) -> A](v: [Word], sink init: A, inout f: F) -> A {
    let mut acc = init;
    for x in v { acc = f(acc, x); }
    acc
}
fn main() -> Word {
    let a = [1, 2, 3];
    let ks = a[1..];
    let it = fold(a[..], a[..].copied(), fn(acc, x) { let y = ks[0] + x; acc });
    it.count()
}
";
    assert_eq!(exit(src), 3);
}

#[test]
fn a_captures_borrow_is_named_as_its_makers() {
    refused_saying(
        &format!(
            "{W}fn main() -> Word {{
    let a = [1, 2];
    let mut w = W {{ v: a[..] }};
    let w2 = W {{ v: a[..] }};
    let f = fn() {{ w = w2; }};
    f();
    w.v[0]
}}
"
        ),
        &["`w2` holds a borrow its maker gave it, so it cannot be assigned to a capture"],
    );
}
