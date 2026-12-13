//! Structs, enums and arrays by value (docs/tryst.md sections 3, 5 and
//! 7; abi.md 1.2, 1.3 and 2), compiled and run on the bare machine.

mod common;

use common::*;

const POINT: &str = "struct P { a: Word, b: Tryte, c: Word }\n";

/// A struct built, passed `let`, returned by value, and copied.
#[test]
fn struct_by_value() {
    let src = format!(
        "{POINT}
        fn make(a: Word, b: Tryte, c: Word) -> P {{ P {{ a: a, b: b, c: c }} }}
        fn weigh(p: P) -> Word {{ p.a + p.b as Word * 10 + p.c * 100 }}
        fn turn(p: P) -> P {{ P {{ a: p.c, b: p.b, c: p.a }} }}
        fn main() -> Word {{
            let p = make(1, 2, 3);
            let q = turn(p);
            weigh(p) * 1000 + weigh(q)
        }}"
    );
    assert_eq!(exit(&src), 321 * 1000 + 123);
    // A move copies the bytes: the copy is changed, a later read of the
    // new owner sees the change, and a fresh value of the old does not.
    let src = format!(
        "{POINT}
        fn main() -> Word {{
            let p = P {{ a: 1, b: 2, c: 3 }};
            let mut q = p;
            q.b = 7;
            q.c += 10;
            q.a * 100 + q.b as Word * 10 + q.c
        }}"
    );
    assert_eq!(exit(&src), 100 + 70 + 13);
}

/// `inout` passes the place, `sink` a copy the callee may change.
#[test]
fn struct_modes() {
    let src = format!(
        "{POINT}
        fn bump(inout p: P) {{ p.a += 1; p.b = p.b + 1; }}
        fn spend(sink mut p: P) -> Word {{ p.c = 50; p.c + p.a }}
        fn main() -> Word {{
            let mut p = P {{ a: 1, b: 2, c: 3 }};
            bump(inout p);
            bump(inout p);
            let x = spend(p);
            x * 1000 + spend(P {{ a: 4, b: 0, c: 0 }})
        }}"
    );
    assert_eq!(exit(&src), 53 * 1000 + 54);
    // A Copy array passed `sink` is copied: the caller's is unchanged.
    let src = "
        fn spend(sink mut a: [Word; 3]) -> Word { a[0] = 100; a[0] + a[1] }
        fn main() -> Word {
            let a = [1, 2, 3];
            let x = spend(a);
            let b = a;
            x * 10 + b[0]
        }";
    assert_eq!(exit(src), 1021);
}

/// The struct of abi.md 1.2, and one starting with a tryte, laid out
/// alike by Trice and Tryst: Trice code fills a struct Tryst reads, and
/// weighs one Tryst built.
#[test]
fn struct_layout_matches_trice() {
    let trice = "
        struct S { int a; tryte b; tryte c; int d; };
        struct T { tryte x; int y; tryte z; };
        void fill(struct S *p) { p->a = 1; p->b = 2; p->c = 3; p->d = 4; }
        int weigh(struct S *p) { return p->a + p->b * 10 + p->c * 100 + p->d * 1000; }
        void fill_t(struct T *p) { p->x = 5; p->y = 6; p->z = 7; }
        int weigh_t(struct T *p) { return p->x + p->y * 10 + p->z * 100; }
        int size_s() { return sizeof(struct S); }
    ";
    let extra = trice_unit(trice);
    let src = "
        struct S { a: Word, b: Tryte, c: Tryte, d: Word }
        struct T { x: Tryte, y: Word, z: Tryte }
        extern fn fill(inout s: S);
        extern fn weigh(s: S) -> Word;
        extern fn fill_t(inout t: T);
        extern fn weigh_t(t: T) -> Word;
        extern fn size_s() -> Word;
        fn main() -> Word {
            let mut s = S { a: 0, b: 0, c: 0, d: 0 };
            let mut t = T { x: 0, y: 0, z: 0 };
            unsafe {
                fill(inout s);
                fill_t(inout t);
                let read = s.a + s.b as Word * 10 + s.c as Word * 100 + s.d * 1000;
                let read_t = t.x as Word + t.y * 10 + t.z as Word * 100;
                assert_eq(read, 4321);
                assert_eq(read_t, 765);
                assert_eq(weigh(S { a: 5, b: 6, c: 7, d: 8 }), 8765);
                assert_eq(weigh_t(T { x: 1, y: 2, z: 3 }), 321);
                assert_eq(size_s(), 9);
            }
            0
        }";
    assert_eq!(run_with(src, &extra), (0, String::new()));
}

