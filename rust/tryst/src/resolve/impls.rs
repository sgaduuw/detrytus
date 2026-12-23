//! `impl` blocks in name resolution (docs/tryst.md sections 14 and 23):
//! whose methods they add, coherence, and what an `impl` of a trait must
//! give; and the walk of an `impl`'s and a trait's bodies.

use super::*;

impl Resolver {
    /// Phase three: each `impl` names its trait and its type. An inherent
    /// one adds its methods to the type; a trait one is checked against
    /// the trait (coherence, and that it gives what the trait names).
    pub(super) fn collect_impls(
        &mut self,
        items: &mut [(Path, Item)],
        impls: &[(ItemId, usize)],
    ) -> R<()> {
        for &(id, mi) in impls {
            self.cur_mod = mi;
            self.file = self.mods[mi].file.clone();
            let Item::Impl(imp) = &items[id.0].1 else { unreachable!("an impl id") };
            let adt = self.impl_type_head(imp)?;
            let trait_ = match &imp.trait_ {
                Some(p) => match self.path_def(p, Want::Trait, imp.line)? {
                    Def::Trait(t) => Some(t),
                    _ => unreachable!("Want::Trait gives a trait"),
                },
                None => None,
            };
            self.check_impl(imp, trait_, adt)?;
            if trait_.is_none() && adt.is_none() {
                for (idx, m) in imp.methods.iter().enumerate() {
                    let def = Def::Method(id, idx);
                    if self.slice_methods.insert(m.name.clone(), def).is_some() {
                        return self.err(m.line, format!("a slice already has `{}`", m.name));
                    }
                }
            } else if trait_.is_none() {
                let target = adt.expect("an inherent impl is for a struct or an enum");
                for (idx, m) in imp.methods.iter().enumerate() {
                    self.add_method(target, &m.name, idx, id, m.public, m.line)?;
                }
            }
            self.impls.push(ImplInfo { item: id, trait_, generics: Vec::new() });
            if let Some(target) = adt {
                let path = items[target.0].0.clone();
                items[id.0].0 = path;
                self.impl_type.insert(id, target);
            }
        }
        Ok(())
    }

    /// The struct or enum an `impl` is for: `None` for a type that is not
    /// one (a primitive, a tuple, an array), and for a blanket `impl[T]
    /// Trait for T`, which only a trait `impl` may be.
    pub(super) fn impl_type_head(&mut self, imp: &ImplDef) -> R<Option<ItemId>> {
        let (TypeKind::Path(head) | TypeKind::Generic(head, _)) = &imp.self_ty.kind else {
            return Ok(None);
        };
        if let [name] = head.as_slice()
            && imp.generics.params.iter().any(|g| g.name == *name)
        {
            return Ok(None);
        }
        Ok(match self.path_def(head, Want::Type, imp.line)? {
            Def::Struct(t) | Def::Enum(t) => Some(t),
            _ => None,
        })
    }

