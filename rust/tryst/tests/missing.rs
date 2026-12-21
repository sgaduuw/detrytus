//! What Tryst does not have yet is refused by name (docs/tryst.md
//! section 12), in one form, "WHAT is not supported yet (WHEN)", where
//! WHEN is the stage that brings it or what the design waits on. A
//! program's own item of the same name is its own, as a prelude name is.

mod common;
use common::*;

const STAGE_3: &str = "is not supported yet (stage 3)";

fn says(src: &str, want: &str) {
    let got = refused(src);
    assert!(got.contains(want), "{src}\nwant: {want}\ngot:  {got}");
}

#[test]
fn drop_and_send_in_a_bound_or_an_impl() {
    let cases = [
        ("struct S { x: Word } impl Drop for S { fn drop(inout self) {} } fn main() {}", "Drop"),
        ("fn f[T: Drop](x: T) {} fn main() {}", "Drop"),
        ("fn f[T](x: T) where T: Send {} fn main() {}", "Send"),
        ("struct S { x: Word } unsafe impl Send for S {} fn main() {}", "Send"),
    ];
    for (src, name) in cases {
        says(src, &format!("`{name}` {STAGE_3}"));
    }
}

#[test]
fn the_heap_s_types() {
    let cases = [
        ("fn main() { let v: Vec[Word] = Vec::new(); }", "Vec"),
        ("fn main() -> Word { let b = Box::new(1); 0 }", "Box"),
        ("fn f(s: String) {} fn main() {}", "String"),
    ];
    for (src, name) in cases {
        says(src, &format!("`{name}`, which needs the heap, {STAGE_3}"));
    }
}

#[test]
fn operator_traits() {
    for name in ["Add", "Neg", "Index", "AddAssign", "Not"] {
        let src = format!("struct P {{ x: Word }} impl {name} for P {{}} fn main() {{}}");
        says(&src, &format!("the operator trait `{name}` {STAGE_3}"));
    }
}

#[test]
fn closures_and_match_guards() {
    // Parsed (section 24), not checked yet.
    says("fn main() { let f = fn(x: Word) x; }", &format!("a closure {STAGE_3}"));
    says("fn main() { let f = fn() { 1 }; }", &format!("a closure {STAGE_3}"));
    says("fn f[F: Fn(Word) -> bool](g: F) {} fn main() {}", &format!("an `Fn` bound {STAGE_3}"));
    says(
        "fn f[F](g: F) where F: FnMut(inout Word) {} fn main() {}",
        &format!("an `FnMut` bound {STAGE_3}"),
    );
    says(
        "struct S { x: Word } impl S { fn m[F: FnOnce()](self, f: F) {} } fn main() {}",
        &format!("an `FnOnce` bound {STAGE_3}"),
    );
    says(
        "fn main() { let mut v = [1, 2]; for inout d in v { d = 0; } }",
        &format!("`for inout` {STAGE_3}"),
    );
    says(
        "fn main() -> Word { match 3 { x if x > 1 => 1, _ => 0 } }",
        &format!("a match guard {STAGE_3}"),
    );
}

#[test]
fn a_sync_bound() {
    says("fn f[T: Sync](x: T) {} fn main() {}", &format!("a `Sync` bound {STAGE_3}"));
}

#[test]
fn macros_wait_on_a_decision() {
    let later = "is not supported yet (whether macros come at all is a later decision)";
    says("fn main() { let x = foo!(1); }", &format!("the macro `foo!` {later}"));
    says("fn main() { println!(\"x\"); }", &format!("the macro `println!` {later}"));
    says("fn main() { let v = vec![1]; }", &format!("the macro `vec!` {later}"));
    says("macro_rules! m { () => {} } fn main() {}", &format!("the macro `macro_rules!` {later}"));
}

/// A crate is named on the command line (section 27); one that is not
/// is a plain error that says so.
#[test]
fn a_crate_that_is_not_named() {
    let named = "a crate is named with `--crate NAME=PATH`";
    says(
        "use std::mem; fn main() {}",
        &format!("`std`: there is no `std` in the root module, and no crate named `std`; {named}"),
    );
    says(
        "fn main() -> Word { core::cmp::max(1, 2) }",
        &format!("`core`: there is no `core` in scope, and no crate named `core`; {named}"),
    );
}

#[test]
fn a_type_alias() {
    says(
        "type Slot = Word; fn main() {}",
        "a type alias, `type Slot = ..`, is not supported yet (no stage planned)",
    );
    says(
        "pub type Res[T] = Result[T, Word]; fn main() {}",
        "a type alias, `type Res = ..`, is not supported yet (no stage planned)",
    );
}

#[test]
fn extern_crate() {
    says(
        "extern crate tryfs; fn main() {}",
        "`extern crate tryfs`: a crate is named with `--crate NAME=PATH`, not declared in the program",
    );
}

#[test]
fn a_function_pointer_type() {
    let want = "a function pointer is not supported yet (no stage planned)";
    says("fn f(g: fn(Word) -> Word) {} fn main() {}", want);
    says("struct S { g: fn() } fn main() {}", want);
}

#[test]
fn dyn_is_not_planned() {
    says("fn f(x: dyn Foo) {} fn main() {}", "`dyn` is not planned for Tryst");
}

#[test]
fn an_address_is_a_builtin() {
    says(
        "fn main() -> Word { let x = 3; let p = &x; 0 }",
        "`&x` is not Tryst: a parameter borrows its argument (section 7), \
         and `builtin::addr(x)` takes an address, in `unsafe`",
    );
    says(
        "fn main() -> Word { let mut x = 3; let p = &mut x; 0 }",
        "`&mut x` is not Tryst: an `inout` argument is written `inout x`, \
         and `builtin::addr_mut(x)` takes an address, in `unsafe`",
    );
}

/// The refusals are for names the program leaves unknown: its own
/// `Vec`, `Drop`, `Add` or module `std` is its own.
#[test]
fn a_program_s_own_items_of_those_names_are_its_own() {
    let src = "struct Vec { n: Word }
        enum Box { Empty, Full(Word) }
        trait Drop { fn gone(self) -> Word; }
        trait Add { fn add(self, o: Word) -> Word; }
        impl Drop for Vec { fn gone(self) -> Word { self.n } }
        impl Add for Vec { fn add(self, o: Word) -> Word { self.n + o } }
        fn main() -> Word {
            let v = Vec { n: 2 };
            let b = match Box::Full(30) { Box::Full(w) => w, Box::Empty => 0 };
            v.gone() + v.add(5) + b
        }";
    assert_eq!(exit(src), 2 + 7 + 30);
    let root = "mod std; use std::two; fn main() -> Word { two() + std::two() }";
    let std = "pub fn two() -> Word { 2 }";
    let out = with_files(&[("main.tst", root), ("std.tst", std)], |p| detrytus_tryst::compile(p));
    assert!(out.is_ok(), "{:?}", out.err().map(|e| e.error.message));
}
