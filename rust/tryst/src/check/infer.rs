//! Type arguments inferred at one use of a generic item (docs/tryst.md
//! section 13): a variable for each parameter the use leaves to the
//! checker, bound by unifying the item's parameter types with the
//! arguments' and its result with the type expected of it. Variables live
//! for one use: a use that leaves one open is an error naming the
//! parameter, so no variable reaches a recorded type, and no body is
//! instantiated here.

use super::{Checker, ParamTy, R, Written, flexible};
use crate::resolve::{Def, ItemId};
use crate::syntax::*;
use crate::types::{Ty, any_part};

/// One use of a generic item being checked: a call, a variant, a struct
/// literal.
pub(super) struct Inst {
    /// The use as written, for messages.
    pub shown: String,
    /// The item whose type parameters `args` are for.
    pub item: ItemId,
    /// The method of `item` used, whose own parameters and bounds count.
    pub method: Option<usize>,
    /// One per parameter of `item` (in a trait, `Self` last): a variable
    /// for those in `open`, the parameter itself for the rest.
    pub args: Vec<Ty>,
    pub open: Vec<u32>,
    /// The variables before this use's, which `finish` drops back to.
    mark: usize,
}

pub(super) fn has_vars(ty: &Ty) -> bool {
    any_part(ty, &|t| matches!(t, Ty::Var(_)))
}

