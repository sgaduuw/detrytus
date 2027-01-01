// Type parameters and their bounds, `Self`, and projections (`S::Key`,
// `T::zero`) (resolve/generics.rs, docs/tryst.md sections 13 and 14).

use defs::Def;
use defs::FnBounded;
use defs::TypeParam;
use defs::WhereBound;
use fault::Fault;
use fault::refuse;
use known;
use load::Program;
use lookup::Want;
use paths::NO_PATH;
use resolve::Bound;
use resolve::Resolver;
use rows::EMPTY;
use syntax::FnBound;
use syntax::GenericParam;
use syntax::Generics;
use syntax::Kind;
use syntax::NO;

// How many parameters and bounds were in scope.
#[derive(Copy, Clone)]
pub struct Mark { params: Word, bounds: Word }

// Which of `params` the type at node `ty` is.
fn own(p: Program, params: [GenericParam], ty: Word) -> Option[Word] {
    let Kind::TyPath(path) = p.tree.nodes[ty].kind else { return None; };
    if p.tree.paths.before(path) != NO_PATH { return None; }
    params.position(fn(q) q.name == p.tree.paths.name(path))
}

impl Resolver {
    pub fn mark(self) -> Mark { Mark { params: self.params.len(), bounds: self.bounds.len() } }

    pub fn leave(inout self, m: Mark) {
        self.params.truncate(m.params);
        self.bounds.truncate(m.bounds);
    }

    // Brings the parameters of `owner` into scope, or those of its method
    // number `method`, and then resolves their bounds. What a `where` says
    // of one of them is its bound; of anything else, it is kept apart.
    pub fn enter(
        inout self, p: Program, owner: Word, g: Generics, method: Word
    ) -> Result[(), Fault] {
        if g.params == EMPTY && g.wheres == EMPTY && g.fn_wheres == EMPTY { return Ok(()); }
        let first = self.defs.params.len();
        let params = p.tree.generics.row(g.params);
        for i in params.indices() {
            let q = params[i];
            self.check_param(p, q, params[..i])?;
            self.params.push(first + i);
            self.defs.params.push(TypeParam {
                name: q.name, line: q.line, owner: owner, method: method, bounds: EMPTY,
            });
        }
        let mark = self.bounds.len();
        for i in params.indices() { self.bound(p, first + i, params[i].bounds, params[i].line)?; }
        // These before the rest, so that a projection further up in the
        // clause finds the traits that bound its parameter.
        for w in p.tree.wheres.row(g.wheres) {
            let Some(i) = own(p, params, w.ty) else { continue; };
            self.ty(p, w.ty)?;
            self.bound(p, first + i, w.bounds, p.tree.nodes[w.ty].line)?;
        }
        let mut traits: Vec[Word] = Vec::new();
        for i in first..self.defs.params.len() {
            for b in self.bounds[mark..] {
                if b.param == i { traits.push(b.trait_); }
            }
            self.defs.params[i].bounds = self.defs.traits.add(traits[..]);
            traits.truncate(0);
        }
        self.fn_bounds(p, owner, g, first, method)?;
        for w in p.tree.wheres.row(g.wheres) {
            if own(p, params, w.ty).is_some() { continue; }
            self.ty(p, w.ty)?;
            for b in p.tree.lists.row(w.bounds) {
                traits.push(self.trait_named(p, b, p.tree.nodes[w.ty].line)?);
            }
            if let Def::TypeParam(param) = self.defs.nodes[w.ty] {
                for t in traits[..] { self.bounds.push(Bound { param: param, trait_: t }); }
            }
            let bounds = self.defs.traits.add(traits[..]);
            self.defs.where_bounds.push(WhereBound { owner: owner, ty: w.ty, bounds: bounds, method: method });
            traits.truncate(0);
        }
        Ok(())
    }

    fn check_param(self, p: Program, q: GenericParam, before: [GenericParam]) -> Result[(), Fault] {
        self.check_ident(p, q.name, q.line)?;
        let name = p.names.text(q.name);
        if known::is_prim(q.name) {
            return refuse(q.line, format("`{}` is a built-in name and may not be redeclared", name));
        }
        if before.any(fn(o) o.name == q.name) {
            return refuse(q.line, format("type parameter `{}` is declared twice", name));
        }
        if self.param(q.name) != Def::No {
            return refuse(q.line, format("type parameter `{}` hides an outer one", name));
        }
        Ok(())
    }

