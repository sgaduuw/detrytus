//! `detrytus ll`: Rust programs (tests/ll/*.rs), as rustc's LLVM IR
//! (tests/ll/*.ll, rebuilt by tests/ll/regenerate.sh), translated, run
//! on the bare machine with tests/ll/bare.s, and checked; and IR the
//! translator must refuse.

use std::path::Path;

use detrytus_core::{Machine, Outcome, isa};

fn run(name: &str) -> (i64, String) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ll");
    let ll = dir.join(format!("{name}.ll"));
    let bare = dir.join("bare.s").display().to_string();
    let out = detrytus_tc::ll::translate(&[&ll], &[bare])
        .unwrap_or_else(|e| panic!("does not translate: {e}"));
    execute(name, out)
}

/// IR written out in a test, run as `run` runs a program.
fn run_text(src: &str) -> (i64, String) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ll");
    let bare = dir.join("bare.s").display().to_string();
    let out = detrytus_tc::ll::translate_text(src, &[bare])
        .unwrap_or_else(|e| panic!("does not translate: {e}"));
    execute("input", out)
}

fn execute(name: &str, out: detrytus_tc::Output) -> (i64, String) {
    execute_on(name, out, 1)
}

/// `execute` on a machine with `harts` harts, only the first running.
fn execute_on(name: &str, out: detrytus_tc::Output, harts: i64) -> (i64, String) {
    let mut machine = load(name, &out, harts);
    match machine.run(5_000_000) {
        Outcome::Exit { code, .. } => (code, machine.bus.console.text()),
        other => panic!("{other:?}\n{}", out.assembly),
    }
}

/// A machine with `harts` harts and the translated program in memory.
fn load(name: &str, out: &detrytus_tc::Output, harts: i64) -> Machine {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ll");
    let shown = dir.join(format!("{name}.s")).display().to_string();
    let image = detrytus_asm::assemble(&out.assembly, Some(&shown))
        .unwrap_or_else(|e| panic!("does not assemble: {e}\n{}", out.assembly));
    let mut machine = Machine::with_harts(10, 1, harts);
    for (addr, tryte) in image.trytes {
        machine.bus.poke(addr, tryte);
    }
    machine
}

/// The instruction a run stopped at with a division by zero: bare.s has
/// no trap handler, and tval is the instruction (isa.md 7.1, cause +10).
fn division_trap(out: &detrytus_tc::Output) -> &'static str {
    match load("input", out, 1).run(5_000_000) {
        Outcome::Unhandled { cause: isa::DIVISION_BY_ZERO, tval, .. } => {
            isa::decode(tval).expect("tval is an instruction").op.name
        }
        other => panic!("{other:?}\n{}", out.assembly),
    }
}

/// IR for a program with a static array of `n` bytes that uses its last.
fn with_array(n: usize) -> String {
    format!(
        "@big = global [{n} x i8] zeroinitializer, align 1\n\
         define i32 @main(i32 %argc, ptr %argv) {{\n\
         start:\n\
         \x20 %p = getelementptr inbounds i8, ptr @big, i32 {}\n\
         \x20 store i8 5, ptr %p, align 1\n\
         \x20 %v = load i8, ptr %p, align 1\n\
         \x20 %r = zext i8 %v to i32\n\
         \x20 ret i32 %r\n}}\n",
        n - 1
    )
}

#[test]
fn a_program_that_fits_the_start_files_stack_reserve_runs() {
    // Pages 2 to 9 less the page of reserve leave 118,098 trytes for the
    // program; the code is a few thousand.
    assert_eq!(run_text(&with_array(115_000)).0, 5);
}

#[test]
fn a_program_that_reaches_the_stack_reserve_does_not_build() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ll");
    let bare = dir.join("bare.s").display().to_string();
    let out = detrytus_tc::ll::translate_text(&with_array(120_000), &[bare]).unwrap();
    let e = detrytus_asm::assemble(&out.assembly, Some("big.s")).map(drop).unwrap_err();
    let e = e.to_string();
    assert!(e.contains("assembled twice: section program runs into section stack"), "{e}");
}

#[test]
fn integer_arithmetic_matches_rustc() {
    assert_eq!(run("arith"), (0, String::new()));
}

#[test]
fn memory_slices_and_control_flow() {
    let (code, text) = run("memory");
    assert_eq!(text, "arg: [hi there  9]\n 9  ereht ih \ntwo -2468 6765\n");
    assert_eq!(code, 0);
}

#[test]
fn integers_of_64_bits_and_long_calls() {
    assert_eq!(run("wide"), (0, String::new()));
}

#[test]
fn integers_of_128_bits() {
    let (code, text) = run("wide128");
    assert_eq!(
        text,
        "1512366075204170947332355369683137040 -170141183460469231731687303715884105728 \
         ffffffffffffffff0000000000000001\n"
    );
    assert_eq!(code, 0);
}

#[test]
fn word_builtins_are_one_instruction_each() {
    assert_eq!(run("words"), (0, String::new()));
}

#[test]
fn wcmp_returns_a_canonical_i32_limb() {
    // -1 as an i32 limb is 0xFFFFFFFF; zext shows the limb itself, so a
    // lowering that skips the band (as lw32 does) fails here.
    let src = "define i32 @main(i32 %argc, ptr %argv) {\n\
               start:\n\
               \x20 %c = call i32 @detrytus.wcmp(i64 -1, i64 1)\n\
               \x20 %w = zext i32 %c to i64\n\
               \x20 %e = icmp eq i64 %w, 4294967295\n\
               \x20 %r = zext i1 %e to i32\n\
               \x20 ret i32 %r\n}\n\
               declare i32 @detrytus.wcmp(i64, i64)\n";
    assert_eq!(run_text(src).0, 1);
}

#[test]
fn ternary_float_builtins_match_isa_7_11() {
    assert_eq!(run("tfloats"), (0, String::new()));
}

#[test]
fn each_float_builtin_is_its_one_instruction() {
    // (builtin, its i64 arguments, what it returns, the line it becomes)
    let cases = [
        ("fadd", 2, "i64", "fadd "),
        ("fsub", 2, "i64", "fsub "),
        ("fmul", 2, "i64", "fmul "),
        ("fdiv", 2, "i64", "fdiv "),
        ("fsqrt", 1, "i64", "fsqrt "),
        ("fma", 3, "i64", "fma "),
        ("fmin", 2, "i64", "fmin "),
        ("fmax", 2, "i64", "fmax "),
        ("fcvt.f.i", 1, "i64", "fcvt.f.i "),
        ("fcvt.i.f", 1, "i64", "fcvt.i.f "),
        ("fcvt.i.f.rtz", 1, "i64", "fcvt.i.f.rtz "),
        ("fcmp", 2, "i32", "fcmp "),
        ("feq", 2, "i32", "feq "),
        ("flt", 2, "i32", "flt "),
        ("fle", 2, "i32", "fle "),
        ("fclass", 1, "i32", "fclass "),
    ];
    for (b, n, ret, line) in cases {
        let params: Vec<String> = (0..n).map(|k| format!("i64 %a{k}")).collect();
        let types = vec!["i64"; n].join(", ");
        // The arguments are words already (wadd results), so nothing
        // joins limbs around the instruction.
        let words: Vec<String> = (0..n)
            .map(|k| format!("  %w{k} = call i64 @detrytus.wadd(i64 %a{k}, i64 0)\n"))
            .collect();
        let args: Vec<String> = (0..n).map(|k| format!("i64 %w{k}")).collect();
        let src = format!(
            "declare i64 @detrytus.wadd(i64, i64)\n\
             declare {ret} @detrytus.{b}({types})\n\
             define {ret} @f({}) noinline {{\n\
             start:\n{}\
             \x20 %r = call {ret} @detrytus.{b}({})\n\
             \x20 ret {ret} %r\n}}\n\
             define i32 @main(i32 %argc, ptr %argv) {{\n\
             start:\n\
             \x20 %r = call {ret} @f({})\n\
             \x20 ret i32 0\n}}\n",
            params.join(", "),
            words.concat(),
            args.join(", "),
            vec!["i64 1"; n].join(", "),
        );
        let out = detrytus_tc::ll::translate_text(&src, &[]).unwrap_or_else(|e| panic!("{b}: {e}"));
        let body = function_asm(&out.assembly, "f");
        let hits = body.iter().filter(|l| l.trim_start().starts_with(line)).count();
        assert_eq!(hits, 1, "{b}:\n{}", body.join("\n"));
        let floats = body.iter().filter(|l| l.trim_start().starts_with('f')).count();
        assert_eq!(floats, 1, "{b}: one float instruction only\n{}", body.join("\n"));
    }
}

#[test]
fn a_float_whose_result_is_unused_still_raises_its_flag() {
    // fdiv(1.0, 0.0) with its result dropped, then fcsr (-4374): its
    // divide-by-zero flag, trit 3 (isa.md 7.11, 8.2), must be set.
    let src = "define i32 @main(i32 %argc, ptr %argv) {\n\
               start:\n\
               \x20 call i64 @detrytus.fdiv(i64 3486784401, i64 0)\n\
               \x20 %f = call i64 @detrytus.csrr(i32 -4374)\n\
               \x20 %z = call i64 @detrytus.tex(i64 %f, i32 3, i32 1)\n\
               \x20 %r = trunc i64 %z to i32\n\
               \x20 ret i32 %r\n}\n\
               declare i64 @detrytus.fdiv(i64, i64)\n\
               declare i64 @detrytus.csrr(i32)\n\
               declare i64 @detrytus.tex(i64, i32, i32)\n";
    assert_eq!(run_text(src).0, 1);
}

#[test]
fn a_sum_four_ninths_of_a_place_below_an_exponent_rounds_to_the_one_below() {
    // E = -1's largest float, (3^21 - 1)/2 / 3^21 = 1/2 - 3^-21/2, plus
    // 2 * 3^-22 (E = -21, M = 2 * 3^19) is 1/2 + 3^-22/2. That truncates
    // to E = 0's bottom significand, (3^20 + 1)/2, but lies 4/9 of an
    // E = 0 place below it, so isa.md 7.11's exception rounds it to
    // E = -1's largest again.
    let src = "define i32 @main(i32 %argc, ptr %argv) {\n\
               start:\n\
               \x20 %s = call i64 @detrytus.fadd(i64 -5230176602, i64 -217342894329)\n\
               \x20 %e = icmp eq i64 %s, -5230176602\n\
               \x20 %r = zext i1 %e to i32\n\
               \x20 ret i32 %r\n}\n\
               declare i64 @detrytus.fadd(i64, i64)\n";
    assert_eq!(run_text(src).0, 1);
}

#[test]
fn float_compares_return_a_canonical_i32_limb() {
    // fcmp(-1.0, 1.0) is -1, so the limb 0xFFFFFFFF, as for wcmp.
    let src = "define i32 @main(i32 %argc, ptr %argv) {\n\
               start:\n\
               \x20 %c = call i32 @detrytus.fcmp(i64 -3486784401, i64 3486784401)\n\
               \x20 %w = zext i32 %c to i64\n\
               \x20 %e = icmp eq i64 %w, 4294967295\n\
               \x20 %r = zext i1 %e to i32\n\
               \x20 ret i32 %r\n}\n\
               declare i32 @detrytus.fcmp(i64, i64)\n";
    assert_eq!(run_text(src).0, 1);
}

/// The assembly of function `name` in `asm`: its label to the next
/// label that is not one of its own.
fn function_asm<'a>(asm: &'a str, name: &str) -> Vec<&'a str> {
    let own = format!("{name}$");
    asm.lines()
        .skip_while(|l| *l != format!("{name}:"))
        .skip(1)
        .take_while(|l| l.starts_with(' ') || l.is_empty() || l.starts_with(&own))
        .collect()
}

/// IR for `@chain(a, b, c) = wadd(wadd(a, b), c)`, called by `main`.
const CHAIN: &str = "declare i64 @detrytus.wadd(i64, i64)\n\
                     define i64 @chain(i64 %a, i64 %b, i64 %c) noinline {\n\
                     start:\n\
                     \x20 %x = call i64 @detrytus.wadd(i64 %a, i64 %b)\n\
                     \x20 %y = call i64 @detrytus.wadd(i64 %x, i64 %c)\n\
                     \x20 ret i64 %y\n}\n";

/// IR for #142: `@m(x, y) = zext x * zext y` and `@m1(x, y) = zext x *
/// y`, both 64-bit multiplies of variables (so the module takes the
/// `ll$mul64` helper for the rest), and `@f(x, y) = x * y`, a full one
/// (called with -1 and -4, so neither parameter is taken to fit 32 bits).
const NARROW_MULS: &str = "define i64 @m(i32 %x, i32 %y) noinline {\n\
                           start:\n\
                           \x20 %a = zext i32 %x to i64\n\
                           \x20 %b = zext i32 %y to i64\n\
                           \x20 %p = mul i64 %a, %b\n\
                           \x20 ret i64 %p\n}\n\
                           define i64 @m1(i32 %x, i64 %y) noinline {\n\
                           start:\n\
                           \x20 %a = zext i32 %x to i64\n\
                           \x20 %p = mul i64 %a, %y\n\
                           \x20 ret i64 %p\n}\n\
                           define i64 @f(i64 %x, i64 %y) noinline {\n\
                           start:\n\
                           \x20 %p = mul i64 %x, %y\n\
                           \x20 ret i64 %p\n}\n";

/// A second full multiply, `@g(x, y) = x * y`: with `@f`, the two a
/// module needs before it takes the `ll$mul64` helper (#147).
const SECOND_FULL_MUL: &str = "define i64 @g(i64 %x, i64 %y) noinline {\n\
                               start:\n\
                               \x20 %p = mul i64 %x, %y\n\
                               \x20 ret i64 %p\n}\n";

#[test]
fn one_full_multiply_among_narrow_ones_is_done_in_line() {
    // #147: the two narrow multiplies used to count, so the one full
    // multiply of the module went to ll$mul64.
    let src = format!(
        "{NARROW_MULS}define i32 @main(i32 %argc, ptr %argv) {{\n\
         start:\n\
         \x20 %a = call i64 @m(i32 3, i32 4)\n\
         \x20 %b = call i64 @m1(i32 3, i64 4)\n\
         \x20 %c = call i64 @f(i64 -1, i64 -4)\n\
         \x20 %s = add i64 %a, %b\n\
         \x20 %t = add i64 %s, %c\n\
         \x20 %r = trunc i64 %t to i32\n\
         \x20 ret i32 %r\n}}\n"
    );
    let out = detrytus_tc::ll::translate_text(&src, &[]).unwrap_or_else(|e| panic!("{e}"));
    assert!(!out.assembly.contains("ll$mul64"), "no helper in the module");
    let products = function_asm(&out.assembly, "f")
        .iter()
        .filter(|l| l.trim_start().starts_with("mul "))
        .count();
    assert_eq!(products, 10, "the full multiply: ten piece products, in line");
    // 12 + 12 + (-1 * -4)
    assert_eq!(run_text(&src).0, 28);
}

#[test]
fn the_function_lowered_again_leaves_nothing_of_the_first_lowering() {
    // #147: the module's one full multiply is lowered with the helper on,
    // then its function again with it off. That function also calls the
    // load helper ll$ld2 and ll$udiv64: each is defined once, ll$mul64
    // not at all, and the function still computes
    // 100 / 7 * 7 + the i16 at @g (1 + 2 * 256). x and y come from
    // globals, so the multiply is full: with a constant argument the
    // analysis bounds y, and the module has no full multiply to swap.
    let src = "@g = global [2 x i8] c\"\\01\\02\"\n\
               @x = global i64 100\n@y = global i64 7\n\
               define i64 @f(ptr %p, i64 %x, i64 %y) noinline {\nstart:\n\
               \x20 %h = load i16, ptr %p\n\
               \x20 %z = zext i16 %h to i64\n\
               \x20 %q = udiv i64 %x, %y\n\
               \x20 %m = mul i64 %q, %y\n\
               \x20 %r = add i64 %m, %z\n\
               \x20 ret i64 %r\n}\n\
               define i32 @main(i32 %argc, ptr %argv) {\nstart:\n\
               \x20 %x = load i64, ptr @x\n\
               \x20 %y = load i64, ptr @y\n\
               \x20 %a = call i64 @f(ptr @g, i64 %x, i64 %y)\n\
               \x20 %r = trunc i64 %a to i32\n\
               \x20 ret i32 %r\n}\n";
    let out = detrytus_tc::ll::translate_text(src, &[]).unwrap_or_else(|e| panic!("{e}"));
    let products = count_ops(&function_asm(&out.assembly, "f"), &["mul"]);
    assert_eq!(products, 10, "the full multiply is in line");
    let defined = |label: &str| out.assembly.lines().filter(|l| *l == label).count();
    assert_eq!(defined("ll$ld2:"), 1);
    assert_eq!(defined("ll$udiv64:"), 1);
    assert!(!out.assembly.contains("ll$mul64"), "no ll$mul64");
    assert_eq!(run_text(src).0, 611);
}

#[test]
fn a_multiply_of_32_bit_values_does_not_call_the_64_bit_helper() {
    let src = format!(
        "{NARROW_MULS}{SECOND_FULL_MUL}define i32 @main(i32 %argc, ptr %argv) {{\n\
         start:\n\
         \x20 %a = call i64 @m(i32 3, i32 4)\n\
         \x20 %b = call i64 @m1(i32 3, i64 4)\n\
         \x20 %c = call i64 @f(i64 -1, i64 -4)\n\
         \x20 %g = call i64 @g(i64 -1, i64 -4)\n\
         \x20 %s = add i64 %a, %b\n\
         \x20 %t = add i64 %s, %c\n\
         \x20 %u = add i64 %t, %g\n\
         \x20 %r = trunc i64 %u to i32\n\
         \x20 ret i32 %r\n}}\n"
    );
    let out = detrytus_tc::ll::translate_text(&src, &[]).unwrap_or_else(|e| panic!("{e}"));
    for (name, helper) in [("m", false), ("m1", false), ("f", true)] {
        let body = function_asm(&out.assembly, name);
        let calls = body.iter().any(|l| l.contains("ll$mul64"));
        assert_eq!(calls, helper, "{name}:\n{}", body.join("\n"));
    }
    let products = function_asm(&out.assembly, "m")
        .iter()
        .filter(|l| l.trim_start().starts_with("mul "))
        .count();
    assert_eq!(products, 4, "two 32-bit values: four piece products");
    // 12 + 12 + 4 + 4
    assert_eq!(run_text(&src).0, 32);
}

#[test]
fn a_multiply_of_32_bit_values_matches_the_host() {
    // Edges of 32 and 64 bits and some spread values; each product is
    // checked in IR, and main returns how many were wrong.
    let small: [u64; 10] =
        [0, 1, 2, 3, 0xFFFF, 0x1_0000, 0x1_0001, 0x7FFF_FFFF, 0x8000_0000, 0xFFFF_FFFF];
    let mut spread = 0x9e37_79b9u64;
    let mut xs = small.to_vec();
    for _ in 0..6 {
        spread = spread.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        xs.push(spread >> 32);
    }
    let wide: [u64; 6] = [0, 1, 0xFFFF_FFFF, 0x1_0000_0000, 1 << 63, u64::MAX];
    let mut body = String::new();
    let mut n = 0;
    let mut check = |call: String, want: u64| {
        body += &format!(
            "  %p{n} = {call}\n  %e{n} = icmp ne i64 %p{n}, {}\n  %z{n} = zext i1 %e{n} to i32\n  \
             %c{} = add i32 %c{n}, %z{n}\n",
            want as i64,
            n + 1
        );
        n += 1;
    };
    for &x in &xs {
        for &y in &xs {
            check(format!("call i64 @m(i32 {}, i32 {})", x as u32 as i32, y as u32 as i32), x * y);
        }
        for &y in &wide {
            check(
                format!("call i64 @m1(i32 {}, i64 {})", x as u32 as i32, y as i64),
                x.wrapping_mul(y),
            );
        }
    }
    let src = format!(
        "{NARROW_MULS}define i32 @main(i32 %argc, ptr %argv) {{\n\
         start:\n\
         \x20 %c0 = add i32 0, 0\n{body}\
         \x20 ret i32 %c{n}\n}}\n"
    );
    assert_eq!(run_text(&src).0, 0);
}

/// IR for #142: 32-bit values that are limbs with a zero high limb, not
/// a zext: `@msk(x, y) = (x & (2^32 - 1)) * y` and `@shr(x, y) = (x >> 32)
/// * y`, beside the full `@f` so the module has the helper.
const MASKED_MULS: &str = "define i64 @msk(i64 %x, i64 %y) noinline {\n\
                           start:\n\
                           \x20 %a = and i64 %x, 4294967295\n\
                           \x20 %p = mul i64 %y, %a\n\
                           \x20 ret i64 %p\n}\n\
                           define i64 @shr(i64 %x, i64 %y) noinline {\n\
                           start:\n\
                           \x20 %a = lshr i64 %x, 32\n\
                           \x20 %p = mul i64 %a, %y\n\
                           \x20 ret i64 %p\n}\n\
                           define i64 @f(i64 %x, i64 %y) noinline {\n\
                           start:\n\
                           \x20 %p = mul i64 %x, %y\n\
                           \x20 ret i64 %p\n}\n";

#[test]
fn a_multiply_of_a_masked_or_shifted_value_is_done_in_line() {
    let wide: [u64; 5] = [0, 1, 0x1_0000_0000, 0x1234_5678_9ABC_DEF1, u64::MAX];
    let lows: [u64; 4] = [1, 0xFFFF, 0x8000_0000, 0xFFFF_FFFF];
    let mut body = String::new();
    let mut n = 0;
    for &x in &lows {
        for &y in &wide {
            for (call, want) in [
                (format!("@msk(i64 {}, i64 {})", (x | (0xABCD << 32)) as i64, y as i64), x),
                (format!("@shr(i64 {}, i64 {})", ((x << 32) | 0x1357) as i64, y as i64), x),
            ] {
                body += &format!(
                    "  %p{n} = call i64 {call}\n  %e{n} = icmp ne i64 %p{n}, {}\n  \
                     %z{n} = zext i1 %e{n} to i32\n  %c{} = add i32 %c{n}, %z{n}\n",
                    want.wrapping_mul(y) as i64,
                    n + 1
                );
                n += 1;
            }
        }
    }
    let src = format!(
        "{MASKED_MULS}{SECOND_FULL_MUL}define i32 @main(i32 %argc, ptr %argv) {{\n\
         start:\n\
         \x20 %c0 = add i32 0, 0\n{body}\
         \x20 %q0 = call i64 @f(i64 -1, i64 -4)\n\
         \x20 %q1 = call i64 @g(i64 -1, i64 -4)\n\
         \x20 %q = add i64 %q0, %q1\n\
         \x20 %r = trunc i64 %q to i32\n\
         \x20 %s = add i32 %c{n}, %r\n\
         \x20 ret i32 %s\n}}\n"
    );
    let out = detrytus_tc::ll::translate_text(&src, &[]).unwrap_or_else(|e| panic!("{e}"));
    for (name, helper) in [("msk", false), ("shr", false), ("f", true)] {
        let body = function_asm(&out.assembly, name);
        let calls = body.iter().any(|l| l.contains("ll$mul64"));
        assert_eq!(calls, helper, "{name}:\n{}", body.join("\n"));
    }
    // No wrong products, and -1 * -4 from @f and from @g.
    assert_eq!(run_text(&src).0, 8);
}

#[test]
fn a_word_passed_from_builtin_to_builtin_stays_one_word() {
    // Splitting a word into limbs takes two bands and a bsh; joining
    // them takes none. With the inner wadd's result passed on as the
    // word it is, and @chain's result returned as the word it is (#123:
    // its one caller reads a word), nothing is split.
    let src = format!(
        "{CHAIN}define i32 @main(i32 %argc, ptr %argv) {{\n\
         start:\n\
         \x20 %r = call i64 @chain(i64 1, i64 2, i64 3)\n\
         \x20 %t = trunc i64 %r to i32\n\
         \x20 ret i32 %t\n}}\n"
    );
    let out = detrytus_tc::ll::translate_text(&src, &[]).unwrap_or_else(|e| panic!("{e}"));
    let body = function_asm(&out.assembly, "chain");
    let splits = body
        .iter()
        .filter(|l| l.trim_start().starts_with("band") || l.trim_start().starts_with("bsh"))
        .count();
    assert_eq!(splits, 0, "{}", body.join("\n"));
    assert_eq!(run_text(&src).0, 6);
}

#[test]
fn chained_word_builtins_wrap_at_the_edges() {
    // wadd(WORD_MAX, 1) wraps to -WORD_MAX; adding -1 goes one below
    // the bottom and wraps again, to WORD_MAX (3812798742493).
    let src = format!(
        "{CHAIN}define i32 @main(i32 %argc, ptr %argv) {{\n\
         start:\n\
         \x20 %r = call i64 @chain(i64 3812798742493, i64 1, i64 -1)\n\
         \x20 %ok = icmp eq i64 %r, 3812798742493\n\
         \x20 %e = zext i1 %ok to i32\n\
         \x20 ret i32 %e\n}}\n"
    );
    assert_eq!(run_text(&src).0, 1);
}

