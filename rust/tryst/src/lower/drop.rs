//! Dropping (docs/tryst.md section 29, abi.md 2.7): the function that
//! drops a value of one type, given its address: the type's own `drop`,
//! then each part that needs dropping, in declaration order. Which values
//! are dropped, and where, is the move check's to say (crate::moves).

use std::collections::HashSet;

use super::{Loc, Lower, Module, R, Reg, mono};
use crate::check::{Sig, Typed};
use crate::types::Ty;

/// The parts of a value that its drop function drops after the value's
/// own `drop`: each part's type and offset.
pub(crate) enum Parts {
    /// A struct's, a tuple's or a closure's.
    Fields(Vec<(Ty, i64)>),
    /// Each variant's, by its index; those of the live one are dropped.
    Variants(Vec<(usize, Vec<(Ty, i64)>)>),
    /// So many elements of one type.
    Elements(Ty, i64),
}

impl Parts {
    pub fn types(&self) -> Vec<&Ty> {
        match self {
            Parts::Fields(fs) => fs.iter().map(|f| &f.0).collect(),
            Parts::Variants(vs) => vs.iter().flat_map(|v| &v.1).map(|f| &f.0).collect(),
            Parts::Elements(e, _) => vec![e],
        }
    }
}

/// The parts of `ty`, a known type, that need dropping.
pub(crate) fn parts(t: &Typed, ty: &Ty) -> Parts {
    let needing = |tys: Vec<Ty>, offsets: Vec<i64>| -> Vec<(Ty, i64)> {
        tys.into_iter().zip(offsets).filter(|(f, _)| t.needs_drop(f)).collect()
    };
    let field_tys = |fs: Vec<crate::types::Field>| fs.into_iter().map(|f| f.ty).collect();
    match ty {
        Ty::Array(e, n) if *n > 0 && t.needs_drop(e) => Parts::Elements((**e).clone(), *n),
        Ty::Tuple(ts) => Parts::Fields(needing(ts.clone(), t.tuple_layout(ts).0)),
        Ty::Closure(c, args) => {
            Parts::Fields(needing(t.closure_fields(*c, args), t.closure_layout(*c, args).0))
        }
        Ty::Adt(id, _) if t.adts.structs.contains_key(id) => {
            let (fields, offsets) = super::struct_fields(t, ty);
            Parts::Fields(needing(field_tys(fields), offsets))
        }
        Ty::Adt(id, _) => {
            let variants = (0..t.adts.enums[id].len()).map(|i| {
                let (fields, offsets) = super::variant_fields(t, ty, i);
                (i, needing(field_tys(fields), offsets))
            });
            Parts::Variants(variants.filter(|(_, fs)| !fs.is_empty()).collect())
        }
        _ => Parts::Fields(Vec::new()),
    }
}

/// The code of `inst`, a drop function (`mono::Instance::drops`).
pub(super) fn function(m: &mut Module, file: &str, inst: &mono::Instance) -> R<Vec<String>> {
    let sig = Sig {
        name: "drop".into(),
        receiver: None,
        params: Vec::new(),
        ret: Ty::Unit,
        external: false,
        from: None,
    };
    let t = m.t;
    let ty = &inst.types[0];
    let mut l = Lower::new(m, file, inst, HashSet::new(), &sig);
    let at = l.vreg();
    l.emit(format!("mv    {at}, a0"));
    if let Some(own) = mono::own_drop(t, ty) {
        l.emit_call(&mono::symbol(t, &own), &[vec![at]], 0);
    }
    match parts(t, ty) {
        Parts::Fields(fs) => l.drop_fields(at, &fs),
        Parts::Variants(vs) if !vs.is_empty() => {
            let tag = l.tag(at, 0, ty);
            let end = l.new_label();
            for (i, fs) in vs {
                let next = l.new_label();
                let k = l.int(i as i128);
                l.emit(format!("bne   {tag}, {k}, {next}"));
                l.drop_fields(at, &fs);
                l.emit(format!("j     {end}"));
                l.label(&next);
            }
            l.label(&end);
        }
        Parts::Variants(_) => {}
        Parts::Elements(e, n) => {
            let size = t.layout(&e).size;
            let (p, count, head) = (l.vreg(), l.vreg(), l.new_label());
            l.emit(format!("mv    {p}, {at}"));
            l.emit(format!("li    {count}, {n}"));
            l.label(&head);
            l.drop_at(&Loc::Mem(p, 0), &e);
            l.emit(format!("addi  {p}, {p}, {size}"));
            l.emit(format!("addi  {count}, {count}, -1"));
            l.emit(format!("bgtz  {count}, {head}"));
        }
    }
    l.finish(Vec::new(), false, false, 0)
}

impl Lower<'_, '_> {
    /// Drops the value of `ty` at `loc`, which needs it.
    pub(super) fn drop_at(&mut self, loc: &Loc, ty: &Ty) {
        let a = self.address_of(loc);
        let sym = mono::symbol(self.t, &mono::Instance::drops(self.t, ty.clone()));
        self.emit_call(&sym, &[vec![a]], 0);
    }

    fn drop_fields(&mut self, base: Reg, fields: &[(Ty, i64)]) {
        for (ty, off) in fields {
            self.drop_at(&Loc::Mem(base, i128::from(*off)), ty);
        }
    }
}
