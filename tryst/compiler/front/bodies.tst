// The walk of every signature and body (in resolve.rs from `item` on):
// what its names stand for, and the local each binding declares.

use defs::Def;
use defs::Impl;
use defs::Local;
use defs::Span;
use fault::Fault;
use fault::refuse;
use known;
use load::Program;
use lookup::Want;
use resolve::Named;
use resolve::Resolver;
use resolve::no_impl;
use syntax::FnDef;
use syntax::ImplDef;
use syntax::Item;
use syntax::Kind;
use syntax::NO;
use syntax::Parts;
use syntax::Stmt;
use syntax::TraitItem;

impl Resolver {
    pub fn item(inout self, p: Program, i: Word) -> Result[(), Fault] {
        let mark = self.mark();
        match p.tree.items[i] {
            Item::Fn(f) | Item::Extern(f) => self.function(p, i, NO, p.tree.fns[f])?,
            Item::Struct(s) => {
                self.enter(p, i, s.generics, NO)?;
                self.field_types(p, s.parts)?;
            }
            Item::Enum(e) => {
                self.enter(p, i, e.generics, NO)?;
                for v in p.tree.variants.row(e.parts) {
                    match v.parts {
                        Parts::Unit => {}
                        Parts::Tuple(list) => self.types(p, list)?,
                        Parts::Struct(fields) => self.field_types(p, fields)?,
                    }
                }
            }
            Item::Const(v) | Item::Static(v) => {
                self.ty(p, v.ty)?;
                self.maybe(p, v.value)?;
            }
            Item::Impl(x) => self.impl_body(p, i, x)?,
            Item::Trait(t) => {
                self.within = Impl { item: i, trait_: i, adt: NO };
                let items = p.tree.trait_items.row(t.items);
                for at in items.indices() {
                    if let TraitItem::Fn(f) = items[at] { self.function(p, i, at, p.tree.fns[f])?; }
                }
                self.within = no_impl();
            }
            Item::Mod(..) | Item::Use(..) => {}
        }
        self.leave(mark);
        Ok(())
    }

    fn impl_body(inout self, p: Program, i: Word, x: ImplDef) -> Result[(), Fault] {
        self.within = self.defs.impls[self.next_impl];
        self.next_impl += 1;
        self.enter(p, i, x.generics, NO)?;
        self.ty(p, x.self_ty)?;
        for a in p.tree.assoc_types.row(x.assoc_types) { self.ty(p, a.ty)?; }
        let methods = p.tree.lists.row(x.methods);
        for at in methods.indices() { self.function(p, i, at, p.tree.fns[methods[at]])?; }
        self.within = no_impl();
        Ok(())
    }

    fn field_types(inout self, p: Program, fields: Word) -> Result[(), Fault] {
        for f in p.tree.fields.row(fields) { self.ty(p, f.ty)?; }
        Ok(())
    }

    fn types(inout self, p: Program, list: Word) -> Result[(), Fault] {
        for t in p.tree.lists.row(list) { self.ty(p, t)?; }
        Ok(())
    }

    // A function of item `owner`, or its method number `method`. One with
    // no body binds nothing.
    fn function(inout self, p: Program, owner: Word, method: Word, f: FnDef) -> Result[(), Fault] {
        let mark = self.mark();
        self.enter(p, owner, f.generics, method)?;
        let params = p.tree.lists.row(f.params);
        self.new_list();
        for n in params { self.parameter(p, n)?; }
        if f.returns_from != NO {
            let given = f.returns_from;
            let named = if given == known::SELF { f.receiver != NO } else { params.any(fn(n) param_name(p, n) == given) };
            if !named {
                return refuse(f.line, format(
                    "`from` names `{}`, which is not a parameter of this function", p.names.text(given)
                ));
            }
        }
        if f.receiver != NO && f.body != NO { self.declare_local(p, f.receiver, known::SELF)?; }
        for n in params {
            let Kind::Param(_, name, ty) = p.tree.nodes[n].kind else { continue; };
            self.ty(p, ty)?;
            if f.body != NO { self.declare_local(p, n, name)?; }
        }
        if f.ret != NO { self.ty(p, f.ret)?; }
        if f.body != NO { self.block(p, f.body)?; }
        self.scopes.truncate(0);
        self.leave(mark);
        Ok(())
    }

    fn parameter(inout self, p: Program, n: Word) -> Result[(), Fault] {
        let line = p.tree.nodes[n].line;
        self.check_ident(p, param_name(p, n), line)?;
        self.once(p, "parameter", param_name(p, n), line)
    }

