//! Expressions on scalars (docs/tryst.md sections 3 and 4): literals,
//! operators, conversions and conditions. Integer arithmetic wraps as the
//! machine's does; a `Tryte` result is cut back to nine trits. A `bool`
//! is +1 or -1 (abi.md 1.1). A `DWord` is two words, low first (R19).

use super::place::is_place;
use super::{Lower, R, Reg, width};
use crate::consts::{FALSE, TRUE, pow3, wrap};
use crate::resolve::Def;
use crate::syntax::*;
use crate::types::{TRYTE_TRITS, Ty, WORD_TRITS};

impl Lower<'_, '_> {
    /// `e`'s value in registers: none for `()` and for what never
    /// finishes, one for a scalar, two for a `DWord` or a slice.
    pub(super) fn value(&mut self, e: &Expr) -> R<Vec<Reg>> {
        let ty = self.ty(e);
        if is_place(self.t, e) {
            let loc = self.place(e)?;
            return self.read(&loc, &ty, e.line);
        }
        let line = e.line;
        Ok(match &e.kind {
            ExprKind::Unit => Vec::new(),
            ExprKind::Int(v) => self.literal(*v, &ty),
            ExprKind::Char(c) => self.literal(i128::from(*c), &ty),
            ExprKind::Bool(b) => vec![self.int(if *b { TRUE } else { FALSE })],
            ExprKind::Float(text) => vec![self.float(text)],
            ExprKind::Str(trytes) => {
                let label = self.m.data.string(trytes);
                let (addr, len) = (self.vreg(), self.int(trytes.len() as i128));
                self.emit(format!("la    {addr}, {label}"));
                vec![addr, len]
            }
            ExprKind::Path(p) => match self.t.program.uses[&e.id] {
                Def::Const(c) => match self.t.consts.get(&c) {
                    Some(v) => self.literal(*v, &ty),
                    None => vec![self.float_const(c)],
                },
                Def::Builtin("Trit::Neg") => vec![self.int(-1)],
                Def::Builtin("Trit::Zero") => vec![self.int(0)],
                Def::Builtin("Trit::Pos") => vec![self.int(1)],
                Def::Variant(..) => {
                    return self.aggregate(line, format!("the enum value `{}`", p.join("::")));
                }
                other => unreachable!("the checker gives a value, not {other:?}"),
            },
            ExprKind::Unary { op: UnOp::Neg, expr } => {
                let x = self.value_as(expr, &ty)?;
                self.negate(&ty, &x)
            }
            ExprKind::Unary { op: UnOp::Not, expr } => {
                let x = self.value_as(expr, &Ty::Bool)?;
                vec![self.op2("neg", x[0])]
            }
            ExprKind::Unary { op: UnOp::Deref, .. } => unreachable!("a place"),
            ExprKind::Binary { op, lhs, rhs } => self.binary(e, *op, lhs, rhs)?,
            ExprKind::Assign { op, target, value } => {
                self.assign(*op, target, value, line)?;
                Vec::new()
            }
            ExprKind::Cast { expr, .. } => self.cast(expr, &ty, line)?,
            ExprKind::Call { callee, args } => self.call(e, callee, args)?,
            ExprKind::MethodCall { recv, args, .. } => self.method_call(e, recv, args)?,
            ExprKind::Field { .. } | ExprKind::Index { .. } => {
                // Their base is a temporary: an element of an array value.
                let loc = self.place(e)?;
                self.read(&loc, &ty, line)?
            }
            ExprKind::Range { .. } => unreachable!("the checker keeps ranges in indices and `for`"),
            ExprKind::StructLit { path, .. } => {
                return self.aggregate(line, format!("the literal `{} {{ .. }}`", path.join("::")));
            }
            ExprKind::Array(_) | ExprKind::Repeat { .. } => {
                return self.aggregate(line, "an array value outside a `let` or an argument");
            }
            ExprKind::If { links, otherwise } => self.if_chain(e, links, otherwise.as_ref())?,
            ExprKind::While { cond, body } => {
                self.loop_body(Some(cond), body)?;
                Vec::new()
            }
            ExprKind::Loop { body } => {
                self.loop_body(None, body)?;
                Vec::new()
            }
            ExprKind::For { var_id, iter, body, .. } => {
                self.for_loop(*var_id, iter, body)?;
                Vec::new()
            }
            ExprKind::Match { scrutinee, arms } => self.match_expr(e, scrutinee, arms)?,
            ExprKind::Block(b) | ExprKind::Unsafe(b) => self.block(b)?,
            ExprKind::Return(v) => {
                self.return_expr(v.as_deref())?;
                Vec::new()
            }
            ExprKind::Break => {
                self.break_or_continue(true);
                Vec::new()
            }
            ExprKind::Continue => {
                self.break_or_continue(false);
                Vec::new()
            }
        })
    }

