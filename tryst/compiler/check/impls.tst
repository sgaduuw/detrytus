// What each `impl` is for and which one gives a type a trait, what its
// associated types are, and that no two of a trait are for one type
// (check/traits.rs, docs/tryst.md section 14).

use checker::Checker;
use front::defs::Impl;
use front::fault::Fault;
use front::fault::refuse;
use front::load::Program;
use front::syntax::Item;
use front::syntax::NO;
use names::assoc_name;
use names::item_name;
use table::Type;

// An associated type as its `impl` gives it.
#[derive(Copy, Clone)]
pub struct Given { pub item: Word, pub trait_: Word, pub name: Word, pub ty: Word, pub line: Word }

impl Checker {
    // Each `impl`'s type, in its own parameters, then each trait `impl`'s
    // associated types.
    pub fn impl_types(inout self, p: Program) -> Result[(), Fault] {
        for i in p.tree.items[..].indices() {
            let Item::Impl(x) = p.tree.items[i] else { continue; };
            self.here = self.defs.item_mod[i];
            let ty = self.ty(p, x.self_ty)?;
            self.impl_self[i] = ty;
        }
        // None is put in before all are known to end.
        let mut given: Vec[Given] = Vec::new();
        for at in 0..self.defs.impls.len() {
            let i = self.defs.impls[at];
            let Item::Impl(x) = p.tree.items[i.item] else { continue; };
            self.here = self.defs.item_mod[i.item];
            if i.trait_ != NO { self.names_its_params(p, i.item)?; }
            for a in p.tree.assoc_types.row(x.assoc_types) {
                let ty = self.ty(p, a.ty)?;
                self.no_borrow(p, ty, "an associated type", a.line)?;
                if i.trait_ == NO { continue; }
                given.push(Given { item: i.item, trait_: i.trait_, name: a.name, ty: ty, line: a.line });
            }
        }
        self.assoc_types_end(p, given[..])?;
        self.given = given;
        Ok(())
    }

    // Refuses a trait `impl` with a type parameter that the type it is for
    // does not name: a use of the trait gives it no value. One named only
    // in a projection (`T::A`) is not given by it.
    fn names_its_params(self, p: Program, item: Word) -> Result[(), Fault] {
        let me = self.impl_self[item];
        let mut args = self.no_args(item);
        self.shape(me, me, item, inout args);
        for i in args[..].indices() {
            let q = self.defs.params[self.params[item].first + i];
            if q.method != NO || args[i] != NO { continue; }
            let name = p.names.text(q.name);
            return refuse(q.line, format(
                "`{}`, the type this `impl` is for, does not name `{}`, so nothing says what `{}` is",
                self.show(p, me), name, name
            ));
        }
        Ok(())
    }

    // Refuses an associated type that its own definition needs: putting in
    // what it is would never end. What leads back is a projection on the
    // `impl`'s whole type, any other being on a smaller one: `Self::A`, of
    // the same `impl`, or in an `impl` for every `T` also `T::A`, which
    // another such `impl` may give.
    fn assoc_types_end(inout self, p: Program, given: [Given]) -> Result[(), Fault] {
        for start in given.indices() {
            let a = given[start];
            let mut reached = Vec::of([start][..]);
            let mut next = 0;
            while next < reached.len() {
                let at = given[reached[next]];
                if self.needs(p, at, a) {
                    self.here = self.defs.item_mod[a.item];
                    return refuse(a.line, format("`{}` is defined by itself, so it is no type", p.names.text(a.name)));
                }
                for b in given.indices() {
                    if self.needs(p, at, given[b]) && !reached[..].any(fn(r) r == b) { reached.push(b); }
                }
                next += 1;
            }
        }
        Ok(())
    }

    fn needs(self, p: Program, a: Given, b: Given) -> bool {
        if !self.types.facts(a.ty).assocs { return false; }
        let me = self.impl_self[a.item];
        let every = fn(g: Given) if let Type::Param(..) = self.types.of(self.impl_self[g.item]) { true } else { false };
        (a.item == b.item || every(a) && every(b)) && self.types.any(a.ty, fn(t) match self.types.of(t) {
            Type::Assoc(of, tr, i) => of == me && tr == b.trait_ && assoc_name(p, tr, i) == b.name,
            _ => false,
        })
    }

