//! `compile_tests`: an image whose start runs each `#[test]` in source
//! order (docs/tryst.md section 11).

mod common;

use common::*;

const TWO: &str = "#[test]
fn adds() { assert_eq(1 + 1, 2); }
#[test]
fn subtracts() { assert_eq(3 - 1, 2); }";

#[test]
fn passing_tests_print_ok_and_exit_zero() {
    let (code, text) = run_tests(&[("main.tst", TWO)]);
    assert_eq!((code, text.as_str()), (0, "test adds ... ok\ntest subtracts ... ok\n"));
}

#[test]
fn a_panic_ends_the_run_with_status_one() {
    let src = "#[test] fn a() { }
               #[test] fn b() { assert_eq(1, 2); }
               #[test] fn c() { }";
    let (code, text) = run_tests(&[("main.tst", src)]);
    assert_eq!(code, 1);
    // `c` never runs: a panic aborts.
    assert_eq!(text, "test a ... ok\ntest b ... panicked: assert_eq failed\n");
}

#[test]
fn no_tests_print_nothing() {
    assert_eq!(run_tests(&[("main.tst", "fn helper() { }")]), (0, String::new()));
}

#[test]
fn main_is_not_called_in_a_test_image() {
    // With `main` present it is compiled but not called.
    let src = "fn main() { assert(false); }
               #[test] fn t() { }";
    assert_eq!(run_tests(&[("main.tst", src)]), (0, "test t ... ok\n".to_string()));
}

#[test]
fn names_carry_the_module_path_and_follow_source_order() {
    let root = "#[test] fn first() { }
                mod m;
                #[test] fn last() { }";
    let m = "#[test] fn t() { }";
    let (code, text) = run_tests(&[("main.tst", root), ("m.tst", m)]);
    assert_eq!(code, 0);
    assert_eq!(text, "test first ... ok\ntest m::t ... ok\ntest last ... ok\n");
}

#[test]
fn a_normal_build_needs_main() {
    assert!(refused("#[test] fn t() { }").contains("fn main()"));
}

#[test]
fn a_test_with_parameters_or_a_result_is_refused() {
    let r = with_file("#[test] fn t(x: Word) { }", |p| detrytus_tryst::compile_tests(p));
    assert!(r.unwrap_err().error.message.contains("a test takes no parameters"));
}

/// docs/tryst.md section 11: a normal build leaves tests out. A test
/// that only ran the image would not show it, since a normal image never
/// calls a test, so this looks for the test's symbol in the assembly.
#[test]
fn a_normal_build_has_no_code_for_its_tests() {
    let src = "fn main() { } #[test] fn only_a_test() { assert(false); }";
    let out = with_file(src, |p| detrytus_tryst::compile(p)).unwrap();
    assert!(!out.assembly.contains("only_a_test"), "the test is in a normal build");
    let with = with_file(src, |p| detrytus_tryst::compile_tests(p)).unwrap();
    assert!(with.assembly.contains("only_a_test"), "precondition: --test builds it");
}

/// A module's tests run where its `mod` item stands, at every depth:
/// m::n's `mod` item stands between m's two tests, and n's own test is
/// on a later line than both of them (lines of different files must
/// not be compared).
#[test]
fn nested_modules_order_by_every_mod_item_on_the_way() {
    let root = "mod m;\n#[test] fn last() { }";
    let m = "#[test] fn first() { }\nmod n;\n#[test] fn second() { }";
    let n = "\n\n\n\n#[test] fn deep() { }";
    let (code, text) = run_tests(&[("main.tst", root), ("m.tst", m), ("n.tst", n)]);
    assert_eq!(code, 0);
    assert_eq!(
        text,
        "test m::first ... ok\ntest m::n::deep ... ok\ntest m::second ... ok\ntest last ... ok\n"
    );
}

/// An empty file has no tests: the image prints nothing and exits 0
/// (it must not crash the compiler).
#[test]
fn an_empty_file_has_no_tests() {
    assert_eq!(run_tests(&[("main.tst", "")]), (0, String::new()));
}

// --- overflow in test builds (docs/tryst.md section 21) -------------------------

/// The console of the test image of `src`, whose one test is `t`, and its
/// exit status; and the exit status of its plain build, whose `main`
/// makes the same overflow.
fn both_builds(src: &str) -> ((i64, String), i64) {
    (run_tests(&[("main.tst", src)]), exit(src))
}

const OVERFLOWED: &str = "test t ... panicked: arithmetic overflow\n";

#[test]
fn a_word_sum_out_of_range_panics_in_a_test_build_and_wraps_in_a_plain_one() {
    let src = "fn bump(x: Word) -> Word { x + 1 }
        fn main() -> Word { bump(3812798742493) }
        #[test] fn t() { assert_eq(bump(1), 2); bump(3812798742493); }";
    assert_eq!(both_builds(src), ((1, OVERFLOWED.into()), -H27));
}

#[test]
fn each_operator_and_compound_assignment_traps_on_each_integer_type() {
    // `body` overflows in its last statement; what comes before it fits.
    let cases = [
        ("Word", "let m: Word = -3812798742493; assert_eq(m + 1 - 1, m); m - 1;"),
        ("Word", "let a: Word = 1594323; assert_eq(a * a * -1, -2541865828329); a * a * 3;"),
        ("Word", "let mut x: Word = 3812798742492; x += 1; x += 1;"),
        ("Word", "let mut x: Word = -3812798742492; x -= 1; x -= 1;"),
        ("Word", "let mut x: Word = 1594323; x *= 1594323; x *= 3;"),
        ("Tryte", "let a: Tryte = 99; assert_eq(a * a, 9801); a * (a + 1) + a;"),
        ("Tryte", "let a: Tryte = -9841; assert_eq(-a, 9841); a - 1;"),
        ("Tryte", "let mut x: Tryte = 9840; x += 1; x += 1;"),
        ("DWord", "let m: DWord = 29074868501520029845195084; assert_eq(m - 1 + 1, m); m + 1;"),
        (
            "DWord",
            "let w: DWord = 7625597484986; let m: DWord = 29074868501520029845195084;
                   assert_eq(m - w + w, m); -m - w;",
        ),
        ("DWord", "let h: DWord = 3812798742494; assert_eq(h * h / h, h); h * h * 3;"),
        ("DWord", "let mut x: DWord = 717897987691852588770249; x *= 27; x *= 3;"),
    ];
    for (ty, body) in cases {
        let src = format!("#[test] fn t() {{ {body} }}");
        assert_eq!(run_tests(&[("main.tst", &src)]), (1, OVERFLOWED.into()), "{ty}: {body}");
    }
}

#[test]
fn what_wraps_in_every_build_does_not_trap() {
    // The wrapping methods, `as`, shifts, `/` and `%` wrap in every
    // build; unary `-` never overflows, a balanced range being symmetric.
    let src = "#[test] fn t() {
        let max: Word = 3812798742493;
        assert_eq(max.wrapping_add(1), -max);
        assert_eq(max.wrapping_mul(3), max - 1);
        let d: DWord = 29074868501520029845195084;
        assert_eq(d.wrapping_add(1), -d);
        let wide: Word = 9842;
        assert_eq(wide as Tryte, -9841);
        assert_eq(max << 1, max - 1);
        assert_eq(-max / -1, max);
        assert_eq(-(-max), max);
        assert(max.checked_add(1) == None);
    }";
    assert_eq!(run_tests(&[("main.tst", src)]), (0, "test t ... ok\n".into()));
}
