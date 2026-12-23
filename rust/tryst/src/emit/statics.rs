//! A static's data (docs/tryst.md section 6): its constant initialiser
//! as assembler data under the static's symbol, laid out as abi.md 1
//! says, unless it is all zeros, which the memory map reserves instead
//! (section 9).

use std::collections::HashMap;

use super::{Data, symbol};
use crate::Error;
use crate::check::Typed;
use crate::consts::{ConstEnv, const_fn, eval_const, pow3, wrap};
use crate::lower;
use crate::resolve::{Def, ItemId, LocalId};
use crate::syntax::*;
use crate::types::{TRYTE_TRITS, Ty};

/// The initialiser of a static the program defines, which an `extern
/// static` is not.
fn init(s: &StaticDef) -> &Expr {
    s.init.as_ref().expect("a defined static has an initialiser")
}

/// A static's data: scalars, and arrays of them, as values under their
/// directive; structs and enums, and arrays of them, as their trytes.
pub(super) fn static_data(
    t: &Typed,
    id: ItemId,
    s: &StaticDef,
    data: &mut Data,
) -> Result<(), Error> {
    let file = &t.program.meta[id.0].file;
    let ty = &t.statics[&id];
    let mut scalar = ty;
    while let Ty::Array(e, _) = scalar {
        scalar = e;
    }
    if matches!(scalar, Ty::Adt(..)) {
        return aggregate_data(t, id, s, data);
    }
    let directive = match scalar {
        Ty::Bool | Ty::Trit | Ty::Tryte => ".tryte",
        Ty::Word | Ty::DWord | Ty::Ptr(..) => ".word ",
        Ty::Float => ".float",
        // A static of `()` holds nothing; its label still names a tryte.
        Ty::Unit => ".tryte",
        _ => unreachable!("a static of scalars"),
    };
    let env = ConstEnv { uses: &t.program.uses, types: &t.types, consts: &t.consts, file };
    let mut values = Vec::new();
    // A worklist, so a long array literal costs no stack.
    let mut work: Vec<(&Expr, usize)> = vec![(init(s), 1)];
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

/// A static of zeros stored as its own data, `.zero` trytes under its
/// label, for a section: the host's memory map has no room reserved for
/// it (section 28).
pub(super) fn zero_data(t: &Typed, id: ItemId, data: &mut Data) {
    let layout = t.layout(&t.statics[&id]);
    let head = format!("{}:", symbol(t, Def::Static(id)));
    // A tryte directive binds its label at the low tryte, and a word is
    // named by its centre: a word-aligned static starts with a word.
    if layout.word_aligned && layout.size >= 3 {
        data.lines.push(format!("{head:<16}.word  0"));
        if layout.size > 3 {
            data.lines.push(format!("{:<16}.zero {}", "", layout.size - 3));
        }
    } else {
        // A static of nothing still has a tryte for its symbol to name.
        data.lines.push(format!("{head:<16}.zero {}", layout.size.max(1)));
    }
}

/// Whether a static's initialiser is all zero trytes, so that it needs
/// no data: the memory map reserves it in RAM, which starts zero. Only
/// what is certainly zero counts; anything else is stored as written.
pub(super) fn is_zero(t: &Typed, id: ItemId, s: &StaticDef) -> bool {
    let file = &t.program.meta[id.0].file;
    let env = ConstEnv { uses: &t.program.uses, types: &t.types, consts: &t.consts, file };
    zero(t, &env, init(s), &t.statics[&id])
}

/// Whether `e`, a constant of `ty`, is all zero trytes, as `Image::put`
/// would write it. A repeat is judged by its element, so a large array
/// costs no more than one.
fn zero(t: &Typed, env: &ConstEnv, e: &Expr, ty: &Ty) -> bool {
    let variant = |e: &Expr| matches!(t.program.uses.get(&e.id), Some(Def::Variant(_, 0)));
    match (&e.kind, ty) {
        (ExprKind::Unit, _) => true,
        (ExprKind::Repeat { elem, .. }, Ty::Array(et, n)) => *n == 0 || zero(t, env, elem, et),
        (ExprKind::Array(elems), Ty::Array(et, _)) => elems.iter().all(|x| zero(t, env, x, et)),
        (ExprKind::Float(text), _) => detrytus_asm::float_literal(text) == Ok(0),
        (ExprKind::Unary { op: UnOp::Neg, expr }, Ty::Float) => match &expr.kind {
            ExprKind::Float(text) => detrytus_asm::float_literal(&format!("-{text}")) == Ok(0),
            _ => false,
        },
        (ExprKind::StructLit { fields, .. }, _) => {
            let (defs, _) = match t.program.uses[&e.id] {
                Def::Struct(_) => lower::struct_fields(t, ty),
                // A variant's tag is its index: only the first's is zero.
                Def::Variant(_, 0) => lower::variant_fields(t, ty, 0),
                _ => return false,
            };
            fields.iter().all(|init| {
                let f = defs.iter().find(|f| f.name == init.name).expect("checked");
                zero(t, env, &init.value, &f.ty)
            })
        }
        (ExprKind::Call { callee, args }, Ty::Adt(..)) => {
            variant(callee) && {
                let (defs, _) = lower::variant_fields(t, ty, 0);
                args.iter().zip(&defs).all(|(a, f)| zero(t, env, &a.expr, &f.ty))
            }
        }
        (ExprKind::Path(_), Ty::Adt(..)) => variant(e),
        (_, Ty::Adt(..)) => false,
        _ => eval_const(e, env).is_ok_and(|v| v == 0),
    }
}

/// A static that holds structs or enums: its trytes, worked out here, as
/// words when it is word-aligned (its label then names the centre of its
/// first word, its address) and as trytes otherwise.
fn aggregate_data<'a>(
    t: &'a Typed,
    id: ItemId,
    s: &'a StaticDef,
    data: &mut Data,
) -> Result<(), Error> {
    let file = &t.program.meta[id.0].file;
    let ty = &t.statics[&id];
    let layout = t.layout(ty);
    let mut image = Image {
        t,
        env: ConstEnv { uses: &t.program.uses, types: &t.types, consts: &t.consts, file },
        trytes: vec![0; layout.size as usize],
        calls: vec![HashMap::new()],
        call: 0,
    };
    // A word-aligned value begins a tryte below its address (abi.md 1.2).
    let address = usize::from(layout.word_aligned);
    image.put(init(s), ty, address)?;
    let values: Vec<String> = if layout.word_aligned {
        image.trytes.chunks(3).map(|w| join(w).to_string()).collect()
    } else {
        image.trytes.iter().map(i128::to_string).collect()
    };
    let directive = if layout.word_aligned { ".word " } else { ".tryte" };
    let values = if values.is_empty() { vec!["0".to_string()] } else { values };
    data.data(&symbol(t, Def::Static(id)), directive, &values);
    Ok(())
}