    fn fn_bounds(
        inout self, p: Program, owner: Word, g: Generics, first: Word, method: Word
    ) -> Result[(), Fault] {
        let start = self.defs.fn_bounds.len();
        let bounded = fn(param: Word, bound: FnBound) {
            FnBounded { owner: owner, method: method, param: param, bound: bound }
        };
        let params = p.tree.generics.row(g.params);
        for i in params.indices() {
            for b in p.tree.fn_bounds.row(params[i].fn_bounds) {
                self.defs.fn_bounds.push(bounded(first + i, b));
            }
        }
        for w in p.tree.fn_wheres.row(g.fn_wheres) {
            self.ty(p, w.ty)?;
            let Def::TypeParam(param) = self.defs.nodes[w.ty] else {
                let line = p.tree.nodes[w.ty].line;
                return refuse(line, String::of("an `Fn` bound bounds a type parameter: write `where F: Fn(..)`"));
            };
            self.defs.fn_bounds.push(bounded(param, w.bound));
        }
        for i in start..self.defs.fn_bounds.len() {
            let b = self.defs.fn_bounds[i].bound;
            for t in p.tree.bound_params.row(b.params) { self.ty(p, t.ty)?; }
            if b.ret != NO { self.ty(p, b.ret)?; }
        }
        Ok(())
    }

    pub fn trait_named(self, p: Program, path: Word, line: Word) -> Result[Word, Fault] {
        match self.path(p, path, Want::Trait, line)? {
            Def::Trait(t) => Ok(t),
            _ => panic("not a trait"),
        }
    }

    fn bound(
        inout self, p: Program, param: Word, paths: Word, line: Word
    ) -> Result[(), Fault] {
        for path in p.tree.lists.row(paths) {
            let t = self.trait_named(p, path, line)?;
            self.bounds.push(Bound { param: param, trait_: t });
        }
        Ok(())
    }

    // The type parameter of this name that is in scope, or No.
    pub fn param(self, name: Word) -> Def {
        for i in self.params[..] {
            if self.defs.params[i].name == name { return Def::TypeParam(i); }
        }
        Def::No
    }

    // A type parameter, or `Self` inside a trait or an `impl`; or No.
    fn base(self, name: Word) -> Def {
        if name == known::SELF_TYPE && self.within.item != NO { return Def::SelfType(self.within.item); }
        self.param(name)
    }

    pub fn type_path(inout self, p: Program, n: Word, path: Word) -> Result[(), Fault] {
        let line = p.tree.nodes[n].line;
        let count = p.tree.paths.len(path);
        let head = p.tree.paths.name(p.tree.paths.first(path, 1));
        let base = self.base(head);
        self.defs.nodes[n] = if base == Def::No {
            self.path(p, path, Want::Type, line)?
        } else if count == 1 {
            base
        } else if count == 2 {
            self.defs.assoc_of.insert(n, base);
            self.of_bounds(p, base, path, true, line)?
        } else {
            return refuse(line, format("`{}` is not a type", p.tree.paths.text(p.names, path)));
        };
        Ok(())
    }

    // What the last name of `path`, an associated type or a function, is in
    // the one trait that has it of those `base` has.
    fn of_bounds(
        self, p: Program, base: Def, path: Word, ty: bool, line: Word
    ) -> Result[Def, Fault] {
        let name = p.tree.paths.name(path);
        let mut found = Def::No;
        let mut twice = false;
        let mut look = fn(tr: Word) {
            let def = self.trait_item(p, tr, name).unwrap_or(Def::No);
            if def != Def::No && is_type(def) == ty && def != found {
                twice = found != Def::No;
                found = def;
            }
        };
        match base {
            Def::TypeParam(param) => {
                for b in self.bounds[..] {
                    if b.param == param { look(b.trait_); }
                }
            }
            _ => { if self.within.trait_ != NO { look(self.within.trait_); } }
        }
        let shown = p.names.text(p.tree.paths.name(p.tree.paths.before(path)));
        let name = p.names.text(name);
        if twice {
            return refuse(line, format(
                "`{}::{}` is ambiguous: more than one trait that bounds `{}` declares it", shown, name, shown
            ));
        }
        if found != Def::No { return Ok(found); }
        let what = String::of(if ty { "associated type" } else { "function" });
        refuse(line, format("`{}` has no {} `{}`: no trait that bounds it declares one", shown, what, name))
    }

    // A path that is an expression: a value, or the function that a type
    // parameter's bound gives (`T::zero`). In an `impl`, `Self::f` is the
    // trait's function if it has one, and else the type's own.
    pub fn value_path(inout self, p: Program, n: Word, path: Word) -> Result[(), Fault] {
        let line = p.tree.nodes[n].line;
        if p.tree.paths.len(path) == 2 {
            let base = self.base(p.tree.paths.name(p.tree.paths.before(path)));
            let of_type = base == Def::SelfType(self.within.item) && self.within.trait_ != self.within.item
                && !self.trait_has_fn(p, p.tree.paths.name(path));
            if base != Def::No && !of_type {
                self.defs.nodes[n] = self.of_bounds(p, base, path, false, line)?;
                self.defs.assoc_of.insert(n, base);
                return Ok(());
            }
        }
        self.defs.nodes[n] = self.path(p, path, Want::Value, line)?;
        Ok(())
    }

    fn trait_has_fn(self, p: Program, name: Word) -> bool {
        if self.within.trait_ == NO { return false; }
        match self.trait_item(p, self.within.trait_, name) {
            Some(def) => !is_type(def),
            None => false,
        }
    }
}

fn is_type(def: Def) -> bool { if let Def::AssocType(..) = def { true } else { false } }
