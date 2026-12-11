//! Caller and callee agree on every argument slot and on every return
//! (#123, Granny's review of Task 3a). The slot fuzz of slots.rs, with
//! each callee returning its checksum in one of several shapes (wide,
//! word, unsigned, -9 or a word at the edge on one path, wide on one
//! path, undef on a path never taken), called directly, through a
//! forwarder and through a recursive forwarder, and each result used in
//! one of several ways (compared, truncated, its high half read, stored
//! and loaded, passed on, zext and sext to i128, selected, in a phi,
//! compared unsigned and signed, added to, or dropped).

use std::fmt::Write as _;
use std::path::Path;

use detrytus_core::{Machine, Outcome};

const WORD_MAX: i64 = 3_812_798_742_493;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn range(&mut self, lo: i64, hi: i64) -> i64 {
        lo + (self.next() % ((hi - lo) as u64 + 1)) as i64
    }
}

#[derive(Clone, Copy, PartialEq)]
enum P {
    I64,
    I32,
    I128,
    #[allow(dead_code)]
    Ptr,
    Pair,
}

impl P {
    fn ty(self) -> &'static str {
        match self {
            P::I64 => "i64",
            P::I32 => "i32",
            P::I128 => "i128",
            P::Ptr => "ptr",
            P::Pair => "{ i64, i32 }",
        }
    }
}

/// One argument: the IR text of its value, the instructions that make
/// it (in `main`), and its contribution to the checksum.
struct Arg {
    pre: String,
    val: String,
    sum: i64,
}

struct Gen {
    rng: Rng,
    globals: String,
    n: usize,
}

impl Gen {
    fn fresh(&mut self) -> usize {
        self.n += 1;
        self.n
    }

    fn i64_arg(&mut self) -> Arg {
        let k = self.fresh();
        match self.rng.below(7) {
            // A small unsigned constant.
            0 => {
                let v = self.rng.range(0, 1000);
                Arg { pre: String::new(), val: v.to_string(), sum: v }
            }
            // A negative word constant.
            1 => {
                let v = self.rng.range(-4_000_000_000, -1);
                Arg { pre: String::new(), val: v.to_string(), sum: v }
            }
            // A constant at the edge of the word range.
            2 => {
                let v = if self.rng.below(2) == 0 { WORD_MAX } else { -WORD_MAX };
                Arg { pre: String::new(), val: v.to_string(), sum: v }
            }
            // A wide constant, past the word range.
            3 => {
                let v = self.rng.range(WORD_MAX + 1, i64::MAX / 2)
                    * if self.rng.below(2) == 0 { 1 } else { -1 };
                Arg { pre: String::new(), val: v.to_string(), sum: v }
            }
            // A load of anything.
            4 => {
                let v = self.rng.next() as i64;
                writeln!(self.globals, "@g{k} = global i64 {v}, align 4").unwrap();
                Arg {
                    pre: format!("  %v{k} = load i64, ptr @g{k}, align 4\n"),
                    val: format!("%v{k}"),
                    sum: v,
                }
            }
            // A sext of an i32 that went through a call: a word.
            5 => {
                let v = self.rng.range(i32::MIN as i64, i32::MAX as i64);
                Arg {
                    pre: format!(
                        "  %x{k} = call i32 @id32(i32 {v})\n  %v{k} = sext i32 %x{k} to i64\n"
                    ),
                    val: format!("%v{k}"),
                    sum: v,
                }
            }
            // A zext of one: unsigned.
            _ => {
                let v = self.rng.range(i32::MIN as i64, i32::MAX as i64);
                Arg {
                    pre: format!(
                        "  %x{k} = call i32 @id32(i32 {v})\n  %v{k} = zext i32 %x{k} to i64\n"
                    ),
                    val: format!("%v{k}"),
                    sum: v as i32 as u32 as i64,
                }
            }
        }
    }

    fn arg(&mut self, p: P) -> Arg {
        match p {
            P::I64 => self.i64_arg(),
            P::I32 => {
                let v = self.rng.next() as i32;
                Arg { pre: String::new(), val: v.to_string(), sum: v as i64 }
            }
            P::I128 => {
                let v = ((self.rng.next() as u128) << 64 | self.rng.next() as u128) as i128;
                let sum = (v as i64).wrapping_add(((v as u128) >> 64) as u64 as i64);
                Arg { pre: String::new(), val: v.to_string(), sum }
            }
            P::Ptr => {
                let k = self.fresh();
                let v = self.rng.next() as i32;
                writeln!(self.globals, "@p{k} = global i32 {v}, align 4").unwrap();
                Arg { pre: String::new(), val: format!("@p{k}"), sum: v as i64 }
            }
            P::Pair => {
                let a = self.i64_arg();
                let k = self.fresh();
                let b = self.rng.next() as i32;
                Arg {
                    pre: format!(
                        "{}  %s{k} = insertvalue {{ i64, i32 }} undef, i64 {}, 0\n\
                         \x20 %t{k} = insertvalue {{ i64, i32 }} %s{k}, i32 {b}, 1\n",
                        a.pre, a.val
                    ),
                    val: format!("%t{k}"),
                    sum: a.sum.wrapping_add(b as i64),
                }
            }
        }
    }
}

