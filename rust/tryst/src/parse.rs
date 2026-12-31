//! The Tryst parser (docs/tryst.md sections 3 to 7): recursive descent
//! over the lexer's tokens, with a precedence ladder for expressions.
//! Features a later stage brings are refused by name (section 12).
//!
//! Public only for the crate's integration tests (tests/), which test it
//! directly; not a stable interface. `compile` is the entry.

use crate::Error;
use crate::error::{CRATE_NAMED, MACROS_LATER, NO_STAGE, not_yet};
use crate::lex::{Tok, Token};
use crate::syntax::*;

/// Parses one file. Expression ids start at 0; use `parse_from` to
/// continue a program's numbering across files.
pub fn parse(tokens: &[Token], file: &str) -> Result<Module, Error> {
    parse_from(tokens, file, 0)
}

/// Parses one file, numbering its expressions from `first_id`.
pub fn parse_from(tokens: &[Token], file: &str, first_id: u32) -> Result<Module, Error> {
    let mut p = Parser {
        toks: tokens,
        pos: 0,
        file,
        next_id: first_id,
        first_id,
        heights: Vec::new(),
        no_struct: false,
        depth: 0,
    };
    let mut items = Vec::new();
    while p.peek().is_some() {
        items.push(p.item()?);
    }
    Ok(Module { items, next_expr_id: p.next_id })
}

/// Words the lexer reserves for features Tryst does not plan (section
/// 12), with what to say when the parser meets one.
fn reserved(word: &str) -> Option<&'static str> {
    Some(match word {
        "dyn" => "`dyn` is not planned for Tryst",
        "async" | "await" => "`async` and `await` are not planned for Tryst",
        _ => return None,
    })
}

/// What to say when a `<` stands where type arguments could.
const ANGLE: &str = "type parameters and arguments are written in square brackets: `fn f[T]`, \
                     `Option[Word]`; `<` and `>` are only comparisons";

/// The names `#[derive]` takes (section 15).
const DERIVABLE: [&str; 4] = ["Copy", "Clone", "Eq", "Ord"];

/// How deep expressions, types, patterns and blocks may nest. Each
/// level costs tens of kilobytes of stack in a debug build, so this
/// keeps the main thread's 8 MB safe.
const MAX_DEPTH: u32 = 128;

/// The tallest expression tree the parser makes: later passes recurse
/// on it, a left-nested chain included. A stopgap for detrytus issue
/// #164 (deep expressions overflow the stack in the passes and in
/// `Drop`); the issue lists the long-lived fixes.
const MAX_EXPR_HEIGHT: u32 = 1000;

struct Parser<'a> {
    toks: &'a [Token],
    pos: usize,
    file: &'a str,
    next_id: u32,
    first_id: u32,
    /// Each node's height, by id (0 for a node that is not an expression).
    heights: Vec<u32>,
    /// Set while a condition or scrutinee is parsed: `Name {` there
    /// opens the body, not a struct literal, as in Rust.
    no_struct: bool,
    depth: u32,
}

type R<T> = Result<T, Error>;

/// A function's signature, before a body or `;` decides what it is.
struct FnHead {
    name: String,
    generics: Generics,
    receiver: Option<Receiver>,
    params: Vec<Param>,
    ret: Option<TypeExpr>,
    returns_from: Option<String>,
    line: usize,
}

fn describe(t: &Tok) -> String {
    match t {
        Tok::Ident(s) => format!("`{s}`"),
        Tok::Int(_) | Tok::Float(_) => "a number".into(),
        Tok::Str(_) => "a string".into(),
        Tok::Char(_) => "a character".into(),
        Tok::Keyword(k) => format!("`{k}`"),
        Tok::Punct(p) => format!("`{p}`"),
    }
}