#[test]
fn a_word_through_a_phi_or_another_block_is_joined_again() {
    // The split's limbs reach a builtin only through a phi (the loop's
    // accumulator) or from another block; each must be joined from the
    // registers it is in then. acc starts at 5 and gains 10 - 3 = 7
    // a turn for 4 turns: 33. The word made in `start` and used in
    // `done` is 5 + 10 = 15, plus 33 is 48. Then a select between two
    // words: 48 + (-3) = 45.
    let src = "declare i64 @detrytus.wadd(i64, i64)\n\
               declare i64 @detrytus.wsub(i64, i64)\n\
               define i64 @f(i64 %a, i64 %b, i64 %c, i32 %n) noinline {\n\
               start:\n\
               \x20 %early = call i64 @detrytus.wadd(i64 %a, i64 %b)\n\
               \x20 br label %loop\n\
               loop:\n\
               \x20 %acc = phi i64 [ %a, %start ], [ %y, %loop ]\n\
               \x20 %i = phi i32 [ 0, %start ], [ %j, %loop ]\n\
               \x20 %x = call i64 @detrytus.wadd(i64 %acc, i64 %b)\n\
               \x20 %y = call i64 @detrytus.wsub(i64 %x, i64 %c)\n\
               \x20 %j = add i32 %i, 1\n\
               \x20 %more = icmp slt i32 %j, %n\n\
               \x20 br i1 %more, label %loop, label %done\n\
               done:\n\
               \x20 %s = call i64 @detrytus.wadd(i64 %early, i64 %y)\n\
               \x20 %neg = icmp slt i64 %s, 0\n\
               \x20 %pick = select i1 %neg, i64 %s, i64 %c\n\
               \x20 %m = call i64 @detrytus.wsub(i64 %s, i64 %pick)\n\
               \x20 ret i64 %m\n}\n\
               define i32 @main(i32 %argc, ptr %argv) {\n\
               start:\n\
               \x20 %r = call i64 @f(i64 5, i64 10, i64 3, i32 4)\n\
               \x20 %t = trunc i64 %r to i32\n\
               \x20 ret i32 %t\n}\n";
    assert_eq!(run_text(src).0, 45);
}

#[test]
fn an_i64_from_plain_arithmetic_is_joined_for_a_builtin() {
    // %z is made by IR arithmetic on the i64 the first wadd returned,
    // so its limbs are new registers and must be joined: (2^40 + 7)
    // fits a word; plus 5, plus -2^40, is 12.
    let src = "declare i64 @detrytus.wadd(i64, i64)\n\
               define i64 @f(i64 %a, i64 %b, i64 %c) noinline {\n\
               start:\n\
               \x20 %x = call i64 @detrytus.wadd(i64 %a, i64 %b)\n\
               \x20 %z = add i64 %x, 5\n\
               \x20 %y = call i64 @detrytus.wadd(i64 %z, i64 %c)\n\
               \x20 ret i64 %y\n}\n\
               define i32 @main(i32 %argc, ptr %argv) {\n\
               start:\n\
               \x20 %r = call i64 @f(i64 1099511627776, i64 7, i64 -1099511627776)\n\
               \x20 %t = trunc i64 %r to i32\n\
               \x20 ret i32 %t\n}\n";
    assert_eq!(run_text(src).0, 12);
}

/// `src` translated with tests/ll/bare.s, for a test that reads the
/// assembly and then runs it.
fn translate_bare(src: &str) -> detrytus_tc::Output {
    let bare = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ll/bare.s");
    detrytus_tc::ll::translate_text(src, &[bare.display().to_string()])
        .unwrap_or_else(|e| panic!("does not translate: {e}"))
}

/// How many lines of `body` are one of the instructions `ops`.
fn count_ops(body: &[&str], ops: &[&str]) -> usize {
    body.iter().filter(|l| ops.iter().any(|op| l.split_whitespace().next() == Some(*op))).count()
}

/// The largest value a word holds, (3^27 - 1) / 2.
const WORD_MAX: i64 = 3_812_798_742_493;

#[test]
fn a_word_loaded_and_stored_again_is_never_split() {
    // The word lw makes reaches sw in another block as the register it
    // is in: no band or bsh splits it into limbs, and nothing joins.
    // main stores WORD_MAX in the first word and @f copies it to the
    // second.
    let src = "@testwords = external global [6 x i8]\n\
               declare i64 @detrytus.lw(ptr)\n\
               declare void @detrytus.sw(ptr, i64)\n\
               define void @f(ptr %p, ptr %q) noinline {\n\
               start:\n\
               \x20 %w = call i64 @detrytus.lw(ptr %p)\n\
               \x20 br label %next\n\
               next:\n\
               \x20 call void @detrytus.sw(ptr %q, i64 %w)\n\
               \x20 ret void\n}\n\
               define i32 @main(i32 %argc, ptr %argv) {\n\
               start:\n\
               \x20 %w2 = getelementptr i8, ptr @testwords, i32 3\n\
               \x20 call void @detrytus.sw(ptr @testwords, i64 3812798742493)\n\
               \x20 call void @f(ptr @testwords, ptr %w2)\n\
               \x20 %b = call i64 @detrytus.lw(ptr %w2)\n\
               \x20 %ok = icmp eq i64 %b, 3812798742493\n\
               \x20 %e = zext i1 %ok to i32\n\
               \x20 ret i32 %e\n}\n";
    let out = translate_bare(src);
    let body = function_asm(&out.assembly, "f");
    assert_eq!(count_ops(&body, &["band", "bsh", "bxor", "mul"]), 0, "{}", body.join("\n"));
    assert_eq!(execute("input", out).0, 1);
}

#[test]
fn a_word_through_a_phi_reaches_a_builtin_as_one_register() {
    // Each arm loads a word; the phi joining them carries one register,
    // and wadd takes it as it is: no split (band, bsh) on the way in and
    // no join (bxor, mul) on the way out. -5 and 7 in the two words:
    // the left arm gives -10, the right 14.
    let src = "@testwords = external global [6 x i8]\n\
               declare i64 @detrytus.lw(ptr)\n\
               declare void @detrytus.sw(ptr, i64)\n\
               declare i64 @detrytus.wadd(i64, i64)\n\
               define void @f(ptr %p, ptr %q, i1 %c) noinline {\n\
               start:\n\
               \x20 br i1 %c, label %l, label %r\n\
               l:\n\
               \x20 %a = call i64 @detrytus.lw(ptr %p)\n\
               \x20 br label %j\n\
               r:\n\
               \x20 %b = call i64 @detrytus.lw(ptr %q)\n\
               \x20 br label %j\n\
               j:\n\
               \x20 %m = phi i64 [ %a, %l ], [ %b, %r ]\n\
               \x20 %s = call i64 @detrytus.wadd(i64 %m, i64 %m)\n\
               \x20 call void @detrytus.sw(ptr %p, i64 %s)\n\
               \x20 ret void\n}\n\
               define i32 @main(i32 %argc, ptr %argv) {\n\
               start:\n\
               \x20 %w2 = getelementptr i8, ptr @testwords, i32 3\n\
               \x20 call void @detrytus.sw(ptr @testwords, i64 -5)\n\
               \x20 call void @detrytus.sw(ptr %w2, i64 7)\n\
               \x20 call void @f(ptr @testwords, ptr %w2, i1 1)\n\
               \x20 %x = call i64 @detrytus.lw(ptr @testwords)\n\
               \x20 call void @f(ptr @testwords, ptr %w2, i1 0)\n\
               \x20 %y = call i64 @detrytus.lw(ptr @testwords)\n\
               \x20 %ok1 = icmp eq i64 %x, -10\n\
               \x20 %ok2 = icmp eq i64 %y, 14\n\
               \x20 %ok = and i1 %ok1, %ok2\n\
               \x20 %e = zext i1 %ok to i32\n\
               \x20 ret i32 %e\n}\n";
    let out = translate_bare(src);
    let body = function_asm(&out.assembly, "f");
    assert_eq!(count_ops(&body, &["band", "bsh", "bxor", "mul"]), 0, "{}", body.join("\n"));
    assert_eq!(execute("input", out).0, 1);
}

#[test]
fn a_word_used_twice_for_its_limbs_in_one_block_is_split_once() {
    // A split is one bsh (and two bands); 64-bit adds use none. Two adds
    // of the same word in one block share one split. The word is
    // WORD_MAX: 2 * WORD_MAX + WORD_MAX, read back through its limbs.
    let src = format!(
        "@testwords = external global [6 x i8]\n\
         declare i64 @detrytus.lw(ptr)\n\
         declare void @detrytus.sw(ptr, i64)\n\
         define i64 @f(ptr %p) noinline {{\n\
         start:\n\
         \x20 %a = call i64 @detrytus.lw(ptr %p)\n\
         \x20 %x = add i64 %a, %a\n\
         \x20 %y = add i64 %x, %a\n\
         \x20 ret i64 %y\n}}\n\
         define i32 @main(i32 %argc, ptr %argv) {{\n\
         start:\n\
         \x20 call void @detrytus.sw(ptr @testwords, i64 {WORD_MAX})\n\
         \x20 %r = call i64 @f(ptr @testwords)\n\
         \x20 %ok = icmp eq i64 %r, {}\n\
         \x20 %e = zext i1 %ok to i32\n\
         \x20 ret i32 %e\n}}\n",
        3 * WORD_MAX
    );
    let out = translate_bare(&src);
    let body = function_asm(&out.assembly, "f");
    assert_eq!(count_ops(&body, &["bsh"]), 1, "{}", body.join("\n"));
    assert_eq!(execute("input", out).0, 1);
}

#[test]
fn a_word_split_in_two_blocks_gives_its_value_in_each() {
    // The word is made in `start` and its limbs used in each arm,
    // neither of which runs after the other, so they must come from
    // where both can see them. -WORD_MAX + 1 on the left, -WORD_MAX * 2
    // on the right.
    let src = format!(
        "@testwords = external global [6 x i8]\n\
         declare i64 @detrytus.lw(ptr)\n\
         declare void @detrytus.sw(ptr, i64)\n\
         define i64 @f(ptr %p, i1 %c) noinline {{\n\
         start:\n\
         \x20 %a = call i64 @detrytus.lw(ptr %p)\n\
         \x20 br i1 %c, label %l, label %r\n\
         l:\n\
         \x20 %x = add i64 %a, 1\n\
         \x20 ret i64 %x\n\
         r:\n\
         \x20 %y = add i64 %a, %a\n\
         \x20 ret i64 %y\n}}\n\
         define i32 @main(i32 %argc, ptr %argv) {{\n\
         start:\n\
         \x20 call void @detrytus.sw(ptr @testwords, i64 -{WORD_MAX})\n\
         \x20 %r = call i64 @f(ptr @testwords, i1 1)\n\
         \x20 %s = call i64 @f(ptr @testwords, i1 0)\n\
         \x20 %ok1 = icmp eq i64 %r, {}\n\
         \x20 %ok2 = icmp eq i64 %s, {}\n\
         \x20 %ok = and i1 %ok1, %ok2\n\
         \x20 %e = zext i1 %ok to i32\n\
         \x20 ret i32 %e\n}}\n",
        -WORD_MAX + 1,
        -2 * WORD_MAX
    );
    assert_eq!(run_text(&src).0, 1);
}

#[test]
fn an_extension_held_as_a_word_is_the_i64_it_extends_to() {
    // Each sext or zext to i64 is held as one word; wadd with 0 takes
    // that word as it is and the compare reads its limbs. Both must be
    // the host's i64. Each failed check sets a bit of the exit code.
    let cases: [(&str, &str, i64); 6] = [
        ("sext", "i32 -1", -1),
        ("sext", "i32 -2147483648", -2147483648),
        ("sext", "i8 -128", -128),
        ("sext", "i1 1", -1),
        ("zext", "i32 -1", 4294967295),
        ("zext", "i8 -1", 255),
    ];
    let mut body = String::new();
    let mut sum = String::from("0");
    for (k, (op, v, want)) in cases.iter().enumerate() {
        let (ty, val) = v.split_once(' ').unwrap();
        // Through a parameter, so nothing folds.
        body.push_str(&format!(
            "\x20 %x{k} = call {ty} @id{ty}({ty} {val})\n\
             \x20 %e{k} = {op} {ty} %x{k} to i64\n\
             \x20 %w{k} = call i64 @detrytus.wadd(i64 %e{k}, i64 0)\n\
             \x20 %a{k} = icmp eq i64 %e{k}, {want}\n\
             \x20 %b{k} = icmp eq i64 %w{k}, {want}\n\
             \x20 %c{k} = and i1 %a{k}, %b{k}\n\
             \x20 %f{k} = select i1 %c{k}, i32 0, i32 {}\n\
             \x20 %s{k} = or i32 {sum}, %f{k}\n",
            1 << k
        ));
        sum = format!("%s{k}");
    }
    let mut ids = String::new();
    for ty in ["i1", "i8", "i32"] {
        ids.push_str(&format!(
            "define {ty} @id{ty}({ty} %v) noinline {{\nstart:\n\x20 ret {ty} %v\n}}\n"
        ));
    }
    let src = format!(
        "declare i64 @detrytus.wadd(i64, i64)\n{ids}\
         define i32 @main(i32 %argc, ptr %argv) {{\nstart:\n{body}\x20 ret i32 {sum}\n}}\n"
    );
    assert_eq!(run_text(&src), (0, String::new()));
}

#[test]
fn a_select_or_freeze_of_a_zext_is_unsigned_only_when_both_arms_are() {
    // A zext's word is its own low limb with a zero high limb, and so is
    // a freeze of it or a select of two such; a select with a negative
    // arm is not, and must be split. Each failed check sets a bit.
    let src = "define i32 @id32(i32 %v) noinline {\nstart:\n\x20 ret i32 %v\n}\n\
               define i1 @id1(i1 %v) noinline {\nstart:\n\x20 ret i1 %v\n}\n\
               define i32 @main(i32 %argc, ptr %argv) {\n\
               start:\n\
               \x20 %x = call i32 @id32(i32 -1)\n\
               \x20 %y = call i32 @id32(i32 9)\n\
               \x20 %no = call i1 @id1(i1 0)\n\
               \x20 %e = zext i32 %x to i64\n\
               \x20 %g = zext i32 %y to i64\n\
               \x20 %f = freeze i64 %e\n\
               \x20 %s1 = select i1 %no, i64 %e, i64 -7\n\
               \x20 %s2 = select i1 %no, i64 %e, i64 %g\n\
               \x20 %o1 = icmp eq i64 %f, 4294967295\n\
               \x20 %o2 = icmp eq i64 %s1, -7\n\
               \x20 %o3 = icmp eq i64 %s2, 9\n\
               \x20 %b1 = select i1 %o1, i32 0, i32 1\n\
               \x20 %b2 = select i1 %o2, i32 0, i32 2\n\
               \x20 %b3 = select i1 %o3, i32 0, i32 4\n\
               \x20 %r1 = or i32 %b1, %b2\n\
               \x20 %r2 = or i32 %r1, %b3\n\
               \x20 ret i32 %r2\n}\n";
    assert_eq!(run_text(src), (0, String::new()));
}

#[test]
fn words_round_a_loop_through_phis_select_and_freeze() {
    // Fibonacci on words: two phis held as words swap each turn (both
    // read before either is written), one starts from a constant, and a
    // select and a freeze of words feed the next turn. The limbs of %a
    // are taken in the loop by a 64-bit add. In the 10th turn %a is 34
    // and %b 55, so %fz is 89; %t2 sums a + 1 over the turns, 88 + 10.
    // The result is 55 + 89 + 98 = 242 (the select's other arm, the
    // negation, is never taken).
    let src = "@testwords = external global [6 x i8]\n\
               declare i64 @detrytus.lw(ptr)\n\
               declare void @detrytus.sw(ptr, i64)\n\
               declare i64 @detrytus.wadd(i64, i64)\n\
               declare i64 @detrytus.wsub(i64, i64)\n\
               define i64 @f(ptr %p, i32 %n) noinline {\n\
               start:\n\
               \x20 %one = call i64 @detrytus.lw(ptr %p)\n\
               \x20 br label %loop\n\
               loop:\n\
               \x20 %a = phi i64 [ 0, %start ], [ %b, %loop ]\n\
               \x20 %b = phi i64 [ %one, %start ], [ %fz, %loop ]\n\
               \x20 %t = phi i64 [ 0, %start ], [ %t2, %loop ]\n\
               \x20 %i = phi i32 [ 0, %start ], [ %j, %loop ]\n\
               \x20 %a1 = add i64 %a, 1\n\
               \x20 %t2 = add i64 %t, %a1\n\
               \x20 %s = call i64 @detrytus.wadd(i64 %a, i64 %b)\n\
               \x20 %neg = call i64 @detrytus.wsub(i64 0, i64 %s)\n\
               \x20 %pos = icmp sge i64 %s, 0\n\
               \x20 %pk = select i1 %pos, i64 %s, i64 %neg\n\
               \x20 %fz = freeze i64 %pk\n\
               \x20 %j = add i32 %i, 1\n\
               \x20 %more = icmp slt i32 %j, %n\n\
               \x20 br i1 %more, label %loop, label %done\n\
               done:\n\
               \x20 %ab = call i64 @detrytus.wadd(i64 %b, i64 %fz)\n\
               \x20 %r = add i64 %ab, %t2\n\
               \x20 ret i64 %r\n}\n\
               define i32 @main(i32 %argc, ptr %argv) {\n\
               start:\n\
               \x20 call void @detrytus.sw(ptr @testwords, i64 1)\n\
               \x20 %r = call i64 @f(ptr @testwords, i32 10)\n\
               \x20 %t = trunc i64 %r to i32\n\
               \x20 ret i32 %t\n}\n";
    assert_eq!(run_text(src).0, 242);
}

#[test]
fn values_that_can_leave_a_word_keep_their_limbs() {
    // Review Focus 1 of #112: none of these is held as a word (word.rs
    // judges them), and each gives the host's i64. Each failed check
    // sets a bit of the exit code.
    let wide = (1i64 << 62) + 5;
    let src = format!(
        "@testwords = external global [6 x i8]\n\
         declare i64 @detrytus.lw(ptr)\n\
         declare void @detrytus.sw(ptr, i64)\n\
         declare i64 @detrytus.wadd(i64, i64)\n\
         define i64 @big() noinline {{\n\
         start:\n\
         \x20 ret i64 {wide}\n}}\n\
         define i64 @pick(i64 %w, i1 %c) noinline {{\n\
         start:\n\
         \x20 %v = call i64 @big()\n\
         \x20 br i1 %c, label %l, label %j\n\
         l:\n\
         \x20 br label %j\n\
         j:\n\
         \x20 %m = phi i64 [ %w, %l ], [ %v, %start ]\n\
         \x20 ret i64 %m\n}}\n\
         define i32 @main(i32 %argc, ptr %argv) {{\n\
         start:\n\
         \x20 %slot = alloca i64, align 8\n\
         \x20 call void @detrytus.sw(ptr @testwords, i64 {WORD_MAX})\n\
         \x20 %a = call i64 @detrytus.lw(ptr @testwords)\n\
         \x20 %mul = mul i64 %a, %a\n\
         \x20 %shl = shl i64 %a, 20\n\
         \x20 %add = add i64 %a, 1\n\
         \x20 store i64 {wide}, ptr %slot, align 8\n\
         \x20 %ld = load i64, ptr %slot, align 8\n\
         \x20 %cl = call i64 @big()\n\
         \x20 %ph = call i64 @pick(i64 %a, i1 0)\n\
         \x20 %pw = call i64 @pick(i64 %a, i1 1)\n\
         \x20 %o1 = icmp eq i64 %mul, {}\n\
         \x20 %o2 = icmp eq i64 %shl, {}\n\
         \x20 %o3 = icmp eq i64 %add, {}\n\
         \x20 %o4 = icmp eq i64 %ld, {wide}\n\
         \x20 %o5 = icmp eq i64 %cl, {wide}\n\
         \x20 %o6 = icmp eq i64 %ph, {wide}\n\
         \x20 %o7 = icmp eq i64 %pw, {WORD_MAX}\n\
         \x20 %b1 = select i1 %o1, i32 0, i32 1\n\
         \x20 %b2 = select i1 %o2, i32 0, i32 2\n\
         \x20 %b3 = select i1 %o3, i32 0, i32 4\n\
         \x20 %b4 = select i1 %o4, i32 0, i32 8\n\
         \x20 %b5 = select i1 %o5, i32 0, i32 16\n\
         \x20 %b6 = select i1 %o6, i32 0, i32 32\n\
         \x20 %b7 = select i1 %o7, i32 0, i32 64\n\
         \x20 %s1 = or i32 %b1, %b2\n\
         \x20 %s2 = or i32 %s1, %b3\n\
         \x20 %s3 = or i32 %s2, %b4\n\
         \x20 %s4 = or i32 %s3, %b5\n\
         \x20 %s5 = or i32 %s4, %b6\n\
         \x20 %s6 = or i32 %s5, %b7\n\
         \x20 ret i32 %s6\n}}\n",
        WORD_MAX.wrapping_mul(WORD_MAX),
        WORD_MAX << 20,
        WORD_MAX + 1
    );
    assert_eq!(run_text(&src), (0, String::new()));
}

#[test]
fn wsh_refuses_a_count_that_is_not_an_i32() {
    // docs/rust.md: wsh(w, n), n an i32. An i8 count of -3 arrives as
    // the limb 253, which a 32-bit sign leaves at +253: a silent wrong
    // shift unless the declaration is refused, as a non-i64 word is.
    let src = "declare i64 @detrytus.wsh(i64, i8)\n\
               define i64 @f(i64 %w, i8 %n) noinline {\n\
               start:\n\
               \x20 %r = call i64 @detrytus.wsh(i64 %w, i8 %n)\n\
               \x20 ret i64 %r\n}\n\
               define i32 @main(i32 %argc, ptr %argv) {\n\
               start:\n\
               \x20 %a = call i64 @f(i64 27, i8 -3)\n\
               \x20 %t = trunc i64 %a to i32\n\
               \x20 ret i32 %t\n}\n";
    match detrytus_tc::ll::translate_text(src, &[]) {
        Ok(_) => panic!("an i8 count was accepted"),
        Err(e) => assert!(e.to_string().contains("detrytus.wsh"), "{e}"),
    }
}

#[test]
fn wsh_takes_a_count_known_only_at_run_time() {
    // 2187 = 3^7 shifted right 3 is 81; WORD_MAX (27 pluses) right 26
    // is 1; 1 shifted left 30 falls off the word.
    let src = "declare i64 @detrytus.wsh(i64, i32)\n\
               define i64 @f(i64 %w, i32 %n) noinline {\n\
               start:\n\
               \x20 %r = call i64 @detrytus.wsh(i64 %w, i32 %n)\n\
               \x20 ret i64 %r\n}\n\
               define i32 @main(i32 %argc, ptr %argv) {\n\
               start:\n\
               \x20 %a = call i64 @f(i64 2187, i32 -3)\n\
               \x20 %b = call i64 @f(i64 3812798742493, i32 -26)\n\
               \x20 %c = call i64 @f(i64 1, i32 30)\n\
               \x20 %oa = icmp eq i64 %a, 81\n\
               \x20 %ob = icmp eq i64 %b, 1\n\
               \x20 %oc = icmp eq i64 %c, 0\n\
               \x20 %t = and i1 %oa, %ob\n\
               \x20 %u = and i1 %t, %oc\n\
               \x20 %e = zext i1 %u to i32\n\
               \x20 ret i32 %e\n}\n";
    assert_eq!(run_text(src).0, 1);
}

#[test]
fn floating_point() {
    let (code, text) = run("floats");
    assert_eq!(text, "1.5 -0.25 0.1 3.142 6.02e23\n");
    assert_eq!(code, 0);
}

#[test]
fn float_arithmetic_runs_on_the_coprocessor() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ll");
    let out = detrytus_tc::ll::translate(&[&dir.join("floats.ll")], &[]).unwrap();
    for name in ["__adddf3", "__mulsf3", "__ltdf2", "__fixdfsi", "__extendsfdf2", "sqrt"] {
        assert!(!out.assembly.contains(&format!("{name}:")), "{name} is still called");
    }
    assert!(out.assembly.contains("-295245"), "the coprocessor is not used");
}

#[test]
fn atomics() {
    assert_eq!(run("atomics"), (0, String::new()));
    // The waiting harts must change nothing for the one running.
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ll");
    let bare = dir.join("bare.s").display().to_string();
    let out = detrytus_tc::ll::translate(&[&dir.join("atomics.ll")], &[bare])
        .unwrap_or_else(|e| panic!("does not translate: {e}"));
    assert_eq!(execute_on("atomics", out, 3), (0, String::new()));
}

/// `main` loading `@flag` (1) atomically with `load`'s ordering words,
/// and its translation.
fn flag_load(ty: &str, order: &str) -> (String, detrytus_tc::Output) {
    let src = format!(
        "@flag = global {ty} 1, align 4\n\
         define i32 @main(i32 %argc, ptr %argv) {{\n\
         start:\n\
         \x20 %v = load atomic {ty}, ptr @flag {order}, align 1\n\
         \x20 %r = zext {ty} %v to i32\n\
         \x20 ret i32 %r\n}}\n"
    );
    let out = detrytus_tc::ll::translate_text(&src, &[]).unwrap_or_else(|e| panic!("{e}"));
    (src, out)
}

fn takes_lock(out: &detrytus_tc::Output) -> bool {
    function_asm(&out.assembly, "main").iter().any(|l| l.contains("ll$lock"))
}

#[test]
fn a_relaxed_tryte_load_takes_no_lock() {
    // A single tryte is single-copy atomic (isa.md 5.5), so a Relaxed
    // load of one needs no lock around it (docs/rust.md, Atomics).
    for order in ["monotonic", "unordered", "syncscope(\"singlethread\") monotonic"] {
        let (src, out) = flag_load("i8", order);
        assert!(!takes_lock(&out), "{order}:\n{}", out.assembly);
        assert_eq!(run_text(&src), (1, String::new()), "{order}");
    }
}

