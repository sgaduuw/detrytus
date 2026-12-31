//! Temporaries that own what they hold (docs/tryst.md section 29). A
//! value that needs dropping and is made in the middle of an expression
//! is given a local of the graph's own, so that the move check follows it
//! as it does a `let`'s: a call or a literal that takes it over moves it,
//! and otherwise it goes when the expression it was made for ends, or
//! when something in that expression returns early.

use super::{Bound, Lower, R};
use crate::check::{is_part, is_place};
use crate::flow::{DropPoint, Event, Place, Set, Site, Step, Use, When, other_variants};
use crate::resolve::LocalId;
use crate::syntax::*;
use crate::types::Ty;

/// An expression that has temporaries of its own, while it is lowered.
pub(super) struct Open {
    /// How many scopes were open when it started: those since are inside.
    depth: usize,
    /// The node and the place in it of its `Event::Open`.
    at: Option<(usize, usize)>,
    /// Its temporaries, in the order they are made.
    made: Vec<LocalId>,
}

impl Lower<'_> {
    /// Whether a value of `ty` may have to be dropped here.
    pub(super) fn needs_drop(&self, ty: &Ty) -> bool {
        self.t.needs_drop_in(ty, self.def)
    }

    /// Starts expression `id`, which has temporaries of its own.
    pub(super) fn open(&mut self, id: ExprId) {
        let at = self.cur.map(|n| {
            self.emit(Event::Open((id, When::Open), Vec::new()));
            (n, self.nodes[n].events.len() - 1)
        });
        self.open.push(Open { depth: self.scopes.len(), at, made: Vec::new() });
    }

    /// Ends the innermost open expression, `id`, and its temporaries.
    pub(super) fn close(&mut self, id: ExprId) {
        self.end_temps((id, When::Temps));
        self.shut();
    }

    /// The innermost open expression's temporaries go, on this path.
    pub(super) fn end_temps(&mut self, at: DropPoint) {
        let open = self.open.last().expect("an expression is open");
        self.end(at, open.made.iter().rev().copied().collect());
    }

    /// Counts the innermost open expression's temporaries as gone, on a
    /// path that [`Self::end_temps`] ended them on and that leaves; gives
    /// them for [`Self::put_made`], for the other paths.
    pub(super) fn take_made(&mut self) -> Vec<LocalId> {
        std::mem::take(&mut self.open.last_mut().expect("an expression is open").made)
    }

    pub(super) fn put_made(&mut self, made: Vec<LocalId>) {
        self.open.last_mut().expect("an expression is open").made = made;
    }

    /// The innermost open expression has ended on every path.
    pub(super) fn shut(&mut self) {
        let open = self.open.pop().expect("an expression is open");
        if let Some((n, k)) = open.at
            && let Event::Open(_, made) = &mut self.nodes[n].events[k]
        {
            *made = open.made;
        }
    }

    /// `locals` go out of scope at `at`, in this order.
    pub(super) fn end(&mut self, at: DropPoint, locals: Vec<LocalId>) {
        if self.cur.is_some() && !locals.is_empty() {
            self.emit(Event::End(at, locals));
        }
    }

    /// Control leaves every scope from `depth` in, and every expression
    /// opened from `temps` on: what they own goes, the last made first.
    pub(super) fn leave(&mut self, at: DropPoint, depth: usize, temps: usize) {
        let mut out = Vec::new();
        let mut inside = self.scopes.len();
        for open in self.open[temps..].iter().rev() {
            while inside > open.depth {
                inside -= 1;
                out.extend(self.scopes[inside].iter().rev());
            }
            out.extend(open.made.iter().rev());
        }
        out.extend(self.scopes[depth..inside.max(depth)].iter().rev().flat_map(|s| s.iter().rev()));
        self.end(at, out);
    }

    /// Gives the value of `e`, just made, to a temporary of the innermost
    /// open expression, if it needs dropping.
    pub(super) fn own(&mut self, e: &Expr) -> Option<LocalId> {
        let ty = self.t.types.get(&e.id).filter(|ty| self.needs_drop(ty))?.clone();
        let l = LocalId((self.t.locals.len() + self.temps.len()) as u32);
        self.temps.push((e.id, ty));
        self.open.last_mut().expect("an expression is open").made.push(l);
        let at = (e.id, When::Made);
        self.emit(Event::Set { place: Place::local(l), how: Set::Bind, line: e.line, at });
        Some(l)
    }

    /// Owns argument `e` until the call being lowered takes it.
    pub(super) fn pass(&mut self, e: &Expr) {
        let made = self.own(e);
        self.passed.last_mut().expect("arguments belong to a call").extend(made);
    }

    /// The expression has used `temps` up: a call or a literal has them.
    pub(super) fn take(&mut self, temps: impl IntoIterator<Item = LocalId>, line: usize) {
        for l in temps {
            let how = Use::Move(Site::Temp, None);
            self.emit(Event::Use { place: Place::local(l), how, line });
        }
    }

    /// Where `e`, which is no place, is in a temporary that owns it: the
    /// temporary itself, or a field of one.
    pub(super) fn temp_place(&self, e: &Expr) -> Option<Place> {
        let (base, step) = match &e.kind {
            ExprKind::Field { expr, name } => (expr, Step::Field(name.clone())),
            ExprKind::TupleField { expr, index } => (expr, Step::Field(index.to_string())),
            _ => {
                let n = self.temps.iter().rposition(|(id, _)| *id == e.id)?;
                return Some(Place::local(LocalId((self.t.locals.len() + n) as u32)));
            }
        };
        let mut place = self.temp_place(base)?;
        place.steps.push(step);
        Some(place)
    }

    /// `e`, a field of a temporary, has its value taken: moved out of the
    /// temporary, unless it is `Copy`.
    pub(super) fn part_taken(&mut self, e: &Expr, site: Site) {
        debug_assert!(is_part(e) && !is_place(self.t, e));
        if !self.t.is_copy(self.ty(e), self.def)
            && let Some(place) = self.temp_place(e)
        {
            let how = Use::Move(site, Some((e.id, When::Moved)));
            self.emit(Event::Use { place, how, line: e.line });
        }
    }

    /// Binding `b` takes over a part that the alternatives of `pat` find
    /// at different paths of `from`. Different variants never share a
    /// value, so each part is moved; different fields do, and which of
    /// them was moved would need a flag of its own.
    pub(super) fn take_alternatives(&mut self, from: &Place, b: &Bound, pat: ExprId) -> R<()> {
        let each = |k: usize| b.paths[..k].iter().all(|p| other_variants(p, &b.paths[k]));
        if !(0..b.paths.len()).all(each) {
            let n = &self.t.program.locals[b.local.0 as usize].name;
            return self.err(
                b.line,
                format!(
                    "a name bound in different fields of one value that needs dropping, as `{n}` is, is not supported yet: write an arm for each"
                ),
            );
        }
        for path in &b.paths {
            let mut place = from.clone();
            place.steps.extend(path.iter().cloned());
            let how = Use::Move(Site::Bind, Some((pat, When::Bound)));
            self.emit(Event::Use { place, how, line: b.line });
        }
        Ok(())
    }
}
