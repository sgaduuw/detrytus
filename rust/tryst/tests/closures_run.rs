//! Closures compiled and run on the bare machine (docs/tryst.md section
//! 24, abi.md 2.6): a closure's captures held in it, by copy, by move or
//! by address; its code called through an `Fn` bound, instanced per
//! closure; a named function or method passed as one, called directly.

mod common;

use common::*;

const APPLY: &str = "fn apply[F: Fn(Word) -> Word](f: F, x: Word) -> Word { f(x) }\n";

fn with_apply(body: &str) -> String {
    format!("{APPLY}{body}")
}

#[test]
fn a_closure_adds_its_capture() {
    let src = with_apply("fn main() -> Word { let k = 2; apply(fn(x) x + k, 10) }");
    assert_eq!(exit(&src), 12);
}

#[test]
fn an_fnmut_counter_counts() {
    let src = "
        fn call3[F: FnMut()](inout f: F) { f(); f(); f(); }
        fn main() -> Word {
            let mut n = 0;
            call3(fn() n += 1);
            n
        }";
    assert_eq!(exit(src), 3);
}

#[test]
fn an_fnmut_counter_through_two_generic_layers() {
    // The closure is changed through `inout` at each level, and its
    // capture, `n`, through it: six calls, two levels down.
    let src = "
        fn call3[F: FnMut()](inout f: F) { f(); f(); f(); }
        fn outer[G: FnMut()](inout g: G) { call3(inout g); call3(inout g); }
        fn main() -> Word {
            let mut n = 0;
            let mut c = fn() n += 1;
            outer(inout c);
            n
        }";
    assert_eq!(exit(src), 6);
}

#[test]
fn a_closure_passed_through_two_generics() {
    let src = with_apply(
        "fn twice[G: Fn(Word) -> Word](g: G, x: Word) -> Word { apply(g, apply(g, x)) }
         fn main() -> Word { let k = 5; twice(fn(x) x + k, 1) }",
    );
    assert_eq!(exit(&src), 11);
}

#[test]
fn a_closure_in_a_generic_function_at_three_types() {
    // One closure expression, three instances of the function it is
    // written in: its copies of `a` and `b` are two words, two trytes and
    // two structs, and its result comes back in a register or in memory.
    let src = "
        #[derive(Copy, Clone)]
        struct P { x: Word, y: Word }
        fn pick[T: Copy, F: Fn(Word) -> T](f: F, i: Word) -> T { f(i) }
        fn choose[T: Copy](a: T, b: T, i: Word) -> T {
            pick(fn(j) if j == 0 { a } else { b }, i)
        }
        fn main() -> Word {
            let w = choose(10, 20, 1);
            let t: Tryte = choose(3, 4, 0);
            let p = choose(P { x: 1, y: 2 }, P { x: 3, y: 4 }, 1);
            w + t as Word + p.y * 100
        }";
    assert_eq!(exit(src), 423);
}

#[test]
fn a_copy_capture_keeps_the_value_it_was_made_with() {
    let src = "
        fn call[F: Fn() -> Word](f: F) -> Word { f() }
        fn main() -> Word {
            let mut k = 5;
            let f = fn() k;
            k = 7;
            call(f) * 10 + k
        }";
    assert_eq!(exit(src), 57);
}

#[test]
fn nested_closures() {
    // The inner closure captures `k` from the function and `x` from the
    // outer closure, which holds `k` for it.
    let src =
        with_apply("fn main() -> Word { let k = 2; apply(fn(x) apply(fn(y) y * k + x, x), 5) }");
    assert_eq!(exit(&src), 15);
    // A change made two closures down reaches the function's local.
    let src = "
        fn run[F: FnMut()](inout f: F) { f(); }
        fn main() -> Word {
            let mut n = 1;
            run(fn() { run(fn() n += 10); n *= 2; });
            n
        }";
    assert_eq!(exit(src), 22);
}

#[test]
fn the_first_closure_example_of_section_24() {
    let src = with_apply(
        "fn double(x: Word) -> Word { x * 2 }
         fn main() -> Word {
             let k = 5;
             let a = apply(fn(x) x + k, 10);
             let b = apply(fn(x: Word) { x * x }, 4);
             let c = apply(double, 4);
             a + b + c
         }",
    );
    assert_eq!(exit(&src), 39);
}

#[test]
fn a_closure_kept_in_a_struct_field() {
    // Section 24's `Holder`: the closure holds `v`, a slice, by its
    // address and length.
    let src = "
        struct Holder[F] { f: F }
        impl[F: Fn(Word) -> Word] Holder[F] {
            fn call(self, x: Word) -> Word { (self.f)(x) }
        }
        fn pick(v: [Word], i: Word) -> Word {
            let h = Holder { f: fn(j) v[j] };
            h.call(i)
        }
        fn main() -> Word {
            let v = [4, 5, 6];
            pick(v[..], 1)
        }";
    assert_eq!(exit(src), 5);
}

