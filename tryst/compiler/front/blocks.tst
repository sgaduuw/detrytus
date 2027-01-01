// Blocks, statements, and the expressions that end at a closing brace (in
// parse.rs from `block` to `arms`).

use known;
use known::FALSE;
use known::FOR;
use known::IF;
use known::LOOP;
use known::MATCH;
use known::MINUS;
use known::OPEN;
use known::OPEN_BRACE;
use known::TRUE;
use known::UNSAFE;
use known::WHILE;
use lex::Tok;
use parse::Parser;
use patterns;
use rows::EMPTY;
use syntax::Arm;
use syntax::Kind;
use syntax::LetPat;
use syntax::Link;
use syntax::Mode;
use syntax::NO;
use syntax::Stmt;

impl Parser {
    pub fn block(inout self) -> Option[Word] {
        self.enter()?;
        let line = self.line();
        self.expect(OPEN_BRACE)?;
        let outside = self.no_struct;
        self.no_struct = false;
        let mut list: Vec[Stmt] = Vec::new();
        let mut last = NO;
        while !self.is(known::CLOSE_BRACE) {
            if self.eat(known::SEMI) { continue; }
            if self.is(known::LET) {
                list.push(self.let_stmt()?);
                continue;
            }
            let ends = self.block_like_ahead();
            let e = if ends { self.block_like()? } else { self.expr()? };
            if self.eat(known::SEMI) {
                list.push(Stmt::Semi(e));
            } else if self.is(known::CLOSE_BRACE) {
                last = e;
            } else if self.is_block_like(e) {
                list.push(Stmt::Expr(e));
            } else {
                return self.unexpected("`;` or `}`");
            }
        }
        self.bump();
        self.no_struct = outside;
        self.leave();
        let stmts = self.tree.stmts.add(list[..]);
        Some(self.over(Kind::Body(stmts, last), line))
    }

    fn let_stmt(inout self) -> Option[Stmt] {
        let line = self.line();
        self.bump();
        if self.let_pattern_ahead() {
            let pat = self.pattern()?;
            let ty = self.let_type()?;
            self.expect(known::SET)?;
            let init = self.expr()?;
            return self.let_pat(pat, ty, init, line);
        }
        let mutable = self.eat(known::MUT);
        if mutable && self.let_pattern_ahead() { return self.no_mut(); }
        let name = self.name()?;
        let ty = self.let_type()?;
        let init = if self.eat(known::SET) { self.expr()? } else { NO };
        // Only an `else` tells that the lone name was a pattern.
        if init != NO && self.is(known::ELSE) {
            if mutable { return self.no_mut_at(line); }
            let pat = self.node(patterns::bound(name), line);
            return self.let_pat(pat, ty, init, line);
        }
        self.expect(known::SEMI)?;
        let kind = if mutable { Kind::LetMut(name, ty, init) } else { Kind::Let(name, ty, init) };
        Some(Stmt::Let(self.over(kind, line)))
    }

    fn let_type(inout self) -> Option[Word] {
        if self.eat(known::COLON) { self.ty(false) } else { Some(NO) }
    }

    // The rest of a `let` with a pattern, after its value.
    fn let_pat(inout self, pat: Word, ty: Word, init: Word, line: Word) -> Option[Stmt] {
        let mut otherwise = NO;
        if self.is(known::ELSE) {
            // As in Rust, so that nobody has to work out whose `else` it is
            // in `let P = if a { .. } else { .. } else { .. };`.
            if matches_brace(self.toks[self.pos - 1].tok) {
                return self.fail("a value that ends in `}` goes in parentheses before `else`: `let P = (..) else { .. };`");
            }
            self.bump();
            if !self.is(OPEN_BRACE) { return self.unexpected("`{`"); }
            otherwise = self.block_like()?;
        }
        self.expect(known::SEMI)?;
        let l = LetPat { pat: pat, ty: ty, init: init, otherwise: otherwise, line: line };
        self.tree.let_pats.push(l);
        Some(Stmt::LetPat(self.tree.let_pats.len() - 1))
    }

    // Whether a pattern and not a lone name follows `let`.
    fn let_pattern_ahead(self) -> bool {
        match self.peek(0) {
            Some(Tok::Int(_) | Tok::Char(_) | Tok::Fixed(OPEN | MINUS | TRUE | FALSE)) => true,
            Some(Tok::Ident(_)) => {
                let next = self.fixed(1);
                next == OPEN || next == OPEN_BRACE || next == known::COLONS || next == known::BAR
            }
            _ => false,
        }
    }

    // At an expression that as a statement ends at its closing brace.
    pub fn block_like_ahead(self) -> bool {
        match self.fixed(0) {
            OPEN_BRACE | IF | MATCH | WHILE | LOOP | FOR | UNSAFE => true,
            _ => false,
        }
    }

