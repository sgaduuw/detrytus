//! What a body drops, and where (docs/tryst.md section 29), from what the
//! move check knows at each point: the one place that decides it. A value
//! that surely has moved is not dropped, one that surely has not is, and
//! one that may have is dropped behind a flag. A value with a part moved
//! out is dropped by its other parts. Lowering does what is listed here
//! and works out none of its own; it leaves out what needs no dropping at
//! the types of the instance it makes.

use std::collections::{BTreeMap, HashMap};

use super::{Moved, Moves, State};
use crate::check::{Hold, LocalKind, Typed};
use crate::flow::{DropPoint, Event, Place, Set, Step, Use};
use crate::resolve::{Def, LocalId};
use crate::syntax::{ExprId, Mode};
use crate::types::{CaptureMode, ClosureId, Ty};

/// A body: a function's, or a closure's written in it.
pub(crate) type Body = (Def, Option<ClosureId>);

/// What every body drops.
#[derive(Debug, Default)]
pub struct MoveInfo {
    pub(crate) bodies: HashMap<Body, Drops>,
}

/// What one body drops, by the point it does so at.
#[derive(Debug, Default)]
pub(crate) struct Drops {
    pub at: BTreeMap<DropPoint, Vec<DropAct>>,
    /// The parts that have a flag, which is set while the part has no
    /// value: it was moved, or never given one.
    pub flags: Vec<Flag>,
}

#[derive(Debug)]
pub(crate) struct Flag {
    pub of: LocalId,
    steps: Vec<Step>,
    /// The part's type, as the body writes it.
    pub ty: Ty,
}

#[derive(Debug)]
pub(crate) enum DropAct {
    /// Drops the part of `ty` that `steps` lead to from `of`, unless one
    /// of the flags is set, or a variant on the way is not the live one.
    Drop { of: Owner, steps: Vec<Step>, ty: Ty, unless: Vec<usize> },
    /// Sets the flag (`gone`), or clears it.
    Flag { flag: usize, gone: bool },
}

/// What a dropped part belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Owner {
    Local(LocalId),
    /// The temporary that holds this expression's value.
    Temp(ExprId),
    /// The place the assignment at this point stores to.
    Target,
}

impl MoveInfo {
    /// The locals that have a drop flag, each with the function it is in,
    /// for the tests.
    pub fn flagged(&self) -> impl Iterator<Item = (Def, LocalId)> + '_ {
        self.bodies.iter().flat_map(|((def, _), d)| d.flags.iter().map(|f| (*def, f.of)))
    }
}

/// The parts of `ty`, as a pattern or a field names them: a struct's or a
/// tuple's fields, and those of each variant of an enum.
fn parts(t: &Typed, ty: &Ty) -> Vec<(Step, Ty)> {
    match ty {
        Ty::Tuple(ts) => {
            ts.iter().enumerate().map(|(i, x)| (Step::Field(i.to_string()), x.clone())).collect()
        }
        Ty::Adt(id, args) => {
            if let Some(fields) = t.adts.structs.get(id) {
                let tys = t.field_types(fields, args);
                return fields.iter().map(|f| Step::Field(f.name.clone())).zip(tys).collect();
            }
            let variant = |(i, fields): (usize, &Vec<crate::types::Field>)| {
                let steps = fields.iter().map(move |f| Step::Variant(i, f.name.clone()));
                steps.zip(t.field_types(fields, args)).collect::<Vec<_>>()
            };
            t.adts.enums[id].iter().enumerate().flat_map(variant).collect()
        }
        _ => Vec::new(),
    }
}

/// The type of the part `step` leads to. Nothing is moved out of an
/// element or a box, so no path to a moved part has one.
fn part(t: &Typed, ty: &Ty, step: &Step) -> Option<Ty> {
    parts(t, ty).into_iter().find(|(s, _)| s == step).map(|(_, ty)| ty)
}

