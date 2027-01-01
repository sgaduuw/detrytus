// What a path stands for (in resolve.rs from `module_name` to `builtin`).

use defs::Def;
use fault::Fault;
use fault::missing_name;
use fault::refuse;
use known;
use known::TRIT;
use load::Program;
use paths::NO_PATH;
use resolve::Resolver;
use syntax::Item;
use syntax::NO;
use syntax::TraitItem;

// A module's two namespaces. A variant that a `use` names is in both.
pub const TYPES: Word = 0;
pub const VALUES: Word = 1;

// What a path must stand for where it is written.
#[derive(Copy, Clone, Eq)]
pub enum Want {
    Value,
    Type,
    Adt,            // a struct or a variant: before a `{`
    Variant,        // before a `(` in a pattern
    UnitPattern,    // a pattern that is a path alone: a variant or a Trit
    Trait,
}

impl Want {
    fn types(self) -> bool { self == Want::Type || self == Want::Trait || self == Want::Adt }

    fn values(self) -> bool { self != Want::Type && self != Want::Trait }

    fn is(self, def: Def) -> bool {
        match def {
            Def::Struct(_) => self == Want::Type || self == Want::Adt,
            Def::Enum(_) | Def::Prim(_) => self == Want::Type,
            Def::Trait(_) => self == Want::Trait,
            Def::Variant(..) => self.values(),
            Def::Trit(_) => self == Want::Value || self == Want::UnitPattern,
            _ => self == Want::Value,
        }
    }

    fn text(self) -> String {
        String::of(match self {
            Want::Value => "a value",
            Want::Type => "a type",
            Want::Adt => "a struct or an enum variant",
            Want::Variant => "an enum variant",
            Want::UnitPattern => "an enum variant or a Trit value",
            Want::Trait => "a trait",
        })
    }
}

impl Resolver {
    pub fn module_name(self, p: Program, m: Word) -> String {
        let path = p.modules[m].path;
        if path == NO_PATH { return String::of("the root module"); }
        let text = p.tree.paths.text(p.names, path);
        let root = self.roots[m];
        if root == 0 || root > self.crates { return format("module `{}`", text); }
        let name = p.names.text(p.tree.paths.name(p.modules[root].path));
        if m == root { format("crate `{}`", name) }
        else { format("module `{}` of crate `{}`", text[name.len() + 2..], name) }
    }

    pub fn crate_root(self, p: Program, name: Word) -> Option[Word] {
        for c in 1..self.crates + 1 {
            if p.tree.paths.name(p.modules[c].path) == name { return Some(c); }
        }
        None
    }

    // Whether what module `m` has can be used here: if it is not `pub`, in
    // `m` and the modules inside it.
    fn visible(self, p: Program, public: bool, m: Word) -> bool {
        if public { return true; }
        let of = p.modules[m].path;
        let mut at = p.modules[self.here].path;
        while at != of {
            if at == NO_PATH { return false; }
            at = p.tree.paths.before(at);
        }
        true
    }

    fn private[T](self, p: Program, path: Word, m: Word, line: Word) -> Result[T, Fault] {
        let what = p.tree.paths.text(p.names, path);
        refuse(line, format("`{}` is private to {}", what, self.module_name(p, m)))
    }

    pub fn none_in[T](self, p: Program, m: Word, path: Word, line: Word) -> Result[T, Fault] {
        let name = p.names.text(p.tree.paths.name(path));
        let what = p.tree.paths.text(p.names, path);
        refuse(line, format("`{}`: there is no `{}` in {}", what, name, self.module_name(p, m)))
    }

    // The last name of `path` in module `m`, as a path through that module
    // reaches it: not what a `use` brings in.
    pub fn in_module(
        self, p: Program, m: Word, space: Word, path: Word, line: Word
    ) -> Result[Option[Def], Fault] {
        match self.names.find(m * 2 + space, p.tree.paths.name(path)) {
            Some(d) if !d.imported => {
                if self.visible(p, d.public, d.module) { Ok(Some(d.def)) }
                else { self.private(p, path, d.module, line) }
            }
            _ => Ok(None),
        }
    }

