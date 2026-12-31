//! Match guards, `P if c => e` (docs/tryst.md section 5), compiled and run
//! or refused: which arm is taken, what a guard may do with the arm's names,
//! with what is matched and with everything else, and what is dropped where
//! it is false or leaves.

mod common;

use common::*;

const PRE: &str = "
#[derive(Copy, Clone)] struct Page { at: Word }
struct Point { x: Word, y: Word }
enum E { A, B(Word), C { v: Word, s: Point } }
const LIMIT: Word = 7;
fn some(k: Word) -> Option[Word] { if k > 0 { Some(k) } else { None } }
fn sign(k: Word) -> Trit { if k > 0 { Trit::Pos } else if k < 0 { Trit::Neg } else { Trit::Zero } }
fn e(k: Word) -> E {
    if k == 0 { E::A } else if k == 1 { E::B(10) } else { E::C { v: k, s: Point { x: k, y: 2 * k } } }
}
";

/// What the function `f`, whose body is `body` and which takes `k` and
/// `c`, returns for each of `cases`, a run of its own each.
#[track_caller]
fn gives(body: &str, cases: &[((i64, i64), i64)]) {
    for &((k, c), want) in cases {
        let src = format!(
            "{PRE}fn f(k: Word, c: Word) -> Word {{ {body} }}\nfn main() -> Word {{ f({k}, {c}) }}"
        );
        assert_eq!(exit(&src), want, "f({k}, {c}) of {body}");
    }
}

/// Helpers for the tests that watch drops: `yes` and `no` take what they
/// are given.
const MORE: &str = "
struct Two { a: Noisy, b: Option[Noisy] }
fn eat(sink x: Noisy) {}
fn yes(sink x: Noisy) -> bool { true }
fn no(sink x: Noisy) -> bool { false }
fn has(yes: bool, id: Word) -> Option[Noisy] { if yes { Some(n(id)) } else { None } }
fn either(yes: bool) -> Result[Noisy, Noisy] { if yes { Ok(n(1)) } else { Err(n(2)) } }
";

fn log(body: &str) -> i64 {
    log_with(MORE, body)
}

/// `fn main` with `body` beside the helpers of both kinds.
fn main_of(body: &str) -> String {
    format!(
        "{PRE}{NOISY}{MORE}fn grow(inout o: Option[Word]) -> bool {{ o = None; true }}\nfn main() -> Word {{ let k = 1; {body} }}"
    )
}

// --- which arm is taken -------------------------------------------------------

#[test]
fn on_a_number() {
    gives(
        "match k { 0 => 1, x if x > c => 2, 3 | 4 if c == 9 => 3, 1..=4 => 4, _ => 5 }",
        &[((0, -9), 1), ((3, 2), 2), ((3, 9), 3), ((3, 5), 4), ((5, 5), 5), ((-3, 9), 5)],
    );
    gives(
        "match k as Tryte { 1 if c == 1 => 1, 1 if c == 2 => 2, 1 => 3, LIMIT_T if c > 0 => 4, x => x as Word + 10 }"
            .replace("LIMIT_T", "7")
            .as_str(),
        &[((1, 1), 1), ((1, 2), 2), ((1, 3), 3), ((7, 1), 4), ((7, 0), 17), ((-3, 1), 7)],
    );
    gives("match k { LIMIT if c > 0 => 1, _ => 2 }", &[((7, 1), 1), ((7, 0), 2), ((6, 1), 2)]);
}

#[test]
fn on_a_trit_and_a_bool() {
    gives(
        "match sign(k) { Trit::Pos if c > 0 => 1, Trit::Pos => 2, Trit::Zero if c > 0 => 3, _ if c == 5 => 4, _ => 5 }",
        &[((1, 1), 1), ((1, 0), 2), ((0, 1), 3), ((0, 0), 5), ((-1, 5), 4), ((-1, 1), 5)],
    );
    gives(
        "match k > 0 { true if c > 0 => 1, b if c == -1 => if b { 2 } else { 3 }, true => 4, false => 5 }",
        &[((1, 1), 1), ((1, -1), 2), ((0, -1), 3), ((1, 0), 4), ((0, 1), 5)],
    );
}

