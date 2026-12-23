//! Methods on `Tryte`, `Word` and `DWord` (docs/tryst.md section 20): the
//! operators' arithmetic, checked into an `Option` or wrapping in every
//! build, and `abs`, `min`, `max`, `signum` and `to_tryte`.

use super::{Loc, Lower, R, Reg};
use crate::syntax::*;
use crate::types::Ty;

impl Lower<'_, '_> {
    /// The method `name` of the integer `recv`, with `args`; `dest` is
    /// where an `Option` result is built.
    pub(super) fn primitive_method(
        &mut self,
        e: &Expr,
        name: &str,
        recv: &Expr,
        args: &[Arg],
        dest: Option<&Loc>,
    ) -> R<Vec<Reg>> {
        let ty = self.ty(recv);
        let a = self.value_as(recv, &ty)?;
        let b = match args.first() {
            Some(x) => self.value_as(&x.expr, &ty)?,
            None => Vec::new(),
        };
        // After the receiver, as a call's result address is (`call`).
        let opt = dest.map(|d| (self.address_of(d), self.ty(e)));
        Ok(self.primitive_op(name, &ty, &a, &b, opt))
    }

    /// The method `name` on `a`, an integer of type `ty`, and `b`; `opt`
    /// is where an `Option` result is built, and its type. Apart from
    /// `primitive_method`, which a chain of calls recurses through, for
    /// that frame's size (detrytus #164).
    #[inline(never)]
    fn primitive_op(
        &mut self,
        name: &str,
        ty: &Ty,
        a: &[Reg],
        b: &[Reg],
        opt: Option<(Reg, Ty)>,
    ) -> Vec<Reg> {
        if let Some(op) = name.strip_prefix("wrapping_") {
            return match op {
                "neg" => self.negate(ty, a),
                _ => self.arith(bin_op(op), ty, a, b),
            };
        }
        if let Some(op) = name.strip_prefix("checked_") {
            let (dest, opt) = opt.expect("an Option is built in memory");
            let none = self.new_label();
            let v = match op {
                // A balanced range is symmetric: always `Some`.
                "neg" => self.negate(ty, a),
                "div" | "rem" => {
                    self.if_zero(b, &none);
                    self.arith(bin_op(op), ty, a, b)
                }
                _ => {
                    let (v, over) = self.overflowing(bin_op(op), ty, a, b);
                    self.emit(format!("bnez  {over}, {none}"));
                    v
                }
            };
            self.option_at(dest, &opt, &v, &none);
            return vec![dest];
        }
        match (name, ty) {
            ("abs", Ty::DWord) => self.dword_abs(a),
            ("abs", _) => vec![self.op2("abs", a[0])],
            ("min" | "max", Ty::DWord) => self.dword_pick(name == "max", a, b),
            ("min" | "max", _) => vec![self.op3(name, a[0], b[0])],
            ("signum", Ty::DWord) => vec![self.dword_signum(a)],
            ("signum", _) => vec![self.op3("cmp", a[0], "zero")],
            ("to_tryte", _) => {
                let (dest, opt) = opt.expect("an Option is built in memory");
                let none = self.new_label();
                let t = self.narrow(a[0], &Ty::Tryte);
                let lost = self.op3("sub", a[0], t);
                self.emit(format!("bnez  {lost}, {none}"));
                self.option_at(dest, &opt, &[t], &none);
                vec![dest]
            }
            _ => unreachable!("the checker gives integers only these methods, not `{name}`"),
        }
    }

    /// Jumps to `to` when the integer `x` (one word, or a `DWord`'s two)
    /// is 0.
    fn if_zero(&mut self, x: &[Reg], to: &str) {
        let nonzero = self.new_label();
        let (last, rest) = x.split_last().expect("an integer has a word");
        for w in rest {
            self.emit(format!("bnez  {w}, {nonzero}"));
        }
        self.emit(format!("beqz  {last}, {to}"));
        self.label(&nonzero);
    }

    /// Builds the `Option` `opt` at `dest`: `Some(v)` where the code
    /// falls through to here, `None` where it jumped to `none`.
    fn option_at(&mut self, dest: Reg, opt: &Ty, v: &[Reg], none: &str) {
        let (some_i, none_i) = (self.option_variant("Some"), self.option_variant("None"));
        let done = self.new_label();
        self.tag_at(dest, 0, opt, some_i);
        let (fields, at) = self.variant_fields(opt, some_i);
        self.write(&Loc::Mem(dest, i128::from(at[0])), &fields[0].ty, v);
        self.emit(format!("j     {done}"));
        self.label(none);
        self.tag_at(dest, 0, opt, none_i);
        self.label(&done);
    }

    /// The index of the prelude `Option`'s variant `name`.
    fn option_variant(&self, name: &str) -> usize {
        let option = self.t.option.expect("the prelude declares Option");
        let Item::Enum(def) = &self.t.program.items[option.0].1 else { unreachable!("an enum") };
        def.variants.iter().position(|v| v.name == name).expect("Option's variants")
    }
}

/// The operator a method name's operation is (`add` in `checked_add`).
fn bin_op(op: &str) -> BinOp {
    match op {
        "add" => BinOp::Add,
        "sub" => BinOp::Sub,
        "mul" => BinOp::Mul,
        "div" => BinOp::Div,
        "rem" => BinOp::Rem,
        _ => unreachable!("the checker gives integers only these operations, not `{op}`"),
    }
}
