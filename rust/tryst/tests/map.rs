//! `OrdMap` and `Key` (docs/tryst.md section 30, src/library/map.tst).

mod common;

use common::*;

#[test]
fn each_function_of_a_map() {
    let src = r#"
        fn main() -> Word {
            let mut m: OrdMap[Word, Word] = OrdMap::new();
            assert(m.is_empty() && m.len() == 0);
            assert(m.find(5).is_none() && m.remove(5).is_none());
            assert(m.insert(5, 50).is_none());
            assert(m.insert(-9, 90).is_none());
            assert(m.insert(7, 70).is_none());
            assert(!m.is_empty() && m.len() == 3);
            assert_eq(m.insert(5, 55).unwrap(), 50);
            assert(m.keys().same([-9, 5, 7][..]));
            assert(m.values().same([90, 55, 70][..]));
            assert_eq(m.find(7).unwrap(), 2);
            assert(m.find(6).is_none());
            // A slot that is there keeps its value.
            assert_eq(m.slot(5, 0), 1);
            assert_eq(m.slot(6, 60), 2);
            assert(m.values().same([90, 55, 60, 70][..]));
            // `f` says where a key lies from the one looked for.
            assert_eq(m.search(fn(k) k <=> 6).unwrap(), 2);
            assert_eq(m.search(fn(k) k <=> 100).unwrap_or(-1), -1);
            for t in [(-100, 0), (0, 1), (100, 4)][..] {
                let (k, at) = t;
                match m.search(fn(x) x <=> k) { Ok(_) => panic("found"), Err(i) => assert_eq(i, at) }
            }
            let v = m.values_mut();
            v[0] += 1;
            // Section 30's way to count.
            let i = m.slot(-9, 0);
            let n = m.values_mut();
            n[i] += 1;
            assert_eq(m.remove(-9).unwrap(), 92);
            assert(m.keys().same([5, 6, 7][..]));
            m.len()
        }"#;
    assert_eq!(exit(src), 3);
}

/// A map and a plain list searched from the start take the same 600
/// steps and agree after each. The list knows a key by its number, so
/// nothing in it leans on `Key`.
#[test]
fn a_map_is_a_list_of_pairs_in_order() {
    let program = |key: &str, make: &str| {
        format!(
            r#"
        fn next(inout seed: Word, n: Word) -> Word {{
            seed = (seed * 16807 + 7) % 1000003;
            seed / 16 % n
        }}
        // Another text for each number: letters of one and of two trytes,
        // 0 the empty text, many the beginning of others.
        fn text(n: Word) -> String {{
            let mut s = String::new();
            let mut n = n;
            while n > 0 {{
                s.push(['a', 'é', '𝄞'][(n - 1) % 3]);
                n = (n - 1) / 3;
            }}
            s
        }}
        fn make(n: Word) -> {key} {{ {make} }}
        fn main() -> Word {{
            let mut m: OrdMap[{key}, Word] = OrdMap::new();
            let mut ids: Vec[Word] = Vec::new();
            let mut held: Vec[Word] = Vec::new();
            let mut seen = [0; 8];
            let mut seed = 261231;
            for step in 0..600 {{
                let id = next(inout seed, 60);
                let what = next(inout seed, 4);
                let at = ids[..].position(fn(i) i == id);
                seen[what * 2 + if at.is_some() {{ 1 }} else {{ 0 }}] += 1;
                let was = at.map(fn(i) held[i]);
                match what {{
                    0 => {{
                        assert(m.insert(make(id), step) == was);
                        match at {{
                            Some(i) => held[i] = step,
                            None => {{ ids.push(id); held.push(step); }}
                        }}
                    }}
                    1 => {{
                        let i = m.slot(make(id), step);
                        assert_eq(m.values()[i], was.unwrap_or(step));
                        assert(m.keys()[i].order(make(id)) == Trit::Zero);
                        if at.is_none() {{ ids.push(id); held.push(step); }}
                    }}
                    2 => {{
                        assert(m.remove(make(id)) == was);
                        if let Some(i) = at {{ ids.remove(i); held.remove(i); }}
                    }}
                    _ => assert(m.find(make(id)).map(fn(i) m.values()[i]) == was),
                }}
                assert_eq(m.len(), ids.len());
                assert_eq(m.values().len(), m.keys().len());
                for i in 1..m.len() {{
                    assert(m.keys()[i - 1].order(m.keys()[i]) == Trit::Neg);
                }}
            }}
            for i in 0..ids.len() {{
                assert_eq(m.values()[m.find(make(ids[i])).unwrap()], held[i]);
            }}
            // Each of the four was asked for keys there and not there.
            assert(seen[..].all(fn(n) n > 30));
            m.len()
        }}"#
        )
    };
    let mut sizes = Vec::new();
    for (key, make) in [
        ("Word", "(n - 30) * 1000003"),
        ("String", "text(n)"),
        ("(Tryte, String)", "((n % 5) as Tryte, text(n / 5))"),
    ] {
        let (code, out) = run_on(&program(key, make), 1, 200_000_000);
        assert_eq!(out, "", "{key}");
        sizes.push(code);
    }
    assert!(sizes[0] > 20 && sizes.iter().all(|&n| n == sizes[0]), "{sizes:?}");
}

