//! Constant evaluation (docs/tryst.md section 6): a constant expression
//! computed at compile time with the same wrapping as at run time
//! (section 4, isa.md 7.1 and 7.3).
//!
//! A value is an `i128`: an integer as itself, a `Trit` as -1, 0 or +1,
//! and a `bool` as abi.md 1.1 has it, +1 true and -1 false.

use std::collections::HashMap;

use crate::Error;
use crate::resolve::{Def, ItemId, Program};
use crate::syntax::{BinOp, Expr, ExprId, ExprKind, FnDef, Item, UnOp};
use crate::types::{Ty, WORD_TRITS};

/// A `Float` constant is a literal in stage 1 (R32); anything computed
/// from floats at compile time is refused with this.
pub const FLOAT_COMPUTED: &str =
    "computing a `Float` in a constant is not supported in stage 1: write a float literal";

pub const TRUE: i128 = 1;
pub const FALSE: i128 = -1;

/// 3^n. The core's `pow3` is not reachable from here (the crate may not
/// depend on detrytus-core), so this is its three-line twin.
pub fn pow3(n: u32) -> i128 {
    3i128.pow(n)
}

/// `v` reduced into the balanced range of `trits` trits, as the ISA's
/// `wrap` does: it keeps the low trits.
pub fn wrap(v: i128, trits: u32) -> i128 {
    let m = pow3(trits);
    let r = v.rem_euclid(m);
    if r > (m - 1) / 2 { r - m } else { r }
}

/// Does `v` fit type `ty` (an integer type or `Trit`)?
pub fn fits(v: i128, ty: &Ty) -> bool {
    ty.trits().is_some_and(|t| v.abs() <= (pow3(t) - 1) / 2)
}

/// What eval_const reads: what names stand for, each node's type, and the
/// values of the constants it names.
pub struct ConstEnv<'a> {
    pub uses: &'a HashMap<ExprId, Def>,
    pub types: &'a HashMap<ExprId, Ty>,
    pub consts: &'a HashMap<ItemId, i128>,
    pub file: &'a str,
}

/// The `const fn` (section 22) that `def` names, if it names one.
pub fn const_fn(p: &Program, def: Def) -> Option<&FnDef> {
    let f = match (def, &p.items.get(item_of(def)?.0)?.1) {
        (Def::Fn(_), Item::Fn(f)) => f,
        (Def::Method(_, k), Item::Impl(i)) => i.methods.get(k)?,
        _ => return None,
    };
    f.const_.then_some(f)
}

fn item_of(def: Def) -> Option<ItemId> {
    match def {
        Def::Fn(id) | Def::Method(id, _) => Some(id),
        _ => None,
    }
}

/// The value of a type-checked constant expression: literals, constants,
/// `Trit` values, and operators and `as` on them. Every constant it names
/// must already be in `env.consts`.
pub fn eval_const(e: &Expr, env: &ConstEnv) -> Result<i128, Error> {
    let err = |msg: String| Err(Error::new(env.file, e.line, msg));
    let ty = &env.types[&e.id];
    match ty {
        // A raw pointer is its address, a word: `0 as *mut Word`.
        Ty::Bool | Ty::Trit | Ty::Tryte | Ty::Word | Ty::DWord | Ty::Ptr(..) => {}
        Ty::Float => return err(FLOAT_COMPUTED.into()),
        _ => return err("this is not a constant expression".into()),
    }
    match &e.kind {
        ExprKind::Int(v) => Ok(*v),
        ExprKind::Char(c) => Ok(*c as i128),
        ExprKind::Bool(b) => Ok(if *b { TRUE } else { FALSE }),
        ExprKind::Path(p) => match env.uses.get(&e.id) {
            Some(Def::Const(c)) => Ok(env.consts[c]),
            Some(Def::Builtin("Trit::Neg")) => Ok(-1),
            Some(Def::Builtin("Trit::Zero")) => Ok(0),
            Some(Def::Builtin("Trit::Pos")) => Ok(1),
            _ => err(format!("`{}` is not a constant", p.join("::"))),
        },
        ExprKind::Unary { op: UnOp::Neg, expr } => Ok(wrap_as(-eval_const(expr, env)?, ty)),
        // A bool is +1 or -1, so not is negation.
        ExprKind::Unary { op: UnOp::Not, expr } => Ok(-eval_const(expr, env)?),
        ExprKind::Cast { expr, .. } => Ok(wrap_as(eval_const(expr, env)?, ty)),
        ExprKind::Binary { op, lhs, rhs } => {
            let a = eval_const(lhs, env)?;
            // Skipped sides are not evaluated, as at run time.
            match (op, a) {
                (BinOp::LogAnd, FALSE) => return Ok(FALSE),
                (BinOp::LogOr, TRUE) => return Ok(TRUE),
                _ => {}
            }
            let b = eval_const(rhs, env)?;
            let operand = &env.types[&lhs.id];
            binary(*op, a, b, operand).or_else(|m| err(m.into()))
        }
        _ => err("this is not a constant expression".into()),
    }
}

