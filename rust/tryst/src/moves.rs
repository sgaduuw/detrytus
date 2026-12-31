//! Moves and initialisation (docs/tryst.md sections 5 and 8): a forward
//! dataflow over each function's graph (`crate::flow`) of which locals,
//! and which parts of them, may be or surely are assigned and moved. A
//! use of what may be moved or unassigned is an error, as is moving out
//! of a borrow and assigning a `let` without `mut` twice (R33). From the
//! same states `drops` lists what each body drops (section 29).
//!
//! Public only for the crate's integration tests (tests/), which test it
//! directly; not a stable interface. `compile` is the entry.

mod drops;

pub use drops::MoveInfo;
pub(crate) use drops::{DropAct, Drops, Owner};

use std::collections::{BTreeMap, BTreeSet};

use crate::Error;
use crate::check::{Hold, LocalKind, Typed};
use crate::flow::{Cfg, Event, Place, Set, Site, Step, Use, graphs, other_variants, steps_overlap};
use crate::resolve::LocalId;
use crate::syntax::Mode;
use crate::types::{self, Ty};

pub fn check_moves(t: &Typed) -> Result<MoveInfo, Error> {
    let mut info = MoveInfo::default();
    for g in graphs(t)? {
        let drops = Moves { t, g: &g }.run()?;
        info.bodies.insert((g.def, g.closure), drops);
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
    /// The parts that surely have no value; a local that is not yet
    /// assigned on any path has none either, and is not listed.
    gone: BTreeSet<Moved>,
}

impl State {
    /// Whether `place` surely has no value: its local has none, or it or
    /// what holds it was moved.
    fn is_gone(&self, place: &Place) -> bool {
        let l = place.root;
        !self.may_init.contains(&l)
            || self.gone.iter().any(|(r, s)| *r == l && place.steps.starts_with(s))
    }

    fn join(&mut self, o: &State) {
        // Gone after both: what either lists and the other has gone too.
        let both = |a: &State, b: &State| {
            let gone = |k: &&Moved| b.is_gone(&Place { root: k.0, steps: k.1.clone() });
            a.gone.iter().filter(gone).cloned().collect::<Vec<_>>()
        };
        let mut gone = both(self, o);
        gone.extend(both(o, self));
        self.gone = gone.into_iter().collect();
        self.may_init.extend(o.may_init.iter().copied());
        self.must_init.retain(|l| o.must_init.contains(l));
        for (k, &m) in &o.may_moved {
            let at = self.may_moved.entry(k.clone()).or_insert(m);
            *at = (*at).min(m);
        }
    }

    /// `l` comes into scope, with no value.
    fn declare(&mut self, l: LocalId) {
        self.may_init.remove(&l);
        self.must_init.remove(&l);
        self.forget(l);
    }

    fn forget(&mut self, l: LocalId) {
        self.may_moved.retain(|(r, _), _| *r != l);
        self.gone.retain(|(r, _)| *r != l);
    }

    /// Clears the moves of `place` and its parts: it has a value again.
    fn refill(&mut self, place: &Place) {
        let inside = |(r, s): &Moved| *r == place.root && s.starts_with(&place.steps);
        self.may_moved.retain(|k, _| !inside(k));
        self.gone.retain(|k| !inside(k));
    }
}

struct Moves<'a> {
    t: &'a Typed,
    g: &'a Cfg,
}

