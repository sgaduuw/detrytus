//! Building a function's graph from the checked tree. Each expression
//! is lowered for how its value is used: moved (a `let`, a `sink`
//! argument, a literal's part, a return), borrowed (a `let` or `inout`
//! argument, a `match` on a borrowed place) or only read. A call that
//! returns a view (section 19) is a borrow of its argument's place, as a
//! slice expression is of its base. A borrow-holding value (section 26)
//! keeps the borrows of what it is made of, held by its local, and its
//! returns, assignments and collections are checked against them.
//! Statements, `if` links and arms are iterated; only expression depth
//! recurses, and it is capped (R30, detrytus #164).

mod keep;
mod temps;

use std::collections::{BTreeSet, HashMap, HashSet};

use super::{Cfg, DropPoint, Ends, Event, Node, Place, Proj, ProjKind, Set, Site, Step, Use, When};
use crate::Error;
use crate::check::memory;
use crate::check::{
    Hold, LocalKind, Storage, Typed, compares, constant_index, is_part, is_place, storage,
};
use crate::lower::kept;
use crate::resolve::{Def, LocalId};
use crate::syntax::*;
use crate::types::{CaptureMode, ClosureId, ClosureInfo, Ty};

type R<T> = Result<T, Error>;

/// A borrow a borrow-holding value keeps (section 26).
#[derive(Clone, PartialEq)]
struct Held {
    /// As written.
    place: Place,
    kind: ProjKind,
    /// `place` is a parameter, or a view kept in one, and this is what its
    /// value holds: a borrow of the caller's, which nothing here can
    /// reach. A borrow of the parameter itself is not one.
    callers: bool,
    /// Found from a value already worked out, which read `place` then
    /// (`Proj::again`).
    again: bool,
    /// Reached through a slice held in a field, which nothing writes
    /// through (section 26).
    fixed: bool,
}

impl Held {
    fn new(place: Place, kind: ProjKind) -> Held {
        Held { place, kind, callers: false, again: false, fixed: false }
    }

    fn shared(place: Place) -> Held {
        Held::new(place, ProjKind::Shared)
    }
}

/// What a walk of an expression finds that its value views.
#[derive(Default)]
struct Views {
    held: Vec<Held>,
    /// It may view static data as well, which is no local's: nothing may be
    /// written through the value, whatever else it views.
    fixed: bool,
}

/// The body of `def`, with its receiver and parameters, as a graph.
pub(super) fn lower(
    t: &Typed,
    def: Def,
    file: &str,
    receiver: Option<&Receiver>,
    params: &[Param],
    body: &Block,
) -> R<Cfg> {
    let ids = receiver.iter().map(|r| (r.id, r.line)).chain(params.iter().map(|p| (p.id, p.line)));
    let locals: Vec<(LocalId, usize)> =
        ids.map(|(id, line)| (t.program.bindings[&id], line)).collect();
    let mut l = Lower::new(t, def, file);
    l.enter(&locals, body.id);
    // Counted receiver first, as the parameters are listed here.
    l.from = t.sigs[&def].lends().map(|(n, _)| locals[n].0);
    l.block(body, Site::Return)?;
    l.leave((body.id, When::Leave), 0, 0);
    Ok(l.done(None))
}

/// A closure's body as a graph of its own (section 24): its captures and
/// parameters are there from the start, as a function's parameters are,
/// and its value is returned. It returns no view (it has no `from`).
pub(super) fn lower_closure(
    t: &Typed,
    closure: ClosureId,
    info: &ClosureInfo,
    file: &str,
    params: &[ClosureParam],
    body: &Expr,
) -> R<Cfg> {
    let captured = info.captures.iter().map(|c| (c.place, info.line));
    let own = params.iter().map(|p| (t.program.bindings[&p.id], p.line));
    let locals: Vec<(LocalId, usize)> = captured.chain(own).collect();
    let mut l = Lower::new(t, info.within, file);
    l.captured = info.captures.iter().map(|c| c.place).collect();
    l.enter(&locals, body.id);
    l.open(body.id);
    l.value(body, Site::Return)?;
    l.close(body.id);
    l.leave((body.id, When::Leave), 0, 0);
    Ok(l.done(Some(closure)))
}

/// How an operand is used when it is a place.
#[derive(Clone, Copy)]
enum Usage {
    /// Its value is taken: moved, or copied if `Copy`.
    Value(Site),
    /// A `let` argument: a borrow for the call, or a copy of a `Copy`
    /// primitive.
    Borrow,
    /// An `inout` argument, or (`Reserved`) an `inout self` receiver.
    Exclusive(ProjKind),
}

/// Where a place expression leads.
enum Root {
    Local(Place),
    /// A static, by name.
    Static(String),
    /// `*p`.
    Deref,
    /// A value that is not a place (a call's result, a literal).
    Temp,
}

/// What starts each round of a loop.
#[derive(Clone, Copy)]
enum Head<'e> {
    /// `loop`: nothing; it is left only by `break`.
    Loop,
    /// `while c`.
    Cond(&'e Expr),
    /// `for v in ..`: the variable, its id and its line; the range is
    /// worked out once, before.
    For(LocalId, ExprId, usize),
    /// `while let P = e`.
    Let(&'e Pattern, &'e Expr),
}

struct Loop {
    head: usize,
    exit: usize,
    /// Scopes open outside the loop, and expressions with temporaries:
    /// `break` and `continue` end the rest.
    depth: usize,
    temps: usize,
}

struct Lower<'t> {
    t: &'t Typed,
    /// The function or method being lowered, whose bounds count.
    def: Def,
    file: String,
    nodes: Vec<Node>,
    /// Where events go; `None` after a `return`, `break` or diverging call.
    cur: Option<usize>,
    projs: Vec<Proj>,
    /// The locals of each open scope, outermost (the parameters) first.
    scopes: Vec<Vec<LocalId>>,
    loops: Vec<Loop>,
    /// The argument borrows of each call being lowered, innermost last.
    calls: Vec<Vec<usize>>,
    /// The arguments each of those calls takes over, made so far.
    passed: Vec<Vec<LocalId>>,
    /// The open expressions that have temporaries of their own, outermost
    /// first, and every temporary of the body (`Cfg::temps`).
    open: Vec<temps::Open>,
    temps: Vec<(ExprId, Ty)>,
    /// While an assignment's value is lowered: the scope depth of the
    /// binding it assigns, to tell a borrow moved out of its block.
    assign_into: usize,
    /// The parameter the function's result views, for `-> [T] from p`.
    from: Option<LocalId>,
    /// What each borrow-holding local holds (section 26), as it was
    /// made, moved or assigned: every value it has had, since one
    /// assigned in a branch may be the one used after.
    held: HashMap<LocalId, Vec<Held>>,
    /// The names that may view a temporary, which no projection says, or
    /// are copies left where they were: each counts as a value of its own,
    /// and so its view stays in its scope.
    of_temps: HashSet<LocalId>,
    /// A closure's captures: its maker's places, which the maker cannot
    /// see written here, so they count as parameters do.
    captured: Vec<LocalId>,
}

impl<'t> Lower<'t> {
    fn new(t: &'t Typed, def: Def, file: &str) -> Self {
        Lower {
            t,
            def,
            file: file.to_string(),
            nodes: vec![Node::default()],
            cur: Some(0),
            projs: Vec::new(),
            scopes: Vec::new(),
            loops: Vec::new(),
            calls: Vec::new(),
            passed: Vec::new(),
            open: Vec::new(),
            temps: Vec::new(),
            assign_into: 0,
            from: None,
            held: HashMap::new(),
            of_temps: HashSet::new(),
            captured: Vec::new(),
        }
    }

    /// The locals a body starts with, each given its value: a function's
    /// parameters, a closure's captures and parameters.
    fn enter(&mut self, locals: &[(LocalId, usize)], body: ExprId) {
        let at = (body, When::Enter);
        for &(local, line) in locals {
            self.emit(Event::Declare(local, at));
            self.bind(local, line, at);
            // What a borrow-holding parameter holds is the caller's: named
            // by the parameter, and borrowed by nothing here.
            if self.holder(&self.t.locals[local.0 as usize].ty) {
                let whole = Held { callers: true, ..Held::shared(Place::local(local)) };
                self.held.insert(local, vec![whole]);
            }
        }
        self.scopes.push(locals.iter().map(|(l, _)| *l).collect());
    }

    fn done(self, closure: Option<ClosureId>) -> Cfg {
        let Lower { def, file, nodes, projs, temps, .. } = self;
        Cfg { def, closure, file, nodes, projs, temps }
    }
}

