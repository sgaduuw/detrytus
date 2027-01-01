// A function's signature, and type parameters and `where` clauses (in
// parse.rs from `generic_params` to `params`).

use known;
use parse::Parser;
use rows::EMPTY;
use syntax::BoundParam;
use syntax::FnBound;
use syntax::FnDef;
use syntax::FnWhere;
use syntax::GenericParam;
use syntax::Generics;
use syntax::Kind;
use syntax::Mode;
use syntax::NO;
use syntax::Where;

impl Parser {
    // `[T: Ord + Copy, U]`, if it is here.
    pub fn generic_params(inout self) -> Option[Word] {
        if self.is(known::LT) { return self.no_angle(); }
        let line = self.line();
        if !self.eat(known::OPEN_SQUARE) { return Some(EMPTY); }
        let mut list: Vec[GenericParam] = Vec::new();
        while !self.is(known::CLOSE_SQUARE) {
            let line = self.line();
            let name = self.ident("a type parameter name")?;
            let mut fns: Vec[FnBound] = Vec::new();
            let bounds = if self.eat(known::COLON) { self.bounds(inout fns)? } else { EMPTY };
            list.push(GenericParam {
                name: name,
                bounds: bounds,
                fn_bounds: self.tree.fn_bounds.add(fns[..]),
                line: line,
            });
            if !self.eat(known::COMMA) { break; }
        }
        self.expect(known::CLOSE_SQUARE)?;
        if list.is_empty() { return self.fail_at(line, "an empty type parameter list"); }
        Some(self.tree.generics.add(list[..]))
    }

    // `A + B`: the paths, and the `Fn` bounds among them in `fns`.
    fn bounds(inout self, inout fns: Vec[FnBound]) -> Option[Word] {
        let mut paths: Vec[Word] = Vec::new();
        loop {
            match self.fn_kind() {
                Some(kind) => fns.push(self.fn_bound(kind)?),
                None => paths.push(self.path("a trait name")?),
            }
            if !self.eat(known::PLUS) { return Some(self.tree.lists.add(paths[..])); }
        }
    }

    // `Fn(A, inout B) -> R`, at the name.
    fn fn_bound(inout self, kind: Word) -> Option[FnBound] {
        let line = self.line();
        self.bump();
        self.expect(known::OPEN)?;
        let mut params: Vec[BoundParam] = Vec::new();
        while !self.is(known::CLOSE) {
            let mode = self.mode(Mode::Let);
            params.push(BoundParam { mode: mode, ty: self.ty(false)? });
            if !self.eat(known::COMMA) { break; }
        }
        self.expect(known::CLOSE)?;
        let ret = self.ret()?;
        let params = self.tree.bound_params.add(params[..]);
        Some(FnBound { kind: kind, params: params, ret: ret, line: line })
    }

    // The `where` clause, if it is here, after the type parameters `params`.
    pub fn where_clause(inout self, params: Word) -> Option[Generics] {
        let mut wheres: Vec[Where] = Vec::new();
        let mut fn_wheres: Vec[FnWhere] = Vec::new();
        if self.eat(known::WHERE) {
            loop {
                let ty = self.ty(false)?;
                self.expect(known::COLON)?;
                let mut fns: Vec[FnBound] = Vec::new();
                let bounds = self.bounds(inout fns)?;
                if bounds != EMPTY { wheres.push(Where { ty: ty, bounds: bounds }); }
                for f in fns[..] { fn_wheres.push(FnWhere { ty: ty, bound: f }); }
                let more = self.eat(known::COMMA);
                if !more || self.is(known::OPEN_BRACE) || self.is(known::SEMI) { break; }
            }
        }
        Some(Generics {
            params: params,
            wheres: self.tree.wheres.add(wheres[..]),
            fn_wheres: self.tree.fn_wheres.add(fn_wheres[..]),
        })
    }

    // From `fn` to before the body or the `;`.
    pub fn fn_head(inout self, in_impl: bool) -> Option[FnDef] {
        let line = self.line();
        self.expect(known::FN)?;
        let name = self.name()?;
        let generics = self.generic_params()?;
        let mut receiver = NO;
        let params = self.params(in_impl, inout receiver)?;
        let ret = self.ret()?;
        let returns_from = if ret == NO || !self.eat(known::FROM) {
            NO
        } else if self.eat(known::SELF) {
            known::SELF
        } else {
            self.name()?
        };
        Some(FnDef {
            name: name,
            public: false,
            test: false,
            const_: false,
            generics: self.where_clause(generics)?,
            receiver: receiver,
            params: params,
            ret: ret,
            returns_from: returns_from,
            body: NO,
            line: line,
        })
    }

    // `-> T`, if it is here.
    pub fn ret(inout self) -> Option[Word] {
        if self.eat(known::ARROW) { self.ty(false) } else { Some(NO) }
    }

    // `inout` or `sink`, or else `none`.
    pub fn mode(inout self, none: Mode) -> Mode {
        if self.eat(known::INOUT) {
            Mode::Inout
        } else if self.eat(known::SINK) {
            Mode::Sink
        } else {
            none
        }
    }

    // A parameter's mode, with the `mut` only `sink` takes.
    pub fn param_mode(inout self, none: Mode) -> Option[Mode] {
        let mode = self.mode(none);
        if !self.eat(known::MUT) { return Some(mode); }
        if mode == Mode::Sink { return Some(Mode::SinkMut); }
        self.fail("`mut` applies to a `sink` parameter only: write `sink mut name`")
    }

    // `(a: T, ..)`; the first may be a `self` in an `impl` or a trait.
    pub fn params(inout self, in_impl: bool, inout receiver: Word) -> Option[Word] {
        self.expect(known::OPEN)?;
        let mut list: Vec[Word] = Vec::new();
        while !self.is(known::CLOSE) {
            let line = self.line();
            let mode = self.param_mode(Mode::Let)?;
            if self.is(known::SELF) {
                if !in_impl {
                    return self.fail("`self` is a parameter of a method, inside an `impl`");
                }
                if receiver != NO || !list.is_empty() {
                    return self.fail("`self` must be the first parameter");
                }
                self.bump();
                receiver = self.node(Kind::Receiver(mode), line);
            } else {
                let name = self.ident("a parameter name")?;
                self.expect(known::COLON)?;
                let ty = self.ty(false)?;
                list.push(self.node(Kind::Param(mode, name, ty), line));
            }
            if !self.eat(known::COMMA) { break; }
        }
        self.expect(known::CLOSE)?;
        Some(self.tree.lists.add(list[..]))
    }
}
