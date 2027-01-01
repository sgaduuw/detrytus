//! Tryst programs compiled with the start code (src/start.s), assembled
//! and run on the bare machine, as rust/tc/tests/programs.rs runs Trice's.

mod common;

use common::*;
use detrytus_core::Outcome;
use detrytus_tryst::compile;
use std::sync::mpsc;
use std::time::Duration;

#[test]
fn returns_word() {
    assert_eq!(exit("fn main() -> Word { 42 }"), 42);
    assert_eq!(exit("fn main() -> Word { -7 }"), -7);
    // A main that gives nothing exits with 0, whatever a0 last held.
    assert_eq!(exit("fn main() { }"), 0);
    assert_eq!(exit("fn five() -> Word { 5 } fn main() { let x = five(); }"), 0);
    assert_eq!(exit("fn five() -> Word { 5 } fn main() { five(); return; }"), 0);
}

#[test]
fn wraps_at_word_edge() {
    let src = "fn up(x: Word) -> Word { x + 1 }
               fn main() -> Word { up(3812798742493) }";
    assert_eq!(exit(src), detrytus_core::trits::wrap_wide(H27 as i128 + 1));
    assert_eq!(exit(src), -H27);
    let src = "fn down(x: Word) -> Word { x - 1 }
               fn main() -> Word { down(-3812798742493) }";
    assert_eq!(exit(src), H27);
    // A Tryte wraps at its own edge.
    let src = "fn up(t: Tryte) -> Tryte { t + 1 }
               fn main() -> Word { up(9841) as Word }";
    assert_eq!(exit(src), -9841);
    let src = "fn twice(t: Tryte) -> Tryte { t * 2 }
               fn main() -> Word { twice(9000) as Word }";
    assert_eq!(exit(src), 18000 - 19683);
}

#[test]
fn tryte_narrowing() {
    let src = "fn main() -> Word { let w: Word = 9842; (w as Tryte) as Word }";
    assert_eq!(exit(src), -9841);
    let src = "fn main() -> Word { let w: Word = 5; (w as Trit) as Word }";
    assert_eq!(exit(src), -1);
    let src = "fn main() -> Word { let t: Trit = Trit::Neg; t as Word }";
    assert_eq!(exit(src), -1);
}

#[test]
fn trit_match_is_one_br3() {
    let src = "
        fn sign(a: Word, b: Word) -> Word {
            match a <=> b {
                Trit::Neg => 10,
                Trit::Zero => 20,
                Trit::Pos => 30,
            }
        }
        fn main() -> Word { sign(1, 2) + sign(2, 2) * 100 + sign(3, 2) * 10000 }";
    let (code, _) = run(src);
    assert_eq!(code, 10 + 2000 + 300_000);
    let asm = compiled(src).assembly;
    // `main` holds copies of `sign` too; `sign`'s own code is one match.
    let sign = asm.split("\nsign:\n").nth(1).expect("sign's code");
    let sign = sign.split("\n\n").next().unwrap();
    let br3 = sign.lines().filter(|l| l.trim_start().starts_with("br3 ")).count();
    assert_eq!(br3, 1, "{sign}");
}

#[test]
fn division_by_zero_traps() {
    for op in ["/", "%"] {
        let src = format!("fn main() -> Word {{ let a: Word = 5; let b: Word = 0; a {op} b }}");
        let stopped = stop(&src);
        assert!(matches!(stopped, Outcome::Unhandled { cause: 10, .. }), "{op}: {stopped:?}");
        // Also when nothing reads the quotient.
        let src = format!(
            "fn main() -> Word {{ let a: Word = 5; let b: Word = 0; let q = a {op} b; 7 }}"
        );
        let stopped = stop(&src);
        assert!(matches!(stopped, Outcome::Unhandled { cause: 10, .. }), "{op}: {stopped:?}");
    }
}

#[test]
fn recursion() {
    let src = "
        fn fib(n: Word) -> Word { if n < 2 { n } else { fib(n - 1) + fib(n - 2) } }
        fn main() -> Word { fib(20) }";
    assert_eq!(exit(src), 6765);
}

#[test]
fn for_range() {
    let src = "
        fn main() -> Word {
            let mut s = 0;
            for i in 0..10 { s += i; }
            s
        }";
    assert_eq!(exit(src), 45);
    // `continue` moves on to the next value, `break` leaves.
    let src = "
        fn main() -> Word {
            let mut s = 0;
            for i in -3..100 {
                if i % 2 == 0 { continue; }
                if i > 9 { break; }
                s += i;
            }
            s
        }";
    // The odd numbers from -3 to 9.
    assert_eq!(exit(src), [-3, -1, 1, 3, 5, 7, 9].iter().sum::<i64>());
    // An empty range runs nothing.
    assert_eq!(exit("fn main() -> Word { let mut s = 0; for i in 5..5 { s += 1; } s }"), 0);
}

#[test]
fn while_and_loop() {
    let src = "
        fn main() -> Word {
            let mut n = 27;
            let mut steps = 0;
            while n != 1 {
                if n % 2 == 0 { n = n / 2; } else { n = 3 * n + 1; }
                steps += 1;
            }
            let mut k = 0;
            loop { k += 1; if k == 5 { break; } }
            steps * 10 + k
        }";
    assert_eq!(exit(src), 1115);
}

