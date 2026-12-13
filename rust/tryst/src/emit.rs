//! A program's assembly (docs/tryst.md section 6): the start code, each
//! function in item order, then the data its code names (string
//! literals, float literals) and the statics.

use std::collections::HashMap;

use crate::Error;
use crate::check::Typed;
use crate::consts::{ConstEnv, eval_const};
use crate::lower::{self, Module};
use crate::resolve::{Def, ItemId};
use crate::syntax::*;
use crate::types::Ty;

/// The bare-machine start code (R5): `_start`, which calls `main` and
/// powers off with its result, `putc` and `tryst_panic`.
pub const START: &str = include_str!("start.s");

/// The data a module's code names, as assembly lines.
#[derive(Default)]
pub(crate) struct Data {
    lines: Vec<String>,
    strings: HashMap<Vec<i64>, String>,
    floats: HashMap<String, String>,
}

impl Data {
    /// The label of a string literal's trytes (section 10), each emitted
    /// once. Labels have a `$`, which no Tryst name has (abi.md 3).
    pub fn string(&mut self, trytes: &[i64]) -> String {
        if let Some(l) = self.strings.get(trytes) {
            return l.clone();
        }
        let label = format!("tryst$str${}", self.strings.len() + 1);
        // An empty string still gets a tryte, so its label names one.
        let values: Vec<String> = if trytes.is_empty() {
            vec!["0".into()]
        } else {
            trytes.iter().map(i64::to_string).collect()
        };
        self.data(&label, ".tryte", &values);
        self.strings.insert(trytes.to_vec(), label.clone());
        label
    }

    /// The label of a float literal's word.
    pub fn float(&mut self, text: &str) -> String {
        if let Some(l) = self.floats.get(text) {
            return l.clone();
        }
        let label = format!("tryst$flt${}", self.floats.len() + 1);
        self.data(&label, ".float", &[text.to_string()]);
        self.floats.insert(text.to_string(), label.clone());
        label
    }

    /// `label`, then `values` under `directive`, a dozen to a line.
    fn data(&mut self, label: &str, directive: &str, values: &[String]) {
        for (i, chunk) in values.chunks(12).enumerate() {
            let head = if i == 0 { format!("{label}:") } else { String::new() };
            self.lines.push(format!("{head:<16}{directive} {}", chunk.join(", ")));
        }
    }
}

/// The assembly symbol of a function, method, `extern fn` or static
/// (section 6): its module path and name joined by `.` (a root item's
/// name alone), a method under its type's path, an `extern fn` the
/// symbol it names.
pub(crate) fn symbol(t: &Typed, def: Def) -> String {
    match def {
        Def::Fn(id) | Def::Static(id) => match &t.program.items[id.0].1 {
            Item::Extern(f) => f.name.clone(),
            _ => t.program.items[id.0].0.join("."),
        },
        Def::Method(imp, idx) => {
            let Item::Impl(i) = &t.program.items[imp.0].1 else { unreachable!("an impl") };
            format!("{}.{}", t.program.items[imp.0].0.join("."), i.methods[idx].name)
        }
        other => unreachable!("only functions and statics have symbols, not {other:?}"),
    }
}

/// The whole program, start code first.
pub(crate) fn module(t: &Typed) -> Result<String, Error> {
    let root = &t.program.meta[0].file;
    let has_main = t.program.items.iter().zip(&t.program.meta).any(|((_, item), meta)| {
        meta.module.is_empty() && matches!(item, Item::Fn(f) if f.name == "main")
    });
    if !has_main {
        return Err(Error::new(root, 0, "a program needs `fn main()` in its root module".into()));
    }
    let mut data = Data::default();
    let mut vregs = 0;
    let mut code = vec![
        format!("# Compiled by detrytus tryst from {root}: docs/tryst.md, docs/abi.md."),
        START.trim_end().to_string(),
        String::new(),
        "# Tryst functions, then their data".to_string(),
        "        .compress".to_string(),
    ];
    let mut statics = Vec::new();
    for (i, (_, item)) in t.program.items.iter().enumerate() {
        let id = ItemId(i);
        let file = &t.program.meta[i].file;
        let main = t.program.meta[i].module.is_empty();
        match item {
            // A normal build checks tests and leaves them out (section 11).
            Item::Fn(f) if !f.test => {
                let mut m = Module { t, data: &mut data, vregs: &mut vregs };
                let sig = &t.sigs[&Def::Fn(id)];
                let sym = symbol(t, Def::Fn(id));
                code.push(String::new());
                code.push(format!("# fn {}, {file}:{}", f.name, f.line));
                let main = main && f.name == "main";
                code.extend(lower::function(&mut m, file, &sym, f, sig, None, main)?);
            }
            Item::Impl(imp) => {
                let ty_id = t.program.impl_type[&id];
                let recv = match t.program.items[ty_id.0].1 {
                    Item::Enum(_) => Ty::Enum(ty_id),
                    _ => Ty::Struct(ty_id),
                };
                for (idx, f) in imp.methods.iter().enumerate() {
                    let def = Def::Method(id, idx);
                    let mut m = Module { t, data: &mut data, vregs: &mut vregs };
                    let sym = symbol(t, def);
                    code.push(String::new());
                    code.push(format!("# fn {sym}, {file}:{}", f.line));
                    let recv = f.receiver.as_ref().map(|_| recv.clone());
                    code.extend(lower::function(
                        &mut m,
                        file,
                        &sym,
                        f,
                        &t.sigs[&def],
                        recv,
                        false,
                    )?);
                }
            }
            Item::Static(s) => statics.push((id, s)),
            _ => {}
        }
    }
    for (id, s) in statics {
        static_data(t, id, s, &mut data)?;
    }
    let mut out = code.join("\n");
    out.push('\n');
    for line in &data.lines {
        out.push_str(line);
        out.push('\n');
    }
    out.push_str("        .nocompress\n");
    Ok(out)
}

/// A static's data: scalars, and arrays of them, from constant
/// initialisers. Structs and enums are Task 9's.
fn static_data(t: &Typed, id: ItemId, s: &StaticDef, data: &mut Data) -> Result<(), Error> {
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
