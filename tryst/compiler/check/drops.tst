// What is refused of `Drop` outside a body (check/drop.rs, docs/tryst.md
// section 29).

use agree::mode_of;
use checker::Checker;
use front::fault::Fault;
use front::fault::refuse;
use front::known;
use front::load::Program;
use front::syntax::FnDef;
use front::syntax::Mode;
use front::syntax::NO;
use names::item_line;
use names::item_name;
use search::At;
use table::Type;

impl Checker {
    // Each `impl Drop`, once bounds can be checked. One drop function
    // serves every instance, so the `impl` holds of the type at any
    // arguments, and asks only what the type does.
    pub fn drop_impls(inout self, p: Program) -> Result[(), Fault] {
        for at in 0..self.defs.impls.len() {
            let i = self.defs.impls[at];
            let drop = self.drop;
            if i.trait_ == NO || i.trait_ != drop { continue; }
            let me = self.impl_self[i.item];
            let Type::Adt(item, _) = self.types.of(me) else { panic("not a type of the program's") };
            let own = self.own_type(item);
            // A bound on `drop` itself is never the type's.
            let on_method = self.defs.where_bounds[..].any(fn(w) w.owner == i.item && w.method != NO)
                || self.defs.fn_bounds[..].any(fn(b) b.owner == i.item && b.method != NO);
            self.enter_scope(p, item, NO);
            let some = on_method || self.lacking(p, own, drop).is_some();
            let line = item_line(p, i.item);
            self.enter(i.item);
            if some { return refuse(line, self.for_every(p, item)); }
            let shown = self.show(p, me);
            for d in self.derived.row(self.derives[item]) {
                if d != known::COPY && d != known::CLONE { continue; }
                return refuse(line, format(
                    "`{}` derives `{}`, so it cannot implement `Drop`: a copy would be dropped too",
                    shown, p.names.text(d)
                ));
            }
            if self.holds_borrow(p, me) {
                return refuse(line, format("`{}` holds a borrow, so it cannot implement `Drop`", shown));
            }
        }
        Ok(())
    }

    fn for_every(self, p: Program, item: Word) -> String {
        let name = item_name(p, item);
        let mut list = String::new();
        for i in 0..self.count(item) {
            write(inout list, "{}{}", if i == 0 { "[" } else { ", " }, self.param_name(p, item, i));
        }
        if self.count(item) > 0 { list.append("]"); }
        format(
            "`Drop` is for every `{}`, not only some: write `impl{} Drop for {}{}`, with the bounds `{}` is declared with, if any",
            name, list, name, list, name
        )
    }

    // Refuses a `sink` parameter of an `extern fn` whose value needs
    // dropping: the callee owns it, and does not know how.
    pub fn extern_drops_nothing(inout self, p: Program, f: FnDef, params: [Word]) -> Result[(), Fault] {
        let nodes = p.tree.lists.row(f.params);
        for i in params.indices() {
            if mode_of(p, nodes[i]) != Mode::Sink || !self.needs_drop(p, params[i]) { continue; }
            return refuse(f.line, format(
                "`{}` is given to `{}`, and an `extern fn` cannot drop it: pass it without `sink`",
                self.show(p, params[i]), p.names.text(f.name)
            ));
        }
        Ok(())
    }

    fn needs_drop(inout self, p: Program, ty: Word) -> bool {
        self.search(p, ty, fn(inout c, ty) match c.types.of(ty) {
            Type::Slice(_) => At::Past,
            Type::Param(..) | Type::Assoc(..) => At::Found(ty),
            Type::Adt(..) => {
                let drop = c.drop;
                if drop != NO && c.impl_for(drop, ty).is_some() { At::Found(ty) } else { At::Held }
            }
            _ => At::Held,
        }) >= 0
    }
}