#[test]
fn on_an_enum_a_tuple_and_structs() {
    gives(
        "match e(k) {
            E::A if c > 0 => 1, E::B(v) if v == c => 2, E::C { v, s: Point { y, .. } } if y > c => v * 10 + 3,
            E::B(v) | E::C { v, .. } if c == 50 => v * 10 + 4, _ => 5
        }",
        &[((0, 1), 1), ((0, 0), 5), ((1, 10), 2), ((1, 50), 104), ((4, 7), 43), ((4, 50), 44), ((4, 8), 5)],
    );
    gives(
        "match (k, some(c)) { (a, Some(b)) if a == b => 1, (a, None) if a > 2 => a, (_, Some(b)) => b * 10, _ => 5 }",
        &[((4, 4), 1), ((4, 0), 4), ((1, 0), 5), ((1, 4), 40)],
    );
    gives(
        "match (Point { x: k, y: c }) { Point { x, y } if x > y => 1, Point { x: 2, .. } => 2, Point { y, .. } if y == 9 => 3, _ => 4 }",
        &[((4, 1), 1), ((2, 3), 2), ((3, 9), 3), ((3, 8), 4)],
    );
    // One word, which is matched in a register.
    gives(
        "match (Page { at: k }) { Page { at } if at > c => at, p if p.at == c => 100, Page { at: 3 } => 3, _ => 4 }",
        &[((4, 1), 4), ((4, 4), 100), ((3, 9), 3), ((2, 9), 4)],
    );
}

/// The names in the guard, in each kind of what a place can be.
#[test]
fn on_a_borrowed_place_and_one_that_may_change() {
    let src = |k: i64, c: i64| {
        format!(
            "{PRE}fn change(inout o: Option[Word], c: Word) -> Word {{
                match o {{ Some(x) if x > c && o.is_some() => {{ x = 5; 1 }} Some(x) => {{ x += 1; 2 }} None => 3 }}
            }}
            fn main() -> Word {{ let mut o = some({k}); let r = change(inout o, {c}); r * 100 + o.unwrap_or(0) }}"
        )
    };
    assert_eq!(exit(&src(4, 2)), 105);
    assert_eq!(exit(&src(4, 8)), 205);
    assert_eq!(exit(&src(0, 8)), 300);
    let view = "fn f(v: [Option[String]], i: Word, c: Word) -> Word {
            match v[i] { Some(s) if s.len() > c => s.len(), Some(s) => s.len() * 10, None => 7 }
        }
        fn main() -> Word {
            let mut v: Vec[Option[String]] = Vec::new();
            v.push(Some(String::of(\"abc\"))); v.push(None);
            f(v[..], 0, 2) * 10000 + f(v[..], 0, 3) * 100 + f(v[..], 1, 0)
        }";
    assert_eq!(exit(view), 33007);
}

/// Two guards on one arm's names, and one inside another's.
#[test]
fn a_guard_that_matches() {
    gives(
        "match some(k) { Some(x) if (match some(c) { Some(y) if y == x => true, Some(x) => x == 9, None => false }) => x, _ => 0 }",
        &[((3, 3), 3), ((3, 9), 3), ((3, 4), 0), ((3, 0), 0), ((0, 9), 0)],
    );
    gives(
        "match some(k) { Some(x) if { let Some(y) = some(c) else { return -1; }; y > x } => x, _ => 0 }",
        &[((3, 4), 3), ((3, 2), 0), ((3, 0), -1), ((0, 0), 0)],
    );
}

/// For `A | B` the guard is tried once, with the first that matches.
#[test]
fn a_guard_is_tried_once_for_alternatives() {
    let src = "static mut TRIED: Word = 0;
        fn seen(x: Word) -> bool { unsafe { TRIED = TRIED * 10 + x; } x == 2 }
        fn main() -> Word {
            let r = match (1, 2) { (a, _) | (_, a) if seen(a) => a, _ => 9 };
            unsafe { r * 10 + TRIED }
        }";
    assert_eq!(exit(src), 91);
}

#[test]
fn a_guard_with_a_debug_assert() {
    gives(
        "match k { x if { debug_assert(x > 5); c > 0 } => 1, _ => 2 }",
        &[((1, 1), 1), ((1, 0), 2)],
    );
}

/// A dense `match` goes through a table, and one on a `Trit` through a
/// `br3`, which know no guards.
#[test]
fn a_guard_keeps_its_answers_where_a_table_would_do() {
    let arms = |guarded: bool| {
        (0..12)
            .map(|i| {
                let guard = if guarded && i % 3 == 0 { " if c == 1" } else { "" };
                format!("{i}{guard} => {}, ", i + 20)
            })
            .collect::<String>()
    };
    let f = |guarded| {
        format!("fn f(k: Word, c: Word) -> Word {{ match k {{ {} _ => 7 }} }}", arms(guarded))
    };
    let tables = |s: &str| s.lines().filter(|l| l.trim_start().starts_with("jalr  zero")).count();
    assert_eq!(
        tables(&compiled(&format!("{}fn main() {{}}", f(false))).assembly),
        1,
        "the fixture is dense"
    );
    let calls: String = (-1..13)
        .flat_map(|k| [0, 1].map(|c| (k, c)))
        .enumerate()
        .map(|(n, (k, c))| {
            let want = if !(0..12).contains(&k) || (k % 3 == 0 && c == 0) { 7 } else { k + 20 };
            format!("if f({k}, {c}) != {want} {{ return {}; }}", n + 1)
        })
        .collect();
    assert_eq!(exit(&format!("{}fn main() -> Word {{ {calls} 0 }}", f(true))), 0);
}

// --- a family from a fixed seed -----------------------------------------------

/// xorshift, so that every run sees the same programs.
struct Rng(u64);

impl Rng {
    fn next(&mut self, n: u64) -> i64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 20) % n) as i64
    }
}

