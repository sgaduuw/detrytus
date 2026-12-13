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

/// Global constraint: an unsupported construct is refused naming it and
/// its stage. `impl<T>` is generics.
#[test]
fn impl_generic_params_name_the_stage() {
    let e = parsed("impl<T> S<T> {}").unwrap_err();
    assert!(e.message.contains("stage 2"), "{e}");
}

/// `return { x }` is a return with a block value (blocks are expressions,
/// section 4).
#[test]
fn return_with_block_value() {
    parsed("fn f() -> Word { return { 1 }; }").unwrap_or_else(|e| panic!("refused: {e}"));
}