    /// `e`'s value as a `ty`: what never finishes gets registers anyway,
    /// so the code after it, which never runs, has operands.
    pub(super) fn value_as(&mut self, e: &Expr, ty: &Ty) -> R<Vec<Reg>> {
        let mut v = self.value(e)?;
        let n = self.width_of(ty, e.line)?;
        while v.len() < n {
            v.push(self.int(0));
        }
        Ok(v)
    }

    // --- constants -------------------------------------------------------------

    pub(super) fn int(&mut self, v: i128) -> Reg {
        let r = self.vreg();
        self.emit(format!("li    {r}, {v}"));
        r
    }

    /// A constant of `ty`: a `DWord` as its two words.
    pub(super) fn literal(&mut self, v: i128, ty: &Ty) -> Vec<Reg> {
        if *ty == Ty::DWord {
            let (lo, hi) = split_dword(v);
            vec![self.int(lo), self.int(hi)]
        } else {
            vec![self.int(v)]
        }
    }

    /// A float literal, converted by the assembler's `.float`, which
    /// rounds to nearest, ties toward zero (isa.md 7.11).
    fn float(&mut self, text: &str) -> Reg {
        let label = self.m.data.float(text);
        let (a, r) = (self.vreg(), self.vreg());
        self.emit(format!("la    {a}, {label}"));
        self.emit(format!("lw    {r}, 0({a})"));
        r
    }

    /// A `Float` constant, which is a literal or its negation (R32); it
    /// has no value in `consts`, so its item gives the literal.
    fn float_const(&mut self, c: crate::resolve::ItemId) -> Reg {
        let Item::Const(def) = &self.t.program.items[c.0].1 else { unreachable!("a const") };
        match &def.value.kind {
            ExprKind::Float(text) => self.float(text),
            ExprKind::Unary { op: UnOp::Neg, expr } => match &expr.kind {
                ExprKind::Float(text) => self.float(&format!("-{text}")),
                _ => unreachable!("the checker allows a float literal or its negation"),
            },
            _ => unreachable!("the checker allows a float literal or its negation"),
        }
    }

    // --- operators -------------------------------------------------------------

    pub(super) fn op2(&mut self, op: &str, x: Reg) -> Reg {
        let r = self.vreg();
        self.emit(format!("{op:<5} {r}, {x}"));
        r
    }

    pub(super) fn op3(&mut self, op: &str, x: Reg, y: Reg) -> Reg {
        let r = self.vreg();
        self.emit(format!("{op:<5} {r}, {x}, {y}"));
        r
    }

    /// Cuts `r` to `ty`'s range, keeping its low trits, as `as` and
    /// wrapping arithmetic do.
    fn narrow(&mut self, r: Reg, ty: &Ty) -> Reg {
        match ty {
            Ty::Tryte => self.field(r, TRYTE_TRITS),
            Ty::Trit => self.field(r, 1),
            _ => r,
        }
    }

    fn field(&mut self, r: Reg, len: u32) -> Reg {
        let o = self.vreg();
        self.emit(format!("tex   {o}, {r}, 0, {len}"));
        o
    }

    fn negate(&mut self, ty: &Ty, x: &[Reg]) -> Vec<Reg> {
        match ty {
            Ty::Float => vec![self.op3("fsub", "zero", x[0])],
            _ => x.iter().map(|r| self.op2("neg", r)).collect(),
        }
    }

