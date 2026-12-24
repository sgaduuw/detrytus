//! A `match` on a number with many arms close together goes through a
//! jump table (docs/tryst.md section 5), and takes the arms its patterns
//! say whichever way it goes.

mod common;

use common::*;
use detrytus_core::Outcome;

/// How many jump tables the functions `src` have, with no copies of them,
/// since nothing calls them.
fn tables(src: &str) -> usize {
    jumps(&compiled(&format!("{src}\nfn main() {{}}")).assembly)
}

fn jumps(assembly: &str) -> usize {
    assembly.lines().filter(|l| l.trim_start().starts_with("jalr  zero")).count()
}

/// `fn f` on a `ty`, a match of `arms` (with their commas).
fn f(ty: &str, arms: &str) -> String {
    format!("fn f(x: {ty}) -> Word {{ match x {{ {arms} }} }}\n")
}

/// Arms for `0` to `n - 1`, each giving its number and 100, and `_`.
fn arms(n: i64) -> String {
    (0..n).map(|i| format!("{i} => {}, ", 100 + i)).collect::<String>() + "_ => 7,"
}

/// A `main` that checks `f` at each of `cases`, a number and what it
/// gives: 0, or the place of the first that differs.
fn checks(ty: &str, cases: &[(i64, i64)]) -> String {
    let calls: String = cases
        .iter()
        .enumerate()
        .map(|(k, (x, y))| format!("if f({x} as {ty}) != {y} {{ return {}; }}\n", k + 1))
        .collect();
    format!("fn main() -> Word {{ {calls} 0 }}")
}

const WORD_MAX: i64 = 3_812_798_742_493;

#[test]
fn seventy_arms_take_one_jump() {
    let seventy = f("Word", &arms(70));
    assert_eq!(tables(&seventy), 1);
    let steps = |x: i64| {
        let (mut machine, assembly) = load(&format!("{seventy}fn main() -> Word {{ f({x}) }}"));
        match machine.run(STEPS) {
            Outcome::Exit { code, steps, .. } => {
                assert_eq!(code, 100 + x, "{assembly}");
                steps
            }
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(steps(1), steps(69));
}

/// On both sides of the table, and at the ends of `Word` and `Tryte`.
#[test]
fn numbers_outside_the_table_take_the_last_arm() {
    for lo in [-WORD_MAX, -20, 0, 1000, WORD_MAX - 9] {
        let numbered: String = (0..10).map(|i| format!("{} => {i}, ", lo + i)).collect();
        let src = f("Word", &(numbered + "_ => 77,"));
        assert_eq!(tables(&src), 1);
        let cases: Vec<(i64, i64)> = [lo, lo + 9, lo - 1, lo + 10, -WORD_MAX, WORD_MAX]
            .into_iter()
            .filter(|x| x.abs() <= WORD_MAX)
            .map(|x| (x, if (lo..lo + 10).contains(&x) { x - lo } else { 77 }))
            .collect();
        assert_eq!(exit(&(src + &checks("Word", &cases))), 0, "{lo}");
    }
    let numbered: String = (-9840..-9830).map(|i| format!("{i} => 2, ")).collect();
    let src = f("Tryte", &format!("-9841 => 1, {numbered} _ => 3,"));
    assert_eq!(tables(&src), 1);
    let cases = [(-9841, 1), (-9840, 2), (-9831, 2), (-9830, 3), (9841, 3), (0, 3)];
    assert_eq!(exit(&(src + &checks("Tryte", &cases))), 0);
}

/// Numbers from a seed (a linear congruence), the same in each run.
struct Seed(u64);

impl Seed {
    fn below(&mut self, n: i64) -> i64 {
        self.0 =
            self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) % n as u64) as i64
    }
}

/// Matches made at random, of numbers, ranges and `|` of them, that
/// overlap and leave gaps: each value takes the first arm that names it,
/// as worked out here, through a table and through a chain.
#[test]
fn every_value_finds_its_arm() {
    let mut seed = Seed(4);
    let mut tabled = 0;
    const ROUNDS: usize = 40;
    for round in 0..ROUNDS {
        let ty = if round % 2 == 0 { "Word" } else { "Tryte" };
        let named = round % 3 == 0;
        let base = seed.below(60) - 40;
        let mut text = String::new();
        let mut taken: Vec<Vec<(i64, i64)>> = Vec::new();
        for arm in 0..4 + seed.below(9) {
            let alts: Vec<(i64, i64)> = (0..1 + seed.below(3))
                .map(|_| {
                    let lo = base + seed.below(30);
                    (lo, lo + if seed.below(3) == 0 { seed.below(6) } else { 0 })
                })
                .collect();
            let words: Vec<String> = alts
                .iter()
                .map(|(l, h)| if l == h { format!("{l}") } else { format!("{l}..={h}") })
                .collect();
            text += &format!("{} => {arm}, ", words.join(" | "));
            taken.push(alts);
        }
        text += if named { "n => n as Word + 1000," } else { "_ => 1000," };
        let cases: Vec<(i64, i64)> = (base - 2..base + 38)
            .map(|x| {
                let arm = taken.iter().position(|a| a.iter().any(|&(l, h)| l <= x && x <= h));
                (x, arm.map_or(if named { x + 1000 } else { 1000 }, |a| a as i64))
            })
            .collect();
        let src = f(ty, &text);
        tabled += tables(&src);
        assert_eq!(exit(&(src.clone() + &checks(ty, &cases))), 0, "round {round}\n{src}");
    }
    assert!(tabled > 20 && tabled < ROUNDS, "{tabled} of {ROUNDS} took a table");
}

