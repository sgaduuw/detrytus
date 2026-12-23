//! Structs, enums, tuples and arrays in memory (docs/tryst.md sections 3
//! and 16, abi.md 1.2 and 1.3): built where they are wanted, field by
//! field, and copied byte for byte, which is what a move is: what it was
//! moved from is not dropped (`drop`). A generic struct's or enum's fields are
//! laid out at its type arguments.

use super::{Loc, Lower, R, Reg, width};
use crate::check::{Typed, is_place};
use crate::resolve::Def;
use crate::syntax::*;
use crate::types::{Field, Ty};

/// The fields of the struct `ty`, at its type arguments, and their
/// offsets from its address.
pub(crate) fn struct_fields(t: &Typed, ty: &Ty) -> (Vec<Field>, Vec<i64>) {
    let Ty::Adt(s, args) = ty else { unreachable!("a struct, not {ty:?}") };
    (at_args(t, &t.adts.structs[s], args), t.struct_layout(*s, args).0)
}

/// The fields of variant `i` of the enum `ty`, at its type arguments, and
/// their offsets from its address.
pub(crate) fn variant_fields(t: &Typed, ty: &Ty, i: usize) -> (Vec<Field>, Vec<i64>) {
    let Ty::Adt(e, args) = ty else { unreachable!("an enum, not {ty:?}") };
    (at_args(t, &t.adts.enums[e][i], args), t.enum_layout(*e, args).payloads.swap_remove(i))
}

/// `fields`, written in their type's parameters, at `args`: the types
/// their layout has them at (`Typed::field_types`).
fn at_args(t: &Typed, fields: &[Field], args: &[Ty]) -> Vec<Field> {
    let tys = t.field_types(fields, args);
    fields.iter().zip(tys).map(|(f, ty)| Field { ty, ..f.clone() }).collect()
}

/// At most this many words, or trytes for an aggregate of trytes, are
/// copied a load and a store at a time; more are one `tmove`, which
/// costs about four instructions to set up.
const COPY_UNROLL: i64 = 4;

/// At most this many elements of a repeat are written one by one; more
/// take a loop, whose overhead a few stores beat.
const FILL_UNROLL: i64 = 8;

/// At least this many elements of a repeat that `tfill` can write (its
/// trytes all alike: of zeros, or of a tryte each) are one `tfill`, which
/// costs three instructions with its setup; fewer are stores, one an
/// element and a constant.
const TFILL_MIN: i64 = 3;

impl Lower<'_, '_> {
    /// The address of `loc`, in a register.
    pub(super) fn address_of(&mut self, loc: &Loc) -> Reg {
        let Loc::Mem(base, off) = *loc else { unreachable!("an address of memory") };
        let r = self.vreg();
        self.emit(format!("addi  {r}, {base}, {off}"));
        r
    }

    /// `e` as an aggregate value: the address of a temporary of its own
    /// that it is built in.
    pub(super) fn temporary(&mut self, e: &Expr) -> R<Vec<Reg>> {
        let ty = self.ty(e);
        let loc = self.allocate(&ty);
        self.init_at(&loc, &ty, e)?;
        Ok(vec![self.address_of(&loc)])
    }

    /// Fills the memory at `loc` with `e`, a value of `ty`. The memory is
    /// the expression's alone (a new local, a temporary, a result the
    /// caller made room for), so an aggregate is built in it directly.
    pub(super) fn init_at(&mut self, loc: &Loc, ty: &Ty, e: &Expr) -> R<()> {
        let Loc::Mem(..) = *loc else { unreachable!("filled in memory") };
        if self.ty(e) == Ty::Never {
            self.value(e)?;
            return Ok(());
        }
        if width(ty).is_some() {
            let v = self.value_as(e, ty)?;
            self.write(loc, ty, &v);
            return Ok(());
        }
        // A call's result, which a chain of calls builds at each level, is
        // here, and the rest in `init_other_at`, for this frame's size
        // (detrytus #164).
        let call = match &e.kind {
            ExprKind::Call { callee, .. } => {
                !matches!(self.t.program.uses.get(&callee.id), Some(Def::Variant(..)))
            }
            kind => matches!(kind, ExprKind::MethodCall { .. }),
        };
        match &e.kind {
            ExprKind::Call { callee, args } if call => self.call(e, callee, args, Some(loc)),
            ExprKind::MethodCall { recv, args, .. } => self.method_call(e, recv, args, Some(loc)),
            _ => self.init_other_at(loc, ty, e).map(|()| Vec::new()),
        }?;
        self.made(e, loc);
        Ok(())
    }

