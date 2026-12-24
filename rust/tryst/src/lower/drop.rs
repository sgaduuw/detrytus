//! Dropping (docs/tryst.md section 29, abi.md 2.7): the function that
//! drops a value of one type, given its address: the type's own `drop`,
//! then each part that needs dropping, in declaration order. Which values
//! are dropped, and where, is the move check's to say (`crate::moves`):
//! `drops` does what it lists for a point, at the instance's types.

use std::collections::{HashMap, HashSet};

use super::{Loc, Lower, Module, R, Reg, mono, width};
use crate::check::{Sig, Typed};
use crate::flow::{DropPoint, Step, When};
use crate::moves::{DropAct, Drops, Owner};
use crate::syntax::{Expr, ExprId, ExprKind};
use crate::types::Ty;
use crate::walk::walk_expr;

/// What one body's lowering knows of its drops.
#[derive(Default)]
pub(super) struct State<'a> {
    list: Option<&'a Drops>,
    /// Where each aggregate an expression made is.
    temps: HashMap<ExprId, Loc>,
    /// The register of each flag, made on first use: 1 while the part it
    /// is for has no value.
    flags: HashMap<usize, Reg>,
}

impl<'a> State<'a> {
    pub fn new(t: &'a Typed, inst: &mono::Instance) -> State<'a> {
        // A drop function has no body to list drops for.
        let list = t.moves.bodies.get(&(inst.def, inst.closure)).filter(|_| !inst.drops);
        State { list, ..State::default() }
    }
}

/// The type of each value the body of `inst` drops, at its types, once
/// for each place in its code that does.
pub(super) fn dropped(t: &Typed, inst: &mono::Instance) -> Vec<Ty> {
    let list = t.moves.bodies.get(&(inst.def, inst.closure));
    let acts = list.into_iter().flat_map(|d| d.at.values().flatten());
    let tys = acts.filter_map(|a| match a {
        DropAct::Drop { ty, .. } => Some(mono::concrete(t, inst, ty)),
        DropAct::Flag { .. } => None,
    });
    tys.filter(|ty| t.needs_drop(ty)).collect()
}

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

impl<'a> Lower<'a, '_> {
    /// Does what the move check lists for a point.
    pub(super) fn drops(&mut self, id: ExprId, when: When) {
        self.act((id, when), None);
    }

    /// Drops what the assignment `id` finds at `loc`, a place of type `ty`.
    pub(super) fn drop_old(&mut self, id: ExprId, loc: &Loc, ty: &Ty) {
        self.act((id, When::Old), Some((loc, ty)));
    }

