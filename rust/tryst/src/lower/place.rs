//! Places (docs/tryst.md sections 4 and 7): where a local, a static, an
//! element or a pointer's target lives, and reading and writing it.
//! Indexing is checked: an index or slice bound out of range panics with
//! `index out of bounds`.

use super::{Loc, Lower, R, Reg, width};
use crate::emit::symbol;
use crate::resolve::Def;
use crate::syntax::*;
use crate::types::Ty;

/// A place expression: a local or static, an element or field of a
/// place or temporary, or `*p` (as `crate::flow` has it).
pub(super) fn is_place(t: &crate::check::Typed, e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Path(_) => {
            matches!(t.program.uses.get(&e.id), Some(Def::Local(_) | Def::Static(_)))
        }
        ExprKind::Field { expr, .. } | ExprKind::Index { expr, .. } => is_place(t, expr),
        ExprKind::Unary { op: UnOp::Deref, .. } => true,
        _ => false,
    }
}

impl Lower<'_, '_> {
    /// Where place expression `e` leads; the expressions inside it (an
    /// index, a pointer) are evaluated on the way, the base first.
    pub(super) fn place(&mut self, e: &Expr) -> R<Loc> {
        match &e.kind {
            ExprKind::Path(_) => match self.t.program.uses[&e.id] {
                Def::Local(l) => Ok(self.locals[&l].clone()),
                Def::Static(s) => {
                    let r = self.vreg();
                    self.emit(format!("la    {r}, {}", symbol(self.t, Def::Static(s))));
                    Ok(Loc::Mem(r, 0))
                }
                other => unreachable!("a place, not {other:?}"),
            },
            ExprKind::Unary { op: UnOp::Deref, expr } => {
                let p = self.value_as(expr, &self.ty(expr))?[0];
                Ok(Loc::Mem(p, 0))
            }
            ExprKind::Field { .. } => self.aggregate(e.line, "a field"),
            ExprKind::Index { expr, index } => self.index(expr, index),
            _ => unreachable!("only a place has a place"),
        }
    }

    /// The address of place `e`, for an `inout` argument or a borrowed
    /// aggregate.
    pub(super) fn address(&mut self, e: &Expr) -> R<Reg> {
        let Loc::Mem(base, off) = self.place(e)? else {
            unreachable!("a place passed inout, or an aggregate, lives in memory")
        };
        let r = self.vreg();
        self.emit(format!("addi  {r}, {base}, {off}"));
        Ok(r)
    }

    /// Reads a value of `ty` from `loc`: a copy, so a later write to the
    /// place does not change it.
    pub(super) fn read(&mut self, loc: &Loc, ty: &Ty, line: usize) -> R<Vec<Reg>> {
        let n = self.width_of(ty, line)?;
        let out = self.vregs(n);
        match loc {
            Loc::Regs(rs) => {
                for (o, r) in out.iter().zip(rs) {
                    self.emit(format!("mv    {o}, {r}"));
                }
            }
            Loc::Mem(base, off) => {
                for (k, o) in out.iter().enumerate() {
                    let op = if tryte_sized(ty) { "lt" } else { "lw" };
                    self.emit(format!("{op}    {o}, {}({base})", off + 3 * k as i128));
                }
            }
        }
        Ok(out)
    }

    /// Writes `v`, a value of `ty`, to `loc`. A value in a register is
    /// always in its type's range, so `st` keeps all of a tryte-sized one.
    pub(super) fn write(&mut self, loc: &Loc, ty: &Ty, v: &[Reg]) {
        match loc {
            Loc::Regs(rs) => {
                for (r, x) in rs.iter().zip(v) {
                    self.emit(format!("mv    {r}, {x}"));
                }
            }
            Loc::Mem(base, off) => {
                for (k, x) in v.iter().enumerate() {
                    let op = if tryte_sized(ty) { "st" } else { "sw" };
                    self.emit(format!("{op}    {x}, {}({base})", off + 3 * k as i128));
                }
            }
        }
    }

    /// The label the bounds checks jump to, made on first use; the
    /// function ends with the panic there.
    fn oob(&mut self) -> String {
        if self.oob.is_none() {
            self.oob = Some(format!("{}$oob", self.sym));
        }
        self.oob.clone().expect("set above")
    }

    /// An array's memory: its place, or a temporary filled from `e`.
    pub(super) fn array_base(&mut self, e: &Expr) -> R<(Reg, i128)> {
        let loc = if is_place(self.t, e) {
            self.place(e)?
        } else {
            let ty = self.ty(e);
            let loc = self.allocate(&ty);
            self.init_at(&loc, &ty, e)?;
            loc
        };
        match loc {
            Loc::Mem(b, o) => Ok((b, o)),
            Loc::Regs(_) => unreachable!("an array lives in memory"),
        }
    }

    /// `base[index]`, an element; or `base[lo..hi]`, a slice, as its two
    /// registers.
    fn index(&mut self, base: &Expr, index: &Expr) -> R<Loc> {
        let (elem, (b, o), len) = match self.ty(base) {
            Ty::Array(elem, n) => (*elem, self.array_base(base)?, Len::Const(i128::from(n))),
            Ty::Slice(elem) => {
                let s = self.value(base)?;
                (*elem, (s[0], 0), Len::Reg(s[1]))
            }
            other => unreachable!("only arrays and slices are indexed, not {other:?}"),
        };
        let size = i128::from(self.t.adts.layout(&elem).size);
        if let ExprKind::Range { lo, hi } = &index.kind {
            return self.slice((b, o), len, size, lo.as_deref(), hi.as_deref());
        }
        if let (Some(k), Len::Const(n)) = (self.constant(index), &len)
            && (0..*n).contains(&k)
        {
            return Ok(Loc::Mem(b, o + k * size));
        }
        let i = self.value_as(index, &Ty::Word)?[0];
        let oob = self.oob();
        self.emit(format!("bltz  {i}, {oob}"));
        let n = self.len_reg(&len);
        self.emit(format!("bge   {i}, {n}, {oob}"));
        let at = self.offset(b, i, size);
        Ok(Loc::Mem(at, o))
    }