impl Lower<'_> {
    // --- building the graph --------------------------------------------------

    fn node(&mut self) -> usize {
        self.nodes.push(Node::default());
        self.nodes.len() - 1
    }

    /// Adds an event where control is. Code no path reaches still gets a
    /// node of its own, which has no way in.
    fn emit(&mut self, e: Event) {
        let n = match self.cur {
            Some(n) => n,
            None => {
                let n = self.node();
                self.cur = Some(n);
                n
            }
        };
        self.nodes[n].events.push(e);
    }

    fn edge(&mut self, from: Option<usize>, to: usize) {
        if let Some(f) = from {
            self.nodes[f].succs.push(to);
        }
    }

    /// A new node that `from` leads to: one branch of a fork.
    fn fork(&mut self, from: Option<usize>) -> Option<usize> {
        let n = self.node();
        self.edge(from, n);
        from.map(|_| n)
    }

    /// Joins the ends of branches; control continues after them.
    fn join(&mut self, ends: &[Option<usize>]) {
        let j = self.node();
        for &e in ends {
            self.edge(e, j);
        }
        self.cur = ends.iter().any(Option::is_some).then_some(j);
    }

    /// Control goes to `to` and does not fall through.
    fn jump(&mut self, to: usize) {
        self.edge(self.cur, to);
        self.cur = None;
    }

    /// Closes the innermost scope, `id`'s.
    fn close_scope(&mut self, id: ExprId) {
        let locals = self.scopes.pop().expect("a scope is open");
        self.end((id, When::Scope), locals.into_iter().rev().collect());
    }

    fn declare(&mut self, l: LocalId, at: DropPoint) {
        self.scopes.last_mut().expect("a scope is open").push(l);
        self.emit(Event::Declare(l, at));
    }

    fn bind(&mut self, l: LocalId, line: usize, at: DropPoint) {
        self.emit(Event::Set { place: Place::local(l), how: Set::Bind, line, at });
    }

    fn project(&mut self, h: Held, local: Option<LocalId>, cut: bool, line: usize) -> usize {
        let Held { place, kind, again, fixed, .. } = h;
        let ends = if local.is_some() { Ends::Use } else { Ends::Call };
        let p =
            Proj { place: place.clone(), kind, local, cut, held: false, again, fixed, ends, line };
        self.projs.push(p);
        let n = self.projs.len() - 1;
        self.emit(Event::Use { place, how: Use::Borrow(n), line });
        n
    }

    /// Gives borrow-holding local `l` the borrows `srcs`: each is kept
    /// while `l` is used. One a parameter holds is the caller's, and
    /// nothing here can reach it.
    fn hold(&mut self, l: LocalId, srcs: Vec<Held>, line: usize) -> R<()> {
        let x = self.t.program.locals[l.0 as usize].name.clone();
        let closure = matches!(self.t.locals[l.0 as usize].ty, Ty::Closure(..));
        self.outlived(&x, closure, &srcs, line)?;
        for h in srcs {
            if !h.callers {
                let n = self.project(h.clone(), Some(l), true, line);
                self.projs[n].held = true;
            }
            self.held.entry(l).or_default().push(h);
        }
        Ok(())
    }

    /// Refuses `x`, which holds `srcs`, when one of them views a binding
    /// of a block that has ended, at any hop: a block gave out a view of
    /// its own.
    fn outlived(&self, x: &str, closure: bool, srcs: &[Held], line: usize) -> R<()> {
        let mut roots = srcs.iter().flat_map(|h| self.roots(h.place.root));
        if let Some(r) = roots.find(|&r| !self.in_scope(r)) {
            let y = &self.t.program.locals[r.0 as usize].name;
            if closure {
                return self.closure_escapes(line, y);
            }
            return self.err(
                line,
                format!("`{x}` holds a borrow of `{y}`, which cannot outlive its block"),
            );
        }
        Ok(())
    }

    /// A value that is not a place, used where it is made: a call's
    /// argument or receiver, or the base a part is read off. A block's
    /// value is used after the block ends, so it cannot view the block's
    /// own bindings. A view of a temporary lasts its statement.
    fn temp_outlived(&self, e: &Expr) -> R<()> {
        let holds = self.borrows(e);
        if is_place(self.t, e) || !holds {
            return Ok(());
        }
        self.outlived(&self.who(e), self.is_closure(e), &self.reaches(e)?, e.line)
    }

    /// Whether `l` is declared in a scope still open.
    fn in_scope(&self, l: LocalId) -> bool {
        self.scopes.iter().any(|s| s.contains(&l))
    }

    /// A type whose values hold a borrow, other than a slice, which is a
    /// projection of its own (section 7).
    fn holder(&self, ty: &Ty) -> bool {
        !matches!(ty, Ty::Slice(_)) && self.t.holds_borrow(ty)
    }

    /// Whether `e`'s value holds a borrow or is one.
    fn borrows(&self, e: &Expr) -> bool {
        self.t.types.get(&e.id).is_some_and(|ty| self.t.holds_borrow(ty))
    }

    /// Whether `e`'s value is of a `holder` type.
    fn holds(&self, e: &Expr) -> bool {
        self.t.types.get(&e.id).is_some_and(|ty| self.holder(ty))
    }

    /// The borrows a value of `e` holds, once `e` is lowered: what its
    /// slices view and what the values it is made of hold. `Err` with the
    /// line of a view of a temporary, which ends with its statement.
    fn sources(&self, e: &Expr) -> Result<Vec<Held>, usize> {
        let mut out = Views::default();
        self.sources_into(e, &mut out, Temps::End)?;
        Ok(self.outside(out))
    }

    /// `srcs`, of a value just worked out, without the views that ended
    /// with a block it came from: in place of each, what it views and
    /// holds. A block's own value stays, for `outlived` to refuse. Each is
    /// given once: `w = f(w)` holds what it held, not twice that.
    fn outside(&self, srcs: Views) -> Vec<Held> {
        let mut out: Vec<Held> = Vec::new();
        let mut seen: Vec<Held> = Vec::new();
        let mut still = srcs.fixed;
        let mut work = srcs.held;
        work.reverse();
        while let Some(h) = work.pop() {
            let h = Held { again: true, ..h };
            if seen.contains(&h) {
                continue;
            }
            seen.push(h.clone());
            let l = h.place.root;
            let view = self.projs.iter().find(|p| p.local == Some(l) && !p.held);
            let own = view.is_none() || self.of_temps.contains(&l);
            // A slice that is a view of no place views static data.
            let of_static =
                view.is_none() && matches!(self.t.locals[l.0 as usize].ty, Ty::Slice(_));
            still |= of_static && !self.in_scope(l);
            if self.in_scope(l) || (own && !of_static) {
                out.push(h.clone());
            }
            if let Some(p) = view.filter(|_| !self.in_scope(l)) {
                work.extend(self.held.get(&l).into_iter().flatten().rev().cloned());
                let mut place = p.place.clone();
                if !p.cut {
                    place.steps.extend(h.place.steps.iter().cloned());
                }
                work.push(Held { place, fixed: h.fixed || p.fixed, ..h });
            }
        }
        out.iter_mut().for_each(|h| h.fixed |= still);
        out
    }

    /// What `e`, which is no place, reaches of what outlasts its
    /// statement, for as long as `e` is used in it: the borrows its value
    /// holds, or where it is, when it is a part reached through a view
    /// (`rows(t)[0]`). A view of a temporary of the statement is left out;
    /// one of a block that has ended is refused.
    fn reaches(&self, e: &Expr) -> R<Vec<Held>> {
        let holds = self.borrows(e);
        let from = match storage(self.t, e) {
            Storage::View(view) if !holds => view,
            _ => e,
        };
        let mut out = Views::default();
        match self.sources_into(from, &mut out, Temps::Last) {
            Ok(()) => Ok(self.outside(out)),
            Err(line) => self.err(
                line,
                format!(
                    "`{}` views a temporary, which is dropped at the end of its block: bind the value to a local outside the block first",
                    self.who(e)
                ),
            ),
        }
    }

    /// `temps`: what a view of a temporary gives. The walk goes on to the
    /// other sources after one that lasts.
    fn sources_into(&self, e: &Expr, out: &mut Views, temps: Temps) -> Result<(), usize> {
        let Some(ty) = self.t.types.get(&e.id) else { return Ok(()) };
        if !self.t.holds_borrow(ty) {
            return Ok(());
        }
        if is_place(self.t, e) {
            match self.place_of(e) {
                Root::Local(p) if matches!(ty, Ty::Slice(_)) => out.held.push(Held {
                    callers: self.callers_view(e, &p),
                    fixed: self.through_field(e),
                    ..Held::shared(p)
                }),
                Root::Local(p) => out.held.extend(self.held_by(p.root)),
                Root::Static(_) => out.fixed = true,
                _ => {}
            }
            return Ok(());
        }
        if let Some((arg, mode)) = self.lent(e) {
            let kind = view_kind(mode);
            // A call that only reads a value gives what a field of it views,
            // for all that is known here.
            let read = mode != Mode::Inout && self.t.may_give_read_only(self.ty(arg), ty);
            if is_place(self.t, arg) {
                match self.place_of(arg) {
                    Root::Local(p) => out.held.push(Held {
                        callers: self.callers_view(arg, &p),
                        fixed: read || self.through_field(arg),
                        ..Held::new(p, kind)
                    }),
                    Root::Static(_) => out.fixed = true,
                    _ => {}
                }
            } else {
                let mut of = Views::default();
                self.viewed(arg, &mut of, temps, e.line)?;
                out.fixed |= of.fixed;
                let of = of.held.into_iter();
                out.held.extend(of.map(|h| Held { kind, fixed: h.fixed || read, ..h }));
            }
        }
        match &e.kind {
            ExprKind::Call { .. } | ExprKind::MethodCall { .. } if matches!(ty, Ty::Slice(_)) => {}
            ExprKind::Call { callee, args } => {
                // A value call's `sink` arguments are its signature's;
                // the value called is no argument (section 24). A `let`
                // or `inout` argument's borrows never reach the result:
                // this rests on no borrow-holding type being `Copy` or
                // `Clone`, so none can be copied out of one.
                let sinks = match self.t.value_calls.get(&e.id) {
                    Some(sig) => sig.params.iter().map(|(m, _)| *m == Mode::Sink).collect(),
                    None => self.sinks(self.t.program.uses.get(&callee.id).copied(), args.len()),
                };
                for (a, sink) in args.iter().zip(sinks) {
                    if sink {
                        self.sources_into(&a.expr, out, temps)?;
                    }
                }
            }
            ExprKind::MethodCall { recv, args, .. } => {
                let def = self.t.methods.get(&e.id).copied();
                let sinks = self.sinks(def, args.len() + 1);
                for (x, sink) in
                    std::iter::once(&**recv).chain(args.iter().map(|a| &a.expr)).zip(sinks)
                {
                    if sink {
                        self.sources_into(x, out, temps)?;
                    }
                }
            }
            ExprKind::StructLit { fields, .. } => {
                for f in fields {
                    self.sources_into(&f.value, out, temps)?;
                }
            }
            // A closure holds what it borrows, and what the values it
            // moves in hold (section 24).
            ExprKind::Closure { .. } => {
                let Ty::Closure(c, _) = ty else { unreachable!("a closure's type") };
                for k in &self.t.adts.closures[c.0 as usize].captures {
                    match k.mode {
                        CaptureMode::Let => out.held.push(Held::shared(Place::local(k.place))),
                        CaptureMode::Inout => {
                            out.held.push(Held::new(Place::local(k.place), ProjKind::Exclusive))
                        }
                        CaptureMode::Copy | CaptureMode::Move => {
                            out.held.extend(self.held_by(k.place))
                        }
                    }
                }
            }
            ExprKind::Tuple(items) | ExprKind::Array(items) => {
                for x in items {
                    self.sources_into(x, out, temps)?;
                }
            }
            ExprKind::Block(b) | ExprKind::Unsafe(b) => {
                if let Some(t) = tail(b) {
                    self.sources_into(t, out, temps.in_tail())?;
                }
            }
            ExprKind::If { links, otherwise } => {
                for b in links.iter().map(|l| &l.then).chain(otherwise) {
                    if let Some(t) = tail(b) {
                        self.sources_into(t, out, temps.in_tail())?;
                    }
                }
            }
            ExprKind::IfLet { then, otherwise, .. } => {
                for b in std::iter::once(then).chain(otherwise) {
                    if let Some(t) = tail(b) {
                        self.sources_into(t, out, temps.in_tail())?;
                    }
                }
            }
            ExprKind::Match { arms, .. } => {
                for a in arms {
                    self.sources_into(&a.body, out, temps.in_tail())?;
                }
            }
            // A slice of a value that is not a place views what that value
            // does when it is a slice (a string literal's static data, or a
            // returned view) or is reached through one, and otherwise a
            // temporary, which ends with its statement (section 7).
            ExprKind::Index { expr: x, index } if matches!(index.kind, ExprKind::Range { .. }) => {
                let n = out.held.len();
                self.viewed(x, out, temps, e.line)?;
                let text = self.t.adts.is_string(self.ty(x));
                out.held[n..].iter_mut().for_each(|h| h.fixed |= text);
            }
            // A slice held in a field is read-only, whatever gave the value.
            ExprKind::Field { expr: x, .. } | ExprKind::TupleField { expr: x, .. }
                if matches!(ty, Ty::Slice(_)) =>
            {
                let n = out.held.len();
                self.sources_into(x, out, temps)?;
                out.held[n..].iter_mut().for_each(|h| h.fixed = true);
            }
            ExprKind::Str(_) => out.fixed = true,
            ExprKind::Try(x)
            | ExprKind::Field { expr: x, .. }
            | ExprKind::TupleField { expr: x, .. }
            | ExprKind::Index { expr: x, .. } => self.sources_into(x, out, temps)?,
            _ => {}
        }
        Ok(())
    }

    /// What a view of `x`, which is no place, taken at `line` views.
    fn viewed(&self, x: &Expr, out: &mut Views, temps: Temps, line: usize) -> Result<(), usize> {
        match storage(self.t, x) {
            _ if matches!(self.ty(x), Ty::Slice(_)) => {}
            Storage::View(view) => return self.sources_into(view, out, temps),
            // The temporary, or what it holds.
            Storage::Temp(made) => self.ends(made, temps, line)?,
        }
        self.sources_into(x, out, temps)
    }

    /// Whether a view of `e`, or of a part of it, may be one of a temporary
    /// that has ended by `temps`.
    fn of_temp(&self, e: &Expr, temps: Temps) -> bool {
        !is_place(self.t, e) && self.viewed(e, &mut Views::default(), temps, e.line).is_err()
    }

    /// A view of the temporary that `made` gives, at `line`: `Err` where
    /// the temporary has ended.
    fn ends(&self, made: &Expr, temps: Temps, line: usize) -> Result<(), usize> {
        match temps {
            Temps::Last => Ok(()),
            // One that drops nothing has the function's frame to itself.
            Temps::Tail if !self.needs_drop(self.ty(made)) => Ok(()),
            Temps::Tail | Temps::End => Err(line),
        }
    }

    /// Which of a call's arguments, receiver first, are moved in: a
    /// variant's values, and `sink` parameters. A value moved in and
    /// returned inside a new one keeps its borrows (section 26).
    fn sinks(&self, def: Option<Def>, n: usize) -> Vec<bool> {
        match def {
            Some(Def::Variant(..)) => vec![true; n],
            Some(def @ (Def::Fn(_) | Def::Method(..) | Def::TraitMethod(..))) => {
                let sig = &self.t.sigs[&def];
                let receiver = sig.receiver.iter().map(|r| r.0);
                receiver.chain(sig.params.iter().map(|p| p.mode)).map(|m| m == Mode::Sink).collect()
            }
            _ => vec![false; n],
        }
    }

    /// Whether place `e` is or goes through a slice held in a field, or is
    /// a part of a `String`: nothing is written through it.
    fn through_field(&self, e: &Expr) -> bool {
        match &e.kind {
            ExprKind::Field { expr, .. } | ExprKind::TupleField { expr, .. } => {
                matches!(self.ty(e), Ty::Slice(_)) || self.through_field(expr)
            }
            // A part of a `String` is read, so that it stays text.
            ExprKind::Index { expr, .. } | ExprKind::Unary { op: UnOp::Deref, expr } => {
                self.t.adts.is_string(self.ty(expr)) || self.through_field(expr)
            }
            _ => false,
        }
    }

    /// Whether place `e`, at `p`, is or goes through a view that a
    /// parameter's value holds, rather than its own storage.
    fn callers_view(&self, mut e: &Expr, p: &Place) -> bool {
        let root = &self.t.locals[p.root.0 as usize];
        if !matches!(root.kind, LocalKind::Param(_)) || !self.holder(&root.ty) {
            return false;
        }
        loop {
            if matches!(self.ty(e), Ty::Slice(_)) && !is_range_index(e) {
                return true;
            }
            e = match &e.kind {
                ExprKind::Field { expr, .. }
                | ExprKind::TupleField { expr, .. }
                | ExprKind::Index { expr, .. } => expr,
                _ => return false,
            };
        }
    }

    /// What local `l` holds: as made for a borrow-holding local, itself for
    /// a projection, nothing for a value that holds no borrow.
    fn held_by(&self, l: LocalId) -> Vec<Held> {
        let view = self.projs.iter().any(|p| p.local == Some(l) && !p.held);
        let view = view.then(|| Held::shared(Place::local(l)));
        view.into_iter().chain(self.held.get(&l).into_iter().flatten().cloned()).collect()
    }

    /// How a value is named in an error: its local, or its type.
    fn who(&self, e: &Expr) -> String {
        match (&e.kind, self.t.program.uses.get(&e.id)) {
            (ExprKind::Path(_), Some(Def::Local(l))) => {
                self.t.program.locals[l.0 as usize].name.clone()
            }
            _ => crate::types::name(&self.t.types[&e.id], &self.t.program),
        }
    }

    /// The error for borrow-holding `x` going where it cannot: naming
    /// the first borrow among `srcs` it holds.
    fn escapes<T>(
        &self,
        line: usize,
        (x, closure): (&str, bool),
        srcs: &[Held],
        where_: &str,
    ) -> R<T> {
        if closure && let Some(h) = srcs.first() {
            let y = &self.t.program.locals[self.origin(h.place.root).0 as usize].name;
            return self.closure_escapes(line, y);
        }
        let of = match srcs.first() {
            Some(h) => {
                let o = self.origin(h.place.root);
                let y = &self.t.program.locals[o.0 as usize].name;
                // A capture's borrow came from the closure's maker.
                let giver = if self.captured.contains(&o) { "maker" } else { "caller" };
                if y == x { format!(" its {giver} gave it") } else { format!(" of `{y}`") }
            }
            None => String::new(),
        };
        self.err(line, format!("`{x}` holds a borrow{of}, so it cannot {where_}"))
    }

    /// A closure that captures borrow `y` where a borrow cannot go
    /// (section 24): returned, collected, or kept past its block.
    fn closure_escapes<T>(&self, line: usize, y: &str) -> R<T> {
        self.err(line, format!("a closure that escapes cannot capture `{y}`, a borrow"))
    }

    fn is_closure(&self, e: &Expr) -> bool {
        matches!(self.t.types.get(&e.id), Some(Ty::Closure(..)))
    }

    /// `sources`, a view of a temporary refused for `x`.
    fn sources_for(&self, e: &Expr, x: &str) -> R<Vec<Held>> {
        self.sources(e).or_else(|line| {
            self.err(
                line,
                format!(
                    "`{x}` would view a temporary, which ends with its statement: bind the value to a local first"
                ),
            )
        })
    }

    fn ty(&self, e: &Expr) -> &Ty {
        &self.t.types[&e.id]
    }

    fn err<T>(&self, line: usize, message: String) -> R<T> {
        Err(Error::new(&self.file, line, message))
    }

    // --- blocks and statements -----------------------------------------------

    /// A block whose value goes to `site`.
    fn block(&mut self, b: &Block, site: Site) -> R<()> {
        self.scopes.push(Vec::new());
        for s in &b.stmts {
            match s {
                Stmt::Let { id, init: None, line, .. } => self.let_stmt(*id, None, *line)?,
                Stmt::Let { id, init: Some(e), line, .. } => {
                    self.open(e.id);
                    self.let_stmt(*id, Some(e), *line)?;
                    self.discard(*id);
                    self.close(e.id);
                }
                Stmt::Expr { expr, .. } => {
                    self.open(expr.id);
                    self.value(expr, Site::Temp)?;
                    self.own(expr);
                    self.close(expr.id);
                }
                Stmt::LetPat { pat, init, otherwise, .. } => {
                    self.open(init.id);
                    let m = self.matched(init)?;
                    if let Some(e) = otherwise {
                        self.let_else(init, e)?;
                    }
                    self.bind_pattern(&m, pat)?;
                    self.not_of_temp(init, pat)?;
                    self.close(init.id);
                }
            }
        }
        if let Some(tail) = &b.tail {
            self.open(tail.id);
            self.value(tail, site)?;
            self.close(tail.id);
        }
        self.close_scope(b.id);
        Ok(())
    }

    /// The way on which the pattern of `let P = init else { .. };` does
    /// not match: the statement's temporaries go, `init`'s value among
    /// them, and then the `else` block runs, which leaves. The way that
    /// matches is what goes on from here.
    fn let_else(&mut self, init: &Expr, otherwise: &Expr) -> R<()> {
        let from = self.cur;
        self.cur = self.fork(from);
        self.end_temps((init.id, When::Fail));
        // They are gone: what the block leaves by must not end them again.
        let made = self.take_made();
        self.value(otherwise, Site::Temp)?;
        self.put_made(made);
        self.cur = self.fork(from);
        Ok(())
    }

    /// Refuses `let pat = init;` where a name would be a part of a temporary
    /// that is dropped at the statement's end.
    fn not_of_temp(&self, init: &Expr, pat: &Pattern) -> R<()> {
        let mut found = Vec::new();
        bindings(self.t, pat, Vec::new(), &mut found);
        match found.iter().find(|b| self.of_temps.contains(&b.local)) {
            Some(b) if self.of_temp(init, Temps::Tail) => {
                let x = &self.t.program.locals[b.local.0 as usize].name;
                self.err(
                    b.line,
                    format!(
                        "`{x}` would view a temporary, which ends with its statement: bind the value to a local first"
                    ),
                )
            }
            _ => Ok(()),
        }
    }

    /// `let _ = e;` names nothing: what needs dropping goes at once, and
    /// `_` has no value after.
    fn discard(&mut self, id: ExprId) {
        let l = self.t.program.bindings[&id];
        let i = l.0 as usize;
        if self.t.program.locals[i].name == "_" && self.needs_drop(&self.t.locals[i].ty) {
            let at = (id, When::Scope);
            self.scopes.last_mut().expect("a scope is open").retain(|x| *x != l);
            self.end(at, vec![l]);
            self.emit(Event::Declare(l, at));
        }
    }

    fn let_stmt(&mut self, id: ExprId, init: Option<&Expr>, line: usize) -> R<()> {
        let local = self.t.program.bindings[&id];
        let slice = matches!(self.t.locals[local.0 as usize].ty, Ty::Slice(_));
        let view = match init {
            // `let v = a[i..j];` is a projection of `a` (section 7); a
            // string literal is static data and borrows nothing.
            Some(e) if slice && is_place(self.t, e) => match self.root(e)? {
                Root::Local(p) => {
                    Some((Held { fixed: self.through_field(e), ..Held::shared(p) }, false))
                }
                _ => None,
            },
            // `make()[..]` would outlive the value it views; `"abc"[1..]`
            // views static data, and `mid(a[..])[1..]` what `mid` views.
            // A view of either branch of an `if` has two sources: the
            // first is the one reached through it, and the rest are held
            // as a borrow-holding value's are, borrowed while it is used.
            // `let w = k.words();` views the call's argument (section 19),
            // some part of it the place does not name.
            Some(e) if slice => {
                self.value(e, Site::Let)?;
                let n = self.t.program.locals[local.0 as usize].name.clone();
                let mut srcs = self.sources_for(e, &n)?.into_iter();
                let first = srcs.next();
                self.hold(local, srcs.collect(), line)?;
                first.map(|h| (h, true))
            }
            Some(e) if self.holder(&self.t.locals[local.0 as usize].ty) => {
                self.value(e, Site::Let)?;
                let n = self.t.program.locals[local.0 as usize].name.clone();
                let srcs = self.sources_for(e, &n)?;
                self.hold(local, srcs, line)?;
                None
            }
            Some(e) => {
                self.value(e, Site::Let)?;
                None
            }
            None => None,
        };
        if let Some((h, cut)) = view {
            self.project(h, Some(local), cut, line);
        }
        self.declare(local, (id, When::Bound));
        if init.is_some() {
            self.bind(local, line, (id, When::Bound));
        }
        Ok(())
    }

    // --- expressions ---------------------------------------------------------

    /// `e`, whose value goes to `site`.
    fn value(&mut self, e: &Expr, site: Site) -> R<()> {
        // A function returns a slice only as a view of its `from`
        // parameter (section 19); a block, `if` or `match` passes the
        // check on to what gives its value.
        let slice = matches!(self.t.types.get(&e.id), Some(Ty::Slice(_)));
        if site == Site::Return && !passes_on(e) {
            if slice {
                return self.returned_view(e);
            }
            if self.holds(e) {
                return self.returned_holder(e);
            }
        }
        if is_place(self.t, e) {
            return self.operand(e, Usage::Value(site));
        }
        // The kinds that chain, which alone reach the parser's 1,000
        // levels (R30), are here; the rest nest through its 128-level
        // limit and are in `other_value`. So a level of a chain costs only
        // this small frame, not every kind's locals, which a debug build
        // does not share (detrytus #164).
        match &e.kind {
            ExprKind::Try(x) => self.try_expr(e.id, x),
            ExprKind::Cast { expr, .. } => self.value(expr, Site::Temp),
            ExprKind::Binary { op: BinOp::LogAnd | BinOp::LogOr, lhs, rhs } => {
                self.value(lhs, Site::Temp)?;
                let from = self.cur;
                self.cur = self.fork(from);
                self.value(rhs, Site::Temp)?;
                let rhs_end = self.cur;
                self.join(&[from, rhs_end]);
                Ok(())
            }
            // A comparison reads its operands where they are (sections 8
            // and 15): it is not one of the moves.
            ExprKind::Binary { op, lhs, rhs } if compares(*op) => self.compared(lhs, rhs),
            ExprKind::Binary { lhs, rhs, .. } => {
                self.value(lhs, Site::Temp)?;
                self.value(rhs, Site::Temp)
            }
            ExprKind::Call { callee, args } => self.call(e, callee, args),
            ExprKind::MethodCall { recv, args, .. } => self.method_call(e, recv, args),
            // Not places here: their base is a temporary.
            ExprKind::Field { .. }
            | ExprKind::TupleField { .. }
            | ExprKind::Index { .. }
            | ExprKind::Unary { op: UnOp::Deref, .. } => {
                self.root(e)?;
                self.part_taken(e, site);
                Ok(())
            }
            _ => self.other_value(e, site),
        }
    }

    #[inline(never)]
    fn other_value(&mut self, e: &Expr, site: Site) -> R<()> {
        match &e.kind {
            ExprKind::Unit
            | ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Str(_)
            | ExprKind::Char(_)
            | ExprKind::Bool(_)
            | ExprKind::Path(_)
            | ExprKind::GenericPath { .. } => {}
            ExprKind::Tuple(items) => {
                self.parts(items.iter(), e.line)?;
            }
            ExprKind::Unary { expr, .. } => self.value(expr, Site::Temp)?,
            ExprKind::Assign { op, target, value } => {
                self.assign(op.is_some(), target, value, e)?
            }
            ExprKind::Closure { .. } => self.closure(e),
            ExprKind::Range { lo, hi } => {
                for end in [lo, hi].into_iter().flatten() {
                    self.value(end, Site::Temp)?;
                }
            }
            ExprKind::StructLit { fields, .. } => {
                self.parts(fields.iter().map(|f| &f.value), e.line)?;
            }
            ExprKind::Array(items) => {
                self.parts(items.iter(), e.line)?;
                // A collection never holds a borrow (section 26).
                if let Some(x) = items.iter().find(|x| self.holds(x)) {
                    let who = self.who(x);
                    let srcs = self.sources_for(x, &who)?;
                    let closure = self.is_closure(x);
                    return self.escapes(x.line, (&who, closure), &srcs, "go into a collection");
                }
            }
            ExprKind::Repeat { elem, count } => {
                self.value(elem, Site::Literal)?;
                self.value(count, Site::Temp)?;
            }
            ExprKind::If { links, otherwise } => self.if_chain(links, otherwise.as_ref(), site)?,
            ExprKind::IfLet { pat, scrutinee, then, otherwise } => {
                self.if_let(pat, scrutinee, then, otherwise.as_ref(), site)?
            }
            ExprKind::While { cond, body } => self.loop_body(Head::Cond(cond), body)?,
            ExprKind::WhileLet { pat, scrutinee, body } => {
                self.loop_body(Head::Let(pat, scrutinee), body)?
            }
            ExprKind::Loop { body } => self.loop_body(Head::Loop, body)?,
            ExprKind::For { mode, var_id, iter, body, .. } => {
                let var = self.t.program.bindings[var_id];
                let borrows = self.for_borrow(*mode, var, iter, e.line)?;
                self.loop_body(Head::For(var, *var_id, e.line), body)?;
                // The borrows end when the loop does, as a call's
                // arguments' end at the call: they are live in every
                // round, whether or not the round uses the variable.
                if !borrows.is_empty() {
                    self.emit(Event::Call { borrows, line: e.line });
                }
            }
            ExprKind::Match { scrutinee, arms } => self.match_expr(scrutinee, arms, site)?,
            ExprKind::Block(b) | ExprKind::Unsafe(b) => self.block(b, site)?,
            ExprKind::Return(v) => {
                if let Some(v) = v {
                    self.value(v, Site::Return)?;
                }
                self.leave((e.id, When::Exit), 0, 0);
                self.cur = None;
            }
            ExprKind::Break | ExprKind::Continue => {
                let lp = self.loops.last().expect("the checker keeps these in loops");
                let to = if matches!(e.kind, ExprKind::Break) { lp.exit } else { lp.head };
                let (depth, temps) = (lp.depth, lp.temps);
                self.leave((e.id, When::Exit), depth, temps);
                self.jump(to);
            }
            ExprKind::Try(_)
            | ExprKind::Cast { .. }
            | ExprKind::Binary { .. }
            | ExprKind::Call { .. }
            | ExprKind::MethodCall { .. }
            | ExprKind::Field { .. }
            | ExprKind::TupleField { .. }
            | ExprKind::Index { .. } => unreachable!("a chain's kind, which `value` takes"),
        }
        Ok(())
    }

    /// What a `for` runs over, worked out once before the loop, and the
    /// borrows the loop holds until it ends. A slice is borrowed by the
    /// loop's variable, `inout` by `for inout`, and each element is
    /// reached through it (section 25). An iterator is a value the loop
    /// takes; one that holds borrows (section 26) keeps them for the
    /// loop, since every round runs it.
    fn for_borrow(&mut self, mode: Mode, var: LocalId, iter: &Expr, line: usize) -> R<Vec<usize>> {
        if !matches!(self.t.types.get(&iter.id), Some(Ty::Slice(_))) {
            self.value(iter, Site::Temp)?;
            self.own(iter);
            if !self.holds(iter) {
                return Ok(Vec::new());
            }
            self.temp_outlived(iter)?;
            // A view of a temporary lasts the statement, which the loop is.
            let srcs = self.reaches(iter)?;
            return Ok(self.keep(srcs, Ends::Loop, line));
        }
        let kind = if mode == Mode::Inout { ProjKind::Exclusive } else { ProjKind::Shared };
        let mut srcs = if is_place(self.t, iter) {
            match self.root(iter)? {
                Root::Local(place) => {
                    vec![Held { fixed: self.through_field(iter), ..Held::new(place, kind) }]
                }
                _ => Vec::new(),
            }
        } else {
            self.value(iter, Site::Temp)?;
            self.temp_outlived(iter)?;
            if self.of_temp(iter, Temps::End) {
                self.of_temps.insert(var);
            }
            self.reaches(iter)?
        }
        .into_iter();
        // Of a view of one of several places, the variable is a view of the
        // first and holds the others, and the loop keeps them all.
        let Some(first) = srcs.next() else { return Ok(Vec::new()) };
        let q = self.project(Held { kind, ..first }, Some(var), true, line);
        self.projs[q].ends = Ends::Loop;
        let rest: Vec<Held> = srcs.collect();
        self.held.entry(var).or_default().extend(rest.iter().cloned());
        let mut borrows = self.keep(rest, Ends::Loop, line);
        borrows.push(q);
        Ok(borrows)
    }

    /// `x?`: takes `x`'s value. A `None` or an `Err` returns from the
    /// function, ending every scope (section 18).
    fn try_expr(&mut self, id: ExprId, x: &Expr) -> R<()> {
        self.value(x, Site::Temp)?;
        // An `Err` that holds a borrow takes it out of the function.
        let err = match self.ty(x) {
            Ty::Adt(id, args) if Some(*id) == self.t.result => args.get(1),
            _ => None,
        };
        if err.is_some_and(|e| self.t.holds_borrow(e)) {
            self.held_outside(x)?;
        }
        let from = self.cur;
        self.cur = self.fork(from);
        self.leave((id, When::Exit), 0, 0);
        self.cur = self.fork(from);
        Ok(())
    }

    /// A borrow-holding value the function returns.
    #[inline(never)]
    fn returned_holder(&mut self, e: &Expr) -> R<()> {
        // A literal's part escapes as a return does, which is all the
        // move check asks of the site.
        self.value(e, Site::Literal)?;
        self.held_outside(e)
    }

    /// `e` leaves the function (section 26): each borrow it holds must be of
    /// the parameter the function's `from` names, or come in through a
    /// `sink` parameter, passed through.
    fn held_outside(&mut self, e: &Expr) -> R<()> {
        let x = self.who(e);
        let srcs = self.sources_for(e, &x)?;
        // A `sink` parameter's own storage is the callee's (section 7):
        // only the borrows it holds pass through, never a view of what it
        // owns.
        let passed = |h: &Held| {
            h.callers && self.t.locals[h.place.root.0 as usize].kind == LocalKind::Param(Mode::Sink)
        };
        let out: Vec<Held> = srcs
            .iter()
            .filter(|h| !passed(h))
            .flat_map(|h| {
                let roots = self.roots(h.place.root).into_iter();
                roots.map(|r| Held::new(Place::local(r), h.kind))
            })
            .filter(|h| Some(h.place.root) != self.from)
            .collect();
        let x = (x.as_str(), self.is_closure(e));
        if out.is_empty() { Ok(()) } else { self.escapes(e.line, x, &out, "be returned") }
    }

    /// A slice the function returns, which must be a slice of the
    /// parameter its `from` names: reached from it through places, views
    /// held in locals, and calls that return views.
    fn returned_view(&mut self, e: &Expr) -> R<()> {
        // A view of memory the `from` parameter owns, which `unsafe` code
        // answers for: to the caller it is a view of that parameter.
        if let ExprKind::Call { callee, args } = &e.kind
            && matches!(memory::called(self.t, callee, args), Some(("slice", _)))
        {
            return args.iter().try_for_each(|a| self.value(&a.expr, Site::Temp));
        }
        if is_place(self.t, e) {
            if let Root::Local(place) = self.root(e)? {
                self.emit(Event::Use { place, how: Use::Read, line: e.line });
            }
        } else {
            self.value(e, Site::Temp)?;
        }
        let views = self.sources(e).unwrap_or_default();
        let from = self.from.expect("the checker lets only a function with `from` return a slice");
        let n = &self.t.program.locals[from.0 as usize].name;
        let mut roots = views.iter().flat_map(|h| self.roots(h.place.root));
        if !views.is_empty() && roots.all(|r| r == from) {
            // The caller writes through a view of an `inout` parameter.
            let writes = self.t.locals[from.0 as usize].kind == LocalKind::Param(Mode::Inout);
            let mut ways = views.iter().flat_map(|h| self.reached(h.place.root, h.fixed));
            if writes && ways.any(|(_, fixed)| fixed) {
                return self.err(
                    e.line,
                    format!(
                        "a view returned from `inout {n}` may be written, and this one may be of something read-only (a slice held in a field, a static or a `String`): return a struct that holds the view, or take `{n}` without `inout`"
                    ),
                );
            }
            return Ok(());
        }
        self.err(
            e.line,
            format!(
                "this function returns a view of `{n}` (`from {n}`), so what it returns must be a slice of `{n}`"
            ),
        )
    }

    /// The local a projection local's place starts from, followed back
    /// through the projections it was made from; any other local is its
    /// own.
    fn origin(&self, mut l: LocalId) -> LocalId {
        while let Some(p) = self.projs.iter().find(|p| p.local == Some(l) && !p.held) {
            l = p.place.root;
        }
        l
    }

    /// Every local whose own storage a borrow rooted at `l` may reach:
    /// followed back through the projection each local is a view by and,
    /// at every hop, the borrows it holds (section 26), as the exclusivity
    /// check keeps them live. A local that is no view, or may be one of a
    /// temporary, is one of them, whatever it also holds.
    fn roots(&self, l: LocalId) -> BTreeSet<LocalId> {
        self.reached(l, false).into_iter().map(|(l, _)| l).collect()
    }

    /// `roots`, each with whether a view on the way there is `fixed`, as
    /// what leads to `l` is.
    fn reached(&self, l: LocalId, fixed: bool) -> BTreeSet<(LocalId, bool)> {
        let mut out = BTreeSet::new();
        let mut seen = BTreeSet::from([(l, fixed)]);
        let mut work = vec![(l, fixed)];
        while let Some((at, fixed)) = work.pop() {
            let viewed = self.projs.iter().find(|p| p.local == Some(at) && !p.held);
            let viewed = viewed.map(|p| (p.place.root, fixed || p.fixed));
            if viewed.is_none() || self.of_temps.contains(&at) {
                out.insert((at, fixed));
            }
            let held = self.held.get(&at).into_iter().flatten();
            let held = held.map(|h| (h.place.root, fixed || h.fixed));
            work.extend(viewed.into_iter().chain(held).filter(|r| seen.insert(*r)));
        }
        out
    }

    /// The argument that call `e`, which returns a view (section 19),
    /// views, and the mode it is passed in.
    fn lent<'e>(&self, e: &'e Expr) -> Option<(&'e Expr, Mode)> {
        let (n, mode) = self.t.lends(e)?;
        let arg = match &e.kind {
            ExprKind::MethodCall { recv, .. } if n == 0 => &**recv,
            ExprKind::MethodCall { args, .. } => &args[n - 1].expr,
            ExprKind::Call { args, .. } => &args[n].expr,
            _ => unreachable!("only a call returns a view"),
        };
        Some((arg, mode))
    }

    /// A place expression used as `usage` says.
    fn operand(&mut self, e: &Expr, usage: Usage) -> R<()> {
        if !is_place(self.t, e) {
            return self.temporary(e, usage);
        }
        self.place_operand(e, usage)
    }

    /// An operand that is not a place: a value, which a receiver of a
    /// chain of calls is, so this frame is kept apart from the place's
    /// (detrytus #164).
    fn temporary(&mut self, e: &Expr, usage: Usage) -> R<()> {
        // A view passed straight to a call is borrowed for it, as a slice
        // expression would be (section 19), and so is what a view leads
        // to, unless it is read at once.
        let borrow = match usage {
            Usage::Value(_) => None,
            Usage::Borrow => kept(self.t, self.ty(e)).then_some(ProjKind::Shared),
            Usage::Exclusive(kind) => Some(kind),
        };
        let slice = matches!(self.ty(e), Ty::Slice(_));
        if let Some(kind) = borrow
            && (slice || matches!(storage(self.t, e), Storage::View(_)))
        {
            if slice {
                self.value(e, Site::Temp)?
            } else {
                self.root(e).map(|_| ())?
            }
            for h in self.reaches(e)?.into_iter().filter(|h| !h.callers) {
                self.arg_borrow(Held { kind, ..h }, e.line);
            }
            return Ok(());
        }
        match usage {
            // Who takes the value owns it.
            Usage::Value(site) => self.value(e, site),
            // A part of a temporary is looked at where it is.
            Usage::Borrow if is_part(e) => self.root(e).map(|_| ()),
            _ => {
                self.value(e, Site::Temp)?;
                self.own(e);
                Ok(())
            }
        }
    }

    #[inline(never)]
    fn place_operand(&mut self, e: &Expr, usage: Usage) -> R<()> {
        let root = self.root(e)?;
        let ty = self.ty(e).clone();
        // A slice is a view: using it reads what it views.
        let copy = self.t.is_copy(&ty, self.def) || matches!(ty, Ty::Slice(_));
        match (usage, root) {
            (Usage::Value(_), Root::Local(place)) if copy => {
                self.emit(Event::Use { place, how: Use::Read, line: e.line });
            }
            (Usage::Value(site), Root::Local(place)) => {
                let site = match site {
                    Site::Assign if self.depth_of(place.root) > self.assign_into => Site::AssignOut,
                    s => s,
                };
                let how = Use::Move(site, Some((e.id, When::Moved)));
                self.emit(Event::Use { place, how, line: e.line });
            }
            (Usage::Value(_), Root::Static(name)) if !copy => {
                return self.err(e.line, format!("the static `{name}` cannot be moved out of: a static lives for the whole program"));
            }
            (Usage::Value(_), Root::Deref) if !copy => {
                return self.err(
                    e.line,
                    format!(
                        "a `{}` cannot be moved out of a raw pointer's target, which is borrowed",
                        crate::types::name(&ty, &self.t.program)
                    ),
                );
            }
            // A primitive goes by value; anything else, a Copy array or
            // struct included, is borrowed for the call (section 7).
            (Usage::Borrow, Root::Local(place)) if !kept(self.t, &ty) => {
                self.emit(Event::Use { place, how: Use::Read, line: e.line });
            }
            (Usage::Borrow, Root::Local(place)) => self.arg_borrow(Held::shared(place), e.line),
            (Usage::Exclusive(kind), Root::Local(place)) => {
                self.arg_borrow(Held::new(place, kind), e.line)
            }
            _ => {}
        }
        Ok(())
    }

    fn arg_borrow(&mut self, h: Held, line: usize) {
        let n = self.project(h, None, false, line);
        self.calls.last_mut().expect("arguments belong to a call").push(n);
    }

    /// Where place expression `e` leads; the expressions inside it (an
    /// index, a temporary base) are lowered on the way.
    fn root(&mut self, e: &Expr) -> R<Root> {
        self.inside(e)?;
        Ok(self.place_of(e))
    }

    /// Lowers what place expression `e` works out on the way to its
    /// place: indices, a temporary base, a pointer.
    fn inside(&mut self, e: &Expr) -> R<()> {
        match &e.kind {
            ExprKind::Path(_) => Ok(()),
            ExprKind::Field { expr, .. } | ExprKind::TupleField { expr, .. } => self.base(expr),
            ExprKind::Index { expr, index } => {
                self.base(expr)?;
                self.indexed(expr, index)
            }
            ExprKind::Unary { op: UnOp::Deref, expr } if self.is_box(expr) => self.base(expr),
            ExprKind::Unary { op: UnOp::Deref, expr } => self.value(expr, Site::Temp),
            _ => self.value(e, Site::Temp),
        }
    }

    /// The base of a field or element, a place or a temporary, lowered.
    /// A part read off a block's value is read after the block ends.
    fn base(&mut self, e: &Expr) -> R<()> {
        if is_place(self.t, e) {
            return self.inside(e);
        }
        if is_part(e) {
            // A part of a temporary, looked through where it is.
            self.inside(e)?;
        } else {
            self.value(e, Site::Temp)?;
            self.own(e);
        }
        self.temp_outlived(e)
    }

    /// Where place expression `e` leads, lowering nothing.
    fn place_of(&self, e: &Expr) -> Root {
        let base = |b: &Expr| if is_place(self.t, b) { self.place_of(b) } else { Root::Temp };
        match &e.kind {
            ExprKind::Path(p) => match self.t.program.uses[&e.id] {
                Def::Local(l) => Root::Local(Place::local(l)),
                Def::Static(_) => Root::Static(p.join("::")),
                _ => Root::Temp,
            },
            ExprKind::Field { expr, name } => self.extend(base(expr), Step::Field(name.clone())),
            ExprKind::TupleField { expr, index } => {
                self.extend(base(expr), Step::Field(index.to_string()))
            }
            ExprKind::Index { expr, index } => {
                let step = match &index.kind {
                    ExprKind::Range { .. } => Step::Slice,
                    _ => Step::Index(constant_index(self.t, index)),
                };
                self.extend(base(expr), step)
            }
            ExprKind::Unary { op: UnOp::Deref, expr } if self.is_box(expr) => {
                self.extend(base(expr), Step::Deref)
            }
            ExprKind::Unary { op: UnOp::Deref, .. } => Root::Deref,
            _ => Root::Temp,
        }
    }

    fn is_box(&self, e: &Expr) -> bool {
        self.t.adts.boxed(self.ty(e)).is_some()
    }

    fn extend(&self, base: Root, step: Step) -> Root {
        match base {
            Root::Local(mut p) => {
                p.steps.push(step);
                Root::Local(p)
            }
            other => other,
        }
    }

    fn assign(&mut self, compound: bool, target: &Expr, value: &Expr, e: &Expr) -> R<()> {
        let (line, at) = (e.line, (e.id, When::Old));
        let saved = self.assign_into;
        self.assign_into = self.target_depth(target);
        let r = self.value(value, if compound { Site::Temp } else { Site::Assign });
        self.assign_into = saved;
        r?;
        let made = self.own(value);
        let root = self.root(target)?;
        if let Root::Local(place) = &root {
            let how = if compound { Set::Compound } else { Set::Assign };
            self.emit(Event::Set { place: place.clone(), how, line, at });
        } else if self.needs_drop(self.ty(target)) {
            self.emit(Event::Old(at, self.ty(target).clone()));
        }
        self.take(made, line);
        if self.holds(value) {
            self.assign_holder(&root, target, value, line, None)?;
        }
        Ok(())
    }

    /// `target = value` of a borrow-holding value (section 26): one made
    /// in a block inside the binding's is refused, and the binding holds
    /// what the value holds. `via`: the call that may make the
    /// assignment, and the place it may make it to.
    fn assign_holder(
        &mut self,
        root: &Root,
        target: &Expr,
        value: &Expr,
        line: usize,
        via: Option<(&str, &str)>,
    ) -> R<()> {
        let x = self.who(value);
        let srcs = self.sources_for(value, &x)?;
        let made_in = match self.place_of(value) {
            Root::Local(p) if is_place(self.t, value) => self.depth_of(p.root),
            _ => self.scopes.len() - 1,
        };
        let by = via.map_or(String::new(), |(f, y)| format!(": `{f}` may store it in `{y}`"));
        // A parameter outlives the call, and its caller cannot see what
        // is put in it; nor can a closure's maker see what is put in a
        // capture. A binding matched out of either writes through to it.
        let origin = match root {
            Root::Local(p) => Some(self.origin(p.root)),
            _ => None,
        };
        let into_capture = origin.is_some_and(|o| self.captured.contains(&o));
        let into_param =
            origin.is_some_and(|o| matches!(self.t.locals[o.0 as usize].kind, LocalKind::Param(_)));
        if !srcs.is_empty() && (into_capture || into_param) {
            let x = (x.as_str(), self.is_closure(value));
            let to = if into_capture { "a capture" } else { "a parameter" };
            return self.escapes(value.line, x, &srcs, &format!("be assigned to {to}{by}"));
        }
        if !srcs.is_empty() && made_in > self.target_depth(target) {
            return self.escapes(
                value.line,
                (&x, self.is_closure(value)),
                &srcs,
                &format!("be assigned to a binding declared outside its block{by}"),
            );
        }
        if let Root::Local(p) = root {
            self.hold(p.root, srcs, line)?;
        }
        Ok(())
    }

    /// The scope depth of the open scope that declares `l`.
    fn depth_of(&self, l: LocalId) -> usize {
        self.scopes.iter().rposition(|s| s.contains(&l)).unwrap_or(0)
    }

    /// The depth of the binding an assignment writes; a static's or a
    /// pointer's target counts as outside every block.
    fn target_depth(&self, target: &Expr) -> usize {
        match &target.kind {
            ExprKind::Path(_) => match self.t.program.uses.get(&target.id) {
                Some(Def::Local(l)) => self.depth_of(*l),
                _ => 0,
            },
            ExprKind::Field { expr, .. } | ExprKind::Index { expr, .. } => self.target_depth(expr),
            _ => 0,
        }
    }

    // --- calls -----------------------------------------------------------------

    fn call(&mut self, e: &Expr, callee: &Expr, args: &[Arg]) -> R<()> {
        // A debug assert runs only in some builds (docs/tryst.md section
        // 9): a branch that may be skipped, as `if checks { .. }`. What it
        // assigns is then only maybe assigned after it, what it moves
        // maybe moved, and a panic in it does not end the path.
        if let Some(Def::Builtin("debug_assert" | "debug_assert_eq")) =
            self.t.program.uses.get(&callee.id)
        {
            let from = self.cur;
            self.cur = self.fork(from);
            self.plain_call(e, callee, args)?;
            let ran = self.cur;
            let skipped = self.fork(from);
            self.join(&[ran, skipped]);
            return Ok(());
        }
        self.plain_call(e, callee, args)
    }

    /// A call that runs wherever control reaches it.
    fn plain_call(&mut self, e: &Expr, callee: &Expr, args: &[Arg]) -> R<()> {
        if let Some(sig) = self.t.value_calls.get(&e.id) {
            return self.value_call(e, callee, args, sig);
        }
        let modes: Vec<(Mode, Site)> = match self.t.program.uses[&callee.id] {
            // A trait method called by path takes its receiver first
            // (`Store::load(inout s, 1)`).
            def @ (Def::Fn(_) | Def::Method(..) | Def::TraitMethod(..)) => {
                let sig = &self.t.sigs[&def];
                let receiver = sig.receiver.iter().map(|r| r.0);
                receiver.chain(sig.params.iter().map(|p| p.mode)).map(|m| (m, Site::Sink)).collect()
            }
            // A variant's values are moved into it, as a literal's.
            Def::Variant(..) => args.iter().map(|_| (Mode::Sink, Site::Literal)).collect(),
            Def::Builtin("put") => vec![(Mode::Let, Site::Temp), (Mode::Sink, Site::Sink)],
            // Only the writer `write` takes is `inout`.
            _ => args
                .iter()
                .map(|a| (if a.inout { Mode::Inout } else { Mode::Let }, Site::Temp))
                .collect(),
        };
        self.memory_builtin(callee, args, e.line)?;
        self.calls.push(Vec::new());
        self.passed.push(Vec::new());
        for (a, (m, site)) in args.iter().zip(&modes) {
            self.arg(&a.expr, *m, *site)?;
        }
        self.finish_call(e)?;
        let def = self.t.program.uses[&callee.id];
        let unseen = self.unseen(def);
        let args: Vec<_> = args.iter().map(|a| &a.expr).zip(modes.iter().map(|m| m.0)).collect();
        self.unseen_writes(&args, &unseen, &self.callee_name(def), e.line)
    }

    /// What a memory builtin called here may not do (section 30).
    #[inline(never)]
    fn memory_builtin(&self, callee: &Expr, args: &[Arg], line: usize) -> R<()> {
        let Some((b, ty)) = memory::called(self.t, callee, args) else { return Ok(()) };
        if b == "slice" {
            return self.err(
                line,
                "`builtin::slice` is only the result of a function with `from`, whose view it is (section 30)".into(),
            );
        }
        match memory::refused_move(self.t, &format!("`builtin::{b}`"), b, ty) {
            Some(why) => self.err(line, why),
            None => Ok(()),
        }
    }

    /// A call of a value (section 24): `Fn` borrows it for the call,
    /// `FnMut` borrows it exclusively, `FnOnce` uses it up.
    fn value_call(
        &mut self,
        e: &Expr,
        callee: &Expr,
        args: &[Arg],
        sig: &crate::check::FnSig,
    ) -> R<()> {
        self.calls.push(Vec::new());
        self.passed.push(Vec::new());
        let mut taken = None;
        match sig.kind {
            FnKind::Fn => self.operand(callee, Usage::Borrow)?,
            FnKind::FnMut => self.operand(callee, Usage::Exclusive(ProjKind::Exclusive))?,
            FnKind::FnOnce => taken = self.called_once(callee)?,
        }
        self.temp_outlived(callee)?;
        self.argument_holds(callee, taken.is_some())?;
        for (a, (m, _)) in args.iter().zip(&sig.params) {
            self.arg(&a.expr, *m, Site::Sink)?;
        }
        if let Some(place) = taken {
            self.take_called(place, callee.id, callee.line);
        }
        self.finish_call(e)?;
        // A closure written outside generic code has its body checked at
        // these types; any other value (a type parameter with an `Fn`
        // bound, a closure of generic code) may be generic code.
        let seen =
            matches!(self.t.types.get(&callee.id), Some(Ty::Closure(_, ts)) if ts.is_empty());
        let args: Vec<_> =
            args.iter().map(|a| &a.expr).zip(sig.params.iter().map(|p| p.0)).collect();
        let unseen = vec![!seen; args.len()];
        self.unseen_writes(&args, &unseen, &self.who(callee), e.line)
    }

    fn method_call(&mut self, e: &Expr, recv: &Expr, args: &[Arg]) -> R<()> {
        self.calls.push(Vec::new());
        self.passed.push(Vec::new());
        let def = self.t.methods.get(&e.id).copied();
        let params = match &def {
            Some(def) => {
                let sig = &self.t.sigs[def];
                let (mode, _) = sig.receiver.expect("a method call calls a method");
                match mode {
                    Mode::Let => self.operand(recv, Usage::Borrow)?,
                    Mode::Inout => self.operand(recv, Usage::Exclusive(ProjKind::Reserved))?,
                    Mode::Sink => {
                        self.operand(recv, Usage::Value(Site::Sink))?;
                        self.pass(recv);
                    }
                }
                self.temp_outlived(recv)?;
                self.argument_holds(recv, mode == Mode::Sink)?;
                sig.params.iter().map(|p| p.mode).collect()
            }
            // `len` on an array or slice, `clone`, and the methods on
            // primitives (section 20): they read the receiver and the
            // arguments.
            None => {
                self.operand(recv, Usage::Borrow)?;
                vec![Mode::Let; args.len()]
            }
        };
        for (a, m) in args.iter().zip(&params) {
            self.arg(&a.expr, *m, Site::Sink)?;
        }
        self.finish_call(e)?;
        let Some(def) = def else { return Ok(()) };
        let recv_mode = self.t.sigs[&def].receiver.expect("a method call calls a method").0;
        let all = std::iter::once(recv).chain(args.iter().map(|a| &a.expr));
        let args: Vec<_> = all.zip(std::iter::once(recv_mode).chain(params)).collect();
        self.unseen_writes(&args, &self.unseen(def), &self.callee_name(def), e.line)
    }

    /// For each of `def`'s arguments, receiver first: whether its body
    /// cannot see what that argument holds, as where the parameter's
    /// type is generic (an `impl`'s parameter, a trait's `Self`, the
    /// function's own): there no type parameter holds a borrow.
    fn unseen(&self, def: Def) -> Vec<bool> {
        let Some(sig) = self.t.sigs.get(&def) else { return Vec::new() };
        let receiver = sig.receiver.map(|_| match def {
            Def::Method(imp, _) => crate::types::is_generic(&self.t.impl_self[&imp]),
            _ => true,
        });
        receiver
            .into_iter()
            .chain(sig.params.iter().map(|p| crate::types::is_generic(&p.ty)))
            .collect()
    }

    fn callee_name(&self, def: Def) -> String {
        self.t.sigs.get(&def).map_or(String::new(), |s| s.name.clone())
    }

    /// A call of code that cannot see what an `inout` argument holds
    /// (`unseen`) may put any `sink` argument that holds a borrow in it,
    /// as `target = value` would (section 26): each such pair is checked
    /// and held so, after the call.
    fn unseen_writes(
        &mut self,
        args: &[(&Expr, Mode)],
        unseen: &[bool],
        callee: &str,
        line: usize,
    ) -> R<()> {
        for (&(target, m), &blind) in args.iter().zip(unseen) {
            if m != Mode::Inout || !blind || !self.holds(target) {
                continue;
            }
            // A temporary ends with its statement, a static is never a
            // holder, and a write through a pointer is not tracked.
            let root = self.place_of(target);
            let Root::Local(p) = &root else { continue };
            let name = self.t.program.locals[p.root.0 as usize].name.clone();
            for &(value, vm) in args {
                let borrows = self.borrows(value);
                if vm == Mode::Sink && borrows {
                    self.assign_holder(&root, target, value, line, Some((callee, &name)))?;
                }
            }
        }
        Ok(())
    }

    fn arg(&mut self, e: &Expr, m: Mode, site: Site) -> R<()> {
        match m {
            Mode::Let => self.operand(e, Usage::Borrow)?,
            Mode::Inout => self.operand(e, Usage::Exclusive(ProjKind::Exclusive))?,
            Mode::Sink => {
                self.value(e, site)?;
                self.pass(e);
            }
        }
        self.temp_outlived(e)?;
        self.argument_holds(e, m == Mode::Sink)?;
        Ok(())
    }

    /// A closure made: what it moves in is moved here, and what it
    /// borrows is read here, then borrowed by whatever holds the closure
    /// (a local, a value, a call) for as long as that does.
    fn closure(&mut self, e: &Expr) {
        let Ty::Closure(c, _) = self.ty(e) else { unreachable!("a closure's type") };
        for k in &self.t.adts.closures[c.0 as usize].captures {
            let how = match k.mode {
                CaptureMode::Move => Use::Move(Site::Literal, Some((e.id, When::Moved))),
                CaptureMode::Let | CaptureMode::Copy | CaptureMode::Inout => Use::Read,
            };
            self.emit(Event::Use { place: Place::local(k.place), how, line: e.line });
        }
    }

    fn finish_call(&mut self, e: &Expr) -> R<()> {
        let passed = self.passed.pop().expect("pushed by the call");
        self.take(passed, e.line);
        let borrows = self.calls.pop().expect("pushed by the call");
        self.emit(Event::Call { borrows, line: e.line });
        // A generic function's array of its parameter, at a type that
        // holds a borrow, is a collection of them.
        if let Some(el) = self.t.collected_borrow(self.ty(e)) {
            let who = crate::types::name(&el, &self.t.program);
            let srcs = self.sources_for(e, &who)?;
            let closure = matches!(el, Ty::Closure(..));
            return self.escapes(e.line, (&who, closure), &srcs, "go into a collection");
        }
        // `panic` and its kind do not come back.
        if *self.ty(e) == Ty::Never {
            self.cur = None;
        }
        Ok(())
    }

    // --- control flow --------------------------------------------------------

    fn if_chain(&mut self, links: &[IfLink], otherwise: Option<&Block>, site: Site) -> R<()> {
        let mut ends = Vec::new();
        for link in links {
            self.open(link.cond.id);
            self.value(&link.cond, Site::Temp)?;
            self.close(link.cond.id);
            let from = self.cur;
            self.cur = self.fork(from);
            self.block(&link.then, site)?;
            ends.push(self.cur);
            self.cur = self.fork(from);
        }
        if let Some(b) = otherwise {
            self.block(b, site)?;
        }
        ends.push(self.cur);
        self.join(&ends);
        Ok(())
    }

    /// `if let`: a `match` with the pattern and a wildcard (section 18).
    fn if_let(
        &mut self,
        pat: &Pattern,
        scrutinee: &Expr,
        then: &Block,
        otherwise: Option<&Block>,
        site: Site,
    ) -> R<()> {
        self.open(scrutinee.id);
        let m = self.matched(scrutinee)?;
        let from = self.cur;
        self.cur = self.fork(from);
        self.scopes.push(Vec::new());
        self.bind_pattern(&m, pat)?;
        self.block(then, site)?;
        self.close_scope(pat.id);
        self.end_temps((pat.id, When::Subject));
        let matched = self.cur;
        self.cur = self.fork(from);
        if let Some(b) = otherwise {
            self.block(b, site)?;
        }
        self.end_temps((scrutinee.id, When::Fail));
        self.shut();
        let other = self.cur;
        self.join(&[matched, other]);
        Ok(())
    }

    /// A loop whose rounds start as `start` says. The head is where each
    /// round starts; any loop but `loop` may leave from it, any loop by
    /// `break`.
    fn loop_body(&mut self, start: Head, body: &Block) -> R<()> {
        let head = self.node();
        self.jump(head);
        self.cur = Some(head);
        let temps = self.open.len();
        let matched = match start {
            Head::Cond(c) => {
                self.open(c.id);
                self.value(c, Site::Temp)?;
                self.close(c.id);
                None
            }
            Head::Let(pat, scrutinee) => {
                self.open(scrutinee.id);
                Some((pat, self.matched(scrutinee)?))
            }
            Head::Loop | Head::For(..) => None,
        };
        let exit = self.node();
        let test = self.cur;
        match start {
            Head::Loop => {}
            Head::Let(_, scrutinee) => {
                self.cur = self.fork(test);
                self.end_temps((scrutinee.id, When::Fail));
                self.jump(exit);
            }
            Head::Cond(_) | Head::For(..) => self.edge(test, exit),
        }
        self.cur = self.fork(test);
        self.loops.push(Loop { head, exit, depth: self.scopes.len(), temps });
        self.scopes.push(Vec::new());
        if let Head::For(v, id, line) = start {
            self.declare(v, (id, When::Bound));
            self.bind(v, line, (id, When::Bound));
        }
        if let Some((pat, m)) = &matched {
            self.bind_pattern(m, pat)?;
        }
        self.block(body, Site::Temp)?;
        // `while` and `loop` have no names of their own.
        let scope = match start {
            Head::For(_, id, _) => id,
            Head::Let(pat, _) => pat.id,
            Head::Cond(_) | Head::Loop => body.id,
        };
        self.close_scope(scope);
        if let Some((pat, _)) = matched {
            self.end_temps((pat.id, When::Subject));
            self.shut();
        }
        self.loops.pop();
        self.jump(head);
        self.cur = Some(exit);
        Ok(())
    }

    fn match_expr(&mut self, scrutinee: &Expr, arms: &[Arm], site: Site) -> R<()> {
        self.open(scrutinee.id);
        let m = self.matched(scrutinee)?;
        // Where the next arm's pattern is tried: after the subject, and
        // after each guard that was false.
        let mut from = self.cur;
        let mut ends = Vec::new();
        for arm in arms {
            self.cur = self.fork(from);
            if let Some(g) = &arm.guard {
                self.guard(&m, &arm.pat, g)?;
                let answered = self.cur;
                self.join(&[from, answered]);
                from = self.cur;
                self.cur = self.fork(answered);
            }
            self.scopes.push(Vec::new());
            self.bind_pattern(&m, &arm.pat)?;
            self.open(arm.body.id);
            self.value(&arm.body, site)?;
            self.close(arm.body.id);
            self.close_scope(arm.pat.id);
            self.end_temps((arm.pat.id, When::Subject));
            ends.push(self.cur);
        }
        self.shut();
        self.join(&ends);
        Ok(())
    }

    /// The guard `g` of the arm with pattern `pat`. What is matched, `m`, is
    /// borrowed until it has answered, whether `pat` names a part or not:
    /// the arm, or one after it, still has to find it there. The names are
    /// views of their own, which end with the guard, and nothing moves.
    fn guard(&mut self, m: &Matched, pat: &Pattern, g: &Expr) -> R<()> {
        let whole = match &m.root {
            Root::Local(p) => vec![Held::shared(p.clone())],
            // What a view leads to, and what a value made for the match
            // holds; the value itself no code can name.
            Root::Temp => m.within.iter().chain(&m.held).map(looked_at).collect(),
            Root::Static(_) | Root::Deref => Vec::new(),
        };
        let kept = self.keep(whole, Ends::Expr, g.line);
        self.scopes.push(Vec::new());
        let mut found = Vec::new();
        bindings(self.t, pat, Vec::new(), &mut found);
        let pairs = &self.t.program.guard_names[&pat.id];
        for b in &mut found {
            let own = pairs.iter().find(|(l, _)| *l == b.local);
            b.local = own.expect("each name has one for the guard").1;
        }
        self.bind_names(m, found, g.id)?;
        self.open(g.id);
        self.value(g, Site::Temp)?;
        self.close(g.id);
        self.close_scope(g.id);
        self.used(kept, g.line);
        Ok(())
    }

    /// What a `match`, `if let`, `while let` or `let` pattern takes apart:
    /// a place, read where it is, or a temporary, with where it is if it
    /// owns its value.
    fn scrutinee(&mut self, e: &Expr) -> R<(Root, Option<Place>)> {
        if !is_place(self.t, e) {
            if is_part(e) {
                self.root(e)?;
            } else {
                self.value(e, Site::Temp)?;
                self.own(e);
            }
            return Ok((Root::Temp, self.temp_place(e)));
        }
        let root = self.root(e)?;
        if let Root::Local(p) = &root {
            self.emit(Event::Use { place: p.clone(), how: Use::Read, line: e.line });
        }
        Ok((root, None))
    }

    /// `scrutinee`, with what a temporary that holds a borrow holds: its
    /// bindings hold it in turn (section 26).
    fn matched(&mut self, e: &Expr) -> R<Matched> {
        let (root, temp) = self.scrutinee(e)?;
        let held = match root {
            Root::Temp if self.holds(e) => self.sources_for(e, &self.who(e))?,
            _ => Vec::new(),
        };
        let within = match root {
            Root::Temp if matches!(storage(self.t, e), Storage::View(_)) => self.reaches(e)?,
            _ => Vec::new(),
        };
        let of_temp = self.of_temp(e, Temps::End);
        let fixed = self.through_field(e);
        Ok(Matched { root, temp, held, within, of_temp, fixed })
    }

    /// Declares the names `pat` binds in the open scope, each given its
    /// part of what is matched.
    fn bind_pattern(&mut self, m: &Matched, pat: &Pattern) -> R<()> {
        let mut found = Vec::new();
        bindings(self.t, pat, Vec::new(), &mut found);
        self.bind_names(m, found, pat.id)
    }

    /// Declares `names`, each given its part of `m`, at node `at`.
    fn bind_names(&mut self, m: &Matched, names: Vec<Bound>, at: ExprId) -> R<()> {
        for b in &names {
            self.take_part(m, b, at)?;
        }
        for b in names {
            self.declare(b.local, (at, When::Bound));
            self.bind(b.local, b.line, (at, When::Bound));
        }
        Ok(())
    }

    /// What binding `l` gets of the matched place (section 5): an owned
    /// part moves or copies into it; a borrowed one is projected.
    fn take_part(&mut self, m: &Matched, b: &Bound, pat: ExprId) -> R<()> {
        let (l, line) = (b.local, b.line);
        // An owned part that holds a borrow holds what the whole held.
        let owned = self.t.locals[l.0 as usize].kind == LocalKind::Pattern(Hold::Owned);
        if owned && self.holder(&self.t.locals[l.0 as usize].ty) {
            let srcs = match &m.root {
                Root::Local(p) => self.held_by(p.root),
                _ => m.held.clone(),
            };
            self.hold(l, srcs, line)?;
        }
        let local = &self.t.locals[l.0 as usize];
        // A `Copy` part of more than a register or two is looked at where it
        // is, so it is borrowed; but the name is a value of its own, as a
        // copy is, and no view of it is one of what it came from.
        let is_copy = self.t.is_copy(&local.ty, self.def);
        let copy = is_copy && (owned || !kept(self.t, &local.ty));
        if (m.of_temp || is_copy) && !owned && !copy {
            self.of_temps.insert(l);
        }
        if let (Some((first, rest)), false) = (m.within.split_first(), copy) {
            self.project(first.clone(), Some(l), true, line);
            return self.hold(l, rest.to_vec(), line);
        }
        let from = match (&m.root, &m.temp) {
            (Root::Local(p), _) => p,
            (_, Some(p)) if owned && !copy => p,
            _ => return Ok(()),
        };
        // Alternatives that find it in different variants each move their
        // own part, and the value has only one of them.
        if owned && b.cut && self.needs_drop(&local.ty) {
            return self.take_alternatives(from, b, pat);
        }
        let p = from;
        let mut place = p.clone();
        place.steps.extend(b.steps.iter().cloned());
        let hold = match local.kind {
            LocalKind::Pattern(h) => h,
            _ => unreachable!("a pattern binds a pattern local"),
        };
        match hold {
            Hold::Owned => {
                let at = Some((pat, When::Bound));
                let how = if copy { Use::Read } else { Use::Move(Site::Bind, at) };
                self.emit(Event::Use { place, how, line });
            }
            Hold::Exclusive => {
                self.project(
                    Held { fixed: m.fixed, ..Held::new(place, ProjKind::Exclusive) },
                    Some(l),
                    b.cut,
                    line,
                );
            }
            Hold::Shared if copy => self.emit(Event::Use { place, how: Use::Read, line }),
            Hold::Shared => {
                self.project(Held { fixed: m.fixed, ..Held::shared(place) }, Some(l), b.cut, line);
            }
        }
        Ok(())
    }
}