#[test]
fn string_literal_trytes() {
    // Each tryte printed as itself plus 20000, so a lead (negative) shows.
    let src = format!(
        "{PUTC}
        fn show(s: [Tryte]) {{
            for i in 0..s.len() {{ put(s[i] as Word + 20000); }}
        }}
        fn main() -> Word {{ let s = \"é€𝄞\"; show(s); s.len() }}"
    );
    let (mut machine, _) = load(&src);
    let Outcome::Exit { code, .. } = machine.run(STEPS) else { panic!("did not finish") };
    assert_eq!(code, 4);
    let got: Vec<i64> = machine.bus.console.output.iter().map(|&c| c as i64 - 20000).collect();
    assert_eq!(got, vec![233, 8364, -12, 966]);
}

#[test]
fn bounds_check_panics() {
    let src = "
        fn at(a: [Word; 3], i: Word) -> Word { a[i] }
        fn main() -> Word { let a = [1, 2, 3]; at(a, 2) + at(a, 3) }";
    assert_eq!(run(src), (1, "panicked: index out of bounds\n".to_string()));
    let src = "
        fn at(a: [Word; 3], i: Word) -> Word { a[i] }
        fn main() -> Word { let a = [1, 2, 3]; at(a, -1) }";
    assert_eq!(run(src), (1, "panicked: index out of bounds\n".to_string()));
    // In range, no panic.
    let src = "fn main() -> Word { let a = [4, 5, 6]; a[0] + a[2] }";
    assert_eq!(run(src), (10, String::new()));
}

#[test]
fn panics_print_their_message() {
    let src = "fn main() -> Word { panic(\"no €𝄞\"); }";
    assert_eq!(run(src), (1, "panicked: no €𝄞\n".to_string()));
    let src = "fn main() { assert(1 + 1 == 3); }";
    assert_eq!(run(src), (1, "panicked: assert failed\n".to_string()));
    let src = "fn main() { assert_eq(2, 2); assert_eq(1, 2); }";
    assert_eq!(run(src), (1, "panicked: assert_eq failed\n".to_string()));
}

#[test]
fn inout_scalar() {
    let src = "
        fn inc(inout x: Word) { x += 1; }
        fn main() -> Word { let mut n = 41; inc(inout n); n }";
    assert_eq!(exit(src), 42);
    // Passed on from one inout parameter to the next, and to an element.
    let src = "
        fn inc(inout x: Word) { x = x + 1; }
        fn twice(inout x: Word) { inc(inout x); inc(inout x); }
        fn main() -> Word {
            let mut a = [10, 20, 30];
            twice(inout a[1]);
            let mut n = 1;
            twice(inout n);
            a[1] * 100 + n
        }";
    assert_eq!(exit(src), 2203);
}

#[test]
fn float_ops() {
    let src = "fn main() -> Word { if 1.5 * 2.0 == 3.0 { 1 } else { 0 } }";
    assert_eq!(exit(src), 1);
    assert!(compiled(src).assembly.contains("fmul"));
    // Conversions: a Float truncates toward zero.
    let src = "fn main() -> Word { let x = 7 as Float; (x / 2.0) as Word }";
    assert_eq!(exit(src), 3);
    let src = "fn main() -> Word { (-7.9 as Word) }";
    assert_eq!(exit(src), -7);
    // A NaN compares false, except `!=`.
    let src = "
        fn main() -> Word {
            let z = 0.0;
            let n = z / z;
            let mut r = 0;
            if n == n { r += 1; }
            if n != n { r += 10; }
            if n < 1.0 { r += 100; }
            r
        }";
    assert_eq!(exit(src), 10);
}

/// What the float builtins' tests name: a float's word is E × 3^21 + M
/// (isa.md 7.11), built with `builtin::float`.
const FLOAT_WORDS: &str = "
    const P20: Word = 3486784401;
    const P21: Word = 10460353203;
    fn f(e: Word, m: Word) -> Float { builtin::float(e * P21 + m) }
    fn inf() -> Float { f(364, P20) }
    fn nan() -> Float { let z = 0.0; z / z }
";

/// `body`'s value, run with FLOAT_WORDS beside it.
fn float_exit(body: &str) -> i64 {
    exit(&format!("{FLOAT_WORDS} fn main() -> Word {{ {body} }}"))
}

const P20: i64 = 3_486_784_401;
const P21: i64 = 10_460_353_203;
const INF: i64 = 364 * P21 + P20;
/// The sign is the significand's: E stays +364.
const NEG_INF: i64 = 364 * P21 - P20;
/// The default NaN: E = +364, M = 0.
const NAN: i64 = 364 * P21;

#[test]
fn float_trits_are_the_word() {
    assert_eq!(float_exit("builtin::trits(1.0)"), P20);
    assert_eq!(float_exit("builtin::trits(-1.0)"), -P20);
    assert_eq!(float_exit("builtin::trits(inf())"), INF);
    assert_eq!(float_exit("builtin::trits(builtin::float(12345))"), 12345);
    assert_eq!(float_exit("if builtin::float(P20) == 1.0 { 1 } else { 0 }"), 1);
    // Unlike `as`, which converts the value.
    assert_eq!(float_exit("builtin::float(P20) as Word"), 1);
    assert_eq!(float_exit("builtin::trits(1 as Float)"), P20);
    // No instruction: the word is moved, not converted.
    let asm = compiled("fn main() -> Word { builtin::trits(builtin::float(7)) }").assembly;
    assert!(!asm.contains("fcvt"), "{asm}");
}

#[test]
fn float_builtins() {
    assert_eq!(float_exit("builtin::fsqrt(9.0) as Word"), 3);
    assert_eq!(float_exit("builtin::trits(builtin::fsqrt(-1.0))"), NAN);
    assert_eq!(float_exit("builtin::trits(builtin::fsqrt(inf()))"), INF);
    assert_eq!(float_exit("builtin::trits(builtin::fsqrt(0.0))"), 0);
    // fma rounds once: (1 + 3^-20)^2 - (1 + 2 * 3^-20) is 3^-40, which
    // `*` then `-` round away (the product truncates to 1 + 2 * 3^-20).
    let a = "let a = f(0, P20 + 1); let b = f(0, -(P20 + 2));";
    assert_eq!(float_exit(&format!("{a} builtin::trits(builtin::fma(a, a, b))")), -40 * P21 + P20);
    assert_eq!(float_exit(&format!("{a} builtin::trits(a * a + b)")), 0);
    // fmin and fmax ignore one NaN; two give the default NaN.
    assert_eq!(float_exit("builtin::fmin(1.0, 2.0) as Word"), 1);
    assert_eq!(float_exit("builtin::fmax(1.0, 2.0) as Word"), 2);
    assert_eq!(float_exit("builtin::fmin(nan(), 2.0) as Word"), 2);
    assert_eq!(float_exit("builtin::fmin(2.0, nan()) as Word"), 2);
    assert_eq!(float_exit("builtin::fmax(-3.0, nan()) as Word"), -3);
    assert_eq!(float_exit("builtin::fmax(nan(), -3.0) as Word"), -3);
    assert_eq!(float_exit("builtin::trits(builtin::fmax(nan(), f(364, 5)))"), NAN);
    assert_eq!(float_exit("builtin::trits(builtin::fmin(-inf(), 5.0))"), NEG_INF);
}

#[test]
fn fclass_codes() {
    for (x, class) in [
        ("-inf()", -4),
        ("-1.0", -3),
        ("f(-364, -1)", -2),
        ("0.0", 0),
        ("f(-364, 1)", 2),
        ("1.0", 3),
        ("inf()", 4),
        ("nan()", 1),
        ("f(364, 5)", 1),
    ] {
        assert_eq!(float_exit(&format!("builtin::fclass({x})")), class, "{x}");
    }
}

/// fround rounds to nearest and `as Word` truncates toward zero. No
/// float lies exactly half way between words (½ has no finite ternary
/// expansion), so ties toward zero cannot arise; the floats either side
/// of 2.5, M = 2.5 × 3^19 ∓ ½ at E = 1, part the two.
#[test]
fn fround_rounds_to_nearest() {
    for (x, round, truncate) in [
        ("f(1, 2905653667)", 2, 2),
        ("f(1, 2905653668)", 3, 2),
        ("f(1, -2905653667)", -2, -2),
        ("f(1, -2905653668)", -3, -2),
        ("0.6", 1, 0),
        ("-0.6", -1, 0),
        ("0.4", 0, 0),
    ] {
        assert_eq!(float_exit(&format!("builtin::fround({x})")), round, "fround {x}");
        assert_eq!(float_exit(&format!("{x} as Word")), truncate, "{x} as Word");
    }
    // Saturating; a NaN gives 0.
    assert_eq!(float_exit("builtin::fround(inf())"), H27);
    assert_eq!(float_exit("builtin::fround(-inf())"), -H27);
    assert_eq!(float_exit("builtin::fround(f(100, P20))"), H27);
    assert_eq!(float_exit("builtin::fround(nan())"), 0);
}

#[test]
fn slices_of_arrays() {
    let src = "
        fn sum(s: [Word]) -> Word { let mut t = 0; for i in 0..s.len() { t += s[i]; } t }
        fn clear(inout s: [Word]) { for i in 0..s.len() { s[i] = 0; } }
        fn main() -> Word {
            let mut a = [1, 2, 3, 4, 5];
            let v = a[1..4];
            let x = sum(v) + sum(a[..]) * 100;
            clear(inout a[3..]);
            x * 1000 + sum(a[..])
        }";
    assert_eq!(exit(src), (9 + 1500) * 1000 + 6);
    // Out of range ends panic.
    let src = "fn main() -> Word { let a = [1, 2, 3]; let v = a[2..4]; v.len() }";
    assert_eq!(run(src), (1, "panicked: index out of bounds\n".to_string()));
    let src = "fn main() -> Word { let a = [1, 2, 3]; let j = 1; let v = a[2..j]; v.len() }";
    assert_eq!(run(src), (1, "panicked: index out of bounds\n".to_string()));
}

#[test]
fn arrays_of_trytes_and_repeats() {
    let src = "
        fn main() -> Word {
            let mut t: [Tryte; 40] = [0; 40];
            for i in 0..40 { t[i] = (i * 300) as Tryte; }
            let mut b = [false; 3];
            b[1] = true;
            let mut s: Word = 0;
            for i in 0..40 { s += t[i] as Word; }
            if b[1] && !b[0] { s } else { -1 }
        }";
    let want: i64 = (0..40).map(|i| detrytus_core::trits::field(i * 300, 0, 9)).sum();
    assert_eq!(exit(src), want);
}

#[test]
fn matches_on_integers_and_bools() {
    let src = "
        fn digits(n: Word) -> Word {
            match n {
                0 => 0,
                1..=9 | -9..=-1 => 1,
                _ => 2,
            }
        }
        fn b(x: bool) -> Word { match x { true => 1, false => 2 } }
        fn main() -> Word { digits(0) + digits(-5) * 10 + digits(77) * 100 + b(false) * 1000 }";
    assert_eq!(exit(src), 2210);
    // A binding gets the value; a match from an inout place writes through.
    let src = "
        fn bump(inout x: Word) { match x { n => n += 5 } }
        fn main() -> Word { let mut v = 1; bump(inout v); match v { 6 => 100, n => n } }";
    assert_eq!(exit(src), 100);
}

#[test]
fn dwords() {
    let src = "
        fn add(a: DWord, b: DWord) -> DWord { a + b }
        fn main() -> Word {
            let h: DWord = 3812798742493;
            let s = add(h, 1);
            let lo = s as Word;
            let back = (s - 1) == h;
            let p = h * h;
            let big = p > h && -p < h && (p <=> p) == Trit::Zero;
            if back && big { lo } else { 0 }
        }";
    assert_eq!(exit(src), -H27);
}

/// Both words of DWord sums, differences and products, against the host:
/// a carry or borrow each way, none, and products of mixed signs.
#[test]
fn dword_words() {
    let m = 3i128.pow(54);
    let both = |v: i128| {
        let v = (v.rem_euclid(m) + (m - 1) / 2).rem_euclid(m) - (m - 1) / 2;
        let lo = detrytus_core::trits::wrap_wide(v) as i128;
        ((v - lo) / 3i128.pow(27), lo)
    };
    let h = H27 as i128;
    let w = 3i128.pow(27);
    let cases: [(&str, i128, i128); 13] = [
        ("+", h, 1),
        ("+", -h, -1),
        ("+", 5, -3),
        ("+", -5, 3),
        ("+", h, h),
        ("-", -h, 1),
        ("-", 3, 5),
        ("*", h, h),
        ("*", -h, h),
        ("*", 123_456_789, -987_654_321),
        // High words on either side, so each cross term counts.
        ("*", 2 * w + 5, 7),
        ("*", 7, -3 * w + 11),
        ("*", 2 * w - 5, -3 * w + 11),
    ];
    for (op, a, b) in cases {
        let (a, b) = (both(a), both(b));
        let want = match op {
            "+" => both(a.0 * 3i128.pow(27) + a.1 + b.0 * 3i128.pow(27) + b.1),
            "-" => both(a.0 * 3i128.pow(27) + a.1 - b.0 * 3i128.pow(27) - b.1),
            _ => both((a.0 * 3i128.pow(27) + a.1) * (b.0 * 3i128.pow(27) + b.1)),
        };
        // 3^27 is 2 H27 + 1; a DWord is built and read as high * 3^27 + low.
        let src = format!(
            "fn word() -> DWord {{ (3812798742493 as DWord) * 2 + 1 }}
             fn make(hi: Word, lo: Word) -> DWord {{ (hi as DWord) * word() + lo as DWord }}
             fn f(a: DWord, b: DWord) -> DWord {{ a {op} b }}
             fn main() -> Word {{
                 let x = f(make({}, {}), make({}, {}));
                 if x == make({}, {}) {{ x as Word }} else {{ -1 }}
             }}",
            a.0, a.1, b.0, b.1, want.0, want.1
        );
        assert_eq!(exit(&src), want.1 as i64, "{a:?} {op} {b:?} should be {want:?}");
    }
}

#[test]
fn shifts_and_tritwise() {
    let src = "fn f(x: Word, n: Word) -> Word { (x << n) + (x >> n) * 1000 } fn main() -> Word { f(50, 2) }";
    assert_eq!(exit(src), 450 + 6000);
    let src =
        "fn f(a: Word, b: Word) -> Word { (a & b) * 100 + (a | b) } fn main() -> Word { f(8, -6) }";
    assert_eq!(exit(src), -10 * 100 + 12);
    let src = "fn f(t: Tryte, n: Word) -> Tryte { t << n } fn main() -> Word { f(1, 9) as Word + f(4, 8) as Word }";
    assert_eq!(exit(src), detrytus_core::trits::field(4 * 6561, 0, 9));
}

#[test]
fn statics_and_constants() {
    let src = "
        const N: Word = 3;
        const HALF: Float = 0.5;
        static PRIMES: [Word; 4] = [2, 3, 5, 7];
        static mut COUNT: Word = 10;
        fn main() -> Word {
            unsafe { COUNT += PRIMES[N]; }
            let c = unsafe { COUNT };
            if HALF + HALF == 1.0 { c } else { 0 }
        }";
    assert_eq!(exit(src), 17);
}

#[test]
fn many_arguments_go_on_the_stack() {
    let src = "
        fn f(a: Word, b: Word, c: Word, d: Word, e: Word, x: DWord, g: Word, h: Word) -> Word {
            a + b * 2 + c * 3 + d * 4 + e * 5 + (x as Word) * 6 + g * 7 + h * 8
        }
        fn main() -> Word { f(1, 1, 1, 1, 1, 10 as DWord, 100, 1000) }";
    assert_eq!(exit(src), 1 + 2 + 3 + 4 + 5 + 60 + 700 + 8000);
}

#[test]
fn builtins() {
    let src = "
        fn main() -> Word {
            builtin::abs(-5) + builtin::max(3, 9) * 10 + builtin::tex(0t+0-, 0, 2) * 1000
        }";
    // 0t+0- low two trits: 0t0- is -1.
    assert_eq!(exit(src), 5 + 90 - 1000);
    let e = refused("fn main() -> Word { builtin::tex(5, 20, 8) }");
    assert!(e.contains("tex"), "{e}");
    let e = refused("fn main() -> Word { builtin::tlut(1, 2, 9842) }");
    assert!(e.contains("tlut"), "{e}");
}

/// The ISA's limits on builtins' constant arguments are the checker's,
/// so code a normal build does not lower is held to them too: a test
/// function (section 11) and an arm no value reaches.
#[test]
fn builtin_constants_are_checked_where_code_is_not_lowered() {
    let e = refused("#[test] fn t() { let x = builtin::tex(5, 30, 5); } fn main() {}");
    assert!(e.contains("tex") && e.contains("pos 30"), "{e}");
    let e = refused("#[test] fn t() { let x = builtin::tlut(1, 2, -9842); } fn main() {}");
    assert!(e.contains("tlut"), "{e}");
    let e = refused(
        "fn f(b: bool) -> Word { match b { true => 1, false => 2, _ => builtin::tins(0, 1, 26, 2) } }
         fn main() -> Word { f(true) }",
    );
    assert!(e.contains("tins") && e.contains("len 2"), "{e}");
}

#[test]
fn putc_prints() {
    let src = format!("{PUTC} fn main() {{ put('h'); put('i'); }}");
    assert_eq!(run(&src), (0, "hi".to_string()));
}

/// R37 M6: arguments left to right, the right side of `+=` before its
/// target, an index before the write: the order flow.rs lowers in.
#[test]
fn evaluation_order() {
    let src = format!(
        "{PUTC}
        fn log(c: Word, v: Word) -> Word {{ put(c); v }}
        fn pair(a: Word, b: Word) -> Word {{ a * 10 + b }}
        fn next(inout k: Word) -> Word {{ k += 1; k }}
        fn main() -> Word {{
            let p = pair(log('a', 1), log('b', 2));
            let mut a = [0, 0, 0];
            let mut k = 0;
            a[next(inout k)] += next(inout k);
            a[log('i', 0)] = log('v', 5);
            p * 1000 + a[0] * 100 + a[1] * 10 + a[2]
        }}"
    );
    // The value of `+=` (k = 1) is computed first, then the index (k = 2).
    assert_eq!(run(&src), (12_000 + 500 + 1, "abvi".to_string()));
}

/// R36: the whole pipeline runs on a thread with room for an expression
/// as deep as the parser allows (detrytus #164).
#[test]
fn a_deep_expression_compiles() {
    let src = format!("fn main() -> Word {{ {} }}", vec!["1"; 1000].join(" + "));
    assert_eq!(exit(&src), 1000);
}

#[test]
fn warnings_come_out() {
    let out = compiled("fn main() -> Word { match 3 { _ => 1, 4 => 2 } }");
    assert_eq!(out.warnings.len(), 1, "{:?}", out.warnings);
}

#[test]
fn a_program_needs_main() {
    // A file-level error has line 0, which shows as `file: message`, as
    // tc's do.
    let e = with_file("fn f() {}", |p| compile(p)).unwrap_err();
    assert_eq!(e.error.line, 0);
    assert!(e.error.file.ends_with("main.tst"), "{}", e.error.file);
    let shown = e.to_string();
    assert!(shown.ends_with("main.tst: a program needs `fn main()` in its root module"), "{shown}");
}

/// Symbols are module paths joined by `.`, methods under their type's
/// (section 6), and the assembler takes them.
#[test]
fn symbols_follow_module_paths() {
    let root = "mod num;
        struct P { x: Word }
        impl P { fn seven() -> Word { 7 } }
        fn main() -> Word { num::add(2, 3) * 10 + P::seven() + num::COUNT }";
    let num = "pub static COUNT: Word = 100; pub fn add(a: Word, b: Word) -> Word { a + b }";
    let out = with_files(&[("main.tst", root), ("num.tst", num)], |p| compile(p)).unwrap();
    for label in ["\nnum.add:", "\nP.seven:", "\nmain:", "\nnum.COUNT:"] {
        assert!(out.assembly.contains(label), "{label} in\n{}", out.assembly);
    }
    let image = detrytus_asm::assemble(&out.assembly, Some("main.s")).unwrap();
    let mut machine = machine(image);
    assert!(matches!(machine.run(STEPS), Outcome::Exit { code: 157, .. }));
}

// Task 8 review regressions (Granny).

/// tryst.md 4: a negative count shifts the other way, and `>>` on a
/// Tryte gives a Tryte, wrapped into its range. 9841 >> -1 is 9841 << 1,
/// 29,523, wrapped: 9,840. At 0329809 it gives 29,523, a Tryte out of range.
#[test]
fn tryte_shift_right_by_a_negative_count_wraps() {
    let src = "fn f(t: Tryte, n: Word) -> Tryte { t >> n }
               fn main() -> Word { f(9841, -1) as Word }";
    assert_eq!(exit(src), 9841 * 3 - 19683);
    let src = "fn main() -> Word { let mut t: Tryte = 9841; let n: Word = -1; t >>= n; t as Word }";
    assert_eq!(exit(src), 9841 * 3 - 19683);
}

/// A static's repeat of an array literal repeats the whole array: T is
/// [[1, 2], [1, 2], [1, 2]]. At 0329809 the data is 1, 1, 1, 2, 2, 2.
#[test]
fn a_static_repeat_of_an_array_keeps_its_order() {
    let src = "static T: [[Word; 2]; 3] = [[1, 2]; 3];
               fn main() -> Word { T[0][0] * 100 + T[0][1] * 10 + T[2][1] }";
    assert_eq!(exit(src), 122);
}

/// abi.md 2.2/2.3 at an extern call: 7th word at 0(sp), a DWord low then
/// high, split never at a5; DWord result low in a0, high in a1.
#[test]
fn extern_calls_follow_the_abi() {
    let extra = "
        .nocompress
seventh: lw a0, 0(sp)
        ret
high:   mv a0, a1
        ret
dstack: lw a0, 3(sp)
        ret
mk:     li a0, 11
        li a1, 2
        ret
";
    let src = "
        extern fn seventh(a: Word, b: Word, c: Word, d: Word, e: Word, f: Word, g: Word) -> Word;
        extern fn high(d: DWord) -> Word;
        extern fn dstack(a: Word, b: Word, c: Word, d: Word, e: Word, x: DWord) -> Word;
        extern fn mk() -> DWord;
        fn main() -> Word {
            let w: DWord = (5 as DWord) * ((3812798742493 as DWord) * 2 + 1) + 4;
            unsafe {
                seventh(1, 2, 3, 4, 5, 6, 77) + high(w) * 1000 + dstack(0, 0, 0, 0, 0, w) * 100000
                    + if mk() == (2 as DWord) * ((3812798742493 as DWord) * 2 + 1) + 11 { 1 } else { 0 }
            }
        }";
    assert_eq!(run_with(src, extra).0, 77 + 5000 + 500000 + 1);
}

/// A small function is copied into its callers (R38): `num.abs`, a
/// dotted symbol with a label of its own, called twice in `main`, leaves
/// no call to it there, and each copy's label is its own. The arguments
/// are loaded, since a constant one would decide the copy's branch and
/// leave it no label.
#[test]
fn small_functions_are_inlined() {
    let root = "mod num;
        static V: [Word; 2] = [-7, 5];
        fn main() -> Word { num::abs(V[0]) * 100 + num::abs(V[1]) }";
    let num = "pub fn abs(x: Word) -> Word { if x < 0 { -x } else { x } }";
    let out = with_files(&[("main.tst", root), ("num.tst", num)], |p| compile(p)).unwrap();
    let main = out.assembly.split("\nmain:").nth(1).unwrap();
    assert!(!main.contains("call"), "a call remains in main:{main}");
    assert!(main.contains("_1:") && main.contains("_2:"), "two copies in main:{main}");
    let image = detrytus_asm::assemble(&out.assembly, Some("main.s")).unwrap();
    let mut machine = machine(image);
    assert!(matches!(machine.run(STEPS), Outcome::Exit { code: 705, .. }));
}

/// A DWord as `(high, low)` words, wrapped into its range as the machine
/// wraps it, for the host's side of DWord tests.
fn dword(v: i128) -> (i128, i128) {
    let m = 3i128.pow(54);
    let half = (m - 1) / 2;
    let v = (v + half).rem_euclid(m) - half;
    let lo = detrytus_core::trits::wrap_wide(v) as i128;
    ((v - lo) / 3i128.pow(27), lo)
}

/// A program checking `x op y` against `want`, each DWord built from its
/// words; it exits with 1 when they agree.
fn dword_check(op: &str, x: (i128, i128), y: &str, want: (i128, i128)) -> String {
    format!(
        "fn word() -> DWord {{ (3812798742493 as DWord) * 2 + 1 }}
         fn make(hi: Word, lo: Word) -> DWord {{ (hi as DWord) * word() + lo as DWord }}
         fn main() -> Word {{
             let x = make({}, {});
             let r = x {op} {y};
             if r == make({}, {}) {{ 1 }} else {{ -1 }}
         }}",
        x.0, x.1, want.0, want.1
    )
}

/// DWord `/` and `%` (R38): truncation toward zero and the dividend's
/// sign, against the host, at the edges of a word and of a DWord, on
/// the machine's own `div` and on the long path.
#[test]
fn dword_division() {
    let h = H27 as i128;
    let w = 3i128.pow(27);
    let top = (3i128.pow(54) - 1) / 2;
    let values = [
        0,
        1,
        -1,
        7,
        -7,
        h,
        -h,
        h + 1,
        -h - 1,
        w,
        -w,
        5 * w + 4,
        -5 * w + 3,
        w * w / 7,
        top,
        -top,
        top - 1,
        123_456_789_012_345_678,
        -98_765_432_109_876,
    ];
    // One program a dividend, each case numbered: it exits with the
    // number of the first that disagrees, or 0.
    let mut checked = 0;
    for &a in &values {
        let mut cases = Vec::new();
        for &b in &values {
            if b == 0 {
                continue;
            }
            for (op, want) in [("/", a / b), ("%", a % b)] {
                cases.push((op, b, want));
            }
        }
        let mut body = String::new();
        for (k, (op, b, want)) in cases.iter().enumerate() {
            let (b, want) = (dword(*b), dword(*want));
            body.push_str(&format!(
                "if x {op} make({}, {}) != make({}, {}) {{ return {}; }}\n",
                b.0,
                b.1,
                want.0,
                want.1,
                k + 1
            ));
        }
        let src = format!(
            "fn word() -> DWord {{ (3812798742493 as DWord) * 2 + 1 }}
             fn make(hi: Word, lo: Word) -> DWord {{ (hi as DWord) * word() + lo as DWord }}
             fn main() -> Word {{ let x = make({}, {}); {body} 0 }}",
            dword(a).0,
            dword(a).1
        );
        let failed = exit(&src);
        assert!(
            failed == 0,
            "{a} {} {} should be {}",
            cases[failed as usize - 1].0,
            cases[failed as usize - 1].1,
            cases[failed as usize - 1].2
        );
        checked += cases.len();
    }
    assert_eq!(checked, 2 * 19 * 18);
    // A zero divisor traps, with a word's dividend or a wide one.
    for a in [5, top] {
        for op in ["/", "%"] {
            let src = dword_check(op, dword(a), "make(0, 0)", (0, 0));
            let stopped = stop(&src);
            assert!(
                matches!(stopped, Outcome::Unhandled { cause: 10, .. }),
                "{a} {op} 0: {stopped:?}"
            );
        }
    }
}

/// DWord `<<` and `>>` (R38): `x × 3ⁿ` wrapped, and `x / 3ⁿ` rounded to
/// nearest, a negative count the other way and 54 or more giving 0.
#[test]
fn dword_shifts() {
    let h = H27 as i128;
    let w = 3i128.pow(27);
    let top = (3i128.pow(54) - 1) / 2;
    let shift = |x: i128, n: i128| -> i128 {
        if n >= 54 || n <= -54 {
            0
        } else if n >= 0 {
            (0..n).fold(x, |v, _| dword_value(v * 3))
        } else {
            let p = 3i128.pow((-n) as u32);
            // Dropping the low trits: what is left of x past its
            // balanced remainder.
            let low = (x + (p - 1) / 2).rem_euclid(p) - (p - 1) / 2;
            (x - low) / p
        }
    };
    let counts = [0, 1, 2, 26, 27, 28, 53, 54, 100, h, -1, -2, -26, -27, -28, -53, -54, -h];
    // Every case in one program, numbered: it exits with the number of
    // the first that disagrees, or 0. The count goes through a function
    // so that it is not a constant where the shift is made.
    let mut cases = Vec::new();
    for x in [1, -1, 5 * w + 4, -5 * w - 4, h, -h, top, -top, 123_456_789_012_345_678] {
        for n in counts {
            for (op, by) in [("<<", n), (">>", -n)] {
                cases.push((x, op, n, shift(x, by)));
            }
        }
    }
    let mut body = String::new();
    for (k, (x, op, n, want)) in cases.iter().enumerate() {
        let (x, want) = (dword(*x), dword(*want));
        body.push_str(&format!(
            "if make({}, {}) {op} count({n}) != make({}, {}) {{ return {}; }}\n",
            x.0,
            x.1,
            want.0,
            want.1,
            k + 1
        ));
    }
    let src = format!(
        "fn word() -> DWord {{ (3812798742493 as DWord) * 2 + 1 }}
         fn make(hi: Word, lo: Word) -> DWord {{ (hi as DWord) * word() + lo as DWord }}
         fn count(n: Word) -> Word {{ n }}
         fn main() -> Word {{ {body} 0 }}"
    );
    assert_eq!(cases.len(), 9 * 18 * 2);
    let failed = exit(&src);
    if failed != 0 {
        let (x, op, n, want) = cases[failed as usize - 1];
        panic!("{x} {op} {n} should be {want}");
    }
}

/// A DWord as a host value, wrapped into its range.
fn dword_value(v: i128) -> i128 {
    let (hi, lo) = dword(v);
    hi * 3i128.pow(27) + lo
}

/// A DWord literal past a word's range (R39), at the DWord's edges, in a
/// let, an argument, a static and a pattern.
#[test]
fn dword_literals_past_a_word() {
    let src = "
        static TOP: DWord = 29074868501520029845195084;
        fn low(d: DWord) -> Word { d as Word }
        fn main() -> Word {
            let bottom: DWord = -29074868501520029845195084;
            let mut r = 0;
            if TOP + bottom == 0 { r += 1; }
            if TOP + 1 == bottom { r += 10; }
            match low(7625597484987) { 0 => r += 100, _ => {} }
            match TOP - 3812798742493 { 29074868501516217046452591 => r += 1000, _ => {} }
            r
        }";
    assert_eq!(exit(src), 1111);
}

/// A `Trit` match whose arm is past `br3`'s reach (isa.md 7.10) fails to
/// assemble with the match's own place in the Tryst source, not only a
/// line of the generated assembly (final review M3).
#[test]
fn a_far_trit_arm_names_its_match() {
    let arm = "n = n * 3 + 1; ".repeat(4000);
    let src = format!(
        "fn f(t: Trit) -> Word {{
             let mut n = 0;
             match t {{
                 Trit::Neg => {{ {arm} }}
                 Trit::Zero => {{ n = 5; }}
                 Trit::Pos => {{ n = 7; }}
             }}
             n
         }}
         fn main() -> Word {{ f(Trit::Pos) }}"
    );
    let out = compiled(&src);
    let e = detrytus_asm::assemble(&out.assembly, Some("main.s")).unwrap_err().to_string();
    assert!(e.contains("main.tst:3:"), "{e}");
    assert!(e.contains("br3"), "{e}");
    // Within reach the check costs nothing at run time.
    assert_eq!(
        exit(
            "fn f(t: Trit) -> Word { match t { Trit::Neg => 1, Trit::Zero => 2, Trit::Pos => 3 } } fn main() -> Word { f(Trit::Pos) }"
        ),
        3
    );
}

