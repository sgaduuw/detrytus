//! Traits in the checker (docs/tryst.md sections 13 and 14): the bounds a
//! body may use and a use must meet, which `impl` gives a type a trait and
//! its associated types, and the impls' coherence and signatures.

use std::collections::{HashMap, HashSet};

use super::infer::Inst;
use super::*;
use crate::syntax::TraitItem;
use crate::types::{At, Derived, any_part, missing, search};

/// How deep a bound may lead through impls' own bounds before it is taken
/// as not holding: `impl[T: A] B for T` and `impl[T: B] A for T` would
/// otherwise ask each other for ever.
const BOUND_DEPTH: usize = 64;

/// Whether `ty` has the compiler-known trait `d` by `bounds`. An `Ord` bound implies `Eq` (section 15), and a
/// `Copy` bound `Clone` (ruling R).
pub(crate) fn bounded(
    bounds: &[(Ty, ItemId)],
    known: &HashMap<ItemId, Derived>,
    ty: &Ty,
    d: Derived,
) -> bool {
    bounds.iter().any(|(t, tr)| {
        t == ty
            && match known.get(tr) {
                Some(&k) => implies(k, d),
                None => false,
            }
    })
}

/// Whether a bound or a derive of `k` gives `d` too.
pub(crate) fn implies(k: Derived, d: Derived) -> bool {
    k == d || matches!((k, d), (Derived::Ord, Derived::Eq) | (Derived::Copy, Derived::Clone))
}

/// An associated type as its `impl` gives it.
struct Given<'a> {
    imp: ItemId,
    tr: ItemId,
    name: &'a str,
    ty: Ty,
    line: usize,
}

