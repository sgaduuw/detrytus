//! Match exhaustiveness (docs/tryst.md section 5): every `match` must
//! cover every value of what it matches, and an arm no value can reach
//! is a warning. The algorithm is in `usefulness`, the walk over bodies
//! in `crate::walk`; this file turns patterns into the algorithm's form
//! and words its answers.
//!
//! Public only for the crate's integration tests (tests/), which test it
//! directly; not a stable interface. `compile` is the entry.

mod usefulness;

use usefulness::{Ctor, Pat, Space};

use crate::Error;
use crate::check::Typed;
use crate::consts::TRUE;
use crate::error::REFUSED_BEFORE_CHECK;
use crate::resolve::{Def, ItemId};
use crate::syntax::*;
use crate::types::{Ty, name};
use crate::walk::walk_body;

/// Checks every `match` in the program. The first one that misses a case
/// is an error naming the case; the warnings, one per arm that can never
/// run, are given as `file:line: warning: ...` lines in source order.
pub fn check_matches(t: &Typed) -> Result<Vec<String>, Error> {
    let mut warnings = Vec::new();
    for (idx, (_, item)) in t.program.items.iter().enumerate() {
        let file = &t.program.meta[idx].file;
        let bodies: Vec<&Block> = match item {
            Item::Fn(f) => vec![&f.body],
            Item::Impl(imp) => imp.methods.iter().map(|m| &m.body).collect(),
            _ => continue,
        };
        for body in bodies {
            Matches { t, file, warnings: &mut warnings }.block(body)?;
        }
    }
    Ok(warnings)
}

struct Matches<'a> {
    t: &'a Typed,
    file: &'a str,
    warnings: &'a mut Vec<String>,
}