    fn binary(&mut self, e: &Expr, op: BinOp, lhs: &Expr, rhs: &Expr) -> R<Vec<Reg>> {
        let ty = self.ty(e);
        match op {
            BinOp::LogAnd
            | BinOp::LogOr
            | BinOp::Eq
            | BinOp::Ne
            | BinOp::Lt
            | BinOp::Le
            | BinOp::Gt
            | BinOp::Ge => {
                let r = self.int(TRUE);
                let done = self.new_label();
                self.branch(e, &done, true)?;
                self.emit(format!("li    {r}, {FALSE}"));
                self.label(&done);
                Ok(vec![r])
            }
            BinOp::Cmp => {
                let opty = self.operand_ty(lhs, rhs);
                let a = self.value_as(lhs, &opty)?;
                let b = self.value_as(rhs, &opty)?;
                Ok(vec![self.three_way(&opty, &a, &b)])
            }
            _ => {
                let a = self.value_as(lhs, &ty)?;
                let count =
                    if matches!(op, BinOp::Shl | BinOp::Shr) { Ty::Word } else { ty.clone() };
                let b = self.value_as(rhs, &count)?;
                self.arith(op, &ty, &a, &b, e.line)
            }
        }
    }

    /// The type two compared operands share; either may never finish.
    fn operand_ty(&self, lhs: &Expr, rhs: &Expr) -> Ty {
        match self.ty(lhs) {
            Ty::Never => self.ty(rhs),
            t => t,
        }
    }

    /// `a op b` on values of `ty` (a shift's count is a `Word`).
    pub(super) fn arith(
        &mut self,
        op: BinOp,
        ty: &Ty,
        a: &[Reg],
        b: &[Reg],
        line: usize,
    ) -> R<Vec<Reg>> {
        if *ty == Ty::Float {
            let f = match op {
                BinOp::Add => "fadd",
                BinOp::Sub => "fsub",
                BinOp::Mul => "fmul",
                BinOp::Div => "fdiv",
                _ => unreachable!("the checker allows + - * / on floats"),
            };
            return Ok(vec![self.op3(f, a[0], b[0])]);
        }
        if *ty == Ty::DWord {
            return self.dword_arith(op, a, b, line);
        }
        let (x, y) = (a[0], b[0]);
        let r = match op {
            BinOp::Add => self.op3("add", x, y),
            BinOp::Sub => self.op3("sub", x, y),
            BinOp::Mul => self.op3("mul", x, y),
            // Both trap on a zero divisor (isa.md 7.1), and the back end
            // keeps them even when nothing reads the result.
            BinOp::Div => self.op3("div", x, y),
            BinOp::Rem => self.op3("rem", x, y),
            BinOp::Shl => self.op3("sh", x, y),
            BinOp::Shr => {
                let n = self.op2("neg", y);
                self.op3("sh", x, n)
            }
            BinOp::Tmin => self.op3("tmin", x, y),
            BinOp::Tmax => self.op3("tmax", x, y),
            _ => unreachable!("comparisons are handled by binary"),
        };
        // A Tryte's sum, difference, product or shift may leave its range
        // (a right shift by a negative count shifts left): keep its low
        // nine trits. A quotient, a remainder and the tritwise operators
        // stay in it.
        Ok(vec![match op {
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Shl | BinOp::Shr => self.narrow(r, ty),
            _ => r,
        }])
    }

    /// `DWord` arithmetic from word instructions, modulo 3^54.
    fn dword_arith(&mut self, op: BinOp, a: &[Reg], b: &[Reg], line: usize) -> R<Vec<Reg>> {
        Ok(match op {
            BinOp::Add => self.dword_add(a, b),
            BinOp::Sub => {
                let nb = self.negate(&Ty::DWord, b);
                self.dword_add(a, &nb)
            }
            BinOp::Mul => {
                // (ah 3^27 + al)(bh 3^27 + bl) modulo 3^54: al bl in full
                // (mul and mulh), and the low words of the cross terms.
                let lo = self.op3("mul", a[0], b[0]);
                let carry = self.op3("mulh", a[0], b[0]);
                let x = self.op3("mul", a[0], b[1]);
                let y = self.op3("mul", a[1], b[0]);
                let s = self.op3("add", carry, x);
                vec![lo, self.op3("add", s, y)]
            }
            BinOp::Tmin | BinOp::Tmax => {
                let f = if op == BinOp::Tmin { "tmin" } else { "tmax" };
                vec![self.op3(f, a[0], b[0]), self.op3(f, a[1], b[1])]
            }
            BinOp::Div | BinOp::Rem | BinOp::Shl | BinOp::Shr => {
                return self.err(line, format!("`{}` on a DWord is not lowered yet", symbol(op)));
            }
            _ => unreachable!("comparisons are handled by binary"),
        })
    }