impl Checker<'_> {
    /// The innermost part of `ty` that lacks `d`, with the bounds in scope.
    pub(super) fn lacks_known(&self, ty: &Ty, d: Derived) -> Option<Ty> {
        let bounded = |t: &Ty, d| bounded(&self.body.bounds, &self.known, t, d);
        missing(ty, d, &self.derives, &bounded)
    }

    // --- bounds ----------------------------------------------------------------

    /// The bounds the body of `item` (as `method`) may use: its type
    /// parameters', its `where` clauses', and in a trait `Self: Trait`.
    pub(super) fn scope_bounds(&self, item: ItemId, method: Option<usize>) -> Vec<(Ty, ItemId)> {
        let mut out = Vec::new();
        for (i, info) in self.p.type_params.get(&item).into_iter().flatten().enumerate() {
            if info.method.is_none() || info.method == method {
                out.extend(info.bounds.iter().map(|&tr| (Ty::Param(item, i as u32), tr)));
            }
        }
        for wb in &self.p.where_bounds {
            if wb.owner == item && (wb.method.is_none() || wb.method == method) {
                let ty = self.types[&wb.ty].clone();
                out.extend(wb.bounds.iter().map(|&tr| (ty.clone(), tr)));
            }
        }
        if matches!(self.p.items[item.0].1, Item::Trait(_)) {
            out.push((self.trait_self(item), item));
        }
        out
    }

    /// The part of `ty` that does not have trait `tr`, and the trait it
    /// lacks, with the bounds in scope: `None` when `ty` has it.
    pub(super) fn lacking(&self, ty: &Ty, tr: ItemId) -> Option<(Ty, ItemId)> {
        self.lacking_at(ty, tr, 0)
    }

    fn lacking_at(&self, ty: &Ty, tr: ItemId, depth: usize) -> Option<(Ty, ItemId)> {
        // A bound in scope may be on any type: `where S[T]: One`.
        if self.body.bounds.contains(&(ty.clone(), tr)) {
            return None;
        }
        if let Some(&d) = self.known.get(&tr) {
            return self.lacks_known(ty, d).map(|part| (part, self.known_trait(d)));
        }
        match ty {
            Ty::Never => None,
            Ty::Var(_) => Some((ty.clone(), tr)),
            _ if depth > BOUND_DEPTH => Some((ty.clone(), tr)),
            _ => match self.impl_for(tr, ty) {
                None => Some((ty.clone(), tr)),
                // An impl's `Fn` bounds hold, or it gives `ty` nothing.
                Some((imp, args)) if !self.impl_fn_bounds_hold(imp, &args) => {
                    Some((ty.clone(), tr))
                }
                Some((imp, args)) => self.impl_lacking(imp, &args, depth + 1),
            },
        }
    }

    /// What an `impl`'s own bounds lack at arguments `args` (section 14:
    /// a bound on the impl applies when it is used).
    fn impl_lacking(&self, imp: ItemId, args: &[Ty], depth: usize) -> Option<(Ty, ItemId)> {
        for (i, info) in self.p.type_params.get(&imp).into_iter().flatten().enumerate() {
            if info.method.is_some() {
                continue;
            }
            for &tr in &info.bounds {
                if let Some(l) = self.lacking_at(&args[i], tr, depth) {
                    return Some(l);
                }
            }
        }
        for wb in self.p.where_bounds.iter().filter(|w| w.owner == imp && w.method.is_none()) {
            let lhs = self.normalize(&subst(&self.types[&wb.ty], args));
            for &tr in &wb.bounds {
                if let Some(l) = self.lacking_at(&lhs, tr, depth) {
                    return Some(l);
                }
            }
        }
        None
    }

    /// Refuses a use of a generic item unless the bounds of the parameters
    /// it gives hold of their arguments, with the bounds in scope.
    pub(super) fn check_bounds(&self, inst: &Inst, args: &[Ty], line: usize) -> R<()> {
        let Some((ty, tr, part, lacks)) = self.first_lack(inst, args) else { return Ok(()) };
        let tail = if part == ty && lacks == tr {
            "and it is not".to_string()
        } else {
            format!("and `{}` is not `{}`", self.show(&part), self.trait_name(lacks))
        };
        self.err(
            line,
            format!(
                "`{}` needs `{}` to be `{}`, {tail}{}",
                inst.shown,
                self.show(&ty),
                self.trait_name(tr),
                self.bound_hint(&part, lacks)
            ),
        )
    }

    /// The first trait bound of a use that does not hold at `args`: the
    /// type and trait bound, and the part and trait it lacks.
    pub(super) fn first_lack(&self, inst: &Inst, args: &[Ty]) -> Option<(Ty, ItemId, Ty, ItemId)> {
        let params = self.p.type_params.get(&inst.item).map_or(&[][..], Vec::as_slice);
        let mut need = Vec::new();
        for &i in &inst.open {
            match params.get(i as usize) {
                Some(info) => {
                    need.extend(info.bounds.iter().map(|&tr| (args[i as usize].clone(), tr)))
                }
                // A trait's `Self` has the trait.
                None => need.push((args[i as usize].clone(), inst.item)),
            }
        }
        for wb in &self.p.where_bounds {
            if wb.owner == inst.item && (wb.method.is_none() || wb.method == inst.method) {
                let lhs = self.normalize(&subst(&self.types[&wb.ty], args));
                need.extend(wb.bounds.iter().map(|&tr| (lhs.clone(), tr)));
            }
        }
        need.into_iter().find_map(|(ty, tr)| {
            let (part, lacks) = self.lacking(&ty, tr)?;
            Some((ty, tr, part, lacks))
        })
    }

    /// How to give a type parameter or projection a trait it lacks.
    pub(super) fn bound_hint(&self, part: &Ty, tr: ItemId) -> String {
        if matches!(part, Ty::Param(..) | Ty::Assoc(..)) {
            format!(": bound it `{}: {}`", self.show(part), self.trait_name(tr))
        } else {
            String::new()
        }
    }

    pub(super) fn trait_name(&self, tr: ItemId) -> String {
        self.p.items[tr.0].0.last().expect("a named trait").clone()
    }

    /// Refuses a bound that names `Sync`, which has no stage (tryst.md
    /// section 12); one in a `where` clause on a projection is reported
    /// at `line`.
    pub(super) fn no_sync_bound(&self, item: ItemId, line: usize) -> R<()> {
        match self.sync.and_then(|tr| self.bound_by(item, tr, line)) {
            Some(line) => {
                self.err(line, crate::error::not_yet("a `Sync` bound", crate::error::NO_STAGE))
            }
            None => Ok(()),
        }
    }

    /// Where `item` has a bound that names `tr`: the parameter's line, or
    /// `line` for one in a `where` clause on a projection.
    pub(super) fn bound_by(&self, item: ItemId, tr: ItemId, line: usize) -> Option<usize> {
        let params = self.p.type_params.get(&item).into_iter().flatten();
        params.filter(|p| p.bounds.contains(&tr)).map(|p| p.line).min().or_else(|| {
            let mut w = self.p.where_bounds.iter();
            w.any(|w| w.owner == item && w.bounds.contains(&tr)).then_some(line)
        })
    }

    // --- Sync ------------------------------------------------------------------

    /// The part of `ty` that keeps it from being `Sync` (section 23): an
    /// `UnsafeCell` or a raw pointer it holds, directly, through fields or
    /// through type arguments. The search stops at a type marked `unsafe
    /// impl Sync` (ruling I). `None` when `ty` is `Sync`.
    pub(super) fn unsync_part(&self, ty: &Ty) -> Option<Ty> {
        let sync = self.sync?;
        let at = |t: &Ty| match t {
            Ty::Ptr(..) => At::Found(t.clone()),
            Ty::Adt(..) if self.impl_for(sync, t).is_some() => At::Past,
            Ty::Adt(id, _) if Some(*id) == self.unsafe_cell => At::Found(t.clone()),
            Ty::Closure(..) => At::Past,
            _ => At::Into,
        };
        search(ty, &self.adts, &|x| self.normalize(x), &at).ok().flatten()
    }

    /// Whether `ty` is or holds an `UnsafeCell`, in place: in a field, an
    /// element or a variant, not behind a pointer. Such a type is never
    /// `Clone`, since a copy of a cell is a second cell.
    pub(super) fn holds_cell(&self, ty: &Ty) -> bool {
        let at = |t: &Ty| match t {
            Ty::Adt(id, _) if Some(*id) == self.unsafe_cell => At::Found(()),
            Ty::Closure(..) => At::Past,
            _ => At::Held,
        };
        matches!(search(ty, &self.adts, &|x| self.normalize(x), &at), Ok(Some(())))
    }

    // --- impls -----------------------------------------------------------------

    /// The impls as lowering sees them too (`Impls`).
    pub(super) fn impls(&self) -> Impls<'_> {
        Impls { p: self.p, impl_self: &self.impl_self, impl_assoc: &self.impl_assoc }
    }

    pub(super) fn impl_for(&self, tr: ItemId, ty: &Ty) -> Option<(ItemId, Vec<Ty>)> {
        self.impls().impl_for(tr, ty)
    }

    pub(super) fn match_impl(&self, imp: ItemId, ty: &Ty) -> Option<Vec<Ty>> {
        self.impls().match_impl(imp, ty)
    }

    pub(super) fn normalize(&self, ty: &Ty) -> Ty {
        self.impls().normalize(ty)
    }

    /// Each `impl`'s type, in its own parameters, then each trait impl's
    /// associated types.
    pub(super) fn impl_types(&mut self) -> R<()> {
        for (i, (_, item)) in self.p.items.iter().enumerate() {
            if let Item::Impl(imp) = item {
                let ty = self.in_item(ItemId(i), |c| c.ty(&imp.self_ty))?;
                self.impl_self.insert(ItemId(i), ty);
            }
        }
        // None is put in before all are known to end.
        let mut given = Vec::new();
        for info in &self.p.impls {
            let id = info.item;
            let Item::Impl(imp) = &self.p.items[id.0].1 else { unreachable!("an impl") };
            self.impl_assoc.insert(id, Vec::new());
            if info.trait_.is_some() {
                self.names_its_params(id)?;
            }
            for a in &imp.assoc_types {
                let ty = self.in_item(id, |c| {
                    let ty = c.ty(&a.ty)?;
                    c.no_borrow(&ty, "an associated type", a.line)?;
                    Ok(ty)
                })?;
                if let Some(tr) = info.trait_ {
                    given.push(Given { imp: id, tr, name: &a.name, ty, line: a.line });
                }
            }
        }
        self.assoc_types_end(&given)?;
        for g in given {
            self.impl_assoc.get_mut(&g.imp).expect("an impl").push((g.name.to_string(), g.ty));
        }
        Ok(())
    }

    /// Refuses a trait `impl` with a type parameter that the type it is for
    /// does not name: a use of the trait gives it no value. One named only
    /// in a projection (`T::A`) is not given by it.
    fn names_its_params(&self, imp: ItemId) -> R<()> {
        let params = self.p.type_params.get(&imp).map_or(&[][..], Vec::as_slice);
        let (me, mut args) = (&self.impl_self[&imp], vec![None; params.len()]);
        shape(me, me, imp, &mut args);
        let open = params.iter().zip(&args).find(|(p, a)| p.method.is_none() && a.is_none());
        let Some((p, _)) = open else { return Ok(()) };
        Err(Error::new(
            &self.p.meta[imp.0].file,
            p.line,
            format!(
                "`{}`, the type this `impl` is for, does not name `{}`, so nothing says what `{}` is",
                self.show(me),
                p.name,
                p.name
            ),
        ))
    }

    /// Refuses an associated type that its own definition needs: putting
    /// in what it is would never end. What leads back is a projection on
    /// the `impl`'s whole type, any other being on a smaller one: `Self::A`,
    /// of the same `impl`, or in an `impl` for every `T` also `T::A`, which
    /// another such `impl` may give.
    fn assoc_types_end(&self, given: &[Given]) -> R<()> {
        let every = |g: &Given| matches!(self.impl_self[&g.imp], Ty::Param(..));
        let needs = |a: &Given, b: &Given| {
            (a.imp == b.imp || every(a) && every(b))
                && any_part(&a.ty, &|t| {
                    matches!(t, Ty::Assoc(of, tr, i) if **of == self.impl_self[&a.imp]
                        && *tr == b.tr && self.impls().assoc_name(*tr, *i) == b.name)
                })
        };
        for (start, a) in given.iter().enumerate() {
            let mut reached = vec![start];
            let mut next = 0;
            while let Some(&at) = reached.get(next) {
                if needs(&given[at], a) {
                    let message = format!("`{}` is defined by itself, so it is no type", a.name);
                    return Err(Error::new(&self.p.meta[a.imp.0].file, a.line, message));
                }
                for (b, to) in given.iter().enumerate() {
                    if needs(&given[at], to) && !reached.contains(&b) {
                        reached.push(b);
                    }
                }
                next += 1;
            }
        }
        Ok(())
    }

    /// A second `impl` of one trait for one type is refused, naming both
    /// (section 14); two generic impls overlap when some type is both's.
    pub(super) fn coherent(&mut self) -> R<()> {
        let impls: Vec<(ItemId, ItemId)> =
            self.p.impls.iter().filter_map(|i| Some((i.item, i.trait_?))).collect();
        for (k, &(b, tr)) in impls.iter().enumerate() {
            for &(a, _) in impls[..k].iter().filter(|(_, t)| *t == tr) {
                let mark = self.vars.len();
                let (x, y) = (self.fresh_impl(a), self.fresh_impl(b));
                let overlap = self.unify(&x, &y);
                self.vars.truncate(mark);
                if overlap {
                    let line = |id: ItemId| match &self.p.items[id.0].1 {
                        Item::Impl(i) => i.line,
                        _ => unreachable!("an impl"),
                    };
                    let first = if self.p.meta[a.0].file == self.p.meta[b.0].file {
                        format!("line {}", line(a))
                    } else {
                        format!("{}:{}", self.p.meta[a.0].file, line(a))
                    };
                    let (tname, ty) = (self.trait_name(tr), self.show(&self.impl_self[&b]));
                    return self.in_item(b, |c| {
                        c.err(
                            line(b),
                            format!(
                                "a second impl of `{tname}` for `{ty}`: the first is on {first}"
                            ),
                        )
                    });
                }
            }
        }
        Ok(())
    }

    /// An impl's type with a variable for each of its own parameters.
    fn fresh_impl(&mut self, imp: ItemId) -> Ty {
        let inst = self.begin("", imp, None, false);
        subst(&self.impl_self[&imp], &inst.args)
    }

    /// Each method of a trait `impl` against the trait's, after `Self` and
    /// the impl's associated types are put in it (section 14, ruling K).
    pub(super) fn impl_signatures(&mut self) -> R<()> {
        for info in self.p.impls.clone() {
            let Some(tr) = info.trait_ else { continue };
            let Item::Impl(imp) = &self.p.items[info.item.0].1 else { unreachable!("an impl") };
            let Item::Trait(t) = &self.p.items[tr.0].1 else { unreachable!("a trait") };
            for (k, m) in imp.methods.iter().enumerate() {
                let j = t
                    .items
                    .iter()
                    .position(|it| matches!(it, TraitItem::Fn(f) if f.name == m.name))
                    .expect("resolution checks the impl gives only the trait's methods");
                self.in_item(info.item, |c| c.same_signature(info.item, k, tr, j as u32, m.line))?;
            }
        }
        Ok(())
    }

    fn same_signature(&self, imp: ItemId, k: usize, tr: ItemId, j: u32, line: usize) -> R<()> {
        let mine = &self.sigs[&Def::Method(imp, k)];
        let theirs = &self.sigs[&Def::TraitMethod(tr, j)];
        let fail = |why: String| {
            self.err(
                line,
                format!(
                    "the impl of `{}` for `{}` changes the signature of `{}`: {why}",
                    self.trait_name(tr),
                    self.show(&self.impl_self[&imp]),
                    mine.name
                ),
            )
        };
        let own = |item: ItemId, m: usize| -> Vec<usize> {
            let ps = self.p.type_params.get(&item).into_iter().flatten();
            ps.enumerate().filter(|(_, p)| p.method == Some(m)).map(|(i, _)| i).collect()
        };
        let (my_params, their_params) = (own(imp, k), own(tr, j as usize));
        if my_params.len() != their_params.len() {
            return fail(format!(
                "it takes {}, and the trait's {}",
                plural(my_params.len(), "type parameter"),
                their_params.len()
            ));
        }
        // The trait's signature in the impl's terms: its method's
        // parameters the impl method's, `Self` the impl's type.
        let n = self.p.type_params.get(&tr).map_or(0, Vec::len);
        let mut args: Vec<Ty> = (0..n as u32).map(|i| Ty::Param(tr, i)).collect();
        for (&a, &b) in their_params.iter().zip(&my_params) {
            args[a] = Ty::Param(imp, b as u32);
        }
        args.push(self.impl_self[&imp].clone());
        let theirs_ty = |t: &Ty| self.normalize(&subst(t, &args));
        for (&a, &b) in their_params.iter().zip(&my_params) {
            let set = |item: ItemId, i: usize| -> HashSet<ItemId> {
                self.p.type_params[&item][i].bounds.iter().copied().collect()
            };
            if set(tr, a) != set(imp, b)
                || !self.same_fn_bounds((tr, j as usize, a), (imp, k, b), &args)
            {
                return fail(format!(
                    "`{}` is bounded otherwise than the trait's `{}`",
                    self.param_name(imp, b as u32),
                    self.param_name(tr, a as u32)
                ));
            }
        }
        let recv = |r: Option<(Mode, bool)>| match r {
            Some((m, _)) => format!("takes `{}self`", mode_word(m)),
            None => "has no `self`".to_string(),
        };
        if mine.receiver.map(|r| r.0) != theirs.receiver.map(|r| r.0) {
            return fail(format!(
                "it {}, and the trait's {}",
                recv(mine.receiver),
                recv(theirs.receiver)
            ));
        }
        if mine.params.len() != theirs.params.len() {
            return fail(format!(
                "it takes {}, and the trait's {}",
                plural(mine.params.len(), "parameter"),
                theirs.params.len()
            ));
        }
        for (p, q) in mine.params.iter().zip(&theirs.params) {
            if p.mode != q.mode {
                return fail(format!(
                    "it takes `{}` as `{}{}`, and the trait's `{}` as `{}{}`",
                    p.name,
                    mode_word(p.mode),
                    p.name,
                    q.name,
                    mode_word(q.mode),
                    q.name
                ));
            }
            let qt = theirs_ty(&q.ty);
            // Ruling AJ: a call takes its `Order` arguments as constants
            // only where the signature it sees, the trait's, says `Order`
            // (ruling E), so the trait must write it so.
            let order = self.order.map(|o| Ty::Adt(o, Vec::new()));
            if order.as_ref() == Some(&self.normalize(&p.ty)) && order.as_ref() != Some(&q.ty) {
                return fail(format!(
                    "`{}` is a constant `Order` parameter (section 22), and the trait writes its `{}` as `{}`: write `Order` there",
                    p.name,
                    q.name,
                    self.show(&q.ty)
                ));
            }
            if p.ty != qt {
                return fail(format!(
                    "`{}` is a `{}`, and the trait's `{}` a `{}`",
                    p.name,
                    self.show(&p.ty),
                    q.name,
                    self.show(&qt)
                ));
            }
        }
        let ret = theirs_ty(&theirs.ret);
        if mine.ret != ret {
            return fail(format!(
                "it gives `{}`, and the trait's `{}`",
                self.show(&mine.ret),
                self.show(&ret)
            ));
        }
        if mine.from != theirs.from {
            let from = |s: &Sig| match s.from {
                Some(FromParam::Receiver) => "`self`".to_string(),
                Some(FromParam::Param(n)) => format!("`{}`", s.params[n].name),
                None => "nothing".to_string(),
            };
            return fail(format!(
                "its result views {}, and the trait's {}",
                from(mine),
                from(theirs)
            ));
        }
        Ok(())
    }
}

