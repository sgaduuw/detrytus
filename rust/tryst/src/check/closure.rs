//! Closures and the `Fn` traits in the checker (docs/tryst.md section
//! 24): a closure's type and its parameters, read from the bound it meets
//! when not written; what it captures, and so which trait it is; `Fn`
//! bounds and what meets them; calls of values; and a named function
//! passed where a bound takes it. Where a capture may go is the move
//! check's (section 26): a closure that captures a borrow holds one.

use super::infer::{Inst, has_vars};
use super::*;
use crate::types::{Capture, CaptureMode, ClosureInfo, fn_name};
use crate::walk::walk_body;

/// How a value with an `Fn` bound is called: the trait, which says how a
/// call uses the value (`Fn` reads it, `FnMut` changes it, `FnOnce` uses
/// it up), and the arguments' modes and types, and the result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FnSig {
    pub kind: FnKind,
    pub params: Vec<(Mode, Ty)>,
    pub ret: Ty,
}

impl FnSig {
    fn subst(&self, args: &[Ty]) -> FnSig {
        FnSig {
            kind: self.kind,
            params: self.params.iter().map(|(m, t)| (*m, subst(t, args))).collect(),
            ret: subst(&self.ret, args),
        }
    }
}

/// An `Fn` bound with its types: the code of `owner` (of its `method`)
/// may call a value of type `param` as `sig` says, and a use of `owner`
/// must give an argument for `param` that meets `sig`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FnBoundTy {
    pub owner: ItemId,
    pub method: Option<usize>,
    /// `Ty::Param` of the bounded parameter.
    pub param: Ty,
    pub sig: FnSig,
}

/// A closure whose body waits for the bound it meets.
pub(super) struct Pending {
    id: ClosureId,
    /// The `unsafe` blocks around the closure, which its body is in.
    unsafe_depth: u32,
}

/// How a closure's body uses a name, before the strongest use of each is
/// its capture.
#[derive(Clone, Copy, PartialEq, Eq)]
enum How {
    Read,
    Change,
    Move,
}

/// `Fn` before `FnMut` before `FnOnce`: a bound is met by any closure
/// at least as capable, one whose rank is no higher.
fn rank(k: FnKind) -> u8 {
    match k {
        FnKind::Fn => 0,
        FnKind::FnMut => 1,
        FnKind::FnOnce => 2,
    }
}

fn kind_name(k: FnKind) -> &'static str {
    match k {
        FnKind::Fn => "Fn",
        FnKind::FnMut => "FnMut",
        FnKind::FnOnce => "FnOnce",
    }
}

impl<'p> Checker<'p> {
    // --- bounds ------------------------------------------------------------------

    /// Each `Fn` bound's types, made in the item that holds it.
    pub(super) fn fn_bound_types(&mut self) -> R<()> {
        let p: &'p Program = self.p;
        for b in &p.fn_bounds {
            let Def::TypeParam(item, i) = b.param else { unreachable!("a type parameter") };
            let sig = self.in_item(b.owner, |c| {
                c.body.method = b.method;
                c.bound_sig(&b.bound)
            })?;
            self.fn_bounds.push(FnBoundTy {
                owner: b.owner,
                method: b.method,
                param: Ty::Param(item, i),
                sig,
            });
        }
        Ok(())
    }

    fn bound_sig(&mut self, b: &FnBound) -> R<FnSig> {
        let mut params = Vec::new();
        for (m, t) in &b.params {
            let ty = self.ty(t)?;
            if *m == Mode::Sink && matches!(ty, Ty::Slice(_)) {
                return self.err(t.line, "a slice cannot be a `sink` parameter");
            }
            params.push((*m, ty));
        }
        let ret = match &b.ret {
            Some(t) => self.ty(t)?,
            None => Ty::Unit,
        };
        if matches!(ret, Ty::Slice(_)) {
            return self.err(
                b.line,
                "an `Fn` bound's result cannot be a slice: a closure returns no view",
            );
        }
        Ok(FnSig { kind: b.kind, params, ret })
    }

    /// The `Fn` bounds the code of `item` (as `method`) may call by.
    pub(super) fn scope_fn_bounds(&self, item: ItemId, method: Option<usize>) -> Vec<(Ty, FnSig)> {
        self.fn_bounds
            .iter()
            .filter(|b| b.owner == item && (b.method.is_none() || b.method == method))
            .map(|b| (b.param.clone(), b.sig.clone()))
            .collect()
    }

    /// The bound `item` (as `method`) puts on its parameter `param`.
    fn bound_on(&self, item: ItemId, method: Option<usize>, param: &Ty) -> Option<&FnBoundTy> {
        self.fn_bounds.iter().find(|b| {
            b.owner == item && (b.method.is_none() || b.method == method) && b.param == *param
        })
    }

