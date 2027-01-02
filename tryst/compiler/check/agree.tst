// Each method of a trait's `impl` against the trait's own (check/traits.rs,
// `impl_signatures`; docs/tryst.md section 14).

use checker::Checker;
use fns::mode_word;
use fns::plain;
use front::defs::Impl;
use front::fault::Fault;
use front::fault::refuse;
use front::load::Program;
use front::syntax::FnDef;
use front::syntax::Item;
use front::syntax::Kind;
use front::syntax::Mode;
use front::syntax::NO;
use front::syntax::TraitItem;
use names::item_name;
use signatures::RECEIVER;
use signatures::param_name;
use table::Type;
use written::plural;

impl Checker {
    pub fn impl_signatures(inout self, p: Program) -> Result[(), Fault] {
        for at in 0..self.defs.impls.len() {
            let i = self.defs.impls[at];
            if i.trait_ == NO { continue; }
            let Item::Impl(x) = p.tree.items[i.item] else { continue; };
            let Item::Trait(t) = p.tree.items[i.trait_] else { continue; };
            self.enter(i.item);
            let methods = p.tree.lists.row(x.methods);
            let items = p.tree.trait_items.row(t.items);
            for k in methods.indices() {
                let mine = p.tree.fns[methods[k]];
                for j in items.indices() {
                    let TraitItem::Fn(f) = items[j] else { continue; };
                    if p.tree.fns[f].name != mine.name { continue; }
                    let why = self.changed(p, i, k, methods[k], j, f);
                    if why.is_empty() { continue; }
                    return refuse(mine.line, format(
                        "the impl of `{}` for `{}` changes the signature of `{}`: {}", item_name(p, i.trait_),
                        self.show(p, self.impl_self[i.item]), p.names.text(mine.name), why
                    ));
                }
            }
        }
        Ok(())
    }

    // How function `f`, method `k` of the `impl`, differs from `g`, item `j`
    // of the trait, after `Self` and the associated types are put in that;
    // empty when it does not.
    fn changed(inout self, p: Program, i: Impl, k: Word, f: Word, j: Word, g: Word) -> String {
        let (my_own, their_own) = (self.own_params(i.item, k), self.own_params(i.trait_, j));
        if my_own.len() != their_own.len() {
            return format("it takes {}, and the trait's {}", plural(my_own.len(), "type parameter"), their_own.len());
        }
        // The trait's method's parameters are the `impl`'s method's.
        let mut args: Vec[Word] = Vec::new();
        for n in 0..self.count(i.trait_) { args.push(self.types.id(Type::Param(i.trait_, n))); }
        let (mine, theirs) = (self.params[i.item].first, self.params[i.trait_].first);
        for n in 0..my_own.len() {
            args[their_own[n] - theirs] = self.types.id(Type::Param(i.item, my_own[n] - mine));
        }
        args.push(self.impl_self[i.item]);
        for n in 0..my_own.len() {
            let (a, b) = (their_own[n], my_own[n]);
            if self.same_bounds(a, b) && self.same_fn_bounds(p, a, b, args[..]) { continue; }
            return format(
                "`{}` is bounded otherwise than the trait's `{}`", p.names.text(self.defs.params[b].name),
                p.names.text(self.defs.params[a].name)
            );
        }
        let (my_def, their_def) = (p.tree.fns[f], p.tree.fns[g]);
        let (x, y) = (receives(p, my_def), receives(p, their_def));
        if !x.as_str().same(y.as_str()) { return format("it {}, and the trait's {}", x, y); }
        let (my_sig, their_sig) = (self.sigs[f], self.sigs[g]);
        let (my_types, their_types) = (Vec::of(self.types.list(my_sig.params)), Vec::of(self.types.list(their_sig.params)));
        if my_types.len() != their_types.len() {
            return format("it takes {}, and the trait's {}", plural(my_types.len(), "parameter"), their_types.len());
        }
        let my_nodes = p.tree.lists.row(my_def.params);
        let their_nodes = p.tree.lists.row(their_def.params);
        for n in 0..my_types.len() {
            let (a, b) = (my_nodes[n], their_nodes[n]);
            let x = p.names.text(param_name(p, a));
            let y = p.names.text(param_name(p, b));
            if mode_of(p, a) != mode_of(p, b) {
                let (m, t) = (mode_word(mode_of(p, a)), mode_word(mode_of(p, b)));
                return format("it takes `{}` as `{}{}`, and the trait's `{}` as `{}{}`", x, m, x, y, t, y);
            }
            let (mine, theirs) = (my_types[n], their_types[n]);
            // A call takes its `Order` arguments as constants only where the
            // signature it sees, the trait's, says `Order`.
            if self.is_order(mine) && mine != theirs {
                return format(
                    "`{}` is a constant `Order` parameter (section 22), and the trait writes its `{}` as `{}`: write `Order` there",
                    x, y, self.show(p, theirs)
                );
            }
            let theirs = self.type_at(p, theirs, args[..]);
            if mine != theirs {
                return format("`{}` is a `{}`, and the trait's `{}` a `{}`", x, self.show(p, mine), y, self.show(p, theirs));
            }
        }
        let ret = self.type_at(p, their_sig.ret, args[..]);
        if my_sig.ret != ret {
            return format("it gives `{}`, and the trait's `{}`", self.show(p, my_sig.ret), self.show(p, ret));
        }
        if my_sig.views != their_sig.views {
            return format(
                "its result views {}, and the trait's {}", viewed(p, my_def, my_sig.views), viewed(p, their_def, their_sig.views)
            );
        }
        String::new()
    }

    // The type parameters of an item's method, as `defs.params` has them.
    fn own_params(self, item: Word, method: Word) -> Vec[Word] {
        let mut out: Vec[Word] = Vec::new();
        for i in self.params[item].first..self.params[item].end {
            if self.defs.params[i].method == method { out.push(i); }
        }
        out
    }

    // In any order, and however often each is written.
    fn same_bounds(self, a: Word, b: Word) -> bool {
        let x = self.defs.traits.row(self.defs.params[a].bounds);
        let y = self.defs.traits.row(self.defs.params[b].bounds);
        x.all(fn(s) y.any(fn(t) s == t)) && y.all(fn(s) x.any(fn(t) s == t))
    }
}

// A parameter's or receiver's.
pub fn mode_of(p: Program, n: Word) -> Mode {
    let Kind::Param(mode, _, _) | Kind::Receiver(mode) = p.tree.nodes[n].kind else { panic("not a parameter") };
    plain(mode)
}

fn receives(p: Program, f: FnDef) -> String {
    if f.receiver == NO { return String::of("has no `self`"); }
    format("takes `{}self`", mode_word(mode_of(p, f.receiver)))
}

fn viewed(p: Program, f: FnDef, views: Word) -> String {
    if views == NO { return String::of("nothing"); }
    if views == RECEIVER { return String::of("`self`"); }
    format("`{}`", p.names.text(param_name(p, p.tree.lists.row(f.params)[views])))
}
