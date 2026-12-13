//! `match` on a scalar (docs/tryst.md section 5). A `Trit` goes to its
//! arm with one `br3` and a `bool` with one branch, each value's arm
//! known at compile time; other values try the arms in order. Matching
//! an enum or a struct is Task 9's.

use super::{Loc, Lower, R, Reg, width};
use crate::check::{Hold, LocalKind};
use crate::consts::{FALSE, TRUE};
use crate::resolve::Def;
use crate::syntax::*;
use crate::types::Ty;

impl Lower<'_, '_> {
    pub(super) fn match_expr(&mut self, e: &Expr, scrutinee: &Expr, arms: &[Arm]) -> R<Vec<Reg>> {
        let ty = self.ty(scrutinee);
        if width(&ty).is_none() {
            return self.aggregate(scrutinee.line, format!("matching a `{}`", self.show(&ty)));
        }
        // Bindings from an `inout` place are projections that write
        // through (section 5, R22): they get the place itself. The others
        // get the value, which they cannot change.
        let exclusive = arms.iter().any(|a| self.binds_exclusive(&a.pat));
        let (v, bound) = if exclusive {
            let loc = self.place(scrutinee)?;
            (self.read(&loc, &ty, scrutinee.line)?, loc)
        } else {
            let v = self.value_as(scrutinee, &ty)?;
            (v.clone(), Loc::Regs(v))
        };
        let n = self.width_of(&self.ty(e), e.line)?;
        let out = self.vregs(n);
        if ty == Ty::Never {
            return Ok(out);
        }
        let end = self.new_label();
        match ty {
            Ty::Trit | Ty::Bool => self.by_value(&ty, v[0], arms, &bound, &out, &end)?,
            _ => self.in_order(&ty, &v, arms, &bound, &out, &end)?,
        }
        self.label(&end);
        Ok(out)
    }

    /// A `Trit` or `bool`: every value's arm is known, so one `br3` (or
    /// one branch) reaches it.
    fn by_value(
        &mut self,
        ty: &Ty,
        v: Reg,
        arms: &[Arm],
        bound: &Loc,
        out: &[Reg],
        end: &str,
    ) -> R<()> {
        let labels: Vec<String> = arms.iter().map(|_| self.new_label()).collect();
        let pick = |x: i128| {
            arms.iter()
                .position(|a| self.matches_value(&a.pat, x))
                .expect("the exhaustiveness check covers every value")
        };
        let used: Vec<usize> = if *ty == Ty::Trit {
            let (neg, zero, pos) = (pick(-1), pick(0), pick(1));
            self.emit(format!("br3   {v}, {}, {}", labels[neg], labels[pos]));
            self.emit(format!("j     {}", labels[zero]));
            vec![neg, zero, pos]
        } else {
            let (t, f) = (pick(TRUE), pick(FALSE));
            self.emit(format!("bgtz  {v}, {}", labels[t]));
            self.emit(format!("j     {}", labels[f]));
            vec![t, f]
        };
        for (i, arm) in arms.iter().enumerate() {
            if used.contains(&i) {
                self.label(&labels[i]);
                self.arm(arm, bound, out, end)?;
            }
        }
        Ok(())
    }

    /// Any other scalar: each arm's pattern is tested in turn.
    fn in_order(
        &mut self,
        ty: &Ty,
        v: &[Reg],
        arms: &[Arm],
        bound: &Loc,
        out: &[Reg],
        end: &str,
    ) -> R<()> {
        for arm in arms {
            let next = self.new_label();
            self.test(&arm.pat, ty, v, &next);
            self.arm(arm, bound, out, end)?;
            self.label(&next);
        }
        Ok(())
    }

    fn arm(&mut self, arm: &Arm, bound: &Loc, out: &[Reg], end: &str) -> R<()> {
        self.bind(&arm.pat, bound);
        let v = self.value(&arm.body)?;
        self.copy_into(out, &v);
        self.emit(format!("j     {end}"));
        Ok(())
    }

