// What the checker finds of a program, as rust/cli/tests/front/types.rs
// writes the Rust's: of each item its types, and then the type of each
// node that has one.

use check::checker::Checker;
use check::consts::Const;
use front::known;
use front::load::Program;
use front::syntax::Item;
use front::syntax::NO;

// A struct or an enum: what each variant holds, what it derives, what each
// trait lacks in it, its size, and whether it holds a borrow.
fn adt(inout c: Checker, p: Program, item: Word, inout out: String) {
    write(inout out, "{}:", item);
    for v in c.held.row(c.variants[item]) {
        out.append(" [");
        for ty in c.types.list(v) { write(inout out, "{};", c.show(p, ty)); }
        out.append("]");
    }
    for d in c.derived.row(c.derives[item]) { write(inout out, " {}", p.names.text(d)); }
    let ty = c.own_type(item);
    for d in known::COPY..known::ORDERS + 1 {
        let part = c.missing(ty, d, fn(_, _d) false);
        if part != NO { write(inout out, " -{}", c.show(p, part)); }
    }
    let s = c.size(p, ty);
    if s.size < 0 { out.append(" no size"); } else { write(inout out, " {} {}", s.size, s.aligned); }
    if c.holds_borrow(p, ty) { out.append(" borrow"); }
    out.append("\n");
}

// What a function takes, gives, and views: a parameter's place, -2 for
// `self`, or -1.
fn signature(c: Checker, p: Program, item: Word, f: Word, inout out: String) {
    let s = c.sigs[f];
    write(inout out, "{}: {}(", item, p.names.text(p.tree.fns[f].name));
    for ty in c.types.list(s.params) { write(inout out, "{};", c.show(p, ty)); }
    write(inout out, ") {} {}\n", c.show(p, s.ret), s.views);
}

pub fn types(inout c: Checker, p: Program, inout out: String) {
    for i in p.tree.items[..].indices() {
        match p.tree.items[i] {
            Item::Struct(_) | Item::Enum(_) => adt(inout c, p, i, inout out),
            Item::Impl(_) => {
                write(inout out, "{}: {}", i, c.show(p, c.impl_self[i]));
                for g in c.given[..] {
                    if g.item == i { write(inout out, " {}={}", p.names.text(g.name), c.show(p, g.ty)); }
                }
                out.append("\n");
            }
            Item::Const(_) => {
                if let Const::Is(v) = c.consts[i] { write(inout out, "{}: {}\n", i, v); }
                else { write(inout out, "{}: Float\n", i); }
            }
            _ => {}
        }
        for m in p.tree.fns_of(i)[..] { signature(c, p, i, m.1, inout out); }
    }
    for n in c.of[..].indices() {
        if c.of[n] != NO { write(inout out, "{} {}\n", n, c.show(p, c.of[n])); }
    }
}
