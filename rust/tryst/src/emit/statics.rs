//! A static's data (docs/tryst.md section 6): its constant initialiser
//! as assembler data under the static's symbol, laid out as abi.md 1
//! says.

use super::{Data, symbol};
use crate::Error;
use crate::check::Typed;
use crate::consts::{ConstEnv, eval_const};
use crate::lower;
use crate::resolve::{Def, ItemId};
use crate::syntax::*;
use crate::types::Ty;

/// A static's data: scalars, and arrays of them, from constant
/// initialisers. Structs and enums are Task 9's.
pub(super) fn static_data(t: &Typed, id: ItemId, s: &StaticDef, data: &mut Data) -> Result<(), Error> {
    let file = &t.program.meta[id.0].file;
    let ty = &t.statics[&id];
    let mut scalar = ty;
    while let Ty::Array(e, _) = scalar {
        scalar = e;
    }
    let directive = match scalar {
        Ty::Bool | Ty::Trit | Ty::Tryte => ".tryte",
        Ty::Word | Ty::DWord | Ty::Ptr(..) => ".word ",
        Ty::Float => ".float",
        // A static of `()` holds nothing; its label still names a tryte.
        Ty::Unit => ".tryte",
        _ => {
            return Err(Error::new(
                file,
                s.line,
                "aggregates are not lowered yet: a static struct or enum".into(),
            ));
        }
    };
    let env = ConstEnv { uses: &t.program.uses, types: &t.types, consts: &t.consts, file };
    let mut values = Vec::new();
    // A worklist, so a long array literal costs no stack.
    let mut work: Vec<(&Expr, usize)> = vec![(&s.init, 1)];
    while let Some((e, times)) = work.pop() {
        match &e.kind {
            // A repeated array literal repeats as a whole, in order.
            ExprKind::Array(_) if times > 1 => work.extend(std::iter::repeat_n((e, 1), times)),
            ExprKind::Array(elems) => work.extend(elems.iter().rev().map(|x| (x, 1))),
            ExprKind::Repeat { elem, .. } => {
                let Ty::Array(_, n) = &t.types[&e.id] else { unreachable!("an array") };
                work.push((elem, times * *n as usize));
            }
            ExprKind::Unit => values.extend(std::iter::repeat_n("0".to_string(), times)),
            ExprKind::Float(text) => values.extend(std::iter::repeat_n(text.clone(), times)),
            ExprKind::Unary { op: UnOp::Neg, expr } if matches!(expr.kind, ExprKind::Float(_)) => {
                let ExprKind::Float(text) = &expr.kind else { unreachable!() };
                values.extend(std::iter::repeat_n(format!("-{text}"), times));
            }
            _ => {
                let v = eval_const(e, &env)?;
                let words: Vec<String> = if *scalar == Ty::DWord {
                    let (lo, hi) = lower::split_dword(v);
                    vec![lo.to_string(), hi.to_string()]
                } else {
                    vec![v.to_string()]
                };
                for _ in 0..times {
                    values.extend(words.iter().cloned());
                }
            }
        }
    }
    if values.is_empty() {
        values.push("0".into());
    }
    data.data(&symbol(t, Def::Static(id)), directive, &values);
    Ok(())
}
