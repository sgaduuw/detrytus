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

/// A repeat of zeros, or of a tryte, is one `tfill` over its trytes:
/// each word's from the tryte below its address, a `DWord`'s six, the
/// fields beside it untouched, and nothing left of what a frame before
/// held at the same place.
#[test]
fn a_repeat_of_zeros_or_trytes_is_filled() {
    let src = "
        struct S { a: Word, w: [Word; 7], b: Tryte, t: [Tryte; 5], d: [DWord; 3], c: Word }
        fn dirty() -> Word {
            let mut x = [7; 60];
            x[59] = 8;
            x[0] + x[59]
        }
        fn fresh(k: Tryte) -> Word {
            let s = S { a: 11, w: [0; 7], b: 22, t: [k; 5], d: [0; 3], c: 33 };
            let mut bad = 0;
            for i in 0..7 { if s.w[i] != 0 { bad += 1; } }
            for i in 0..5 { if s.t[i] != k { bad += 1; } }
            for i in 0..3 { if s.d[i] != (0 as DWord) { bad += 1; } }
            bad * 1000 + s.a + s.b as Word + s.c
        }
        fn main() -> Word { dirty() * 10000 + fresh(-5 as Tryte) }";
    let asm = compiled(src).assembly;
    let fresh = asm.split("\nfresh:\n").nth(1).unwrap().split("\n\n").next().unwrap();
    let fills = fresh.lines().filter(|l| l.trim_start().starts_with("tfill ")).count();
    assert_eq!(fills, 3, "{fresh}");
    assert_eq!(exit(src), 15 * 10000 + 66);
}