    // A name with no path before it: this module's, then what is built in,
    // then the prelude's, and last a crate's, so that naming a crate never
    // changes what a program's names mean.
    fn head_in(self, p: Program, name: Word, space: Word) -> Option[Def] {
        if let Some(d) = self.names.find(self.here * 2 + space, name) { return Some(d.def); }
        if known::is_built_in(name) && known::is_prim(name) == (space == TYPES) {
            return Some(if space == TYPES { Def::Prim(name) } else { Def::Builtin(name) });
        }
        for m in self.prelude..p.modules.len() {
            if let Some(d) = self.names.find(m * 2 + space, name) {
                // What is not `pub` there is the prelude's alone.
                if d.public || d.imported || self.here >= self.prelude { return Some(d.def); }
            }
        }
        if space == VALUES { return None; }
        self.crate_root(p, name).map(fn(c) Def::Module(c))
    }

    pub fn head(self, p: Program, name: Word, types: bool, values: bool) -> Option[Def] {
        if types {
            if name == known::SELF_TYPE && self.within.adt != NO {
                let t = self.within.adt;
                return Some(if let Item::Enum(_) = p.tree.items[t] { Def::Enum(t) } else { Def::Struct(t) });
            }
            if let Some(def) = self.head_in(p, name, TYPES) { return Some(def); }
        }
        if values { self.head_in(p, name, VALUES) } else { None }
    }

    // Which variant of `ty` has this name: none has if it is a struct.
    pub fn variant(self, p: Program, ty: Word, name: Word) -> Option[Word] {
        let Item::Enum(e) = p.tree.items[ty] else { return None; };
        p.tree.variants.row(e.parts).position(fn(v) v.name == name)
    }

    pub fn item_text(self, p: Program, item: Word) -> [Tryte] from p {
        p.names.text(p.tree.item_name(p.tree.items[item]).unwrap().name)
    }

    // The variant or function of a struct or enum.
    fn member(self, p: Program, ty: Word, path: Word, line: Word) -> Result[Def, Fault] {
        let name = p.tree.paths.name(path);
        if let Some(v) = self.variant(p, ty, name) { return Ok(Def::Variant(ty, v)); }
        match self.defs.methods.find(ty, name) {
            Some(d) if self.visible(p, d.public, d.module) => Ok(d.def),
            Some(d) => self.private(p, path, d.module, line),
            None => {
                let name = p.names.text(name);
                let hint = String::of(if name.same("drop") { ": to drop `x` now, write `drop(x)`" } else { "" });
                refuse(line, format("`{}` has no variant or function `{}`{}", self.item_text(p, ty), name, hint))
            }
        }
    }

    // A trait's item of this name: an AssocType or a TraitMethod.
    pub fn trait_item(self, p: Program, tr: Word, name: Word) -> Option[Def] {
        let Item::Trait(t) = p.tree.items[tr] else { return None; };
        let items = p.tree.trait_items.row(t.items);
        for i in items.indices() {
            match items[i] {
                TraitItem::Fn(f) if p.tree.fns[f].name == name => return Some(Def::TraitMethod(tr, i)),
                TraitItem::Type(a) if a.name == name => return Some(Def::AssocType(tr, i)),
                _ => {}
            }
        }
        None
    }

    fn trait_fn(self, p: Program, tr: Word, path: Word, line: Word) -> Result[Def, Fault] {
        let name = p.tree.paths.name(path);
        match self.trait_item(p, tr, name) {
            Some(Def::TraitMethod(t, i)) => Ok(Def::TraitMethod(t, i)),
            Some(_) => refuse(line, format(
                "`{}` is an associated type, not a function", p.tree.paths.text(p.names, path)
            )),
            None => refuse(line, format(
                "`{}` has no function `{}`", self.item_text(p, tr), p.names.text(name)
            )),
        }
    }

    // The last of these locals that has this name.
    pub fn local(self, list: [Word], name: Word) -> Option[Word] {
        list.rposition(fn(l) self.defs.locals[l].name == name).map(fn(i) list[i])
    }

