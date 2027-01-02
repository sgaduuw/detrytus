// What each function takes and gives (check/item.rs, docs/tryst.md
// sections 6, 7 and 19).

use agree::mode_of;
use checker::Checker;
use front::fault::Fault;
use front::fault::refuse;
use front::known;
use front::load::Program;
use front::paths::NO_PATH;
use front::rows::EMPTY;
use front::syntax::FnDef;
use front::syntax::Item;
use front::syntax::Kind;
use front::syntax::Mode;
use front::syntax::NO;
use table::Type;
use table::UNIT;
use table::WORD;

#[derive(Copy, Clone)]
pub struct Sig {
    pub params: Word,           // a list
    pub ret: Word,
    pub views: Word,            // the parameter the result views, or RECEIVER, or NO
}

pub const RECEIVER: Word = -2;

impl Checker {
    pub fn signatures(inout self, p: Program, item: Word) -> Result[(), Fault] {
        let external = if let Item::Extern(_) = p.tree.items[item] { true } else { false };
        for m in p.tree.fns_of(item)[..] {
            self.enter_scope(p, item, m.0);
            self.signature(p, m.1, external)?;
        }
        if let Item::Fn(f) = p.tree.items[item] { self.fn_rules(p, p.tree.fns[f], self.sigs[f])?; }
        Ok(())
    }

    fn signature(inout self, p: Program, at: Word, external: bool) -> Result[(), Fault] {
        let f = p.tree.fns[at];
        let mut params: Vec[Word] = Vec::new();
        for n in p.tree.lists.row(f.params) {
            let Kind::Param(mode, name, ty) = p.tree.nodes[n].kind else { continue; };
            let line = p.tree.nodes[n].line;
            let ty = self.ty(p, ty)?;
            self.no_sink_slice(mode, ty, line)?;
            // Each instance is made at one value of it, so the body may not
            // change it.
            if self.is_order(ty) && (mode == Mode::Inout || mode == Mode::SinkMut) {
                return refuse(line, format(
                    "an `Order` parameter is a constant (section 22): `{}` cannot be `{}`", p.names.text(name),
                    if mode == Mode::Inout { "inout" } else { "sink mut" }
                ));
            }
            params.push(ty);
        }
        let ret = if f.ret == NO { UNIT } else { self.ty(p, f.ret)? };
        if external { self.extern_drops_nothing(p, f, params[..])?; }
        let views = self.returns_from(p, f, ret, external)?;
        self.sigs[at] = Sig { params: self.types.list_id(params[..]), ret: ret, views: views };
        Ok(())
    }

    pub fn is_order(self, ty: Word) -> bool {
        if let Type::Adt(item, _) = self.types.of(ty) { item == self.order } else { false }
    }

    // The parameter that the result views: `self` or a `let` or `inout` one,
    // where the result is a slice or holds a borrow. Only such a function
    // returns a slice.
    fn returns_from(inout self, p: Program, f: FnDef, ret: Word, external: bool) -> Result[Word, Fault] {
        if f.returns_from == NO {
            let Type::Slice(_) = self.types.of(ret) else { return Ok(NO); };
            return refuse(f.line, String::of(if external { "an `extern fn` cannot return a slice" } else {
                "a function cannot return a slice unless it returns a view of a parameter: write `-> [T] from p` (section 19)"
            }));
        }
        if !self.holds_borrow(p, ret) {
            return refuse(f.line, format(
                "`from` names what a returned slice or borrow-holding value views, and `{}` is not a slice and holds no borrow",
                self.show(p, ret)
            ));
        }
        // The resolver checks that it names a parameter.
        let params = p.tree.lists.row(f.params);
        let mut views = RECEIVER;
        let mut node = f.receiver;
        if f.returns_from != known::SELF {
            views = params.position(fn(n) param_name(p, n) == f.returns_from).unwrap();
            node = params[views];
        }
        if mode_of(p, node) == Mode::Sink {
            return refuse(f.line, format(
                "`from` names `{}`, a `sink` parameter: the call moves it in, so nothing outside is left to view; take it `let` or `inout`",
                p.names.text(f.returns_from)
            ));
        }
        Ok(views)
    }

    // `main` and tests have fixed signatures (sections 6 and 11).
    fn fn_rules(self, p: Program, f: FnDef, sig: Sig) -> Result[(), Fault] {
        let main = p.modules[self.defs.item_mod[self.here]].path == NO_PATH && p.names.text(f.name).same("main");
        if f.generics.params != EMPTY && (f.test || main) {
            return refuse(f.line, format("{} takes no type parameters", if f.test { "a test" } else { "`main`" }));
        }
        if f.test && (sig.params != EMPTY || sig.ret != UNIT) {
            return refuse(f.line, String::of("a test takes no parameters and gives no result"));
        }
        if main && (sig.params != EMPTY || sig.ret != UNIT && sig.ret != WORD) {
            return refuse(f.line, String::of("`main` takes no parameters and returns a `Word` or nothing"));
        }
        Ok(())
    }
}

pub fn param_name(p: Program, n: Word) -> Word {
    if let Kind::Param(_, name, _) = p.tree.nodes[n].kind { name } else { NO }
}
