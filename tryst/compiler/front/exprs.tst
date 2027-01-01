// Expressions (in parse.rs from `expr` on).

use known::ADD_SET;
use known::AMP;
use known::AND;
use known::ARROW;
use known::AS;
use known::BAR;
use known::BREAK;
use known::CLOSE;
use known::CLOSE_BRACE;
use known::CLOSE_SQUARE;
use known::CMP;
use known::COLON;
use known::COLONS;
use known::COMMA;
use known::CONTINUE;
use known::DIV_SET;
use known::DOT;
use known::DOTS;
use known::EQ;
use known::FALSE;
use known::FN;
use known::FOR;
use known::GE;
use known::GT;
use known::IF;
use known::INOUT;
use known::LE;
use known::LOOP;
use known::LT;
use known::MATCH;
use known::MINUS;
use known::MUL_SET;
use known::MUT;
use known::NE;
use known::NOT;
use known::OPEN;
use known::OPEN_BRACE;
use known::OPEN_SQUARE;
use known::OR;
use known::PERCENT;
use known::PLUS;
use known::QUESTION;
use known::REM_SET;
use known::RETURN;
use known::SELF;
use known::SEMI;
use known::SET;
use known::SHL;
use known::SHL_SET;
use known::SHR;
use known::SHR_SET;
use known::SLASH;
use known::STAR;
use known::SUB_SET;
use known::TMAX_SET;
use known::TMIN_SET;
use known::TRUE;
use known::UNSAFE;
use known::WHILE;
use lex::Tok;
use parse::Parser;
use paths::NO_PATH;
use rows::EMPTY;
use syntax::Arg;
use syntax::BinOp;
use syntax::Init;
use syntax::Kind;
use syntax::Mode;
use syntax::NO;
use syntax::Segment;
use syntax::UnOp;

// How tightly the operators hold, and that these two do not chain.
const COMPARE: Word = 3;
const THREE_WAY: Word = 4;

fn binary(k: Word) -> Option[(BinOp, Word)] {
    Some(match k {
        OR => (BinOp::LogOr, 1),
        AND => (BinOp::LogAnd, 2),
        EQ => (BinOp::Eq, COMPARE),
        NE => (BinOp::Ne, COMPARE),
        LT => (BinOp::Lt, COMPARE),
        LE => (BinOp::Le, COMPARE),
        GT => (BinOp::Gt, COMPARE),
        GE => (BinOp::Ge, COMPARE),
        CMP => (BinOp::Cmp, THREE_WAY),
        BAR => (BinOp::Tmax, 5),
        AMP => (BinOp::Tmin, 6),
        SHL => (BinOp::Shl, 7),
        SHR => (BinOp::Shr, 7),
        PLUS => (BinOp::Add, 8),
        MINUS => (BinOp::Sub, 8),
        STAR => (BinOp::Mul, 9),
        SLASH => (BinOp::Div, 9),
        PERCENT => (BinOp::Rem, 9),
        _ => return None,
    })
}

// The operator of `+=` and its like.
fn assigning(k: Word) -> Option[BinOp] {
    Some(match k {
        ADD_SET => BinOp::Add,
        SUB_SET => BinOp::Sub,
        MUL_SET => BinOp::Mul,
        DIV_SET => BinOp::Div,
        REM_SET => BinOp::Rem,
        SHL_SET => BinOp::Shl,
        SHR_SET => BinOp::Shr,
        TMIN_SET => BinOp::Tmin,
        TMAX_SET => BinOp::Tmax,
        _ => return None,
    })
}

impl Parser {
    // An expression, or an assignment, which holds loosest.
    pub fn expr(inout self) -> Option[Word] {
        self.enter()?;
        let mut e = self.range()?;
        let op = assigning(self.fixed(0));
        if op.is_some() || self.is(SET) {
            let line = self.line();
            self.bump();
            let value = self.range()?;
            if assigning(self.fixed(0)).is_some() || self.is(SET) {
                return self.fail("assignments do not chain; write them as separate statements");
            }
            e = self.above(match op {
                Some(op) => Kind::AssignOp(op, e, value),
                None => Kind::Assign(e, value),
            }, line)?;
        }
        self.leave();
        Some(e)
    }

