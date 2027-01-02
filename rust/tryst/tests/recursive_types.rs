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

/// The whole message, and its line: the first after `HOLD` is 2.
fn says_at(line: usize, src: &str, want: &str) {
    let src = format!("{HOLD}{src}");
    let got = within(60, move || refused_at(&src)).expect("the compiler ends");
    assert_eq!(got, (line, want.to_string()));
}

const ITSELF: &str = "is defined by itself, so it is no type";

/// Used or not: the `impl` is what is wrong.
#[test]
fn an_associated_type_defined_by_itself_is_refused() {
    let one = |of: &str, more: &str| {
        format!(
            "struct S[T] {{ a: T }} struct P {{}} trait T {{ type A; type B; type C; }}
             impl{of} {{ type C = Word;\n{more} }} fn main() {{}}"
        )
    };
    for (of, more, name) in [
        (" T for P", "type A = Self::A; type B = Word;", "A"),
        (" T for P", "type A = Word; type B = S[(Word, *const Self::B)];", "B"),
        (" T for P", "type A = Self::B; type B = Self::A;", "A"),
        ("[U] T for S[U]", "type A = Word; type B = [Self::B; 2];", "B"),
    ] {
        says_at(4, &one(of, more), &format!("`{name}` {ITSELF}"));
    }
    // One that leads into a cycle is not in it.
    says_at(5, &one(" T for P", "type A = Self::B;\ntype B = Self::B;"), &format!("`B` {ITSELF}"));
}

/// Of a type that has every `impl`, each may lead to the next.
#[test]
fn impls_for_every_type_that_define_each_other_are_refused() {
    let traits = "trait One { type A; } trait Two { type A; } trait Three { type C; }";
    for (ring, line) in [
        ("impl[T: Two] One for T { type A = T::A; }\nimpl[T: One] Two for T { type A = T::A; }", 3),
        (
            "impl[T: Two] One for T { type A = *const S[T::A]; }
             impl[T: One] Two for T { type A = [T::A; 2]; }",
            3,
        ),
        (
            "impl[T: Two] One for T { type A = T::A; }
             impl[T: Three] Two for T { type A = T::C; }
             impl[T: One] Three for T { type C = T::A; }",
            3,
        ),
        // The first leads into the ring of the others.
        (
            "impl[T: Two] One for T { type A = T::A; }
             impl[T: Three] Two for T { type A = T::C; }
             impl[T: Two] Three for T { type C = T::A; }",
            4,
        ),
    ] {
        for user in ["fn k[T: One](x: *const T::A) {} fn main() {}", "fn main() {}"] {
            says_at(
                line,
                &format!("struct S[T] {{ a: T }} {traits}\n{ring}\n{user}"),
                &format!("`A` {ITSELF}"),
            );
        }
    }
}

/// One of the same name in another trait is another type.
#[test]
fn an_associated_type_named_as_the_one_it_is_compiles() {
    exits(
        "trait One { type A; } trait Two { type A; type B; }
         impl One for Word { type A = Tryte; }
         impl[T: One] Two for T { type A = Self::B; type B = T::A; }
         struct Z[T: Two] { a: T::A }
         fn main() -> Word { let z: Z[Word] = Z { a: 5 }; z.a as Word }",
        5,
    );
}

#[test]
fn associated_types_that_name_others_compile() {
    exits(
        "trait T { type A; type B; type C; fn f() -> Self::A; }
         struct S[U] { a: U } struct P {}
         impl T for P { type A = (Self::B, Self::C); type B = Self::C; type C = Word;
             fn f() -> Self::A { (3, 4) } }
         impl[U: T] T for S[U] { type A = U::A; type B = S[U::A]; type C = Self::B;
             fn f() -> Self::A { U::f() } }
         fn g[X: T]() -> X::A { X::f() }
         fn main() -> Word { let (a, b) = g[S[S[P]]](); a + b }",
        7,
    );
}

const Z: &str = "trait One { type A; } struct P { a: Word } struct Z[T: One] { a: T::A }
    impl One for P { type A = Z[P]; }";

