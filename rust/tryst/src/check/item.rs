//! Items (docs/tryst.md section 6): struct and enum fields, signatures,
//! `main` and tests, statics, function bodies, and constants computed
//! when first asked for.

use super::*;
use crate::consts::{ConstEnv, FLOAT_COMPUTED, eval_const};

impl Checker<'_> {
    fn in_item<T>(&mut self, id: ItemId, f: impl FnOnce(&mut Self) -> R<T>) -> R<T> {
        let meta = &self.p.meta[id.0];
        let fresh =
            Body { file: meta.file.clone(), module: meta.module.clone(), ..Body::default() };
        let saved = std::mem::replace(&mut self.body, fresh);
        let r = f(self);
        self.body = saved;
        r
    }

    pub(super) fn program(&mut self) -> R<()> {
        let items = &self.p.items;
        for i in 0..items.len() {
            self.in_item(ItemId(i), |c| c.adt(ItemId(i)))?;
        }
        let mut done = vec![false; items.len()];
        for i in 0..items.len() {
            self.contains_itself(ItemId(i), &mut Vec::new(), &mut done)?;
        }
        self.adts_ready = true;
        for (ty, file, line) in std::mem::take(&mut self.to_size) {
            self.fits_memory(&ty, &file, line)?;
        }
        for (i, (_, item)) in items.iter().enumerate() {
            let ty = match item {
                Item::Struct(_) => Ty::Struct(ItemId(i)),
                Item::Enum(_) => Ty::Enum(ItemId(i)),
                _ => continue,
            };
            let file = self.p.meta[i].file.clone();
            self.fits_memory(&ty, &file, item_line(item))?;
        }
        for i in 0..items.len() {
            self.in_item(ItemId(i), |c| c.signatures(ItemId(i)))?;
        }
        for (i, (_, item)) in items.iter().enumerate() {
            let id = ItemId(i);
            match item {
                Item::Const(c) => {
                    if self.const_ty(id)? == Ty::Float {
                        self.in_item(id, |s| s.float_const(c))?;
                    } else {
                        self.const_value(id)?;
                    }
                }
                Item::Static(s) => self.in_item(id, |c| c.static_item(id, s))?,
                Item::Fn(f) => self.in_item(id, |c| c.function(Def::Fn(id), f))?,
                Item::Impl(imp) => {
                    for (idx, m) in imp.methods.iter().enumerate() {
                        self.in_item(id, |c| c.function(Def::Method(id, idx), m))?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// A struct's fields or an enum's variants.
    fn adt(&mut self, id: ItemId) -> R<()> {
        match &self.p.items[id.0].1 {
            Item::Struct(s) => {
                let fields = self.fields(&s.fields)?;
                self.adts.structs.insert(id, fields);
            }
            Item::Enum(e) => {
                let mut variants = Vec::new();
                for v in &e.variants {
                    variants.push(match &v.kind {
                        VariantKind::Unit => Vec::new(),
                        // A variant's fields are as visible as the enum
                        // (section 3), so none is private to it.
                        VariantKind::Struct(fields) => self
                            .fields(fields)?
                            .into_iter()
                            .map(|f| Field { public: true, ..f })
                            .collect(),
                        VariantKind::Tuple(tys) => {
                            let mut out = Vec::new();
                            for (i, t) in tys.iter().enumerate() {
                                let ty = self.field_ty(t)?;
                                out.push(Field { name: i.to_string(), public: true, ty });
                            }
                            out
                        }
                    });
                }
                self.adts.enums.insert(id, variants);
            }
            _ => {}
        }
        Ok(())
    }

    fn fields(&mut self, defs: &[FieldDef]) -> R<Vec<Field>> {
        defs.iter()
            .map(|f| {
                Ok(Field { name: f.name.clone(), public: f.public, ty: self.field_ty(&f.ty)? })
            })
            .collect()
    }

    fn field_ty(&mut self, t: &TypeExpr) -> R<Ty> {
        let ty = self.ty(t)?;
        self.no_slice(&ty, "a field", t.line)?;
        Ok(ty)
    }

    /// A struct or enum that holds itself, not through a pointer, has no
    /// size. A depth-first walk over what holds what: `done` has the
    /// items finished, `path` the walk to the current one.
    fn contains_itself(&self, id: ItemId, path: &mut Vec<ItemId>, done: &mut Vec<bool>) -> R<()> {
        if done[id.0] {
            return Ok(());
        }
        if path.contains(&id) {
            let n = self.p.items[id.0].0.join("::");
            return Err(Error::new(
                &self.p.meta[id.0].file,
                item_line(&self.p.items[id.0].1),
                format!("`{n}` contains itself, so it has no size"),
            ));
        }
        let fields: Vec<&Field> = match (self.adts.structs.get(&id), self.adts.enums.get(&id)) {
            (Some(f), _) => f.iter().collect(),
            (_, Some(v)) => v.iter().flatten().collect(),
            _ => Vec::new(),
        };
        path.push(id);
        for f in fields {
            let mut ty = &f.ty;
            while let Ty::Array(t, _) = ty {
                ty = t;
            }
            if let Ty::Struct(t) | Ty::Enum(t) = ty {
                self.contains_itself(*t, path, done)?;
            }
        }
        path.pop();
        done[id.0] = true;
        Ok(())
    }

    fn signatures(&mut self, id: ItemId) -> R<()> {
        match &self.p.items[id.0].1 {
            Item::Fn(f) => {
                let sig = self.sig(&f.name, None, &f.params, f.ret.as_ref(), false, f.line)?;
                self.fn_rules(id, f, &sig)?;
                self.sigs.insert(Def::Fn(id), sig);
            }
            Item::Extern(f) => {
                let sig = self.sig(&f.name, None, &f.params, f.ret.as_ref(), true, f.line)?;
                self.sigs.insert(Def::Fn(id), sig);
            }
            Item::Impl(imp) => {
                for (idx, m) in imp.methods.iter().enumerate() {
                    if m.test {
                        return self.err(m.line, "a test is a function, not a method");
                    }
                    let recv = m.receiver.as_ref().map(|r| (r.mode, r.mutable));
                    let sig = self.sig(&m.name, recv, &m.params, m.ret.as_ref(), false, m.line)?;
                    self.sigs.insert(Def::Method(id, idx), sig);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn sig(
        &mut self,
        name: &str,
        receiver: Option<(Mode, bool)>,
        params: &[Param],
        ret: Option<&TypeExpr>,
        external: bool,
        line: usize,
    ) -> R<Sig> {
        let mut out = Vec::new();
        for p in params {
            let ty = self.ty(&p.ty)?;
            if p.mode == Mode::Sink && matches!(ty, Ty::Slice(_)) {
                return self.err(p.line, "a slice cannot be a `sink` parameter");
            }
            out.push(ParamTy { name: p.name.clone(), mode: p.mode, mutable: p.mutable, ty });
        }
        let ret = match ret {
            Some(t) => self.ty(t)?,
            None => Ty::Unit,
        };
        if matches!(ret, Ty::Slice(_)) {
            return self.err(
                line,
                "a function cannot return a slice (functions that return a projection come with stage 2)",
            );
        }
        Ok(Sig { name: name.to_string(), receiver, params: out, ret, external })
    }

    /// `main` and tests have fixed signatures (sections 6 and 11).
    fn fn_rules(&self, id: ItemId, f: &FnDef, sig: &Sig) -> R<()> {
        if f.test && (!sig.params.is_empty() || sig.ret != Ty::Unit) {
            return self.err(f.line, "a test takes no parameters and gives no result");
        }
        let root = self.p.meta[id.0].module.is_empty();
        if root
            && f.name == "main"
            && (!sig.params.is_empty() || !matches!(sig.ret, Ty::Unit | Ty::Word))
        {
            return self.err(f.line, "`main` takes no parameters and returns a `Word` or nothing");
        }
        Ok(())
    }

    fn function(&mut self, def: Def, f: &FnDef) -> R<()> {
        let sig = self.sigs[&def].clone();
        if let Some(r) = &f.receiver {
            let Def::Method(imp, _) = def else { unreachable!("only a method has self") };
            let ty = match self.p.items[self.p.impl_type[&imp].0].1 {
                Item::Enum(_) => Ty::Enum(self.p.impl_type[&imp]),
                _ => Ty::Struct(self.p.impl_type[&imp]),
            };
            self.param_local(r.id, r.mode, r.mutable, ty);
        }
        for (p, pt) in f.params.iter().zip(&sig.params) {
            self.param_local(p.id, p.mode, p.mutable, pt.ty.clone());
        }
        self.body.ret = Some(sig.ret.clone());
        let got = self.block(&f.body, Some(&sig.ret))?;
        let line = f.body.tail.as_ref().map_or(f.line, |t| t.line);
        self.coerce(&got, &sig.ret, line)?;
        self.no_move_by_index_tail(&f.body)
    }

    fn param_local(&mut self, id: ExprId, mode: Mode, mutable: bool, ty: Ty) {
        let mutable = mode == Mode::Inout || (mode == Mode::Sink && mutable);
        self.set_local(self.p.bindings[&id], LocalTy { ty, kind: LocalKind::Param(mode), mutable });
    }

    fn static_item(&mut self, id: ItemId, s: &StaticDef) -> R<()> {
        let ty = self.static_ty(id)?;
        self.expect(&s.init, &ty)?;
        self.static_init(&s.init)
    }

    pub(super) fn static_ty(&mut self, id: ItemId) -> R<Ty> {
        if let Some(t) = self.statics.get(&id) {
            return Ok(t.clone());
        }
        let Item::Static(s) = &self.p.items[id.0].1 else { unreachable!("a static") };
        let ty = self.in_item(id, |c| {
            let ty = c.ty(&s.ty)?;
            c.no_slice(&ty, "a static", s.line)?;
            Ok(ty)
        })?;
        self.statics.insert(id, ty.clone());
        Ok(ty)
    }

    /// A static's initialiser is a constant expression, or a literal of
    /// an array, struct or enum built from them (section 6).
    fn static_init(&mut self, e: &Expr) -> R<()> {
        match &e.kind {
            ExprKind::Array(elems) => elems.iter().try_for_each(|x| self.static_init(x)),
            ExprKind::Repeat { elem, .. } => self.static_init(elem),
            ExprKind::StructLit { fields, .. } => {
                fields.iter().try_for_each(|f| self.static_init(&f.value))
            }
            ExprKind::Call { callee, args }
                if matches!(self.p.uses.get(&callee.id), Some(Def::Variant(..))) =>
            {
                args.iter().try_for_each(|a| self.static_init(&a.expr))
            }
            ExprKind::Path(_) if matches!(self.p.uses.get(&e.id), Some(Def::Variant(..))) => Ok(()),
            ExprKind::Unit => Ok(()),
            _ if float_literal(e) => Ok(()),
            _ => self.const_eval(e).map(|_| ()),
        }
    }

    // --- constants -----------------------------------------------------------

    pub(super) fn const_ty(&mut self, id: ItemId) -> R<Ty> {
        let Item::Const(c) = &self.p.items[id.0].1 else { unreachable!("a const") };
        self.in_item(id, |s| {
            let ty = s.ty(&c.ty)?;
            match ty {
                Ty::Bool | Ty::Trit | Ty::Tryte | Ty::Word | Ty::DWord | Ty::Float => Ok(ty),
                _ => s.err(
                    c.line,
                    format!(
                        "a constant is a bool, a Trit, an integer or a Float, not `{}`: use a `static` for data",
                        s.show(&ty)
                    ),
                ),
            }
        })
    }

    /// A constant's value, computed when first asked for.
    pub(super) fn const_value(&mut self, id: ItemId) -> R<i128> {
        if let Some(v) = self.consts.get(&id) {
            return Ok(*v);
        }
        let Item::Const(c) = &self.p.items[id.0].1 else { unreachable!("a const") };
        if self.evaluating.contains(&id) {
            return self.in_item(id, |s| {
                s.err(c.line, format!("constant `{}` depends on itself", c.name))
            });
        }
        self.evaluating.push(id);
        let r = self.in_item(id, |s| {
            let ty = s.const_ty(id)?;
            s.const_shape(&c.value)?;
            s.expect(&c.value, &ty)?;
            s.const_eval(&c.value)
        });
        self.evaluating.pop();
        let v = r?;
        self.consts.insert(id, v);
        Ok(v)
    }

    /// A `Float` constant is a float literal or its negation in stage 1
    /// (R32); it has no entry in `consts`, and lowering reads the literal.
    fn float_const(&mut self, c: &ConstDef) -> R<()> {
        self.expect(&c.value, &Ty::Float)?;
        if !float_literal(&c.value) {
            return self.err(c.value.line, FLOAT_COMPUTED);
        }
        Ok(())
    }

    /// Refuses an expression that cannot be constant, before it is type
    /// checked: an array length is checked while signatures and fields
    /// are still being made, so a call or a struct literal there must
    /// never reach them (section 6: literals, constants and operators).
    fn const_shape(&self, e: &Expr) -> R<()> {
        match &e.kind {
            ExprKind::Int(_)
            | ExprKind::Char(_)
            | ExprKind::Bool(_)
            | ExprKind::Float(_)
            | ExprKind::Path(_) => Ok(()),
            ExprKind::Unary { op, expr } if *op != UnOp::Deref => self.const_shape(expr),
            ExprKind::Cast { expr, .. } => self.const_shape(expr),
            ExprKind::Binary { lhs, rhs, .. } => {
                self.const_shape(lhs)?;
                self.const_shape(rhs)
            }
            _ => self.err(e.line, "this is not a constant expression"),
        }
    }

    /// The value of a checked constant expression.
    pub(super) fn const_eval(&mut self, e: &Expr) -> R<i128> {
        let mut deps = Vec::new();
        self.const_deps(e, &mut deps);
        for d in deps {
            // A Float constant has no value here: eval_const refuses the
            // use, at its line.
            let Item::Const(c) = &self.p.items[d.0].1 else { unreachable!("a const") };
            if self.types.get(&c.ty.id) != Some(&Ty::Float) {
                self.const_value(d)?;
            }
        }
        let env = ConstEnv {
            uses: &self.p.uses,
            types: &self.types,
            consts: &self.consts,
            file: &self.body.file,
        };
        eval_const(e, &env)
    }

    /// The constants an expression names, where eval_const would look.
    fn const_deps(&self, e: &Expr, out: &mut Vec<ItemId>) {
        match &e.kind {
            ExprKind::Path(_) => {
                if let Some(Def::Const(c)) = self.p.uses.get(&e.id) {
                    out.push(*c);
                }
            }
            ExprKind::Unary { expr, .. } | ExprKind::Cast { expr, .. } => {
                self.const_deps(expr, out)
            }
            ExprKind::Binary { lhs, rhs, .. } => {
                self.const_deps(lhs, out);
                self.const_deps(rhs, out);
            }
            _ => {}
        }
    }

    /// An array length or repeat count: a constant `Word`, not negative.
    pub(super) fn length(&mut self, e: &Expr) -> R<i64> {
        self.const_shape(e)?;
        self.expect(e, &Ty::Word)?;
        let n = self.const_eval(e)?;
        if n < 0 {
            return self
                .err(e.line, format!("an array length cannot be negative, and this is {n}"));
        }
        Ok(n as i64)
    }
}

/// A float literal or its negation: all a `Float` constant may be in
/// stage 1 (R32).
fn float_literal(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Float(_) => true,
        ExprKind::Unary { op: UnOp::Neg, expr } => matches!(expr.kind, ExprKind::Float(_)),
        _ => false,
    }
}

fn item_line(item: &Item) -> usize {
    match item {
        Item::Struct(s) => s.line,
        Item::Enum(e) => e.line,
        _ => 0,
    }
}
