//! Expressions as deep as the parser allows, 1,000 levels (R30), compile
//! in a debug build on the compiler's 8 MB thread, the main thread's size
//! (detrytus #164): every pass recurses on expression depth, so a level
//! must cost each of them under 8 KB of stack. Only chains reach that
//! depth: anything else nests through the parser's 128-level limit. A
//! stack overflow aborts this whole test binary rather than failing one
//! test, which is a failure all the same.

mod common;

use common::*;

/// What the tests are about: the compiler's 8 MB. `cargo test` builds
/// them in debug, whose frames are the large ones; a release build passes
/// them more easily.
#[test]
fn the_compiler_runs_on_8_mb() {
    assert_eq!(detrytus_tryst::STACK, 8 << 20);
}

fn chain(terms: usize, op: &str) -> String {
    vec!["1"; terms].join(op)
}

#[test]
fn a_sum_1000_deep_compiles_and_1001_is_refused() {
    let sum = |n| format!("fn main() -> Word {{ {} }}", chain(n, " + "));
    assert_eq!(exit_within(sum(1000), 120), Ok(1000));
    let too_deep = sum(1001);
    let got = within(120, move || refused(&too_deep));
    assert_eq!(got.as_deref(), Ok("expression nested too deeply"));
}

#[test]
fn a_deep_sum_compiles_as_a_test_too() {
    // A test build checks each sum for overflow, which is more code.
    let src = format!("#[test] fn t() {{ assert_eq({}, 999); }}", chain(999, " + "));
    let got = within(120, move || run_tests(&[("main.tst", &src)]));
    assert_eq!(got, Ok((0, "test t ... ok\n".to_string())));
}

#[test]
fn deep_logic_chains_compile() {
    // Each comparison is two levels, and the `if` or `let` one more.
    let terms = |n: usize, t: &str, op: &str| vec![t; n].join(op);
    let and =
        format!("fn main() -> Word {{ if {} {{ 1 }} else {{ 2 }} }}", terms(998, "1 == 1", " && "));
    assert_eq!(exit_within(and, 120), Ok(1));
    let or = format!(
        "fn main() -> Word {{ let b = {}; if b {{ 1 }} else {{ 2 }} }}",
        terms(998, "1 < 0", " || ")
    );
    assert_eq!(exit_within(or, 120), Ok(2));
}

#[test]
fn a_deep_cast_chain_compiles() {
    let src = format!("fn main() -> Word {{ 7{} }}", " as Tryte as Word".repeat(499));
    assert_eq!(exit_within(src, 120), Ok(7));
}

#[test]
fn deep_method_chains_compile() {
    let abs = format!("fn main() -> Word {{ let x: Word = -5; x{} }}", ".abs()".repeat(999));
    assert_eq!(exit_within(abs, 120), Ok(5));
    let add =
        format!("fn main() -> Word {{ let x: Word = 0; x{} }}", ".wrapping_add(1)".repeat(999));
    assert_eq!(exit_within(add, 120), Ok(999));
}

#[test]
fn a_deep_chain_of_option_results_compiles() {
    // Each `checked_add` builds an `Option` in memory, a level of its own.
    let src = format!(
        "fn main() -> Word {{ let x: Word = 0; x{} }}",
        ".checked_add(1).unwrap()".repeat(499)
    );
    assert_eq!(exit_within(src, 120), Ok(499));
}

#[test]
fn chains_inside_nested_arrays_compile() {
    // 60 arrays, each indexed, around chains of 14 sums: the nesting
    // the parser's 128 levels allow and the chains between them.
    let mut e = String::from("1");
    for _ in 0..60 {
        e = format!("[{e}{}][0]", " + 1".repeat(14));
    }
    // Bounded: a pass that walked an array twice a level would double.
    let got = exit_within(format!("fn main() -> Word {{ {e} }}"), 30);
    assert_eq!(got, Ok(1 + 60 * 14));
}

/// An array literal with no expected type took its element type from its
/// first element and then checked that element again, which doubled the
/// work at each level: 30 levels would take hours. Checked once, they take
/// milliseconds. The compile runs on a thread of its own so that the
/// doubling fails this test in 5 s rather than hanging it.
#[test]
fn nested_arrays_are_checked_once_per_level() {
    let mut e = String::from("1");
    for _ in 0..30 {
        e = format!("[{e}][0]");
    }
    let got = exit_within(format!("fn main() -> Word {{ {e} }}"), 5);
    assert_eq!(got, Ok(1), "30 nested arrays did not compile in 5 s");
}

/// The exit status of `src`, run on a thread of its own, or a timeout
/// after `secs` seconds: work that grows faster than the depth fails, not
/// hangs.
fn exit_within(src: String, secs: u64) -> Result<i64, std::sync::mpsc::RecvTimeoutError> {
    within(secs, move || exit(&src))
}

/// What `f` gives on a thread of its own, or a timeout after `secs`
/// seconds.
fn within<T: Send + 'static>(
    secs: u64,
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<T, std::sync::mpsc::RecvTimeoutError> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || tx.send(f()));
    rx.recv_timeout(std::time::Duration::from_secs(secs))
}

#[test]
fn a_deep_chain_of_methods_on_a_struct_compiles() {
    // A user method's call and its aggregate result: the costliest
    // chain level found, 6 to 7 MB at 998 levels in a debug build.
    let src = format!(
        "#[derive(Copy, Clone)] struct S {{ a: Word }}
         impl S {{ fn f(self) -> S {{ S {{ a: self.a + 1 }} }} }}
         fn main() -> Word {{ let s = S {{ a: 0 }}; s{}.a }}",
        ".f()".repeat(998)
    );
    assert_eq!(exit_within(src, 120), Ok(998));
}

#[test]
fn a_deep_chain_of_methods_on_a_generic_struct_compiles() {
    // The same through an instance of a generic impl.
    let src = format!(
        "#[derive(Copy, Clone)] struct P[T] {{ a: T, n: Word }}
         impl[T: Copy] P[T] {{ fn f(self) -> P[T] {{ P {{ a: self.a, n: self.n + 1 }} }} }}
         fn main() -> Word {{ let p = P {{ a: 7, n: 0 }}; p{}.n }}",
        ".f()".repeat(998)
    );
    assert_eq!(exit_within(src, 120), Ok(998));
}
