//! Borrow-holding values (docs/tryst.md sections 7 and 26) that must not
//! outlive or alias what they borrow: a view of a block's own binding
//! given out by the block, a view of a `sink` parameter's own storage
//! returned, a value handed into an `inout` holder through a `sink`
//! parameter, and a view of a temporary bound by `let`.

mod common;

use common::*;
use detrytus_tryst::compile;

const WINDOW: &str = "struct Window { rows: [Word], at: Word }
impl Window {
    fn get(self) -> Word { self.rows[self.at] }
}
";

const ITER: &str = "struct Iter { s: [Word], i: Word }
impl Iter {
    fn next(inout self) -> Option[Word] {
        if self.i >= self.s.len() { return None; }
        self.i += 1;
        Some(self.s[self.i - 1])
    }
}
fn iter(v: [Word]) -> Iter from v { Iter { s: v, i: 0 } }
struct Holder { it: Iter, n: Word }
fn wrap(sink it: Iter) -> Holder { Holder { it: it, n: 1 } }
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
fn a_block_does_not_give_out_a_view_of_its_own_binding() {
    // The value is made in the inner block, and `a` ends with it.
    refused_saying(
        &format!(
            "{WINDOW}fn main() -> Word {{
    let w = {{ let a = [1, 2, 3]; Window {{ rows: a[..], at: 0 }} }};
    w.get()
}}
"
        ),
        &["a borrow of `a`"],
    );
    refused_saying(
        &format!(
            "{WINDOW}fn main() -> Word {{
    let b = [7, 7, 7];
    let mut w = Window {{ rows: b[..], at: 0 }};
    w = {{ let a = [1, 2, 3]; Window {{ rows: a[..], at: 0 }} }};
    w.get()
}}
"
        ),
        &["a borrow of `a`"],
    );
    // A block that views an outer binding may give its value out.
    let ok = format!(
        "{WINDOW}fn main() -> Word {{
    let b = [7, 8, 9];
    let w = {{ let i = 1; Window {{ rows: b[..], at: i }} }};
    w.get()
}}
"
    );
    assert_eq!(exit(&ok), 8);
}

#[test]
fn a_view_of_a_sink_parameter_is_not_returned() {
    // The parameter's value is the callee's (section 7); only the borrows
    // a borrow-holding `sink` value already holds pass through.
    refused_saying(
        &format!(
            "{WINDOW}fn view(sink x: [Word; 3]) -> Window {{ Window {{ rows: x[..], at: 1 }} }}
fn main() -> Word {{ view([10, 20, 30]).get() }}
"
        ),
        &["a borrow of `x`", "cannot be returned"],
    );
    refused_saying(
        &format!(
            "{WINDOW}struct Own {{ arr: [Word; 3] }}
impl Own {{ fn win(sink self) -> Window {{ Window {{ rows: self.arr[..], at: 1 }} }} }}
fn main() -> Word {{ Own {{ arr: [10, 20, 30] }}.win().get() }}
"
        ),
        &["a borrow of `self`", "cannot be returned"],
    );
    // The pass-through itself stays accepted.
    let ok = format!(
        "{ITER}fn main() -> Word {{
    let a = [1, 2, 3];
    let mut h = wrap(iter(a[1..]));
    h.it.next().unwrap() + h.n
}}
"
    );
    assert_eq!(exit(&ok), 3);
}

#[test]
fn a_sink_value_does_not_go_into_an_inout_holder() {
    // The caller's `h` would then hold `b`, unknown to the caller: `b` is
    // written while `h` still views it, or ends before `h` is used.
    let put = "fn put(inout h: Holder, sink it: Iter) { h.it = it; }\n";
    refused_saying(
        &format!(
            "{ITER}{put}fn main() -> Word {{
    let a = [1, 2, 3];
    let mut h = wrap(iter(a[..]));
    let mut b = [4, 5];
    put(inout h, iter(b[..]));
    b[0] = 9;
    h.it.next().unwrap()
}}
"
        ),
        &["borrow"],
    );
    refused_saying(
        &format!(
            "{ITER}{put}fn main() -> Word {{
    let a = [1, 2, 3];
    let mut h = wrap(iter(a[..]));
    {{
        let b = [4, 5];
        put(inout h, iter(b[..]));
    }}
    h.it.next().unwrap()
}}
"
        ),
        &["borrow"],
    );
}

#[test]
fn a_view_of_a_temporary_is_not_held() {
    // Section 7: bound by `let`, a view of a temporary would outlive it.
    refused_saying(
        &format!(
            "{WINDOW}fn make() -> [Word; 3] {{ [1, 2, 3] }}
fn main() -> Word {{
    let w = Window {{ rows: make()[..], at: 1 }};
    w.get()
}}
"
        ),
        &["would view a temporary"],
    );
    refused_saying(
        &format!(
            "{WINDOW}fn main() -> Word {{
    let w = Window {{ rows: [4, 5, 6][..], at: 1 }};
    w.get()
}}
"
        ),
        &["would view a temporary"],
    );
}
