//! Stage 3's syntax (docs/tryst.md sections 24 and 25): closures,
//! `Fn` bounds and `for inout`, as the parser reads them, and the forms
//! it keeps refusing.

use detrytus_tryst::Error;
use detrytus_tryst::lex::tokens;
use detrytus_tryst::parse::parse;
use detrytus_tryst::syntax::*;

fn parsed(src: &str) -> Module {
    parse(&tokens(src, "t.tst").unwrap(), "t.tst").unwrap_or_else(|e| panic!("refused: {e}\n{src}"))
}

fn refused(src: &str) -> Error {
    match tokens(src, "t.tst").and_then(|t| parse(&t, "t.tst")) {
        Ok(_) => panic!("accepted, but should be refused:\n{src}"),
        Err(e) => e,
    }
}

/// The expression of `let f = EXPR;` in a `main`.
fn let_init(expr: &str) -> Expr {
    let m = parsed(&format!("fn main() {{ let f = {expr}; }}"));
    let Some(Item::Fn(f)) = m.items.into_iter().next() else { panic!("not a fn") };
    match f.body.stmts.into_iter().next() {
        Some(Stmt::Let { init: Some(e), .. }) => e,
        other => panic!("not a let: {other:?}"),
    }
}

fn closure(expr: &str) -> (Vec<ClosureParam>, Expr) {
    match let_init(expr).kind {
        ExprKind::Closure { params, body } => (params, *body),
        other => panic!("not a closure: {other:?}"),
    }
}

fn first_fn(src: &str) -> FnDef {
    match parsed(src).items.into_iter().next() {
        Some(Item::Fn(f)) => f,
        other => panic!("not a fn: {other:?}"),
    }
}

#[test]
fn a_closure_with_an_expression_body() {
    let (params, body) = closure("fn(x) x + 1");
    assert_eq!(params.len(), 1);
    assert_eq!(params[0].name, "x");
    assert_eq!(params[0].mode, None);
    assert!(params[0].ty.is_none());
    assert!(matches!(body.kind, ExprKind::Binary { op: BinOp::Add, .. }), "{body:?}");
    let (params, body) = closure("fn() 7");
    assert!(params.is_empty());
    assert!(matches!(body.kind, ExprKind::Int(7)));
}

#[test]
fn a_closure_with_a_block_body_and_typed_params() {
    let (params, body) = closure("fn(a, b: Word) { let c = a + b; c }");
    assert_eq!(params.len(), 2);
    assert!(params[0].ty.is_none());
    let ty = params[1].ty.as_ref().expect("b is typed");
    assert!(matches!(&ty.kind, TypeKind::Path(p) if p == &["Word"]));
    let ExprKind::Block(b) = body.kind else { panic!("not a block body: {body:?}") };
    assert_eq!(b.stmts.len(), 1);
    assert!(b.tail.is_some());
}

#[test]
fn an_inout_closure_param() {
    let (params, _) = closure("fn(inout x, y) { x = y; }");
    assert_eq!(params[0].mode, Some(Mode::Inout));
    assert_eq!(params[1].mode, None);
    let (params, _) = closure("fn(inout x: Word) { x = 1; }");
    assert_eq!(params[0].mode, Some(Mode::Inout));
    assert!(params[0].ty.is_some());
}

#[test]
fn a_closure_is_an_argument() {
    let m = parsed("fn main() { v.any(fn(d) d == 3); w.for_each_mut(fn(inout d) { d = 0; }); }");
    assert_eq!(m.items.len(), 1);
}