/// A static's trytes as they are filled in.
struct Image<'a> {
    t: &'a Typed,
    env: ConstEnv<'a>,
    trytes: Vec<i128>,
    /// The `const fn` calls being put in (section 22), the initialiser
    /// itself first: each parameter's argument, and the call whose
    /// expression it is.
    calls: Vec<HashMap<LocalId, (&'a Expr, usize)>>,
    /// The call the expression being put in belongs to.
    call: usize,
}

impl<'a> Image<'a> {
    /// Puts `e`, a constant of `ty`, at the tryte index `at`, which is
    /// its address: the centre of its first word when it is word-aligned.
    fn put(&mut self, e: &'a Expr, ty: &Ty, at: usize) -> Result<(), Error> {
        let uses = &self.t.program.uses;
        // A `const fn`'s parameter is its argument, put in where the call
        // was written.
        if let Some(Def::Local(l)) = uses.get(&e.id) {
            let (arg, caller) = self.calls[self.call][l];
            let callee = std::mem::replace(&mut self.call, caller);
            let r = self.put(arg, ty, at);
            self.call = callee;
            return r;
        }
        if let ExprKind::Call { callee, args } = &e.kind
            && let Some(f) = const_fn(&self.t.program, uses[&callee.id])
        {
            let params = f.params.iter().map(|p| self.t.program.bindings[&p.id]);
            let bound = params.zip(args.iter().map(|a| (&a.expr, self.call))).collect();
            self.calls.push(bound);
            let caller = std::mem::replace(&mut self.call, self.calls.len() - 1);
            let body = f.body.tail.as_deref().expect("the checker's `const fn` body");
            let r = self.put(body, ty, at);
            self.call = caller;
            return r;
        }
        match (&e.kind, ty) {
            (ExprKind::Array(elems), Ty::Array(et, _)) => {
                let size = self.t.layout(et).size as usize;
                for (k, x) in elems.iter().enumerate() {
                    self.put(x, et, at + k * size)?;
                }
            }
            (ExprKind::Repeat { elem, .. }, Ty::Array(et, n)) => {
                // No element: nothing to write, and `at` may be the next
                // field's place or past the end.
                if *n == 0 {
                    return Ok(());
                }
                let size = self.t.layout(et).size as usize;
                self.put(elem, et, at)?;
                // The first element's trytes, wherever it begins.
                let start = at - usize::from(self.t.layout(et).word_aligned);
                let first = self.trytes[start..start + size].to_vec();
                for k in 1..*n as usize {
                    self.trytes[start + k * size..start + (k + 1) * size].copy_from_slice(&first);
                }
            }
            (ExprKind::StructLit { fields, .. }, _) => {
                let (defs, offsets) = match self.t.program.uses[&e.id] {
                    Def::Struct(_) => lower::struct_fields(self.t, ty),
                    Def::Variant(_, i) => {
                        self.tag(ty, i, at);
                        lower::variant_fields(self.t, ty, i)
                    }
                    other => unreachable!("a struct or variant, not {other:?}"),
                };
                for init in fields {
                    let k = defs.iter().position(|f| f.name == init.name).expect("checked");
                    self.put(&init.value, &defs[k].ty, offset(at, offsets[k]))?;
                }
            }
            (ExprKind::Call { callee, args }, Ty::Adt(..)) => {
                let Def::Variant(_, i) = self.t.program.uses[&callee.id] else {
                    unreachable!("the checker allows a variant's values in a static")
                };
                self.tag(ty, i, at);
                let (defs, offsets) = lower::variant_fields(self.t, ty, i);
                for ((a, f), off) in args.iter().zip(&defs).zip(offsets) {
                    self.put(&a.expr, &f.ty, offset(at, off))?;
                }
            }
            (ExprKind::Path(_), Ty::Adt(..)) => {
                let Def::Variant(_, i) = self.t.program.uses[&e.id] else {
                    unreachable!("a unit variant")
                };
                self.tag(ty, i, at);
            }
            (ExprKind::Unit, _) => {}
            (ExprKind::Float(text), _) => self.word(at, float(text)),
            (ExprKind::Unary { op: UnOp::Neg, expr }, Ty::Float) => {
                let ExprKind::Float(text) = &expr.kind else { unreachable!("a float literal") };
                self.word(at, float(&format!("-{text}")));
            }
            (_, Ty::DWord) => {
                let (lo, hi) = lower::split_dword(eval_const(e, &self.env)?);
                self.word(at, lo);
                self.word(at + 3, hi);
            }
            (_, Ty::Bool | Ty::Trit | Ty::Tryte) => self.trytes[at] = eval_const(e, &self.env)?,
            _ => {
                let v = eval_const(e, &self.env)?;
                self.word(at, v);
            }
        }
        Ok(())
    }

