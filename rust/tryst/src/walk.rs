//! Walking a function body's expressions, for the passes that look for
//! one kind of node.

use crate::syntax::*;

/// Calls `f` on every expression of `body`, each before its
/// sub-expressions, in source order, and stops at the first error. It
/// keeps its own stack: expression depth is capped, but a body's
/// statements and an `else if` chain are as long as the source makes
/// them.
pub fn walk_body<'a, E>(
    body: &'a Block,
    f: &mut impl FnMut(&'a Expr) -> Result<(), E>,
) -> Result<(), E> {
    walk_with_lets(body, f, &mut Vec::new())
}

/// `walk_body` over one expression: a closure's body.
pub fn walk_expr<'a, E>(
    e: &'a Expr,
    f: &mut impl FnMut(&'a Expr) -> Result<(), E>,
) -> Result<(), E> {
    let mut work: Vec<&'a Expr> = vec![e];
    let mut lets = Vec::new();
    while let Some(e) = work.pop() {
        f(e)?;
        children(e, &mut work, &mut lets);
    }
    Ok(())
}

/// `walk_body`, which also gives the ids of the `let` statements of
/// `body` and of every block in it, in `lets`: a `let` without a value
/// has no expression to visit.
pub fn walk_with_lets<'a, E>(
    body: &'a Block,
    f: &mut impl FnMut(&'a Expr) -> Result<(), E>,
    lets: &mut Vec<ExprId>,
) -> Result<(), E> {
    let mut work: Vec<&'a Expr> = Vec::new();
    push_block(&mut work, body, lets);
    while let Some(e) = work.pop() {
        f(e)?;
        children(e, &mut work, lets);
    }
    Ok(())
}

/// Pushes a block's expressions so they pop in source order.
fn push_block<'a>(work: &mut Vec<&'a Expr>, b: &'a Block, lets: &mut Vec<ExprId>) {
    if let Some(t) = &b.tail {
        work.push(t);
    }
    for s in b.stmts.iter().rev() {
        if let Stmt::Let { id, .. } = s {
            lets.push(*id);
        }
        match s {
            Stmt::Let { init: Some(e), .. } => work.push(e),
            Stmt::Let { .. } => {}
            Stmt::LetPat { init, .. } => work.push(init),
            Stmt::Expr { expr, .. } => work.push(expr),
        }
    }
}

/// Pushes an expression's sub-expressions so they pop in source order.
fn children<'a>(e: &'a Expr, work: &mut Vec<&'a Expr>, lets: &mut Vec<ExprId>) {
    let mut kids: Vec<&'a Expr> = Vec::new();
    match &e.kind {
        ExprKind::Unit
        | ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Str(_)
        | ExprKind::Char(_)
        | ExprKind::Bool(_)
        | ExprKind::Path(_)
        | ExprKind::GenericPath { .. }
        | ExprKind::Break
        | ExprKind::Continue => {}
        ExprKind::Closure { body, .. } => kids.push(body),
        ExprKind::Unary { expr, .. }
        | ExprKind::Cast { expr, .. }
        | ExprKind::Field { expr, .. }
        | ExprKind::TupleField { expr, .. } => kids.push(expr),
        ExprKind::Try(expr) => kids.push(expr),
        ExprKind::Tuple(items) => kids.extend(items),
        ExprKind::IfLet { scrutinee, then, otherwise, .. } => {
            kids.push(scrutinee);
            for b in std::iter::once(then).chain(otherwise) {
                let mut inner = Vec::new();
                push_block(&mut inner, b, lets);
                kids.extend(inner.into_iter().rev());
            }
        }
        ExprKind::WhileLet { scrutinee, body, .. } => {
            kids.push(scrutinee);
            let mut inner = Vec::new();
            push_block(&mut inner, body, lets);
            kids.extend(inner.into_iter().rev());
        }
        ExprKind::Binary { lhs, rhs, .. } => kids.extend([&**lhs, &**rhs]),
        ExprKind::Assign { target, value, .. } => kids.extend([&**target, &**value]),
        ExprKind::Call { callee, args } => {
            kids.push(callee);
            kids.extend(args.iter().map(|a| &a.expr));
        }
        ExprKind::MethodCall { recv, args, .. } => {
            kids.push(recv);
            kids.extend(args.iter().map(|a| &a.expr));
        }
        ExprKind::Index { expr, index } => kids.extend([&**expr, &**index]),
        ExprKind::Range { lo, hi } => kids.extend(lo.iter().chain(hi).map(|x| &**x)),
        ExprKind::StructLit { fields, .. } => kids.extend(fields.iter().map(|f| &f.value)),
        ExprKind::Array(items) => kids.extend(items),
        ExprKind::Repeat { elem, count } => kids.extend([&**elem, &**count]),
        ExprKind::Return(v) => kids.extend(v.iter().map(|x| &**x)),
        ExprKind::Match { scrutinee, arms } => {
            kids.push(scrutinee);
            kids.extend(arms.iter().map(|a| &a.body));
        }
        ExprKind::If { links, otherwise } => {
            // Blocks are walked in place: a block's expressions go onto
            // a scratch stack, then are put back in source order.
            let mut parts: Vec<&'a Expr> = Vec::new();
            for l in links {
                parts.push(&l.cond);
                let mut inner = Vec::new();
                push_block(&mut inner, &l.then, lets);
                parts.extend(inner.into_iter().rev());
            }
            if let Some(b) = otherwise {
                let mut inner = Vec::new();
                push_block(&mut inner, b, lets);
                parts.extend(inner.into_iter().rev());
            }
            kids = parts;
        }
        ExprKind::While { cond, body } => {
            kids.push(cond);
            let mut inner = Vec::new();
            push_block(&mut inner, body, lets);
            kids.extend(inner.into_iter().rev());
        }
        ExprKind::For { iter, body, .. } => {
            kids.push(iter);
            let mut inner = Vec::new();
            push_block(&mut inner, body, lets);
            kids.extend(inner.into_iter().rev());
        }
        ExprKind::Loop { body } | ExprKind::Block(body) | ExprKind::Unsafe(body) => {
            let mut inner = Vec::new();
            push_block(&mut inner, body, lets);
            kids.extend(inner.into_iter().rev());
        }
    }
    work.extend(kids.into_iter().rev());
}

/// The blocks `e` holds itself, not through a sub-expression: an `if`'s,
/// a loop's, a block's.
pub fn inner_blocks(e: &Expr) -> Vec<&Block> {
    match &e.kind {
        ExprKind::If { links, otherwise } => {
            links.iter().map(|l| &l.then).chain(otherwise.iter()).collect()
        }
        ExprKind::IfLet { then, otherwise, .. } => std::iter::once(then).chain(otherwise).collect(),
        ExprKind::WhileLet { body, .. }
        | ExprKind::While { body, .. }
        | ExprKind::For { body, .. }
        | ExprKind::Loop { body }
        | ExprKind::Block(body)
        | ExprKind::Unsafe(body) => vec![body],
        _ => Vec::new(),
    }
}