/// A match's warnings reach the caller even when a later check stops
/// the build (final review M4): they come with the error.
#[test]
fn warnings_come_with_a_later_error() {
    let src = "struct Cell { v: Word }
        fn take(sink c: Cell) {}
        fn main() {
            let x: Word = 1;
            match x { _ => {} 1 => {} }
            let c = Cell { v: 1 };
            take(c);
            take(c);
        }";
    let e = with_file(src, |p| compile(p)).unwrap_err();
    assert!(e.error.message.contains("used after it was moved"), "{e}");
    assert_eq!(e.warnings.len(), 1, "{:?}", e.warnings);
    assert!(e.warnings[0].contains(":5: warning:"), "{:?}", e.warnings);
}

/// `[elem; 0]` still evaluates `elem`, once, as Rust does, whatever its
/// type: a scalar, or an aggregate (a repeated value is Copy, so an
/// array) (final review M7).
#[test]
fn a_repeat_of_none_evaluates_its_element() {
    let src = format!(
        "{PUTC}
        fn w(c: Word) -> Word {{ put(c); 1 }}
        fn a(c: Word) -> [Word; 2] {{ put(c); [1, 2] }}
        fn main() -> Word {{
            let x: [Word; 0] = [w('a'); 0];
            let z: [[Word; 2]; 0] = [a('c'); 0];
            let y: [[[Word; 2]; 3]; 0] = [[a('d'); 3]; 0];
            x.len() + z.len() + y.len()
        }}"
    );
    assert_eq!(run(&src), (0, "acd".to_string()));
}