/// An arm: the ranges its pattern has, and the `(m, r)` of a guard `(x + c)
/// % m == r`. As it is written, and as an `if` says the same.
struct Case {
    ranges: Vec<(i64, i64)>,
    guard: Option<(i64, i64)>,
}

impl Case {
    fn new(rng: &mut Rng) -> Case {
        let ranges = (0..1 + rng.next(3))
            .map(|_| {
                let lo = rng.next(14) - 2;
                (lo, lo + if rng.next(2) == 0 { 0 } else { rng.next(5) })
            })
            .collect();
        let m = 2 + rng.next(2);
        Case { ranges, guard: (rng.next(3) != 0).then(|| (m, rng.next(m as u64))) }
    }

    fn pattern(&self) -> String {
        let one =
            |&(lo, hi): &(i64, i64)| if lo == hi { lo.to_string() } else { format!("{lo}..={hi}") };
        self.ranges.iter().map(one).collect::<Vec<_>>().join(" | ")
    }

    fn test(&self) -> String {
        let one = |&(lo, hi): &(i64, i64)| format!("(x >= {lo} && x <= {hi})");
        self.ranges.iter().map(one).collect::<Vec<_>>().join(" || ")
    }

    /// The guard's text for the name `x`.
    fn guard(&self) -> Option<String> {
        self.guard.map(|(m, r)| format!("(x + c + 60) % {m} == {r}"))
    }
}

/// Matches on a number, on one in an enum and on one in a tuple, each
/// against the same as `if`s, at every value the arms tell apart.
#[test]
fn guarded_arms_are_what_ifs_would_say() {
    let mut rng = Rng(0x7279_7374_6775_6172);
    let (mut whole, mut tried, mut guards) = (String::new(), 0, 0);
    for f in 0..60 {
        let cases: Vec<Case> = (0..3 + rng.next(9)).map(|_| Case::new(&mut rng)).collect();
        guards += cases.iter().filter(|c| c.guard.is_some()).count();
        // How the number is matched: `(before, after)` the pattern, for `x`.
        let (subject, before, after) = match f % 4 {
            0 => ("x", "", ""),
            1 => ("(x as Tryte)", "", ""),
            2 => ("Some(x)", "Some(", ")"),
            _ => ("(c, x)", "(_, ", ")"),
        };
        // Half of them name the number in the pattern's place, and test it
        // in the guard, so that the guard reads the arm's own name.
        let (mut arms, mut ifs) = (String::new(), String::new());
        for (i, c) in cases.iter().enumerate() {
            let guard = c.guard();
            let named = f % 2 == 0 && f % 4 != 1 && rng.next(2) == 0;
            if named {
                let g = guard.clone().unwrap_or("true".into());
                arms += &format!("{before}x{after} if ({}) && {g} => {i}, ", c.test());
            } else {
                let g = guard.clone().map(|g| format!(" if {g}")).unwrap_or_default();
                arms += &format!("{before}{}{after}{g} => {i}, ", c.pattern());
            }
            ifs += &format!(
                "if ({}) && {} {{ return {i}; }} ",
                c.test(),
                guard.unwrap_or("true".into())
            );
        }
        whole += &format!(
            "fn m{f}(x: Word, c: Word) -> Word {{ match {subject} {{ {arms} _ => 99 }} }}
            fn i{f}(x: Word, c: Word) -> Word {{ {ifs} 99 }}
            fn same{f}() -> bool {{
                for x in -4..18 {{ for c in 0..6 {{ if m{f}(x, c) != i{f}(x, c) {{ return false; }} }} }} true
            }}\n"
        );
        tried += 1;
    }
    assert!(guards > 150, "{guards} guards in {tried} matches");
    let calls: String =
        (0..tried).map(|f| format!("if !same{f}() {{ return {}; }}\n", f + 1)).collect();
    assert_eq!(exit(&format!("{whole}fn main() -> Word {{ {calls} 0 }}")), 0);
}

// --- drops where a guard is false, and where it leaves ------------------------

