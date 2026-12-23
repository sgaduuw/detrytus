//! What an expression keeps while its later parts run (docs/tryst.md
//! section 7, "A place stays borrowed until it is used"). Its parts are
//! worked out left to right, and one that is kept as an address or a view
//! is borrowed from there until the expression uses it.

use super::{Held, Lower, R, Root, Usage};
use crate::check::{constant_index, is_place};
use crate::flow::{Ends, Event, Place, Site, Use, When};
use crate::lower::kept;
use crate::syntax::*;
use crate::types::Ty;

impl Lower<'_> {
    /// Borrows each of `srcs` until its `ends`, held by no local. What a
    /// parameter's value holds is its caller's, and nothing here can reach
    /// it (as in `hold`); a block's own binding ends with the block, which
    /// is refused where the value goes.
    pub(super) fn keep(&mut self, srcs: Vec<Held>, ends: Ends, line: usize) -> Vec<usize> {
        let mut out = Vec::new();
        for h in srcs {
            if h.callers || !self.in_scope(h.place.root) {
                continue;
            }
            let q = self.project(h.place, h.kind, None, true, line);
            self.projs[q].ends = ends;
            out.push(q);
        }
        out
    }

    /// Ends `borrows`: the expression has used what it kept.
    pub(super) fn used(&mut self, borrows: Vec<usize>, line: usize) {
        if !borrows.is_empty() {
            self.emit(Event::Call { borrows, line });
        }
    }

    /// The parts of a literal, each moved or copied in as it is worked
    /// out. A view is kept in it, and so is what a borrow-holding value
    /// holds.
    pub(super) fn parts<'e>(
        &mut self,
        parts: impl Iterator<Item = &'e Expr>,
        line: usize,
    ) -> R<()> {
        let (mut borrows, mut taken) = (Vec::new(), Vec::new());
        for x in parts {
            self.value(x, Site::Literal)?;
            taken.extend(self.own(x));
            let srcs = self.reaches(x)?;
            borrows.extend(self.keep(srcs, Ends::Expr, x.line));
        }
        self.take(taken, line);
        self.used(borrows, line);
        Ok(())
    }

    /// The operands of a comparison, read where they are (sections 8 and
    /// 15): an aggregate on the left is kept while the right one runs.
    pub(super) fn compared(&mut self, lhs: &Expr, rhs: &Expr) -> R<()> {
        let (root, _) = self.scrutinee(lhs)?;
        let srcs = match root {
            _ if !kept(self.ty(lhs)) => Vec::new(),
            Root::Local(place) => vec![Held::shared(place)],
            Root::Temp => self.reaches(lhs)?,
            Root::Static(_) | Root::Deref => Vec::new(),
        };
        let borrows = self.keep(srcs, Ends::Expr, lhs.line);
        self.scrutinee(rhs)?;
        self.used(borrows, lhs.line);
        Ok(())
    }

    /// The index of `base[index]`, or the ends of a range: the path up to
    /// it is kept while they run.
    pub(super) fn indexed(&mut self, base: &Expr, index: &Expr) -> R<()> {
        let ends = match &index.kind {
            ExprKind::Range { lo, hi } => [lo.as_deref(), hi.as_deref()],
            _ => [Some(index), None],
        };
        // A name or a constant changes nothing, and most indexes are one.
        let still =
            |e: &Expr| matches!(e.kind, ExprKind::Path(_)) || constant_index(self.t, e).is_some();
        let mut borrows = Vec::new();
        if !ends.iter().flatten().all(|e| still(e)) {
            let srcs = match self.place_of(base) {
                Root::Local(place) if is_place(self.t, base) => vec![Held::shared(place)],
                _ => self.reaches(base)?,
            };
            borrows = self.keep(srcs, Ends::Expr, base.line);
        }
        for end in ends.into_iter().flatten() {
            self.value(end, Site::Temp)?;
        }
        self.used(borrows, base.line);
        Ok(())
    }

    /// An argument that holds borrows keeps them for the call, as a place
    /// passed to it is kept: nothing else in the call may reach what it
    /// borrows against its kind. `operand` has done so for a place that is
    /// borrowed, and for a view a call returns.
    pub(super) fn argument_holds(&mut self, e: &Expr, moved: bool) -> R<()> {
        let holds = self.t.types.get(&e.id).is_some_and(|ty| self.t.holds_borrow(ty));
        let slice = matches!(self.t.types.get(&e.id), Some(Ty::Slice(_)));
        if !holds || (!moved && (slice || is_place(self.t, e))) {
            return Ok(());
        }
        let srcs = self.reaches(e)?;
        let borrows = self.keep(srcs, Ends::Call, e.line);
        self.calls.last_mut().expect("arguments belong to a call").extend(borrows);
        Ok(())
    }

    /// The value a call of an `FnOnce` value calls (section 24). Its code
    /// runs from the value's own place, so that is borrowed while the
    /// arguments run, and used up only at the call: by `take_called`,
    /// given the place this gives.
    pub(super) fn called_once(&mut self, callee: &Expr) -> R<Option<Place>> {
        if self.t.is_copy(self.ty(callee), self.def) {
            self.operand(callee, Usage::Borrow)?;
            return Ok(None);
        }
        if is_place(self.t, callee)
            && let Root::Local(place) = self.place_of(callee)
        {
            self.operand(callee, Usage::Borrow)?;
            return Ok(Some(place));
        }
        self.operand(callee, Usage::Value(Site::Call))?;
        self.pass(callee);
        Ok(None)
    }

    /// Moves the called value `place` into its call, whose first borrow it
    /// was.
    pub(super) fn take_called(&mut self, place: Place, callee: ExprId, line: usize) {
        let own = self.calls.last_mut().expect("the call is open").remove(0);
        self.used(vec![own], line);
        let how = Use::Move(Site::Call, Some((callee, When::Moved)));
        self.emit(Event::Use { place, how, line });
    }
}