/// How a callee returns its checksum `acc`: what it returns, as IR
/// appended after `acc` is made, and the value the caller should see.
#[derive(Clone, Copy, Debug)]
enum Ret {
    Wide,
    Sext,
    Zext,
    NegOrSext,
    EdgeOrSext,
    WideOnOnePath,
    WideOnTheLastPath,
    UndefNeverTaken,
}

const RETS: [Ret; 8] = [
    Ret::Wide,
    Ret::Sext,
    Ret::Zext,
    Ret::NegOrSext,
    Ret::EdgeOrSext,
    Ret::WideOnOnePath,
    Ret::WideOnTheLastPath,
    Ret::UndefNeverTaken,
];

/// What a callee of shape `r` returns for the checksum `sum`, and a
/// value of `acc` that the undef path tests for (never `sum`).
fn expect(r: Ret, sum: i64) -> i64 {
    let sx = sum as i32 as i64;
    match r {
        Ret::Wide => sum,
        Ret::Sext | Ret::UndefNeverTaken => sx,
        Ret::Zext => sum as i32 as u32 as i64,
        Ret::NegOrSext => {
            if sum < 0 {
                -9
            } else {
                sx
            }
        }
        Ret::EdgeOrSext => {
            if sum & 1 == 1 {
                if sum & 2 == 2 { WORD_MAX } else { -WORD_MAX }
            } else {
                sx
            }
        }
        Ret::WideOnOnePath | Ret::WideOnTheLastPath => {
            if sum & 1 == 1 {
                sum
            } else {
                sx
            }
        }
    }
}

/// The body of a function with parameters `ps` that makes the sum of
/// `(k + 1) * part_k` over its parameters, wrapping, and returns it in
/// the shape `r`. `never` is a value the sum never has at any call.
fn callee(name: &str, ps: &[P], r: Ret, never: i64) -> String {
    let params: Vec<String> =
        ps.iter().enumerate().map(|(k, p)| format!("{} %p{k}", p.ty())).collect();
    let mut s = format!("define internal i64 @{name}({}) noinline {{\nstart:\n", params.join(", "));
    let mut acc = "0".to_string();
    for (k, p) in ps.iter().enumerate() {
        let part = match p {
            P::I64 => format!("%p{k}"),
            P::I32 => {
                writeln!(s, "  %c{k} = sext i32 %p{k} to i64").unwrap();
                format!("%c{k}")
            }
            P::I128 => {
                writeln!(s, "  %lo{k} = trunc i128 %p{k} to i64").unwrap();
                writeln!(s, "  %sh{k} = lshr i128 %p{k}, 64").unwrap();
                writeln!(s, "  %hi{k} = trunc i128 %sh{k} to i64").unwrap();
                writeln!(s, "  %c{k} = add i64 %lo{k}, %hi{k}").unwrap();
                format!("%c{k}")
            }
            P::Ptr => {
                writeln!(s, "  %l{k} = load i32, ptr %p{k}, align 4").unwrap();
                writeln!(s, "  %c{k} = sext i32 %l{k} to i64").unwrap();
                format!("%c{k}")
            }
            P::Pair => {
                writeln!(s, "  %a{k} = extractvalue {{ i64, i32 }} %p{k}, 0").unwrap();
                writeln!(s, "  %b{k} = extractvalue {{ i64, i32 }} %p{k}, 1").unwrap();
                writeln!(s, "  %e{k} = sext i32 %b{k} to i64").unwrap();
                writeln!(s, "  %c{k} = add i64 %a{k}, %e{k}").unwrap();
                format!("%c{k}")
            }
        };
        writeln!(s, "  %m{k} = mul i64 {part}, {}", k + 1).unwrap();
        writeln!(s, "  %acc{k} = add i64 {acc}, %m{k}").unwrap();
        acc = format!("%acc{k}");
    }
    writeln!(s, "  %t = trunc i64 {acc} to i32\n  %sx = sext i32 %t to i64").unwrap();
    match r {
        Ret::Wide => writeln!(s, "  ret i64 {acc}").unwrap(),
        Ret::Sext => writeln!(s, "  ret i64 %sx").unwrap(),
        Ret::Zext => writeln!(s, "  %zx = zext i32 %t to i64\n  ret i64 %zx").unwrap(),
        Ret::NegOrSext => writeln!(
            s,
            "  %neg = icmp slt i64 {acc}, 0\n  %v = select i1 %neg, i64 -9, i64 %sx\n  ret i64 %v"
        )
        .unwrap(),
        Ret::EdgeOrSext => writeln!(
            s,
            "  %b0 = and i64 {acc}, 1\n  %odd = icmp ne i64 %b0, 0\n  br i1 %odd, label %edge, label %plain\n\
             edge:\n  %b1 = and i64 {acc}, 2\n  %up = icmp ne i64 %b1, 0\n  br i1 %up, label %top, label %bot\n\
             top:\n  ret i64 {WORD_MAX}\nbot:\n  ret i64 -{WORD_MAX}\nplain:\n  ret i64 %sx"
        )
        .unwrap(),
        Ret::WideOnOnePath => writeln!(
            s,
            "  %b0 = and i64 {acc}, 1\n  %odd = icmp ne i64 %b0, 0\n  br i1 %odd, label %wide, label %plain\n\
             wide:\n  ret i64 {acc}\nplain:\n  ret i64 %sx"
        )
        .unwrap(),
        // The same, with the word's `ret` first in the text.
        Ret::WideOnTheLastPath => writeln!(
            s,
            "  %b0 = and i64 {acc}, 1\n  %odd = icmp ne i64 %b0, 0\n  br i1 %odd, label %wide, label %plain\n\
             plain:\n  ret i64 %sx\nwide:\n  ret i64 {acc}"
        )
        .unwrap(),
        Ret::UndefNeverTaken => writeln!(
            s,
            "  %no = icmp eq i64 {acc}, {never}\n  br i1 %no, label %u, label %plain\n\
             u:\n  ret i64 undef\nplain:\n  ret i64 %sx"
        )
        .unwrap(),
    }
    writeln!(s, "}}").unwrap();
    s
}

