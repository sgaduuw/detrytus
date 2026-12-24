//! Places (docs/tryst.md sections 4 and 7): where a local, a static, an
//! element or a pointer's target lives, and reading and writing it.
//! Indexing is checked: an index or slice bound out of range panics with
//! `index out of bounds`.

use super::{Loc, Lower, R, Reg, width};
use crate::check::{constant_index, is_there};
use crate::emit::symbol;
use crate::resolve::Def;
use crate::syntax::*;
use crate::types::Ty;

impl Lower<'_, '_> {
    /// Where place expression `e` leads; the expressions inside it (an
    /// index, a pointer) are evaluated on the way, the base first.
    pub(super) fn place(&mut self, e: &Expr) -> R<Loc> {
        match &e.kind {
            ExprKind::Path(_) => match self.t.program.uses[&e.id] {
                Def::Local(l) => Ok(self.locals[&l].clone()),
                Def::Static(s) => {
                    self.m.reached.insert(s);
                    let r = self.vreg();
                    self.emit(format!("la    {r}, {}", symbol(self.t, Def::Static(s))));
                    Ok(Loc::Mem(r, 0))
                }
                other => unreachable!("a place, not {other:?}"),
            },
            ExprKind::Unary { op: UnOp::Deref, expr }
                if self.t.adts.boxed(&self.ty(expr)).is_some() =>
            {
                let header = self.memory(expr)?;
                let p = self.header(header, &self.ty(expr), "at");
                Ok(Loc::Mem(p, 0))
            }
            ExprKind::Unary { op: UnOp::Deref, expr } => {
                let p = self.value_as(expr, &self.ty(expr))?[0];
                Ok(Loc::Mem(p, 0))
            }
            // The struct is its field, in a register or in memory.
            ExprKind::Field { expr, .. } if self.t.is_one_word(&self.ty(expr)) => {
                if is_there(self.t, expr) {
                    self.place(expr)
                } else {
                    Ok(Loc::Regs(self.value(expr)?))
                }
            }
            ExprKind::Field { expr, name } => {
                let (b, o) = self.memory(expr)?;
                let (fields, offsets) = self.struct_fields(&self.ty(expr));
                let i = fields.iter().position(|f| f.name == *name).expect("the checker's field");
                Ok(Loc::Mem(b, o + i128::from(offsets[i])))
            }
            ExprKind::TupleField { expr, index } => {
                let (b, o) = self.memory(expr)?;
                let Ty::Tuple(ts) = self.ty(expr) else { unreachable!("only tuples have `.0`") };
                Ok(Loc::Mem(b, o + i128::from(self.t.tuple_layout(&ts).0[*index as usize])))
            }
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

    /// Reads a value of `ty`, a scalar, from `loc`: a copy, so a later
    /// write to the place does not change it.
    pub(super) fn read(&mut self, loc: &Loc, ty: &Ty) -> Vec<Reg> {
        let n = width(self.t, ty).expect("an aggregate is copied, not read into registers");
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
        out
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

    /// The label the bounds checks jump to.
    fn oob(&mut self) -> String {
        self.panic_label("oob", "index out of bounds")
    }

    /// The memory of `e`, an aggregate: where it is, or a temporary
    /// filled from it.
    pub(super) fn memory(&mut self, e: &Expr) -> R<(Reg, i128)> {
        let loc = if is_there(self.t, e) {
            self.place(e)?
        } else {
            let ty = self.ty(e);
            let loc = self.allocate(&ty);
            self.init_at(&loc, &ty, e)?;
            loc
        };
        match loc {
            Loc::Mem(b, o) => Ok((b, o)),
            Loc::Regs(_) => unreachable!("an aggregate lives in memory"),
        }
    }

    /// `base[index]`, an element; or `base[lo..hi]`, a slice, as its two
    /// registers.
    fn index(&mut self, base: &Expr, index: &Expr) -> R<Loc> {
        let (elem, row) = match self.ty(base) {
            Ty::Array(elem, n) => (*elem, Row::At(self.memory(base)?, Len::Const(i128::from(n)))),
            Ty::Slice(elem) => {
                let s = self.value(base)?;
                (*elem, Row::At((s[0], 0), Len::Reg(s[1])))
            }
            ty => {
                let elem = self.t.adts.row(&ty).expect("the checker's array, slice or `Vec`");
                (elem.clone(), Row::Header(self.memory(base)?, ty.clone()))
            }
        };
        let text = self.t.adts.is_string(&self.ty(base));
        let size = i128::from(self.t.layout(&elem).size);
        if let ExprKind::Range { lo, hi } = &index.kind {
            return self.slice(row, size, text, lo.as_deref(), hi.as_deref());
        }
        if let (Some(k), Row::At((b, o), Len::Const(n))) = (constant_index(self.t, index), &row)
            && (0..*n).contains(&k)
        {
            return Ok(Loc::Mem(b, o + k * size));
        }
        let i = self.value_as(index, &Ty::Word)?[0];
        let ((b, o), len) = self.row(row);
        let oob = self.oob();
        self.emit(format!("bltz  {i}, {oob}"));
        let n = self.len_reg(&len);
        self.emit(format!("bge   {i}, {n}, {oob}"));
        let at = self.offset(b, i, size);
        Ok(Loc::Mem(at, o))
    }

    /// Where a row is and how long. A `Vec`'s is read here, once the
    /// index is known: working it out may have grown the `Vec`.
    fn row(&mut self, row: Row) -> ((Reg, i128), Len) {
        match row {
            Row::At(at, len) => (at, len),
            Row::Header((base, off), ty) if self.t.adts.is_string(&ty) => {
                let (fields, offsets) = self.struct_fields(&ty);
                let inner = (base, off + i128::from(offsets[0]));
                self.row(Row::Header(inner, fields[0].ty.clone()))
            }
            Row::Header(header, ty) => {
                let at = self.header(header, &ty, "at");
                let len = self.header(header, &ty, "len");
                ((at, 0), Len::Reg(len))
            }
        }
    }

    /// Field `name`, one word, of the `Vec` or `Box` of type `ty` at
    /// `base + off`.
    fn header(&mut self, (base, off): (Reg, i128), ty: &Ty, name: &str) -> Reg {
        let (fields, offsets) = self.struct_fields(ty);
        let i = fields.iter().position(|f| f.name == name).expect("the library's field");
        let r = self.vreg();
        self.emit(format!("lw    {r}, {}({base})", off + i128::from(offsets[i])));
        r
    }

    /// `[lo..hi]` of the elements of `row`, `size` trytes each; of a
    /// `String`'s, `text`, only between characters.
    fn slice(
        &mut self,
        row: Row,
        size: i128,
        text: bool,
        lo: Option<&Expr>,
        hi: Option<&Expr>,
    ) -> R<Loc> {
        let cuts = [lo.is_some(), hi.is_some()];
        let lo = match lo {
            Some(x) => self.value_as(x, &Ty::Word)?[0],
            None => self.int(0),
        };
        let hi = match hi {
            Some(x) => Some(self.value_as(x, &Ty::Word)?[0]),
            None => None,
        };
        let ((b, o), len) = self.row(row);
        let hi = match hi {
            Some(r) => r,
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
        if text {
            for (at, _) in [lo, hi].into_iter().zip(cuts).filter(|(_, cut)| *cut) {
                self.between_characters(first, at);
            }
        }
        let count = self.vreg();
        self.emit(format!("sub   {count}, {hi}, {lo}"));
        Ok(Loc::Regs(vec![addr, count]))
    }

    /// Panics unless tryte `i` of the text at `first` starts a character,
    /// or is its end: the one before it is no lead (section 10).
    fn between_characters(&mut self, first: Reg, i: Reg) {
        let bad = self.panic_label("cut", "not a character boundary");
        let ok = self.new_label();
        self.emit(format!("beqz  {i}, {ok}"));
        let at = self.offset(first, i, 1);
        let before = self.vreg();
        self.emit(format!("lt    {before}, -1({at})"));
        self.emit(format!("bltz  {before}, {bad}"));
        self.label(&ok);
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
}

/// Held in one tryte (abi.md 1.1): loaded with `lt`, stored with `st`.
fn tryte_sized(ty: &Ty) -> bool {
    matches!(ty, Ty::Bool | Ty::Trit | Ty::Tryte)
}

/// The elements indexed: where they are and how many, or the `Vec`, by
/// its address and type, that tells.
enum Row {
    At((Reg, i128), Len),
    Header((Reg, i128), Ty),
}

/// How many elements: an array's, known, or a slice's, in a register.
enum Len {
    Const(i128),
    Reg(Reg),
}
