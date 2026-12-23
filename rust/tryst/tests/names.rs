//! Names a program shares with the language or the prelude (docs/tryst.md
//! sections 2 and 17): a keyword where a name goes, and a program's own
//! item named as a prelude one, are each told apart in the error.

mod common;
use common::*;

fn says(src: &str, want: &str) {
    let got = refused(src);
    assert!(got.contains(want), "{src}\nwant: {want}\ngot:  {got}");
}

#[test]
fn a_keyword_cannot_name_a_parameter() {
    says(
        "fn f(from: Word) -> Word { from } fn main() {}",
        "expected a parameter name, found `from`: `from` is a keyword, so it cannot name anything",
    );
}

/// A program's own `Order` is not the prelude's, which the atomics take.
#[test]
fn a_program_s_own_order_is_told_from_the_prelude_s() {
    says(
        "enum Order { A } fn main() { let a = AtomicWord::new(0); a.load(Order::A); }",
        "expected the prelude's `Order`, found `Order`",
    );
}

/// A program's own `Sync` is an ordinary trait, so `unsafe impl` is not
/// for it.
#[test]
fn a_program_s_own_sync_is_not_the_prelude_s() {
    says(
        "trait Sync {} struct S { x: Word } unsafe impl Sync for S {} fn main() {}",
        "an `unsafe impl` is only for the prelude's `Sync`, and this `Sync` is the program's own trait",
    );
}

#[test]
fn the_prelude_is_named_without_a_path() {
    let want = "`prelude` is not a module a program names: the prelude's names are in scope without a `use` or a path (section 17)";
    says("use prelude::Option; fn main() {}", want);
    says("fn main() { let o: prelude::Option[Word] = None; }", want);
}
