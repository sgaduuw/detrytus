//! A type written with arguments against its bounds (docs/tryst.md section
//! 13): wherever a type may be written, for every kind of bound.

mod common;

use common::{exit, refused_at};

/// `S[P]` is not `One`.
const Z: &str = "trait One { type A; fn f() -> Word { 7 } } struct S[T] { x: T } \
    struct P { x: Word } impl One for P { type A = Word; } \
    struct Z[T: One] { a: T::A, b: T } enum E[T: One] { V(T::A), W(T), N }";

fn refused(user: &str, message: &str) {
    let (line, e) = refused_at(&format!("{Z}\n{user}\nfn main() {{}}"));
    assert!(
        line == 2 && e.contains(message),
        "line {line}: {e:?} does not say {message:?}\n{user}"
    );
}

#[test]
fn an_argument_that_lacks_a_bound_is_refused_wherever_a_type_is_written() {
    for user in [
        "fn k(sink x: @) {}",
        "fn k(x: *const @) {}",
        "fn k(x: [@]) {}",
        "fn k() -> @ { loop {} }",
        "fn k(x: Option[@]) {}",
        "fn k(x: (Word, @)) {}",
        "fn k() { let x: [@; 2]; }",
        "fn k() { let x = Vec[@]::new(); }",
        "fn k(x: *mut Word) { let y = x as *mut @; }",
        "fn k() { let f = fn(x: @) 1; }",
        "fn k[F: Fn(@) -> Word](f: F) {}",
        "fn k[T](x: T) where @: Copy {}",
        "struct H { z: @ }",
        "struct H { z: *const @ }",
        "enum H { A(Word), B(@) }",
        "enum H { A { z: @ } }",
        "static G: Option[@] = Option::None;",
        "extern fn k(x: *const @);",
        "impl @ {}",
        "impl One for @ { type A = Word; }",
        "impl One for S[Word] { type A = @; }",
        "impl S[Word] { fn k(self, x: @) {} }",
        "trait Tr { fn k(self, x: @); }",
    ] {
        for ty in ["Z", "E"] {
            let user = user.replace('@', &format!("{ty}[S[P]]"));
            refused(&user, &format!("`{ty}` needs `S[P]` to be `One`, and it is not"));
        }
    }
}

/// A parameter has the traits it is bounded by, where it is bounded.
#[test]
fn a_parameter_without_the_bound_is_refused() {
    for user in [
        "fn k[T](x: Z[T]) {}",
        "struct H[T] { z: Z[T] }",
        "impl[T] Z[T] {}",
        "impl[T] Drop for Z[T] { fn drop(inout self) {} }",
        "impl[T] S[T] { fn j(self) where T: One {} fn k(self, x: Z[T]) {} }",
        "impl[T] S[T] { fn j(self) where T: One {} fn k(self) where Z[T]: Copy {} }",
    ] {
        refused(user, "`Z` needs `T` to be `One`, and it is not: bound it `T: One`");
    }
    refused("trait Tr { fn k(x: Z[Self]); }", "`Z` needs `Self` to be `One`");
    refused(
        "fn k[T: One](x: Z[T::A]) {}",
        "`Z` needs `T::A` to be `One`, and it is not: bound it `T::A: One`",
    );
}

#[test]
fn every_kind_of_bound_is_checked() {
    refused(
        "struct Y[T] where T: One { a: T } fn k(x: Y[Word]) {}",
        "`Y` needs `Word` to be `One`",
    );
    refused(
        "struct Y[T: One] where T::A: One { a: T } fn k(x: Y[P]) {}",
        "`Y` needs `Word` to be `One`",
    );
    refused("struct Y[T: Copy] { a: T } fn k(x: Y[P]) {}", "`Y` needs `P` to be `Copy`");
    refused(
        "struct Y[F: Fn(Word) -> Word] { f: F } fn k(x: Y[Word]) {}",
        "`Y` needs `F` to be `Fn(Word) -> Word`, and `Word` is not a closure or a function",
    );
    refused(
        "struct Y[F: Fn(Word) -> Word] { f: F } fn k[F](x: Y[F]) {}",
        "`Y` needs `F` to be `Fn(Word) -> Word`, and `F` has no `Fn` bound",
    );
    // By an impl that has a bound of its own.
    refused(
        "impl[T: One] One for S[T] { type A = T::A; } fn k(x: Z[S[Word]]) {}",
        "`Z` needs `S[Word]` to be `One`, and `Word` is not `One`",
    );
}

