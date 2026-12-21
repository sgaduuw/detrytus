//! Moves and initialisation (docs/tryst.md sections 5 and 8): a forward
//! dataflow over each function's graph (`crate::flow`) of which locals,
//! and which parts of them, may be or surely are assigned and moved. A
//! use of what may be moved or unassigned is an error, as is moving out
//! of a borrow and assigning a `let` without `mut` twice (R33).
//!
//! Public only for the crate's integration tests (tests/), which test it
//! directly; not a stable interface. `compile` is the entry.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use crate::Error;
use crate::check::{Hold, LocalKind, Typed};
use crate::flow::{Cfg, Event, Place, Set, Site, Step, Use, graphs, steps_overlap};
use crate::resolve::LocalId;
use crate::syntax::Mode;
use crate::types::Ty;

/// What the move check tells later stages.
#[derive(Debug, Default)]
pub struct MoveInfo {
    /// Locals whose moved or assigned state differs between paths where
    /// they go out of scope, so stage 2 must keep a drop flag for them.
    pub maybe_moved: HashSet<LocalId>,
}

pub fn check_moves(t: &Typed) -> Result<MoveInfo, Error> {
    let mut info = MoveInfo::default();
    for g in graphs(t)? {
        // A generic body is checked as written, but its drop flags are
        // its instances': one whose argument is Copy needs none.
        let mut generic = MoveInfo::default();
        let into = if t.generic_body(g.def) { &mut generic } else { &mut info };
        Moves { t, g: &g }.run(into)?;
    }
    Ok(info)
}

type Moved = (LocalId, Vec<Step>);

/// What is known at one point: on some path (`may_`) and on every path
/// (`must_`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct State {
    may_init: BTreeSet<LocalId>,
    must_init: BTreeSet<LocalId>,
    /// Each part that may be moved, with the line of a move and whether
    /// it was a call of an `FnOnce` value, which uses the value up.
    may_moved: BTreeMap<Moved, (usize, bool)>,
    must_moved: BTreeSet<Moved>,
}

impl State {
    fn join(&mut self, o: &State) {
        self.may_init.extend(o.may_init.iter().copied());
        self.must_init.retain(|l| o.must_init.contains(l));
        for (k, &m) in &o.may_moved {
            let at = self.may_moved.entry(k.clone()).or_insert(m);
            *at = (*at).min(m);
        }
        self.must_moved.retain(|k| o.must_moved.contains(k));
    }

    fn forget(&mut self, l: LocalId) {
        self.may_moved.retain(|(r, _), _| *r != l);
        self.must_moved.retain(|(r, _)| *r != l);
    }

    /// Clears the moves of `place` and its parts: it has a value again.
    fn refill(&mut self, place: &Place) {
        let inside = |(r, s): &Moved| *r == place.root && s.starts_with(&place.steps);
        self.may_moved.retain(|k, _| !inside(k));
        self.must_moved.retain(|k| !inside(k));
    }
}

/// Collects the first error, and the drop flags, on the last pass.
struct Out<'a> {
    errors: Vec<Error>,
    info: &'a mut MoveInfo,
}

struct Moves<'a> {
    t: &'a Typed,
    g: &'a Cfg,
}