/// The order of the keys is Rust's of the same ones.
#[test]
fn keys_are_in_order() {
    let mut words = [5i64, -3, H27, 0, -H27, 9842, -9842];
    // U+2672 is the first character of two trytes.
    let mut texts = ["b", "", "\u{2672}", "ab", "é", "a", "\u{1D11E}x", "\u{1D11E}", "Z"];
    let mut pairs = [(2, "a"), (-1, "b"), (2, ""), (-1, "\u{2672}"), (0, "z")];
    let puts = |ks: Vec<String>| {
        ks.iter().map(|k| format!("m.insert({k}, ());")).collect::<Vec<_>>().join(" ")
    };
    let word = puts(words.iter().map(|w| w.to_string()).collect());
    let text = puts(texts.iter().map(|t| format!("String::of(\"{t}\")")).collect());
    let pair = puts(pairs.iter().map(|(a, b)| format!("({a}, String::of(\"{b}\"))")).collect());
    words.sort();
    texts.sort();
    pairs.sort();
    let mut want: Vec<String> = words.iter().map(|w| w.to_string()).collect();
    want.extend(texts.iter().map(|t| t.to_string()));
    want.extend(pairs.iter().map(|(a, b)| format!("{a} {b}")));
    let (code, out) = run(&format!(
        r#"fn main() {{
            {{ let mut m: OrdMap[Word, ()] = OrdMap::new(); {word}
              for k in m.keys() {{ println("{{}}", k); }} }}
            {{ let mut m: OrdMap[String, ()] = OrdMap::new(); {text}
              for k in m.keys() {{ println("{{}}", k); }} }}
            {{ let mut m: OrdMap[(Tryte, String), ()] = OrdMap::new(); {pair}
              for k in m.keys() {{ println("{{}} {{}}", k.0, k.1); }} }}
        }}"#
    ));
    assert_eq!((code, out.lines().map(String::from).collect()), (0, want));
}

#[test]
fn a_text_key_is_found_by_a_text() {
    let src = r#"
        fn main() -> Word {
            let mut m: OrdMap[String, Word] = OrdMap::new();
            m.insert(String::of("mov"), 1);
            m.insert(String::of("add"), 2);
            m.insert(String::of("a⚒"), 3);
            assert_eq(m.find_text("mov").unwrap(), 2);
            assert(m.find_text("mo").is_none() && m.find_text("").is_none());
            let line = "x a⚒ y";
            m.values()[m.find_text(line[2..5]).unwrap()]
        }"#;
    assert_eq!(exit(src), 3);
    says("fn f(m: OrdMap[Word, Word]) { m.find_text(\"a\"); } fn main() {}", "`find_text`");
}

/// `OrdMap[K, ()]` is a set.
#[test]
fn a_map_of_values_of_no_size() {
    let src = "fn main() -> Word {
            let mut s: OrdMap[Word, ()] = OrdMap::new();
            for i in 0..100 { s.insert(i * 37 % 50, ()); }
            assert_eq(s.len(), 50);
            assert_eq(s.values().len(), 50);
            assert(s.insert(7, ()).is_some() && s.insert(77, ()).is_none());
            assert_eq(s.slot(-1, ()), 0);
            assert(s.remove(20).is_some() && s.remove(20).is_none());
            assert(s.find(19).unwrap() == 20 && s.find(21).unwrap() == 21);
            s.len()
        }";
    assert_eq!(exit(src), 51);
}

const NOISY_KEY: &str = "
impl Key for Noisy { fn order(self, other: Noisy) -> Trit { self.id % 10 <=> other.id % 10 } }
";

