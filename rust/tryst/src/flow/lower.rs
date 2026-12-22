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

use std::collections::{BTreeSet, HashMap};

use super::{Cfg, Event, Node, Place, Proj, ProjKind, Set, Site, Step, Use};
use crate::Error;
use crate::check::{Hold, LocalKind, Typed, compares, constant_index, is_place};
use crate::resolve::{Def, LocalId};
use crate::syntax::*;
use crate::types::{CaptureMode, ClosureInfo, Ty};

type R<T> = Result<T, Error>;

/// A borrow a borrow-holding value keeps (section 26): the place, as
/// written, and how it is held.
type Held = (Place, ProjKind);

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
    l.enter(&locals);
    // Counted receiver first, as the parameters are listed here.
    l.from = t.sigs[&def].lends().map(|(n, _)| locals[n].0);
    l.block(body, Site::Return)?;
    l.end_scopes(0);
    Ok(Cfg { def, file: l.file, nodes: l.nodes, projs: l.projs })
}

/// A closure's body as a graph of its own (section 24): its captures and
/// parameters are there from the start, as a function's parameters are,
/// and its value is returned. It returns no view (it has no `from`).
pub(super) fn lower_closure(
    t: &Typed,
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
    l.enter(&locals);
    l.value(body, Site::Return)?;
    l.end_scopes(0);
    Ok(Cfg { def: info.within, file: l.file, nodes: l.nodes, projs: l.projs })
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
    /// `for v in ..`: the variable and its line; the range is worked out
    /// once, before.
    For(LocalId, usize),
    /// `while let P = e`.
    Let(&'e Pattern, &'e Expr),
}

