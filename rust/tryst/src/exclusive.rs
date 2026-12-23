//! Exclusivity (docs/tryst.md section 7): while a borrow is live, nothing
//! else may reach its place in a way the borrow forbids. A borrow is a
//! projection held in a local, live from where it is made to its last
//! use on any path (a backward liveness over the graph, so a use in a
//! loop's next round counts), a part of an expression that is kept while
//! later ones run, a call's argument most of all, live until it is used, or
//! one a borrow-holding value keeps (section 26), live while the value
//! is, from where the value takes it (a forward pass over the graph:
//! made on some path to the point).
//! An exclusive borrow forbids any other access to its place; a shared
//! one forbids writes, moves and exclusive borrows.
//!
//! Public only for the crate's integration tests (tests/), which test it
//! directly; not a stable interface. `compile` is the entry.

use std::collections::{BTreeSet, HashMap};

use crate::Error;
use crate::check::Typed;
use crate::flow::{Cfg, Ends, Event, Place, ProjKind, Set, Step, Use, graphs};
use crate::resolve::LocalId;

pub fn check_exclusive(t: &Typed) -> Result<(), Error> {
    for g in graphs(t)? {
        Exclusive::new(t, &g).run()?;
    }
    Ok(())
}

/// How an event reaches a place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Access {
    Read,
    Write,
    Move,
    /// An `inout` argument, or an `inout self` receiver at the call.
    Inout,
    /// A binding made by matching an `inout` place.
    Bind,
}

type Live = BTreeSet<usize>;

struct Exclusive<'a> {
    t: &'a Typed,
    g: &'a Cfg,
    /// Each projection's place followed back through the projections it
    /// was made from, so it starts at a local that is not one.
    resolved: Vec<Place>,
    /// The projection each projection local holds.
    of_local: HashMap<LocalId, usize>,
    /// The borrows each borrow-holding local keeps (section 26).
    held_of: HashMap<LocalId, Vec<usize>>,
}

impl<'a> Exclusive<'a> {
    fn new(t: &'a Typed, g: &'a Cfg) -> Self {
        let of_local: HashMap<LocalId, usize> = g
            .projs
            .iter()
            .enumerate()
            .filter(|(_, p)| !p.held)
            .filter_map(|(n, p)| p.local.map(|l| (l, n)))
            .collect();
        let mut held_of: HashMap<LocalId, Vec<usize>> = HashMap::new();
        for (n, p) in g.projs.iter().enumerate().filter(|(_, p)| p.held) {
            held_of.entry(p.local.expect("a held borrow has its local")).or_default().push(n);
        }
        let mut x = Exclusive { t, g, resolved: Vec::new(), of_local, held_of };
        // A projection is made after the ones it is made from, so they are
        // resolved first.
        for p in &g.projs {
            let r = x.resolve(&p.place);
            x.resolved.push(r);
        }
        x
    }

    /// `place` as a place of a local that is not a projection: a place
    /// written from a projection continues from that projection's place.
    fn resolve(&self, place: &Place) -> Place {
        let Some(&q) = self.of_local.get(&place.root) else { return place.clone() };
        let mut r = self.resolved[q].clone();
        // A binding cut short by an or-pattern stands for a part of its
        // place it does not name: whatever is reached through it is taken
        // to be all of that place.
        if self.g.projs[q].cut {
            return r;
        }
        let mut rest = place.steps.as_slice();
        // `v[k]` and `v[i..j]` on a slice `v = a[..]` stay at the slice's
        // level of `a`: the slice step already covers them.
        if r.steps.last() == Some(&Step::Slice)
            && let Some(Step::Index(_) | Step::Slice) = rest.first()
        {
            rest = &rest[1..];
        }
        r.steps.extend(rest.iter().cloned());
        r
    }

    /// The projections a place written from `root` reaches through:
    /// `root`'s own, and those it was made from.
    fn chain(&self, root: LocalId) -> BTreeSet<usize> {
        let mut out = BTreeSet::new();
        let mut at = root;
        while let Some(&q) = self.of_local.get(&at) {
            if !out.insert(q) {
                break;
            }
            at = self.g.projs[q].place.root;
        }
        out
    }

    /// The borrows kept by the borrow-holding values a place written
    /// from `root` reaches: `root`'s own, and those of what it views or
    /// holds, in turn. A use of the place keeps them live, as a use of a
    /// projection keeps its own.
    fn held_reach(&self, root: LocalId) -> BTreeSet<usize> {
        let mut out = BTreeSet::new();
        // Most functions hold no borrow in a value: skip the walk.
        if self.held_of.is_empty() {
            return out;
        }
        let mut seen = BTreeSet::from([root]);
        let mut work = vec![root];
        while let Some(at) = work.pop() {
            let viewed = self.of_local.get(&at).map(|&q| self.g.projs[q].place.root);
            let held = self.held_of.get(&at).into_iter().flatten().copied();
            let mut next: Vec<LocalId> = viewed.into_iter().collect();
            for q in held {
                out.insert(q);
                next.push(self.g.projs[q].place.root);
            }
            work.extend(next.into_iter().filter(|l| seen.insert(*l)));
        }
        out
    }

