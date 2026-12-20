//! Patterns (docs/tryst.md section 5): each checked against the type it
//! matches, and the names it binds given their types and holds.

use super::{Checker, Hold, LocalKind, LocalTy, R};
use crate::consts::fits;
use crate::error::REFUSED_BEFORE_CHECK;
use crate::resolve::Def;
use crate::syntax::*;
use crate::types::Ty;

impl Checker<'_> {
    /// Checks pattern `p` against a value of type `ty` held as `hold`, and
    /// gives its bindings their types.
    pub(super) fn pattern(&mut self, p: &Pattern, ty: &Ty, hold: Hold) -> R<()> {
        self.types.insert(p.id, ty.clone());
        let line = p.line;
        let mismatch = |c: &Self, what: &str| {
            c.err(line, format!("{what} cannot match a value of type `{}`", c.show(ty)))
        };
        match &p.kind {
            PatKind::Elems { .. } => unreachable!("{REFUSED_BEFORE_CHECK}"),
            PatKind::Wild => {}
            PatKind::Bind(name) => match self.p.uses.get(&p.id) {
                Some(Def::Const(c)) => {
                    let ct = self.const_ty(*c)?;
                    if ct == Ty::Float {
                        return self.err(line, "a Float constant cannot be a pattern");
                    }
                    if ct != *ty {
                        return mismatch(
                            self,
                            &format!("constant `{name}`, a `{}`,", self.show(&ct)),
                        );
                    }
                    self.const_value(*c)?;
                }
                Some(Def::Variant(t, _)) => {
                    if *ty != Ty::Adt(*t, Vec::new()) {
                        return mismatch(self, &format!("`{name}`"));
                    }
                }
                _ => {
                    // Slices stay in section 3's places (R18, R33).
                    if matches!(ty, Ty::Slice(_)) {
                        return self.err(line, "a slice cannot be bound by a pattern");
                    }
                    let l = self.p.bindings[&p.id];
                    let local = LocalTy {
                        ty: ty.clone(),
                        kind: LocalKind::Pattern(hold),
                        mutable: hold == Hold::Exclusive,
                    };
                    // A later alternative of `a | b` binds the same local.
                    if let Some(old) = &self.locals[l.0 as usize]
                        && old.ty != *ty
                    {
                        return self.err(
                            line,
                            format!(
                                "`{name}` is a `{}` in one alternative and a `{}` in another",
                                self.show(&old.ty),
                                self.show(ty)
                            ),
                        );
                    }
                    self.set_local(l, local);
                }
            },
            PatKind::Bool(_) => {
                if *ty != Ty::Bool {
                    return mismatch(self, "a bool");
                }
            }
            PatKind::Int(v) => self.int_pattern(&[*v], ty, line)?,
            PatKind::Range { lo, hi } => {
                self.int_pattern(&[*lo, *hi], ty, line)?;
                if lo > hi {
                    return self.err(line, format!("the range {lo}..={hi} is empty"));
                }
            }
            PatKind::Path(path) => match self.p.uses[&p.id] {
                Def::Variant(t, i) => {
                    if *ty != Ty::Adt(t, Vec::new()) {
                        return mismatch(self, &format!("`{}`", path.join("::")));
                    }
                    if self.variant_kind(t, i) != Some(true) {
                        let shown = path.join("::");
                        return self
                            .err(line, format!("`{shown}` carries data: write `{shown}(..)`"));
                    }
                }
                _ => {
                    if *ty != Ty::Trit {
                        return mismatch(self, "a Trit value");
                    }
                }
            },
            PatKind::Tuple { path, pats, rest } => {
                let shown = path.join("::");
                let Def::Variant(t, i) = self.p.uses[&p.id] else { unreachable!("a variant") };
                if *ty != Ty::Adt(t, Vec::new()) {
                    return mismatch(self, &format!("`{shown}`"));
                }
                if self.variant_kind(t, i) != Some(false) {
                    return self
                        .err(line, format!("`{shown}` is not a variant with a list of values"));
                }
                let fields = self.adts.enums[&t][i].clone();
                if pats.len() > fields.len() || (!rest && pats.len() != fields.len()) {
                    return self.err(
                        line,
                        format!(
                            "`{shown}` carries {} values, but the pattern has {}",
                            fields.len(),
                            pats.len()
                        ),
                    );
                }
                for (q, f) in pats.iter().zip(&fields) {
                    self.pattern(q, &f.ty, hold)?;
                }
            }
            PatKind::Struct { path, fields, rest } => {
                let shown = path.join("::");
                let (want, defs, owner) = match self.p.uses[&p.id] {
                    Def::Struct(s) => (Ty::Adt(s, Vec::new()), self.adts.structs[&s].clone(), s),
                    Def::Variant(t, i) if self.variant_kind(t, i).is_none() => {
                        (Ty::Adt(t, Vec::new()), self.adts.enums[&t][i].clone(), t)
                    }
                    _ => return self.err(line, format!("`{shown}` has no named fields")),
                };
                if *ty != want {
                    return mismatch(self, &format!("`{shown}`"));
                }
                let mut seen: Vec<&str> = Vec::new();
                for fp in fields {
                    let Some(f) = defs.iter().find(|f| f.name == fp.name) else {
                        return self.err(fp.line, format!("`{shown}` has no field `{}`", fp.name));
                    };
                    if seen.contains(&fp.name.as_str()) {
                        return self.err(fp.line, format!("field `{}` is named twice", fp.name));
                    }
                    seen.push(&fp.name);
                    if !self.visible(f.public, &self.p.meta[owner.0].module) {
                        return self
                            .err(fp.line, format!("field `{}` of `{shown}` is private", f.name));
                    }
                    self.pattern(&fp.pat, &f.ty, hold)?;
                }
                if !rest && let Some(f) = defs.iter().find(|f| !seen.contains(&f.name.as_str())) {
                    return self.err(
                        line,
                        format!("the pattern does not name field `{}` of `{shown}`: name it or add `..`", f.name),
                    );
                }
            }
            PatKind::Or(alts) => {
                for alt in alts {
                    self.pattern(alt, ty, hold)?;
                }
            }
        }
        Ok(())
    }

    fn int_pattern(&self, values: &[i128], ty: &Ty, line: usize) -> R<()> {
        if !ty.is_int() {
            return self
                .err(line, format!("an integer cannot match a value of type `{}`", self.show(ty)));
        }
        if let Some(v) = values.iter().find(|v| !fits(**v, ty)) {
            return self.err(line, format!("{v} does not fit a {}", self.show(ty).to_lowercase()));
        }
        Ok(())
    }
}