/// An arm's name writes through to the place matched.
#[test]
fn a_match_on_an_inout_place_writes_through() {
    let arms: String = (0..10).map(|i| format!("{i} => {{ x = {}; }} ", i + 10)).collect();
    let src = format!("fn f(inout x: Word) {{ match x {{ {arms} n => {{ n += 50; }} }} }}\n");
    assert_eq!(tables(&src), 1);
    let main = "fn main() -> Word {
        let mut a = 3; let mut b = 20;
        f(inout a); f(inout b);
        a * 100 + b
    }";
    assert_eq!(exit(&(src + main)), 1370);
}

/// An arm drops its own values, and no other arm's.
#[test]
fn arms_drop_what_they_hold() {
    let arms: String = (1..11).map(|i| format!("{i} => {{ let a = n({i}); note(9); }} ")).collect();
    let more = format!("fn f(x: Word) {{ match x {{ {arms} _ => {{ let a = n(1); }} }} }}\n");
    assert_eq!(tables(&format!("{NOISY}{more}")), 1);
    assert_eq!(log_with(&more, "f(3); f(0); f(8);"), 93198);
}

#[test]
fn a_match_inside_an_arm_has_its_own_table() {
    let src = f("Word", &format!("3 => match y + 2 {{ {} }}, {}", arms(10), arms(10)))
        .replace("x: Word", "x: Word, y: Word");
    assert_eq!(tables(&src), 2);
    let main = "fn main() -> Word {
        if f(3, 3) != 105 { return 1; }
        if f(3, 8) != 7 { return 2; }
        if f(4, 3) != 104 { return 3; }
        f(10, 3)
    }";
    assert_eq!(exit(&(src + main)), 7);
}

/// The first makes too few tests. The others make enough, and what their
/// numbers span refuses them: no table is larger than its source allows.
#[test]
fn a_chain_where_a_table_does_not_pay() {
    let ten: String = (0..10).map(|i| format!("{i} => {}, ", 100 + i)).collect();
    let sparse: String = (0..12).map(|i| format!("{} => {}, ", i * 4, 100 + i)).collect();
    let all = format!("{ten} {}..=-1 => 9, 10..={WORD_MAX} => 7,", -WORD_MAX);
    for (what, arms, cases) in [
        ("nine", arms(9), [(5, 105), (9, 7)]),
        ("sparse", sparse + "_ => 7,", [(5, 7), (8, 102)]),
        ("a wide range", format!("{ten} 100..=100000 => 9, _ => 7,"), [(5, 105), (99_999, 9)]),
        ("all of Word", all, [(-5, 9), (WORD_MAX, 7)]),
    ] {
        let src = f("Word", &arms);
        assert_eq!(tables(&src), 0, "{what}");
        assert_eq!(exit(&(src + &checks("Word", &cases))), 0, "{what}");
    }
}

/// Ranges that leave no `Tryte` outside the table.
#[test]
fn a_table_of_every_tryte_has_no_other_arm() {
    // 3,281 ranges, 6,562 tests: about the fewest a table so wide takes.
    let ranges: Vec<String> =
        (0..3281).map(|i| 6 * i - 9841).map(|l| format!("{l}..={}", (l + 5).min(9841))).collect();
    let arms: String =
        ranges.chunks(41).enumerate().map(|(k, c)| format!("{} => {k}, ", c.join(" | "))).collect();
    let src = f("Tryte", &arms) + &checks("Tryte", &[(-9841, 0), (9841, 80), (0, 40)]);
    let (mut machine, assembly) = load(&src);
    assert_eq!(jumps(&assembly), 1);
    let end = machine.run(STEPS);
    assert!(matches!(end, Outcome::Exit { code: 0, .. }), "{end:?}");
}

#[test]
fn empty_arms_assemble() {
    let arms: String = (0..12).map(|i| format!("{i} => {{}} ")).collect();
    let src = format!("fn f(x: Word) {{ match x {{ {arms} _ => {{}} }} }}\n");
    assert_eq!(exit(&(src + "fn main() -> Word { f(3); f(20); 5 }")), 5);
}

/// A copy brings its table with it, so the table counts against one.
#[test]
fn a_small_function_with_a_large_table_is_not_copied() {
    let numbers: Vec<String> = (0..60).map(|i| i.to_string()).collect();
    let small = f("Word", &format!("{} => 1, _ => 2,", numbers.join(" | ")));
    let src = format!("{small}fn main() -> Word {{ f(5) * 10 + f(90) }}");
    assert_eq!(jumps(&compiled(&src).assembly), 1);
    assert_eq!(exit(&src), 12);
}
