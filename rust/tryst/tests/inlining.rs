//! Which calls the compiler copies the callee into: small functions, a
//! bounds check and its panic included, a chain of them from the bottom
//! up, and not a function that calls itself or one too large.

mod common;
use common::*;

/// The code of the function `sym` in `assembly`: its label to the blank
/// line that ends it, its panics after its return included.
fn code_of<'a>(assembly: &'a str, sym: &str) -> Vec<&'a str> {
    let label = format!("{sym}:");
    let mut lines = assembly.lines().skip_while(|l| *l != label);
    assert!(lines.next().is_some(), "no {label} in\n{assembly}");
    lines.take_while(|l| !l.is_empty()).collect()
}

/// Whether `code` calls `sym`.
fn calls(code: &[&str], sym: &str) -> bool {
    code.iter().any(|l| l.split_whitespace().collect::<Vec<_>>() == ["call", sym])
}

/// An accessor whose only call is the panic of its bounds check: its
/// code is a load and the check, so every caller gets a copy, the panic
/// out of the way after the caller's return. Out of bounds, the copy
/// still panics.
#[test]
fn a_bounds_checked_accessor_is_copied_in() {
    let src = "
        struct S { w: [Word; 8] }
        fn at(s: S, i: Word) -> Word { s.w[i] }
        fn sum(s: S, i: Word, j: Word) -> Word { at(s, i) + at(s, j) }
        fn main() -> Word {
            let s = S { w: [1, 2, 3, 4, 5, 6, 7, 8] };
            sum(s, 2, 5)
        }";
    let assembly = compiled(src).assembly;
    // The precondition: `at` has a check whose panic it calls.
    assert!(calls(&code_of(&assembly, "at"), "tryst_panic"), "{assembly}");
    let sum = code_of(&assembly, "sum");
    assert!(!calls(&sum, "at"), "{}", sum.join("\n"));
    // Both copies' checks reach one panic, past `sum`'s return.
    let ret = sum.iter().position(|l| l.trim() == "ret").expect("a return");
    let panics: Vec<usize> = (0..sum.len()).filter(|&i| sum[i].contains("tryst_panic")).collect();
    assert_eq!(panics.len(), 1, "{}", sum.join("\n"));
    assert!(panics[0] > ret, "{}", sum.join("\n"));
    assert_eq!(exit(src), 3 + 6);
    let (status, out) = run(&src.replace("sum(s, 2, 5)", "sum(s, 2, 8)"));
    assert_eq!((status, out.as_str()), (1, "panicked: index out of bounds\n"));
}

/// Three such functions calling down a chain, as a tree's node reads
/// its words through a store and a window: each is copied into the one
/// above, so the top one calls none of them.
#[test]
fn a_chain_of_checked_reads_is_copied_in_whole() {
    let src = "
        struct Win { w: [Word; 9] }
        fn word(win: Win, i: Word) -> Word { win.w[i] }
        fn field(win: Win, at: Word) -> Word { word(win, at + 1) }
        fn klen(win: Win, pos: Word) -> Word { field(win, pos + 2) }
        fn size(win: Win, pos: Word) -> Word { 1 + klen(win, pos) + klen(win, pos + 3) }
        fn main() -> Word {
            let win = Win { w: [10, 20, 30, 40, 50, 60, 70, 80, 90] };
            size(win, 0) + size(win, 1)
        }";
    let assembly = compiled(src).assembly;
    let size = code_of(&assembly, "size");
    for f in ["word", "field", "klen"] {
        assert!(!calls(&size, f), "{f} is called: {}", size.join("\n"));
    }
    assert_eq!(exit(src), (1 + 40 + 70) + (1 + 50 + 80));
    let (status, out) = run(&src.replace("size(win, 1)", "size(win, 3)"));
    assert_eq!((status, out.as_str()), (1, "panicked: index out of bounds\n"));
}

/// The constants of [`mix`]'s lines: 20 lines of about seven
/// instructions each, three times the most a function called from two
/// places may cost to be copied (40), so no small change in what the
/// back end makes of a line brings it under.
const MIX: [(i64, i64); 20] = [
    (7, 11),
    (13, 17),
    (19, 23),
    (29, 31),
    (37, 41),
    (43, 47),
    (53, 59),
    (61, 67),
    (71, 73),
    (79, 83),
    (89, 97),
    (101, 103),
    (107, 109),
    (113, 127),
    (131, 137),
    (139, 149),
    (151, 157),
    (163, 167),
    (173, 179),
    (181, 191),
];

/// `fn NAME[GENERICS](PARAMS) -> Word` in Tryst, a line of a `+ * k -
/// b * j` for each of [`MIX`]'s pairs, and the value it computes.
fn mix(name: &str, generics: &str, params: &str) -> String {
    let lines: String =
        MIX.iter().map(|(k, j)| format!("            x = x * 2 + a * {k} - b * {j};\n")).collect();
    format!(
        "fn {name}{generics}({params}a: Word, b: Word) -> Word {{\n            let mut x = 0;\n{lines}            x\n        }}"
    )
}

/// What [`mix`]'s function returns for `a` and `b`.
fn mixed(a: i64, b: i64) -> i64 {
    MIX.iter().fold(0, |x, (k, j)| x * 2 + a * k - b * j)
}