    #[inline(never)]
    fn init_other_at(&mut self, loc: &Loc, ty: &Ty, e: &Expr) -> R<()> {
        let Loc::Mem(base, off) = *loc else { unreachable!("filled in memory") };
        if is_place(self.t, e) {
            let src = self.place(e)?;
            self.copy(loc, &src, ty);
            return Ok(());
        }
        match (&e.kind, ty) {
            (ExprKind::Array(elems), Ty::Array(et, _)) => {
                let size = i128::from(self.t.layout(et).size);
                for (k, x) in elems.iter().enumerate() {
                    self.init_at(&Loc::Mem(base, off + k as i128 * size), et, x)?;
                }
            }
            (ExprKind::Repeat { elem, .. }, Ty::Array(et, n)) => {
                if width(et).is_some() {
                    let v = self.value_as(elem, et)?;
                    let zero = matches!(elem.kind, ExprKind::Int(0));
                    self.fill(base, off, et, &v, *n, zero);
                } else if *n > 0 {
                    self.init_at(&Loc::Mem(base, off), et, elem)?;
                    self.repeat(base, off, et, *n);
                } else {
                    // No elements, but `elem` is still evaluated, as a
                    // scalar one is: into a temporary nothing reads.
                    let tmp = self.allocate(et);
                    self.init_at(&tmp, et, elem)?;
                }
            }
            (ExprKind::StructLit { fields, .. }, _) => match self.t.program.uses[&e.id] {
                Def::Struct(_) => {
                    let (defs, offsets) = self.struct_fields(ty);
                    self.fields_at(base, off, &defs, &offsets, fields)?;
                }
                Def::Variant(_, i) => {
                    self.tag_at(base, off, ty, i);
                    let (defs, payload) = self.variant_fields(ty, i);
                    self.fields_at(base, off, &defs, &payload, fields)?;
                }
                other => unreachable!("the checker gives a struct or variant, not {other:?}"),
            },
            (ExprKind::Path(_) | ExprKind::GenericPath { .. }, _) => {
                let Def::Variant(_, i) = self.t.program.uses[&e.id] else {
                    unreachable!("an aggregate path that is not a place is a unit variant")
                };
                self.tag_at(base, off, ty, i);
            }
            (ExprKind::Call { callee, args }, _) => match self.t.program.uses[&callee.id] {
                Def::Variant(_, i) => {
                    // Each value straight into its field, left to right.
                    self.tag_at(base, off, ty, i);
                    let (defs, payload) = self.variant_fields(ty, i);
                    for ((a, f), at) in args.iter().zip(&defs).zip(&payload) {
                        self.init_at(&Loc::Mem(base, off + i128::from(*at)), &f.ty, &a.expr)?;
                    }
                }
                _ => unreachable!("a call of a function, which `init_at` takes"),
            },
            // `(a..b).m()`: the prelude's `Range`, its fields in order.
            (ExprKind::Range { lo: Some(lo), hi: Some(hi) }, _) => {
                let offsets = self.struct_fields(ty).1;
                for (x, at) in [lo, hi].into_iter().zip(offsets) {
                    self.init_at(&Loc::Mem(base, off + i128::from(at)), &Ty::Word, x)?;
                }
            }
            (ExprKind::Closure { .. }, Ty::Closure(c, args)) => {
                self.closure_at(base, off, *c, args)
            }
            (ExprKind::Tuple(elems), Ty::Tuple(ts)) => {
                let offsets = self.t.tuple_layout(ts).0;
                for ((x, et), at) in elems.iter().zip(ts).zip(offsets) {
                    self.init_at(&Loc::Mem(base, off + i128::from(at)), et, x)?;
                }
            }
            (ExprKind::Try(x), _) => {
                if let Some(part) = self.try_payload(e, x)? {
                    self.copy(loc, &part, ty);
                }
            }
            // A field or element of a temporary, or a box's contents.
            (
                ExprKind::Field { .. }
                | ExprKind::TupleField { .. }
                | ExprKind::Index { .. }
                | ExprKind::Unary { op: UnOp::Deref, .. },
                _,
            ) => {
                let src = self.place(e)?;
                self.copy(loc, &src, ty);
            }
            // What gives its value as an address (`if`, `match`, a
            // block): copied in.
            _ => {
                let v = self.value(e)?;
                if let Some(&addr) = v.first() {
                    self.copy(loc, &Loc::Mem(addr, 0), ty);
                }
            }
        }
        Ok(())
    }

    /// The named `inits` into fields `defs` at `offsets` from `base +
    /// off`, in the order written.
    fn fields_at(
        &mut self,
        base: Reg,
        off: i128,
        defs: &[crate::types::Field],
        offsets: &[i64],
        inits: &[FieldInit],
    ) -> R<()> {
        for init in inits {
            let i = defs.iter().position(|f| f.name == init.name).expect("the checker's field");
            let at = Loc::Mem(base, off + i128::from(offsets[i]));
            self.init_at(&at, &defs[i].ty, &init.value)?;
        }
        Ok(())
    }

    pub(super) fn struct_fields(&self, ty: &Ty) -> (Vec<Field>, Vec<i64>) {
        struct_fields(self.t, ty)
    }