/// A function that returns a view (section 19) gives the address and
/// length of a slice of its `from` argument, read through, and written
/// through when that is `inout`; a view of a view, and a view chosen by
/// a branch, too.
#[test]
fn projections_view_their_argument() {
    let src = "
        struct Run { len: Word, data: [Word; 8] }
        impl Run {
            fn words(self) -> [Word] from self { self.data[0..self.len] }
            fn words_mut(inout self) -> [Word] from self { self.data[0..self.len] }
            fn tail(self) -> [Word] from self {
                let w = self.words();
                if w.len() > 1 { w[1..w.len()] } else { w }
            }
        }
        fn head(s: [Word], n: Word) -> [Word] from s { s[0..n] }
        fn sum(s: [Word]) -> Word {
            let mut t = 0;
            for i in 0..s.len() { t += s[i]; }
            t
        }
        fn bump(inout r: Run) {
            let w = r.words_mut();
            for i in 0..w.len() { w[i] = w[i] * 10; }
        }
        fn main() -> Word {
            let mut r = Run { len: 4, data: [1, 2, 3, 4, 5, 6, 7, 8] };
            let a = sum(r.words());
            bump(inout r);
            let b = sum(r.tail());
            let c = sum(head(r.words(), 2));
            a + b * 1000 + c * 1000000 + r.data[4] * 1000000000
        }";
    assert_eq!(exit(src), 10 + 90 * 1000 + 30 * 1_000_000 + 5 * 1_000_000_000);
}

