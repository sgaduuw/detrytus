//! `format`, `write`, the print forms and `Show` (docs/tryst.md section
//! 31, src/library/show.tst). A `Float`'s text is checked against
//! trynum's cases in tests/trynum.rs.

mod common;

use common::*;

/// What `b`, the body of `main`, prints.
fn printed(b: &str) -> String {
    let (code, out) = run(&format!("fn main() {{ {b} }}"));
    assert_eq!(code, 0, "{b}: {out}");
    out
}

#[test]
fn each_type_s_text() {
    let word = "3812798742493";
    let dword = (3i128.pow(54) - 1) / 2;
    for (value, text) in [
        ("0", "0".to_string()),
        ("-1", "-1".into()),
        (word, word.into()),
        ("-3812798742493", format!("-{word}")),
        ("9841 as Tryte", "9841".into()),
        ("-9841 as Tryte", "-9841".into()),
        ("0 as Tryte", "0".into()),
        ("0 as DWord", "0".into()),
        ("-1 as DWord", "-1".into()),
        ("d", dword.to_string()),
        ("-d", format!("-{dword}")),
        ("1000000000000 as DWord", "1000000000000".into()),
        ("-1000000000007 as DWord", "-1000000000007".into()),
        ("999999999999 as DWord", "999999999999".into()),
        ("true", "true".into()),
        ("1 > 2", "false".into()),
        ("Trit::Neg", "-1".into()),
        ("Trit::Pos", "1".into()),
        ("1.5", "1.5".into()),
        ("-0.25", "-0.25".into()),
        ("1.0 / 0.0", "inf".into()),
        ("-1.0 / 0.0", "-inf".into()),
        ("\"é𝄞\"", "é𝄞".into()),
        ("String::of(\"text\")", "text".into()),
        ("Box::new(7)", "7".into()),
        ("Vec::of(a[..])", "[1, -2, 3]".into()),
        ("Vec::of(a[..0])", "[]".into()),
    ] {
        let b = format!("let a = [1, -2, 3]; let d: DWord = {dword}; print(\"<{{}}>\", {value});");
        assert_eq!(printed(&b), format!("<{text}>"), "{value}");
    }
}

#[test]
fn widths() {
    for (format, n, text) in [
        ("{:>4}", "42", "  42"),
        ("{:>4}", "-42", " -42"),
        ("{:>4}", "1234", "1234"),
        ("{:>4}", "-1234", "-1234"),
        ("{:>4}", "12345", "12345"),
        ("{:>1}", "0", "0"),
        ("{:>12}", "(-5) as Tryte", "          -5"),
        ("{:02}", "-5", "-5"),
        ("{:02}", "7", "07"),
        ("{:03}", "-7", "-07"),
        ("{:03}", "0", "000"),
        ("{:03}", "-1234", "-1234"),
        ("{:010}", "7 as Tryte", "0000000007"),
        ("{:>20}", "3812798742493", "       3812798742493"),
    ] {
        assert_eq!(
            printed(&format!("print(\"|{format}|\", {n});")),
            format!("|{text}|"),
            "{format} {n}"
        );
    }
}

#[test]
fn the_forms() {
    assert_eq!(
        printed("print(\"\"); println(\"\"); println(\"a{}\", 1); print(\"{{{}}} }}{{\", 2);"),
        "\na1\n{2} }{"
    );
    assert_eq!(printed("eprint(\"e\"); eprintln(\"{}\", \"f\"); eprintln(\"g\");"), "ef\ng\n");
    // Its second tryte is a `{`'s number, and is no brace.
    let c = char::from_u32(9842 + '{' as u32).unwrap();
    assert_eq!(printed(&format!("print(\"{c}{{}}{c}\", 3);")), format!("{c}3{c}"));
    let src = r#"
        struct Point { x: Word, y: Word }
        impl Show for Point {
            fn show[W: Writer](self, inout w: W) { write(inout w, "({}, {})", self.x, self.y); }
        }
        fn main() -> Word {
            let p = Point { x: 3, y: -4 };
            println("{:>4}|{:03}|{}", 42, -7, p);
            let s = format("{}{}", p, "!");
            s.len()
        }"#;
    assert_eq!(run(src), (8, "  42|-07|(3, -4)\n".into()));
}