#[test]
fn other_atomics_keep_the_lock() {
    // Acquire and stronger, and anything wider than a tryte (an i32 is
    // four tryte accesses, which can tear).
    for (ty, order) in [
        ("i8", "acquire"),
        ("i8", "seq_cst"),
        ("i8", "syncscope(\"singlethread\") acquire"),
        ("i32", "monotonic"),
        ("i16", "unordered"),
    ] {
        let (src, out) = flag_load(ty, order);
        assert!(takes_lock(&out), "{ty} {order}:\n{}", out.assembly);
        assert_eq!(run_text(&src), (1, String::new()), "{ty} {order}");
    }
    // A store or a read-modify-write, even Relaxed: a plain store could
    // land inside another hart's locked read-modify-write and be lost.
    for body in [
        "store atomic i8 2, ptr @flag monotonic, align 1",
        "%x = atomicrmw or ptr @flag, i8 2 monotonic, align 1",
        "%x = cmpxchg ptr @flag, i8 1, i8 3 monotonic monotonic, align 1",
    ] {
        let src = format!(
            "@flag = global i8 1, align 1\n\
             define i32 @main(i32 %argc, ptr %argv) {{\n\
             start:\n\
             \x20 {body}\n\
             \x20 ret i32 0\n}}\n"
        );
        let out = detrytus_tc::ll::translate_text(&src, &[]).unwrap_or_else(|e| panic!("{e}"));
        assert!(takes_lock(&out), "{body}:\n{}", out.assembly);
    }
}

#[test]
fn an_acquire_fence_orders_a_lock_free_relaxed_load() {
    // `while !READY.load(Relaxed) {} fence(Acquire); DATA` must see the
    // writer's DATA (Rust's fence-to-store synchronisation). A lock-free
    // `lt` of the flag and a later `lt` of the data are different
    // addresses, so isa.md 5.5 keeps them in order only through a fence,
    // `aq` or `rl` between them (rules 2 to 5); a branch orders only stores
    // (rule 7). So something ordering must lie between the two loads.
    let src = "@flag = global i8 0, align 1\n\
               @data = global i8 0, align 1\n\
               define i32 @main(i32 %argc, ptr %argv) {\n\
               start:\n\
               \x20 br label %spin\n\
               spin:\n\
               \x20 %v = load atomic i8, ptr @flag monotonic, align 1\n\
               \x20 %clear = icmp eq i8 %v, 0\n\
               \x20 br i1 %clear, label %spin, label %done\n\
               done:\n\
               \x20 fence acquire\n\
               \x20 %d = load i8, ptr @data, align 1\n\
               \x20 %r = zext i8 %d to i32\n\
               \x20 ret i32 %r\n}\n";
    let out = detrytus_tc::ll::translate_text(src, &[]).unwrap_or_else(|e| panic!("{e}"));
    let body = function_asm(&out.assembly, "main");
    let lt = |l: &&str| l.trim_start().starts_with("lt ");
    let first = body.iter().position(lt).expect("no load of the flag");
    let last = body.iter().rposition(lt).expect("no load of the data");
    assert!(first < last, "one load only:\n{}", out.assembly);
    // A locked flag load is ordered by the lock's own `aq` (the base
    // translation), which also passes.
    let locked = body[..first]
        .iter()
        .rev()
        .find(|l| !l.trim_start().starts_with("la "))
        .is_some_and(|l| l.contains("ll$lock"));
    let between = &body[first + 1..last];
    assert!(
        locked
            || between.iter().any(|l| {
                let l = l.trim_start();
                l.starts_with("fence") || l.contains("ll$lock") || l.contains(".aq")
            }),
        "nothing orders the flag load before the data load:\n{}",
        out.assembly
    );
}

/// `main` with one `fence` of `order` (syncscope included), and the
/// lines of its assembly.
fn fence_asm(order: &str) -> Vec<String> {
    let src = format!(
        "define i32 @main(i32 %argc, ptr %argv) {{\n\
         start:\n\
         \x20 fence {order}\n\
         \x20 ret i32 0\n}}\n"
    );
    let out = detrytus_tc::ll::translate_text(&src, &[]).unwrap_or_else(|e| panic!("{e}"));
    function_asm(&out.assembly, "main").iter().map(|l| l.trim().to_string()).collect()
}

#[test]
fn an_acquire_side_fence_is_a_fence_then_the_lock() {
    // A lock-free Relaxed load before the fence is ordered before the
    // lock's `amoswap.aq` only by the bare `fence`, so it must come
    // first (docs/rust.md, Atomics). `fence` alone: not fence.vm or
    // fence.i.
    for order in ["acquire", "acq_rel", "seq_cst"] {
        let body = fence_asm(order);
        let at = |f: &dyn Fn(&str) -> bool| body.iter().position(|l| f(l));
        let fence = at(&|l| l == "fence");
        let lock = at(&|l| l.contains("ll$lock"));
        let unlock = at(&|l| l.contains("ll$unlock"));
        assert!(
            matches!((fence, lock, unlock), (Some(f), Some(l), Some(u)) if f < l && l < u),
            "{order}:\n{}",
            body.join("\n")
        );
    }
    // A release fence orders through the unlocks of the locked stores
    // after it; within one thread nothing needs ordering.
    for order in
        ["release", "syncscope(\"singlethread\") acquire", "syncscope(\"singlethread\") seq_cst"]
    {
        let body = fence_asm(order);
        assert!(
            !body.iter().any(|l| l == "fence" || l.contains("ll$lock")),
            "{order}:\n{}",
            body.join("\n")
        );
    }
}

#[test]
fn a_relaxed_spin_loop_sees_another_hart_set_the_flag() {
    // Without the lock calls around it, a Relaxed load is an ordinary
    // load to the back end; it must still be made on every turn, or
    // main spins forever on the value it first saw. Hart -1 sets the
    // flag (tests/ll/harts.s) after a delay, so main turns many times.
    let src = "@flag = global i8 0, align 1\n\
               declare void @start_hart(ptr)\n\
               define void @set_flag() {\n\
               start:\n\
               \x20 br label %wait\n\
               wait:\n\
               \x20 %i = phi i32 [ 0, %start ], [ %n, %wait ]\n\
               \x20 %n = add i32 %i, 1\n\
               \x20 %more = icmp ult i32 %n, 300\n\
               \x20 br i1 %more, label %wait, label %set\n\
               set:\n\
               \x20 store atomic i8 1, ptr @flag release, align 1\n\
               \x20 ret void\n}\n\
               define i32 @main(i32 %argc, ptr %argv) {\n\
               start:\n\
               \x20 call void @start_hart(ptr @set_flag)\n\
               \x20 br label %spin\n\
               spin:\n\
               \x20 %turns = phi i32 [ 0, %start ], [ %t, %spin ]\n\
               \x20 %t = add i32 %turns, 1\n\
               \x20 %v = load atomic i8, ptr @flag monotonic, align 1\n\
               \x20 %clear = icmp eq i8 %v, 0\n\
               \x20 br i1 %clear, label %spin, label %done\n\
               done:\n\
               \x20 %waited = icmp ugt i32 %t, 10\n\
               \x20 %r = select i1 %waited, i32 0, i32 1\n\
               \x20 ret i32 %r\n}\n";
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ll");
    let includes = ["bare.s", "harts.s"].map(|f| dir.join(f).display().to_string());
    let out = detrytus_tc::ll::translate_text(src, &includes)
        .unwrap_or_else(|e| panic!("does not translate: {e}"));
    assert!(!takes_lock(&out), "the spin loop's load is locked:\n{}", out.assembly);
    // 0: the flag was seen clear for more than 10 turns, then set.
    assert_eq!(execute_on("input", out, 2), (0, String::new()));
}

#[test]
fn core_fmt_formats() {
    let (code, text) = run("fmt");
    assert_eq!(
        text,
        "2 -42 4000000000\n\
         12345678901234567890 -9876543210 deadbeef 0b101\n\
         [    ab] [7   ] [  mid  ] [-0003]\n\
         Point { x: 1, y: -2 } \"q\\\"s\" Some(3)\n"
    );
    assert_eq!(code, 0);
}

#[test]
fn alloc_vec_string_box_and_overflow_checks() {
    let (code, text) = run("alloc");
    assert_eq!(
        text,
        "8555 [0, 1, 4, 9] joined: <one> <two> <three> 2000000014\n\
         None Some(4200000000) None None 1e6a2c48 78563412 (-2147483648, true)\n\
         sorted true line 112 line 999\n"
    );
    assert_eq!(code, 0);
}

#[test]
fn trait_objects_and_function_pointers() {
    assert_eq!(run("dyn"), (0, "square rect square \n".into()));
}

fn refused(body: &str) -> String {
    let src = format!("define i32 @main(i32 %argc, ptr %argv) {{\nstart:\n{body}\n}}\n");
    match detrytus_tc::ll::translate_text(&src, &[]) {
        Ok(out) => panic!("translated, but should not have:\n{}", out.assembly),
        Err(e) => e.to_string(),
    }
}

#[test]
fn what_is_not_supported_yet_is_refused_by_name() {
    assert_eq!(
        refused("  %x = zext i32 %argc to i512\n  %y = trunc i512 %x to i32\n  ret i32 %y"),
        "input.ll:3: @main: 512-bit integers are not supported yet"
    );
    assert_eq!(
        refused("  %x = zext i32 %argc to i96\n  %y = udiv i96 %x, %x\n  ret i32 0"),
        "input.ll:4: @main: udiv of 96-bit integers is supported only by a constant below 2^25"
    );
    assert_eq!(
        refused("  %x = zext i32 %argc to i48\n  %y = udiv i48 %x, %x\n  ret i32 0"),
        "input.ll:4: @main: udiv of 48-bit integers is supported only by a constant below 2^25"
    );
    assert_eq!(
        refused("  %x = sitofp i32 %argc to half\n  ret i32 0"),
        "input.ll:3: @main: sitofp to half is not supported"
    );
    assert_eq!(
        refused("  %x = atomicrmw uinc_wrap ptr %argv, i32 1 seq_cst\n  ret i32 0"),
        "input.ll:3: @main: atomicrmw uinc_wrap is not supported"
    );
}

#[test]
fn a_program_needs_main() {
    let e = detrytus_tc::ll::translate_text("define void @start() {\n  ret void\n}\n", &[]);
    assert_eq!(e.unwrap_err().to_string(), "input.ll: no function main");
}

