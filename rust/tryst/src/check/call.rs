//! Uses of items that may be generic (docs/tryst.md sections 6, 7, 13, 14
//! and 20): paths, calls of functions, methods, trait methods and
//! variants, method calls and struct literals. Each finds its type
//! arguments (crate::check::infer), given or inferred, and the bounds they
//! must meet.

use super::infer::{Inst, has_vars};
use super::method::Found;
use super::*;

/// What a use calls: what to record it as, and the callee's parameters
/// and result, written in its item's type parameters.
struct Call<'a> {
    record: Option<(ExprId, Def)>,
    params: &'a [ParamTy],
    ret: &'a Ty,
}

impl Checker<'_> {
    pub(super) fn path(
        &mut self,
        e: &Expr,
        p: &[String],
        given: &[SegmentArgs],
        want: Option<&Ty>,
    ) -> R<Ty> {
        let shown = p.join("::");
        let def = self.p.uses[&e.id];
        // A function where an `Fn` bound takes it (section 24).
        if let Some(hint) = self.fn_hints.remove(&e.id) {
            return self.fn_item(e, def, p, given, &hint);
        }
        if !given.is_empty() && !matches!(def, Def::Variant(..)) {
            return self.err(e.line, format!("`{shown}` takes no type arguments here"));
        }
        Ok(match def {
            Def::Local(l) => self.local(l).ty.clone(),
            Def::Const(c) => self.const_ty(c)?,
            Def::Static(s) => {
                if let Item::Static(st) = &self.p.items[s.0].1
                    && st.mutable
                {
                    let kind = if st.init.is_none() { "extern static" } else { "static mut" };
                    self.need_unsafe(e.line, format!("reaching the `{kind}` `{shown}`"))?;
                }
                self.static_ty(s)?
            }
            Def::Variant(t, i) => {
                if self.variant_kind(t, i) != Some(true) {
                    return self
                        .err(e.line, format!("`{shown}` carries data: write `{shown}(..)`"));
                }
                let mut inst = self.begin(&shown, t, None, false);
                self.give(&mut inst, def, p, given, e.line)?;
                self.hint(&Ty::Adt(t, inst.args.clone()), want);
                let args = self.finish(inst, e.line)?;
                Ty::Adt(t, args)
            }
            Def::Builtin(b) if b.starts_with("Trit::") => Ty::Trit,
            Def::Builtin(_) => {
                return self.err(e.line, format!("`{shown}` is called: write `{shown}(..)`"));
            }
            Def::Fn(_) | Def::Method(..) | Def::TraitMethod(..) => {
                return self.err(
                    e.line,
                    format!(
                        "`{shown}` is a function: call it (function pointers are not supported yet)"
                    ),
                );
            }
            other => unreachable!("the resolver gives a value, not {other:?}"),
        })
    }

    pub(super) fn call(
        &mut self,
        id: ExprId,
        callee: &Expr,
        args: &[Arg],
        want: Option<&Ty>,
        line: usize,
    ) -> R<Ty> {
        let (path, given) = match &callee.kind {
            ExprKind::Path(p) => (p, &[][..]),
            ExprKind::GenericPath { path, args } => (path, &args[..]),
            // `(self.f)(x)`: a value (section 24).
            _ => return self.value_call(id, callee, args, line),
        };
        let shown = path.join("::");
        let def = self.p.uses[&callee.id];
        self.no_drop_call(def, line)?;
        match def {
            Def::Local(_) if given.is_empty() => self.value_call(id, callee, args, line),
            Def::Fn(_) | Def::Method(..) => {
                let sig = self.sigs[&def].clone();
                if sig.receiver.is_some() {
                    return self.err(
                        line,
                        format!("`{shown}` is a method: call it as `x.{}(..)`", sig.name),
                    );
                }
                if sig.external {
                    self.need_unsafe(line, format!("calling the `extern fn` `{shown}`"))?;
                }
                let (item, method) = match def {
                    Def::Fn(f) => (f, None),
                    Def::Method(imp, idx) => (imp, Some(idx)),
                    _ => unreachable!("matched above"),
                };
                let mut inst = self.begin(&shown, item, method, false);
                self.give(&mut inst, def, path, given, line)?;
                let call = Call { record: Some((id, def)), params: &sig.params, ret: &sig.ret };
                self.call_with(call, inst, args, want, line)
            }
            Def::TraitMethod(tr, j) => {
                let sig = self.sigs[&def].clone();
                let mut inst = self.begin(&shown, tr, Some(j as usize), true);
                self.give(&mut inst, def, path, given, line)?;
                let me = inst.args.last().expect("a trait's Self").clone();
                // `T::zero()` and `Self::make()` name the type; `Store::load(
                // inout s, 1)` takes it from its first argument.
                if let Some(&base) = self.p.assoc_of.get(&callee.id) {
                    let ty = match base {
                        Def::TypeParam(item, i) => Ty::Param(item, i),
                        Def::SelfTy(x) => self.self_ty(x, line)?,
                        other => unreachable!("a function of a parameter, not {other:?}"),
                    };
                    self.unify(&me, &ty);
                }
                let mut params = Vec::new();
                if let Some((mode, mutable)) = sig.receiver {
                    params.push(ParamTy { name: "self".into(), mode, mutable, ty: me });
                }
                params.extend(sig.params.iter().cloned());
                let call = Call { record: Some((id, def)), params: &params, ret: &sig.ret };
                self.call_with(call, inst, args, want, line)
            }
            Def::Variant(t, i) => {
                if self.variant_kind(t, i) != Some(false) {
                    return self
                        .err(line, format!("`{shown}` is not a variant with a list of values"));
                }
                let params: Vec<ParamTy> = self.adts.enums[&t][i]
                    .iter()
                    .map(|f| ParamTy {
                        name: f.name.clone(),
                        mode: Mode::Sink,
                        mutable: false,
                        ty: f.ty.clone(),
                    })
                    .collect();
                let mut inst = self.begin(&shown, t, None, false);
                self.give(&mut inst, def, path, given, line)?;
                let ret =
                    Ty::Adt(t, (0..inst.args.len() as u32).map(|k| Ty::Param(t, k)).collect());
                let call = Call { record: None, params: &params, ret: &ret };
                self.call_with(call, inst, args, want, line)
            }
            Def::Builtin(b) => {
                if !given.is_empty() {
                    return self.err(line, format!("`{shown}` takes no type arguments"));
                }
                if format::form(b).is_some() {
                    return self.format(id, b, args, line);
                }
                self.builtin(b, &shown, args, line)
            }
            _ => self.err(
                line,
                format!("`{shown}` is not a function (function pointers are not supported yet)"),
            ),
        }
    }

    /// A use of `def` whose parameters and result are written in its
    /// item's type parameters: checks the arguments against them, infers
    /// what the use leaves open, records the call under `id` and gives the
    /// result.
    fn call_with(
        &mut self,
        call: Call,
        inst: Inst,
        args: &[Arg],
        want: Option<&Ty>,
        line: usize,
    ) -> R<Ty> {
        let Call { record, params: declared, ret } = call;
        let params: Vec<ParamTy> = declared
            .iter()
            .map(|p| ParamTy { ty: subst(&p.ty, &inst.args), ..p.clone() })
            .collect();
        self.hint(&subst(ret, &inst.args), want);
        let shown = inst.shown.clone();
        self.hint_fns(&inst, declared.iter().map(|p| &p.ty).zip(args.iter().map(|a| &a.expr)));
        self.args(&shown, &params, args, line)?;
        let type_args = self.finish(inst, line)?;
        if let Some((id, item)) = record {
            let orders = self.order_args(&shown, declared, args)?;
            self.calls.insert(id, Callee { item, type_args: type_args.clone(), orders });
        }
        Ok(self.normalize(&subst(ret, &type_args)))
    }

    /// The arguments for a function's `Order` parameters, each a constant
    /// (ruling E): the function is made once for each value.
    fn order_args(&self, callee: &str, declared: &[ParamTy], args: &[Arg]) -> R<Vec<OrderArg>> {
        let Some(order) = self.order else { return Ok(Vec::new()) };
        let ty = Ty::Adt(order, Vec::new());
        let params = declared.iter().zip(args).filter(|(p, _)| p.ty == ty);
        params.map(|(p, a)| self.constant_order(callee, &p.name, &a.expr)).collect()
    }

    /// `e`, the argument for `callee`'s parameter `name`, as a constant
    /// `Order`, or the error naming it.
    pub(super) fn constant_order(&self, callee: &str, name: &str, e: &Expr) -> R<OrderArg> {
        let order = self.order.expect("the prelude declares `Order`");
        match order_arg(&self.p.uses, |l| self.locals[l.0 as usize].as_ref(), order, e) {
            // A closure's code is one for every instance of the function
            // it is in, so a parameter's value is no constant there.
            Some(OrderArg::Param(_)) if self.body.closures > 0 => self.err(
                e.line,
                format!(
                    "`{callee}` takes `{name}` as a constant `Order`, and in a closure a parameter is none: write a variant, such as `Order::SeqCst`"
                ),
            ),
            Some(a) => Ok(a),
            None => self.err(
                e.line,
                format!(
                    "`{callee}` takes `{name}` as a constant `Order`: write a variant, such as `Order::SeqCst`, or pass on a parameter of type `Order` (section 22)"
                ),
            ),
        }
    }

    /// Type arguments written in the path of a use: after a function
    /// (`max[Tryte]`), or after the type of a variant or associated
    /// function (`Option[Word]::None`). `Self::` in an impl names the
    /// impl's type.
    pub(super) fn give(
        &mut self,
        inst: &mut Inst,
        def: Def,
        path: &[String],
        given: &[SegmentArgs],
        line: usize,
    ) -> R<()> {
        let shown = path.join("::");
        for sa in given {
            let mut tys = Vec::new();
            for t in &sa.args {
                tys.push(self.ty(t)?);
            }
            if sa.segment + 1 == path.len() && !matches!(def, Def::Variant(..)) {
                // The function's own parameters.
                let params = self.p.type_params.get(&inst.item).map_or(&[][..], Vec::as_slice);
                let own: Vec<usize> = inst
                    .open
                    .iter()
                    .map(|&i| i as usize)
                    .filter(|&i| params.get(i).is_some_and(|p| p.method == inst.method))
                    .collect();
                if own.len() != tys.len() {
                    return self.err(
                        line,
                        format!(
                            "`{}` takes {}, but {} are given",
                            path[sa.segment],
                            plural(own.len(), "type argument"),
                            tys.len()
                        ),
                    );
                }
                for (i, t) in own.into_iter().zip(&tys) {
                    let v = inst.args[i].clone();
                    self.unify(&v, t);
                }
            } else if sa.segment + 2 == path.len() {
                let ty_item = match def {
                    Def::Variant(t, _) => t,
                    Def::Method(imp, _) => self.p.impl_type[&imp],
                    _ => {
                        return self.err(
                            line,
                            format!("`{}` takes no type arguments here", path[sa.segment]),
                        );
                    }
                };
                self.type_args(ty_item, &path[sa.segment], &tys, line)?;
                self.owner_is(inst, def, &Ty::Adt(ty_item, tys), &shown, line)?;
            } else {
                return self.err(
                    line,
                    format!(
                        "type arguments go after a type or a function, not `{}`",
                        path[sa.segment]
                    ),
                );
            }
        }
        if path.len() > 1
            && path[0] == "Self"
            && let Some(item) = self.body.item
            && let Some(me) = self.impl_self.get(&item).cloned()
            && matches!(def, Def::Variant(..) | Def::Method(..))
        {
            self.owner_is(inst, def, &me, &shown, line)?;
        }
        Ok(())
    }

    /// Binds the use's arguments so the type its path names is `written`.
    fn owner_is(&mut self, inst: &Inst, def: Def, written: &Ty, shown: &str, line: usize) -> R<()> {
        let owner = match def {
            Def::Variant(t, _) => Ty::Adt(t, inst.args.clone()),
            Def::Method(imp, _) => subst(&self.impl_self[&imp], &inst.args),
            _ => unreachable!("only a variant or an associated function has a type before it"),
        };
        if !self.unify(&owner, written) {
            let last = shown.rsplit("::").next().unwrap_or(shown);
            return self.err(line, format!("`{}` has no `{last}`", self.show(written)));
        }
        Ok(())
    }

    pub(super) fn args(
        &mut self,
        callee: &str,
        params: &[ParamTy],
        args: &[Arg],
        line: usize,
    ) -> R<()> {
        if params.len() != args.len() {
            return self.err(
                line,
                format!(
                    "`{callee}` takes {} arguments, but {} are given",
                    params.len(),
                    args.len()
                ),
            );
        }
        // Ruling Q: with type arguments still to infer, the arguments are
        // typed together (`infer::args_against`), so a literal or `None`
        // takes its type from the rest of the call.
        let open = params.iter().any(|p| has_vars(&self.resolved(&p.ty)));
        for (p, a) in params.iter().zip(args) {
            self.arg_mode(callee, p, a)?;
            if !open {
                self.arg_against(&a.expr, &p.ty)?;
                self.arg_place(p, a)?;
            }
        }
        if open {
            self.args_against(params, args)?;
            for (p, a) in params.iter().zip(args) {
                self.arg_place(p, a)?;
            }
        }
        Ok(())
    }

    /// Refuses `inout` where the parameter has another mode, and its lack
    /// where it is `inout`.
    fn arg_mode(&self, callee: &str, p: &ParamTy, a: &Arg) -> R<()> {
        // A closure or a function passed for an `inout` parameter is a
        // temporary the callee may change (section 24): no `inout`.
        let temporary = matches!(a.expr.kind, ExprKind::Closure { .. })
            || matches!(
                self.p.uses.get(&a.expr.id),
                Some(Def::Fn(_) | Def::Method(..) | Def::TraitMethod(..))
            );
        match (p.mode, a.inout) {
            (Mode::Inout, false) if temporary => Ok(()),
            (Mode::Inout, false) => self.err(
                a.expr.line,
                format!("`{callee}` takes `{}` inout: write `inout` before the argument", p.name),
            ),
            (Mode::Let | Mode::Sink, true) => self.err(
                a.expr.line,
                format!(
                    "`inout` marks an argument for an `inout` parameter, and `{}` is not one",
                    p.name
                ),
            ),
            _ => Ok(()),
        }
    }

    /// A checked argument as its parameter's mode takes it: a `sink` one
    /// moves, an `inout` one is a mutable place.
    fn arg_place(&mut self, p: &ParamTy, a: &Arg) -> R<()> {
        if p.mode == Mode::Sink {
            self.no_move_by_index(&a.expr)?;
        }
        if a.inout {
            self.mutable_place(&a.expr, "passed `inout`")?;
        }
        Ok(())
    }

    /// A method's receiver's type. `a..b` there is the prelude's `Range`
    /// (section 25); a range stays out of other places.
    fn receiver_ty(&mut self, recv: &Expr) -> R<Ty> {
        let ExprKind::Range { lo: Some(lo), hi: Some(hi) } = &recv.kind else {
            return self.expr(recv, None);
        };
        self.expect(lo, &Ty::Word)?;
        self.expect(hi, &Ty::Word)?;
        let ty = Ty::Adt(self.range.expect("the prelude declares `Range`"), Vec::new());
        self.types.insert(recv.id, ty.clone());
        Ok(ty)
    }

    /// The `next` a `for` over iterator `ty` calls each round, recorded
    /// under the loop's id as a method call's is; gives the item.
    pub(super) fn for_next(&mut self, id: ExprId, ty: &Ty, line: usize) -> R<Ty> {
        let tr = self.iterator.expect("the prelude declares `Iterator`");
        let Item::Trait(t) = &self.p.items[tr.0].1 else { unreachable!("a trait") };
        let next = t.items.iter().position(|it| matches!(it, TraitItem::Fn(f) if f.name == "next"));
        let j = next.expect("`Iterator` has `next`") as u32;
        let def = Def::TraitMethod(tr, j);
        let sig = self.sigs[&def].clone();
        let inst = self.begin("Iterator::next", tr, Some(j as usize), true);
        let me = inst.args.last().expect("a trait's Self").clone();
        self.unify(&me, ty);
        let call = Call { record: Some((id, def)), params: &sig.params, ret: &sig.ret };
        match self.call_with(call, inst, &[], None, line)? {
            Ty::Adt(_, args) => Ok(args[0].clone()),
            other => unreachable!("`next` gives an `Option`, not {other:?}"),
        }
    }

    pub(super) fn method_call(
        &mut self,
        id: ExprId,
        recv: &Expr,
        name: &str,
        args: &[Arg],
        want: Option<&Ty>,
        line: usize,
    ) -> R<Ty> {
        let rt = self.receiver_ty(recv)?;
        let ty_name = self.show(&rt);
        let shown = format!("{ty_name}::{name}");
        match self.find_method(&rt, name, line)? {
            Found::Len => {
                if !args.is_empty() {
                    return self.err(line, "`len` takes no arguments");
                }
                Ok(Ty::Word)
            }
            Found::Inherent(imp, idx) => {
                let def = Def::Method(imp, idx);
                let Item::Impl(i) = &self.p.items[imp.0].1 else { unreachable!("a method's impl") };
                if !self.visible(i.methods[idx].public, &self.p.meta[imp.0].module) {
                    return self.err(line, format!("`{shown}` is private"));
                }
                let sig = self.sigs[&def].clone();
                self.receiver(recv, sig.receiver, name, &ty_name, line)?;
                let inst = self.begin(&shown, imp, Some(idx), false);
                let me = subst(&self.impl_self[&imp], &inst.args);
                self.unify(&me, &rt);
                self.methods.insert(id, def);
                let call = Call { record: Some((id, def)), params: &sig.params, ret: &sig.ret };
                self.call_with(call, inst, args, want, line)
            }
            Found::Trait(tr, j) => {
                let def = Def::TraitMethod(tr, j);
                self.no_drop_call(def, line)?;
                let sig = self.sigs[&def].clone();
                self.receiver(recv, sig.receiver, name, &ty_name, line)?;
                let inst = self.begin(&shown, tr, Some(j as usize), true);
                let me = inst.args.last().expect("a trait's Self").clone();
                self.unify(&me, &rt);
                self.methods.insert(id, def);
                let call = Call { record: Some((id, def)), params: &sig.params, ret: &sig.ret };
                self.call_with(call, inst, args, want, line)
            }
            Found::Clone => {
                if !args.is_empty() {
                    return self.err(line, "`clone` takes no arguments");
                }
                if let Some(part) = self.lacks_known(&rt, Derived::Clone) {
                    return self
                        .err(line, self.lacks_message("`clone`", &rt, &part, Derived::Clone));
                }
                Ok(rt)
            }
            Found::Primitive(params, ret) => {
                let params: Vec<ParamTy> = params
                    .into_iter()
                    .map(|ty| ParamTy { name: "other".into(), mode: Mode::Let, mutable: false, ty })
                    .collect();
                self.args(&shown, &params, args, line)?;
                Ok(ret)
            }
        }
    }

    /// The receiver of a method whose `self` is `receiver`: a mutable place
    /// for `inout self`, a value that may move for `sink self`.
    fn receiver(
        &mut self,
        recv: &Expr,
        receiver: Option<(Mode, bool)>,
        name: &str,
        ty_name: &str,
        line: usize,
    ) -> R<()> {
        let Some((mode, _)) = receiver else {
            return self.err(
                line,
                format!("`{name}` is an associated function: call it as `{ty_name}::{name}(..)`"),
            );
        };
        if mode == Mode::Inout {
            // A temporary, such as an adapter's result, can be made a place.
            if !self.is_place(recv) {
                return self.err(
                    recv.line,
                    format!(
                        "`{name}` takes `inout self`, and only a mutable place can be that: bind it with `let mut` first"
                    ),
                );
            }
            self.mutable_place(recv, "the receiver of an `inout self` method")?;
        }
        if mode == Mode::Sink {
            // A `sink self` receiver moves in, as a sink argument does.
            self.no_move_by_index(recv)?;
        }
        Ok(())
    }

    pub(super) fn struct_lit(
        &mut self,
        e: &Expr,
        path: &[String],
        inits: &[FieldInit],
        want: Option<&Ty>,
    ) -> R<Ty> {
        let shown = path.join("::");
        let def = self.p.uses[&e.id];
        let (owner, fields) = match def {
            Def::Struct(s) => (s, self.adts.structs[&s].clone()),
            Def::Variant(t, i) if self.variant_kind(t, i).is_none() => {
                (t, self.adts.enums[&t][i].clone())
            }
            _ => return self.err(e.line, format!("`{shown}` has no named fields")),
        };
        let inst = self.begin(&shown, owner, None, false);
        let me = Ty::Adt(owner, inst.args.clone());
        if path[0] == "Self"
            && let Some(item) = self.body.item
            && let Some(written) = self.impl_self.get(&item).cloned()
        {
            self.unify(&me, &written);
        }
        self.hint(&me, want);
        let given: Vec<(&Ty, &Expr)> = inits
            .iter()
            .filter_map(|i| Some((&fields.iter().find(|f| f.name == i.name)?.ty, &i.value)))
            .collect();
        self.hint_fns(&inst, given.into_iter());
        let mut seen: Vec<&str> = Vec::new();
        for init in inits {
            let Some(f) = fields.iter().find(|f| f.name == init.name) else {
                return self.err(init.line, format!("`{shown}` has no field `{}`", init.name));
            };
            if seen.contains(&init.name.as_str()) {
                return self.err(init.line, format!("field `{}` is given twice", init.name));
            }
            seen.push(&init.name);
            if !self.visible(f.public, &self.p.meta[owner.0].module) {
                return self.err(init.line, format!("field `{}` of `{shown}` is private", f.name));
            }
            self.arg_against(&init.value, &subst(&f.ty, &inst.args))?;
            self.no_move_by_index(&init.value)?;
        }
        if let Some(f) = fields.iter().find(|f| !seen.contains(&f.name.as_str())) {
            return self.err(e.line, format!("field `{}` of `{shown}` is not given", f.name));
        }
        let args = self.finish(inst, e.line)?;
        Ok(Ty::Adt(owner, args))
    }
}