/// `v` wrapped into an integer type, `Trit` or a pointer, a word; a
/// `bool` keeps its value.
fn wrap_as(v: i128, ty: &Ty) -> i128 {
    let trits = match ty {
        Ty::Ptr(..) => Some(WORD_TRITS),
        _ => ty.trits(),
    };
    trits.map_or(v, |t| wrap(v, t))
}

fn bool_of(b: bool) -> i128 {
    if b { TRUE } else { FALSE }
}

/// `a op b`, both of type `ty`; a comparison gives a bool, `<=>` a Trit.
fn binary(op: BinOp, a: i128, b: i128, ty: &Ty) -> Result<i128, &'static str> {
    let trits = ty.trits().unwrap_or(1);
    let m = pow3(trits);
    Ok(match op {
        BinOp::Add => wrap(a + b, trits),
        BinOp::Sub => wrap(a - b, trits),
        BinOp::Mul => wrap(mul_mod(a, b, m), trits),
        BinOp::Div | BinOp::Rem if b == 0 => return Err("division by zero in a constant"),
        // Rust's `/` and `%` truncate toward zero, as `div` and `rem` do;
        // only H/-1 overflows, and wrapping folds it back.
        BinOp::Div => wrap(a / b, trits),
        BinOp::Rem => wrap(a % b, trits),
        BinOp::Shl => shift(a, b, trits),
        BinOp::Shr => shift(a, -b, trits),
        BinOp::Tmin => tritwise(a, b, trits, i128::min),
        BinOp::Tmax => tritwise(a, b, trits, i128::max),
        BinOp::Cmp => (a - b).signum(),
        BinOp::Eq => bool_of(a == b),
        BinOp::Ne => bool_of(a != b),
        BinOp::Lt => bool_of(a < b),
        BinOp::Le => bool_of(a <= b),
        BinOp::Gt => bool_of(a > b),
        BinOp::Ge => bool_of(a >= b),
        BinOp::LogAnd => bool_of(a == TRUE && b == TRUE),
        BinOp::LogOr => bool_of(a == TRUE || b == TRUE),
    })
}

/// `a * b` modulo `m`, without overflowing: a `DWord` product needs 108
/// trits, more than an i128 holds. Horner over `b`'s trits keeps every
/// step below 3m.
fn mul_mod(a: i128, b: i128, m: i128) -> i128 {
    let a = a.rem_euclid(m);
    let mut b = b.rem_euclid(m);
    let mut digits = Vec::new();
    while b != 0 {
        digits.push(b % 3);
        b /= 3;
    }
    digits.iter().rev().fold(0, |acc, &d| (acc * 3 + d * a).rem_euclid(m))
}

/// `x` shifted left by `n` trits (right when `n` is negative), as `sh`
/// does (isa.md 7.3): a right shift drops low trits, which in balanced
/// ternary rounds to nearest, and a count of the width or more gives 0.
fn shift(x: i128, n: i128, trits: u32) -> i128 {
    if n.unsigned_abs() >= trits as u128 {
        return 0;
    }
    let d = pow3(n.unsigned_abs() as u32);
    if n >= 0 {
        wrap(mul_mod(x, d, pow3(trits)), trits)
    } else {
        // d is odd, so there is never a tie.
        let half = (d - 1) / 2;
        if x >= 0 { (x + half) / d } else { -((-x + half) / d) }
    }
}