    fn is_block_like(self, e: Word) -> bool {
        match self.tree.nodes[e].kind {
            Kind::If(..) | Kind::IfLet(..) | Kind::WhileLet(..) | Kind::While(..) | Kind::Loop(_)
            | Kind::For(..) | Kind::Match(..) | Kind::Block(_) | Kind::Unsafe(_) => true,
            _ => false,
        }
    }

    pub fn block_like(inout self) -> Option[Word] {
        self.enter()?;
        let line = self.line();
        let n = match self.fixed(0) {
            OPEN_BRACE => {
                let b = self.block()?;
                self.above(Kind::Block(b), line)?
            }
            UNSAFE => {
                self.bump();
                let b = self.block()?;
                self.above(Kind::Unsafe(b), line)?
            }
            IF => self.if_expr()?,
            WHILE if self.fixed(1) == known::LET => {
                let (pat, scrutinee) = self.if_let()?;
                let b = self.block()?;
                self.above(Kind::WhileLet(pat, scrutinee, b), line)?
            }
            WHILE => {
                self.bump();
                let cond = self.nested(true)?;
                let b = self.block()?;
                self.above(Kind::While(cond, b), line)?
            }
            LOOP => {
                self.bump();
                let b = self.block()?;
                self.above(Kind::Loop(b), line)?
            }
            FOR => {
                self.bump();
                let mode = if self.eat(known::INOUT) { Mode::Inout } else { Mode::Let };
                let name = self.ident("a loop variable")?;
                let var = self.node(Kind::Param(mode, name, NO), line);
                self.expect(known::IN)?;
                let iter = self.nested(true)?;
                let b = self.block()?;
                self.above(Kind::For(var, iter, b), line)?
            }
            MATCH => {
                self.bump();
                let scrutinee = self.nested(true)?;
                let arms = self.arms()?;
                self.above(Kind::Match(scrutinee, arms), line)?
            }
            _ => return self.unexpected("an expression"),
        };
        self.leave();
        Some(n)
    }

    // `let P = e` after an `if` or a `while`, which is here.
    fn if_let(inout self) -> Option[(Word, Word)] {
        self.pos += 2;
        let pat = self.pattern()?;
        self.expect(known::SET)?;
        Some((pat, self.nested(true)?))
    }

    // An `if` and its `else if`s, as a list. An `if let` ends it: it is an
    // expression of its own, in the `else` block of what came before.
    fn if_expr(inout self) -> Option[Word] {
        let first = self.line();
        if self.fixed(1) == known::LET {
            let (pat, scrutinee) = self.if_let()?;
            let then = self.block()?;
            let mut blocks: Vec[Word] = Vec::new();
            blocks.push(then);
            if self.eat(known::ELSE) {
                blocks.push(if self.is(IF) { self.else_if()? } else { self.block()? });
            }
            let blocks = self.tree.lists.add(blocks[..]);
            return self.above(Kind::IfLet(pat, scrutinee, blocks), first);
        }
        let mut links: Vec[Link] = Vec::new();
        let mut otherwise = NO;
        loop {
            let line = self.line();
            self.bump();
            let cond = self.nested(true)?;
            let then = self.block()?;
            links.push(Link { cond: cond, then: then, line: line });
            if !self.eat(known::ELSE) { break; }
            if !self.is(IF) { otherwise = self.block()?; break; }
            if self.fixed(1) == known::LET { otherwise = self.else_if()?; break; }
        }
        let links = self.tree.links.add(links[..]);
        self.above(Kind::If(links, otherwise), first)
    }

    // An `if` after an `else`, as the block that holds it.
    fn else_if(inout self) -> Option[Word] {
        let line = self.line();
        self.enter()?;
        let inner = self.if_expr()?;
        self.leave();
        Some(self.over(Kind::Body(EMPTY, inner), line))
    }

    fn arms(inout self) -> Option[Word] {
        self.expect(OPEN_BRACE)?;
        let outside = self.no_struct;
        self.no_struct = false;
        let mut list: Vec[Arm] = Vec::new();
        while !self.is(known::CLOSE_BRACE) {
            let line = self.line();
            let pat = self.pattern()?;
            let mut guard = NO;
            if self.eat(IF) {
                // Its names would take what they match, and a guard takes
                // nothing (docs/tryst.md section 5).
                if self.is(known::LET) {
                    return self.fail("`if let` is no guard: match inside the arm");
                }
                guard = self.expr()?;
            }
            self.expect(known::GIVES)?;
            // A block ends here as a statement does, and the next pattern
            // may begin with a `-`.
            let body = if self.block_like_ahead() { self.block_like()? } else { self.expr()? };
            list.push(Arm { pat: pat, guard: guard, body: body, line: line });
            if !self.eat(known::COMMA) && !self.is(known::CLOSE_BRACE) && !self.is_block_like(body) {
                return self.unexpected("`,` or `}`");
            }
        }
        self.bump();
        self.no_struct = outside;
        Some(self.tree.arms.add(list[..]))
    }
}

fn matches_brace(t: Tok) -> bool {
    match t {
        Tok::Fixed(k) => k == known::CLOSE_BRACE,
        _ => false,
    }
}
