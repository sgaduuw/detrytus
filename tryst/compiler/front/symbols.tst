// The assembly symbols of a program's items (in resolve.rs from
// `check_symbols` to `same_length`): those of the root's functions and
// statics, and of everything `extern`. No two may be the same, but for
// declarations of one thing (docs/tryst.md section 6).

use asm::text;
use fault::Fault;
use fault::refuse;
use load::Program;
use resolve::Resolver;
use syntax::Item;
use syntax::Kind;
use syntax::NO;

#[derive(Copy, Clone)]
struct Symbol { name: Word, line: Word, defines: bool, data: bool }

fn symbol(p: Program, item: Item, root: bool) -> Option[Symbol] {
    Some(match item {
        Item::Fn(f) if root => {
            Symbol { name: p.tree.fns[f].name, line: p.tree.fns[f].line, defines: true, data: false }
        }
        Item::Extern(f) => {
            Symbol { name: p.tree.fns[f].name, line: p.tree.fns[f].line, defines: false, data: false }
        }
        Item::Static(v) if root || v.value == NO => {
            Symbol { name: v.name, line: v.line, defines: v.value != NO, data: true }
        }
        _ => return None,
    })
}

// Whether the start code has it: then only an `extern fn` may declare it.
fn is_start(name: [Tryte]) -> bool {
    text::has_word("_start putc tryst_panic tryst_brk tryst_write", name)
}

impl Resolver {
    pub fn check_symbols(inout self, p: Program) -> Result[(), Fault] {
        let mut first: Vec[Word] = Vec::new();      // by name: an item
        for _ in 0..p.names.len() { first.push(NO); }
        for i in p.tree.items[..].indices() {
            self.here = self.defs.item_mod[i];
            let Some(s) = symbol(p, p.tree.items[i], self.here == 0) else { continue; };
            let name = p.names.text(s.name);
            if (s.defines || s.data) && is_start(name) {
                return refuse(s.line, format(
                    "`{}` is a symbol of the start code: only an `extern fn` may declare it", name
                ));
            }
            let j = first[s.name];
            if j == NO { first[s.name] = i; continue; }
            let Some(old) = symbol(p, p.tree.items[j], self.defs.item_mod[j] == 0) else { continue; };
            if s.defines || old.defines {
                return refuse(s.line, format(
                    "`{}` is the assembly symbol `{}`, which the item at {} has too",
                    name, name, self.place(p, j, old.line)
                ));
            }
            if self.alike(p, p.tree.items[j], p.tree.items[i]) { continue; }
            // The library's come last, and are right.
            let late = self.here >= self.prelude;
            let wrong = if late { old } else { s };
            let right = if late { self.place(p, i, s.line) } else { self.place(p, j, old.line) };
            if late { self.here = self.defs.item_mod[j]; }
            return refuse(wrong.line, format(
                "`extern {} {}` is declared at {} with a different signature",
                if wrong.data { "static" } else { "fn" }, name, right
            ));
        }
        Ok(())
    }

    fn place(self, p: Program, item: Word, line: Word) -> String {
        format("{}:{}", p.names.text(p.modules[self.defs.item_mod[item]].file), line)
    }

    fn alike(self, p: Program, a: Item, b: Item) -> bool {
        match (a, b) {
            (Item::Extern(a), Item::Extern(b)) => {
                let a = p.tree.fns[a];
                let b = p.tree.fns[b];
                let xs = p.tree.lists.row(a.params);
                let ys = p.tree.lists.row(b.params);
                let mut each = xs.indices();
                xs.len() == ys.len() && each.all(fn(i) self.same(p, xs[i], ys[i]))
                    && (a.ret == b.ret || a.ret != NO && b.ret != NO && self.same(p, a.ret, b.ret))
            }
            (Item::Static(a), Item::Static(b)) => self.same(p, a.ty, b.ty),
            _ => false,
        }
    }

    // Whether two parameters, types or lengths are written the same. Two
    // lengths are if both are one number or one constant.
    fn same(self, p: Program, a: Word, b: Word) -> bool {
        match (p.tree.nodes[a].kind, p.tree.nodes[b].kind) {
            (Kind::Param(m, _, x), Kind::Param(n, _, y)) => m == n && self.same(p, x, y),
            (Kind::TyUnit, Kind::TyUnit) => true,
            (Kind::TyPath(_), Kind::TyPath(_)) | (Kind::Path(_), Kind::Path(_)) => {
                self.defs.nodes[a] == self.defs.nodes[b]
            }
            (Kind::TyArray(x, m), Kind::TyArray(y, n)) => self.same(p, x, y) && self.same(p, m, n),
            (Kind::TySlice(x), Kind::TySlice(y)) => self.same(p, x, y),
            (Kind::TyPtr(m, x), Kind::TyPtr(n, y)) => m == n && self.same(p, x, y),
            (Kind::Int(x), Kind::Int(y)) => x == y,
            _ => false,
        }
    }
}
