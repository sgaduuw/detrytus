//! Items (docs/tryst.md section 6): struct and enum fields, signatures,
//! `main` and tests, statics, function bodies, and constants computed
//! when first asked for.

use super::*;
use crate::consts::{ConstEnv, FLOAT_COMPUTED, const_fn, eval_const};
use crate::syntax::TraitItem;
use crate::types::{any_part, endless, grows_for_ever};

impl Checker<'_> {
    pub(super) fn in_item<T>(&mut self, id: ItemId, f: impl FnOnce(&mut Self) -> R<T>) -> R<T> {
        let meta = &self.p.meta[id.0];
        let fresh = Body {
            item: Some(id),
            file: meta.file.clone(),
            module: meta.module.clone(),
            ..Body::default()
        };
        let saved = std::mem::replace(&mut self.body, fresh);
        let r = f(self);
        self.body = saved;
        r
    }

    /// `in_item`, with the bounds the code of `id` (of its `method`) may
    /// use: once every `where` clause's type is known.
    fn in_scope<T>(
        &mut self,
        id: ItemId,
        method: Option<usize>,
        f: impl FnOnce(&mut Self) -> R<T>,
    ) -> R<T> {
        let bounds = self.scope_bounds(id, method);
        let fn_bounds = self.scope_fn_bounds(id, method);
        self.in_item(id, |c| {
            c.body.bounds = bounds;
            c.body.fn_bounds = fn_bounds;
            f(c)
        })
    }

    pub(super) fn program(&mut self) -> R<()> {
        self.known_items();
        let items = &self.p.items;
        for i in 0..items.len() {
            self.in_item(ItemId(i), |c| c.adt(ItemId(i)))?;
        }
        let mut done = vec![false; items.len()];
        for (i, (_, item)) in items.iter().enumerate() {
            if matches!(item, Item::Struct(_) | Item::Enum(_)) {
                self.contains_itself(&self.own_type(ItemId(i)), &mut Vec::new(), &mut done)?;
            }
        }
        self.adts_ready = true;
        for (ty, file, line) in std::mem::take(&mut self.to_size) {
            self.fits_memory(&ty, &file, line)?;
        }
        for (el, file, line) in std::mem::take(&mut self.to_collect) {
            self.collects_no_borrow(&el, &file, line)?;
        }
        for (i, (_, item)) in items.iter().enumerate() {
            if !matches!(item, Item::Struct(_) | Item::Enum(_)) {
                continue;
            }
            let file = self.p.meta[i].file.clone();
            self.fits_memory(&self.own_type(ItemId(i)), &file, item_line(item))?;
        }
        self.derive_all()?;
        self.impl_types()?;
        self.coherent()?;
        self.drop_impls()?;
        for (i, (path, item)) in items.iter().enumerate() {
            if matches!(item, Item::Struct(_) | Item::Enum(_))
                && endless(&self.own_type(ItemId(i)), &self.adts, &|x| self.normalize(x))
            {
                let file = &self.p.meta[i].file;
                return Err(Error::new(file, item_line(item), grows_for_ever(&path.join("::"))));
            }
        }
        for i in 0..items.len() {
            self.in_item(ItemId(i), |c| c.where_types(ItemId(i)))?;
        }
        self.fn_bound_types()?;
        for i in 0..items.len() {
            self.in_item(ItemId(i), |c| c.concrete_bounds(ItemId(i)))?;
        }
        for i in 0..items.len() {
            self.signatures(ItemId(i))?;
        }
        self.impl_signatures()?;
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
                Item::Fn(f) => self.in_scope(id, None, |c| {
                    c.function(Def::Fn(id), f.receiver.as_ref(), &f.params, &f.body, f.line)?;
                    c.const_body(f)
                })?,
                Item::Impl(imp) => {
                    for (idx, m) in imp.methods.iter().enumerate() {
                        self.in_scope(id, Some(idx), |c| {
                            let def = Def::Method(id, idx);
                            c.function(def, m.receiver.as_ref(), &m.params, &m.body, m.line)?;
                            c.const_body(m)
                        })?;
                    }
                }
                Item::Trait(t) => {
                    for (j, it) in t.items.iter().enumerate() {
                        if let TraitItem::Fn(m) = it
                            && let Some(body) = &m.body
                        {
                            self.in_scope(id, Some(j), |c| {
                                let def = Def::TraitMethod(id, j as u32);
                                c.function(def, m.receiver.as_ref(), &m.params, body, m.line)
                            })?;
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// A struct or enum in its own type parameters: `P[A, B]` in `P`.
    fn own_type(&self, id: ItemId) -> Ty {
        let n = self.p.type_params.get(&id).map_or(0, Vec::len);
        Ty::Adt(id, (0..n as u32).map(|i| Ty::Param(id, i)).collect())
    }

    /// The type each `where` clause bounds, for the bounds in scope, and
    /// a `Sync` bound refused.
    fn where_types(&mut self, id: ItemId) -> R<()> {
        let mut all: Vec<&Generics> = Vec::new();
        let line = match &self.p.items[id.0].1 {
            Item::Fn(f) => {
                all.push(&f.generics);
                f.line
            }
            Item::Struct(s) => {
                all.push(&s.generics);
                s.line
            }
            Item::Enum(e) => {
                all.push(&e.generics);
                e.line
            }
            Item::Impl(imp) => {
                all.push(&imp.generics);
                all.extend(imp.methods.iter().map(|m| &m.generics));
                imp.line
            }
            Item::Trait(t) => {
                all.extend(t.items.iter().filter_map(|it| match it {
                    TraitItem::Fn(f) => Some(&f.generics),
                    TraitItem::Type { .. } => None,
                }));
                t.line
            }
            _ => return Ok(()),
        };
        for g in all {
            for (lhs, _) in &g.wheres {
                self.ty(lhs)?;
            }
        }
        self.no_sync_bound(id, line)?;
        self.no_drop_bound(id, line)
    }

    /// A `where` bound on a type with no parameter in it holds or not
    /// where it is written; once every item's `where` types are known, as
    /// an impl it leans on may come later.
    fn concrete_bounds(&mut self, id: ItemId) -> R<()> {
        let line = item_line(&self.p.items[id.0].1);
        for wb in self.p.where_bounds.iter().filter(|w| w.owner == id) {
            let ty = self.types[&wb.ty].clone();
            if is_generic(&ty) {
                continue;
            }
            for &tr in &wb.bounds {
                if let Some((part, lacks)) = self.lacking(&ty, tr) {
                    let (t, p) = (self.show(&ty), self.show(&part));
                    return self.err(
                        line,
                        format!(
                            "the bound `{t}: {}` does not hold: `{p}` is not `{}`",
                            self.trait_name(tr),
                            self.trait_name(lacks)
                        ),
                    );
                }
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

    /// A field may hold a slice, which makes its type borrow-holding
    /// (section 26): where that type may go is the move check's.
    fn field_ty(&mut self, t: &TypeExpr) -> R<Ty> {
        self.ty(t)
    }

    /// A struct or enum that holds itself, not through a pointer, has no
    /// size: a depth-first walk over what holds what, generic types at
    /// their arguments (`struct L { next: Option[L] }` holds itself).
    /// `done` has the types without arguments finished, `path` the walk to
    /// the current one.
    fn contains_itself(&self, ty: &Ty, path: &mut Vec<Ty>, done: &mut Vec<bool>) -> R<()> {
        let mut ty = ty;
        while let Ty::Array(t, _) = ty {
            ty = t;
        }
        let (id, args) = match ty {
            Ty::Tuple(ts) => {
                return ts.iter().try_for_each(|t| self.contains_itself(t, path, done));
            }
            Ty::Adt(id, args) => (*id, args),
            _ => return Ok(()),
        };
        if args.is_empty() && done[id.0] {
            return Ok(());
        }
        // Met again inside itself, at its own arguments or at ones that
        // hold them: a type that grows as it nests (`struct N[T] { n:
        // Option[N[(T, T)]] }`) never repeats, and has no size either.
        let again = |p: &Ty| match p {
            Ty::Adt(i, before) if *i == id => {
                before.iter().zip(args).all(|(b, a)| any_part(a, &|t| t == b))
            }
            _ => false,
        };
        if path.iter().any(again) {
            let n = self.p.items[id.0].0.join("::");
            return Err(Error::new(
                &self.p.meta[id.0].file,
                item_line(&self.p.items[id.0].1),
                format!("`{n}` contains itself, so it has no size"),
            ));
        }
        let fields: Vec<Ty> = match (self.adts.structs.get(&id), self.adts.enums.get(&id)) {
            (Some(f), _) => f.iter().map(|f| subst(&f.ty, args)).collect(),
            (_, Some(v)) => v.iter().flatten().map(|f| subst(&f.ty, args)).collect(),
            _ => Vec::new(),
        };
        path.push(ty.clone());
        for f in &fields {
            self.contains_itself(f, path, done)?;
        }
        path.pop();
        if args.is_empty() {
            done[id.0] = true;
        }
        Ok(())
    }

    fn signatures(&mut self, id: ItemId) -> R<()> {
        match &self.p.items[id.0].1 {
            Item::Fn(f) => {
                let sig = self.in_scope(id, None, |c| {
                    let sig = c.sig(&f.name, None, &f.params, f.ret.as_ref(), false)?;
                    let sig = c.returns_from(sig, f.returns_from.as_deref(), f.line)?;
                    c.fn_rules(id, f, &sig)?;
                    Ok(sig)
                })?;
                self.sigs.insert(Def::Fn(id), sig);
            }
            Item::Extern(f) => {
                let sig = self.in_item(id, |c| {
                    let sig = c.sig(&f.name, None, &f.params, f.ret.as_ref(), true)?;
                    c.extern_drops_nothing(&sig, f.line)?;
                    c.returns_from(sig, None, f.line)
                })?;
                self.sigs.insert(Def::Fn(id), sig);
            }
            Item::Impl(imp) => {
                for (idx, m) in imp.methods.iter().enumerate() {
                    let sig = self.in_scope(id, Some(idx), |c| {
                        if m.test {
                            return c.err(m.line, "a test is a function, not a method");
                        }
                        let recv = m.receiver.as_ref().map(|r| (r.mode, r.mutable));
                        let sig = c.sig(&m.name, recv, &m.params, m.ret.as_ref(), false)?;
                        c.returns_from(sig, m.returns_from.as_deref(), m.line)
                    })?;
                    self.sigs.insert(Def::Method(id, idx), sig);
                }
            }
            Item::Trait(t) => {
                for (j, it) in t.items.iter().enumerate() {
                    let TraitItem::Fn(m) = it else { continue };
                    let sig = self.in_scope(id, Some(j), |c| {
                        let recv = m.receiver.as_ref().map(|r| (r.mode, r.mutable));
                        let sig = c.sig(&m.name, recv, &m.params, m.ret.as_ref(), false)?;
                        c.returns_from(sig, m.returns_from.as_deref(), m.line)
                    })?;
                    self.sigs.insert(Def::TraitMethod(id, j as u32), sig);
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
    ) -> R<Sig> {
        let mut out = Vec::new();
        for p in params {
            let ty = self.ty(&p.ty)?;
            if p.mode == Mode::Sink && matches!(ty, Ty::Slice(_)) {
                return self.err(p.line, "a slice cannot be a `sink` parameter");
            }
            // Ruling AK: each instance is made at one value of it (ruling
            // E), so the body may not change it.
            if self.order.is_some_and(|o| ty == Ty::Adt(o, Vec::new()))
                && (p.mode == Mode::Inout || p.mutable)
            {
                let how = if p.mode == Mode::Inout { "inout" } else { "sink mut" };
                return self.err(
                    p.line,
                    format!(
                        "an `Order` parameter is a constant (section 22): `{}` cannot be `{how}`",
                        p.name
                    ),
                );
            }
            out.push(ParamTy { name: p.name.clone(), mode: p.mode, mutable: p.mutable, ty });
        }
        let ret = match ret {
            Some(t) => self.ty(t)?,
            None => Ty::Unit,
        };
        Ok(Sig { name: name.to_string(), receiver, params: out, ret, external, from: None })
    }

    /// `sig` with the parameter its result views, `from` (section 19):
    /// `self` or a `let` or `inout` parameter, and a result that is a
    /// slice or holds a borrow (section 26). Only such a function returns
    /// a slice; what a borrow-holding result may hold is the move check's.
    fn returns_from(&self, mut sig: Sig, from: Option<&str>, line: usize) -> R<Sig> {
        let slice = matches!(sig.ret, Ty::Slice(_));
        let holds = slice || self.holds(&sig.ret);
        let Some(name) = from else {
            if !slice {
                return Ok(sig);
            }
            if sig.external {
                return self.err(line, "an `extern fn` cannot return a slice");
            }
            return self.err(
                line,
                "a function cannot return a slice unless it returns a view of a parameter: write `-> [T] from p` (section 19)",
            );
        };
        if !holds {
            return self.err(
                line,
                format!(
                    "`from` names what a returned slice or borrow-holding value views, and `{}` is not a slice and holds no borrow",
                    self.show(&sig.ret)
                ),
            );
        }
        // The resolver checks that `from` names a parameter.
        let (param, mode) = match sig.params.iter().position(|p| p.name == name) {
            Some(n) if name != "self" => (FromParam::Param(n), sig.params[n].mode),
            _ => (FromParam::Receiver, sig.receiver.expect("the resolver checks `self`").0),
        };
        if mode == Mode::Sink {
            return self.err(
                line,
                format!(
                    "`from` names `{name}`, a `sink` parameter: the call moves it in, so nothing outside is left to view; take it `let` or `inout`"
                ),
            );
        }
        sig.from = Some(param);
        Ok(sig)
    }

    /// `main` and tests have fixed signatures (sections 6 and 11).
    fn fn_rules(&self, id: ItemId, f: &FnDef, sig: &Sig) -> R<()> {
        let root = self.p.meta[id.0].module.is_empty();
        if !f.generics.params.is_empty() && (f.test || (root && f.name == "main")) {
            let what = if f.test { "a test" } else { "`main`" };
            return self.err(f.line, format!("{what} takes no type parameters"));
        }
        if f.test && (!sig.params.is_empty() || sig.ret != Ty::Unit) {
            return self.err(f.line, "a test takes no parameters and gives no result");
        }
        if root
            && f.name == "main"
            && (!sig.params.is_empty() || !matches!(sig.ret, Ty::Unit | Ty::Word))
        {
            return self.err(f.line, "`main` takes no parameters and returns a `Word` or nothing");
        }
        Ok(())
    }

    fn function(
        &mut self,
        def: Def,
        receiver: Option<&Receiver>,
        params: &[Param],
        body: &Block,
        line: usize,
    ) -> R<()> {
        let sig = self.sigs[&def].clone();
        self.bounds.insert(def, self.body.bounds.clone());
        self.body.def = Some(def);
        if let Some(r) = receiver {
            let ty = match def {
                Def::Method(imp, _) => self.impl_self[&imp].clone(),
                Def::TraitMethod(tr, _) => self.trait_self(tr),
                _ => unreachable!("only a method has self"),
            };
            self.param_local(r.id, r.mode, r.mutable, ty);
        }
        for (p, pt) in params.iter().zip(&sig.params) {
            self.param_local(p.id, p.mode, p.mutable, pt.ty.clone());
        }
        self.body.ret = Some(sig.ret.clone());
        let got = self.block(body, Some(&sig.ret))?;
        let line = body.tail.as_ref().map_or(line, |t| t.line);
        self.coerce(&got, &sig.ret, line)?;
        self.no_move_by_index_tail(body)?;
        // A closure no bound has met by now meets none: its parameters
        // are as written.
        self.settle_pending()
    }

    fn param_local(&mut self, id: ExprId, mode: Mode, mutable: bool, ty: Ty) {
        let mutable = mode == Mode::Inout || (mode == Mode::Sink && mutable);
        self.set_local(self.p.bindings[&id], LocalTy { ty, kind: LocalKind::Param(mode), mutable });
    }

    fn static_item(&mut self, id: ItemId, s: &StaticDef) -> R<()> {
        let ty = self.static_ty(id)?;
        let Some(init) = &s.init else {
            return self.extern_static(&ty, s);
        };
        self.expect(init, &ty)?;
        self.static_init(init)?;
        // Section 23: threads share a static, so its type must be `Sync`;
        // a `static mut` is reached only in `unsafe`, the program's to
        // answer for.
        if !s.mutable
            && let Some(part) = self.unsync_part(&ty)
        {
            let holds = if part == ty {
                "which is not".to_string()
            } else {
                format!("which holds `{}`", self.show(&part))
            };
            return self.err(
                s.line,
                format!(
                    "a static shared between threads must be Sync: `{}` is `{}`, {holds} (section 23)",
                    s.name,
                    self.show(&ty)
                ),
            );
        }
        Ok(())
    }

    /// An `extern static` is data the host lays out, so its type is one
    /// whose layout abi.md gives without the program's help: a primitive
    /// or an array of them (section 28).
    fn extern_static(&mut self, ty: &Ty, s: &StaticDef) -> R<()> {
        let mut elem = ty;
        while let Ty::Array(e, _) = elem {
            elem = e;
        }
        if matches!(elem, Ty::Adt(..) | Ty::Tuple(..) | Ty::Param(..) | Ty::Assoc(..)) {
            return self.err(
                s.line,
                format!(
                    "an `extern static` is an array or a primitive: `{}` is `{}`",
                    s.name,
                    self.show(ty)
                ),
            );
        }
        Ok(())
    }

    pub(super) fn static_ty(&mut self, id: ItemId) -> R<Ty> {
        if let Some(t) = self.statics.get(&id) {
            return Ok(t.clone());
        }
        let Item::Static(s) = &self.p.items[id.0].1 else { unreachable!("a static") };
        let ty = self.in_item(id, |c| {
            let ty = c.ty(&s.ty)?;
            c.no_slice(&ty, "a static", s.line)?;
            // A static outlives every block (section 26).
            if c.holds(&ty) {
                return c.err(
                    s.line,
                    format!("a borrow cannot be a static: `{}` holds one", c.show(&ty)),
                );
            }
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
            // A variant's values, or a `const fn`'s arguments (section 22).
            ExprKind::Call { callee, args }
                if self.p.uses.get(&callee.id).is_some_and(|&d| {
                    matches!(d, Def::Variant(..)) || const_fn(self.p, d).is_some()
                }) =>
            {
                args.iter().try_for_each(|a| self.static_init(&a.expr))
            }
            ExprKind::Path(_) if matches!(self.p.uses.get(&e.id), Some(Def::Variant(..))) => Ok(()),
            ExprKind::Unit => Ok(()),
            _ if float_literal(e) => Ok(()),
            _ => self.const_eval(e).map(|_| ()),
        }
    }

    /// A `const fn`'s body is one struct or enum literal (section 22,
    /// rulings C and H), so a static can be built from it at compile time.
    fn const_body(&mut self, f: &FnDef) -> R<()> {
        if !f.const_ {
            return Ok(());
        }
        if f.receiver.is_some() {
            return self.err(
                f.line,
                "a `const fn` takes no `self`: it makes a value, `Type::name(..)` (section 22)",
            );
        }
        let parts = match (&f.body.stmts[..], &f.body.tail) {
            ([], Some(tail)) => literal_parts(self.p, tail),
            _ => None,
        };
        let Some(parts) = parts else {
            return self.err(
                f.line,
                "a `const fn`'s body is one struct or enum literal of constants, parameters and calls of `const fn`s (section 22)",
            );
        };
        parts.into_iter().try_for_each(|e| self.const_part(e))
    }

    /// A field of a `const fn`'s literal: a parameter, a call of a `const
    /// fn` on such parts, a literal of them, or a constant.
    fn const_part(&mut self, e: &Expr) -> R<()> {
        let uses = |e: &Expr| self.p.uses.get(&e.id).copied();
        match &e.kind {
            // A `const fn` has no locals but its parameters.
            ExprKind::Path(_) if matches!(uses(e), Some(Def::Local(_))) => Ok(()),
            ExprKind::Call { callee, args }
                if uses(callee).is_some_and(|d| const_fn(self.p, d).is_some()) =>
            {
                args.iter().try_for_each(|a| self.const_part(&a.expr))
            }
            ExprKind::Array(elems) => elems.iter().try_for_each(|x| self.const_part(x)),
            ExprKind::Repeat { elem, .. } => self.const_part(elem),
            ExprKind::Unit => Ok(()),
            _ if float_literal(e) => Ok(()),
            _ => match literal_parts(self.p, e) {
                Some(parts) => parts.into_iter().try_for_each(|x| self.const_part(x)),
                None if self.const_shape(e).is_ok() && !names_local(self.p, e) => {
                    self.const_eval(e).map(|_| ())
                }
                None => self.err(
                    e.line,
                    "a field of a `const fn`'s literal is a constant, a parameter or a call of a `const fn` (section 22)",
                ),
            },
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

/// The values a struct or enum literal is made of: its fields', or its
/// variant's; `None` for anything else.
fn literal_parts<'e>(p: &Program, e: &'e Expr) -> Option<Vec<&'e Expr>> {
    let def = |e: &Expr| p.uses.get(&e.id).copied();
    match &e.kind {
        ExprKind::StructLit { fields, .. } => Some(fields.iter().map(|f| &f.value).collect()),
        ExprKind::Call { callee, args } if matches!(def(callee), Some(Def::Variant(..))) => {
            Some(args.iter().map(|a| &a.expr).collect())
        }
        ExprKind::Path(_) if matches!(def(e), Some(Def::Variant(..))) => Some(Vec::new()),
        _ => None,
    }
}

/// Whether `e`, an expression of constant shape, names a local.
fn names_local(p: &Program, e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Path(_) => matches!(p.uses.get(&e.id), Some(Def::Local(_))),
        ExprKind::Unary { expr, .. } | ExprKind::Cast { expr, .. } => names_local(p, expr),
        ExprKind::Binary { lhs, rhs, .. } => names_local(p, lhs) || names_local(p, rhs),
        _ => false,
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
        Item::Fn(f) => f.line,
        Item::Impl(i) => i.line,
        Item::Trait(t) => t.line,
        _ => 0,
    }
}