    /// Whether pattern `p` matches the constant `x` (a `Trit` or `bool`).
    fn matches_value(&self, p: &Pattern, x: i128) -> bool {
        match &p.kind {
            PatKind::Wild => true,
            PatKind::Bind(_) => match self.t.program.uses.get(&p.id) {
                Some(Def::Const(c)) => self.t.consts[c] == x,
                _ => true,
            },
            PatKind::Bool(b) => (if *b { TRUE } else { FALSE }) == x,
            PatKind::Int(i) => *i == x,
            PatKind::Range { lo, hi } => (*lo..=*hi).contains(&x),
            PatKind::Path(_) => trit_value(self.t.program.uses[&p.id]) == Some(x),
            PatKind::Or(alts) => alts.iter().any(|a| self.matches_value(a, x)),
            PatKind::Tuple { .. } | PatKind::Struct { .. } => false,
        }
    }

    /// Jumps to `fail` unless pattern `p` matches `v`, a value of `ty`.
    fn test(&mut self, p: &Pattern, ty: &Ty, v: &[Reg], fail: &str) {
        let equal = |s: &mut Self, x: i128| {
            let c = s.literal(x, ty);
            s.compare(BinOp::Ne, ty, v, &c, fail, true);
        };
        match &p.kind {
            PatKind::Wild => {}
            PatKind::Bind(_) => {
                if let Some(Def::Const(c)) = self.t.program.uses.get(&p.id) {
                    equal(self, self.t.consts[c]);
                }
            }
            PatKind::Bool(b) => equal(self, if *b { TRUE } else { FALSE }),
            PatKind::Int(i) => equal(self, *i),
            PatKind::Range { lo, hi } => {
                let l = self.literal(*lo, ty);
                self.compare(BinOp::Lt, ty, v, &l, fail, true);
                let h = self.literal(*hi, ty);
                self.compare(BinOp::Gt, ty, v, &h, fail, true);
            }
            PatKind::Path(_) => {
                let x = trit_value(self.t.program.uses[&p.id]).expect("a Trit value");
                equal(self, x);
            }
            PatKind::Or(alts) => {
                let ok = self.new_label();
                let (last, rest) = alts.split_last().expect("an or-pattern has alternatives");
                for alt in rest {
                    let next = self.new_label();
                    self.test(alt, ty, v, &next);
                    self.emit(format!("j     {ok}"));
                    self.label(&next);
                }
                self.test(last, ty, v, fail);
                self.label(&ok);
            }
            PatKind::Tuple { .. } | PatKind::Struct { .. } => {
                unreachable!("a scalar has no variants or fields")
            }
        }
    }

    /// Gives the names pattern `p` binds the matched value or place.
    fn bind(&mut self, p: &Pattern, bound: &Loc) {
        match &p.kind {
            PatKind::Bind(_) => {
                if let Some(l) = self.t.program.bindings.get(&p.id) {
                    self.locals.insert(*l, bound.clone());
                }
            }
            PatKind::Or(alts) => alts.iter().for_each(|a| self.bind(a, bound)),
            _ => {}
        }
    }

    fn binds_exclusive(&self, p: &Pattern) -> bool {
        match &p.kind {
            PatKind::Bind(_) => self.t.program.bindings.get(&p.id).is_some_and(|l| {
                self.t.locals[l.0 as usize].kind == LocalKind::Pattern(Hold::Exclusive)
            }),
            PatKind::Or(alts) => alts.iter().any(|a| self.binds_exclusive(a)),
            _ => false,
        }
    }
}

/// The value a `Trit` path names.
fn trit_value(d: Def) -> Option<i128> {
    match d {
        Def::Builtin("Trit::Neg") => Some(-1),
        Def::Builtin("Trit::Zero") => Some(0),
        Def::Builtin("Trit::Pos") => Some(1),
        _ => None,
    }
}