impl Checker<'_> {
    /// A use of `item` (of its `method`) with a fresh variable for each
    /// parameter the use gives: the item's own and the method's, and a
    /// trait's `Self` when `trait_self`.
    pub(super) fn begin(
        &mut self,
        shown: &str,
        item: ItemId,
        method: Option<usize>,
        trait_self: bool,
    ) -> Inst {
        let mark = self.vars.len();
        let params = self.p.type_params.get(&item).map_or(&[][..], Vec::as_slice);
        let mut args: Vec<Ty> = (0..params.len() as u32).map(|i| Ty::Param(item, i)).collect();
        let mut open = Vec::new();
        for (i, info) in params.iter().enumerate() {
            if info.method.is_none() || info.method == method {
                args[i] = self.fresh();
                open.push(i as u32);
            }
        }
        if trait_self {
            open.push(args.len() as u32);
            let v = self.fresh();
            args.push(v);
        }
        Inst { shown: shown.to_string(), item, method, args, open, mark }
    }

    pub(super) fn fresh(&mut self) -> Ty {
        self.vars.push(None);
        Ty::Var(self.vars.len() as u32 - 1)
    }

    /// `ty` with every variable bound so far put in, and projections of
    /// known types resolved.
    pub(super) fn resolved(&self, ty: &Ty) -> Ty {
        self.normalize(&self.zonk(ty))
    }

    fn zonk(&self, ty: &Ty) -> Ty {
        let z = |t: &Ty| Box::new(self.zonk(t));
        match ty {
            Ty::Var(v) => match &self.vars[*v as usize] {
                Some(t) => self.zonk(t),
                None => ty.clone(),
            },
            Ty::Array(t, n) => Ty::Array(z(t), *n),
            Ty::Slice(t) => Ty::Slice(z(t)),
            Ty::Ptr(m, t) => Ty::Ptr(*m, z(t)),
            Ty::Adt(id, ts) => Ty::Adt(*id, ts.iter().map(|t| self.zonk(t)).collect()),
            Ty::Tuple(ts) => Ty::Tuple(ts.iter().map(|t| self.zonk(t)).collect()),
            Ty::Assoc(b, tr, i) => Ty::Assoc(z(b), *tr, *i),
            Ty::FnItem(d, ts) => Ty::FnItem(*d, ts.iter().map(|t| self.zonk(t)).collect()),
            Ty::Closure(c, ts) => Ty::Closure(*c, ts.iter().map(|t| self.zonk(t)).collect()),
            _ => ty.clone(),
        }
    }

    /// Makes `a` and `b` one type, binding variables; false when they
    /// cannot be. `Never` fits any type and binds nothing.
    pub(super) fn unify(&mut self, a: &Ty, b: &Ty) -> bool {
        let (a, b) = (self.resolved(a), self.resolved(b));
        match (&a, &b) {
            (Ty::Var(x), Ty::Var(y)) if x == y => true,
            (Ty::Never, _) | (_, Ty::Never) => true,
            (Ty::Var(x), t) | (t, Ty::Var(x)) => {
                if any_part(t, &|p| p == &Ty::Var(*x)) {
                    return false;
                }
                self.vars[*x as usize] = Some(t.clone());
                true
            }
            (Ty::Array(x, n), Ty::Array(y, m)) => n == m && self.unify(x, y),
            (Ty::Slice(x), Ty::Slice(y)) => self.unify(x, y),
            (Ty::Ptr(p, x), Ty::Ptr(q, y)) => p == q && self.unify(x, y),
            (Ty::Adt(i, xs), Ty::Adt(j, ys)) => i == j && self.unify_all(xs, ys),
            (Ty::Tuple(xs), Ty::Tuple(ys)) => self.unify_all(xs, ys),
            (Ty::Assoc(x, t, i), Ty::Assoc(y, u, j)) => t == u && i == j && self.unify(x, y),
            (Ty::FnItem(d, xs), Ty::FnItem(e, ys)) => d == e && self.unify_all(xs, ys),
            (Ty::Closure(c, xs), Ty::Closure(d, ys)) => c == d && self.unify_all(xs, ys),
            _ => a == b,
        }
    }

    fn unify_all(&mut self, xs: &[Ty], ys: &[Ty]) -> bool {
        xs.len() == ys.len() && xs.iter().zip(ys).all(|(x, y)| self.unify(x, y))
    }

    /// The type expected of a use's result, `want`, as a hint: it binds
    /// what it can, and a mismatch is left for the caller to report.
    pub(super) fn hint(&mut self, ty: &Ty, want: Option<&Ty>) {
        if let Some(w) = want {
            let saved = self.vars.clone();
            if !self.unify(ty, w) {
                self.vars = saved;
            }
        }
    }

    /// `e` as a value for a parameter of type `want`, which may hold the
    /// variables of the use being checked: an expected type flows into `e`
    /// once it holds none.
    pub(super) fn arg_against(&mut self, e: &Expr, want: &Ty) -> R<()> {
        let want = self.resolved(want);
        if !has_vars(&want) {
            return self.expect(e, &want);
        }
        let got = self.expr(e, None)?;
        if self.unify(&want, &got) {
            return Ok(());
        }
        let want = self.resolved(&want);
        self.coerce(&got, &want, e.line)
    }

    /// The arguments of a use whose parameter types still hold variables
    /// (ruling Q): those whose type is their own first, binding the
    /// variables; then each literal and variant of a generic enum that
    /// takes its type from the call (`1 + 1`, `None`, `Ok(x)`) against what
    /// its parameter has become, those whose parameter is known first. A
    /// literal still open takes its default, `Word`, only when nothing else
    /// in the call gives the type.
    pub(super) fn args_against(&mut self, params: &[ParamTy], args: &[Arg]) -> R<()> {
        let mut late = Vec::new();
        // A closure whose parameters are read from its bound waits for the
        // rest of the call, which may fix the types the bound names.
        let mut closures = Vec::new();
        for (p, a) in params.iter().zip(args) {
            if matches!(&a.expr.kind, ExprKind::Closure { params, .. } if params.iter().any(|q| q.ty.is_none()))
            {
                closures.push((&p.ty, &a.expr));
            } else if self.typed_by_use(&a.expr) {
                late.push((&p.ty, &a.expr));
            } else {
                self.arg_against(&a.expr, &p.ty)?;
            }
        }
        while !late.is_empty() {
            let k = late
                .iter()
                .position(|(w, _)| !has_vars(&self.resolved(w)))
                .or_else(|| late.iter().position(|(_, e)| flexible(e)))
                .unwrap_or(0);
            let (want, e) = late.remove(k);
            self.arg_against(e, want)?;
        }
        for (want, e) in closures {
            self.arg_against(e, want)?;
        }
        Ok(())
    }

    /// Whether `e` takes its type from where it is used: a literal or
    /// arithmetic on literals (`flexible`), or a variant of a generic enum
    /// given without type arguments whose values do not fix every type
    /// argument: `None`, `Some(1)` and `Ok(x)` do, `Some(x)` does not.
    fn typed_by_use(&self, e: &Expr) -> bool {
        let variant = |id: &ExprId| match self.p.uses.get(id) {
            Some(Def::Variant(t, i))
                if self.p.type_params.get(t).is_some_and(|ps| !ps.is_empty()) =>
            {
                Some((*t, *i))
            }
            _ => None,
        };
        match &e.kind {
            ExprKind::Path(_) => variant(&e.id).is_some(),
            ExprKind::Call { callee, args } if matches!(callee.kind, ExprKind::Path(_)) => {
                match variant(&callee.id) {
                    Some((t, i)) => !self.fixes_every_param(t, i, args),
                    None => false,
                }
            }
            _ => flexible(e),
        }
    }

    /// Whether the values given to variant `i` of generic enum `t` fix
    /// each of its type parameters: each appears in the type of a field
    /// whose value has a type of its own.
    fn fixes_every_param(&self, t: ItemId, i: usize, args: &[Arg]) -> bool {
        let fields = &self.adts.enums[&t][i];
        let n = self.p.type_params[&t].len() as u32;
        (0..n).all(|k| {
            fields.iter().zip(args).any(|(f, a)| {
                !self.typed_by_use(&a.expr) && any_part(&f.ty, &|p| *p == Ty::Param(t, k))
            })
        })
    }

    /// The use's type arguments, each known: refused when one is still
    /// open or is a borrow, or when a bound of the item does not hold of
    /// it. Its variables go.
    pub(super) fn finish(&mut self, inst: Inst, line: usize) -> R<Vec<Ty>> {
        let args: Vec<Ty> = inst.args.iter().map(|a| self.resolved(a)).collect();
        for &i in &inst.open {
            let what = self.param_name(inst.item, i);
            let arg = &args[i as usize];
            if has_vars(arg) {
                return self.err(
                    line,
                    format!(
                        "`{}`: the type parameter `{what}` of `{}` is not known here: give it, or the type the result is expected to have",
                        inst.shown,
                        self.p.items[inst.item.0].0.last().expect("a named item"),
                    ),
                );
            }
            if any_part(arg, &|t| matches!(t, Ty::Slice(_))) {
                return self.err(
                    line,
                    format!(
                        "a borrow cannot be a type argument: `{what}` of `{}` would be `{}`",
                        inst.shown,
                        self.show(arg)
                    ),
                );
            }
        }
        self.close_open_closures();
        self.vars.truncate(inst.mark);
        self.check_fn_bounds(&inst, &args, line)?;
        // A closure the use holds in a type argument (`H[closure]`) waits
        // for a bound that gives it its modes. Only when a trait bound
        // needs it now is it checked, if its parameters' types are
        // written, with `let` modes; then the bounds are tried again.
        if let Err(e) = self.check_bounds(&inst, &args, line) {
            if !self.force_written(&args)? {
                return Err(self.name_unwritten(e, &inst, &args));
            }
            let again = self.check_bounds(&inst, &args, line);
            again.map_err(|e| self.name_unwritten(e, &inst, &args))?;
        }
        Ok(args)
    }

    /// Refuses the struct or enum `id` written at `args` unless its bounds
    /// hold of them, with the bounds in scope, once bounds can be checked.
    pub(super) fn meets_bounds(&mut self, id: ItemId, args: &[Ty], line: usize) -> R<()> {
        if !self.bounds_ready {
            let scope = (self.body.item.expect("a type is in an item"), self.body.method);
            self.to_bound.push(Written { scope, id, args: args.to_vec(), line });
            return Ok(());
        }
        let inst = Inst {
            shown: self.p.items[id.0].0.last().expect("a named item").clone(),
            item: id,
            method: None,
            args: args.iter().map(|a| self.normalize(a)).collect(),
            open: (0..args.len() as u32).collect(),
            mark: self.vars.len(),
        };
        self.check_fn_bounds(&inst, &inst.args, line)?;
        self.check_bounds(&inst, &inst.args, line)
    }

    /// The name of parameter `i` of `item`, as written; `Self` past a
    /// trait's own.
    pub(super) fn param_name(&self, item: ItemId, i: u32) -> String {
        self.p
            .type_params
            .get(&item)
            .and_then(|ps| ps.get(i as usize))
            .map_or_else(|| "Self".to_string(), |info| info.name.clone())
    }
}
