//! The pass of abi.rs does work in proportion to the code, whatever the
//! shape of the calls (#123). Each test builds one shape at two sizes
//! and holds the ratio of the steps the worklist of the pass takes
//! under 2.5; a pass that is quadratic on the shape gives 4.
//!
//! Steps, not time (#181): the same input takes the same steps on any
//! host, where the ratio of two CPU times on a busy runner reached 3.2
//! on a pass that is linear. `word::steps` counts them; `LINKS` sets
//! the size.
use super::word::steps;
use super::*;

/// The steps `word_abi` takes on `shape(n)` and on `shape(2 * n)`, and
/// `check` the table of each, which also makes sure the shape does what
/// its doc says. Panics when the second takes 2.5 times as many as the
/// first.
fn twice_as_long_takes_about_twice_as_long(
    what: &str,
    shape: fn(usize) -> Module,
    check: fn(&WordAbi, usize),
) {
    let n: usize = std::env::var("LINKS").ok().and_then(|s| s.parse().ok()).unwrap_or(1000);
    let count = |n: usize| {
        let m = shape(n);
        let low = Lower::new(&m);
        let (funcs, globals, _) = low.reachable(&["main"]);
        steps::take();
        let abi = low.word_abi(&["main"], &funcs, &globals);
        let took = steps::take();
        check(&abi, n);
        took
    };
    let (small, large) = (count(n), count(2 * n));
    let ratio = large as f64 / small as f64;
    eprintln!("{what}: {n} links {small} steps, {} links {large} steps: {ratio:.2}x", 2 * n);
    assert!(ratio < 2.5, "{n} links took {small} steps, {} took {large}: {ratio:.2}x", 2 * n);
}

fn parse(src: &str) -> Module {
    let mut m = Module::default();
    crate::ll::ir::parse(src, "t.ll", 0, &mut m).unwrap();
    m
}

/// `main` calling a chain of `n` functions, each passing its parameter
/// on and returning what the next returns, the last one returning its
/// parameter; `main` gives the head a wide value. The wide value falls
/// down the parameters and back up the returns, a fall at each of the
/// n functions.
fn call_chain(n: usize) -> Module {
    let mut src = String::from(
        "define void @main(ptr %q) {\nstart:\n  %w = load i64, ptr %q, align 8\n  \
         %r = call i64 @f0(i64 %w)\n  ret void\n}\n",
    );
    for k in 0..n {
        src += &format!(
            "define internal i64 @f{k}(i64 %p) {{\nstart:\n  %r = call i64 @f{}(i64 %p)\n  ret i64 %r\n}}\n",
            k + 1
        );
    }
    src += &format!("define internal i64 @f{n}(i64 %p) {{\nstart:\n  ret i64 %p\n}}\n");
    parse(&src)
}

#[test]
fn a_chain_of_calls_twice_as_long_takes_about_twice_as_long() {
    twice_as_long_takes_about_twice_as_long("chain", call_chain, |abi, n| {
        // Every function fell, parameter and return.
        assert_eq!(
            (abi.param("f0", 0), abi.param(&format!("f{n}"), 0)),
            (State::Limbs, State::Limbs)
        );
        assert_eq!((abi.ret("f0"), abi.ret(&format!("f{n}"))), (State::Limbs, State::Limbs));
    });
}

/// `main` calls `hub`, which calls every link of a chain `c0 .. cn`
/// once; each link returns what the next returns, the last a load. The
/// returns fall one a look, from the tail up, and each fall is one that
/// `hub` reads.
fn hub_over_a_chain(n: usize) -> Module {
    let mut src = String::from(
        "define void @main(ptr %q) {\nstart:\n  call void @hub(ptr %q)\n  ret void\n}\n\
         define internal void @hub(ptr %q) {\nstart:\n",
    );
    for k in 0..=n {
        src += &format!("  %r{k} = call i64 @c{k}(ptr %q)\n");
    }
    src += "  ret void\n}\n";
    for k in 0..n {
        src += &format!(
            "define internal i64 @c{k}(ptr %q) {{\nstart:\n  %r = call i64 @c{}(ptr %q)\n  ret i64 %r\n}}\n",
            k + 1
        );
    }
    src += &format!(
        "define internal i64 @c{n}(ptr %q) {{\nstart:\n  %v = load i64, ptr %q, align 8\n  ret i64 %v\n}}\n"
    );
    parse(&src)
}

#[test]
fn a_hub_over_a_chain_twice_as_long_takes_about_twice_as_long() {
    twice_as_long_takes_about_twice_as_long("hub", hub_over_a_chain, |abi, n| {
        assert_eq!((abi.ret("c0"), abi.ret(&format!("c{n}"))), (State::Limbs, State::Limbs));
    });
}

/// `hub` gives `c0` a wide value and every other link 5; each link
/// passes its parameter to the next and returns it. The parameters
/// fall down the chain one link a look, and each link's return falls
/// with it.
fn hub_over_a_down_and_up_chain(n: usize) -> Module {
    let mut src = String::from(
        "define void @main(ptr %q) {\nstart:\n  call void @hub(ptr %q)\n  ret void\n}\n\
         define internal void @hub(ptr %q) {\nstart:\n  %w = load i64, ptr %q, align 8\n  \
         %r0 = call i64 @c0(i64 %w)\n",
    );
    for k in 1..=n {
        src += &format!("  %r{k} = call i64 @c{k}(i64 5)\n");
    }
    src += "  ret void\n}\n";
    for k in 0..n {
        src += &format!(
            "define internal i64 @c{k}(i64 %p) {{\nstart:\n  %r = call i64 @c{}(i64 %p)\n  ret i64 %p\n}}\n",
            k + 1
        );
    }
    src += &format!("define internal i64 @c{n}(i64 %p) {{\nstart:\n  ret i64 %p\n}}\n");
    parse(&src)
}

#[test]
fn a_hub_over_a_down_and_up_chain_twice_as_long_takes_about_twice_as_long() {
    twice_as_long_takes_about_twice_as_long("mirror", hub_over_a_down_and_up_chain, |abi, n| {
        assert_eq!(
            (abi.param(&format!("c{n}"), 0), abi.ret(&format!("c{n}"))),
            (State::Limbs, State::Limbs)
        );
    });
}