/// The refusal of `mut` in a pattern (section 5).
fn no_mut() -> String {
    "a pattern binds no `mut` name: bind it without, then write `let mut y = x;`".into()
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&'a Tok> {
        self.toks.get(self.pos).map(|t| &t.tok)
    }

    fn peek_at(&self, n: usize) -> Option<&'a Tok> {
        self.toks.get(self.pos + n).map(|t| &t.tok)
    }

    /// The current token's line, or the last one's at the end of file.
    fn line(&self) -> usize {
        self.toks.get(self.pos).or(self.toks.last()).map_or(0, |t| t.line)
    }

    fn bump(&mut self) {
        self.pos += 1;
    }

    /// Whether a `fn` is a `const fn` (section 22), its `const` eaten.
    fn const_fn(&mut self) -> bool {
        let yes = self.is_kw("const") && self.is_kw_at(1, "fn");
        if yes {
            self.bump();
        }
        yes
    }

    fn error(&self, msg: impl Into<String>) -> Error {
        Error::new(self.file, self.line(), msg.into())
    }

    fn err<T>(&self, msg: impl Into<String>) -> R<T> {
        Err(self.error(msg))
    }

    /// "expected X, found Y", unless Y is a reserved word, which is
    /// refused by name wherever it turns up.
    fn unexpected(&self, expected: &str) -> Error {
        match self.peek() {
            None => self.error(format!("expected {expected}, found the end of file")),
            Some(Tok::Keyword(k)) if reserved(k).is_some() => self.error(reserved(k).unwrap()),
            Some(t) => self.error(format!("expected {expected}, found {}", describe(t))),
        }
    }

    fn is_punct(&self, p: &str) -> bool {
        matches!(self.peek(), Some(Tok::Punct(q)) if *q == p)
    }

    fn is_kw(&self, k: &str) -> bool {
        matches!(self.peek(), Some(Tok::Keyword(q)) if *q == k)
    }

    /// The refusal of a macro, when one is named here: a name and `!`,
    /// which nothing else in Tryst is (`!=` is one token).
    fn macro_ahead(&self) -> Option<String> {
        match (self.peek(), self.peek_at(1)) {
            (Some(Tok::Ident(name)), Some(Tok::Punct("!"))) => {
                Some(not_yet(&format!("the macro `{name}!`"), MACROS_LATER))
            }
            _ => None,
        }
    }

    fn eat_punct(&mut self, p: &str) -> bool {
        let yes = self.is_punct(p);
        if yes {
            self.bump();
        }
        yes
    }

    fn eat_kw(&mut self, k: &str) -> bool {
        let yes = self.is_kw(k);
        if yes {
            self.bump();
        }
        yes
    }

    fn expect_punct(&mut self, p: &str) -> R<()> {
        if self.eat_punct(p) { Ok(()) } else { Err(self.unexpected(&format!("`{p}`"))) }
    }

    fn expect_kw(&mut self, k: &str) -> R<()> {
        if self.eat_kw(k) { Ok(()) } else { Err(self.unexpected(&format!("`{k}`"))) }
    }

    fn ident(&mut self) -> R<String> {
        self.ident_for("a name")
    }

    fn ident_for(&mut self, what: &str) -> R<String> {
        match self.peek() {
            Some(Tok::Ident(s)) => {
                let s = s.clone();
                self.bump();
                Ok(s)
            }
            // A keyword the reader may not know is one: `from` (section
            // 19) is a name in Rust.
            Some(Tok::Keyword(k)) if reserved(k).is_none() => {
                let k = *k;
                Err(self.error(format!(
                    "expected {what}, found `{k}`: `{k}` is a keyword, so it cannot name anything"
                )))
            }
            _ => Err(self.unexpected(what)),
        }
    }

    /// Runs `f` with the struct-literal restriction set to `no_struct`.
    fn nested<T>(&mut self, no_struct: bool, f: impl FnOnce(&mut Self) -> R<T>) -> R<T> {
        let saved = std::mem::replace(&mut self.no_struct, no_struct);
        let r = f(self);
        self.no_struct = saved;
        r
    }

    /// Runs `f` one level deeper, refusing a program nested past
    /// `MAX_DEPTH` rather than overflowing the stack.
    fn deeper<T>(&mut self, f: impl FnOnce(&mut Self) -> R<T>) -> R<T> {
        if self.depth >= MAX_DEPTH {
            return self.err("nested too deeply");
        }
        self.depth += 1;
        let r = f(self);
        self.depth -= 1;
        r
    }

    /// The next node id. Expressions, bindings, types and patterns draw
    /// from one counter, so an id names one node in the whole program.
    fn fresh_id(&mut self) -> ExprId {
        let id = ExprId(self.next_id);
        self.next_id += 1;
        self.heights.push(0);
        id
    }

    /// Makes an expression node. Each node's height (the longest path
    /// down to a leaf) is tracked, and one past `MAX_EXPR_HEIGHT` is
    /// refused, so every later pass may recurse on expression depth even
    /// down a left-nested chain such as `1 + 1 + 1 + ...`.
    fn expr_node(&mut self, kind: ExprKind, line: usize) -> R<Expr> {
        let height = 1 + self.child_height(&kind);
        if height > MAX_EXPR_HEIGHT {
            return Err(Error::new(self.file, line, "expression nested too deeply".into()));
        }
        let id = self.fresh_id();
        let at = self.slot(id);
        self.heights[at] = height;
        Ok(Expr { id, kind, line })
    }

    fn slot(&self, id: ExprId) -> usize {
        (id.0 - self.first_id) as usize
    }

    fn h(&self, e: &Expr) -> u32 {
        self.heights[self.slot(e.id)]
    }

    /// A type's height: its tallest array length, which is an expression.
    fn th(&self, t: &TypeExpr) -> u32 {
        self.heights[self.slot(t.id)]
    }

    fn block_height(&self, b: &Block) -> u32 {
        let stmts = b.stmts.iter().map(|s| match s {
            Stmt::Let { init, ty, .. } => {
                init.as_ref().map_or(0, |e| self.h(e)).max(ty.as_ref().map_or(0, |t| self.th(t)))
            }
            Stmt::LetPat { ty, init, otherwise, .. } => self
                .h(init)
                .max(ty.as_ref().map_or(0, |t| self.th(t)))
                .max(otherwise.as_ref().map_or(0, |e| self.h(e))),
            Stmt::Expr { expr, .. } => self.h(expr),
        });
        stmts.chain(b.tail.iter().map(|e| self.h(e))).max().unwrap_or(0)
    }

    /// The tallest child of a node about to be made.
    fn child_height(&self, kind: &ExprKind) -> u32 {
        let one = |e: &Expr| self.h(e);
        let args = |a: &[Arg]| a.iter().map(|x| self.h(&x.expr)).max().unwrap_or(0);
        match kind {
            ExprKind::Unary { expr, .. }
            | ExprKind::Field { expr, .. }
            | ExprKind::TupleField { expr, .. } => one(expr),
            ExprKind::Try(e) => one(e),
            ExprKind::Tuple(v) => v.iter().map(one).max().unwrap_or(0),
            ExprKind::GenericPath { args, .. } => {
                args.iter().flat_map(|a| &a.args).map(|t| self.th(t)).max().unwrap_or(0)
            }
            ExprKind::IfLet { scrutinee, then, otherwise, .. } => one(scrutinee)
                .max(self.block_height(then))
                .max(otherwise.as_ref().map_or(0, |b| self.block_height(b))),
            ExprKind::WhileLet { scrutinee, body, .. } => {
                one(scrutinee).max(self.block_height(body))
            }
            ExprKind::Cast { expr, ty } => one(expr).max(self.th(ty)),
            ExprKind::Binary { lhs, rhs, .. } => one(lhs).max(one(rhs)),
            ExprKind::Assign { target, value, .. } => one(target).max(one(value)),
            ExprKind::Call { callee, args: a } => one(callee).max(args(a)),
            ExprKind::MethodCall { recv, args: a, .. } => one(recv).max(args(a)),
            ExprKind::Index { expr, index } => one(expr).max(one(index)),
            ExprKind::Range { lo, hi } => {
                lo.iter().chain(hi.iter()).map(|e| one(e)).max().unwrap_or(0)
            }
            ExprKind::StructLit { fields, .. } => {
                fields.iter().map(|f| one(&f.value)).max().unwrap_or(0)
            }
            ExprKind::Array(v) => v.iter().map(one).max().unwrap_or(0),
            ExprKind::Repeat { elem, count } => one(elem).max(one(count)),
            ExprKind::If { links, otherwise } => links
                .iter()
                .map(|l| one(&l.cond).max(self.block_height(&l.then)))
                .chain(otherwise.iter().map(|b| self.block_height(b)))
                .max()
                .unwrap_or(0),
            ExprKind::While { cond, body } => one(cond).max(self.block_height(body)),
            ExprKind::Loop { body } => self.block_height(body),
            ExprKind::For { iter, body, .. } => one(iter).max(self.block_height(body)),
            ExprKind::Closure { body, .. } => one(body),
            ExprKind::Match { scrutinee, arms } => {
                let parts = arms.iter().flat_map(|a| a.guard.iter().chain([&a.body]));
                parts.map(one).max().unwrap_or(0).max(one(scrutinee))
            }
            ExprKind::Block(b) | ExprKind::Unsafe(b) => self.block_height(b),
            ExprKind::Return(v) => v.as_ref().map_or(0, |e| one(e)),
            _ => 0,
        }
    }

    fn item(&mut self) -> R<Item> {
        let mut test = false;
        let mut attr_line = 0;
        let mut attrs = Vec::new();
        while self.is_punct("#") {
            attr_line = self.line();
            self.bump();
            self.expect_punct("[")?;
            let name = self.ident_for("an attribute name")?;
            match name.as_str() {
                "test" => test = true,
                "derive" => attrs.push(self.derive_attr()?),
                _ => {
                    return self.err(format!(
                        "unknown attribute `{name}`; only `#[test]` and `#[derive]` exist"
                    ));
                }
            }
            self.expect_punct("]")?;
        }
        let line = self.line();
        let public = self.eat_kw("pub");
        let const_ = self.const_fn();
        if !attrs.is_empty() && !matches!(self.peek(), Some(Tok::Keyword("struct" | "enum"))) {
            return Err(Error::new(
                self.file,
                attr_line,
                "`#[derive]` applies to a struct or an enum".into(),
            ));
        }
        let item = match self.peek() {
            Some(Tok::Keyword("fn")) => Item::Fn(self.fn_def(public, test, const_, false)?),
            Some(Tok::Keyword("trait")) if !test => Item::Trait(self.trait_def(public, line)?),
            Some(Tok::Keyword("extern")) => {
                if test {
                    return Err(Error::new(
                        self.file,
                        attr_line,
                        "`#[test]` applies to a function with a body".into(),
                    ));
                }
                self.bump();
                if matches!(self.peek(), Some(Tok::Ident(c)) if c == "crate") {
                    self.bump();
                    let name = self.ident()?;
                    return self.err(format!(
                        "`extern crate {name}`: {CRATE_NAMED}, not declared in the program"
                    ));
                }
                if matches!(self.peek(), Some(Tok::Keyword("static"))) {
                    Item::Static(self.extern_static(public, line)?)
                } else {
                    self.expect_kw("fn")?;
                    Item::Extern(self.extern_fn(public, line)?)
                }
            }
            _ if test => {
                return Err(Error::new(
                    self.file,
                    attr_line,
                    "`#[test]` applies to a function".into(),
                ));
            }
            Some(Tok::Keyword("type")) => {
                self.bump();
                let name = self.ident()?;
                return self.err(not_yet(&format!("a type alias, `type {name} = ..`,"), NO_STAGE));
            }
            Some(Tok::Keyword("struct")) => Item::Struct(self.struct_def(public, attrs, line)?),
            Some(Tok::Keyword("enum")) => Item::Enum(self.enum_def(public, attrs, line)?),
            Some(Tok::Keyword("const")) => Item::Const(self.const_def(public, line)?),
            Some(Tok::Keyword("static")) => Item::Static(self.static_def(public, line)?),
            Some(Tok::Keyword("mod")) => {
                self.bump();
                let name = self.ident()?;
                if self.is_punct("{") {
                    return self.err(format!("modules are files: write `mod {name};`"));
                }
                self.expect_punct(";")?;
                Item::Mod { name, public, line }
            }
            Some(Tok::Keyword("use")) => {
                if public {
                    return self.err("`pub use` (re-exporting) is not supported yet");
                }
                self.bump();
                let mut path = vec![self.ident()?];
                while self.eat_punct("::") {
                    if self.is_punct("{") || self.is_punct("*") {
                        return self.err("`use` names one item: write `use a::b::item;`");
                    }
                    path.push(self.ident()?);
                }
                if self.is_punct("{") {
                    return self.err("`use` names one item: write `use a::b::item;`");
                }
                self.expect_punct(";")?;
                Item::Use { path, line }
            }
            Some(Tok::Keyword("impl")) => {
                if public {
                    return self.err("an `impl` block is not `pub`; mark its functions");
                }
                Item::Impl(self.impl_def(line, false)?)
            }
            Some(Tok::Keyword("unsafe")) if self.is_kw_at(1, "impl") => {
                if public {
                    return self.err("an `impl` block is not `pub`; mark its functions");
                }
                self.bump();
                Item::Impl(self.impl_def(line, true)?)
            }
            Some(Tok::Keyword("unsafe")) => {
                return self.err("`unsafe fn` is not supported; use an `unsafe` block");
            }
            _ => match self.macro_ahead() {
                // `macro_rules! m { .. }`, or a macro called as an item.
                Some(refusal) => return self.err(refusal),
                None => return Err(self.unexpected("an item")),
            },
        };
        Ok(item)
    }

    /// `derive(Copy, Clone)`, after the attribute's name.
    fn derive_attr(&mut self) -> R<Attr> {
        self.expect_punct("(")?;
        let mut names = Vec::new();
        while !self.is_punct(")") {
            let name = self.ident_for("a trait to derive")?;
            if !DERIVABLE.contains(&name.as_str()) {
                return self
                    .err(format!("`{name}` cannot be derived: only Copy, Clone, Eq and Ord can"));
            }
            names.push(name);
            if !self.eat_punct(",") {
                break;
            }
        }
        self.expect_punct(")")?;
        if names.is_empty() {
            return self.err("`#[derive]` names at least one trait");
        }
        Ok(Attr::Derive(names))
    }

    /// A type parameter list, `[T: Ord + Copy, U]`, if one is here.
    fn generic_params(&mut self) -> R<Vec<GenericParam>> {
        if self.is_punct("<") {
            return self.err(ANGLE);
        }
        if !self.is_punct("[") {
            return Ok(Vec::new());
        }
        let line = self.line();
        self.bump();
        let mut params = Vec::new();
        while !self.is_punct("]") {
            let pline = self.line();
            let name = self.ident_for("a type parameter name")?;
            let (bounds, fn_bounds) =
                if self.eat_punct(":") { self.bounds()? } else { (Vec::new(), Vec::new()) };
            params.push(GenericParam { name, bounds, fn_bounds, line: pline });
            if !self.eat_punct(",") {
                break;
            }
        }
        self.expect_punct("]")?;
        if params.is_empty() {
            return Err(Error::new(self.file, line, "an empty type parameter list".into()));
        }
        Ok(params)
    }

    /// `A + B`: the traits a type parameter is bounded by, and the `Fn`
    /// bounds among them (`F: Copy + Fn(Word) -> bool`), kept apart.
    fn bounds(&mut self) -> R<(Vec<Path>, Vec<FnBound>)> {
        let mut traits = Vec::new();
        let mut fns = Vec::new();
        loop {
            match self.fn_kind_ahead() {
                Some(kind) => fns.push(self.fn_bound(kind)?),
                None => traits.push(self.path("a trait name")?),
            }
            if !self.eat_punct("+") {
                return Ok((traits, fns));
            }
        }
    }

    /// `Fn`, `FnMut` or `FnOnce` followed by `(`: an `Fn` bound begins.
    fn fn_kind_ahead(&self) -> Option<FnKind> {
        let Some(Tok::Ident(name)) = self.peek() else { return None };
        let kind = match name.as_str() {
            "Fn" => FnKind::Fn,
            "FnMut" => FnKind::FnMut,
            "FnOnce" => FnKind::FnOnce,
            _ => return None,
        };
        matches!(self.peek_at(1), Some(Tok::Punct("("))).then_some(kind)
    }

    /// `Fn(A, inout B) -> R`, at the name.
    fn fn_bound(&mut self, kind: FnKind) -> R<FnBound> {
        let line = self.line();
        self.bump();
        self.expect_punct("(")?;
        let mut params = Vec::new();
        while !self.is_punct(")") {
            let mode = if self.eat_kw("inout") {
                Mode::Inout
            } else if self.eat_kw("sink") {
                Mode::Sink
            } else {
                Mode::Let
            };
            params.push((mode, self.ty(false)?));
            if !self.eat_punct(",") {
                break;
            }
        }
        self.expect_punct(")")?;
        let ret = self.ret()?.map(Box::new);
        Ok(FnBound { kind, params, ret, line })
    }

    /// `where T: A + B, U: C`, if one is here: the trait bounds, and the
    /// `Fn` bounds apart.
    fn where_clause(&mut self) -> R<Wheres> {
        let mut wheres = Wheres::default();
        if !self.eat_kw("where") {
            return Ok(wheres);
        }
        loop {
            let ty = self.ty(false)?;
            self.expect_punct(":")?;
            let (traits, fns) = self.bounds()?;
            if !traits.is_empty() || fns.is_empty() {
                wheres.traits.push((ty.clone(), traits));
            }
            wheres.fns.extend(fns.into_iter().map(|b| (ty.clone(), b)));
            if !self.eat_punct(",") || self.is_punct("{") || self.is_punct(";") {
                break;
            }
        }
        Ok(wheres)
    }

    /// A function's signature, from `fn` to just before its body or `;`.
    fn fn_head(&mut self, in_impl: bool) -> R<FnHead> {
        let line = self.line();
        self.expect_kw("fn")?;
        let name = self.ident()?;
        let params_of = self.generic_params()?;
        let (receiver, params) = self.params(in_impl)?;
        let ret = self.ret()?;
        let returns_from = if ret.is_some() && self.is_kw("from") {
            self.bump();
            Some(if self.eat_kw("self") { "self".to_string() } else { self.ident()? })
        } else {
            None
        };
        let wheres = self.where_clause()?;
        let generics = Generics::new(params_of, wheres);
        Ok(FnHead { name, generics, receiver, params, ret, returns_from, line })
    }

    /// `fn name(params) -> T { body }`, at `fn`.
    fn fn_def(&mut self, public: bool, test: bool, const_: bool, in_impl: bool) -> R<FnDef> {
        let FnHead { name, generics, receiver, params, ret, returns_from, line } =
            self.fn_head(in_impl)?;
        let body = self.block()?;
        Ok(FnDef {
            name,
            public,
            test,
            const_,
            generics,
            receiver,
            params,
            ret,
            returns_from,
            body,
            line,
        })
    }

    /// An `extern fn` after `extern fn`.
    fn extern_fn(&mut self, public: bool, line: usize) -> R<ExternFnDef> {
        let name = self.ident()?;
        if self.is_punct("<") || self.is_punct("[") {
            return self.err("an `extern fn` is not generic: it is written in assembly");
        }
        let (_, params) = self.params(false)?;
        let ret = self.ret()?;
        self.expect_punct(";")?;
        Ok(ExternFnDef { name, public, params, ret, line })
    }

    fn ret(&mut self) -> R<Option<TypeExpr>> {
        if self.eat_punct("->") { Ok(Some(self.ty(false)?)) } else { Ok(None) }
    }

    /// `(` parameters `)`; in an impl the first may be a receiver.
    fn params(&mut self, in_impl: bool) -> R<(Option<Receiver>, Vec<Param>)> {
        self.expect_punct("(")?;
        let mut receiver = None;
        let mut params = Vec::new();
        while !self.is_punct(")") {
            let line = self.line();
            let mode = if self.eat_kw("inout") {
                Mode::Inout
            } else if self.eat_kw("sink") {
                Mode::Sink
            } else {
                Mode::Let
            };
            let mutable = self.eat_kw("mut");
            if mutable && mode != Mode::Sink {
                return self.err("`mut` applies to a `sink` parameter only: write `sink mut name`");
            }
            if self.is_kw("self") {
                if !in_impl {
                    return self.err("`self` is a parameter of a method, inside an `impl`");
                }
                if receiver.is_some() || !params.is_empty() {
                    return self.err("`self` must be the first parameter");
                }
                self.bump();
                receiver = Some(Receiver { id: self.fresh_id(), mode, mutable, line });
            } else {
                let name = self.ident_for("a parameter name")?;
                self.expect_punct(":")?;
                let ty = self.ty(false)?;
                params.push(Param { id: self.fresh_id(), name, mode, mutable, ty, line });
            }
            if !self.eat_punct(",") {
                break;
            }
        }
        self.expect_punct(")")?;
        Ok((receiver, params))
    }

    fn fields(&mut self) -> R<Vec<FieldDef>> {
        self.expect_punct("{")?;
        let mut fields = Vec::new();
        while !self.is_punct("}") {
            let line = self.line();
            let public = self.eat_kw("pub");
            let name = self.ident_for("a field name")?;
            self.expect_punct(":")?;
            let ty = self.ty(false)?;
            fields.push(FieldDef { name, public, ty, line });
            if !self.eat_punct(",") {
                break;
            }
        }
        self.expect_punct("}")?;
        Ok(fields)
    }

    /// A type's parameters and `where` clause, after its name.
    fn type_generics(&mut self) -> R<Generics> {
        let params = self.generic_params()?;
        Ok(Generics::new(params, self.where_clause()?))
    }

    fn struct_def(&mut self, public: bool, attrs: Vec<Attr>, line: usize) -> R<StructDef> {
        self.bump();
        let name = self.ident()?;
        let generics = self.type_generics()?;
        if self.is_punct(";") || self.is_punct("(") {
            return self.err("a struct has its fields in braces: `struct Name { field: T }`");
        }
        let fields = self.fields()?;
        Ok(StructDef { name, public, attrs, generics, fields, line })
    }

    fn enum_def(&mut self, public: bool, attrs: Vec<Attr>, line: usize) -> R<EnumDef> {
        self.bump();
        let name = self.ident()?;
        let generics = self.type_generics()?;
        self.expect_punct("{")?;
        let mut variants = Vec::new();
        while !self.is_punct("}") {
            let vline = self.line();
            let vname = self.ident_for("a variant name")?;
            let kind = if self.is_punct("(") {
                self.bump();
                let mut tys = Vec::new();
                while !self.is_punct(")") {
                    tys.push(self.ty(false)?);
                    if !self.eat_punct(",") {
                        break;
                    }
                }
                self.expect_punct(")")?;
                VariantKind::Tuple(tys)
            } else if self.is_punct("{") {
                VariantKind::Struct(self.fields()?)
            } else {
                VariantKind::Unit
            };
            variants.push(Variant { name: vname, kind, line: vline });
            if !self.eat_punct(",") {
                break;
            }
        }
        self.expect_punct("}")?;
        Ok(EnumDef { name, public, attrs, generics, variants, line })
    }

    fn const_def(&mut self, public: bool, line: usize) -> R<ConstDef> {
        self.bump();
        let name = self.ident()?;
        self.expect_punct(":")?;
        let ty = self.ty(false)?;
        self.expect_punct("=")?;
        let value = self.expr()?;
        self.expect_punct(";")?;
        Ok(ConstDef { name, public, ty, value, line })
    }

    fn static_def(&mut self, public: bool, line: usize) -> R<StaticDef> {
        self.bump();
        let mutable = self.eat_kw("mut");
        let name = self.ident()?;
        self.expect_punct(":")?;
        let ty = self.ty(false)?;
        self.expect_punct("=")?;
        let init = Some(self.expr()?);
        self.expect_punct(";")?;
        Ok(StaticDef { name, public, mutable, ty, init, line })
    }

    /// An `extern static` after `extern`: a name and a type, written to
    /// and read like a `static mut` but defined by the host (section 28).
    fn extern_static(&mut self, public: bool, line: usize) -> R<StaticDef> {
        self.bump();
        let name = self.ident()?;
        self.expect_punct(":")?;
        let ty = self.ty(false)?;
        if self.is_punct("=") {
            return self.err("an `extern static` has no initialiser: the host defines its data");
        }
        self.expect_punct(";")?;
        Ok(StaticDef { name, public, mutable: true, ty, init: None, line })
    }

    fn path(&mut self, what: &str) -> R<Vec<String>> {
        let mut path = vec![self.ident_for(what)?];
        while self.eat_punct("::") {
            if self.is_punct("<") {
                return self.err(ANGLE);
            }
            path.push(self.ident()?);
        }
        Ok(path)
    }

    /// `impl ..`, at `impl` (after `unsafe` for an `unsafe impl`).
    fn impl_def(&mut self, line: usize, unsafe_: bool) -> R<ImplDef> {
        self.bump();
        let params = self.generic_params()?;
        let first = self.ty(false)?;
        let (trait_, self_ty) = if self.is_kw("for") {
            self.bump();
            let TypeKind::Path(trait_path) = first.kind else {
                return Err(Error::new(
                    self.file,
                    first.line,
                    "a trait is named by its path, without type arguments".into(),
                ));
            };
            (Some(trait_path), self.ty(false)?)
        } else {
            (None, first)
        };
        let generics = Generics::new(params, self.where_clause()?);
        // A slice's methods are the prelude's, which the resolver says.
        let named = matches!(self_ty.kind, TypeKind::Path(_) | TypeKind::Generic(..));
        if trait_.is_none() && !named && !matches!(self_ty.kind, TypeKind::Slice(_)) {
            return Err(Error::new(self.file, line, "an `impl` is for a struct or an enum".into()));
        }
        self.expect_punct("{")?;
        let mut methods = Vec::new();
        let mut assoc_types = Vec::new();
        while !self.is_punct("}") {
            if self.is_punct("#") {
                return self
                    .err("attributes on methods are not supported; `#[test]` marks a function");
            }
            if self.is_kw("type") {
                let tline = self.line();
                self.bump();
                let name = self.ident_for("an associated type name")?;
                self.expect_punct("=")?;
                let ty = self.ty(false)?;
                self.expect_punct(";")?;
                assoc_types.push(AssocTypeDef { name, ty, line: tline });
                continue;
            }
            let public = self.eat_kw("pub");
            let const_ = self.const_fn();
            if !self.is_kw("fn") {
                return Err(self.unexpected("`fn`"));
            }
            methods.push(self.fn_def(public, false, const_, true)?);
        }
        if unsafe_ && (!methods.is_empty() || !assoc_types.is_empty()) {
            return self.err("an `unsafe impl` has no body: it only says the type is safe");
        }
        self.expect_punct("}")?;
        Ok(ImplDef { generics, trait_, self_ty, unsafe_, assoc_types, methods, line })
    }

    /// `trait Name { items }`, at `trait`.
    fn trait_def(&mut self, public: bool, line: usize) -> R<TraitDef> {
        self.bump();
        let name = self.ident()?;
        if self.is_punct("<") || self.is_punct("[") {
            return self.err("a trait has no type parameters: use an associated type, `type Key;`");
        }
        self.expect_punct("{")?;
        let mut items = Vec::new();
        while !self.is_punct("}") {
            if self.is_punct("#") {
                return self.err("attributes on trait items are not supported");
            }
            if self.is_kw("pub") {
                return self.err("a trait's items are as public as the trait: leave out `pub`");
            }
            if self.is_kw("type") {
                let tline = self.line();
                self.bump();
                let name = self.ident_for("an associated type name")?;
                self.expect_punct(";")?;
                items.push(TraitItem::Type { name, line: tline });
                continue;
            }
            if !self.is_kw("fn") {
                return Err(self.unexpected("`fn` or `type`"));
            }
            let FnHead { name, generics, receiver, params, ret, returns_from, line } =
                self.fn_head(true)?;
            let body = if self.eat_punct(";") { None } else { Some(self.block()?) };
            items.push(TraitItem::Fn(Box::new(TraitFn {
                name,
                generics,
                receiver,
                params,
                ret,
                returns_from,
                body,
                line,
            })));
        }
        self.expect_punct("}")?;
        Ok(TraitDef { name, public, items, line })
    }

    /// A type; `in_cast` leaves a following `<` alone, since `x as T < y`
    /// compares.
    fn ty(&mut self, in_cast: bool) -> R<TypeExpr> {
        self.deeper(|p| p.ty_inner(in_cast))
    }

    fn ty_inner(&mut self, in_cast: bool) -> R<TypeExpr> {
        let line = self.line();
        if self.fn_kind_ahead().is_some() {
            return self.err(
                "`Fn`, `FnMut` and `FnOnce` are bounds, not types: write a type parameter \
                 with a bound, `F: Fn(..)`, and take an `F`",
            );
        }
        let kind = match self.peek() {
            Some(Tok::Keyword("fn")) => return self.err(not_yet("a function pointer", NO_STAGE)),
            Some(Tok::Punct("(")) => {
                self.bump();
                if self.eat_punct(")") {
                    TypeKind::Unit
                } else {
                    let elems = self.tuple_elems(Self::ty_elem, "a tuple type")?;
                    TypeKind::Tuple(elems)
                }
            }
            Some(Tok::Punct("[")) => {
                self.bump();
                let elem = Box::new(self.ty(false)?);
                if self.eat_punct(";") {
                    let len = self.nested(false, |p| p.expr())?;
                    self.expect_punct("]")?;
                    TypeKind::Array(elem, Box::new(len))
                } else {
                    self.expect_punct("]")?;
                    TypeKind::Slice(elem)
                }
            }
            Some(Tok::Punct("*")) => {
                self.bump();
                let mutable = if self.eat_kw("mut") {
                    true
                } else if self.eat_kw("const") {
                    false
                } else {
                    return Err(self.unexpected("`const` or `mut`"));
                };
                TypeKind::Ptr { mutable, to: Box::new(self.ty(false)?) }
            }
            Some(Tok::Punct("&" | "&&")) => {
                return self.err(
                    "there are no reference types: a borrow is a parameter mode (`inout`, `sink`)",
                );
            }
            _ => {
                let path = self.path("a type")?;
                if in_cast {
                    TypeKind::Path(path)
                } else if self.is_punct("[") {
                    TypeKind::Generic(path, self.type_args()?)
                } else if self.is_punct("<") {
                    return self.err(ANGLE);
                } else {
                    TypeKind::Path(path)
                }
            }
        };
        let height = match &kind {
            TypeKind::Generic(_, args) | TypeKind::Tuple(args) => {
                1 + args.iter().map(|a| self.th(a)).max().unwrap_or(0)
            }
            TypeKind::Array(elem, len) => 1 + self.th(elem).max(self.h(len)),
            TypeKind::Slice(elem) => 1 + self.th(elem),
            TypeKind::Ptr { to, .. } => 1 + self.th(to),
            TypeKind::Unit | TypeKind::Path(_) => 0,
        };
        if height > MAX_EXPR_HEIGHT {
            return Err(Error::new(self.file, line, "expression nested too deeply".into()));
        }
        let id = self.fresh_id();
        let at = self.slot(id);
        self.heights[at] = height;
        Ok(TypeExpr { id, kind, line })
    }

    fn ty_elem(&mut self) -> R<TypeExpr> {
        self.ty(false)
    }

    /// The rest of a tuple after its `(`: `a, b, c)`, up to and with the
    /// `)`. A tuple has two or more elements (section 16), so `(a)` and
    /// `(a,)` are refused; for an expression, the caller handles `(a)`
    /// itself.
    fn tuple_elems<T>(&mut self, mut elem: impl FnMut(&mut Self) -> R<T>, what: &str) -> R<Vec<T>> {
        let mut elems = vec![elem(self)?];
        if !self.is_punct(",") {
            return self.err(format!("{what} has two or more elements: write `(a, b)`"));
        }
        while self.eat_punct(",") {
            if self.is_punct(")") {
                break;
            }
            elems.push(elem(self)?);
        }
        self.expect_punct(")")?;
        if elems.len() < 2 {
            return self.err(format!("{what} has two or more elements: `(a,)` is not one"));
        }
        Ok(elems)
    }

    /// `[A, B]`, the type arguments after a name (section 13).
    fn type_args(&mut self) -> R<Vec<TypeExpr>> {
        self.expect_punct("[")?;
        let mut args = Vec::new();
        while !self.is_punct("]") {
            args.push(self.ty(false)?);
            if !self.eat_punct(",") {
                break;
            }
        }
        if args.is_empty() {
            return self.err("an empty list of type arguments");
        }
        self.expect_punct("]")?;
        Ok(args)
    }

    fn block(&mut self) -> R<Block> {
        self.deeper(Self::block_inner)
    }

    fn block_inner(&mut self) -> R<Block> {
        let line = self.line();
        self.expect_punct("{")?;
        self.nested(false, |p| {
            let mut stmts = Vec::new();
            let mut tail = None;
            while !p.is_punct("}") {
                if p.eat_punct(";") {
                    continue;
                }
                if p.is_kw("let") {
                    stmts.push(p.let_stmt()?);
                    continue;
                }
                let expr = if p.block_like_ahead() { p.block_like()? } else { p.expr()? };
                if p.eat_punct(";") {
                    stmts.push(Stmt::Expr { expr, semi: true });
                } else if p.is_punct("}") {
                    tail = Some(Box::new(expr));
                } else if is_block_like(&expr) {
                    stmts.push(Stmt::Expr { expr, semi: false });
                } else {
                    return Err(p.unexpected("`;` or `}`"));
                }
            }
            p.expect_punct("}")?;
            Ok(Block { id: p.fresh_id(), stmts, tail, line })
        })
    }

    fn let_stmt(&mut self) -> R<Stmt> {
        let line = self.line();
        self.bump();
        if self.let_pattern_ahead() {
            let pat = self.pattern()?;
            let ty = if self.eat_punct(":") { Some(self.ty(false)?) } else { None };
            self.expect_punct("=")?;
            let init = self.expr()?;
            let otherwise =
                if self.is_kw("else") { Some(Box::new(self.let_else()?)) } else { None };
            self.expect_punct(";")?;
            return Ok(Stmt::LetPat { pat, ty, init, otherwise, line });
        }
        let mutable = self.eat_kw("mut");
        if mutable && self.let_pattern_ahead() {
            return self.err(no_mut());
        }
        let name = self.ident()?;
        let ty = if self.eat_punct(":") { Some(self.ty(false)?) } else { None };
        let init = if self.eat_punct("=") { Some(self.expr()?) } else { None };
        // Only an `else` tells that the lone name was a pattern: `let None
        // = e else ..` looks for a value where `let none = e;` names one.
        if self.is_kw("else")
            && let Some(init) = init
        {
            if mutable {
                return Err(Error::new(self.file, line, no_mut()));
            }
            let kind = if name == "_" { PatKind::Wild } else { PatKind::Bind(name) };
            let pat = Pattern { id: self.fresh_id(), kind, line };
            let otherwise = Some(Box::new(self.let_else()?));
            self.expect_punct(";")?;
            return Ok(Stmt::LetPat { pat, ty, init, otherwise, line });
        }
        self.expect_punct(";")?;
        Ok(Stmt::Let { id: self.fresh_id(), name, mutable, ty, init, line })
    }

    /// Whether what follows `let` is a pattern and not a lone name, which
    /// one token more than the name tells.
    fn let_pattern_ahead(&self) -> bool {
        match self.peek() {
            Some(Tok::Punct("(" | "-") | Tok::Int(_) | Tok::Char(_)) => true,
            Some(Tok::Keyword("true" | "false")) => true,
            Some(Tok::Ident(_)) => {
                matches!(self.peek_at(1), Some(Tok::Punct("(" | "{" | "::" | "|")))
            }
            _ => false,
        }
    }

    /// The `else` block of a `let`, at `else`.
    fn let_else(&mut self) -> R<Expr> {
        // As in Rust, so that nobody has to work out whose `else` it is in
        // `let P = if a { .. } else { .. } else { .. };`.
        if matches!(self.toks[self.pos - 1].tok, Tok::Punct("}")) {
            return self.err(
                "a value that ends in `}` goes in parentheses before `else`: `let P = (..) else { .. };`",
            );
        }
        self.bump();
        if !self.is_punct("{") {
            return Err(self.unexpected("`{`"));
        }
        self.block_like()
    }

    /// At a token that begins an `if`, loop, `match` or block, which as
    /// a statement ends at its closing brace.
    fn block_like_ahead(&self) -> bool {
        matches!(
            self.peek(),
            Some(Tok::Punct("{"))
                | Some(Tok::Keyword("if" | "match" | "while" | "loop" | "for" | "unsafe"))
        )
    }

    fn block_like(&mut self) -> R<Expr> {
        self.deeper(Self::block_like_inner)
    }

    fn block_like_inner(&mut self) -> R<Expr> {
        let line = self.line();
        let kind = match self.peek() {
            Some(Tok::Punct("{")) => ExprKind::Block(self.block()?),
            Some(Tok::Keyword("unsafe")) => {
                self.bump();
                ExprKind::Unsafe(self.block()?)
            }
            Some(Tok::Keyword("if")) => return self.if_expr(),
            Some(Tok::Keyword("while")) if self.is_kw_at(1, "let") => {
                self.bump();
                self.bump();
                let pat = self.pattern()?;
                self.expect_punct("=")?;
                let scrutinee = Box::new(self.nested(true, |p| p.expr())?);
                ExprKind::WhileLet { pat, scrutinee, body: self.block()? }
            }
            Some(Tok::Keyword("while")) => {
                self.bump();
                let cond = Box::new(self.nested(true, |p| p.expr())?);
                ExprKind::While { cond, body: self.block()? }
            }
            Some(Tok::Keyword("loop")) => {
                self.bump();
                ExprKind::Loop { body: self.block()? }
            }
            Some(Tok::Keyword("for")) => {
                self.bump();
                let mode = if self.eat_kw("inout") { Mode::Inout } else { Mode::Let };
                let var = self.ident_for("a loop variable")?;
                let var_id = self.fresh_id();
                self.expect_kw("in")?;
                let iter = Box::new(self.nested(true, |p| p.expr())?);
                ExprKind::For { mode, var, var_id, iter, body: self.block()? }
            }
            Some(Tok::Keyword("match")) => {
                self.bump();
                let scrutinee = Box::new(self.nested(true, |p| p.expr())?);
                ExprKind::Match { scrutinee, arms: self.arms()? }
            }
            _ => return Err(self.unexpected("an expression")),
        };
        self.expr_node(kind, line)
    }

    /// An `if` with its `else if` links, kept as a list. An `if let`
    /// anywhere in the chain ends the list: it is an expression of its
    /// own, in the `else` block of what came before.
    fn if_expr(&mut self) -> R<Expr> {
        if self.is_kw_at(1, "let") {
            return self.if_let_expr();
        }
        let first = self.line();
        let mut links = Vec::new();
        let mut otherwise = None;
        loop {
            let line = self.line();
            self.bump();
            let cond = self.nested(true, |p| p.expr())?;
            let then = self.block()?;
            links.push(IfLink { cond, then, line });
            if !self.eat_kw("else") {
                break;
            }
            if self.is_kw("if") && self.is_kw_at(1, "let") {
                otherwise = Some(self.else_if()?);
                break;
            }
            if !self.is_kw("if") {
                otherwise = Some(self.block()?);
                break;
            }
        }
        self.expr_node(ExprKind::If { links, otherwise }, first)
    }

    /// `if let P = e { } else { }`, at `if`.
    fn if_let_expr(&mut self) -> R<Expr> {
        let line = self.line();
        self.bump();
        self.bump();
        let pat = self.pattern()?;
        self.expect_punct("=")?;
        let scrutinee = Box::new(self.nested(true, |p| p.expr())?);
        let then = self.block()?;
        let otherwise = if !self.eat_kw("else") {
            None
        } else if self.is_kw("if") {
            Some(self.else_if()?)
        } else {
            Some(self.block()?)
        };
        self.expr_node(ExprKind::IfLet { pat, scrutinee, then, otherwise }, line)
    }

    /// An `else if ..` after an `if let`, or an `else if let ..`, as the
    /// `else` block that holds the `if`.
    fn else_if(&mut self) -> R<Block> {
        let line = self.line();
        let inner = self.deeper(Self::if_expr)?;
        let id = self.fresh_id();
        Ok(Block { id, stmts: Vec::new(), tail: Some(Box::new(inner)), line })
    }

    fn arms(&mut self) -> R<Vec<Arm>> {
        self.expect_punct("{")?;
        self.nested(false, |p| {
            let mut arms = Vec::new();
            while !p.is_punct("}") {
                let line = p.line();
                let pat = p.pattern()?;
                let guard = if p.eat_kw("if") {
                    // Its names would take what they match, and a guard
                    // takes nothing (section 5).
                    if p.is_kw("let") {
                        return p.err("`if let` is no guard: match inside the arm");
                    }
                    Some(p.expr()?)
                } else {
                    None
                };
                p.expect_punct("=>")?;
                // As a statement ends at its closing brace, so does a
                // block-like arm, and the next pattern may begin with `-`.
                let body = if p.block_like_ahead() { p.block_like()? } else { p.expr()? };
                let block_like = is_block_like(&body);
                arms.push(Arm { pat, guard, body, line });
                if p.eat_punct(",") || p.is_punct("}") || block_like {
                    continue;
                }
                return Err(p.unexpected("`,` or `}`"));
            }
            p.expect_punct("}")?;
            Ok(arms)
        })
    }

    fn pattern(&mut self) -> R<Pattern> {
        self.deeper(Self::pattern_inner)
    }

    fn pattern_inner(&mut self) -> R<Pattern> {
        let line = self.line();
        let first = self.pattern_atom()?;
        if !self.is_punct("|") {
            return Ok(first);
        }
        let mut alts = vec![first];
        while self.eat_punct("|") {
            alts.push(self.pattern_atom()?);
        }
        Ok(Pattern { id: self.fresh_id(), kind: PatKind::Or(alts), line })
    }

    /// A literal pattern's value: an integer or a character, signed.
    fn pat_literal(&mut self) -> R<i128> {
        let neg = self.eat_punct("-");
        let v = match self.peek() {
            Some(Tok::Int(n)) => *n,
            Some(Tok::Char(c)) => i128::from(*c),
            _ => return Err(self.unexpected("a number or character")),
        };
        self.bump();
        Ok(if neg { -v } else { v })
    }

    fn pattern_atom(&mut self) -> R<Pattern> {
        let line = self.line();
        let kind = match self.peek() {
            Some(Tok::Keyword("mut")) => return self.err(no_mut()),
            Some(Tok::Punct("(")) => {
                self.bump();
                let mut pats = Vec::new();
                let mut rest = false;
                while !self.is_punct(")") {
                    if self.eat_punct("..") {
                        rest = true;
                        break;
                    }
                    pats.push(self.pattern()?);
                    if !self.eat_punct(",") {
                        break;
                    }
                }
                self.expect_punct(")")?;
                if pats.len() + usize::from(rest) < 2 {
                    return Err(Error::new(
                        self.file,
                        line,
                        "a tuple pattern has two or more elements: `(a, b)`, or `(a, ..)`".into(),
                    ));
                }
                PatKind::Elems { pats, rest }
            }
            Some(Tok::Int(_) | Tok::Char(_) | Tok::Punct("-")) => {
                let lo = self.pat_literal()?;
                if self.eat_punct("..") {
                    if !self.eat_punct("=") {
                        return self.err("a range pattern is inclusive: write `a..=b`");
                    }
                    PatKind::Range { lo, hi: self.pat_literal()? }
                } else {
                    PatKind::Int(lo)
                }
            }
            Some(Tok::Keyword("true")) => {
                self.bump();
                PatKind::Bool(true)
            }
            Some(Tok::Keyword("false")) => {
                self.bump();
                PatKind::Bool(false)
            }
            Some(Tok::Ident(_)) => {
                let path = self.path("a pattern")?;
                if self.eat_punct("(") {
                    let mut pats = Vec::new();
                    let mut rest = false;
                    while !self.is_punct(")") {
                        if self.eat_punct("..") {
                            rest = true;
                            break;
                        }
                        pats.push(self.pattern()?);
                        if !self.eat_punct(",") {
                            break;
                        }
                    }
                    self.expect_punct(")")?;
                    PatKind::Tuple { path, pats, rest }
                } else if self.eat_punct("{") {
                    let mut fields = Vec::new();
                    let mut rest = false;
                    while !self.is_punct("}") {
                        if self.eat_punct("..") {
                            rest = true;
                            break;
                        }
                        let fline = self.line();
                        if self.is_kw("mut") {
                            return self.err(no_mut());
                        }
                        let name = self.ident_for("a field name")?;
                        let pat = if self.eat_punct(":") {
                            self.pattern()?
                        } else {
                            Pattern {
                                id: self.fresh_id(),
                                kind: PatKind::Bind(name.clone()),
                                line: fline,
                            }
                        };
                        fields.push(FieldPat { name, pat, line: fline });
                        if !self.eat_punct(",") {
                            break;
                        }
                    }
                    self.expect_punct("}")?;
                    PatKind::Struct { path, fields, rest }
                } else if path.len() > 1 {
                    PatKind::Path(path)
                } else if path[0] == "_" {
                    PatKind::Wild
                } else {
                    PatKind::Bind(path.into_iter().next().unwrap())
                }
            }
            _ => return Err(self.unexpected("a pattern")),
        };
        Ok(Pattern { id: self.fresh_id(), kind, line })
    }

    /// An expression, assignments included (the loosest level).
    fn expr(&mut self) -> R<Expr> {
        self.deeper(Self::expr_inner)
    }

    fn expr_inner(&mut self) -> R<Expr> {
        let lhs = self.range()?;
        let Some(Tok::Punct(p)) = self.peek() else { return Ok(lhs) };
        let op = match *p {
            "=" => None,
            "+=" => Some(BinOp::Add),
            "-=" => Some(BinOp::Sub),
            "*=" => Some(BinOp::Mul),
            "/=" => Some(BinOp::Div),
            "%=" => Some(BinOp::Rem),
            "<<=" => Some(BinOp::Shl),
            ">>=" => Some(BinOp::Shr),
            "&=" => Some(BinOp::Tmin),
            "|=" => Some(BinOp::Tmax),
            _ => return Ok(lhs),
        };
        let line = self.line();
        self.bump();
        let value = self.range()?;
        if self.at_assign_op() {
            return self.err("assignments do not chain; write them as separate statements");
        }
        self.expr_node(ExprKind::Assign { op, target: Box::new(lhs), value: Box::new(value) }, line)
    }

    fn at_assign_op(&self) -> bool {
        matches!(
            self.peek(),
            Some(Tok::Punct("=" | "+=" | "-=" | "*=" | "/=" | "%=" | "<<=" | ">>=" | "&=" | "|="))
        )
    }

    /// Whether the next token can begin an expression, which decides if
    /// `a..` and `return` have an operand.
    fn expr_ahead(&self) -> bool {
        match self.peek() {
            Some(Tok::Ident(_) | Tok::Int(_) | Tok::Float(_) | Tok::Str(_) | Tok::Char(_)) => true,
            Some(Tok::Keyword(k)) => matches!(
                *k,
                "true"
                    | "false"
                    | "self"
                    | "if"
                    | "match"
                    | "unsafe"
                    | "loop"
                    | "while"
                    | "for"
                    | "return"
                    | "break"
                    | "continue"
            ),
            Some(Tok::Punct(p)) => matches!(*p, "(" | "[" | "-" | "!" | "*" | "&" | ".."),
            None => false,
        }
    }

    fn range(&mut self) -> R<Expr> {
        let line = self.line();
        let lo = if self.is_punct("..") { None } else { Some(Box::new(self.or()?)) };
        if !self.is_punct("..") {
            return Ok(*lo.expect("an operand when no range starts here"));
        }
        self.bump();
        if self.is_punct("=") && self.peek_at(1).is_some_and(|t| !matches!(t, Tok::Punct("="))) {
            return self.err("an inclusive range is for patterns; write `a..b` here");
        }
        let hi = if self.expr_ahead() && !self.is_punct("..") {
            Some(Box::new(self.or()?))
        } else {
            None
        };
        if self.is_punct("..") {
            return self.err("ranges do not chain");
        }
        self.expr_node(ExprKind::Range { lo, hi }, line)
    }

    fn binary(&mut self, op: BinOp, lhs: Expr, rhs: Expr, line: usize) -> R<Expr> {
        self.expr_node(ExprKind::Binary { op, lhs: Box::new(lhs), rhs: Box::new(rhs) }, line)
    }

    fn or(&mut self) -> R<Expr> {
        let mut lhs = self.and()?;
        while self.is_punct("||") {
            let line = self.line();
            self.bump();
            let rhs = self.and()?;
            lhs = self.binary(BinOp::LogOr, lhs, rhs, line)?;
        }
        Ok(lhs)
    }

    fn and(&mut self) -> R<Expr> {
        let mut lhs = self.comparison()?;
        while self.is_punct("&&") {
            let line = self.line();
            self.bump();
            let rhs = self.comparison()?;
            lhs = self.binary(BinOp::LogAnd, lhs, rhs, line)?;
        }
        Ok(lhs)
    }

    fn cmp_op(&self) -> Option<BinOp> {
        match self.peek() {
            Some(Tok::Punct("==")) => Some(BinOp::Eq),
            Some(Tok::Punct("!=")) => Some(BinOp::Ne),
            Some(Tok::Punct("<")) => Some(BinOp::Lt),
            Some(Tok::Punct("<=")) => Some(BinOp::Le),
            Some(Tok::Punct(">")) => Some(BinOp::Gt),
            Some(Tok::Punct(">=")) => Some(BinOp::Ge),
            _ => None,
        }
    }

    /// `== != < <= > >=`: one level, and they do not chain.
    fn comparison(&mut self) -> R<Expr> {
        let lhs = self.three_way()?;
        let Some(op) = self.cmp_op() else { return Ok(lhs) };
        let line = self.line();
        self.bump();
        let rhs = self.three_way()?;
        if self.cmp_op().is_some() {
            return self.err("comparisons do not chain; add parentheses");
        }
        self.binary(op, lhs, rhs, line)
    }

    /// `<=>` binds tighter than the comparisons, as in trice.md, and is
    /// a comparison too, so it does not chain.
    fn three_way(&mut self) -> R<Expr> {
        let lhs = self.arith(0)?;
        if !self.is_punct("<=>") {
            return Ok(lhs);
        }
        let line = self.line();
        self.bump();
        let rhs = self.arith(0)?;
        if self.is_punct("<=>") {
            return self.err("comparisons do not chain; add parentheses");
        }
        self.binary(BinOp::Cmp, lhs, rhs, line)
    }

    /// The left-associative levels below `<=>`, loosest first: `|`,
    /// `&`, shifts, `+ -`, `* / %`.
    fn arith(&mut self, level: usize) -> R<Expr> {
        const LEVELS: [&[(&str, BinOp)]; 5] = [
            &[("|", BinOp::Tmax)],
            &[("&", BinOp::Tmin)],
            &[("<<", BinOp::Shl), (">>", BinOp::Shr)],
            &[("+", BinOp::Add), ("-", BinOp::Sub)],
            &[("*", BinOp::Mul), ("/", BinOp::Div), ("%", BinOp::Rem)],
        ];
        if level == LEVELS.len() {
            return self.cast();
        }
        let mut lhs = self.arith(level + 1)?;
        loop {
            let Some(Tok::Punct(p)) = self.peek() else { return Ok(lhs) };
            let Some((_, op)) = LEVELS[level].iter().find(|(s, _)| s == p) else {
                return Ok(lhs);
            };
            let line = self.line();
            self.bump();
            let rhs = self.arith(level + 1)?;
            lhs = self.binary(*op, lhs, rhs, line)?;
        }
    }

    fn cast(&mut self) -> R<Expr> {
        let mut e = self.unary()?;
        while self.is_kw("as") {
            let line = self.line();
            self.bump();
            let ty = self.ty(true)?;
            e = self.expr_node(ExprKind::Cast { expr: Box::new(e), ty }, line)?;
        }
        Ok(e)
    }

    fn unary(&mut self) -> R<Expr> {
        self.deeper(Self::unary_inner)
    }

    fn unary_inner(&mut self) -> R<Expr> {
        let line = self.line();
        let op = match self.peek() {
            Some(Tok::Punct("-")) => UnOp::Neg,
            Some(Tok::Punct("!")) => UnOp::Not,
            Some(Tok::Punct("*")) => UnOp::Deref,
            Some(Tok::Keyword("inout")) => {
                return self.err("`inout` marks only a call argument: `f(inout x)`");
            }
            Some(Tok::Punct("&" | "&&")) => {
                // Not a later feature: a borrow is a parameter mode, and
                // an address is a builtin's (tryst.md 12.1 and 22).
                return self.err(if self.is_kw_at(1, "mut") {
                    "`&mut x` is not Tryst: an `inout` argument is written `inout x`, \
                     and `builtin::addr_mut(x)` takes an address, in `unsafe`"
                } else {
                    "`&x` is not Tryst: a parameter borrows its argument (section 7), \
                     and `builtin::addr(x)` takes an address, in `unsafe`"
                });
            }
            _ => return self.postfix(),
        };
        self.bump();
        let expr = Box::new(self.unary()?);
        self.expr_node(ExprKind::Unary { op, expr }, line)
    }

    fn is_kw_at(&self, n: usize, k: &str) -> bool {
        matches!(self.peek_at(n), Some(Tok::Keyword(q)) if *q == k)
    }

    fn postfix(&mut self) -> R<Expr> {
        let mut e = self.primary()?;
        loop {
            let line = self.line();
            if self.is_punct("(") {
                let args = self.args()?;
                e = self.expr_node(ExprKind::Call { callee: Box::new(e), args }, line)?;
            } else if self.is_punct("[") {
                self.bump();
                let index = self.nested(false, |p| p.expr())?;
                self.expect_punct("]")?;
                e = self.expr_node(
                    ExprKind::Index { expr: Box::new(e), index: Box::new(index) },
                    line,
                )?;
            } else if self.is_punct("?") {
                self.bump();
                e = self.expr_node(ExprKind::Try(Box::new(e)), line)?;
            } else if self.is_punct(".") && matches!(self.peek_at(1), Some(Tok::Int(_))) {
                self.bump();
                let Some(Tok::Int(n)) = self.peek() else { unreachable!("an integer, checked") };
                let Ok(index) = u32::try_from(*n) else {
                    return self.err("a tuple has fewer elements than that");
                };
                self.bump();
                e = self.expr_node(ExprKind::TupleField { expr: Box::new(e), index }, line)?;
            } else if self.is_punct(".") {
                self.bump();
                let name = self.ident_for("a field or method name")?;
                if self.is_punct("(") {
                    let args = self.args()?;
                    e = self
                        .expr_node(ExprKind::MethodCall { recv: Box::new(e), name, args }, line)?;
                } else {
                    e = self.expr_node(ExprKind::Field { expr: Box::new(e), name }, line)?;
                }
            } else {
                return Ok(e);
            }
        }
    }

    /// `(` arguments `)`; `inout place` marks an `inout` argument.
    fn args(&mut self) -> R<Vec<Arg>> {
        self.expect_punct("(")?;
        self.nested(false, |p| {
            let mut args = Vec::new();
            while !p.is_punct(")") {
                let inout = p.eat_kw("inout");
                args.push(Arg { inout, expr: p.expr()? });
                if !p.eat_punct(",") {
                    break;
                }
            }
            p.expect_punct(")")?;
            Ok(args)
        })
    }

    fn primary(&mut self) -> R<Expr> {
        let line = self.line();
        let kind = match self.peek() {
            Some(Tok::Int(n)) => {
                self.bump();
                ExprKind::Int(*n)
            }
            Some(Tok::Float(s)) => {
                self.bump();
                ExprKind::Float(s.clone())
            }
            Some(Tok::Str(s)) => {
                self.bump();
                ExprKind::Str(s.clone())
            }
            Some(Tok::Char(c)) => {
                self.bump();
                ExprKind::Char(*c)
            }
            Some(Tok::Keyword("true")) => {
                self.bump();
                ExprKind::Bool(true)
            }
            Some(Tok::Keyword("false")) => {
                self.bump();
                ExprKind::Bool(false)
            }
            Some(Tok::Keyword("self")) => {
                self.bump();
                ExprKind::Path(vec!["self".into()])
            }
            Some(Tok::Ident(_)) => {
                if let Some(refusal) = self.macro_ahead() {
                    return self.err(refusal);
                }
                let (path, args) = self.expr_path()?;
                if self.is_punct("{") && self.struct_lit_ahead()? {
                    if !args.is_empty() {
                        return self.err(
                            "a struct literal's type arguments are inferred from its fields: \
                             write `S { .. }`",
                        );
                    }
                    ExprKind::StructLit { path, fields: self.field_inits()? }
                } else if args.is_empty() {
                    ExprKind::Path(path)
                } else {
                    ExprKind::GenericPath { path, args }
                }
            }
            Some(Tok::Punct("(")) => {
                self.bump();
                if self.eat_punct(")") {
                    ExprKind::Unit
                } else {
                    let first = self.nested(false, |p| p.expr())?;
                    if !self.is_punct(",") {
                        self.expect_punct(")")?;
                        return Ok(first);
                    }
                    let mut rest = self.nested(false, |p| p.tuple_rest(first))?;
                    ExprKind::Tuple(std::mem::take(&mut rest))
                }
            }
            Some(Tok::Punct("[")) => {
                self.bump();
                self.nested(false, |p| p.array())?
            }
            Some(Tok::Punct("|" | "||")) => {
                return self.err(
                    "a closure is written `fn(x) expr` or `fn(x) { .. }`: `|` is the tritwise union",
                );
            }
            Some(Tok::Keyword("fn")) => self.closure()?,
            _ if self.block_like_ahead() => return self.block_like(),
            Some(Tok::Keyword("return")) => {
                self.bump();
                let value = if self.expr_ahead() || self.is_punct("{") {
                    Some(Box::new(self.expr()?))
                } else {
                    None
                };
                ExprKind::Return(value)
            }
            Some(Tok::Keyword("break")) => {
                self.bump();
                ExprKind::Break
            }
            Some(Tok::Keyword("continue")) => {
                self.bump();
                ExprKind::Continue
            }
            _ => return Err(self.unexpected("an expression")),
        };
        self.expr_node(kind, line)
    }

    /// `fn(a, inout b: Word) expr` or `fn(a) { .. }`, at `fn` (section
    /// 24). A mode and a type are optional: the bound the closure meets
    /// gives what is left out.
    fn closure(&mut self) -> R<ExprKind> {
        self.bump();
        // A name after `fn` is an item, which a block does not hold.
        if matches!(self.peek(), Some(Tok::Ident(_))) {
            return self.err("a `fn` item is not allowed inside a block: put it at module level");
        }
        self.expect_punct("(")?;
        let mut params = Vec::new();
        while !self.is_punct(")") {
            let line = self.line();
            let mode = if self.eat_kw("inout") {
                Some(Mode::Inout)
            } else if self.eat_kw("sink") {
                Some(Mode::Sink)
            } else {
                None
            };
            let mutable = self.eat_kw("mut");
            if mutable && mode != Some(Mode::Sink) {
                return self.err("`mut` applies to a `sink` parameter only: write `sink mut name`");
            }
            let name = self.ident_for("a parameter name")?;
            let ty = if self.eat_punct(":") { Some(self.ty(false)?) } else { None };
            params.push(ClosureParam { id: self.fresh_id(), name, mode, mutable, ty, line });
            if !self.eat_punct(",") {
                break;
            }
        }
        self.expect_punct(")")?;
        if self.is_punct("->") {
            return self.err(
                "a closure has no written result type: its body gives it \
                 (a block body's last expression)",
            );
        }
        let body = Box::new(self.nested(false, |p| p.expr())?);
        Ok(ExprKind::Closure { params, body })
    }

    /// After a tuple's first element, at the `,`: the rest, with the `)`.
    fn tuple_rest(&mut self, first: Expr) -> R<Vec<Expr>> {
        let mut elems = vec![first];
        while self.eat_punct(",") {
            if self.is_punct(")") {
                break;
            }
            elems.push(self.expr()?);
        }
        self.expect_punct(")")?;
        if elems.len() < 2 {
            return self.err("a tuple has two or more elements: `(a,)` is not one");
        }
        Ok(elems)
    }

    /// A path in an expression, with the type arguments written after
    /// any of its names: `max[Tryte]`, `Option[Word]::None`.
    fn expr_path(&mut self) -> R<(Vec<String>, Vec<SegmentArgs>)> {
        let mut path = vec![self.ident_for("a name")?];
        let mut args = Vec::new();
        loop {
            if self.generic_args_ahead() {
                args.push(SegmentArgs { segment: path.len() - 1, args: self.type_args()? });
            }
            if !self.eat_punct("::") {
                return Ok((path, args));
            }
            if self.is_punct("<") {
                return self.err(ANGLE);
            }
            path.push(self.ident()?);
        }
    }

    /// At `[` after a name in an expression: whether it opens type
    /// arguments (`f[Word](x)`, `Option[Word]::None`) and not an index
    /// (`a[i]`). Nothing but a call, a path or a struct literal follows
    /// type arguments, and nothing but an operator or a delimiter follows
    /// an index (a call of an indexed value is not a thing in Tryst), so
    /// the token after the matching `]` tells them apart.
    fn generic_args_ahead(&self) -> bool {
        if !self.is_punct("[") || matches!(self.peek_at(1), Some(Tok::Punct("]"))) {
            return false;
        }
        let mut depth = 0usize;
        let mut n = 0;
        while let Some(t) = self.peek_at(n) {
            match t {
                Tok::Punct("[") => depth += 1,
                Tok::Punct("]") => {
                    depth -= 1;
                    if depth == 0 {
                        return match self.peek_at(n + 1) {
                            Some(Tok::Punct("(" | "::")) => true,
                            Some(Tok::Punct("{")) => !self.no_struct,
                            _ => false,
                        };
                    }
                }
                _ => {}
            }
            n += 1;
        }
        false
    }

    /// At `{` after a path: a struct literal, unless a condition is
    /// being read. There, `Name { field: ...` is a literal that needs
    /// parentheses; anything else opens the body.
    fn struct_lit_ahead(&self) -> R<bool> {
        if !self.no_struct {
            return Ok(true);
        }
        if matches!(self.peek_at(1), Some(Tok::Ident(_)))
            && matches!(self.peek_at(2), Some(Tok::Punct(":")))
        {
            return self.err("a struct literal here needs parentheses: `(S { ... })`");
        }
        Ok(false)
    }

    fn field_inits(&mut self) -> R<Vec<FieldInit>> {
        self.expect_punct("{")?;
        self.nested(false, |p| {
            let mut fields = Vec::new();
            while !p.is_punct("}") {
                let line = p.line();
                let name = p.ident_for("a field name")?;
                p.expect_punct(":")?;
                fields.push(FieldInit { name, value: p.expr()?, line });
                if !p.eat_punct(",") {
                    break;
                }
            }
            p.expect_punct("}")?;
            Ok(fields)
        })
    }

    /// After `[`: `[a, b]`, `[e; n]` or `[]`.
    fn array(&mut self) -> R<ExprKind> {
        if self.eat_punct("]") {
            return Ok(ExprKind::Array(Vec::new()));
        }
        let first = self.expr()?;
        if self.eat_punct(";") {
            let count = self.expr()?;
            self.expect_punct("]")?;
            return Ok(ExprKind::Repeat { elem: Box::new(first), count: Box::new(count) });
        }
        let mut elems = vec![first];
        while self.eat_punct(",") {
            if self.is_punct("]") {
                break;
            }
            elems.push(self.expr()?);
        }
        self.expect_punct("]")?;
        Ok(ExprKind::Array(elems))
    }
}