// --- stage 2: generic code on the machine --------------------------------------

/// The symbols of the functions an image defines, in order, and of
/// those copied into every caller, which are noted where they would be.
fn labels(asm: &str) -> Vec<&str> {
    asm.lines()
        .filter_map(|l| match l.split_once(": copied into every caller, as ") {
            Some((_, sym)) => Some(sym),
            None => l.strip_suffix(':').filter(|l| !l.starts_with(' ')),
        })
        .collect()
}

#[test]
fn a_generic_function_is_one_function_per_type() {
    let src = "
        fn max[T: Ord + Copy](a: T, b: T) -> T { if a < b { b } else { a } }
        fn unused[T](sink x: T) -> T { x }
        fn main() -> Word {
            let a = max(3, 9);
            let b = max[Tryte](-4, -2) as Word;
            let c = max(max(1, 5), 2);
            a * 100 + b * 10 + c
        }";
    assert_eq!(exit(src), 900 - 20 + 5);
    let asm = compiled(src).assembly;
    let syms = labels(&asm);
    assert!(syms.contains(&"max$Word") && syms.contains(&"max$Tryte"), "{syms:?}");
    // One instance per set of type arguments, however often it is used;
    // a generic item no one uses emits nothing.
    assert_eq!(syms.iter().filter(|s| **s == "max$Word").count(), 1, "{syms:?}");
    assert!(!asm.contains("unused"), "{asm}");
}

