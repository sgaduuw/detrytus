//! Places through the library's heap types (docs/tryst.md section 30):
//! `v[i]` and `v[a..b]` on a `Vec` or, to read, a `String`, and `*b` on a
//! `Box`. The one test of which types these are, by the prelude's item
//! and not by name, which the checker, the move and exclusivity checks
//! and lowering all ask.

use super::Checker;
use crate::resolve::ItemId;
use crate::types::{Adts, Derived, Ty};

/// The prelude's heap types, whose values own what is behind a pointer.
#[derive(Debug, Clone, Default)]
pub struct HeapTypes {
    pub vec: Option<ItemId>,
    pub boxed: Option<ItemId>,
    pub string: Option<ItemId>,
}

impl Adts {
    /// What a `ty` holds a row of behind its pointer, if it is a `Vec` or
    /// a `String`.
    pub(crate) fn row<'t>(&self, ty: &'t Ty) -> Option<&'t Ty> {
        if self.is_string(ty) { Some(&Ty::Tryte) } else { only_arg(self.heap.vec, ty) }
    }

    pub(crate) fn is_string(&self, ty: &Ty) -> bool {
        matches!(ty, Ty::Adt(id, _) if Some(*id) == self.heap.string)
    }

    /// What a `ty` holds one of behind its pointer, if it is a `Box`.
    pub(crate) fn boxed<'t>(&self, ty: &'t Ty) -> Option<&'t Ty> {
        only_arg(self.heap.boxed, ty)
    }

    /// What a `ty` keeps on the heap, if it is one of these.
    pub(crate) fn on_heap<'t>(&self, ty: &'t Ty) -> Option<&'t Ty> {
        self.row(ty).or_else(|| self.boxed(ty))
    }
}

fn only_arg(item: Option<ItemId>, ty: &Ty) -> Option<&Ty> {
    match ty {
        Ty::Adt(id, args) if Some(*id) == item => args.first(),
        _ => None,
    }
}

impl Checker<'_> {
    /// What to write for the trait `d` that one of these types, or a
    /// slice, is without, and which no `derive` gives it.
    pub(super) fn instead(&self, ty: &Ty, d: Derived) -> &'static str {
        let text = self.adts.is_string(ty) || *ty == Ty::Slice(Box::new(Ty::Tryte));
        let of_these = self.adts.row(ty).is_some();
        match d {
            Derived::Eq | Derived::Ord if text => ": `compare_text(a, b)` orders two texts",
            Derived::Eq if of_these => ": `a[..].same(b[..])` compares their elements",
            Derived::Eq if matches!(ty, Ty::Slice(_)) => ": `a.same(b)` compares their elements",
            Derived::Clone if self.adts.is_string(ty) => ": `String::of(s[..])` makes a copy",
            Derived::Clone if of_these => ": `Vec::of(v[..])` makes a copy",
            _ => "",
        }
    }
}