/// What is dropped, where, and once. A key's order is its last digit, so
/// two that are equal can be told apart; the log takes a digit each.
#[test]
fn a_map_drops_each_key_and_value_once() {
    // Keys that make no sound, values that do.
    for (b, want) in [
        ("m.insert(1, n(1)); m.insert(2, n(2)); note(9);", 912),
        // What was there is the caller's, dropped here as nothing takes it.
        ("m.insert(1, n(1)); m.insert(1, n(2)); note(9);", 192),
        ("m.insert(1, n(1)); let was = m.insert(1, n(2)); note(9);", 912),
        // The value given for a key that is there is dropped.
        ("m.insert(1, n(1)); m.slot(1, n(2)); note(9);", 291),
        ("m.insert(1, n(1)); m.insert(2, n(2)); m.remove(1); note(9);", 192),
        ("m.insert(1, n(1)); m.remove(3); note(9);", 91),
        ("m.insert(1, n(1)); let v = m.values_mut(); v[0] = n(3); note(9);", 193),
    ] {
        let b = format!("let mut m: OrdMap[Word, Noisy] = OrdMap::new(); {b}");
        assert_eq!(log_with("", &b), want, "{b}");
    }
    // The other way round. The key that is there stays.
    for (b, want) in [
        ("m.insert(n(1), 5); m.insert(n(2), 6); note(9);", 912),
        ("m.insert(n(1), 5); m.insert(n(11), 6); note(9);", 1191),
        ("m.insert(n(1), 5); m.slot(n(11), 6); note(9);", 1191),
        // `remove` and `find` look at the key they are given.
        ("m.insert(n(1), 5); let k = n(11); m.remove(k); note(9);", 201),
        ("m.insert(n(1), 5); let k = n(11); m.find(k); note(9);", 1011),
    ] {
        let b = format!("let mut m: OrdMap[Noisy, Word] = OrdMap::new(); {b}");
        assert_eq!(log_with(NOISY_KEY, &b), want, "{b}");
    }
}

/// The example of section 30, and an order that is not the fields'.
#[test]
fn a_programs_own_key() {
    let src = r#"
        struct Label { file: Word, name: String }
        impl Key for Label {
            fn order(self, other: Label) -> Trit {
                match self.file <=> other.file {
                    Trit::Zero => compare_text(self.name[..], other.name[..]),
                    t => t,
                }
            }
        }
        #[derive(Copy, Clone)]
        struct Last { at: Word }
        impl Key for Last { fn order(self, other: Last) -> Trit { other.at <=> self.at } }
        fn main() -> Word {
            let mut m: OrdMap[Label, Word] = OrdMap::new();
            m.insert(Label { file: 2, name: String::of("a") }, 1);
            m.insert(Label { file: 1, name: String::of("b") }, 2);
            m.insert(Label { file: 1, name: String::of("a") }, 3);
            assert(m.values().same([3, 2, 1][..]));
            assert_eq(m.find(Label { file: 1, name: String::of("b") }).unwrap(), 1);
            let mut d: OrdMap[(Last, Word), ()] = OrdMap::new();
            for i in 0..4 { d.insert((Last { at: i / 2 }, i), ()); }
            let mut t = 0;
            for k in d.keys() { t = t * 10 + k.1; }
            t
        }"#;
    assert_eq!(exit(src), 2301);
    says("struct S { n: Word } fn main() { let mut m: OrdMap[S, Word] = OrdMap::new(); }", "`Key`");
}

/// The keys are looked at only, and nothing changes a map while a view of
/// it is used later.
#[test]
fn what_a_map_refuses() {
    for (b, msg) in [
        ("let k = m.keys(); k[0] = 5;", "read-only"),
        ("let v = m.values(); v[0] = 5;", "read-only"),
        ("let v = m.values(); m.insert(1, 2); v.len();", "`v` (line 1) borrows `m`"),
        ("let k = m.keys(); m.remove(k[0]); k.len();", "`k` (line 1) borrows `m`"),
        ("m.keys.push(1);", "private"),
    ] {
        says(&format!("fn f(inout m: OrdMap[Word, Word]) {{ {b} }} fn main() {{}}"), msg);
    }
}

#[test]
fn a_programs_own_names_hide_the_maps() {
    let src = "
        trait Key { fn order(self, by: Word) -> Word; }
        impl Key for Word { fn order(self, by: Word) -> Word { self * by } }
        struct OrdMap { n: Word }
        impl OrdMap { fn len(self) -> Word { self.n } }
        fn trim(n: Word) -> Word { n + 1 }
        fn main() -> Word { let m = OrdMap { n: 4 }; trim(m.len().order(10)) }";
    assert_eq!(exit(src), 41);
}

#[test]
fn a_program_with_no_map_has_no_map_code() {
    let of = |b: &str| compiled(&format!("fn main() {{ {b} }}")).assembly.to_lowercase();
    let map = of("let mut m: OrdMap[Word, Word] = OrdMap::new(); m.insert(1, 2);");
    assert!(map.contains("ordmap"), "the name to look for is another:\n{map}");
    let none = of("let mut v: Vec[Word] = Vec::new(); v.insert(0, 2);");
    assert!(none.contains("vec") && !none.contains("ordmap"), "{none}");
}