#[test]
fn a_generic_struct_over_an_array() {
    let src = "
        struct Stack[T] { items: [T; 8], len: Word }
        impl[T: Copy] Stack[T] {
            fn push(inout self, x: T) -> bool {
                if self.len == 8 { return false; }
                self.items[self.len] = x;
                self.len += 1;
                true
            }
            fn pop(inout self) -> Option[T] {
                if self.len == 0 { return None; }
                self.len -= 1;
                Some(self.items[self.len])
            }
        }
        fn main() -> Word {
            let mut w = Stack { items: [0; 8], len: 0 };
            let mut t = Stack { items: [(0 as Tryte, false); 8], len: 0 };
            for i in 0..10 { w.push(i); }
            t.push((7, true));
            t.push((-3, false));
            let mut total = 0;
            while let Some(x) = w.pop() { total += x; }
            let mut odd = 0;
            while let Some((v, flag)) = t.pop() {
                if flag { odd += v as Word * 100; } else { odd += v as Word; }
            }
            total * 10000 + odd
        }";
    // 0 + 1 + ... + 7: the stack holds eight.
    assert_eq!(exit(src), 28 * 10000 + 700 - 3);
}

#[test]
fn tuples_are_returned_built_and_taken_apart() {
    let src = "
        fn split(w: Word) -> (Tryte, Word) { ((w % 100) as Tryte, w / 100) }
        fn divmod(a: Word, b: Word) -> (Word, Word) { (a / b, a % b) }
        fn swap[A, B](sink t: (A, B)) -> (B, A) { let (a, b) = t; (b, a) }
        fn main() -> Word {
            let (lo, hi) = split(12345);
            let s = split(678);
            let (q, r) = divmod(17, 5);
            let t = (q, r > 1);
            let m = match t { (3, true) => t.0 + 1, (_, _) => 0 };
            let u = swap((true, 9 as Tryte));
            lo as Word + hi * 100 + s.0 as Word * 1000000 + m * 100000000 + u.0 as Word * 1000000000
        }";
    assert_eq!(exit(src), 45 + 12300 + 78 * 1_000_000 + 4 * 100_000_000 + 9 * 1_000_000_000);
}

#[test]
fn a_trait_default_method_runs_on_each_type() {
    let src = "
        trait Shape {
            fn area(self) -> Word;
            fn twice(self) -> Word { self.area() * 2 }
        }
        struct Sq { s: Word }
        struct Rect { w: Word, h: Tryte }
        struct Dot { x: Word }
        impl Shape for Sq { fn area(self) -> Word { self.s * self.s } }
        impl Shape for Rect { fn area(self) -> Word { self.w * self.h as Word } }
        impl Shape for Dot {
            fn area(self) -> Word { 0 }
            fn twice(self) -> Word { 7 }
        }
        fn total[S: Shape](s: S) -> Word { s.twice() + Shape::area(s) }
        fn main() -> Word {
            let q = Sq { s: 3 };
            let r = Rect { w: 2, h: 5 };
            let d = Dot { x: 1 };
            q.twice() + r.twice() * 100 + d.twice() * 10000 + total(Sq { s: 2 }) * 1000000
        }";
    assert_eq!(exit(src), 18 + 2000 + 70000 + 12_000_000);
}

#[test]
fn an_associated_function_of_a_parameter() {
    let src = "
        trait Zero { fn origin() -> Self; fn is_zero(self) -> bool; }
        impl Zero for Tryte { fn origin() -> Tryte { 0 } fn is_zero(self) -> bool { self == 0 } }
        struct V { a: Word, b: Word }
        impl Zero for V {
            fn origin() -> V { V { a: 0, b: 0 } }
            fn is_zero(self) -> bool { self.a == 0 && self.b == 0 }
        }
        fn count[T: Zero](sink x: T) -> Word {
            let z = T::origin();
            let mut n = 0;
            if z.is_zero() { n += 1; }
            if x.is_zero() { n += 10; }
            n
        }
        fn main() -> Word { count(3 as Tryte) + count(V { a: 0, b: 0 }) * 100 }";
    assert_eq!(exit(src), 1 + 1100);
}

#[test]
fn endless_instantiation_is_refused() {
    let src = "fn f[T: Copy](x: T) { f((x, x)); }\nfn main() { f(1); }";
    assert_eq!(refused(src), "instantiating f never ends: its type arguments grow each time round");
}

/// A chain of `n` generic functions, each calling the next.
fn chain(n: usize) -> String {
    let mut src = String::new();
    for i in 0..n - 1 {
        src.push_str(&format!("fn f{i}[T](sink x: T) -> T {{ f{}(x) }}\n", i + 1));
    }
    src.push_str(&format!("fn f{}[T](sink x: T) -> T {{ x }}\n", n - 1));
    src.push_str("fn main() -> Word { f0(5) }\n");
    src
}

#[test]
fn instantiation_is_cut_off_below_64_levels() {
    // 64 levels deep is the limit's own depth, and compiles.
    assert_eq!(exit(&chain(64)), 5);
    assert_eq!(refused(&chain(65)), "instantiating f64 goes deeper than 64 levels");
}