/// What a pattern takes apart: where it is, and for a temporary, the
/// borrows it holds.
struct Matched {
    root: Root,
    /// A temporary that owns its value, or the part of one matched.
    temp: Option<Place>,
    held: Vec<Held>,
    /// For a part reached through a view, what the view reaches.
    within: Vec<Held>,
    /// A part of it may be one of a temporary.
    of_temp: bool,
    /// It is reached through a slice held in a field.
    fixed: bool,
}

/// A name a pattern binds.
struct Bound {
    local: LocalId,
    /// The path from the matched value to its part.
    steps: Vec<Step>,
    /// The path in each alternative, each once.
    paths: Vec<Vec<Step>>,
    /// Bound in alternatives at different parts: `steps` is their common
    /// part, which holds the binding's part without being it.
    cut: bool,
    line: usize,
}

/// `h` as a guard has it: to look at, however it is held.
fn looked_at(h: &Held) -> Held {
    Held { kind: ProjKind::Shared, ..h.clone() }
}

/// The names pattern `p` binds, each with the path from the matched value
/// to its part. A name bound in each alternative of `a | b` gets the part
/// common to all of them.
fn bindings(t: &Typed, p: &Pattern, path: Vec<Step>, out: &mut Vec<Bound>) {
    match &p.kind {
        // A tuple's elements are its fields `0`, `1`, ..; a `..` only
        // ends the list.
        PatKind::Elems { pats, .. } => {
            for (k, q) in pats.iter().enumerate() {
                let mut sub = path.clone();
                sub.push(Step::Field(k.to_string()));
                bindings(t, q, sub, out);
            }
        }
        PatKind::Bind(_) => {
            let Some(&l) = t.program.bindings.get(&p.id) else { return };
            match out.iter_mut().find(|b| b.local == l) {
                Some(b) => {
                    if !b.paths.contains(&path) {
                        b.paths.push(path.clone());
                    }
                    if b.steps != path {
                        let common = b.steps.iter().zip(&path).take_while(|(x, y)| x == y).count();
                        b.steps.truncate(common);
                        b.cut = true;
                    }
                }
                None => {
                    let paths = vec![path.clone()];
                    out.push(Bound { local: l, steps: path, paths, cut: false, line: p.line });
                }
            }
        }
        PatKind::Tuple { pats, .. } => {
            let Def::Variant(e, i) = t.program.uses[&p.id] else { unreachable!("a variant") };
            for (q, f) in pats.iter().zip(&t.adts.enums[&e][i]) {
                let mut sub = path.clone();
                sub.push(Step::Variant(i, f.name.clone()));
                bindings(t, q, sub, out);
            }
        }
        PatKind::Struct { fields, .. } => {
            let variant = match t.program.uses[&p.id] {
                Def::Variant(_, i) => Some(i),
                _ => None,
            };
            for fp in fields {
                let mut sub = path.clone();
                sub.push(match variant {
                    Some(i) => Step::Variant(i, fp.name.clone()),
                    None => Step::Field(fp.name.clone()),
                });
                bindings(t, &fp.pat, sub, out);
            }
        }
        PatKind::Or(alts) => {
            for alt in alts {
                bindings(t, alt, path.clone(), out);
            }
        }
        PatKind::Wild
        | PatKind::Bool(_)
        | PatKind::Int(_)
        | PatKind::Range { .. }
        | PatKind::Path(_) => {}
    }
}

