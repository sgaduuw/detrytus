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
            // The last pushed is the first met: the value, then its `else`.
            Stmt::LetPat { init, otherwise, .. } => {
                work.extend(otherwise.as_deref());
                work.push(init);
            }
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
            kids.extend(arms.iter().flat_map(|a| a.guard.iter().chain([&a.body])));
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

/// Calls `f` on every expression of `body`, each before its
/// sub-expressions, for a pass that rewrites them (`strip`). What `f`
/// leaves is walked, not what it found. Its own stack, as `walk_body`'s.
pub(crate) fn walk_body_mut(body: &mut Block, f: &mut impl FnMut(&mut Expr)) {
    let mut work: Vec<&mut Expr> = Vec::new();
    push_block_mut(&mut work, body);
    while let Some(e) = work.pop() {
        f(e);
        children_mut(e, &mut work);
    }
}

fn push_block_mut<'a>(work: &mut Vec<&'a mut Expr>, b: &'a mut Block) {
    work.extend(b.tail.as_deref_mut());
    for s in &mut b.stmts {
        match s {
            Stmt::Let { init, .. } => work.extend(init.as_mut()),
            Stmt::LetPat { init, otherwise, .. } => {
                work.extend(otherwise.as_deref_mut());
                work.push(init);
            }
            Stmt::Expr { expr, .. } => work.push(expr),
        }
    }
}

/// `children` for `walk_body_mut`, in no particular order: a rewrite
/// does not depend on it. Every kind is named, so a new one is a compile
/// error here until it is walked.
fn children_mut<'a>(e: &'a mut Expr, work: &mut Vec<&'a mut Expr>) {
    match &mut e.kind {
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
        ExprKind::Closure { body: expr, .. }
        | ExprKind::Unary { expr, .. }
        | ExprKind::Cast { expr, .. }
        | ExprKind::Field { expr, .. }
        | ExprKind::TupleField { expr, .. }
        | ExprKind::Try(expr) => work.push(expr),
        ExprKind::Tuple(items) | ExprKind::Array(items) => work.extend(items),
        ExprKind::IfLet { scrutinee, then, otherwise, .. } => {
            work.push(scrutinee);
            push_block_mut(work, then);
            if let Some(b) = otherwise {
                push_block_mut(work, b);
            }
        }
        ExprKind::WhileLet { scrutinee: cond, body, .. }
        | ExprKind::While { cond, body }
        | ExprKind::For { iter: cond, body, .. } => {
            work.push(cond);
            push_block_mut(work, body);
        }
        ExprKind::Binary { lhs: a, rhs: b, .. }
        | ExprKind::Assign { target: a, value: b, .. }
        | ExprKind::Index { expr: a, index: b }
        | ExprKind::Repeat { elem: a, count: b } => work.extend([&mut **a, &mut **b]),
        ExprKind::Call { callee: head, args } | ExprKind::MethodCall { recv: head, args, .. } => {
            work.push(head);
            work.extend(args.iter_mut().map(|a| &mut a.expr));
        }
        ExprKind::Range { lo, hi } => work.extend(lo.iter_mut().chain(hi).map(|x| &mut **x)),
        ExprKind::StructLit { fields, .. } => work.extend(fields.iter_mut().map(|f| &mut f.value)),
        ExprKind::Return(v) => work.extend(v.as_deref_mut()),
        ExprKind::Match { scrutinee, arms } => {
            work.push(scrutinee);
            work.extend(arms.iter_mut().flat_map(|a| a.guard.iter_mut().chain([&mut a.body])));
        }
        ExprKind::If { links, otherwise } => {
            for l in links {
                work.push(&mut l.cond);
                push_block_mut(work, &mut l.then);
            }
            if let Some(b) = otherwise {
                push_block_mut(work, b);
            }
        }
        ExprKind::Loop { body } | ExprKind::Block(body) | ExprKind::Unsafe(body) => {
            push_block_mut(work, body);
        }
    }
}