#[test]
fn a_temporary_lives_until_its_statement_s_outermost_call_returns() {
    // Ruling V: a view of a temporary passed straight to a call reads the
    // temporary, which no later temporary of the statement overwrites.
    let src = "
        struct K { data: [Word; 4], len: Word }
        impl K { fn words(self) -> [Word] from self { self.data[0..self.len] } }
        fn mk(n: Word) -> K { K { data: [n, n + 1, n + 2, n + 3], len: 4 } }
        fn make_k() -> K { mk(10) }
        fn total(s: [Word]) -> Word {
            let mut t = 0;
            for i in 0..s.len() { t += s[i]; }
            t
        }
        fn two(a: [Word], b: [Word]) -> Word { total(a) * 1000 + total(b) }
        fn main() -> Word { total(make_k().words()) * 1000000 + two(mk(1).words(), mk(50).words()) }";
    assert_eq!(exit(src), 46 * 1_000_000 + 10 * 1000 + 206);
}

// --- instantiation refused, not hung or panicked on ----------------------------

/// The compile error of `src`, or what went wrong instead: a panic, or no
/// answer within `secs` seconds.
fn refusal_within(src: &'static str, secs: u64) -> Result<String, String> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let got =
            std::panic::catch_unwind(|| common::with_file(src, |p| detrytus_tryst::compile(p)));
        let _ = tx.send(match got {
            Err(_) => Err("the compiler panicked".to_string()),
            Ok(Ok(_)) => Err("compiled, but should not have".to_string()),
            Ok(Err(e)) => Ok(e.error.message),
        });
    });
    rx.recv_timeout(Duration::from_secs(secs))
        .unwrap_or_else(|_| Err(format!("no answer in {secs} s")))
}

#[test]
fn endless_instantiation_through_a_trait_impl_is_refused() {
    // The same growing loop as `f[T]` calling `f[(T, T)]`, closed through
    // a trait method that resolves to an impl's method.
    let src = "
        trait Go { fn go(self) -> Word; }
        struct W[T] { x: T }
        impl[T: Copy] Go for W[T] { fn go(self) -> Word { run(W { x: (self.x, self.x) }) } }
        fn run[G: Go](g: G) -> Word { g.go() }
        fn main() -> Word { run(W { x: 1 }) }";
    let got = refusal_within(src, 10);
    assert!(
        matches!(&got, Ok(m) if m.starts_with("instantiating ")
            && m.ends_with(" never ends: its type arguments grow each time round")),
        "{got:?}"
    );
}

#[test]
fn an_instance_larger_than_a_word_counts_is_refused() {
    // Each type as written fits; `[T; 4782969]` at `T = [Word; 1594323]`
    // is 3^28 trytes, past a `Word`, which the checker refuses when it is written out.
    let src = "
        fn wide[T: Copy](x: T) -> Word { let a = [x; 4782969]; 0 }
        fn main() -> Word { let b = [1; 1594323]; wide(b) }";
    let got = refusal_within(src, 10);
    assert!(matches!(&got, Ok(m) if m.contains("larger than a word can count")), "{got:?}");
}

#[test]
fn a_field_of_an_associated_type_is_laid_out_at_the_impl_s_type() {
    // `T::Key` in a field is `[Word; 3]` at `M`: a variant built and
    // matched, and a struct's field read.
    let enum_src = "
        trait Store { type Key; fn key(self) -> Self::Key; }
        #[derive(Copy, Clone)]
        struct M { n: Word }
        impl Store for M { type Key = [Word; 3]; fn key(self) -> [Word; 3] { [self.n, 2, 3] } }
        enum E[T: Store] { A(T::Key), B }
        fn mk[S: Store + Copy](s: S) -> E[S] { E::A(s.key()) }
        fn main() -> Word { match mk(M { n: 5 }) { E::A(k) => k[0] + k[2] * 10, E::B => -1 } }";
    let got = std::panic::catch_unwind(|| common::exit(enum_src));
    assert!(matches!(got, Ok(35)), "{:?}", got.map_err(|_| "panicked"));
    let struct_src = "
        trait Store { type Key; }
        struct M { n: Word }
        impl Store for M { type Key = [Word; 3]; }
        struct H[T: Store] { k: T::Key }
        fn take(h: H[M]) -> Word { h.k[0] }
        fn main() -> Word { 7 }";
    let got = std::panic::catch_unwind(|| common::exit(struct_src));
    assert!(matches!(got, Ok(7)), "{:?}", got.map_err(|_| "panicked"));
}

#[test]
fn a_loop_whose_impl_changes_with_the_type_is_not_refused() {
    // `run` makes `W[Word]` then `W[(Word, Word)]`, whose impl calls
    // nothing: the types grow once, through another impl, and stop.
    let src = "
        trait Go { fn go(self) -> Word; }
        struct W[T] { x: T }
        impl Go for W[Word] { fn go(self) -> Word { run(W { x: (self.x, self.x) }) } }
        impl Go for W[(Word, Word)] { fn go(self) -> Word { self.x.0 * 10 + self.x.1 } }
        fn run[G: Go](g: G) -> Word { g.go() }
        fn main() -> Word { run(W { x: 4 }) }";
    assert_eq!(exit(src), 44);
}

#[test]
fn a_loop_that_grows_one_type_while_another_changes_impl_is_not_refused() {
    // f[Word, W[Word]] -> W's go -> f[(Word, Word), V] -> V's go: finite.
    // At the second f, a hole binds to (h0, h0) before W[h2] meets V.
    let src = "
        trait Go { fn go[A: Copy](self, a: A) -> Word; }
        #[derive(Copy, Clone)]
        struct W[T] { x: T }
        #[derive(Copy, Clone)]
        struct V { n: Word }
        impl[T: Copy] Go for W[T] { fn go[A: Copy](self, a: A) -> Word { f((a, a), V { n: 3 }) + 1 } }
        impl Go for V { fn go[A: Copy](self, a: A) -> Word { self.n * 10 } }
        fn f[A: Copy, B: Go + Copy](a: A, b: B) -> Word { b.go(a) }
        fn main() -> Word { f(1, W { x: 2 }) }";
    assert_eq!(exit(src), 31);
}

// --- methods on primitives (docs/tryst.md section 20) ---------------------------

#[test]
fn the_primitive_methods_example_gives_99() {
    let src = "fn main() -> Word {
        let a: Word = 3812798742493;      // the largest Word
        match a.checked_add(1) {
            Some(_) => 1,
            None => a.wrapping_add(1).abs().min(99).max(-4),
        }
    }";
    assert_eq!(exit(src), 99);
}

/// Each program returns the number of its first check that fails, or 0.
#[test]
fn word_methods_check_wrap_and_compare() {
    let src = "fn main() -> Word {
        let max: Word = 3812798742493;
        let min: Word = -3812798742493;
        let big: Word = 1594323;          // 3^13
        let seven: Word = 7;
        if max.checked_add(1) != None { return 1; }
        if max.checked_add(-1) != Some(3812798742492) { return 2; }
        if min.checked_sub(1) != None { return 3; }
        if min.checked_sub(-1) != Some(-3812798742492) { return 4; }
        if (big * 3).checked_mul(big) != None { return 5; }
        if big.checked_mul(big) != Some(2541865828329) { return 6; }
        if max.checked_mul(-1) != Some(min) { return 7; }
        if seven.checked_div(0) != None { return 8; }
        if seven.checked_div(-2) != Some(seven / -2) { return 9; }
        if seven.checked_rem(0) != None { return 10; }
        if seven.checked_rem(-2) != Some(seven % -2) { return 11; }
        if min.checked_neg() != Some(max) { return 12; }
        if max.wrapping_add(1) != min { return 13; }
        if min.wrapping_sub(1) != max { return 14; }
        if (big * 3).wrapping_mul(big) != 0 { return 15; }
        if seven.wrapping_div(-2) != seven / -2 { return 16; }
        if seven.wrapping_rem(-2) != seven % -2 { return 17; }
        if max.wrapping_neg() != min { return 18; }
        if min.abs() != max || seven.abs() != 7 { return 19; }
        if seven.min(-2) != -2 || seven.max(-2) != 7 { return 20; }
        if seven.signum() != Trit::Pos || min.signum() != Trit::Neg { return 21; }
        if (seven - 7).signum() != Trit::Zero { return 22; }
        0
    }";
    assert_eq!(exit(src), 0);
}

