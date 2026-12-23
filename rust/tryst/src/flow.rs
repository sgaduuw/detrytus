//! A function's control-flow graph, as the move check (`crate::moves`)
//! and the exclusivity check (`crate::exclusive`) read it: blocks of
//! events (a place read, moved, borrowed or assigned, a local coming into
//! or going out of scope) joined by edges. `lower` builds it from the
//! checked tree; this file holds what it is made of.

mod lower;

use std::collections::BTreeSet;

use crate::Error;
use crate::check::Typed;
use crate::resolve::{Def, ItemId, LocalId};
use crate::syntax::{Block, ExprId, ExprKind, Item, TraitItem};
use crate::types::{ClosureId, Ty};
use crate::walk::walk_body;

/// One step from a value into a part of it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Step {
    Field(String),
    /// A field of an enum's variant, by the variant's index.
    Variant(usize, String),
    /// An element, at a constant index or (`None`) one known only at run
    /// time.
    Index(Option<i128>),
    /// A slice `a[i..j]`: some of the elements at this level, so it
    /// overlaps every element and slice of it. Indexing the slice stays
    /// at this level (`v[k]` on `v = a[i..j]` is an element of `a`), so
    /// `levels` folds that index into this step.
    Slice,
    /// What a `Box` holds, `*b`: a part of the box, as a field is.
    Deref,
}

/// A place rooted at a local: `s`, `s.inner.v`, `a[3]`. Places rooted
/// elsewhere (a static, `*p`, a temporary) are not tracked.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Place {
    pub root: LocalId,
    pub steps: Vec<Step>,
}

impl Place {
    pub fn local(root: LocalId) -> Place {
        Place { root, steps: Vec::new() }
    }

    /// Whether the two reach a common part (docs/tryst.md section 7):
    /// they start from one local and neither leaves the other's path.
    /// Different fields, and elements at different constant indices, do
    /// not overlap.
    pub fn overlaps(&self, other: &Place) -> bool {
        self.root == other.root && steps_overlap(&self.steps, &other.steps)
    }

    /// As the programmer would write it: `s.inner`, `a[0]`, `a[..]`,
    /// `*b`, `(*b).left`.
    pub fn show(&self, t: &Typed) -> String {
        let mut s = t.program.locals[self.root.0 as usize].name.clone();
        for (i, step) in self.steps.iter().enumerate() {
            match step {
                Step::Field(f) => {
                    s.push('.');
                    s.push_str(f);
                }
                // A variant's field has no syntax of its own outside a
                // pattern: the enum is named.
                Step::Variant(..) => {}
                Step::Index(Some(i)) => s.push_str(&format!("[{i}]")),
                Step::Index(None) => s.push_str("[_]"),
                Step::Slice => s.push_str("[..]"),
                Step::Deref if i + 1 == self.steps.len() => s.insert(0, '*'),
                Step::Deref => s = format!("(*{s})"),
            }
        }
        s
    }
}

/// `steps`, one for each level: a slice of a slice, and an element of a
/// slice, are at the slice's own level (`a[..][k]` is an element of `a`),
/// which its step covers.
fn levels(steps: &[Step]) -> impl Iterator<Item = &Step> {
    let mut sliced = false;
    steps.iter().filter(move |s| {
        let within = sliced && matches!(s, Step::Slice | Step::Index(_));
        sliced = matches!(s, Step::Slice);
        !within
    })
}

pub fn steps_overlap(a: &[Step], b: &[Step]) -> bool {
    for (x, y) in levels(a).zip(levels(b)) {
        let apart = match (x, y) {
            (Step::Field(f), Step::Field(g)) => f != g,
            (Step::Variant(i, f), Step::Variant(j, g)) => i == j && f != g,
            (Step::Index(Some(i)), Step::Index(Some(j))) => i != j,
            _ => false,
        };
        if apart {
            return false;
        }
    }
    true
}

/// Whether `a` and `b` first part at different variants of one enum. A
/// value has only one of them, so what was moved out of the one is never
/// missed by the other.
pub fn other_variants(a: &[Step], b: &[Step]) -> bool {
    let first = a.iter().zip(b).find(|(x, y)| x != y);
    matches!(first, Some((Step::Variant(i, _), Step::Variant(j, _))) if i != j)
}

/// Where a moved value goes (section 8). It words the error when what
/// moves is a borrow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Site {
    Let,
    Sink,
    /// `y = x`, `y` declared in `x`'s block or one inside it.
    Assign,
    /// `y = x`, `y` declared outside `x`'s block (or a static, or `*p`).
    AssignOut,
    Return,
    /// A field or element of a literal, or a variant's value.
    Literal,
    /// A pattern's binding, matching an owned value.
    Bind,
    /// An expression statement's value, or a temporary.
    Temp,
    /// The value called, by a call of an `FnOnce` value (section 24):
    /// the call uses it up.
    Call,
}

