//! `String`, `compare_text` and `parse_word` (docs/tryst.md section 30,
//! src/library/string.tst).

mod common;

use common::*;

#[test]
fn a_string_grows_and_is_read() {
    let src = r#"
        fn main() -> Word {
            let mut s = String::new();
            assert(s.is_empty());
            s.push('a');
            s.push('é');
            s.push('𝄞');
            s.append("z€");
            assert_eq(s.len(), 6);
            assert(s[..].same("aé𝄞z€"));
            assert(s.as_str().same(s[..]));
            assert_eq(s[1] as Word, 'é');
            assert(s[1..4].same("é𝄞"));
            assert(s[..2].same("aé"));
            assert(s[4..].same("z€"));
            assert_eq(s[6..].len(), 0);
            let t = String::of(s[4..]);
            s.clear();
            assert_eq(s.len(), 0);
            s.append(t[..]);
            s.len() * 10 + t.len()
        }"#;
    assert_eq!(exit(src), 22);
}

#[test]
fn a_cut_inside_a_character_panics() {
    // Trytes 1 and 2 are U+1D11E.
    for (cut, ok) in [
        ("s[..0]", true),
        ("s[1..3]", true),
        ("s[..4]", true),
        ("s[3..]", true),
        ("s[2..]", false),
        ("s[..2]", false),
        ("s[2..2]", false),
        ("s[1..2]", false),
        ("t.name[2..]", false),
    ] {
        let src = format!(
            "struct T {{ n: Word, name: String }}
             fn main() -> Word {{
                 let s = String::of(\"a𝄞b\");
                 let t = T {{ n: 1, name: String::of(\"a𝄞b\") }};
                 {cut}.len()
             }}"
        );
        let (_, out) = run(&src);
        assert_eq!(out.contains("not a character boundary"), !ok, "{cut}: {out:?}");
    }
    let (_, out) = run("fn main() -> Word { let s = String::of(\"ab\"); s[1..3].len() }");
    assert!(out.contains("index out of bounds"), "{out:?}");
}

#[test]
fn push_takes_every_character_and_nothing_else() {
    for (c, trytes) in [
        ("0", "0"),
        ("9841", "9841"),
        ("9842", "-1, 0"),
        ("0xD7FF", "-5, 6085"),
        ("0xE000", "-5, 8134"),
        ("0x10FFFF", "-113, 1965"),
    ] {
        let src = format!(
            "fn main() -> Word {{
                 let mut s = String::new();
                 s.push({c});
                 let want: [Tryte; {}] = [{trytes}];
                 if s[..].same(want[..]) {{ 7 }} else {{ s[0] as Word }}
             }}",
            trytes.split(',').count()
        );
        assert_eq!(exit(&src), 7, "{c}");
    }
    for c in ["-1", "0xD800", "0xDFFF", "0x110000"] {
        let (_, out) = run(&format!("fn main() {{ let mut s = String::new(); s.push({c}); }}"));
        assert!(out.contains("not a character"), "{c}: {out:?}");
    }
}

#[test]
fn nothing_is_changed_through_a_string() {
    let msg = "a part of a `String` cannot be";
    let f = "fn up(inout c: Tryte) {} fn all(inout s: [Tryte]) {}\n";
    for b in [
        "s[0] = 5;",
        "s[0] += 1;",
        "up(inout s[0]);",
        "all(inout s[..]);",
        "s[..].reverse();",
        "for inout c in s[..] {}",
        "unsafe { builtin::addr_mut(s[0]); }",
    ] {
        says(&format!("{f}fn f(inout s: String) {{ {b} }} fn main() {{}}"), msg);
    }
    says("fn f(inout s: String) { match s[0] { c => { c = 5; } } } fn main() {}", "not mutable");
}

#[test]
fn a_string_is_not_a_slice_nor_compared() {
    let p = "fn see(s: [Tryte]) {}\n";
    says(&format!("{p}fn f(s: String) {{ see(s); }} fn main() {{}}"), "write `x[..]`");
    says("fn f(a: String, b: String) -> bool { a == b } fn main() {}", "`compare_text(a, b)`");
    says("fn f(a: String) -> bool { a[..] == \"x\" } fn main() {}", "`compare_text(a, b)`");
    says("fn f(a: Vec[Word], b: Vec[Word]) -> bool { a == b } fn main() {}", "`a[..].same(b[..])`");
    says("fn f(a: [Word], b: [Word]) -> bool { a == b } fn main() {}", "`a.same(b)`");
    says("fn f(a: String) { let b = a.clone(); } fn main() {}", "`String::of(s[..])`");
    says("fn f(a: Vec[Word]) { let b = a.clone(); } fn main() {}", "`Vec::of(v[..])`");
    says(
        "#[derive(Eq)] struct I { n: Word, name: String } fn main() {}",
        "field `name` is a `String`, which is not `Eq`: `compare_text(a, b)`",
    );
    says(
        "#[derive(Eq)] struct I { n: Word, v: Option[Vec[Word]] } fn main() {}",
        "and `Vec[Word]` is not `Eq`: `a[..].same(b[..])`",
    );
}

#[test]
fn compare_text_orders_by_code_point() {
    // U+2672 is the first that takes two trytes.
    let texts = [
        "",
        "a",
        "ab",
        "é",
        "\u{2671}",
        "\u{2672}",
        "\u{4CE4}",
        "\u{1D11E}",
        "\u{1D11F}",
        "\u{10FFFF}",
    ];
    let mut lines = String::new();
    for prefix in ["", "x", "\u{1D11E}"] {
        for a in texts {
            for b in texts {
                let (a, b) = (format!("{prefix}{a}b"), format!("{prefix}{b}"));
                let want = match a.chars().cmp(b.chars()) {
                    std::cmp::Ordering::Less => "Neg",
                    std::cmp::Ordering::Equal => "Zero",
                    std::cmp::Ordering::Greater => "Pos",
                };
                lines += &format!(
                    "if compare_text(\"{a}\", \"{b}\") != Trit::{want} {{ return {}; }}\n",
                    lines.lines().count() + 1
                );
            }
        }
    }
    assert_eq!(lines.lines().count(), 300);
    assert_eq!(exit(&format!("fn main() -> Word {{ {lines} 0 }}")), 0);
}

#[test]
fn parse_word_takes_the_range_and_no_more() {
    let h = 3_812_798_742_493i64;
    for n in [0, 7, -7, 1_234_567_890, h, -h, h - 1] {
        let src = format!("fn main() -> Word {{ parse_word(\"{n}\").unwrap() }}");
        assert_eq!(exit(&src), n);
    }
    assert_eq!(exit("fn main() -> Word { parse_word(\"-0012\").unwrap() }"), -12);
    for bad in [
        "",
        "-",
        "+5",
        " 5",
        "5 ",
        "5x",
        "--5",
        "5-",
        "/",
        ":",
        "3812798742494",
        "-3812798742494",
        "38127987424930",
        "99999999999999999999",
    ] {
        let src = format!("fn main() -> Word {{ parse_word(\"{bad}\").unwrap_or(77) }}");
        assert_eq!(exit(&src), 77, "{bad:?}");
    }
}

/// `c`s pushed one by one: a literal has no `\r`.
fn string_of(name: &str, s: &str) -> String {
    let pushes: String = s.chars().map(|c| format!("{name}.push({});", c as u32)).collect();
    format!("let mut {name} = String::new(); {pushes}")
}

#[test]
fn trim_takes_blanks_from_the_ends_and_nothing_else() {
    // The second trytes of U+267B, U+267C, U+267F and U+2692 are 9, 10,
    // 13 and 32: a tab, a newline, a return and a space on their own.
    for s in [
        "",
        " ",
        " \t\r\n ",
        "a",
        "  a b\t c\r\n",
        "\u{B}a\u{A0}",
        "\u{267B}",
        "\u{267C} ",
        " \u{267F}",
        "\u{2692}\u{2692}  ",
        "\u{2692} \u{2692}",
    ] {
        let want = s.trim_matches([' ', '\t', '\n', '\r']);
        let src = format!(
            "fn main() -> Word {{
                 {} {}
                 let t = trim(s[..]);
                 if t.same(w[..]) {{ 7 }} else {{ t.len() }}
             }}",
            string_of("s", s),
            string_of("w", want)
        );
        assert_eq!(exit(&src), 7, "{s:?}");
    }
}