    /// `a + b` on two `DWord`s. The low words' sum wraps by at most one
    /// 3^27; that carry is `tcons(sign(al), cmp(bl, lo))`: with `al`
    /// positive the sum fell below `bl` exactly when it wrapped down, and
    /// the other way with `al` negative.
    fn dword_add(&mut self, a: &[Reg], b: &[Reg]) -> Vec<Reg> {
        let lo = self.op3("add", a[0], b[0]);
        let sign = self.op3("cmp", a[0], "zero");
        let fell = self.op3("cmp", b[0], lo);
        let carry = self.op3("tcons", sign, fell);
        let hi = self.op3("add", a[1], b[1]);
        vec![lo, self.op3("add", hi, carry)]
    }

    /// A register whose sign is that of `a - b`, for two `DWord`s:
    /// 3 cmp(ah, bh) + cmp(al, bl).
    fn dword_sign(&mut self, a: &[Reg], b: &[Reg]) -> Reg {
        let high = self.op3("cmp", a[1], b[1]);
        let low = self.op3("cmp", a[0], b[0]);
        let two = self.op3("add", high, high);
        let three = self.op3("add", two, high);
        self.op3("add", three, low)
    }

    /// `a <=> b`: a `Trit`.
    pub(super) fn three_way(&mut self, ty: &Ty, a: &[Reg], b: &[Reg]) -> Reg {
        match ty {
            // The total order, NaNs included (isa.md 7.11).
            Ty::Float => self.op3("fcmp", a[0], b[0]),
            Ty::DWord => {
                let s = self.dword_sign(a, b);
                self.op3("cmp", s, "zero")
            }
            _ => self.op3("cmp", a[0], b[0]),
        }
    }

    fn cast(&mut self, x: &Expr, to: &Ty, line: usize) -> R<Vec<Reg>> {
        let from = self.ty(x);
        let v = self.value_as(x, &from)?;
        if from == Ty::Never {
            return self.value_as_never(to, line);
        }
        Ok(match (&from, to) {
            (Ty::Word, Ty::Float) => vec![self.op2("fcvt.f.i", v[0])],
            // Toward zero, saturating, a NaN giving 0 (section 3).
            (Ty::Float, Ty::Word) => vec![self.op2("fcvt.i.f.rtz", v[0])],
            (Ty::DWord, Ty::DWord) => v,
            (Ty::DWord, _) => vec![self.narrow(v[0], to)],
            (_, Ty::DWord) => vec![v[0], self.int(0)],
            // Narrowing keeps the low trits; widening keeps the value; a
            // pointer is its address.
            _ if from.trits() > to.trits() => vec![self.narrow(v[0], to)],
            _ => v,
        })
    }

    /// Registers for a value of `ty` that is never computed.
    fn value_as_never(&mut self, ty: &Ty, line: usize) -> R<Vec<Reg>> {
        let n = self.width_of(ty, line)?;
        Ok((0..n).map(|_| self.int(0)).collect())
    }

    fn assign(&mut self, op: Option<BinOp>, target: &Expr, value: &Expr, line: usize) -> R<()> {
        let ty = self.ty(target);
        if width(&ty).is_none() {
            return self.aggregate(line, format!("assigning a whole `{}`", self.show(&ty)));
        }
        // The value first, then the target's place (R37 M6).
        let vty = match op {
            Some(BinOp::Shl | BinOp::Shr) => Ty::Word,
            _ => ty.clone(),
        };
        let v = self.value_as(value, &vty)?;
        let loc = self.place(target)?;
        let v = match op {
            None => v,
            Some(op) => {
                let cur = self.read(&loc, &ty, line)?;
                self.arith(op, &ty, &cur, &v, line)?
            }
        };
        self.write(&loc, &ty, &v);
        Ok(())
    }

    // --- conditions ------------------------------------------------------------