/// Which `impl` gives a type a trait, and what a projection of a known
/// type is (section 14): what the checker asks while it checks, and
/// lowering asks of each instance's types.
pub(crate) struct Impls<'a> {
    pub p: &'a Program,
    /// Each `impl`'s type, in its own parameters.
    pub impl_self: &'a HashMap<ItemId, Ty>,
    /// Each trait impl's associated types, by name.
    pub impl_assoc: &'a HashMap<ItemId, Vec<(String, Ty)>>,
}

impl Impls<'_> {
    /// The `impl` of `tr` whose type `ty` is, and the impl's arguments
    /// there; its own bounds are not checked (`lacking` does that).
    pub(crate) fn impl_for(&self, tr: ItemId, ty: &Ty) -> Option<(ItemId, Vec<Ty>)> {
        self.p
            .impls
            .iter()
            .filter(|i| i.trait_ == Some(tr))
            .find_map(|i| Some((i.item, self.match_impl(i.item, ty)?)))
    }

    /// The arguments of `imp`'s own parameters at which its type is `ty`.
    pub(crate) fn match_impl(&self, imp: ItemId, ty: &Ty) -> Option<Vec<Ty>> {
        let pattern = self.impl_self.get(&imp)?;
        let n = self.p.type_params.get(&imp).map_or(0, Vec::len);
        let mut args = vec![None; n];
        if !shape(pattern, ty, imp, &mut args) {
            return None;
        }
        Some(
            args.into_iter()
                .enumerate()
                .map(|(i, a)| a.unwrap_or(Ty::Param(imp, i as u32)))
                .collect(),
        )
    }

    /// `ty` with each projection of a known type made the type its `impl`
    /// gives (`MemStore::Key` is `Word`); one of a parameter stays.
    pub(crate) fn normalize(&self, ty: &Ty) -> Ty {
        let n = |t: &Ty| Box::new(self.normalize(t));
        match ty {
            Ty::Assoc(base, tr, i) => {
                let base = self.normalize(base);
                if !matches!(base, Ty::Param(..) | Ty::Assoc(..) | Ty::Var(_))
                    && let Some((imp, args)) = self.impl_for(*tr, &base)
                    && let Some((_, given)) = self
                        .impl_assoc
                        .get(&imp)
                        .and_then(|v| v.iter().find(|(n, _)| *n == self.assoc_name(*tr, *i)))
                {
                    return self.normalize(&subst(given, &args));
                }
                Ty::Assoc(Box::new(base), *tr, *i)
            }
            Ty::Array(t, len) => Ty::Array(n(t), *len),
            Ty::Slice(t) => Ty::Slice(n(t)),
            Ty::Ptr(m, t) => Ty::Ptr(*m, n(t)),
            Ty::Adt(id, ts) => Ty::Adt(*id, ts.iter().map(|t| self.normalize(t)).collect()),
            Ty::Tuple(ts) => Ty::Tuple(ts.iter().map(|t| self.normalize(t)).collect()),
            Ty::FnItem(d, ts) => Ty::FnItem(*d, ts.iter().map(|t| self.normalize(t)).collect()),
            Ty::Closure(c, ts) => Ty::Closure(*c, ts.iter().map(|t| self.normalize(t)).collect()),
            _ => ty.clone(),
        }
    }

    fn assoc_name(&self, tr: ItemId, i: u32) -> &str {
        let Item::Trait(t) = &self.p.items[tr.0].1 else { unreachable!("a trait") };
        match &t.items[i as usize] {
            TraitItem::Type { name, .. } => name,
            TraitItem::Fn(f) => &f.name,
        }
    }
}