    // A new local for the binding at node `n`.
    pub fn bind(inout self, p: Program, n: Word, name: Word) -> Result[Word, Fault] {
        let line = p.tree.nodes[n].line;
        self.check_ident(p, name, line)?;
        let l = self.defs.locals.len();
        self.defs.locals.push(Local { name: name, line: line, of: NO });
        self.defs.nodes[n] = Def::Local(l);
        Ok(l)
    }

    // The same, in scope from here on.
    fn declare_local(inout self, p: Program, n: Word, name: Word) -> Result[(), Fault] {
        let l = self.bind(p, n, name)?;
        self.scopes.push(Named { name: name, local: l });
        Ok(())
    }

    pub fn ty(inout self, p: Program, n: Word) -> Result[(), Fault] {
        match p.tree.nodes[n].kind {
            Kind::TyPath(path) => self.type_path(p, n, path),
            Kind::TyGeneric(path, args) => {
                let line = p.tree.nodes[n].line;
                let head = p.tree.paths.name(p.tree.paths.first(path, 1));
                if self.param(head) != Def::No {
                    return refuse(line, format(
                        "`{}` is a type parameter: it takes no type arguments", p.names.text(head)
                    ));
                }
                let def = self.path(p, path, Want::Type, line)?;
                if let Def::Prim(_) = def {
                    return refuse(line, format("`{}` takes no type arguments", p.tree.paths.text(p.names, path)));
                }
                self.defs.nodes[n] = def;
                self.types(p, args)
            }
            Kind::TyTuple(list) => self.types(p, list),
            Kind::TyArray(elem, len) => {
                self.ty(p, elem)?;
                self.constant(p, len)
            }
            Kind::TySlice(t) | Kind::TyPtr(_, t) => self.ty(p, t),
            _ => Ok(()),
        }
    }

    // An array's length, or a repeat's count.
    fn constant(inout self, p: Program, n: Word) -> Result[(), Fault] {
        let saved = replace(inout self.in_const, true);
        self.expr(p, n)?;
        self.in_const = saved;
        Ok(())
    }

    fn block(inout self, p: Program, n: Word) -> Result[(), Fault] {
        let Kind::Body(stmts, last) = p.tree.nodes[n].kind else { return Ok(()); };
        let mark = self.scopes.len();
        for s in p.tree.stmts.row(stmts) {
            match s {
                Stmt::Let(n) => self.let_(p, n)?,
                Stmt::Expr(n) | Stmt::Semi(n) => self.expr(p, n)?,
                Stmt::LetPat(n) => self.let_pattern(p, n)?,
            }
        }
        self.maybe(p, last)?;
        self.scopes.truncate(mark);
        Ok(())
    }

    fn let_(inout self, p: Program, n: Word) -> Result[(), Fault] {
        let Kind::Let(name, ty, init) | Kind::LetMut(name, ty, init) = p.tree.nodes[n].kind else {
            return Ok(());
        };
        if ty != NO { self.ty(p, ty)?; }
        // Before the name: `let x = x + 1;` reads the old `x`.
        self.maybe(p, init)?;
        self.declare_local(p, n, name)
    }

    fn let_pattern(inout self, p: Program, n: Word) -> Result[(), Fault] {
        let l = p.tree.let_pats[n];
        if l.ty != NO { self.ty(p, l.ty)?; }
        self.expr(p, l.init)?;
        // Before the pattern, whose names have no value where it does not
        // match.
        self.maybe(p, l.otherwise)?;
        self.open(p, l.pat)?;
        if l.otherwise == NO { return Ok(()); }
        let name = match p.tree.nodes[l.pat].kind {
            Kind::Bind(name) if self.defs.nodes[l.pat].is_local() => name,
            Kind::Wild => known::UNDERSCORE,
            _ => return Ok(()),
        };
        refuse(p.tree.nodes[l.pat].line, format(
            "`{}` takes every value, so there is nothing for the `else` to catch", p.names.text(name)
        ))
    }

    fn exprs(inout self, p: Program, list: Word) -> Result[(), Fault] {
        for n in p.tree.lists.row(list) { self.expr(p, n)?; }
        Ok(())
    }

    fn maybe(inout self, p: Program, n: Word) -> Result[(), Fault] {
        if n == NO { Ok(()) } else { self.expr(p, n) }
    }

    fn both(inout self, p: Program, a: Word, b: Word) -> Result[(), Fault] {
        self.maybe(p, a)?;
        self.maybe(p, b)
    }

    fn args(inout self, p: Program, args: Word) -> Result[(), Fault] {
        for a in p.tree.args.row(args) { self.expr(p, a.expr)?; }
        Ok(())
    }

