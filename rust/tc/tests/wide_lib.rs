//! The 64-bit division functions detrytus ll adds to a program
//! (src/ll/lower/wide.ll), run on the bare machine against the host's
//! arithmetic. The values sit on both sides of where the native `div`
//! takes over from the bit loop: a word's positive range, 3^27 - 1 over
//! 2. 128-bit division is the bit loop alone, so it is the loop's
//! reference for the same operands.

use std::fmt::Write;
use std::path::Path;

use detrytus_core::{Machine, Outcome};

/// The largest positive word, (3^27 - 1) / 2.
const WORD_MAX: u64 = 3_812_798_742_493;

/// A small xorshift generator, so that the cases are the same each run.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    /// Any bits, shifted down to any width.
    fn any(&mut self) -> u64 {
        self.next() >> (self.next() % 64)
    }
}

/// Values at and around each edge, and each of them negated.
fn edges() -> Vec<u64> {
    let mut v = vec![
        0,
        1,
        2,
        3,
        7,
        10_000,
        WORD_MAX - 1,
        WORD_MAX,
        WORD_MAX + 1,
        (1 << 32) - 1,
        1 << 32,
        (1 << 32) + 1,
        1 << 41,
        1 << 42,
        i64::MAX as u64,
        1 << 63,
        u64::MAX,
    ];
    v.extend(v.clone().into_iter().map(u64::wrapping_neg));
    v.sort_unstable();
    v.dedup();
    v
}

/// Every pair of edges, then pairs of random width.
fn pairs() -> Vec<(u64, u64)> {
    let e = edges();
    let mut p: Vec<(u64, u64)> = e.iter().flat_map(|&a| e.iter().map(move |&b| (a, b))).collect();
    let r = &mut Rng(0x9e37_79b9_7f4a_7c15);
    p.extend((0..300).map(|_| (r.any(), r.any())));
    p
}

/// One instruction over a table of cases: the IR type, the operation,
/// and (a, b, answer) as signed decimals.
struct Table {
    name: &'static str,
    ty: &'static str,
    op: &'static str,
    cases: Vec<(i128, i128, i128)>,
}

/// What each routine gives for a zero divisor today: the bit loop runs
/// on, finding every quotient bit set. LLVM leaves it undefined, so the
/// host cannot say.
fn by_zero(op: &str, a: u64) -> u64 {
    match op {
        "udiv" => u64::MAX,
        "urem" | "srem" => a,
        _ => {
            if (a as i64) < 0 {
                1
            } else {
                u64::MAX
            }
        }
    }
}

fn table64(name: &'static str, op: &'static str, f: fn(u64, u64) -> u64) -> Table {
    let cases = pairs()
        .into_iter()
        .map(|(a, b)| {
            let r = if b == 0 { by_zero(op, a) } else { f(a, b) };
            (a as i64 as i128, b as i64 as i128, r as i64 as i128)
        })
        .collect();
    Table { name, ty: "i64", op, cases }
}

/// The same operands as 128-bit integers, the bit loop alone.
fn table128() -> Table {
    let cases = pairs()
        .into_iter()
        .map(|(a, b)| (a as i128, b as i128, a.checked_div(b).map_or(-1, |q| q as i128)))
        .collect();
    Table { name: "udiv128", ty: "i128", op: "udiv", cases }
}

fn global(out: &mut String, name: &str, ty: &str, vals: impl Iterator<Item = i128>) {
    let vals: Vec<String> = vals.map(|v| format!("{ty} {v}")).collect();
    writeln!(out, "@{name} = private constant [{} x {ty}] [{}]", vals.len(), vals.join(", "))
        .unwrap();
}