impl Matches<'_> {
    fn block(&mut self, body: &Block) -> Result<(), Error> {
        walk_body(body, &mut |e| match &e.kind {
            ExprKind::Match { scrutinee, arms } => self.one(e, scrutinee, arms),
            _ => Ok(()),
        })
    }

    fn one(&mut self, m: &Expr, scrutinee: &Expr, arms: &[Arm]) -> Result<(), Error> {
        let ty = &self.t.types[&scrutinee.id];
        let space = Space { t: self.t };
        let tys = vec![ty.clone()];
        let mut rows: Vec<Vec<Pat>> = Vec::new();
        for arm in arms {
            let pat = self.lower(&arm.pat);
            if space.useful(rows.clone(), vec![pat.clone()], tys.clone()).is_none() {
                self.warnings.push(format!(
                    "{}:{}: warning: this arm is unreachable: earlier arms cover it",
                    self.file, arm.line
                ));
            }
            rows.push(vec![pat]);
        }
        let Some(mut w) = space.useful(rows, vec![Pat::Wild], tys) else {
            return Ok(());
        };
        let mut w = w.pop().expect("a witness for the one column");
        // A match with no arms misses everything: name a first case.
        if matches!(w, Pat::Wild)
            && let Some(n) = space.variant_count(ty)
            && n > 0
        {
            let arity = space.fields(ty, Ctor::Variant(0)).len();
            w = Pat::Ctor(Ctor::Variant(0), vec![Pat::Wild; arity]);
        }
        let message = match (&w, ty.is_int()) {
            (Pat::Wild | Pat::Ctor(Ctor::Range(..), _), true) => {
                format!("{} values not covered: add `_`", name(ty, &self.t.program))
            }
            _ => format!("{} not covered", self.show(&w, ty)),
        };
        Err(Error::new(self.file, m.line, message))
    }

    // --- patterns in the algorithm's form --------------------------------

    fn lower(&self, p: &Pattern) -> Pat {
        let ty = &self.t.types[&p.id];
        match &p.kind {
            PatKind::Elems { .. } => unreachable!("{REFUSED_BEFORE_CHECK}"),
            PatKind::Wild => Pat::Wild,
            PatKind::Bind(_) => match self.t.program.uses.get(&p.id) {
                Some(Def::Const(c)) => self.value(self.t.consts[c], ty),
                Some(Def::Variant(e, i)) => self.variant(*e, *i, Vec::new()),
                _ => Pat::Wild,
            },
            PatKind::Bool(b) => Pat::Ctor(Ctor::Variant(usize::from(*b)), Vec::new()),
            PatKind::Int(v) => Pat::Ctor(Ctor::Range(*v, *v), Vec::new()),
            PatKind::Range { lo, hi } => Pat::Ctor(Ctor::Range(*lo, *hi), Vec::new()),
            PatKind::Path(_) => match self.t.program.uses[&p.id] {
                Def::Variant(e, i) => self.variant(e, i, Vec::new()),
                Def::Builtin("Trit::Neg") => Pat::Ctor(Ctor::Variant(0), Vec::new()),
                Def::Builtin("Trit::Zero") => Pat::Ctor(Ctor::Variant(1), Vec::new()),
                Def::Builtin(_) => Pat::Ctor(Ctor::Variant(2), Vec::new()),
                other => unreachable!("the checker leaves a variant or a Trit here: {other:?}"),
            },
            PatKind::Tuple { pats, .. } => {
                let Def::Variant(e, i) = self.t.program.uses[&p.id] else {
                    unreachable!("the checker leaves a variant here")
                };
                self.variant(e, i, pats.iter().map(|q| self.lower(q)).collect())
            }
            PatKind::Struct { fields, .. } => {
                let (ctor, defs) = match self.t.program.uses[&p.id] {
                    Def::Struct(s) => (Ctor::Variant(0), &self.t.adts.structs[&s]),
                    Def::Variant(e, i) => (Ctor::Variant(i), &self.t.adts.enums[&e][i]),
                    other => unreachable!("the checker leaves a struct or variant: {other:?}"),
                };
                let subs = defs
                    .iter()
                    .map(|d| {
                        fields
                            .iter()
                            .find(|f| f.name == d.name)
                            .map_or(Pat::Wild, |f| self.lower(&f.pat))
                    })
                    .collect();
                Pat::Ctor(ctor, subs)
            }
            PatKind::Or(alts) => {
                let mut flat = Vec::new();
                for alt in alts {
                    match self.lower(alt) {
                        Pat::Or(inner) => flat.extend(inner),
                        one => flat.push(one),
                    }
                }
                Pat::Or(flat)
            }
        }
    }

    /// A variant with the fields it names, in order; the rest are `_`
    /// (a trailing `..`).
    fn variant(&self, e: ItemId, i: usize, mut subs: Vec<Pat>) -> Pat {
        let arity = self.t.adts.enums[&e][i].len();
        subs.resize(arity, Pat::Wild);
        Pat::Ctor(Ctor::Variant(i), subs)
    }

    /// A constant's value as a constructor of its type (see crate::consts
    /// for how values are held).
    fn value(&self, v: i128, ty: &Ty) -> Pat {
        match ty {
            Ty::Bool => Pat::Ctor(Ctor::Variant(usize::from(v == TRUE)), Vec::new()),
            Ty::Trit => Pat::Ctor(Ctor::Variant((v + 1) as usize), Vec::new()),
            _ => Pat::Ctor(Ctor::Range(v, v), Vec::new()),
        }
    }

    // --- the words -------------------------------------------------------

    /// A missing value as the programmer would write the pattern.
    fn show(&self, w: &Pat, ty: &Ty) -> String {
        let (i, subs) = match w {
            Pat::Ctor(Ctor::Variant(i), subs) => (*i, subs),
            // A piece of an integer's values.
            Pat::Ctor(Ctor::Range(lo, hi), _) if lo == hi => return lo.to_string(),
            Pat::Ctor(Ctor::Range(lo, hi), _) => return format!("{lo}..={hi}"),
            _ => return "_".into(),
        };
        match ty {
            Ty::Bool => (if i == 1 { "true" } else { "false" }).into(),
            Ty::Trit => ["Trit::Neg", "Trit::Zero", "Trit::Pos"][i].into(),
            Ty::Adt(id, _) if self.t.adts.enums.contains_key(id) => {
                let Item::Enum(def) = &self.t.program.items[id.0].1 else {
                    unreachable!("an enum")
                };
                let v = &def.variants[i];
                let fields = &self.t.adts.enums[id][i];
                let named = matches!(v.kind, VariantKind::Struct(_));
                format!("{}::{}{}", def.name, v.name, self.fields(subs, fields, named))
            }
            Ty::Adt(id, _) => {
                let Item::Struct(def) = &self.t.program.items[id.0].1 else {
                    unreachable!("a struct")
                };
                format!("{}{}", def.name, self.fields(subs, &self.t.adts.structs[id], true))
            }
            _ => "_".into(),
        }
    }

    /// What follows a constructor's name: nothing for no fields, `(..)`
    /// or ` { .. }` when none is told apart, else the fields that are.
    fn fields(&self, subs: &[Pat], fields: &[crate::types::Field], named: bool) -> String {
        if fields.is_empty() {
            return if named { " { .. }".into() } else { String::new() };
        }
        let told: Vec<(usize, String)> = subs
            .iter()
            .zip(fields)
            .enumerate()
            .filter(|(_, (s, _))| !matches!(s, Pat::Wild))
            .map(|(k, (s, f))| (k, self.show(s, &f.ty)))
            .collect();
        match (named, told.is_empty()) {
            (false, true) => "(..)".into(),
            (true, true) => " { .. }".into(),
            (false, false) => {
                let all: Vec<String> =
                    subs.iter().zip(fields).map(|(s, f)| self.show(s, &f.ty)).collect();
                format!("({})", all.join(", "))
            }
            (true, false) => {
                let shown: Vec<String> =
                    told.iter().map(|(k, s)| format!("{}: {s}", fields[*k].name)).collect();
                let rest = if told.len() < fields.len() { ", .." } else { "" };
                format!(" {{ {}{rest} }}", shown.join(", "))
            }
        }
    }
}
