//! Generics in name resolution (docs/tryst.md sections 13, 14 and 17):
//! type parameters and their bounds, `Self`, projections (`S::Key`,
//! `T::zero`), and what a use of the prelude means.

use super::*;

impl Resolver {
    /// `f` with the type parameters `generics` declares in scope: an
    /// item's own, or one method's (`method` is its index in its `impl`
    /// or trait).
    pub(super) fn with_generics<T>(
        &mut self,
        owner: ItemId,
        generics: &Generics,
        method: Option<usize>,
        f: impl FnOnce(&mut Self) -> R<T>,
    ) -> R<T> {
        let (params, bounds) = (self.tparams.len(), self.scope_bounds.len());
        self.declare_params(owner, generics, method)?;
        let out = f(self);
        self.tparams.truncate(params);
        self.scope_bounds.truncate(bounds);
        out
    }

    /// Brings `g`'s parameters into scope, each a new `Def::TypeParam` of
    /// `owner`, then resolves their bounds. A `where` clause on one of
    /// `g`'s own parameters is that parameter's bound; any other (a
    /// projection, or a parameter of the `impl` around a method) is kept
    /// apart, since it says nothing about the parameter's declaration.
    pub(super) fn declare_params(
        &mut self,
        owner: ItemId,
        g: &Generics,
        method: Option<usize>,
    ) -> R<()> {
        let first = self.type_params.get(&owner).map_or(0, Vec::len);
        for (i, p) in g.params.iter().enumerate() {
            self.check_ident(&p.name, p.line)?;
            if built_in(&p.name, Ns::Type).is_some() {
                return self.err(
                    p.line,
                    format!("`{}` is a built-in name and may not be redeclared", p.name),
                );
            }
            if g.params[..i].iter().any(|q| q.name == p.name) {
                return self.err(p.line, format!("type parameter `{}` is declared twice", p.name));
            }
            if self.tparams.iter().any(|(n, _)| *n == p.name) {
                return self.err(p.line, format!("type parameter `{}` hides an outer one", p.name));
            }
            let at = (first + i) as u32;
            self.tparams.push((p.name.clone(), Def::TypeParam(owner, at)));
            self.type_params.entry(owner).or_default().push(TypeParamInfo {
                name: p.name.clone(),
                line: p.line,
                bounds: Vec::new(),
                method,
            });
        }
        for (i, p) in g.params.iter().enumerate() {
            for b in &p.bounds {
                self.bound(owner, first + i, b, p.line)?;
            }
        }
        // A bound says the same inline or in a `where`, in any order: those
        // on this generics' own parameters first, so a projection bounded
        // earlier in the clause finds the traits that bound its parameter.
        let own_param = |lhs: &TypeExpr| match &lhs.kind {
            TypeKind::Path(p) if p.len() == 1 => g.params.iter().position(|q| q.name == p[0]),
            _ => None,
        };
        for (lhs, bounds) in &g.wheres {
            if let Some(i) = own_param(lhs) {
                self.ty(lhs)?;
                for b in bounds {
                    self.bound(owner, first + i, b, lhs.line)?;
                }
            }
        }
        for (lhs, bounds) in g.wheres.iter().filter(|(lhs, _)| own_param(lhs).is_none()) {
            self.ty(lhs)?;
            let mut traits = Vec::new();
            for b in bounds {
                traits.push(self.trait_bound(b, lhs.line)?);
            }
            if let Some(&def @ Def::TypeParam(..)) = self.uses.get(&lhs.id) {
                self.scope_bounds.extend(traits.iter().map(|&t| (def, t)));
            }
            self.where_bounds.push(WhereBound { owner, ty: lhs.id, bounds: traits });
        }
        Ok(())
    }

    pub(super) fn trait_bound(&mut self, path: &[String], line: usize) -> R<ItemId> {
        match self.path_def(path, Want::Trait, line)? {
            Def::Trait(t) => Ok(t),
            _ => unreachable!("Want::Trait gives a trait"),
        }
    }

    /// `owner`'s parameter number `at` is bounded by the trait `path` names.
    pub(super) fn bound(
        &mut self,
        owner: ItemId,
        at: usize,
        path: &[String],
        line: usize,
    ) -> R<()> {
        let tr = self.trait_bound(path, line)?;
        self.type_params.get_mut(&owner).expect("declared")[at].bounds.push(tr);
        self.scope_bounds.push((Def::TypeParam(owner, at as u32), tr));
        Ok(())
    }

    /// A type named by a path: a primitive, a struct or an enum, a type
    /// parameter, `Self`, or a projection of one (`S::Key`).
    pub(super) fn type_path(&mut self, t: &TypeExpr, p: &[String]) -> R<()> {
        let Some(base) = self.param_head(&p[0]).or_else(|| self.self_head(&p[0])) else {
            if p[0] == "Self" {
                return self.err(t.line, SELF_OUTSIDE);
            }
            let def = self.path_def(p, Want::Type, t.line)?;
            self.record(t.id, def, t.line);
            return Ok(());
        };
        if matches!(base, Def::SelfTy(_)) && self.self_use.is_none() {
            self.self_use = Some(Error::new(
                &self.file,
                t.line,
                "`Self` as a type is not supported yet (stage 2)".into(),
            ));
        }
        match p {
            [_] => self.record(t.id, base, t.line),
            [_, name] => {
                let def = self.projection(base, &p[0], name, t.line)?;
                self.record(t.id, def, t.line);
                self.assoc_of.insert(t.id, base);
            }
            _ => return self.err(t.line, format!("`{}` is not a type", p.join("::"))),
        }
        Ok(())
    }