impl Moves<'_> {
    fn run(&self, info: &mut MoveInfo) -> Result<(), Error> {
        let ins = self.fixpoint();
        let mut out = Out { errors: Vec::new(), info };
        for (n, node) in self.g.nodes.iter().enumerate() {
            let mut st = ins[n].clone();
            for ev in &node.events {
                self.static_check(ev, &mut out);
                if let Some(s) = st.as_mut() {
                    self.transfer(s, ev, Some(&mut out));
                }
            }
        }
        // Report the earliest in the source.
        match out.errors.into_iter().min_by_key(|e| e.line) {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    /// The state on entry to each node; `None` where no path reaches. The
    /// states only grow toward the answer, so the loop ends.
    fn fixpoint(&self) -> Vec<Option<State>> {
        let mut ins: Vec<Option<State>> = vec![None; self.g.nodes.len()];
        ins[0] = Some(State::default());
        let mut work = vec![0];
        while let Some(n) = work.pop() {
            let mut st = ins[n].clone().expect("only reached nodes are queued");
            for ev in &self.g.nodes[n].events {
                self.transfer(&mut st, ev, None);
            }
            for &s in &self.g.nodes[n].succs {
                let next = match &ins[s] {
                    Some(old) => {
                        let mut j = old.clone();
                        j.join(&st);
                        j
                    }
                    None => st.clone(),
                };
                if ins[s].as_ref() != Some(&next) {
                    ins[s] = Some(next);
                    work.push(s);
                }
            }
        }
        ins
    }

    fn name(&self, l: LocalId) -> &str {
        &self.t.program.locals[l.0 as usize].name
    }

    fn err(&self, out: &mut Option<&mut Out>, line: usize, message: String) {
        if let Some(o) = out {
            o.errors.push(self.g.error(line, message));
        }
    }

    /// One event's effect on `st`; on the last pass (`out` given), its
    /// errors and drop flags too.
    fn transfer(&self, st: &mut State, ev: &Event, mut out: Option<&mut Out>) {
        match ev {
            Event::Declare(l) => {
                st.may_init.remove(l);
                st.must_init.remove(l);
                st.forget(*l);
            }
            Event::Set { place, how: Set::Bind, .. } => {
                st.may_init.insert(place.root);
                st.must_init.insert(place.root);
                st.forget(place.root);
            }
            Event::Set { place, how: Set::Compound, line } => self.read(st, place, *line, &mut out),
            Event::Set { place, how: Set::Assign, line } => self.assign(st, place, *line, &mut out),
            Event::Use { place, how, line } => {
                self.read(st, place, *line, &mut out);
                if let Use::Move(site) = how {
                    let key = (place.root, place.steps.clone());
                    st.may_moved.entry(key.clone()).or_insert((*line, *site == Site::Call));
                    st.must_moved.insert(key);
                }
            }
            Event::Call { .. } => {}
            Event::End(locals) => {
                if let Some(o) = out {
                    for &l in locals {
                        if self.owns(l) && differs(st, l) {
                            o.info.maybe_moved.insert(l);
                        }
                    }
                }
            }
        }
    }

    /// A read of `place`: it must be assigned on every path, and no part
    /// of it moved on any.
    fn read(&self, st: &State, place: &Place, line: usize, out: &mut Option<&mut Out>) {
        let l = place.root;
        if !st.must_init.contains(&l) {
            let on = if st.may_init.contains(&l) { " on every path" } else { "" };
            self.err(out, line, format!("`{}` is read before it is assigned{on}", self.name(l)));
            return;
        }
        let moved =
            st.may_moved.iter().find(|((r, s), _)| *r == l && steps_overlap(s, &place.steps));
        if let Some(((_, steps), &(at, called))) = moved {
            let used = place.show(self.t);
            let gone = Place { root: l, steps: steps.clone() }.show(self.t);
            let what = if gone == used { "it was".to_string() } else { format!("`{gone}` was") };
            // Section 24: an `FnOnce` value is called once.
            let why = if called { ": it is `FnOnce`, and a call uses it up" } else { "" };
            self.err(out, line, format!("`{used}` is used after {what} moved on line {at}{why}"));
        }
    }

    /// `place = value`.
    fn assign(&self, st: &mut State, place: &Place, line: usize, out: &mut Option<&mut Out>) {
        let l = place.root;
        if place.steps.is_empty() {
            let local = &self.t.locals[l.0 as usize];
            // R33: a `let` without `mut` takes its one value by `=`.
            if local.kind == LocalKind::Let && !local.mutable && st.may_init.contains(&l) {
                let n = self.name(l);
                self.err(
                    out,
                    line,
                    format!("`{n}` is assigned twice: a `let` without `mut` takes one value; declare it `let mut {n}`"),
                );
            }
            st.may_init.insert(l);
            st.must_init.insert(l);
            st.forget(l);
            return;
        }
        if !st.must_init.contains(&l) {
            let n = self.name(l);
            self.err(
                out,
                line,
                format!(
                    "`{}` is assigned before `{n}` is: assign `{n}` whole first",
                    place.show(self.t)
                ),
            );
        } else if let Some(((_, steps), (at, _))) = st.may_moved.iter().find(|((r, s), _)| {
            *r == l && place.steps.starts_with(s) && s.len() < place.steps.len()
        }) {
            let gone = Place { root: l, steps: steps.clone() }.show(self.t);
            self.err(
                out,
                line,
                format!(
                    "`{gone}` was moved on line {at}, so `{}` cannot be assigned: assign `{gone}` whole",
                    place.show(self.t)
                ),
            );
        }
        st.refill(place);
    }

    /// What may never move, whatever the path: a borrow.
    fn static_check(&self, ev: &Event, out: &mut Out) {
        let Event::Use { place, how: Use::Move(site), line } = ev else { return };
        let l = place.root;
        let local = &self.t.locals[l.0 as usize];
        let n = self.name(l);
        let message = match local.kind {
            LocalKind::Param(Mode::Let | Mode::Inout) => {
                let what = if place.steps.is_empty() {
                    "it cannot be moved".to_string()
                } else {
                    format!("`{}` cannot be moved out of it", place.show(self.t))
                };
                // A slice is never a `sink` parameter (R18).
                let hint = if matches!(local.ty, Ty::Slice(_)) {
                    "match on it, or pass it to a `let` parameter"
                } else {
                    "take the parameter `sink`, or match on it"
                };
                format!("`{n}` is borrowed, so {what}: {hint}")
            }
            _ if !is_projection(&local.kind, &local.ty) => return,
            _ if site.escapes() => {
                format!("`{n}` is a borrow, and a borrow cannot outlive its block")
            }
            _ => format!(
                "`{n}` is a borrow, so it cannot be moved: pass it to a `let` parameter, or match on it"
            ),
        };
        out.errors.push(self.g.error(*line, message));
    }

    /// Whether `l` owns its value, which stage 2 drops: not a borrow, and
    /// not `Copy`.
    fn owns(&self, l: LocalId) -> bool {
        let local = &self.t.locals[l.0 as usize];
        !self.t.is_copy(&local.ty, self.g.def)
            && !matches!(local.kind, LocalKind::Param(Mode::Let | Mode::Inout))
            && !is_projection(&local.kind, &local.ty)
    }
}

/// A binding that borrows: a slice bound by `let`, a pattern's binding
/// from a borrowed place (section 7), or a `for`'s of a slice's element
/// (section 25).
fn is_projection(kind: &LocalKind, ty: &Ty) -> bool {
    match kind {
        LocalKind::Let => matches!(ty, Ty::Slice(_)),
        LocalKind::Pattern(h) | LocalKind::For(h) => *h != Hold::Owned,
        _ => false,
    }
}

/// Whether `l`'s state differs between the paths that reach here.
fn differs(st: &State, l: LocalId) -> bool {
    (st.may_init.contains(&l) && !st.must_init.contains(&l))
        || st.may_moved.keys().any(|k| k.0 == l && !st.must_moved.contains(k))
}
