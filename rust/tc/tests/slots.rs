//! Caller and callee agree on every argument slot (#123, from Granny's
//! review of the word parameters). Random local functions with mixed i64 (word, unsigned, wide),
//! i32, i128, ptr and struct parameters, called directly from `main`
//! and through a forwarding wrapper, each checked against a checksum
//! computed here. Every argument is a value whose low and high parts
//! differ, so a slot read from the wrong place shows.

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

/// The body of a function with parameters `ps` that returns the sum of
/// `(k + 1) * part_k` over its parameters, wrapping.
fn callee(name: &str, ps: &[P]) -> String {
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
    writeln!(s, "  ret i64 {acc}\n}}").unwrap();
    s
}

/// A wrapper with the same parameters that passes them on to `to`.
fn forwarder(name: &str, to: &str, ps: &[P]) -> String {
    let params: Vec<String> =
        ps.iter().enumerate().map(|(k, p)| format!("{} %p{k}", p.ty())).collect();
    let args: Vec<String> =
        ps.iter().enumerate().map(|(k, p)| format!("{} %p{k}", p.ty())).collect();
    format!(
        "define internal i64 @{name}({}) noinline {{\nstart:\n  %r = call i64 @{to}({})\n  ret i64 %r\n}}\n",
        params.join(", "),
        args.join(", ")
    )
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
    for f in 0..nf {
        let np = 1 + g.rng.below(12) as usize;
        let ps: Vec<P> = (0..np)
            .map(|_| match g.rng.below(10) {
                0..=5 => P::I64,
                6 => P::I32,
                7 => P::I128,
                8 => P::Ptr,
                _ => P::Pair,
            })
            .collect();
        funcs += &callee(&format!("f{f}"), &ps);
        funcs += &forwarder(&format!("w{f}"), &format!("f{f}"), &ps);
        let calls = 1 + g.rng.below(3);
        for _ in 0..calls {
            let target = if g.rng.below(2) == 0 { format!("f{f}") } else { format!("w{f}") };
            let mut want = 0i64;
            let mut args = Vec::new();
            for (k, p) in ps.iter().enumerate() {
                let a = g.arg(*p);
                main += &a.pre;
                want = want.wrapping_add(a.sum.wrapping_mul(k as i64 + 1));
                args.push(format!("{} {}", p.ty(), a.val));
            }
            site += 1;
            writeln!(main, "  %r{site} = call i64 @{target}({})", args.join(", ")).unwrap();
            writeln!(main, "  %ok{site} = icmp ne i64 %r{site}, {want}").unwrap();
            writeln!(main, "  %z{site} = zext i1 %ok{site} to i32").unwrap();
            writeln!(main, "  %bad{site} = add i32 {bad}, %z{site}").unwrap();
            bad = format!("%bad{site}");
        }
    }
    writeln!(main, "  ret i32 {bad}\n}}").unwrap();
    format!(
        "{}define i32 @id32(i32 %v) noinline {{\nstart:\n  ret i32 %v\n}}\n{funcs}{main}",
        g.globals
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
fn mixed_arguments_agree_on_every_slot() {
    let iters: u64 = std::env::var("T2_ITERS").ok().and_then(|s| s.parse().ok()).unwrap_or(6);
    if let Ok(s) = std::env::var("T2_DUMP") {
        println!("{}", program(s.parse().unwrap()));
        return;
    }
    for seed in 0..iters {
        let src = program(seed);
        let bad = execute(&src);
        assert_eq!(bad, 0, "seed {seed}: {bad} call(s) gave the wrong sum\n{src}");
    }
}