    pub(super) fn variant_fields(&self, ty: &Ty, i: usize) -> (Vec<Field>, Vec<i64>) {
        variant_fields(self.t, ty, i)
    }

    /// Writes variant `i`'s tag into the enum `ty` at `base + off`.
    pub(super) fn tag_at(&mut self, base: Reg, off: i128, ty: &Ty, i: usize) {
        let Ty::Adt(e, args) = ty else { unreachable!("an enum, not {ty:?}") };
        let l = self.t.enum_layout(*e, args);
        let k = self.int(i as i128);
        let op = if l.tag.word_aligned { "sw" } else { "st" };
        self.emit(format!("{op}    {k}, {}({base})", off + i128::from(l.tag_offset)));
    }

    /// The tag of the enum `ty` at `base + off`, in a register.
    pub(super) fn tag(&mut self, base: Reg, off: i128, ty: &Ty) -> Reg {
        let Ty::Adt(e, args) = ty else { unreachable!("an enum, not {ty:?}") };
        let l = self.t.enum_layout(*e, args);
        let r = self.vreg();
        let op = if l.tag.word_aligned { "lw" } else { "lt" };
        self.emit(format!("{op}    {r}, {}({base})", off + i128::from(l.tag_offset)));
        r
    }

    /// Copies a value of `ty` from `src` to `dst`, which do not overlap.
    pub(super) fn copy(&mut self, dst: &Loc, src: &Loc, ty: &Ty) {
        let (Loc::Mem(db, doff), Loc::Mem(sb, soff)) = (dst, src) else {
            unreachable!("copied from memory to memory")
        };
        let layout = self.t.layout(ty);
        let (unit, load, store) =
            if layout.word_aligned { (3, "lw", "sw") } else { (1, "lt", "st") };
        let units = layout.size / unit;
        if units <= COPY_UNROLL {
            for k in 0..units {
                let at = i128::from(k * unit);
                let r = self.vreg();
                self.emit(format!("{load}    {r}, {}({sb})", soff + at));
                self.emit(format!("{store}    {r}, {}({db})", doff + at));
            }
            return;
        }
        // A word-aligned value begins a tryte below its address (abi.md
        // 1.2); `tmove` counts trytes from the first.
        let first = if layout.word_aligned { -1 } else { 0 };
        let (d, s, n) = (self.vreg(), self.vreg(), self.vreg());
        self.emit(format!("addi  {d}, {db}, {}", doff + first));
        self.emit(format!("addi  {s}, {sb}, {}", soff + first));
        self.emit(format!("li    {n}, {}", layout.size));
        self.emit(format!("tmove {d}, {s}, {n}"));
    }

    /// Copies the aggregate of type `ty` at `base + off` into the `n - 1`
    /// places after it.
    fn repeat(&mut self, base: Reg, off: i128, ty: &Ty, n: i64) {
        let size = i128::from(self.t.layout(ty).size);
        let first = Loc::Mem(base, off);
        if n <= FILL_UNROLL {
            for k in 1..n {
                self.copy(&Loc::Mem(base, off + i128::from(k) * size), &first, ty);
            }
            return;
        }
        let (p, count, head) = (self.vreg(), self.vreg(), self.new_label());
        self.emit(format!("addi  {p}, {base}, {}", off + size));
        self.emit(format!("li    {count}, {}", n - 1));
        self.label(&head);
        self.copy(&Loc::Mem(p, 0), &first, ty);
        self.emit(format!("addi  {p}, {p}, {size}"));
        self.emit(format!("addi  {count}, {count}, -1"));
        self.emit(format!("bgtz  {count}, {head}"));
    }

    /// `n` copies of `v`, a scalar of `ty`, from `base + off` up; `zero`
    /// if `v` is the literal 0.
    fn fill(&mut self, base: Reg, off: i128, ty: &Ty, v: &[Reg], n: i64, zero: bool) {
        let layout = self.t.layout(ty);
        let size = i128::from(layout.size);
        // `tfill` stores one tryte over and over: every tryte of a zero
        // is 0, and a tryte is its own. Padding is filled too, which no
        // value reads.
        let tryte = !layout.word_aligned && layout.size == 1;
        if (zero || tryte) && n >= TFILL_MIN {
            // A word-aligned array begins a tryte below its address
            // (abi.md 1.2); `tfill` counts trytes from the first.
            let first = if layout.word_aligned { -1 } else { 0 };
            let (p, count) = (self.vreg(), self.vreg());
            let with = if zero { "zero" } else { v[0] };
            self.emit(format!("addi  {p}, {base}, {}", off + first));
            self.emit(format!("li    {count}, {}", i128::from(n) * size));
            self.emit(format!("tfill {p}, {with}, {count}"));
            return;
        }
        if n <= FILL_UNROLL {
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
