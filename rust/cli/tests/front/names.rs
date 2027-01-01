//! What resolution finds of a program, as text, which
//! `tryst/compiler/bare/names.tst` writes of the Tryst's.
//!
//! An item is known by its place among all the program's, `mod`s and
//! `use`s too, which the Rust's numbers leave out.

use std::collections::HashMap;
use std::fmt::Write;

use detrytus_tryst::resolve::{Def, ItemId, LoadedModule, LocalId, Program};
use detrytus_tryst::syntax::{ExprId, FnBound, Item};

pub struct Places {
    /// Where each item is, and its module.
    items: Vec<(usize, usize)>,
}

impl Places {
    pub fn of(modules: &[LoadedModule]) -> Places {
        let all =
            modules.iter().enumerate().flat_map(|(m, l)| l.ast.items.iter().map(move |i| (m, i)));
        let items =
            all.enumerate().filter(|(_, (_, i))| !matches!(i, Item::Mod { .. } | Item::Use { .. }));
        Places { items: items.map(|(at, (m, _))| (at, m)).collect() }
    }
}

struct Writer<'a> {
    p: &'a Program,
    places: &'a Places,
    /// The number of each item's first type parameter.
    params: HashMap<ItemId, usize>,
}

fn or_none(n: Option<usize>) -> i64 {
    n.map_or(-1, |n| n as i64)
}

fn sorted<T>(map: &HashMap<ExprId, T>) -> Vec<(ExprId, &T)> {
    let mut all: Vec<_> = map.iter().map(|(k, v)| (*k, v)).collect();
    all.sort_by_key(|(k, _)| *k);
    all
}

impl Writer<'_> {
    fn item(&self, i: ItemId) -> usize {
        self.places.items[i.0].0
    }

    fn items(&self, list: &[ItemId]) -> String {
        list.iter().map(|i| format!(" {}", self.item(*i))).collect()
    }

    fn param(&self, d: Def) -> usize {
        let Def::TypeParam(i, at) = d else { panic!("{d:?} is no parameter") };
        self.params[&i] + at as usize
    }

    fn def(&self, d: Def) -> String {
        let i = |i| self.item(i);
        match d {
            Def::Fn(x) => format!("fn {}", i(x)),
            Def::Struct(x) => format!("struct {}", i(x)),
            Def::Enum(x) => format!("enum {}", i(x)),
            Def::Variant(x, v) => format!("variant {} {v}", i(x)),
            Def::Const(x) => format!("const {}", i(x)),
            Def::Static(x) => format!("static {}", i(x)),
            Def::Method(x, m) => format!("method {} {m}", i(x)),
            Def::Local(l) => format!("local {}", l.0),
            Def::Builtin("Trit::Neg") => "trit -1".into(),
            Def::Builtin("Trit::Zero") => "trit 0".into(),
            Def::Builtin("Trit::Pos") => "trit 1".into(),
            Def::Builtin(n) => format!("builtin {n}"),
            Def::Prim(p) => format!("prim {p:?}").replace("Bool", "bool"),
            Def::TypeParam(..) => format!("param {}", self.param(d)),
            Def::Trait(x) => format!("trait {}", i(x)),
            Def::AssocType(x, t) => format!("type {} {t}", i(x)),
            Def::TraitMethod(x, m) => format!("given {} {m}", i(x)),
            Def::SelfTy(x) => format!("Self {}", i(x)),
        }
    }
}

/// What the Tryst has in one list by node is two in the Rust.
fn nodes(p: &Program) -> HashMap<ExprId, Def> {
    let mut all = p.uses.clone();
    for (n, l) in &p.bindings {
        assert!(all.insert(*n, Def::Local(*l)).is_none(), "{n:?} is a name and a binding");
    }
    all
}

pub fn names(p: &Program, places: &Places) -> String {
    let mut params = HashMap::new();
    let mut count = 0;
    for i in (0..p.items.len()).map(ItemId) {
        params.insert(i, count);
        count += p.type_params.get(&i).map_or(0, Vec::len);
    }
    let w = Writer { p, places, params };
    let mut out = String::new();
    for (n, d) in sorted(&nodes(p)) {
        writeln!(out, "{} {}", n.0, w.def(*d)).unwrap();
    }
    for (n, d) in sorted(&p.assoc_of) {
        writeln!(out, "of {} {}", n.0, w.def(*d)).unwrap();
    }
    for l in &p.locals {
        writeln!(out, "{} {} {}", l.name, l.line, l.guard).unwrap();
    }
    for (n, (LocalId(first), LocalId(end))) in sorted(&p.closure_locals) {
        writeln!(out, "closure {} {first} {end}", n.0).unwrap();
    }
    for (n, pairs) in sorted(&p.guard_names) {
        let pairs: String = pairs.iter().map(|(of, l)| format!(" {} {}", of.0, l.0)).collect();
        writeln!(out, "guard {}{pairs}", n.0).unwrap();
    }
    w.impls(&mut out);
    w.bounds(&mut out);
    let modules: String = w.places.items.iter().map(|(_, m)| format!(" {m}")).collect();
    writeln!(out, "modules{modules}").unwrap();
    out
}

impl Writer<'_> {
    fn impls(&self, out: &mut String) {
        for i in &self.p.impls {
            let adt = self.p.impl_type.get(&i.item).copied();
            let [of, adt] = [i.trait_, adt].map(|i| or_none(i.map(|i| self.item(i))));
            writeln!(out, "impl {} {of} {adt}", self.item(i.item)).unwrap();
            let own = self.p.type_params.get(&i.item).map_or(&[][..], |l| l);
            assert!(i.generics.iter().eq(own.iter().filter(|g| g.method.is_none())));
        }
        for (i, m) in self.p.items.iter().enumerate() {
            let (i, Item::Impl(x)) = (ItemId(i), &m.1) else { continue };
            if x.trait_.is_some() {
                continue;
            }
            for f in &x.methods {
                let found = match self.p.impl_type.get(&i) {
                    Some(t) => self.p.method(*t, &f.name),
                    None => self.p.slice_method(&f.name),
                };
                writeln!(out, "{} {}", f.name, self.def(found.unwrap())).unwrap();
            }
        }
    }

    fn bounds(&self, out: &mut String) {
        for i in (0..self.p.items.len()).map(ItemId) {
            for g in self.p.type_params.get(&i).into_iter().flatten() {
                let (method, bounds) = (or_none(g.method), self.items(&g.bounds));
                writeln!(out, "{} {} {} {method}:{bounds}", g.name, g.line, self.item(i)).unwrap();
            }
        }
        for b in &self.p.where_bounds {
            let (method, bounds) = (or_none(b.method), self.items(&b.bounds));
            writeln!(out, "where {} {} {method}:{bounds}", self.item(b.owner), b.ty.0).unwrap();
        }
        for b in &self.p.fn_bounds {
            let FnBound { params, ret, .. } = &b.bound;
            let ret = or_none(ret.as_ref().map(|t| t.id.0 as usize));
            let params: String = params.iter().map(|(_, t)| format!(" {}", t.id.0)).collect();
            let (owner, method) = (self.item(b.owner), or_none(b.method));
            writeln!(out, "Fn {owner} {method} {} {ret}:{params}", self.param(b.param)).unwrap();
        }
    }
}
