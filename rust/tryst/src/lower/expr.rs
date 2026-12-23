//! Expressions on scalars (docs/tryst.md sections 3 and 4): literals,
//! operators, conversions and conditions. Integer arithmetic wraps as the
//! machine's does; a `Tryte` result is cut back to nine trits. In a test
//! build `+ - *` on an integer panic instead where they would wrap
//! (section 21). A `bool` is +1 or -1 (abi.md 1.1). A `DWord` is two
//! words, low first (R19).

use super::{Loc, Lower, R, Reg, width, words};
use crate::check::is_place;
use crate::consts::{FALSE, TRUE, pow3, wrap};
use crate::resolve::Def;
use crate::syntax::*;
use crate::types::{TRYTE_TRITS, Ty, WORD_TRITS};

impl Lower<'_, '_> {
    /// `e`'s value in registers: none for `()` and for what never
    /// finishes, one for a scalar, two for a `DWord` or a slice, and for
    /// an aggregate the address of a temporary of its own.
    pub(super) fn value(&mut self, e: &Expr) -> R<Vec<Reg>> {
        let ty = self.ty(e);
        if width(&ty).is_none()
            && !matches!(
                e.kind,
                ExprKind::If { .. }
                    | ExprKind::IfLet { .. }
                    | ExprKind::Match { .. }
                    | ExprKind::Block(_)
                    | ExprKind::Unsafe(_)
            )
        {
            return self.temporary(e);
        }
        if is_place(self.t, e) {
            let loc = self.place(e)?;
            return Ok(self.read(&loc, &ty));
        }
        // The kinds that chain, which alone reach the parser's 1,000
        // levels (R30), are here; the rest nest through its 128-level
        // limit and are in `other_value`. So a level of a chain costs only
        // this small frame, not every kind's locals, which a debug build
        // does not share (detrytus #164).
        match &e.kind {
            ExprKind::Binary { op, lhs, rhs } => self.binary(e, *op, lhs, rhs),
            ExprKind::Cast { expr, .. } => self.cast(expr, &ty),
            ExprKind::Call { callee, args } => self.call(e, callee, args, None),
            ExprKind::MethodCall { recv, args, .. } => self.method_call(e, recv, args, None),
            ExprKind::Field { .. }
            | ExprKind::TupleField { .. }
            | ExprKind::Index { .. }
            | ExprKind::Unary { op: UnOp::Deref, .. } => {
                // Their base is a temporary: a field or element of an
                // aggregate value, or what a box holds.
                let loc = self.place(e)?;
                Ok(self.read(&loc, &ty))
            }
            ExprKind::Try(x) => match self.try_payload(e, x)? {
                Some(part) => Ok(self.read(&part, &ty)),
                None => Ok(Vec::new()),
            },
            _ if width(&ty).is_none() => self.branch_value(e, &ty),
            _ => self.other_value(e, &ty),
        }
    }

    /// The aggregate a branch or a block gives, where it made it.
    #[inline(never)]
    fn branch_value(&mut self, e: &Expr, ty: &Ty) -> R<Vec<Reg>> {
        let v = self.other_value(e, ty)?;
        if let Some(&at) = v.first() {
            self.made(e, &Loc::Mem(at, 0));
        }
        Ok(v)
    }