/// A repeat of a tryte whose value is its own length (a name of 32
/// spaces): the fill's tryte and count are one constant, and must still
/// be two registers, since a block operation's three must differ
/// (isa.md 7.14).
#[test]
fn a_tryte_repeat_whose_value_is_its_length_runs() {
    let src = "
        fn main() -> Word {
            let name: [Tryte; 32] = [32; 32];
            name[0] as Word + name[31] as Word
        }";
    assert_eq!(run(src), (64, String::new()));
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

// Task 9 review regressions and guards (Granny).

/// A zero-length repeat in a static aggregate writes nothing: a field
/// at the same offset keeps the value its own initialiser gave it.
#[test]
fn static_zero_length_repeat_writes_nothing() {
    let src = "
        struct S { a: [Word; 0], b: Word }
        static X: S = S { b: 5, a: [7; 0] };
        fn main() -> Word { X.b }";
    assert_eq!(exit(src), 5);
}

/// The same at the end of a static: compiled, not a compiler panic.
#[test]
fn static_zero_length_repeat_at_the_end() {
    let src = "
        struct T { b: Word, a: [Word; 0] }
        static Y: [T; 1] = [T { b: 6, a: [7; 0] }];
        struct U { t: Tryte, z: [Tryte; 0] }
        static Z: U = U { t: 3, z: [4; 0] };
        fn main() -> Word { Y[0].b * 10 + Z.t as Word }";
    assert_eq!(exit(src), 63);
}

/// Guard: an aggregate of trytes larger than the unrolled copy is moved
/// with one `tmove` from its first tryte (aggregate.rs `copy`, `first`).
#[test]
fn tryte_aggregate_block_copy() {
    let src = "
        struct T { a: Tryte, b: Tryte, c: Tryte, d: Tryte, e: Tryte, f: Tryte }
        fn id(sink t: T) -> T { let u = t; u }
        fn main() -> Word {
            let x: [Tryte; 7] = [1, 2, 3, 4, 5, 6, 7];
            let y = x;
            let u = id(T { a: 1, b: 2, c: 3, d: 4, e: 5, f: 6 });
            u.a as Word * 100000 + u.b as Word * 10000 + u.c as Word * 1000
                + u.d as Word * 100 + u.e as Word * 10 + u.f as Word + y[6] as Word * 1000000
        }";
    assert!(compiled(src).assembly.contains("tmove"));
    assert_eq!(exit(src), 7_123_456);
}

/// Guard for R17: an `extern fn` gets a copy of a `let` aggregate, even
/// when the argument is a place (abi.md 2.2); `inout` reaches the place.
#[test]
fn extern_let_aggregate_is_a_copy() {
    let extra = "
        .nocompress
clobber: li   t0, 99
        sw    t0, 0(a0)
        sw    t0, 3(a0)
        li    a0, 0
        ret
clobber_i: j  clobber
";
    let src = "
        struct P { a: Word, b: Word }
        extern fn clobber(p: P) -> Word;
        extern fn clobber_i(inout p: P) -> Word;
        static S: P = P { a: 5, b: 6 };
        fn main() -> Word {
            let p = P { a: 1, b: 2 };
            let mut r = P { a: 7, b: 8 };
            unsafe { clobber(p); clobber(S); clobber_i(inout r); }
            p.a * 1000 + p.b * 100 + S.a * 10 + S.b + r.a * 100000
        }";
    assert_eq!(run_with(src, extra), (9_901_256, String::new()));
}

/// Guard: alternatives of `|` that bind an owned aggregate at different
/// offsets fill one home (matching.rs `bind_at`).
#[test]
fn owned_aggregate_or_binding() {
    let src = "
        struct P { a: Word, b: Word }
        enum E { A(Tryte, P), B(P), C }
        fn main() -> Word {
            let mut total = 0;
            let x = E::A(1, P { a: 3, b: 4 });
            match x { E::A(_, p) | E::B(p) => { total += p.a * 1000 + p.b * 100; }, E::C => {} }
            let y = E::B(P { a: 2, b: 1 });
            match y { E::A(_, p) | E::B(p) => { total += p.a * 10 + p.b; }, E::C => {} }
            total
        }";
    assert_eq!(exit(src), 3421);
}

/// A tryte-aligned local starts at its slot's lowest tryte (lower.rs
/// `allocate`): its last tryte stays inside its own slot, clear of the
/// word-aligned local above it in the frame.
#[test]
fn a_tryte_local_stays_in_its_slot() {
    let src = "
        fn main() -> Word {
            let mut w = [4, 0];
            let mut t: [Tryte; 3] = [0, 0, 0];
            t[2] = -9841;
            w[1] = 1;
            w[0] * 10 + w[1] + t[2] as Word * 100
        }";
    assert_eq!(exit(src), 41 - 984_100);
}

/// A Trice file compiled on its own, as assembly to put after Tryst's.
fn trice_unit(src: &str) -> String {
    with_files(&[("lib.tc", src)], |p| {
        detrytus_tc::compile_unit(p, p.parent().unwrap()).unwrap_or_else(|e| panic!("{e}"))
    })
    .assembly
}

// --- stage 2: generic layouts and derived comparisons ---------------------------

/// Review Focus: one generic enum at three layouts in one program, each
/// built, returned and matched by code of its own.
#[test]
fn one_generic_enum_at_three_layouts() {
    let src = "
        struct Pair[A, B] { a: A, b: B }
        fn opt_t(x: Word) -> Option[Tryte] { if x > 0 { Some(x as Tryte) } else { None } }
        fn opt_a(x: Word) -> Option[[Word; 5]] {
            if x > 0 { Some([x, x + 1, x + 2, x + 3, x + 4]) } else { None }
        }
        fn opt_p(x: Word) -> Option[Pair[Word, bool]] {
            if x > 0 { Some(Pair { a: x, b: x > 5 }) } else { None }
        }
        fn main() -> Word {
            let t = opt_t(7);
            let a = opt_a(3);
            let p = opt_p(9);
            let x = match t { Some(v) => v as Word, None => -1 };
            let y = match a { Some(arr) => arr[0] + arr[4], None => -1 };
            let z = match p { Some(Pair { a, b: true }) => a, Some(_) => -2, None => -1 };
            let n = match opt_a(0) { Some(_) => 1, None => 0 };
            let d = opt_t(0).unwrap_or(4) as Word + opt_a(0).unwrap_or([5; 5])[2]
                + opt_p(2).unwrap_or(Pair { a: 0, b: true }).a;
            x + y * 10 + z * 1000 + n * 100000 + d * 1000000
        }";
    assert_eq!(exit(src), 7 + 10 * 10 + 9 * 1000 + (4 + 5 + 2) * 1_000_000);
    // Three instances of `unwrap_or`, each its own function.
    let asm = compiled(src).assembly;
    let defined: Vec<&str> =
        asm.lines().filter(|l| l.starts_with("# fn prelude.Option.unwrap_or$")).collect();
    assert_eq!(defined.len(), 3, "{defined:?}");
}

#[test]
fn derived_comparisons_on_structs_enums_tuples_and_arrays() {
    let src = "
        #[derive(Copy, Clone, Eq, Ord)]
        struct Point { x: Word, y: Tryte }
        #[derive(Copy, Clone, Eq, Ord)]
        enum Level { Low, Mid(Word), High { tag: Tryte } }
        #[derive(Eq)]
        struct Flag { on: bool, at: *const Word }
        fn bit(b: bool, n: Word) -> Word { if b { n } else { 0 } }
        fn same[T: Eq](a: T, b: T) -> bool { a == b }
        fn order[T: Ord](a: T, b: T) -> Word { (a <=> b) as Word }
        fn main() -> Word {
            let a = Point { x: 1, y: 2 };
            let b = Point { x: 1, y: 3 };
            let c = Point { x: 2, y: -5 };
            let f = Flag { on: true, at: 0 as *const Word };
            let g = Flag { on: false, at: 0 as *const Word };
            bit(a == a, 1) + bit(a != b, 2) + bit(a < b, 4) + bit(c > b, 8)
                + bit(Level::Low < Level::Mid(-9), 16)
                + bit(Level::Mid(3) < Level::Mid(4), 32)
                + bit(Level::Mid(9) <= Level::High { tag: 0 }, 64)
                + bit(Level::High { tag: 2 } == Level::High { tag: 2 }, 128)
                + bit(Level::Mid(3) != Level::Mid(4), 256)
                + bit((1, 2) < (1, 3), 512)
                + bit([1, 2, 3] == [1, 2, 3] && [1, 2, 3] != [1, 2, 4], 1024)
                + bit(same(a, a) && !same(a, b) && same(4, 4), 2048)
                + bit(f == f && f != g, 4096)
                + bit(Option[Word]::None < Some(3) && Some(2) < Some(3), 8192)
                + bit(!(Level::Mid(4) < Level::Mid(4)), 16384)
                + order(a, b) * 100000 + order(c, b) * 1000000 + order(Level::Mid(1), Level::Mid(1)) * 10000000
        }";
    assert_eq!(exit(src), 32767 - 100_000 + 1_000_000);
}

#[test]
fn a_comparison_goes_on_past_an_equal_enum_and_through_long_arrays() {
    // An equal enum part decides nothing: the parts after it still count.
    // An array past a few elements is compared in a loop.
    let src = "
        #[derive(Copy, Clone, Eq, Ord)]
        struct Tagged { kind: Option[Word], n: Word }
        fn bit(b: bool, n: Word) -> Word { if b { n } else { 0 } }
        fn main() -> Word {
            let a = Tagged { kind: Some(1), n: 1 };
            let b = Tagged { kind: Some(1), n: 2 };
            let mut x = [7; 20];
            let y = [7; 20];
            let eq = x == y;
            x[19] = 8;
            let mut z = [(1, Option[Word]::None); 12];
            z[11] = (1, Some(0));
            let w = [(1, Option[Word]::None); 12];
            bit(a < b, 1) + bit(a != b, 2) + bit(eq, 4) + bit(x != y, 8) + bit(x > y, 16)
                + bit(w < z, 32) + bit(w != z, 64)
                + ((a <=> b) as Word) * 1000
        }";
    assert_eq!(exit(src), 127 - 1000);
}

#[test]
fn clone_copies_a_value_field_by_field() {
    let src = "
        #[derive(Clone)]
        struct Box3 { a: [Word; 3] }
        fn dup[T: Clone](x: T) -> (T, T) { (x.clone(), x.clone()) }
        fn main() -> Word {
            let mut b = Box3 { a: [1, 2, 3] };
            let c = b.clone();
            b.a[0] = 9;
            let (d, e) = dup(c.clone());
            let w = 5.clone();
            b.a[0] * 1000 + c.a[0] * 100 + d.a[1] * 10 + e.a[2] + w * 10000
        }";
    assert_eq!(exit(src), 9000 + 100 + 20 + 3 + 50000);
}

/// A value of no size has no frame slot, so its address must not come
/// from a frame pointer the function may not have set up (#217): it
/// would point into whatever frame the caller's `s0` names, and differ
/// from caller to caller.
#[test]
fn an_empty_local_array_takes_no_frame() {
    let src = "
        extern fn base(s: [Word]) -> Word;
        fn empty() -> Word {
            let none: [Word; 0] = [];
            unsafe { base(none[..]) }
        }
        fn deeper(n: Word) -> Word {
            let pad = [n, n, n];
            pad[0] - n + empty()
        }
        fn main() -> Word { if empty() == deeper(7) { 1 } else { 2 } }";
    // The slice's address, which comes in a0.
    let extra = "base:\n        ret\n";
    let (_, assembly) = load_with(src, extra);
    let functions = functions(&assembly);
    assert!(functions.iter().any(|(name, _)| name == "empty"), "no `empty`:\n{assembly}");
    for (name, lines) in &functions {
        let uses = lines.iter().any(|l| l.contains("s0"));
        // A frame past an immediate's reach sets s0 from t0, as does a return
        // once sp is back.
        let mut before = lines.iter().take_while(|l| l.trim() != "mv    sp, s0");
        let sets = before.any(|l| l.contains("addi  s0, sp,") || l.trim() == "mv    s0, t0");
        assert!(!uses || sets, "`{name}` uses s0 without setting it up:\n{}", lines.join("\n"));
    }
    assert_eq!(run_with(src, extra), (1, String::new()));
}

/// The functions of `assembly`, by name: each runs from its label to the
/// next label that is not one of its own (`name$...`).
fn functions(assembly: &str) -> Vec<(String, Vec<&str>)> {
    let mut out: Vec<(String, Vec<&str>)> = Vec::new();
    for line in assembly.lines() {
        let label = line.strip_suffix(':').filter(|l| !l.starts_with(char::is_whitespace));
        match (label, out.last_mut()) {
            (Some(l), _) if !l.contains('$') && !l.starts_with('.') => {
                out.push((l.to_string(), Vec::new()));
            }
            (_, Some((_, lines))) => lines.push(line),
            _ => {}
        }
    }
    out
}
