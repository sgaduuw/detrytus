//! What the checker refuses of `Drop` (docs/tryst.md section 29): an
//! `impl` that is not for every value of a struct or enum, a copy of what
//! is dropped once, a call of `drop` as a method, and `Drop` as a bound.
//! What the move check refuses is in crate::moves.

use super::*;

impl Checker<'_> {
    /// Each `impl Drop`, once bounds can be checked.
    pub(super) fn drop_impls(&mut self) -> R<()> {
        let Some(drop) = self.drop else { return Ok(()) };
        for info in self.p.impls.iter().filter(|i| i.trait_ == Some(drop)) {
            self.drop_impl(info.item, drop)?;
        }
        Ok(())
    }

    fn drop_impl(&mut self, imp: ItemId, drop: ItemId) -> R<()> {
        let Item::Impl(i) = &self.p.items[imp.0].1 else { unreachable!("an impl") };
        let refuse = |message: String| Err(Error::new(&self.p.meta[imp.0].file, i.line, message));
        let me = self.impl_self[&imp].clone();
        let shown = self.show(&me);
        // The resolver keeps an `impl` with its trait or its type, and this
        // trait is the prelude's: the type is one of the `impl`'s module.
        let Ty::Adt(id, _) = me else { unreachable!("a type of the program's: {shown}") };
        // One drop function serves every instance, so the `impl` holds of
        // the type at any arguments, and asks only what the type does.
        let own = self.own_type(id);
        // A bound on `drop` itself is never the type's.
        let on_method = self.p.where_bounds.iter().any(|w| w.owner == imp && w.method.is_some())
            || self.p.fn_bounds.iter().any(|b| b.owner == imp && b.method.is_some());
        if on_method || self.in_scope(id, None, |c| Ok(c.lacking(&own, drop).is_some()))? {
            let params = self.p.type_params.get(&id).map_or(&[][..], Vec::as_slice);
            let names: Vec<&str> = params.iter().map(|p| p.name.as_str()).collect();
            let list =
                if names.is_empty() { String::new() } else { format!("[{}]", names.join(", ")) };
            let name = self.p.items[id.0].0.last().expect("named");
            return refuse(format!(
                "`Drop` is for every `{name}`, not only some: write `impl{list} Drop for {name}{list}`, with the bounds `{name}` is declared with, if any"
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