fn param_list(ps: &[P]) -> (String, String) {
    let params: Vec<String> =
        ps.iter().enumerate().map(|(k, p)| format!("{} %p{k}", p.ty())).collect();
    (params.join(", "), params.join(", "))
}

/// A wrapper with the same parameters that passes them on to `to` and
/// returns what it returns.
fn forwarder(name: &str, to: &str, ps: &[P]) -> String {
    let (params, args) = param_list(ps);
    format!(
        "define internal i64 @{name}({params}) noinline {{\nstart:\n  %r = call i64 @{to}({args})\n  ret i64 %r\n}}\n"
    )
}

/// A recursive wrapper: `depth` calls of itself, then `to`, each
/// returning what the next returns.
fn recursive(name: &str, to: &str, ps: &[P]) -> String {
    let (params, args) = param_list(ps);
    format!(
        "define internal i64 @{name}(i32 %d, {params}) noinline {{\nstart:\n\
         \x20 %z = icmp eq i32 %d, 0\n  br i1 %z, label %base, label %more\n\
         base:\n  %b = call i64 @{to}({args})\n  ret i64 %b\n\
         more:\n  %e = sub i32 %d, 1\n  %m = call i64 @{name}(i32 %e, {args})\n  ret i64 %m\n}}\n"
    )
}

/// The other input of a join with a call result: 77, or a load of a
/// wide value made in `main`.
fn other_input(g: &mut Gen, main: &mut String, site: usize) -> String {
    if g.rng.below(2) == 0 {
        return "77".into();
    }
    let k = g.fresh();
    let v = g.rng.next() as i64;
    writeln!(g.globals, "@o{k} = global i64 {v}, align 4").unwrap();
    writeln!(main, "  %o{site} = load i64, ptr @o{k}, align 4").unwrap();
    format!("%o{site}")
}

