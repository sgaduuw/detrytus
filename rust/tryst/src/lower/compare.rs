//! Derived comparisons (docs/tryst.md sections 15 and 16): `==`, `!=`, the
//! orderings and `<=>` on structs, enums, tuples and arrays, where they
//! lie in memory. Parts are compared in declaration order, an enum's
//! variant first, and the first part that differs decides; a scalar part
//! is compared as section 4 compares it.

use super::{Loc, Lower, Reg, width};
use crate::syntax::BinOp;
use crate::types::Ty;

/// At most this many elements of an array are compared one by one; more
/// take a loop.
const UNROLL: i64 = 8;

/// A value in memory: its base register and offset.
type At = (Reg, i128);

/// The parts of a struct, a tuple or a variant: each one's type and its
/// offset.
type Parts = [(Ty, i128)];

impl Lower<'_, '_> {
    /// Jumps to `to` when `a op b` is `when`, for aggregates of `ty`.
    pub(super) fn compare_at(&mut self, op: BinOp, ty: &Ty, a: At, b: At, to: &str, when: bool) {
        match op {
            BinOp::Eq | BinOp::Ne => {
                if (op == BinOp::Eq) == when {
                    let differ = self.new_label();
                    self.differ_at(ty, a, b, &differ);
                    self.emit(format!("j     {to}"));
                    self.label(&differ);
                } else {
                    self.differ_at(ty, a, b, to);
                }
            }
            _ => {
                let c = self.three_way_at(ty, a, b);
                self.compare(op, &Ty::Word, &[c], &["zero"], to, when);
            }
        }
    }

    /// `a <=> b` for aggregates of `ty`: a `Trit`.
    pub(super) fn three_way_at(&mut self, ty: &Ty, a: At, b: At) -> Reg {
        let r = self.int(0);
        let done = self.new_label();
        self.order_parts(ty, a, b, r, &done);
        self.label(&done);
        r
    }

    /// Jumps to `differ` unless the values of `ty` at `a` and `b` are
    /// equal; falls through when they are.
    fn differ_at(&mut self, ty: &Ty, a: At, b: At, differ: &str) {
        if let Some(n) = width(self.t, ty) {
            if n > 0 {
                let x = self.read(&Loc::Mem(a.0, a.1), ty);
                let y = self.read(&Loc::Mem(b.0, b.1), ty);
                self.compare(BinOp::Ne, ty, &x, &y, differ, true);
            }
            return;
        }
        if let Ty::Array(e, n) = ty {
            let e = (**e).clone();
            return self.each_element(&e, *n, a, b, &mut |l, x, y| l.differ_at(&e, x, y, differ));
        }
        if let Some(variants) = self.variants(ty) {
            let (ta, tb) = (self.tag(a.0, a.1, ty), self.tag(b.0, b.1, ty));
            self.emit(format!("bne   {ta}, {tb}, {differ}"));
            let same = self.new_label();
            self.by_variant(ta, &variants, &same, &mut |l, parts| {
                for (t, off) in parts {
                    l.differ_at(t, (a.0, a.1 + off), (b.0, b.1 + off), differ);
                }
            });
            self.label(&same);
            return;
        }
        for (t, off) in self.parts(ty) {
            self.differ_at(&t, (a.0, a.1 + off), (b.0, b.1 + off), differ);
        }
    }