struct Loop {
    head: usize,
    exit: usize,
    /// Scopes open outside the loop: `break` and `continue` end the rest.
    depth: usize,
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
    /// While an assignment's value is lowered: the scope depth of the
    /// binding it assigns, to tell a borrow moved out of its block.
    assign_into: usize,
    /// The parameter the function's result views, for `-> [T] from p`.
    from: Option<LocalId>,
    /// What each borrow-holding local holds (section 26), as it was
    /// made, moved or assigned: every value it has had, since one
    /// assigned in a branch may be the one used after.
    held: HashMap<LocalId, Vec<Held>>,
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
            assign_into: 0,
            from: None,
            held: HashMap::new(),
            captured: Vec::new(),
        }
    }

    /// The locals a body starts with, each given its value: a function's
    /// parameters, a closure's captures and parameters.
    fn enter(&mut self, locals: &[(LocalId, usize)]) {
        for &(local, line) in locals {
            self.emit(Event::Declare(local));
            self.emit(Event::Set { place: Place::local(local), how: Set::Bind, line });
            // What a borrow-holding parameter holds is the caller's: named
            // by the parameter, and borrowed by nothing here.
            if self.holder(&self.t.locals[local.0 as usize].ty) {
                self.held.insert(local, vec![(Place::local(local), ProjKind::Shared)]);
            }
        }
        self.scopes.push(locals.iter().map(|(l, _)| *l).collect());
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

    /// Ends every scope from `depth` in, innermost first.
    fn end_scopes(&mut self, depth: usize) {
        if self.cur.is_none() {
            return;
        }
        let locals: Vec<LocalId> = self.scopes[depth..].iter().rev().flatten().copied().collect();
        if !locals.is_empty() {
            self.emit(Event::End(locals));
        }
    }

    fn close_scope(&mut self) {
        self.end_scopes(self.scopes.len() - 1);
        self.scopes.pop();
    }

    fn declare(&mut self, l: LocalId) {
        self.scopes.last_mut().expect("a scope is open").push(l);
        self.emit(Event::Declare(l));
    }

    fn bind(&mut self, l: LocalId, line: usize) {
        self.emit(Event::Set { place: Place::local(l), how: Set::Bind, line });
    }

    fn project(
        &mut self,
        place: Place,
        kind: ProjKind,
        local: Option<LocalId>,
        cut: bool,
        line: usize,
    ) -> usize {
        let looped = false;
        self.projs.push(Proj { place: place.clone(), kind, local, cut, held: false, looped, line });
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
        for (place, kind) in srcs {
            let root = &self.t.locals[place.root.0 as usize];
            let callers = matches!(root.kind, LocalKind::Param(_)) && self.holder(&root.ty);
            if !callers {
                let p = Proj {
                    place: place.clone(),
                    kind,
                    local: Some(l),
                    cut: true,
                    held: true,
                    looped: false,
                    line,
                };
                self.projs.push(p);
                let n = self.projs.len() - 1;
                self.emit(Event::Use { place: place.clone(), how: Use::Borrow(n), line });
            }
            self.held.entry(l).or_default().push((place, kind));
        }
        Ok(())
    }

    /// Refuses `x`, which holds `srcs`, when one of them views a binding
    /// of a block that has ended, at any hop: a block gave out a view of
    /// its own.
    fn outlived(&self, x: &str, closure: bool, srcs: &[Held], line: usize) -> R<()> {
        let mut roots = srcs.iter().flat_map(|(p, _)| self.roots(p.root));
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
        let holds = self.t.types.get(&e.id).is_some_and(|ty| self.t.holds_borrow(ty));
        if is_place(self.t, e) || !holds {
            return Ok(());
        }
        self.outlived(&self.who(e), self.is_closure(e), &self.lasting_sources(e), e.line)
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

    /// Whether `e`'s value is of a `holder` type.
    fn holds(&self, e: &Expr) -> bool {
        self.t.types.get(&e.id).is_some_and(|ty| self.holder(ty))
    }

    /// The borrows a value of `e` holds, once `e` is lowered: what its
    /// slices view and what the values it is made of hold. `Err` with the
    /// line of a view of a temporary, which ends with its statement.
    fn sources(&self, e: &Expr) -> Result<Vec<Held>, usize> {
        let mut out = Vec::new();
        self.sources_into(e, &mut out, false)?;
        Ok(out)
    }

    /// The borrows a value of `e` holds that outlast its statement: a
    /// view of a temporary lasts the statement (a call, a loop), so it
    /// is left out, and every other source is kept.
    fn lasting_sources(&self, e: &Expr) -> Vec<Held> {
        let mut out = Vec::new();
        let walked = self.sources_into(e, &mut out, true);
        debug_assert!(walked.is_ok(), "a walk that skips temporaries finds no error");
        out
    }

    /// `skip_temps`: a view of a temporary gives nothing rather than
    /// `Err`, and the walk goes on to the other sources.
    fn sources_into(&self, e: &Expr, out: &mut Vec<Held>, skip_temps: bool) -> Result<(), usize> {
        let Some(ty) = self.t.types.get(&e.id) else { return Ok(()) };
        if !self.t.holds_borrow(ty) {
            return Ok(());
        }
        if is_place(self.t, e) {
            if let Root::Local(p) = self.place_of(e) {
                if matches!(ty, Ty::Slice(_)) {
                    out.push((p, ProjKind::Shared));
                } else {
                    out.extend(self.held_by(p.root));
                }
            }
            return Ok(());
        }
        if let Some((_, mode)) = self.t.lends(e) {
            match self.view_of(e) {
                Root::Local(p) => out.push((p, view_kind(mode))),
                Root::Temp if skip_temps => {}
                Root::Temp => return Err(e.line),
                Root::Static(_) | Root::Deref => {}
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
                        self.sources_into(&a.expr, out, skip_temps)?;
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
                        self.sources_into(x, out, skip_temps)?;
                    }
                }
            }
            ExprKind::StructLit { fields, .. } => {
                for f in fields {
                    self.sources_into(&f.value, out, skip_temps)?;
                }
            }
            // A closure holds what it borrows, and what the values it
            // moves in hold (section 24).
            ExprKind::Closure { .. } => {
                let Ty::Closure(c, _) = ty else { unreachable!("a closure's type") };
                for k in &self.t.adts.closures[c.0 as usize].captures {
                    match k.mode {
                        CaptureMode::Let => out.push((Place::local(k.place), ProjKind::Shared)),
                        CaptureMode::Inout => {
                            out.push((Place::local(k.place), ProjKind::Exclusive))
                        }
                        CaptureMode::Copy | CaptureMode::Move => out.extend(self.held_by(k.place)),
                    }
                }
            }
            ExprKind::Tuple(items) | ExprKind::Array(items) => {
                for x in items {
                    self.sources_into(x, out, skip_temps)?;
                }
            }
            ExprKind::Block(b) | ExprKind::Unsafe(b) => {
                if let Some(t) = tail(b) {
                    self.sources_into(t, out, skip_temps)?;
                }
            }
            ExprKind::If { links, otherwise } => {
                for b in links.iter().map(|l| &l.then).chain(otherwise) {
                    if let Some(t) = tail(b) {
                        self.sources_into(t, out, skip_temps)?;
                    }
                }
            }
            ExprKind::IfLet { then, otherwise, .. } => {
                for b in std::iter::once(then).chain(otherwise) {
                    if let Some(t) = tail(b) {
                        self.sources_into(t, out, skip_temps)?;
                    }
                }
            }
            ExprKind::Match { arms, .. } => {
                for a in arms {
                    self.sources_into(&a.body, out, skip_temps)?;
                }
            }
            // A slice of a value that is not a place views what that value
            // does when it is a slice (a string literal's static data, or a
            // returned view), and otherwise a temporary, which ends with
            // its statement (section 7).
            ExprKind::Index { expr: x, index } if matches!(index.kind, ExprKind::Range { .. }) => {
                if !matches!(self.t.types.get(&x.id), Some(Ty::Slice(_))) {
                    return if skip_temps { Ok(()) } else { Err(e.line) };
                }
                self.sources_into(x, out, skip_temps)?;
            }
            ExprKind::Try(x)
            | ExprKind::Field { expr: x, .. }
            | ExprKind::TupleField { expr: x, .. }
            | ExprKind::Index { expr: x, .. } => self.sources_into(x, out, skip_temps)?,
            _ => {}
        }
        Ok(())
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

    /// What local `l` holds: as made for a borrow-holding local, itself for
    /// a projection, nothing for a value that holds no borrow.
    fn held_by(&self, l: LocalId) -> Vec<Held> {
        if let Some(h) = self.held.get(&l) {
            return h.clone();
        }
        if self.projs.iter().any(|p| p.local == Some(l) && !p.held) {
            return vec![(Place::local(l), ProjKind::Shared)];
        }
        Vec::new()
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
        if closure && let Some((p, _)) = srcs.first() {
            let y = &self.t.program.locals[self.origin(p.root).0 as usize].name;
            return self.closure_escapes(line, y);
        }
        let of = match srcs.first() {
            Some((p, _)) => {
                let o = self.origin(p.root);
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
                Stmt::Let { id, init, line, .. } => self.let_stmt(*id, init.as_ref(), *line)?,
                Stmt::Expr { expr, .. } => self.value(expr, Site::Temp)?,
                Stmt::LetPat { pat, init, .. } => {
                    let m = self.matched(init)?;
                    self.bind_pattern(&m, pat)?;
                }
            }
        }
        if let Some(tail) = &b.tail {
            self.value(tail, site)?;
        }
        self.close_scope();
        Ok(())
    }

    fn let_stmt(&mut self, id: ExprId, init: Option<&Expr>, line: usize) -> R<()> {
        let local = self.t.program.bindings[&id];
        let slice = matches!(self.t.locals[local.0 as usize].ty, Ty::Slice(_));
        let view = match init {
            // `let v = a[i..j];` is a projection of `a` (section 7); a
            // string literal is static data and borrows nothing.
            Some(e) if slice && is_place(self.t, e) => match self.root(e)? {
                Root::Local(p) => Some((p, ProjKind::Shared, false)),
                _ => None,
            },
            // `make()[..]` would outlive the value it views; `"abc"[1..]`
            // views static data, and `mid(a[..])[1..]` what `mid` views.
            // A view of either branch of an `if` has two sources: the
            // first is the one reached through it, and the rest are held
            // as a borrow-holding value's are, borrowed while it is used.
            Some(e) if slice && is_range_index(e) => {
                self.value(e, Site::Let)?;
                let n = self.t.program.locals[local.0 as usize].name.clone();
                let mut srcs = self.sources_for(e, &n)?.into_iter();
                let first = srcs.next();
                self.hold(local, srcs.collect(), line)?;
                first.map(|(p, kind)| (p, kind, true))
            }
            // `let w = k.words();` views the call's argument (section 19),
            // some part of it the place does not name.
            Some(e) if slice && self.t.lends(e).is_some() => {
                let (_, mode) = self.t.lends(e).expect("matched above");
                self.value(e, Site::Temp)?;
                match self.view_of(e) {
                    Root::Local(p) => Some((p, view_kind(mode), true)),
                    Root::Temp => {
                        let n = &self.t.program.locals[local.0 as usize].name;
                        return self.err(
                            line,
                            format!(
                                "`{n}` would view a temporary, which ends with the call: bind the value to a local first"
                            ),
                        );
                    }
                    Root::Static(_) | Root::Deref => None,
                }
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
        if let Some((place, kind, cut)) = view {
            self.project(place, kind, Some(local), cut, line);
        }
        self.declare(local);
        if init.is_some() {
            self.bind(local, line);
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
            ExprKind::Try(x) => self.try_expr(x),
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
            ExprKind::Binary { op, lhs, rhs } if compares(*op) => {
                self.scrutinee(lhs)?;
                self.scrutinee(rhs).map(|_| ())
            }
            ExprKind::Binary { lhs, rhs, .. } => {
                self.value(lhs, Site::Temp)?;
                self.value(rhs, Site::Temp)
            }
            ExprKind::Call { callee, args } => self.call(e, callee, args),
            ExprKind::MethodCall { recv, args, .. } => self.method_call(e, recv, args),
            // Not places here: their base is a temporary.
            ExprKind::Field { .. } | ExprKind::TupleField { .. } | ExprKind::Index { .. } => {
                self.root(e).map(|_| ())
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
                for x in items {
                    self.value(x, Site::Literal)?;
                }
            }
            ExprKind::Unary { expr, .. } => self.value(expr, Site::Temp)?,
            ExprKind::Assign { op, target, value } => {
                self.assign(op.is_some(), target, value, e.line)?
            }
            ExprKind::Closure { .. } => self.closure(e),
            ExprKind::Range { lo, hi } => {
                for end in [lo, hi].into_iter().flatten() {
                    self.value(end, Site::Temp)?;
                }
            }
            ExprKind::StructLit { fields, .. } => {
                for f in fields {
                    self.value(&f.value, Site::Literal)?;
                }
            }
            ExprKind::Array(items) => {
                for x in items {
                    self.value(x, Site::Literal)?;
                }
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
                self.loop_body(Head::For(var, e.line), body)?;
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
                self.end_scopes(0);
                self.cur = None;
            }
            ExprKind::Break | ExprKind::Continue => {
                let lp = self.loops.last().expect("the checker keeps these in loops");
                let (to, depth) = if matches!(e.kind, ExprKind::Break) {
                    (lp.exit, lp.depth)
                } else {
                    (lp.head, lp.depth)
                };
                self.end_scopes(depth);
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
            if !self.holds(iter) {
                return Ok(Vec::new());
            }
            self.temp_outlived(iter)?;
            // A view of a temporary lasts the statement, which the loop is.
            let srcs = self.lasting_sources(iter);
            return Ok(self.loop_holds(srcs, line));
        }
        let root = if is_place(self.t, iter) {
            self.root(iter)?
        } else {
            self.value(iter, Site::Temp)?;
            self.view_of(iter)
        };
        let Root::Local(place) = root else { return Ok(Vec::new()) };
        let kind = if mode == Mode::Inout { ProjKind::Exclusive } else { ProjKind::Shared };
        let q = self.project(place, kind, Some(var), true, line);
        self.projs[q].looped = true;
        Ok(vec![q])
    }

    /// The borrows an iterator holds, each made the loop's: held by no
    /// local, as a call's argument's are. One a parameter holds is the
    /// caller's, and nothing here can reach it (as in `hold`).
    fn loop_holds(&mut self, srcs: Vec<Held>, line: usize) -> Vec<usize> {
        let mut out = Vec::new();
        for (place, kind) in srcs {
            let root = &self.t.locals[place.root.0 as usize];
            if matches!(root.kind, LocalKind::Param(_)) && self.holder(&root.ty) {
                continue;
            }
            let q = self.project(place, kind, None, true, line);
            self.projs[q].looped = true;
            out.push(q);
        }
        out
    }

    /// `x?`: takes `x`'s value. A `None` or an `Err` returns from the
    /// function, ending every scope (section 18).
    fn try_expr(&mut self, x: &Expr) -> R<()> {
        self.value(x, Site::Temp)?;
        let from = self.cur;
        self.cur = self.fork(from);
        self.end_scopes(0);
        self.cur = self.fork(from);
        Ok(())
    }

    /// A borrow-holding value the function returns (section 26): each
    /// borrow it holds must be of the parameter its `from` names, or come
    /// in through a `sink` parameter, passed through.
    #[inline(never)]
    fn returned_holder(&mut self, e: &Expr) -> R<()> {
        // A literal's part escapes as a return does, which is all the
        // move check asks of the site.
        self.value(e, Site::Literal)?;
        let x = self.who(e);
        let srcs = self.sources_for(e, &x)?;
        // A `sink` parameter's own storage is the callee's (section 7):
        // only the borrows it holds pass through, the parameter whole or a
        // field of it, never a slice of what it owns.
        let passed = |p: &Place| {
            self.t.locals[p.root.0 as usize].kind == LocalKind::Param(Mode::Sink)
                && p.steps.iter().all(|s| matches!(s, Step::Field(_) | Step::Variant(..)))
        };
        let out: Vec<Held> = srcs
            .iter()
            .filter(|(p, _)| !passed(p))
            .flat_map(|(p, kind)| self.roots(p.root).into_iter().map(|r| (Place::local(r), *kind)))
            .filter(|(p, _)| Some(p.root) != self.from)
            .collect();
        let x = (x.as_str(), self.is_closure(e));
        if out.is_empty() { Ok(()) } else { self.escapes(e.line, x, &out, "be returned") }
    }

    /// A slice the function returns, which must be a slice of the
    /// parameter its `from` names: reached from it through places, views
    /// held in locals, and calls that return views.
    fn returned_view(&mut self, e: &Expr) -> R<()> {
        let root = if is_place(self.t, e) {
            let root = self.root(e)?;
            if let Root::Local(p) = &root {
                self.emit(Event::Use { place: p.clone(), how: Use::Read, line: e.line });
            }
            root
        } else {
            self.value(e, Site::Temp)?;
            self.view_of(e)
        };
        let from = self.from.expect("the checker lets only a function with `from` return a slice");
        if matches!(&root, Root::Local(p) if self.roots(p.root).iter().all(|&r| r == from)) {
            return Ok(());
        }
        let n = &self.t.program.locals[from.0 as usize].name;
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
    /// check keeps them live. A local that is no view is one of them, its
    /// own storage, whatever it also holds.
    fn roots(&self, l: LocalId) -> BTreeSet<LocalId> {
        let mut out = BTreeSet::new();
        let mut seen = BTreeSet::from([l]);
        let mut work = vec![l];
        while let Some(at) = work.pop() {
            let viewed: Vec<LocalId> = self
                .projs
                .iter()
                .filter(|p| p.local == Some(at) && !p.held)
                .map(|p| p.place.root)
                .collect();
            if viewed.is_empty() {
                out.insert(at);
            }
            let held = self.held.get(&at).into_iter().flatten().map(|(p, _)| p.root);
            work.extend(viewed.into_iter().chain(held).filter(|r| seen.insert(*r)));
        }
        out
    }

    /// What call `e`, which returns a view (section 19), views: the place
    /// of its argument for the `from` parameter, or of what that argument
    /// views in turn; `Root::Temp` for a temporary.
    fn view_of(&self, e: &Expr) -> Root {
        let Some((n, _)) = self.t.lends(e) else { return Root::Temp };
        let arg = match &e.kind {
            ExprKind::MethodCall { recv, .. } if n == 0 => &**recv,
            ExprKind::MethodCall { args, .. } => &args[n - 1].expr,
            ExprKind::Call { args, .. } => &args[n].expr,
            _ => unreachable!("only a call returns a view"),
        };
        if is_place(self.t, arg) { self.place_of(arg) } else { self.view_of(arg) }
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
        // A view passed straight to a call is borrowed for it, as a
        // slice expression would be (section 19).
        let borrow = match usage {
            Usage::Value(_) => None,
            Usage::Borrow => Some(ProjKind::Shared),
            Usage::Exclusive(kind) => Some(kind),
        };
        if let Some(kind) = borrow
            && self.t.lends(e).is_some()
        {
            self.value(e, Site::Temp)?;
            if let Root::Local(place) = self.view_of(e) {
                self.arg_borrow(place, kind, e.line);
            }
            return Ok(());
        }
        let site = match usage {
            Usage::Value(site) => site,
            _ => Site::Temp,
        };
        self.value(e, site)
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
                self.emit(Event::Use { place, how: Use::Move(site), line: e.line });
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
            // A Copy primitive goes by value; anything else, a Copy array
            // included, is borrowed for the call (section 7).
            (Usage::Borrow, Root::Local(place))
                if copy && !matches!(ty, Ty::Array(..) | Ty::Slice(_)) =>
            {
                self.emit(Event::Use { place, how: Use::Read, line: e.line });
            }
            (Usage::Borrow, Root::Local(place)) => self.arg_borrow(place, ProjKind::Shared, e.line),
            (Usage::Exclusive(kind), Root::Local(place)) => self.arg_borrow(place, kind, e.line),
            _ => {}
        }
        Ok(())
    }

    fn arg_borrow(&mut self, place: Place, kind: ProjKind, line: usize) {
        let n = self.project(place, kind, None, false, line);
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
                let ExprKind::Range { lo, hi } = &index.kind else {
                    return self.value(index, Site::Temp);
                };
                for end in [lo, hi].into_iter().flatten() {
                    self.value(end, Site::Temp)?;
                }
                Ok(())
            }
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
        self.value(e, Site::Temp)?;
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
            ExprKind::Unary { op: UnOp::Deref, .. } => Root::Deref,
            _ => Root::Temp,
        }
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

    fn assign(&mut self, compound: bool, target: &Expr, value: &Expr, line: usize) -> R<()> {
        let saved = self.assign_into;
        self.assign_into = self.target_depth(target);
        let r = self.value(value, if compound { Site::Temp } else { Site::Assign });
        self.assign_into = saved;
        r?;
        let root = self.root(target)?;
        if let Root::Local(place) = &root {
            let how = if compound { Set::Compound } else { Set::Assign };
            self.emit(Event::Set { place: place.clone(), how, line });
        }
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
            _ => args.iter().map(|_| (Mode::Let, Site::Temp)).collect(),
        };
        self.calls.push(Vec::new());
        for (a, (m, site)) in args.iter().zip(&modes) {
            self.arg(&a.expr, *m, *site)?;
        }
        self.finish_call(e)?;
        let def = self.t.program.uses[&callee.id];
        let unseen = self.unseen(def);
        let args: Vec<_> = args.iter().map(|a| &a.expr).zip(modes.iter().map(|m| m.0)).collect();
        self.unseen_writes(&args, &unseen, &self.callee_name(def), e.line)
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
        let usage = match sig.kind {
            FnKind::Fn => Usage::Borrow,
            FnKind::FnMut => Usage::Exclusive(ProjKind::Exclusive),
            FnKind::FnOnce => Usage::Value(Site::Call),
        };
        self.operand(callee, usage)?;
        self.temp_outlived(callee)?;
        self.temp_borrows(callee)?;
        for (a, (m, _)) in args.iter().zip(&sig.params) {
            self.arg(&a.expr, *m, Site::Sink)?;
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
        let def = self.t.methods.get(&e.id).copied();
        let params = match &def {
            Some(def) => {
                let sig = &self.t.sigs[def];
                let (mode, _) = sig.receiver.expect("a method call calls a method");
                match mode {
                    Mode::Let => self.operand(recv, Usage::Borrow)?,
                    Mode::Inout => self.operand(recv, Usage::Exclusive(ProjKind::Reserved))?,
                    Mode::Sink => self.operand(recv, Usage::Value(Site::Sink))?,
                }
                self.temp_outlived(recv)?;
                self.temp_borrows(recv)?;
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
                let borrows = self.t.types.get(&value.id).is_some_and(|ty| self.t.holds_borrow(ty));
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
            Mode::Sink => self.value(e, site)?,
        }
        self.temp_outlived(e)?;
        self.temp_borrows(e)
    }

    /// A value made for a call that holds borrows, a closure most of all,
    /// keeps them for the call, as a place passed to it would be: nothing
    /// else in the call may reach what it borrows against its kind.
    fn temp_borrows(&mut self, e: &Expr) -> R<()> {
        if is_place(self.t, e) || !self.holds(e) {
            return Ok(());
        }
        for (place, kind) in self.lasting_sources(e) {
            self.arg_borrow(place, kind, e.line);
        }
        Ok(())
    }

    /// A closure made: what it moves in is moved here, and what it
    /// borrows is read here, then borrowed by whatever holds the closure
    /// (a local, a value, a call) for as long as that does.
    fn closure(&mut self, e: &Expr) {
        let Ty::Closure(c, _) = self.ty(e) else { unreachable!("a closure's type") };
        for k in &self.t.adts.closures[c.0 as usize].captures {
            let how = match k.mode {
                CaptureMode::Move => Use::Move(Site::Literal),
                CaptureMode::Let | CaptureMode::Copy | CaptureMode::Inout => Use::Read,
            };
            self.emit(Event::Use { place: Place::local(k.place), how, line: e.line });
        }
    }

    fn finish_call(&mut self, e: &Expr) -> R<()> {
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
            self.value(&link.cond, Site::Temp)?;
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
        let m = self.matched(scrutinee)?;
        let from = self.cur;
        self.cur = self.fork(from);
        self.scopes.push(Vec::new());
        self.bind_pattern(&m, pat)?;
        self.block(then, site)?;
        self.close_scope();
        let matched = self.cur;
        self.cur = self.fork(from);
        if let Some(b) = otherwise {
            self.block(b, site)?;
        }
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
        let matched = match start {
            Head::Cond(c) => {
                self.value(c, Site::Temp)?;
                None
            }
            Head::Let(pat, scrutinee) => Some((pat, self.matched(scrutinee)?)),
            Head::Loop | Head::For(..) => None,
        };
        let exit = self.node();
        let test = self.cur;
        if !matches!(start, Head::Loop) {
            self.edge(test, exit);
        }
        self.cur = self.fork(test);
        self.loops.push(Loop { head, exit, depth: self.scopes.len() });
        self.scopes.push(Vec::new());
        if let Head::For(v, line) = start {
            self.declare(v);
            self.bind(v, line);
        }
        if let Some((pat, m)) = matched {
            self.bind_pattern(&m, pat)?;
        }
        self.block(body, Site::Temp)?;
        self.close_scope();
        self.loops.pop();
        self.jump(head);
        self.cur = Some(exit);
        Ok(())
    }

    fn match_expr(&mut self, scrutinee: &Expr, arms: &[Arm], site: Site) -> R<()> {
        let m = self.matched(scrutinee)?;
        let from = self.cur;
        let mut ends = Vec::new();
        for arm in arms {
            self.cur = self.fork(from);
            self.scopes.push(Vec::new());
            self.bind_pattern(&m, &arm.pat)?;
            self.value(&arm.body, site)?;
            self.close_scope();
            ends.push(self.cur);
        }
        self.join(&ends);
        Ok(())
    }

    /// What a `match`, `if let`, `while let` or `let` pattern takes apart:
    /// a place, read where it is, or a temporary.
    fn scrutinee(&mut self, e: &Expr) -> R<Root> {
        if !is_place(self.t, e) {
            self.value(e, Site::Temp)?;
            return Ok(Root::Temp);
        }
        let root = self.root(e)?;
        if let Root::Local(p) = &root {
            self.emit(Event::Use { place: p.clone(), how: Use::Read, line: e.line });
        }
        Ok(root)
    }

    /// `scrutinee`, with what a temporary that holds a borrow holds: its
    /// bindings hold it in turn (section 26).
    fn matched(&mut self, e: &Expr) -> R<Matched> {
        let root = self.scrutinee(e)?;
        let held = match root {
            Root::Temp if self.holds(e) => self.sources_for(e, &self.who(e))?,
            _ => Vec::new(),
        };
        Ok(Matched { root, held })
    }

    /// Declares the names `pat` binds in the open scope, each given its
    /// part of what is matched.
    fn bind_pattern(&mut self, m: &Matched, pat: &Pattern) -> R<()> {
        let mut found = Vec::new();
        bindings(self.t, pat, Vec::new(), &mut found);
        for b in &found {
            self.take_part(m, b)?;
        }
        for b in found {
            self.declare(b.local);
            self.bind(b.local, b.line);
        }
        Ok(())
    }

    /// What binding `l` gets of the matched place (section 5): an owned
    /// part moves or copies into it; a borrowed one is projected.
    fn take_part(&mut self, m: &Matched, b: &Bound) -> R<()> {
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
        let Root::Local(p) = &m.root else { return Ok(()) };
        let mut place = p.clone();
        place.steps.extend(b.steps.iter().cloned());
        let local = &self.t.locals[l.0 as usize];
        let copy = self.t.is_copy(&local.ty, self.def);
        let hold = match local.kind {
            LocalKind::Pattern(h) => h,
            _ => unreachable!("a pattern binds a pattern local"),
        };
        match hold {
            Hold::Owned => {
                let how = if copy { Use::Read } else { Use::Move(Site::Bind) };
                self.emit(Event::Use { place, how, line });
            }
            Hold::Exclusive => {
                self.project(place, ProjKind::Exclusive, Some(l), b.cut, line);
            }
            Hold::Shared if copy => self.emit(Event::Use { place, how: Use::Read, line }),
            Hold::Shared => {
                self.project(place, ProjKind::Shared, Some(l), b.cut, line);
            }
        }
        Ok(())
    }
}

/// What a pattern takes apart: where it is, and for a temporary, the
/// borrows it holds.
struct Matched {
    root: Root,
    held: Vec<Held>,
}

/// A name a pattern binds.
struct Bound {
    local: LocalId,
    /// The path from the matched value to its part.
    steps: Vec<Step>,
    /// Bound in alternatives at different parts: `steps` is their common
    /// part, which holds the binding's part without being it.
    cut: bool,
    line: usize,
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
                    if b.steps != path {
                        let common = b.steps.iter().zip(&path).take_while(|(x, y)| x == y).count();
                        b.steps.truncate(common);
                        b.cut = true;
                    }
                }
                None => out.push(Bound { local: l, steps: path, cut: false, line: p.line }),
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
