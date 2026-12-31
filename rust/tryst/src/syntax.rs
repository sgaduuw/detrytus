//! The Tryst syntax tree (docs/tryst.md sections 3 to 7): what the
//! parser makes and the later passes read. Names are not resolved and
//! nothing is checked here. Every node carries a line: where it began,
//! except an operator node (binary, assignment, cast, call, index, field,
//! method call), which carries its operator's line.
//!
//! Public only for the crate's integration tests (tests/), which test it
//! directly; not a stable interface. `compile` is the entry.

/// A source file: its items in order.
#[derive(Debug, Clone, PartialEq)]
pub struct Module {
    pub items: Vec<Item>,
    /// The first expression id this file did not use, so the loader can
    /// number the next file from it and every id in a program is unique.
    pub next_expr_id: u32,
}

/// A path as written: `Ord`, `num::Big`, `S::Key`.
pub type Path = Vec<String>;

/// A generic item's type parameters (section 13). A bound written inline
/// (`T: Ord + Copy`) is in its parameter; one written in a `where`
/// clause is in `wheres`, whose left side may be any type (`S::Key: Eq`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Generics {
    pub params: Vec<GenericParam>,
    pub wheres: Vec<(TypeExpr, Vec<Path>)>,
    /// `where F: Fn(Word) -> bool` (section 24): the `Fn` bounds of a
    /// `where` clause, kept apart from the trait bounds, since a closure
    /// bound is no path and appears nowhere but in a bound.
    pub fn_wheres: Vec<(TypeExpr, FnBound)>,
}

/// A `where` clause as the parser reads it: trait bounds, and `Fn` bounds.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Wheres {
    pub traits: Vec<(TypeExpr, Vec<Path>)>,
    pub fns: Vec<(TypeExpr, FnBound)>,
}

impl Generics {
    pub fn new(params: Vec<GenericParam>, wheres: Wheres) -> Self {
        Generics { params, wheres: wheres.traits, fn_wheres: wheres.fns }
    }

