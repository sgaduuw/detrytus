// The types of expressions (check.rs, `expr`): so far those a constant is
// made of.

use checker::Checker;
use consts::fits;
use front::defs::Def;
use front::fault::Fault;
use front::fault::refuse;
use front::load::Program;
use front::syntax::BinOp;
use front::syntax::Kind;
use front::syntax::NO;
use front::syntax::UnOp;
use table::BOOL;
use table::FLOAT;
use table::TRIT;
use table::Type;
use table::WORD;
use table::is_int;

impl Checker {
    // The type of the expression at node `n`, given the one expected of it
    // or NO; recorded.
    fn expr(inout self, p: Program, n: Word, want: Word) -> Result[Word, Fault] {
        let line = p.tree.nodes[n].line;
        let ty = match p.tree.nodes[n].kind {
            Kind::Binary(op, a, b) => self.binary(p, op, a, b, want, line)?,
            Kind::Cast(x, to) => self.cast(p, x, to, line)?,
            Kind::Unary(op, x) => self.unary(p, op, x, want, line)?,
            Kind::Int(v) => self.int_literal(p, v, want, line)?,
            Kind::Char(c) => self.int_literal(p, c as DWord, want, line)?,
            Kind::Float(_) => FLOAT,
            Kind::Bool(_) => BOOL,
            Kind::Path(_) => {
                let def = self.defs.nodes[n];
                if let Def::Const(c) = def { self.const_ty(p, c)? } else { TRIT }
            }
            _ => panic("not in a constant"),
        };
        self.of[n] = ty;
        Ok(ty)
    }

    // The one at node `n`, which must have type `want`.
    pub fn expect(inout self, p: Program, n: Word, want: Word) -> Result[(), Fault] {
        let got = self.expr(p, n, want)?;
        if got == want { return Ok(()); }
        let (want, got) = self.show_apart(p, want, got);
        refuse(p.tree.nodes[n].line, format("expected {}, found {}", want, got))
    }

    // An integer or character literal takes an integer type expected of it,
    // else it is a `Word`; it must fit (section 3).
    fn int_literal(self, p: Program, v: DWord, want: Word, line: Word) -> Result[Word, Fault] {
        let ty = if is_int(want) { want } else { WORD };
        if fits(v, self.types.of(ty)) { return Ok(ty); }
        refuse(line, format("{} does not fit a {}", v, if ty == WORD { "word" } else { "tryte" }))
    }

    fn unary(inout self, p: Program, op: UnOp, x: Word, want: Word, line: Word) -> Result[Word, Fault] {
        let t = self.expr(p, x, if op == UnOp::Not { BOOL } else { want })?;
        if op == UnOp::Not {
            return match t {
                BOOL => Ok(BOOL),
                TRIT => refuse(line, String::of("`!` takes a bool, not a Trit: `-t` flips a Trit")),
                _ => refuse(line, format("`!` takes a bool, not `{}`", self.show(p, t))),
            };
        }
        if is_int(t) || t == TRIT || t == FLOAT { return Ok(t); }
        refuse(line, format("`-` takes a number or a Trit, not `{}`", self.show(p, t)))
    }

    fn binary(
        inout self, p: Program, op: BinOp, a: Word, b: Word, want: Word, line: Word
    ) -> Result[Word, Fault] {
        let (l, r) = match op {
            BinOp::Shl | BinOp::Shr => (self.expr(p, a, want)?, self.expr(p, b, WORD)?),
            BinOp::LogAnd | BinOp::LogOr => (self.expr(p, a, BOOL)?, self.expr(p, b, BOOL)?),
            _ => self.operands(p, a, b, if compares(op) { NO } else { want })?,
        };
        self.operator(p, op, l, r, line)
    }

    // Two operands of one type. A literal takes the other side's type, so
    // `1 + t` is a Tryte when `t` is.
    fn operands(inout self, p: Program, a: Word, b: Word, want: Word) -> Result[(Word, Word), Fault] {
        if flexible(p, a) && !flexible(p, b) {
            let r = self.expr(p, b, want)?;
            return Ok((self.expr(p, a, r)?, r));
        }
        let l = self.expr(p, a, want)?;
        Ok((l, self.expr(p, b, l)?))
    }

