// `impl` blocks (resolve/impls.rs, docs/tryst.md sections 14 and 23):
// whose methods they add, which may be written where, and what one of a
// trait must give.

use defs::Decl;
use defs::Def;
use defs::Impl;
use fault::Fault;
use fault::refuse;
use known;
use load::Program;
use lookup::Want;
use paths::NO_PATH;
use resolve::Resolver;
use syntax::AssocType;
use syntax::ImplDef;
use syntax::Item;
use syntax::Kind;
use syntax::NO;
use syntax::TraitItem;

const SLICE: Word = NO;         // where `methods` has a slice's

// A type in a message: its path, without what it is given.
fn label(p: Program, ty: Word) -> String {
    String::of(match p.tree.nodes[ty].kind {
        Kind::TyPath(path) | Kind::TyGeneric(path, _) => return p.tree.paths.text(p.names, path),
        Kind::TyUnit => "()",
        Kind::TyTuple(_) => "a tuple",
        Kind::TyArray(..) => "an array",
        Kind::TySlice(_) => "a slice",
        _ => "a pointer",
    })
}

fn is_slice(p: Program, ty: Word) -> bool {
    if let Kind::TySlice(_) = p.tree.nodes[ty].kind { true } else { false }
}

impl Resolver {
    pub fn collect_impl(inout self, p: Program, item: Word, i: ImplDef) -> Result[(), Fault] {
        let adt = self.adt(p, i)?;
        let tr = if i.trait_ == NO { NO } else { self.trait_named(p, i.trait_, i.line)? };
        if tr == NO {
            self.check_own(p, i, adt)?;
            self.add_methods(p, item, i, adt)?;
        } else {
            self.check_of_trait(p, i, tr, adt)?;
        }
        self.defs.impls.push(Impl { item: item, trait_: tr, adt: adt });
        Ok(())
    }

    // The struct or enum an `impl` is for. NO for any other type, and for
    // `impl[T] Trait for T`.
    fn adt(self, p: Program, i: ImplDef) -> Result[Word, Fault] {
        let Kind::TyPath(path) | Kind::TyGeneric(path, _) = p.tree.nodes[i.self_ty].kind else {
            return Ok(NO);
        };
        let params = p.tree.generics.row(i.generics.params);
        if p.tree.paths.before(path) == NO_PATH && params.any(fn(q) q.name == p.tree.paths.name(path)) {
            return Ok(NO);
        }
        Ok(match self.path(p, path, Want::Type, i.line)? {
            Def::Struct(t) | Def::Enum(t) => t,
            _ => NO,
        })
    }

    fn in_prelude(self, m: Word) -> bool { m >= self.prelude }

    // One of no trait goes with its type.
    fn check_own(self, p: Program, i: ImplDef, adt: Word) -> Result[(), Fault] {
        if i.unsafe_ { return only_sync(i.line); }
        let what = label(p, i.self_ty);
        if adt == NO {
            if !is_slice(p, i.self_ty) {
                return refuse(i.line, format("`{}` is not a struct or an enum, so it cannot have methods", what));
            }
            if self.in_prelude(self.here) { return Ok(()); }
            return refuse(i.line, String::of("a slice's methods are the prelude's: a program cannot add to them"));
        }
        let home = self.roots[self.defs.item_mod[adt]];
        if home == self.roots[self.here] { return Ok(()); }
        let place = if self.in_prelude(home) { String::of("the prelude") } else { self.module_name(p, home) };
        refuse(i.line, format("an impl belongs with its type: `{}` is declared in {}", what, place))
    }

    fn add_methods(
        inout self, p: Program, item: Word, i: ImplDef, adt: Word
    ) -> Result[(), Fault] {
        let methods = p.tree.lists.row(i.methods);
        for at in methods.indices() {
            let f = p.tree.fns[methods[at]];
            let name = p.names.text(f.name);
            if adt != NO && self.variant(p, adt, f.name).is_some() {
                return refuse(f.line, format(
                    "`{}` is a variant of `{}`, so no function can have that name", name, self.item_text(p, adt)
                ));
            }
            let d = Decl {
                def: Def::Method(item, at), public: f.public, imported: false, module: self.here, line: f.line,
            };
            let place = if adt == NO { SLICE } else { adt };
            let Some(old) = self.defs.methods.add(place, f.name, d) else { continue; };
            return refuse(f.line, if adt == NO {
                format("a slice already has `{}`", name)
            } else {
                format("`{}::{}` is already defined, on line {}", self.item_text(p, adt), name, old)
            });
        }
        Ok(())
    }

