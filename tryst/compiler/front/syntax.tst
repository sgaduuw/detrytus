// The syntax tree (syntax.rs), of a whole program. Names are not resolved
// and nothing is checked here.
//
// Expressions, types, patterns, blocks and bindings are all nodes, and a
// node is known by its place in `nodes`, which is the number the Rust
// gives it as its id. What a node has any number of is a list, known by
// its number in the `Rows` for what it holds (rows.tst). So a node is
// small, and can be copied out of the tree.

use paths::Paths;
use rows::Rows;

pub const NO: Word = -1;            // in place of a node, a name or a path

#[derive(Copy, Clone)]
pub struct Node {
    pub kind: Kind,
    // Where it began, except for an operator (binary, assignment, cast,
    // call, index, field, method call, `?`), which has its operator's line.
    pub line: Word,
}

// How a parameter holds its argument (docs/tryst.md section 7).
#[derive(Copy, Clone, Eq)]
pub enum Mode { Let, Inout, Sink, SinkMut, Unwritten }

#[derive(Copy, Clone, Eq)]
pub enum UnOp { Neg, Not, Deref }

#[derive(Copy, Clone, Eq)]
pub enum BinOp {
    Add, Sub, Mul, Div, Rem, Shl, Shr, Tmin, Tmax, Cmp,
    Eq, Ne, Lt, Le, Gt, Ge, LogAnd, LogOr,
}

// What a word is that its comment does not say: a node, which for a
// `block` is a Body. Names and paths are numbers in their tables.
#[derive(Copy, Clone)]
pub enum Kind {
    // Expressions.
    Unit,
    Int(DWord),
    Float(Word),                    // its text, as a name
    Str(Word),                      // its trytes, as a name
    Char(Word),
    Bool(bool),
    Path(Word),
    GenericPath(Word, Word),        // path, `segments`
    Tuple(Word),                    // `lists`
    TupleField(Word, Word),         // expression, index
    Try(Word),
    IfLet(Word, Word, Word),        // pattern, expression, list of its blocks: one or two
    WhileLet(Word, Word, Word),     // pattern, expression, block
    Unary(UnOp, Word),
    Binary(BinOp, Word, Word),
    Assign(Word, Word),             // place, value
    AssignOp(BinOp, Word, Word),
    Cast(Word, Word),               // expression, type
    Call(Word, Word),               // expression, `args`
    MethodCall(Word, Word, Word),   // receiver, name, `args`
    Field(Word, Word),              // expression, name
    Index(Word, Word),
    Range(Word, Word),              // either may be NO
    StructLit(Word, Word),          // path, `inits`
    Array(Word),                    // `lists`
    Repeat(Word, Word),             // element, count
    If(Word, Word),                 // `links`, else block or NO
    While(Word, Word),              // condition, block
    Loop(Word),
    Closure(Word, Word),            // `lists` of Params, expression
    For(Word, Word, Word),          // a Param, expression, block
    Match(Word, Word),              // expression, `arms`
    Block(Word),                    // a block
    Unsafe(Word),
    Return(Word),                   // or NO
    Break,
    Continue,

    // Blocks and bindings.
    Body(Word, Word),               // `stmts`, last expression or NO
    Let(Word, Word, Word),          // name, type or NO, expression or NO
    LetMut(Word, Word, Word),
    Param(Mode, Word, Word),        // name, type or NO
    Receiver(Mode),

    // Types.
    TyUnit,
    TyPath(Word),
    TyGeneric(Word, Word),          // path, `lists`
    TyTuple(Word),
    TyArray(Word, Word),            // type, length
    TySlice(Word),
    TyPtr(bool, Word),              // whether `*mut`

    // Patterns.
    Wild,
    Bind(Word),
    PatBool(bool),
    PatInt(DWord),
    PatRange(Word),                 // where in `wide` the ends are
    PatPath(Word),
    PatTuple(Word, Word, bool),     // path, `lists`, whether `..` ends it
    PatStruct(Word, Word, bool),    // path, `field_pats`
    PatElems(Word, bool),
    Or(Word),
}

