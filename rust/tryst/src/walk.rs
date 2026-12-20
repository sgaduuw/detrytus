//! Walking a function body's expressions, for the passes that look for
//! one kind of node.

use crate::syntax::*;

/// Calls `f` on every expression of `body`, each before its
/// sub-expressions, in source order, and stops at the first error. It
/// keeps its own stack: expression depth is capped, but a body's
/// statements and an `else if` chain are as long as the source makes
/// them.
pub fn walk_body<E>(body: &Block, f: &mut impl FnMut(&Expr) -> Result<(), E>) -> Result<(), E> {
    let mut work: Vec<&Expr> = Vec::new();
    push_block(&mut work, body);
    while let Some(e) = work.pop() {
        f(e)?;
        children(e, &mut work);
    }
    Ok(())
}

/// Pushes a block's expressions so they pop in source order.
fn push_block<'a>(work: &mut Vec<&'a Expr>, b: &'a Block) {
    if let Some(t) = &b.tail {
        work.push(t);
    }
    for s in b.stmts.iter().rev() {
        match s {
            Stmt::Let { init: Some(e), .. } => work.push(e),
            Stmt::Let { .. } => {}
            Stmt::LetPat { init, .. } => work.push(init),
            Stmt::Expr { expr, .. } => work.push(expr),
        }
    }
}

/// Pushes an expression's sub-expressions so they pop in source order.
fn children<'a>(e: &'a Expr, work: &mut Vec<&'a Expr>) {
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
                push_block(&mut inner, b);
                kids.extend(inner.into_iter().rev());
            }
        }
        ExprKind::WhileLet { scrutinee, body, .. } => {
            kids.push(scrutinee);
            let mut inner = Vec::new();
            push_block(&mut inner, body);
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
                push_block(&mut inner, &l.then);
                parts.extend(inner.into_iter().rev());
            }
            if let Some(b) = otherwise {
                let mut inner = Vec::new();
                push_block(&mut inner, b);
                parts.extend(inner.into_iter().rev());
            }
            kids = parts;
        }
        ExprKind::While { cond, body } => {
            kids.push(cond);
            let mut inner = Vec::new();
            push_block(&mut inner, body);
            kids.extend(inner.into_iter().rev());
        }
        ExprKind::For { iter, body, .. } => {
            kids.push(iter);
            let mut inner = Vec::new();
            push_block(&mut inner, body);
            kids.extend(inner.into_iter().rev());
        }
        ExprKind::Loop { body } | ExprKind::Block(body) | ExprKind::Unsafe(body) => {
            let mut inner = Vec::new();
            push_block(&mut inner, body);
            kids.extend(inner.into_iter().rev());
        }
    }
    work.extend(kids.into_iter().rev());
}
