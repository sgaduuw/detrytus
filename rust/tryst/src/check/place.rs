//! Places (docs/tryst.md sections 5 and 7): which expressions are
//! mutable places, and how a place a `match` takes apart is held.

use std::collections::HashMap;

use super::{Checker, Hold, LocalKind, R, Typed};
use crate::resolve::Def;
use crate::syntax::*;
use crate::types::Ty;

/// A place expression: a local or static, a field or element of a place
/// or temporary, `*p`, or what a box that is a place holds. The one
/// definition the move and exclusivity checks (crate::flow) and lowering
/// share, so they agree on what has an address.
pub(crate) fn is_place(t: &Typed, e: &Expr) -> bool {
    place_by(&t.program.uses, &|b| t.adts.boxed(&t.types[&b.id]).is_some(), e)
}

/// `is_place`, given what each name stands for and which expressions are
/// boxes.
fn place_by(uses: &HashMap<ExprId, Def>, boxed: &dyn Fn(&Expr) -> bool, e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Path(_) => matches!(uses.get(&e.id), Some(Def::Local(_) | Def::Static(_))),
        ExprKind::Field { expr, .. }
        | ExprKind::TupleField { expr, .. }
        | ExprKind::Index { expr, .. } => place_by(uses, boxed, expr),
        // A pointer's target is there whatever gave the pointer; a box's
        // contents end with the box.
        ExprKind::Unary { op: UnOp::Deref, expr } => !boxed(expr) || place_by(uses, boxed, expr),
        _ => false,
    }
}

/// Whether `e` is a field, an element or a box's contents, of a place or
/// of a temporary.
pub(crate) fn is_part(e: &Expr) -> bool {
    matches!(
        e.kind,
        ExprKind::Field { .. }
            | ExprKind::TupleField { .. }
            | ExprKind::Index { .. }
            | ExprKind::Unary { op: UnOp::Deref, .. }
    )
}

/// Where a value that is no place is.
pub(crate) enum Storage<'e> {
    /// In what this slice views, the last one on the way to it.
    View(&'e Expr),
    /// In the temporary this makes.
    Temp(&'e Expr),
}

/// Shared as `is_place` is: flow has a view of a part of what a slice views
/// last as long as that does, so lowering must not copy the part.
pub(crate) fn storage<'e>(t: &Typed, mut e: &'e Expr) -> Storage<'e> {
    while let ExprKind::Field { expr, .. }
    | ExprKind::TupleField { expr, .. }
    | ExprKind::Index { expr, .. }
    | ExprKind::Unary { op: UnOp::Deref, expr } = &e.kind
    {
        if matches!(t.types[&expr.id], Ty::Slice(_)) {
            return Storage::View(expr);
        }
        e = expr;
    }
    Storage::Temp(e)
}