impl Site {
    /// Whether a value moved here outlives the block it was made in.
    pub fn escapes(self) -> bool {
        matches!(self, Site::Return | Site::Literal | Site::AssignOut)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Use {
    /// A copy, or a look at the value in place.
    Read,
    /// Moved, at the point given; `None` for a temporary its expression
    /// has used up, which nothing asks about again.
    Move(Site, Option<DropPoint>),
    /// The place is borrowed by projection `projs[n]`, which this makes.
    Borrow(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Set {
    /// A new local gets its first value: a parameter, a `let` with a
    /// value, a pattern's binding, a `for` loop's variable.
    Bind,
    /// `place = value`.
    Assign,
    /// `place op= value`, which reads it first.
    Compound,
}

/// How a projection holds its place (section 7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjKind {
    Shared,
    Exclusive,
    /// An `inout self` receiver while the arguments are worked out: it
    /// only reads until the call, so they may read the place too (Rust's
    /// two-phase borrows).
    Reserved,
}

/// What a borrow lasts for, which its errors name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ends {
    /// The last use of the local that holds it.
    Use,
    /// The call it is an argument of.
    Call,
    /// The rest of the expression that keeps it (section 7).
    Expr,
    /// The whole of the `for` loop that runs over it (section 25).
    Loop,
}

/// A borrow that outlasts the event that makes it: a projection held in
/// a local (`let v = a[0..3]`, a binding made by matching a borrowed
/// place), or a part of an expression, a call's argument most of all,
/// borrowed until the expression uses it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proj {
    /// As written; a projection made from a projection names that one.
    pub place: Place,
    pub kind: ProjKind,
    /// The local that holds it; `None` for a part of an expression.
    pub local: Option<LocalId>,
    /// Its place is only a part that holds it, not the part itself: a
    /// name an or-pattern binds in several parts gets their common part.
    /// A place reached through it is then taken to be all of that part.
    pub cut: bool,
    /// One of the borrows a borrow-holding value keeps (section 26): its
    /// local holds the place borrowed while it is used, but a place
    /// reached through that local is the local's own.
    pub held: bool,
    /// The view was made before, and is only kept from here on. Its place
    /// was read where it was made: here it may be moved, or not yet set,
    /// on the path of another arm.
    pub again: bool,
    /// Reached through a slice held in a field: nothing writes through it.
    pub fixed: bool,
    pub ends: Ends,
    pub line: usize,
}

/// A point in a body where values may be dropped or a drop flag changed
/// (docs/tryst.md section 29), named by the syntax it belongs to: what the
/// move check finds for it is what lowering does there.
pub type DropPoint = (ExprId, When);

/// Which point of the syntax an id names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum When {
    /// A body starts, with its parameters: the body's id.
    Enter,
    /// A body ends: its parameters go.
    Leave,
    /// An expression that has temporaries of its own starts: a
    /// statement's, a block's last, an arm's, a condition, a subject.
    Open,
    /// It has ended, and its temporaries go.
    Temps,
    /// A subject the pattern did not match: its temporaries go.
    Fail,
    /// An arm has ended: the subject's temporaries go. The pattern's id.
    Subject,
    /// A block, an arm (its pattern's id) or a round of a loop (its
    /// variable's or pattern's) has ended: its locals go.
    Scope,
    /// `return`, `break`, `continue` or a `?` that returns leaves.
    Exit,
    /// A `let`, a pattern or a loop's variable has its value.
    Bound,
    /// An expression's value is made, a temporary.
    Made,
    /// A place's value has moved out of it.
    Moved,
    /// An assignment has worked out its value and its place, and is about
    /// to store it.
    Old,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// A local comes into scope with no value yet.
    Declare(LocalId, DropPoint),
    /// An expression with temporaries of its own starts; those it may
    /// make, none made yet.
    Open(DropPoint, Vec<LocalId>),
    Set {
        place: Place,
        how: Set,
        line: usize,
        at: DropPoint,
    },
    /// An assignment to a place that is not tracked, a static or a raw
    /// pointer's target, whose old value, of this type, is dropped.
    Old(DropPoint, Ty),
    Use {
        place: Place,
        how: Use,
        line: usize,
    },
    /// A call, or another expression, has used what it kept: the borrows
    /// of its arguments or parts end.
    Call {
        borrows: Vec<usize>,
        line: usize,
    },
    /// Locals and temporaries go out of scope, in the order they are
    /// dropped.
    End(DropPoint, Vec<LocalId>),
}