    /// Sets `r` to the order of the first part of `ty` at `a` and `b`
    /// that differs, jumping to `done` once it is found; leaves `r` zero
    /// and falls through when all are equal.
    fn order_parts(&mut self, ty: &Ty, a: At, b: At, r: Reg, done: &str) {
        if let Some(n) = width(self.t, ty) {
            if n > 0 {
                let x = self.read(&Loc::Mem(a.0, a.1), ty);
                let y = self.read(&Loc::Mem(b.0, b.1), ty);
                let c = self.three_way(ty, &x, &y);
                self.emit(format!("mv    {r}, {c}"));
                self.emit(format!("bne   {r}, zero, {done}"));
            }
            return;
        }
        if let Ty::Array(e, n) = ty {
            let e = (**e).clone();
            return self
                .each_element(&e, *n, a, b, &mut |l, x, y| l.order_parts(&e, x, y, r, done));
        }
        if let Some(variants) = self.variants(ty) {
            // Variants in declaration order: the tags are their indices.
            let (ta, tb) = (self.tag(a.0, a.1, ty), self.tag(b.0, b.1, ty));
            let c = self.op3("cmp", ta, tb);
            self.emit(format!("mv    {r}, {c}"));
            self.emit(format!("bne   {r}, zero, {done}"));
            // Equal variants with equal fields decide nothing: the parts
            // after this enum still count, so they go on from `equal`.
            let equal = self.new_label();
            self.by_variant(ta, &variants, &equal, &mut |l, parts| {
                for (t, off) in parts {
                    l.order_parts(t, (a.0, a.1 + off), (b.0, b.1 + off), r, done);
                }
            });
            self.label(&equal);
            return;
        }
        for (t, off) in self.parts(ty) {
            self.order_parts(&t, (a.0, a.1 + off), (b.0, b.1 + off), r, done);
        }
    }

    /// The fields of a struct or the elements of a tuple, with their
    /// offsets, in order.
    fn parts(&self, ty: &Ty) -> Vec<(Ty, i128)> {
        let (tys, offsets) = match ty {
            Ty::Tuple(ts) => (ts.clone(), self.t.tuple_layout(ts).0),
            Ty::Adt(..) => {
                let (fields, offsets) = self.struct_fields(ty);
                (fields.into_iter().map(|f| f.ty).collect(), offsets)
            }
            other => unreachable!("a struct or a tuple, not {other:?}"),
        };
        tys.into_iter().zip(offsets).map(|(t, o)| (t, i128::from(o))).collect()
    }

    /// For an enum, each variant's fields with their offsets; `None` for
    /// a type that is not an enum.
    fn variants(&self, ty: &Ty) -> Option<Vec<Vec<(Ty, i128)>>> {
        let Ty::Adt(id, _) = ty else { return None };
        let n = self.t.adts.enums.get(id)?.len();
        let variants = (0..n)
            .map(|i| {
                let (fields, offsets) = self.variant_fields(ty, i);
                fields.into_iter().zip(offsets).map(|(f, o)| (f.ty, i128::from(o))).collect()
            })
            .collect();
        Some(variants)
    }

    /// Runs `each` on the parts of the variant whose index is in `tag`,
    /// then jumps to `end`; a variant without fields goes straight there.
    fn by_variant(
        &mut self,
        tag: Reg,
        variants: &[Vec<(Ty, i128)>],
        end: &str,
        each: &mut dyn FnMut(&mut Self, &Parts),
    ) {
        for (i, parts) in variants.iter().enumerate().filter(|(_, p)| !p.is_empty()) {
            let next = self.new_label();
            let k = self.int(i as i128);
            self.emit(format!("bne   {tag}, {k}, {next}"));
            each(self, parts);
            self.emit(format!("j     {end}"));
            self.label(&next);
        }
        self.emit(format!("j     {end}"));
    }

    /// Runs `each` on the `n` elements of type `e` of the arrays at `a`
    /// and `b`, in order: one by one when there are few, else in a loop.
    fn each_element(
        &mut self,
        e: &Ty,
        n: i64,
        a: At,
        b: At,
        each: &mut dyn FnMut(&mut Self, At, At),
    ) {
        let size = i128::from(self.t.layout(e).size);
        if n <= UNROLL {
            for k in 0..i128::from(n) {
                each(self, (a.0, a.1 + k * size), (b.0, b.1 + k * size));
            }
            return;
        }
        let (pa, pb, count, head) = (self.vreg(), self.vreg(), self.vreg(), self.new_label());
        self.emit(format!("addi  {pa}, {}, {}", a.0, a.1));
        self.emit(format!("addi  {pb}, {}, {}", b.0, b.1));
        self.emit(format!("li    {count}, {n}"));
        self.label(&head);
        each(self, (pa, 0), (pb, 0));
        self.emit(format!("addi  {pa}, {pa}, {size}"));
        self.emit(format!("addi  {pb}, {pb}, {size}"));
        self.emit(format!("addi  {count}, {count}, -1"));
        self.emit(format!("bgtz  {count}, {head}"));
    }
}