/// Each kind of owner of what is matched, with the arm that ends up taking
/// it: the id once, wherever the guard was false before.
#[test]
fn a_value_is_dropped_once_whichever_arm_takes_it() {
    // By how the value comes, given what `match` does with it.
    let local = |arms: &str| log(&format!("let o = has(true, 3); match o {{ {arms} }} note(9);"));
    let temp = |arms: &str| log(&format!("match has(true, 3) {{ {arms} }} note(9);"));
    let sink = |arms: &str| {
        let f = format!("{MORE}fn f(sink o: Option[Noisy]) {{ match o {{ {arms} }} note(9); }}");
        log_with(&f, "f(has(true, 3));")
    };
    // The first arm takes it, the second after a false guard, and the third
    // after two.
    for (want, arms) in [
        (1329, "Some(x) if x.id == 3 => { note(1); eat(x); note(2); } _ => note(5)"),
        (139, "Some(x) if x.id == 3 => { note(1); } _ => note(5)"),
        (
            1329,
            "Some(x) if x.id == 4 => eat(x), Some(y) => { note(1); eat(y); note(2); } None => note(5)",
        ),
        (139, "Some(x) if x.id == 4 => eat(x), Some(y) => note(1), None => note(5)"),
        (
            1329,
            "Some(x) if x.id == 4 => eat(x), Some(y) if y.id == 5 => eat(y), Some(z) => { note(1); eat(z); note(2); } None => note(5)",
        ),
        (
            139,
            "Some(x) if x.id > 5 => eat(x), Some(y) if y.id > 5 => eat(y), Some(z) if z.id == 3 => note(1), _ => note(5)",
        ),
    ] {
        assert_eq!(temp(arms), want, "a temporary: {arms}");
        assert_eq!(local(arms), want, "a local: {arms}");
        assert_eq!(sink(arms), want, "a parameter: {arms}");
    }
    // No arm takes it: a temporary goes with the match, a local after it.
    let none = "Some(x) if x.id == 4 => eat(x), _ => note(1)";
    assert_eq!((temp(none), local(none), sink(none)), (139, 193, 193));
}

/// A part that no arm took is left whole for its owner.
#[test]
fn a_false_guard_leaves_every_part() {
    let two = "let t = Two { a: n(1), b: Some(n(2)) };";
    assert_eq!(
        log(&format!(
            "{two} match t {{ Two {{ a, b: Some(b) }} if a.id == b.id => {{}} Two {{ b, .. }} => note(7) }} note(8);"
        )),
        7281
    );
    assert_eq!(
        log(&format!(
            "{two} match t {{ Two {{ a, .. }} if a.id == 5 => {{ return; }} _ => note(7) }} match t {{ Two {{ a, b }} => {{ eat(a); note(8); }} }}"
        )),
        7182
    );
    // Alternatives, each with the part in a place of its own.
    let or = "match either(false) { Ok(x) | Err(x) if x.id == C => { note(5); eat(x); note(6); } Ok(x) => note(7), Err(y) => { note(8); eat(y); note(9); } }";
    assert_eq!(log(&or.replace('C', "2")), 526);
    assert_eq!(log(&or.replace('C', "1")), 829);
}

#[test]
fn a_guard_that_leaves_drops_what_is_matched_once() {
    for (want, leave) in [(3, "return;"), (3, "break;")] {
        let arms =
            format!("Some(x) if {{ if x.id == 3 {{ {leave} }} true }} => note(1), _ => note(2)");
        assert_eq!(log(&format!("loop {{ match has(true, 3) {{ {arms} }} note(9); }}")), want);
        assert_eq!(
            log(&format!("loop {{ let o = has(true, 3); match o {{ {arms} }} note(9); }}")),
            want
        );
    }
    // Twice round, so each round drops its own.
    assert_eq!(
        log(
            "let mut i = 0; while i < 2 { i += 1; match has(true, i) { Some(x) if { if x.id == 1 { continue; } true } => note(5), _ => note(6) } note(7); }"
        ),
        1527
    );
    let q = "fn f(sink o: Option[Noisy], c: Option[bool]) -> Option[Word] { match o { Some(x) if c? => Some(x.id), _ => Some(9) } }";
    assert_eq!(
        log_with(
            &format!("{MORE}{q}"),
            "f(has(true, 3), None); note(5); f(has(true, 4), Some(true)); note(6);"
        ),
        3546
    );
    // The guard's own temporaries go too, before what is matched.
    assert_eq!(
        log(
            "match has(true, 3) { Some(x) if (match has(true, 4) { Some(y) => { return; } None => true }) => note(1), _ => note(2) }"
        ),
        43
    );
}

#[test]
fn a_guards_temporaries_go_when_it_has_answered() {
    let body = |op: &str| {
        format!(
            "let o = has(true, 3); match o {{ Some(x) if n(6).id {op} x.id => {{ note(1); eat(x); note(2); }} _ => note(8) }}"
        )
    };
    assert_eq!(log(&body(">")), 6132);
    assert_eq!(log(&body("<")), 683);
}