/// What gives the trait may come later, or be a bound in scope.
#[test]
fn an_argument_that_has_the_bounds_compiles() {
    let src = "struct H { z: Z[S[P]], e: E[P] }
         struct G[T] where T: One { z: Z[T] }
         struct Y[F: Fn(Word) -> Word] { f: F }
         struct Z[T: One] { a: T::A, b: T }
         enum E[T: One] { V(T::A), W(T), N }
         trait Two { fn z(self, x: *const G[Self]) -> Word where Self: One { 1 } }
         impl[F: Fn(Word) -> Word] Y[F] { fn go(self) -> Word { (self.f)(1) } }
         fn call[F: Fn(Word) -> Word](y: Y[F]) -> Word { y.go() }
         impl[T] S[T] { fn k(self, x: Z[T]) -> Word where T: One { T::f() } }
         impl[T] S[T] { fn j(self) -> Word where T: One, Z[T]: Three { 3 } }
         trait Three {}
         impl[T: One] Three for Z[T] {}
         fn deep[T: One](x: Z[S[T]]) -> Word { 1 }
         impl[T: One] One for S[T] { type A = Z[T]; }
         impl One for P { type A = Word; }
         struct P { x: Word }
         struct S[T] { x: T }
         trait One { type A; fn f() -> Word { 7 } }
         fn main() -> Word {
             let p = S { x: P { x: 1 } };
             call(Y { f: fn(i) i + 1 }) + p.k(Z { a: 1, b: P { x: 2 } }) + p.j()
         }";
    assert_eq!(exit(src), 12);
}

/// The destructor of a type with bounds: for all of it, it asks what the
/// type does, and may use it.
#[test]
fn a_type_with_bounds_can_be_dropped() {
    let src = "static mut LOG: Word = 0;
         trait One { fn f() -> Word; } struct P {} impl One for P { fn f() -> Word { 7 } }
         struct Z[T: One + Ord, F: Fn(Word) -> Word] { a: Vec[T], f: F }
         impl[T: Ord + One, F: Fn(Word) -> Word] Drop for Z[T, F] {
             // SAFETY: one hart.
             fn drop(inout self) { unsafe { LOG += T::f() + (self.f)(1); } }
         }
         impl One for Word { fn f() -> Word { 20 } }
         fn main() -> Word {
             { let z = Z { a: Vec[Word]::new(), f: fn(i) i + 1 }; }
             // SAFETY: one hart.
             unsafe { LOG }
         }";
    assert_eq!(exit(src), 22);
    let want = "`Drop` is for every `O`, not only some: write `impl[T] Drop for O[T]`, with the bounds `O` is declared with";
    let decl = "struct O[T: One] { a: T }";
    for user in [
        "impl[T: One + Copy] Drop for O[T] { fn drop(inout self) {} }",
        "impl[T: One] Drop for O[T] where T::A: Copy { fn drop(inout self) {} }",
        "impl Drop for O[P] { fn drop(inout self) {} }",
    ] {
        refused(&format!("{decl} {user}"), want);
    }
    refused(
        "struct O[F] { f: F } impl[F: Fn()] Drop for O[F] { fn drop(inout self) {} }",
        "`Drop` is for every `O`, not only some: write `impl[F] Drop for O[F]`",
    );
}
