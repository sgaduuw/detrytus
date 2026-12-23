//! `replace`, `swap`, `Option::take` and the methods of a slice that move
//! its elements (docs/tryst.md section 30, src/library/sort.tst).

mod common;

use common::*;

const NOISY: &str = "
static mut LOG: Word = 0;
struct Noisy { id: Word }
impl Drop for Noisy {
    fn drop(inout self) { unsafe { LOG = LOG * 10 + self.id; } }
}
fn n(id: Word) -> Noisy { Noisy { id: id } }
fn note(d: Word) { unsafe { LOG = LOG * 10 + d; } }
fn noisy(ids: [Word]) -> Vec[Noisy] {
    let mut v: Vec[Noisy] = Vec::new();
    for i in ids { v.push(n(i)); }
    v
}
";

fn log(b: &str) -> i64 {
    exit(&format!("{NOISY}fn work() {{ {b} }}\nfn main() -> Word {{ work(); unsafe {{ LOG }} }}"))
}

#[test]
fn replace_swap_and_take_move_and_drop_nothing_twice() {
    for (b, want) in [
        ("let mut a = n(1); let b = replace(inout a, n(2)); note(9);", 912),
        ("let mut a = n(1); replace(inout a, n(2)); note(9);", 192),
        ("let mut a = n(1); let mut b = n(2); swap(inout a, inout b); note(9);", 912),
        ("let mut o = Some(n(1)); let t = o.take(); note(9); if o.is_none() { note(8); }", 981),
        ("let mut o: Option[Noisy] = None; note(if o.take().is_none() { 7 } else { 6 });", 7),
        (
            "let a = [1, 2, 3]; let mut v = noisy(a[..]); replace(inout v[1], n(4)); note(9);",
            29_143,
        ),
    ] {
        assert_eq!(log(b), want, "{b}");
    }
}

#[test]
fn swap_reverse_and_same() {
    for ty in ["Word", "Tryte"] {
        let src = format!(
            "fn main() -> Word {{
                 let mut a: [{ty}; 5] = [1, 2, 3, 4, 5];
                 let b: [{ty}; 5] = [5, 4, 3, 2, 1];
                 a[..].reverse();
                 assert(a[..].same(b[..]));
                 assert(!a[..4].same(b[..]));
                 assert(!a[1..].same(b[..4]));
                 assert(a[2..2].same(b[..0]));
                 a[..].swap(0, 4);
                 a[..].swap(1, 1);
                 a[..4].reverse();
                 let mut t = 0;
                 for x in a[..] {{ t = t * 10 + x as Word; }}
                 t
             }}"
        );
        assert_eq!(exit(&src), 23_415, "{ty}");
    }
    let (_, out) = run("fn main() { let mut a = [1, 2]; a[..].swap(0, 2); }");
    assert!(out.contains("index out of bounds"), "{out:?}");
}

/// Each at the line of the program's own call, not in the library.
#[test]
fn replace_swap_and_take_refuse_a_borrow_holder() {
    for call in ["replace(inout w, W { s: a[1..] });", "swap(inout w, inout x);", "o.take();"] {
        let src = format!(
            "struct W {{ s: [Word] }}
             fn main() {{
                 let a = [1, 2];
                 let mut w = W {{ s: a[..] }};
                 let mut x = W {{ s: a[..1] }};
                 let mut o = Some(W {{ s: a[..1] }});
                 {call}
             }}"
        );
        match with_file(&src, |p| detrytus_tryst::compile(p)) {
            Ok(_) => panic!("compiled: {call}"),
            Err(e) => {
                assert!(e.error.file.ends_with("main.tst"), "{call}: {:?}", e.error);
                assert_eq!(e.error.line, 7, "{call}: {}", e.error.message);
                assert!(e.error.message.contains("borrow"), "{call}: {}", e.error.message);
            }
        }
    }
}

/// The next number of a seeded sequence.
fn next(seed: &mut u64) -> u64 {
    *seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
    *seed >> 33
}