#[test]
fn fn_bounds_in_where_and_inline() {
    let f = first_fn("fn f[F: Fn(Word) -> bool](g: F) {}");
    let b = &f.generics.params[0].fn_bounds;
    assert_eq!(b.len(), 1);
    assert_eq!(b[0].kind, FnKind::Fn);
    assert_eq!(b[0].params.len(), 1);
    assert_eq!(b[0].params[0].0, Mode::Let);
    assert!(b[0].ret.is_some());
    assert!(f.generics.params[0].bounds.is_empty());

    let f = first_fn("fn f[F](g: F) where F: FnMut(inout Word) {}");
    assert_eq!(f.generics.fn_wheres.len(), 1);
    let (_, b) = &f.generics.fn_wheres[0];
    assert_eq!(b.kind, FnKind::FnMut);
    assert_eq!(b.params[0].0, Mode::Inout);
    assert!(b.ret.is_none());

    // A trait bound and an Fn bound together, and FnOnce.
    let f = first_fn("fn f[T: Copy + Fn(), U: FnOnce(Word, Word) -> Word](a: T, b: U) {}");
    assert_eq!(f.generics.params[0].bounds, vec![vec!["Copy".to_string()]]);
    assert_eq!(f.generics.params[0].fn_bounds[0].kind, FnKind::Fn);
    assert_eq!(f.generics.params[1].fn_bounds[0].kind, FnKind::FnOnce);
    assert_eq!(f.generics.params[1].fn_bounds[0].params.len(), 2);
}

#[test]
fn for_inout_parses() {
    let e = let_init("{ for inout d in v { d = 0; } for e in v { } }");
    let ExprKind::Block(b) = e.kind else { panic!() };
    let loops = b
        .stmts
        .iter()
        .filter_map(|s| match s {
            Stmt::Expr { expr, .. } => Some(expr),
            _ => None,
        })
        .chain(b.tail.as_deref());
    let mut modes = Vec::new();
    for e in loops {
        if let ExprKind::For { mode, var, .. } = &e.kind {
            modes.push((var.clone(), *mode));
        }
    }
    assert_eq!(modes, [("d".to_string(), Mode::Inout), ("e".to_string(), Mode::Let)]);
}

#[test]
fn a_fn_pointer_type_is_still_refused() {
    let want = "a function pointer is not supported yet (no stage planned)";
    assert_eq!(refused("fn f(g: fn(Word) -> Word) {}").message, want);
    assert_eq!(refused("struct S { g: fn() }").message, want);
}

#[test]
fn a_fn_bound_outside_a_bound_is_refused() {
    for src in [
        "fn f(g: Fn(Word) -> Word) {}",
        "struct S { g: FnMut(Word) }",
        "fn f() { let x: FnOnce() = 1; }",
    ] {
        let e = refused(src);
        assert!(e.message.contains("are bounds, not types"), "{src}: {e}");
    }
}

#[test]
fn the_bar_form_is_not_a_closure() {
    for src in ["|x| x", "|x: Word| x", "|| 1"] {
        let e = refused(&format!("fn main() {{ let f = {src}; }}"));
        assert!(e.message.contains("a closure is written `fn(x) expr`"), "{src}: {e}");
    }
}

/// Every `rust` example in sections 24 and 25 of docs/tryst.md parses,
/// the ones marked as refusals aside, which are refused by a later pass.
#[test]
fn every_example_in_the_closure_sections_parses() {
    let doc = include_str!("../../../docs/tryst.md");
    let start = doc.find("\n## 24. ").expect("section 24");
    let end = doc.find("\n## 26. ").expect("section 26");
    let mut rest = &doc[start..end];
    let mut count = 0;
    while let Some(open) = rest.find("```rust") {
        let after = &rest[open + "```rust".len()..];
        let line_end = after.find('\n').expect("a fence line");
        let body = &after[line_end + 1..];
        let close = body.find("```").expect("a closed fence");
        let src = &body[..close];
        let toks =
            tokens(src, "tryst.md").unwrap_or_else(|e| panic!("example {count}: {e}\n{src}"));
        parse(&toks, "tryst.md").unwrap_or_else(|e| panic!("example {count}: {e}\n{src}"));
        count += 1;
        rest = &body[close + 3..];
    }
    // The precondition: the sections have examples. A moved count means
    // the doc changed: look at what was added before changing this.
    assert_eq!(count, 8, "the closure sections' examples");
}
