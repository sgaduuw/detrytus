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
    assert_eq!(text, "test a ... ok\ntest b ... panicked: assert_eq failed");
}

#[test]
fn no_tests_print_nothing() {
    assert_eq!(run_tests(&[("main.tst", "fn helper() { }")]), (0, String::new()));
}

#[test]
fn main_is_optional_and_runs_for_neither() {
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
fn a_normal_build_leaves_tests_out_and_needs_main() {
    // The test would panic, but is not built; `main` is required.
    let src = "#[test] fn t() { assert(false); } fn main() { }";
    assert_eq!(exit(src), 0);
    assert!(refused("#[test] fn t() { }").contains("fn main()"));
}

#[test]
fn a_test_with_parameters_or_a_result_is_refused() {
    let r = with_file("#[test] fn t(x: Word) { }", |p| detrytus_tryst::compile_tests(p));
    assert!(r.unwrap_err().message.contains("a test takes no parameters"));
}