    /// The projections an event uses and the one it makes.
    fn gen_kill(&self, ev: &Event) -> (Vec<usize>, Option<usize>) {
        let of = |p: &Place| self.of_local.get(&p.root).copied();
        match ev {
            Event::Use { place, how, .. } => {
                let made = match how {
                    Use::Borrow(q) => Some(*q),
                    _ => None,
                };
                let mut used: Vec<usize> = of(place).into_iter().collect();
                used.extend(self.held_reach(place.root));
                (used, made)
            }
            Event::Set { place, how: Set::Assign | Set::Compound, .. } => {
                (of(place).into_iter().collect(), None)
            }
            // A call's borrow of a borrow-holding value keeps what it
            // holds borrowed to the call.
            Event::Call { borrows, .. } => {
                let mut used = borrows.clone();
                for &b in borrows {
                    used.extend(self.held_reach(self.g.projs[b].place.root));
                }
                (used, None)
            }
            Event::Set { how: Set::Bind, .. }
            | Event::Declare(..)
            | Event::Open(..)
            | Event::Old(..)
            | Event::End(..) => (Vec::new(), None),
        }
    }

    fn back(&self, live: &mut Live, ev: &Event) {
        let (used, made) = self.gen_kill(ev);
        if let Some(m) = made {
            live.remove(&m);
        }
        live.extend(used);
    }

    /// The projections live on leaving each node.
    fn liveness(&self) -> Vec<Live> {
        let n = self.g.nodes.len();
        let mut live_in: Vec<Live> = vec![Live::new(); n];
        let mut live_out: Vec<Live> = vec![Live::new(); n];
        let mut changed = true;
        while changed {
            changed = false;
            for b in (0..n).rev() {
                let out: Live = self.g.nodes[b]
                    .succs
                    .iter()
                    .flat_map(|&s| live_in[s].iter().copied())
                    .collect();
                let mut live = out.clone();
                for ev in self.g.nodes[b].events.iter().rev() {
                    self.back(&mut live, ev);
                }
                if live != live_in[b] || out != live_out[b] {
                    live_in[b] = live;
                    live_out[b] = out;
                    changed = true;
                }
            }
        }
        live_out
    }

    /// The held borrow `ev` makes, if it makes one.
    fn holds(&self, ev: &Event) -> Option<usize> {
        match ev {
            Event::Use { how: Use::Borrow(q), .. } if self.g.projs[*q].held => Some(*q),
            _ => None,
        }
    }

    /// The held borrows made on some path to the start of each node. A
    /// use of a borrow-holding local keeps all it ever holds live, even a
    /// use before it takes one: a held borrow clashes only once it is
    /// made.
    fn made(&self) -> Vec<Live> {
        let n = self.g.nodes.len();
        let mut made_in: Vec<Live> = vec![Live::new(); n];
        if self.held_of.is_empty() {
            return made_in;
        }
        let mut changed = true;
        while changed {
            changed = false;
            for b in 0..n {
                let mut made = made_in[b].clone();
                made.extend(self.g.nodes[b].events.iter().filter_map(|ev| self.holds(ev)));
                for &s in &self.g.nodes[b].succs {
                    let before = made_in[s].len();
                    made_in[s].extend(made.iter().copied());
                    changed |= made_in[s].len() != before;
                }
            }
        }
        made_in
    }

    fn run(&self) -> Result<(), Error> {
        let live_out = self.liveness();
        let made_in = self.made();
        let mut errors: Vec<(usize, usize, usize, Error)> = Vec::new();
        for b in self.g.reachable() {
            let events = &self.g.nodes[b].events;
            // The held borrows made by the end of each event.
            let mut made = made_in[b].clone();
            let made_after: Vec<Live> = events
                .iter()
                .map(|ev| {
                    made.extend(self.holds(ev));
                    made.clone()
                })
                .collect();
            let mut live = live_out[b].clone();
            for (i, ev) in events.iter().enumerate().rev() {
                let held = |p: &usize| !self.g.projs[*p].held || made_after[i].contains(p);
                let clashing: Live = live.iter().copied().filter(held).collect();
                if let Some(e) = self.check(ev, &clashing) {
                    errors.push((e.line, b, i, e));
                }
                self.back(&mut live, ev);
            }
        }
        match errors.into_iter().min_by_key(|(line, b, i, _)| (*line, *b, *i)) {
            Some((.., e)) => Err(e),
            None => Ok(()),
        }
    }

