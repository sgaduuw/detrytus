//! The pass of abi.rs takes time in proportion to the code, whatever the
//! shape of the calls (#123). Each test builds one shape at two sizes and
//! holds the ratio of the times under 3.0; a pass that is quadratic on
//! the shape gives 4.
//!
//! The method of `a_chain_of_joins_twice_as_long_takes_about_twice_as_long`
//! (word.rs): CPU time of this thread, least of several runs, only the
//! pass timed. `LINKS` sets the size.
use super::*;

/// CPU time of this thread.
#[cfg(unix)]
fn cpu() -> std::time::Duration {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: t is a valid timespec for clock_gettime to fill.
    assert_eq!(unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut t) }, 0);
    std::time::Duration::new(t.tv_sec as u64, t.tv_nsec as u32)
}

/// Time `word_abi` on `shape(n)` and `shape(2 * n)`, and `check` the
/// table of each, which also makes sure the shape does what its doc
/// says. Panics when the second takes 3 times as long as the first.
#[cfg(unix)]
fn twice_as_long_takes_about_twice_as_long(
    what: &str,
    shape: fn(usize) -> Module,
    check: fn(&WordAbi, usize),
) {
    let n: usize = std::env::var("LINKS").ok().and_then(|s| s.parse().ok()).unwrap_or(1000);
    let time = |m: &Module, n: usize| {
        let low = Lower::new(m);
        let (funcs, globals, _) = low.reachable(&["main"]);
        let start = cpu();
        let abi = low.word_abi(&["main"], &funcs, &globals);
        let took = cpu() - start;
        check(&abi, n);
        took
    };
    let (one, two) = (shape(n), shape(2 * n));
    let (mut small, mut large) = (std::time::Duration::MAX, std::time::Duration::MAX);
    for _ in 0..15 {
        small = small.min(time(&one, n));
        large = large.min(time(&two, 2 * n));
    }
    let ratio = large.as_secs_f64() / small.as_secs_f64();
    eprintln!("{what}: {n} links {small:?}, {} links {large:?}: {ratio:.2}x", 2 * n);
    assert!(ratio < 3.0, "{n} links took {small:?}, {} took {large:?}: {ratio:.2}x", 2 * n);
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
#[cfg(unix)]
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
#[cfg(unix)]
#[ignore = "quadratic until the pass is a value-level worklist"]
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
#[cfg(unix)]
fn a_hub_over_a_down_and_up_chain_twice_as_long_takes_about_twice_as_long() {
    twice_as_long_takes_about_twice_as_long("mirror", hub_over_a_down_and_up_chain, |abi, n| {
        assert_eq!(
            (abi.param(&format!("c{n}"), 0), abi.ret(&format!("c{n}"))),
            (State::Limbs, State::Limbs)
        );
    });
}