    // What `l op r` gives, or why it is refused (section 4).
    fn operator(inout self, p: Program, op: BinOp, l: Word, r: Word, line: Word) -> Result[Word, Fault] {
        let sym = symbol(op);
        match op {
            BinOp::Shl | BinOp::Shr => {
                if !is_int(l) {
                    return refuse(line, format("`{}` shifts an integer, not `{}`", sym, self.show(p, l)));
                }
                if r == WORD { return Ok(l); }
                return refuse(line, format("a shift count is a `Word`, not `{}`", self.show(p, r)));
            }
            BinOp::LogAnd | BinOp::LogOr => {
                for t in [l, r][..] {
                    if t == BOOL { continue; }
                    return refuse(line, if t == TRIT {
                        format(
                            "`{}` takes bools, not a Trit: `{}` is Kleene logic on Trits", sym,
                            if op == BinOp::LogAnd { "&" } else { "|" }
                        )
                    } else {
                        format("`{}` takes bools, not `{}`", sym, self.show(p, t))
                    });
                }
                return Ok(BOOL);
            }
            _ => {}
        }
        let ty = l;
        if l != r {
            return refuse(line, format(
                "`{}` takes two operands of one type, not `{}` and `{}`: convert one with `as`",
                sym, self.show(p, l), self.show(p, r)
            ));
        }
        let number = is_int(ty) || ty == FLOAT;
        let ok = match op {
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div => number,
            BinOp::Rem => is_int(ty),
            BinOp::Tmin | BinOp::Tmax => {
                if ty == BOOL {
                    return refuse(line, format(
                        "`{}` is refused on bools: use `{}`", sym, if op == BinOp::Tmin { "&&" } else { "||" }
                    ));
                }
                is_int(ty) || ty == TRIT
            }
            // `Float` is not `Eq`, but has `==`.
            BinOp::Eq | BinOp::Ne => true,
            _ => {
                if let Type::Ptr(..) = self.types.of(ty) {
                    return refuse(line, format("`{}` is not `Ord`, so it has no `{}`", self.show(p, ty), sym));
                }
                number || ty == TRIT
            }
        };
        if !ok { return refuse(line, format("`{}` does not take `{}`", sym, self.show(p, ty))); }
        Ok(if op == BinOp::Cmp { TRIT } else if compares(op) { BOOL } else { ty })
    }

    // `as` (section 3): between `Trit` and the integers; `Word` and `Float`;
    // a raw pointer and `Word`; raw pointers.
    fn cast(inout self, p: Program, x: Word, to: Word, line: Word) -> Result[Word, Fault] {
        let to = self.ty(p, to)?;
        let from_ = self.expr(p, x, NO)?;
        let int = fn(ty: Word) is_int(ty) || ty == TRIT;
        let pointer = fn(ty: Word) if let Type::Ptr(..) = self.types.of(ty) { true } else { false };
        if int(from_) && int(to)
            || to == FLOAT && (from_ == WORD || from_ == FLOAT) || from_ == FLOAT && to == WORD
            || pointer(from_) && (to == WORD || pointer(to)) || from_ == WORD && pointer(to) { return Ok(to); }
        if from_ == BOOL || to == BOOL {
            return refuse(line, String::of("`bool` converts to nothing: write `if`"));
        }
        refuse(line, format("`as` cannot convert `{}` to `{}`", self.show(p, from_), self.show(p, to)))
    }
}

// Whether an expression takes its type from where it is used: a literal or
// arithmetic on literals.
fn flexible(p: Program, n: Word) -> bool {
    match p.tree.nodes[n].kind {
        Kind::Int(_) | Kind::Char(_) => true,
        Kind::Unary(UnOp::Neg, x) => flexible(p, x),
        Kind::Binary(op, a, b) => {
            !compares(op) && op != BinOp::LogAnd && op != BinOp::LogOr && flexible(p, a) && flexible(p, b)
        }
        _ => false,
    }
}

// An operator that gives a `bool` or a `Trit` from two operands of one type.
fn compares(op: BinOp) -> bool {
    match op {
        BinOp::Cmp | BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => true,
        _ => false,
    }
}

fn symbol(op: BinOp) -> String {
    String::of(match op {
        BinOp::Add => "+", BinOp::Sub => "-", BinOp::Mul => "*", BinOp::Div => "/", BinOp::Rem => "%",
        BinOp::Shl => "<<", BinOp::Shr => ">>", BinOp::Tmin => "&", BinOp::Tmax => "|", BinOp::Cmp => "<=>",
        BinOp::Eq => "==", BinOp::Ne => "!=", BinOp::Lt => "<", BinOp::Le => "<=", BinOp::Gt => ">",
        BinOp::Ge => ">=", BinOp::LogAnd => "&&", BinOp::LogOr => "||",
    })
}
