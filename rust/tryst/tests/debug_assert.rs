//! `debug_assert` and `debug_assert_eq` (docs/tryst.md section 9): run
//! with `--checks` and in a test image, checked but left out of every
//! other build, which then holds nothing of them; and in a server section
//! (section 28), which is how a server is built with its checks on.

mod common;

use common::*;
use detrytus_core::Outcome;
use detrytus_tryst::{Failure, Options, compile_with};

fn with_checks() -> Options {
    Options { checks: true, ..Options::default() }
}

/// The assembly of `src`, its file's path (which the comments name, and
/// which differs per build) written `main.tst`.
fn assembly(src: &str, opts: &Options) -> Result<String, Failure> {
    with_file(src, |root| {
        let path = root.display().to_string();
        compile_with(root, &[], opts).map(|o| o.assembly.replace(&path, "main.tst"))
    })
}

fn built(src: &str, opts: &Options) -> String {
    assembly(src, opts).unwrap_or_else(|e| panic!("does not compile: {e}\n{src}"))
}

/// The exit status and console output of `src` built with `opts`.
fn run_as(src: &str, opts: &Options) -> (i64, String) {
    let asm = built(src, opts);
    let image = detrytus_asm::assemble(&asm, Some("main.s"))
        .unwrap_or_else(|e| panic!("does not assemble: {e}\n{asm}"));
    let mut machine = machine(image);
    match machine.run(STEPS) {
        Outcome::Exit { code, .. } => (code, machine.bus.console.text()),
        other => panic!("{other:?}\n{asm}"),
    }
}

const FAILS: &str = "
fn main() -> Word {
    let x = 2;
    debug_assert(x == 3);
    7
}
";

const FAILS_EQ: &str = "
fn main() -> Word {
    let x = 2;
    debug_assert_eq(x, 3);
    7
}
";

#[test]
fn a_failing_debug_assert_panics_with_checks_on() {
    assert_eq!(run_as(FAILS, &with_checks()), (1, "panicked: assert failed\n".into()));
    assert_eq!(run_as(FAILS_EQ, &with_checks()), (1, "panicked: assert_eq failed\n".into()));
}

#[test]
fn a_debug_assert_that_holds_runs_on_with_checks_on() {
    let src = "fn main() -> Word { let x = 3; debug_assert(x == 3); debug_assert_eq(x, 3); 7 }";
    assert_eq!(run_as(src, &with_checks()), (7, String::new()));
}

#[test]
fn without_checks_the_program_runs_past_a_failing_one() {
    assert_eq!(run_as(FAILS, &Options::default()), (7, String::new()));
    assert_eq!(run_as(FAILS_EQ, &Options::default()), (7, String::new()));
}

#[test]
fn a_test_image_runs_them() {
    let src = "
#[test]
fn holds() { debug_assert_eq(1 + 1, 2); }
#[test]
fn fails() { debug_assert(1 + 1 == 3); }
";
    let (code, text) = run_tests(&[("main.tst", src)]);
    assert_eq!(code, 1, "{text}");
    assert_eq!(text, "test holds ... ok\ntest fails ... panicked: assert failed\n");
}

/// What a debug assert's condition can pull into a build: a second call
/// of a generic function called once elsewhere (which a single call
/// copies into its caller and leaves out), a prelude method (code only
/// where called), an `inout` argument (which gives its local a home in
/// the frame) and a string literal. The program without the lines is the
/// same text.
const PULLS_IN: &str = "
fn bump(inout n: Word) -> Word { n += 1; n }
fn heavy[T: Copy](x: T, y: T, big: bool) -> T { if big { x } else { y } }
fn first(s: [Tryte]) -> Word { s[0] as Word }