    #[inline(never)]
    fn other_value(&mut self, e: &Expr, ty: &Ty) -> R<Vec<Reg>> {
        let ty = ty.clone();
        // A function named as a value keeps nothing (abi.md 2.6).
        if let Ty::FnItem(..) = ty {
            return Ok(Vec::new());
        }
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
            ExprKind::Path(_) => match self.t.program.uses[&e.id] {
                Def::Const(c) => match self.t.consts.get(&c) {
                    Some(v) => self.literal(*v, &ty),
                    None => vec![self.float_const(c)],
                },
                Def::Builtin("Trit::Neg") => vec![self.int(-1)],
                Def::Builtin("Trit::Zero") => vec![self.int(0)],
                Def::Builtin("Trit::Pos") => vec![self.int(1)],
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
            ExprKind::Assign { op, target, value } => {
                self.assign(e, *op, target, value)?;
                Vec::new()
            }
            ExprKind::Range { .. } => unreachable!("the checker keeps ranges in indices and `for`"),
            ExprKind::StructLit { .. }
            | ExprKind::Closure { .. }
            | ExprKind::Array(_)
            | ExprKind::Repeat { .. }
            | ExprKind::Tuple(_)
            | ExprKind::GenericPath { .. } => {
                unreachable!("an aggregate, built in a temporary above")
            }
            ExprKind::IfLet { pat, scrutinee, then, otherwise } => {
                self.if_let(e, pat, scrutinee, then, otherwise.as_ref())?
            }
            ExprKind::WhileLet { pat, scrutinee, body } => {
                self.while_let(pat, scrutinee, body)?;
                Vec::new()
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
                self.for_loop(e, *var_id, iter, body)?;
                Vec::new()
            }
            ExprKind::Match { scrutinee, arms } => self.match_expr(e, scrutinee, arms)?,
            ExprKind::Block(b) | ExprKind::Unsafe(b) => self.block(b)?,
            ExprKind::Return(v) => {
                self.return_expr(e, v.as_deref())?;
                Vec::new()
            }
            ExprKind::Break => {
                self.break_or_continue(e, true);
                Vec::new()
            }
            ExprKind::Continue => {
                self.break_or_continue(e, false);
                Vec::new()
            }
            ExprKind::Binary { .. }
            | ExprKind::Cast { .. }
            | ExprKind::Call { .. }
            | ExprKind::MethodCall { .. }
            | ExprKind::Field { .. }
            | ExprKind::TupleField { .. }
            | ExprKind::Index { .. }
            | ExprKind::Try(_) => unreachable!("a chain's kind, which `value` takes"),
        })
    }

    /// `e`'s value as a `ty`: what never finishes gets registers anyway,
    /// so the code after it, which never runs, has operands.
    pub(super) fn value_as(&mut self, e: &Expr, ty: &Ty) -> R<Vec<Reg>> {
        let mut v = self.value(e)?;
        while v.len() < words(ty) {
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
    pub(super) fn narrow(&mut self, r: Reg, ty: &Ty) -> Reg {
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

    pub(super) fn negate(&mut self, ty: &Ty, x: &[Reg]) -> Vec<Reg> {
        match ty {
            Ty::Float => vec![self.op3("fsub", "zero", x[0])],
            _ => x.iter().map(|r| self.op2("neg", r)).collect(),
        }
    }

    fn binary(&mut self, e: &Expr, op: BinOp, lhs: &Expr, rhs: &Expr) -> R<Vec<Reg>> {
        let ty = self.ty(e);
        if op.is_comparison() || matches!(op, BinOp::LogAnd | BinOp::LogOr | BinOp::Cmp) {
            return self.compared(e, op, lhs, rhs);
        }
        // Both operands never finish: the left one stops first.
        if ty == Ty::Never {
            self.value(lhs)?;
            return Ok(Vec::new());
        }
        let a = self.value_as(lhs, &ty)?;
        let count = if matches!(op, BinOp::Shl | BinOp::Shr) { Ty::Word } else { ty.clone() };
        let b = self.value_as(rhs, &count)?;
        Ok(self.operator(op, &ty, &a, &b))
    }

    /// A comparison, `&&`, `||` or `<=>`, kept apart from `binary` for
    /// the frame of a chain of sums (detrytus #164).
    #[inline(never)]
    fn compared(&mut self, e: &Expr, op: BinOp, lhs: &Expr, rhs: &Expr) -> R<Vec<Reg>> {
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
                if width(&opty).is_none() {
                    let (a, b) = (self.memory(lhs)?, self.memory(rhs)?);
                    return Ok(vec![self.three_way_at(&opty, a, b)]);
                }
                let a = self.value_as(lhs, &opty)?;
                let b = self.value_as(rhs, &opty)?;
                Ok(vec![self.three_way(&opty, &a, &b)])
            }
            _ => unreachable!("arithmetic, which `binary` takes"),
        }
    }

    /// The type two compared operands share; either may never finish,
    /// and when both never do, `Word` gives the dead code its operands.
    fn operand_ty(&self, lhs: &Expr, rhs: &Expr) -> Ty {
        match (self.ty(lhs), self.ty(rhs)) {
            (Ty::Never, Ty::Never) => Ty::Word,
            (Ty::Never, t) | (t, _) => t,
        }
    }

    /// `a op b` as the operator gives it: as `arith`, but in a test build
    /// `+ - *` on an integer panic where the exact result is out of range
    /// (section 21).
    fn operator(&mut self, op: BinOp, ty: &Ty, a: &[Reg], b: &[Reg]) -> Vec<Reg> {
        if !(self.m.trap_overflow
            && ty.is_int()
            && matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul))
        {
            return self.arith(op, ty, a, b);
        }
        let (r, over) = self.overflowing(op, ty, a, b);
        let to = self.panic_label("overflow", "arithmetic overflow");
        self.emit(format!("bnez  {over}, {to}"));
        r
    }

    /// `a op b` for `+ - *` on an integer type `ty`, wrapped as `arith`
    /// gives it, and a register that is non-zero exactly when the exact
    /// result is out of `ty`'s range.
    pub(super) fn overflowing(
        &mut self,
        op: BinOp,
        ty: &Ty,
        a: &[Reg],
        b: &[Reg],
    ) -> (Vec<Reg>, Reg) {
        match (ty, op) {
            (Ty::DWord, _) => self.dword_overflowing(op, a, b),
            // A Tryte's sum, difference or product is exact in a word, and
            // out of range where cutting it to nine trits changes it.
            (Ty::Tryte, _) => {
                let f = match op {
                    BinOp::Add => "add",
                    BinOp::Sub => "sub",
                    BinOp::Mul => "mul",
                    _ => unreachable!("+ - * overflow"),
                };
                let r = self.op3(f, a[0], b[0]);
                let n = self.narrow(r, ty);
                (vec![n], self.op3("sub", r, n))
            }
            (_, BinOp::Add) => {
                let (r, carry) = self.add_carry(a[0], b[0]);
                (vec![r], carry)
            }
            // Negation is exact in a balanced range.
            (_, BinOp::Sub) => {
                let nb = self.op2("neg", b[0]);
                let (r, carry) = self.add_carry(a[0], nb);
                (vec![r], carry)
            }
            // The 54-trit product is `mulh × 3^27 + mul` (isa.md 7.1), so
            // it fits a word exactly when its high word is 0.
            (_, BinOp::Mul) => (vec![self.op3("mul", a[0], b[0])], self.op3("mulh", a[0], b[0])),
            _ => unreachable!("+ - * overflow"),
        }
    }

    /// The word sum `x + y`, wrapped, and its carry, the Trit it wrapped by
    /// (`x + y` is `sum + carry × 3^27`): `tcons(sign(x), cmp(y, sum))`.
    /// With `x` positive the sum fell below `y` exactly when it wrapped
    /// down from above the range, and the other way with `x` negative.
    pub(super) fn add_carry(&mut self, x: Reg, y: Reg) -> (Reg, Reg) {
        let sum = self.op3("add", x, y);
        let sign = self.op3("cmp", x, "zero");
        let fell = self.op3("cmp", y, sum);
        (sum, self.op3("tcons", sign, fell))
    }

    /// `a op b` on values of `ty` (a shift's count is a `Word`).
    pub(super) fn arith(&mut self, op: BinOp, ty: &Ty, a: &[Reg], b: &[Reg]) -> Vec<Reg> {
        if *ty == Ty::Float {
            let f = match op {
                BinOp::Add => "fadd",
                BinOp::Sub => "fsub",
                BinOp::Mul => "fmul",
                BinOp::Div => "fdiv",
                _ => unreachable!("the checker allows + - * / on floats"),
            };
            return vec![self.op3(f, a[0], b[0])];
        }
        if *ty == Ty::DWord {
            return self.dword_arith(op, a, b);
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
        vec![match op {
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Shl | BinOp::Shr => self.narrow(r, ty),
            _ => r,
        }]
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

    fn cast(&mut self, x: &Expr, to: &Ty) -> R<Vec<Reg>> {
        let from = self.ty(x);
        let v = self.value_as(x, &from)?;
        if from == Ty::Never {
            return Ok((0..words(to)).map(|_| self.int(0)).collect());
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

    fn assign(&mut self, e: &Expr, op: Option<BinOp>, target: &Expr, value: &Expr) -> R<()> {
        let ty = self.ty(target);
        if width(&ty).is_none() {
            // The whole value first, in a temporary, since it may read
            // the target (R37 M6).
            let v = self.value(value)?;
            let loc = self.place(target)?;
            self.drop_old(e.id, &loc, &ty);
            if let Some(&addr) = v.first() {
                self.copy(&loc, &Loc::Mem(addr, 0), &ty);
            }
            return Ok(());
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
                let cur = self.read(&loc, &ty);
                self.operator(op, &ty, &cur, &v)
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
            ExprKind::Binary { op, lhs, rhs } if op.is_comparison() => {
                let opty = self.operand_ty(lhs, rhs);
                if width(&opty).is_none() {
                    let (a, b) = (self.memory(lhs)?, self.memory(rhs)?);
                    self.compare_at(*op, &opty, a, b, to, when);
                    return Ok(());
                }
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
