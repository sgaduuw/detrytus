//! Building a function's graph from the checked tree. Each expression
//! is lowered for how its value is used: moved (a `let`, a `sink`
//! argument, a literal's part, a return), borrowed (a `let` or `inout`
//! argument, a `match` on a borrowed place) or only read. Statements, `if`
//! links and arms are iterated; only expression depth recurses, and it is
//! capped (R30, detrytus #164).

use super::{Cfg, Event, Node, Place, Proj, ProjKind, Set, Site, Step, Use};
use crate::Error;
use crate::check::{Hold, LocalKind, Typed};
use crate::resolve::{Def, LocalId};
use crate::syntax::*;
use crate::types::{Ty, is_copy};

type R<T> = Result<T, Error>;

pub(super) fn lower(t: &Typed, file: &str, f: &FnDef) -> R<Cfg> {
    let mut l = Lower {
        t,
        file: file.to_string(),
        nodes: vec![Node::default()],
        cur: Some(0),
        projs: Vec::new(),
        scopes: Vec::new(),
        loops: Vec::new(),
        calls: Vec::new(),
        assign_into: 0,
    };
    let ids =
        f.receiver.iter().map(|r| (r.id, r.line)).chain(f.params.iter().map(|p| (p.id, p.line)));
    let mut params = Vec::new();
    for (id, line) in ids {
        let local = t.program.bindings[&id];
        l.emit(Event::Declare(local));
        l.emit(Event::Set { place: Place::local(local), how: Set::Bind, line });
        params.push(local);
    }
    l.scopes.push(params);
    l.block(&f.body, Site::Return)?;
    l.end_scopes(0);
    Ok(Cfg { file: l.file, nodes: l.nodes, projs: l.projs })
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

struct Loop {
    head: usize,
    exit: usize,
    /// Scopes open outside the loop: `break` and `continue` end the rest.
    depth: usize,
}

struct Lower<'t> {
    t: &'t Typed,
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
        self.projs.push(Proj { place: place.clone(), kind, local, cut, line });
        let n = self.projs.len() - 1;
        self.emit(Event::Use { place, how: Use::Borrow(n), line });
        n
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
                Root::Local(p) => Some(p),
                _ => None,
            },
            Some(e) => {
                self.value(e, Site::Let)?;
                None
            }
            None => None,
        };
        if let Some(place) = view {
            self.project(place, ProjKind::Shared, Some(local), false, line);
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
        if is_place(self.t, e) {
            return self.operand(e, Usage::Value(site));
        }
        match &e.kind {
            ExprKind::Unit
            | ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Str(_)
            | ExprKind::Char(_)
            | ExprKind::Bool(_)
            | ExprKind::Path(_) => {}
            ExprKind::Unary { expr, .. } | ExprKind::Cast { expr, .. } => {
                self.value(expr, Site::Temp)?
            }
            ExprKind::Binary { op: BinOp::LogAnd | BinOp::LogOr, lhs, rhs } => {
                self.value(lhs, Site::Temp)?;
                let from = self.cur;
                self.cur = self.fork(from);
                self.value(rhs, Site::Temp)?;
                let rhs_end = self.cur;
                self.join(&[from, rhs_end]);
            }
            ExprKind::Binary { lhs, rhs, .. } => {
                self.value(lhs, Site::Temp)?;
                self.value(rhs, Site::Temp)?;
            }
            ExprKind::Assign { op, target, value } => {
                self.assign(op.is_some(), target, value, e.line)?
            }
            ExprKind::Call { callee, args } => self.call(e, callee, args)?,
            ExprKind::MethodCall { recv, args, .. } => self.method_call(e, recv, args)?,
            // Not places here: their base is a temporary.
            ExprKind::Field { .. } | ExprKind::Index { .. } => {
                self.root(e)?;
            }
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
            }
            ExprKind::Repeat { elem, count } => {
                self.value(elem, Site::Literal)?;
                self.value(count, Site::Temp)?;
            }
            ExprKind::If { links, otherwise } => self.if_chain(links, otherwise.as_ref(), site)?,
            ExprKind::While { cond, body } => self.while_loop(cond, body)?,
            ExprKind::Loop { body } => self.loop_body(None, body, None)?,
            ExprKind::For { var_id, iter, body, .. } => {
                self.value(iter, Site::Temp)?;
                let var = self.t.program.bindings[var_id];
                self.loop_body(None, body, Some((var, e.line)))?;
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
        }
        Ok(())
    }

    /// A place expression used as `usage` says.
    fn operand(&mut self, e: &Expr, usage: Usage) -> R<()> {
        if !is_place(self.t, e) {
            let site = match usage {
                Usage::Value(site) => site,
                _ => Site::Temp,
            };
            return self.value(e, site);
        }
        let root = self.root(e)?;
        let ty = self.ty(e).clone();
        // A slice is a view: using it reads what it views.
        let copy = is_copy(&ty) || matches!(ty, Ty::Slice(_));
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
        Ok(match &e.kind {
            ExprKind::Path(p) => match self.t.program.uses[&e.id] {
                Def::Local(l) => Root::Local(Place::local(l)),
                Def::Static(_) => Root::Static(p.join("::")),
                _ => Root::Temp,
            },
            ExprKind::Field { expr, name } => {
                let base = self.base(expr)?;
                self.extend(base, Step::Field(name.clone()))
            }
            ExprKind::Index { expr, index } => {
                let base = self.base(expr)?;
                let step = match &index.kind {
                    ExprKind::Range { lo, hi } => {
                        for end in [lo, hi].into_iter().flatten() {
                            self.value(end, Site::Temp)?;
                        }
                        Step::Slice
                    }
                    _ => {
                        self.value(index, Site::Temp)?;
                        Step::Index(self.constant(index))
                    }
                };
                self.extend(base, step)
            }
            ExprKind::Unary { op: UnOp::Deref, expr } => {
                self.value(expr, Site::Temp)?;
                Root::Deref
            }
            _ => {
                self.value(e, Site::Temp)?;
                Root::Temp
            }
        })
    }

    /// The base of a field or element: a place, or a temporary.
    fn base(&mut self, e: &Expr) -> R<Root> {
        if is_place(self.t, e) {
            self.root(e)
        } else {
            self.value(e, Site::Temp)?;
            Ok(Root::Temp)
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

    /// An index known at compile time: a literal or a `const`.
    fn constant(&self, e: &Expr) -> Option<i128> {
        match &e.kind {
            ExprKind::Int(v) => Some(*v),
            ExprKind::Char(c) => Some(i128::from(*c)),
            ExprKind::Unary { op: UnOp::Neg, expr } => self.constant(expr).map(|v| -v),
            ExprKind::Path(_) => match self.t.program.uses.get(&e.id) {
                Some(Def::Const(c)) => self.t.consts.get(c).copied(),
                _ => None,
            },
            _ => None,
        }
    }

    fn assign(&mut self, compound: bool, target: &Expr, value: &Expr, line: usize) -> R<()> {
        let saved = self.assign_into;
        self.assign_into = self.target_depth(target);
        let r = self.value(value, if compound { Site::Temp } else { Site::Assign });
        self.assign_into = saved;
        r?;
        if let Root::Local(place) = self.root(target)? {
            let how = if compound { Set::Compound } else { Set::Assign };
            self.emit(Event::Set { place, how, line });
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
        let modes: Vec<(Mode, Site)> = match self.t.program.uses[&callee.id] {
            def @ (Def::Fn(_) | Def::Method(..)) => {
                self.t.sigs[&def].params.iter().map(|p| (p.mode, Site::Sink)).collect()
            }
            // A variant's values are moved into it, as a literal's.
            Def::Variant(..) => args.iter().map(|_| (Mode::Sink, Site::Literal)).collect(),
            _ => args.iter().map(|_| (Mode::Let, Site::Temp)).collect(),
        };
        self.calls.push(Vec::new());
        for (a, (m, site)) in args.iter().zip(modes) {
            self.arg(&a.expr, m, site)?;
        }
        self.finish_call(e)
    }

    fn method_call(&mut self, e: &Expr, recv: &Expr, args: &[Arg]) -> R<()> {
        self.calls.push(Vec::new());
        let params = match self.t.methods.get(&e.id) {
            Some(def) => {
                let sig = &self.t.sigs[def];
                let (mode, _) = sig.receiver.expect("a method call calls a method");
                match mode {
                    Mode::Let => self.operand(recv, Usage::Borrow)?,
                    Mode::Inout => self.operand(recv, Usage::Exclusive(ProjKind::Reserved))?,
                    Mode::Sink => self.operand(recv, Usage::Value(Site::Sink))?,
                }
                sig.params.iter().map(|p| p.mode).collect()
            }
            // `len` on an array or slice.
            None => {
                self.operand(recv, Usage::Borrow)?;
                Vec::new()
            }
        };
        for (a, m) in args.iter().zip(params) {
            self.arg(&a.expr, m, Site::Sink)?;
        }
        self.finish_call(e)
    }

    fn arg(&mut self, e: &Expr, m: Mode, site: Site) -> R<()> {
        match m {
            Mode::Let => self.operand(e, Usage::Borrow),
            Mode::Inout => self.operand(e, Usage::Exclusive(ProjKind::Exclusive)),
            Mode::Sink => self.value(e, site),
        }
    }

    fn finish_call(&mut self, e: &Expr) -> R<()> {
        let borrows = self.calls.pop().expect("pushed by the call");
        self.emit(Event::Call { borrows, line: e.line });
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

    fn while_loop(&mut self, cond: &Expr, body: &Block) -> R<()> {
        self.loop_body(Some(cond), body, None)
    }

    /// `while` (with `cond`), `loop`, or `for` (with its variable). The
    /// head is where each round starts; a `for` or `while` may leave
    /// from it, any loop by `break`.
    fn loop_body(
        &mut self,
        cond: Option<&Expr>,
        body: &Block,
        var: Option<(LocalId, usize)>,
    ) -> R<()> {
        let head = self.node();
        self.jump(head);
        self.cur = Some(head);
        if let Some(c) = cond {
            self.value(c, Site::Temp)?;
        }
        let exit = self.node();
        let test = self.cur;
        if cond.is_some() || var.is_some() {
            self.edge(test, exit);
        }
        self.cur = self.fork(test);
        self.loops.push(Loop { head, exit, depth: self.scopes.len() });
        self.scopes.push(Vec::new());
        if let Some((v, line)) = var {
            self.declare(v);
            self.bind(v, line);
        }
        self.block(body, Site::Temp)?;
        self.close_scope();
        self.loops.pop();
        self.jump(head);
        self.cur = Some(exit);
        Ok(())
    }

    fn match_expr(&mut self, scrutinee: &Expr, arms: &[Arm], site: Site) -> R<()> {
        let root = if is_place(self.t, scrutinee) {
            let root = self.root(scrutinee)?;
            if let Root::Local(p) = &root {
                self.emit(Event::Use { place: p.clone(), how: Use::Read, line: scrutinee.line });
            }
            root
        } else {
            self.value(scrutinee, Site::Temp)?;
            Root::Temp
        };
        let from = self.cur;
        let mut ends = Vec::new();
        for arm in arms {
            self.cur = self.fork(from);
            self.scopes.push(Vec::new());
            let mut found = Vec::new();
            bindings(self.t, &arm.pat, Vec::new(), &mut found);
            for b in &found {
                self.take_part(&root, b);
            }
            for b in found {
                self.declare(b.local);
                self.bind(b.local, b.line);
            }
            self.value(&arm.body, site)?;
            self.close_scope();
            ends.push(self.cur);
        }
        self.join(&ends);
        Ok(())
    }

    /// What binding `l` gets of the matched place (section 5): an owned
    /// part moves or copies into it; a borrowed one is projected.
    fn take_part(&mut self, root: &Root, b: &Bound) {
        let Root::Local(p) = root else { return };
        let (l, line) = (b.local, b.line);
        let mut place = p.clone();
        place.steps.extend(b.steps.iter().cloned());
        let local = &self.t.locals[l.0 as usize];
        let copy = is_copy(&local.ty);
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
    }
}

/// A place expression: a local or static, a field or element of a
/// place or temporary, or `*p`.
fn is_place(t: &Typed, e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Path(_) => {
            matches!(t.program.uses.get(&e.id), Some(Def::Local(_) | Def::Static(_)))
        }
        ExprKind::Field { expr, .. } | ExprKind::Index { expr, .. } => is_place(t, expr),
        ExprKind::Unary { op: UnOp::Deref, .. } => true,
        _ => false,
    }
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