fn main() -> Word {
    let mut n = 4;
    debug_assert(bump(inout n) > 0 && Some(n).is_some());
    debug_assert_eq(first(\"zq\"), heavy(2, 3, n > 1));
    heavy(n, 1, true)
}
";

#[test]
fn without_checks_the_assembly_holds_nothing_of_them() {
    let without: String = PULLS_IN
        .lines()
        .map(|l| if l.contains("debug_assert") { "" } else { l })
        .collect::<Vec<_>>()
        .join("\n");
    assert_ne!(without, PULLS_IN, "the lines were not taken out");
    let plain = built(PULLS_IN, &Options::default());
    assert_eq!(plain, built(&without, &Options::default()));
    // The precondition: with checks on, they are code.
    let checked = built(PULLS_IN, &with_checks());
    assert!(checked.contains("prelude.Option.is_some"), "{checked}");
    let panics = |asm: &str| asm.lines().filter(|l| l.trim() == "call  tryst_panic").count();
    assert!(panics(&checked) > panics(&plain), "{checked}");
}

/// Debug asserts wherever an expression goes: in an `if`, a loop, a
/// `match` arm, a closure, a block's value, a method, a trait's default
/// method and a generic function, each one failing.
const NESTED: &str = "
trait Twice { fn get(self) -> Word; fn twice(self) -> Word { debug_assert(false); self.get() * 2 } }
struct N { n: Word }
impl N { fn up(inout self) { debug_assert_eq(self.n, -1); self.n += 1; } }
impl Twice for N { fn get(self) -> Word { self.n } }
fn same[T: Copy](x: T) -> T { debug_assert(false); x }

fn main() -> Word {
    let mut a = N { n: 0 };
    let mut i = 0;
    if i == 0 { debug_assert(i == 1); } else { debug_assert(false); }
    while i < 2 { debug_assert(i > 5); i += 1; }
    loop { debug_assert(false); break; }
    for k in 0..1 { debug_assert_eq(k, 4); }
    let m = match i { 2 => { debug_assert(false); 1 } _ => 0 };
    let f = fn(x: Word) { debug_assert(x < 0); x };
    let b = { debug_assert(false) };
    a.up();
    if let Some(v) = Some(f(m)) { debug_assert(v == 9); }
    unsafe { debug_assert(false); }
    b;
    same(a.twice()) + i
}
";

#[test]
fn without_checks_one_anywhere_is_left_out() {
    let without: String = NESTED
        .lines()
        .map(|l| l.replace("debug_assert(false)", "()"))
        .map(|l| {
            let mut l = l.to_string();
            while let Some(at) = l.find("debug_assert") {
                let end = at + l[at..].find(");").expect("a debug assert ends with `);`") + 2;
                l.replace_range(at..end, "");
            }
            l
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!without.contains("debug_assert"), "{without}");
    assert_eq!(built(NESTED, &Options::default()), built(&without, &Options::default()));
    assert_eq!(run_as(NESTED, &Options::default()), (4, String::new()));
    assert_eq!(run_as(NESTED, &with_checks()).0, 1);
}

#[test]
fn without_checks_a_closure_in_one_is_no_code() {
    let src = "
fn main() -> Word {
    let a = [1, 2, 3];
    debug_assert(a[..].all(fn(x) x > 0));
    a[1]
}
";
    let plain = built(src, &Options::default());
    assert!(!plain.contains(".$c"), "{plain}");
    let checked = built(src, &with_checks());
    assert!(
        checked.contains(".$c"),
        "the precondition: a closure's code with checks on\n{checked}"
    );
    assert_eq!(run_as(src, &Options::default()), (2, String::new()));
    assert_eq!(run_as(src, &with_checks()), (2, String::new()));
}

#[test]
fn a_side_effect_in_the_condition_happens_only_with_checks_on() {
    let src = "
static mut CALLS: Word = 0;
fn counted() -> bool { unsafe { CALLS += 1; } true }
fn main() -> Word {
    debug_assert(counted());
    debug_assert_eq(counted(), true);
    unsafe { CALLS }
}
";
    assert_eq!(run_as(src, &Options::default()), (0, String::new()));
    assert_eq!(run_as(src, &with_checks()), (2, String::new()));
}

/// Checked in every build: an error inside one is refused without
/// checks, as with them.
#[test]
fn an_error_inside_one_is_refused_without_checks() {
    let cases = [
        ("fn main() { debug_assert(1); }", "bool"),
        ("fn main() { debug_assert_eq(1, true); }", "bool"),
        ("fn main() { debug_assert(nowhere); }", "nowhere"),
        ("fn main() { debug_assert(true, false); }", "`debug_assert` takes 1 arguments"),
        ("fn main() { debug_assert_eq(1); }", "`debug_assert_eq` takes 2 arguments"),
        (
            "struct P { a: Word }\nfn main() { debug_assert_eq(P { a: 1 }, P { a: 1 }); }",
            "`debug_assert_eq` compares two values of one primitive type",
        ),
        (
            "struct P { a: Word }\nfn take(sink p: P) -> bool { p.a == 1 }\n\
             fn main() -> Word { let p = P { a: 1 }; debug_assert(take(p)); p.a }",
            "moved",
        ),
    ];
    for (src, want) in cases {
        for opts in [Options::default(), with_checks()] {
            match assembly(src, &opts) {
                Ok(asm) => panic!("compiled (checks {}):\n{src}\n{asm}", opts.checks),
                Err(e) => {
                    let e = e.error.to_string();
                    assert!(e.contains(want), "`{e}` does not say `{want}`:\n{src}");
                }
            }
        }
    }
}

/// A local of the name hides the built-in, as a local named `assert`
/// does, and a build without checks still calls it. An item of the name
/// is refused, as for every built-in name.
#[test]
fn a_local_named_debug_assert_is_called_without_checks() {
    let src = "fn main() -> Word { let debug_assert = fn(x: bool) 5; debug_assert(false) }";
    assert_eq!(run_as(src, &Options::default()), (5, String::new()));
    for name in ["debug_assert", "debug_assert_eq"] {
        let e = assembly(&format!("fn {name}() {{}}\nfn main() {{}}"), &Options::default())
            .expect_err("compiled");
        let e = e.error.to_string();
        assert!(e.contains(&format!("`{name}` is a built-in name")), "{e}");
    }
}

/// The host of a section: it sets `sp`, calls `fs$serve` and powers
/// off with its result, or with 99 when the section panics.
const HOST: &str = "
        .equ  POWER_OFF, -39366
        .section reset, 0
        li    sp, 49206
        call  fs$serve
        li    t0, POWER_OFF
        sw    a0, 0(t0)

tryst_panic:
        li    t0, POWER_OFF
        li    a0, 99
        sw    a0, 0(t0)
        .section program, 118098
";

const SERVER: &str = "
pub fn serve() -> Word {
    let x = 2;
    debug_assert_eq(x, 3);
    7
}
";

fn host_run(section: &str) -> i64 {
    let assembly = format!("{HOST}\n{section}\n");
    let image = detrytus_asm::assemble(&assembly, Some("host.s"))
        .unwrap_or_else(|e| panic!("does not assemble: {e}\n{assembly}"));
    let mut machine = machine(image);
    match machine.run(STEPS) {
        Outcome::Exit { code, .. } => code,
        other => panic!("{other:?}\n{assembly}"),
    }
}

#[test]
fn a_section_runs_them_with_checks_on() {
    let section = |checks| Options { checks, section: Some("fs".into()), ..Options::default() };
    let on = built(SERVER, &section(true));
    assert!(on.contains("tryst_panic"), "{on}");
    assert_eq!(host_run(&on), 99);
    let off = built(SERVER, &section(false));
    assert!(!off.contains("tryst_panic"), "{off}");
    assert_eq!(host_run(&off), 7);
}

/// A debug assert's operands run only in some builds, so the checker
/// takes them as code that may not run: what they assign is not assigned
/// after them, what they move is maybe moved, and a panic in one does not
/// end the path. In every build, so a build without checks cannot read
/// memory the skipped code would have written.
#[test]
fn an_assignment_inside_a_debug_assert_does_not_assign_after_it() {
    let cases = [
        "fn main() -> Word { let x: Word; debug_assert({ x = 5; true }); x }",
        "fn f(c: bool) -> Word { let x: Word; if c { x = 1; } else { debug_assert(panic(\"no\")); } x }\n\
         fn main() -> Word { f(false) }",
        "struct H { s: [Tryte] }\n\
         fn main() -> Word { let p: H; debug_assert({ p = H { s: \"abc\" }; true }); p.s[0] as Word }",
        "fn main() -> Word { let x: Word; debug_assert_eq({ x = 5; x }, 5); x }",
    ];
    for src in cases {
        for checks in [false, true] {
            let opts = Options { checks, ..Options::default() };
            match with_file(src, |root| compile_with(root, &[], &opts)) {
                Ok(_) => panic!("compiled (checks {checks}):\n{src}"),
                Err(e) => {
                    let e = e.error.to_string();
                    assert!(e.contains("read before it is assigned"), "`{e}`:\n{src}");
                }
            }
        }
    }
}

#[test]
fn a_move_or_a_conflict_inside_a_debug_assert_is_refused() {
    let cases = [
        (
            "struct P { a: Word }\nfn take(sink p: P) -> bool { p.a == 1 }\n\
             fn main() -> Word { let mut p = P { a: 1 }; let q = p; \
             debug_assert({ p = P { a: 2 }; true }); q.a + p.a }",
            "moved",
        ),
        (
            "fn both(inout a: Word, inout b: Word) -> bool { a == b }\n\
             fn main() -> Word { let mut x = 1; debug_assert(both(inout x, inout x)); x }",
            "x",
        ),
    ];
    for (src, want) in cases {
        for opts in [Options::default(), with_checks()] {
            match assembly(src, &opts) {
                Ok(asm) => panic!("compiled (checks {}):\n{src}\n{asm}", opts.checks),
                Err(e) => {
                    let e = e.error.to_string();
                    assert!(e.contains(want), "`{e}` does not say `{want}`:\n{src}");
                }
            }
        }
    }
}

/// What is assigned before one may be read in it, and code after a
/// panic in one is reached in a build without checks.
#[test]
fn code_around_a_debug_assert_is_checked_as_reached() {
    let src = "fn main() -> Word { let x: Word; x = 4; debug_assert(x == 4); debug_assert(panic(\"no\")); x }";
    assert_eq!(run_as(src, &Options::default()), (4, String::new()));
    assert_eq!(run_as(src, &with_checks()), (1, "panicked: no\n".into()));
}