/// What an arm moves into its name goes on from the matched place, after
/// the guard: a change the guard makes through a `let` borrow, as an
/// atomic's is, is not lost.
#[test]
fn a_guard_looks_at_the_matched_value_itself() {
    let src = |take: &str| {
        format!(
            "struct Count {{ n: AtomicWord, s: String }}
            fn bump(c: Count) -> Word {{ c.n.fetch_add(1, Order::Relaxed) }}
            fn main() -> Word {{
                let o = Some(Count {{ n: AtomicWord::new(4), s: String::new() }});
                match o {{
                    Some(c) if bump(c) == {take} => c.n.load(Order::Relaxed) * 10,
                    Some(c) => c.n.load(Order::Relaxed),
                    None => 0,
                }}
            }}"
        )
    };
    assert_eq!(exit(&src("4")), 50);
    assert_eq!(exit(&src("9")), 5);
}

// --- a guard that changes something else --------------------------------------

#[test]
fn what_a_guard_changes_stays_changed() {
    gives(
        "let mut t = 0; let r = match k { x if { t += x; t > c } => 1, x if { t += x; t > c } => 2, _ => 3 }; t * 10 + r",
        &[((4, 0), 41), ((4, 5), 82), ((4, 9), 83)],
    );
}

#[test]
fn a_local_moved_in_a_guard() {
    // Dropped by the guard, or at its scope's end where the pattern did not
    // match and so nothing took it.
    let body = |k: i64, take: &str| {
        format!("let s = n(5); match {k} {{ 1 if {take}(s) => note(1), _ => note(2) }} note(9);")
    };
    assert_eq!(log(&body(1, "yes")), 519);
    assert_eq!(log(&body(1, "no")), 529);
    assert_eq!(log(&body(2, "yes")), 295);
    says(&main_of("let s = n(5); match k { 1 if no(s) => 1, _ => s.id }"), "`s`");
    says(&main_of("let s = n(5); match k { 1 if no(s) => 1, 2 if yes(s) => 2, _ => 3 }"), "moved");
    says(&main_of("let s = n(5); match k { 1 if yes(s) => s.id, _ => 3 }"), "moved");
    // A guard that never answers takes nothing from the arms after it.
    assert_eq!(
        log("let s = n(5); match 2 { 1 if { eat(s); return; } => note(1), _ => eat(s) } note(9);"),
        59
    );
}

#[test]
fn a_local_assigned_in_a_guard() {
    gives(
        "let y: Word; match k { x if { y = x + 1; y > c } => y, _ => 0 }",
        &[((4, 4), 5), ((4, 5), 0)],
    );
    // Every way to the second arm has been through the guard, but nothing
    // tells the compiler that a pattern matches every value.
    for arms in ["1 if { y = 3; false } => 1, _ => y", "1 if { y = 3; true } => y, _ => y"] {
        says(&main_of(&format!("let y: Word; match k {{ {arms} }}")), "`y`");
    }
    // One that must be dropped, given a value on one way only.
    assert_eq!(
        log("let y: Noisy; match 1 { 1 if { y = n(4); false } => note(1), _ => note(2) } note(9);"),
        294
    );
    assert_eq!(
        log("let y: Noisy; match 2 { 1 if { y = n(4); false } => note(1), _ => note(2) } note(9);"),
        29
    );
}

// --- a name whose address is taken --------------------------------------------

#[test]
fn a_guard_takes_a_names_address() {
    let pre = format!(
        "{PRE}fn big(p: Point) -> bool {{ p.x > 5 }}\nfn call[F: Fn(Word) -> bool](f: F, k: Word) -> bool {{ f(k) }}\nfn len(s: String) -> Word {{ s.len() }}\n"
    );
    let f = |body: &str, k: i64, c: i64| {
        exit(&format!(
            "{pre}fn f(k: Word, c: Word) -> Word {{ {body} }}\nfn main() -> Word {{ f({k}, {c}) }}"
        ))
    };
    // A number in a register, captured by a closure in the guard.
    let word = "match k { x if { let g = fn(y: Word) x + y > 10; g(c) } => x * 2, x => x }";
    assert_eq!((f(word, 4, 7), f(word, 4, 6)), (8, 4));
    // One in memory, by one passed on.
    let inner =
        "match some(k) { Some(x) if call(fn(y) x + y > 10, c) => x * 2, Some(x) => x, None => 0 }";
    assert_eq!((f(inner, 4, 7), f(inner, 4, 6)), (8, 4));
    // By its address in so many words, in the guard alone and in the arm.
    let raw = "match k { x if unsafe { *builtin::addr(x) == c } => x + 1, _ => 0 }";
    assert_eq!((f(raw, 4, 4), f(raw, 4, 5)), (5, 0));
    let point =
        "match e(k) { E::C { s, .. } if big(s) => s.y, E::C { s, v } => s.x * 100 + v, _ => 0 }";
    assert_eq!((f(point, 6, 0), f(point, 4, 0)), (12, 404));
    let alts = "match e(k) { E::B(v) | E::C { v, .. } if call(fn(y) v > y, c) => v, _ => 0 }";
    assert_eq!((f(alts, 1, 9), f(alts, 5, 4), f(alts, 5, 5)), (10, 5, 0));
    let text = "match Some(String::of(\"abc\")) { Some(s) if call(fn(y) len(s) > y, c) => s.len(), Some(s) => s.len() * 10, None => 0 }";
    assert_eq!((f(text, 0, 2), f(text, 0, 3)), (3, 30));
}