#[test]
fn tryte_methods_check_wrap_and_compare() {
    let src = "fn main() -> Word {
        let max: Tryte = 9841;
        let min: Tryte = -9841;
        let hundred: Tryte = 100;
        if max.checked_add(1) != None { return 1; }
        if max.checked_add(-1) != Some(9840) { return 2; }
        if min.checked_sub(1) != None { return 3; }
        if hundred.checked_mul(hundred) != None { return 4; }
        if (hundred - 1).checked_mul(hundred - 1) != Some(9801) { return 5; }
        if hundred.checked_div(0) != None || hundred.checked_rem(0) != None { return 6; }
        if hundred.checked_div(-7) != Some(hundred / -7) { return 7; }
        if max.checked_neg() != Some(min) { return 8; }
        if max.wrapping_add(1) != min || min.wrapping_sub(1) != max { return 9; }
        if hundred.wrapping_mul(hundred) != (10000 as Tryte) { return 10; }
        if min.abs() != max || hundred.min(-3) != -3 || hundred.max(-3) != 100 { return 11; }
        if min.signum() != Trit::Neg { return 12; }
        0
    }";
    assert_eq!(exit(src), 0);
}

#[test]
fn to_tryte_gives_none_where_the_value_does_not_fit() {
    let src = "fn main() -> Word {
        let fits: Word = 9841;
        if (fits + 1).to_tryte() != None { return 1; }
        if (-fits - 1).to_tryte() != None { return 2; }
        if fits.to_tryte() != Some(9841) { return 3; }
        if (-fits).to_tryte() != Some(-9841) { return 4; }
        match (fits - 41).to_tryte() {
            Some(t) => t as Word,
            None => 5,
        }
    }";
    assert_eq!(exit(src), 9800);
}

#[test]
fn dword_methods_check_wrap_and_compare() {
    let src = "fn main() -> Word {
        let max: DWord = 29074868501520029845195084;
        let w: DWord = 7625597484987;            // 3^27, a high word of 1
        let half: DWord = 3812798742494;         // the least with a high word
        let p50: DWord = 717897987691852588770249;
        if max.checked_add(1) != None { return 1; }
        if max.checked_add(-1) != Some(29074868501520029845195083) { return 2; }
        if (-max).checked_sub(1) != None { return 3; }
        // The low words carry up while the high words carry out, and the
        // two carries cancel: the sum is exactly the largest DWord.
        if (max - (w - 1)).checked_add(w - 1) != Some(max) { return 4; }
        if (half - 1).checked_add(1) != Some(half) { return 5; }
        if max.checked_mul(2) != None { return 6; }
        if p50.checked_mul(81) != None { return 7; }
        if p50.checked_mul(27) != Some(19383245667680019896796723) { return 8; }
        // Both high words non-zero, and the product still fits.
        if half.checked_mul(half) != Some(half * half) { return 9; }
        if (-max).checked_mul(-1) != Some(max) { return 10; }
        if max.checked_div(0) != None || max.checked_rem(0) != None { return 11; }
        if max.checked_div(w) != Some(max / w) || max.checked_rem(w) != Some(max % w) { return 12; }
        if max.checked_neg() != Some(-max) { return 13; }
        if max.wrapping_add(1) != -max || (-max).wrapping_sub(1) != max { return 14; }
        if max.wrapping_mul(2) != max * 2 { return 15; }
        if max.wrapping_neg() != -max { return 16; }
        if (-max).abs() != max || w.abs() != w { return 17; }
        if w.min(-w) != -w || w.max(-w) != w || half.min(w) != half { return 18; }
        if (-w).signum() != Trit::Neg || w.signum() != Trit::Pos { return 19; }
        if (w - w).signum() != Trit::Zero { return 20; }
        0
    }";
    assert_eq!(exit(src), 0);
}

// The memory map (docs/tryst.md section 9).

/// Code that once ran into the stack's reserve, 60,000 trytes of it,
/// builds and runs as one image: nothing is above the program.
#[test]
fn sixty_thousand_trytes_of_code_run_as_one_image() {
    // Each step a function of its own, too big to be copied into main.
    let steps = 1500;
    let mut src = String::new();
    for k in 0..steps {
        src.push_str(&format!(
            "fn step{k}(x: Word, y: Word) -> Word {{
                 let a = x * 3 + y; let b = a - y * 3; let c = b * 7 - x * 6;
                 if c == x {{ x + 1 }} else {{ -1000000 }}
             }}\n"
        ));
    }
    src.push_str("fn main() -> Word { let mut x: Word = 0;\n");
    for k in 0..steps {
        src.push_str(&format!("    x = step{k}(x, {k});\n"));
    }
    src.push_str("    x }\n");
    let image = within(120, {
        let src = src.clone();
        move || image(&src)
    })
    .expect("built in time");
    let code = image.labels["tryst$entry"] - image.labels["_start"];
    assert!(code >= 60_000, "only {code} trytes of code");
    assert_eq!(within(120, move || exit(&src)), Ok(steps));
}

/// Recursion with no end runs the stack down into the boot page, which
/// refuses the store: the machine stops with an access fault there, not
/// after writing over data or code.
#[test]
fn a_stack_overflow_stops_at_the_boot_page() {
    let src = "
        fn down(n: Word) -> Word { if n == -1 { 0 } else { down(n + 1) + 1 } }
        fn main() -> Word { down(0) }";
    let stopped = within(120, move || load(src).0.run(50_000_000)).expect("stopped in time");
    let Outcome::Unhandled { cause, tval, .. } = stopped else { panic!("not a trap: {stopped:?}") };
    // Cause +3: an access fault, a store into the read-only boot page.
    assert_eq!(cause, 3, "{stopped:?}");
    assert!((-9841..=9841).contains(&tval), "the fault is not in the boot page: {stopped:?}");
}

/// A machine with less RAM than the program needs loads only the boot
/// page of it, whose code says how many pages the program needs and
/// stops with status 1. One more page, and it runs.
#[test]
fn too_little_ram_is_named_before_the_program_runs() {
    let src = "fn main() -> Word { 42 }";
    let need = pages_needed(&image(src));
    // The stack's 243 pages, then this small program on the next.
    assert_eq!(need, 244);
    let mut small = machine_of(243, image(src));
    assert!(matches!(small.run(STEPS), Outcome::Exit { code: 1, .. }));
    assert_eq!(small.bus.console.text(), "this program needs 244 pages of RAM\n");
    let mut enough = machine_of(244, image(src));
    assert!(matches!(enough.run(STEPS), Outcome::Exit { code: 42, .. }));
    assert_eq!(enough.bus.console.text(), "");
}

/// The need counts the statics of zeros under the program, which the
/// image does not hold.
#[test]
fn the_ram_needed_counts_the_statics_of_zeros() {
    let src = "static mut BIG: [Word; 100000] = [0; 100000];
               fn main() -> Word { unsafe { BIG[99999] = 3; BIG[99999] } }";
    let need = pages_needed(&image(src));
    // 300,000 trytes of statics take 16 pages past the stack's.
    assert!(need > 243 + 15, "{need}");
    let mut small = machine_of(need - 1, image(src));
    assert!(matches!(small.run(STEPS), Outcome::Exit { code: 1, .. }));
    assert_eq!(small.bus.console.text(), format!("this program needs {need} pages of RAM\n"));
    assert!(matches!(machine_of(need, image(src)).run(STEPS), Outcome::Exit { code: 3, .. }));
}