/// A function that calls itself is not copied in, nor one past the size
/// a copy may be, called from two places.
#[test]
fn a_recursive_or_large_callee_is_called() {
    let src = format!(
        "fn depth(n: Word) -> Word {{ if n <= 0 {{ 0 }} else {{ 1 + depth(n - 1) }} }}
        {}
        fn main() -> Word {{ depth(4) + mix(1, 2) - mix(2, 1) }}",
        mix("mix", "", "")
    );
    let assembly = compiled(&src).assembly;
    let main = code_of(&assembly, "main");
    // The precondition: `depth` is a leaf but for its own call.
    assert!(calls(&code_of(&assembly, "depth"), "depth"), "{assembly}");
    assert!(calls(&main, "depth"), "{}", main.join("\n"));
    assert!(calls(&main, "mix"), "{}", main.join("\n"));
    // A copy of `depth` would bring its test of `n`, and a copy calls
    // `depth` too: `main` itself has no branch.
    let branch = |l: &&str| l.trim_start().starts_with("b") && !l.contains("bst");
    assert!(!main.iter().any(branch), "{}", main.join("\n"));
    assert_eq!(exit(&src), 4 + mixed(1, 2) - mixed(2, 1));
}

/// A function with one call is copied into it whatever its size, and
/// left out, as tc does: the call is all the code it would save. The
/// same function called twice is called. (A generic one, since a
/// program's own functions are roots, which something outside may call.)
#[test]
fn a_function_called_once_is_copied_whatever_its_size() {
    let once = format!(
        "{}
        fn main() -> Word {{ let w = [1, 2]; big(w[..], 1, 2) }}",
        mix("big", "[T: Copy]", "s: [T], ")
    );
    let assembly = compiled(&once).assembly;
    let main = code_of(&assembly, "main");
    assert!(!calls(&main, "big$Word"), "{}", main.join("\n"));
    assert!(
        assembly.lines().any(|l| l.ends_with(": copied into every caller, as big$Word")),
        "{assembly}"
    );
    assert_eq!(exit(&once), mixed(1, 2));
    let twice = format!(
        "{}
        fn main() -> Word {{ let w = [1, 2]; big(w[..], 1, 2) - big(w[..], 2, 1) }}",
        mix("big", "[T: Copy]", "s: [T], ")
    );
    let assembly = compiled(&twice).assembly;
    assert!(calls(&code_of(&assembly, "main"), "big$Word"), "{assembly}");
    assert_eq!(exit(&twice), mixed(1, 2) - mixed(2, 1));
}

/// A generic accessor's instance that every caller holds a copy of is
/// not written out, since nothing calls it; a note stands where it would.
#[test]
fn an_instance_every_caller_copied_is_left_out() {
    let src = "
        fn at[T: Copy](s: [T], i: Word) -> T { s[i] }
        fn main() -> Word {
            let w = [4, 5, 6];
            at(w[..], 0) + at(w[..], 2)
        }";
    let assembly = compiled(src).assembly;
    assert!(!assembly.contains("call  at"), "{assembly}");
    assert!(!assembly.lines().any(|l| l == "at$Word:"), "{assembly}");
    let note = assembly.lines().find(|l| l.starts_with("# fn at$Word,"));
    assert!(
        note.is_some_and(|l| l.ends_with(": copied into every caller, as at$Word")),
        "{assembly}"
    );
    assert_eq!(exit(src), 4 + 6);
}

/// A long function whose `Trit` match has a panicking arm: the arm is
/// within reach of its `br3` as written (isa.md 7.10: 3,280 words), so
/// it stays where it is rather than going after the return with the
/// other code that only panics.
#[test]
fn a_panicking_arm_of_a_long_function_stays_in_reach_of_its_br3() {
    let mut body = String::new();
    for _ in 0..6000 {
        body.push_str("    s = s + r(s);\n");
    }
    let src = format!(
        "fn r(n: Word) -> Word {{ if n <= 0 {{ 0 }} else {{ r(n - 1) }} }}
fn f(t: Trit) -> Word {{
    let mut s = 0;
    match t {{
        Trit::Neg => panic(\"neg\"),
        Trit::Zero => {{ s = 1; }},
        Trit::Pos => {{ s = 2; }},
    }}
{body}    s
}}
fn main() -> Word {{ f(Trit::Pos) - 2 }}"
    );
    assert_eq!(exit(&src), 0);
}

/// A panic before a call that is copied in keeps its message. The copy's
/// arguments go through new registers, renamed from the start of the
/// straight-line code before the call, which must not reach back past
/// the panic: its own arguments are in the same registers.
#[test]
fn a_panic_before_an_inlined_call_keeps_its_message() {
    let g = "fn g(a: Word, b: Word) -> Word { a + b }\n";
    // The precondition: `g` is copied in. Asked of a call that is
    // reached, as one after a panic is left out either way.
    let asm = compiled(&format!("{g}fn main() -> Word {{ g(1, 2) }}")).assembly;
    assert!(!calls(&code_of(&asm, "main"), "g"), "{asm}");
    for main in [
        "g(1, panic(\"stop\"))",
        "g(panic(\"stop\"), 2)",
        "g(panic(\"stop\"), panic(\"not this\"))",
        "panic(\"stop\"); g(1, 2)",
        "g(1, g(2, panic(\"stop\")))",
    ] {
        let src = format!("{g}fn main() -> Word {{ {main} }}");
        assert_eq!(run(&src), (1, "panicked: stop\n".to_string()), "{main}");
    }
}