#[test]
fn a_users_show_nests() {
    let src = r#"
        struct P { x: Word, name: String }
        impl Show for P {
            fn show[W: Writer](self, inout w: W) { write(inout w, "{}={}", self.name, self.x); }
        }
        struct Pair[T] { a: T, b: T }
        impl[T: Show] Show for Pair[T] {
            fn show[W: Writer](self, inout w: W) { write(inout w, "<{} {}>", self.a, self.b); }
        }
        fn twice[T: Show](x: T) -> String { format("{}{}", x, x) }
        fn p(x: Word) -> P { P { x: x, name: format("n{}", x) } }
        fn main() {
            let mut v: Vec[Pair[P]] = Vec::new();
            v.push(Pair { a: p(1), b: p(2) });
            v.push(Pair { a: p(3), b: p(4) });
            println("{} {}", v, twice(Pair { a: true, b: false }));
        }"#;
    assert_eq!(run(src).1, "[<n1=1 n2=2>, <n3=3 n4=4>] <true false><true false>\n");
}

#[test]
fn write_takes_any_writer() {
    let src = r#"
        struct Count { n: Word }
        impl Writer for Count { fn write(inout self, s: [Tryte]) { self.n += s.len(); } }
        struct Holder { c: Count, s: String }
        fn to[W: Writer](inout w: W, x: Word) { write(inout w, "x={}", x); }
        fn main() -> Word {
            let mut h = Holder { c: Count { n: 0 }, s: String::of("a") };
            write(inout h.c, "{}{:>5}", "ab", 1);
            to(inout h.c, 10);
            to(inout h.s, -3);
            let mut add = fn(k: Word) write(inout h.s, "+{}", k);
            add(5);
            assert(h.s[..].same("ax=-3+5"));
            h.c.n
        }"#;
    assert_eq!(exit(src), 11);
}

#[test]
fn arguments_run_once_in_order_before_any_output() {
    let src = r#"
        fn say(c: Word) -> Word { print("{}", c); c }
        struct S { n: Word }
        fn make(c: Word) -> S { print("{}", c); S { n: c } }
        impl Show for S {
            fn show[W: Writer](self, inout w: W) { print("s"); write(inout w, "{}", self.n); }
        }
        fn main() { println("{}{}<{}>", say(1), make(2), say(3)); }"#;
    assert_eq!(run(src).1, "123s12<3>\n");
}

const COUNTED: &str = "
tryst_write:
        la    t0, writes
        lw    t1, 0(t0)
        addi  t1, t1, 1
        sw    t1, 0(t0)
        la    t0, trytes
        lw    t1, 0(t0)
        add   t1, t1, a2
        sw    t1, 0(t0)
        ret
        .align 3
writes: .word 0
trytes: .word 0
";

/// A machine with `src` in it, `write` in place of the start code's own
/// `tryst_write`.
fn writing_by(write: &str, src: &str) -> detrytus_core::Machine {
    let own = include_str!("../src/start_write.s");
    let assembly = compiled(src).assembly;
    assert_eq!(assembly.matches(own).count(), 1, "{src} prints");
    let assembly = assembly.replace(own, write);
    machine(detrytus_asm::assemble(&assembly, Some("main.s")).unwrap_or_else(|e| panic!("{e}")))
}

/// The writes `b` makes, and the trytes in them all.
fn writes(b: &str) -> (i64, i64) {
    let src = format!(
        "extern static writes: Word;
         extern static trytes: Word;
         fn main() -> Word {{ {b} unsafe {{ writes * 100000 + trytes }} }}"
    );
    match writing_by(COUNTED, &src).run(STEPS) {
        detrytus_core::Outcome::Exit { code, .. } => (code / 100_000, code % 100_000),
        other => panic!("{other:?}"),
    }
}