    /// Before a use's arguments are checked: each closure or function
    /// given for a parameter with an `Fn` bound gets the bound, at the
    /// use's arguments, to read its parameters from.
    pub(super) fn hint_fns<'e>(
        &mut self,
        inst: &Inst,
        given: impl Iterator<Item = (&'e Ty, &'e Expr)>,
    ) {
        for (declared, e) in given {
            if !matches!(declared, Ty::Param(item, _) if *item == inst.item) || !self.takes_fn(e) {
                continue;
            }
            if let Some(b) = self.bound_on(inst.item, inst.method, declared) {
                let sig = b.sig.subst(&inst.args);
                self.fn_hints.insert(e.id, sig);
            }
        }
    }

    /// A closure, or a path that names a function.
    fn takes_fn(&self, e: &Expr) -> bool {
        match e.kind {
            ExprKind::Closure { .. } => true,
            ExprKind::Path(_) | ExprKind::GenericPath { .. } => {
                matches!(
                    self.p.uses.get(&e.id),
                    Some(Def::Fn(_) | Def::Method(..) | Def::TraitMethod(..))
                )
            }
            _ => false,
        }
    }

    /// A finished use's `Fn` bounds against its arguments (`args`, one
    /// per parameter of its item): each a closure, function or bounded
    /// parameter that fits.
    pub(super) fn check_fn_bounds(&mut self, inst: &Inst, args: &[Ty], line: usize) -> R<()> {
        let mine: Vec<FnBoundTy> = self
            .fn_bounds
            .iter()
            .filter(|b| b.owner == inst.item && (b.method.is_none() || b.method == inst.method))
            .cloned()
            .collect();
        for b in mine {
            let Ty::Param(_, i) = b.param else { unreachable!("a type parameter") };
            if !inst.open.contains(&i) {
                continue;
            }
            let want = self.norm_fn(&b.sig.subst(args));
            let arg = args[i as usize].clone();
            if let Ty::Closure(c, _) = arg {
                self.force(c, Some(&want))?;
            }
            if let Err(why) = self.meets(&arg, &want) {
                return self.err(
                    line,
                    format!(
                        "`{}` needs `{}` to be `{}`, and {why}",
                        inst.shown,
                        self.param_name(inst.item, i),
                        self.show_fn(kind_name(want.kind), &want)
                    ),
                );
            }
        }
        Ok(())
    }

    /// An impl's `Fn` bounds at its arguments `args`, when it is asked
    /// whether it gives a type a trait: whether they hold. A closure whose
    /// body still waits for a bound meets none here.
    pub(super) fn impl_fn_bounds_hold(&self, imp: ItemId, args: &[Ty]) -> bool {
        self.fn_bounds.iter().filter(|b| b.owner == imp && b.method.is_none()).all(|b| {
            let Ty::Param(_, i) = b.param else { unreachable!("a type parameter") };
            let want = self.norm_fn(&b.sig.subst(args));
            self.meets(&args[i as usize], &want).is_ok()
        })
    }

    /// Whether a trait method's type parameter (`theirs`: trait, method,
    /// parameter) and an impl method's (`mine`) have the same `Fn`
    /// bounds, the trait's read at `args`, which put it in the impl's
    /// terms.
    pub(super) fn same_fn_bounds(
        &self,
        theirs: (ItemId, usize, usize),
        mine: (ItemId, usize, usize),
        args: &[Ty],
    ) -> bool {
        let of = |(item, m, i): (ItemId, usize, usize)| -> Vec<&FnSig> {
            let param = Ty::Param(item, i as u32);
            let on = |b: &&FnBoundTy| b.owner == item && b.method == Some(m) && b.param == param;
            self.fn_bounds.iter().filter(on).map(|b| &b.sig).collect()
        };
        let (t, m) = (of(theirs), of(mine));
        t.len() == m.len()
            && t.iter().all(|ts| {
                let ts = self.norm_fn(&ts.subst(args));
                m.iter().any(|ms| self.norm_fn(ms) == ts)
            })
    }

    fn norm_fn(&self, s: &FnSig) -> FnSig {
        FnSig {
            kind: s.kind,
            params: s.params.iter().map(|(m, t)| (*m, self.normalize(t))).collect(),
            ret: self.normalize(&s.ret),
        }
    }

    /// Whether a value of `ty` meets `want`, or why not.
    fn meets(&self, ty: &Ty, want: &FnSig) -> Result<(), String> {
        let fits = |have: &FnSig| {
            have.params.len() == want.params.len()
                && have.params.iter().zip(&want.params).all(|(a, b)| a.0 == b.0 && a.1 == b.1)
                && have.ret == want.ret
        };
        match ty {
            Ty::Never => Ok(()),
            Ty::Closure(c, _) if self.pending.iter().any(|p| p.id == *c) => {
                Err("the closure's parameters are not known there: write their types".to_string())
            }
            Ty::Closure(c, args) => {
                let have = self.norm_fn(&self.closure_fn(*c).subst(args));
                if rank(have.kind) > rank(want.kind) {
                    let info = &self.adts.closures[c.0 as usize];
                    let (mode, verb) = match have.kind {
                        FnKind::FnOnce => (CaptureMode::Move, "moves"),
                        _ => (CaptureMode::Inout, "changes"),
                    };
                    let cap = info.captures.iter().find(|k| k.mode == mode);
                    let what = cap.map_or(String::new(), |k| {
                        format!(": it {verb} `{}`", self.p.locals[k.place.0 as usize].name)
                    });
                    return Err(format!("the closure is `{}`{what}", kind_name(have.kind)));
                }
                if fits(&have) {
                    Ok(())
                } else {
                    Err(format!("the closure is `{}`", self.show_fn(kind_name(have.kind), &have)))
                }
            }
            Ty::FnItem(def, args) => {
                let have = self.item_fn(*def, args);
                // A `let` parameter of a `Copy` type takes what a `sink` one
                // would: the copy is passed, and nothing tells them apart.
                let copies = |a: &(Mode, Ty), b: &(Mode, Ty)| {
                    a.1 == b.1
                        && (a.0 == b.0 || (a.0, b.0) == (Mode::Let, Mode::Sink) && self.copy(&a.1))
                };
                let named_fits = have.params.len() == want.params.len()
                    && have.params.iter().zip(&want.params).all(|(a, b)| copies(a, b))
                    && have.ret == want.ret;
                if named_fits {
                    Ok(())
                } else {
                    let name = fn_name(*def, self.p);
                    Err(format!("`{name}` is `{}`", self.show_fn("fn", &have)))
                }
            }
            Ty::Param(..) | Ty::Assoc(..) => {
                let shown = self.show(ty);
                let mut bounds = self.body.fn_bounds.iter().filter(|(t, _)| t == ty).peekable();
                if bounds.peek().is_none() {
                    return Err(format!("`{shown}` has no `Fn` bound"));
                }
                let mut seen = None;
                for (_, have) in bounds {
                    let have = self.norm_fn(have);
                    if rank(have.kind) <= rank(want.kind) && fits(&have) {
                        return Ok(());
                    }
                    seen = Some(have);
                }
                let have = seen.expect("one bound at least");
                Err(format!("`{shown}` is bounded `{}`", self.show_fn(kind_name(have.kind), &have)))
            }
            _ => Err(format!("`{}` is not a closure or a function", self.show(ty))),
        }
    }

    /// `Fn(Word, inout Word) -> Word`, after `head`.
    pub(super) fn show_fn(&self, head: &str, s: &FnSig) -> String {
        let params: Vec<String> = s
            .params
            .iter()
            .map(|(m, t)| {
                let mode = match m {
                    Mode::Let => "",
                    Mode::Inout => "inout ",
                    Mode::Sink => "sink ",
                };
                format!("{mode}{}", self.show(t))
            })
            .collect();
        let ret =
            if s.ret == Ty::Unit { String::new() } else { format!(" -> {}", self.show(&s.ret)) };
        format!("{head}({}){ret}", params.join(", "))
    }

    /// How a closure is called: as its body makes it.
    fn closure_fn(&self, c: ClosureId) -> FnSig {
        let info = &self.adts.closures[c.0 as usize];
        FnSig {
            kind: info.kind,
            params: info.sig.params.iter().map(|p| (p.mode, p.ty.clone())).collect(),
            ret: info.sig.ret.clone(),
        }
    }

    /// How a function passed as a closure is called: as its signature
    /// says, a method's receiver first; it is `Fn`, holding nothing.
    fn item_fn(&self, def: Def, args: &[Ty]) -> FnSig {
        let sig = &self.sigs[&def];
        let mut params = Vec::new();
        if let (Some((mode, _)), Def::Method(imp, _)) = (sig.receiver, def) {
            params.push((mode, self.normalize(&subst(&self.impl_self[&imp], args))));
        }
        params.extend(sig.params.iter().map(|p| (p.mode, self.normalize(&subst(&p.ty, args)))));
        FnSig { kind: FnKind::Fn, params, ret: self.normalize(&subst(&sig.ret, args)) }
    }

    // --- a named function as a closure --------------------------------------------

    /// `double`, `Self::is_free` or `max[Word]` where an `Fn` bound takes
    /// it (section 24): its type arguments are given, or read from the
    /// bound.
    pub(super) fn fn_item(
        &mut self,
        e: &Expr,
        def: Def,
        path: &[String],
        given: &[SegmentArgs],
        hint: &FnSig,
    ) -> R<Ty> {
        self.no_drop_call(def, e.line)?;
        let shown = path.join("::");
        let sig = self.sigs[&def].clone();
        if sig.external {
            return self.err(
                e.line,
                format!(
                    "`{shown}` is an `extern fn`, which needs `unsafe` to call: pass a closure that calls it in `unsafe`"
                ),
            );
        }
        // An `Order` parameter makes an instance per value (section 22),
        // and a call through a bound passes a value.
        let order = self.order.map(|o| Ty::Adt(o, Vec::new()));
        if let Some(p) = sig.params.iter().find(|p| Some(&p.ty) == order.as_ref()) {
            return self.err(
                e.line,
                format!(
                    "`{shown}` takes `{}` as a constant `Order`, which a call through an `Fn` bound cannot give: pass a closure that calls it",
                    p.name
                ),
            );
        }
        // A bound has no `from`, so the code that calls the function
        // through it could not see what its result views (section 19).
        if sig.from.is_some() {
            return self.err(
                e.line,
                format!(
                    "`{shown}` returns a view (`from`), which an `Fn` bound cannot say: pass a closure"
                ),
            );
        }
        let (item, method) = match def {
            Def::Fn(f) => (f, None),
            Def::Method(imp, k) => (imp, Some(k)),
            _ => {
                return self.err(
                    e.line,
                    format!(
                        "`{shown}` is a trait's function: pass a closure that calls it, such as `fn(x) {shown}(x)`"
                    ),
                );
            }
        };
        let mut inst = self.begin(&shown, item, method, false);
        self.give(&mut inst, def, path, given, e.line)?;
        let have = self.item_fn(def, &inst.args);
        if have.params.len() == hint.params.len() {
            for ((_, a), (_, b)) in have.params.iter().zip(&hint.params) {
                self.unify(a, b);
            }
            self.unify(&have.ret, &hint.ret);
        }
        let mut args = self.finish(inst, e.line)?;
        // Another method's parameter is `()`, as in an instance of `def`:
        // nothing outside its item can give it a type.
        for (a, p) in args.iter_mut().zip(self.p.type_params.get(&item).into_iter().flatten()) {
            if p.method.is_some() && p.method != method {
                *a = Ty::Unit;
            }
        }
        Ok(Ty::FnItem(def, args))
    }

    // --- calls of values ------------------------------------------------------------

    /// `f(x)` where `f` is a closure, a function passed as one, or a
    /// value whose type has an `Fn` bound: the call takes the value as
    /// its trait says (section 24).
    pub(super) fn value_call(
        &mut self,
        id: ExprId,
        callee: &Expr,
        args: &[Arg],
        line: usize,
    ) -> R<Ty> {
        let ty = self.expr(callee, None)?;
        let ty = self.resolved(&ty);
        let who = match &callee.kind {
            ExprKind::Path(p) => format!("`{}`", p.join("::")),
            _ => "this value".to_string(),
        };
        let (sig, names) = match &ty {
            Ty::Closure(c, a) => {
                self.force(*c, None)?;
                let info = &self.adts.closures[c.0 as usize];
                let names = info.sig.params.iter().map(|p| p.name.clone()).collect();
                (self.closure_fn(*c).subst(a), names)
            }
            Ty::FnItem(def, a) => (self.item_fn(*def, a), Vec::new()),
            Ty::Param(..) | Ty::Assoc(..) => {
                match self.body.fn_bounds.iter().find(|(t, _)| *t == ty) {
                    Some((_, s)) => (s.clone(), Vec::new()),
                    None => {
                        return self.err(
                            line,
                            format!(
                                "`{}` has no `Fn` bound, so {who} cannot be called",
                                self.show(&ty)
                            ),
                        );
                    }
                }
            }
            _ => {
                return self.err(
                    line,
                    format!("{who} is not a function or a closure, so it cannot be called"),
                );
            }
        };
        let place = matches!(
            callee.kind,
            ExprKind::Path(_)
                | ExprKind::Field { .. }
                | ExprKind::TupleField { .. }
                | ExprKind::Index { .. }
                | ExprKind::Unary { op: UnOp::Deref, .. }
        );
        match sig.kind {
            FnKind::FnMut if place => self.mutable_place(callee, "called as `FnMut`")?,
            FnKind::FnOnce => self.no_move_by_index(callee)?,
            _ => {}
        }
        let params: Vec<ParamTy> = sig
            .params
            .iter()
            .enumerate()
            .map(|(k, (mode, ty))| ParamTy {
                name: names.get(k).cloned().unwrap_or_else(|| format!("argument {}", k + 1)),
                mode: *mode,
                mutable: false,
                ty: ty.clone(),
            })
            .collect();
        let shown = who.trim_matches('`').to_string();
        self.args(&shown, &params, args, line)?;
        let ret = self.normalize(&sig.ret);
        self.value_calls.insert(id, sig);
        Ok(ret)
    }

    // --- closures --------------------------------------------------------------------

    /// A closure expression: a type of its own. Its body is checked now
    /// when a bound is known for it, else when one is (or a call, or the
    /// end of the function, needs it), so its parameters can be read
    /// from the bound it meets later (section 24's `Holder`).
    pub(super) fn closure(&mut self, e: &Expr) -> R<Ty> {
        let Some(within) = self.body.def else {
            return self.err(e.line, "a closure is written in a function's body");
        };
        let id = ClosureId(self.adts.closures.len() as u32);
        let sig = Sig {
            name: "closure".to_string(),
            receiver: None,
            params: Vec::new(),
            ret: Ty::Never,
            external: false,
            from: None,
        };
        self.adts.closures.push(ClosureInfo {
            captures: Vec::new(),
            kind: FnKind::Fn,
            sig,
            expr: e.id,
            within,
            line: e.line,
        });
        let pending = Pending { id, unsafe_depth: self.body.unsafe_depth };
        match self.fn_hints.remove(&e.id) {
            Some(h) => self.closure_body(pending, Some(&h))?,
            None => self.pending.push(pending),
        }
        Ok(Ty::Closure(id, own_args(self.p, within)))
    }

    /// Checks closure `id`'s body now, against `hint`, if it waits.
    pub(super) fn force(&mut self, id: ClosureId, hint: Option<&FnSig>) -> R<()> {
        if let Some(k) = self.pending.iter().position(|p| p.id == id) {
            let p = self.pending.remove(k);
            self.closure_body(p, hint)?;
        }
        Ok(())
    }

    /// Checks each waiting closure in `tys`, at any depth, whose
    /// parameters' types are all written: nothing is left to read from a
    /// bound but their modes, which are then `let`. Whether it checked
    /// any.
    pub(super) fn force_written(&mut self, tys: &[Ty]) -> R<bool> {
        let mut forced = false;
        for (c, params) in self.waiting_in(tys) {
            if params.iter().all(|q| q.ty.is_some()) {
                self.force(c, None)?;
                forced = true;
            }
        }
        Ok(forced)
    }

    /// A trait bound refused (`e`) for a use whose type arguments hold a
    /// closure. When the type lacking the trait has an impl of it, what
    /// failed is that impl's `Fn` bounds (`lacking` goes on into its other
    /// bounds): a waiting closure with a parameter's type unwritten
    /// cannot be given it by a bound behind a trait, so the error says to
    /// write it; a checked one says why it falls short. A type that lacks
    /// the trait for another reason gets neither.
    pub(super) fn name_unwritten(&self, mut e: Error, inst: &Inst, tys: &[Ty]) -> Error {
        let Some((_, _, part, lacks)) = self.first_lack(inst, tys) else { return e };
        let Some((imp, args)) = self.impl_for(lacks, &part) else { return e };
        let unwritten =
            self.waiting_in(tys).into_iter().flat_map(|(_, ps)| ps).find(|q| q.ty.is_none());
        if let Some(q) = unwritten {
            e.message.push_str(&format!(
                ": the closure's parameter `{n}` has no type written, and a bound behind a trait gives it none: write it, as `{n}: T`",
                n = q.name
            ));
        } else if let Some(why) = self.impl_fn_reason(imp, &args) {
            e.message.push_str(&format!(": {why}"));
        }
        e
    }

    /// Why one of `imp`'s `Fn` bounds does not hold at `args`, as `meets`
    /// says; a closure that took a `let` mode where the bound has `inout`
    /// is told to write it.
    fn impl_fn_reason(&self, imp: ItemId, args: &[Ty]) -> Option<String> {
        let mut bounds = self.fn_bounds.iter().filter(|b| b.owner == imp && b.method.is_none());
        bounds.find_map(|b| {
            let Ty::Param(_, i) = b.param else { unreachable!("a type parameter") };
            let want = self.norm_fn(&b.sig.subst(args));
            let have = &args[i as usize];
            let why = self.meets(have, &want).err()?;
            let Ty::Closure(c, cargs) = have else { return Some(why) };
            let got = self.closure_fn(*c).subst(cargs);
            let inout =
                got.params.len() == want.params.len()
                    && got.params.iter().zip(&want.params).any(|(g, w)| {
                        g.0 != w.0 && w.0 == Mode::Inout && self.normalize(&g.1) == w.1
                    });
            Some(if inout { format!("{why}: write `inout` before its parameter") } else { why })
        })
    }

    /// The waiting closures in `tys`, at any depth, with their parameters.
    fn waiting_in(&self, tys: &[Ty]) -> Vec<(ClosureId, &'p [ClosureParam])> {
        let mut found = Vec::new();
        for t in tys {
            closures_in(t, &mut found);
        }
        found
            .into_iter()
            .filter(|c| self.pending.iter().any(|p| p.id == *c))
            .map(|c| {
                let info = &self.adts.closures[c.0 as usize];
                let e = self.find_closure(info.within, info.expr);
                let ExprKind::Closure { params, .. } = &e.kind else { unreachable!("a closure") };
                (c, &params[..])
            })
            .collect()
    }

    /// Checks every waiting closure made after `after` (all, for `None`)
    /// with no bound: its parameters are as written.
    pub(super) fn settle(&mut self, after: Option<ClosureId>) -> R<()> {
        while let Some(k) = self.pending.iter().position(|p| after.is_none_or(|a| p.id > a)) {
            let p = self.pending.remove(k);
            self.closure_body(p, None)?;
        }
        Ok(())
    }

    /// Every closure still waiting, once its function's body is done.
    pub(super) fn settle_pending(&mut self) -> R<()> {
        self.settle(None)
    }

    /// A closure's parameters, body and captures, its parameters' modes
    /// and types read from `hint` where not written.
    fn closure_body(&mut self, p: Pending, hint: Option<&FnSig>) -> R<()> {
        let id = p.id;
        let (within, expr) = {
            let c = &self.adts.closures[id.0 as usize];
            (c.within, c.expr)
        };
        let e = self.find_closure(within, expr);
        let ExprKind::Closure { params, body } = &e.kind else { unreachable!("a closure") };
        let bound = hint.map(|h| self.show_fn(kind_name(h.kind), &self.zonked_fn(h)));
        if let (Some(h), Some(b)) = (hint, &bound)
            && h.params.len() != params.len()
        {
            return self.err(
                e.line,
                format!(
                    "the closure takes {}, and the bound `{b}` {}",
                    plural(params.len(), "parameter"),
                    h.params.len()
                ),
            );
        }
        let mut sig_params = Vec::new();
        for (k, cp) in params.iter().enumerate() {
            let from = hint.map(|h| (h.params[k].0, self.resolved(&h.params[k].1)));
            let written = cp.ty.as_ref().map(|t| self.ty(t)).transpose()?;
            let b = bound.as_deref().unwrap_or("");
            let ty = match (written, &from) {
                (Some(w), Some((_, t))) => {
                    if !self.unify(t, &w) {
                        let (ws, ts) = self.show_apart(&w, t);
                        return self.err(
                            cp.line,
                            format!(
                                "the closure takes `{}` as {ws}, and the bound `{b}` takes it as {ts}",
                                cp.name
                            ),
                        );
                    }
                    w
                }
                (Some(w), None) => w,
                (None, Some((_, t))) if !has_vars(t) => t.clone(),
                (None, _) => {
                    return self.err(
                        cp.line,
                        format!(
                            "the type of `{}` is not known: write it, as `{}: T`, or pass the closure where an `Fn` bound gives it",
                            cp.name, cp.name
                        ),
                    );
                }
            };
            let mode = match (cp.mode, from.as_ref().map(|f| f.0)) {
                (Some(m), Some(t)) if m != t => {
                    let as_ = |m: Mode| {
                        let w = match m {
                            Mode::Let => "",
                            Mode::Inout => "inout ",
                            Mode::Sink => "sink ",
                        };
                        format!("`{w}{}`", cp.name)
                    };
                    return self.err(
                        cp.line,
                        format!(
                            "the closure takes `{}` as {}, and the bound `{b}` takes it as {}",
                            cp.name,
                            as_(m),
                            as_(t)
                        ),
                    );
                }
                (Some(m), _) | (None, Some(m)) => m,
                (None, None) => Mode::Let,
            };
            if mode == Mode::Sink && matches!(ty, Ty::Slice(_)) {
                return self.err(cp.line, "a slice cannot be a `sink` parameter");
            }
            let mutable = mode == Mode::Inout || (mode == Mode::Sink && cp.mutable);
            let local = LocalTy { ty: ty.clone(), kind: LocalKind::Param(mode), mutable };
            self.set_local(self.p.bindings[&cp.id], local);
            sig_params.push(ParamTy { name: cp.name.clone(), mode, mutable: cp.mutable, ty });
        }
        let ret = match hint {
            Some(h) => self.resolved(&h.ret),
            None => self.fresh(),
        };
        // The body is a function's: its own `return`, no loop to leave,
        // and the `unsafe` it is written in.
        let saved_ret = self.body.ret.replace(ret.clone());
        let saved_loops = std::mem::take(&mut self.body.loops);
        let saved_conds = std::mem::take(&mut self.body.while_conds);
        let saved_unsafe = std::mem::replace(&mut self.body.unsafe_depth, p.unsafe_depth);
        self.body.closures += 1;
        let r = self.arg_against(body, &ret).and_then(|()| self.no_move_by_index(body));
        self.body.closures -= 1;
        self.body.ret = saved_ret;
        self.body.loops = saved_loops;
        self.body.while_conds = saved_conds;
        self.body.unsafe_depth = saved_unsafe;
        r?;
        // What the body made waits no more: its captures count.
        self.settle(Some(id))?;
        let ret = self.resolved(&ret);
        if matches!(ret, Ty::Slice(_)) {
            return self.err(
                e.line,
                "a closure cannot return a slice: it has no `from` to say what the slice views (section 19)",
            );
        }
        if hint.is_none() && has_vars(&ret) {
            return self
                .err(e.line, "this closure never gives a value, so its result type is not known");
        }
        if has_vars(&ret) {
            self.open_closures.push(id);
        }
        let (captures, kind) = self.captures(e, body);
        let c = &mut self.adts.closures[id.0 as usize];
        c.captures = captures;
        c.kind = kind;
        c.sig.params = sig_params;
        c.sig.ret = ret;
        Ok(())
    }

    fn zonked_fn(&self, s: &FnSig) -> FnSig {
        FnSig {
            kind: s.kind,
            params: s.params.iter().map(|(m, t)| (*m, self.resolved(t))).collect(),
            ret: self.resolved(&s.ret),
        }
    }

    /// Puts the variables bound so far in the signatures of closures
    /// checked inside a use, before the use's variables go.
    pub(super) fn close_open_closures(&mut self) {
        for id in std::mem::take(&mut self.open_closures) {
            let ret = self.resolved(&self.adts.closures[id.0 as usize].sig.ret);
            if has_vars(&ret) {
                self.open_closures.push(id);
            }
            self.adts.closures[id.0 as usize].sig.ret = ret;
        }
    }

    /// The closure expression `id` in the body of `within`.
    fn find_closure(&self, within: Def, id: ExprId) -> &'p Expr {
        let p: &'p Program = self.p;
        let body: &'p Block = match (within, &p.items[within_item(within).0].1) {
            (Def::Fn(_), Item::Fn(f)) => &f.body,
            (Def::Method(_, k), Item::Impl(i)) => &i.methods[k].body,
            (Def::TraitMethod(_, j), Item::Trait(t)) => match &t.items[j as usize] {
                TraitItem::Fn(f) => f.body.as_ref().expect("a default body"),
                TraitItem::Type { .. } => unreachable!("a method"),
            },
            _ => unreachable!("a closure is in a function's body"),
        };
        let mut found = None;
        let _ = walk_body(body, &mut |x: &'p Expr| {
            if x.id == id {
                found = Some(x);
                return Err(());
            }
            Ok(())
        });
        found.expect("a closure is in the body it was made in")
    }

    // --- captures --------------------------------------------------------------------

    /// What closure `e` captures (section 24): each name of the function
    /// around it that its body uses, as its strongest use says, in the
    /// order first used; and so the trait it is.
    fn captures(&self, e: &Expr, body: &Expr) -> (Vec<Capture>, FnKind) {
        let (lo, hi) = self.p.closure_locals[&e.id];
        let mut caps = Caps { lo, hi, out: Vec::new() };
        // The body's value is the closure's result: it moves out.
        self.uses(body, How::Move, &mut caps);
        let captures: Vec<Capture> = caps
            .out
            .into_iter()
            .map(|(l, mode)| Capture { place: l, mode, ty: self.local(l).ty.clone() })
            .collect();
        let has = |m| captures.iter().any(|c| c.mode == m);
        let kind = if has(CaptureMode::Move) {
            FnKind::FnOnce
        } else if has(CaptureMode::Inout) {
            FnKind::FnMut
        } else {
            FnKind::Fn
        };
        (captures, kind)
    }

    /// How expression `e`, used as `how` says, uses the captured names.
    fn uses(&self, e: &Expr, how: How, caps: &mut Caps) {
        // A part of a place used as a whole: moving a field that is not
        // Copy moves out of the root, but for a slice, a view that stays
        // where it is; changing one changes the root.
        let stays = |t: &Ty| matches!(t, Ty::Slice(_)) || self.copy(t);
        let part = || match how {
            How::Move if self.types.get(&e.id).is_some_and(stays) => How::Read,
            h => h,
        };
        match &e.kind {
            ExprKind::Path(_) => {
                if let Some(Def::Local(l)) = self.p.uses.get(&e.id) {
                    let ty = &self.local(*l).ty;
                    // A `Copy` value read is copied in: the closure holds no
                    // borrow of it. A slice is a view, borrowed as it is.
                    let mode = match how {
                        How::Change => CaptureMode::Inout,
                        How::Read | How::Move if self.copy(ty) => CaptureMode::Copy,
                        How::Read => CaptureMode::Let,
                        How::Move if matches!(ty, Ty::Slice(_)) => CaptureMode::Let,
                        How::Move => CaptureMode::Move,
                    };
                    caps.add(*l, mode);
                }
            }
            ExprKind::Field { expr, .. } | ExprKind::TupleField { expr, .. } => {
                self.uses(expr, part(), caps)
            }
            // Nothing moves out of an element (section 8).
            ExprKind::Index { expr, index } => {
                self.uses(index, How::Read, caps);
                self.uses(expr, if how == How::Change { How::Change } else { How::Read }, caps);
            }
            // Nor out of a box, whose contents are part of it.
            ExprKind::Unary { op: UnOp::Deref, expr }
                if how == How::Change && self.is_box(expr) =>
            {
                self.uses(expr, How::Change, caps)
            }
            ExprKind::Unary { expr, .. } | ExprKind::Cast { expr, .. } => {
                self.uses(expr, How::Read, caps)
            }
            ExprKind::Binary { lhs, rhs, .. } => {
                self.uses(lhs, How::Read, caps);
                self.uses(rhs, How::Read, caps);
            }
            ExprKind::Range { lo, hi } => {
                for x in [lo, hi].into_iter().flatten() {
                    self.uses(x, How::Read, caps);
                }
            }
            ExprKind::Assign { op, target, value } => {
                self.uses(target, How::Change, caps);
                self.uses(value, if op.is_some() { How::Read } else { How::Move }, caps);
            }
            ExprKind::Call { callee, args } => {
                let modes = self.call_modes(e, callee, args.len());
                if let Some(sig) = self.value_calls.get(&e.id) {
                    let how = match sig.kind {
                        FnKind::Fn => How::Read,
                        FnKind::FnMut => How::Change,
                        FnKind::FnOnce => How::Move,
                    };
                    self.uses(callee, how, caps);
                }
                for (a, m) in args.iter().zip(modes) {
                    self.uses(&a.expr, m, caps);
                }
            }
            ExprKind::MethodCall { recv, args, .. } => {
                let (recv_how, modes) = match self.methods.get(&e.id) {
                    Some(def) => {
                        let sig = &self.sigs[def];
                        let r = sig.receiver.map_or(How::Read, |(m, _)| by_mode(m));
                        (r, sig.params.iter().map(|p| by_mode(p.mode)).collect())
                    }
                    None => (How::Read, vec![How::Read; args.len()]),
                };
                self.uses(recv, recv_how, caps);
                for (a, m) in args.iter().zip(modes) {
                    self.uses(&a.expr, m, caps);
                }
            }
            ExprKind::Tuple(items) | ExprKind::Array(items) => {
                items.iter().for_each(|x| self.uses(x, How::Move, caps))
            }
            ExprKind::StructLit { fields, .. } => {
                fields.iter().for_each(|f| self.uses(&f.value, How::Move, caps))
            }
            ExprKind::Repeat { elem, .. } => self.uses(elem, How::Move, caps),
            ExprKind::Return(v) => v.iter().for_each(|x| self.uses(x, How::Move, caps)),
            ExprKind::Try(x) => self.uses(x, How::Move, caps),
            ExprKind::If { links, otherwise } => {
                for l in links {
                    self.uses(&l.cond, How::Read, caps);
                    self.block_uses(&l.then, caps);
                }
                otherwise.iter().for_each(|b| self.block_uses(b, caps));
            }
            ExprKind::IfLet { pat, scrutinee, then, otherwise } => {
                self.scrutinee_uses(pat, scrutinee, caps);
                self.block_uses(then, caps);
                otherwise.iter().for_each(|b| self.block_uses(b, caps));
            }
            ExprKind::WhileLet { pat, scrutinee, body } => {
                self.scrutinee_uses(pat, scrutinee, caps);
                self.block_uses(body, caps);
            }
            ExprKind::Match { scrutinee, arms } => {
                let pats: Vec<&Pattern> = arms.iter().map(|a| &a.pat).collect();
                self.matched_uses(&pats, scrutinee, caps);
                for a in arms {
                    a.guard.iter().for_each(|g| self.uses(g, How::Read, caps));
                    self.uses(&a.body, How::Move, caps);
                }
            }
            ExprKind::While { cond, body } => {
                self.uses(cond, How::Read, caps);
                self.block_uses(body, caps);
            }
            // A slice is borrowed for the loop, `inout` by `for inout`; an
            // iterator is used up.
            ExprKind::For { mode, iter, body, .. } => {
                let how = match (mode, self.types.get(&iter.id)) {
                    (Mode::Inout, _) => How::Change,
                    (_, Some(Ty::Slice(_)) | None) => How::Read,
                    _ => How::Move,
                };
                self.uses(iter, how, caps);
                self.block_uses(body, caps);
            }
            ExprKind::Loop { body } => self.block_uses(body, caps),
            ExprKind::Block(b) | ExprKind::Unsafe(b) => self.block_uses(b, caps),
            // A closure inside takes what it captures from outside this
            // one through this one, as it holds it.
            ExprKind::Closure { .. } => {
                if let Some(Ty::Closure(c, _)) = self.types.get(&e.id) {
                    for k in &self.adts.closures[c.0 as usize].captures {
                        caps.add(k.place, k.mode);
                    }
                }
            }
            ExprKind::Unit
            | ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Str(_)
            | ExprKind::Char(_)
            | ExprKind::Bool(_)
            | ExprKind::GenericPath { .. }
            | ExprKind::Break
            | ExprKind::Continue => {}
        }
    }

    /// A block moves its value out, whatever then uses it, and so do the
    /// blocks of an `if` and the arms of a `match`.
    fn block_uses(&self, b: &Block, caps: &mut Caps) {
        for s in &b.stmts {
            match s {
                Stmt::Let { init: Some(x), .. } | Stmt::Expr { expr: x, .. } => {
                    self.uses(x, How::Move, caps)
                }
                Stmt::Let { init: None, .. } => {}
                Stmt::LetPat { pat, init, otherwise, .. } => {
                    self.scrutinee_uses(pat, init, caps);
                    otherwise.iter().for_each(|x| self.uses(x, How::Move, caps));
                }
            }
        }
        if let Some(t) = &b.tail {
            self.uses(t, How::Move, caps);
        }
    }

    fn scrutinee_uses(&self, pat: &Pattern, e: &Expr, caps: &mut Caps) {
        self.matched_uses(&[pat], e, caps)
    }

    /// A place taken apart by patterns: moved where a binding takes an
    /// owned part that is not Copy, changed where one binds an exclusive
    /// part, else read. A value that is not a place is moved.
    fn matched_uses(&self, pats: &[&Pattern], e: &Expr, caps: &mut Caps) {
        if !self.is_place(e) {
            return self.uses(e, How::Move, caps);
        }
        let mut how = How::Read;
        for p in pats {
            pattern_locals(self.p, p, &mut |l| {
                let local = self.local(l);
                match local.kind {
                    LocalKind::Pattern(Hold::Owned) if !self.copy(&local.ty) => how = How::Move,
                    LocalKind::Pattern(Hold::Exclusive) if how != How::Move => how = How::Change,
                    _ => {}
                }
            });
        }
        self.uses(e, how, caps)
    }

    /// How a call takes each argument: by its parameters' modes. A
    /// variant's values move in; `addr_mut` changes its place.
    fn call_modes(&self, e: &Expr, callee: &Expr, n: usize) -> Vec<How> {
        if let Some(sig) = self.value_calls.get(&e.id) {
            return sig.params.iter().map(|(m, _)| by_mode(*m)).collect();
        }
        match self.p.uses.get(&callee.id) {
            Some(def @ (Def::Fn(_) | Def::Method(..) | Def::TraitMethod(..))) => {
                let sig = &self.sigs[def];
                let receiver = sig.receiver.iter().map(|r| by_mode(r.0));
                receiver.chain(sig.params.iter().map(|p| by_mode(p.mode))).collect()
            }
            Some(Def::Variant(..)) => vec![How::Move; n],
            Some(Def::Builtin("addr_mut")) => vec![How::Change; n],
            Some(Def::Builtin("write")) => {
                (0..n).map(|i| if i == 0 { How::Change } else { How::Read }).collect()
            }
            Some(Def::Builtin("put")) => vec![How::Read, How::Move],
            _ => vec![How::Read; n],
        }
    }
}

