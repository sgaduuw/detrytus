//! Places through the library's heap types (docs/tryst.md section 30):
//! `v[i]` and `v[a..b]` on a `Vec`, `*b` on a `Box`. The one test of
//! which types these are, by the prelude's item and not by name, which
//! the checker, the move and exclusivity checks and lowering all ask.

use crate::resolve::ItemId;
use crate::types::{Adts, Ty};

/// The prelude's heap types, whose values own what is behind a pointer.
#[derive(Debug, Clone, Default)]
pub struct HeapTypes {
    pub vec: Option<ItemId>,
    pub boxed: Option<ItemId>,
}

impl Adts {
    /// What a `ty` holds a row of behind its pointer, if it is a `Vec`.
    pub(crate) fn row<'t>(&self, ty: &'t Ty) -> Option<&'t Ty> {
        only_arg(self.heap.vec, ty)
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