    // An expression inside another: in a condition or a scrutinee, where a
    // struct literal needs parentheses, or not.
    pub fn nested(inout self, no_struct: bool) -> Option[Word] {
        let outside = self.no_struct;
        self.no_struct = no_struct;
        let e = self.expr()?;
        self.no_struct = outside;
        Some(e)
    }

    // Whether an expression can begin here, which decides if `a..` and
    // `return` have an operand.
    fn expr_ahead(self) -> bool {
        match self.peek(0) {
            None => false,
            Some(Tok::Fixed(k)) => match k {
                TRUE | FALSE | SELF | IF | MATCH | UNSAFE | LOOP | WHILE | FOR | RETURN | BREAK
                | CONTINUE | OPEN | OPEN_SQUARE | MINUS | NOT | STAR | AMP | DOTS => true,
                _ => false,
            },
            Some(_) => true,
        }
    }

    fn range(inout self) -> Option[Word] {
        let line = self.line();
        let lo = if self.is(DOTS) { NO } else { self.operands(1)? };
        if !self.eat(DOTS) { return Some(lo); }
        if self.is(SET) && self.peek(1).is_some() && self.fixed(1) != SET {
            return self.fail("an inclusive range is for patterns; write `a..b` here");
        }
        let hi = if self.expr_ahead() && !self.is(DOTS) { self.operands(1)? } else { NO };
        if self.is(DOTS) { return self.fail("ranges do not chain"); }
        self.above(Kind::Range(lo, hi), line)
    }

    // Operands and the operators between them that hold as tightly as
    // `least` or more. Those of one level lean left.
    fn operands(inout self, least: Word) -> Option[Word] {
        let mut e = self.cast()?;
        loop {
            let Some((op, level)) = binary(self.fixed(0)) else { return Some(e); };
            if level < least { return Some(e); }
            let line = self.line();
            self.bump();
            let right = self.operands(level + 1)?;
            if level == COMPARE || level == THREE_WAY {
                if let Some((_, next)) = binary(self.fixed(0)) {
                    if next == level {
                        return self.fail("comparisons do not chain; add parentheses");
                    }
                }
            }
            e = self.above(Kind::Binary(op, e, right), line)?;
        }
    }

    fn cast(inout self) -> Option[Word] {
        let mut e = self.unary()?;
        loop {
            let line = self.line();
            if !self.eat(AS) { return Some(e); }
            let ty = self.ty(true)?;
            e = self.above(Kind::Cast(e, ty), line)?;
        }
    }

    fn unary(inout self) -> Option[Word] {
        self.enter()?;
        let line = self.line();
        let op = match self.fixed(0) {
            MINUS => Some(UnOp::Neg),
            NOT => Some(UnOp::Not),
            STAR => Some(UnOp::Deref),
            INOUT => return self.fail("`inout` marks only a call argument: `f(inout x)`"),
            AMP | AND => {
                // Not a later feature: a borrow is a parameter's mode, and
                // an address is a builtin's (docs/tryst.md 12.1 and 22).
                return self.fail(if self.fixed(1) == MUT {
                    "`&mut x` is not Tryst: an `inout` argument is written `inout x`, and `builtin::addr_mut(x)` takes an address, in `unsafe`"
                } else {
                    "`&x` is not Tryst: a parameter borrows its argument (section 7), and `builtin::addr(x)` takes an address, in `unsafe`"
                });
            }
            _ => None,
        };
        let e = match op {
            Some(op) => {
                self.bump();
                let e = self.unary()?;
                self.above(Kind::Unary(op, e), line)?
            }
            None => self.postfix()?,
        };
        self.leave();
        Some(e)
    }

