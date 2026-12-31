//! Match exhaustiveness (docs/tryst.md sections 5, 16 and 18): every
//! `match` must cover every value of what it matches, and so must a
//! `let`'s pattern; an arm no value can reach is a warning, and so is an
//! `if let` or `while let` pattern that always matches. The algorithm is
//! in `usefulness`, the walk over bodies in `crate::walk`; this file turns
//! patterns into the algorithm's form and words its answers.
//!
//! Public only for the crate's integration tests (tests/), which test it
//! directly; not a stable interface. `compile` is the entry.

mod usefulness;

use usefulness::{Ctor, Pat, Space};

use std::collections::HashMap;

use crate::Error;
use crate::check::Typed;
use crate::consts::TRUE;
use crate::resolve::{Def, ItemId, PRELUDE};
use crate::syntax::*;
use crate::types::{Field, Ty, name};
use crate::walk::{inner_blocks, walk_body};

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
            // A trait's default bodies, checked once in its `Self` as
            // every generic body is.
            Item::Trait(tr) => tr
                .items
                .iter()
                .filter_map(|it| match it {
                    TraitItem::Fn(m) => m.body.as_ref(),
                    TraitItem::Type { .. } => None,
                })
                .collect(),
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
        // The `let` patterns of the blocks met so far, by their
        // initialisers, which the walk reaches in source order.
        let mut lets = Lets::new();
        note_lets(body, &mut lets);
        walk_body(body, &mut |e| {
            for b in inner_blocks(e) {
                note_lets(b, &mut lets);
            }
            match lets.get(&e.id) {
                Some((pat, line, false)) => self.whole_let(pat, e, *line)?,
                Some((pat, line, true)) if self.takes_all(pat, e) => {
                    self.warn(*line, "this pattern always matches, so the `else` never runs")
                }
                _ => {}
            }
            match &e.kind {
                ExprKind::Match { scrutinee, arms } => self.one(e, scrutinee, arms),
                ExprKind::IfLet { pat, scrutinee, .. } => {
                    self.always(pat, scrutinee, e.line, "if let", "use `let`");
                    Ok(())
                }
                ExprKind::WhileLet { pat, scrutinee, .. } => {
                    let fix = "the loop ends only by `break` or `return`: use `loop` with a `let`";
                    self.always(pat, scrutinee, e.line, "while let", fix);
                    Ok(())
                }
                _ => Ok(()),
            }
        })
    }

    /// A `let` pattern must match every value of its initialiser `init`.
    fn whole_let(&self, pat: &Pattern, init: &Expr, line: usize) -> Result<(), Error> {
        let ty = &self.t.types[&init.id];
        let space = Space { t: self.t };
        let Some(mut w) =
            space.useful(vec![vec![self.lower(pat)]], vec![Pat::Wild], vec![ty.clone()])
        else {
            return Ok(());
        };
        let w = w.pop().expect("a witness for the one column");
        let message = format!(
            "a `let` pattern must match every value: {} is not covered; add an `else {{ .. }}` that leaves, or use `match` or `if let`",
            self.show(&w, ty)
        );
        Err(Error::new(self.file, line, message))
    }

    /// Warns when an `if let` or `while let` pattern matches every value
    /// of its scrutinee: the test it makes is no test.
    fn always(&mut self, pat: &Pattern, scrutinee: &Expr, line: usize, what: &str, fix: &str) {
        if self.takes_all(pat, scrutinee) {
            self.warn(line, &format!("this `{what}` pattern always matches: {fix}"));
        }
    }

    /// Whether `pat` matches every value of `e`.
    fn takes_all(&self, pat: &Pattern, e: &Expr) -> bool {
        let tys = vec![self.t.types[&e.id].clone()];
        Space { t: self.t }.useful(vec![vec![self.lower(pat)]], vec![Pat::Wild], tys).is_none()
    }

    fn warn(&mut self, line: usize, what: &str) {
        self.warnings.push(format!("{}:{line}: warning: {what}", self.file));
    }

    fn one(&mut self, m: &Expr, scrutinee: &Expr, arms: &[Arm]) -> Result<(), Error> {
        let ty = &self.t.types[&scrutinee.id];
        let space = Space { t: self.t };
        let tys = vec![ty.clone()];
        let mut rows: Vec<Vec<Pat>> = Vec::new();
        // What would be covered if no arm had a guard.
        let mut all = Vec::new();
        for arm in arms {
            let pat = self.lower(&arm.pat);
            if space.useful(rows.clone(), vec![pat.clone()], tys.clone()).is_none() {
                self.warn(arm.line, "this arm is unreachable: earlier arms cover it");
            }
            all.push(vec![pat.clone()]);
            // Whatever its guard says: nothing works out when it holds.
            if arm.guard.is_none() {
                rows.push(vec![pat]);
            }
        }
        let Some(mut w) = space.useful(rows, vec![Pat::Wild], tys.clone()) else {
            return Ok(());
        };
        let guarded = space.useful(all, vec![Pat::Wild], tys).as_ref() != Some(&w);
        let mut w = w.pop().expect("a witness for the one column");
        // A match with no arms misses everything: name a first case.
        if matches!(w, Pat::Wild)
            && let Some(n) = space.variant_count(ty)
            && n > 0
        {
            let arity = space.fields(ty, Ctor::Variant(0)).len();
            w = Pat::Ctor(Ctor::Variant(0), vec![Pat::Wild; arity]);
        }
        let mut message = match (&w, ty.is_int()) {
            (Pat::Wild | Pat::Ctor(Ctor::Range(..), _), true) => {
                format!("{} values not covered: add `_`", name(ty, &self.t.program))
            }
            _ => format!("{} not covered", self.show(&w, ty)),
        };
        if guarded {
            message += " (an arm with a guard covers nothing)";
        }
        Err(Error::new(self.file, m.line, message))
    }

    // --- patterns in the algorithm's form --------------------------------

    fn lower(&self, p: &Pattern) -> Pat {
        let ty = &self.t.types[&p.id];
        match &p.kind {
            PatKind::Elems { pats, .. } => {
                let Ty::Tuple(elems) = ty else { unreachable!("the checker leaves a tuple") };
                let mut subs: Vec<Pat> = pats.iter().map(|q| self.lower(q)).collect();
                subs.resize(elems.len(), Pat::Wild);
                Pat::Ctor(Ctor::Variant(0), subs)
            }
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
            Ty::Adt(id, args) if self.t.adts.enums.contains_key(id) => {
                let Item::Enum(def) = &self.t.program.items[id.0].1 else {
                    unreachable!("an enum")
                };
                let v = &def.variants[i];
                let fields = at(self.t, &self.t.adts.enums[id][i], args);
                let named = matches!(v.kind, VariantKind::Struct(_));
                // The prelude's `Option` and `Result` have their variants
                // in scope by their own names (section 17).
                let path = &self.t.program.items[id.0].0;
                let bare = path[0] == PRELUDE && ["Option", "Result"].contains(&def.name.as_str());
                let enum_name = if bare { String::new() } else { format!("{}::", def.name) };
                format!("{enum_name}{}{}", v.name, self.fields(subs, &fields, named))
            }
            Ty::Adt(id, args) => {
                let Item::Struct(def) = &self.t.program.items[id.0].1 else {
                    unreachable!("a struct")
                };
                let fields = at(self.t, &self.t.adts.structs[id], args);
                format!("{}{}", def.name, self.fields(subs, &fields, true))
            }
            Ty::Tuple(elems) => {
                let shown: Vec<String> =
                    subs.iter().zip(elems).map(|(s, t)| self.show(s, t)).collect();
                format!("({})", shown.join(", "))
            }
            _ => "_".into(),
        }
    }

    /// What follows a constructor's name: nothing for no fields, `(..)`
    /// or ` { .. }` when none is told apart, else the fields that are.
    fn fields(&self, subs: &[Pat], fields: &[Field], named: bool) -> String {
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

/// The `let` patterns met, by their initialisers: each with its line and
/// whether it has an `else`.
type Lets<'a> = HashMap<ExprId, (&'a Pattern, usize, bool)>;

/// Notes the `let` patterns of block `b`.
fn note_lets<'a>(b: &'a Block, lets: &mut Lets<'a>) {
    for s in &b.stmts {
        if let Stmt::LetPat { pat, init, otherwise, line, .. } = s {
            lets.insert(init.id, (pat, *line, otherwise.is_some()));
        }
    }
}

/// A generic struct's or variant's fields at the type arguments `args`,
/// typed as [`Space::fields`] types them.
fn at(t: &Typed, fields: &[Field], args: &[Ty]) -> Vec<Field> {
    let tys = t.field_types(fields, args);
    fields.iter().zip(tys).map(|(f, ty)| Field { ty, ..f.clone() }).collect()
}
