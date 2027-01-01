// What the names of a program stand for (in resolve.rs, its `Program`).
// Items, modules and nodes are known by their places in the tree.

use paths::Paths;
use rows::Rows;
use syntax::FnBound;

#[derive(Copy, Clone, Eq)]
pub enum Def {
    No,                         // of a node that is no name
    Fn(Word),                   // or an `extern fn`
    Struct(Word),
    Enum(Word),
    Variant(Word, Word),        // the enum, and which of its variants
    Const(Word),
    Static(Word),
    Method(Word, Word),         // the `impl`, and which of its methods
    Local(Word),
    Builtin(Word),              // its name: `abs` for `builtin::abs`, or `panic`
    Trit(Trit),                 // `Trit::Neg` and the other two
    Prim(Word),                 // its name
    TypeParam(Word),            // a number in `params`
    Trait(Word),
    AssocType(Word, Word),      // the trait, and which of its items
    TraitMethod(Word, Word),
    SelfType(Word),             // the trait or the `impl` it is written in
    Module(Word),               // on the way to another, never a node's
}

impl Def {
    pub fn is_local(self) -> bool { if let Def::Local(_) = self { true } else { false } }
}

// A binding: a parameter, a `let`, a loop's or a pattern's name. In an
// arm's guard each of the pattern's names is a local of its own, since a
// guard only looks at what the arm will take: `of` is then the arm's.
#[derive(Copy, Clone)]
pub struct Local { pub name: Word, pub line: Word, pub of: Word }

// An `impl`: its trait, and the struct or enum it is for, or NO.
#[derive(Copy, Clone)]
pub struct Impl { pub item: Word, pub trait_: Word, pub adt: Word }

// A type parameter of an item, or of its method number `method`, or NO.
// An item's are together, its own first.
#[derive(Copy, Clone)]
pub struct TypeParam {
    pub name: Word,
    pub line: Word,
    pub owner: Word,
    pub method: Word,
    pub bounds: Word,           // `traits`
}

// What a `where` says of anything but a parameter of its own item or
// method: a projection, or in a method a parameter of the `impl`.
#[derive(Copy, Clone)]
pub struct WhereBound { pub owner: Word, pub ty: Word, pub bounds: Word, pub method: Word }

// An `Fn` bound on a parameter, and the item or method whose it is.
#[derive(Copy, Clone)]
pub struct FnBounded { pub owner: Word, pub method: Word, pub param: Word, pub bound: FnBound }

// Some locals: from one to before another.
#[derive(Copy, Clone)]
pub struct Span { pub first: Word, pub end: Word }

pub struct Defs {
    // By node: what a path, a type or a pattern names, and the local that
    // a binding declares. A pattern's lone name may be either.
    pub nodes: Vec[Def],
    // What a projection (`S::Key`, `T::zero`) is one of, by node.
    pub assoc_of: OrdMap[Word, Def],
    pub locals: Vec[Local],
    // The locals of each closure, by node: any other its body names is
    // one it captures.
    pub closures: OrdMap[Word, Span],
    pub guards: OrdMap[Word, Span],     // those of a guard, by its pattern
    pub item_mod: Vec[Word],            // the module of each item
    pub impls: Vec[Impl],
    pub methods: Table,                 // by struct or enum; a slice's by NO
    pub params: Vec[TypeParam],
    pub traits: Rows[Word],
    pub where_bounds: Vec[WhereBound],
    pub fn_bounds: Vec[FnBounded],
}

impl Defs {
    pub fn new() -> Defs {
        Defs {
            nodes: Vec::new(),
            assoc_of: OrdMap::new(),
            locals: Vec::new(),
            closures: OrdMap::new(),
            guards: OrdMap::new(),
            item_mod: Vec::new(),
            impls: Vec::new(),
            methods: Table::new(),
            params: Vec::new(),
            traits: Rows::new(),
            where_bounds: Vec::new(),
            fn_bounds: Vec::new(),
        }
    }
}

// A name declared: where, and whether by a `use`.
#[derive(Copy, Clone)]
pub struct Decl {
    pub def: Def,
    pub public: bool,
    pub imported: bool,
    pub module: Word,
    pub line: Word,
}

// Declarations, by a number for the place they are in and their name.
pub struct Table { keys: Paths, decls: Vec[Decl] }

impl Table {
    pub fn new() -> Table { Table { keys: Paths::new(), decls: Vec::new() } }

    // The line of the one that is there already, if there is one.
    pub fn add(inout self, place: Word, name: Word, d: Decl) -> Option[Word] {
        let at = self.keys.id(place, name);
        if at < self.decls.len() { return Some(self.decls[at].line); }
        self.decls.push(d);
        None
    }

    pub fn find(self, place: Word, name: Word) -> Option[Decl] {
        match self.keys.find(place, name) {
            Some(at) => Some(self.decls[at]),
            None => None,
        }
    }
}