    fn postfix(inout self) -> Option[Word] {
        let mut e = self.primary()?;
        loop {
            let line = self.line();
            let kind = match self.fixed(0) {
                OPEN => {
                    let args = self.args()?;
                    Kind::Call(e, args)
                }
                OPEN_SQUARE => {
                    self.bump();
                    let index = self.nested(false)?;
                    self.expect(CLOSE_SQUARE)?;
                    Kind::Index(e, index)
                }
                QUESTION => { self.bump(); Kind::Try(e) }
                DOT => {
                    self.bump();
                    if let Some(Tok::Int(n)) = self.peek(0) {
                        // As the Rust's index, a u32.
                        if n > 4294967295 {
                            return self.fail("a tuple has fewer elements than that");
                        }
                        self.bump();
                        Kind::TupleField(e, n as Word)
                    } else {
                        let name = self.ident("a field or method name")?;
                        if self.is(OPEN) {
                            let args = self.args()?;
                            Kind::MethodCall(e, name, args)
                        } else {
                            Kind::Field(e, name)
                        }
                    }
                }
                _ => return Some(e),
            };
            e = self.above(kind, line)?;
        }
    }

    // `(a, inout b)`.
    fn args(inout self) -> Option[Word] {
        self.expect(OPEN)?;
        let mut list: Vec[Arg] = Vec::new();
        while !self.is(CLOSE) {
            let exclusive = self.eat(INOUT);
            list.push(Arg { exclusive: exclusive, expr: self.nested(false)? });
            if !self.eat(COMMA) { break; }
        }
        self.expect(CLOSE)?;
        Some(self.tree.args.add(list[..]))
    }

    fn primary(inout self) -> Option[Word] {
        let line = self.line();
        let kind = match self.peek(0) {
            Some(Tok::Int(n)) => { self.bump(); Kind::Int(n) }
            Some(Tok::Float(n)) => { self.bump(); Kind::Float(n) }
            Some(Tok::Str(n)) => { self.bump(); Kind::Str(n) }
            Some(Tok::Char(c)) => { self.bump(); Kind::Char(c) }
            Some(Tok::Ident(_)) => {
                self.no_macro()?;
                self.named()?
            }
            Some(Tok::Fixed(k)) => match k {
                TRUE => { self.bump(); Kind::Bool(true) }
                FALSE => { self.bump(); Kind::Bool(false) }
                SELF => {
                    self.bump();
                    Kind::Path(self.tree.paths.id(NO_PATH, SELF))
                }
                OPEN => {
                    self.bump();
                    if self.eat(CLOSE) {
                        Kind::Unit
                    } else {
                        let first = self.nested(false)?;
                        if self.eat(CLOSE) { return Some(first); }
                        if !self.is(COMMA) { return self.unexpected("`)`"); }
                        let mut list: Vec[Word] = Vec::new();
                        list.push(first);
                        self.more(inout list, CLOSE)?;
                        if list.len() < 2 {
                            return self.fail("a tuple has two or more elements: `(a,)` is not one");
                        }
                        Kind::Tuple(self.tree.lists.add(list[..]))
                    }
                }
                OPEN_SQUARE => { self.bump(); self.array()? }
                BAR | OR => {
                    return self.fail("a closure is written `fn(x) expr` or `fn(x) { .. }`: `|` is the tritwise union");
                }
                FN => self.closure()?,
                RETURN => {
                    self.bump();
                    let has = self.expr_ahead() || self.is(OPEN_BRACE);
                    Kind::Return(if has { self.expr()? } else { NO })
                }
                BREAK => { self.bump(); Kind::Break }
                CONTINUE => { self.bump(); Kind::Continue }
                _ if self.block_like_ahead() => return self.block_like(),
                _ => return self.unexpected("an expression"),
            },
            None => return self.unexpected("an expression"),
        };
        self.above(kind, line)
    }

    // After an element, at the `,`: the others, and the closing `end`.
    fn more(inout self, inout list: Vec[Word], end: Word) -> Option[()] {
        while self.eat(COMMA) {
            if self.is(end) { break; }
            list.push(self.nested(false)?);
        }
        self.expect(end)
    }

    // `[a, b]`, `[e; n]` or `[]`, after the `[`.
    fn array(inout self) -> Option[Kind] {
        if self.eat(CLOSE_SQUARE) { return Some(Kind::Array(EMPTY)); }
        let first = self.nested(false)?;
        if self.eat(SEMI) {
            let count = self.nested(false)?;
            self.expect(CLOSE_SQUARE)?;
            return Some(Kind::Repeat(first, count));
        }
        let mut list: Vec[Word] = Vec::new();
        list.push(first);
        self.more(inout list, CLOSE_SQUARE)?;
        Some(Kind::Array(self.tree.lists.add(list[..])))
    }