#[test]
fn a_closure_captures_for_a_guard() {
    // What only a guard uses is captured, by its use there.
    let f = "let s = n(5); let f = fn(a: Word) match a { 1 if s.id == 5 => 1, _ => 2 }; note(f(1)); note(f(2));";
    assert_eq!(log(f), 125);
    let once = format!("{MORE}fn call[F: FnOnce(Word)](sink f: F, k: Word) {{ f(k) }}\n");
    let moved = |k: i64| {
        format!(
            "let s = n(5); call(fn(a: Word) {{ match a {{ 1 if yes(s) => note(1), _ => note(2) }} }}, {k}); note(9);"
        )
    };
    assert_eq!(log_with(&once, &moved(1)), 519);
    assert_eq!(log_with(&once, &moved(2)), 259);
    let count = "let mut t = 0; let mut f = fn(a: Word) match a { x if { t += x; t > 5 } => 1, _ => 2 }; let r = f(4) * 10 + f(4); r * 10 + t";
    assert_eq!(exit(&main_of(count)), 218);
    // The arm's own names are no captures, of the closure around it.
    let own = "let o = has(true, 3); let mut f = fn(sink o: Option[Noisy]) { match o { Some(x) if x.id > 5 => { eat(x); note(1); } Some(y) => { eat(y); note(2); } None => {} } }; f(o); note(4);";
    assert_eq!(log(own), 324);
    // What the match in a closure moves, it still captures by moving.
    let taken = "let o = has(true, 3); call(fn(a: Word) { match o { Some(x) if x.id > a => { eat(x); note(1); } Some(y) => { eat(y); note(2); } None => {} } }, 5); note(4);";
    assert_eq!(log_with(&once, taken), 324);
}

#[test]
fn in_a_generic_function() {
    let src = format!(
        "{PRE}fn pick[T: Eq](sink o: Option[T], d: T) -> Word {{
            match o {{ Some(x) if x == d => 1, Some(_) => 2, None => 3 }}
        }}
        fn main() -> Word {{ pick(Some(4), 4) * 100 + pick(Some(true), false) * 10 + pick(None, 7) }}"
    );
    assert_eq!(exit(&src), 123);
}

// --- coverage -----------------------------------------------------------------

#[test]
fn a_guarded_arm_covers_nothing() {
    for (body, missing) in [
        ("match some(k) { Some(x) if x > 1 => 1, None => 2 }", "Some(..) "),
        ("match some(k) { Some(x) => 1, None if true => 2 }", "None "),
        ("match k > 0 { true if k > 1 => 1, true if k <= 1 => 2, false => 3 }", "true "),
        ("match k { x if true => 1 }", ""),
    ] {
        let e = refused(&main_of(body));
        assert!(e.contains("not covered") && e.contains(missing), "{body}: {e}");
        assert!(e.contains("an arm with a guard covers nothing"), "{body}: {e}");
    }
    // Where no arm has one, that is not said.
    assert!(!refused(&main_of("match some(k) { None => 2 }")).contains("guard"));
}

/// The last arm may have a guard where the ones before cover everything: a
/// warning, and a false guard, which nothing reaches, has somewhere to go.
#[test]
fn a_guarded_arm_that_is_covered_is_a_warning() {
    for body in [
        "match k { _ => 4, x if x > 2 => 5 }",
        "match some(k) { Some(_) => 4, None => 6, Some(x) if x > 2 => 5 }",
        "match k { x if x > 9 => 1, _ => 4, 3 => 5 }",
        "match sign(k) { Trit::Pos => 4, _ => 6, Trit::Pos if k > 2 => 5 }",
    ] {
        let src = main_of(body);
        let out = compiled(&src);
        let [only] = &out.warnings[..] else { panic!("{body}: {:?}", out.warnings) };
        assert!(only.ends_with("this arm is unreachable: earlier arms cover it"), "{only}");
        assert_eq!(exit(&src), 4, "{body}");
    }
    // Where it goes is the panic of a match no arm took, in registers and
    // in memory, though only the guard jumps there.
    for ty in ["Word", "[Word; 5]"] {
        let src = format!(
            "fn f(v: {ty}, c: Word) -> Word {{ match v {{ _ => 4, x if c > 2 => 5 }} }}
            fn main() -> Word {{ 0 }}"
        );
        let asm = compiled(&src).assembly;
        // "no arm", as the message's data.
        assert!(asm.contains("110, 111, 32, 97, 114, 109"), "{ty}: {asm}");
    }
    // The same pattern twice is none, when the first has a guard.
    let twice = compiled(&main_of("match k { 1 if k > 2 => 1, 1 => 2, _ => 3 }"));
    assert!(twice.warnings.is_empty(), "{:?}", twice.warnings);
}