    // An expression, or a block.
    pub fn expr(inout self, p: Program, n: Word) -> Result[(), Fault] {
        match p.tree.nodes[n].kind {
            Kind::Path(path) => self.value_path(p, n, path),
            Kind::GenericPath(path, segments) => {
                self.value_path(p, n, path)?;
                for s in p.tree.segments.row(segments) { self.types(p, s.args)?; }
                Ok(())
            }
            Kind::Binary(_, a, b) | Kind::Assign(a, b) | Kind::AssignOp(_, a, b)
            | Kind::Index(a, b) | Kind::Range(a, b) | Kind::While(a, b) => self.both(p, a, b),
            Kind::Cast(a, ty) => {
                self.expr(p, a)?;
                self.ty(p, ty)
            }
            Kind::Call(f, args) | Kind::MethodCall(f, _, args) => {
                self.expr(p, f)?;
                self.args(p, args)
            }
            Kind::TupleField(a, _) | Kind::Try(a) | Kind::Field(a, _) | Kind::Unary(_, a)
            | Kind::Loop(a) | Kind::Block(a) | Kind::Unsafe(a) | Kind::Return(a) => self.maybe(p, a),
            Kind::Tuple(list) | Kind::Array(list) => self.exprs(p, list),
            Kind::Body(..) => self.block(p, n),
            Kind::IfLet(pat, a, blocks) => self.if_let(p, pat, a, p.tree.lists.row(blocks)),
            Kind::WhileLet(pat, a, body) => {
                self.expr(p, a)?;
                let mark = self.open(p, pat)?;
                self.block(p, body)?;
                self.scopes.truncate(mark);
                Ok(())
            }
            Kind::StructLit(path, fields) => {
                self.defs.nodes[n] = self.path(p, path, Want::Adt, p.tree.nodes[n].line)?;
                for f in p.tree.inits.row(fields) { self.expr(p, f.value)?; }
                Ok(())
            }
            Kind::Repeat(elem, count) => {
                self.expr(p, elem)?;
                self.constant(p, count)
            }
            Kind::If(links, otherwise) => {
                for l in p.tree.links.row(links) { self.both(p, l.cond, l.then)?; }
                self.maybe(p, otherwise)
            }
            Kind::Closure(params, body) => self.closure(p, n, p.tree.lists.row(params), body),
            Kind::For(var, a, body) => {
                self.expr(p, a)?;
                let mark = self.scopes.len();
                self.declare_local(p, var, param_name(p, var))?;
                self.block(p, body)?;
                self.scopes.truncate(mark);
                Ok(())
            }
            Kind::Match(a, arms) => self.match_(p, a, arms),
            _ => Ok(()),
        }
    }

    fn if_let(inout self, p: Program, pat: Word, a: Word, blocks: [Word]) -> Result[(), Fault] {
        self.expr(p, a)?;
        let mark = self.open(p, pat)?;
        self.block(p, blocks[0])?;
        self.scopes.truncate(mark);
        if blocks.len() == 2 { self.block(p, blocks[1]) } else { Ok(()) }
    }

    fn match_(inout self, p: Program, a: Word, arms: Word) -> Result[(), Fault] {
        self.expr(p, a)?;
        for arm in p.tree.arms.row(arms) {
            let mark = self.open(p, arm.pat)?;
            if arm.guard != NO { self.guard(p, arm.pat, arm.guard, mark)?; }
            self.expr(p, arm.body)?;
            self.scopes.truncate(mark);
        }
        Ok(())
    }

    // The names of its arm's pattern are those in scope from `first` on.
    fn guard(inout self, p: Program, pat: Word, n: Word, first: Word) -> Result[(), Fault] {
        let mark = self.scopes.len();
        let start = self.defs.locals.len();
        for i in first..mark {
            let s = self.scopes[i];
            self.scopes.push(Named { name: s.name, local: self.defs.locals.len() });
            self.defs.locals.push(Local { name: s.name, line: self.defs.locals[s.local].line, of: s.local });
        }
        self.defs.guards.insert(pat, Span { first: start, end: self.defs.locals.len() });
        self.expr(p, n)?;
        self.scopes.truncate(mark);
        Ok(())
    }

    fn closure(
        inout self, p: Program, n: Word, params: [Word], body: Word
    ) -> Result[(), Fault] {
        self.new_list();
        for q in params { self.parameter(p, q)?; }
        for q in params {
            if let Kind::Param(_, _, ty) = p.tree.nodes[q].kind {
                if ty != NO { self.ty(p, ty)?; }
            }
        }
        let mark = self.scopes.len();
        let first = self.defs.locals.len();
        for q in params { self.declare_local(p, q, param_name(p, q))?; }
        self.expr(p, body)?;
        self.scopes.truncate(mark);
        self.defs.closures.insert(n, Span { first: first, end: self.defs.locals.len() });
        Ok(())
    }
}

fn param_name(p: Program, n: Word) -> Word {
    if let Kind::Param(_, name, _) = p.tree.nodes[n].kind { name } else { NO }
}
