//! Method calls in the checker (docs/tryst.md sections 14 and 20): which
//! method `x.m()` finds, its own type's, a trait's, `clone`, `len` or one
//! of a primitive's.

use super::*;
use crate::resolve::PRELUDE;
use crate::syntax::TraitItem;

/// What a method call `x.m()` finds (section 14).
pub(super) enum Found {
    /// `len` on an array or a slice.
    Len,
    /// A method of the type's own `impl`, by impl and index.
    Inherent(ItemId, usize),
    /// A method a trait gives the type, by trait and item index.
    Trait(ItemId, u32),
    /// `clone`, on a `Clone` type.
    Clone,
    /// A method on a primitive (section 20): its parameters and result.
    Primitive(Vec<Ty>, Ty),
}

impl Checker<'_> {
    /// What `name` names as a method of a value of type `rt`: its own
    /// impl's first, then a trait's, then `clone` and the built-in ones.
    pub(super) fn find_method(&self, rt: &Ty, name: &str, line: usize) -> R<Found> {
        if let Ty::Adt(t, _) = rt
            && let Some(Def::Method(imp, idx)) = self.p.method(*t, name)
            && self.match_impl(imp, rt).is_some()
        {
            return Ok(Found::Inherent(imp, idx));
        }
        // A slice's methods are the prelude's own impls (section 25).
        if let Ty::Slice(_) = rt
            && let Some(Def::Method(imp, idx)) = self.p.slice_method(name)
        {
            return Ok(Found::Inherent(imp, idx));
        }
        let traits = self.traits_with(rt, name);
        match traits[..] {
            [(tr, j)] => return Ok(Found::Trait(tr, j)),
            [(first, _), _, ..] => {
                return self.err(
                    line,
                    format!(
                        "`{name}` is a method of more than one trait for `{}`: call it as `{}::{name}(x)`",
                        self.show(rt),
                        self.trait_name(first)
                    ),
                );
            }
            [] => {}
        }
        if name == "clone" {
            return Ok(Found::Clone);
        }
        match rt {
            Ty::Array(..) | Ty::Slice(_) if name == "len" => return Ok(Found::Len),
            Ty::Array(..) => {
                return self.err(
                    line,
                    format!(
                        "`{}` has one method, `len`: a slice of it, `a[..]`, has more",
                        self.show(rt)
                    ),
                );
            }
            _ => {}
        }
        if let Some((params, ret)) = self.primitive_method(rt, name) {
            return Ok(Found::Primitive(params, ret));
        }
        let viewed = self.adts.row(rt).is_some() && self.p.slice_method(name).is_some();
        let hint = if viewed { ", but a slice of it, `x[..]`, has" } else { "" };
        self.err(line, format!("`{}` has no method `{name}`{hint}", self.show(rt)))
    }

    /// The traits that give `rt` a method `name`: a parameter's bounds'
    /// for a parameter or projection, the traits with an impl for a type.
    fn traits_with(&self, rt: &Ty, name: &str) -> Vec<(ItemId, u32)> {
        let traits: Vec<ItemId> = match rt {
            Ty::Param(..) | Ty::Assoc(..) => {
                self.body.bounds.iter().filter(|(t, _)| t == rt).map(|(_, tr)| *tr).collect()
            }
            _ => self
                .p
                .impls
                .iter()
                .filter(|i| i.trait_.is_some() && self.match_impl(i.item, rt).is_some())
                .filter_map(|i| i.trait_)
                .collect(),
        };
        let bounded = matches!(rt, Ty::Param(..) | Ty::Assoc(..));
        let mut out: Vec<(ItemId, u32)> = Vec::new();
        for tr in traits {
            let Item::Trait(t) = &self.p.items[tr.0].1 else { unreachable!("a trait") };
            let found =
                t.items.iter().position(|it| matches!(it, TraitItem::Fn(f) if f.name == name));
            if let Some(j) = found
                && !out.iter().any(|(x, _)| *x == tr)
            {
                out.push((tr, j as u32));
            }
        }
        // A program's own hides the prelude's (section 17), here by the
        // method's name; and the prelude's own calls find the prelude's.
        // What a bound names is no accident, so there neither hides.
        let ours =
            |tr: ItemId| (self.p.meta[tr.0].module == [PRELUDE]) == (self.body.module == [PRELUDE]);
        if !bounded && out.iter().any(|(tr, _)| ours(*tr)) {
            out.retain(|(tr, _)| ours(*tr));
        }
        out
    }

    /// A method on `Tryte`, `Word` and `DWord` (section 20): the receiver
    /// by value, then its parameters and result.
    fn primitive_method(&self, rt: &Ty, name: &str) -> Option<(Vec<Ty>, Ty)> {
        if !rt.is_int() {
            return None;
        }
        let option = |t: Ty| Ty::Adt(self.option.expect("the prelude declares Option"), vec![t]);
        let me = rt.clone();
        Some(match name {
            "checked_add" | "checked_sub" | "checked_mul" | "checked_div" | "checked_rem" => {
                (vec![me.clone()], option(me))
            }
            "checked_neg" => (Vec::new(), option(me)),
            "wrapping_add" | "wrapping_sub" | "wrapping_mul" | "wrapping_div" | "wrapping_rem"
            | "min" | "max" => (vec![me.clone()], me),
            "wrapping_neg" | "abs" => (Vec::new(), me),
            "signum" => (Vec::new(), Ty::Trit),
            "to_tryte" if me == Ty::Word => (Vec::new(), option(Ty::Tryte)),
            _ => return None,
        })
    }
}