impl Moves<'_> {
    fn run(&self) -> Result<Drops, Error> {
        let ins = self.fixpoint();
        let (mut errors, mut drops) = (Vec::new(), Drops::default());
        for (n, node) in self.g.nodes.iter().enumerate() {
            let mut st = ins[n].clone();
            for ev in &node.events {
                self.static_check(ev, &mut errors);
                if let Some(s) = st.as_mut() {
                    self.dropped(s, ev, &mut drops);
                    self.transfer(s, ev, Some(&mut errors));
                }
            }
        }
        // Report the earliest in the source.
        if let Some(e) = errors.into_iter().min_by_key(|e| e.line) {
            return Err(e);
        }
        // Which parts have a flag is known only now.
        for (node, _) in self.g.nodes.iter().zip(&ins).filter(|(_, st)| st.is_some()) {
            node.events.iter().for_each(|ev| self.flags(ev, &mut drops));
        }
        Ok(drops)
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

    fn err(&self, out: &mut Option<&mut Vec<Error>>, line: usize, message: String) {
        if let Some(o) = out {
            o.push(self.g.error(line, message));
        }
    }

    /// One event's effect on `st`; on the last pass (`out` given), its
    /// errors too.
    fn transfer(&self, st: &mut State, ev: &Event, mut out: Option<&mut Vec<Error>>) {
        match ev {
            Event::Declare(l, _) => st.declare(*l),
            Event::Open(_, made) => made.iter().for_each(|l| st.declare(*l)),
            Event::Set { place, how: Set::Bind, .. } => {
                st.may_init.insert(place.root);
                st.must_init.insert(place.root);
                st.forget(place.root);
            }
            Event::Set { place, how: Set::Compound, line, .. } => {
                self.read(st, place, *line, &mut out)
            }
            Event::Set { place, how: Set::Assign, line, .. } => {
                self.assign(st, place, *line, &mut out)
            }
            // Read where the view was made, not here.
            Event::Use { how: Use::Borrow(p), .. } if self.g.projs[*p].again => {}
            Event::Use { place, how, line } => {
                self.read(st, place, *line, &mut out);
                if let Use::Move(site, _) = how {
                    let key = (place.root, place.steps.clone());
                    st.may_moved.entry(key.clone()).or_insert((*line, *site == Site::Call));
                    st.gone.insert(key);
                }
            }
            Event::Call { .. } | Event::Old(..) | Event::End(..) => {}
        }
    }

    /// A read of `place`: it must be assigned on every path, and no part
    /// of it moved on any.
    fn read(&self, st: &State, place: &Place, line: usize, out: &mut Option<&mut Vec<Error>>) {
        let l = place.root;
        if !st.must_init.contains(&l) {
            let on = if st.may_init.contains(&l) { " on every path" } else { "" };
            self.err(out, line, format!("`{}` is read before it is assigned{on}", self.name(l)));
            return;
        }
        let moved = st.may_moved.iter().find(|((r, s), _)| {
            *r == l && steps_overlap(s, &place.steps) && !other_variants(s, &place.steps)
        });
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
    fn assign(
        &self,
        st: &mut State,
        place: &Place,
        line: usize,
        out: &mut Option<&mut Vec<Error>>,
    ) {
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
    fn static_check(&self, ev: &Event, out: &mut Vec<Error>) {
        let Event::Use { place, how: Use::Move(site, _), line } = ev else { return };
        if let Some(message) = self.borrowed(place, *site).or_else(|| {
            let ty = types::name(&self.drops_itself(place)?, &self.t.program);
            Some(format!(
                "`{ty}` implements `Drop`, so no part of it can be moved out: its `drop` would find the part gone"
            ))
        }) {
            out.push(self.g.error(*line, message));
        }
    }

    /// Why `place` cannot move to `site`, if it is borrowed.
    fn borrowed(&self, place: &Place, site: Site) -> Option<String> {
        let l = place.root;
        // A temporary of the graph's is no borrow.
        let local = self.t.locals.get(l.0 as usize)?;
        let n = self.name(l);
        Some(match local.kind {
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
            _ if !is_projection(&local.kind, &local.ty) => return None,
            _ if self.t.program.locals[l.0 as usize].guard => {
                format!("`{n}` cannot be moved: a guard only looks at it, so do it in the arm")
            }
            _ if site.escapes() => {
                format!("`{n}` is a borrow, and a borrow cannot outlive its block")
            }
            _ => format!(
                "`{n}` is a borrow, so it cannot be moved: pass it to a `let` parameter, or match on it"
            ),
        })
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