/// An expression that ends at a closing brace, so a statement made of
/// it needs no `;`.
fn is_block_like(e: &Expr) -> bool {
    matches!(
        e.kind,
        ExprKind::If { .. }
            | ExprKind::IfLet { .. }
            | ExprKind::WhileLet { .. }
            | ExprKind::While { .. }
            | ExprKind::Loop { .. }
            | ExprKind::For { .. }
            | ExprKind::Match { .. }
            | ExprKind::Block(_)
            | ExprKind::Unsafe(_)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lex::tokens;

    fn module(src: &str) -> Module {
        parse(&tokens(src, "t.tst").unwrap(), "t.tst").unwrap()
    }

    fn refused(src: &str) -> Error {
        parse(&tokens(src, "t.tst").unwrap(), "t.tst").unwrap_err()
    }

    /// The value of `fn f() { SRC }`, as an s-expression.
    fn ex(src: &str) -> String {
        let m = module(&format!("fn f() {{ {src} }}"));
        let Item::Fn(f) = &m.items[0] else { panic!("not a fn") };
        show(f.body.tail.as_ref().expect("a tail expression"))
    }

    fn ex_err(src: &str) -> Error {
        refused(&format!("fn f() {{ {src} }}"))
    }

    fn op(o: BinOp) -> &'static str {
        match o {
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

    fn args(a: &[Arg]) -> String {
        a.iter()
            .map(|a| {
                if a.inout {
                    format!(" inout {}", show(&a.expr))
                } else {
                    format!(" {}", show(&a.expr))
                }
            })
            .collect()
    }

    fn ty(t: &TypeExpr) -> String {
        match &t.kind {
            TypeKind::Unit => "()".into(),
            TypeKind::Path(p) => p.join("::"),
            TypeKind::Generic(p, args) => {
                format!("{}[{}]", p.join("::"), args.iter().map(ty).collect::<Vec<_>>().join(", "))
            }
            TypeKind::Tuple(v) => {
                format!("({})", v.iter().map(ty).collect::<Vec<_>>().join(", "))
            }
            TypeKind::Array(t, n) => format!("[{}; {}]", ty(t), show(n)),
            TypeKind::Slice(t) => format!("[{}]", ty(t)),
            TypeKind::Ptr { mutable, to } => {
                format!("*{} {}", if *mutable { "mut" } else { "const" }, ty(to))
            }
        }
    }

    fn show(e: &Expr) -> String {
        match &e.kind {
            ExprKind::Int(n) => n.to_string(),
            ExprKind::Path(p) => p.join("::"),
            ExprKind::Bool(b) => b.to_string(),
            ExprKind::Unit => "()".into(),
            ExprKind::Unary { op, expr } => {
                let name = match op {
                    UnOp::Neg => "neg",
                    UnOp::Not => "not",
                    UnOp::Deref => "deref",
                };
                format!("({name} {})", show(expr))
            }
            ExprKind::Binary { op: o, lhs, rhs } => {
                format!("({} {} {})", op(*o), show(lhs), show(rhs))
            }
            ExprKind::Assign { op: o, target, value } => {
                let name = o.map_or("=".to_string(), |o| format!("{}=", op(o)));
                format!("({name} {} {})", show(target), show(value))
            }
            ExprKind::Cast { expr, ty: t } => format!("(as {} {})", show(expr), ty(t)),
            ExprKind::Call { callee, args: a } => format!("(call {}{})", show(callee), args(a)),
            ExprKind::MethodCall { recv, name, args: a } => {
                format!("(method {} {name}{})", show(recv), args(a))
            }
            ExprKind::Field { expr, name } => format!("(. {} {name})", show(expr)),
            ExprKind::Index { expr, index } => format!("(index {} {})", show(expr), show(index)),
            ExprKind::Range { lo, hi } => {
                let side = |s: &Option<Box<Expr>>| s.as_ref().map_or("_".to_string(), |e| show(e));
                format!("(range {} {})", side(lo), side(hi))
            }
            ExprKind::StructLit { path, fields } => {
                let f: String =
                    fields.iter().map(|f| format!(" {}: {}", f.name, show(&f.value))).collect();
                format!("(lit {}{f})", path.join("::"))
            }
            ExprKind::Array(v) => format!("[{}]", v.iter().map(show).collect::<Vec<_>>().join(" ")),
            ExprKind::Repeat { elem, count } => format!("[{}; {}]", show(elem), show(count)),
            other => format!("{other:?}"),
        }
    }

    fn pat(p: &Pattern) -> String {
        match &p.kind {
            PatKind::Wild => "_".into(),
            PatKind::Bind(n) => format!("${n}"),
            PatKind::Bool(b) => b.to_string(),
            PatKind::Int(n) => n.to_string(),
            PatKind::Range { lo, hi } => format!("{lo}..={hi}"),
            PatKind::Path(p) => p.join("::"),
            PatKind::Tuple { path, pats, rest } => {
                let mut parts: Vec<String> = pats.iter().map(pat).collect();
                if *rest {
                    parts.push("..".into());
                }
                format!("{}({})", path.join("::"), parts.join(", "))
            }
            PatKind::Struct { path, fields, rest } => {
                let mut parts: Vec<String> =
                    fields.iter().map(|f| format!("{}: {}", f.name, pat(&f.pat))).collect();
                if *rest {
                    parts.push("..".into());
                }
                format!("{} {{ {} }}", path.join("::"), parts.join(", "))
            }
            PatKind::Elems { pats, rest } => {
                let mut parts: Vec<String> = pats.iter().map(pat).collect();
                if *rest {
                    parts.push("..".into());
                }
                format!("({})", parts.join(", "))
            }
            PatKind::Or(v) => v.iter().map(pat).collect::<Vec<_>>().join(" | "),
        }
    }

    fn arms(src: &str) -> Vec<String> {
        let m = module(&format!("fn f() {{ {src} }}"));
        let Item::Fn(f) = &m.items[0] else { panic!("not a fn") };
        let tail = f.body.tail.as_ref().expect("a tail expression");
        let ExprKind::Match { arms, .. } = &tail.kind else { panic!("not a match") };
        arms.iter().map(|a| pat(&a.pat)).collect()
    }

    fn first_fn(src: &str) -> FnDef {
        let m = module(src);
        match m.items.into_iter().next() {
            Some(Item::Fn(f)) => f,
            other => panic!("not a fn: {other:?}"),
        }
    }

    #[test]
    fn precedence() {
        assert_eq!(ex("a + b * c <=> d"), "(<=> (+ a (* b c)) d)");
        // <=> binds tighter than the comparisons (trice.md's table).
        assert_eq!(ex("a <=> b == c"), "(== (<=> a b) c)");
        assert_eq!(ex("a == b <=> c"), "(== a (<=> b c))");
        // & above |, both above <=>, both below shifts.
        assert_eq!(ex("a | b & c << 1 + 2"), "(| a (& b (<< c (+ 1 2))))");
        assert_eq!(ex("a | b <=> c"), "(<=> (| a b) c)");
        assert_eq!(ex("a || b && c"), "(|| a (&& b c))");
        assert_eq!(ex("a && b == c"), "(&& a (== b c))");
        // Left to right.
        assert_eq!(ex("a - b - c"), "(- (- a b) c)");
        assert_eq!(ex("a << 1 >> 2"), "(>> (<< a 1) 2)");
        // `as` binds tighter than `*`, looser than unary.
        assert_eq!(ex("-x as Word * 2"), "(* (as (neg x) Word) 2)");
        assert_eq!(ex("x as Tryte as Word"), "(as (as x Tryte) Word)");
        assert_eq!(ex("*p + !q"), "(+ (deref p) (not q))");
        // A cast does not mistake `<` for generics.
        assert_eq!(ex("x as Word < y"), "(< (as x Word) y)");
        // Postfix binds tightest.
        assert_eq!(ex("-a.b[1](2)"), "(neg (call (index (. a b) 1) 2))");
    }

    #[test]
    fn assignment_and_ranges() {
        assert_eq!(ex("x = a + 1"), "(= x (+ a 1))");
        assert_eq!(ex("x += 1"), "(+= x 1)");
        assert_eq!(ex("x <<= 2"), "(<<= x 2)");
        assert_eq!(ex("x &= y"), "(&= x y)");
        assert_eq!(ex("x |= y"), "(|= x y)");
        assert_eq!(ex("a[i..j]"), "(index a (range i j))");
        assert_eq!(ex("a[..j]"), "(index a (range _ j))");
        assert_eq!(ex("a[i..]"), "(index a (range i _))");
        assert_eq!(ex("a[..]"), "(index a (range _ _))");
        assert_eq!(ex("a[i + 1..j * 2]"), "(index a (range (+ i 1) (* j 2)))");
    }

    #[test]
    fn comparisons_and_ranges_do_not_chain() {
        for src in
            ["a < b < c", "a == b < c", "a != b != c", "a <=> b <=> c", "a..b..c", "x = y = z"]
        {
            let e = ex_err(src);
            assert!(e.message.contains("chain"), "{src}: {e}");
        }
        // With parentheses they are fine.
        assert_eq!(ex("(a < b) == (c < d)"), "(== (< a b) (< c d))");
    }

    #[test]
    fn inout_call() {
        assert_eq!(ex("f(inout x, y)"), "(call f inout x y)");
        assert_eq!(
            ex("num::f(a, inout b.c, inout d[0])"),
            "(call num::f a inout (. b c) inout (index d 0))"
        );
        assert_eq!(ex("s.m(inout x)"), "(method s m inout x)");
        assert_eq!(ex("p.norm()"), "(method p norm)");
        assert_eq!(ex("builtin::abs(x)"), "(call builtin::abs x)");
        let m = module("fn f() { g(inout x, y) }");
        let Item::Fn(f) = &m.items[0] else { panic!() };
        let ExprKind::Call { args, .. } = &f.body.tail.as_ref().unwrap().kind else { panic!() };
        assert!(args[0].inout);
        assert!(!args[1].inout);
    }

    #[test]
    fn address_of_is_refused() {
        assert!(ex_err("let a = &x;").message.contains("address"));
        let e = ex_err("let a = &mut x;");
        assert!(e.message.contains("`inout x`"), "{e}");
        assert!(ex_err("f(&mut x)").message.contains("inout x"));
        assert!(ex_err("let a = inout x;").message.contains("argument"));
    }

    #[test]
    fn match_patterns() {
        let a = arms(
            "match r { Reading::Missing => 0, Reading::Value(v) => v, Trit::Neg | Trit::Zero => 1, \
             1..=9 => 2, -9..=-1 => 3, _ => 4 }",
        );
        assert_eq!(
            a,
            [
                "Reading::Missing",
                "Reading::Value($v)",
                "Trit::Neg | Trit::Zero",
                "1..=9",
                "-9..=-1",
                "_"
            ]
        );
    }

    #[test]
    fn match_pattern_forms() {
        let a = arms(
            "match s { Shape::Rect { w, h: 3, .. } => 1, Shape::Circle(_, r) => 2, \
             Shape::Circle(..) => 3, Point { x, .. } => 4, true => 5, 'a' => 6, -3 => 7, \
             Shape::Circle(Point { x, y }, 1 | 2) => 8 }",
        );
        assert_eq!(
            a,
            [
                "Shape::Rect { w: $w, h: 3, .. }",
                "Shape::Circle(_, $r)",
                "Shape::Circle(..)",
                "Point { x: $x, .. }",
                "true",
                "97",
                "-3",
                "Shape::Circle(Point { x: $x, y: $y }, 1 | 2)"
            ]
        );
    }

    #[test]
    fn match_arm_commas() {
        // The comma after a block arm may be left out; a plain arm needs it.
        let m = module("fn f() { match x { 1 => { a() } 2 => b(), _ => {} } }");
        let Item::Fn(f) = &m.items[0] else { panic!() };
        let ExprKind::Match { arms, .. } = &f.body.tail.as_ref().unwrap().kind else { panic!() };
        assert_eq!(arms.len(), 3);
        let e = ex_err("match x { 1 => a() 2 => b() }");
        assert!(e.message.contains("`,`"), "{e}");
    }

    #[test]
    fn range_patterns_are_inclusive() {
        let e = ex_err("match x { 1..9 => 0, _ => 1 }");
        assert!(e.message.contains("..="), "{e}");
    }

    #[test]
    fn impl_receivers() {
        let m = module(
            "impl Point {
                pub fn origin() -> Point { Point { x: 0, y: 0 } }
                fn norm(self) -> Word { 0 }
                fn shift(inout self, dx: Word) { }
                fn into_x(sink self) -> Word { 0 }
                fn eat(sink mut self) { }
            }",
        );
        let Item::Impl(i) = &m.items[0] else { panic!() };
        assert_eq!(ty(&i.self_ty), "Point");
        let r = |n: usize| i.methods[n].receiver.as_ref().map(|r| (r.mode, r.mutable));
        assert_eq!(r(0), None);
        assert!(i.methods[0].public);
        assert_eq!(r(1), Some((Mode::Let, false)));
        assert_eq!(r(2), Some((Mode::Inout, false)));
        assert_eq!(r(3), Some((Mode::Sink, false)));
        assert_eq!(r(4), Some((Mode::Sink, true)));
        assert_eq!(i.methods[2].params.len(), 1);
        assert_eq!(i.methods[2].params[0].name, "dx");
    }

    #[test]
    fn self_outside_impl_is_refused() {
        let e = refused("fn f(self) {}");
        assert!(e.message.contains("impl"), "{e}");
        let e = refused("impl P { fn f(x: Word, self) {} }");
        assert!(e.message.contains("first"), "{e}");
    }

    #[test]
    fn parameter_modes() {
        let f =
            first_fn("fn f(a: Word, inout b: [Word; 3], sink c: S, sink mut d: S) -> Word { 0 }");
        let got: Vec<_> = f.params.iter().map(|p| (p.name.as_str(), p.mode, p.mutable)).collect();
        assert_eq!(
            got,
            [
                ("a", Mode::Let, false),
                ("b", Mode::Inout, false),
                ("c", Mode::Sink, false),
                ("d", Mode::Sink, true)
            ]
        );
        assert_eq!(ty(&f.params[1].ty), "[Word; 3]");
        assert_eq!(ty(f.ret.as_ref().unwrap()), "Word");
        let e = refused("fn f(mut a: Word) {}");
        assert!(e.message.contains("sink"), "{e}");
        let e = refused("fn f(inout mut a: Word) {}");
        assert!(e.message.contains("sink"), "{e}");
    }

    #[test]
    fn types() {
        let f = first_fn(
            "fn f(a: [Tryte], b: *const Word, c: *mut num::Big, d: [[Trit; 2]; 3]) -> () { }",
        );
        let t: Vec<_> = f.params.iter().map(|p| ty(&p.ty)).collect();
        assert_eq!(t, ["[Tryte]", "*const Word", "*mut num::Big", "[[Trit; 2]; 3]"]);
        assert_eq!(ty(f.ret.as_ref().unwrap()), "()");
        assert!(refused("fn f(a: &Word) {}").message.contains("reference"));
        assert!(refused("fn f(a: Vec<Word>) {}").message.contains("square brackets"));
    }

    #[test]
    fn test_attribute() {
        let m = module("#[test] fn t() {} fn u() {} pub fn p() {}");
        let flags: Vec<_> = m
            .items
            .iter()
            .map(|i| match i {
                Item::Fn(f) => (f.test, f.public),
                _ => panic!(),
            })
            .collect();
        assert_eq!(flags, [(true, false), (false, false), (false, true)]);
        // `test` stays an ordinary name.
        module("fn test() { let test = 1; test; }");
        let e = refused("#[derive(Debug)] struct S { a: Word }");
        assert!(e.message.contains("Debug") && e.message.contains("cannot be derived"), "{e}");
        let e = refused("#[derive(Copy)] fn f() {}");
        assert!(e.message.contains("struct or an enum"), "{e}");
        assert!(refused("#[derive()] struct S { a: Word }").message.contains("at least one"));
        let e = refused("#[test] struct S { a: Word }");
        assert!(e.message.contains("function"), "{e}");
        let e = refused("#[inline] fn f() {}");
        assert!(e.message.contains("inline"), "{e}");
    }

    #[test]
    fn reserved_words_are_refused_by_name() {
        let e = refused("\n\ntype T = Word;");
        assert!(e.message.contains("a type alias, `type T = ..`"), "{e}");
        assert_eq!(e.line, 3);
        assert!(refused("dyn T {}").message.contains("dyn"));
        assert!(refused("async fn f() {}").message.contains("async"));
        assert!(refused("fn f(a: dyn T) {}").message.contains("dyn"));
        assert!(ex_err("x.await").message.contains("await"));
    }

    #[test]
    fn other_unsupported_forms_are_named() {
        assert!(ex_err("let f = |x| x;").message.contains("a closure is written"));
        assert!(ex_err("let f = || 1;").message.contains("a closure is written"));
        assert!(refused("struct S;").message.contains("braces"));
        assert!(refused("struct S(Word);").message.contains("braces"));
        assert!(refused("mod m { }").message.contains("mod m;"));
        assert!(refused("use a::{b, c};").message.contains("use"));
        assert!(refused("pub use a::b;").message.contains("pub use"));
        assert!(refused("unsafe fn f() {}").message.contains("unsafe"));
    }

    #[test]
    fn struct_literal_in_if_condition_needs_parens() {
        let e = ex_err("if x == S { a: 1 } { }");
        assert!(e.message.contains("parenthes"), "{e}");
        assert!(ex_err("while x == S { a: 1 } { }").message.contains("parenthes"));
        assert!(ex_err("match S { a: 1 } { _ => 0 }").message.contains("parenthes"));
        assert!(ex_err("for i in S { a: 1 } { }").message.contains("parenthes"));
        // Parenthesised, or anywhere else, it is a literal.
        module("fn f() { if x == (S { a: 1 }) { } }");
        module("fn f() { match (S { a: 1 }) { _ => 0 } }");
        module("fn f() { if g(S { a: 1 }) { } }");
        module("fn f() { if a[S { a: 1 }.a] { } }");
        assert_eq!(ex("S { a: 1, b: x + 1 }"), "(lit S a: 1 b: (+ x 1))");
        assert_eq!(ex("Shape::Rect { w: 3 }"), "(lit Shape::Rect w: 3)");
        // A plain block after a condition is not mistaken for a literal.
        module("fn f() { if x == y { z } else { w } }");
        module("fn f() { if x == S { } }");
    }

    #[test]
    fn items() {
        let m = module(
            "mod num; pub mod big; use num::add; use a::b::c;
             const N: Word = 243;
             pub static PRIMES: [Word; 4] = [2, 3, 5, 7];
             static mut COUNT: Word = 0;
             pub struct Point { pub x: Word, y: Word, }
             enum Shape { Dot, Circle(Point, Word), Rect { corner: Point, w: Word, }, }
             extern fn putc(c: Word);
             pub extern fn raw(inout a: Word, s: [Tryte]) -> Word;",
        );
        assert_eq!(m.items.len(), 11);
        assert!(matches!(&m.items[0], Item::Mod { name, public: false, line: 1 } if name == "num"));
        assert!(matches!(&m.items[1], Item::Mod { name, public: true, .. } if name == "big"));
        assert!(matches!(&m.items[2], Item::Use { path, .. } if path == &["num", "add"]));
        assert!(matches!(&m.items[3], Item::Use { path, .. } if path == &["a", "b", "c"]));
        let Item::Const(c) = &m.items[4] else { panic!() };
        assert_eq!(
            (c.name.as_str(), ty(&c.ty), show(&c.value), c.line),
            ("N", "Word".into(), "243".into(), 2)
        );
        let Item::Static(s) = &m.items[5] else { panic!() };
        assert!(s.public && !s.mutable);
        assert_eq!(show(s.init.as_ref().unwrap()), "[2 3 5 7]");
        let Item::Static(s) = &m.items[6] else { panic!() };
        assert!(!s.public && s.mutable);
        let Item::Struct(p) = &m.items[7] else { panic!() };
        let f: Vec<_> = p.fields.iter().map(|f| (f.name.as_str(), f.public)).collect();
        assert_eq!(f, [("x", true), ("y", false)]);
        let Item::Enum(e) = &m.items[8] else { panic!() };
        assert_eq!(e.variants.len(), 3);
        assert!(matches!(e.variants[0].kind, VariantKind::Unit));
        let VariantKind::Tuple(t) = &e.variants[1].kind else { panic!() };
        assert_eq!(t.len(), 2);
        let VariantKind::Struct(fs) = &e.variants[2].kind else { panic!() };
        assert_eq!(fs[1].name, "w");
        let Item::Extern(x) = &m.items[9] else { panic!() };
        assert_eq!(
            (x.name.as_str(), x.params.len(), x.ret.is_none(), x.public),
            ("putc", 1, true, false)
        );
        let Item::Extern(x) = &m.items[10] else { panic!() };
        assert!(x.public && x.ret.is_some());
        assert_eq!(x.params[0].mode, Mode::Inout);
    }

    #[test]
    fn statements_and_tails() {
        let f = first_fn(
            "fn f() -> Word {
                let a = 1;
                let mut b: Word = 2;
                let c: Word;
                if a == 1 { b = 3; }
                match a { _ => {} }
                g();
                b
            }",
        );
        let kinds: Vec<_> = f
            .body
            .stmts
            .iter()
            .map(|s| match s {
                Stmt::Let { name, mutable, ty, init, .. } => {
                    format!("let {name} {mutable} {} {}", ty.is_some(), init.is_some())
                }
                Stmt::LetPat { .. } => "letpat".to_string(),
                Stmt::Expr { semi, .. } => format!("expr {semi}"),
            })
            .collect();
        assert_eq!(
            kinds,
            [
                "let a false false true",
                "let b true true true",
                "let c false true false",
                "expr false",
                "expr false",
                "expr true"
            ]
        );
        assert_eq!(show(f.body.tail.as_ref().unwrap()), "b");
        // A trailing block-like expression is the value.
        let f = first_fn("fn f() -> Word { if a { 1 } else { 2 } }");
        assert!(f.body.stmts.is_empty());
        assert!(matches!(f.body.tail.as_ref().unwrap().kind, ExprKind::If { .. }));
        // A trailing `;` leaves no value.
        let f = first_fn("fn f() { g(); }");
        assert!(f.body.tail.is_none());
        // Two expressions with no `;` between are an error.
        let e = ex_err("a b");
        assert!(e.message.contains("`;`"), "{e}");
    }

    #[test]
    fn control_flow() {
        let f = first_fn(
            "fn f() {
                if a { } else if b { } else { }
                while a < 3 { continue; }
                loop { break; }
                for i in 0..n { return; }
                let v = unsafe { *p };
                return 1 + 2;
            }",
        );
        let ks: Vec<String> = f
            .body
            .stmts
            .iter()
            .map(|s| match s {
                Stmt::Expr { expr, .. } => match &expr.kind {
                    ExprKind::If { links, otherwise } => {
                        assert_eq!(links.len(), 2);
                        assert!(otherwise.is_some());
                        "if".into()
                    }
                    ExprKind::While { .. } => "while".into(),
                    ExprKind::Loop { .. } => "loop".into(),
                    ExprKind::For { var, iter, .. } => format!("for {var} {}", show(iter)),
                    ExprKind::Return(Some(e)) => format!("return {}", show(e)),
                    other => format!("{other:?}"),
                },
                Stmt::Let { init: Some(e), .. } => {
                    assert!(matches!(e.kind, ExprKind::Unsafe(_)));
                    "let unsafe".into()
                }
                _ => panic!(),
            })
            .collect();
        assert_eq!(
            ks,
            ["if", "while", "loop", "for i (range 0 n)", "let unsafe", "return (+ 1 2)"]
        );
        // Bare `return`, `break` and `continue` take no value.
        module("fn f() { loop { if a { return; } else { break } } }");
        module("fn f() { match x { 1 => return, _ => continue } }");
    }

    #[test]
    fn literals() {
        assert_eq!(ex("[1, 2, 3]"), "[1 2 3]");
        assert_eq!(ex("[0; 9]"), "[0; 9]");
        assert_eq!(ex("[0; N + 1]"), "[0; (+ N 1)]");
        assert_eq!(ex("()"), "()");
        assert_eq!(ex("true && false"), "(&& true false)");
        assert_eq!(ex("self.x"), "(. self x)");
        assert_eq!(ex("'a'"), "Char(97)");
        assert_eq!(ex("1.5"), "Float(\"1.5\")");
        assert_eq!(ex("\"hi\""), "Str([104, 105])");
        assert_eq!(ex("0t+0-"), "8");
        assert_eq!(ex("-1"), "(neg 1)");
    }

    #[test]
    fn expression_ids_are_unique() {
        fn ids(e: &Expr, out: &mut Vec<u32>) {
            out.push(e.id.0);
            match &e.kind {
                ExprKind::Binary { lhs, rhs, .. } => {
                    ids(lhs, out);
                    ids(rhs, out);
                }
                ExprKind::Call { callee, args } => {
                    ids(callee, out);
                    args.iter().for_each(|a| ids(&a.expr, out));
                }
                ExprKind::Unary { expr, .. } | ExprKind::Field { expr, .. } => ids(expr, out),
                _ => {}
            }
        }
        let m = module("fn f() { g(a + 1, -b.c) }");
        let Item::Fn(f) = &m.items[0] else { panic!() };
        let mut v = Vec::new();
        ids(f.body.tail.as_ref().unwrap(), &mut v);
        let n = v.len();
        v.sort();
        v.dedup();
        assert_eq!(v.len(), n);
        assert_eq!(n, 8);
        // The block has one too.
        assert_eq!(m.next_expr_id as usize, n + 1);
        // The next file continues from where this one stopped.
        let toks = tokens("fn h() { x }", "u.tst").unwrap();
        let m2 = parse_from(&toks, "u.tst", m.next_expr_id).unwrap();
        let Item::Fn(h) = &m2.items[0] else { panic!() };
        assert_eq!(h.body.tail.as_ref().unwrap().id, ExprId(m.next_expr_id));
        assert_eq!(m2.next_expr_id, m.next_expr_id + 2);
    }

    #[test]
    fn errors_name_the_line_and_the_token() {
        let e = refused("fn f() {\n  let = 3;\n}");
        assert_eq!((e.line, e.to_string().starts_with("t.tst:2: ")), (2, true));
        assert!(e.message.contains("expected a name"), "{e}");
        let e = refused("fn f() {");
        assert!(e.message.contains("end of file"), "{e}");
        let e = refused("fn f() { 1 + ; }");
        assert!(e.message.contains("expected an expression"), "{e}");
        let e = refused("struct S { a Word }");
        assert!(e.message.contains("expected `:`"), "{e}");
        assert!(refused("let x = 1;").message.contains("item"));
        assert_eq!(module("").items.len(), 0);
    }

    #[test]
    fn angle_brackets_are_not_generics() {
        for src in [
            "impl<T> S {}",
            "impl S<T> {}",
            "fn f<Q>(a: Q) {}",
            "struct S<T> { a: T }",
            "enum E<T> { A(T) }",
            "fn f(a: Option<V>) {}",
            "fn f() -> Option<V> { x }",
            "fn f() { g::<T>(); }",
        ] {
            let e = refused(src);
            assert!(e.message.contains("square brackets"), "{src}: {e}");
        }
        assert!(refused("trait T<U> {}").message.contains("no type parameters"));
        assert!(refused("trait T[U] {}").message.contains("no type parameters"));
        // Indexing and array types are untouched.
        module("fn f(a: [Word; 3]) { a[1]; let b: [Word] = a[..]; }");
    }

    #[test]
    fn extern_fns_have_no_projection() {
        // `from` is for functions with a body (section 19); an `extern fn`
        // is written in assembly, which has no borrows to name.
        let e = refused("extern fn g(a: Word) -> [Word] from a;");
        assert!(e.message.contains("`;`") && e.message.contains("`from`"), "{e}");
        let e = refused("extern fn g[T](a: T);");
        assert!(e.message.contains("extern fn"), "{e}");
    }

    #[test]
    fn test_attribute_on_extern_is_refused() {
        let e = refused("\n#[test] extern fn t();");
        assert!(e.message.contains("body"), "{e}");
        assert_eq!(e.line, 2);
    }

    #[test]
    fn return_takes_a_block() {
        assert!(ex("return { 1 }").starts_with("Return(Some("));
        module("fn f() { for i in 0.. { return; } }");
    }

    #[test]
    fn deep_nesting_is_an_error_not_a_crash() {
        // Run with a large stack: the point is the error, not the limit.
        let run = |src: String| {
            std::thread::Builder::new()
                .stack_size(256 << 20)
                .spawn(move || {
                    parse(&tokens(&src, "t.tst").unwrap(), "t.tst")
                        .map(|_| ())
                        .map_err(|e| e.message)
                })
                .unwrap()
                .join()
                .unwrap()
        };
        let deep = |n: usize| format!("fn f() {{ {}1{} }}", "(".repeat(n), ")".repeat(n));
        assert_eq!(run(deep(20)), Ok(()));
        let e = run(deep(5000)).unwrap_err();
        assert!(e.contains("nested too deeply"), "{e}");
        let e = run(format!("fn f() {{ {}1 }}", "-".repeat(5000))).unwrap_err();
        assert!(e.contains("nested too deeply"), "{e}");
        let e = run(format!("fn f() {{ {}{} }}", "if a { ".repeat(5000), "}".repeat(5000)))
            .unwrap_err();
        assert!(e.contains("nested too deeply"), "{e}");
        let e = run(format!("fn f(a: {}Word{}) {{}}", "[".repeat(5000), "; 1]".repeat(5000)))
            .unwrap_err();
        assert!(e.contains("nested too deeply"), "{e}");
    }
}