    /// Jumps to `to` when the `bool` `e` is `when`, else falls through.
    pub(super) fn branch(&mut self, e: &Expr, to: &str, when: bool) -> R<()> {
        match &e.kind {
            ExprKind::Binary { op: op @ (BinOp::LogAnd | BinOp::LogOr), lhs, rhs } => {
                // `&&` jumps away on a false left side, `||` on a true one.
                let short = *op == BinOp::LogOr;
                if when == short {
                    self.branch(lhs, to, when)?;
                    self.branch(rhs, to, when)
                } else {
                    let skip = self.new_label();
                    self.branch(lhs, &skip, short)?;
                    self.branch(rhs, to, when)?;
                    self.label(&skip);
                    Ok(())
                }
            }
            ExprKind::Binary { op, lhs, rhs } if is_comparison(*op) => {
                let opty = self.operand_ty(lhs, rhs);
                let a = self.value_as(lhs, &opty)?;
                let b = self.value_as(rhs, &opty)?;
                self.compare(*op, &opty, &a, &b, to, when);
                Ok(())
            }
            ExprKind::Unary { op: UnOp::Not, expr } => self.branch(expr, to, !when),
            ExprKind::Bool(b) => {
                if *b == when {
                    self.emit(format!("j     {to}"));
                }
                Ok(())
            }
            _ => {
                let v = self.value_as(e, &Ty::Bool)?[0];
                let op = if when { "bgtz" } else { "blez" };
                self.emit(format!("{op:<5} {v}, {to}"));
                Ok(())
            }
        }
    }

    /// Jumps to `to` when `a op b` is `when`, for values of `ty`.
    pub(super) fn compare(
        &mut self,
        op: BinOp,
        ty: &Ty,
        a: &[Reg],
        b: &[Reg],
        to: &str,
        when: bool,
    ) {
        if *ty == Ty::Float {
            // A predicate is + true, - false, 0 with a NaN (isa.md 7.11),
            // so the opposite of `<` is not `>=`: the sense of the branch
            // flips instead.
            let (f, x, y, ne) = match op {
                BinOp::Eq => ("feq", a[0], b[0], false),
                BinOp::Ne => ("feq", a[0], b[0], true),
                BinOp::Lt => ("flt", a[0], b[0], false),
                BinOp::Le => ("fle", a[0], b[0], false),
                BinOp::Gt => ("flt", b[0], a[0], false),
                BinOp::Ge => ("fle", b[0], a[0], false),
                _ => unreachable!("a comparison"),
            };
            let t = self.op3(f, x, y);
            let jump = if when != ne { "bgtz" } else { "blez" };
            self.emit(format!("{jump:<5} {t}, {to}"));
            return;
        }
        let op = if when { op } else { inverse(op) };
        let b_op = match op {
            BinOp::Eq => "beq",
            BinOp::Ne => "bne",
            BinOp::Lt => "blt",
            BinOp::Le => "ble",
            BinOp::Gt => "bgt",
            BinOp::Ge => "bge",
            _ => unreachable!("a comparison"),
        };
        let (x, y) = if *ty == Ty::DWord { (self.dword_sign(a, b), "zero") } else { (a[0], b[0]) };
        self.emit(format!("{b_op:<5} {x}, {y}, {to}"));
    }
}

/// A `DWord` constant's low and high words (abi.md 1.1).
pub(crate) fn split_dword(v: i128) -> (i128, i128) {
    let lo = wrap(v, WORD_TRITS);
    (lo, (v - lo) / pow3(WORD_TRITS))
}

/// The operators that give a `bool` from two operands of one type.
fn is_comparison(op: BinOp) -> bool {
    matches!(op, BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge)
}

/// The comparison that holds exactly when `op` does not, on integers.
fn inverse(op: BinOp) -> BinOp {
    match op {
        BinOp::Eq => BinOp::Ne,
        BinOp::Ne => BinOp::Eq,
        BinOp::Lt => BinOp::Ge,
        BinOp::Ge => BinOp::Lt,
        BinOp::Le => BinOp::Gt,
        BinOp::Gt => BinOp::Le,
        _ => unreachable!("a comparison"),
    }
}

fn symbol(op: BinOp) -> &'static str {
    match op {
        BinOp::Div => "/",
        BinOp::Rem => "%",
        BinOp::Shl => "<<",
        BinOp::Shr => ">>",
        _ => "?",
    }
}