/// Whether `e` is in memory that outlasts it: it is a place, or a part of
/// what a slice views.
pub(crate) fn is_there(t: &Typed, e: &Expr) -> bool {
    is_place(t, e) || matches!(storage(t, e), Storage::View(_))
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
    /// `is_place`, before there is a `Typed`.
    pub(super) fn is_place(&self, e: &Expr) -> bool {
        place_by(&self.p.uses, &|b| self.is_box(b), e)
    }

    pub(super) fn is_box(&self, e: &Expr) -> bool {
        self.adts.boxed(&self.types[&e.id]).is_some()
    }

    /// `builtin::addr(place)`, or `addr_mut` (`mutable`): a raw pointer to
    /// the place, in `unsafe`, and for `addr_mut` a mutable place (section
    /// 22). A slice is a view of many places, so it has no one address.
    pub(super) fn address_of(
        &mut self,
        shown: &str,
        mutable: bool,
        args: &[Arg],
        line: usize,
    ) -> R<Ty> {
        self.need_unsafe(line, format!("`{shown}`"))?;
        if args.len() != 1 {
            return self
                .err(line, format!("`{shown}` takes 1 argument, but {} are given", args.len()));
        }
        let e = &args[0].expr;
        let ty = self.expr(e, None)?;
        if !self.is_place(e) {
            return self.err(
                e.line,
                format!("`{shown}` takes a place: a local, a static, a field, an element or `*p`"),
            );
        }
        if let Ty::Slice(_) = ty {
            return self.err(
                e.line,
                format!(
                    "`{shown}` cannot take a slice, a view of many places: take an element's, `{shown}(s[0])`"
                ),
            );
        }
        if mutable {
            self.mutable_place(e, &format!("given to `{shown}`"))?;
        }
        Ok(Ty::Ptr(mutable, Box::new(ty)))
    }

    /// Refuses `e` unless it is a mutable place (section 5).
    pub(super) fn mutable_place(&self, e: &Expr, what: &str) -> R<()> {
        match &e.kind {
            ExprKind::Path(p) => match self.p.uses[&e.id] {
                Def::Local(l) => {
                    let local = self.local(l);
                    if local.mutable {
                        return Ok(());
                    }
                    let info = &self.p.locals[l.0 as usize];
                    let n = &info.name;
                    let hint = match local.kind {
                        _ if info.guard => {
                            "a guard only looks at it: do it in the arm".to_string()
                        }
                        LocalKind::Let if matches!(local.ty, Ty::Slice(_)) => {
                            "a slice bound by `let` is read-only".to_string()
                        }
                        LocalKind::Let => format!("declare it `let mut {n}`"),
                        LocalKind::Param(Mode::Sink) => format!("declare it `sink mut {n}`"),
                        LocalKind::Param(_) => format!("take it `inout {n}`"),
                        LocalKind::For(Hold::Owned) => "it is a loop's variable".to_string(),
                        LocalKind::For(_) => {
                            "a `for` binds each element as a `let` borrow: write `for inout`"
                                .to_string()
                        }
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
            // A slice held in a value is a shared view, whatever holds it
            // (section 26): nothing writes through it.
            ExprKind::Field { .. } | ExprKind::TupleField { .. }
                if matches!(self.types[&e.id], Ty::Slice(_)) =>
            {
                self.err(
                    e.line,
                    format!("a slice held in a field is read-only, so it cannot be {what}"),
                )
            }
            ExprKind::Field { expr, .. } | ExprKind::TupleField { expr, .. } => {
                self.mutable_place(expr, what)
            }
            // A slice of a mutable place is one too: `f(inout a[1..3])`
            // (section 7). Assigning a whole slice is refused by `assign`.
            ExprKind::Index { expr, .. } if self.adts.is_string(&self.types[&expr.id]) => self.err(
                e.line,
                format!("a part of a `String` cannot be {what}, so that it stays text: only its methods change it"),
            ),
            ExprKind::Index { expr, .. } => self.mutable_place(expr, what),
            // A box's contents are part of it.
            ExprKind::Unary { op: UnOp::Deref, expr } if self.is_box(expr) => {
                self.mutable_place(expr, what)
            }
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
                        LocalKind::Let | LocalKind::Param(Mode::Sink) => Hold::Owned,
                        LocalKind::For(h) => h,
                        LocalKind::Param(Mode::Let) => Hold::Shared,
                        LocalKind::Param(Mode::Inout) => Hold::Exclusive,
                        LocalKind::Pattern(h) => h,
                    }
                }
                Def::Static(_) => Hold::Shared,
                _ => Hold::Owned,
            },
            // A slice held in a value is a shared view (section 26).
            ExprKind::Field { .. } | ExprKind::TupleField { .. }
                if matches!(self.types.get(&e.id), Some(Ty::Slice(_))) =>
            {
                Hold::Shared
            }
            ExprKind::Field { expr, .. } | ExprKind::TupleField { expr, .. } => self.hold(expr),
            // Nothing moves out of an element (R33), so an element of an
            // owned array is held shared: Copy parts copy, the rest are
            // read-only projections. Nor does anything out of a box. A
            // `String`'s are read and no more.
            ExprKind::Index { expr, .. } if self.adts.is_string(&self.types[&expr.id]) => {
                Hold::Shared
            }
            ExprKind::Index { expr, .. } => within(self.hold(expr)),
            ExprKind::Unary { op: UnOp::Deref, expr } => match self.types[&expr.id] {
                _ if self.is_box(expr) => within(self.hold(expr)),
                Ty::Ptr(true, _) => Hold::Exclusive,
                _ => Hold::Shared,
            },
            _ => Hold::Owned,
        }
    }
}

/// How what is in an array, a `Vec` or a box held as `h` is held: nothing
/// moves out of it.
fn within(h: Hold) -> Hold {
    if h == Hold::Owned { Hold::Shared } else { h }
}