#[derive(Copy, Clone)]
pub struct Arg { pub exclusive: bool, pub expr: Word }          // `inout e`, or `e`

#[derive(Copy, Clone)]
pub struct Init { pub name: Word, pub value: Word, pub line: Word }

// The type arguments after the path's name `at`.
#[derive(Copy, Clone)]
pub struct Segment { pub at: Word, pub args: Word }

// A condition and its block in an `if` chain.
#[derive(Copy, Clone)]
pub struct Link { pub cond: Word, pub then: Word, pub line: Word }

#[derive(Copy, Clone)]
pub struct Arm { pub pat: Word, pub guard: Word, pub body: Word, pub line: Word }

#[derive(Copy, Clone)]
pub struct FieldPat { pub name: Word, pub pat: Word, pub line: Word }

#[derive(Copy, Clone)]
pub enum Stmt {
    Let(Word),                      // a Let or a LetMut
    LetPat(Word),                   // a number in `let_pats`
    Expr(Word),                     // without a `;`
    Semi(Word),
}

// `let P: T = init else otherwise;`
#[derive(Copy, Clone)]
pub struct LetPat {
    pub pat: Word,
    pub ty: Word,
    pub init: Word,
    pub otherwise: Word,
    pub line: Word,
}

// Type parameters and `where` clauses (docs/tryst.md section 13). The `Fn`
// bounds are apart from those that are paths.
#[derive(Copy, Clone)]
pub struct Generics { pub params: Word, pub wheres: Word, pub fn_wheres: Word }

#[derive(Copy, Clone)]
pub struct GenericParam { pub name: Word, pub bounds: Word, pub fn_bounds: Word, pub line: Word }

#[derive(Copy, Clone)]
pub struct Where { pub ty: Word, pub bounds: Word }

#[derive(Copy, Clone)]
pub struct FnWhere { pub ty: Word, pub bound: FnBound }

// `Fn(A, inout B) -> R`. `kind` is one of the three names in `known`.
#[derive(Copy, Clone)]
pub struct FnBound { pub kind: Word, pub params: Word, pub ret: Word, pub line: Word }

#[derive(Copy, Clone)]
pub struct BoundParam { pub mode: Mode, pub ty: Word }

#[derive(Copy, Clone)]
pub struct FieldDef { pub name: Word, pub public: bool, pub ty: Word, pub line: Word }

#[derive(Copy, Clone)]
pub struct Variant { pub name: Word, pub parts: Parts, pub line: Word }

#[derive(Copy, Clone)]
pub enum Parts { Unit, Tuple(Word), Struct(Word) }              // `lists`, `fields`

// An associated type of an `impl`, or of a trait, where it has no type.
#[derive(Copy, Clone)]
pub struct AssocType { pub name: Word, pub ty: Word, pub line: Word }

#[derive(Copy, Clone)]
pub enum TraitItem { Fn(Word), Type(AssocType) }

// A function, a method, one of a trait, or an `extern fn`: the last two
// may have no body.
#[derive(Copy, Clone)]
pub struct FnDef {
    pub name: Word,
    pub public: bool,
    pub test: bool,
    pub const_: bool,
    pub generics: Generics,
    pub receiver: Word,
    pub params: Word,
    pub ret: Word,
    pub returns_from: Word,         // a parameter's name
    pub body: Word,
    pub line: Word,
}

// A `const`, or a `static`, which if it is the host's has no value.
#[derive(Copy, Clone)]
pub struct Value {
    pub name: Word,
    pub public: bool,
    pub mutable: bool,
    pub ty: Word,
    pub value: Word,
    pub line: Word,
}

// A `struct` with its `fields`, or an `enum` with its `variants`.
#[derive(Copy, Clone)]
pub struct TypeDef {
    pub name: Word,
    pub public: bool,
    pub derives: Word,              // `lists` of `lists`, one for each attribute
    pub generics: Generics,
    pub parts: Word,
    pub line: Word,
}

#[derive(Copy, Clone)]
pub struct TraitDef { pub name: Word, pub public: bool, pub items: Word, pub line: Word }