fn by_mode(m: Mode) -> How {
    match m {
        Mode::Let => How::Read,
        Mode::Inout => How::Change,
        Mode::Sink => How::Move,
    }
}

/// Each closure type in `ty`.
fn closures_in(ty: &Ty, out: &mut Vec<ClosureId>) {
    match ty {
        Ty::Closure(c, ts) => {
            out.push(*c);
            ts.iter().for_each(|t| closures_in(t, out));
        }
        Ty::Array(t, _) | Ty::Slice(t) | Ty::Ptr(_, t) | Ty::Assoc(t, ..) => closures_in(t, out),
        Ty::Adt(_, ts) | Ty::Tuple(ts) | Ty::FnItem(_, ts) => {
            ts.iter().for_each(|t| closures_in(t, out))
        }
        _ => {}
    }
}

/// The type parameters of the item `within` belongs to, a trait's `Self`
/// last, each as itself: a closure's type arguments in the body it is
/// written in (`Ty::Closure`), which an instance of that body replaces.
fn own_args(p: &Program, within: Def) -> Vec<Ty> {
    let item = within_item(within);
    let n = p.type_params.get(&item).map_or(0, Vec::len) as u32;
    let me = matches!(within, Def::TraitMethod(..)).then_some(n);
    (0..n).chain(me).map(|i| Ty::Param(item, i)).collect()
}