    /// The first conflict event `ev` makes with the borrows `live` after it.
    fn check(&self, ev: &Event, live: &Live) -> Option<Error> {
        match ev {
            Event::Use { place, how, line } => {
                let (access, made) = match how {
                    Use::Read => (Access::Read, None),
                    Use::Move(..) => (Access::Move, None),
                    Use::Borrow(q) => {
                        let p = &self.g.projs[*q];
                        let access = match (p.kind, p.local) {
                            (ProjKind::Exclusive, Some(_)) => Access::Bind,
                            (ProjKind::Exclusive, None) => Access::Inout,
                            _ => Access::Read,
                        };
                        (access, Some(*q))
                    }
                };
                let mut skip = self.chain(place.root);
                skip.extend(made);
                self.conflict(place, &self.resolve(place), access, *line, live, &skip)
            }
            Event::Set { place, how: Set::Assign | Set::Compound, line, .. } => self.conflict(
                place,
                &self.resolve(place),
                Access::Write,
                *line,
                live,
                &self.chain(place.root),
            ),
            Event::Call { borrows, line } => self.call(borrows, *line, live),
            _ => None,
        }
    }

    /// An `inout self` receiver becomes exclusive at the call: nothing
    /// may still borrow its place then, the call's other arguments
    /// included.
    fn call(&self, borrows: &[usize], line: usize, live: &Live) -> Option<Error> {
        for &r in borrows.iter().filter(|&&r| self.g.projs[r].kind == ProjKind::Reserved) {
            let written = &self.g.projs[r].place;
            let mut skip = self.chain(written.root);
            skip.insert(r);
            if let Some(e) =
                self.conflict(written, &self.resolved[r], Access::Inout, line, live, &skip)
            {
                return Some(e);
            }
            let other =
                borrows.iter().find(|&&u| u != r && self.resolved[u].overlaps(&self.resolved[r]));
            if let Some(&u) = other {
                return Some(self.g.error(
                    line,
                    format!(
                        "cannot pass `{}` to this call: `{}` is this call's `inout self`",
                        self.g.projs[u].place.show(self.t),
                        self.g.projs[r].place.show(self.t)
                    ),
                ));
            }
        }
        None
    }

    /// Whether reaching `place` (written `written`) as `access` clashes
    /// with a live borrow other than those in `skip`.
    fn conflict(
        &self,
        written: &Place,
        place: &Place,
        access: Access,
        line: usize,
        live: &Live,
        skip: &BTreeSet<usize>,
    ) -> Option<Error> {
        let p = live.iter().copied().filter(|p| !skip.contains(p)).find(|&p| {
            let clash = match self.g.projs[p].kind {
                ProjKind::Exclusive => true,
                ProjKind::Shared | ProjKind::Reserved => access != Access::Read,
            };
            clash && self.resolved[p].overlaps(place)
        })?;
        let w = written.show(self.t);
        let doing = match access {
            Access::Read => format!("read `{w}`"),
            Access::Write => format!("assign to `{w}`"),
            Access::Move => format!("move `{w}`"),
            Access::Inout => format!("pass `{w}` `inout`"),
            Access::Bind => format!("bind `{w}` exclusively"),
        };
        let proj = &self.g.projs[p];
        let held = proj.place.show(self.t);
        let why = match (proj.local, proj.kind) {
            _ if proj.ends == Ends::Loop && proj.local.is_none() => {
                format!(
                    "`{held}` is borrowed by the iterator of the `for` loop on line {}",
                    proj.line
                )
            }
            _ if proj.ends == Ends::Loop => {
                let lp = if proj.kind == ProjKind::Exclusive { "for inout" } else { "for" };
                format!("`{held}` is borrowed by the `{lp}` loop on line {}", proj.line)
            }
            (Some(l), _) => format!(
                "`{}` (line {}) borrows `{held}` and is used later",
                self.t.program.locals[l.0 as usize].name, proj.line
            ),
            _ if proj.ends == Ends::Expr => {
                format!("`{held}` is borrowed by this expression, which uses it after")
            }
            (None, ProjKind::Exclusive) => {
                format!("`{held}` is already passed `inout` to this call")
            }
            (None, ProjKind::Shared) => format!("`{held}` is borrowed by this call"),
            (None, ProjKind::Reserved) => format!("`{held}` is this call's `inout self`"),
        };
        Some(self.g.error(line, format!("cannot {doing}: {why}")))
    }
}