    fn listed(&self, at: DropPoint) -> &'a [DropAct] {
        self.drops.list.and_then(|d| d.at.get(&at)).map_or(&[], Vec::as_slice)
    }

    /// Whether anything is dropped at a point, in this instance.
    pub(super) fn will_drop(&self, id: ExprId, when: When) -> bool {
        self.listed((id, when))
            .iter()
            .any(|a| matches!(a, DropAct::Drop { ty, .. } if self.t.needs_drop(&self.mono(ty))))
    }

    fn act(&mut self, at: DropPoint, target: Option<(&Loc, &Ty)>) {
        for a in self.listed(at) {
            match a {
                DropAct::Flag { flag, gone } => {
                    let list = self.drops.list.expect("it listed this");
                    if self.t.needs_drop(&self.mono(&list.flags[*flag].ty)) {
                        let r = self.flag(*flag);
                        self.emit(format!("li    {r}, {}", i32::from(*gone)));
                    }
                }
                DropAct::Drop { of, steps, ty, unless } => {
                    let ty = self.mono(ty);
                    if !self.t.needs_drop(&ty) {
                        continue;
                    }
                    let skip = self.new_label();
                    for f in unless {
                        let r = self.flag(*f);
                        self.emit(format!("bgtz  {r}, {skip}"));
                    }
                    let (loc, whole) = match of {
                        Owner::Local(l) => (self.locals[l].clone(), self.local_ty(*l)),
                        Owner::Temp(e) => {
                            (self.drops.temps[e].clone(), self.mono(&self.t.types[e]))
                        }
                        Owner::Target => {
                            let (loc, ty) = target.expect("an assignment has a target");
                            (loc.clone(), ty.clone())
                        }
                    };
                    let loc = self.part_at(loc, whole, steps, &skip);
                    self.drop_at(&loc, &ty);
                    self.label(&skip);
                }
            }
        }
    }

    fn flag(&mut self, n: usize) -> Reg {
        if let Some(r) = self.drops.flags.get(&n) {
            return r;
        }
        let r = self.vreg();
        self.drops.flags.insert(n, r);
        r
    }

    /// Where `steps` lead from the value of `ty` at `loc`, or `skip` if a
    /// variant on the way is not the live one.
    fn part_at(&mut self, loc: Loc, mut ty: Ty, steps: &[Step], skip: &str) -> Loc {
        let Loc::Mem(base, mut off) = loc else { unreachable!("an aggregate is in memory") };
        for step in steps {
            let (next, at) = match (step, &ty) {
                (Step::Field(f), Ty::Tuple(ts)) => {
                    let i: usize = f.parse().expect("a tuple's field is a number");
                    (ts[i].clone(), self.t.tuple_layout(ts).0[i])
                }
                (Step::Field(name) | Step::Variant(_, name), _) => {
                    let (fields, offsets) = match step {
                        Step::Variant(i, _) => {
                            self.tag_is(base, off, &ty, *i, skip);
                            self.variant_fields(&ty, *i)
                        }
                        _ => self.struct_fields(&ty),
                    };
                    let i = fields.iter().position(|f| f.name == *name).expect("a checked field");
                    (fields[i].ty.clone(), offsets[i])
                }
                (Step::Index(_) | Step::Slice | Step::Deref, _) => {
                    unreachable!("nothing is moved out of an element or a box")
                }
            };
            off += i128::from(at);
            ty = next;
        }
        Loc::Mem(base, off)
    }

    /// The aggregate `e` is made, at `loc`: the drops that name it find it
    /// there, and what it was moved from is gone.
    pub(super) fn made(&mut self, e: &Expr, loc: &Loc) {
        if self.drops.list.is_none_or(|d| d.at.is_empty()) {
            return;
        }
        self.drops.temps.insert(e.id, loc.clone());
        self.drops(e.id, When::Moved);
        self.drops(e.id, When::Made);
    }

    /// The function's aggregate result `e`, built where its caller wants
    /// it, `slot`. If `e` may return with another result part way, what it
    /// has built by then is dropped after that one is stored, so it is
    /// built elsewhere.
    pub(super) fn result_at(&mut self, slot: Reg, e: &Expr) -> R<()> {
        let (slot, ty) = (Loc::Mem(slot, 0), self.ret.clone());
        let leaves = || {
            let mut f = |e: &Expr| match e.kind {
                ExprKind::Return(_) | ExprKind::Try(_) => Err(()),
                _ => Ok(()),
            };
            walk_expr(e, &mut f).is_err()
        };
        if width(self.t, &ty).is_none() && self.t.needs_drop(&ty) && leaves() {
            let v = self.value(e)?;
            if let Some(&at) = v.first() {
                self.copy(&slot, &Loc::Mem(at, 0), &ty);
            }
            return Ok(());
        }
        self.init_at(&slot, &ty, e)
    }

    /// The condition `e` of an `if` or a `while`: jumps to `to` if it is
    /// false. Its temporaries go first, either way.
    pub(super) fn condition(&mut self, e: &Expr, to: &str) -> R<()> {
        self.drops(e.id, When::Open);
        if !self.will_drop(e.id, When::Temps) {
            return self.branch(e, to, false);
        }
        let v = self.value_as(e, &Ty::Bool)?[0];
        self.drops(e.id, When::Temps);
        self.emit(format!("blez  {v}, {to}"));
        Ok(())
    }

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
