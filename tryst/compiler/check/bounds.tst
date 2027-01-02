// Trait bounds: which the code being checked may use, and which a use must
// meet (check/traits.rs, check/infer.rs; docs/tryst.md sections 13 and 14).

use checker::Bound;
use checker::Checker;
use checker::Written;
use front::fault::Fault;
use front::fault::refuse;
use front::known;
use front::load::Program;
use front::syntax::Generics;
use front::syntax::Item;
use front::syntax::NO;
use names::is_prelude;
use names::item_line;
use names::item_name;
use table::Type;

// How deep a bound may lead through `impl`s' own bounds before it is taken
// as not holding: two may ask each other for ever.
const BOUND_DEPTH: Word = 64;

impl Checker {
    // To the code of `item`, or of its method number `method`, with the
    // bounds it may use: its type parameters', its `where` clauses', and in
    // a trait `Self: Trait`.
    pub fn enter_scope(inout self, p: Program, item: Word, method: Word) {
        self.enter(item);
        self.method = method;
        let first = self.params[item].first;
        for i in 0..self.count(item) {
            let q = self.defs.params[first + i];
            if q.method != NO && q.method != method { continue; }
            let ty = self.types.id(Type::Param(item, i));
            for tr in self.defs.traits.row(q.bounds) { self.bounds.push(Bound { ty: ty, trait_: tr }); }
        }
        for w in self.defs.where_bounds[..] {
            if w.owner != item || w.method != NO && w.method != method { continue; }
            for tr in self.defs.traits.row(w.bounds) { self.bounds.push(Bound { ty: self.of[w.ty], trait_: tr }); }
        }
        if let Item::Trait(_) = p.tree.items[item] {
            let n = self.count(item);
            let me = self.types.id(Type::Param(item, n));
            self.bounds.push(Bound { ty: me, trait_: item });
        }
    }

    // The type each `where` clause bounds, for the bounds in scope, and a
    // bound that is none refused.
    pub fn where_types(inout self, p: Program, item: Word) -> Result[(), Fault] {
        self.enter(item);
        match p.tree.items[item] {
            Item::Struct(t) | Item::Enum(t) => self.wheres(p, t.generics, NO)?,
            Item::Impl(x) => self.wheres(p, x.generics, NO)?,
            _ => {}
        }
        for m in p.tree.fns_of(item)[..] { self.wheres(p, p.tree.fns[m.1].generics, m.0)?; }
        let line = item_line(p, item);
        let at = self.bound_by(item, self.sync, line);
        if at != NO { return refuse(at, String::of("a `Sync` bound is not supported yet (no stage planned)")); }
        let at = self.bound_by(item, self.drop, line);
        if at == NO { return Ok(()); }
        refuse(at, String::of("`Drop` is not a bound: every type can be dropped, so leave it out"))
    }

    fn wheres(inout self, p: Program, g: Generics, method: Word) -> Result[(), Fault] {
        self.method = method;
        for w in p.tree.wheres.row(g.wheres) { self.ty(p, w.ty)?; }
        Ok(())
    }

    // Where `item` has a bound that names `tr`: the first such parameter's
    // line, or `line` for one in a `where` clause on anything else, or NO.
    fn bound_by(self, item: Word, tr: Word, line: Word) -> Word {
        let names = fn(bounds: Word) self.defs.traits.row(bounds).any(fn(t) t == tr);
        for q in self.defs.params[self.params[item].first..self.params[item].end] {
            if names(q.bounds) { return q.line; }
        }
        if self.defs.where_bounds[..].any(fn(w) w.owner == item && names(w.bounds)) { line } else { NO }
    }

    // What `ty` lacks of the trait `tr`, with the bounds in scope: the part
    // that does not have it, and the trait that part lacks.
    pub fn lacking(inout self, p: Program, ty: Word, tr: Word) -> Option[Bound] {
        self.lacking_at(p, ty, tr, 0)
    }

