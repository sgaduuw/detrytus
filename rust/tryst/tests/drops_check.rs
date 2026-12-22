//! What dropping refuses (docs/tryst.md section 29), one test a row.

mod common;

use common::*;

const NOISY: &str = "struct Noisy { id: Word }
    impl Drop for Noisy { fn drop(inout self) {} }
    fn eat(sink x: Noisy) {}\n";

fn says(src: &str, msg: &str) {
    let e = refused(&format!("{NOISY}{src}"));
    assert!(e.contains(msg), "error {e:?} does not say {msg:?}\n{src}");
}

#[test]
fn a_part_moved_out_of_a_type_with_drop() {
    let h = "struct H { n: Noisy, w: Word } impl Drop for H { fn drop(inout self) {} }
             fn mk() -> H { H { n: Noisy { id: 1 }, w: 2 } }\n";
    let msg = "`H` implements `Drop`";
    says(&format!("{h}fn main() {{ let h = mk(); eat(h.n); }}"), msg);
    says(&format!("{h}fn main() {{ eat(mk().n); }}"), msg);
    says(&format!("{h}fn main() {{ let h = mk(); match h {{ H {{ n: x, .. }} => {{}} }} }}"), msg);
    says(&format!("{h}fn main() {{ match mk() {{ H {{ n: x, .. }} => {{}} }} }}"), msg);
    says(&format!("{h}fn main() {{ let p = (mk(), 1); eat(p.0.n); }}"), msg);
    // To look at a part, or copy one, moves nothing.
    let src = format!(
        "{NOISY}{h}fn see(x: Noisy) -> Word {{ x.id }}
         fn main() -> Word {{ let h = mk(); see(h.n) + h.w + see(mk().n) }}"
    );
    assert_eq!(exit(&src), 4);
}

#[test]
fn drop_and_copy_do_not_mix() {
    for d in ["Clone", "Copy, Clone"] {
        let src = format!(
            "#[derive({d})] struct W {{ w: Word }} impl Drop for W {{ fn drop(inout self) {{}} }} fn main() {{}}"
        );
        says(&src, "a copy would be dropped too");
    }
}

#[test]
fn drop_for_some_instances_only() {
    let p = "struct Pair[T] { a: T, b: T }\nfn main() {}\n";
    says(
        &format!("{p}impl Drop for Pair[Word] {{ fn drop(inout self) {{}} }}"),
        "write `impl[T] Drop for Pair[T]`",
    );
    says(
        &format!("{p}impl[T: Eq] Drop for Pair[T] {{ fn drop(inout self) {{}} }}"),
        "write `impl[T] Drop for Pair[T]`",
    );
    says(
        "struct Two[A, B] { a: A, b: B } fn main() {}
         impl[A] Drop for Two[A, A] { fn drop(inout self) {} }",
        "write `impl[A, B] Drop for Two[A, B]`",
    );
}

#[test]
fn drop_is_for_a_type_of_the_program() {
    // The resolver's rule for every trait: an `impl` is with its trait or
    // its type, and this trait is the prelude's.
    says(
        "impl Drop for Word { fn drop(inout self) {} } fn main() {}",
        "belongs with its trait or its type",
    );
}

#[test]
fn drop_on_a_type_that_holds_a_borrow() {
    says(
        "struct V { s: [Tryte] } impl Drop for V { fn drop(inout self) {} } fn main() {}",
        "holds a borrow",
    );
    says(
        "struct V { s: [Tryte] } struct B[T] { x: T }
         impl[T] Drop for B[T] { fn drop(inout self) {} }
         fn main() { let b = B { x: V { s: \"abc\" } }; }",
        "holds a borrow",
    );
}

#[test]
fn a_value_with_a_destructor_given_to_an_extern_fn() {
    says("extern fn take(sink x: Noisy); fn main() {}", "an `extern fn` cannot drop it");
    says("extern fn take(sink x: (Noisy, Word)); fn main() {}", "an `extern fn` cannot drop it");
}

#[test]
fn drop_is_not_called() {
    let msg = "write `drop(x)`";
    says("fn main() { let mut a = Noisy { id: 1 }; a.drop(); }", msg);
    says("fn main() { let mut a = Noisy { id: 1 }; Drop::drop(inout a); }", msg);
    says("fn main() { let mut a = Noisy { id: 1 }; Noisy::drop(inout a); }", msg);
    says("fn f[F: Fn(inout Noisy)](f: F) {} fn main() { f(Noisy::drop); }", msg);
}

#[test]
fn drop_is_no_bound() {
    let msg = "every type can be dropped";
    says("fn f[T: Drop](x: T) {} fn main() {}", msg);
    says("fn f[T](x: T) where T: Drop {} fn main() {}", msg);
}

#[test]
fn a_binding_in_different_fields_of_one_value() {
    says(
        "fn f(sink p: (Option[Noisy], Option[Noisy])) {
             match p { (Some(x), None) | (_, Some(x)) => {} _ => {} }
         } fn main() {}",
        "is not supported yet",
    );
}

#[test]
fn a_program_may_have_its_own_drop() {
    let src = "trait Drop { fn drop(self) -> Word; }
        impl Drop for Word { fn drop(self) -> Word { self + 1 } }
        fn drop(w: Word) -> Word { w.drop() }
        fn main() -> Word { drop(4) }";
    assert_eq!(exit(src), 5);
}