#[derive(Debug, Clone, Default)]
pub struct Node {
    pub events: Vec<Event>,
    pub succs: Vec<usize>,
}

/// One function body's graph. Node 0 is the entry.
#[derive(Debug, Clone)]
pub struct Cfg {
    /// The function or method whose body it is.
    pub def: Def,
    /// The closure whose body it is, written in `def`.
    pub closure: Option<ClosureId>,
    pub file: String,
    pub nodes: Vec<Node>,
    pub projs: Vec<Proj>,
    /// The temporaries that own a value which needs dropping, by the
    /// expression that makes each, with its type. The `n`th is a local
    /// like any other here, numbered `n` past the program's own.
    pub temps: Vec<(ExprId, Ty)>,
}

impl Cfg {
    /// The nodes some path from the entry reaches. Code after a `return`
    /// or a `panic` is not.
    pub fn reachable(&self) -> BTreeSet<usize> {
        let mut seen = BTreeSet::from([0]);
        let mut work = vec![0];
        while let Some(n) = work.pop() {
            for &s in &self.nodes[n].succs {
                if seen.insert(s) {
                    work.push(s);
                }
            }
        }
        seen
    }

    pub fn error(&self, line: usize, message: String) -> Error {
        Error::new(&self.file, line, message)
    }
}

/// The graph of every function, method and trait default body in the
/// program, in load order, each followed by its closures' bodies.
pub fn graphs(t: &Typed) -> Result<Vec<Cfg>, Error> {
    let mut out = Vec::new();
    for (idx, (_, item)) in t.program.items.iter().enumerate() {
        let file = &t.program.meta[idx].file;
        let id = ItemId(idx);
        match item {
            Item::Fn(f) => {
                let def = Def::Fn(id);
                out.push(lower::lower(t, def, file, f.receiver.as_ref(), &f.params, &f.body)?);
                closures(t, file, &f.body, &mut out)?;
            }
            Item::Impl(imp) => {
                for (k, m) in imp.methods.iter().enumerate() {
                    let def = Def::Method(id, k);
                    out.push(lower::lower(t, def, file, m.receiver.as_ref(), &m.params, &m.body)?);
                    closures(t, file, &m.body, &mut out)?;
                }
            }
            // A trait's default bodies, in its `Self` (section 14).
            Item::Trait(tr) => {
                for (j, it) in tr.items.iter().enumerate() {
                    if let TraitItem::Fn(m) = it
                        && let Some(body) = &m.body
                    {
                        let def = Def::TraitMethod(id, j as u32);
                        out.push(lower::lower(t, def, file, m.receiver.as_ref(), &m.params, body)?);
                        closures(t, file, body, &mut out)?;
                    }
                }
            }
            _ => {}
        }
    }
    Ok(out)
}

/// The graph of each closure's body in `body`, nested ones included
/// (section 24): its own code, which the function's graph sees only as
/// the closure's making, which takes its captures.
fn closures(t: &Typed, file: &str, body: &Block, out: &mut Vec<Cfg>) -> Result<(), Error> {
    walk_body(body, &mut |e| {
        if let ExprKind::Closure { params, body } = &e.kind {
            let Some(Ty::Closure(c, _)) = t.types.get(&e.id) else {
                unreachable!("the checker gives a closure its type")
            };
            let info = &t.adts.closures[c.0 as usize];
            out.push(lower::lower_closure(t, *c, info, file, params, body)?);
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(name: &str) -> Step {
        Step::Field(name.into())
    }

    #[test]
    fn overlap_follows_paths() {
        assert!(steps_overlap(&[], &[f("x")]));
        assert!(steps_overlap(&[f("x")], &[f("x"), f("y")]));
        assert!(!steps_overlap(&[f("x")], &[f("y")]));
        assert!(!steps_overlap(&[Step::Index(Some(0))], &[Step::Index(Some(1))]));
        assert!(steps_overlap(&[Step::Index(Some(0))], &[Step::Index(None)]));
        assert!(steps_overlap(&[Step::Index(None)], &[Step::Index(None)]));
        assert!(steps_overlap(&[Step::Slice], &[Step::Index(Some(4))]));
        assert!(steps_overlap(&[Step::Slice, f("x")], &[Step::Slice, f("x")]));
        // Two variants share their room: they overlap.
        assert!(steps_overlap(&[Step::Variant(0, "0".into())], &[Step::Variant(1, "0".into())]));
        assert!(!steps_overlap(&[Step::Variant(0, "0".into())], &[Step::Variant(0, "1".into())]));
    }
}