    /// `[lo..hi]` of `len` elements of `size` trytes from `b + o`.
    fn slice(
        &mut self,
        (b, o): (Reg, i128),
        len: Len,
        size: i128,
        lo: Option<&Expr>,
        hi: Option<&Expr>,
    ) -> R<Loc> {
        let lo = match lo {
            Some(x) => self.value_as(x, &Ty::Word)?[0],
            None => self.int(0),
        };
        let hi = match hi {
            Some(x) => self.value_as(x, &Ty::Word)?[0],
            None => self.len_reg(&len),
        };
        let oob = self.oob();
        let n = self.len_reg(&len);
        self.emit(format!("bltz  {lo}, {oob}"));
        self.emit(format!("blt   {hi}, {lo}, {oob}"));
        self.emit(format!("bgt   {hi}, {n}, {oob}"));
        let first = self.vreg();
        self.emit(format!("addi  {first}, {b}, {o}"));
        let addr = self.offset(first, lo, size);
        let count = self.vreg();
        self.emit(format!("sub   {count}, {hi}, {lo}"));
        Ok(Loc::Regs(vec![addr, count]))
    }

    fn len_reg(&mut self, len: &Len) -> Reg {
        match len {
            Len::Const(n) => self.int(*n),
            Len::Reg(r) => r,
        }
    }

    /// `base + i * size`.
    fn offset(&mut self, base: Reg, i: Reg, size: i128) -> Reg {
        let scaled = match size {
            1 => i,
            3 => {
                let s = self.vreg();
                self.emit(format!("shi   {s}, {i}, 1"));
                s
            }
            _ => {
                let k = self.int(size);
                let s = self.vreg();
                self.emit(format!("mul   {s}, {i}, {k}"));
                s
            }
        };
        let at = self.vreg();
        self.emit(format!("add   {at}, {base}, {scaled}"));
        at
    }

    /// An index known at compile time: a literal or a `const`, as
    /// `crate::flow` tells constant indices apart.
    pub(super) fn constant(&self, e: &Expr) -> Option<i128> {
        match &e.kind {
            ExprKind::Int(v) => Some(*v),
            ExprKind::Char(c) => Some(i128::from(*c)),
            ExprKind::Unary { op: UnOp::Neg, expr } => self.constant(expr).map(|v| -v),
            ExprKind::Path(_) => match self.t.program.uses.get(&e.id) {
                Some(Def::Const(c)) => self.t.consts.get(c).copied(),
                _ => None,
            },
            _ => None,
        }
    }

    /// Fills the memory at `loc` with `e`, a value of `ty`: an array
    /// literal element by element, a repeat with one value, a scalar.
    pub(super) fn init_at(&mut self, loc: &Loc, ty: &Ty, e: &Expr) -> R<()> {
        let Loc::Mem(base, off) = *loc else { unreachable!("filled in memory") };
        match (&e.kind, ty) {
            (ExprKind::Array(elems), Ty::Array(et, _)) => {
                let size = i128::from(self.t.adts.layout(et).size);
                for (k, x) in elems.iter().enumerate() {
                    self.init_at(&Loc::Mem(base, off + k as i128 * size), et, x)?;
                }
                Ok(())
            }
            (ExprKind::Repeat { elem, .. }, Ty::Array(et, n)) => {
                if width(et).is_none() {
                    return self.aggregate(e.line, "repeating an array or other aggregate");
                }
                let v = self.value_as(elem, et)?;
                self.fill(base, off, et, &v, *n);
                Ok(())
            }
            _ if width(ty).is_some() => {
                let v = self.value_as(e, ty)?;
                self.write(loc, ty, &v);
                Ok(())
            }
            _ => self.aggregate(e.line, format!("copying a `{}`", self.show(ty))),
        }
    }

    /// `n` copies of `v`, a value of `ty`, from `base + off` up.
    fn fill(&mut self, base: Reg, off: i128, ty: &Ty, v: &[Reg], n: i64) {
        let size = i128::from(self.t.adts.layout(ty).size);
        // A few stores beat a loop's overhead.
        const UNROLL: i64 = 8;
        if n <= UNROLL {
            for k in 0..n {
                self.write(&Loc::Mem(base, off + i128::from(k) * size), ty, v);
            }
            return;
        }
        let (p, count, head) = (self.vreg(), self.vreg(), self.new_label());
        self.emit(format!("addi  {p}, {base}, {off}"));
        self.emit(format!("li    {count}, {n}"));
        self.label(&head);
        self.write(&Loc::Mem(p, 0), ty, v);
        self.emit(format!("addi  {p}, {p}, {size}"));
        self.emit(format!("addi  {count}, {count}, -1"));
        self.emit(format!("bgtz  {count}, {head}"));
    }
}

/// Held in one tryte (abi.md 1.1): loaded with `lt`, stored with `st`.
fn tryte_sized(ty: &Ty) -> bool {
    matches!(ty, Ty::Bool | Ty::Trit | Ty::Tryte)
}

/// How many elements: an array's, known, or a slice's, in a register.
enum Len {
    Const(i128),
    Reg(Reg),
}