// --- refused ------------------------------------------------------------------

#[test]
fn a_guard_may_only_look_at_the_arms_names() {
    let taken = "a guard only looks at it";
    for how in ["let o = has(true, 3); match o", "match has(true, 3)"] {
        for guard in [
            "yes(x)",
            "{ let y = x; true }",
            "{ return x.id + eats(x); }",
            "{ let f = fn() yes(x); once(f) }",
        ] {
            let src = main_of(&format!("{how} {{ Some(x) if {guard} => 1, _ => 2 }}"))
                + "fn eats(sink x: Noisy) -> Word { 0 }\nfn once[F: FnOnce() -> bool](sink f: F) -> bool { f() }";
            let e = refused(&src);
            assert!(e.contains(taken) || guard.contains("fn()"), "{how} {guard}: {e}");
        }
        for guard in [
            "{ x.id = 4; true }",
            "{ x = n(4); true }",
            "bump(inout x)",
            "{ unsafe { builtin::addr_mut(x.id); } true }",
        ] {
            let src = main_of(&format!("{how} {{ Some(x) if {guard} => 1, _ => 2 }}"))
                + "fn bump(inout x: Noisy) -> bool { true }";
            says(&src, taken);
        }
    }
    // A copy of a number too, and a name that writes through in the arm.
    says(&main_of("match k { x if { x = 2; true } => x, _ => 0 }"), taken);
    let through = "fn f(inout o: Option[Word]) { match o { Some(x) if { x += 1; true } => {} _ => {} } } fn main() {}";
    says(through, taken);
    // In the arm each of these is fine.
    compiled(&main_of(
        "let o = has(true, 3); match o { Some(x) if x.id > 2 => { eat(x); 1 } _ => 2 }",
    ));
}

#[test]
fn what_is_matched_is_not_changed_by_a_guard() {
    let changes = [
        // Names bound and used, bound only, and none.
        "let mut o = some(k); match o { Some(x) if { o = None; x > 0 } => x, _ => 0 }",
        "let mut o = some(k); match o { Some(x) if grow(inout o) => x, _ => 0 }",
        "let mut o = some(k); match o { Some(_) if { o = None; true } => 1, _ => 0 }",
        "let mut o = some(k); match o { Some(_) if grow(inout o) => 1, _ => 0 }",
        "let mut o = 5; match o { 5 if { o = 6; false } => 1, y => y }",
        "let mut t = (some(k), 2); match t { (Some(_), 2) if { t.1 = 3; true } => 1, _ => 0 }",
        "let mut o = has(true, 3); match o { Some(_) if { o = None; true } => 1, _ => 0 }",
        "let o = has(true, 3); match o { Some(_) if { let p = o; true } => 1, _ => 0 }",
        "let mut v: Vec[Option[Word]] = Vec::new(); match v[0] { Some(_) if { v.truncate(0); true } => 1, _ => 0 }",
        // Reached through a view, and held by a value made for the match.
        "let mut v: Vec[Option[Word]] = Vec::new(); match all(v[..])[0] { Some(_) if { v.truncate(0); true } => 1, _ => 0 }",
        "let mut v: Vec[Word] = Vec::new(); match (W { a: V { s: v[..] }, n: 1 }) { W { n: 1, .. } if { v.truncate(0); false } => 1, W { a, .. } => a.s[0] }",
    ];
    let more = "fn all(v: [Option[Word]]) -> [Option[Word]] from v { v }\nstruct V { s: [Word] }\nstruct W { a: V, n: Word }";
    for body in changes {
        let e = refused(&(main_of(body) + more));
        assert!(
            ["cannot pass", "cannot assign", "cannot move", "cannot be moved"]
                .iter()
                .any(|w| e.contains(w)),
            "{body}: {e}"
        );
    }
    // It may be read, and changed in the arm.
    let fine = "let mut o = some(k); match o { Some(x) if o.is_some() && x > 0 => { o = None; 1 } _ => { o = Some(2); 0 } }";
    compiled(&main_of(fine));
}

