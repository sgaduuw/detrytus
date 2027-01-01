// Name resolution (resolve.rs, docs/tryst.md sections 2 and 6): what every
// name in every expression, type and pattern stands for. First every
// module gets its names, then what its `use`s bring in; then each `impl`
// is put to its type, and last every signature and body is walked.

use defs::Decl;
use defs::Def;
use defs::Defs;
use defs::Impl;
use defs::Table;
use fault::Error;
use fault::Fault;
use fault::another_crate;
use fault::prelude_unnamed;
use fault::refuse;
use known;
use load::Program;
use lookup::TYPES;
use lookup::VALUES;
use paths::NO_PATH;
use syntax::Item;
use syntax::NO;
use syntax::Parts;
use syntax::TraitItem;
use syntax::TypeDef;

#[derive(Copy, Clone)]
pub struct Named { pub name: Word, pub local: Word }

#[derive(Copy, Clone)]
pub struct Bound { pub param: Word, pub trait_: Word }

pub struct Resolver {
    pub defs: Defs,
    pub names: Table,           // by module and namespace (lookup.tst)
    pub roots: Vec[Word],       // the module each one's `use` paths start at
    pub crates: Word,           // how many: their roots come after the root
    pub prelude: Word,          // the first of its files, which are the last
    pub here: Word,             // the module being walked
    pub scopes: Vec[Named],     // the locals in scope, innermost last
    pub in_const: bool,         // in an array's length: no local may be read
    pub params: Vec[Word],      // the type parameters in scope, and their traits
    pub bounds: Vec[Bound],
    // The `impl` whose types and methods these are. A trait is as one of
    // itself.
    pub within: Impl,
    pub next_impl: Word,
    seen: Vec[Word],            // by name: the last list that had it
    list: Word,
}

// Outside them all.
pub fn no_impl() -> Impl { Impl { item: NO, trait_: NO, adt: NO } }

pub fn resolve(p: Program) -> Result[Defs, Error] {
    let mut r = Resolver::new(p);
    let Err(Fault { line, message }) = r.all(p) else { return Ok(r.defs); };
    let file = String::of(p.names.text(p.modules[r.here].file));
    Err(Error { file: file, line: line, message: message })
}

impl Resolver {
    fn new(p: Program) -> Resolver {
        let mut r = Resolver {
            defs: Defs::new(),
            names: Table::new(),
            roots: Vec::new(),
            crates: 0,
            prelude: p.modules.len(),
            here: 0,
            scopes: Vec::new(),
            in_const: false,
            params: Vec::new(),
            bounds: Vec::new(),
            within: no_impl(),
            next_impl: 0,
            seen: Vec::new(),
            list: 0,
        };
        for m in p.modules[..].indices() {
            let module = p.modules[m];
            let root = if module.parent != NO {
                r.roots[module.parent]
            } else if m == 0 {
                0
            } else if p.tree.paths.name(module.path) == known::PRELUDE {
                if m < r.prelude { r.prelude = m; }
                r.prelude
            } else {
                r.crates += 1;
                m
            };
            r.roots.push(root);
        }
        // It never grows, so no more than this is taken.
        r.defs.nodes.try_reserve(p.tree.nodes.len());
        for _ in p.tree.nodes[..].indices() { r.defs.nodes.push(Def::No); }
        for _ in 0..p.names.len() { r.seen.push(0); }
        r
    }

    fn all(inout self, p: Program) -> Result[(), Fault] {
        self.declare(p)?;
        for m in p.modules[..].indices() {
            self.here = m;
            for i in p.modules[m].first..p.modules[m].end {
                if let Item::Use(path, line) = p.tree.items[i] { self.import(p, path, line)?; }
            }
        }
        for i in p.tree.items[..].indices() {
            self.here = self.defs.item_mod[i];
            if let Item::Impl(x) = p.tree.items[i] { self.collect_impl(p, i, x)?; }
        }
        for i in p.tree.items[..].indices() {
            self.here = self.defs.item_mod[i];
            self.item(p, i)?;
        }
        self.check_symbols(p)
    }

    // A root item's name is its assembly symbol, so no name may be a
    // register's.
    pub fn check_ident(self, p: Program, name: Word, line: Word) -> Result[(), Fault] {
        if !known::is_register(name) { return Ok(()); }
        refuse(line, format("`{}` is a register name, so it cannot name anything", p.names.text(name)))
    }

    // Starts a list in which each name is to be declared once.
    pub fn new_list(inout self) { self.list += 1; }

    pub fn once(
        inout self, p: Program, what: [Tryte], name: Word, line: Word
    ) -> Result[(), Fault] {
        if self.seen[name] == self.list {
            return refuse(line, format("{} `{}` is declared twice", what, p.names.text(name)));
        }
        self.seen[name] = self.list;
        Ok(())
    }

    fn fields(inout self, p: Program, fields: Word) -> Result[(), Fault] {
        self.new_list();
        for f in p.tree.fields.row(fields) {
            self.check_ident(p, f.name, f.line)?;
            self.once(p, "field", f.name, f.line)?;
        }
        Ok(())
    }

    fn variants(inout self, p: Program, e: TypeDef) -> Result[(), Fault] {
        self.new_list();
        for v in p.tree.variants.row(e.parts) {
            self.check_ident(p, v.name, v.line)?;
            self.once(p, "variant", v.name, v.line)?;
        }
        for v in p.tree.variants.row(e.parts) {
            if let Parts::Struct(fields) = v.parts { self.fields(p, fields)?; }
        }
        Ok(())
    }