/// Against Rust's, whose texts have no inside of a character to match.
#[test]
fn starts_with_ends_with_and_find_are_rusts() {
    let trytes = |s: &str| s.chars().map(|c| if c as u32 > 9841 { 2 } else { 1 }).sum::<i64>();
    let edges = ["", "a", "b", "ab", "aab", "ababc", "abababcd", "𝄞", "é𝄞b", "x"];
    // The four of the test above, and the blanks their second trytes are.
    let inside = [" ", "\t", "\n", "\r", "\u{2692}", "\u{267F}", "\u{2692} ", " b", " \u{2692}"];
    let mut pairs = Vec::new();
    for s in ["", "a", "aab", "aaab", "abababc", "a𝄞é𝄞b", "𝄞"] {
        pairs.extend(edges.map(|p| (s, p)));
    }
    for s in [
        "\u{2692}",
        "\u{267B}",
        "\u{267C}",
        "\u{267F}",
        // A real one after the one inside, alone and in a longer match.
        "a\u{2692} b",
        "\u{2692}b b",
        "\u{2692}\u{2692} ",
        " \u{2692}",
    ] {
        pairs.extend(inside.map(|p| (s, p)));
        pairs.push((s, ""));
    }
    let lines: Vec<String> = (pairs.iter().enumerate())
        .map(|(i, (s, p))| {
            let at = s.find(p).map_or(-1, |i| trytes(&s[..i]));
            let (starts, ends) = (s.starts_with(p), s.ends_with(p));
            let p = if *p == "\r" { "CR[..]".into() } else { format!("{p:?}") };
            format!(
                "if starts_with(\"{s}\", {p}) != {starts} || ends_with(\"{s}\", {p}) != {ends}
                     || find(\"{s}\", {p}).unwrap_or(-1) != {at} {{ return {}; }}\n",
                i + 1
            )
        })
        .collect();
    let program =
        |lines: &str| format!("static CR: [Tryte; 1] = [13]; fn main() -> Word {{ {lines} 0 }}");
    let failed = exit(&program(&lines.concat()));
    assert_eq!(failed, 0, "{:?}", pairs.get((failed - 1).max(0) as usize));
}

#[test]
fn a_programs_own_text_functions_and_methods_stay_its_own() {
    let src = "
        fn find(n: Word) -> Word { n + 1 }
        fn starts_with(s: [Tryte], n: Word) -> bool { s.len() == n }
        fn ends_with(n: Word) -> Word { n * 2 }
        struct T { n: Word }
        impl T {
            fn find(self, s: [Tryte]) -> Option[Word] { Some(self.n + s.len()) }
            fn starts_with(self, n: Word) -> bool { self.n == n }
            fn ends_with(self, n: Word) -> bool { self.n != n }
        }
        fn main() -> Word {
            let t = T { n: 5 };
            assert(starts_with(\"ab\", 2) && t.starts_with(5) && t.ends_with(4));
            find(1) * 100 + ends_with(3) * 10 + t.find(\"abc\").unwrap()
        }";
    assert_eq!(exit(src), 268);
    // The methods alone beside the library's functions.
    let src = "
        struct T { n: Word }
        impl T { fn find(self, s: [Tryte]) -> Option[Word] { find(s, \"b\") } }
        fn main() -> Word { T { n: 5 }.find(\"ab\").unwrap() }";
    assert_eq!(exit(src), 1);
    // They are functions, not methods of a slice.
    says("fn main() -> Word { \"ab\".find(\"b\").unwrap() }", "`find`");
}