    pub fn is_empty(&self) -> bool {
        self.params.is_empty() && self.wheres.is_empty() && self.fn_wheres.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct GenericParam {
    pub name: String,
    pub bounds: Vec<Path>,
    /// The `Fn` bounds written inline (`F: Fn(Word) -> bool`).
    pub fn_bounds: Vec<FnBound>,
    pub line: usize,
}

/// Which of the three closure traits a bound names (section 24).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FnKind {
    Fn,
    FnMut,
    FnOnce,
}

/// `Fn(A, inout B) -> R`: a bound a closure or a function meets. It is
/// its own type, not a `TypeKind`, so that it cannot be written where a
/// type is wanted.
#[derive(Debug, Clone, PartialEq)]
pub struct FnBound {
    pub kind: FnKind,
    pub params: Vec<(Mode, TypeExpr)>,
    /// `None` is `()`.
    pub ret: Option<Box<TypeExpr>>,
    pub line: usize,
}

/// An attribute on a struct or an enum (section 15). `#[test]` is the
/// function's own flag.
#[derive(Debug, Clone, PartialEq)]
pub enum Attr {
    /// `#[derive(Copy, Clone, Eq, Ord)]`: the names, in order.
    Derive(Vec<String>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    Trait(TraitDef),
    Fn(FnDef),
    Extern(ExternFnDef),
    Struct(StructDef),
    Enum(EnumDef),
    Const(ConstDef),
    Static(StaticDef),
    Impl(ImplDef),
    Mod { name: String, public: bool, line: usize },
    Use { path: Vec<String>, line: usize },
}

/// How a callee holds an argument (section 7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Let,
    Inout,
    Sink,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    /// Names this binding for the resolver (see `ExprId`).
    pub id: ExprId,
    pub name: String,
    pub mode: Mode,
    /// `sink mut name: T` (section 7); false for every other mode.
    pub mutable: bool,
    pub ty: TypeExpr,
    pub line: usize,
}

/// A closure's parameter (section 24): a function's, but its mode and
/// type are inferred from the bound the closure meets when not written.
#[derive(Debug, Clone, PartialEq)]
pub struct ClosureParam {
    pub id: ExprId,
    pub name: String,
    pub mode: Option<Mode>,
    /// `sink mut name`.
    pub mutable: bool,
    pub ty: Option<TypeExpr>,
    pub line: usize,
}

/// A method's `self`, `inout self`, `sink self` or `sink mut self`.
#[derive(Debug, Clone, PartialEq)]
pub struct Receiver {
    /// Names the `self` binding.
    pub id: ExprId,
    pub mode: Mode,
    pub mutable: bool,
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FnDef {
    pub name: String,
    pub public: bool,
    /// Marked `#[test]` (section 11).
    pub test: bool,
    /// `const fn` (section 22): its body is one literal, evaluated at
    /// compile time where a constant is wanted.
    pub const_: bool,
    pub generics: Generics,
    pub receiver: Option<Receiver>,
    pub params: Vec<Param>,
    /// `None` is `()`.
    pub ret: Option<TypeExpr>,
    /// `-> [T] from p` (section 19): the parameter the result borrows
    /// from, `self` for the receiver.
    pub returns_from: Option<String>,
    pub body: Block,
    pub line: usize,
}

/// `extern fn name(params) -> T;`, written in assembly (section 6).
#[derive(Debug, Clone, PartialEq)]
pub struct ExternFnDef {
    pub name: String,
    pub public: bool,
    pub params: Vec<Param>,
    pub ret: Option<TypeExpr>,
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FieldDef {
    pub name: String,
    pub public: bool,
    pub ty: TypeExpr,
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StructDef {
    pub name: String,
    pub public: bool,
    pub attrs: Vec<Attr>,
    pub generics: Generics,
    pub fields: Vec<FieldDef>,
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub enum VariantKind {
    Unit,
    Tuple(Vec<TypeExpr>),
    Struct(Vec<FieldDef>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Variant {
    pub name: String,
    pub kind: VariantKind,
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EnumDef {
    pub name: String,
    pub public: bool,
    pub attrs: Vec<Attr>,
    pub generics: Generics,
    pub variants: Vec<Variant>,
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConstDef {
    pub name: String,
    pub public: bool,
    pub ty: TypeExpr,
    pub value: Expr,
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StaticDef {
    pub name: String,
    pub public: bool,
    /// `static mut`; an `extern static` is written like one.
    pub mutable: bool,
    pub ty: TypeExpr,
    /// None for an `extern static`, whose data the host defines
    /// (section 28).
    pub init: Option<Expr>,
    pub line: usize,
}

/// `trait Name { .. }` (section 14).
#[derive(Debug, Clone, PartialEq)]
pub struct TraitDef {
    pub name: String,
    pub public: bool,
    pub items: Vec<TraitItem>,
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TraitItem {
    Fn(Box<TraitFn>),
    /// `type Key;`
    Type {
        name: String,
        line: usize,
    },
}

/// A method of a trait: a signature, and a body when it is a default.
/// Its other fields are `FnDef`'s.
#[derive(Debug, Clone, PartialEq)]
pub struct TraitFn {
    pub name: String,
    pub generics: Generics,
    pub receiver: Option<Receiver>,
    pub params: Vec<Param>,
    pub ret: Option<TypeExpr>,
    pub returns_from: Option<String>,
    pub body: Option<Block>,
    pub line: usize,
}

/// `impl[T] Type[T] { .. }`, `impl[T] Trait for Type[T] { .. }` and
/// `unsafe impl Sync for T {}`.
#[derive(Debug, Clone, PartialEq)]
pub struct ImplDef {
    pub generics: Generics,
    /// The trait, for `impl Trait for Type`.
    pub trait_: Option<Path>,
    /// The type the methods are for, as written.
    pub self_ty: TypeExpr,
    /// `unsafe impl` (section 23).
    pub unsafe_: bool,
    /// `type Key = Word;`, in order.
    pub assoc_types: Vec<AssocTypeDef>,
    pub methods: Vec<FnDef>,
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AssocTypeDef {
    pub name: String,
    pub ty: TypeExpr,
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TypeExpr {
    /// Names this type for the resolver, which records what a path in it
    /// stands for.
    pub id: ExprId,
    pub kind: TypeKind,
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TypeKind {
    /// `()`
    Unit,
    /// A primitive or a declared type, by its path: `Word`, `num::Big`,
    /// and `S::Key`, an associated type.
    Path(Vec<String>),
    /// A generic type with its arguments: `Option[Word]` (section 13).
    Generic(Vec<String>, Vec<TypeExpr>),
    /// `(Word, bool)`: two or more elements (section 16).
    Tuple(Vec<TypeExpr>),
    /// `[T; N]`, `N` a constant expression.
    Array(Box<TypeExpr>, Box<Expr>),
    /// `[T]`
    Slice(Box<TypeExpr>),
    /// `*const T` or `*mut T`.
    Ptr { mutable: bool, to: Box<TypeExpr> },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    /// Names the block's scope, whose end drops its locals.
    pub id: ExprId,
    pub stmts: Vec<Stmt>,
    /// The last expression when it has no `;`: the block's value.
    pub tail: Option<Box<Expr>>,
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Stmt {
    /// `let [mut] name [: T] [= init];`
    Let {
        id: ExprId,
        name: String,
        mutable: bool,
        ty: Option<TypeExpr>,
        init: Option<Expr>,
        line: usize,
    },
    /// `let (a, b) [: T] = init;`: a pattern that is not a single name
    /// (section 16), or any pattern with an `else` block, `otherwise`,
    /// which runs where it does not match (section 18).
    LetPat {
        pat: Pattern,
        ty: Option<TypeExpr>,
        init: Expr,
        otherwise: Option<Box<Expr>>,
        line: usize,
    },
    /// An expression statement. `semi` says whether a `;` followed; a
    /// block-like expression (`if`, `match`, a loop, a block) needs none.
    Expr { expr: Expr, semi: bool },
}

/// Names a node: an expression (the type pass records its type under
/// it), a binding (parameter, `let`, loop variable, pattern name), a
/// type or a pattern (the resolver records what a path in it stands
/// for). Unique across a program when the loader chains
/// `Module::next_expr_id`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ExprId(pub u32);

#[derive(Debug, Clone, PartialEq)]
pub struct Expr {
    pub id: ExprId,
    pub kind: ExprKind,
    pub line: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnOp {
    Neg,
    Not,
    /// `*p`
    Deref,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Shl,
    Shr,
    /// `&`, tritwise minimum.
    Tmin,
    /// `|`, tritwise maximum.
    Tmax,
    /// `<=>`
    Cmp,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    /// `&&`
    LogAnd,
    /// `||`
    LogOr,
}

impl BinOp {
    /// `==`, `!=`, `<`, `<=`, `>` or `>=`: a `bool` from two operands of
    /// one type. (`<=>` compares too, but gives a `Trit`.)
    pub fn is_comparison(self) -> bool {
        matches!(self, BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge)
    }
}

/// A call argument: `inout place` for an `inout` parameter, else a value.
#[derive(Debug, Clone, PartialEq)]
pub struct Arg {
    pub inout: bool,
    pub expr: Expr,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FieldInit {
    pub name: String,
    pub value: Expr,
    pub line: usize,
}

/// Type arguments written after one segment of a path: `Option[Word]::None`
/// is the path `Option::None` with `Word` after segment 0 (section 13).
#[derive(Debug, Clone, PartialEq)]
pub struct SegmentArgs {
    pub segment: usize,
    pub args: Vec<TypeExpr>,
}

/// One condition and its block in an `if` chain.
#[derive(Debug, Clone, PartialEq)]
pub struct IfLink {
    pub cond: Expr,
    pub then: Block,
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Arm {
    pub pat: Pattern,
    /// `if c` after the pattern: the arm is taken where `c` holds too.
    pub guard: Option<Expr>,
    pub body: Expr,
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ExprKind {
    /// `()`
    Unit,
    Int(i128),
    Float(String),
    /// A string literal's trytes (section 10).
    Str(Vec<i64>),
    Char(i64),
    Bool(bool),
    /// A name or a path: `x`, `Trit::Neg`, `num::add`, `builtin::abs`.
    /// `self` is the path `["self"]`.
    Path(Vec<String>),
    /// A path with type arguments: `max[Tryte]`, `Option[Word]::None`.
    GenericPath {
        path: Vec<String>,
        args: Vec<SegmentArgs>,
    },
    /// `(a, b)`: two or more elements (section 16).
    Tuple(Vec<Expr>),
    /// `t.0`
    TupleField {
        expr: Box<Expr>,
        index: u32,
    },
    /// `e?` (section 18).
    Try(Box<Expr>),
    /// `if let P = e { } else { }`; the `else` is a block, which holds
    /// the `if` for an `else if` (section 18).
    IfLet {
        pat: Pattern,
        scrutinee: Box<Expr>,
        then: Block,
        otherwise: Option<Block>,
    },
    WhileLet {
        pat: Pattern,
        scrutinee: Box<Expr>,
        body: Block,
    },
    Unary {
        op: UnOp,
        expr: Box<Expr>,
    },
    Binary {
        op: BinOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    /// `target = value`, or `target op= value` with `op` set.
    Assign {
        op: Option<BinOp>,
        target: Box<Expr>,
        value: Box<Expr>,
    },
    Cast {
        expr: Box<Expr>,
        ty: TypeExpr,
    },
    Call {
        callee: Box<Expr>,
        args: Vec<Arg>,
    },
    MethodCall {
        recv: Box<Expr>,
        name: String,
        args: Vec<Arg>,
    },
    Field {
        expr: Box<Expr>,
        name: String,
    },
    Index {
        expr: Box<Expr>,
        index: Box<Expr>,
    },
    /// `a..b`, `a..`, `..b`, `..`: a slice index or a `for` range.
    Range {
        lo: Option<Box<Expr>>,
        hi: Option<Box<Expr>>,
    },
    /// A struct, or an enum variant with named fields, by its path.
    StructLit {
        path: Vec<String>,
        fields: Vec<FieldInit>,
    },
    Array(Vec<Expr>),
    /// `[elem; count]`
    Repeat {
        elem: Box<Expr>,
        count: Box<Expr>,
    },
    /// `if c { } else if d { } else { }`: the chain is a list, so a long
    /// one is flat for every pass that walks the tree.
    If {
        /// The `if` and each `else if`, in order; never empty.
        links: Vec<IfLink>,
        otherwise: Option<Block>,
    },
    While {
        cond: Box<Expr>,
        body: Block,
    },
    Loop {
        body: Block,
    },
    /// `fn(a, b: Word) expr` or `fn(a) { .. }` (section 24).
    Closure {
        params: Vec<ClosureParam>,
        body: Box<Expr>,
    },
    /// `for var in iter { body }`, or `for inout var in iter { body }`
    /// (section 25); `mode` is `Let` or `Inout`.
    For {
        mode: Mode,
        var: String,
        /// Names the loop variable's binding.
        var_id: ExprId,
        iter: Box<Expr>,
        body: Block,
    },
    Match {
        scrutinee: Box<Expr>,
        arms: Vec<Arm>,
    },
    Block(Block),
    Unsafe(Block),
    Return(Option<Box<Expr>>),
    Break,
    Continue,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Pattern {
    /// Names this pattern: a binding's own id, and the key for what a
    /// path in it stands for.
    pub id: ExprId,
    pub kind: PatKind,
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FieldPat {
    pub name: String,
    /// `name` alone is `name: name`, a binding.
    pub pat: Pattern,
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PatKind {
    /// `_`
    Wild,
    /// A single name, which binds.
    Bind(String),
    Bool(bool),
    /// An integer or character literal, sign included.
    Int(i128),
    /// `lo..=hi`, both literals.
    Range {
        lo: i128,
        hi: i128,
    },
    /// A variant without data, by its path: `Trit::Neg`, `Shape::Dot`.
    Path(Vec<String>),
    /// `Reading::Value(p, ..)`; `rest` is a trailing `..`.
    Tuple {
        path: Vec<String>,
        pats: Vec<Pattern>,
        rest: bool,
    },
    /// `Shape::Rect { w, h: 3, .. }`, or a struct.
    Struct {
        path: Vec<String>,
        fields: Vec<FieldPat>,
        rest: bool,
    },
    /// `(a, b, ..)`: an unnamed tuple's elements, and a trailing `..` for
    /// the rest (section 16). Two or more elements, the rest counting as
    /// at least one.
    Elems {
        pats: Vec<Pattern>,
        rest: bool,
    },
    /// Alternatives, `a | b`.
    Or(Vec<Pattern>),
}