    /// The type parameter `name`, if one is in scope.
    pub(super) fn param_head(&self, name: &str) -> Option<Def> {
        self.tparams.iter().rev().find(|(n, _)| n == name).map(|(_, d)| *d)
    }

    /// `Self` as a type, inside a trait or an `impl`.
    pub(super) fn self_head(&self, name: &str) -> Option<Def> {
        if name != "Self" {
            return None;
        }
        self.self_ctx.map(|c| match c {
            SelfCtx::Trait(i) | SelfCtx::Impl(i) => Def::SelfTy(i),
        })
    }

    /// The traits whose items `base` (a type parameter, or `Self`) has: the
    /// ones that bound it, or the one a trait is for.
    pub(super) fn bounding_traits(&self, base: Def) -> Vec<ItemId> {
        match (base, self.self_ctx) {
            (Def::SelfTy(_), Some(SelfCtx::Trait(t))) => vec![t],
            (Def::SelfTy(_), Some(SelfCtx::Impl(i))) => {
                self.impls.iter().find(|x| x.item == i).and_then(|x| x.trait_).into_iter().collect()
            }
            _ => self.scope_bounds.iter().filter(|(d, _)| *d == base).map(|(_, t)| *t).collect(),
        }
    }

    /// The one item `name` (an associated type, or a function) of a trait
    /// that `base` has, as `shown::name`.
    pub(super) fn assoc_item(
        &self,
        base: Def,
        shown: &str,
        name: &str,
        ty: bool,
        line: usize,
    ) -> R<Def> {
        let mut found = Vec::new();
        for tr in self.bounding_traits(base) {
            for m in &self.trait_members[&tr] {
                if m.name == name
                    && matches!(m.def, Def::AssocType(..)) == ty
                    && !found.contains(&m.def)
                {
                    found.push(m.def);
                }
            }
        }
        let what = if ty { "associated type" } else { "function" };
        match found[..] {
            [def] => Ok(def),
            [] => self.err(
                line,
                format!("`{shown}` has no {what} `{name}`: no trait that bounds it declares one"),
            ),
            _ => self.err(
                line,
                format!("`{shown}::{name}` is ambiguous: more than one trait that bounds `{shown}` declares it"),
            ),
        }
    }

    pub(super) fn projection(&self, base: Def, shown: &str, name: &str, line: usize) -> R<Def> {
        self.assoc_item(base, shown, name, true, line)
    }

    /// The use of `def` at `id`, where `line` names it.
    pub(super) fn record(&mut self, id: ExprId, def: Def, line: usize) {
        self.reach(def, line);
        self.uses.insert(id, def);
    }

    /// `path`, as `resolve_path` finds it, noting a use of the prelude.
    pub(super) fn path_def(&mut self, path: &[String], want: Want, line: usize) -> R<Def> {
        let def = self.resolve_path(path, want, line)?;
        self.reach(def, line);
        Ok(def)
    }

    /// A name outside the prelude that reaches into it makes the prelude's
    /// items part of the program (and, until the checker knows generics,
    /// makes the program one it refuses).
    pub(super) fn reach(&mut self, def: Def, line: usize) {
        let item = match def {
            Def::Fn(i)
            | Def::Struct(i)
            | Def::Enum(i)
            | Def::Variant(i, _)
            | Def::Const(i)
            | Def::Static(i)
            | Def::Method(i, _)
            | Def::Trait(i)
            | Def::AssocType(i, _)
            | Def::TraitMethod(i, _)
            | Def::TypeParam(i, _)
            | Def::SelfTy(i) => i,
            Def::Local(_) | Def::Builtin(_) | Def::Prim(_) => return,
        };
        if Some(self.item_mod[item.0]) == self.prelude
            && Some(self.cur_mod) != self.prelude
            && self.prelude_use.is_none()
        {
            self.prelude_use = Some(Error::new(
                &self.file,
                line,
                format!(
                    "`{}` is in the prelude, which is not supported yet (stage 2)",
                    self.item_names[item.0]
                ),
            ));
        }
    }

    /// A path expression: a value, or the function a type parameter's
    /// bound gives (`T::zero`).
    pub(super) fn value_path(&mut self, id: ExprId, path: &[String], line: usize) -> R<()> {
        let base = self.param_head(&path[0]).or_else(|| self.self_head(&path[0]));
        if let (Some(base), [_, name]) = (base, path) {
            // `T::f` and `Self::f` in a trait name what the bounds give. In
            // an `impl` of a trait, `Self::f` names the trait's function
            // when it has one, and else falls to the type's own. Only the
            // trait's functions count: an associated type is not a value.
            let own_type = matches!(base, Def::SelfTy(_))
                && matches!(self.self_ctx, Some(SelfCtx::Impl(_)))
                && self.bounding_traits(base).iter().all(|t| {
                    !self.trait_members[t]
                        .iter()
                        .any(|m| m.name == *name && matches!(m.def, Def::TraitMethod(..)))
                });
            if !own_type {
                let def = self.assoc_item(base, &path[0], name, false, line)?;
                self.record(id, def, line);
                self.assoc_of.insert(id, base);
                return Ok(());
            }
        }
        let def = self.path_def(path, Want::Value, line)?;
        self.record(id, def, line);
        Ok(())
    }
}
