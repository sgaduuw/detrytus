//! Types that reach themselves through a generic pointer, the shape of a
//! tree of boxes (docs/tryst.md section 3): `Tree` holds a `Hold[Tree]`,
//! which holds only a pointer. Every question the compiler asks of a type
//! by walking its parts must end on one, and a type whose parts grow at
//! each step is refused rather than walked for ever.

mod common;
use common::*;

const HOLD: &str = "struct Hold[T] { p: *mut T }\n";

/// A program's exit status, or a failure when compiling it does not end.
fn exits(src: &str, want: i64) {
    let src = format!("{HOLD}{src}");
    assert_eq!(within(60, move || exit(&src)), Ok(want));
}

fn says(src: &str, want: &str) {
    let src = format!("{HOLD}{src}");
    let got = within(60, move || refused(&src)).expect("the compiler ends");
    assert!(got.contains(want), "want: {want}\ngot:  {got}");
}

#[test]
fn a_struct_reaches_itself_through_a_generic_pointer() {
    exits(
        "struct Tree { v: Word, l: Hold[Tree] }
         fn main() -> Word {
             let mut leaf = Tree { v: 5, l: Hold { p: 0 as *mut Tree } };
             // SAFETY: `leaf` outlives `top`.
             let top = Tree { v: 2, l: Hold { p: unsafe { builtin::addr_mut(leaf) } } };
             top.v + unsafe { (*top.l.p).v }
         }",
        7,
    );
}

#[test]
fn an_enum_does() {
    exits(
        "enum List { End, Node(Word, Hold[List]) }
         fn main() -> Word {
             let l = List::Node(4, Hold { p: 0 as *mut List });
             match l { List::Node(n, _) => n, List::End => 0 }
         }",
        4,
    );
}

#[test]
fn two_types_reach_each_other() {
    exits(
        "struct A { n: Word, b: Hold[B] }
         struct B { n: Word, a: Hold[A] }
         fn main() -> Word {
             let a = A { n: 1, b: Hold { p: 0 as *mut B } };
             let b = B { n: 2, a: Hold { p: 0 as *mut A } };
             a.n + b.n
         }",
        3,
    );
}

/// The argument need not be behind a pointer, or used at all.
#[test]
fn a_type_that_names_itself_as_an_unused_argument() {
    exits(
        "struct Mark[T] { n: Word }
         struct S { m: Mark[S] }
         static M: S = S { m: Mark { n: 6 } };
         fn main() -> Word { let s = S { m: Mark { n: 3 } }; s.m.n + M.m.n }",
        9,
    );
}

/// A borrow is still found in a type that reaches itself, past the part
/// that does.
#[test]
fn a_borrow_beside_the_part_that_repeats_is_found() {
    says(
        "struct W { next: Hold[W], v: [Word] }
         fn leak(v: [Word]) -> W { W { next: Hold { p: 0 as *mut W }, v: v } }
         fn main() {}",
        "holds a borrow",
    );
}

#[test]
fn a_type_that_grows_at_each_step_is_refused() {
    let grows = "holds types that grow without end";
    let s = "struct S[T] { p: Hold[S[(T, T)]] }\n";
    says(
        &format!(
            "{s}fn main() -> Word {{
                 let s: S[Word] = S {{ p: Hold {{ p: 0 as *mut S[(Word, Word)] }} }}; 3
             }}"
        ),
        &format!("`S` {grows}"),
    );
    // By one part a step, and two ways at once: many types, each small.
    says("struct S[T] { p: Hold[S[Hold[T]]] } fn main() {}", &format!("`S` {grows}"));
    says(
        "struct K[T] { x: Word }
         struct S[T] { p: Hold[S[Hold[T]]], q: Hold[S[K[T]]] } fn main() {}",
        &format!("`S` {grows}"),
    );
}

/// Growth only an `impl` shows: known once the parameter is.
#[test]
fn a_type_that_grows_through_an_associated_type_is_refused() {
    says(
        "trait Next { type N; }
         impl Next for Word { type N = (Word, Word); }
         impl[A] Next for (A, A) { type N = ((A, A), (A, A)); }
         struct S[T: Next] { p: Hold[S[T::N]] }
         fn main() -> Word {
             let s: S[Word] = S { p: Hold { p: 0 as *mut S[(Word, Word)] } }; 3
         }",
        "holds types that grow without end",
    );
}

/// A raw pointer ends the walk, so nothing here is asked for.
#[test]
fn one_that_grows_behind_its_own_pointer_compiles() {
    exits(
        "struct S[T] { p: *mut S[(T, T)] }
         fn main() -> Word { let s: S[Word] = S { p: 0 as *mut S[(Word, Word)] }; 3 }",
        3,
    );
}

/// Deep nesting that ends is not growth.
#[test]
fn a_hundred_structs_in_each_other_compile() {
    let mut src = String::from("struct T0 { x: Word }\n");
    for i in 1..=100 {
        src.push_str(&format!("struct T{i} {{ x: Hold[T{}], y: Word }}\n", i - 1));
    }
    src.push_str("fn f(t: T100) -> Word { t.y }\nfn main() -> Word { 8 }");
    exits(&src, 8);
}

#[test]
fn a_struct_that_holds_itself_directly_is_refused() {
    says("struct P[T] { a: T } struct S { x: P[S] } fn main() {}", "`S` contains itself");
    says("struct S { x: S } fn main() {}", "`S` contains itself");
}