#[derive(Copy, Clone)]
pub struct ImplDef {
    pub generics: Generics,
    pub trait_: Word,
    pub self_ty: Word,
    pub unsafe_: bool,
    pub assoc_types: Word,
    pub methods: Word,              // `lists` of functions
    pub line: Word,
}

#[derive(Copy, Clone)]
pub enum Item {
    Trait(TraitDef),
    Fn(Word),                       // a number in `fns`
    Extern(Word),
    Struct(TypeDef),
    Enum(TypeDef),
    Const(Value),
    Static(Value),
    Impl(ImplDef),
    Mod(Word, bool, Word),          // name, whether `pub`, line
    Use(Word, Word),                // path, line
}

// An item's name: for a `use`, of what it brings in.
#[derive(Copy, Clone)]
pub struct ItemName { pub name: Word, pub public: bool, pub line: Word }

pub struct Tree {
    pub nodes: Vec[Node],
    pub wide: Vec[DWord],
    pub paths: Paths,
    pub items: Vec[Item],
    pub fns: Vec[FnDef],
    pub let_pats: Vec[LetPat],
    pub lists: Rows[Word],
    pub segments: Rows[Segment],
    pub args: Rows[Arg],
    pub inits: Rows[Init],
    pub links: Rows[Link],
    pub arms: Rows[Arm],
    pub field_pats: Rows[FieldPat],
    pub stmts: Rows[Stmt],
    pub generics: Rows[GenericParam],
    pub wheres: Rows[Where],
    pub fn_wheres: Rows[FnWhere],
    pub fn_bounds: Rows[FnBound],
    pub bound_params: Rows[BoundParam],
    pub fields: Rows[FieldDef],
    pub variants: Rows[Variant],
    pub assoc_types: Rows[AssocType],
    pub trait_items: Rows[TraitItem],
}

impl Tree {
    pub fn new() -> Tree {
        Tree {
            nodes: Vec::new(),
            wide: Vec::new(),
            paths: Paths::new(),
            items: Vec::new(),
            fns: Vec::new(),
            let_pats: Vec::new(),
            lists: Rows::new(),
            segments: Rows::new(),
            args: Rows::new(),
            inits: Rows::new(),
            links: Rows::new(),
            arms: Rows::new(),
            field_pats: Rows::new(),
            stmts: Rows::new(),
            generics: Rows::new(),
            wheres: Rows::new(),
            fn_wheres: Rows::new(),
            fn_bounds: Rows::new(),
            bound_params: Rows::new(),
            fields: Rows::new(),
            variants: Rows::new(),
            assoc_types: Rows::new(),
            trait_items: Rows::new(),
        }
    }

    // An item's functions, each with which of its methods it is, or NO.
    pub fn fns_of(self, item: Word) -> Vec[(Word, Word)] {
        let mut out: Vec[(Word, Word)] = Vec::new();
        match self.items[item] {
            Item::Fn(f) | Item::Extern(f) => out.push((NO, f)),
            Item::Impl(x) => {
                let methods = self.lists.row(x.methods);
                for k in methods.indices() { out.push((k, methods[k])); }
            }
            Item::Trait(t) => {
                let items = self.trait_items.row(t.items);
                for k in items.indices() {
                    if let TraitItem::Fn(f) = items[k] { out.push((k, f)); }
                }
            }
            _ => {}
        }
        out
    }

    // None for an `impl`.
    pub fn item_name(self, item: Item) -> Option[ItemName] {
        let (name, public, line) = match item {
            Item::Trait(t) => (t.name, t.public, t.line),
            Item::Fn(f) | Item::Extern(f) => { let f = self.fns[f]; (f.name, f.public, f.line) }
            Item::Struct(t) | Item::Enum(t) => (t.name, t.public, t.line),
            Item::Const(v) | Item::Static(v) => (v.name, v.public, v.line),
            Item::Mod(name, public, line) => (name, public, line),
            Item::Use(path, line) => (self.paths.name(path), false, line),
            Item::Impl(_) => return None,
        };
        Some(ItemName { name: name, public: public, line: line })
    }
}