/// Whether `ty` has the shape of `pattern`, an impl's type in its own
/// parameters, binding each of them in `args` the one way it can.
pub(crate) fn shape(pattern: &Ty, ty: &Ty, imp: ItemId, args: &mut [Option<Ty>]) -> bool {
    match (pattern, ty) {
        (Ty::Param(item, i), _) if *item == imp => match &args[*i as usize] {
            Some(bound) => bound == ty,
            None => {
                args[*i as usize] = Some(ty.clone());
                true
            }
        },
        (Ty::Array(p, n), Ty::Array(t, m)) => n == m && shape(p, t, imp, args),
        (Ty::Slice(p), Ty::Slice(t)) => shape(p, t, imp, args),
        (Ty::Ptr(a, p), Ty::Ptr(b, t)) => a == b && shape(p, t, imp, args),
        (Ty::Adt(i, ps), Ty::Adt(j, ts)) => {
            i == j && ps.len() == ts.len() && ps.iter().zip(ts).all(|(p, t)| shape(p, t, imp, args))
        }
        (Ty::Tuple(ps), Ty::Tuple(ts)) => {
            ps.len() == ts.len() && ps.iter().zip(ts).all(|(p, t)| shape(p, t, imp, args))
        }
        _ => pattern == ty,
    }
}

/// A parameter mode as written before a name: nothing for `let`.
fn mode_word(m: Mode) -> &'static str {
    match m {
        Mode::Let => "",
        Mode::Inout => "inout ",
        Mode::Sink => "sink ",
    }
}