    // A method's symbol is under its type's, never its name alone, so it
    // may have a register's name.
    fn trait_items(inout self, p: Program, items: Word) -> Result[(), Fault] {
        self.new_list();
        for i in p.tree.trait_items.row(items) {
            match i {
                TraitItem::Fn(f) => {
                    let f = p.tree.fns[f];
                    self.once(p, "method", f.name, f.line)?;
                }
                TraitItem::Type(t) => {
                    self.check_ident(p, t.name, t.line)?;
                    self.once(p, "associated type", t.name, t.line)?;
                }
            }
        }
        Ok(())
    }

    fn declare(inout self, p: Program) -> Result[(), Fault] {
        // The loader met the `mod`s in this same order.
        let mut child = self.crates;
        for m in p.modules[..].indices() {
            self.here = m;
            for i in p.modules[m].first..p.modules[m].end {
                self.defs.item_mod.push(m);
                let item = p.tree.items[i];
                let def = match item {
                    Item::Mod(..) => { child += 1; Def::Module(child) }
                    Item::Use(..) | Item::Impl(_) => continue,
                    Item::Trait(t) => { self.trait_items(p, t.items)?; Def::Trait(i) }
                    Item::Fn(_) | Item::Extern(_) => Def::Fn(i),
                    Item::Struct(s) => { self.fields(p, s.parts)?; Def::Struct(i) }
                    Item::Enum(e) => { self.variants(p, e)?; Def::Enum(i) }
                    Item::Const(_) => Def::Const(i),
                    Item::Static(_) => Def::Static(i),
                };
                let Some(n) = p.tree.item_name(item) else { continue; };
                self.check_item_name(p, n.name, def, n.line)?;
                let d = Decl { def: def, public: n.public, imported: false, module: m, line: n.line };
                self.add_name(p, namespace(def), n.name, d)?;
            }
        }
        Ok(())
    }

    fn check_item_name(self, p: Program, name: Word, def: Def, line: Word) -> Result[(), Fault] {
        self.check_ident(p, name, line)?;
        if name == known::BUILTIN {
            return refuse(line, String::of("`builtin` names the builtins and may not name an item or a module"));
        }
        let taken = match def {
            Def::Fn(_) => known::is_built_in(name) && !known::is_prim(name) && !known::is_form(name),
            _ => known::is_prim(name) && namespace(def) == TYPES,
        };
        if !taken { return Ok(()); }
        refuse(line, format("`{}` is a built-in name and may not be redeclared", p.names.text(name)))
    }

    fn add_name(
        inout self, p: Program, space: Word, name: Word, d: Decl
    ) -> Result[(), Fault] {
        match self.names.add(self.here * 2 + space, name, d) {
            None => Ok(()),
            Some(old) => refuse(d.line, format(
                "`{}` is already declared in this module, on line {}", p.names.text(name), old
            )),
        }
    }

    // A `use`: a path from the root of its crate to a declared name, or to
    // a variant. Only declared names are reached, so `use`s do not depend
    // on each other.
    fn import(inout self, p: Program, path: Word, line: Word) -> Result[(), Fault] {
        let start = self.roots[self.here];
        let only = fn(path: Word, what: [Tryte]) {
            format("cannot import `{}`: only {}", p.tree.paths.text(p.names, path), what)
        };
        let mut at = Def::Module(start);
        for i in 1..p.tree.paths.len(path) {
            let so_far = p.tree.paths.first(path, i);
            let name = p.tree.paths.name(so_far);
            let Def::Module(m) = at else {
                return refuse(line, only(so_far, "items of modules can be imported"));
            };
            at = match self.in_module(p, m, TYPES, so_far, line)? {
                Some(def) => def,
                None if i > 1 => return self.none_in(p, m, so_far, line),
                None if name == known::PRELUDE => return refuse(line, prelude_unnamed()),
                None => match self.crate_root(p, name) {
                    Some(root) => Def::Module(root),
                    None => {
                        let place = format("in {}", self.module_name(p, start));
                        return refuse(line, another_crate(p.names.text(name), place[..]));
                    }
                },
            };
        }
        let name = p.tree.paths.name(path);
        let mut found = Def::No;
        let mut value = Def::No;
        match at {
            Def::Module(m) => {
                // A private name in one namespace does not hide another in
                // the other.
                let a = self.in_module(p, m, TYPES, path, line);
                let b = self.in_module(p, m, VALUES, path, line);
                if let Ok(Some(def)) = a { found = def; }
                if let Ok(Some(def)) = b { value = def; }
                if found == Def::No && value == Def::No {
                    a?;
                    b?;
                    return self.none_in(p, m, path, line);
                }
            }
            Def::Enum(e) => {
                let Some(v) = self.variant(p, e, name) else {
                    return refuse(line, only(path, "a variant of an enum can be imported from it"));
                };
                found = Def::Variant(e, v);
                value = found;
            }
            _ => return refuse(line, only(path, "items of modules can be imported")),
        }
        for space in TYPES..VALUES + 1 {
            let def = if space == TYPES { found } else { value };
            if def == Def::No { continue; }
            let d = Decl { def: def, public: false, imported: true, module: self.here, line: line };
            self.add_name(p, space, name, d)?;
        }
        Ok(())
    }
}

fn namespace(def: Def) -> Word {
    match def {
        Def::Module(_) | Def::Struct(_) | Def::Enum(_) | Def::Trait(_) => TYPES,
        _ => VALUES,
    }
}
