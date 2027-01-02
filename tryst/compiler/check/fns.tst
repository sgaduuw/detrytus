// `Fn` bounds: how what has one is called, and what meets one
// (check/closure.rs, docs/tryst.md section 24).

use checker::Checker;
use front::fault::Fault;
use front::fault::refuse;
use front::known;
use front::load::Program;
use front::syntax::Mode;
use front::syntax::NO;
use names::item_name;
use table::Type;
use table::UNIT;

// How a value with an `Fn` bound is called: which of the three traits, by
// name, the modes of the arguments (in `bound_params`), their types, and
// the result.
#[derive(Copy, Clone)]
pub struct Called { pub kind: Word, pub modes: Word, pub params: Word, pub ret: Word }

impl Checker {
    // Each `Fn` bound's types, made in the item that holds it.
    pub fn fn_bound_types(inout self, p: Program) -> Result[(), Fault] {
        for i in 0..self.defs.fn_bounds.len() {
            let b = self.defs.fn_bounds[i];
            self.enter(b.owner);
            self.method = b.method;
            let mut params: Vec[Word] = Vec::new();
            for q in p.tree.bound_params.row(b.bound.params) {
                let ty = self.ty(p, q.ty)?;
                self.no_sink_slice(q.mode, ty, p.tree.nodes[q.ty].line)?;
                params.push(ty);
            }
            let ret = if b.bound.ret == NO { UNIT } else { self.ty(p, b.bound.ret)? };
            if let Type::Slice(_) = self.types.of(ret) {
                return refuse(b.bound.line, String::of(
                    "an `Fn` bound's result cannot be a slice: a closure returns no view"
                ));
            }
            let list = self.types.list_id(params[..]);
            self.called.push(Called { kind: b.bound.kind, modes: b.bound.params, params: list, ret: ret });
        }
        Ok(())
    }

    pub fn no_sink_slice(self, mode: Mode, ty: Word, line: Word) -> Result[(), Fault] {
        if plain(mode) != Mode::Sink { return Ok(()); }
        self.no_slice(ty, "a `sink` parameter", line)
    }

    // `c` at `args`, its projections of known types put in.
    fn called_at(inout self, p: Program, c: Called, args: [Word]) -> Called {
        let mut params = Vec::of(self.types.list(c.params));
        for i in 0..params.len() {
            let ty = self.type_at(p, params[i], args);
            params[i] = ty;
        }
        let ret = self.type_at(p, c.ret, args);
        Called { kind: c.kind, modes: c.modes, params: self.types.list_id(params[..]), ret: ret }
    }

    pub fn type_at(inout self, p: Program, ty: Word, args: [Word]) -> Word {
        let ty = self.types.subst(ty, args);
        self.normalize(p, ty)
    }

    // Refuses a use of `item` unless each of its own `Fn` bounds is met by
    // the argument for its parameter.
    pub fn check_fn_bounds(inout self, p: Program, item: Word, args: [Word], line: Word) -> Result[(), Fault] {
        let Some((at, want, why)) = self.first_unmet(p, item, args) else { return Ok(()); };
        refuse(line, format(
            "`{}` needs `{}` to be `{}`, and {}", item_name(p, item), self.param_name(p, item, at),
            self.show_called(p, want), why
        ))
    }

    // The first of them that is not: which parameter's, what it asks, and
    // why not.
    pub fn first_unmet(inout self, p: Program, item: Word, args: [Word]) -> Option[(Word, Called, String)] {
        for i in 0..self.defs.fn_bounds.len() {
            let b = self.defs.fn_bounds[i];
            if b.owner != item || b.method != NO { continue; }
            let c = self.called[i];
            let want = self.called_at(p, c, args);
            let at = b.param - self.params[item].first;
            if let Some(why) = self.unmet(p, args[at], want) { return Some((at, want, why)); }
        }
        None
    }

    // Why a value of `ty` does not meet `want`, with the bounds in scope.
    fn unmet(inout self, p: Program, ty: Word, want: Called) -> Option[String] {
        let shown = self.show(p, ty);
        let param = match self.types.of(ty) {
            Type::Param(item, i) => self.params[item].first + i,
            Type::Assoc(..) => NO,
            _ => return Some(format("`{}` is not a closure or a function", shown)),
        };
        let mut seen: Option[Called] = None;
        for i in 0..self.defs.fn_bounds.len() {
            let b = self.defs.fn_bounds[i];
            if b.owner != self.here || b.method != NO && b.method != self.method { continue; }
            if b.param != param { continue; }
            let have = self.called[i];
            // `Fn` before `FnMut` before `FnOnce`, as their names are.
            if have.kind <= want.kind && called_alike(p, have, want) { return None; }
            seen = Some(have);
        }
        Some(match seen {
            Some(have) => format("`{}` is bounded `{}`", shown, self.show_called(p, have)),
            None => format("`{}` has no `Fn` bound", shown),
        })
    }

    // Whether the parameter `b` of an `impl`'s method has the `Fn` bounds
    // that `a` of the trait's has, these read at `args`.
    pub fn same_fn_bounds(inout self, p: Program, a: Word, b: Word, args: [Word]) -> bool {
        let theirs = self.called_of(p, a, args);
        let as_is: Vec[Word] = Vec::new();
        let mine = self.called_of(p, b, as_is[..]);
        theirs.len() == mine.len() && theirs[..].all(
            fn(t) mine[..].any(fn(m) m.kind == t.kind && called_alike(p, m, t))
        )
    }

    fn called_of(inout self, p: Program, param: Word, args: [Word]) -> Vec[Called] {
        let mut out: Vec[Called] = Vec::new();
        for i in 0..self.defs.fn_bounds.len() {
            if self.defs.fn_bounds[i].param != param { continue; }
            let c = self.called[i];
            out.push(self.called_at(p, c, args));
        }
        out
    }

    // `Fn(Word, inout Word) -> Word`.
    fn show_called(self, p: Program, c: Called) -> String {
        let mut out = format("{}(", p.names.text(c.kind));
        let modes = p.tree.bound_params.row(c.modes);
        let params = self.types.list(c.params);
        for i in params.indices() {
            write(inout out, "{}{}{}", if i > 0 { ", " } else { "" }, mode_word(modes[i].mode), self.show(p, params[i]));
        }
        out.append(")");
        if c.ret != UNIT { write(inout out, " -> {}", self.show(p, c.ret)); }
        out
    }
}

fn called_alike(p: Program, a: Called, b: Called) -> bool {
    if a.params != b.params || a.ret != b.ret { return false; }
    let x = p.tree.bound_params.row(a.modes);
    let y = p.tree.bound_params.row(b.modes);
    for i in x.indices() {
        if plain(x[i].mode) != plain(y[i].mode) { return false; }
    }
    true
}

// A parameter's mode as a call sees it.
pub fn plain(m: Mode) -> Mode {
    match m {
        Mode::SinkMut => Mode::Sink,
        Mode::Unwritten => Mode::Let,
        m => m,
    }
}

// As it is written before a name: nothing for `let`.
pub fn mode_word(m: Mode) -> String {
    String::of(match plain(m) {
        Mode::Inout => "inout ",
        Mode::Sink => "sink ",
        _ => "",
    })
}
