//! Type checking (docs/tryst.md sections 3 to 7 and 9): every expression,
//! pattern and written type gets its type, checked bidirectionally: an
//! expected type flows into literals, and an integer literal with none
//! is a `Word`. Mutable places, `unsafe` and constants are checked here
//! too. Exhaustiveness (Task 6) and moves and exclusivity (Task 7) are
//! not.

use std::collections::HashMap;

use crate::Error;
use crate::consts::{ConstEnv, eval_const, fits};
use crate::resolve::{Def, ItemId, LocalId, Path, Program};
use crate::syntax::*;
use crate::types::{Adts, Field, Ty, is_copy, name};

/// How a callee or a binding holds its value (sections 5 and 7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalKind {
    /// `let` or `let mut`.
    Let,
    /// A parameter, or `self`.
    Param(Mode),
    /// A `for` loop's variable.
    For,
    /// A name a pattern binds, with how the matched place is held.
    Pattern(Hold),
}

/// How a matched place is held, which decides what its bindings are
/// (section 5): owned parts move or copy into them, a shared place's
/// bindings are read-only, an exclusive place's write through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hold {
    Owned,
    Shared,
    Exclusive,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalTy {
    pub ty: Ty,
    pub kind: LocalKind,
    /// A mutable place (section 5): assigned to and passed `inout`.
    pub mutable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParamTy {
    pub name: String,
    pub mode: Mode,
    pub mutable: bool,
    pub ty: Ty,
}

/// A function's, `extern fn`'s or method's signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sig {
    pub name: String,
    /// A method's `self`: its mode and whether it is `sink mut`.
    pub receiver: Option<(Mode, bool)>,
    pub params: Vec<ParamTy>,
    pub ret: Ty,
    /// An `extern fn`, which needs `unsafe` to call.
    pub external: bool,
}

/// A checked program: what later passes read.
pub struct Typed {
    pub program: Program,
    /// The type of every expression, pattern and written type, by id.
    /// Not recorded: a call's callee path (`uses` says what it names)
    /// and a range, which has no type of its own (its ends are `Word`s).
    pub types: HashMap<ExprId, Ty>,
    /// Each local's type and kind, by `LocalId`.
    pub locals: Vec<LocalTy>,
    /// Signatures by `Def::Fn` or `Def::Method`.
    pub sigs: HashMap<Def, Sig>,
    pub adts: Adts,
    /// Each `const`'s value (crate::consts says how values are held).
    pub consts: HashMap<ItemId, i128>,
    /// Each `static`'s type.
    pub statics: HashMap<ItemId, Ty>,
    /// The method each method call calls, by the call's id: a
    /// `Def::Method`. `len` on an array or slice has no entry.
    pub methods: HashMap<ExprId, Def>,
}

type R<T> = Result<T, Error>;

/// Where the walk is: the item being checked.
#[derive(Default)]
struct Body {
    file: String,
    module: Path,
    /// The function's result type; `None` outside a function.
    ret: Option<Ty>,
    unsafe_depth: u32,
    /// One per enclosing loop: whether a `break` leaves it.
    loops: Vec<bool>,
}

struct Checker<'p> {
    p: &'p Program,
    body: Body,
    types: HashMap<ExprId, Ty>,
    locals: Vec<Option<LocalTy>>,
    sigs: HashMap<Def, Sig>,
    adts: Adts,
    consts: HashMap<ItemId, i128>,
    /// Constants being evaluated, to catch one that needs itself.
    evaluating: Vec<ItemId>,
    statics: HashMap<ItemId, Ty>,
    methods: HashMap<ExprId, Def>,
}

pub fn check(p: Program) -> Result<Typed, Error> {
    let mut c = Checker {
        p: &p,
        body: Body::default(),
        types: HashMap::new(),
        locals: vec![None; p.locals.len()],
        sigs: HashMap::new(),
        adts: Adts::default(),
        consts: HashMap::new(),
        evaluating: Vec::new(),
        statics: HashMap::new(),
        methods: HashMap::new(),
    };
    c.program()?;
    let Checker { types, locals, sigs, adts, consts, statics, methods, .. } = c;
    let locals = locals.into_iter().map(|l| l.expect("every local is checked")).collect();
    Ok(Typed { program: p, types, locals, sigs, adts, consts, statics, methods })
}

// --- items ------------------------------------------------------------------