    // A second `impl` of one trait for one type is refused, naming both;
    // two generic ones overlap when some type is both's.
    pub fn coherent(inout self, p: Program) -> Result[(), Fault] {
        for k in 0..self.defs.impls.len() {
            let b = self.defs.impls[k];
            if b.trait_ == NO { continue; }
            for j in 0..k {
                let a = self.defs.impls[j];
                if a.trait_ != b.trait_ || !self.overlap(p, a, b) { continue; }
                let file = fn(i: Impl) p.modules[self.defs.item_mod[i.item]].file;
                let line = fn(i: Impl) if let Item::Impl(x) = p.tree.items[i.item] { x.line } else { NO };
                let first = if file(a) == file(b) { format("line {}", line(a)) } else {
                    format("{}:{}", p.names.text(file(a)), line(a))
                };
                let message = format(
                    "a second impl of `{}` for `{}`: the first is on {}", item_name(p, b.trait_),
                    self.show(p, self.impl_self[b.item]), first
                );
                let at = line(b);
                self.here = self.defs.item_mod[b.item];
                return refuse(at, message);
            }
        }
        Ok(())
    }

    fn overlap(inout self, p: Program, a: Impl, b: Impl) -> bool {
        let mark = self.vars.len();
        let x = self.open_impl(a.item);
        let y = self.open_impl(b.item);
        let same = self.unify(p, x, y);
        self.vars.truncate(mark);
        same
    }

    // An `impl`'s type with a variable for each of its own parameters.
    fn open_impl(inout self, item: Word) -> Word {
        let args = self.open(item);
        self.types.subst(self.impl_self[item], args[..])
    }

    fn no_args(self, item: Word) -> Vec[Word] {
        let mut args: Vec[Word] = Vec::new();
        for _ in 0..self.count(item) { args.push(NO); }
        args
    }

    // The `impl` of a trait whose type `ty` is, and its arguments there;
    // its own bounds are not looked at.
    fn impl_for(inout self, tr: Word, ty: Word) -> Option[(Word, Vec[Word])] {
        for at in 0..self.defs.impls.len() {
            let i = self.defs.impls[at];
            if i.trait_ != tr { continue; }
            let mut args = self.no_args(i.item);
            if !self.shape(self.impl_self[i.item], ty, i.item, inout args) { continue; }
            for n in 0..args.len() {
                if args[n] == NO { args[n] = self.types.id(Type::Param(i.item, n)); }
            }
            return Some((i.item, args));
        }
        None
    }

    // Whether `ty` has the shape of `pattern`, the type of the `impl`
    // `item` in its own parameters, and what each of them then is.
    fn shape(self, pattern: Word, ty: Word, item: Word, inout args: Vec[Word]) -> bool {
        let parts = match (self.types.of(pattern), self.types.of(ty)) {
            (Type::Param(of, i), _) if of == item => {
                if args[i] == NO { args[i] = ty; }
                return args[i] == ty;
            }
            (Type::Array(_, n), Type::Array(_, m)) => n == m,
            (Type::Slice(_), Type::Slice(_)) | (Type::Tuple(_), Type::Tuple(_)) => true,
            (Type::Ptr(m, _), Type::Ptr(n, _)) => m == n,
            (Type::Adt(i, _), Type::Adt(j, _)) => i == j,
            _ => return pattern == ty,
        };
        let (a, b) = (self.types.parts(pattern), self.types.parts(ty));
        if !parts || a.len() != b.len() { return false; }
        for i in 0..a.len() {
            if !self.shape(a[i], b[i], item, inout args) { return false; }
        }
        true
    }

    // `ty` with each projection of a known type made the type its `impl`
    // gives (`MemStore::Key` is `Word`); one of a parameter stays.
    pub fn normalize(inout self, p: Program, ty: Word) -> Word {
        if !self.types.facts(ty).assocs { return ty; }
        let mut parts = self.types.parts(ty);
        for i in 0..parts.len() {
            let part = self.normalize(p, parts[i]);
            parts[i] = part;
        }
        if let Type::Assoc(_, tr, i) = self.types.of(ty) {
            let known = match self.types.of(parts[0]) {
                Type::Param(..) | Type::Assoc(..) | Type::Var(_) => false,
                _ => !self.given.is_empty(),
            };
            if known {
                if let Some((item, args)) = self.impl_for(tr, parts[0]) {
                    let name = assoc_name(p, tr, i);
                    if let Some(at) = self.given[..].position(fn(g) g.item == item && g.name == name) {
                        let ty = self.types.subst(self.given[at].ty, args[..]);
                        return self.normalize(p, ty);
                    }
                }
            }
        }
        self.types.with(ty, parts[..])
    }
}