/// An `Option`-like enum: built, returned, matched, its payload read.
#[test]
fn enum_with_data() {
    let src = "
        enum Opt { None, Some(Word) }
        fn find(a: [Word], x: Word) -> Opt {
            for i in 0..a.len() { if a[i] == x { return Opt::Some(i); } }
            Opt::None
        }
        fn or(o: Opt, d: Word) -> Word { match o { Opt::Some(v) => v, Opt::None => d } }
        fn main() -> Word {
            let a = [5, 6, 7, 8];
            or(find(a[..], 7), -1) * 100 + or(find(a[..], 9), -1) * 10 + or(Opt::Some(3), 0)
        }";
    assert_eq!(exit(src), 200 - 10 + 3);
    // Named fields, nested patterns, literals in a payload and `|`.
    let src = "
        enum Shape { Dot, Circle(Word), Rect { w: Word, h: Tryte }, Pair(Trit, Opt) }
        enum Opt { None, Some(Word) }
        fn area(s: Shape) -> Word {
            match s {
                Shape::Dot => 0,
                Shape::Circle(0) | Shape::Rect { w: 0, .. } => -1,
                Shape::Circle(r) => 3 * r * r,
                Shape::Rect { w, h } => w * h as Word,
                Shape::Pair(Trit::Pos, Opt::Some(v)) => v,
                Shape::Pair(_, Opt::Some(v)) => -v,
                Shape::Pair(_, Opt::None) => 7,
            }
        }
        fn main() -> Word {
            area(Shape::Dot) + area(Shape::Circle(2)) * 10 + area(Shape::Circle(0)) * 100
                + area(Shape::Rect { w: 3, h: 4 }) * 1000 + area(Shape::Rect { w: 0, h: 9 }) * 100000
                + area(Shape::Pair(Trit::Pos, Opt::Some(5))) * 1000000
                + area(Shape::Pair(Trit::Neg, Opt::Some(5))) * 10000000
                + area(Shape::Pair(Trit::Zero, Opt::None)) * 100000000
        }";
    let want = 120 - 100 + 12_000 - 100_000 + 5_000_000 - 50_000_000 + 700_000_000;
    assert_eq!(exit(src), want);
    // Alternatives bind one name at different places.
    let src = "
        enum T { A(Word), B(Tryte, Word), C }
        fn get(t: T) -> Word { match t { T::A(x) | T::B(_, x) => x, T::C => 0 } }
        fn main() -> Word { get(T::A(4)) * 100 + get(T::B(-1, 5)) * 10 + get(T::C) }";
    assert_eq!(exit(src), 450);
}