impl Checker<'_> {
    fn err<T>(&self, line: usize, message: impl Into<String>) -> R<T> {
        Err(Error::new(&self.body.file, line, message.into()))
    }

    fn show(&self, ty: &Ty) -> String {
        name(ty, self.p)
    }

    /// Runs `f` as the walk of item `id`, in its file and module.
    fn in_item<T>(&mut self, id: ItemId, f: impl FnOnce(&mut Self) -> R<T>) -> R<T> {
        let meta = &self.p.meta[id.0];
        let fresh =
            Body { file: meta.file.clone(), module: meta.module.clone(), ..Body::default() };
        let saved = std::mem::replace(&mut self.body, fresh);
        let r = f(self);
        self.body = saved;
        r
    }

    fn program(&mut self) -> R<()> {
        let items = &self.p.items;
        for i in 0..items.len() {
            self.in_item(ItemId(i), |c| c.adt(ItemId(i)))?;
        }
        let mut done = vec![false; items.len()];
        for i in 0..items.len() {
            self.contains_itself(ItemId(i), &mut Vec::new(), &mut done)?;
        }
        for i in 0..items.len() {
            self.in_item(ItemId(i), |c| c.signatures(ItemId(i)))?;
        }
        for (i, (_, item)) in items.iter().enumerate() {
            let id = ItemId(i);
            match item {
                Item::Const(_) => {
                    self.const_value(id)?;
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
        self.coerce(&got, &sig.ret, line)
    }

    fn param_local(&mut self, id: ExprId, mode: Mode, mutable: bool, ty: Ty) {
        let mutable = mode == Mode::Inout || (mode == Mode::Sink && mutable);
        self.set_local(self.p.bindings[&id], LocalTy { ty, kind: LocalKind::Param(mode), mutable });
    }

    fn set_local(&mut self, l: LocalId, t: LocalTy) {
        self.locals[l.0 as usize] = Some(t);
    }

    fn local(&self, l: LocalId) -> &LocalTy {
        self.locals[l.0 as usize].as_ref().expect("a local is bound before it is used")
    }

    fn static_item(&mut self, id: ItemId, s: &StaticDef) -> R<()> {
        let ty = self.static_ty(id)?;
        self.expect(&s.init, &ty)?;
        self.static_init(&s.init)
    }

    fn static_ty(&mut self, id: ItemId) -> R<Ty> {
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
            ExprKind::Float(_) => Ok(()),
            ExprKind::Unary { op: UnOp::Neg, expr } if matches!(expr.kind, ExprKind::Float(_)) => {
                Ok(())
            }
            _ => self.const_eval(e).map(|_| ()),
        }
    }

    // --- constants -----------------------------------------------------------

    fn const_ty(&mut self, id: ItemId) -> R<Ty> {
        let Item::Const(c) = &self.p.items[id.0].1 else { unreachable!("a const") };
        self.in_item(id, |s| {
            let ty = s.ty(&c.ty)?;
            match ty {
                Ty::Bool | Ty::Trit | Ty::Tryte | Ty::Word | Ty::DWord => Ok(ty),
                Ty::Float => s.err(c.line, "a constant of type `Float` is not supported yet"),
                _ => s.err(
                    c.line,
                    format!(
                        "a constant is a bool, a Trit or an integer, not `{}`: use a `static` for data",
                        s.show(&ty)
                    ),
                ),
            }
        })
    }

    /// A constant's value, computed when first asked for.
    fn const_value(&mut self, id: ItemId) -> R<i128> {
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
            s.expect(&c.value, &ty)?;
            s.const_eval(&c.value)
        });
        self.evaluating.pop();
        let v = r?;
        self.consts.insert(id, v);
        Ok(v)
    }

    /// The value of a checked constant expression.
    fn const_eval(&mut self, e: &Expr) -> R<i128> {
        let mut deps = Vec::new();
        self.const_deps(e, &mut deps);
        for d in deps {
            self.const_value(d)?;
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
    fn length(&mut self, e: &Expr) -> R<i64> {
        self.expect(e, &Ty::Word)?;
        let n = self.const_eval(e)?;
        if n < 0 {
            return self
                .err(e.line, format!("an array length cannot be negative, and this is {n}"));
        }
        Ok(n as i64)
    }

    // --- types ---------------------------------------------------------------

    fn ty(&mut self, t: &TypeExpr) -> R<Ty> {
        let ty = match &t.kind {
            TypeKind::Unit => Ty::Unit,
            TypeKind::Path(_) => match self.p.uses[&t.id] {
                Def::Prim(p) => Ty::from_prim(p),
                Def::Struct(s) => Ty::Struct(s),
                Def::Enum(e) => Ty::Enum(e),
                other => unreachable!("the resolver gives a type, not {other:?}"),
            },
            TypeKind::Array(elem, len) => {
                let el = self.ty(elem)?;
                self.no_slice(&el, "an array's element", t.line)?;
                Ty::Array(Box::new(el), self.length(len)?)
            }
            TypeKind::Slice(elem) => {
                let el = self.ty(elem)?;
                self.no_slice(&el, "a slice's element", t.line)?;
                Ty::Slice(Box::new(el))
            }
            TypeKind::Ptr { mutable, to } => {
                let to = self.ty(to)?;
                if matches!(to, Ty::Slice(_)) {
                    return self.err(t.line, "a pointer to a slice is not supported yet");
                }
                Ty::Ptr(*mutable, Box::new(to))
            }
        };
        self.types.insert(t.id, ty.clone());
        Ok(ty)
    }

    /// A slice appears only as a parameter, a `let`-bound local and a
    /// string literal's type (section 3).
    fn no_slice(&self, ty: &Ty, what: &str, line: usize) -> R<()> {
        if matches!(ty, Ty::Slice(_)) {
            return self.err(line, format!("a slice cannot be {what}"));
        }
        Ok(())
    }

    fn coerce(&self, got: &Ty, want: &Ty, line: usize) -> R<()> {
        if got == want || *got == Ty::Never {
            return Ok(());
        }
        let hint = match (got, want) {
            (Ty::Array(a, _), Ty::Slice(b)) if a == b => {
                ": write `x[..]` to pass an array as a slice"
            }
            _ => "",
        };
        self.err(line, format!("expected `{}`, found `{}`{hint}", self.show(want), self.show(got)))
    }

    /// Is the module being walked allowed to see something private to
    /// `module`? A private item belongs to its module and those inside it.
    fn visible(&self, public: bool, module: &Path) -> bool {
        public || self.body.module.starts_with(module)
    }

    fn need_unsafe(&self, line: usize, what: impl Into<String>) -> R<()> {
        if self.body.unsafe_depth == 0 {
            return self.err(line, format!("{} needs `unsafe`", what.into()));
        }
        Ok(())
    }
}

// --- expressions --------------------------------------------------------------

impl Checker<'_> {
    /// `e`'s type, given the type expected of it, if any; recorded.
    fn expr(&mut self, e: &Expr, want: Option<&Ty>) -> R<Ty> {
        let ty = self.expr_kind(e, want)?;
        self.types.insert(e.id, ty.clone());
        Ok(ty)
    }

    /// `e`, which must have type `want`.
    fn expect(&mut self, e: &Expr, want: &Ty) -> R<()> {
        let got = self.expr(e, Some(want))?;
        self.coerce(&got, want, e.line)
    }

    fn expr_kind(&mut self, e: &Expr, want: Option<&Ty>) -> R<Ty> {
        let line = e.line;
        Ok(match &e.kind {
            ExprKind::Unit => Ty::Unit,
            ExprKind::Int(v) => self.int_literal(*v, want, line)?,
            ExprKind::Char(c) => self.int_literal(*c as i128, want, line)?,
            ExprKind::Float(_) => Ty::Float,
            ExprKind::Str(_) => Ty::Slice(Box::new(Ty::Tryte)),
            ExprKind::Bool(_) => Ty::Bool,
            ExprKind::Path(p) => self.path(e, p)?,
            ExprKind::Unary { op, expr } => self.unary(*op, expr, want, line)?,
            ExprKind::Binary { op, lhs, rhs } => self.binary(*op, lhs, rhs, want, line)?,
            ExprKind::Assign { op, target, value } => {
                self.assign(*op, target, value, line)?;
                Ty::Unit
            }
            ExprKind::Cast { expr, ty } => self.cast(expr, ty, line)?,
            ExprKind::Call { callee, args } => self.call(callee, args, line)?,
            ExprKind::MethodCall { recv, name, args } => {
                self.method_call(e.id, recv, name, args, line)?
            }
            ExprKind::Field { expr, name } => self.field(expr, name, line)?,
            ExprKind::Index { expr, index } => self.index(expr, index)?,
            ExprKind::Range { .. } => {
                return self.err(line, "a range is written only as a slice index or in a `for`");
            }
            ExprKind::StructLit { path, fields } => self.struct_lit(e, path, fields)?,
            ExprKind::Array(elems) => self.array(elems, want, line)?,
            ExprKind::Repeat { elem, count } => {
                let n = self.length(count)?;
                let want_elem = match want {
                    Some(Ty::Array(t, _)) => Some(&**t),
                    _ => None,
                };
                let el = self.expr(elem, want_elem)?;
                if let Some(w) = want_elem {
                    self.coerce(&el, w, elem.line)?;
                }
                if !is_copy(&el) {
                    return self.err(
                        line,
                        format!(
                            "`[x; N]` repeats a Copy value, and `{}` is not Copy",
                            self.show(&el)
                        ),
                    );
                }
                Ty::Array(Box::new(el), n)
            }
            ExprKind::If { links, otherwise } => self.if_chain(links, otherwise.as_ref(), want)?,
            ExprKind::While { cond, body } => {
                self.cond(cond)?;
                self.loop_body(body)?;
                Ty::Unit
            }
            ExprKind::Loop { body } => {
                if self.loop_body(body)? {
                    Ty::Unit
                } else {
                    Ty::Never
                }
            }
            ExprKind::For { var_id, iter, body, .. } => {
                let ExprKind::Range { lo: Some(lo), hi: Some(hi) } = &iter.kind else {
                    return self.err(
                        iter.line,
                        "a `for` runs over a range `a..b` of Words (iterators come with stage 3)",
                    );
                };
                self.expect(lo, &Ty::Word)?;
                self.expect(hi, &Ty::Word)?;
                let local = LocalTy { ty: Ty::Word, kind: LocalKind::For, mutable: false };
                self.set_local(self.p.bindings[var_id], local);
                self.loop_body(body)?;
                Ty::Unit
            }
            ExprKind::Match { scrutinee, arms } => self.match_expr(scrutinee, arms, want)?,
            ExprKind::Block(b) => self.block(b, want)?,
            ExprKind::Unsafe(b) => {
                self.body.unsafe_depth += 1;
                let r = self.block(b, want);
                self.body.unsafe_depth -= 1;
                r?
            }
            ExprKind::Return(v) => {
                let Some(ret) = self.body.ret.clone() else {
                    return self.err(line, "`return` outside a function");
                };
                match v {
                    Some(x) => self.expect(x, &ret)?,
                    None if ret != Ty::Unit => {
                        return self.err(
                            line,
                            format!("this function gives `{}`: return a value", self.show(&ret)),
                        );
                    }
                    None => {}
                }
                Ty::Never
            }
            ExprKind::Break | ExprKind::Continue => {
                let what = if matches!(e.kind, ExprKind::Break) { "break" } else { "continue" };
                let Some(broke) = self.body.loops.last_mut() else {
                    return self.err(line, format!("`{what}` outside a loop"));
                };
                *broke |= what == "break";
                Ty::Never
            }
        })
    }

    /// An integer or character literal takes an integer type expected of
    /// it, else it is a `Word`; it must fit (section 3).
    fn int_literal(&self, v: i128, want: Option<&Ty>, line: usize) -> R<Ty> {
        let ty = match want {
            Some(t) if t.is_int() => t.clone(),
            _ => Ty::Word,
        };
        if !fits(v, &ty) {
            return self.err(line, format!("{v} does not fit a {}", self.show(&ty).to_lowercase()));
        }
        Ok(ty)
    }

    fn path(&mut self, e: &Expr, p: &[String]) -> R<Ty> {
        let shown = p.join("::");
        Ok(match self.p.uses[&e.id] {
            Def::Local(l) => self.local(l).ty.clone(),
            Def::Const(c) => self.const_ty(c)?,
            Def::Static(s) => {
                if let Item::Static(st) = &self.p.items[s.0].1
                    && st.mutable
                {
                    self.need_unsafe(e.line, format!("reaching the `static mut` `{shown}`"))?;
                }
                self.static_ty(s)?
            }
            Def::Variant(t, i) => {
                if self.variant_kind(t, i) != Some(true) {
                    return self
                        .err(e.line, format!("`{shown}` carries data: write `{shown}(..)`"));
                }
                Ty::Enum(t)
            }
            Def::Builtin(b) if b.starts_with("Trit::") => Ty::Trit,
            Def::Builtin(_) => {
                return self.err(e.line, format!("`{shown}` is called: write `{shown}(..)`"));
            }
            Def::Fn(_) | Def::Method(..) => {
                return self.err(
                    e.line,
                    format!(
                        "`{shown}` is a function: call it (function pointers are not supported yet)"
                    ),
                );
            }
            other => unreachable!("the resolver gives a value, not {other:?}"),
        })
    }

    /// Whether variant `i` of enum `t` is a unit variant (`Some(true)`), a
    /// tuple variant (`Some(false)`) or has named fields (`None`).
    fn variant_kind(&self, t: ItemId, i: usize) -> Option<bool> {
        let Item::Enum(e) = &self.p.items[t.0].1 else { unreachable!("an enum") };
        match e.variants[i].kind {
            VariantKind::Unit => Some(true),
            VariantKind::Tuple(_) => Some(false),
            VariantKind::Struct(_) => None,
        }
    }

    fn unary(&mut self, op: UnOp, x: &Expr, want: Option<&Ty>, line: usize) -> R<Ty> {
        match op {
            UnOp::Neg => {
                let t = self.expr(x, want)?;
                if !(t.is_int() || matches!(t, Ty::Trit | Ty::Float | Ty::Never)) {
                    return self.err(
                        line,
                        format!("`-` takes a number or a Trit, not `{}`", self.show(&t)),
                    );
                }
                Ok(t)
            }
            UnOp::Not => {
                let t = self.expr(x, Some(&Ty::Bool))?;
                match t {
                    Ty::Bool | Ty::Never => Ok(Ty::Bool),
                    Ty::Trit => self.err(line, "`!` takes a bool, not a Trit: `-t` flips a Trit"),
                    _ => self.err(line, format!("`!` takes a bool, not `{}`", self.show(&t))),
                }
            }
            UnOp::Deref => {
                self.need_unsafe(line, "dereferencing a raw pointer")?;
                match self.expr(x, None)? {
                    Ty::Ptr(_, to) => Ok(*to),
                    t => self.err(
                        line,
                        format!("`*` reads through a raw pointer, not `{}`", self.show(&t)),
                    ),
                }
            }
        }
    }

    fn binary(
        &mut self,
        op: BinOp,
        lhs: &Expr,
        rhs: &Expr,
        want: Option<&Ty>,
        line: usize,
    ) -> R<Ty> {
        let (l, r) = match op {
            BinOp::Shl | BinOp::Shr => (self.expr(lhs, want)?, self.expr(rhs, Some(&Ty::Word))?),
            BinOp::LogAnd | BinOp::LogOr => {
                (self.expr(lhs, Some(&Ty::Bool))?, self.expr(rhs, Some(&Ty::Bool))?)
            }
            _ => {
                let arith = !is_comparison(op);
                let want = if arith { want } else { None };
                // A literal takes the other side's type, so `1 + t` is a
                // Tryte when `t` is.
                if flexible(lhs) && !flexible(rhs) {
                    let r = self.expr(rhs, want)?;
                    (self.expr(lhs, Some(&r))?, r)
                } else {
                    let l = self.expr(lhs, want)?;
                    let r = self.expr(rhs, Some(&l))?;
                    (l, r)
                }
            }
        };
        self.operator(op, &l, &r, line)
    }

    /// What `l op r` gives, or why it is refused (section 4).
    fn operator(&self, op: BinOp, l: &Ty, r: &Ty, line: usize) -> R<Ty> {
        let sym = op_symbol(op);
        match op {
            BinOp::Shl | BinOp::Shr => {
                if !l.is_int() {
                    return self
                        .err(line, format!("`{sym}` shifts an integer, not `{}`", self.show(l)));
                }
                if !matches!(r, Ty::Word | Ty::Never) {
                    return self
                        .err(line, format!("a shift count is a `Word`, not `{}`", self.show(r)));
                }
                return Ok(l.clone());
            }
            BinOp::LogAnd | BinOp::LogOr => {
                for t in [l, r] {
                    match t {
                        Ty::Bool | Ty::Never => {}
                        Ty::Trit => {
                            let k = if op == BinOp::LogAnd { "&" } else { "|" };
                            return self.err(
                                line,
                                format!("`{sym}` takes bools, not a Trit: `{k}` is Kleene logic on Trits"),
                            );
                        }
                        _ => {
                            return self
                                .err(line, format!("`{sym}` takes bools, not `{}`", self.show(t)));
                        }
                    }
                }
                return Ok(Ty::Bool);
            }
            _ => {}
        }
        let ty = if *l == Ty::Never { r } else { l };
        if l != r && *l != Ty::Never && *r != Ty::Never {
            return self.err(
                line,
                format!(
                    "`{sym}` takes two operands of one type, not `{}` and `{}`: convert one with `as`",
                    self.show(l),
                    self.show(r)
                ),
            );
        }
        let number = ty.is_int() || *ty == Ty::Float;
        let ok = match op {
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div => number,
            BinOp::Rem => ty.is_int(),
            BinOp::Tmin | BinOp::Tmax => {
                if *ty == Ty::Bool {
                    let k = if op == BinOp::Tmin { "&&" } else { "||" };
                    return self.err(line, format!("`{sym}` is refused on bools: use `{k}`"));
                }
                ty.is_int() || *ty == Ty::Trit
            }
            BinOp::Cmp | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => number || *ty == Ty::Trit,
            BinOp::Eq | BinOp::Ne => {
                if matches!(ty, Ty::Struct(_) | Ty::Enum(_)) {
                    return self
                        .err(line, "structs and enums are compared by `match`, or field by field");
                }
                ty.is_primitive() || matches!(ty, Ty::Ptr(..))
            }
            BinOp::Shl | BinOp::Shr | BinOp::LogAnd | BinOp::LogOr => unreachable!("handled above"),
        };
        if !ok && *ty != Ty::Never {
            return self.err(line, format!("`{sym}` does not take `{}`", self.show(ty)));
        }
        Ok(match op {
            BinOp::Cmp => Ty::Trit,
            _ if is_comparison(op) => Ty::Bool,
            _ => ty.clone(),
        })
    }

    fn assign(&mut self, op: Option<BinOp>, target: &Expr, value: &Expr, line: usize) -> R<()> {
        let t = self.expr(target, None)?;
        self.mutable_place(target, "assigned to")?;
        if matches!(t, Ty::Slice(_)) {
            return self.err(line, "a slice is not assigned as a whole: assign its elements");
        }
        match op {
            None => self.expect(value, &t),
            Some(op) => {
                let want = if matches!(op, BinOp::Shl | BinOp::Shr) { Ty::Word } else { t.clone() };
                let r = self.expr(value, Some(&want))?;
                self.operator(op, &t, &r, line).map(|_| ())
            }
        }
    }

    /// `as` (section 3): between `Trit`, `Tryte`, `Word` and `DWord`;
    /// `Word` and `Float`; a raw pointer and `Word`; raw pointers.
    fn cast(&mut self, x: &Expr, to: &TypeExpr, line: usize) -> R<Ty> {
        let to = self.ty(to)?;
        let from = self.expr(x, None)?;
        let int = |t: &Ty| t.is_int() || *t == Ty::Trit;
        let ok = from == to
            || from == Ty::Never
            || (int(&from) && int(&to))
            || matches!(
                (&from, &to),
                (Ty::Word, Ty::Float)
                    | (Ty::Float, Ty::Word)
                    | (Ty::Ptr(..), Ty::Word | Ty::Ptr(..))
                    | (Ty::Word, Ty::Ptr(..))
            );
        if !ok {
            if from == Ty::Bool || to == Ty::Bool {
                return self.err(line, "`bool` converts to nothing: write `if`");
            }
            return self.err(
                line,
                format!("`as` cannot convert `{}` to `{}`", self.show(&from), self.show(&to)),
            );
        }
        Ok(to)
    }

    fn call(&mut self, callee: &Expr, args: &[Arg], line: usize) -> R<Ty> {
        let ExprKind::Path(path) = &callee.kind else {
            return self.err(
                line,
                "only a function can be called (function pointers are not supported yet)",
            );
        };
        let shown = path.join("::");
        match self.p.uses[&callee.id] {
            def @ (Def::Fn(_) | Def::Method(..)) => {
                let sig = self.sigs[&def].clone();
                if sig.receiver.is_some() {
                    return self.err(
                        line,
                        format!("`{shown}` is a method: call it as `x.{}(..)`", sig.name),
                    );
                }
                if sig.external {
                    self.need_unsafe(line, format!("calling the `extern fn` `{shown}`"))?;
                }
                self.args(&shown, &sig.params, args, line)?;
                Ok(sig.ret)
            }
            Def::Variant(t, i) => {
                if self.variant_kind(t, i) != Some(false) {
                    return self
                        .err(line, format!("`{shown}` is not a variant with a list of values"));
                }
                let params: Vec<ParamTy> = self.adts.enums[&t][i]
                    .iter()
                    .map(|f| ParamTy {
                        name: f.name.clone(),
                        mode: Mode::Sink,
                        mutable: false,
                        ty: f.ty.clone(),
                    })
                    .collect();
                self.args(&shown, &params, args, line)?;
                Ok(Ty::Enum(t))
            }
            Def::Builtin(b) => self.builtin(b, &shown, args, line),
            _ => self.err(
                line,
                format!("`{shown}` is not a function (function pointers are not supported yet)"),
            ),
        }
    }

    fn args(&mut self, callee: &str, params: &[ParamTy], args: &[Arg], line: usize) -> R<()> {
        if params.len() != args.len() {
            return self.err(
                line,
                format!(
                    "`{callee}` takes {} arguments, but {} are given",
                    params.len(),
                    args.len()
                ),
            );
        }
        for (p, a) in params.iter().zip(args) {
            match (p.mode, a.inout) {
                (Mode::Inout, false) => {
                    return self.err(
                        a.expr.line,
                        format!(
                            "`{callee}` takes `{}` inout: write `inout` before the argument",
                            p.name
                        ),
                    );
                }
                (Mode::Let | Mode::Sink, true) => {
                    return self.err(
                        a.expr.line,
                        format!(
                            "`inout` marks an argument for an `inout` parameter, and `{}` is not one",
                            p.name
                        ),
                    );
                }
                _ => {}
            }
            self.expect(&a.expr, &p.ty)?;
            if a.inout {
                self.mutable_place(&a.expr, "passed `inout`")?;
            }
        }
        Ok(())
    }

    /// `panic`, `assert`, `assert_eq` and `builtin::NAME` (section 9).
    fn builtin(&mut self, b: &str, shown: &str, args: &[Arg], line: usize) -> R<Ty> {
        if let Some(a) = args.iter().find(|a| a.inout) {
            return self.err(a.expr.line, format!("`{shown}` takes no `inout` argument"));
        }
        let count = |c: &Self, n: usize| {
            if args.len() == n {
                Ok(())
            } else {
                c.err(line, format!("`{shown}` takes {n} arguments, but {} are given", args.len()))
            }
        };
        match b {
            "panic" => {
                count(self, 1)?;
                self.expect(&args[0].expr, &Ty::Slice(Box::new(Ty::Tryte)))?;
                return Ok(Ty::Never);
            }
            "assert" => {
                count(self, 1)?;
                self.expect(&args[0].expr, &Ty::Bool)?;
                return Ok(Ty::Unit);
            }
            "assert_eq" => {
                count(self, 2)?;
                let l = self.expr(&args[0].expr, None)?;
                self.expect(&args[1].expr, &l)?;
                if !l.is_primitive() {
                    return self.err(
                        line,
                        format!(
                            "`assert_eq` compares two values of one primitive type, not `{}`",
                            self.show(&l)
                        ),
                    );
                }
                return Ok(Ty::Unit);
            }
            _ if b.starts_with("Trit::") => {
                return self.err(line, format!("`{shown}` is a Trit value, not a function"));
            }
            _ => {}
        }
        // Positions that must be constants: tlut's table, tex's and
        // tins's position and length.
        let (arity, constant): (std::ops::RangeInclusive<usize>, &[usize]) = match b {
            "abs" | "tabs" | "lzt" | "tzt" | "nzt" => (1..=1, &[]),
            "tlut" => (3..=3, &[2]),
            "tex" => (3..=3, &[1, 2]),
            "tins" => (4..=4, &[2, 3]),
            "sys" => (1..=6, &[]),
            _ => (2..=2, &[]),
        };
        if b == "sys" {
            self.need_unsafe(line, "`builtin::sys`")?;
        }
        if !arity.contains(&args.len()) {
            let n = if arity.start() == arity.end() {
                arity.start().to_string()
            } else {
                format!("{} to {}", arity.start(), arity.end())
            };
            return self
                .err(line, format!("`{shown}` takes {n} arguments, but {} are given", args.len()));
        }
        for (i, a) in args.iter().enumerate() {
            self.expect(&a.expr, &Ty::Word)?;
            if constant.contains(&i) {
                self.const_eval(&a.expr)?;
            }
        }
        Ok(Ty::Word)
    }

    fn method_call(
        &mut self,
        id: ExprId,
        recv: &Expr,
        name: &str,
        args: &[Arg],
        line: usize,
    ) -> R<Ty> {
        let rt = self.expr(recv, None)?;
        let t = match rt {
            Ty::Struct(t) | Ty::Enum(t) => t,
            Ty::Array(..) | Ty::Slice(_) if name == "len" => {
                if !args.is_empty() {
                    return self.err(line, "`len` takes no arguments");
                }
                return Ok(Ty::Word);
            }
            Ty::Array(..) | Ty::Slice(_) => {
                return self.err(line, format!("`{}` has one method, `len`", self.show(&rt)));
            }
            _ => {
                return self.err(
                    line,
                    format!(
                        "`{}` has no methods: methods on primitives are not supported yet",
                        self.show(&rt)
                    ),
                );
            }
        };
        let ty_name = self.show(&rt);
        let Some(def @ Def::Method(imp, idx)) = self.p.method(t, name) else {
            return self.err(line, format!("`{ty_name}` has no method `{name}`"));
        };
        let Item::Impl(i) = &self.p.items[imp.0].1 else { unreachable!("a method's impl") };
        if !self.visible(i.methods[idx].public, &self.p.meta[imp.0].module) {
            return self.err(line, format!("`{ty_name}::{name}` is private"));
        }
        let sig = self.sigs[&def].clone();
        let Some((mode, _)) = sig.receiver else {
            return self.err(
                line,
                format!("`{name}` is an associated function: call it as `{ty_name}::{name}(..)`"),
            );
        };
        if mode == Mode::Inout {
            self.mutable_place(recv, "the receiver of an `inout self` method")?;
        }
        self.methods.insert(id, def);
        self.args(&format!("{ty_name}::{name}"), &sig.params, args, line)?;
        Ok(sig.ret)
    }

    fn field(&mut self, x: &Expr, name: &str, line: usize) -> R<Ty> {
        let t = self.expr(x, None)?;
        match &t {
            Ty::Struct(s) => {
                let s = *s;
                let Some(f) = self.adts.structs[&s].iter().find(|f| f.name == name) else {
                    return self.err(line, format!("`{}` has no field `{name}`", self.show(&t)));
                };
                if !self.visible(f.public, &self.p.meta[s.0].module) {
                    return self
                        .err(line, format!("field `{name}` of `{}` is private", self.show(&t)));
                }
                Ok(f.ty.clone())
            }
            Ty::Enum(_) => self.err(
                line,
                format!("`{}` is an enum: match on it to reach its fields", self.show(&t)),
            ),
            Ty::Array(..) | Ty::Slice(_) if name == "len" => {
                self.err(line, "`len` is a method: write `.len()`")
            }
            _ => self.err(line, format!("`{}` has no fields", self.show(&t))),
        }
    }

    fn index(&mut self, x: &Expr, index: &Expr) -> R<Ty> {
        let base = self.expr(x, None)?;
        let elem = match &base {
            Ty::Array(t, _) | Ty::Slice(t) => (**t).clone(),
            _ => {
                return self.err(
                    x.line,
                    format!("only arrays and slices are indexed, not `{}`", self.show(&base)),
                );
            }
        };
        if let ExprKind::Range { lo, hi } = &index.kind {
            for end in [lo, hi].into_iter().flatten() {
                self.expect(end, &Ty::Word)?;
            }
            return Ok(Ty::Slice(Box::new(elem)));
        }
        self.expect(index, &Ty::Word)?;
        Ok(elem)
    }

    fn struct_lit(&mut self, e: &Expr, path: &[String], inits: &[FieldInit]) -> R<Ty> {
        let shown = path.join("::");
        let (ty, fields, owner) = match self.p.uses[&e.id] {
            Def::Struct(s) => (Ty::Struct(s), self.adts.structs[&s].clone(), s),
            Def::Variant(t, i) if self.variant_kind(t, i).is_none() => {
                (Ty::Enum(t), self.adts.enums[&t][i].clone(), t)
            }
            _ => return self.err(e.line, format!("`{shown}` has no named fields")),
        };
        let mut seen: Vec<&str> = Vec::new();
        for init in inits {
            let Some(f) = fields.iter().find(|f| f.name == init.name) else {
                return self.err(init.line, format!("`{shown}` has no field `{}`", init.name));
            };
            if seen.contains(&init.name.as_str()) {
                return self.err(init.line, format!("field `{}` is given twice", init.name));
            }
            seen.push(&init.name);
            if !self.visible(f.public, &self.p.meta[owner.0].module) {
                return self.err(init.line, format!("field `{}` of `{shown}` is private", f.name));
            }
            self.expect(&init.value, &f.ty)?;
        }
        if let Some(f) = fields.iter().find(|f| !seen.contains(&f.name.as_str())) {
            return self.err(e.line, format!("field `{}` of `{shown}` is not given", f.name));
        }
        Ok(ty)
    }

    fn array(&mut self, elems: &[Expr], want: Option<&Ty>, line: usize) -> R<Ty> {
        let want_elem = match want {
            Some(Ty::Array(t, _)) => Some((**t).clone()),
            _ => None,
        };
        let elem = match (want_elem, elems.first()) {
            (Some(t), _) => t,
            (None, Some(first)) => self.expr(first, None)?,
            (None, None) => {
                return self
                    .err(line, "the element type of `[]` is not known: write the array's type");
            }
        };
        self.no_slice(&elem, "an array's element", line)?;
        for x in elems {
            self.expect(x, &elem)?;
        }
        Ok(Ty::Array(Box::new(elem), elems.len() as i64))
    }

    /// A condition: a `bool`, and a `Trit` is not one (section 3).
    fn cond(&mut self, c: &Expr) -> R<()> {
        match self.expr(c, Some(&Ty::Bool))? {
            Ty::Bool | Ty::Never => Ok(()),
            Ty::Trit => self.err(c.line, "a Trit is not a bool: match on it"),
            t => self.err(c.line, format!("a condition is a bool, not `{}`", self.show(&t))),
        }
    }

    /// A loop's body, which gives `()`; whether a `break` leaves the loop.
    fn loop_body(&mut self, b: &Block) -> R<bool> {
        self.body.loops.push(false);
        let r = self.block(b, Some(&Ty::Unit));
        let broke = self.body.loops.pop().expect("pushed above");
        self.coerce(&r?, &Ty::Unit, b.line)?;
        Ok(broke)
    }

    /// One more branch's type into the type a set of branches gives: the
    /// first that finishes sets it, and `Never` fits any.
    fn join(&self, acc: &mut Option<Ty>, got: Ty, line: usize) -> R<()> {
        match acc {
            _ if got == Ty::Never => Ok(()),
            None => {
                *acc = Some(got);
                Ok(())
            }
            Some(t) => self.coerce(&got, t, line),
        }
    }

    fn if_chain(
        &mut self,
        links: &[IfLink],
        otherwise: Option<&Block>,
        want: Option<&Ty>,
    ) -> R<Ty> {
        // A chain is a list: a loop, so a long one costs no stack.
        let mut acc = None;
        for link in links {
            self.cond(&link.cond)?;
            let want = if otherwise.is_some() { acc.as_ref().or(want) } else { Some(&Ty::Unit) };
            let t = self.block(&link.then, want)?;
            if otherwise.is_none() {
                self.coerce(&t, &Ty::Unit, link.then.line)?;
            }
            self.join(&mut acc, t, link.then.line)?;
        }
        let Some(b) = otherwise else { return Ok(Ty::Unit) };
        let t = self.block(b, acc.as_ref().or(want))?;
        self.join(&mut acc, t, b.line)?;
        Ok(acc.unwrap_or(Ty::Never))
    }

    fn match_expr(&mut self, scrutinee: &Expr, arms: &[Arm], want: Option<&Ty>) -> R<Ty> {
        let st = self.expr(scrutinee, None)?;
        let hold = self.hold(scrutinee);
        let mut acc = None;
        for arm in arms {
            self.pattern(&arm.pat, &st, hold)?;
            let t = self.expr(&arm.body, acc.as_ref().or(want))?;
            self.join(&mut acc, t, arm.body.line)?;
        }
        Ok(acc.unwrap_or(Ty::Never))
    }

    fn block(&mut self, b: &Block, want: Option<&Ty>) -> R<Ty> {
        let mut diverges = false;
        for s in &b.stmts {
            let t = match s {
                Stmt::Let { id, name, mutable, ty, init, line } => {
                    self.let_stmt(*id, name, *mutable, ty.as_ref(), init.as_ref(), *line)?
                }
                Stmt::Expr { expr, semi } => {
                    let t = self.expr(expr, if *semi { None } else { Some(&Ty::Unit) })?;
                    if !semi {
                        self.coerce(&t, &Ty::Unit, expr.line)?;
                    }
                    t
                }
            };
            diverges |= t == Ty::Never;
        }
        match &b.tail {
            Some(e) => self.expr(e, want),
            None if diverges => Ok(Ty::Never),
            None => Ok(Ty::Unit),
        }
    }

    /// A `let`; gives its initialiser's type, so a block can see one that
    /// never finishes.
    fn let_stmt(
        &mut self,
        id: ExprId,
        name: &str,
        mutable: bool,
        ty: Option<&TypeExpr>,
        init: Option<&Expr>,
        line: usize,
    ) -> R<Ty> {
        let declared = ty.map(|t| self.ty(t)).transpose()?;
        let (ty, init_ty) = match (declared, init) {
            (Some(d), Some(e)) => {
                self.expect(e, &d)?;
                let it = self.types[&e.id].clone();
                (d, it)
            }
            (Some(d), None) => (d, Ty::Unit),
            (None, Some(e)) => {
                let t = self.expr(e, None)?;
                (t.clone(), t)
            }
            (None, None) => {
                return self.err(line, format!("`let {name};` needs a type: `let {name}: T;`"));
            }
        };
        if matches!(ty, Ty::Slice(_)) {
            let slice_init = init.is_some_and(|e| {
                matches!(&e.kind, ExprKind::Str(_))
                    || matches!(&e.kind, ExprKind::Index { index, .. } if matches!(index.kind, ExprKind::Range { .. }))
            });
            if !slice_init {
                return self.err(
                    line,
                    "a slice is bound by `let` only from a slice expression `a[i..j]` or a string literal",
                );
            }
            if mutable {
                return self
                    .err(line, "a slice bound by `let` is read-only, so it cannot be `mut`");
            }
        }
        self.set_local(self.p.bindings[&id], LocalTy { ty, kind: LocalKind::Let, mutable });
        Ok(init_ty)
    }
}

