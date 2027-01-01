// Patterns (in parse.rs from `pattern` to `pattern_atom`).

use known;
use known::FALSE;
use known::MINUS;
use known::MUT;
use known::OPEN;
use known::TRUE;
use lex::Tok;
use parse::Parser;
use paths::NO_PATH;
use syntax::FieldPat;
use syntax::Kind;

impl Parser {
    pub fn pattern(inout self) -> Option[Word] {
        self.enter()?;
        let line = self.line();
        let mut n = self.one_pattern()?;
        if self.is(known::BAR) {
            let mut list: Vec[Word] = Vec::new();
            list.push(n);
            while self.eat(known::BAR) { list.push(self.one_pattern()?); }
            let list = self.tree.lists.add(list[..]);
            n = self.node(Kind::Or(list), line);
        }
        self.leave();
        Some(n)
    }

    pub fn no_mut[T](inout self) -> Option[T] {
        let line = self.line();
        self.no_mut_at(line)
    }

    pub fn no_mut_at[T](inout self, line: Word) -> Option[T] {
        self.fail_at(line, "a pattern binds no `mut` name: bind it without, then write `let mut y = x;`")
    }

    // An integer or a character, with its sign.
    fn literal(inout self) -> Option[DWord] {
        let negative = self.eat(MINUS);
        let n = match self.peek(0) {
            Some(Tok::Int(n)) => n,
            Some(Tok::Char(c)) => c as DWord,
            _ => return self.unexpected("a number or character"),
        };
        self.bump();
        Some(if negative { -n } else { n })
    }

    fn one_pattern(inout self) -> Option[Word] {
        let line = self.line();
        let kind = match self.peek(0) {
            Some(Tok::Int(_) | Tok::Char(_) | Tok::Fixed(MINUS)) => {
                let lo = self.literal()?;
                if self.eat(known::DOTS) {
                    if !self.eat(known::SET) {
                        return self.fail("a range pattern is inclusive: write `a..=b`");
                    }
                    let hi = self.literal()?;
                    self.tree.wide.push(lo);
                    self.tree.wide.push(hi);
                    Kind::PatRange(self.tree.wide.len() - 2)
                } else {
                    Kind::PatInt(lo)
                }
            }
            Some(Tok::Fixed(MUT)) => return self.no_mut(),
            Some(Tok::Fixed(TRUE)) => { self.bump(); Kind::PatBool(true) }
            Some(Tok::Fixed(FALSE)) => { self.bump(); Kind::PatBool(false) }
            Some(Tok::Fixed(OPEN)) => {
                self.bump();
                let mut list: Vec[Word] = Vec::new();
                let rest = self.elements(inout list)?;
                if list.len() + (if rest { 1 } else { 0 }) < 2 {
                    return self.fail_at(
                        line, "a tuple pattern has two or more elements: `(a, b)`, or `(a, ..)`"
                    );
                }
                Kind::PatElems(self.tree.lists.add(list[..]), rest)
            }
            Some(Tok::Ident(_)) => {
                let path = self.path("a pattern")?;
                if self.eat(OPEN) {
                    let mut list: Vec[Word] = Vec::new();
                    let rest = self.elements(inout list)?;
                    Kind::PatTuple(path, self.tree.lists.add(list[..]), rest)
                } else if self.eat(known::OPEN_BRACE) {
                    let mut list: Vec[FieldPat] = Vec::new();
                    let rest = self.field_pats(inout list)?;
                    Kind::PatStruct(path, self.tree.field_pats.add(list[..]), rest)
                } else if self.tree.paths.before(path) != NO_PATH {
                    Kind::PatPath(path)
                } else {
                    bound(self.tree.paths.name(path))
                }
            }
            _ => return self.unexpected("a pattern"),
        };
        Some(self.node(kind, line))
    }

    // Patterns up to a `)`, and whether a `..` ends them.
    fn elements(inout self, inout list: Vec[Word]) -> Option[bool] {
        let mut rest = false;
        while !self.is(known::CLOSE) {
            rest = self.eat(known::DOTS);
            if rest { break; }
            list.push(self.pattern()?);
            if !self.eat(known::COMMA) { break; }
        }
        self.expect(known::CLOSE)?;
        Some(rest)
    }

    // The same for fields, up to a `}`.
    fn field_pats(inout self, inout list: Vec[FieldPat]) -> Option[bool] {
        let mut rest = false;
        while !self.is(known::CLOSE_BRACE) {
            rest = self.eat(known::DOTS);
            if rest { break; }
            let line = self.line();
            if self.is(MUT) { return self.no_mut(); }
            let name = self.ident("a field name")?;
            let pat = if self.eat(known::COLON) {
                self.pattern()?
            } else {
                self.node(Kind::Bind(name), line)
            };
            list.push(FieldPat { name: name, pat: pat, line: line });
            if !self.eat(known::COMMA) { break; }
        }
        self.expect(known::CLOSE_BRACE)?;
        Some(rest)
    }
}

// What a name alone is as a pattern.
pub fn bound(name: Word) -> Kind {
    if name == known::UNDERSCORE { Kind::Wild } else { Kind::Bind(name) }
}