/// The checks of one call's result `r` against `want`, adding a failure
/// count to `bad`. Returns the new name of the count.
fn consume(g: &mut Gen, main: &mut String, site: usize, r: &str, want: i64, bad: &str) -> String {
    let mut fails: Vec<String> = Vec::new();
    let mut cmp = |main: &mut String, name: String, text: String| {
        writeln!(main, "  %{name} = {text}").unwrap();
        fails.push(name);
    };
    match g.rng.below(11) {
        0 => cmp(main, format!("f{site}a"), format!("icmp ne i64 {r}, {want}")),
        1 => {
            writeln!(main, "  %lo{site} = trunc i64 {r} to i32").unwrap();
            writeln!(main, "  %sh{site} = lshr i64 {r}, 32").unwrap();
            writeln!(main, "  %hi{site} = trunc i64 %sh{site} to i32").unwrap();
            cmp(main, format!("f{site}a"), format!("icmp ne i32 %lo{site}, {}", want as i32));
            cmp(
                main,
                format!("f{site}b"),
                format!("icmp ne i32 %hi{site}, {}", (want >> 32) as i32),
            );
        }
        2 => {
            let k = g.fresh();
            writeln!(g.globals, "@s{k} = global i64 0, align 4").unwrap();
            writeln!(main, "  store i64 {r}, ptr @s{k}, align 4").unwrap();
            writeln!(main, "  %ld{site} = load i64, ptr @s{k}, align 4").unwrap();
            cmp(main, format!("f{site}a"), format!("icmp ne i64 %ld{site}, {want}"));
        }
        3 => {
            writeln!(main, "  %sk{site} = call i64 @sink(i64 {r})").unwrap();
            cmp(
                main,
                format!("f{site}a"),
                format!("icmp ne i64 %sk{site}, {}", want ^ 0x5_0000_0003),
            );
        }
        4 => {
            writeln!(main, "  %zx{site} = zext i64 {r} to i128").unwrap();
            writeln!(main, "  %sx{site} = sext i64 {r} to i128").unwrap();
            cmp(
                main,
                format!("f{site}a"),
                format!("icmp ne i128 %zx{site}, {}", want as u64 as i128),
            );
            cmp(main, format!("f{site}b"), format!("icmp ne i128 %sx{site}, {}", want as i128));
        }
        5 => {
            writeln!(main, "  %one{site} = call i32 @id32(i32 1)").unwrap();
            writeln!(main, "  %c{site} = icmp ne i32 %one{site}, 0").unwrap();
            // The other input is unsigned, or a load of anything, so
            // the select is a word, or limbs and the result is split.
            let other = other_input(g, main, site);
            writeln!(main, "  %se{site} = select i1 %c{site}, i64 {r}, i64 {other}").unwrap();
            cmp(main, format!("f{site}a"), format!("icmp ne i64 %se{site}, {want}"));
        }
        6 => {
            writeln!(main, "  %one{site} = call i32 @id32(i32 1)").unwrap();
            writeln!(main, "  %c{site} = icmp ne i32 %one{site}, 0").unwrap();
            let other = other_input(g, main, site);
            writeln!(main, "  br i1 %c{site}, label %pa{site}, label %pb{site}").unwrap();
            writeln!(main, "pa{site}:\n  br label %pj{site}").unwrap();
            writeln!(main, "pb{site}:\n  br label %pj{site}").unwrap();
            writeln!(main, "pj{site}:").unwrap();
            writeln!(main, "  %ph{site} = phi i64 [ {r}, %pa{site} ], [ {other}, %pb{site} ]")
                .unwrap();
            cmp(main, format!("f{site}a"), format!("icmp ne i64 %ph{site}, {want}"));
        }
        7 => {
            // Unsigned and signed order against `want`: r <=u want and
            // not r <u want; the same signed.
            cmp(main, format!("f{site}a"), format!("icmp ult i64 {r}, {want}"));
            cmp(main, format!("f{site}b"), format!("icmp ugt i64 {r}, {want}"));
            cmp(main, format!("f{site}c"), format!("icmp slt i64 {r}, {want}"));
            cmp(main, format!("f{site}d"), format!("icmp sgt i64 {r}, {want}"));
        }
        8 => {
            writeln!(main, "  %ad{site} = add i64 {r}, 1").unwrap();
            cmp(
                main,
                format!("f{site}a"),
                format!("icmp ne i64 %ad{site}, {}", want.wrapping_add(1)),
            );
        }
        9 => {
            // Unsigned order against a value one above and one below.
            let up = want.wrapping_add(1);
            let down = want.wrapping_sub(1);
            if want != -1 {
                cmp(main, format!("f{site}a"), format!("icmp uge i64 {r}, {up}"));
            }
            if want != 0 {
                cmp(main, format!("f{site}b"), format!("icmp ule i64 {r}, {down}"));
            }
            cmp(main, format!("f{site}c"), format!("icmp ne i64 {r}, {want}"));
        }
        _ => {
            writeln!(main, "  %d{site} = sdiv i64 {r}, 1").unwrap();
            cmp(main, format!("f{site}a"), format!("icmp ne i64 %d{site}, {want}"));
        }
    }
    let mut bad = bad.to_string();
    for (j, f) in fails.iter().enumerate() {
        writeln!(main, "  %z{site}_{j} = zext i1 %{f} to i32").unwrap();
        writeln!(main, "  %bad{site}_{j} = add i32 {bad}, %z{site}_{j}").unwrap();
        bad = format!("%bad{site}_{j}");
    }
    bad
}