/// What a walk for what a value views does at a view of a temporary.
#[derive(Clone, Copy)]
enum Temps {
    /// The value outlasts the statement, and so every temporary.
    End,
    /// The value is used in its statement, which they last.
    Last,
    /// As `Last`, but the value is a block's, and its temporaries were
    /// dropped at the block's end (section 29).
    Tail,
}

impl Temps {
    /// For the last expression of a block, or an arm's.
    fn in_tail(self) -> Temps {
        match self {
            Temps::End => Temps::End,
            Temps::Last | Temps::Tail => Temps::Tail,
        }
    }
}

/// How a view holds what it views: as the `from` parameter's mode does.
fn view_kind(mode: Mode) -> ProjKind {
    match mode {
        Mode::Inout => ProjKind::Exclusive,
        Mode::Let | Mode::Sink => ProjKind::Shared,
    }
}

/// Whether `e` is a slice expression `x[i..j]`.
fn is_range_index(e: &Expr) -> bool {
    matches!(&e.kind, ExprKind::Index { index, .. } if matches!(index.kind, ExprKind::Range { .. }))
}

/// A block's last expression, which gives its value.
fn tail(b: &Block) -> Option<&Expr> {
    b.tail.as_deref()
}

/// Whether `e` gives the value of one of its parts, which the check of a
/// returned view then looks at instead.
fn passes_on(e: &Expr) -> bool {
    matches!(
        e.kind,
        ExprKind::Block(_)
            | ExprKind::Unsafe(_)
            | ExprKind::If { .. }
            | ExprKind::IfLet { .. }
            | ExprKind::Match { .. }
    )
}