#[test]
fn one_print_is_one_write() {
    assert_eq!(writes("println(\"{} {:>3} {}\", 1, 2, \"three\");"), (1, 12));
    assert_eq!(writes("print(\"\");"), (0, 0));
    let of = |n: usize| "x".repeat(n);
    assert_eq!(writes(&format!("print(\"{}{{}}\", 5);", of(242))), (1, 243));
    assert_eq!(writes(&format!("print(\"{}{{}}\", 5);", of(243))), (2, 244));
    assert_eq!(writes(&format!("print(\"{}{{}}\", \"𝄞\");", of(242))), (2, 244));
}

#[test]
fn a_long_print_is_written_whole() {
    let long: String = (0..600).map(|i| char::from(b'a' + (i % 26) as u8)).collect();
    assert_eq!(
        printed(&format!("println(\"{long}{{}}{long}\", 42);")),
        format!("{long}42{long}\n")
    );
    // No character is cut by the end of the buffer, whichever tryte is.
    for lead in 0..2 {
        let text = "a".repeat(lead) + &"𝄞".repeat(300);
        assert_eq!(printed(&format!("print(\"{text}\");")), text);
    }
}

#[test]
fn a_temporary_argument_drops_after_the_call() {
    let src = r#"
        struct N { id: Word }
        impl Drop for N { fn drop(inout self) { print("~{}", self.id); } }
        impl Show for N { fn show[W: Writer](self, inout w: W) { write(inout w, "{}", self.id); } }
        fn main() {
            let kept = N { id: 9 };
            print("{} {} {}", N { id: 1 }, kept, N { id: 2 });
            print(".");
            format("{}", N { id: 3 });
            let s = format("{}", kept);
            print("|{}", s);
        }"#;
    assert_eq!(run(src).1, "1 9 2~2~1.~3|9~9");
}

#[test]
fn a_string_is_formatted_into_itself() {
    let b = "let mut s = String::of(\"a\"); s = format(\"{}{}\", s, s); s = format(\"<{}>\", s); print(\"{}\", s);";
    assert_eq!(printed(b), "<aa>");
}

#[test]
fn a_value_kept_is_not_changed_by_a_later_one() {
    let p = "struct S { n: Word } impl Show for S { fn show[W: Writer](self, inout w: W) {} }
             fn up(inout s: S) -> Word { s.n += 1; s.n }
             fn grow(inout s: String) -> Word { s.push('x'); 1 }\n";
    for b in [
        "let mut a = S { n: 1 }; print(\"{}{}\", a, up(inout a));",
        "let mut s = String::new(); print(\"{}{}\", s[..], grow(inout s));",
        "let mut s = String::new(); write(inout s, \"{}\", s);",
        "let mut s = String::new(); write(inout s, \"{}\", s[..]);",
    ] {
        says(&format!("{p}fn main() {{ {b} }}"), "is");
    }
    assert_eq!(
        exit(&format!(
            "{p}fn main() -> Word {{ let mut a = S {{ n: 1 }}; print(\"{{}}{{}}\", up(inout a), a.n); a.n }}"
        )),
        2
    );
}

#[test]
fn a_modules_own_print_hides_the_form() {
    assert_eq!(exit("fn print(n: Word) -> Word { n + 1 } fn main() -> Word { print(4) }"), 5);
    assert_eq!(
        exit(
            "fn write(n: Word) -> Word { n } fn main() -> Word { let format = 2; write(4) + format }"
        ),
        6
    );
}

