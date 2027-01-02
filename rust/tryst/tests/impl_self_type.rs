//! An inherent `impl` is for a named struct or enum. One written for any
//! other type (a slice, an array, a pointer, `()`) is refused with an
//! error at its line, never a compiler panic (AGENTS.md: unimplemented
//! features fail loudly, as errors).

mod common;

use common::with_file;
use detrytus_tryst::compile;

#[test]
fn an_impl_for_a_type_that_is_not_a_path_is_an_error_not_a_panic() {
    for self_ty in ["[Word]", "[Word; 3]", "*const Word", "()"] {
        let src = format!("impl {self_ty} {{ }}\nfn main() -> Word {{ 0 }}");
        let got = std::panic::catch_unwind(|| with_file(&src, |p| compile(p)));
        let result = got.unwrap_or_else(|_| panic!("{src:?}: the compiler panicked"));
        let e = result.expect_err("accepted an impl for a non-path type").to_string();
        assert!(e.contains("main.tst:1:"), "{src:?}: {e}");
    }
}

/// `Self` is the type an `impl` is for, so it cannot be part of it.
#[test]
fn self_in_the_type_an_impl_is_for_is_an_error_not_a_panic() {
    for (items, line) in [
        ("struct S[T] { a: T }\nimpl S[Self] {}", 2),
        ("struct S[T, U] { a: T, b: U }\nimpl S[\n Word,\n Self\n] {}", 4),
        ("struct S[T] { a: T }\ntrait T {}\nimpl T for S[Self] {}", 3),
        ("struct S[T] { a: T }\ntrait T { type A; }\nimpl T for S[Self::A] { type A = Word; }", 3),
        ("trait T {}\nimpl T for [Self] {}", 2),
        ("struct Self {}\nimpl Self {}", 2),
    ] {
        let src = format!("{items}\nfn main() -> Word {{ 0 }}");
        let e = with_file(&src, |p| compile(p)).expect_err(&src).to_string();
        let want = format!("main.tst:{line}: `Self` cannot be part of the type its `impl` is for");
        assert!(e.ends_with(&want), "{src:?}: {e}");
    }
}