/// abi.md 1.3: a variant with a `Word` makes the tag a word, and the
/// payload follows it; otherwise the tag is a tryte. Assembly reads the
/// enums Tryst built, through `let` (a copy, abi.md 2.2).
#[test]
fn enum_tag_word_aligned() {
    let extra = "
        .nocompress
tag_w:  lw    a0, 0(a0)
        ret
pay_w:  lw    a0, 3(a0)
        ret
tag_t:  lt    a0, 0(a0)
        ret
pay_t:  lt    a0, 1(a0)
        ret
second: lw    a0, 6(a0)
        ret
viaret: addi  sp, sp, -9
        sw    ra, 0(sp)
        addi  a0, sp, 3
        call  mk_e
        lw    a0, 3(a0)
        lw    ra, 0(sp)
        addi  sp, sp, 9
        ret
five:   li    a0, 5
        ret
make:   li    t0, 1
        sw    t0, 0(a0)
        li    t0, 77
        sw    t0, 3(a0)
        ret
";
    let src = "
        enum E { A, B(Word) }
        enum K { A, B(Tryte) }
        extern fn tag_w(e: E) -> Word;
        extern fn pay_w(e: E) -> Word;
        extern fn tag_t(k: K) -> Word;
        extern fn pay_t(k: K) -> Word;
        extern fn second(a: [E; 2]) -> Word;
        extern fn make() -> E;
        extern fn viaret() -> Word;
        // Called from assembly, which finds the result by the address
        // that comes back in a0.
        // Its call leaves a0 changed.
        extern fn five() -> Word;
        fn mk_e() -> E { E::B(unsafe { five() } * 11) }
        // Leaves stack memory full of words with no zero trytes.
        fn dirty() -> Word { let a = [-3812798742493; 40]; a[39] }
        // A word tag is stored whole: in stack memory that held another
        // word, it reads back as 1.
        fn built() -> Word { let e = E::B(42); unsafe { tag_w(e) * 100 + pay_w(e) } }
        fn main() -> Word {
            dirty();
            assert_eq(built(), 142);
            unsafe {
                // An aggregate result from assembly, through the hidden
                // address (abi.md 2.3).
                match make() { E::B(v) => assert_eq(v, 77), E::A => panic(\"A\") }
                assert_eq(viaret(), 55);
                assert_eq(tag_t(K::B(-9841)), 1);
                assert_eq(pay_t(K::B(-9841)), -9841);
                assert_eq(tag_w(E::A), 0);
                assert_eq(second([E::A, E::B(9)]), 1);
            }
            0
        }";
    assert_eq!(run_with(src, extra), (0, String::new()));
}

/// 200 words passed by value, `let` and `sink`, returned, and summed.
#[test]
fn big_struct() {
    let src = "
        struct Big { w: [Word; 200], n: Tryte }
        fn make() -> Big {
            let mut b = Big { w: [0; 200], n: 5 };
            for i in 0..200 { b.w[i] = i + 1; }
            b
        }
        fn sum(b: Big) -> Word { let mut s = 0; for i in 0..200 { s += b.w[i]; } s + b.n as Word }
        fn spend(sink b: Big) -> Word { sum(b) }
        fn main() -> Word { let b = make(); sum(b) * 2 + spend(make()) }";
    assert_eq!(exit(src), (20_100 + 5) * 3);
    // The copies are one block move each, not a load and store per word.
    let out = compiled(src);
    assert!(out.assembly.contains("tmove"), "{}", out.assembly);
}

/// A struct passed down and returned up through 1,000 calls.
#[test]
fn deep_recursion() {
    let src = format!(
        "{POINT}
        fn down(p: P, n: Word) -> P {{
            if n == 0 {{ return P {{ a: p.a, b: p.b, c: p.c }}; }}
            let q = down(P {{ a: p.a + 1, b: p.b, c: p.c + 2 }}, n - 1);
            P {{ a: q.a, b: q.b, c: q.c }}
        }}
        fn main() -> Word {{ let p = down(P {{ a: 0, b: 1, c: 0 }}, 1000); p.a + p.c * 10000 }}"
    );
    assert_eq!(exit(&src), 1000 + 2000 * 10000);
}

/// A slice of an array field, passed to a `let` slice parameter.
#[test]
fn slice_of_array_field() {
    let src = "
        struct S { pad: Tryte, head: [Word; 6], buf: [Word; 8] }
        fn sum(v: [Word]) -> Word { let mut t = 0; for i in 0..v.len() { t += v[i]; } t * 10 + v.len() }
        fn main() -> Word {
            let mut s = S { pad: 1, head: [0; 6], buf: [0; 8] };
            for i in 0..8 { s.buf[i] = i * i; }
            for i in 0..6 { s.head[i] = 1000; }
            sum(s.buf[2..5])
        }";
    assert_eq!(exit(src), (4 + 9 + 16) * 10 + 3);
}

/// Methods take `self` in each mode; associated functions build.
#[test]
fn methods() {
    let src = "
        struct V { x: Word, y: Word }
        impl V {
            fn new(x: Word, y: Word) -> V { V { x: x, y: y } }
            fn dot(self, o: V) -> Word { self.x * o.x + self.y * o.y }
            fn scale(inout self, k: Word) { self.x *= k; self.y *= k; }
            fn flip(sink self) -> V { V { x: self.y, y: self.x } }
        }
        enum Opt { None, Some(Word) }
        impl Opt { fn get(self) -> Word { match self { Opt::Some(v) => v, Opt::None => 0 } } }
        fn main() -> Word {
            let mut v = V::new(1, 2);
            v.scale(3);
            let w = V::new(1, 2).flip();
            v.dot(w) * 100 + Opt::Some(7).get() * 10 + Opt::None.get()
        }";
    assert_eq!(exit(src), (3 * 2 + 6) * 100 + 70);
}

/// Aggregates from `if`, `match` and blocks; arrays of structs; whole
/// assignment, which reads the old value before it writes the new.
#[test]
fn aggregate_expressions() {
    let src = format!(
        "{POINT}
        fn pick(c: bool) -> P {{
            let p = P {{ a: 1, b: 1, c: 1 }};
            let q = P {{ a: 2, b: 2, c: 2 }};
            if c {{ p }} else {{ q }}
        }}
        fn main() -> Word {{
            let mut ps = [P {{ a: 0, b: 0, c: 0 }}, P {{ a: 0, b: 0, c: 0 }}, P {{ a: 0, b: 0, c: 0 }}];
            ps[1] = pick(true);
            ps[2] = match ps[1].a {{ 1 => pick(false), _ => pick(true) }};
            let mut p = {{ let t = P {{ a: 5, b: 6, c: 7 }}; t }};
            p = P {{ a: p.c, b: p.b, c: p.a }};
            ps[0].c = 9;
            ps[0].a * 1 + ps[0].c * 10 + ps[1].a * 100 + ps[2].b as Word * 1000 + p.a * 10000 + p.c * 100000
        }}"
    );
    assert_eq!(exit(&src), 90 + 100 + 2000 + 70_000 + 500_000);
}

/// A Copy array bound by `let` or assigned is a copy: a later write to
/// either leaves the other as it was.
#[test]
fn arrays_copy() {
    let src = "
        fn main() -> Word {
            let mut a = [1, 2];
            let mut b = a;
            b[0] = 9;
            let mut c = [0, 0];
            c = a;
            a[1] = 7;
            a[0] * 1000 + a[1] * 100 + b[0] * 10 + c[1]
        }";
    assert_eq!(exit(src), 1000 + 700 + 90 + 2);
}

/// A repeat of an array repeats it whole, a few times written out and
/// many times in a loop.
#[test]
fn repeats_of_arrays() {
    let src = "
        fn main() -> Word {
            let few = [[1, 2, 3]; 3];
            let mut many = [[4, 5]; 20];
            many[19][1] = 9;
            let mut s = 0;
            for i in 0..3 { s += few[i][0] + few[i][2] * 10; }
            for i in 0..20 { s += many[i][0] * 100 + many[i][1] * 1000; }
            s
        }";
    assert_eq!(exit(src), 3 * 31 + 20 * 400 + 19 * 5000 + 9000);
}

/// Matching a place by `inout` writes through its bindings (R22); a
/// `let` place's Copy bindings are copies; an owned one's are its own.
#[test]
fn match_bindings() {
    let src = "
        enum Opt { None, Some(Word) }
        struct Holder { o: Opt, n: Word }
        fn bump(inout b: Holder) { match b.o { Opt::Some(v) => { v += 1; } Opt::None => {} } }
        fn main() -> Word {
            let mut b = Holder { o: Opt::Some(4), n: 0 };
            bump(inout b);
            bump(inout b);
            let mut o = Opt::Some(1);
            let r = match o { Opt::Some(v) => { o = Opt::None; v }, Opt::None => 0 };
            let got = match b.o { Opt::Some(v) => v, Opt::None => -1 };
            got * 10 + r
        }";
    assert_eq!(exit(src), 61);
    // An owned aggregate part moves into the binding: assigning the
    // matched local afterwards does not reach it.
    let src = "
        struct P { a: Word, b: Word }
        enum W { N, Y(P) }
        fn main() -> Word {
            let mut w = W::Y(P { a: 3, b: 4 });
            match w { W::Y(p) => { w = W::Y(P { a: 8, b: 9 }); p.a * 10 + p.b }, W::N => 0 }
        }";
    assert_eq!(exit(src), 34);
    // Struct patterns, and a shared binding of a struct, read in place
    // and passed on.
    let src = "
        struct P { a: Word, b: Word }
        struct Q { p: P, t: Tryte }
        enum W { N, Y(Q) }
        fn sum(p: P) -> Word { p.a + p.b }
        fn f(w: W) -> Word {
            match w {
                W::Y(Q { p: P { a: 0, .. }, t }) => t as Word,
                W::Y(Q { p, .. }) => sum(p) * 10,
                W::N => -1,
            }
        }
        fn main() -> Word {
            f(W::Y(Q { p: P { a: 0, b: 1 }, t: 6 })) + f(W::Y(Q { p: P { a: 2, b: 3 }, t: 6 })) * 100 + f(W::N)
        }";
    assert_eq!(exit(src), 6 + 5000 - 1);
}

/// Statics of structs and enums are data laid out as abi.md says.
#[test]
fn static_aggregates() {
    let src = "
        struct S { t: Tryte, w: Word, k: Opt }
        enum Opt { None, Some(Word) }
        static A: S = S { t: 3, w: -4, k: Opt::Some(9) };
        static B: [Opt; 2] = [Opt::None, Opt::Some(5)];
        fn get(o: Opt) -> Word { match o { Opt::Some(v) => v, Opt::None => 100 } }
        fn main() -> Word { A.t as Word + A.w * 10 + get(A.k) * 1000 + get(B[0]) * 10000 + get(B[1]) * 10000000 }";
    assert_eq!(exit(src), 3 - 40 + 9000 + 1_000_000 + 50_000_000);
    // A DWord and a Float field, a repeat, and an enum of trytes.
    let src = "
        struct W { d: DWord, f: Float, t: Trit }
        enum K { A, B(Tryte, Tryte) }
        static X: W = W { d: 7625597484987 * 3 + 5, f: -1.5, t: Trit::Neg };
        struct G { t: Tryte, g: [[Tryte; 2]; 12], k: [K; 2] }
        static R: G = G { t: 1, g: [[-9841, 8]; 12], k: [K::A, K::B(-9841, 8)] };
        fn k(x: K) -> Word { match x { K::B(a, b) => a as Word * 10 + b as Word, K::A => 0 } }
        fn main() -> Word {
            let mut r = 0;
            if X.d == 7625597484987 * 3 + 5 { r += 1; }
            if X.f == -1.5 { r += 10; }
            r += X.t as Word * 100;
            for i in 0..12 { if R.g[i][0] as Word * 10 + R.g[i][1] as Word == -98402 { r += 1000; } }
            r += k(R.k[1]) * 100000 + k(R.k[0]);
            r
        }";
    assert_eq!(exit(src), 11 - 100 + 12_000 - 98402 * 100000);
}

/// A Trice file compiled on its own, as assembly to put after Tryst's.
fn trice_unit(src: &str) -> String {
    with_files(&[("lib.tc", src)], |p| {
        detrytus_tc::compile_unit(p, p.parent().unwrap()).unwrap_or_else(|e| panic!("{e}"))
    })
    .assembly
}
