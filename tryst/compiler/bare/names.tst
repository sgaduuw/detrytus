// What resolution found of a program, as rust/cli/tests/front/names.rs
// writes the Rust's.

use front::defs::Def;
use front::defs::Defs;
use front::load::Program;
use front::syntax::Item;
use front::syntax::NO;

fn def(p: Program, d: Def, inout out: String) {
    match d {
        Def::No | Def::Module(_) => out.append("nothing"),
        Def::Fn(i) => write(inout out, "fn {}", i),
        Def::Struct(i) => write(inout out, "struct {}", i),
        Def::Enum(i) => write(inout out, "enum {}", i),
        Def::Variant(i, v) => write(inout out, "variant {} {}", i, v),
        Def::Const(i) => write(inout out, "const {}", i),
        Def::Static(i) => write(inout out, "static {}", i),
        Def::Method(i, m) => write(inout out, "method {} {}", i, m),
        Def::Local(l) => write(inout out, "local {}", l),
        Def::Builtin(n) => write(inout out, "builtin {}", p.names.text(n)),
        Def::Trit(t) => write(inout out, "trit {}", t as Word),
        Def::Prim(n) => write(inout out, "prim {}", p.names.text(n)),
        Def::TypeParam(i) => write(inout out, "param {}", i),
        Def::Trait(i) => write(inout out, "trait {}", i),
        Def::AssocType(i, t) => write(inout out, "type {} {}", i, t),
        Def::TraitMethod(i, m) => write(inout out, "given {} {}", i, m),
        Def::SelfType(i) => write(inout out, "Self {}", i),
    }
    out.append("\n");
}

fn list(list: [Word], inout out: String) {
    for x in list { write(inout out, " {}", x); }
    out.append("\n");
}

pub fn names(p: Program, d: Defs, inout out: String) {
    for n in d.nodes[..].indices() {
        if d.nodes[n] == Def::No { continue; }
        write(inout out, "{} ", n);
        def(p, d.nodes[n], inout out);
    }
    for i in d.assoc_of.keys().indices() {
        write(inout out, "of {} ", d.assoc_of.keys()[i]);
        def(p, d.assoc_of.values()[i], inout out);
    }
    for l in d.locals[..] { write(inout out, "{} {} {}\n", p.names.text(l.name), l.line, l.of != NO); }
    for i in d.closures.keys().indices() {
        let s = d.closures.values()[i];
        write(inout out, "closure {} {} {}\n", d.closures.keys()[i], s.first, s.end);
    }
    for i in d.guards.keys().indices() {
        let s = d.guards.values()[i];
        write(inout out, "guard {}", d.guards.keys()[i]);
        for l in s.first..s.end { write(inout out, " {} {}", d.locals[l].of, l); }
        out.append("\n");
    }
    for i in d.impls[..] { write(inout out, "impl {} {} {}\n", i.item, i.trait_, i.adt); }
    for i in d.impls[..] {
        let Item::Impl(x) = p.tree.items[i.item] else { continue; };
        if i.trait_ != NO { continue; }
        for f in p.tree.lists.row(x.methods) {
            let name = p.tree.fns[f].name;
            write(inout out, "{} ", p.names.text(name));
            def(p, d.methods.find(i.adt, name).unwrap().def, inout out);
        }
    }
    for q in d.params[..] {
        write(inout out, "{} {} {} {}:", p.names.text(q.name), q.line, q.owner, q.method);
        list(d.traits.row(q.bounds), inout out);
    }
    for w in d.where_bounds[..] {
        write(inout out, "where {} {} {}:", w.owner, w.ty, w.method);
        list(d.traits.row(w.bounds), inout out);
    }
    for b in d.fn_bounds[..] {
        write(inout out, "Fn {} {} {} {}:", b.owner, b.method, b.param, b.bound.ret);
        for t in p.tree.bound_params.row(b.bound.params) { write(inout out, " {}", t.ty); }
        out.append("\n");
    }
    out.append("modules");
    for i in d.item_mod[..].indices() {
        if let Item::Mod(..) | Item::Use(..) = p.tree.items[i] { continue; }
        write(inout out, " {}", d.item_mod[i]);
    }
    out.append("\n");
}