/// Only at the arguments that make it so, and where those are given.
#[test]
fn a_struct_that_contains_itself_through_an_associated_type_is_refused() {
    for user in [
        "fn k(z: Z[P]) {} fn main() {}",
        "fn k() -> Option[Z[P]] { None } fn main() {}",
        "fn k() { let x = Option[Z[P]]::None; } fn main() {}",
        "static X: Option[Z[P]] = Option::None; fn main() {}",
        "struct Y { z: Z[P] } fn main() {}",
        "struct Y[T: One] { z: Z[T] } fn k(y: Y[P]) {} fn main() {}",
        "fn main() { let x = Vec[Z[P]]::new(); }",
        "fn g[T: One]() { let x = Option[Z[T]]::None; } fn main() { g[P](); }",
        "fn g[T: One]() { let x = Vec[Z[T]]::new(); } fn main() { g[P](); }",
        "fn g(z: Vec[Z[P]]) { for x in z[..] {} } fn main() {}",
    ] {
        says_at(4, &format!("{Z}\n{user}"), "`Z[P]` contains itself, so it has no size");
    }
    // Named is the one that does, not what holds it.
    says(
        "trait One { type A; } struct P {} struct Q {} struct Z[T: One] { a: T::A }
         impl One for P { type A = Z[P]; } impl One for Q { type A = Z[P]; }
         fn k(z: Z[Q]) {} fn main() {}",
        "`Z[P]` contains itself",
    );
    says(
        "struct S[T] { a: T } struct N[T] { n: S[N[(T, T)]] } fn main() {}",
        "`N` contains itself",
    );
    // By way of another, and one that grows.
    says(
        "trait One { type A; } enum E { V(Word) } struct Z[T: One] { a: T::A }
         struct Y[T: One] { z: Option[Z[T]] }
         impl One for E { type A = Y[E]; } fn k(z: Y[E]) {} fn main() {}",
        "`Y[E]` contains itself",
    );
    says(
        "trait One { type A; } struct Z[T: One] { a: T::A }
         impl One for Word { type A = Z[(Word, Word)]; }
         impl[T] One for (T, T) { type A = Z[((T, T), (T, T))]; }
         fn k(z: Z[Word]) {} fn main() {}",
        "contains itself",
    );
}

/// Behind a pointer it has a size, and growing is not yet endless.
#[test]
fn a_struct_that_reaches_itself_through_an_associated_type_compiles() {
    exits(
        "trait One { type A; } struct P { a: Word } struct Q {}
         struct Z[T: One] { a: *const T::A, b: Vec[T::A], c: Word }
         impl One for P { type A = Z[P]; }
         struct Y[T: One] { a: T::A }
         impl One for Word { type A = Y[(Word, Word)]; }
         impl One for (Word, Word) { type A = Word; }
         fn main() -> Word {
             let z: Z[P] = Z { a: 0 as *const Z[P], b: Vec::new(), c: 3 };
             let y: Y[Word] = Y { a: Y { a: 4 } };
             z.c + y.a.a
         }",
        7,
    );
}

const BORROW: &str = "trait One { type A; } trait Two { type B; } struct P {}
    struct H { v: [Word] } struct Y[T: Two] { a: T::B }";

/// What an associated type is made of is known only with the others.
#[test]
fn an_associated_type_with_a_borrow_in_a_collection_is_refused() {
    for of in ["Vec[Y[P]]", "[Y[P]; 2]"] {
        let (a, b) =
            (format!("impl One for P {{ type A = {of}; }}"), "impl Two for P { type B = H; }");
        says(&format!("{BORROW} {a} {b} fn main() {{}}"), "holds a borrow");
        says(&format!("{BORROW} {b} {a} fn main() {{}}"), "holds a borrow");
    }
}

#[test]
fn an_associated_type_too_large_is_refused() {
    says(
        &format!(
            "{BORROW} impl Two for P {{ type B = [Word; 1000000000]; }}
             impl One for P {{ type A = [Y[P]; 1000000000]; }} fn main() {{}}"
        ),
        "is larger than a word can count",
    );
}

#[test]
fn an_inherent_impls_associated_type_is_checked() {
    says("struct P {} impl P { type A = [Word; 0 - 1]; } fn main() {}", "cannot be negative");
}

/// A field's array is asked for its size before associated types are known.
#[test]
fn a_field_array_of_a_type_without_size_is_refused() {
    says_at(
        4,
        &format!("{Z}\nstruct Y {{ z: [Z[P]; 1] }} fn main() {{}}"),
        "`Z[P]` contains itself, so it has no size",
    );
}

/// Its arguments double at each step, beside the part that comes back.
#[test]
fn a_struct_whose_arguments_double_beside_it_is_refused() {
    says(
        "trait One { type A; type C; } struct P {} struct S[T] { a: *const T }
         struct K[T] { a: Word } struct Z[T: One] { a: K[T::A], b: T::C }
         impl One for P { type A = Word; type C = Z[S[P]]; }
         impl[T: One] One for S[T] { type A = (T::A, T::A); type C = Z[S[S[T]]]; }
         fn k(x: Z[P]) {} fn main() {}",
        "contains itself",
    );
}