/// A program whose main runs every table, printing the name and case
/// number of each mismatch and returning how many there were.
fn program(tables: &[Table]) -> String {
    let mut g = String::new();
    let mut calls = String::from("define i32 @main(i32 %argc, ptr %argv) {\nstart:\n");
    for (k, t) in tables.iter().enumerate() {
        let (ty, n) = (t.ty, t.cases.len());
        global(&mut g, &format!("a{k}"), ty, t.cases.iter().map(|c| c.0));
        global(&mut g, &format!("b{k}"), ty, t.cases.iter().map(|c| c.1));
        global(&mut g, &format!("r{k}"), ty, t.cases.iter().map(|c| c.2));
        let label = format!("{}#", t.name);
        writeln!(g, "@s{k} = private constant [{} x i8] c\"{label}\"", label.len()).unwrap();
        write!(
            g,
            "define i32 @t{k}() {{\nstart:\n  br label %loop\n\
             loop:\n\
             \x20 %i = phi i32 [ 0, %start ], [ %i1, %next ]\n\
             \x20 %f = phi i32 [ 0, %start ], [ %f1, %next ]\n\
             \x20 %pa = getelementptr inbounds {ty}, ptr @a{k}, i32 %i\n\
             \x20 %a = load {ty}, ptr %pa\n\
             \x20 %pb = getelementptr inbounds {ty}, ptr @b{k}, i32 %i\n\
             \x20 %b = load {ty}, ptr %pb\n\
             \x20 %pr = getelementptr inbounds {ty}, ptr @r{k}, i32 %i\n\
             \x20 %want = load {ty}, ptr %pr\n\
             \x20 %got = {op} {ty} %a, %b\n\
             \x20 %ok = icmp eq {ty} %got, %want\n\
             \x20 br i1 %ok, label %next, label %bad\n\
             bad:\n\
             \x20 call i32 @write(i32 1, ptr @s{k}, i32 {len})\n\
             \x20 call void @num(i32 %i)\n\
             \x20 br label %next\n\
             next:\n\
             \x20 %no = xor i1 %ok, 1\n\
             \x20 %inc = zext i1 %no to i32\n\
             \x20 %f1 = add i32 %f, %inc\n\
             \x20 %i1 = add i32 %i, 1\n\
             \x20 %more = icmp ult i32 %i1, {n}\n\
             \x20 br i1 %more, label %loop, label %done\n\
             done:\n  ret i32 %f1\n}}\n",
            op = t.op,
            len = label.len(),
        )
        .unwrap();
        let before = if k == 0 { "0".to_string() } else { format!("%e{}", k - 1) };
        writeln!(calls, "  %c{k} = call i32 @t{k}()\n  %e{k} = add i32 {before}, %c{k}").unwrap();
    }
    writeln!(calls, "  ret i32 %e{}\n}}", tables.len() - 1).unwrap();
    // num(i): the case number in decimal and a newline.
    let num = "@digits = private global [12 x i8] zeroinitializer\n\
        define void @num(i32 %v) {\nstart:\n  br label %loop\n\
        loop:\n  %n = phi i32 [ %v, %start ], [ %q, %loop ]\n\
        \x20 %k = phi i32 [ 11, %start ], [ %k1, %loop ]\n\
        \x20 %q = udiv i32 %n, 10\n  %r = urem i32 %n, 10\n\
        \x20 %c = add i32 %r, 48\n  %b = trunc i32 %c to i8\n\
        \x20 %k1 = sub i32 %k, 1\n\
        \x20 %p = getelementptr inbounds i8, ptr @digits, i32 %k1\n\
        \x20 store i8 %b, ptr %p\n  %more = icmp ne i32 %q, 0\n\
        \x20 br i1 %more, label %loop, label %done\n\
        done:\n  %nl = getelementptr inbounds i8, ptr @digits, i32 11\n\
        \x20 store i8 10, ptr %nl\n  %len = sub i32 12, %k1\n\
        \x20 %s = getelementptr inbounds i8, ptr @digits, i32 %k1\n\
        \x20 call i32 @write(i32 1, ptr %s, i32 %len)\n  ret void\n}\n\
        declare i32 @write(i32, ptr, i32)\n";
    format!("{g}{calls}\n{num}")
}

/// Runs the tables: the translated assembly, the exit code, the console
/// and the steps taken.
fn run(tables: &[Table]) -> (String, i64, String, u64) {
    let src = program(tables);
    let bare = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ll/bare.s");
    let out = detrytus_tc::ll::translate_text(&src, &[bare.display().to_string()])
        .unwrap_or_else(|e| panic!("does not translate: {e}"));
    let image = detrytus_asm::assemble(&out.assembly, Some("wide_lib.s"))
        .unwrap_or_else(|e| panic!("does not assemble: {e}"));
    let mut machine = Machine::with_harts(10, 1, 1);
    for (addr, tryte) in image.trytes {
        machine.bus.poke(addr, tryte);
    }
    match machine.run(2_000_000_000) {
        Outcome::Exit { code, steps } => (out.assembly, code, machine.bus.console.text(), steps),
        other => panic!("{other:?}"),
    }
}

/// Each table runs on its own: the program's data sits above its code,
/// and bare.s puts the stack at 9 pages, so all of them at once would
/// reach its reserve (STACK_RESERVE there): a combined image does not
/// build, naming the section it ran into.
#[test]
fn division_agrees_with_the_host_and_the_bit_loop() {
    let tables = [
        table64("udiv", "udiv", |a, b| a / b),
        table64("urem", "urem", |a, b| a % b),
        table64("sdiv", "sdiv", |a, b| (a as i64).wrapping_div(b as i64) as u64),
        table64("srem", "srem", |a, b| (a as i64).wrapping_rem(b as i64) as u64),
        table128(),
    ];
    for t in tables {
        let func = format!("ll${}{}", t.op, &t.ty[1..]);
        let (asm, code, console, _) = run(&[t]);
        // The precondition: the routine under test is in the program.
        assert!(asm.contains(&func), "{func} is not in the translated program");
        assert_eq!((code, console), (0, String::new()), "{func}");
    }
}

/// The bit loop takes about 3,200 steps a division; the native path,
/// with the test's own loop around it, about 105 to 185. `urem` and
/// `sdiv` have no guard of their own and reach the native path through
/// `udiv`, so they are held to the same limit. The answers are the same
/// either way, so only the step count shows which path was taken.
#[test]
fn in_word_division_takes_the_native_path() {
    let cases: Vec<(u64, u64)> = pairs()
        .into_iter()
        .filter(|&(a, b)| a <= WORD_MAX && (1..=WORD_MAX).contains(&b))
        .collect();
    assert!(cases.len() > 50, "too few in-word pairs: {}", cases.len());
    let n = cases.len() as u64;
    const LIMIT: u64 = 400;
    for (name, f) in [
        ("udiv", (|a, b| a / b) as fn(u64, u64) -> u64),
        ("urem", |a, b| a % b),
        ("sdiv", |a, b| (a as i64 / b as i64) as u64),
    ] {
        let cases = cases.iter().map(|&(a, b)| (a as i128, b as i128, f(a, b) as i128)).collect();
        let (_, code, console, steps) = run(&[Table { name, ty: "i64", op: name, cases }]);
        assert_eq!((code, console), (0, String::new()), "{name}");
        assert!(steps / n < LIMIT, "{name}: {} steps a division, over {LIMIT}", steps / n);
    }
}
