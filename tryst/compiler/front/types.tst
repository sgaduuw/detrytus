// Types and paths (`ty`, `path` in parse.rs).

use fault::not_yet;
use known;
use known::FN;
use known::OPEN;
use known::OPEN_SQUARE;
use known::STAR;
use known::AMP;
use known::AND;
use lex::Tok;
use parse::Parser;
use paths::NO_PATH;
use syntax::Kind;

impl Parser {
    // `cast` leaves a `<` after it alone: `x as T < y` compares.
    pub fn ty(inout self, cast: bool) -> Option[Word] {
        self.enter()?;
        let line = self.line();
        if self.fn_kind().is_some() {
            return self.fail("`Fn`, `FnMut` and `FnOnce` are bounds, not types: write a type parameter with a bound, `F: Fn(..)`, and take an `F`");
        }
        let n = match self.fixed(0) {
            FN => {
                return self.fail(not_yet("a function pointer", "no stage planned")[..]);
            }
            OPEN => {
                self.bump();
                if self.eat(known::CLOSE) {
                    self.node(Kind::TyUnit, line)
                } else {
                    let list = self.tuple_type()?;
                    self.above(Kind::TyTuple(list), line)?
                }
            }
            OPEN_SQUARE => {
                self.bump();
                let elem = self.ty(false)?;
                if self.eat(known::SEMI) {
                    let len = self.nested(false)?;
                    self.expect(known::CLOSE_SQUARE)?;
                    self.above(Kind::TyArray(elem, len), line)?
                } else {
                    self.expect(known::CLOSE_SQUARE)?;
                    self.above(Kind::TySlice(elem), line)?
                }
            }
            STAR => {
                self.bump();
                let mutable = self.eat(known::MUT);
                if !mutable && !self.eat(known::CONST) {
                    return self.unexpected("`const` or `mut`");
                }
                let to = self.ty(false)?;
                self.above(Kind::TyPtr(mutable, to), line)?
            }
            AMP | AND => {
                return self.fail("there are no reference types: a borrow is a parameter mode (`inout`, `sink`)");
            }
            _ => {
                let path = self.path("a type")?;
                if !cast && self.is(known::LT) { return self.no_angle(); }
                if !cast && self.is(OPEN_SQUARE) {
                    let args = self.type_args()?;
                    self.above(Kind::TyGeneric(path, args), line)?
                } else {
                    self.node(Kind::TyPath(path), line)
                }
            }
        };
        self.leave();
        Some(n)
    }

    // The rest of a tuple type, after its `(`. It has two or more
    // elements (docs/tryst.md section 16).
    fn tuple_type(inout self) -> Option[Word] {
        let mut list: Vec[Word] = Vec::new();
        list.push(self.ty(false)?);
        if !self.is(known::COMMA) {
            return self.fail("a tuple type has two or more elements: write `(a, b)`");
        }
        while self.eat(known::COMMA) {
            if self.is(known::CLOSE) { break; }
            list.push(self.ty(false)?);
        }
        self.expect(known::CLOSE)?;
        if list.len() < 2 {
            return self.fail("a tuple type has two or more elements: `(a,)` is not one");
        }
        Some(self.tree.lists.add(list[..]))
    }

    // `[A, B]` after a name.
    pub fn type_args(inout self) -> Option[Word] {
        self.expect(OPEN_SQUARE)?;
        let mut list: Vec[Word] = Vec::new();
        while !self.is(known::CLOSE_SQUARE) {
            list.push(self.ty(false)?);
            if !self.eat(known::COMMA) { break; }
        }
        if list.is_empty() { return self.fail("an empty list of type arguments"); }
        self.expect(known::CLOSE_SQUARE)?;
        Some(self.tree.lists.add(list[..]))
    }

    pub fn path(inout self, what: [Tryte]) -> Option[Word] {
        let name = self.ident(what)?;
        let mut path = self.tree.paths.id(NO_PATH, name);
        while self.eat(known::COLONS) {
            if self.is(known::LT) { return self.no_angle(); }
            let name = self.name()?;
            path = self.tree.paths.id(path, name);
        }
        Some(path)
    }

    // The name of a closure trait, where a `(` after it makes it a bound.
    pub fn fn_kind(self) -> Option[Word] {
        match self.peek(0) {
            Some(Tok::Ident(n)) if n >= known::CALLS && n <= known::CALLS_ONCE
                && self.fixed(1) == OPEN => Some(n),
            _ => None,
        }
    }
}