#[test]
fn an_fnonce_closure_moves_its_capture() {
    let src = "
        fn once[F: FnOnce() -> Word](sink f: F) -> Word { f() }
        fn wrapped[F](f: F, x: Word) -> Word where F: Fn(Word) -> Word { f(f(x)) }
        struct Token { n: Word }
        fn spend(sink t: Token) -> Word { t.n }
        fn main() -> Word {
            let t = Token { n: 7 };
            let n = once(fn() spend(t));
            n + wrapped(fn(x) x + 1, 5) * 10
        }";
    assert_eq!(exit(src), 77);
}

#[test]
fn functions_and_methods_as_closures() {
    let src = "
        #[derive(Copy, Clone)]
        struct Dev { id: Word, free: bool }
        impl Dev {
            fn is_free(self) -> bool { self.free }
            fn twice(x: Word) -> Word { x * 2 }
        }
        fn test[F: Fn(Dev) -> bool](f: F, d: Dev) -> bool { f(d) }
        fn apply[F: Fn(Word) -> Word](f: F, x: Word) -> Word { f(x) }
        fn same[T: Copy](x: T) -> T { x }
        fn main() -> Word {
            let d = Dev { id: 1, free: true };
            let a = if test(Dev::is_free, d) { 1 } else { 0 };
            a + apply(Dev::twice, 3) * 10 + apply(same, 4) * 100
        }";
    assert_eq!(exit(src), 461);
}

#[test]
fn a_closure_changes_a_struct_it_captures() {
    let src = "
        struct C { n: Word }
        fn run[F: FnMut()](inout f: F) { f(); f(); }
        fn main() -> Word {
            let mut c = C { n: 1 };
            run(fn() c.n *= 3);
            c.n
        }";
    assert_eq!(exit(src), 9);
}

#[test]
fn a_closure_takes_and_gives_a_struct() {
    let src = "
        #[derive(Copy, Clone)]
        struct P { x: Word, y: Word }
        fn map_p[F: Fn(P) -> P](f: F, p: P) -> P { f(p) }
        fn main() -> Word {
            let d = 10;
            let q = map_p(fn(p) P { x: p.y + d, y: p.x }, P { x: 1, y: 2 });
            q.x * 100 + q.y
        }";
    assert_eq!(exit(src), 1201);
}

#[test]
fn a_closure_called_by_its_own_name() {
    let src = "
        fn main() -> Word {
            let mut n = 0;
            let k = 4;
            let f = fn(x: Word) x + k;
            let mut g = fn() n += f(1);
            g();
            g();
            n
        }";
    assert_eq!(exit(src), 10);
}

#[test]
fn a_method_beside_a_generic_one_is_made_once() {
    // `new` is code as it is not generic, and by the calls of it: one
    // instance, though `each` gives the impl a type parameter. It was two,
    // of one symbol, too large for a call of either to be copied in.
    let src = "
        struct S { a: Word, b: Word, c: Word, d: Word }
        impl S {
            fn new() -> S { S { a: 1, b: 2, c: 3, d: 4 } }
            fn each[F: FnMut(Word)](self, inout out: F) { out(self.a); out(self.d); }
        }
        fn main() -> Word {
            let mut t = S::new().b;
            let s = S::new();
            s.each(fn(n) t += n);
            t
        }";
    assert_eq!(exit(src), 7);
}

#[test]
fn a_closure_in_a_method_beside_a_generic_one() {
    // The closure's type has the impl's parameters, that of `each` too,
    // which `sum` has no type for: as a root and by a call alike.
    let src = "
        struct S { n: Word }
        impl S {
            fn each[F: FnMut(Word)](self, inout out: F) { out(self.n); out(self.n + 1); }
            fn sum(self) -> Word { let mut t = 0; self.each(fn(n) t += n); t }
            fn unused(self) -> Word { let mut t = 0; self.each(fn(n) t -= n); t }
        }
        fn main() -> Word { let s = S { n: 3 }; s.sum() }";
    assert_eq!(exit(src), 7);
}

#[test]
fn a_method_beside_a_generic_one_is_passed_as_a_value() {
    let src = "
        struct S { a: Word }
        impl S {
            fn twice(x: Word) -> Word { x * 2 }
            fn each[F: FnMut(Word)](self, inout f: F) { f(self.a); }
        }
        fn apply[F: Fn(Word) -> Word](f: F, x: Word) -> Word { f(x) }
        fn main() -> Word { apply(S::twice, 4) }";
    assert_eq!(exit(src), 8);
}

#[test]
fn a_trait_method_beside_a_generic_one_is_made_once() {
    let src = "
        struct S { a: Word, b: Word, c: Word, d: Word }
        trait Tr {
            fn whole(self) -> Self;
            fn each[F: FnMut(Word)](self, inout out: F);
        }
        impl Tr for S {
            fn whole(self) -> S { S { a: self.a, b: 2, c: 3, d: 4 } }
            fn each[F: FnMut(Word)](self, inout out: F) { out(self.a); out(self.d); }
        }
        fn main() -> Word {
            let s = S { a: 1, b: 0, c: 0, d: 0 };
            let mut t = s.whole().b;
            let s = s.whole();
            s.each(fn(n) t += n);
            t
        }";
    assert_eq!(exit(src), 7);
}