// --- places -------------------------------------------------------------------

impl Checker<'_> {
    /// Refuses `e` unless it is a mutable place (section 5).
    fn mutable_place(&self, e: &Expr, what: &str) -> R<()> {
        match &e.kind {
            ExprKind::Path(p) => match self.p.uses[&e.id] {
                Def::Local(l) => {
                    let local = self.local(l);
                    if local.mutable {
                        return Ok(());
                    }
                    let n = &self.p.locals[l.0 as usize].name;
                    let hint = match local.kind {
                        LocalKind::Let if matches!(local.ty, Ty::Slice(_)) => {
                            "a slice bound by `let` is read-only".to_string()
                        }
                        LocalKind::Let => format!("declare it `let mut {n}`"),
                        LocalKind::Param(Mode::Sink) => format!("declare it `sink mut {n}`"),
                        LocalKind::Param(_) => format!("take it `inout {n}`"),
                        LocalKind::For => "it is a loop's variable".to_string(),
                        LocalKind::Pattern(_) => {
                            "a pattern binds it from a place that is not `inout`".to_string()
                        }
                    };
                    self.err(
                        e.line,
                        format!("`{n}` is not mutable, so it cannot be {what}: {hint}"),
                    )
                }
                Def::Static(s) => match &self.p.items[s.0].1 {
                    Item::Static(st) if st.mutable => Ok(()),
                    _ => self.err(
                        e.line,
                        format!(
                            "`{}` is an immutable static, so it cannot be {what}",
                            p.join("::")
                        ),
                    ),
                },
                _ => self.err(
                    e.line,
                    format!(
                        "only a mutable place can be {what}, and `{}` is not a place",
                        p.join("::")
                    ),
                ),
            },
            ExprKind::Field { expr, .. } => self.mutable_place(expr, what),
            ExprKind::Index { expr, index } if !matches!(index.kind, ExprKind::Range { .. }) => {
                self.mutable_place(expr, what)
            }
            ExprKind::Unary { op: UnOp::Deref, expr } => match self.types[&expr.id] {
                Ty::Ptr(true, _) => Ok(()),
                _ => self.err(
                    e.line,
                    format!("a `*const` pointer's target cannot be {what}: use a `*mut`"),
                ),
            },
            _ => self.err(
                e.line,
                format!("only a mutable place can be {what}, and this is not a place"),
            ),
        }
    }

    /// How the place a `match` takes apart is held (section 5). A value
    /// that is not a place is a temporary, owned.
    fn hold(&self, e: &Expr) -> Hold {
        match &e.kind {
            ExprKind::Path(_) => match self.p.uses[&e.id] {
                Def::Local(l) => {
                    let local = self.local(l);
                    match local.kind {
                        LocalKind::Let if matches!(local.ty, Ty::Slice(_)) => Hold::Shared,
                        LocalKind::Let | LocalKind::For | LocalKind::Param(Mode::Sink) => {
                            Hold::Owned
                        }
                        LocalKind::Param(Mode::Let) => Hold::Shared,
                        LocalKind::Param(Mode::Inout) => Hold::Exclusive,
                        LocalKind::Pattern(h) => h,
                    }
                }
                Def::Static(_) => Hold::Shared,
                _ => Hold::Owned,
            },
            ExprKind::Field { expr, .. } => self.hold(expr),
            ExprKind::Index { expr, .. } => self.hold(expr),
            ExprKind::Unary { op: UnOp::Deref, expr } => match self.types[&expr.id] {
                Ty::Ptr(true, _) => Hold::Exclusive,
                _ => Hold::Shared,
            },
            _ => Hold::Owned,
        }
    }
}