    // `fn(a, inout b: T) e`. What is left out of a parameter is given by
    // the bound the closure meets.
    fn closure(inout self) -> Option[Kind] {
        self.bump();
        match self.peek(0) {
            Some(Tok::Ident(_)) => {
                return self.fail("a `fn` item is not allowed inside a block: put it at module level");
            }
            _ => {}
        }
        self.expect(OPEN)?;
        let mut list: Vec[Word] = Vec::new();
        while !self.is(CLOSE) {
            let line = self.line();
            let mode = self.param_mode(Mode::Unwritten)?;
            let name = self.ident("a parameter name")?;
            let ty = if self.eat(COLON) { self.ty(false)? } else { NO };
            list.push(self.node(Kind::Param(mode, name, ty), line));
            if !self.eat(COMMA) { break; }
        }
        self.expect(CLOSE)?;
        if self.is(ARROW) {
            return self.fail("a closure has no written result type: its body gives it (a block body's last expression)");
        }
        let body = self.nested(false)?;
        Some(Kind::Closure(self.tree.lists.add(list[..]), body))
    }

    // A path, with type arguments after any of its names, or a struct
    // literal.
    fn named(inout self) -> Option[Kind] {
        let name = self.name()?;
        let mut path = self.tree.paths.id(NO_PATH, name);
        let mut segments: Vec[Segment] = Vec::new();
        let mut at = 0;
        loop {
            if self.type_args_ahead() {
                segments.push(Segment { at: at, args: self.type_args()? });
            }
            if !self.eat(COLONS) { break; }
            if self.is(LT) { return self.no_angle(); }
            let name = self.name()?;
            path = self.tree.paths.id(path, name);
            at += 1;
        }
        if self.is(OPEN_BRACE) && self.struct_lit_ahead()? {
            if !segments.is_empty() {
                return self.fail("a struct literal's type arguments are inferred from its fields: write `S { .. }`");
            }
            return Some(Kind::StructLit(path, self.inits()?));
        }
        Some(if segments.is_empty() {
            Kind::Path(path)
        } else {
            Kind::GenericPath(path, self.tree.segments.add(segments[..]))
        })
    }

    // At a `[` after a name: whether type arguments are in it and not an
    // index. Only a call, a path or a struct literal follows those, and
    // none of them an index, so the token after the `]` tells.
    fn type_args_ahead(self) -> bool {
        if !self.is(OPEN_SQUARE) || self.fixed(1) == CLOSE_SQUARE { return false; }
        let mut depth = 0;
        for n in 0..self.toks.len() - self.pos {
            let k = self.fixed(n);
            if k == OPEN_SQUARE { depth += 1; }
            if k == CLOSE_SQUARE {
                depth -= 1;
                if depth == 0 {
                    let after = self.fixed(n + 1);
                    return after == OPEN || after == COLONS
                        || after == OPEN_BRACE && !self.no_struct;
                }
            }
        }
        false
    }

    // At the `{` after a path: whether a struct literal and not the body
    // after a condition begins.
    fn struct_lit_ahead(inout self) -> Option[bool] {
        if !self.no_struct { return Some(true); }
        match self.peek(1) {
            Some(Tok::Ident(_)) if self.fixed(2) == COLON => {
                self.fail("a struct literal here needs parentheses: `(S { ... })`")
            }
            _ => Some(false),
        }
    }

    fn inits(inout self) -> Option[Word] {
        self.expect(OPEN_BRACE)?;
        let mut list: Vec[Init] = Vec::new();
        while !self.is(CLOSE_BRACE) {
            let line = self.line();
            let name = self.ident("a field name")?;
            self.expect(COLON)?;
            list.push(Init { name: name, value: self.nested(false)?, line: line });
            if !self.eat(COMMA) { break; }
        }
        self.expect(CLOSE_BRACE)?;
        Some(self.tree.inits.add(list[..]))
    }
}