    fn is_not[T](self, p: Program, path: Word, want: Want, line: Word) -> Result[T, Fault] {
        refuse(line, format("`{}` is not {}", p.tree.paths.text(p.names, path), want.text()))
    }

    // What `path` stands for, which must be what `want` says.
    pub fn path(self, p: Program, path: Word, want: Want, line: Word) -> Result[Def, Fault] {
        let count = p.tree.paths.len(path);
        let head = p.tree.paths.name(p.tree.paths.first(path, 1));
        if count == 1 && want == Want::Value {
            if let Some(l) = self.local(self.scopes[..], head) {
                if self.in_const { return refuse(line, String::of("an array length must be a constant")); }
                return Ok(Def::Local(l));
            }
            if head == known::SELF {
                return refuse(line, String::of("`self` is only available inside a method"));
            }
        }
        if head == known::BUILTIN { return self.builtin(p, path, want, line); }
        let alone = count == 1;
        let Some(first) = self.head(p, head, !alone || want.types(), alone && want.values()) else {
            return self.unknown(p, head, line);
        };
        let mut at = first;
        for i in 2..count + 1 {
            let so_far = p.tree.paths.first(path, i);
            at = self.step(p, at, so_far, i == count, want, line)?;
        }
        if let Def::Module(_) = at {
            let what = p.tree.paths.text(p.names, path);
            return refuse(line, format("`{}` is a module, not {}", what, want.text()));
        }
        if want.is(at) { Ok(at) } else { self.is_not(p, path, want, line) }
    }

    fn unknown[T](self, p: Program, name: Word, line: Word) -> Result[T, Fault] {
        if name == known::SELF_TYPE { return self_outside(line); }
        let text = p.names.text(name);
        refuse(line, missing_name(text).unwrap_or_else(fn() format("unknown name `{}`", text)))
    }

    // From `at`, which all but the last name of `path` stand for, to what
    // that one does.
    fn step(
        self, p: Program, at: Def, path: Word, last: bool, want: Want, line: Word
    ) -> Result[Def, Fault] {
        let what = String::of(match at {
            Def::Module(m) => {
                if !last || want.types() {
                    if let Some(def) = self.in_module(p, m, TYPES, path, line)? { return Ok(def); }
                }
                if last && want.values() {
                    if let Some(def) = self.in_module(p, m, VALUES, path, line)? { return Ok(def); }
                }
                return self.none_in(p, m, path, line);
            }
            Def::Struct(t) | Def::Enum(t) => return self.member(p, t, path, line),
            Def::Trait(t) => return self.trait_fn(p, t, path, line),
            Def::Prim(TRIT) => {
                let name = p.names.text(p.tree.paths.name(path));
                if name.same("Neg") { return Ok(Def::Trit(Trit::Neg)); }
                if name.same("Zero") { return Ok(Def::Trit(Trit::Zero)); }
                if name.same("Pos") { return Ok(Def::Trit(Trit::Pos)); }
                return refuse(line, format(
                    "`{}`: a Trit is Trit::Neg, Trit::Zero or Trit::Pos", p.tree.paths.text(p.names, path)
                ));
            }
            Def::Prim(_) => "has no associated items",
            _ => "is not a module or a type",
        });
        let before = p.tree.paths.text(p.names, p.tree.paths.before(path));
        refuse(line, format("`{}` {}, so `{}` is not a path", before, what, p.tree.paths.text(p.names, path)))
    }

    fn builtin(self, p: Program, path: Word, want: Want, line: Word) -> Result[Def, Fault] {
        if want != Want::Value || p.tree.paths.len(path) != 2 { return self.is_not(p, path, want, line); }
        let name = p.tree.paths.name(path);
        if known::is_builtin(name) { return Ok(Def::Builtin(name)); }
        refuse(line, format("unknown builtin `{}`", p.tree.paths.text(p.names, path)))
    }
}

pub fn self_outside[T](line: Word) -> Result[T, Fault] {
    refuse(line, String::of("`Self` is only available inside a trait or an impl"))
}