    fn check_of_trait(inout self, p: Program, i: ImplDef, tr: Word, adt: Word) -> Result[(), Fault] {
        let line = i.line;
        let name = p.tree.item_name(p.tree.items[tr]).unwrap().name;
        let what = label(p, i.self_ty);
        let trait_mod = self.defs.item_mod[tr];
        let sync = p.names.text(name).same("Sync");
        if self.in_prelude(trait_mod) {
            if sync { return self.check_sync(p, i, adt); }
            if name >= known::COPY && name <= known::ORDERS {
                let name = p.names.text(name);
                return refuse(line, format(
                    "`{}` is derived, not implemented: write `#[derive({})]` on the type", name, name
                ));
            }
        }
        if i.unsafe_ {
            if !sync { return only_sync(line); }
            return refuse(line, String::of("an `unsafe impl` is only for the prelude's `Sync`, and this `Sync` is the program's own trait"));
        }
        // The library is one module in several files.
        let here = fn(m: Word) m == self.here || self.in_prelude(m) && self.in_prelude(self.here);
        let type_mod = if adt == NO { NO } else { self.defs.item_mod[adt] };
        if !here(trait_mod) && (adt == NO || !here(type_mod)) {
            let of_type = if adt == NO { String::new() } else {
                format(", `{}` in {}", what, self.module_name(p, type_mod))
            };
            return refuse(line, format(
                "an impl belongs with its trait or its type: `{}` is declared in {}{}",
                p.names.text(name), self.module_name(p, trait_mod), of_type
            ));
        }
        self.check_gives(p, i, tr, what[..])
    }

    fn check_sync(self, p: Program, i: ImplDef, adt: Word) -> Result[(), Fault] {
        if !i.unsafe_ {
            return refuse(i.line, String::of("`Sync` is marked, not implemented: write `unsafe impl Sync for T {}`"));
        }
        if adt == NO {
            return refuse(i.line, String::of("`unsafe impl Sync` is for a struct or an enum"));
        }
        let home = self.defs.item_mod[adt];
        if home == self.here { return Ok(()); }
        refuse(i.line, format(
            "an `unsafe impl Sync` goes in the module that declares the type: `{}` is declared in {}",
            label(p, i.self_ty), self.module_name(p, home)
        ))
    }

    // It gives every method with no body and every associated type, and
    // nothing the trait does not name.
    fn check_gives(
        inout self, p: Program, i: ImplDef, tr: Word, what: [Tryte]
    ) -> Result[(), Fault] {
        let of = self.item_text(p, tr);
        let methods = p.tree.lists.row(i.methods);
        let types = p.tree.assoc_types.row(i.assoc_types);
        self.new_list();
        for f in methods { self.once(p, "method", p.tree.fns[f].name, p.tree.fns[f].line)?; }
        self.new_list();
        for t in types {
            self.check_ident(p, t.name, t.line)?;
            self.once(p, "associated type", t.name, t.line)?;
        }
        for f in methods {
            let f = p.tree.fns[f];
            if let Some(Def::TraitMethod(..)) = self.trait_item(p, tr, f.name) { continue; }
            return refuse(f.line, format("`{}` has no method `{}`", of, p.names.text(f.name)));
        }
        for t in types {
            if let Some(Def::AssocType(..)) = self.trait_item(p, tr, t.name) { continue; }
            return refuse(t.line, format("`{}` has no associated type `{}`", of, p.names.text(t.name)));
        }
        let Item::Trait(t) = p.tree.items[tr] else { return Ok(()); };
        for item in p.tree.trait_items.row(t.items) {
            let (name, given) = match item {
                TraitItem::Fn(f) => {
                    let f = p.tree.fns[f];
                    (f.name, f.body != NO || methods.any(fn(m) p.tree.fns[m].name == f.name))
                }
                TraitItem::Type(a) => (a.name, types.any(fn(t: AssocType) t.name == a.name)),
            };
            if given { continue; }
            return refuse(i.line, format(
                "the impl of `{}` for `{}` is missing `{}`", of, what, p.names.text(name)
            ));
        }
        Ok(())
    }
}

fn only_sync[T](line: Word) -> Result[T, Fault] {
    refuse(line, String::of("an `unsafe impl` is only for `Sync`: `unsafe impl Sync for T {}`"))
}
