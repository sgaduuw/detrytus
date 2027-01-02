//! What the checker refuses of `Drop` (docs/tryst.md section 29): an
//! `impl` that is not for every value of a struct or enum, a copy of what
//! is dropped once, a call of `drop` as a method, and `Drop` as a bound.
//! What the move check refuses is in crate::moves.

use super::*;

impl Checker<'_> {
    /// Each `impl Drop`, once bounds can be checked.
    pub(super) fn drop_impls(&mut self) -> R<()> {
        let of_drop = |i: &&crate::resolve::ImplInfo| self.drop.is_some() && i.trait_ == self.drop;
        let imps: Vec<ItemId> = self.p.impls.iter().filter(of_drop).map(|i| i.item).collect();
        for imp in imps {
            self.drop_impl(imp)?;
        }
        Ok(())
    }

    fn drop_impl(&mut self, imp: ItemId) -> R<()> {
        let Item::Impl(i) = &self.p.items[imp.0].1 else { unreachable!("an impl") };
        let refuse = |message: String| Err(Error::new(&self.p.meta[imp.0].file, i.line, message));
        let me = self.impl_self[&imp].clone();
        let shown = self.show(&me);
        // The resolver keeps an `impl` with its trait or its type, and this
        // trait is the prelude's: the type is one of the `impl`'s module.
        let Ty::Adt(id, _) = me else { unreachable!("a type of the program's: {shown}") };
        // One drop function serves every instance, so the `impl` holds of
        // the type at any arguments, and asks only what the type does.
        let drop = self.drop.expect("an impl of it");
        let own = self.own_type(id);
        if self.in_scope(id, None, |c| Ok(c.lacking(&own, drop).is_some()))? {
            let own = self.p.type_params.get(&id).map_or(&[][..], Vec::as_slice);
            let names: Vec<&str> = own.iter().map(|p| p.name.as_str()).collect();
            let list = names.join(", ");
            let bounded = |p: &crate::resolve::TypeParamInfo| {
                let traits: Vec<String> = p.bounds.iter().map(|&t| self.trait_name(t)).collect();
                let colon = if traits.is_empty() { "" } else { ": " };
                format!("{}{colon}{}", p.name, traits.join(" + "))
            };
            let params = own.iter().map(bounded).collect::<Vec<_>>().join(", ");
            let name = self.p.items[id.0].0.last().expect("named");
            return refuse(format!(
                "`Drop` is for every `{name}`, not only some: write `impl[{params}] Drop for {name}[{list}]`"
            ));
        }
        if let Some(d) = self
            .derives
            .get(&id)
            .and_then(|ds| ds.iter().find(|d| matches!(d, Derived::Copy | Derived::Clone)))
        {
            return refuse(format!(
                "`{shown}` derives `{}`, so it cannot implement `Drop`: a copy would be dropped too",
                d.name()
            ));
        }
        if self.holds(&me) {
            return refuse(format!("`{shown}` holds a borrow, so it cannot implement `Drop`"));
        }
        Ok(())
    }

    /// Refuses a use of `def`, named `shown`, when it is `Drop::drop`: a
    /// value it had run on would be dropped again at its scope's end.
    pub(super) fn no_drop_call(&self, def: Def, line: usize) -> R<()> {
        let tr = match def {
            Def::TraitMethod(tr, _) => Some(tr),
            Def::Method(imp, _) => {
                self.p.impls.iter().find(|i| i.item == imp).and_then(|i| i.trait_)
            }
            _ => None,
        };
        if tr.is_some() && tr == self.drop {
            return self.err(
                line,
                "`Drop::drop` runs by itself when a value's scope ends: to drop `x` now, write `drop(x)`",
            );
        }
        Ok(())
    }

    /// Refuses `Drop` as a bound of `item`, whose `where` clauses are
    /// reported at `line`.
    pub(super) fn no_drop_bound(&self, item: ItemId, line: usize) -> R<()> {
        match self.drop.and_then(|tr| self.bound_by(item, tr, line)) {
            Some(line) => {
                self.err(line, "`Drop` is not a bound: every type can be dropped, so leave it out")
            }
            None => Ok(()),
        }
    }

    /// Refuses a `sink` parameter of an `extern fn` whose value needs
    /// dropping: the callee owns it, and does not know how.
    pub(super) fn extern_drops_nothing(&self, sig: &Sig, line: usize) -> R<()> {
        for p in sig.params.iter().filter(|p| p.mode == Mode::Sink) {
            let drops = |t: &Ty| self.drop.is_some_and(|tr| self.impl_for(tr, t).is_some());
            if crate::types::needs_drop(&p.ty, &self.adts, &|x| self.normalize(x), &drops) {
                return self.err(
                    line,
                    format!(
                        "`{}` is given to `{}`, and an `extern fn` cannot drop it: pass it without `sink`",
                        self.show(&p.ty),
                        sig.name
                    ),
                );
            }
        }
        Ok(())
    }
}