fn program(seed: u64) -> String {
    let mut g = Gen {
        rng: Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1),
        globals: String::new(),
        n: 0,
    };
    let mut funcs = String::new();
    let mut main = String::from("define i32 @main(i32 %argc, ptr %argv) {\nstart:\n");
    let mut bad = "0".to_string();
    let nf = 1 + g.rng.below(3) as usize;
    let mut site = 0;
    // Each function's calls first, so that `never` can avoid every sum.
    for f in 0..nf {
        let np = 1 + g.rng.below(10) as usize;
        let ps: Vec<P> = (0..np)
            .map(|_| match g.rng.below(10) {
                0..=6 => P::I64,
                7 => P::I32,
                8 => P::I128,
                _ => P::Pair,
            })
            .collect();
        let r = RETS[g.rng.below(RETS.len() as u64) as usize];
        let calls = 1 + g.rng.below(3);
        let mut sites = Vec::new();
        let mut sums = Vec::new();
        for _ in 0..calls {
            let mut sum = 0i64;
            let mut pre = String::new();
            let mut args = Vec::new();
            for (k, p) in ps.iter().enumerate() {
                let a = g.arg(*p);
                pre += &a.pre;
                sum = sum.wrapping_add(a.sum.wrapping_mul(k as i64 + 1));
                args.push(format!("{} {}", p.ty(), a.val));
            }
            sums.push(sum);
            sites.push((pre, args.join(", ")));
        }
        let mut never = 1_234_567i64;
        while sums.contains(&never) {
            never += 1;
        }
        funcs += &callee(&format!("f{f}"), &ps, r, never);
        funcs += &forwarder(&format!("w{f}"), &format!("f{f}"), &ps);
        funcs += &recursive(&format!("q{f}"), &format!("f{f}"), &ps);
        for ((pre, args), sum) in sites.into_iter().zip(sums) {
            main += &pre;
            let want = expect(r, sum);
            site += 1;
            let call = match g.rng.below(3) {
                0 => format!("call i64 @f{f}({args})"),
                1 => format!("call i64 @w{f}({args})"),
                _ => {
                    writeln!(main, "  %dep{site} = call i32 @id32(i32 {})", g.rng.below(4))
                        .unwrap();
                    format!("call i64 @q{f}(i32 %dep{site}, {args})")
                }
            };
            if g.rng.below(6) == 0 {
                // A call whose result is dropped, then the same call kept.
                writeln!(main, "  {call}").unwrap();
            }
            writeln!(main, "  %r{site} = {call}").unwrap();
            bad = consume(&mut g, &mut main, site, &format!("%r{site}"), want, &bad);
        }
    }
    writeln!(main, "  ret i32 {bad}\n}}").unwrap();
    format!(
        "{}define i32 @id32(i32 %v) noinline {{\nstart:\n  ret i32 %v\n}}\n\
         define internal i64 @sink(i64 %v) noinline {{\nstart:\n  %x = xor i64 %v, {}\n  ret i64 %x\n}}\n\
         {funcs}{main}",
        g.globals, 0x5_0000_0003i64
    )
}

fn execute(src: &str) -> i64 {
    let bare = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ll/bare.s");
    let out = detrytus_tc::ll::translate_text(src, &[bare.display().to_string()])
        .unwrap_or_else(|e| panic!("does not translate: {e}\n{src}"));
    let image = detrytus_asm::assemble(&out.assembly, Some("input.s"))
        .unwrap_or_else(|e| panic!("does not assemble: {e}\n{}", out.assembly));
    let mut machine = Machine::with_harts(10, 1, 1);
    for (addr, tryte) in image.trytes {
        machine.bus.poke(addr, tryte);
    }
    match machine.run(5_000_000) {
        Outcome::Exit { code, .. } => code,
        other => panic!("{other:?}\n{src}\n{}", out.assembly),
    }
}

#[test]
fn returns_agree_on_every_shape_and_use() {
    let iters: u64 = std::env::var("T3_ITERS").ok().and_then(|s| s.parse().ok()).unwrap_or(6);
    if let Ok(s) = std::env::var("T3_DUMP") {
        println!("{}", program(s.parse().unwrap()));
        return;
    }
    for seed in 0..iters {
        let src = program(seed);
        let bad = execute(&src);
        assert_eq!(bad, 0, "seed {seed}: {bad} check(s) failed\n{src}");
    }
}