// --- patterns -------------------------------------------------------------------

impl Checker<'_> {
    /// Checks pattern `p` against a value of type `ty` held as `hold`, and
    /// gives its bindings their types.
    fn pattern(&mut self, p: &Pattern, ty: &Ty, hold: Hold) -> R<()> {
        self.types.insert(p.id, ty.clone());
        let line = p.line;
        let mismatch = |c: &Self, what: &str| {
            c.err(line, format!("{what} cannot match a value of type `{}`", c.show(ty)))
        };
        match &p.kind {
            PatKind::Wild => {}
            PatKind::Bind(name) => match self.p.uses.get(&p.id) {
                Some(Def::Const(c)) => {
                    let ct = self.const_ty(*c)?;
                    if ct != *ty {
                        return mismatch(
                            self,
                            &format!("constant `{name}`, a `{}`,", self.show(&ct)),
                        );
                    }
                    self.const_value(*c)?;
                }
                Some(Def::Variant(t, _)) => {
                    if *ty != Ty::Enum(*t) {
                        return mismatch(self, &format!("`{name}`"));
                    }
                }
                _ => {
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
                    if *ty != Ty::Enum(t) {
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
                if *ty != Ty::Enum(t) {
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
                    Def::Struct(s) => (Ty::Struct(s), self.adts.structs[&s].clone(), s),
                    Def::Variant(t, i) if self.variant_kind(t, i).is_none() => {
                        (Ty::Enum(t), self.adts.enums[&t][i].clone(), t)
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

/// An expression whose type comes from where it is used: an integer or
/// character literal, or arithmetic on them.
fn flexible(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Int(_) | ExprKind::Char(_) => true,
        ExprKind::Unary { op: UnOp::Neg, expr } => flexible(expr),
        ExprKind::Binary { op, lhs, rhs } => {
            !is_comparison(*op)
                && !matches!(op, BinOp::LogAnd | BinOp::LogOr)
                && flexible(lhs)
                && flexible(rhs)
        }
        _ => false,
    }
}

/// An operator that gives a `bool` or a `Trit` from two operands of one type.
fn is_comparison(op: BinOp) -> bool {
    matches!(op, BinOp::Cmp | BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge)
}

fn op_symbol(op: BinOp) -> &'static str {
    match op {
        BinOp::Add => "+",
        BinOp::Sub => "-",
        BinOp::Mul => "*",
        BinOp::Div => "/",
        BinOp::Rem => "%",
        BinOp::Shl => "<<",
        BinOp::Shr => ">>",
        BinOp::Tmin => "&",
        BinOp::Tmax => "|",
        BinOp::Cmp => "<=>",
        BinOp::Eq => "==",
        BinOp::Ne => "!=",
        BinOp::Lt => "<",
        BinOp::Le => "<=",
        BinOp::Gt => ">",
        BinOp::Ge => ">=",
        BinOp::LogAnd => "&&",
        BinOp::LogOr => "||",
    }
}

fn item_line(item: &Item) -> usize {
    match item {
        Item::Struct(s) => s.line,
        Item::Enum(e) => e.line,
        _ => 0,
    }
}