    fn lacking_at(inout self, p: Program, ty: Word, tr: Word, depth: Word) -> Option[Bound] {
        // A bound in scope may be on any type: `where S[T]: One`.
        if self.bounds[..].any(fn(b) b.ty == ty && b.trait_ == tr) { return None; }
        let d = derived(p, self, tr);
        if d != NO {
            let part = self.missing(ty, d, fn(t, d) self.bounds[..].any(
                fn(b) b.ty == t && implies(derived(p, self, b.trait_), d)
            ));
            return if part == NO { None } else { Some(Bound { ty: part, trait_: tr }) };
        }
        let lacks = Some(Bound { ty: ty, trait_: tr });
        if depth > BOUND_DEPTH { return lacks; }
        let Some((item, args)) = self.impl_for(tr, ty) else { return lacks; };
        // An `impl`'s `Fn` bounds hold, or it gives `ty` nothing.
        if self.first_unmet(p, item, args[..]).is_some() { return lacks; }
        for need in self.needed(p, item, args[..])[..] {
            let found = self.lacking_at(p, need.ty, need.trait_, depth + 1);
            if found.is_some() { return found; }
        }
        None
    }

    // What the bounds of `item`, not its methods', ask of its arguments.
    fn needed(inout self, p: Program, item: Word, args: [Word]) -> Vec[Bound] {
        let mut out: Vec[Bound] = Vec::new();
        for i in args.indices() {
            let q = self.defs.params[self.params[item].first + i];
            if q.method != NO { continue; }
            for tr in self.defs.traits.row(q.bounds) { out.push(Bound { ty: args[i], trait_: tr }); }
        }
        for at in 0..self.defs.where_bounds.len() {
            let w = self.defs.where_bounds[at];
            if w.owner != item || w.method != NO { continue; }
            let ty = self.type_at(p, self.of[w.ty], args);
            for tr in self.defs.traits.row(w.bounds) { out.push(Bound { ty: ty, trait_: tr }); }
        }
        out
    }

    // Refuses the struct or enum `item` written at the list `args` unless
    // its bounds hold of them, once bounds can be checked.
    pub fn meets_bounds(inout self, p: Program, item: Word, args: Word, line: Word) -> Result[(), Fault] {
        if !self.bounded {
            self.to_bound.push(Written { at: self.here, method: self.method, item: item, args: args, line: line });
            return Ok(());
        }
        let mut args = Vec::of(self.types.list(args));
        for i in 0..args.len() {
            let ty = self.normalize(p, args[i]);
            args[i] = ty;
        }
        self.check_fn_bounds(p, item, args[..], line)?;
        for need in self.needed(p, item, args[..])[..] {
            let Some(lacks) = self.lacking(p, need.ty, need.trait_) else { continue; };
            let part = self.show(p, lacks.ty);
            let name = item_name(p, lacks.trait_);
            let why = if lacks.ty == need.ty && lacks.trait_ == need.trait_ { String::of("it is not") } else {
                format("`{}` is not `{}`", part, name)
            };
            let hint = match self.types.of(lacks.ty) {
                Type::Param(..) | Type::Assoc(..) => format(": bound it `{}: {}`", part, name),
                _ => String::new(),
            };
            return refuse(line, format(
                "`{}` needs `{}` to be `{}`, and {}{}", item_name(p, item), self.show(p, need.ty),
                item_name(p, need.trait_), why, hint
            ));
        }
        Ok(())
    }

    // A `where` bound on a type with no parameter in it holds or not where
    // it is written; once every item's are known, as an `impl` it leans on
    // may come later.
    pub fn concrete_bounds(inout self, p: Program) -> Result[(), Fault] {
        for at in 0..self.defs.where_bounds.len() {
            let w = self.defs.where_bounds[at];
            let ty = self.of[w.ty];
            if self.types.is_generic(ty) { continue; }
            self.enter(w.owner);
            let bounds = Vec::of(self.defs.traits.row(w.bounds));
            for tr in bounds[..] {
                let Some(lacks) = self.lacking(p, ty, tr) else { continue; };
                return refuse(item_line(p, w.owner), format(
                    "the bound `{}: {}` does not hold: `{}` is not `{}`", self.show(p, ty), item_name(p, tr),
                    self.show(p, lacks.ty), item_name(p, lacks.trait_)
                ));
            }
        }
        Ok(())
    }
}

// The name of a trait that is derived, or NO of any other.
fn derived(p: Program, c: Checker, tr: Word) -> Word {
    let Item::Trait(t) = p.tree.items[tr] else { return NO; };
    let known = t.name >= known::COPY && t.name <= known::ORDERS
        && is_prelude(p, p.modules[c.defs.item_mod[tr]].path);
    if known { t.name } else { NO }
}

// Whether a bound by `k`, a name or NO, gives `d` too.
fn implies(k: Word, d: Word) -> bool {
    k == d || k == known::ORDERS && d == known::EQUALS || k == known::COPY && d == known::CLONE
}
