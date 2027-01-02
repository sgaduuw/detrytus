// The types a program writes (check.rs, `ty`).

use checker::Checker;
use checker::Later;
use front::defs::Def;
use front::fault::Fault;
use front::fault::refuse;
use front::known;
use front::load::Program;
use front::rows::EMPTY;
use front::syntax::Item;
use front::syntax::Kind;
use front::syntax::NO;
use table::BOOL;
use table::Type;
use table::UNIT;

impl Checker {
    // The type at node `n`; recorded.
    pub fn ty(inout self, p: Program, n: Word) -> Result[Word, Fault] {
        let line = p.tree.nodes[n].line;
        let t = match p.tree.nodes[n].kind {
            Kind::TyPath(path) => self.named(p, n, path, line)?,
            Kind::TyGeneric(path, args) => {
                let list = self.ty_list(p, args)?;
                let item = adt_of(self.defs.nodes[n]);
                self.type_args(p, item, path, list, line)?;
                self.meets_bounds(p, item, list, line)?;
                let ty = self.types.id(Type::Adt(item, list));
                let held = self.on_heap(ty);
                if held != NO { self.no_collected_borrow(p, held, line)?; }
                ty
            }
            Kind::TyTuple(list) => {
                let mut types: Vec[Word] = Vec::new();
                for e in p.tree.lists.row(list) {
                    let ty = self.ty(p, e)?;
                    self.no_borrow(p, ty, "a tuple element", p.tree.nodes[e].line)?;
                    types.push(ty);
                }
                let list = self.types.list_id(types[..]);
                self.types.id(Type::Tuple(list))
            }
            Kind::TyArray(elem, len) => {
                let e = self.ty(p, elem)?;
                self.no_slice(e, "an array's element", line)?;
                self.no_collected_borrow(p, e, line)?;
                let n = self.length(p, len)?;
                let ty = self.types.id(Type::Array(e, n));
                self.sized(p, ty, line)?;
                ty
            }
            Kind::TySlice(elem) => {
                let e = self.ty(p, elem)?;
                self.no_slice(e, "a slice's element", line)?;
                self.types.id(Type::Slice(e))
            }
            Kind::TyPtr(mutable, to) => {
                let to = self.ty(p, to)?;
                if let Type::Slice(_) = self.types.of(to) {
                    return refuse(line, String::of("a pointer to a slice is not supported yet"));
                }
                self.types.id(Type::Ptr(mutable, to))
            }
            _ => UNIT,
        };
        self.of[n] = t;
        Ok(t)
    }

    fn ty_list(inout self, p: Program, list: Word) -> Result[Word, Fault] {
        let mut types: Vec[Word] = Vec::new();
        for n in p.tree.lists.row(list) { types.push(self.ty(p, n)?); }
        Ok(self.types.list_id(types[..]))
    }

    fn named(inout self, p: Program, n: Word, path: Word, line: Word) -> Result[Word, Fault] {
        let def = self.defs.nodes[n];
        Ok(match def {
            Def::Prim(name) => BOOL + name - known::BOOL,
            Def::AssocType(tr, i) => {
                let of = self.defs.assoc_of.values()[self.defs.assoc_of.find(n).unwrap()];
                let of = self.parameter(p, of, line)?;
                let ty = self.types.id(Type::Assoc(of, tr, i));
                self.normalize(p, ty)
            }
            Def::Struct(item) | Def::Enum(item) => {
                self.type_args(p, item, path, EMPTY, line)?;
                self.types.id(Type::Adt(item, EMPTY))
            }
            def => self.parameter(p, def, line)?,
        })
    }

    // A type parameter, or `Self`: an `impl`'s type, or the parameter a
    // trait has for the type it is for, after its methods' own.
    fn parameter(inout self, p: Program, def: Def, line: Word) -> Result[Word, Fault] {
        match def {
            Def::TypeParam(i) => {
                let owner = self.defs.params[i].owner;
                Ok(self.types.id(Type::Param(owner, i - self.params[owner].first)))
            }
            Def::SelfType(item) => {
                if let Item::Trait(_) = p.tree.items[item] {
                    return Ok(self.types.id(Type::Param(item, self.count(item))));
                }
                // None yet only while that type itself is read.
                if self.impl_self[item] != NO { return Ok(self.impl_self[item]); }
                refuse(line, String::of("`Self` cannot be part of the type its `impl` is for"))
            }
            _ => panic("not a type"),
        }
    }

    // Refuses a list of arguments to a struct or enum unless there is one
    // for each of its parameters, and a borrow among them.
    fn type_args(self, p: Program, item: Word, path: Word, list: Word, line: Word) -> Result[(), Fault] {
        let (want, got) = (self.count(item), self.types.list(list).len());
        if want != got {
            let shown = p.tree.paths.text(p.names, path);
            let hint = if got == 0 { format(": write `{}[..]`", shown) } else { format(", but {} are given", got) };
            return refuse(line, format("`{}` takes {}{}", shown, plural(want, "type argument"), hint));
        }
        for ty in self.types.list(list) { self.no_borrow(p, ty, "a type argument", line)?; }
        Ok(())
    }

    // A slice appears only as a parameter, a `let`-bound local and a string
    // literal's type (section 3).
    pub fn no_slice(self, ty: Word, what: [Tryte], line: Word) -> Result[(), Fault] {
        if let Type::Slice(_) = self.types.of(ty) {
            return refuse(line, format("a slice cannot be {}", what));
        }
        Ok(())
    }

    // A slice is a borrow, which no value stores (section 13).
    pub fn no_borrow(self, p: Program, ty: Word, what: [Tryte], line: Word) -> Result[(), Fault] {
        if let Type::Slice(_) = self.types.of(ty) {
            return refuse(line, format("a borrow cannot be {}: `{}` is a slice", what, self.show(p, ty)));
        }
        Ok(())
    }

    // Refuses a type larger than a word can count, once sizes can be known.
    pub fn sized(inout self, p: Program, ty: Word, line: Word) -> Result[(), Fault] {
        if self.ready { return self.fits_memory(p, ty, line); }
        self.to_size.push(Later { ty: ty, at: self.here, line: line });
        Ok(())
    }

    // Refuses an element that holds a borrow: a collection never holds one
    // (section 26).
    fn no_collected_borrow(inout self, p: Program, ty: Word, line: Word) -> Result[(), Fault] {
        if self.ready { return self.collects_no_borrow(p, ty, line); }
        self.to_collect.push(Later { ty: ty, at: self.here, line: line });
        Ok(())
    }

    pub fn collects_no_borrow(inout self, p: Program, ty: Word, line: Word) -> Result[(), Fault] {
        if !self.holds_borrow(p, ty) { return Ok(()); }
        refuse(line, format("`{}` holds a borrow, so it cannot go into a collection", self.show(p, ty)))
    }
}

fn adt_of(def: Def) -> Word {
    match def {
        Def::Struct(item) | Def::Enum(item) => item,
        _ => panic("only a struct or an enum takes type arguments"),
    }
}

pub fn plural(n: Word, what: [Tryte]) -> String {
    format("{} {}{}", n, what, if n == 1 { "" } else { "s" })
}