    /// The compiler-known trait `tr` is, if it is one: they are in the
    /// prelude and have no items (section 14).
    pub(super) fn known_trait(&self, tr: ItemId) -> Option<&'static str> {
        if !self.prelude.contains(&self.item_mod[tr.0]) {
            return None;
        }
        ["Copy", "Clone", "Eq", "Ord", "Sync"].into_iter().find(|n| self.item_names[tr.0] == *n)
    }

    /// What may be written as an `impl` (sections 14 and 23).
    pub(super) fn check_impl(
        &self,
        imp: &ImplDef,
        trait_: Option<ItemId>,
        adt: Option<ItemId>,
    ) -> R<()> {
        let line = imp.line;
        let label = impl_label(&imp.self_ty);
        let in_prelude = |m: usize| self.prelude.contains(&m);
        let Some(tr) = trait_ else {
            if imp.unsafe_ {
                return self.err(line, ONLY_SYNC);
            }
            let slice = matches!(imp.self_ty.kind, TypeKind::Slice(_));
            if adt.is_none() && slice && in_prelude(self.cur_mod) {
                return Ok(());
            }
            if adt.is_none() && slice {
                return self.err(
                    line,
                    "a slice's methods are the prelude's: a program cannot add to them",
                );
            }
            let Some(t) = adt else {
                return self.err(
                    line,
                    format!("`{label}` is not a struct or an enum, so it cannot have methods"),
                );
            };
            if in_prelude(self.item_mod[t.0]) && !in_prelude(self.cur_mod) {
                return self.err(
                    line,
                    format!("an impl belongs with its type: `{label}` is declared in the prelude"),
                );
            }
            // `pub` is the boundary between crates (section 27): a crate's
            // type has the methods the crate gives it.
            let home = self.mods[self.item_mod[t.0]].root;
            if home != self.mods[self.cur_mod].root {
                return self.err(
                    line,
                    format!(
                        "an impl belongs with its type: `{label}` is declared in {}",
                        self.module_name(home)
                    ),
                );
            }
            return Ok(());
        };
        let tname = &self.item_names[tr.0];
        match self.known_trait(tr) {
            Some("Sync") => {
                if !imp.unsafe_ {
                    return self.err(
                        line,
                        "`Sync` is marked, not implemented: write `unsafe impl Sync for T {}`",
                    );
                }
                let Some(t) = adt else {
                    return self.err(line, "`unsafe impl Sync` is for a struct or an enum");
                };
                if self.item_mod[t.0] != self.cur_mod {
                    return self.err(
                        line,
                        format!(
                            "an `unsafe impl Sync` goes in the module that declares the type: `{label}` is declared in {}",
                            self.module_name(self.item_mod[t.0])
                        ),
                    );
                }
                return Ok(());
            }
            Some(known) => {
                return self.err(
                    line,
                    format!(
                        "`{known}` is derived, not implemented: write `#[derive({known})]` on the type"
                    ),
                );
            }
            // A program's own `Sync` is an ordinary trait.
            None if imp.unsafe_ && tname == "Sync" => {
                return self.err(
                    line,
                    "an `unsafe impl` is only for the prelude's `Sync`, and this `Sync` is the program's own trait",
                );
            }
            None if imp.unsafe_ => return self.err(line, ONLY_SYNC),
            None => {}
        }
        let trait_mod = self.item_mod[tr.0];
        let type_mod = adt.map(|t| self.item_mod[t.0]);
        // The library is one module in several files.
        let here = |m| m == self.cur_mod || in_prelude(m) && in_prelude(self.cur_mod);
        if !here(trait_mod) && !type_mod.is_some_and(here) {
            let of_type = type_mod
                .map(|m| format!(", `{label}` in {}", self.module_name(m)))
                .unwrap_or_default();
            return self.err(
                line,
                format!(
                    "an impl belongs with its trait or its type: `{tname}` is declared in {}{of_type}",
                    self.module_name(trait_mod)
                ),
            );
        }
        self.check_gives(tr, imp, &label)
    }

    /// An `impl` of a trait gives every method with no default and every
    /// associated type, and nothing the trait does not name. (Signatures
    /// are the checker's.)
    pub(super) fn check_gives(&self, tr: ItemId, imp: &ImplDef, label: &str) -> R<()> {
        let tname = &self.item_names[tr.0];
        let members = &self.trait_members[&tr];
        let has = |name: &str, assoc: bool| {
            members.iter().any(|t| t.name == name && matches!(t.def, Def::AssocType(..)) == assoc)
        };
        self.check_unique("method", imp.methods.iter().map(|m| (m.name.as_str(), m.line)))?;
        self.check_unique(
            "associated type",
            imp.assoc_types.iter().map(|a| (a.name.as_str(), a.line)),
        )?;
        for m in &imp.methods {
            if !has(&m.name, false) {
                return self.err(m.line, format!("`{tname}` has no method `{}`", m.name));
            }
        }
        for a in &imp.assoc_types {
            if !has(&a.name, true) {
                return self.err(a.line, format!("`{tname}` has no associated type `{}`", a.name));
            }
        }
        for t in members.iter().filter(|t| t.required) {
            let given = match t.def {
                Def::AssocType(..) => imp.assoc_types.iter().any(|a| a.name == t.name),
                _ => imp.methods.iter().any(|m| m.name == t.name),
            };
            if !given {
                return self.err(
                    imp.line,
                    format!("the impl of `{tname}` for `{label}` is missing `{}`", t.name),
                );
            }
        }
        Ok(())
    }

    pub(super) fn add_method(
        &mut self,
        ty: ItemId,
        name: &str,
        idx: usize,
        imp: ItemId,
        public: bool,
        line: usize,
    ) -> R<()> {
        if self.variant_index(ty, name).is_some() {
            return self.err(
                line,
                format!(
                    "`{name}` is a variant of `{}`, so no function can have that name",
                    self.item_names[ty.0]
                ),
            );
        }
        let decl = MethodDecl { def: Def::Method(imp, idx), public, module: self.cur_mod, line };
        if let Some(old) = self.methods.insert((ty, name.to_string()), decl) {
            return self.err(
                line,
                format!(
                    "`{}::{name}` is already defined, on line {}",
                    self.item_names[ty.0], old.line
                ),
            );
        }
        Ok(())
    }

    pub(super) fn impl_body(&mut self, id: ItemId, imp: &ImplDef) -> R<()> {
        let (params, bounds) = (self.tparams.len(), self.scope_bounds.len());
        self.self_ctx = Some(SelfCtx::Impl(id));
        self.self_adt = self.impl_type.get(&id).copied();
        self.declare_params(id, &imp.generics, None)?;
        let own = self.type_params.get(&id).map_or(Vec::new(), Vec::clone);
        self.impls.iter_mut().find(|i| i.item == id).expect("collected").generics = own;
        self.ty(&imp.self_ty)?;
        for a in &imp.assoc_types {
            self.ty(&a.ty)?;
        }
        for (idx, m) in imp.methods.iter().enumerate() {
            self.with_generics(id, &m.generics, Some(idx), |r| r.function(m))?;
        }
        self.tparams.truncate(params);
        self.scope_bounds.truncate(bounds);
        self.self_ctx = None;
        self.self_adt = None;
        Ok(())
    }

    pub(super) fn trait_body(&mut self, id: ItemId, t: &TraitDef) -> R<()> {
        self.self_ctx = Some(SelfCtx::Trait(id));
        for (idx, item) in t.items.iter().enumerate() {
            if let TraitItem::Fn(f) = item {
                self.with_generics(id, &f.generics, Some(idx), |r| {
                    r.signature(
                        f.receiver.as_ref(),
                        &f.params,
                        f.ret.as_ref(),
                        f.returns_from.as_deref(),
                        f.line,
                        f.body.as_ref(),
                    )
                })?;
            }
        }
        self.self_ctx = None;
        Ok(())
    }
}