/// `f` on each pair of trits of `a` and `b`.
fn tritwise(a: i128, b: i128, trits: u32, f: fn(i128, i128) -> i128) -> i128 {
    let (mut a, mut b) = (a, b);
    let mut out = 0;
    for i in 0..trits {
        let (ta, tb) = (low_trit(a), low_trit(b));
        out += f(ta, tb) * pow3(i);
        a = (a - ta) / 3;
        b = (b - tb) / 3;
    }
    out
}

/// The lowest balanced trit of `v`: -1, 0 or +1.
fn low_trit(v: i128) -> i128 {
    match v.rem_euclid(3) {
        2 => -1,
        r => r,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const H27: i128 = 3_812_798_742_493;

    #[test]
    fn wraps_into_the_balanced_range() {
        assert_eq!(wrap(H27 + 1, 27), -H27);
        assert_eq!(wrap(-H27 - 1, 27), H27);
        assert_eq!(wrap(9842, 9), -9841);
        assert_eq!(wrap(2, 1), -1);
        assert!(fits(9841, &Ty::Tryte) && !fits(9842, &Ty::Tryte));
        assert!(fits(-1, &Ty::Trit) && !fits(2, &Ty::Trit));
    }

    #[test]
    fn multiplies_dwords_without_overflow() {
        let m = pow3(54);
        let h54 = (m - 1) / 2;
        // 2h = m - 1, so 2h is -1; and 4h^2 = 1 (mod m), so h^2 is the
        // inverse of 4, which is (3m + 1) / 4 since m is 1 mod 4.
        assert_eq!(binary(BinOp::Mul, h54, 2, &Ty::DWord), Ok(-1));
        assert_eq!(binary(BinOp::Mul, h54, h54, &Ty::DWord), Ok(wrap((3 * m + 1) / 4, 54)));
        assert_eq!(binary(BinOp::Mul, H27, 3, &Ty::Word), Ok(wrap(H27 * 3, 27)));
        assert_eq!(binary(BinOp::Mul, -7, 5, &Ty::Tryte), Ok(-35));
    }

    #[test]
    fn shifts_by_trits() {
        assert_eq!(shift(2, -1, 27), 1); // +- is 2; dropping the - leaves +
        assert_eq!(shift(-2, -1, 27), -1);
        assert_eq!(shift(1, -1, 27), 0);
        assert_eq!(shift(5, 2, 27), 45);
        assert_eq!(shift(1, 27, 27), 0);
        assert_eq!(shift(1, 8, 9), 6561);
        assert_eq!(shift(1, 9, 9), 0);
        assert_eq!(shift(4, 8, 9), wrap(4 * 6561, 9));
    }

    #[test]
    fn tritwise_min_and_max() {
        // 0t+0- (8) and 0t-+0 (-6): min is 0t-0- (-10), max 0t++0 (12).
        assert_eq!(tritwise(8, -6, 27, i128::min), -10);
        assert_eq!(tritwise(8, -6, 27, i128::max), 12);
        assert_eq!(tritwise(1, -1, 1, i128::min), -1);
    }

    #[test]
    fn divides_toward_zero() {
        assert_eq!(binary(BinOp::Div, -7, 2, &Ty::Word), Ok(-3));
        assert_eq!(binary(BinOp::Rem, -7, 2, &Ty::Word), Ok(-1));
        assert!(binary(BinOp::Rem, 1, 0, &Ty::Word).is_err());
        assert_eq!(binary(BinOp::Cmp, 3, 5, &Ty::Word), Ok(-1));
        assert_eq!(binary(BinOp::LogOr, FALSE, TRUE, &Ty::Bool), Ok(TRUE));
        assert_eq!(binary(BinOp::LogAnd, TRUE, FALSE, &Ty::Bool), Ok(FALSE));
    }
}