impl Moves<'_> {
    /// Whether the body drops `l`: it owns its value, which may need it.
    fn owns(&self, l: LocalId) -> bool {
        let Some(local) = self.t.locals.get(l.0 as usize) else { return true };
        let ours = match self.g.closure {
            // What a closure moved in is its body's, which a call of it
            // uses up; the rest of what it captured is its maker's.
            Some(c) => self.t.adts.closures[c.0 as usize]
                .captures
                .iter()
                .find(|k| k.place == l)
                .map(|k| k.mode == CaptureMode::Move),
            None => None,
        };
        let owned = match local.kind {
            LocalKind::Let => !matches!(local.ty, Ty::Slice(_)),
            LocalKind::Param(mode) => mode == Mode::Sink,
            LocalKind::Pattern(h) | LocalKind::For(h) => h == Hold::Owned,
        };
        ours.unwrap_or(owned) && self.needs_drop(&local.ty)
    }

    fn needs_drop(&self, ty: &Ty) -> bool {
        !self.t.is_copy(ty, self.g.def) && self.t.needs_drop(ty)
    }

    /// The type of local `l`, one of the graph's own temporaries included.
    fn ty_of(&self, l: LocalId) -> &Ty {
        let n = l.0 as usize;
        match self.t.locals.get(n) {
            Some(local) => &local.ty,
            None => &self.g.temps[n - self.t.locals.len()].1,
        }
    }

    /// The type on the way to `place`, short of the place itself, that
    /// implements `Drop`: a part cannot be moved out of it, since its own
    /// `drop` would find the part gone.
    pub(super) fn drops_itself(&self, place: &Place) -> Option<Ty> {
        let mut ty = self.ty_of(place.root).clone();
        for step in &place.steps {
            if self.t.drop_impl(&ty).is_some() {
                return Some(ty);
            }
            ty = part(self.t, &ty, step)?;
        }
        None
    }

    /// What `ev` drops, given the state before it.
    pub(super) fn dropped(&self, st: &State, ev: &Event, out: &mut Drops) {
        match ev {
            Event::End(at, locals) => {
                for &l in locals.iter().filter(|&&l| self.owns(l)) {
                    let n = l.0 as usize;
                    let of = match n.checked_sub(self.t.locals.len()) {
                        Some(k) => Owner::Temp(self.g.temps[k].0),
                        None => Owner::Local(l),
                    };
                    self.left(st, *at, of, &Place::local(l), out);
                }
            }
            Event::Set { place, how: Set::Assign, at, .. } => {
                self.left(st, *at, Owner::Target, place, out);
            }
            Event::Old(at, ty) => out.push(
                *at,
                DropAct::Drop {
                    of: Owner::Target,
                    steps: Vec::new(),
                    ty: ty.clone(),
                    unless: Vec::new(),
                },
            ),
            _ => {}
        }
    }

    /// Drops what is left of `place`, which is or belongs to `of`.
    fn left(&self, st: &State, at: DropPoint, of: Owner, place: &Place, out: &mut Drops) {
        let mut ty = self.ty_of(place.root).clone();
        // The place assigned may be an element, or behind a borrow, whose
        // parts are never moved: then only its type is asked.
        for step in &place.steps {
            let next = match (&ty, step) {
                (Ty::Array(e, _) | Ty::Slice(e), Step::Index(_)) => Some((**e).clone()),
                (Ty::Array(e, _) | Ty::Slice(e), Step::Slice) => Some(Ty::Slice(e.clone())),
                (_, Step::Index(_)) => self.t.adts.row(&ty).cloned(),
                (_, Step::Slice) => self.t.adts.row(&ty).map(|e| Ty::Slice(Box::new(e.clone()))),
                (_, Step::Deref) => self.t.adts.boxed(&ty).cloned(),
                _ => part(self.t, &ty, step),
            };
            ty = next.expect("the checker gave the place its type");
        }
        let mut work = vec![(place.clone(), ty)];
        while let Some((p, ty)) = work.pop() {
            if !self.needs_drop(&ty) || st.is_gone(&p) {
                continue;
            }
            let of_root = || st.may_moved.keys().filter(|(l, _)| *l == p.root);
            if of_root().any(|(_, s)| s.len() > p.steps.len() && s.starts_with(&p.steps)) {
                // A part of it may be gone: its parts one by one, the
                // first on top.
                for (step, ty) in parts(self.t, &ty).into_iter().rev() {
                    let mut q = p.clone();
                    q.steps.push(step);
                    work.push((q, ty));
                }
                continue;
            }
            let mut keys: Vec<Moved> =
                of_root().filter(|(_, s)| p.steps.starts_with(s)).cloned().collect();
            let whole = (p.root, Vec::new());
            if !st.must_init.contains(&p.root) && !keys.contains(&whole) {
                keys.push(whole);
            }
            let unless = keys.into_iter().map(|k| self.flag(k, out)).collect();
            let steps = p.steps[place.steps.len() * usize::from(of == Owner::Target)..].to_vec();
            out.push(at, DropAct::Drop { of, steps, ty, unless });
        }
    }

    /// The flag of part `key`, made on first use.
    fn flag(&self, (l, steps): Moved, out: &mut Drops) -> usize {
        if let Some(n) = out.flags.iter().position(|f| f.of == l && f.steps == steps) {
            return n;
        }
        let mut ty = self.ty_of(l).clone();
        for step in &steps {
            ty = part(self.t, &ty, step).expect("a part that was moved");
        }
        out.flags.push(Flag { of: l, steps, ty });
        out.flags.len() - 1
    }

    /// The flags `ev` changes. All are known by then.
    pub(super) fn flags(&self, ev: &Event, out: &mut Drops) {
        let mut set = |at: DropPoint, l: LocalId, gone: &dyn Fn(&[Step]) -> Option<bool>| {
            for flag in 0..out.flags.len() {
                let f = &out.flags[flag];
                if f.of == l
                    && let Some(gone) = gone(&f.steps)
                {
                    // Of two changes at one point only the last counts.
                    let acts = out.at.entry(at).or_default();
                    acts.retain(|a| !matches!(a, DropAct::Flag { flag: g, .. } if *g == flag));
                    acts.push(DropAct::Flag { flag, gone });
                }
            }
        };
        match ev {
            Event::Declare(l, at) => set(*at, *l, &|s| Some(s.is_empty())),
            Event::Open(at, made) => {
                made.iter().for_each(|l| set(*at, *l, &|s| Some(s.is_empty())))
            }
            Event::Set { place, how: Set::Bind | Set::Assign, at, .. } => {
                set(*at, place.root, &|s| s.starts_with(&place.steps).then_some(false));
            }
            Event::Use { place, how: Use::Move(_, at), .. } => match at {
                Some(at) => set(*at, place.root, &|s| (s == place.steps).then_some(true)),
                None => debug_assert!(
                    out.flags.iter().all(|f| f.of != place.root),
                    "a temporary its expression uses up is made on every path to it"
                ),
            },
            _ => {}
        }
    }
}

impl Drops {
    fn push(&mut self, at: DropPoint, act: DropAct) {
        self.at.entry(at).or_default().push(act);
    }
}