#[test]
fn private_names_of_two_modules_stay_apart() {
    // Both modules have an @alloc_0; each function must see its own.
    let dir = std::env::temp_dir().join(format!("detrytus-ll-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let a = dir.join("a.ll");
    let b = dir.join("b.ll");
    std::fs::write(
        &a,
        "@alloc_0 = private constant [1 x i8] c\"A\"\n\
         define i32 @main(i32 %argc, ptr %argv) {\n\
         \x20 %x = load i8, ptr @alloc_0\n\
         \x20 %y = call i32 @other()\n\
         \x20 %z = zext i8 %x to i32\n\
         \x20 %r = add i32 %y, %z\n\
         \x20 ret i32 %r\n}\n\
         declare i32 @other()\n",
    )
    .unwrap();
    std::fs::write(
        &b,
        "@alloc_0 = private constant [1 x i8] c\"\\01\"\n\
         define i32 @other() {\n\
         \x20 %x = load i8, ptr @alloc_0\n\
         \x20 %z = zext i8 %x to i32\n\
         \x20 ret i32 %z\n}\n",
    )
    .unwrap();
    let out = detrytus_tc::ll::translate(&[&a, &b], &[]).unwrap();
    assert!(out.assembly.contains("alloc_0:\n        .tryte 65"), "{}", out.assembly);
    assert!(out.assembly.contains("alloc_0.m1:\n        .tryte 1"), "{}", out.assembly);
}

#[test]
fn a_block_may_come_before_the_block_defining_what_it_uses() {
    // LLVM places blocks freely: here `late` uses %y from `def`, which
    // dominates it but is written after it.
    let src = "define i32 @main(i32 %argc, ptr %argv) {\n\
               start:\n  br label %def\n\
               late:\n  %z = add i32 %y, 1\n  ret i32 %z\n\
               def:\n  %y = add i32 %argc, 1\n  br label %late\n}\n";
    detrytus_tc::ll::translate_text(src, &[]).unwrap_or_else(|e| panic!("{e}"));
}

#[test]
fn a_number_as_a_pointer_in_data() {
    // A dangling NonNull, as an empty slice in a static has.
    let src = "@p = global { ptr, i32 } { ptr inttoptr (i32 1 to ptr), i32 0 }\n\
               define i32 @main(i32 %argc, ptr %argv) {\n\
               start:\n  %v = load ptr, ptr @p\n  %x = ptrtoint ptr %v to i32\n  ret i32 %x\n}\n";
    let out = detrytus_tc::ll::translate_text(src, &[]).unwrap_or_else(|e| panic!("{e}"));
    assert!(out.assembly.contains(".tryte 1, 0, 0, 0, 0, 0, 0, 0"), "{}", out.assembly);
}

// --no-binary-float (docs/rust.md, Floating point): code that would use
// the binary floating point coprocessor is refused, by function and IR
// line. Each module's double is made from main's argc with integer
// operations only, so nothing else in it touches the device.
fn no_binary_float() -> detrytus_tc::ll::Options {
    detrytus_tc::ll::Options { no_binary_float: true, ..Default::default() }
}

/// A module whose main makes double `%d` and then runs `line` (line 5).
fn with_double(line: &str, extra: &str) -> String {
    format!(
        "define i32 @main(i32 %argc, ptr %argv) {{\n\
         start:\n\
         \x20 %w = sext i32 %argc to i64\n\
         \x20 %d = bitcast i64 %w to double\n\
         \x20 {line}\n\
         \x20 ret i32 0\n}}\n{extra}"
    )
}

/// What translating `src` under --no-binary-float refused: file, line
/// and message. It translates without the option.
fn refused_float(src: &str) -> (String, usize, String) {
    detrytus_tc::ll::translate_text(src, &[]).unwrap_or_else(|e| panic!("without: {e}"));
    let e = detrytus_tc::ll::translate_text_with(src, &[], &no_binary_float())
        .map(drop)
        .expect_err("refused");
    (e.file, e.line, e.message)
}

const SUM: &str = "define double @sum(double %a, double %b) {\n\
                   start:\n\
                   \x20 %s = fadd double %a, %b\n\
                   \x20 ret double %s\n}\n";

#[test]
fn no_binary_float_refuses_a_float_operation_by_function() {
    let src = with_double("%x = call double @sum(double %d, double %d)", SUM);
    let want = "@sum: uses the binary floating point coprocessor (--no-binary-float): \
                %s = fadd double %a, %b";
    assert_eq!(refused_float(&src), ("input.ll".into(), 10, want.into()));
}

#[test]
fn no_binary_float_refuses_a_conversion() {
    let src = with_double("%n = fptosi double %d to i32", "");
    let want = "@main: uses the binary floating point coprocessor (--no-binary-float): \
                %n = fptosi double %d to i32";
    assert_eq!(refused_float(&src), ("input.ll".into(), 5, want.into()));
}

#[test]
fn no_binary_float_refuses_a_call_into_the_float_library() {
    // llvm.floor is lower/float.ll's floor, whose arithmetic is the
    // device's.
    let src = with_double(
        "%r = call double @llvm.floor.f64(double %d)",
        "declare double @llvm.floor.f64(double)\n",
    );
    let want = "@main: calls @floor (lower/float.ll), which uses the binary floating \
                point coprocessor (--no-binary-float): %r = call double @llvm.floor.f64(double %d)";
    assert_eq!(refused_float(&src), ("input.ll".into(), 5, want.into()));
}

#[test]
fn no_binary_float_passes_what_is_not_emitted_or_not_the_device() {
    // @sum is in the module but main does not reach it, so it is not
    // translated; with it as the root it is refused. fneg is a sign bit
    // flipped in the integer, and frem on doubles lower/float.ll's fmod,
    // long division in integers: the device sees neither.
    let src = with_double("%x = fneg double %d\n  %y = frem double %x, %d", SUM);
    detrytus_tc::ll::translate_text_with(&src, &[], &no_binary_float())
        .unwrap_or_else(|e| panic!("refused: {e}"));
    let rooted = detrytus_tc::ll::Options { roots: vec!["sum".into()], ..no_binary_float() };
    let e =
        detrytus_tc::ll::translate_text_with(&src, &[], &rooted).map(drop).expect_err("refused");
    assert_eq!((e.line, e.message.starts_with("@sum: uses the binary")), (11, true), "{e}");
}

#[test]
fn no_binary_float_refuses_a_float_library_function_reached_otherwise() {
    // Its address taken, never called: no program function names it in
    // a call, so the refusal is at @floor itself, in lower/float.ll, with
    // its IR line (Granny's review of 358a35f: this panicked).
    let src = "@hook = global ptr null\n\
               define i32 @main(i32 %argc, ptr %argv) {\n\
               start:\n\
               \x20 store ptr @floor, ptr @hook\n\
               \x20 ret i32 0\n}\n\
               declare double @floor(double)\n";
    let refused = std::panic::catch_unwind(|| refused_float(src)).expect("no panic");
    let (file, _, message) = refused;
    let prefix = "@floor: uses the binary floating point coprocessor (--no-binary-float): ";
    let text = message.strip_prefix(prefix).unwrap_or_else(|| panic!("{message}"));
    assert_eq!(file, "lower/float.ll");
    assert!(!text.is_empty() && text.contains('='), "{message}");
}

#[test]
fn a_pointer_may_be_negative_with_signed_pointers() {
    // Pointers are signed: an address below zero (a kernel's, a device
    // page's) is 32 bits of two's complement in memory and in integers,
    // and the address again when loaded or cast back (docs/rust.md,
    // Pointers). Each failed check sets a bit of the exit code.
    let src = "@g = global [4 x i8] zeroinitializer, align 4\n\
               @slot = global ptr null, align 4\n\
               @cell = global ptr getelementptr (i8, ptr @g, i32 -100000), align 4\n\
               @num = global ptr inttoptr (i32 -5 to ptr), align 4\n\
               define i32 @main(i32 %argc, ptr %argv) {\n\
               start:\n\
               \x20 %p = getelementptr i8, ptr @g, i32 -100000\n\
               \x20 store volatile ptr %p, ptr @slot\n\
               \x20 %q = load volatile ptr, ptr @slot\n\
               \x20 %ok1 = icmp eq ptr %p, %q\n\
               \x20 %x = ptrtoint ptr %q to i32\n\
               \x20 %ok2 = icmp ugt i32 %x, 4000000000\n\
               \x20 %r = inttoptr i32 %x to ptr\n\
               \x20 %ok3 = icmp eq ptr %r, %p\n\
               \x20 %c = load volatile ptr, ptr @cell\n\
               \x20 %ok4 = icmp eq ptr %c, %p\n\
               \x20 %n = load volatile ptr, ptr @num\n\
               \x20 %y = ptrtoint ptr %n to i64\n\
               \x20 %ok5 = icmp eq i64 %y, 4294967291\n\
               \x20 %ok6 = icmp ult ptr %p, @g\n\
               \x20 %z = inttoptr i64 %y to ptr\n\
               \x20 %d = getelementptr i8, ptr %z, i32 5\n\
               \x20 %ok7 = icmp eq ptr %d, null\n\
               \x20 %b1 = select i1 %ok1, i32 0, i32 1\n\
               \x20 %b2 = select i1 %ok2, i32 0, i32 2\n\
               \x20 %b3 = select i1 %ok3, i32 0, i32 4\n\
               \x20 %b4 = select i1 %ok4, i32 0, i32 8\n\
               \x20 %b5 = select i1 %ok5, i32 0, i32 16\n\
               \x20 %b6 = select i1 %ok6, i32 0, i32 32\n\
               \x20 %b7 = select i1 %ok7, i32 0, i32 64\n\
               \x20 %s1 = or i32 %b1, %b2\n\
               \x20 %s2 = or i32 %s1, %b3\n\
               \x20 %s3 = or i32 %s2, %b4\n\
               \x20 %s4 = or i32 %s3, %b5\n\
               \x20 %s5 = or i32 %s4, %b6\n\
               \x20 %s6 = or i32 %s5, %b7\n\
               \x20 ret i32 %s6\n}\n";
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ll");
    let bare = dir.join("bare.s").display().to_string();
    let options = detrytus_tc::ll::Options { signed_pointers: true, ..Default::default() };
    let out = detrytus_tc::ll::translate_text_with(src, &[bare], &options)
        .unwrap_or_else(|e| panic!("does not translate: {e}"));
    assert_eq!(execute("input", out), (0, String::new()));
    // Without --signed-pointers, a pointer is unsigned, as a program
    // running above 0 needs no more: the same checks fail.
    assert_ne!(run_text(src).0, 0);
}

#[test]
fn a_constant_offset_past_an_immediate_goes_through_a_register() {
    // getelementptr folds constant offsets into an address's offset; one
    // past 16 trits (a kernel subtracting a region's base) cannot be an
    // addi's or a load's immediate, so it goes into the base instead.
    let src = "define i32 @main(i32 %argc, ptr %argv) {\n\
               start:\n\
               \x20 %buf = alloca [4 x i8], align 4\n\
               \x20 store i8 7, ptr %buf\n\
               \x20 %far = getelementptr i8, ptr %buf, i32 -129140163\n\
               \x20 %back = getelementptr i8, ptr %far, i32 129140163\n\
               \x20 %v = load i8, ptr %back\n\
               \x20 %a = ptrtoint ptr %far to i32\n\
               \x20 %b = ptrtoint ptr %buf to i32\n\
               \x20 %d = sub i32 %b, %a\n\
               \x20 %ok = icmp eq i32 %d, 129140163\n\
               \x20 %r = select i1 %ok, i8 %v, i8 0\n\
               \x20 %rr = zext i8 %r to i32\n\
               \x20 %ret = sub i32 %rr, 7\n\
               \x20 ret i32 %ret\n\
               }\n";
    assert_eq!(run_text(src), (0, String::new()));
}

#[test]
fn an_odd_sized_integer_touches_only_its_own_bytes() {
    // LLVM loads and stores an i24 as 3 bytes and an i56 as 7, though
    // each takes 4 or 8 in an array; SROA makes them of a struct's
    // padding (an enum tag's neighbours). Reading a fourth byte made a
    // String's capacity look like an enum's niche.
    let src = "define i32 @main(i32 %argc, ptr %argv) {\n\
               start:\n\
               \x20 %buf = alloca [16 x i8], align 4\n\
               \x20 store i64 -1, ptr %buf\n\
               \x20 %hi = getelementptr inbounds i8, ptr %buf, i32 8\n\
               \x20 store i64 -1, ptr %hi\n\
               \x20 %p1 = getelementptr inbounds i8, ptr %buf, i32 1\n\
               \x20 store i24 0, ptr %p1\n\
               \x20 %b4p = getelementptr inbounds i8, ptr %buf, i32 4\n\
               \x20 %b4 = load i8, ptr %b4p\n\
               \x20 %w = load i32, ptr %buf\n\
               \x20 store i24 5, ptr %p1\n\
               \x20 %a = load i24, ptr %p1\n\
               \x20 store i56 0, ptr %hi\n\
               \x20 %b15p = getelementptr inbounds i8, ptr %buf, i32 15\n\
               \x20 %b15 = load i8, ptr %b15p\n\
               \x20 store i8 9, ptr %b15p\n\
               \x20 %c = load i56, ptr %hi\n\
               \x20 %ok1 = icmp eq i8 %b4, -1\n\
               \x20 %ok2 = icmp eq i32 %w, 255\n\
               \x20 %ok3 = icmp eq i24 %a, 5\n\
               \x20 %ok4 = icmp eq i8 %b15, -1\n\
               \x20 %ok5 = icmp eq i56 %c, 0\n\
               \x20 %e1 = select i1 %ok1, i32 0, i32 1\n\
               \x20 %e2 = select i1 %ok2, i32 0, i32 2\n\
               \x20 %e3 = select i1 %ok3, i32 0, i32 4\n\
               \x20 %e4 = select i1 %ok4, i32 0, i32 8\n\
               \x20 %e5 = select i1 %ok5, i32 0, i32 16\n\
               \x20 %s1 = or i32 %e1, %e2\n\
               \x20 %s2 = or i32 %s1, %e3\n\
               \x20 %s3 = or i32 %s2, %e4\n\
               \x20 %s4 = or i32 %s3, %e5\n\
               \x20 ret i32 %s4\n}\n";
    assert_eq!(run_text(src), (0, String::new()));
}

#[test]
fn a_switch_on_a_wide_integer_matches_every_limb() {
    // LLVM turns a chain of comparisons into a switch on the type it has,
    // i64 or narrower odd widths such as i63 (a match on a kernel word).
    // A case matches only when both 32-bit limbs do: 2^32 and 0 share a
    // low limb, -3 and 2^32 - 3 share one too.
    let src = "define i32 @pick(i64 %x) {\n\
               start:\n\
               \x20 switch i64 %x, label %other [\n\
               \x20   i64 -3, label %a\n\
               \x20   i64 4294967296, label %b\n\
               \x20   i64 5, label %c\n\
               \x20 ]\n\
               a:\n  ret i32 1\n\
               b:\n  ret i32 2\n\
               c:\n  ret i32 3\n\
               other:\n  ret i32 0\n}\n\
               define i32 @narrow(i64 %x) {\n\
               start:\n\
               \x20 %t = trunc i64 %x to i63\n\
               \x20 switch i63 %t, label %no [\n\
               \x20   i63 -9, label %yes\n\
               \x20 ]\n\
               yes:\n  ret i32 1\n\
               no:\n  ret i32 0\n}\n\
               define i32 @main(i32 %argc, ptr %argv) {\n\
               start:\n\
               \x20 %r1 = call i32 @pick(i64 -3)\n\
               \x20 %r2 = call i32 @pick(i64 4294967296)\n\
               \x20 %r3 = call i32 @pick(i64 5)\n\
               \x20 %r4 = call i32 @pick(i64 0)\n\
               \x20 %r5 = call i32 @pick(i64 4294967293)\n\
               \x20 %r6 = call i32 @pick(i64 4294967301)\n\
               \x20 %r7 = call i32 @narrow(i64 -9)\n\
               \x20 %r8 = call i32 @narrow(i64 9)\n\
               \x20 %s1 = mul i32 %r1, 1\n\
               \x20 %s2 = mul i32 %r2, 10\n\
               \x20 %s3 = mul i32 %r3, 100\n\
               \x20 %s4 = mul i32 %r4, 1000\n\
               \x20 %s5 = mul i32 %r5, 10000\n\
               \x20 %s6 = mul i32 %r6, 100000\n\
               \x20 %s7 = mul i32 %r7, 1000000\n\
               \x20 %s8 = mul i32 %r8, 10000000\n\
               \x20 %t1 = add i32 %s1, %s2\n\
               \x20 %t2 = add i32 %t1, %s3\n\
               \x20 %t3 = add i32 %t2, %s4\n\
               \x20 %t4 = add i32 %t3, %s5\n\
               \x20 %t5 = add i32 %t4, %s6\n\
               \x20 %t6 = add i32 %t5, %s7\n\
               \x20 %t7 = add i32 %t6, %s8\n\
               \x20 ret i32 %t7\n}\n";
    assert_eq!(run_text(src), (1_000_321, String::new()));
}

#[test]
fn i64s_and_i32_fields_load_and_store_through_binary_instructions() {
    // Each 4-byte limb is one bld or bst (isa.md 7.8). Bytes 01 82 02 FF
    // 80 7F A5 C8 (low first) use the whole 0..255 range and differ in
    // every position, so a limb or a byte out of order shows. Each
    // access sits at offsets 1, 2 and 3, every residue mod 3, so the
    // bytes straddle words differently.
    //
    // `low` reads an i64 and uses only its low limb while more values
    // are live than there are registers, so the allocator spills around
    // the loads.
    const SEEDS: i32 = 20;
    const C: i64 = -3_988_641_702_955_810_303;
    const LO: i32 = -16_612_863;
    const HI: i32 = -928_678_016;
    let mut src = format!("@seeds = global [{SEEDS} x i32] [");
    src += &(1..=SEEDS).map(|k| format!("i32 {k}")).collect::<Vec<_>>().join(", ");
    src += "]\ndefine i32 @low(ptr %p) {\nstart:\n";
    for k in 0..SEEDS {
        src += &format!(
            "  %sp{k} = getelementptr inbounds i8, ptr @seeds, i32 {}\n  %s{k} = load i32, ptr %sp{k}\n",
            4 * k
        );
    }
    src += "  %x = load i64, ptr %p\n  %l = trunc i64 %x to i32\n  %sum0 = add i32 %s0, %l\n";
    for k in 1..SEEDS {
        src += &format!("  %sum{k} = add i32 %sum{}, %s{k}\n", k - 1);
    }
    src += &format!("  ret i32 %sum{}\n}}\n", SEEDS - 1);
    src += "define i32 @main(i32 %argc, ptr %argv) {\nstart:\n";
    src += "  %buf = alloca [24 x i8], align 8\n";
    let mut checks = Vec::new();
    for off in 1..=3 {
        // A whole i64 stored and read back, then read by its parts.
        src += &format!(
            "  %p{off} = getelementptr inbounds i8, ptr %buf, i32 {off}\n\
             \x20 store i64 {C}, ptr %p{off}\n\
             \x20 %x{off} = load i64, ptr %p{off}\n\
             \x20 %b{off} = load i8, ptr %p{off}\n\
             \x20 %hp{off} = getelementptr inbounds i8, ptr %p{off}, i32 4\n\
             \x20 %h{off} = load i32, ptr %hp{off}\n\
             \x20 %t{off} = getelementptr inbounds i8, ptr %p{off}, i32 7\n\
             \x20 %top{off} = load i8, ptr %t{off}\n"
        );
        checks.push(format!("icmp eq i64 %x{off}, {C}"));
        checks.push(format!("icmp eq i8 %b{off}, 1"));
        checks.push(format!("icmp eq i32 %h{off}, {HI}"));
        checks.push(format!("icmp eq i8 %top{off}, -56"));
        // Its parts stored apart and read back whole, and as a pair of
        // i32 fields.
        src += &format!(
            "  %q{off} = getelementptr inbounds i8, ptr %buf, i32 {}\n\
             \x20 store i32 {LO}, ptr %q{off}\n\
             \x20 %qh{off} = getelementptr inbounds i8, ptr %q{off}, i32 4\n\
             \x20 store i32 {HI}, ptr %qh{off}\n\
             \x20 %y{off} = load i64, ptr %q{off}\n\
             \x20 %f{off} = load {{ i32, i32 }}, ptr %q{off}\n\
             \x20 %flo{off} = extractvalue {{ i32, i32 }} %f{off}, 0\n\
             \x20 %fhi{off} = extractvalue {{ i32, i32 }} %f{off}, 1\n",
            off + 9
        );
        checks.push(format!("icmp eq i64 %y{off}, {C}"));
        checks.push(format!("icmp eq i32 %flo{off}, {LO}"));
        checks.push(format!("icmp eq i32 %fhi{off}, {HI}"));
    }
    // Nothing stored after it overlaps the i64 at %p3.
    src += "  %low = call i32 @low(ptr %p3)\n";
    checks.push(format!("icmp eq i32 %low, {}", LO + SEEDS * (SEEDS + 1) / 2));
    // Each failed check sets its own bit.
    src += "  %e0 = add i32 0, 0\n";
    for (i, c) in checks.iter().enumerate() {
        src += &format!(
            "  %ok{i} = {c}\n  %bit{i} = select i1 %ok{i}, i32 0, i32 {}\n  %e{} = or i32 %e{i}, %bit{i}\n",
            1 << i,
            i + 1
        );
    }
    src += &format!("  ret i32 %e{}\n}}\n", checks.len());

    let bare = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ll/bare.s").display().to_string();
    let out = detrytus_tc::ll::translate_text(&src, &[bare])
        .unwrap_or_else(|e| panic!("does not translate: {e}"));
    for wanted in ["        bld   ", "        bst   ", "\nlow:"] {
        assert!(out.assembly.contains(wanted), "no `{wanted}`:\n{}", out.assembly);
    }
    assert!(!out.assembly.contains("ll$ld4"), "a helper for 4 bytes:\n{}", out.assembly);
    let (code, text) = execute("input", out);
    assert_eq!((code, text.as_str()), (0, ""), "failed checks (bits): {code:#b}");
}

#[test]
fn a_binary_store_is_seen_by_the_next_byte_load() {
    // A byte of a global, loaded, then overwritten by a 4-byte store:
    // loading the byte again must not reuse the first load.
    let src = "@g = global [4 x i8] c\"\\01\\02\\03\\04\"\n\
               define i32 @main(i32 %argc, ptr %argv) {\n\
               start:\n\
               \x20 %a = load i8, ptr @g\n\
               \x20 store i32 -1, ptr @g\n\
               \x20 %b = load i8, ptr @g\n\
               \x20 %a32 = zext i8 %a to i32\n\
               \x20 %b32 = zext i8 %b to i32\n\
               \x20 %r = add i32 %a32, %b32\n\
               \x20 ret i32 %r\n}\n";
    assert_eq!(run_text(src), (256, String::new()));
}

/// IR run with `options` on the bare machine.
fn run_text_with(src: &str, options: &detrytus_tc::ll::Options) -> (i64, String) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ll");
    let bare = dir.join("bare.s").display().to_string();
    let out = detrytus_tc::ll::translate_text_with(src, &[bare], options)
        .unwrap_or_else(|e| panic!("does not translate: {e}"));
    execute("input", out)
}

#[test]
fn words_and_privileged_instructions_as_builtins() {
    // A word is an i64 on the Rust side. Each failed check sets a bit
    // of the exit code. 2192 is sscratch; @testwords two aligned words
    // in bare.s.
    let src = "@testwords = external global [6 x i8]\n\
               declare i64 @detrytus.lw(ptr)\n\
               declare void @detrytus.sw(ptr, i64)\n\
               declare i64 @detrytus.csrr(i32)\n\
               declare void @detrytus.csrw(i32, i64)\n\
               declare i64 @detrytus.tex(i64, i32, i32)\n\
               declare i64 @detrytus.tins(i64, i64, i32, i32)\n\
               define i32 @main(i32 %argc, ptr %argv) {\n\
               start:\n\
               \x20 %w2 = getelementptr i8, ptr @testwords, i32 3\n\
               \x20 call void @detrytus.sw(ptr @testwords, i64 -3000000000000)\n\
               \x20 call void @detrytus.sw(ptr %w2, i64 3812798742493)\n\
               \x20 %a = call i64 @detrytus.lw(ptr @testwords)\n\
               \x20 %b = call i64 @detrytus.lw(ptr %w2)\n\
               \x20 %ok1 = icmp eq i64 %a, -3000000000000\n\
               \x20 %ok2 = icmp eq i64 %b, 3812798742493\n\
               \x20 call void @detrytus.csrw(i32 2192, i64 -123456789012)\n\
               \x20 %c = call i64 @detrytus.csrr(i32 2192)\n\
               \x20 %ok3 = icmp eq i64 %c, -123456789012\n\
               \x20 call void @detrytus.csrw(i32 2192, i64 0)\n\
               \x20 %z = call i64 @detrytus.csrr(i32 2192)\n\
               \x20 %ok4 = icmp eq i64 %z, 0\n\
               \x20 %f = call i64 @detrytus.tex(i64 -486, i32 5, i32 2)\n\
               \x20 %ok5 = icmp eq i64 %f, -2\n\
               \x20 %g = call i64 @detrytus.tins(i64 1, i64 -2, i32 5, i32 2)\n\
               \x20 %ok6 = icmp eq i64 %g, -485\n\
               \x20 %small = call i64 @detrytus.tex(i64 %a, i32 0, i32 27)\n\
               \x20 %ok7 = icmp eq i64 %small, -3000000000000\n\
               \x20 %b1 = select i1 %ok1, i32 0, i32 1\n\
               \x20 %b2 = select i1 %ok2, i32 0, i32 2\n\
               \x20 %b3 = select i1 %ok3, i32 0, i32 4\n\
               \x20 %b4 = select i1 %ok4, i32 0, i32 8\n\
               \x20 %b5 = select i1 %ok5, i32 0, i32 16\n\
               \x20 %b6 = select i1 %ok6, i32 0, i32 32\n\
               \x20 %b7 = select i1 %ok7, i32 0, i32 64\n\
               \x20 %s1 = or i32 %b1, %b2\n\
               \x20 %s2 = or i32 %s1, %b3\n\
               \x20 %s3 = or i32 %s2, %b4\n\
               \x20 %s4 = or i32 %s3, %b5\n\
               \x20 %s5 = or i32 %s4, %b6\n\
               \x20 %s6 = or i32 %s5, %b7\n\
               \x20 ret i32 %s6\n}\n";
    assert_eq!(run_text_with(src, &Default::default()), (0, String::new()));
}

#[test]
fn words_near_the_most_negative_come_back_whole() {
    // A word within 2^32 of -(3^27 - 1)/2 once came back 1775 * 2^32
    // too big: splitting it into limbs took its low limb away first,
    // which went past the bottom of a word and wrapped (trylobite's file
    // server wrote such a node sum). Each failed check sets a bit of the
    // exit code; lw, tex and csrr all split a word.
    let src = "@testwords = external global [6 x i8]\n\
               declare i64 @detrytus.lw(ptr)\n\
               declare void @detrytus.sw(ptr, i64)\n\
               declare i64 @detrytus.csrr(i32)\n\
               declare void @detrytus.csrw(i32, i64)\n\
               declare i64 @detrytus.tex(i64, i32, i32)\n\
               define i32 @main(i32 %argc, ptr %argv) {\n\
               start:\n\
               \x20 %w2 = getelementptr i8, ptr @testwords, i32 3\n\
               \x20 call void @detrytus.sw(ptr @testwords, i64 -3812798742493)\n\
               \x20 call void @detrytus.sw(ptr %w2, i64 -3811482241349)\n\
               \x20 %a = call i64 @detrytus.lw(ptr @testwords)\n\
               \x20 %b = call i64 @detrytus.lw(ptr %w2)\n\
               \x20 %ok1 = icmp eq i64 %a, -3812798742493\n\
               \x20 %ok2 = icmp eq i64 %b, -3811482241349\n\
               \x20 %c = call i64 @detrytus.tex(i64 %b, i32 0, i32 27)\n\
               \x20 %ok3 = icmp eq i64 %c, -3811482241349\n\
               \x20 call void @detrytus.csrw(i32 2192, i64 -3808503775198)\n\
               \x20 %d = call i64 @detrytus.csrr(i32 2192)\n\
               \x20 %ok4 = icmp eq i64 %d, -3808503775198\n\
               \x20 %b1 = select i1 %ok1, i32 0, i32 1\n\
               \x20 %b2 = select i1 %ok2, i32 0, i32 2\n\
               \x20 %b3 = select i1 %ok3, i32 0, i32 4\n\
               \x20 %b4 = select i1 %ok4, i32 0, i32 8\n\
               \x20 %s1 = or i32 %b1, %b2\n\
               \x20 %s2 = or i32 %s1, %b3\n\
               \x20 %s3 = or i32 %s2, %b4\n\
               \x20 ret i32 %s3\n}\n";
    assert_eq!(run_text_with(src, &Default::default()), (0, String::new()));
}

#[test]
fn lw32_reads_a_small_word_as_an_i32() {
    // A word that fits an i32, negative or not, comes back as that i32;
    // 7 when every check holds.
    let src = "@testwords = external global [6 x i8]\n\
               declare void @detrytus.sw(ptr, i64)\n\
               declare i32 @detrytus.lw32(ptr)\n\
               define i32 @main(i32 %argc, ptr %argv) {\n\
               start:\n\
               \x20 %w2 = getelementptr i8, ptr @testwords, i32 3\n\
               \x20 call void @detrytus.sw(ptr @testwords, i64 -9)\n\
               \x20 call void @detrytus.sw(ptr %w2, i64 2147483647)\n\
               \x20 %a = call i32 @detrytus.lw32(ptr @testwords)\n\
               \x20 %b = call i32 @detrytus.lw32(ptr %w2)\n\
               \x20 %ok1 = icmp eq i32 %a, -9\n\
               \x20 %ok2 = icmp slt i32 %a, 0\n\
               \x20 %ok3 = icmp eq i32 %b, 2147483647\n\
               \x20 %b1 = select i1 %ok1, i32 1, i32 0\n\
               \x20 %b2 = select i1 %ok2, i32 2, i32 0\n\
               \x20 %b3 = select i1 %ok3, i32 4, i32 0\n\
               \x20 %s1 = or i32 %b1, %b2\n\
               \x20 %s2 = or i32 %s1, %b3\n\
               \x20 ret i32 %s2\n}\n";
    assert_eq!(run_text_with(src, &Default::default()), (7, String::new()));
}

#[test]
fn builtins_that_only_assemble() {
    // wfi may wait for an interrupt the bare machine never raises, so
    // these are only translated and assembled.
    let src = "declare void @detrytus.wfi()\n\
               declare void @detrytus.fence.vm(ptr, i64)\n\
               define i32 @main(i32 %argc, ptr %argv) {\n\
               start:\n\
               \x20 call void @detrytus.fence.vm(ptr null, i64 0)\n\
               \x20 call void @detrytus.fence.vm(ptr %argv, i64 7)\n\
               \x20 call void @detrytus.wfi()\n\
               \x20 ret i32 0\n}\n";
    let out = detrytus_tc::ll::translate_text(src, &[]).unwrap_or_else(|e| panic!("{e}"));
    assert!(out.assembly.contains("fence.vm zero, zero"), "{}", out.assembly);
    assert!(out.assembly.contains("wfi"), "{}", out.assembly);
    detrytus_asm::assemble(&out.assembly, None).unwrap_or_else(|e| panic!("{e}"));
}

#[test]
fn a_builtin_needs_constants_where_the_instruction_does() {
    let src = "declare i64 @detrytus.csrr(i32)\n\
               define i32 @main(i32 %argc, ptr %argv) {\n\
               start:\n\
               \x20 %c = call i64 @detrytus.csrr(i32 %argc)\n\
               \x20 ret i32 0\n}\n";
    let e = detrytus_tc::ll::translate_text(src, &[]).expect_err("refused").to_string();
    assert!(e.contains("must be a constant number"), "{e}");
}

#[test]
fn roots_instead_of_main_and_data_in_its_own_section() {
    // A kernel: entry points its assembly calls, no main, and its data
    // in a section of its own.
    let src = "@count = global i32 0, align 4\n\
               define void @tick() {\n\
               start:\n  %v = load i32, ptr @count\n  %w = add i32 %v, 1\n\
               \x20 store i32 %w, ptr @count\n  ret void\n}\n\
               define i32 @unused() {\nstart:\n  ret i32 7\n}\n";
    let options = detrytus_tc::ll::Options {
        roots: vec!["tick".into()],
        sections: Some(("kcode".into(), "kdata".into())),
        ..Default::default()
    };
    let out =
        detrytus_tc::ll::translate_text_with(src, &[], &options).unwrap_or_else(|e| panic!("{e}"));
    let a = &out.assembly;
    assert!(a.contains("tick:") && !a.contains("unused:"), "{a}");
    let (code, data) = (a.find(".section kcode").unwrap(), a.find(".section kdata").unwrap());
    assert!(code < a.find("tick:").unwrap() && a.find("tick:").unwrap() < data, "{a}");
    assert!(data < a.find("count:").unwrap(), "{a}");
    assert!(a.trim_end().ends_with(".section kcode"), "{a}");
    let missing = detrytus_tc::ll::Options { roots: vec!["nothing".into()], ..Default::default() };
    let e = detrytus_tc::ll::translate_text_with(src, &[], &missing).expect_err("refused");
    assert!(e.to_string().contains("no function nothing"), "{e}");
}

#[test]
fn flat_map_scans_every_inner_item() {
    let (code, text) = run("flatmap");
    assert_eq!(text, "111010/111010\n243 21\n");
    assert_eq!(code, 0);
}

/// A static one crate defines and a crate read after it only declares
/// (`external global`) is the definition: the declaration does not
/// replace it, whatever order the modules come in.
#[test]
fn a_later_declaration_keeps_the_definition() {
    let dir = std::env::temp_dir().join(format!("detrytus-ll-decl-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let defines = dir.join("defines.ll");
    let declares = dir.join("declares.ll");
    std::fs::write(
        &defines,
        "@G = dso_local global i32 42, align 4\n\
         define i32 @main(i32 %argc, ptr %argv) {\nstart:\n  %v = load i32, ptr @G, align 4\n  %r = sub i32 %v, 42\n  ret i32 %r\n}\n",
    )
    .unwrap();
    std::fs::write(&declares, "@G = external dso_local global i32\n").unwrap();
    let bare = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ll/bare.s").display().to_string();
    for order in [[&defines, &declares], [&declares, &defines]] {
        let paths: Vec<&Path> = order.iter().map(|p| p.as_path()).collect();
        let out = detrytus_tc::ll::translate(&paths, std::slice::from_ref(&bare))
            .unwrap_or_else(|e| panic!("does not translate: {e}"));
        assert_eq!(execute("input", out), (0, String::new()));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_sext_of_a_constant_negative_address_is_that_address() {
    // With --signed-pointers, @g - 100000 is below 0. Its i32 bits,
    // sign-extended, are the address again, whether the i32 comes from
    // an instruction (%x) or a constant expression (%a). Bit 1: the
    // limbs differ (icmp); bit 2: the words differ (a builtin).
    let src = "@g = global [4 x i8] zeroinitializer, align 4\n\
               define i32 @main(i32 %argc, ptr %argv) {\n\
               start:\n\
               \x20 %p = getelementptr i8, ptr @g, i32 -100000\n\
               \x20 %x = ptrtoint ptr %p to i32\n\
               \x20 %a = sext i32 ptrtoint (ptr getelementptr (i8, ptr @g, i32 -100000) to i32) to i64\n\
               \x20 %b = sext i32 %x to i64\n\
               \x20 %ok1 = icmp eq i64 %a, %b\n\
               \x20 %wa = call i64 @detrytus.wadd(i64 %a, i64 0)\n\
               \x20 %wb = call i64 @detrytus.wadd(i64 %b, i64 0)\n\
               \x20 %ok2 = icmp eq i64 %wa, %wb\n\
               \x20 %b1 = select i1 %ok1, i32 0, i32 1\n\
               \x20 %b2 = select i1 %ok2, i32 0, i32 2\n\
               \x20 %r = or i32 %b1, %b2\n\
               \x20 ret i32 %r\n}\n\
               declare i64 @detrytus.wadd(i64, i64)\n";
    let options = detrytus_tc::ll::Options { signed_pointers: true, ..Default::default() };
    assert_eq!(run_text_with(src, &options), (0, String::new()));
}

#[test]
fn a_sext_of_a_selected_constant_negative_address_is_that_address() {
    // The same address reaching the sext through a select of i32, so a
    // fix that only refuses constant operands of the cast is not enough.
    let src = "@g = global [4 x i8] zeroinitializer, align 4\n\
               define i32 @main(i32 %argc, ptr %argv) {\n\
               start:\n\
               \x20 %p = getelementptr i8, ptr @g, i32 -100000\n\
               \x20 %x = ptrtoint ptr %p to i32\n\
               \x20 %c = icmp ne i32 %argc, 12345\n\
               \x20 %s = select i1 %c, i32 ptrtoint (ptr getelementptr (i8, ptr @g, i32 -100000) to i32), i32 0\n\
               \x20 %a = sext i32 %s to i64\n\
               \x20 %b = sext i32 %x to i64\n\
               \x20 %ok1 = icmp eq i64 %a, %b\n\
               \x20 %wa = call i64 @detrytus.wadd(i64 %a, i64 0)\n\
               \x20 %wb = call i64 @detrytus.wadd(i64 %b, i64 0)\n\
               \x20 %ok2 = icmp eq i64 %wa, %wb\n\
               \x20 %b1 = select i1 %ok1, i32 0, i32 1\n\
               \x20 %b2 = select i1 %ok2, i32 0, i32 2\n\
               \x20 %r = or i32 %b1, %b2\n\
               \x20 ret i32 %r\n}\n\
               declare i64 @detrytus.wadd(i64, i64)\n";
    let options = detrytus_tc::ll::Options { signed_pointers: true, ..Default::default() };
    assert_eq!(run_text_with(src, &options), (0, String::new()));
}

/// The exit code and steps of IR run on the bare machine.
fn run_steps(src: &str) -> (i64, u64) {
    let out = translate_bare(src);
    let image = detrytus_asm::assemble(&out.assembly, Some("input.s"))
        .unwrap_or_else(|e| panic!("does not assemble: {e}\n{}", out.assembly));
    let mut machine = Machine::with_harts(10, 1, 1);
    for (addr, tryte) in image.trytes {
        machine.bus.poke(addr, tryte);
    }
    match machine.run(5_000_000) {
        Outcome::Exit { code, steps } => (code, steps),
        other => panic!("{other:?}\n{}", out.assembly),
    }
}

/// IR whose 1,000-turn loop adds to an i64 a word made before the loop:
/// a sext of an i32.
const HOISTED_SEXT: &str = "\
               define i32 @id32(i32 %v) noinline {\n\
               start:\n\
               \x20 ret i32 %v\n\
               }\n\
               define i32 @main(i32 %argc, ptr %argv) {\n\
               start:\n\
               \x20 %x = call i32 @id32(i32 -3)\n\
               \x20 %e = sext i32 %x to i64\n\
               \x20 br label %loop\n\
               loop:\n\
               \x20 %acc = phi i64 [ 0, %start ], [ %n, %loop ]\n\
               \x20 %i = phi i32 [ 0, %start ], [ %j, %loop ]\n\
               \x20 %n = add i64 %acc, %e\n\
               \x20 %j = add i32 %i, 1\n\
               \x20 %more = icmp slt i32 %j, 1000\n\
               \x20 br i1 %more, label %loop, label %done\n\
               done:\n\
               \x20 %ok = icmp eq i64 %n, -3000\n\
               \x20 %r = zext i1 %ok to i32\n\
               \x20 ret i32 %r\n\
               }\n\
               ";

/// The same, the word a builtin's result.
const HOISTED_BUILTIN: &str = "\
               declare i64 @detrytus.wadd(i64, i64)\n\
               define i64 @id64(i64 %v) noinline {\n\
               start:\n\
               \x20 ret i64 %v\n\
               }\n\
               define i32 @main(i32 %argc, ptr %argv) {\n\
               start:\n\
               \x20 %x = call i64 @id64(i64 -3)\n\
               \x20 %e = call i64 @detrytus.wadd(i64 %x, i64 0)\n\
               \x20 br label %loop\n\
               loop:\n\
               \x20 %acc = phi i64 [ 0, %start ], [ %n, %loop ]\n\
               \x20 %i = phi i32 [ 0, %start ], [ %j, %loop ]\n\
               \x20 %n = add i64 %acc, %e\n\
               \x20 %j = add i32 %i, 1\n\
               \x20 %more = icmp slt i32 %j, 1000\n\
               \x20 br i1 %more, label %loop, label %done\n\
               done:\n\
               \x20 %ok = icmp eq i64 %n, -3000\n\
               \x20 %r = zext i1 %ok to i32\n\
               \x20 ret i32 %r\n\
               }\n\
               ";

/// A 1,000-turn loop adding a phi of two zexts, one from each arm of a
/// diamond, to an i64.
const ZEXT_PHI: &str = "\
               define i32 @id32(i32 %v) noinline {\n\
               start:\n\
               \x20 ret i32 %v\n\
               }\n\
               define i32 @main(i32 %argc, ptr %argv) {\n\
               start:\n\
               \x20 %x = call i32 @id32(i32 3)\n\
               \x20 %y = call i32 @id32(i32 5)\n\
               \x20 br label %loop\n\
               loop:\n\
               \x20 %acc = phi i64 [ 0, %start ], [ %n, %join ]\n\
               \x20 %i = phi i32 [ 0, %start ], [ %j, %join ]\n\
               \x20 %odd = and i32 %i, 1\n\
               \x20 %c = icmp eq i32 %odd, 0\n\
               \x20 br i1 %c, label %l, label %r\n\
               l:\n\
               \x20 %a = zext i32 %x to i64\n\
               \x20 br label %join\n\
               r:\n\
               \x20 %b = zext i32 %y to i64\n\
               \x20 br label %join\n\
               join:\n\
               \x20 %m = phi i64 [ %a, %l ], [ %b, %r ]\n\
               \x20 %n = add i64 %acc, %m\n\
               \x20 %j = add i32 %i, 1\n\
               \x20 %more = icmp slt i32 %j, 1000\n\
               \x20 br i1 %more, label %loop, label %done\n\
               done:\n\
               \x20 %ok = icmp eq i64 %n, 4000\n\
               \x20 %r2 = zext i1 %ok to i32\n\
               \x20 ret i32 %r2\n\
               }\n\
               ";

#[test]
fn a_word_made_before_a_loop_is_split_once_not_each_turn() {
    // The steps before #112 (8f47599) were 16,041 and 16,046; a split in
    // each block that uses the word cost four more a turn (20,036 and 20,042) (Granny's
    // review of 33ab1c6). Splitting at the definition pays it once.
    // The back end folds the loop's `li 1; add` into an `addi`, a step a
    // turn under 16,040, the steps since #112.
    let (code, steps) = run_steps(HOISTED_SEXT);
    assert_eq!(code, 1);
    assert!(steps <= 16_041, "{steps}");
    assert_eq!(steps, 15_040);
    let (code, steps) = run_steps(HOISTED_BUILTIN);
    assert_eq!(code, 1);
    // @id64 takes and returns -3 as one register since #123, so it is
    // ten under what it was before, and a step a turn under that since
    // its `li 1; add` is an `addi` too.
    assert!(steps <= 16_036, "{steps}");
    assert_eq!(steps, 15_036);
}

#[test]
fn a_phi_of_zexts_is_never_split() {
    // A phi whose inputs are all zexts holds 0 to 2^32 - 1, so its limbs
    // are the word and zero: before #112 it moved two limbs on each edge
    // (23,531 steps), and it must not pay a split now. It took 21,531
    // until the back end folded a constant add in its loop into an
    // `addi`, a step a turn.
    let (code, steps) = run_steps(ZEXT_PHI);
    assert_eq!(code, 1);
    assert!(steps <= 23_531, "{steps}");
    assert_eq!(steps, 20_531);
}

/// The ten integer compares, and what the host says each gives.
const PREDS: [&str; 10] = ["eq", "ne", "slt", "sgt", "sle", "sge", "ult", "ugt", "ule", "uge"];

fn host_icmp(pred: &str, a: i64, b: i64) -> bool {
    let (ua, ub) = (a as u64, b as u64);
    match pred {
        "eq" => a == b,
        "ne" => a != b,
        "slt" => a < b,
        "sgt" => a > b,
        "sle" => a <= b,
        "sge" => a >= b,
        "ult" => ua < ub,
        "ugt" => ua > ub,
        "ule" => ua <= ub,
        "uge" => ua >= ub,
        p => panic!("{p}"),
    }
}

/// The program checking `icmp pred` on two values made by `make` from
/// `i64`/`i32` parameters %a and %b (`ty`), against each other and with
/// each constant of `ks` on either side, as a value and fused into a
/// branch: every pair of `vals` (and of `vals` with `ks`). Its exit code
/// is the number of answers that differ from the host's. A constant is
/// written as `spell` gives it and means the `i64` given beside it.
fn compare_program(pred: &str, ty: &str, make: &str, vals: &[i64], ks: &[(String, i64)]) -> String {
    let value = "\x20 %r = zext i1 %c to i32\n\x20 ret i32 %r\n}\n";
    let branch = "\x20 br i1 %c, label %t, label %f\nt:\n\x20 ret i32 1\nf:\n\x20 ret i32 0\n}\n";
    let mut ir = String::from("declare i64 @detrytus.wadd(i64, i64)\n");
    // (name, left, right) of each compare, and its host answer for a, b.
    let mut forms: Vec<(String, String, String)> = vec![("ww".into(), "%wa".into(), "%wb".into())];
    for (j, (spell, _)) in ks.iter().enumerate() {
        forms.push((format!("wk{j}"), "%wa".into(), spell.clone()));
        forms.push((format!("kw{j}"), spell.clone(), "%wa".into()));
    }
    for (name, l, r) in &forms {
        for (form, tail) in [("v", value), ("b", branch)] {
            ir.push_str(&format!(
                "define i32 @{form}{name}({ty} %a, {ty} %b) noinline {{\nstart:\n{make}\
                 \x20 %c = icmp {pred} i64 {l}, {r}\n{tail}"
            ));
        }
    }
    let mut main = String::from("define i32 @main(i32 %argc, ptr %argv) {\nstart:\n");
    let mut sum = String::from("0");
    let mut n = 0;
    let mut call = |f: String, a: i64, b: i64, want: bool| {
        main.push_str(&format!(
            "\x20 %r{n} = call i32 @{f}({ty} {a}, {ty} {b})\n\
             \x20 %d{n} = icmp ne i32 %r{n}, {}\n\
             \x20 %e{n} = zext i1 %d{n} to i32\n\
             \x20 %s{n} = add i32 {sum}, %e{n}\n",
            want as i32
        ));
        sum = format!("%s{n}");
        n += 1;
    };
    for form in ["v", "b"] {
        for &a in vals {
            for &b in vals {
                call(format!("{form}ww"), a, b, host_icmp(pred, a, b));
            }
            for (j, (_, k)) in ks.iter().enumerate() {
                call(format!("{form}wk{j}"), a, 0, host_icmp(pred, a, *k));
                call(format!("{form}kw{j}"), a, 0, host_icmp(pred, *k, a));
            }
        }
    }
    main.push_str(&format!("\x20 ret i32 {sum}\n}}\n"));
    ir.push_str(&main);
    ir
}

/// The edge constants: ±WORD_MAX, ±1, 0, and -1 spelt unsigned.
fn edge_constants() -> Vec<(String, i64)> {
    let mut ks: Vec<(String, i64)> =
        [-WORD_MAX, -1, 0, 1, WORD_MAX].iter().map(|k| (k.to_string(), *k)).collect();
    ks.push((u64::MAX.to_string(), -1));
    ks
}

/// Review Focus 4 of #112: `icmp pred` on two words (made by wadd, so
/// held as words), and on a word and a constant on either side, at
/// ±WORD_MAX, ±1 and 0 (and -1 written as 2^64 - 1), as a value and
/// fused into a branch. A test per predicate, so they run side by side.
fn words_compare_at_the_edges(pred: &str) {
    let make = "\x20 %wa = call i64 @detrytus.wadd(i64 %a, i64 0)\n\
                \x20 %wb = call i64 @detrytus.wadd(i64 %b, i64 0)\n";
    let vals = [-WORD_MAX, -1, 0, 1, WORD_MAX];
    let ir = compare_program(pred, "i64", make, &vals, &edge_constants());
    assert_eq!(run_text(&ir), (0, String::new()), "{pred}");
}

macro_rules! edge_compare_tests {
    ($($name:ident: $pred:literal,)*) => {$(
        #[test]
        fn $name() {
            words_compare_at_the_edges($pred);
        }
    )*};
}

edge_compare_tests! {
    words_compare_eq_at_the_edges: "eq",
    words_compare_ne_at_the_edges: "ne",
    words_compare_slt_at_the_edges: "slt",
    words_compare_sgt_at_the_edges: "sgt",
    words_compare_sle_at_the_edges: "sle",
    words_compare_sge_at_the_edges: "sge",
    words_compare_ult_at_the_edges: "ult",
    words_compare_ugt_at_the_edges: "ugt",
    words_compare_ule_at_the_edges: "ule",
    words_compare_uge_at_the_edges: "uge",
}

#[test]
fn a_compare_of_two_words_fused_into_a_branch_is_one_instruction() {
    // Two words from lw compared and branched on: one compare-and-branch
    // and no limbs, split or joined (band, bsh, bxor, mul), and no cmp.
    // -5 < 7 takes the branch.
    let src = "@testwords = external global [6 x i8]\n\
               declare i64 @detrytus.lw(ptr)\n\
               declare void @detrytus.sw(ptr, i64)\n\
               define i32 @f(ptr %p, ptr %q) noinline {\n\
               start:\n\
               \x20 %a = call i64 @detrytus.lw(ptr %p)\n\
               \x20 %b = call i64 @detrytus.lw(ptr %q)\n\
               \x20 %c = icmp slt i64 %a, %b\n\
               \x20 br i1 %c, label %yes, label %no\n\
               yes:\n\
               \x20 ret i32 1\n\
               no:\n\
               \x20 ret i32 2\n}\n\
               define i32 @main(i32 %argc, ptr %argv) {\n\
               start:\n\
               \x20 %w2 = getelementptr i8, ptr @testwords, i32 3\n\
               \x20 call void @detrytus.sw(ptr @testwords, i64 -5)\n\
               \x20 call void @detrytus.sw(ptr %w2, i64 7)\n\
               \x20 %r = call i32 @f(ptr @testwords, ptr %w2)\n\
               \x20 ret i32 %r\n}\n";
    let out = translate_bare(src);
    let body = function_asm(&out.assembly, "f");
    assert_eq!(count_ops(&body, &["band", "bsh", "bxor", "mul", "cmp"]), 0, "{}", body.join("\n"));
    assert_eq!(count_ops(&body, &["blt", "bgt", "ble", "bge"]), 1, "{}", body.join("\n"));
    assert_eq!(execute("input", out).0, 1);
}

#[test]
fn an_unsigned_compare_of_zexts_is_one_word_compare() {
    // Values from zext are never negative, so their unsigned order is the
    // word's: ult of 2^32 - 1 and 1 is false, of 0 and 1 true, both with
    // no limbs. Exit 2 when both hold.
    let src = "define i32 @f(i32 %x, i32 %y) noinline {\n\
               start:\n\
               \x20 %a = zext i32 %x to i64\n\
               \x20 %b = zext i32 %y to i64\n\
               \x20 %c = icmp ult i64 %a, %b\n\
               \x20 br i1 %c, label %yes, label %no\n\
               yes:\n\
               \x20 ret i32 1\n\
               no:\n\
               \x20 ret i32 0\n}\n\
               define i32 @main(i32 %argc, ptr %argv) {\n\
               start:\n\
               \x20 %r1 = call i32 @f(i32 -1, i32 1)\n\
               \x20 %r2 = call i32 @f(i32 0, i32 1)\n\
               \x20 %n1 = xor i32 %r1, 1\n\
               \x20 %s = add i32 %n1, %r2\n\
               \x20 ret i32 %s\n}\n";
    let out = translate_bare(src);
    let body = function_asm(&out.assembly, "f");
    assert_eq!(count_ops(&body, &["band", "bsh", "bxor", "mul", "cmp"]), 0, "{}", body.join("\n"));
    assert_eq!(count_ops(&body, &["blt", "bgt", "ble", "bge"]), 1, "{}", body.join("\n"));
    assert_eq!(execute("input", out).0, 2);
}

#[test]
fn every_compare_of_unsigned_words_gives_the_hosts_answer() {
    // zexts are never negative, so unsigned predicates on two of them, or
    // on one and a constant from 0 up, are word compares; against a
    // negative constant (above them all, unsigned, 2^64 - 1 among them)
    // they compare limbs. Each predicate, zext against zext and against
    // each edge constant on either side, as a value and fused.
    let make = "\x20 %wa = zext i32 %a to i64\n\x20 %wb = zext i32 %b to i64\n";
    let vals = [0, 1, 4294967295];
    for p in PREDS {
        let ir = compare_program(p, "i32", make, &vals, &edge_constants());
        assert_eq!(run_text(&ir), (0, String::new()), "{p}");
    }
}

/// `main` as a chain of `n` phi diamonds on constants: each compares
/// the value so far, and its join takes either that value or a new
/// constant, so each join's register is copied from the last one's.
/// Before #122, coalescing that chain cost the cube of its length.
#[cfg(unix)]
fn diamond_chain(n: usize) -> String {
    let mut s = String::from("define i32 @main(i32 %argc, ptr %argv) {\nstart:\n  br label %d0\n");
    let mut cur = "5".to_string();
    for k in 0..n {
        s += &format!(
            "d{k}:\n  %c{k} = icmp slt i64 {cur}, {}\n  br i1 %c{k}, label %l{k}, label %r{k}\n\
             l{k}:\n  br label %j{k}\nr{k}:\n  br label %j{k}\n\
             j{k}:\n  %v{n1} = phi i64 [ {cur}, %l{k} ], [ {n1}, %r{k} ]\n  br label %d{n1}\n",
            3 * k + 1,
            n1 = k + 1,
        );
        cur = format!("%v{}", k + 1);
    }
    s + &format!("d{n}:\n  %r = trunc i64 {cur} to i32\n  ret i32 %r\n}}\n")
}

/// `main` as a chain of `n` freezes, each a copy of the last: reading
/// through them walked the whole chain again for each (#129).
#[cfg(unix)]
fn freeze_chain(n: usize) -> String {
    let mut s = String::from(
        "define i32 @main(i32 %argc, ptr %argv) {\nstart:\n  %v0 = load i64, ptr %argv\n",
    );
    for k in 1..=n {
        s += &format!("  %v{k} = freeze i64 %v{}\n", k - 1);
    }
    s + &format!("  %r = trunc i64 %v{n} to i32\n  ret i32 %r\n}}\n")
}

/// `main` as a chain of `n` `i64` operations of which only the low half
/// is read in the end, so each high half is dead, but only once the next
/// one is gone: removing them took a round of liveness each (#129).
#[cfg(unix)]
fn dead_chain(n: usize) -> String {
    let mut s = String::from(
        "define i32 @main(i32 %argc, ptr %argv) {\nstart:\n  %x = load i64, ptr %argv\n\
         \x20 %v0 = xor i64 %x, 1\n",
    );
    for k in 1..=n {
        s += &format!("  %v{k} = xor i64 %v{}, %x\n", k - 1);
    }
    s + &format!("  %r = trunc i64 %v{n} to i32\n  ret i32 %r\n}}\n")
}

#[test]
#[cfg(unix)]
fn translating_a_function_twice_the_size_takes_about_twice_as_long() {
    twice_the_size_takes_about_twice_as_long("diamonds", diamond_chain, 100);
}

#[test]
#[cfg(unix)]
fn translating_twice_the_copies_takes_about_twice_as_long() {
    twice_the_size_takes_about_twice_as_long("freezes", freeze_chain, 500);
}

#[test]
#[cfg(unix)]
fn translating_twice_the_dead_code_takes_about_twice_as_long() {
    twice_the_size_takes_about_twice_as_long("dead halves", dead_chain, 50);
}

/// Panics when translating `shape(2 * n)` takes 3 times as long as
/// `shape(n)`.
#[cfg(unix)]
fn twice_the_size_takes_about_twice_as_long(what: &str, shape: fn(usize) -> String, n: usize) {
    // The unit tests of the word analysis and of the abi pass (word.rs,
    // abi_time.rs) count steps instead (#181); this one cannot, as
    // the counter is `#[cfg(test)]` inside the crate and this is an
    // integration test, so it keeps the CPU clock.
    // How long translating takes depends on the machine, so no fixed
    // limit would hold. The ratio of two sizes does: linear growth
    // doubles the time, quadratic quadruples it, cubic (as coalescing
    // was, #122) multiplies it by eight. The time is this thread's CPU
    // time, so waiting for a core while other work runs does not count.
    // The sizes take turns and each keeps the least of five runs, which
    // damps what remains (caches, frequency changes).
    let cpu = || {
        let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        // SAFETY: t is a valid timespec for clock_gettime to fill.
        assert_eq!(unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut t) }, 0);
        std::time::Duration::new(t.tv_sec as u64, t.tv_nsec as u32)
    };
    let time = |src: &str| {
        let start = cpu();
        detrytus_tc::ll::translate_text(src, &[]).unwrap_or_else(|e| panic!("{e}"));
        cpu() - start
    };
    let (one, two) = (shape(n), shape(2 * n));
    let (mut small, mut large) = (std::time::Duration::MAX, std::time::Duration::MAX);
    for _ in 0..5 {
        small = small.min(time(&one));
        large = large.min(time(&two));
    }
    let ratio = large.as_secs_f64() / small.as_secs_f64();
    eprintln!("{n} {what} took {small:?}, {} took {large:?}: {ratio:.2}x", 2 * n);
    assert!(ratio < 3.0, "{n} {what} took {small:?}, {} took {large:?}: {ratio:.2}x", 2 * n);
}

/// IR for `@f(ptr %q)`: a counter `%i` from 0 under `guard` (the rest of
/// an `icmp`, leaving on true when `exits_on_true`), summed with `wadd`
/// into a word. `@f` returns 0 when the sum is `want`, else 1, and
/// `main` returns that. `bound_setup` is IR for the start block.
fn counted_loop(guard: &str, exits_on_true: bool, want: i64, bound_setup: &str) -> String {
    let (t, f) = if exits_on_true { ("done", "body") } else { ("body", "done") };
    format!(
        "@testwords = external global [6 x i8]\n\
         declare i64 @detrytus.wadd(i64, i64)\n\
         declare void @detrytus.sw(ptr, i64)\n\
         define i32 @f(ptr %q) noinline {{\n\
         start:\n\
         {bound_setup}\
         \x20 br label %head\n\
         head:\n\
         \x20 %i = phi i64 [ 0, %start ], [ %n, %body ]\n\
         \x20 %acc = phi i64 [ 0, %start ], [ %acc2, %body ]\n\
         \x20 %c = icmp {guard}\n\
         \x20 br i1 %c, label %{t}, label %{f}\n\
         body:\n\
         \x20 %acc2 = call i64 @detrytus.wadd(i64 %acc, i64 %i)\n\
         \x20 %n = add nuw nsw i64 %i, 1\n\
         \x20 br label %head\n\
         done:\n\
         \x20 %ok = icmp eq i64 %acc, {want}\n\
         \x20 %e = select i1 %ok, i32 0, i32 1\n\
         \x20 ret i32 %e\n}}\n\
         define i32 @main(i32 %argc, ptr %argv) {{\n\
         start:\n\
         \x20 %r = call i32 @f(ptr @testwords)\n\
         \x20 ret i32 %r\n}}\n"
    )
}

#[test]
fn a_counted_loop_compares_and_steps_one_word() {
    // The sum of 0..64 is 2016. The counter is bounded by the compare,
    // so it is one register: the loop has no limb code (band, bsh, bxor,
    // mul), one compare-and-branch for the guard, and its step is
    // one addi.
    let src = counted_loop("ult i64 %i, 64", false, 2016, "");
    let out = translate_bare(&src);
    let body = function_asm(&out.assembly, "f");
    let text = body.join("\n");
    assert_eq!(count_ops(&body, &["band", "bsh", "bxor", "mul"]), 0, "{text}");
    assert_eq!(count_ops(&body, &["bltu", "bgeu", "blt", "bge", "bgt", "ble"]), 1, "{text}");
    assert_eq!(count_ops(&body, &["addi"]), 1, "{text}");
    assert_eq!(execute("input", out).0, 0);
}

#[test]
fn a_loop_that_exits_on_true() {
    // The compare is true to leave, and the counter is bounded on the
    // false side: 0..=37 sums to 703.
    let src = counted_loop("ugt i64 %i, 37", true, 703, "");
    let out = translate_bare(&src);
    let body = function_asm(&out.assembly, "f");
    assert_eq!(count_ops(&body, &["band", "bsh", "bxor", "mul"]), 0, "{}", body.join("\n"));
    assert_eq!(execute("input", out).0, 0);
}

#[test]
fn a_counter_with_a_wide_bound_keeps_its_limbs() {
    // The bound is a call's result, so nothing bounds the counter and it
    // stays on limbs. This checks the answer only: the compare against a
    // limb bound emits limb code either way, so the shape cannot tell.
    // That the counter is not marked is
    // `a_bound_that_is_not_a_constant_does_not_count` (word.rs).
    let setup = "\x20 %nb = call i64 @id64(i64 64)\n";
    let src = counted_loop("ult i64 %i, %nb", false, 2016, setup)
        + "define i64 @id64(i64 %v) noinline {\nstart:\n\x20 ret i64 %v\n}\n";
    assert_eq!(execute("input", translate_bare(&src)).0, 0);
}

#[test]
fn a_counter_used_as_an_address_and_a_call_argument() {
    // The counter is truncated to an index into an array, stored through
    // it, and passed to a noinline function, each of which takes it
    // through the funnel. 0..16: the array holds i*i, @sq squares in the
    // call, and the result is the last slot plus the sum of the squares.
    let src = "@arr = global [16 x i32] zeroinitializer, align 4\n\
               define i64 @sq(i64 %v) noinline {\n\
               start:\n\
               \x20 %m = mul i64 %v, %v\n\
               \x20 ret i64 %m\n}\n\
               define i32 @main(i32 %argc, ptr %argv) {\n\
               start:\n\
               \x20 br label %head\n\
               head:\n\
               \x20 %i = phi i64 [ 0, %start ], [ %n, %body ]\n\
               \x20 %t = phi i64 [ 0, %start ], [ %t2, %body ]\n\
               \x20 %c = icmp ult i64 %i, 16\n\
               \x20 br i1 %c, label %body, label %done\n\
               body:\n\
               \x20 %s = call i64 @sq(i64 %i)\n\
               \x20 %ix = trunc i64 %i to i32\n\
               \x20 %p = getelementptr inbounds i32, ptr @arr, i32 %ix\n\
               \x20 %v = trunc i64 %s to i32\n\
               \x20 store i32 %v, ptr %p, align 4\n\
               \x20 %t2 = add i64 %t, %s\n\
               \x20 %n = add nuw nsw i64 %i, 1\n\
               \x20 br label %head\n\
               done:\n\
               \x20 %p15 = getelementptr inbounds i32, ptr @arr, i32 15\n\
               \x20 %l = load i32, ptr %p15, align 4\n\
               \x20 %tt = trunc i64 %t to i32\n\
               \x20 %r = add i32 %l, %tt\n\
               \x20 ret i32 %r\n}\n";
    // 15^2 = 225 in the last slot; the squares of 0..15 sum to 1240.
    assert_eq!(run_text(src).0, 225 + 1240);
}

#[test]
fn a_guarded_add_of_a_value_held_in_limbs_and_past_32_bits() {
    // %x is a call's result, so it is limbs; the guard bounds it under
    // 6e9, so the add of 7 is a word (past 2^32, so not unsigned). Its
    // uses as limbs, a shift and a trunc, must get 5,000,000,007: high
    // limb 1, low limb 705,032,711. Each failed check sets a bit.
    let src = "define i64 @id64(i64 %v) noinline {\nstart:\n\x20 ret i64 %v\n}\n\
               define i32 @f(i64 %x) noinline {\n\
               start:\n\
               \x20 %c = icmp ult i64 %x, 6000000000\n\
               \x20 br i1 %c, label %in, label %out\n\
               in:\n\
               \x20 %y = add i64 %x, 7\n\
               \x20 %hi = lshr i64 %y, 32\n\
               \x20 %h = trunc i64 %hi to i32\n\
               \x20 %l = trunc i64 %y to i32\n\
               \x20 %ha = icmp eq i32 %h, 1\n\
               \x20 %la = icmp eq i32 %l, 705032711\n\
               \x20 %a = select i1 %ha, i32 0, i32 1\n\
               \x20 %b = select i1 %la, i32 0, i32 2\n\
               \x20 %r = or i32 %a, %b\n\
               \x20 ret i32 %r\n\
               out:\n\
               \x20 ret i32 4\n}\n\
               define i32 @main(i32 %argc, ptr %argv) {\n\
               start:\n\
               \x20 %x = call i64 @id64(i64 5000000000)\n\
               \x20 %r = call i32 @f(i64 %x)\n\
               \x20 %z = call i64 @id64(i64 6000000000)\n\
               \x20 %q = call i32 @f(i64 %z)\n\
               \x20 %s = add i32 %r, %q\n\
               \x20 ret i32 %s\n}\n";
    // The first call is right (0); the second is out of range (4).
    assert_eq!(run_text(src).0, 4);
}

// --- a word argument to a local function (#123) ----------------------------

/// For each `call sym` in `body`, or `j sym` (a tail call), the
/// argument registers written since the call before it (or the start), as
/// the highest one plus one, and the words made room for on the stack.
/// The allocator drops the count of `call sym, n`, so this is what shows
/// how many a call passes.
fn call_widths(body: &[&str], sym: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let (mut regs, mut stack) = (0, 0);
    for (i, l) in body.iter().enumerate() {
        let (l, first) = (l.trim(), i == 0);
        let tail = l.starts_with("j ") && l.split_whitespace().nth(1) == Some(sym);
        if l.starts_with("call ") || tail {
            if l.split_whitespace().nth(1) == Some(sym) {
                out.push((regs, stack));
            }
            (regs, stack) = (0, 0);
        } else if let Some(n) = l.strip_prefix("addi  sp, sp, -") {
            // Room for the stack words of the call (not the first line,
            // which is the function's own frame).
            if !first {
                stack = n.parse::<usize>().unwrap() / 3;
            }
        } else if let Some(d) = l.split_whitespace().nth(1)
            && let Some(k) = d.trim_end_matches(',').strip_prefix('a')
            && let Ok(k) = k.parse::<usize>()
        {
            regs = regs.max(k + 1);
        }
    }
    out
}

/// IR for a `main` that makes the word `%w` (a sext of an i32 that went
/// through a call, so it is not a constant).
const WORD_IN_MAIN: &str = "define i32 @id32(i32 %v) noinline {\nstart:\n\x20 ret i32 %v\n}\n\
                            define i64 @id64(i64 %v) noinline {\nstart:\n\x20 ret i64 %v\n}\n";

#[test]
fn a_constant_and_a_word_argument_to_a_local_function_are_one_register_each() {
    // @f(a, b) = a * 1000 + b - 7 for a word a and a constant b, checked
    // against 5 * 1000 + 3 - 7 = 4996 in its low limb.
    let src = format!(
        "{WORD_IN_MAIN}\
         define i32 @f(i64 %a, i64 %b) noinline {{\n\
         start:\n\
         \x20 %m = mul i64 %a, 1000\n\
         \x20 %s = add i64 %m, %b\n\
         \x20 %d = sub i64 %s, 7\n\
         \x20 %r = trunc i64 %d to i32\n\
         \x20 ret i32 %r\n}}\n\
         define i32 @main(i32 %argc, ptr %argv) {{\n\
         start:\n\
         \x20 %x = call i32 @id32(i32 5)\n\
         \x20 %w = sext i32 %x to i64\n\
         \x20 %r = call i32 @f(i64 %w, i64 3)\n\
         \x20 %ok = icmp eq i32 %r, 4996\n\
         \x20 %z = zext i1 %ok to i32\n\
         \x20 ret i32 %z\n}}\n"
    );
    let out = translate_bare(&src);
    let main = function_asm(&out.assembly, "main");
    assert_eq!(call_widths(&main, "f"), [(2, 0)], "{}", main.join("\n"));
    assert_eq!(execute("input", out).0, 1);
}

#[test]
fn a_negative_word_argument_that_is_not_unsigned_truncs_to_its_low_limb() {
    // The shape of retry_if: -9 is a word, not 0 to 2^32 - 1. The callee
    // takes its low 32 bits (-9) and its high 32 bits (-1). Each failed
    // check sets a bit. A second call with 9 keeps the parameter a word.
    let src = format!(
        "{WORD_IN_MAIN}\
         define i32 @f(i64 %x) noinline {{\n\
         start:\n\
         \x20 %l = trunc i64 %x to i32\n\
         \x20 %hi = lshr i64 %x, 32\n\
         \x20 %h = trunc i64 %hi to i32\n\
         \x20 %neg = icmp slt i32 %l, 0\n\
         \x20 br i1 %neg, label %n, label %p\n\
         n:\n\
         \x20 %lok = icmp eq i32 %l, -9\n\
         \x20 %hok = icmp eq i32 %h, -1\n\
         \x20 %a = select i1 %lok, i32 0, i32 1\n\
         \x20 %b = select i1 %hok, i32 0, i32 2\n\
         \x20 %r = or i32 %a, %b\n\
         \x20 ret i32 %r\n\
         p:\n\
         \x20 %lp = icmp eq i32 %l, 9\n\
         \x20 %hp = icmp eq i32 %h, 0\n\
         \x20 %c = select i1 %lp, i32 0, i32 4\n\
         \x20 %d = select i1 %hp, i32 0, i32 8\n\
         \x20 %q = or i32 %c, %d\n\
         \x20 ret i32 %q\n}}\n\
         define i32 @main(i32 %argc, ptr %argv) {{\n\
         start:\n\
         \x20 %a = call i32 @f(i64 -9)\n\
         \x20 %b = call i32 @f(i64 9)\n\
         \x20 %s = add i32 %a, %b\n\
         \x20 ret i32 %s\n}}\n"
    );
    let out = translate_bare(&src);
    let main = function_asm(&out.assembly, "main");
    assert_eq!(call_widths(&main, "f"), [(1, 0), (1, 0)], "{}", main.join("\n"));
    assert_eq!(execute("input", out).0, 0);
}

#[test]
fn one_wide_call_site_keeps_the_limbs_for_every_caller() {
    // @f is given 5 and then a value past 2^40 from a call: its
    // parameter is limbs at both sites, and 5 * 2^40 + 7 comes back
    // whole (high limb 256 * 5 = 1280 shifted: checked as the sum of the
    // limbs' images).
    let src = format!(
        "@wide = global i64 5497558138887, align 4\n\
         {WORD_IN_MAIN}\
         define i32 @f(i64 %x) noinline {{\n\
         start:\n\
         \x20 %hi = lshr i64 %x, 32\n\
         \x20 %h = trunc i64 %hi to i32\n\
         \x20 %l = trunc i64 %x to i32\n\
         \x20 %r = add i32 %h, %l\n\
         \x20 ret i32 %r\n}}\n\
         define i32 @main(i32 %argc, ptr %argv) {{\n\
         start:\n\
         \x20 %a = call i32 @f(i64 5)\n\
         \x20 %w = load i64, ptr @wide, align 4\n\
         \x20 %b = call i32 @f(i64 %w)\n\
         \x20 %s = add i32 %a, %b\n\
         \x20 ret i32 %s\n}}\n"
    );
    // 5497558138887 = 1280 * 2^32 + 7: f gives 5, then 1280 + 7.
    let out = translate_bare(&src);
    let main = function_asm(&out.assembly, "main");
    assert_eq!(call_widths(&main, "f"), [(2, 0), (2, 0)], "{}", main.join("\n"));
    assert_eq!(execute("input", out).0, 5 + 1287);
}

#[test]
fn an_address_taken_or_exported_function_keeps_the_old_convention() {
    // @taken is also stored, @kept is a root: both are called with a
    // constant, which stays two limbs.
    let src = "@slot = global ptr null, align 4\n\
               define i32 @taken(i64 %x) noinline {\nstart:\n\
               \x20 %r = trunc i64 %x to i32\n\x20 ret i32 %r\n}\n\
               define i32 @kept(i64 %x) noinline {\nstart:\n\
               \x20 %r = trunc i64 %x to i32\n\x20 ret i32 %r\n}\n\
               define i32 @main(i32 %argc, ptr %argv) {\nstart:\n\
               \x20 store ptr @taken, ptr @slot, align 4\n\
               \x20 %a = call i32 @taken(i64 -9)\n\
               \x20 %b = call i32 @kept(i64 4)\n\
               \x20 %s = add i32 %a, %b\n\
               \x20 %ok = icmp eq i32 %s, -5\n\
               \x20 %z = zext i1 %ok to i32\n\
               \x20 ret i32 %z\n}\n";
    let options = detrytus_tc::ll::Options {
        roots: vec!["main".into(), "kept".into()],
        ..Default::default()
    };
    let bare = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ll/bare.s");
    let out = detrytus_tc::ll::translate_text_with(src, &[bare.display().to_string()], &options)
        .unwrap_or_else(|e| panic!("{e}"));
    let main = function_asm(&out.assembly, "main");
    assert_eq!(call_widths(&main, "taken"), [(2, 0)], "{}", main.join("\n"));
    assert_eq!(call_widths(&main, "kept"), [(2, 0)], "{}", main.join("\n"));
    assert_eq!(execute("input", out).0, 1);
}

#[test]
fn eight_word_arguments_spill_two_to_the_stack_and_a_wide_one_straddles() {
    // Eight i64 words fill a0..a5 and two stack slots, one each. Then a
    // wide (limbs) parameter after five words has its low limb in a5 and
    // its high limb on the stack. Each weight differs, so a swap shows.
    let src = format!(
        "{WORD_IN_MAIN}\
         define i64 @eight(i64 %a, i64 %b, i64 %c, i64 %d, i64 %e, i64 %f, i64 %g, i64 %h) noinline {{\n\
         start:\n\
         \x20 %b2 = mul i64 %b, 2\n\
         \x20 %c3 = mul i64 %c, 3\n\
         \x20 %d4 = mul i64 %d, 4\n\
         \x20 %e5 = mul i64 %e, 5\n\
         \x20 %f6 = mul i64 %f, 6\n\
         \x20 %g7 = mul i64 %g, 7\n\
         \x20 %h8 = mul i64 %h, 8\n\
         \x20 %s1 = add i64 %a, %b2\n\
         \x20 %s2 = add i64 %s1, %c3\n\
         \x20 %s3 = add i64 %s2, %d4\n\
         \x20 %s4 = add i64 %s3, %e5\n\
         \x20 %s5 = add i64 %s4, %f6\n\
         \x20 %s6 = add i64 %s5, %g7\n\
         \x20 %s7 = add i64 %s6, %h8\n\
         \x20 ret i64 %s7\n}}\n\
         define i32 @straddle(i64 %a, i64 %b, i64 %c, i64 %d, i64 %e, i64 %w, i64 %z) noinline {{\n\
         start:\n\
         \x20 %hi = lshr i64 %w, 32\n\
         \x20 %h = trunc i64 %hi to i32\n\
         \x20 %l = trunc i64 %w to i32\n\
         \x20 %t = trunc i64 %z to i32\n\
         \x20 %e32 = trunc i64 %e to i32\n\
         \x20 %a1 = add i32 %h, %l\n\
         \x20 %a2 = add i32 %a1, %t\n\
         \x20 %a3 = add i32 %a2, %e32\n\
         \x20 ret i32 %a3\n}}\n\
         define i32 @main(i32 %argc, ptr %argv) {{\n\
         start:\n\
         \x20 %x = call i32 @id32(i32 1)\n\
         \x20 %w1 = sext i32 %x to i64\n\
         \x20 %r = call i64 @eight(i64 %w1, i64 2, i64 3, i64 4, i64 5, i64 6, i64 7, i64 8)\n\
         \x20 %rok = icmp eq i64 %r, 204\n\
         \x20 %big = call i64 @id64(i64 5497558138887)\n\
         \x20 %q = call i32 @straddle(i64 %w1, i64 2, i64 3, i64 4, i64 5, i64 %big, i64 -9)\n\
         \x20 %qok = icmp eq i32 %q, 1283\n\
         \x20 %q2 = call i32 @straddle(i64 %w1, i64 2, i64 3, i64 4, i64 5, i64 %big, i64 1)\n\
         \x20 %q2ok = icmp eq i32 %q2, 1293\n\
         \x20 %a = and i1 %rok, %qok\n\
         \x20 %b = and i1 %a, %q2ok\n\
         \x20 %z = zext i1 %b to i32\n\
         \x20 ret i32 %z\n}}\n"
    );
    // eight: 1 + 4 + 9 + 16 + 25 + 36 + 49 + 64 = 204. straddle: the
    // wide value is 1280 * 2^32 + 7, so h + l = 1287; with e = 5 and
    // z = -9 that is 1287 - 9 + 5 = 1283.
    let out = translate_bare(&src);
    let main = function_asm(&out.assembly, "main");
    assert_eq!(call_widths(&main, "eight"), [(6, 2)], "{}", main.join("\n"));
    assert_eq!(call_widths(&main, "straddle"), [(6, 2), (6, 2)], "{}", main.join("\n"));
    assert_eq!(execute("input", out).0, 1);
}

#[test]
fn a_recursive_local_function_takes_its_word_in_one_register() {
    // @up(i) counts from i to 100 and returns the number of steps. Its
    // own argument is the guarded add i + 1 (0 to 100 under the guard),
    // and its caller passes 0: every entry into the cycle is a word, so
    // the cycle stays on one register. up(0) = 100.
    let src = "define i32 @up(i64 %i) noinline {\n\
               start:\n\
               \x20 %c = icmp ult i64 %i, 100\n\
               \x20 br i1 %c, label %more, label %done\n\
               more:\n\
               \x20 %j = add i64 %i, 1\n\
               \x20 %r = call i32 @up(i64 %j)\n\
               \x20 %s = add i32 %r, 1\n\
               \x20 ret i32 %s\n\
               done:\n\
               \x20 ret i32 0\n}\n\
               define i32 @main(i32 %argc, ptr %argv) {\n\
               start:\n\
               \x20 %r = call i32 @up(i64 0)\n\
               \x20 ret i32 %r\n}\n";
    let out = translate_bare(src);
    let body = function_asm(&out.assembly, "up");
    assert_eq!(call_widths(&body, "up"), [(1, 0)], "{}", body.join("\n"));
    assert_eq!(execute("input", out).0, 100);
}

// --- a word return from a local function (#123) ----------------------------

/// Whether `body` writes a1, as a function does that returns two limbs:
/// any instruction with a1 as its destination, not only a `mv`, for the
/// allocator often computes the high limb in a1 itself (Granny, Task 3a).
/// Only for a function whose parameters, and the arguments of whose
/// calls, leave a1 free, so nothing else writes it.
fn returns_two_limbs(body: &[&str]) -> bool {
    body.iter().any(|l| {
        let mut w = l.split_whitespace();
        let op = w.next().unwrap_or("");
        !matches!(op, "sw" | "sh" | "sb" | "bst") && w.next() == Some("a1,")
    })
}

#[test]
fn a_word_return_is_one_register_used_as_a_word_stored_and_passed_on() {
    // @mk returns a sext, a word. @main adds to it (a word add), stores
    // it as an i64 (limbs, split once) and passes it to @use, which
    // reads both limbs. 5 + 1000 = 1005, in both limbs' images.
    let src = format!(
        "@slot = global i64 0, align 4\n\
         {WORD_IN_MAIN}\
         define i64 @mk(i32 %x) noinline {{\n\
         start:\n\
         \x20 %w = sext i32 %x to i64\n\
         \x20 ret i64 %w\n}}\n\
         define i32 @use(i64 %v) noinline {{\n\
         start:\n\
         \x20 %hi = lshr i64 %v, 32\n\
         \x20 %h = trunc i64 %hi to i32\n\
         \x20 %l = trunc i64 %v to i32\n\
         \x20 %r = add i32 %h, %l\n\
         \x20 ret i32 %r\n}}\n\
         define i32 @main(i32 %argc, ptr %argv) {{\n\
         start:\n\
         \x20 %x = call i32 @id32(i32 5)\n\
         \x20 %w = call i64 @mk(i32 %x)\n\
         \x20 %s = add i64 %w, 1000\n\
         \x20 store i64 %s, ptr @slot, align 4\n\
         \x20 %t = load i64, ptr @slot, align 4\n\
         \x20 %a = call i32 @use(i64 %t)\n\
         \x20 %b = call i32 @use(i64 %w)\n\
         \x20 %c = add i32 %a, %b\n\
         \x20 %ok = icmp eq i32 %c, 1010\n\
         \x20 %z = zext i1 %ok to i32\n\
         \x20 ret i32 %z\n}}\n"
    );
    let out = translate_bare(&src);
    let mk = function_asm(&out.assembly, "mk");
    assert!(!returns_two_limbs(&mk), "{}", mk.join("\n"));
    assert_eq!(execute("input", out).0, 1);
}

#[test]
fn a_return_wide_on_one_path_stays_limbs_on_all() {
    // @pick returns 5 on one path and a loaded 1280 * 2^32 + 7 on the
    // other: limbs for both, and each caller reads two.
    let src = format!(
        "@wide = global i64 5497558138887, align 4\n\
         {WORD_IN_MAIN}\
         define i64 @pick(i32 %c) noinline {{\n\
         start:\n\
         \x20 %z = icmp eq i32 %c, 0\n\
         \x20 br i1 %z, label %small, label %big\n\
         small:\n\
         \x20 ret i64 5\n\
         big:\n\
         \x20 %w = load i64, ptr @wide, align 4\n\
         \x20 ret i64 %w\n}}\n\
         define i32 @sum(i64 %v) noinline {{\n\
         start:\n\
         \x20 %hi = lshr i64 %v, 32\n\
         \x20 %h = trunc i64 %hi to i32\n\
         \x20 %l = trunc i64 %v to i32\n\
         \x20 %r = add i32 %h, %l\n\
         \x20 ret i32 %r\n}}\n\
         define i32 @main(i32 %argc, ptr %argv) {{\n\
         start:\n\
         \x20 %c = call i32 @id32(i32 1)\n\
         \x20 %a = call i64 @pick(i32 0)\n\
         \x20 %b = call i64 @pick(i32 %c)\n\
         \x20 %x = call i32 @sum(i64 %a)\n\
         \x20 %y = call i32 @sum(i64 %b)\n\
         \x20 %s = add i32 %x, %y\n\
         \x20 ret i32 %s\n}}\n"
    );
    let out = translate_bare(&src);
    let pick = function_asm(&out.assembly, "pick");
    assert!(returns_two_limbs(&pick), "{}", pick.join("\n"));
    assert_eq!(execute("input", out).0, 5 + 1287);
}

#[test]
fn a_word_return_passed_through_a_chain_of_returns_is_one_register_throughout() {
    let src = format!(
        "{WORD_IN_MAIN}\
         define i64 @c(i32 %x) noinline {{\n\
         start:\n\
         \x20 %w = sext i32 %x to i64\n\
         \x20 ret i64 %w\n}}\n\
         define i64 @b(i32 %x) noinline {{\n\
         start:\n\
         \x20 %w = call i64 @c(i32 %x)\n\
         \x20 ret i64 %w\n}}\n\
         define i64 @a(i32 %x) noinline {{\n\
         start:\n\
         \x20 %w = call i64 @b(i32 %x)\n\
         \x20 %v = add i64 %w, 1\n\
         \x20 ret i64 %v\n}}\n\
         define i32 @main(i32 %argc, ptr %argv) {{\n\
         start:\n\
         \x20 %x = call i32 @id32(i32 -7)\n\
         \x20 %w = call i64 @a(i32 %x)\n\
         \x20 %ok = icmp eq i64 %w, -6\n\
         \x20 %z = zext i1 %ok to i32\n\
         \x20 ret i32 %z\n}}\n"
    );
    let out = translate_bare(&src);
    // @c and @b return the word; @a adds 1 with no guard, which may leave
    // the word range, so it returns limbs (Granny, Task 3a).
    for f in ["b", "c"] {
        let body = function_asm(&out.assembly, f);
        assert!(!returns_two_limbs(&body), "{f}\n{}", body.join("\n"));
    }
    let a = function_asm(&out.assembly, "a");
    assert!(returns_two_limbs(&a), "{}", a.join("\n"));
    assert_eq!(execute("input", out).0, 1);
}

#[test]
fn a_word_return_that_is_not_unsigned_truncs_to_its_low_limb_in_the_caller() {
    // @neg returns -9 (a word: low limb -9, high -1) and @big returns a
    // zext of -1 (Unsigned: low limb -1, high 0). The caller truncs both
    // and reads their high halves. Each failed check sets a bit.
    let src = format!(
        "{WORD_IN_MAIN}\
         define i64 @neg(i32 %c) noinline {{\n\
         start:\n\
         \x20 %z = icmp eq i32 %c, 0\n\
         \x20 %v = select i1 %z, i64 -9, i64 -9\n\
         \x20 ret i64 %v\n}}\n\
         define i64 @big(i32 %x) noinline {{\n\
         start:\n\
         \x20 %w = zext i32 %x to i64\n\
         \x20 ret i64 %w\n}}\n\
         define i32 @main(i32 %argc, ptr %argv) {{\n\
         start:\n\
         \x20 %c = call i32 @id32(i32 1)\n\
         \x20 %n = call i64 @neg(i32 %c)\n\
         \x20 %nl = trunc i64 %n to i32\n\
         \x20 %nhi = lshr i64 %n, 32\n\
         \x20 %nh = trunc i64 %nhi to i32\n\
         \x20 %u = call i64 @big(i32 -1)\n\
         \x20 %ul = trunc i64 %u to i32\n\
         \x20 %uhi = lshr i64 %u, 32\n\
         \x20 %uh = trunc i64 %uhi to i32\n\
         \x20 %c1 = icmp eq i32 %nl, -9\n\
         \x20 %c2 = icmp eq i32 %nh, -1\n\
         \x20 %c3 = icmp eq i32 %ul, -1\n\
         \x20 %c4 = icmp eq i32 %uh, 0\n\
         \x20 %b1 = select i1 %c1, i32 0, i32 1\n\
         \x20 %b2 = select i1 %c2, i32 0, i32 2\n\
         \x20 %b3 = select i1 %c3, i32 0, i32 4\n\
         \x20 %b4 = select i1 %c4, i32 0, i32 8\n\
         \x20 %s1 = or i32 %b1, %b2\n\
         \x20 %s2 = or i32 %b3, %b4\n\
         \x20 %s = or i32 %s1, %s2\n\
         \x20 ret i32 %s\n}}\n"
    );
    let out = translate_bare(&src);
    for f in ["neg", "big"] {
        let body = function_asm(&out.assembly, f);
        assert!(!returns_two_limbs(&body), "{f}\n{}", body.join("\n"));
    }
    assert_eq!(execute("input", out).0, 0);
}

#[test]
fn a_function_the_lowering_calls_itself_keeps_the_limbs() {
    // @memset is called directly with words and also by the lowering of
    // llvm.memset, which passes its i64 length as limbs (call_named).
    // Both calls must pass the same number of registers.
    let src = "@buf = global [32 x i8] zeroinitializer, align 4\n\
               declare void @llvm.memset.p0.i64(ptr, i8, i64, i1)\n\
               define ptr @memset(ptr %d, i32 %c, i64 %n) noinline {\nstart:\n\
               \x20 %z = icmp eq i64 %n, 0\n\
               \x20 br i1 %z, label %done, label %loop\n\
               loop:\n\
               \x20 %i = phi i64 [ 0, %start ], [ %j, %loop ]\n\
               \x20 %i32 = trunc i64 %i to i32\n\
               \x20 %p = getelementptr i8, ptr %d, i32 %i32\n\
               \x20 %b = trunc i32 %c to i8\n\
               \x20 store i8 %b, ptr %p, align 1\n\
               \x20 %j = add i64 %i, 1\n\
               \x20 %more = icmp ult i64 %j, %n\n\
               \x20 br i1 %more, label %loop, label %done\n\
               done:\n\x20 ret ptr %d\n}\n\
               define i32 @main(i32 %argc, ptr %argv) {\nstart:\n\
               \x20 %a = call ptr @memset(ptr @buf, i32 1, i64 8)\n\
               \x20 call void @llvm.memset.p0.i64(ptr @buf, i8 2, i64 4, i1 false)\n\
               \x20 %l = load i8, ptr getelementptr (i8, ptr @buf, i32 5), align 1\n\
               \x20 %f = load i8, ptr @buf, align 1\n\
               \x20 %s = add i8 %l, %f\n\
               \x20 %r = zext i8 %s to i32\n\
               \x20 ret i32 %r\n}\n";
    // bare.s defines memset itself, so only the translation is checked.
    let out = detrytus_tc::ll::translate_text(src, &[]).unwrap_or_else(|e| panic!("{e}"));
    let main = function_asm(&out.assembly, "main");
    let w = call_widths(&main, "memset");
    assert_eq!(w.len(), 2, "{}", main.join("\n"));
    assert_eq!(w[0], w[1], "{}", main.join("\n"));
}

// --- an add whose result only reaches a word (#120) ---------------------------

/// `v` as a word holds it: its residue modulo 3^27, from -WORD_MAX to
/// WORD_MAX. The value `sw` stores of any `i64`.
fn wrap27(v: i128) -> i64 {
    let m = 2 * WORD_MAX as i128 + 1;
    let r = v.rem_euclid(m);
    (if r > WORD_MAX as i128 { r - m } else { r }) as i64
}

/// IR for `@f(p, q)`, with `body` (which ends in `ret i32`) after
/// `%w`, the word at `p`; and `main`, which puts `input` at `p`, calls
/// it and returns `want == the word f left at q` plus twice what f
/// returned.
fn wrap_program(input: i64, body: &str, want: i64) -> String {
    format!(
        "@testwords = external global [6 x i8]\n\
         declare i64 @detrytus.lw(ptr)\n\
         declare void @detrytus.sw(ptr, i64)\n\
         define i64 @id64(i64 %v) noinline {{\nstart:\n\x20 ret i64 %v\n}}\n\
         define i32 @f(ptr %p, ptr %q) noinline {{\n\
         start:\n\
         \x20 %w = call i64 @detrytus.lw(ptr %p)\n\
         {body}}}\n\
         define i32 @main(i32 %argc, ptr %argv) {{\n\
         start:\n\
         \x20 %w2 = getelementptr i8, ptr @testwords, i32 3\n\
         \x20 call void @detrytus.sw(ptr @testwords, i64 {input})\n\
         \x20 %r = call i32 @f(ptr @testwords, ptr %w2)\n\
         \x20 %b = call i64 @detrytus.lw(ptr %w2)\n\
         \x20 %ok = icmp eq i64 %b, {want}\n\
         \x20 %e = zext i1 %ok to i32\n\
         \x20 %r2 = shl i32 %r, 1\n\
         \x20 %t = add i32 %e, %r2\n\
         \x20 ret i32 %t\n}}\n"
    )
}

/// The instructions of `@f` in `src` that make or take limbs, and the
/// run's exit code.
fn limb_ops_and_exit(src: &str) -> (usize, i64) {
    let out = translate_bare(src);
    let body = function_asm(&out.assembly, "f");
    let n = count_ops(&body, &["band", "bsh", "bxor", "mul"]);
    (n, execute("input", out).0)
}

#[test]
fn a_word_plus_one_stored_is_one_add_and_no_join() {
    // The Proc::ready shape: lw, add 1, sw. No limb is made.
    let body = "\x20 %s = add i64 %w, 1\n\
                \x20 call void @detrytus.sw(ptr %q, i64 %s)\n\
                \x20 ret i32 0\n";
    let (limb_ops, exit) = limb_ops_and_exit(&wrap_program(41, body, 42));
    assert_eq!((limb_ops, exit), (0, 1));
}

#[test]
fn a_sum_stored_past_either_edge_of_a_word_wraps_as_the_join_did() {
    // WORD_MAX + 1 is -WORD_MAX, and -WORD_MAX - 1 is WORD_MAX: what the
    // join of the exact i64 stored on the base. The base was checked to
    // store the same values in review; these are the 27-trit wraps.
    assert_eq!(wrap27(WORD_MAX as i128 + 1), -WORD_MAX);
    assert_eq!(wrap27(-(WORD_MAX as i128) - 1), WORD_MAX);
    for (input, op, k, want) in [
        (WORD_MAX, "add", 1, -WORD_MAX),
        (-WORD_MAX, "add", -1, WORD_MAX),
        (-WORD_MAX, "sub", 1, WORD_MAX),
        (WORD_MAX, "sub", -1, -WORD_MAX),
        (WORD_MAX, "add", WORD_MAX, -1),
    ] {
        let body = format!(
            "\x20 %s = {op} i64 %w, {k}\n\
             \x20 call void @detrytus.sw(ptr %q, i64 %s)\n\
             \x20 ret i32 0\n"
        );
        let (limb_ops, exit) = limb_ops_and_exit(&wrap_program(input, &body, want));
        assert_eq!((limb_ops, exit), (0, 1), "{op} {input} {k}");
    }
}

#[test]
fn an_nsw_chain_past_the_word_range_stores_the_wrapped_sum() {
    // out_trytes: ((t2 * 19683 + t1) * 19683 + t0) of three sexts, the
    // first product past a word (2^31 * 19683 is 4e13) and the whole
    // 8e17, inside an i64. Two multiplies and two adds, no join.
    let (t2, t1, t0) = (2147483647i128, -2147483648i128, 1234567i128);
    let exact = (t2 * 19683 + t1) * 19683 + t0;
    assert!(exact < i64::MAX as i128 && exact > WORD_MAX as i128);
    let body = "\x20 %a = call i64 @id64(i64 2147483647)\n\
                \x20 %t2 = trunc i64 %a to i32\n\
                \x20 %b = call i64 @id64(i64 -2147483648)\n\
                \x20 %t1 = trunc i64 %b to i32\n\
                \x20 %t0 = trunc i64 1234567 to i32\n\
                \x20 %e2 = sext i32 %t2 to i64\n\
                \x20 %e1 = sext i32 %t1 to i64\n\
                \x20 %e0 = sext i32 %t0 to i64\n\
                \x20 %m1 = mul nsw i64 %e2, 19683\n\
                \x20 %a1 = add nsw i64 %m1, %e1\n\
                \x20 %m2 = mul nsw i64 %a1, 19683\n\
                \x20 %s = add nsw i64 %m2, %e0\n\
                \x20 call void @detrytus.sw(ptr %q, i64 %s)\n\
                \x20 ret i32 0\n";
    let src = wrap_program(0, body, wrap27(exact));
    let out = translate_bare(&src);
    let f = function_asm(&out.assembly, "f");
    // Two multiplies for the chain, and none to join: the sexts are
    // words, and the products and sums are word ops. Each multiplies by
    // 3^9, so the back end makes it a shift.
    assert_eq!(count_ops(&f, &["mul", "shi"]), 2, "{}", f.join("\n"));
    assert_eq!(execute("input", out).0, 1);
}

#[test]
fn a_sum_with_a_use_besides_the_store_keeps_its_exact_value() {
    // %s = WORD_MAX + 1 is stored (wrapped) and compared (exactly):
    // f returns 1 for s > WORD_MAX, so the compare saw the i64.
    let body = "\x20 %s = add i64 %w, 1\n\
                \x20 call void @detrytus.sw(ptr %q, i64 %s)\n\
                \x20 %c = icmp sgt i64 %s, 3812798742493\n\
                \x20 %r = zext i1 %c to i32\n\
                \x20 ret i32 %r\n";
    let (_, exit) = limb_ops_and_exit(&wrap_program(WORD_MAX, body, -WORD_MAX));
    assert_eq!(exit, 3);
}

#[test]
fn a_sum_returned_as_an_i64_keeps_its_exact_value() {
    let src = format!(
        "@testwords = external global [6 x i8]\n\
         declare i64 @detrytus.lw(ptr)\n\
         declare void @detrytus.sw(ptr, i64)\n\
         define i64 @f(ptr %p) noinline {{\n\
         start:\n\
         \x20 %w = call i64 @detrytus.lw(ptr %p)\n\
         \x20 %s = add i64 %w, 1\n\
         \x20 call void @detrytus.sw(ptr %p, i64 %s)\n\
         \x20 ret i64 %s\n}}\n\
         define i32 @main(i32 %argc, ptr %argv) {{\n\
         start:\n\
         \x20 call void @detrytus.sw(ptr @testwords, i64 {WORD_MAX})\n\
         \x20 %r = call i64 @f(ptr @testwords)\n\
         \x20 %ok = icmp eq i64 %r, {}\n\
         \x20 %e = zext i1 %ok to i32\n\
         \x20 ret i32 %e\n}}\n",
        WORD_MAX + 1
    );
    assert_eq!(run_text(&src).0, 1);
}

#[test]
fn an_nsw_op_on_limbs_joins_them_and_stores_the_wrapped_sum() {
    // %x is a call's result, so limbs, past a word. The add is nsw, so
    // it is one word add of the joined %x: 5,000,000,007 wrapped.
    let body = "\x20 %x = call i64 @id64(i64 5000000000000000000)\n\
                \x20 %s = add nsw i64 %x, 7\n\
                \x20 call void @detrytus.sw(ptr %q, i64 %s)\n\
                \x20 ret i32 0\n";
    let want = wrap27(5_000_000_000_000_000_007);
    let (_, exit) = limb_ops_and_exit(&wrap_program(0, body, want));
    assert_eq!(exit, 1);
}

#[test]
fn an_add_without_nsw_that_wraps_at_2_to_the_64_stores_what_the_limbs_gave() {
    // i64::MAX + 1 wraps to i64::MIN, and it is that which is stored.
    let body = "\x20 %x = call i64 @id64(i64 9223372036854775807)\n\
                \x20 %s = add i64 %x, 1\n\
                \x20 call void @detrytus.sw(ptr %q, i64 %s)\n\
                \x20 ret i32 0\n";
    let want = wrap27(i64::MIN as i128);
    let (_, exit) = limb_ops_and_exit(&wrap_program(0, body, want));
    assert_eq!(exit, 1);
}

#[test]
fn a_mul_of_words_without_nsw_that_stays_in_range_stores_the_product() {
    // 3e9 squared is 9e18, inside an i64 though not a word.
    let body = "\x20 %s = mul i64 %w, %w\n\
                \x20 call void @detrytus.sw(ptr %q, i64 %s)\n\
                \x20 ret i32 0\n";
    let want = wrap27(9_000_000_000_000_000_000);
    let (_, exit) = limb_ops_and_exit(&wrap_program(3_000_000_000, body, want));
    assert_eq!(exit, 1);
}

#[test]
fn a_wrap_only_sum_feeds_a_builtin_that_wraps_it_too() {
    // wadd(s, 1) of s = WORD_MAX + 1 (-WORD_MAX as a word) is -WORD_MAX + 1.
    let body = "\x20 %s = add i64 %w, 1\n\
                \x20 %t = call i64 @detrytus.wadd(i64 %s, i64 1)\n\
                \x20 call void @detrytus.sw(ptr %q, i64 %t)\n\
                \x20 ret i32 0\n";
    let src = wrap_program(WORD_MAX, body, -WORD_MAX + 1).replacen(
        "declare i64 @detrytus.lw",
        "declare i64 @detrytus.wadd(i64, i64)\ndeclare i64 @detrytus.lw",
        1,
    );
    assert_eq!(limb_ops_and_exit(&src), (0, 1));
}

// --- signed division of words (#120) ---------------------------------------

/// IR for `@f(p, q)`: the words at `p` and `p + 3` divided (`op` is
/// `sdiv` or `srem`), the result stored at `q`, and checked three ways
/// against `want`, a stored word, a `trunc` to `i32` and a signed
/// compare with 0. `main` returns the bits that held, 7 for all.
fn division_program(op: &str, a: i64, b: i64, want: i64) -> String {
    format!(
        "@testwords = external global [9 x i8]\n\
         declare i64 @detrytus.lw(ptr)\n\
         declare void @detrytus.sw(ptr, i64)\n\
         define i32 @f(ptr %p, ptr %q) noinline {{\n\
         start:\n\
         \x20 %pb = getelementptr i8, ptr %p, i32 3\n\
         \x20 %a = call i64 @detrytus.lw(ptr %p)\n\
         \x20 %b = call i64 @detrytus.lw(ptr %pb)\n\
         \x20 %r = {op} i64 %a, %b\n\
         \x20 call void @detrytus.sw(ptr %q, i64 %r)\n\
         \x20 %s = call i64 @detrytus.lw(ptr %q)\n\
         \x20 %o1 = icmp eq i64 %s, {want}\n\
         \x20 %t = trunc i64 %r to i32\n\
         \x20 %o2 = icmp eq i32 %t, {want32}\n\
         \x20 %n = icmp slt i64 %r, 0\n\
         \x20 %o3 = icmp eq i1 %n, {neg}\n\
         \x20 %z1 = zext i1 %o1 to i32\n\
         \x20 %z2 = zext i1 %o2 to i32\n\
         \x20 %z3 = zext i1 %o3 to i32\n\
         \x20 %y2 = shl i32 %z2, 1\n\
         \x20 %y3 = shl i32 %z3, 2\n\
         \x20 %u = or i32 %z1, %y2\n\
         \x20 %v = or i32 %u, %y3\n\
         \x20 ret i32 %v\n}}\n\
         define i32 @main(i32 %argc, ptr %argv) {{\n\
         start:\n\
         \x20 %pb = getelementptr i8, ptr @testwords, i32 3\n\
         \x20 %q = getelementptr i8, ptr @testwords, i32 6\n\
         \x20 call void @detrytus.sw(ptr @testwords, i64 {a})\n\
         \x20 call void @detrytus.sw(ptr %pb, i64 {b})\n\
         \x20 %r = call i32 @f(ptr @testwords, ptr %q)\n\
         \x20 ret i32 %r\n}}\n",
        want32 = want as i32,
        neg = want < 0,
    )
}

/// `f`'s instructions of the kinds `ops`, and whether the program calls
/// a division helper, and what it returns.
fn division_run(op: &str, a: i64, b: i64, want: i64) -> (usize, bool, i64) {
    let out = translate_bare(&division_program(op, a, b, want));
    let f = function_asm(&out.assembly, "f");
    let n = count_ops(&f, &["div", "rem"]);
    let helper = out.assembly.contains("ll$sdiv64") || out.assembly.contains("ll$srem64");
    (n, helper, execute("input", out).0)
}

#[test]
fn signed_division_of_two_words_is_one_div_or_rem() {
    // Every sign combination, by 1 and -1, and a dividend of 0 or the
    // extremes: the quotient truncates toward zero, the remainder takes
    // the dividend's sign, as LLVM's do.
    let w = WORD_MAX;
    let mut cases = Vec::new();
    for a in [7i64, -7, 0, 1, -1, 12, -12, w, -w] {
        for b in [2i64, -2, 3, -3, 1, -1, 7, -7, 5, -5, w, -w, 13] {
            cases.push((a, b));
        }
    }
    for (a, b) in cases {
        let q = a / b;
        assert_eq!(division_run("sdiv", a, b, q), (1, false, 7), "sdiv {a} {b}");
        let r = a % b;
        assert_eq!(division_run("srem", a, b, r), (1, false, 7), "srem {a} {b}");
    }
}

#[test]
fn a_division_of_words_by_zero_traps() {
    // LLVM leaves it undefined and rustc checks it before it gets here;
    // the machine's `div` and `rem` trap (isa.md 7.1). So do the
    // builtins, which are the instructions.
    for a in [5i64, -5, 0] {
        for (op, ins) in [("sdiv", "div"), ("srem", "rem")] {
            let out = translate_bare(&division_program(op, a, 0, 0));
            let f = function_asm(&out.assembly, "f");
            assert_eq!(count_ops(&f, &["div", "rem"]), 1, "{op} {a} 0: one instruction");
            assert!(!out.assembly.contains(&format!("ll${op}64")), "{op} {a} 0: no helper");
            assert_eq!(division_trap(&out), ins, "{op} {a} 0");
        }
    }
    for (builtin, ins) in [("wdiv", "div"), ("wrem", "rem")] {
        let src = format!(
            "@testwords = external global [6 x i8]\n\
             declare i64 @detrytus.lw(ptr)\n\
             declare i64 @detrytus.{builtin}(i64, i64)\n\
             define i32 @main(i32 %argc, ptr %argv) {{\n\
             start:\n\
             \x20 %z = call i64 @detrytus.lw(ptr @testwords)\n\
             \x20 %r = call i64 @detrytus.{builtin}(i64 5, i64 %z)\n\
             \x20 %t = trunc i64 %r to i32\n\
             \x20 ret i32 %t\n}}\n"
        );
        assert_eq!(division_trap(&translate_bare(&src)), ins, "{builtin}");
    }
}

#[test]
fn a_division_by_zero_traps_whatever_the_width() {
    // An i32 divides on the machine's div or rem. Wider integers on
    // limbs run a helper, and a zero divisor known only at run time
    // reaches the machine's div there, so it traps too: -7 / 0 neither
    // loops nor returns a value.
    for ty in ["i32", "i64", "i128"] {
        for op in ["udiv", "urem", "sdiv", "srem"] {
            let ret =
                if ty == "i32" { "ret i32 %r" } else { "%t = trunc {ty} %r to i32\n  ret i32 %t" };
            let ret = ret.replace("{ty}", ty);
            let src = format!(
                "@a = global {ty} -7\n\
                 @z = global {ty} 0\n\
                 define i32 @main(i32 %argc, ptr %argv) {{\n\
                 start:\n\
                 \x20 %a = load {ty}, ptr @a\n\
                 \x20 %z = load {ty}, ptr @z\n\
                 \x20 %r = {op} {ty} %a, %z\n\
                 \x20 {ret}\n}}\n"
            );
            let out = translate_bare(&src);
            let want = if ty == "i32" {
                if op.ends_with("div") { "div" } else { "rem" }
            } else {
                let helper = format!("ll${op}{}", &ty[1..]);
                assert!(out.assembly.contains(&helper), "{op} {ty} calls {helper}");
                "div"
            };
            assert_eq!(division_trap(&out), want, "{op} {ty}");
        }
    }
}

#[test]
fn a_shift_left_by_a_variable_past_the_width_does_not_trap() {
    // LLVM makes `shl` by the width or more poison, not undefined
    // behaviour, so rustc may shift before it knows the count is in range
    // and select the result away after: trynum's `B32::shl` is `shl i32
    // %b, %n` then `select (n < 32), %shl, 0` (#151). The shift must give
    // some value without trapping, and the exact one below the width.
    // Each width is one program, which returns 0 or the failing case + 1.
    for bits in [21u32, 24, 31, 32, 64] {
        let ty = format!("i{bits}");
        let max = if bits == 64 { u64::MAX as u128 } else { (1u128 << bits) - 1 };
        let mut counts = vec![0, 1, 31, 32, 33, bits - 1, bits, bits + 1, 63, 64, 65];
        counts.retain(|&n| (n as u128) <= max);
        let counts: Vec<u128> = counts.into_iter().map(u128::from).chain([max]).collect();
        let cases: Vec<(u128, u128)> = counts
            .iter()
            .flat_map(|&n| [max, 0x5a5a_5a5a_5a5a_5a5a & max, 1].map(|a| (a, n)))
            .collect();
        // Globals of 32 or 64 bits, as LLVM writes their constants: signed.
        let gt = if bits <= 32 { "i32" } else { "i64" };
        let stored = |v: u128| if bits <= 32 { v as u32 as i32 as i64 } else { v as u64 as i64 };
        let signed = |v: u128| {
            if v >> (bits - 1) == 1 { v as i128 - (max as i128 + 1) } else { v as i128 }
        };
        let mut src = String::new();
        let mut body = String::from("start:\n  br label %c0\n");
        for (k, &(a, n)) in cases.iter().enumerate() {
            let want = if n < bits as u128 { (a << n) & max } else { 0 };
            src +=
                &format!("@a{k} = global {gt} {}\n@n{k} = global {gt} {}\n", stored(a), stored(n));
            // Loaded from memory, so that neither operand is a constant
            // the translator could fold.
            let g = if bits < 32 { ".0" } else { "" };
            body += &format!(
                "c{k}:\n  %a{k}{g} = load {gt}, ptr @a{k}\n  %n{k}{g} = load {gt}, ptr @n{k}\n"
            );
            if bits < 32 {
                body += &format!(
                    "  %a{k} = trunc i32 %a{k}.0 to {ty}\n  %n{k} = trunc i32 %n{k}.0 to {ty}\n"
                );
            }
            body += &format!(
                "  %in{k} = icmp ult {ty} %n{k}, {bits}\n\
                 \x20 %s{k} = shl {ty} %a{k}, %n{k}\n\
                 \x20 %r{k} = select i1 %in{k}, {ty} %s{k}, {ty} 0\n\
                 \x20 %ok{k} = icmp eq {ty} %r{k}, {}\n\
                 \x20 br i1 %ok{k}, label %c{}, label %bad{k}\n\
                 bad{k}:\n  ret i32 {}\n",
                signed(want),
                k + 1,
                k + 1,
            );
        }
        body += &format!("c{}:\n  ret i32 0\n", cases.len());
        src += &format!("define i32 @main(i32 %argc, ptr %argv) {{\n{body}}}\n");
        let out = translate_bare(&src);
        let divides = count_ops(&function_asm(&out.assembly, "main"), &["div", "rem"]);
        let failed = execute("input", out).0;
        let case = (failed > 0).then(|| cases[failed as usize - 1]);
        assert_eq!(failed, 0, "shl {ty}: (a, n) = {case:x?} gives the wrong value");
        // A count past the width given to no case above must not trap
        // either: up to 32 bits the shift is done in line, by no division.
        if bits <= 32 {
            assert_eq!(divides, 0, "shl {ty}: nothing that can trap");
        }
    }
}

#[test]
fn a_division_with_a_dividend_on_limbs_stays_on_the_helper() {
    // The dividend is an i64 load, not a word: limbs, as before.
    for (op, want) in [("sdiv", -3i64), ("srem", -1)] {
        let src = format!(
            "define i32 @main(i32 %argc, ptr %argv) {{\n\
             start:\n\
             \x20 %m = alloca i64, align 8\n\
             \x20 store i64 -7, ptr %m, align 8\n\
             \x20 %a = load i64, ptr %m, align 8\n\
             \x20 %r = {op} i64 %a, 2\n\
             \x20 %ok = icmp eq i64 %r, {want}\n\
             \x20 %e = zext i1 %ok to i32\n\
             \x20 ret i32 %e\n}}\n"
        );
        let out = translate_bare(&src);
        assert!(out.assembly.contains(&format!("ll${op}64")), "{op}");
        assert_eq!(execute("input", out).0, 1, "{op}");
    }
}

#[test]
fn a_quotient_of_words_is_a_word_that_feeds_more_word_code() {
    // (a / b) / c of three words is two divs and no helper, and a
    // remainder, which may be negative, is signed all the way.
    let src = "declare i64 @detrytus.lw(ptr)\n\
               define i32 @main(i32 %argc, ptr %argv) {\n\
               start:\n\
               \x20 %a = sext i32 -100 to i64\n\
               \x20 %b = sext i32 7 to i64\n\
               \x20 %c = sext i32 -3 to i64\n\
               \x20 %q = sdiv i64 %a, %b\n\
               \x20 %r = srem i64 %q, %c\n\
               \x20 %s = sdiv i64 %r, 1\n\
               \x20 %ok = icmp eq i64 %s, -2\n\
               \x20 %t = srem i64 %a, %b\n\
               \x20 %ok2 = icmp eq i64 %t, -2\n\
               \x20 %u = sdiv i64 %a, %c\n\
               \x20 %ok3 = icmp eq i64 %u, 33\n\
               \x20 %z = zext i1 %ok to i32\n\
               \x20 %z2 = zext i1 %ok2 to i32\n\
               \x20 %z3 = zext i1 %ok3 to i32\n\
               \x20 %s2 = add i32 %z, %z2\n\
               \x20 %s3 = add i32 %s2, %z3\n\
               \x20 ret i32 %s3\n}\n";
    let out = translate_bare(src);
    assert!(!out.assembly.contains("ll$sdiv64") && !out.assembly.contains("ll$srem64"));
    assert_eq!(execute("input", out).0, 3);
}

// --- a parameter that is only truncated is its low limb (#133) -------------

/// The low limb of an `i64` as the unsigned value an `i32` is held as.
fn low_limb(v: i64) -> u64 {
    v as u64 & 0xffff_ffff
}

#[test]
fn the_retry_if_shape_has_no_mask_in_the_callee_and_the_constant_at_the_caller() {
    // @f(x) stores the i32 of x and returns whether it is -10 or -9, as
    // retry_if compares what the callers pass. Both callers give a word
    // that is not unsigned; the callee only truncates it.
    let src = "@sink = internal global i32 0, align 4\n\
               define i32 @f(i64 %x) noinline {\n\
               start:\n\
               \x20 %t = trunc i64 %x to i32\n\
               \x20 store i32 %t, ptr @sink, align 4\n\
               \x20 %a = icmp eq i32 %t, -10\n\
               \x20 %b = icmp eq i32 %t, -9\n\
               \x20 %c = or i1 %a, %b\n\
               \x20 %r = zext i1 %c to i32\n\
               \x20 ret i32 %r\n}\n\
               define i32 @main(i32 %argc, ptr %argv) {\n\
               start:\n\
               \x20 %p = call i32 @f(i64 -10)\n\
               \x20 %q = call i32 @f(i64 -9)\n\
               \x20 %r = call i32 @f(i64 5)\n\
               \x20 %s = add i32 %p, %q\n\
               \x20 %u = shl i32 %s, 1\n\
               \x20 %v = add i32 %u, %r\n\
               \x20 ret i32 %v\n}\n";
    let out = translate_bare(src);
    let f = function_asm(&out.assembly, "f");
    let main = function_asm(&out.assembly, "main");
    // The callee does not make the mask: no `band`, no 2^32 - 1.
    assert_eq!(count_ops(&f, &["band"]), 0, "{}", f.join("\n"));
    assert!(!f.iter().any(|l| l.contains("4294967295")), "{}", f.join("\n"));
    // The caller loads the i32 form of each constant, in one register.
    for k in ["4294967286", "4294967287"] {
        assert!(main.iter().any(|l| l.contains(k)), "{k}\n{}", main.join("\n"));
    }
    assert_eq!(call_widths(&main, "f"), [(1, 0), (1, 0), (1, 0)], "{}", main.join("\n"));
    assert_eq!(execute("input", out).0, 4);
}

/// IR for `@f(i64 %x) -> i32` that returns `body`'s `%r`, with `main`
/// calling it as `calls` says and returning 1 when all is as expected.
fn trunc_only(body: &str, calls: &str) -> String {
    format!(
        "{WORD_IN_MAIN}\
         define i32 @f(i64 %x) noinline {{\nstart:\n{body}  ret i32 %r\n}}\n\
         define i32 @main(i32 %argc, ptr %argv) {{\nstart:\n{calls}  ret i32 %z\n}}\n"
    )
}

#[test]
fn a_limb_value_with_a_nonzero_high_half_gives_its_low_32_bits() {
    // 1280 * 2^32 + 7, and its negation (2^32 - 7 below 2^32), each from
    // a call, so each is limbs in the caller (past the word range).
    let src = trunc_only(
        "\x20 %r = trunc i64 %x to i32\n",
        "\x20 %b = call i64 @id64(i64 5497558138887)\n\
         \x20 %n = call i64 @id64(i64 -5497558138887)\n\
         \x20 %p = call i32 @f(i64 %b)\n\
         \x20 %q = call i32 @f(i64 %n)\n\
         \x20 %pok = icmp eq i32 %p, 7\n\
         \x20 %qok = icmp eq i32 %q, -7\n\
         \x20 %ok = and i1 %pok, %qok\n\
         \x20 %z = zext i1 %ok to i32\n",
    );
    let out = translate_bare(&src);
    let main = function_asm(&out.assembly, "main");
    assert_eq!(call_widths(&main, "f"), [(1, 0), (1, 0)], "{}", main.join("\n"));
    assert_eq!(execute("input", out).0, 1);
}

#[test]
fn a_computed_negative_word_gives_its_low_32_bits() {
    // sext of an i32 that went through a call: a word, not unsigned.
    let src = trunc_only(
        "\x20 %r = trunc i64 %x to i32\n",
        "\x20 %v = call i32 @id32(i32 -5)\n\
         \x20 %w = sext i32 %v to i64\n\
         \x20 %p = call i32 @f(i64 %w)\n\
         \x20 %ok = icmp eq i32 %p, -5\n\
         \x20 %z = zext i1 %ok to i32\n",
    );
    let out = translate_bare(&src);
    let main = function_asm(&out.assembly, "main");
    assert_eq!(call_widths(&main, "f"), [(1, 0)], "{}", main.join("\n"));
    assert_eq!(execute("input", out).0, 1);
}

#[test]
fn a_trunc_to_i8_and_to_i16_of_a_low_limb_parameter_keep_their_own_bits() {
    // 0x1_2345_6789: i8 is 0x89 = 137, i16 is 0x6789 = 26505.
    let src = trunc_only(
        "\x20 %a = trunc i64 %x to i8\n\
         \x20 %b = trunc i64 %x to i16\n\
         \x20 %c = zext i8 %a to i32\n\
         \x20 %d = zext i16 %b to i32\n\
         \x20 %r = add i32 %c, %d\n",
        "\x20 %p = call i32 @f(i64 4886718345)\n\
         \x20 %ok = icmp eq i32 %p, 26642\n\
         \x20 %z = zext i1 %ok to i32\n",
    );
    let out = translate_bare(&src);
    let main = function_asm(&out.assembly, "main");
    assert_eq!(call_widths(&main, "f"), [(1, 0)], "{}", main.join("\n"));
    assert_eq!(execute("input", out).0, 1);
}

#[test]
fn a_trunc_with_nuw_reads_the_low_limb_too() {
    // The callers pass values through `id64` and a wide one, so the
    // parameter is Low32 (not Unsigned); nuw to i32, i16 and i8.
    for (t, v) in [("i32", 4294967295i64), ("i32", 77), ("i8", 200), ("i16", 65535)] {
        let ext =
            if t == "i32" { String::new() } else { format!("\x20 %e = zext {t} %t to i32\n") };
        let val = if t == "i32" { "%t" } else { "%e" };
        let src = format!(
            "{WORD_IN_MAIN}@v = internal global i64 {v}, align 8\n\
             define i32 @f(i64 %x) noinline {{\nstart:\n\
             \x20 %t = trunc nuw i64 %x to {t}\n{ext}\
             \x20 %r = udiv i32 {val}, 3\n  ret i32 %r\n}}\n\
             define i32 @main(i32 %argc, ptr %argv) {{\nstart:\n\
             \x20 %w = call i64 @id64(i64 5497558138887)\n\
             \x20 %b = load i64, ptr @v, align 8\n\
             \x20 %r = call i32 @f(i64 %b)\n\
             \x20 %u = call i32 @f(i64 undef)\n\
             \x20 %z = mul i32 %u, 0\n\
             \x20 %q = add i32 %r, %z\n\
             \x20 %c = icmp eq i32 %q, {want}\n\
             \x20 %y = zext i1 %c to i32\n\
             \x20 ret i32 %y\n}}\n",
            want = v / 3
        );
        let out = translate_bare(&src);
        let main = function_asm(&out.assembly, "main");
        // One register each, and the parameter is Low32 (the callers
        // include undef and a value the id64 hides), not an i64 pair.
        assert_eq!(call_widths(&main, "f"), [(1, 0), (1, 0)], "{t} {v}\n{}", main.join("\n"));
        assert_eq!(execute("input", out).0, 1, "{t} {v}");
    }
}

#[test]
fn a_low_limb_constant_makes_no_high_limb() {
    // The unread high limb of a negative constant (2^32 - 1) is not made,
    // so it is not counted as a use of a shared constant: four such calls
    // do not hoist the mask over them (`share_constants`).
    let src = "@g = internal global i32 0, align 4\n\
               define i32 @f(i64 %x) noinline {\nstart:\n\
               \x20 %t = trunc i64 %x to i32\n\
               \x20 store i32 %t, ptr @g, align 4\n  ret i32 %t\n}\n\
               define i32 @main(i32 %argc, ptr %argv) {\nstart:\n\
               \x20 %a = call i32 @f(i64 -10)\n  %b = call i32 @f(i64 -9)\n\
               \x20 %c = call i32 @f(i64 -8)\n  %d = call i32 @f(i64 -7)\n\
               \x20 %s = add i32 %a, %b\n  ret i32 %s\n}\n";
    let out = translate_bare(src);
    let main = function_asm(&out.assembly, "main");
    let last = main.iter().rposition(|l| l.trim().starts_with("call ")).unwrap();
    let mask = main.iter().position(|l| l.contains("4294967295"));
    assert!(
        mask.is_none_or(|m| m > last),
        "the mask is hoisted over the calls:\n{}",
        main.join("\n")
    );
}

#[test]
fn a_low_limb_parameter_past_the_sixth_register_is_on_the_stack() {
    // Eight parameters, each only truncated: six in registers, two at
    // 0(sp) and 3(sp), each one word. Each is compared with its own
    // value (a multiply would mask a wrong register).
    let want = [-1, 2, 3, 4, 5, 6, -7, -8];
    let names = ["a", "b", "c", "d", "e", "f", "g", "h"];
    let params: Vec<String> = names.iter().map(|n| format!("i64 %{n}")).collect();
    let mut body = String::new();
    for (k, (n, w)) in names.iter().zip(want).enumerate() {
        body +=
            &format!("\x20 %t{k} = trunc i64 %{n} to i32\n\x20 %c{k} = icmp eq i32 %t{k}, {w}\n");
    }
    body += "\x20 %a0 = and i1 %c0, %c1\n";
    for k in 2..8 {
        body += &format!("\x20 %a{} = and i1 %a{}, %c{k}\n", k - 1, k - 2);
    }
    let src = format!(
        "define i32 @f({}) noinline {{\nstart:\n{body}\x20 %r = zext i1 %a6 to i32\n\
         \x20 ret i32 %r\n}}\n\
         define i32 @main(i32 %argc, ptr %argv) {{\nstart:\n\
         \x20 %r = call i32 @f(i64 -1, i64 2, i64 3, i64 4, i64 5, i64 6, i64 -7, i64 -8)\n\
         \x20 ret i32 %r\n}}\n",
        params.join(", ")
    );
    let out = translate_bare(&src);
    let main = function_asm(&out.assembly, "main");
    assert_eq!(call_widths(&main, "f"), [(6, 2)], "{}", main.join("\n"));
    assert_eq!(execute("input", out).0, 1);
}

#[test]
fn a_low_limb_parameter_and_limb_parameters_share_one_signature() {
    // %a and %c are only truncated; %w is also shifted, so it is read
    // whole and arrives as two limbs between them: a0, a1 and a2, a3.
    // Each part is compared with its own value.
    let src = format!(
        "{WORD_IN_MAIN}\
         define i32 @f(i64 %a, i64 %w, i64 %c) noinline {{\n\
         start:\n\
         \x20 %a1 = trunc i64 %a to i32\n\
         \x20 %c1 = trunc i64 %c to i32\n\
         \x20 %l = trunc i64 %w to i32\n\
         \x20 %s = lshr i64 %w, 32\n\
         \x20 %h = trunc i64 %s to i32\n\
         \x20 %ka = icmp eq i32 %a1, -2\n\
         \x20 %kl = icmp eq i32 %l, 7\n\
         \x20 %kh = icmp eq i32 %h, 1280\n\
         \x20 %kc = icmp eq i32 %c1, -3\n\
         \x20 %t1 = and i1 %ka, %kl\n\
         \x20 %t2 = and i1 %t1, %kh\n\
         \x20 %t3 = and i1 %t2, %kc\n\
         \x20 %r = zext i1 %t3 to i32\n\
         \x20 ret i32 %r\n}}\n\
         define i32 @main(i32 %argc, ptr %argv) {{\n\
         start:\n\
         \x20 %big = call i64 @id64(i64 5497558138887)\n\
         \x20 %r = call i32 @f(i64 -2, i64 %big, i64 -3)\n\
         \x20 ret i32 %r\n}}\n"
    );
    let out = translate_bare(&src);
    let main = function_asm(&out.assembly, "main");
    assert_eq!(call_widths(&main, "f"), [(4, 0)], "{}", main.join("\n"));
    assert_eq!(execute("input", out).0, 1);
}

#[test]
fn a_parameter_with_one_wide_use_keeps_its_word_or_its_limbs() {
    // The callee truncates %x and also stores it whole. Given -9 it is a
    // word (one register); given a value past the word range it is
    // limbs (two). Either way the store and the trunc are right.
    let body = |call: &str, ok: &str| {
        format!(
            "@slot = internal global i64 0, align 8\n\
             @wide = internal global i64 5497558138887, align 8\n\
             {WORD_IN_MAIN}\
             define i32 @f(i64 %x) noinline {{\n\
             start:\n\
             \x20 store i64 %x, ptr @slot, align 8\n\
             \x20 %r = trunc i64 %x to i32\n\
             \x20 ret i32 %r\n}}\n\
             define i32 @main(i32 %argc, ptr %argv) {{\n\
             start:\n\
             {call}\
             \x20 %v = load i64, ptr @slot, align 8\n\
             {ok}\
             \x20 %z = zext i1 %all to i32\n\
             \x20 ret i32 %z\n}}\n"
        )
    };
    let word = body(
        "\x20 %p = call i32 @f(i64 -9)\n",
        "\x20 %a = icmp eq i32 %p, -9\n\x20 %b = icmp eq i64 %v, -9\n\x20 %all = and i1 %a, %b\n",
    );
    let out = translate_bare(&word);
    let main = function_asm(&out.assembly, "main");
    assert_eq!(call_widths(&main, "f"), [(1, 0)], "{}", main.join("\n"));
    assert_eq!(execute("input", out).0, 1);
    let limbs = body(
        "\x20 %big = load i64, ptr @wide, align 8\n\x20 %p = call i32 @f(i64 %big)\n",
        "\x20 %a = icmp eq i32 %p, 7\n\x20 %b = icmp eq i64 %v, 5497558138887\n\
         \x20 %all = and i1 %a, %b\n",
    );
    let out = translate_bare(&limbs);
    let main = function_asm(&out.assembly, "main");
    assert_eq!(call_widths(&main, "f"), [(2, 0)], "{}", main.join("\n"));
    assert_eq!(execute("input", out).0, 1);
}

#[test]
fn the_low_limb_of_a_value_is_what_the_host_says() {
    // The answer for a spread of values, against the host's `as u32`: a
    // trunc-only callee that returns the i32 as an i64, so a wrong low
    // limb (or a stale high one) shows in the sum.
    let values: [i64; 8] = [0, 5, -10, -9, 4294967295, 4294967296, -4294967296, 5497558138887];
    let mut calls = String::new();
    let mut want = 0u64;
    for (k, v) in values.iter().enumerate() {
        calls += &format!("\x20 %c{k} = call i64 @f(i64 {v})\n");
        want = want.wrapping_add(low_limb(*v));
    }
    let sum: String = (1..values.len())
        .map(|k| {
            let prev = if k == 1 { "%c0".to_string() } else { format!("%s{}", k - 1) };
            format!("\x20 %s{k} = add i64 {prev}, %c{k}\n")
        })
        .collect();
    let src = format!(
        "define i64 @f(i64 %x) noinline {{\nstart:\n\
         \x20 %t = trunc i64 %x to i32\n\x20 %r = zext i32 %t to i64\n\x20 ret i64 %r\n}}\n\
         define i32 @main(i32 %argc, ptr %argv) {{\nstart:\n{calls}{sum}\
         \x20 %ok = icmp eq i64 %s{last}, {want}\n\
         \x20 %z = zext i1 %ok to i32\n\x20 ret i32 %z\n}}\n",
        last = values.len() - 1
    );
    assert_eq!(execute("input", translate_bare(&src)).0, 1);
}

/// A function's code is the same wherever its registers' numbers start
/// in the module (#131): here functions before `@g` that take registers
/// until its numbers run past 100, where plain numbers' order as strings
/// turns over.
#[test]
fn a_function_is_the_same_wherever_it_is_in_the_module() {
    // Twelve pairs of limbs live at once, more than there are registers.
    let mut g = String::from("define i64 @g(ptr %p) {\nstart:\n");
    for k in 0..12 {
        g += &format!("  %q{k} = getelementptr i64, ptr %p, i32 {k}\n");
        g += &format!("  %v{k} = load i64, ptr %q{k}\n");
    }
    g += "  %s0 = xor i64 %v0, 0\n";
    for k in 1..12 {
        g += &format!("  %s{k} = add i64 %s{}, %v{}\n", k - 1, 12 - k);
    }
    for k in 0..12 {
        g += &format!("  store i64 %v{k}, ptr %q{}\n", 11 - k);
    }
    g += "  ret i64 %s11\n}\n";
    let code = |before: usize| {
        let mut src = String::from("define void @f(ptr %p) {\nstart:\n");
        for k in 0..before {
            src += &format!("  %a{k} = load i32, ptr %p\n  store i32 %a{k}, ptr %p\n");
        }
        src += "  ret void\n}\n";
        src += &g;
        src += "@gp = global ptr @g\n\
                define i32 @main(i32 %argc, ptr %argv) {\nstart:\n\
                \x20 call void @f(ptr @gp)\n  %h = load ptr, ptr @gp\n\
                \x20 %r = call i64 %h(ptr @gp)\n  %t = trunc i64 %r to i32\n  ret i32 %t\n}\n";
        let asm = translate_bare(&src).assembly;
        let lines = asm.lines().skip_while(|l| *l != "g:").skip(1);
        let body: Vec<&str> = lines.take_while(|l| !l.is_empty()).collect();
        assert!(body.len() > 100, "@g is in the output: {} lines", body.len());
        assert!(asm.find("\nf:").unwrap() < asm.find("\ng:").unwrap(), "@f comes first");
        body.join("\n")
    };
    let first = code(0);
    for before in [1, 5, 11, 45, 200, 400] {
        assert!(code(before) == first, "{before} loads before it");
    }
}

/// `@times3`, `@times3_rev` and `@at3` for #150: a multiply by 3 with
/// the constant on either side, and an index into an array of three
/// bytes, a stride of 3.
const BY_THREE: &str = "define i32 @times3(i32 %x) noinline {\n\
                        start:\n\
                        \x20 %p = mul i32 %x, 3\n\
                        \x20 ret i32 %p\n}\n\
                        define i32 @times3_rev(i32 %x) noinline {\n\
                        start:\n\
                        \x20 %p = mul i32 3, %x\n\
                        \x20 ret i32 %p\n}\n\
                        define ptr @at3(ptr %b, i32 %i) noinline {\n\
                        start:\n\
                        \x20 %p = getelementptr [3 x i8], ptr %b, i32 %i\n\
                        \x20 ret ptr %p\n}\n";

#[test]
fn a_multiply_by_3_and_a_stride_of_3_are_a_shift() {
    // #150: `shi rd, rs, 1`, with no `li` for the 3 and no `mul`. The
    // wrap of the i32 stays, and so does the index's sign extension.
    let src = format!(
        "{BY_THREE}define i32 @main(i32 %argc, ptr %argv) {{\n\
         start:\n\
         \x20 %a = call i32 @times3(i32 %argc)\n\
         \x20 %b = call i32 @times3_rev(i32 %argc)\n\
         \x20 %p = call ptr @at3(ptr %argv, i32 %argc)\n\
         \x20 %q = ptrtoint ptr %p to i32\n\
         \x20 %r = add i32 %a, %b\n\
         \x20 %s = add i32 %r, %q\n\
         \x20 ret i32 %s\n}}\n"
    );
    let out = detrytus_tc::ll::translate_text(&src, &[]).unwrap_or_else(|e| panic!("{e}"));
    for name in ["times3", "times3_rev", "at3"] {
        let body = function_asm(&out.assembly, name);
        let text = body.join("\n");
        assert_eq!(count_ops(&body, &["shi"]), 1, "{name}:\n{text}");
        assert_eq!(count_ops(&body, &["mul"]), 0, "{name}:\n{text}");
        assert!(body.iter().all(|l| !l.trim_start().starts_with("li    ") || !l.ends_with(", 3")));
    }
    let body = function_asm(&out.assembly, "times3");
    assert!(body.iter().any(|l| l.trim() == "shi   a0, a0, 1"), "{}", body.join("\n"));
    let wrap = body.iter().any(|l| l.trim_start().starts_with("band"));
    assert!(wrap, "the i32 wrap is kept:\n{}", body.join("\n"));
}

/// The largest `k` for which `x * 3^k` on `bits` bits is one word
/// multiply (lower.rs `mul_in_word`): any constant up to 20 bits, and
/// one below 2^(41 - bits) after.
fn shi_max_k(bits: u32) -> u32 {
    let below = if bits <= 20 { 1u128 << bits } else { 1 << (41 - bits.min(41)) };
    (1..).take_while(|&k| 3u128.pow(k) < below).last().unwrap_or(0)
}

/// The literal of `v` in `bits` bits as IR writes it, signed.
fn int_lit(v: i128, bits: u32) -> i128 {
    let m = v.rem_euclid(1 << bits);
    if m >= 1 << (bits - 1) { m - (1 << bits) } else { m }
}

#[test]
fn a_multiply_by_a_power_of_3_matches_a_plain_multiply() {
    // For each width: x * 3^k with the constant in the IR, against the
    // same multiply with 3^k loaded from a global (a plain `mul`) and
    // against the host's product wrapped to the width. x comes from a
    // global too, so nothing folds. k runs from 1 to the largest one
    // that is a shift and then past it up to what the width holds (the
    // halves of lower.rs `mul` there), both ways round; a constant of
    // 1, 0 and -3 beside them, which are not shifts. i8 and i16 are
    // the narrow path, i24 and i32 the ones where a product can pass a
    // word. Not i20: an i20 loaded from memory keeps the bits above
    // 20 that its global was written with, with or without #150.
    let mut fns = String::new();
    let mut body = String::new();
    let mut shifts = Vec::new();
    let mut n = 0;
    for bits in [8u32, 16, 24, 32] {
        let t = format!("i{bits}");
        let held = (1..).take_while(|&k| 3u128.pow(k) < 1 << bits).last().unwrap();
        let kmax = shi_max_k(bits);
        assert!(kmax >= 5 && kmax <= held, "i{bits}: {kmax} of {held}");
        let mut consts: Vec<(String, i128)> =
            (1..=held).map(|k| (format!("p{k}"), 3i128.pow(k))).collect();
        consts.extend([("one".into(), 1), ("zero".into(), 0), ("m3".into(), -3)]);
        let xs: Vec<i128> = {
            let top = (1i128 << (bits - 1)) - 1;
            vec![0, 1, -1, 2, -2, 7, -7, 100, top, -top - 1, top / 3, 0xABCDEF % top]
        };
        let xlits: Vec<String> = xs.iter().map(|&x| format!("{t} {}", int_lit(x, bits))).collect();
        let clits: Vec<String> =
            consts.iter().map(|(_, c)| format!("{t} {}", int_lit(*c, bits))).collect();
        fns += &format!(
            "@xs{bits} = global [{} x {t}] [{}]\n@cs{bits} = global [{} x {t}] [{}]\n\
             define {t} @plain{bits}({t} %x, {t} %y) noinline {{\nstart:\n\
             \x20 %p = mul {t} %x, %y\n  ret {t} %p\n}}\n",
            xs.len(),
            xlits.join(", "),
            consts.len(),
            clits.join(", ")
        );
        for (j, (name, c)) in consts.iter().enumerate() {
            let lit = int_lit(*c, bits);
            for (side, ops) in [("l", format!("%x, {lit}")), ("r", format!("{lit}, %x"))] {
                fns += &format!(
                    "define {t} @{name}{side}{bits}({t} %x) noinline {{\nstart:\n\
                     \x20 %p = mul {t} {ops}\n  ret {t} %p\n}}\n"
                );
            }
            let is_shift = (1..=kmax).any(|k| 3i128.pow(k) == *c);
            shifts.push((format!("{name}l{bits}"), is_shift));
            shifts.push((format!("{name}r{bits}"), is_shift));
            for (i, &x) in xs.iter().enumerate() {
                let want = int_lit(x.wrapping_mul(*c), bits);
                body += &format!(
                    "  %xp{n} = getelementptr {t}, ptr @xs{bits}, i32 {i}\n  \
                     %x{n} = load {t}, ptr %xp{n}\n  \
                     %cp{n} = getelementptr {t}, ptr @cs{bits}, i32 {j}\n  \
                     %y{n} = load {t}, ptr %cp{n}\n  \
                     %pl{n} = call {t} @plain{bits}({t} %x{n}, {t} %y{n})\n"
                );
                for side in ["l", "r"] {
                    body += &format!(
                        "  %s{side}{n} = call {t} @{name}{side}{bits}({t} %x{n})\n  \
                         %a{side}{n} = icmp ne {t} %s{side}{n}, %pl{n}\n  \
                         %b{side}{n} = icmp ne {t} %s{side}{n}, {want}\n  \
                         %o{side}{n} = or i1 %a{side}{n}, %b{side}{n}\n  \
                         %z{side}{n} = zext i1 %o{side}{n} to i32\n"
                    );
                }
                body += &format!(
                    "  %cl{n} = add i32 %c{n}, %zl{n}\n  %c{} = add i32 %cl{n}, %zr{n}\n",
                    n + 1
                );
                n += 1;
            }
        }
    }
    let src = format!(
        "{fns}define i32 @main(i32 %argc, ptr %argv) {{\nstart:\n  %c0 = add i32 0, 0\n{body}\
         \x20 ret i32 %c{n}\n}}\n"
    );
    let out = detrytus_tc::ll::translate_text(&src, &[]).unwrap_or_else(|e| panic!("{e}"));
    // The precondition: the powers up to the width's limit are shifts,
    // and 1, 0, -3 and the powers above it are not.
    for (name, is_shift) in &shifts {
        let body = function_asm(&out.assembly, name);
        let shi = count_ops(&body, &["shi"]);
        assert_eq!(shi, usize::from(*is_shift), "{name}:\n{}", body.join("\n"));
    }
    assert!(shifts.iter().filter(|(_, s)| *s).count() == 2 * (5 + 10 + 10 + 5));
    assert_eq!(run_text(&src).0, 0, "products that differ from a plain multiply");
}

#[test]
fn an_index_with_a_stride_of_a_power_of_3_is_a_shift_by_its_exponent() {
    // #150: the offset of element i of an array of s bytes is i * s,
    // for s a power of 3 `shi` by its exponent, and anything else
    // (1, 4, 6, 12) as it was. Indexes come from a global, negative
    // ones too, so the address is made at run time.
    let strides: [(u32, Option<u32>); 11] = [
        (1, None),
        (3, Some(1)),
        (4, None),
        (6, None),
        (9, Some(2)),
        (12, None),
        (27, Some(3)),
        (81, Some(4)),
        (729, Some(6)),
        (6561, Some(8)),
        (19683, Some(9)),
    ];
    let idx: [i64; 9] = [0, 1, -1, 2, -5, 100, -100, 1000, -1000];
    let lits: Vec<String> = idx.iter().map(|i| format!("i32 {i}")).collect();
    let mut src = format!(
        "@buf = global [4 x i8] zeroinitializer\n@idx = global [{} x i32] [{}]\n",
        idx.len(),
        lits.join(", ")
    );
    let mut body = String::new();
    let mut n = 0;
    for (s, _) in strides {
        src += &format!(
            "define ptr @g{s}(ptr %b, i32 %i) noinline {{\nstart:\n\
             \x20 %p = getelementptr [{s} x i8], ptr %b, i32 %i\n  ret ptr %p\n}}\n"
        );
        for (j, i) in idx.iter().enumerate() {
            body += &format!(
                "  %ip{n} = getelementptr i32, ptr @idx, i32 {j}\n  %i{n} = load i32, ptr %ip{n}\n  \
                 %q{n} = call ptr @g{s}(ptr @buf, i32 %i{n})\n  \
                 %qi{n} = ptrtoint ptr %q{n} to i32\n  %bi{n} = ptrtoint ptr @buf to i32\n  \
                 %d{n} = sub i32 %qi{n}, %bi{n}\n  %e{n} = icmp ne i32 %d{n}, {}\n  \
                 %z{n} = zext i1 %e{n} to i32\n  %c{} = add i32 %c{n}, %z{n}\n",
                i * s as i64,
                n + 1
            );
            n += 1;
        }
    }
    src += &format!(
        "define i32 @main(i32 %argc, ptr %argv) {{\nstart:\n  %c0 = add i32 0, 0\n{body}\
         \x20 ret i32 %c{n}\n}}\n"
    );
    let out = detrytus_tc::ll::translate_text(&src, &[]).unwrap_or_else(|e| panic!("{e}"));
    for (s, k) in strides {
        let body = function_asm(&out.assembly, &format!("g{s}"));
        let text = body.join("\n");
        let shifts: Vec<&&str> =
            body.iter().filter(|l| l.trim_start().starts_with("shi ")).collect();
        match k {
            Some(k) => {
                assert_eq!(shifts.len(), 1, "stride {s}:\n{text}");
                assert!(shifts[0].trim_end().ends_with(&format!(", {k}")), "stride {s}:\n{text}");
                assert_eq!(count_ops(&body, &["mul"]), 0, "stride {s}:\n{text}");
            }
            None => assert!(shifts.is_empty(), "stride {s}:\n{text}"),
        }
    }
    assert_eq!(run_text(&src).0, 0, "offsets that are not index times stride");
}

#[test]
fn a_file_that_is_not_llvm_ir_is_refused() {
    // Read beside a real module, a file of no IR at all used to be an
    // empty module: the program built, without what it should have
    // defined. Its name, and its first line, are what the error shows.
    let dir = std::env::temp_dir().join(format!("detrytus-ll-not-ir-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let real = dir.join("prog.ll");
    let junk = dir.join("junk.ll");
    let empty = dir.join("empty.ll");
    std::fs::write(&real, "define i32 @main(i32 %argc, ptr %argv) {\n  ret i32 0\n}\n").unwrap();
    std::fs::write(&junk, "\n; a comment is still not IR\nthis is not IR\n").unwrap();
    std::fs::write(&empty, "").unwrap();
    // The precondition: the real module translates on its own.
    detrytus_tc::ll::translate(&[&real], &[]).unwrap();
    let refused = |paths: &[&Path]| detrytus_tc::ll::translate(paths, &[]).unwrap_err().to_string();
    let shown = junk.display();
    assert_eq!(refused(&[&real, &junk]), format!("{shown}:3: not LLVM IR: this is not IR"));
    assert_eq!(refused(&[&junk]), format!("{shown}:3: not LLVM IR: this is not IR"));
    assert_eq!(
        refused(&[&real, &empty]),
        format!("{}: not LLVM IR: only blank lines and comments", empty.display())
    );
    let pruned = detrytus_tc::ll::prune(&[&real, &junk], &["main"]).unwrap_err().to_string();
    assert_eq!(pruned, format!("{shown}:3: not LLVM IR: this is not IR"));
}

#[test]
fn a_line_that_is_not_llvm_ir_is_refused_among_ir() {
    // Two files run together, or one cut short, still hold IR; the line
    // that is not IR is what gives them away.
    let module = "; ModuleID = 'prog'\n\
         source_filename = \"prog\"\n\
         target datalayout = \"e-m:e-p:32:32\"\n\
         target triple = \"riscv32\"\n\
         module asm(target_cpu: \"generic-rv32\")\n\
         \x20   \".globl foo\"\n\
         \x20   \"foo:\"\n\
         $c = comdat any\n\
         define i32 @main(i32 %argc, ptr %argv) #0 {\n  ret i32 0\n}\n\
         attributes #0 = { nounwind }\n\
         !llvm.module.flags = !{!0}\n\
         !0 = !{i32 1, !\"wchar_size\", i32 4}\n";
    // The precondition: every top-level form rustc writes is read.
    detrytus_tc::ll::translate_text(module, &[]).unwrap();
    let refused = detrytus_tc::ll::translate_text(&format!("{module}this is not IR\n"), &[]);
    assert_eq!(refused.unwrap_err().to_string(), "input.ll:15: not LLVM IR: this is not IR");
}
