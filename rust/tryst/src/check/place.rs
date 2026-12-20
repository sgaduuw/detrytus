//! Places (docs/tryst.md sections 5 and 7): which expressions are
//! mutable places, and how a place a `match` takes apart is held.

use super::{Checker, Hold, LocalKind, R, Typed};
use crate::resolve::Def;
use crate::syntax::*;
use crate::types::Ty;

/// A place expression: a local or static, a field or element of a place
/// or temporary, or `*p`. The one definition the move and exclusivity
/// checks (crate::flow) and lowering share, so they agree on what has an
/// address.
pub(crate) fn is_place(t: &Typed, e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Path(_) => {
            matches!(t.program.uses.get(&e.id), Some(Def::Local(_) | Def::Static(_)))
        }
        ExprKind::Field { expr, .. }
        | ExprKind::TupleField { expr, .. }
        | ExprKind::Index { expr, .. } => is_place(t, expr),
        ExprKind::Unary { op: UnOp::Deref, .. } => true,
        _ => false,
    }
}

/// An index known at compile time: a literal, a `const`, or the negation
/// of one. Shared as `is_place` is: flow tells elements apart by it, and
/// lowering skips the bounds check for it.
pub(crate) fn constant_index(t: &Typed, e: &Expr) -> Option<i128> {
    match &e.kind {
        ExprKind::Int(v) => Some(*v),
        ExprKind::Char(c) => Some(i128::from(*c)),
        ExprKind::Unary { op: UnOp::Neg, expr } => constant_index(t, expr).map(|v| -v),
        ExprKind::Path(_) => match t.program.uses.get(&e.id) {
            Some(Def::Const(c)) => t.consts.get(c).copied(),
            _ => None,
        },
        _ => None,
    }
}

impl Checker<'_> {
    /// Refuses `e` unless it is a mutable place (section 5).
    pub(super) fn mutable_place(&self, e: &Expr, what: &str) -> R<()> {
        match &e.kind {
            ExprKind::Path(p) => match self.p.uses[&e.id] {
                Def::Local(l) => {
                    let local = self.local(l);
                    if local.mutable {
                        return Ok(());
                    }
                    let n = &self.p.locals[l.0 as usize].name;
                    let hint = match local.kind {
                        LocalKind::Let if matches!(local.ty, Ty::Slice(_)) => {
                            "a slice bound by `let` is read-only".to_string()
                        }
                        LocalKind::Let => format!("declare it `let mut {n}`"),
                        LocalKind::Param(Mode::Sink) => format!("declare it `sink mut {n}`"),
                        LocalKind::Param(_) => format!("take it `inout {n}`"),
                        LocalKind::For => "it is a loop's variable".to_string(),
                        LocalKind::Pattern(_) => {
                            "a pattern binds it from a place that is not `inout`".to_string()
                        }
                    };
                    self.err(
                        e.line,
                        format!("`{n}` is not mutable, so it cannot be {what}: {hint}"),
                    )
                }
                Def::Static(s) => match &self.p.items[s.0].1 {
                    Item::Static(st) if st.mutable => Ok(()),
                    _ => self.err(
                        e.line,
                        format!(
                            "`{}` is an immutable static, so it cannot be {what}",
                            p.join("::")
                        ),
                    ),
                },
                _ => self.err(
                    e.line,
                    format!(
                        "only a mutable place can be {what}, and `{}` is not a place",
                        p.join("::")
                    ),
                ),
            },
            ExprKind::Field { expr, .. } | ExprKind::TupleField { expr, .. } => {
                self.mutable_place(expr, what)
            }
            // A slice of a mutable place is one too: `f(inout a[1..3])`
            // (section 7). Assigning a whole slice is refused by `assign`.
            ExprKind::Index { expr, .. } => self.mutable_place(expr, what),
            ExprKind::Unary { op: UnOp::Deref, expr } => match self.types[&expr.id] {
                Ty::Ptr(true, _) => Ok(()),
                _ => self.err(
                    e.line,
                    format!("a `*const` pointer's target cannot be {what}: use a `*mut`"),
                ),
            },
            _ => self.err(
                e.line,
                format!("only a mutable place can be {what}, and this is not a place"),
            ),
        }
    }

    /// How the place a `match` takes apart is held (section 5). A value
    /// that is not a place is a temporary, owned.
    pub(super) fn hold(&self, e: &Expr) -> Hold {
        match &e.kind {
            ExprKind::Path(_) => match self.p.uses[&e.id] {
                Def::Local(l) => {
                    let local = self.local(l);
                    match local.kind {
                        // A view from an `inout` argument writes through
                        // (section 19).
                        LocalKind::Let if matches!(local.ty, Ty::Slice(_)) && local.mutable => {
                            Hold::Exclusive
                        }
                        LocalKind::Let if matches!(local.ty, Ty::Slice(_)) => Hold::Shared,
                        LocalKind::Let | LocalKind::For | LocalKind::Param(Mode::Sink) => {
                            Hold::Owned
                        }
                        LocalKind::Param(Mode::Let) => Hold::Shared,
                        LocalKind::Param(Mode::Inout) => Hold::Exclusive,
                        LocalKind::Pattern(h) => h,
                    }
                }
                Def::Static(_) => Hold::Shared,
                _ => Hold::Owned,
            },
            ExprKind::Field { expr, .. } | ExprKind::TupleField { expr, .. } => self.hold(expr),
            // Nothing moves out of an element (R33), so an element of an
            // owned array is held shared: Copy parts copy, the rest are
            // read-only projections.
            ExprKind::Index { expr, .. } => match self.hold(expr) {
                Hold::Owned => Hold::Shared,
                h => h,
            },
            ExprKind::Unary { op: UnOp::Deref, expr } => match self.types[&expr.id] {
                Ty::Ptr(true, _) => Hold::Exclusive,
                _ => Hold::Shared,
            },
            _ => Hold::Owned,
        }
    }
}