/// A guard's view of what is matched does not get out by something the
/// guard changes.
#[test]
fn a_guard_gives_out_no_view() {
    let out = "so it cannot be assigned to a binding declared outside its block";
    let more = "struct V { s: [Word] }\nstruct W { a: V, n: Word }\nfn cut(inout v: Vec[Word]) -> Word { v.truncate(0); 0 }";
    for subject in
        ["let m = W { a: V { s: v[..] }, n: 1 }; match m", "match (W { a: V { s: v[..] }, n: 1 })"]
    {
        let body = format!(
            "let mut v = Vec::of([1, 2][..]); let z = [9]; let mut out = V {{ s: z[..] }};
            {subject} {{ W {{ a, .. }} if {{ out = V {{ s: a.s[..] }}; false }} => {{}} _ => {{}} }}
            cut(inout v); out.s[0]"
        );
        says(&(main_of(&body) + more), out);
    }
    let owned = "let z = [9]; let mut out = V { s: z[..] };
        match Some(Vec::of([1, 2][..])) { Some(v) if { out = V { s: v[..] }; false } => {} _ => {} } out.s[0]";
    says(&(main_of(owned) + more), out);
}

#[test]
fn a_guard_is_a_bool() {
    says(&main_of("match k { x if x => 1, _ => 2 }"), "a condition is a bool");
    says(&main_of("match k { x if some(x) => 1, _ => 2 }"), "a condition is a bool");
    // One that never answers is one.
    gives("match k { 1 if return 5 => 1, _ => 2 }", &[((1, 0), 5), ((2, 0), 2)]);
    assert!(
        run(&main_of("match k { 1 if panic(\"no answer\") => 1, _ => 2 }")).1.contains("no answer")
    );
}

#[test]
fn if_let_is_no_guard() {
    says(
        &main_of("match k { x if let Some(y) = some(x) => y, _ => 2 }"),
        "`if let` is no guard: match inside the arm",
    );
}

#[test]
fn the_arms_names_end_with_it() {
    says(&main_of("match some(k) { Some(x) if x > 1 => 1, _ => x }"), "`x`");
    says(&main_of("match some(k) { Some(_) if x > 1 => 1, _ => 0 }"), "`x`");
}

/// A guard is one level, as an arm's value is.
#[test]
fn guards_inside_each_other_stop_at_the_parsers_limit() {
    let deep = |n: usize| {
        let (open, close) = ("(match k { 1 if ".repeat(n), " => true, _ => false })".repeat(n));
        format!(
            "{PRE}fn f(k: Word) -> bool {{ {open} true {close} }}\nfn main() -> Word {{ if f(1) {{ 1 }} else {{ 0 }} }}"
        )
    };
    assert_eq!(exit(&deep(20)), 1);
    says(&deep(3000), "nested too deeply");
    // The height of a guard counts in its match's.
    let tall = |more: usize| {
        let (inner, outer) = ("+ 1 ".repeat(980), "+ 1 ".repeat(more));
        format!("fn main() -> Word {{ (match 1 {{ x if x {inner} > 0 => 1, _ => 2 }}) {outer} }}")
    };
    assert_eq!(exit(&tall(3)), 4);
    says(&tall(30), "nested too deeply");
}

/// The note about guards belongs to a case that a guarded arm names, not
/// to one no arm names.
#[test]
fn a_missing_case_no_guard_concerns_is_named_alone() {
    let got = refused("fn main() { match Some(1) { None if true => {}, None => {}, } }");
    assert!(got.contains("Some(..) not covered"), "{got}");
    assert!(!got.contains("guard"), "{got}");
}

/// Section 5: names a `match` in a guard gives to parts of an `inout`
/// place could change it, so they are refused.
#[test]
fn a_guard_that_names_parts_of_the_inout_place_itself() {
    says(
        "fn f(inout p: (Option[Word], Word)) -> Word {
            match p {
                (Some(x), _) if (match p.0 { Some(y) => y == x, None => false }) => x,
                _ => 0,
            }
        }
        fn main() -> Word { let mut p = (Some(5), 1); f(inout p) }",
        "`p` is borrowed",
    );
}

/// The note about guards belongs to a case a guarded arm names, also when
/// every arm has a guard.
#[test]
fn a_missing_case_beside_only_guarded_arms_is_named_alone() {
    for (of, arms, missing) in [
        ("true", "true if one() == 1 => {},", "false not covered"),
        ("Some(1)", "Some(x) if x > 0 => {},", "None not covered"),
    ] {
        let got =
            refused(&format!("fn one() -> Word {{ 1 }} fn main() {{ match {of} {{ {arms} }} }}"));
        assert!(got.contains(missing), "{got}");
        assert!(!got.contains("guard"), "{got}");
    }
}

/// Nor to one that a guarded arm covers only a part of.
#[test]
fn a_missing_case_a_guarded_arm_covers_in_part_is_named_alone() {
    let got =
        refused("fn main() { let k = 1; match Some(k) { Some(5) if k > 0 => {}, None => {}, } }");
    assert!(got.contains("Some(..) not covered"), "{got}");
    assert!(!got.contains("guard"), "{got}");
}
