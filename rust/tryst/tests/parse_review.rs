//! Regression tests from the Task 3 review: spec-valid programs the parser
//! once refused, and refusals it once lacked.
use detrytus_tryst::lex::tokens;
use detrytus_tryst::parse::parse;
use detrytus_tryst::syntax::*;

fn parsed(src: &str) -> Result<Module, detrytus_tryst::Error> {
    parse(&tokens(src, "t.tst").unwrap(), "t.tst")
}

/// docs/tryst.md section 5: "the comma after an arm whose expression is
/// a block may be left out". A negative literal pattern after such an
/// arm must start the next arm, not continue the block as `{} - 1`.
#[test]
fn block_arm_without_comma_before_negative_pattern() {
    let src = "fn f(n: Word) -> Word {
        match n {
            0 => { 0 }
            -9..=-1 => { 1 }
            -10 => 2,
            _ => 3,
        }
    }";
    let m = parsed(src).unwrap_or_else(|e| panic!("refused: {e}"));
    let Item::Fn(f) = &m.items[0] else { panic!("not a fn") };
    let ExprKind::Match { arms, .. } = &f.body.tail.as_ref().unwrap().kind else { panic!() };
    assert_eq!(arms.len(), 4);
    assert!(matches!(arms[1].pat.kind, PatKind::Range { lo: -9, hi: -1 }));
    assert!(matches!(arms[0].body.kind, ExprKind::Block(_)));
}

/// The same rule for an arm whose body is an `if`/`else` (block-like).
#[test]
fn if_arm_without_comma_before_negative_pattern() {
    let src = "fn f(n: Word, c: bool) -> Word {
        match n {
            0 => if c { 1 } else { 2 }
            -1 => 3,
            _ => 4,
        }
    }";
    parsed(src).unwrap_or_else(|e| panic!("refused: {e}"));
}

/// docs/tryst.md section 2 and 11: `#[test]` marks a function with a
/// body that the test build runs. On an `extern fn` the flag cannot be
/// kept (ExternFnDef has no `test`), so it must be refused, not dropped.
#[test]
fn test_attribute_on_extern_fn_is_refused() {
    let r = parsed("#[test] extern fn t();");
    assert!(r.is_err(), "accepted and dropped #[test]: {:?}", r.unwrap().items);
}

/// Generics take square brackets (docs/tryst.md 12.1); `<` and `>` are
/// only comparisons, so the angle spelling says so rather than parsing.
#[test]
fn impl_generic_params_are_in_square_brackets() {
    let e = parsed("impl<T> S<T> {}").unwrap_err();
    assert!(e.message.contains("square brackets"), "{e}");
}

/// `return { x }` is a return with a block value (blocks are expressions,
/// section 4).
#[test]
fn return_with_block_value() {
    parsed("fn f() -> Word { return { 1 }; }").unwrap_or_else(|e| panic!("refused: {e}"));
}

/// A match whose arm body is another match is nesting too, and must hit
/// the depth limit rather than the stack.
#[test]
fn match_arm_chain_is_depth_limited() {
    let n = 5000;
    let src = format!("fn f() -> Word {{ {}0{} }}", "match a { _ => ".repeat(n), " }".repeat(n));
    let r = std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || parsed(&src).map(|_| ()).map_err(|e| e.message))
        .unwrap()
        .join()
        .unwrap();
    let e = r.expect_err("a 5000-deep match chain was accepted");
    assert!(e.contains("nested too deeply"), "{e}");
}

/// An `else if` chain is a list, not nesting: a long one parses.
#[test]
fn long_else_if_chain_parses() {
    let n = 3000;
    let src =
        format!("fn f() -> Word {{ if a {{ 0 }}{} else {{ 1 }} }}", " else if a { 0 }".repeat(n));
    let r = std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || parsed(&src).map(|_| ()).map_err(|e| e.message))
        .unwrap()
        .join()
        .unwrap();
    r.expect("a 3000-long else-if chain was refused");
}

/// A very long `else if` chain parses and drops on the default test
/// thread: the tree holds the chain as a list, not as nested nodes.
#[test]
fn huge_else_if_chain_parses_and_drops() {
    let src = format!(
        "fn f() -> Word {{ if a {{ 0 }}{} else {{ 1 }} }}",
        " else if a { 0 }".repeat(50_000)
    );
    let m = parsed(&src).expect("a 50000-link else-if chain was refused");
    drop(m);
}

/// R30 (1): the parser caps an expression tree's height, a left-nested
/// chain included, so later passes may recurse on it (detrytus #164).
#[test]
fn deep_chains_are_refused_not_a_crash() {
    let sum = |n: usize| format!("fn f() -> Word {{ {} }}", vec!["1"; n].join(" + "));
    parsed(&sum(900)).unwrap_or_else(|e| panic!("refused: {e}"));
    let e = parsed(&sum(20_000)).unwrap_err();
    assert_eq!(e.message, "expression nested too deeply");
    let calls = format!("fn f() {{ x{} }}", ".m()".repeat(20_000));
    assert_eq!(parsed(&calls).unwrap_err().message, "expression nested too deeply");
    let fields = format!("fn f() {{ x{} }}", ".m".repeat(20_000));
    assert_eq!(parsed(&fields).unwrap_err().message, "expression nested too deeply");
}

/// An array length in a type is an expression too: its height counts, so
/// nesting types in casts cannot slip past the cap (the 8 MB thread must
/// get an error, not abort).
#[test]
fn heights_inside_types_count() {
    let h = std::thread::Builder::new()
        .stack_size(8 * 1024 * 1024)
        .spawn(|| {
            let mut e = String::from("0");
            for _ in 0..50 {
                e = format!("0 as [Word; {e}]{}", " + 1".repeat(990));
            }
            let r = parsed(&format!("fn main() -> Word {{ {e} }}"));
            assert_eq!(r.unwrap_err().message, "expression nested too deeply");
            // The same in a `let`'s type.
            let mut e = String::from("0");
            for _ in 0..50 {
                e = format!("{{ let a: [Word; {e}] = 0; 0{} }}", " + 1".repeat(990));
            }
            // (Block nesting may hit the older depth limit first: an error either way.)
            assert!(parsed(&format!("fn main() -> Word {{ {e} }}")).is_err());
        })
        .unwrap();
    h.join().unwrap();
}