/// The item a function, method or trait default belongs to.
fn within_item(def: Def) -> ItemId {
    match def {
        Def::Fn(f) => f,
        Def::Method(i, _) | Def::TraitMethod(i, _) => i,
        other => unreachable!("a function, not {other:?}"),
    }
}

/// Calls `f` on each local pattern `p` binds.
fn pattern_locals(p: &Program, pat: &Pattern, f: &mut impl FnMut(LocalId)) {
    match &pat.kind {
        PatKind::Bind(_) => {
            if let Some(&l) = p.bindings.get(&pat.id) {
                f(l);
            }
        }
        PatKind::Tuple { pats, .. } | PatKind::Elems { pats, .. } | PatKind::Or(pats) => {
            pats.iter().for_each(|q| pattern_locals(p, q, f))
        }
        PatKind::Struct { fields, .. } => {
            fields.iter().for_each(|fp| pattern_locals(p, &fp.pat, f))
        }
        PatKind::Wild
        | PatKind::Bool(_)
        | PatKind::Int(_)
        | PatKind::Range { .. }
        | PatKind::Path(_) => {}
    }
}

/// The names a closure captures as its body is walked.
struct Caps {
    /// The locals the closure declares, `lo` up to `hi`: none of them is
    /// a capture.
    lo: LocalId,
    hi: LocalId,
    out: Vec<(LocalId, CaptureMode)>,
}

impl Caps {
    fn add(&mut self, l: LocalId, mode: CaptureMode) {
        if (self.lo..self.hi).contains(&l) {
            return;
        }
        match self.out.iter_mut().find(|(x, _)| *x == l) {
            Some((_, m)) => *m = (*m).max(mode),
            None => self.out.push((l, mode)),
        }
    }
}