/// 200 inputs of 0 to 200 elements with many equal keys, each with its
/// place in the input, against Rust's stable sort. The program sorts all
/// of them and checks each against the order Rust gives.
#[test]
fn sort_by_is_rusts_stable_sort() {
    let mut seed = 20_261_223;
    std::thread::scope(|s| {
        for group in 0..8 {
            let start = next(&mut seed);
            s.spawn(move || {
                let mut seed = start;
                let (mut input, mut want, mut ends) = (Vec::new(), Vec::new(), vec![0]);
                for k in 0..25 {
                    // Every length up to 24 comes up, and the longest.
                    let n = match group {
                        0 => k,
                        1 => 176 + k,
                        _ => next(&mut seed) as usize % 201,
                    };
                    let keys = 1 + next(&mut seed) % 20;
                    let mut row: Vec<u64> =
                        (0..n as u64).map(|i| next(&mut seed) % keys * 1000 + i).collect();
                    input.extend(row.clone());
                    row.sort_by_key(|x| x / 1000);
                    want.extend(row);
                    ends.push(want.len());
                }
                let list = |v: &[u64]| v.iter().map(u64::to_string).collect::<Vec<_>>().join(", ");
                let ends: Vec<u64> = ends.iter().map(|&e| e as u64).collect();
                let n = want.len();
                let src = format!(
                    "static mut IN: [Word; {n}] = [{}];
                     static WANT: [Word; {n}] = [{}];
                     static ENDS: [Word; 26] = [{}];
                     fn main() -> Word {{
                         for k in 0..25 {{
                             let (a, b) = (ENDS[k], ENDS[k + 1]);
                             unsafe {{
                                 IN[a..b].sort_by(fn(x, y) x / 1000 <=> y / 1000);
                                 if !IN[a..b].same(WANT[a..b]) {{ return k + 1; }}
                             }}
                         }}
                         0
                     }}",
                    list(&input),
                    list(&want),
                    list(&ends)
                );
                assert_eq!(run_on(&src, 1, 50_000_000), (0, String::new()), "group {group}");
            });
        }
    });
}

#[test]
fn a_sort_keeps_every_value() {
    assert_eq!(
        log("let a = [5, 3, 8, 1, 4]; let mut v = noisy(a[..]);
             v[..].sort_by(fn(x, y) x.id <=> y.id); note(9);"),
        913_458
    );
    // Trytes, two trytes and a tuple move as whole values.
    assert_eq!(
        exit(
            "struct S { a: Tryte, b: Tryte }
             fn main() -> Word {
                 let mut a: [Tryte; 4] = [3, 1, 2, 0];
                 a[..].sort_by(fn(x, y) y <=> x);
                 let mut s = [S { a: 3, b: 1 }, S { a: 1, b: 2 }, S { a: 2, b: 3 }];
                 s[..].sort_by(fn(x, y) x.a <=> y.a);
                 let mut t = 0;
                 for x in a[..] { t = t * 10 + x as Word; }
                 for x in s[..] { t = t * 10 + x.b as Word; }
                 t
             }"
        ),
        3_210_231
    );
}

#[test]
fn a_comparison_changes_its_captures() {
    assert_eq!(
        exit(
            "fn main() -> Word {
                 let mut n = 0;
                 let mut a = [4, 3, 2, 1];
                 a[..].sort_by(fn(x, y) { n += 1; x <=> y });
                 n * 10000 + a[0] * 1000 + a[1] * 100 + a[2] * 10 + a[3]
             }"
        ),
        41_234
    );
}

#[test]
fn a_comparison_that_contradicts_itself_loses_nothing() {
    for f in
        ["Trit::Pos", "Trit::Neg", "{ k += 1; if k % 3 == 0 { Trit::Pos } else { Trit::Neg } }"]
    {
        assert_eq!(
            exit(&format!(
                "static mut GONE: Word = 0;
                 struct N {{ id: Word }}
                 impl Drop for N {{ fn drop(inout self) {{ unsafe {{ GONE += self.id; }} }} }}
                 fn work() {{
                     let mut k = 0;
                     let mut v: Vec[N] = Vec::new();
                     let mut bit = 1;
                     for i in 0..13 {{ v.push(N {{ id: bit }}); bit *= 2; }}
                     v[..].sort_by(fn(x, y) {f});
                     assert_eq(k * 0 + v.len(), 13);
                     assert_eq(unsafe {{ GONE }}, 0);
                 }}
                 fn main() -> Word {{ work(); unsafe {{ GONE }} }}"
            )),
            8_191,
            "{f}"
        );
    }
}

/// 100 sorts of 600 trytes would need more than the RAM there is, were
/// the block each works in not given back.
#[test]
fn a_sort_frees_its_block() {
    let src = "fn main() -> Word {
            let mut a = [[0; 10]; 20];
            for i in 0..100 {
                a[..].reverse();
                a[..].sort_by(fn(x, y) x[0] <=> y[0]);
                a[i % 20][0] = i;
            }
            7
        }";
    assert_eq!(run_on(src, 1, STEPS), (7, String::new()));
}