    /// Writes variant `i`'s tag into the enum `ty` at `at`.
    fn tag(&mut self, ty: &Ty, i: usize, at: usize) {
        let Ty::Adt(e, args) = ty else { unreachable!("an enum") };
        let l = self.t.enum_layout(*e, args);
        let place = offset(at, l.tag_offset);
        if l.tag.word_aligned {
            self.word(place, i as i128);
        } else {
            self.trytes[place] = i as i128;
        }
    }

    /// The word `v` centred on `at`, low trits first (isa.md 5.2).
    fn word(&mut self, at: usize, v: i128) {
        let mut rest = v;
        for k in 0..3 {
            let tryte = wrap(rest, TRYTE_TRITS);
            self.trytes[at - 1 + k] = tryte;
            rest = (rest - tryte) / pow3(TRYTE_TRITS);
        }
    }
}

/// `at` moved by a field's offset, which may be -1: the first field of
/// a word-aligned struct that is a tryte (abi.md 1.2).
fn offset(at: usize, off: i64) -> usize {
    at.checked_add_signed(off as isize).expect("a field lies inside its value")
}

/// Three trytes, low first, as the word they make.
fn join(w: &[i128]) -> i128 {
    w.iter().rev().fold(0, |acc, &t| acc * pow3(TRYTE_TRITS) + t)
}

/// A float literal's word, which the checker has already accepted.
fn float(text: &str) -> i128 {
    i128::from(detrytus_asm::float_literal(text).expect("the checker accepts the literal"))
}
