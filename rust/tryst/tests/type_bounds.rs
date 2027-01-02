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

// --- what is in scope ---

const ONE: &str = "trait One { type A; fn f() -> Word { 7 } } struct P { x: Word } \
    impl One for P { type A = Word; } struct S[T] { x: T } struct Z[T: One] { b: T } ";

/// A bound on `drop` itself makes the `impl` one for only some instances.
#[test]
fn a_bound_on_the_drop_method_is_refused() {
    for body in [
        "T: One { T::f(); }",
        "T: One { let z: Option[T::A] = None; }",
        "T: Copy { let a = self.x; }",
    ] {
        let src = format!(
            "{ONE}\nimpl[T] Drop for S[T] {{ fn drop(inout self) where {body} }}\n\
             fn main() -> Word {{ let s = S {{ x: Vec[Word]::new() }}; 2 }}"
        );
        let (line, e) = refused_at(&src);
        assert!(line == 2 && e.contains("`Drop` is for every `S`, not only some"), "{line}: {e}");
    }
}

/// A `where` bound in scope on a type that is not a parameter counts.
#[test]
fn a_bound_in_scope_on_a_whole_type_holds_where_a_type_is_written() {
    let src = format!(
        "{ONE} impl[T: Copy] One for S[T] {{ type A = Word; }}
         struct O[T] where S[T]: One {{ a: T }}
         impl[T] O[T] where S[T]: One {{ fn g(self) -> Word {{ 5 }} }}
         impl[T] Drop for O[T] where S[T]: One {{ fn drop(inout self) {{}} }}
         fn main() -> Word {{ let o = O {{ a: 1 }}; o.g() }}"
    );
    assert_eq!(exit(&src), 5);
}

/// The type a trait's method promises can be written in the `impl`.
#[test]
fn an_impl_can_write_what_its_trait_method_bounds() {
    let src = format!(
        "{ONE} impl[A: One, B: One] One for (A, B) {{ type A = Word; }}
         trait It {{ type Item; fn zs(self, x: *const Z[Self::Item]) -> Word where Self::Item: One; }}
         impl[T] It for S[T] {{ type Item = (T, T);
             fn zs(self, x: *const Z[(T, T)]) -> Word where (T, T): One {{ 3 }} }}
         fn main() -> Word {{ let s = S {{ x: P {{ x: 1 }} }}; s.zs(0 as *const Z[(P, P)]) }}"
    );
    assert_eq!(exit(&src), 3);
}

/// An `impl` for every `T` gives a parameter the trait.
#[test]
fn an_impl_for_every_type_gives_a_parameter_the_bound() {
    let src = "trait One { fn f() -> Word { 7 } } impl[T] One for T {} struct Z[T: One] { b: T }
         struct H[T] { z: Z[T] }
         fn k[T](x: Z[T]) -> Word { 3 }
         fn main() -> Word { k(Z { b: 1 }) }";
    assert_eq!(exit(src), 3);
}

/// Nothing of an associated type is known when it is first written.
#[test]
fn a_deferred_projection_is_read_once_impls_are_known() {
    let src = format!(
        "{ONE} trait Two {{ type B; type C; }} struct Q {{}}
         impl Two for Q {{ type C = *const Z[Self::B]; type B = P; }}
         fn main() -> Word {{ 3 }}"
    );
    assert_eq!(exit(&src), 3);
}

#[test]
fn a_method_s_fn_bound_is_in_its_scope() {
    let src = format!(
        "{ONE} impl[T] S[T] {{ fn a(self) -> Word {{ 1 }}
             fn k[F: Fn(*const Z[T]) -> Word](self, f: F) -> Word where T: One {{ f(0 as *const Z[T]) }} }}
         fn main() -> Word {{ let s = S {{ x: P {{ x: 1 }} }}; s.k(fn(z) 4) }}"
    );
    assert_eq!(exit(&src), 4);
}

#[test]
fn a_trait_method_s_where_clause_is_in_its_scope() {
    let src = format!(
        "{ONE} trait Three {{}} impl[T: One] Three for Z[T] {{}}
         trait It {{ type Item; fn a(self) -> Word {{ 1 }}
             fn k(self) -> Word where Self: One, Z[Self]: Three {{ 4 }} }}
         impl It for P {{ type Item = Word; }}
         fn main() -> Word {{ let p = P {{ x: 1 }}; p.k() }}"
    );
    assert_eq!(exit(&src), 4);
}

/// Nor does an `Fn` bound on `drop` itself.
#[test]
fn an_fn_bound_on_the_drop_method_is_refused() {
    refused(
        "struct O[F] { f: F }
         impl[F] Drop for O[F] { fn drop(inout self) where F: Fn(Word) -> Word {} }"
            .replace('\n', " ")
            .as_str(),
        "`Drop` is for every `O`, not only some",
    );
}

/// The same bounds in scope count for a call.
#[test]
fn a_call_takes_what_the_bounds_in_scope_give() {
    let src = format!(
        "{ONE} impl[T: Copy] One for S[T] {{ type A = Word; }}
         trait All {{ fn g() -> Word {{ 4 }} }} impl[T] All for T {{}}
         fn one[T: One](x: *const T) -> Word {{ T::f() }}
         fn all[T: All](x: *const T) -> Word {{ T::g() }}
         fn k[T](x: *const T, y: *const S[T]) -> Word where S[T]: One {{ one(y) + all(x) }}
         fn main() -> Word {{ k(0 as *const Word, 0 as *const S[Word]) }}"
    );
    assert_eq!(exit(&src), 11);
}