#[test]
fn what_is_refused_names_its_place() {
    let p = "struct S { n: Word }\n";
    for (b, msg) in [
        ("print(\"{} {}\", 1);", "nothing is given for the value at character 4 of the format"),
        ("print(\"é𝄞{}\");", "nothing is given for the value at character 3 of the format"),
        ("print(\"{}\", 1, 2);", "the format has a place for 1 value, and this is one more"),
        ("print(\"\", 1);", "the format has a place for 0 values, and this is one more"),
        ("print(\"a{:<4}\", 1);", "`{:<4}` at character 2 of the format is no specifier"),
        ("print(\"{x}\", 1);", "`{x}` at character 1 of the format is no specifier"),
        ("print(\"{:>}\", 1);", "`{:>}` at character 1 of the format is no specifier"),
        ("print(\"{:0}\", 1);", "`{:0}` at character 1 of the format is no specifier"),
        ("print(\"{:>0}\", 1);", "is no specifier"),
        ("print(\"{:>99999999999999}\", 1);", "is no specifier"),
        ("print(\"{:>99999999999999999999999}\", 1);", "is no specifier"),
        (
            "print(\"ab{\", 1);",
            "the `{` at character 3 of the format is alone: write `{{` for a brace",
        ),
        (
            "print(\"ab}c\");",
            "the `}` at character 3 of the format is alone: write `}}` for a brace",
        ),
        (
            "print(\"{:>4}\", \"x\");",
            "the width at character 1 of the format is for a `Word` or a `Tryte`, not `[Tryte]`",
        ),
        ("print(\"{:04}\", 1.5);", "not `Float`"),
        ("let f = \"x\"; print(f);", "takes its format as a string literal"),
        ("print();", "`print` takes a format"),
        ("write(\"x\");", "takes a writer and a format"),
        ("write(\"x\", \"y\");", "`write` takes its writer inout"),
        ("let s = String::new(); write(inout s, \"y\");", "not mutable"),
        ("let mut n = 1; write(inout n, \"y\");", "`Writer::write` needs `Word` to be `Writer`"),
        ("let mut n = 1; print(\"{}\", inout n);", "takes no `inout` argument"),
        ("print(\"{}\", S { n: 1 });", "(the value at character 1 of the format)"),
        ("print(\"-{}\", (1, 2));", "(the value at character 2 of the format)"),
        ("let a = [1, 2]; print(\"{}\", a[..]);", "(the value at character 1 of the format)"),
        ("let x = print;", "`print` is called"),
        ("print[Word](\"\");", "`print` takes no type arguments"),
    ] {
        says(&format!("{p}fn main() {{ {b} }}"), msg);
    }
    says("fn f[T](x: T) { print(\"{}\", x); } fn main() {}", "Show");
}

#[test]
fn a_value_never_reached() {
    let (code, out) = run("fn main() { print(\"<{}{}>\", 1, panic(\"stop\")); }");
    assert!(code == 1 && !out.contains('<'), "{code} {out:?}");
}

#[test]
fn each_form_writes_to_its_stream() {
    // Shows the stream it is given, and nothing else.
    let shown = "tryst_write:\n        addi  a0, a0, 48\n        j     putc\n";
    for (form, stream) in [("print", "1"), ("println", "1"), ("eprint", "2"), ("eprintln", "2")] {
        let mut machine = writing_by(shown, &format!("fn main() {{ {form}(\"x\"); }}"));
        machine.run(STEPS);
        assert_eq!(machine.bus.console.text(), stream, "{form}");
    }
}

#[test]
fn a_closure_that_writes_changes_its_capture() {
    says(
        "fn main() { let mut s = String::new(); let add = fn(k: Word) write(inout s, \"{}\", k); add(1); }",
        "cannot be called as `FnMut`",
    );
}

#[test]
fn a_view_of_words_has_no_show() {
    says(
        "fn main() { let v = Vec::of([1, 2][..]); println(\"{}\", v[..]); }",
        "needs `[Word]` to be `Show`, and it is not (the value at character 1 of the format)",
    );
}

#[test]
fn a_programs_own_show_is_the_one_its_calls_find() {
    // The library's own `show` calls still find the library's.
    let src = "trait Show { fn show(self) -> Word; }
        impl Show for Word { fn show(self) -> Word { self + 1 } }
        impl Show for Tryte { fn show(self) -> Word { 0 } }
        trait Draw { fn show(self) -> Word; }
        impl Draw for bool { fn show(self) -> Word { 7 } }
        fn main() -> Word {
            let n = 4;
            let t: Tryte = 8;
            print(\"{} {} {}\", t, Vec::of([1, 2][..]), true);
            n.show() * 10 + true.show()
        }";
    assert_eq!(run(src), (57, "8 [1, 2] true".to_string()));
    let two = "trait A { fn f(self); } trait B { fn f(self); }
        impl A for Word { fn f(self) {} } impl B for Word { fn f(self) {} }
        fn main() { let n = 4; n.f(); }";
    says(two, "is a method of more than one trait");
}
