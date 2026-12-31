//! Name resolution (docs/tryst.md sections 2 and 6): what every name in
//! every expression, type and pattern stands for.
//!
//! Public only for the crate's integration tests (tests/), which test it
//! directly; not a stable interface. `compile` is the entry.

use std::collections::HashMap;

use detrytus_asm::operands::Operands;

use crate::Error;
use crate::check::format::form;
use crate::syntax::*;

/// An item's full path: its module's path, then its name (`["num", "add"]`).
pub type Path = Vec<String>;

/// An index into `Program::items`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ItemId(pub usize);

/// A binding (parameter, `let`, loop variable, pattern name), unique in
/// the program; an index into `Program::locals`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LocalId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Prim {
    Bool,
    Trit,
    Tryte,
    Word,
    DWord,
    Float,
}

/// What a name stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Def {
    /// A function, or an `extern fn`.
    Fn(ItemId),
    Struct(ItemId),
    Enum(ItemId),
    /// An enum item and the variant's index in it.
    Variant(ItemId, usize),
    Const(ItemId),
    Static(ItemId),
    /// A method or associated function: the `impl` item and the
    /// method's index in it.
    Method(ItemId, usize),
    Local(LocalId),
    /// `builtin::abs` is `Builtin("abs")`; `panic`, `assert` and
    /// `assert_eq` are `Builtin("panic")` and so on; `Trit::Neg`,
    /// `Trit::Zero` and `Trit::Pos` are `Builtin("Trit::Neg")` and so on.
    Builtin(&'static str),
    Prim(Prim),
    /// A type parameter: the item that declares it, and its index among
    /// that item's parameters. An `impl`'s or a trait's own come first,
    /// then each method's in turn, so the index is unique in the item;
    /// `Program::type_params` has the rest.
    TypeParam(ItemId, u32),
    Trait(ItemId),
    /// A trait's associated type: the trait and the type's index among
    /// the trait's items.
    AssocType(ItemId, u32),
    /// A trait's method or associated function (`Store::load`, `T::zero`):
    /// the trait and the function's index among the trait's items.
    TraitMethod(ItemId, u32),
    /// `Self` as a type: the trait or the `impl` it is written in.
    SelfTy(ItemId),
}

/// A file read and parsed, with its module's place in the program.
pub(crate) struct LoadedModule {
    pub path: Path,
    pub file: String,
    /// The line of its `mod` item in the parent's file; 0 for the root.
    pub mod_line: usize,
    pub ast: Module,
}

/// Where an item came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemMeta {
    /// The file, as the loader reached it.
    pub file: String,
    /// The module the item is written in.
    pub module: Path,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalInfo {
    pub name: String,
    pub line: usize,
    /// It is what an arm's name is in the arm's guard ([`Program::
    /// guard_names`]).
    pub guard: bool,
}

/// Every item of every file, with its names resolved.
#[derive(Debug, Clone, Default)]
pub struct Program {
    /// Items in load order, flattened out of their modules. `mod` and
    /// `use` are consumed by loading and resolving, so they are not
    /// here. An `impl` has its type's path.
    pub items: Vec<(Path, Item)>,
    /// The root module's file, which a program with no items has no
    /// item to name it by.
    pub root_file: String,
    /// One per item.
    pub meta: Vec<ItemMeta>,
    /// The line of each module's `mod` item in its parent's file, which
    /// puts a module's items where the item stands (tests run in that
    /// order, section 11). The root has none.
    pub mod_lines: HashMap<Path, usize>,
    /// What each name stands for, by the node that holds it: a path
    /// expression, a struct literal, a type, a path or variant pattern.
    /// A `Bind` pattern has an entry too when its name is a unit variant
    /// or a `const` in scope: it then matches that value and binds
    /// nothing (it has no entry in `bindings`).
    pub uses: HashMap<ExprId, Def>,
    /// The local each binding site declares, by the site's id: a
    /// parameter, `self`, a `let`, a loop variable, a name in a pattern.
    pub bindings: HashMap<ExprId, LocalId>,
    pub locals: Vec<LocalInfo>,
    /// The struct or enum each `impl` item adds methods to.
    pub impl_type: HashMap<ItemId, ItemId>,
    /// Methods and associated functions by type and name. A trait
    /// `impl`'s are not here: they are found by type and trait (`impls`).
    pub(crate) methods: HashMap<(ItemId, String), Def>,
    /// The methods of a slice, by name: the prelude's (section 25).
    pub(crate) slice_methods: HashMap<String, Def>,
    /// Every `impl`, in item order.
    pub impls: Vec<ImplInfo>,
    /// The type parameters each item declares, in the order of the index
    /// in `Def::TypeParam`, with their bounds.
    pub type_params: HashMap<ItemId, Vec<TypeParamInfo>>,
    /// Bounds a `where` clause puts on something other than a parameter
    /// of its own item: a projection (`S::Key: Eq`), or an outer parameter
    /// (a method's word about its `impl`'s `T`).
    pub where_bounds: Vec<WhereBound>,
    /// What a projection is a projection of, by the type or the path that
    /// names it: `S::Key` is `Def::AssocType` in `uses` and the parameter
    /// `S` (or `Self`) here; `T::zero` is `Def::TraitMethod` and `T`.
    pub assoc_of: HashMap<ExprId, Def>,
    /// The crates named to the compiler (section 27). Each one's modules
    /// have paths that begin with its name, which no name of the root
    /// module may be, so a path's first name tells a crate's item.
    pub crates: Vec<String>,
    /// The `Fn` bounds (section 24), inline and in `where` clauses.
    pub fn_bounds: Vec<FnBoundInfo>,
    /// The locals each closure declares, its parameters and every binding
    /// in its body, by the closure expression's id: those from the first
    /// to the one before the second. Locals are numbered as the walk
    /// meets them, so any other local a closure's body names is one it
    /// captures from the function around it.
    pub closure_locals: HashMap<ExprId, (LocalId, LocalId)>,
    /// The names of an arm with a guard, by its pattern's id: the local
    /// each is in the arm, and the one it is in the guard. A guard only
    /// looks at what the arm will take, and the exclusivity check tells
    /// from a local's uses how long its view lasts, so with one local for
    /// both the arm's uses would keep the guard's view alive.
    pub guard_names: HashMap<ExprId, Vec<(LocalId, LocalId)>>,
}

/// `F: Fn(Word) -> bool`: an `Fn` bound on a type parameter.
#[derive(Debug, Clone, PartialEq)]
pub struct FnBoundInfo {
    /// The item whose generics or `where` clause holds the bound, and
    /// its method, as in `WhereBound`: the bound holds in that code.
    pub owner: ItemId,
    pub method: Option<usize>,
    /// The bounded parameter, `Def::TypeParam`: the owner's own, or (in a
    /// method's `where`) its `impl`'s.
    pub param: Def,
    /// As written; the types in it are resolved, under their ids.
    pub bound: FnBound,
}

/// An `impl` block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImplInfo {
    pub item: ItemId,
    /// The trait, for `impl Trait for Type`.
    pub trait_: Option<ItemId>,
    /// The `impl`'s own type parameters, which `type_params` has too.
    pub generics: Vec<TypeParamInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeParamInfo {
    pub name: String,
    pub line: usize,
    /// The traits that bound it, written inline or in a `where` clause of
    /// the item that declares it.
    pub bounds: Vec<ItemId>,
    /// The method that declares it, as an index in an `impl`'s methods or
    /// a trait's items; `None` for the item's own.
    pub method: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WhereBound {
    pub owner: ItemId,
    /// The bounded type, whose path `uses` has.
    pub ty: ExprId,
    pub bounds: Vec<ItemId>,
    /// The method whose `where` it is, as in `TypeParamInfo::method`:
    /// such a bound holds in that method's body only.
    pub method: Option<usize>,
}

/// The path the prelude's module has, and its file.
pub(crate) const PRELUDE: &str = "prelude";

impl Program {
    /// The method or associated function `name` of a struct or enum.
    pub fn method(&self, ty: ItemId, name: &str) -> Option<Def> {
        self.methods.get(&(ty, name.to_string())).copied()
    }

    pub fn slice_method(&self, name: &str) -> Option<Def> {
        self.slice_methods.get(name).copied()
    }

    /// Whether item `id` is a crate's, not the program's or the prelude's.
    pub fn in_crate(&self, id: ItemId) -> bool {
        self.meta[id.0].module.first().is_some_and(|m| self.crates.contains(m))
    }

    /// An item's path as a symbol spells it (sections 6 and 27): its names
    /// joined by `.`, except that a crate's name, first, is followed by
    /// `crate_mark`.
    pub fn spelled(&self, path: &[String], crate_mark: &str) -> String {
        match path.split_first() {
            Some((first, rest)) if self.crates.contains(first) => {
                format!("{first}{crate_mark}{}", rest.join("."))
            }
            _ => path.join("."),
        }
    }
}

// --- what the program declares ------------------------------------------------

/// The builtins `builtin::NAME` reaches (docs/tryst.md section 9).
const BUILTINS: &[&str] = &[
    "abs", "min", "max", "divr", "remr", "tmul", "tsum", "tcons", "tany", "tabs", "tlut", "tex",
    "tins", "lzt", "tzt", "nzt", "band", "bor", "bxor", "bsh", "sys", "fsqrt", "fma", "fmin",
    "fmax", "fclass", "fround", "trits", "float", "lr", "sc", "cas", "amoswap", "amoadd", "amomin",
    "amomax", "amotlut", "load", "store", "addr", "addr_mut", "take", "put", "copy", "size",
    "slice", "bsum", "csrr",
];

/// The refusal of a register name where a name goes (section 2): a root
/// item's name is its assembly symbol, and a crate's begins its symbols.
pub(crate) fn register_name(name: &str) -> Option<String> {
    // Exact case, as Trice's rule is: `Zero` and `S1` are names.
    (name.bytes().all(|b| !b.is_ascii_uppercase()) && Operands::reg(name).is_ok())
        .then(|| format!("`{name}` is a register name, so it cannot name anything"))
}

/// Whether `name` is in scope everywhere, in either namespace, without
/// the prelude: a primitive type or a panicking function.
pub(crate) fn is_built_in(name: &str) -> bool {
    built_in(name, Ns::Type).is_some() || built_in(name, Ns::Value).is_some()
}

/// Names in scope everywhere, below a module's own: the primitive types
/// and the panicking functions (section 9). The library written in Tryst
/// (section 17) is the module `prelude`, below these.
fn built_in(name: &str, ns: Ns) -> Option<Def> {
    Some(match (ns, name) {
        (Ns::Type, "bool") => Def::Prim(Prim::Bool),
        (Ns::Type, "Trit") => Def::Prim(Prim::Trit),
        (Ns::Type, "Tryte") => Def::Prim(Prim::Tryte),
        (Ns::Type, "Word") => Def::Prim(Prim::Word),
        (Ns::Type, "DWord") => Def::Prim(Prim::DWord),
        (Ns::Type, "Float") => Def::Prim(Prim::Float),
        (Ns::Value, "panic") => Def::Builtin("panic"),
        (Ns::Value, "assert") => Def::Builtin("assert"),
        (Ns::Value, "assert_eq") => Def::Builtin("assert_eq"),
        (Ns::Value, "debug_assert") => Def::Builtin("debug_assert"),
        (Ns::Value, "debug_assert_eq") => Def::Builtin("debug_assert_eq"),
        (Ns::Value, _) => Def::Builtin(form(name)?),
        _ => return None,
    })
}

/// A module has two namespaces, as in Rust: types (struct, enum, module)
/// and values (fn, extern fn, const, static). An enum variant imported
/// with `use` is in both.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Ns {
    Type,
    Value,
}

fn ns_of(target: Target) -> Ns {
    match target {
        Target::Module(_)
        | Target::Def(Def::Struct(_) | Def::Enum(_) | Def::Prim(_) | Def::Trait(_)) => Ns::Type,
        Target::Def(_) => Ns::Value,
    }
}

const ONLY_SYNC: &str = "an `unsafe impl` is only for `Sync`: `unsafe impl Sync for T {}`";
const SELF_OUTSIDE: &str = "`Self` is only available inside a trait or an impl";

/// Symbols the start code defines (section 6): a root definition may
/// not take them; an `extern fn` may declare one.
const START_SYMBOLS: &[&str] = &["_start", "putc", "tryst_panic", "tryst_brk", "tryst_write"];

#[derive(Debug, Clone, Copy)]
enum Target {
    Module(usize),
    Def(Def),
}

/// A name a module declares or imports.
#[derive(Debug, Clone, Copy)]
struct Decl {
    target: Target,
    public: bool,
    /// The module it is written in.
    module: usize,
    line: usize,
}

#[derive(Default)]
struct ModuleScope {
    path: Path,
    file: String,
    /// The root module of its crate, where its `use` paths start: the
    /// program's (0), a crate's, or the prelude, which is its own.
    root: usize,
    /// Items and submodules the module declares: what a path through
    /// the module reaches.
    names: HashMap<(Ns, String), Decl>,
    /// Names its `use` items bring in: seen from inside the module only.
    imports: HashMap<(Ns, String), Decl>,
}

struct MethodDecl {
    def: Def,
    public: bool,
    module: usize,
    line: usize,
}

/// What a path must stand for where it is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Want {
    Value,
    Type,
    /// A struct, or an enum variant: before `{` in a literal or pattern.
    Adt,
    /// An enum variant: before `(` in a pattern.
    Variant,
    /// A pattern that is a path alone: a variant, or a `Trit` value.
    UnitPattern,
    /// A trait: a bound, or the trait of an `impl`.
    Trait,
}

/// Where a path has got to.
#[derive(Debug, Clone, Copy)]
enum Cursor {
    Module(usize),
    Def(Def),
}

mod generics;
mod impls;

type R<T> = Result<T, Error>;

struct Resolver {
    mods: Vec<ModuleScope>,
    /// The name of each item, for messages.
    item_names: Vec<String>,
    /// Each variant's name, and whether it carries no data.
    enum_variants: HashMap<ItemId, Vec<(String, bool)>>,
    impl_type: HashMap<ItemId, ItemId>,
    /// Set while an array length is walked: no local may be read.
    const_ctx: bool,
    methods: HashMap<(ItemId, String), MethodDecl>,
    slice_methods: HashMap<String, Def>,
    uses: HashMap<ExprId, Def>,
    bindings: HashMap<ExprId, LocalId>,
    locals: Vec<LocalInfo>,
    /// Where the walk is: the module and its file.
    cur_mod: usize,
    file: String,
    /// The names in scope in the body being walked, innermost last.
    scopes: Vec<(String, LocalId)>,
    /// The prelude's files, which every module reads below its own names
    /// and imports (section 17), and each reads the others' the same way.
    prelude: Vec<usize>,
    /// Each crate named to the compiler, and its root module (section 27).
    crates: HashMap<String, usize>,
    /// The module of each item.
    item_mod: Vec<usize>,
    /// What each trait declares, by item index (`Def::TraitMethod`,
    /// `Def::AssocType`).
    trait_members: HashMap<ItemId, Vec<TraitMember>>,
    /// The type parameters in scope, innermost last, and the trait bounds
    /// that apply to them.
    tparams: Vec<(String, Def)>,
    scope_bounds: Vec<(Def, ItemId)>,
    /// What `Self` is, inside a trait or an `impl`, and the struct or enum
    /// an `impl` is for.
    self_ctx: Option<SelfCtx>,
    self_adt: Option<ItemId>,
    impls: Vec<ImplInfo>,
    type_params: HashMap<ItemId, Vec<TypeParamInfo>>,
    where_bounds: Vec<WhereBound>,
    assoc_of: HashMap<ExprId, Def>,
    fn_bounds: Vec<FnBoundInfo>,
    closure_locals: HashMap<ExprId, (LocalId, LocalId)>,
    guard_names: HashMap<ExprId, Vec<(LocalId, LocalId)>>,
}

/// One item of a trait.
struct TraitMember {
    name: String,
    def: Def,
    /// A method with no default body, or an associated type: every `impl`
    /// must give it.
    required: bool,
}

#[derive(Clone, Copy)]
enum SelfCtx {
    Trait(ItemId),
    Impl(ItemId),
}

/// Names declared, with what the declarer wrote about it.
struct Declared {
    items: Vec<(Path, Item)>,
    item_mod: Vec<usize>,
    uses: Vec<(usize, Vec<String>, usize)>,
    impls: Vec<(ItemId, usize)>,
}

pub(crate) fn resolve(modules: Vec<LoadedModule>, crates: Vec<String>) -> R<Program> {
    let mut r = Resolver {
        mods: Vec::new(),
        item_names: Vec::new(),
        enum_variants: HashMap::new(),
        impl_type: HashMap::new(),
        const_ctx: false,
        methods: HashMap::new(),
        slice_methods: HashMap::new(),
        uses: HashMap::new(),
        bindings: HashMap::new(),
        locals: Vec::new(),
        cur_mod: 0,
        file: String::new(),
        scopes: Vec::new(),
        prelude: Vec::new(),
        crates: HashMap::new(),
        item_mod: Vec::new(),
        trait_members: HashMap::new(),
        tparams: Vec::new(),
        scope_bounds: Vec::new(),
        self_ctx: None,
        self_adt: None,
        impls: Vec::new(),
        type_params: HashMap::new(),
        where_bounds: Vec::new(),
        assoc_of: HashMap::new(),
        fn_bounds: Vec::new(),
        closure_locals: HashMap::new(),
        guard_names: HashMap::new(),
    };
    r.prelude = (0..modules.len()).filter(|&i| modules[i].path == [PRELUDE]).collect();
    for name in &crates {
        let root = modules.iter().position(|m| m.path == [name.as_str()]);
        r.crates.insert(name.clone(), root.expect("the loader loads each crate's root"));
    }
    let root_file = modules[0].file.clone();
    let mod_lines = modules.iter().map(|m| (m.path.clone(), m.mod_line)).collect();
    let d = r.declare(modules)?;
    r.item_mod = d.item_mod;
    r.import(&d.uses)?;
    let mut items = d.items;
    r.collect_impls(&mut items, &d.impls)?;
    for (i, (_, item)) in items.iter().enumerate() {
        r.walk_item(ItemId(i), item)?;
    }
    r.check_symbols(&items, &r.item_mod.clone())?;
    let meta = r
        .item_mod
        .iter()
        .map(|&m| ItemMeta { file: r.mods[m].file.clone(), module: r.mods[m].path.clone() })
        .collect();
    let methods = r.methods.into_iter().map(|(k, m)| (k, m.def)).collect();
    Ok(Program {
        items,
        root_file,
        meta,
        mod_lines,
        uses: r.uses,
        bindings: r.bindings,
        locals: r.locals,
        impl_type: r.impl_type,
        methods,
        slice_methods: r.slice_methods,
        impls: r.impls,
        type_params: r.type_params,
        where_bounds: r.where_bounds,
        assoc_of: r.assoc_of,
        crates,
        fn_bounds: r.fn_bounds,
        closure_locals: r.closure_locals,
        guard_names: r.guard_names,
    })
}

impl Resolver {
    fn err<T>(&self, line: usize, message: impl Into<String>) -> R<T> {
        Err(Error::new(&self.file, line, message.into()))
    }

    /// Identifiers may not be register names: a root item's name is its
    /// assembly symbol (section 2).
    fn check_ident(&self, name: &str, line: usize) -> R<()> {
        if let Some(refusal) = register_name(name) {
            return self.err(line, refusal);
        }
        Ok(())
    }

    fn check_item_name(&self, name: &str, line: usize, target: Target) -> R<()> {
        self.check_ident(name, line)?;
        if name == "builtin" {
            return self
                .err(line, "`builtin` names the builtins and may not name an item or a module");
        }
        // A primitive type's name may not name a type, nor a builtin
        // function's a function; `print` and the other forms may be hidden,
        // as a name of the prelude is.
        let is_fn = matches!(target, Target::Def(Def::Fn(_))) && form(name).is_none();
        let ns = ns_of(target);
        if built_in(name, ns).is_some() && (ns == Ns::Type || is_fn) {
            return self
                .err(line, format!("`{name}` is a built-in name and may not be redeclared"));
        }
        Ok(())
    }

    fn check_unique<'a>(&self, what: &str, names: impl Iterator<Item = (&'a str, usize)>) -> R<()> {
        let mut seen: Vec<&str> = Vec::new();
        for (name, line) in names {
            // A method may have a register's name (see `check_trait_items`).
            if what != "method" {
                self.check_ident(name, line)?;
            }
            if seen.contains(&name) {
                return self.err(line, format!("{what} `{name}` is declared twice"));
            }
            seen.push(name);
        }
        Ok(())
    }

    /// Phase one: give every item an id and every module its names.
    fn declare(&mut self, modules: Vec<LoadedModule>) -> R<Declared> {
        let index: HashMap<Path, usize> =
            modules.iter().enumerate().map(|(i, m)| (m.path.clone(), i)).collect();
        for m in &modules {
            let root = match m.path.first() {
                // Its files are one module, and `use` starts at the first.
                Some(first) if first == PRELUDE => self.prelude[0],
                Some(first) => self.crates.get(first).copied().unwrap_or(0),
                None => 0,
            };
            self.mods.push(ModuleScope {
                path: m.path.clone(),
                file: m.file.clone(),
                root,
                ..Default::default()
            });
        }
        let mut d = Declared {
            items: Vec::new(),
            item_mod: Vec::new(),
            uses: Vec::new(),
            impls: Vec::new(),
        };
        for (mi, m) in modules.into_iter().enumerate() {
            self.cur_mod = mi;
            self.file = m.file;
            for item in m.ast.items {
                let id = ItemId(d.items.len());
                let (name, public, line, def) = match &item {
                    Item::Mod { name, public, line } => {
                        let mut child = m.path.clone();
                        child.push(name.clone());
                        let target = Target::Module(index[&child]);
                        self.add_name(name, target, *public, *line)?;
                        continue;
                    }
                    Item::Use { path, line } => {
                        d.uses.push((mi, path.clone(), *line));
                        continue;
                    }
                    Item::Impl(i) => {
                        self.item_names.push(impl_label(&i.self_ty));
                        d.impls.push((id, mi));
                        d.item_mod.push(mi);
                        d.items.push((m.path.clone(), item));
                        continue;
                    }
                    Item::Trait(t) => {
                        self.check_trait_items(t)?;
                        self.trait_members.insert(id, members_of(id, t));
                        (t.name.clone(), t.public, t.line, Def::Trait(id))
                    }
                    Item::Fn(f) => (f.name.clone(), f.public, f.line, Def::Fn(id)),
                    Item::Extern(f) => (f.name.clone(), f.public, f.line, Def::Fn(id)),
                    Item::Struct(s) => {
                        self.check_unique(
                            "field",
                            s.fields.iter().map(|f| (f.name.as_str(), f.line)),
                        )?;
                        (s.name.clone(), s.public, s.line, Def::Struct(id))
                    }
                    Item::Enum(e) => {
                        self.check_variants(e)?;
                        let names = e
                            .variants
                            .iter()
                            .map(|v| (v.name.clone(), matches!(v.kind, VariantKind::Unit)))
                            .collect();
                        self.enum_variants.insert(id, names);
                        (e.name.clone(), e.public, e.line, Def::Enum(id))
                    }
                    Item::Const(c) => (c.name.clone(), c.public, c.line, Def::Const(id)),
                    Item::Static(s) => (s.name.clone(), s.public, s.line, Def::Static(id)),
                };
                self.add_name(&name, Target::Def(def), public, line)?;
                let mut path = m.path.clone();
                path.push(name.clone());
                self.item_names.push(name);
                d.item_mod.push(mi);
                d.items.push((path, item));
            }
        }
        Ok(d)
    }

    /// A trait's items are each declared once: a method or an associated type.
    fn check_trait_items(&self, t: &TraitDef) -> R<()> {
        let mut seen: Vec<&str> = Vec::new();
        for item in &t.items {
            let (what, name, line) = match item {
                TraitItem::Fn(f) => ("method", f.name.as_str(), f.line),
                TraitItem::Type { name, line } => ("associated type", name.as_str(), *line),
            };
            // A method's symbol is under its type's (section 6), never its
            // name alone, so it may be a register's name, as `Sum::zero` is.
            if matches!(item, TraitItem::Type { .. }) {
                self.check_ident(name, line)?;
            }
            if seen.contains(&name) {
                return self.err(line, format!("{what} `{name}` is declared twice"));
            }
            seen.push(name);
        }
        Ok(())
    }

    fn check_variants(&self, e: &EnumDef) -> R<()> {
        self.check_unique("variant", e.variants.iter().map(|v| (v.name.as_str(), v.line)))?;
        for v in &e.variants {
            if let VariantKind::Struct(fields) = &v.kind {
                self.check_unique("field", fields.iter().map(|f| (f.name.as_str(), f.line)))?;
            }
        }
        Ok(())
    }

    fn add_name(&mut self, name: &str, target: Target, public: bool, line: usize) -> R<()> {
        self.check_item_name(name, line, target)?;
        let here = self.cur_mod;
        let decl = Decl { target, public, module: here, line };
        if let Some(old) = self.mods[here].names.insert((ns_of(target), name.to_string()), decl) {
            return self.err(
                line,
                format!("`{name}` is already declared in this module, on line {}", old.line),
            );
        }
        Ok(())
    }

    /// Phase two: `use` items, each a path from the root to a declared
    /// name. Only declared names can be reached, so `use` items never
    /// depend on each other and may form cycles between modules. The
    /// last segment may also be a variant of an enum (`use shapes::Shape::Dot`).
    fn import(&mut self, uses: &[(usize, Vec<String>, usize)]) -> R<()> {
        for (mi, path, line) in uses {
            self.cur_mod = *mi;
            self.file = self.mods[*mi].file.clone();
            let (name, init) = path.split_last().expect("a use path has a segment");
            // A path starts at its crate's root: the program's, a crate's,
            // or the prelude's, which is its own.
            let start = self.mods[*mi].root;
            let mut cur = Cursor::Module(start);
            for (i, seg) in init.iter().enumerate() {
                let shown = path[..=i].join("::");
                cur = match cur {
                    // A first segment the root does not have may name a
                    // crate given to the compiler (section 27).
                    Cursor::Module(m) if i == 0 => {
                        match self.lookup_in_module(m, seg, Ns::Type, &shown, *line)? {
                            Some(c) => c,
                            None if seg == PRELUDE => {
                                return self.err(*line, crate::error::PRELUDE_UNNAMED);
                            }
                            None => match self.crates.get(seg) {
                                Some(&root) => Cursor::Module(root),
                                None => {
                                    let place = format!("in {}", self.module_name(start));
                                    let refusal = crate::error::another_crate(seg, &place);
                                    return self.err(*line, refusal);
                                }
                            },
                        }
                    }
                    Cursor::Module(m) => self.in_module(m, seg, Ns::Type, &shown, *line)?,
                    Cursor::Def(_) => {
                        return self.err(
                            *line,
                            format!(
                                "cannot import `{shown}`: only items of modules can be imported"
                            ),
                        );
                    }
                };
            }
            let shown = path.join("::");
            let found: Vec<(Ns, Target)> = match cur {
                Cursor::Module(m) => {
                    let mut found = Vec::new();
                    let mut private = None;
                    for ns in [Ns::Type, Ns::Value] {
                        // A private name in one namespace does not hide a
                        // visible one in the other.
                        match self.lookup_in_module(m, name, ns, &shown, *line) {
                            Ok(Some(Cursor::Module(x))) => found.push((ns, Target::Module(x))),
                            Ok(Some(Cursor::Def(d))) => found.push((ns, Target::Def(d))),
                            Ok(None) => {}
                            Err(e) => private = Some(e),
                        }
                    }
                    if found.is_empty() {
                        return Err(private.unwrap_or_else(|| {
                            Error::new(
                                &self.file,
                                *line,
                                format!(
                                    "`{shown}`: there is no `{name}` in {}",
                                    self.module_name(m)
                                ),
                            )
                        }));
                    }
                    found
                }
                Cursor::Def(Def::Enum(t)) => {
                    let Some(i) = self.variant_index(t, name) else {
                        return self.err(
                            *line,
                            format!("cannot import `{shown}`: only a variant of an enum can be imported from it"),
                        );
                    };
                    let v = Target::Def(Def::Variant(t, i));
                    vec![(Ns::Type, v), (Ns::Value, v)]
                }
                Cursor::Def(_) => {
                    return self.err(
                        *line,
                        format!("cannot import `{shown}`: only items of modules can be imported"),
                    );
                }
            };
            for (ns, target) in found {
                let decl = Decl { target, public: false, module: *mi, line: *line };
                let scope = &mut self.mods[*mi];
                let key = (ns, name.clone());
                if let Some(old) = scope.names.get(&key).or_else(|| scope.imports.get(&key)) {
                    let old_line = old.line;
                    return self.err(
                        *line,
                        format!("`{name}` is already declared in this module, on line {old_line}"),
                    );
                }
                scope.imports.insert(key, decl);
            }
        }
        Ok(())
    }

    // --- paths ---------------------------------------------------------------

    fn module_name(&self, m: usize) -> String {
        let path = &self.mods[m].path;
        match path.split_first() {
            None => "the root module".into(),
            Some((c, [])) if self.crates.contains_key(c) => format!("crate `{c}`"),
            Some((c, inner)) if self.crates.contains_key(c) => {
                format!("module `{}` of crate `{c}`", inner.join("::"))
            }
            Some(_) => format!("module `{}`", path.join("::")),
        }
    }

    /// Is something written in module `decl_module` (and `public` or
    /// not) usable from where the walk is? A private item belongs to its
    /// module and the modules inside it.
    fn visible(&self, public: bool, decl_module: usize) -> bool {
        public || self.mods[self.cur_mod].path.starts_with(&self.mods[decl_module].path)
    }

    /// `seg` in module `m`'s namespace `ns`, as a path through the
    /// module reaches it: `None` when it has no such name, an error when
    /// the name is private.
    fn lookup_in_module(
        &self,
        m: usize,
        seg: &str,
        ns: Ns,
        shown: &str,
        line: usize,
    ) -> R<Option<Cursor>> {
        let Some(decl) = self.mods[m].names.get(&(ns, seg.to_string())) else {
            return Ok(None);
        };
        if !self.visible(decl.public, decl.module) {
            return self
                .err(line, format!("`{shown}` is private to {}", self.module_name(decl.module)));
        }
        Ok(Some(match decl.target {
            Target::Module(m) => Cursor::Module(m),
            Target::Def(d) => Cursor::Def(d),
        }))
    }

    fn in_module(&self, m: usize, seg: &str, ns: Ns, shown: &str, line: usize) -> R<Cursor> {
        match self.lookup_in_module(m, seg, ns, shown, line)? {
            Some(c) => Ok(c),
            None => {
                self.err(line, format!("`{shown}`: there is no `{seg}` in {}", self.module_name(m)))
            }
        }
    }

    /// A name with no path before it, in the first of `nss` that has it:
    /// this module's own, then what it imports, then the prelude.
    fn head_def(&self, name: &str, nss: &[Ns]) -> Option<Cursor> {
        if name == "Self"
            && nss.contains(&Ns::Type)
            && let Some(t) = self.self_adt
        {
            // `Self::new()`, `Self { .. }` and `Self::Variant` in an `impl`
            // name the type it is for.
            return Some(Cursor::Def(if self.enum_variants.contains_key(&t) {
                Def::Enum(t)
            } else {
                Def::Struct(t)
            }));
        }
        let scope = &self.mods[self.cur_mod];
        for &ns in nss {
            let key = (ns, name.to_string());
            if let Some(decl) = scope.names.get(&key).or_else(|| scope.imports.get(&key)) {
                return Some(match decl.target {
                    Target::Module(m) => Cursor::Module(m),
                    Target::Def(d) => Cursor::Def(d),
                });
            }
            if let Some(d) = built_in(name, ns) {
                return Some(Cursor::Def(d));
            }
            // What is not `pub` there is the prelude's alone.
            let inside = self.prelude.contains(&self.cur_mod);
            let found = self.prelude.iter().find_map(|&p| {
                let own = self.mods[p].names.get(&key).filter(|d| inside || d.public);
                own.or_else(|| self.mods[p].imports.get(&key))
            });
            if let Some(decl) = found {
                return Some(match decl.target {
                    Target::Module(m) => Cursor::Module(m),
                    Target::Def(d) => Cursor::Def(d),
                });
            }
            // A crate given to the compiler, below every other name, so
            // that naming one never changes what a program's names mean.
            if ns == Ns::Type
                && let Some(&root) = self.crates.get(name)
            {
                return Some(Cursor::Module(root));
            }
        }
        None
    }

    fn variant_index(&self, ty: ItemId, name: &str) -> Option<usize> {
        self.enum_variants.get(&ty)?.iter().position(|(n, _)| n == name)
    }

    /// The variant or function `seg` of a struct or enum.
    fn member(&self, ty: ItemId, seg: &str, shown: &str, line: usize) -> R<Def> {
        if let Some(i) = self.variant_index(ty, seg) {
            return Ok(Def::Variant(ty, i));
        }
        match self.methods.get(&(ty, seg.to_string())) {
            Some(m) if self.visible(m.public, m.module) => Ok(m.def),
            Some(m) => {
                self.err(line, format!("`{shown}` is private to {}", self.module_name(m.module)))
            }
            None => {
                let name = &self.item_names[ty.0];
                // `Noisy::drop(inout x)`: what it was meant to do has a name.
                let hint = if seg == "drop" { ": to drop `x` now, write `drop(x)`" } else { "" };
                self.err(line, format!("`{name}` has no variant or function `{seg}`{hint}"))
            }
        }
    }

    /// The method or associated function `seg` of a trait (`Store::load`).
    fn trait_fn(&self, tr: ItemId, seg: &str, shown: &str, line: usize) -> R<Def> {
        match self.trait_members[&tr].iter().find(|m| m.name == seg) {
            Some(TraitMember { def: def @ Def::TraitMethod(..), .. }) => Ok(*def),
            Some(_) => self.err(line, format!("`{shown}` is an associated type, not a function")),
            None => self.err(line, format!("`{}` has no function `{seg}`", self.item_names[tr.0])),
        }
    }

    fn lookup_local(&self, name: &str) -> Option<LocalId> {
        self.scopes.iter().rev().find(|(n, _)| n == name).map(|(_, l)| *l)
    }

    /// What `path` stands for, and whether that is what `want` asks.
    fn resolve_path(&self, path: &[String], want: Want, line: usize) -> R<Def> {
        let shown = path.join("::");
        if let [name] = path
            && want == Want::Value
        {
            if let Some(l) = self.lookup_local(name) {
                if self.const_ctx {
                    return self.err(line, "an array length must be a constant");
                }
                return Ok(Def::Local(l));
            }
            if name == "self" {
                return self.err(line, "`self` is only available inside a method");
            }
        }
        if path[0] == "builtin" {
            return self.builtin(path, want, line);
        }
        let nss = want_ns(want);
        let first_nss: &[Ns] = if path.len() == 1 { nss } else { &[Ns::Type] };
        let Some(mut cur) = self.head_def(&path[0], first_nss) else {
            if path[0] == "Self" {
                return self.err(line, SELF_OUTSIDE);
            }
            // A feature section 12 lists, when the program has no item
            // of the name itself.
            if let Some(refusal) = crate::error::missing_name(&path[0]) {
                return self.err(line, refusal);
            }
            return self.err(line, format!("unknown name `{}`", path[0]));
        };
        for (i, seg) in path.iter().enumerate().skip(1) {
            let so_far = path[..=i].join("::");
            let last = i + 1 == path.len();
            cur = match cur {
                Cursor::Module(m) => {
                    let mut found = None;
                    for &ns in if last { nss } else { &[Ns::Type][..] } {
                        found = self.lookup_in_module(m, seg, ns, &so_far, line)?;
                        if found.is_some() {
                            break;
                        }
                    }
                    match found {
                        Some(c) => c,
                        None => {
                            return self.err(
                                line,
                                format!(
                                    "`{so_far}`: there is no `{seg}` in {}",
                                    self.module_name(m)
                                ),
                            );
                        }
                    }
                }
                Cursor::Def(Def::Prim(p)) if p != Prim::Trit => {
                    return self.err(
                        line,
                        format!(
                            "`{}` has no associated items, so `{so_far}` is not a path",
                            path[i - 1]
                        ),
                    );
                }
                Cursor::Def(Def::Struct(t) | Def::Enum(t)) => {
                    Cursor::Def(self.member(t, seg, &so_far, line)?)
                }
                Cursor::Def(Def::Trait(t)) => Cursor::Def(self.trait_fn(t, seg, &so_far, line)?),
                Cursor::Def(Def::Prim(Prim::Trit)) => Cursor::Def(match seg.as_str() {
                    "Neg" => Def::Builtin("Trit::Neg"),
                    "Zero" => Def::Builtin("Trit::Zero"),
                    "Pos" => Def::Builtin("Trit::Pos"),
                    _ => {
                        return self.err(
                            line,
                            format!("`{so_far}`: a Trit is Trit::Neg, Trit::Zero or Trit::Pos"),
                        );
                    }
                }),
                Cursor::Def(_) => {
                    return self.err(
                        line,
                        format!(
                            "`{}` is not a module or a type, so `{so_far}` is not a path",
                            path[..i].join("::")
                        ),
                    );
                }
            };
        }
        let Cursor::Def(def) = cur else {
            return self.err(line, format!("`{shown}` is a module, not {}", describe(want)));
        };
        let ok = match want {
            Want::Value => {
                !matches!(def, Def::Struct(_) | Def::Enum(_) | Def::Prim(_) | Def::Trait(_))
            }
            Want::Type => matches!(def, Def::Struct(_) | Def::Enum(_) | Def::Prim(_)),
            Want::Trait => matches!(def, Def::Trait(_)),
            Want::Adt => matches!(def, Def::Struct(_) | Def::Variant(..)),
            Want::Variant => matches!(def, Def::Variant(..)),
            Want::UnitPattern => {
                matches!(def, Def::Variant(..))
                    || matches!(def, Def::Builtin(n) if n.starts_with("Trit::"))
            }
        };
        if !ok {
            return self.err(line, format!("`{shown}` is not {}", describe(want)));
        }
        Ok(def)
    }

    fn builtin(&self, path: &[String], want: Want, line: usize) -> R<Def> {
        let shown = path.join("::");
        if want != Want::Value || path.len() != 2 {
            return self.err(line, format!("`{shown}` is not {}", describe(want)));
        }
        match BUILTINS.iter().find(|b| **b == path[1]) {
            Some(b) => Ok(Def::Builtin(b)),
            None => self.err(line, format!("unknown builtin `{shown}`")),
        }
    }

    // --- symbols -------------------------------------------------------------

    /// A symbol is a root `fn` or `static`'s name, or any `extern fn`'s:
    /// the assembly name. A definition may share it with nothing; two
    /// `extern fn` may share it only with identical signatures, since
    /// they declare one thing (section 6).
    fn check_symbols(&mut self, items: &[(Path, Item)], item_mod: &[usize]) -> R<()> {
        // symbol -> (the definition or declaration's item, is a definition)
        let mut seen: HashMap<&str, (usize, bool)> = HashMap::new();
        for (i, (_, item)) in items.iter().enumerate() {
            let (name, line, is_def) = match item {
                Item::Fn(f) if item_mod[i] == 0 => (&f.name, f.line, true),
                // An `extern static` declares data, as an `extern fn` code.
                Item::Static(st) if st.init.is_none() => (&st.name, st.line, false),
                Item::Static(st) if item_mod[i] == 0 => (&st.name, st.line, true),
                Item::Extern(f) => (&f.name, f.line, false),
                _ => continue,
            };
            self.cur_mod = item_mod[i];
            self.file = self.mods[item_mod[i]].file.clone();
            let data = matches!(item, Item::Static(_)) && !is_def;
            if (is_def || data) && START_SYMBOLS.contains(&name.as_str()) {
                return self.err(
                    line,
                    format!(
                        "`{name}` is a symbol of the start code: only an `extern fn` may declare it"
                    ),
                );
            }
            let Some(&(j, was_def)) = seen.get(name.as_str()) else {
                seen.insert(name, (i, is_def));
                continue;
            };
            let there = format!("{}:{}", self.mods[item_mod[j]].file, item_line(&items[j].1));
            if is_def || was_def {
                return self.err(
                    line,
                    format!("`{name}` is the assembly symbol `{name}`, which the item at {there} has too"),
                );
            }
            let alike = match (&items[j].1, item) {
                (Item::Extern(a), Item::Extern(b)) => self.same_signature(a, b),
                (Item::Static(a), Item::Static(b)) => self.same_type(&a.ty, &b.ty),
                _ => false,
            };
            if !alike {
                // The library's declarations come last, and are right.
                let (wrong, right) =
                    if self.prelude.contains(&item_mod[i]) { (j, i) } else { (i, j) };
                self.file = self.mods[item_mod[wrong]].file.clone();
                let there =
                    format!("{}:{}", self.mods[item_mod[right]].file, item_line(&items[right].1));
                let what = match &items[wrong].1 {
                    Item::Static(_) => "extern static",
                    _ => "extern fn",
                };
                return self.err(
                    item_line(&items[wrong].1),
                    format!("`{what} {name}` is declared at {there} with a different signature"),
                );
            }
        }
        Ok(())
    }

    fn same_signature(&self, a: &ExternFnDef, b: &ExternFnDef) -> bool {
        a.params.len() == b.params.len()
            && a.params.iter().zip(&b.params).all(|(x, y)| {
                x.mode == y.mode && x.mutable == y.mutable && self.same_type(&x.ty, &y.ty)
            })
            && match (&a.ret, &b.ret) {
                (None, None) => true,
                (Some(x), Some(y)) => self.same_type(x, y),
                _ => false,
            }
    }

    fn same_type(&self, a: &TypeExpr, b: &TypeExpr) -> bool {
        match (&a.kind, &b.kind) {
            (TypeKind::Unit, TypeKind::Unit) => true,
            (TypeKind::Path(_), TypeKind::Path(_)) => {
                self.uses.contains_key(&a.id) && self.uses.get(&a.id) == self.uses.get(&b.id)
            }
            (TypeKind::Array(x, n), TypeKind::Array(y, m)) => {
                self.same_type(x, y) && self.same_length(n, m)
            }
            (TypeKind::Slice(x), TypeKind::Slice(y)) => self.same_type(x, y),
            (TypeKind::Ptr { mutable: p, to: x }, TypeKind::Ptr { mutable: q, to: y }) => {
                p == q && self.same_type(x, y)
            }
            _ => false,
        }
    }

    /// Two array lengths written as the same number or the same constant.
    fn same_length(&self, a: &Expr, b: &Expr) -> bool {
        match (&a.kind, &b.kind) {
            (ExprKind::Int(x), ExprKind::Int(y)) => x == y,
            (ExprKind::Path(_), ExprKind::Path(_)) => {
                self.uses.contains_key(&a.id) && self.uses.get(&a.id) == self.uses.get(&b.id)
            }
            _ => false,
        }
    }

    // --- bodies --------------------------------------------------------------

    /// Walks an item's signature and body in its module and file.
    fn walk_item(&mut self, id: ItemId, item: &Item) -> R<()> {
        self.cur_mod = self.item_mod[id.0];
        self.file = self.mods[self.cur_mod].file.clone();
        self.item(id, item)
    }

    fn item(&mut self, id: ItemId, item: &Item) -> R<()> {
        self.scopes.clear();
        match item {
            Item::Fn(f) => self.with_generics(id, &f.generics, None, |r| r.function(f)),
            Item::Extern(f) => {
                self.check_unique("parameter", f.params.iter().map(|p| (p.name.as_str(), p.line)))?;
                for p in &f.params {
                    self.ty(&p.ty)?;
                }
                f.ret.as_ref().map_or(Ok(()), |t| self.ty(t))
            }
            Item::Struct(s) => self.with_generics(id, &s.generics, None, |r| {
                s.fields.iter().try_for_each(|f| r.ty(&f.ty))
            }),
            Item::Enum(e) => self.with_generics(id, &e.generics, None, |r| {
                for v in &e.variants {
                    match &v.kind {
                        VariantKind::Unit => {}
                        VariantKind::Tuple(tys) => tys.iter().try_for_each(|t| r.ty(t))?,
                        VariantKind::Struct(fields) => {
                            fields.iter().try_for_each(|f| r.ty(&f.ty))?
                        }
                    }
                }
                Ok(())
            }),
            Item::Const(c) => {
                self.ty(&c.ty)?;
                self.expr(&c.value)
            }
            Item::Static(s) => {
                self.ty(&s.ty)?;
                s.init.as_ref().map_or(Ok(()), |init| self.expr(init))
            }
            Item::Impl(i) => self.impl_body(id, i),
            Item::Trait(t) => self.trait_body(id, t),
            Item::Mod { .. } | Item::Use { .. } => unreachable!("consumed by declare"),
        }
    }

    /// A new local for a binding site.
    fn bind(&mut self, name: &str, id: ExprId, line: usize) -> R<LocalId> {
        self.check_ident(name, line)?;
        let local = LocalId(self.locals.len() as u32);
        self.locals.push(LocalInfo { name: name.to_string(), line, guard: false });
        self.bindings.insert(id, local);
        Ok(local)
    }

    fn function(&mut self, f: &FnDef) -> R<()> {
        self.signature(
            f.receiver.as_ref(),
            &f.params,
            f.ret.as_ref(),
            f.returns_from.as_deref(),
            f.line,
            Some(&f.body),
        )
    }

    /// A function's parameters, result and body, or only its signature
    /// for a trait method with no default (which binds nothing).
    fn signature(
        &mut self,
        receiver: Option<&Receiver>,
        params: &[Param],
        ret: Option<&TypeExpr>,
        from: Option<&str>,
        line: usize,
        body: Option<&Block>,
    ) -> R<()> {
        self.scopes.clear();
        self.check_unique("parameter", params.iter().map(|p| (p.name.as_str(), p.line)))?;
        if let Some(name) = from {
            let named = if name == "self" {
                receiver.is_some()
            } else {
                params.iter().any(|p| p.name == name)
            };
            if !named {
                return self.err(
                    line,
                    format!("`from` names `{name}`, which is not a parameter of this function"),
                );
            }
        }
        if let (Some(r), Some(_)) = (receiver, body) {
            let l = self.bind("self", r.id, r.line)?;
            self.scopes.push(("self".to_string(), l));
        }
        for p in params {
            self.ty(&p.ty)?;
            if body.is_some() {
                let l = self.bind(&p.name, p.id, p.line)?;
                self.scopes.push((p.name.clone(), l));
            }
        }
        if let Some(t) = ret {
            self.ty(t)?;
        }
        if let Some(b) = body {
            self.block(b)?;
        }
        self.scopes.clear();
        Ok(())
    }

    fn ty(&mut self, t: &TypeExpr) -> R<()> {
        match &t.kind {
            TypeKind::Unit => {}
            TypeKind::Path(p) => self.type_path(t, p)?,
            TypeKind::Generic(p, args) => {
                if self.param_head(&p[0]).is_some() {
                    return self.err(
                        t.line,
                        format!("`{}` is a type parameter: it takes no type arguments", p[0]),
                    );
                }
                let def = self.path_def(p, Want::Type, t.line)?;
                if matches!(def, Def::Prim(_)) {
                    return self.err(t.line, format!("`{}` takes no type arguments", p.join("::")));
                }
                self.record(t.id, def);
                args.iter().try_for_each(|a| self.ty(a))?;
            }
            TypeKind::Tuple(elems) => elems.iter().try_for_each(|e| self.ty(e))?,
            TypeKind::Array(elem, len) => {
                self.ty(elem)?;
                self.const_expr(len)?;
            }
            TypeKind::Slice(elem) => self.ty(elem)?,
            TypeKind::Ptr { to, .. } => self.ty(to)?,
        }
        Ok(())
    }

    /// An array length or repeat count: a constant, so no local may be
    /// read in it.
    fn const_expr(&mut self, e: &Expr) -> R<()> {
        let saved = std::mem::replace(&mut self.const_ctx, true);
        let r = self.expr(e);
        self.const_ctx = saved;
        r
    }

    fn block(&mut self, b: &Block) -> R<()> {
        let mark = self.scopes.len();
        for s in &b.stmts {
            match s {
                Stmt::Let { id, name, ty, init, line, .. } => {
                    if let Some(t) = ty {
                        self.ty(t)?;
                    }
                    // The initialiser comes first: `let x = x + 1;` reads the old x.
                    if let Some(e) = init {
                        self.expr(e)?;
                    }
                    let l = self.bind(name, *id, *line)?;
                    self.scopes.push((name.clone(), l));
                }
                Stmt::Expr { expr, .. } => self.expr(expr)?,
                Stmt::LetPat { pat, ty, init, otherwise, .. } => {
                    if let Some(t) = ty {
                        self.ty(t)?;
                    }
                    self.expr(init)?;
                    // Before the pattern: where it does not match, its
                    // names have no value.
                    if let Some(e) = otherwise {
                        self.expr(e)?;
                    }
                    let mut binder = Binder { reuse: None, introduced: Vec::new() };
                    self.pattern(pat, &mut binder)?;
                    if otherwise.is_some() {
                        self.may_fail(pat)?;
                    }
                    self.scopes.extend(binder.introduced);
                }
            }
        }
        if let Some(t) = &b.tail {
            self.expr(t)?;
        }
        self.scopes.truncate(mark);
        Ok(())
    }

    /// The kinds that chain, which alone reach the parser's 1,000 levels
    /// (R30), are here; the rest nest through its 128-level limit and are
    /// in `other_expr`. So a level of a chain costs only this small frame,
    /// not every kind's locals, which a debug build does not share
    /// (detrytus #164).
    fn expr(&mut self, e: &Expr) -> R<()> {
        match &e.kind {
            ExprKind::Binary { lhs, rhs, .. } => {
                self.expr(lhs)?;
                self.expr(rhs)
            }
            ExprKind::Cast { expr, ty } => {
                self.expr(expr)?;
                self.ty(ty)
            }
            ExprKind::Call { callee: recv, args } | ExprKind::MethodCall { recv, args, .. } => {
                self.expr(recv)?;
                args.iter().try_for_each(|a| self.expr(&a.expr))
            }
            ExprKind::Index { expr, index } => {
                self.expr(expr)?;
                self.expr(index)
            }
            ExprKind::TupleField { expr, .. }
            | ExprKind::Try(expr)
            | ExprKind::Field { expr, .. } => self.expr(expr),
            _ => self.other_expr(e),
        }
    }

    #[inline(never)]
    fn other_expr(&mut self, e: &Expr) -> R<()> {
        match &e.kind {
            ExprKind::Unit
            | ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Str(_)
            | ExprKind::Char(_)
            | ExprKind::Bool(_)
            | ExprKind::Break
            | ExprKind::Continue => {}
            ExprKind::Path(p) => self.value_path(e.id, p, e.line)?,
            ExprKind::GenericPath { path, args } => {
                self.value_path(e.id, path, e.line)?;
                args.iter().flat_map(|a| &a.args).try_for_each(|t| self.ty(t))?;
            }
            ExprKind::Tuple(elems) => elems.iter().try_for_each(|x| self.expr(x))?,
            ExprKind::IfLet { pat, scrutinee, then, otherwise } => {
                self.expr(scrutinee)?;
                self.arm(pat, |r| r.block(then))?;
                if let Some(b) = otherwise {
                    self.block(b)?;
                }
            }
            ExprKind::WhileLet { pat, scrutinee, body } => {
                self.expr(scrutinee)?;
                self.arm(pat, |r| r.block(body))?;
            }
            ExprKind::Unary { expr, .. } => self.expr(expr)?,
            ExprKind::Assign { target, value, .. } => {
                self.expr(target)?;
                self.expr(value)?;
            }
            ExprKind::Range { lo, hi } => {
                for x in [lo, hi].into_iter().flatten() {
                    self.expr(x)?;
                }
            }
            ExprKind::StructLit { path, fields } => {
                let def = self.path_def(path, Want::Adt, e.line)?;
                self.record(e.id, def);
                fields.iter().try_for_each(|f| self.expr(&f.value))?;
            }
            ExprKind::Array(elems) => elems.iter().try_for_each(|x| self.expr(x))?,
            ExprKind::Repeat { elem, count } => {
                self.expr(elem)?;
                self.const_expr(count)?;
            }
            ExprKind::If { links, otherwise } => {
                // A chain is a list: a loop, so a long one costs no stack.
                for link in links {
                    self.expr(&link.cond)?;
                    self.block(&link.then)?;
                }
                if let Some(b) = otherwise {
                    self.block(b)?;
                }
            }
            ExprKind::While { cond, body } => {
                self.expr(cond)?;
                self.block(body)?;
            }
            ExprKind::Loop { body } => self.block(body)?,
            ExprKind::Closure { params, body } => self.closure(e.id, params, body)?,
            ExprKind::For { var, var_id, iter, body, .. } => {
                self.expr(iter)?;
                let mark = self.scopes.len();
                let l = self.bind(var, *var_id, e.line)?;
                self.scopes.push((var.clone(), l));
                self.block(body)?;
                self.scopes.truncate(mark);
            }
            ExprKind::Match { scrutinee, arms } => {
                self.expr(scrutinee)?;
                for arm in arms {
                    let names = self.scopes.len();
                    self.arm(&arm.pat, |r| {
                        if let Some(g) = &arm.guard {
                            r.guard(arm.pat.id, g, names)?;
                        }
                        r.expr(&arm.body)
                    })?;
                }
            }
            ExprKind::Block(b) | ExprKind::Unsafe(b) => self.block(b)?,
            ExprKind::Return(v) => {
                if let Some(x) = v {
                    self.expr(x)?;
                }
            }
            ExprKind::Binary { .. }
            | ExprKind::Cast { .. }
            | ExprKind::Call { .. }
            | ExprKind::MethodCall { .. }
            | ExprKind::Index { .. }
            | ExprKind::TupleField { .. }
            | ExprKind::Try(_)
            | ExprKind::Field { .. } => unreachable!("a chain's kind, which `expr` takes"),
        }
        Ok(())
    }

    /// A closure (section 24): its parameters in scope over its body,
    /// which sees the names of the function around it too.
    fn closure(&mut self, id: ExprId, params: &[ClosureParam], body: &Expr) -> R<()> {
        self.check_unique("parameter", params.iter().map(|p| (p.name.as_str(), p.line)))?;
        for t in params.iter().filter_map(|p| p.ty.as_ref()) {
            self.ty(t)?;
        }
        let (mark, first) = (self.scopes.len(), self.locals.len() as u32);
        for p in params {
            let l = self.bind(&p.name, p.id, p.line)?;
            self.scopes.push((p.name.clone(), l));
        }
        let r = self.expr(body);
        self.scopes.truncate(mark);
        self.closure_locals.insert(id, (LocalId(first), LocalId(self.locals.len() as u32)));
        r
    }

    /// Refuses `let x = e else { .. };` where `x` is no unit variant or
    /// constant but a new name, and `_`: every value matches those.
    fn may_fail(&self, pat: &Pattern) -> R<()> {
        let name = match &pat.kind {
            PatKind::Bind(name) if self.bindings.contains_key(&pat.id) => name,
            PatKind::Wild => "_",
            _ => return Ok(()),
        };
        self.err(
            pat.line,
            format!("`{name}` takes every value, so there is nothing for the `else` to catch"),
        )
    }

    /// The guard `g` of the arm with pattern `pat`, whose names are those
    /// in scope from `first` on: it sees a local of its own for each.
    fn guard(&mut self, pat: ExprId, g: &Expr, first: usize) -> R<()> {
        let mark = self.scopes.len();
        let mut pairs = Vec::new();
        for i in first..mark {
            let (name, l) = self.scopes[i].clone();
            let line = self.locals[l.0 as usize].line;
            let own = LocalId(self.locals.len() as u32);
            self.locals.push(LocalInfo { name: name.clone(), line, guard: true });
            self.scopes.push((name, own));
            pairs.push((l, own));
        }
        self.guard_names.insert(pat, pairs);
        self.expr(g)?;
        self.scopes.truncate(mark);
        Ok(())
    }

    /// `f` with the names `pat` binds in scope: a `match` arm, or the
    /// block of an `if let` or `while let`.
    fn arm(&mut self, pat: &Pattern, f: impl FnOnce(&mut Self) -> R<()>) -> R<()> {
        let mark = self.scopes.len();
        let mut binder = Binder { reuse: None, introduced: Vec::new() };
        self.pattern(pat, &mut binder)?;
        self.scopes.extend(binder.introduced);
        let out = f(self);
        self.scopes.truncate(mark);
        out
    }

    /// A lone name in a pattern. As in Rust, one that names a unit
    /// variant or a `const` in scope matches that value; any other
    /// binds. A field shorthand (`Rect { w }`) always binds.
    fn bind_name(&mut self, p: &Pattern, name: &str, b: &mut Binder, shorthand: bool) -> R<()> {
        if !shorthand && let Some(Cursor::Def(def)) = self.head_def(name, &[Ns::Value]) {
            match def {
                Def::Const(_) => {
                    self.record(p.id, def);
                    return Ok(());
                }
                Def::Variant(t, i) if self.enum_variants[&t][i].1 => {
                    self.record(p.id, def);
                    return Ok(());
                }
                Def::Variant(..) => {
                    return self.err(
                        p.line,
                        format!(
                            "`{name}` is a variant with data: write its fields, as `{name}(..)`"
                        ),
                    );
                }
                _ => {}
            }
        }
        if b.introduced.iter().any(|(n, _)| n == name) {
            return self.err(p.line, format!("`{name}` is bound more than once in this pattern"));
        }
        let local = match &b.reuse {
            // A later alternative binds what the first did.
            Some(known) => match known.get(name) {
                Some(l) => {
                    self.bindings.insert(p.id, *l);
                    *l
                }
                None => {
                    return self.err(
                        p.line,
                        format!("`{name}` is not bound in the first alternative of this pattern"),
                    );
                }
            },
            None => self.bind(name, p.id, p.line)?,
        };
        b.introduced.push((name.to_string(), local));
        Ok(())
    }

    fn pattern(&mut self, p: &Pattern, b: &mut Binder) -> R<()> {
        match &p.kind {
            PatKind::Wild | PatKind::Bool(_) | PatKind::Int(_) | PatKind::Range { .. } => {}
            PatKind::Elems { pats, .. } => pats.iter().try_for_each(|q| self.pattern(q, b))?,
            PatKind::Bind(name) => self.bind_name(p, name, b, false)?,
            PatKind::Path(path) => {
                let def = self.path_def(path, Want::UnitPattern, p.line)?;
                self.record(p.id, def);
            }
            PatKind::Tuple { path, pats, .. } => {
                let def = self.path_def(path, Want::Variant, p.line)?;
                self.record(p.id, def);
                pats.iter().try_for_each(|q| self.pattern(q, b))?;
            }
            PatKind::Struct { path, fields, .. } => {
                let def = self.path_def(path, Want::Adt, p.line)?;
                self.record(p.id, def);
                for f in fields {
                    // `Rect { w }` always binds `w`, as in Rust.
                    match &f.pat.kind {
                        PatKind::Bind(n) if *n == f.name => {
                            self.bind_name(&f.pat, n, b, true)?;
                        }
                        _ => self.pattern(&f.pat, b)?,
                    }
                }
            }
            PatKind::Or(alts) => {
                let base = b.introduced.len();
                self.pattern(&alts[0], b)?;
                let first: Vec<(String, LocalId)> = b.introduced[base..].to_vec();
                for alt in &alts[1..] {
                    let mut sub = Binder {
                        reuse: Some(first.iter().cloned().collect()),
                        introduced: Vec::new(),
                    };
                    self.pattern(alt, &mut sub)?;
                    if let Some((missing, _)) =
                        first.iter().find(|(n, _)| !sub.introduced.iter().any(|(m, _)| m == n))
                    {
                        return self.err(
                            alt.line,
                            format!(
                                "`{missing}` is bound in the first alternative but not in this one"
                            ),
                        );
                    }
                }
            }
        }
        Ok(())
    }
}

/// The names a pattern binds as it is walked. `reuse` is set for a later
/// alternative of an or-pattern: it binds the first one's locals again.
struct Binder {
    reuse: Option<HashMap<String, LocalId>>,
    introduced: Vec<(String, LocalId)>,
}

/// What an `impl` is called in messages: the path of its type, `Pair`
/// for `Pair[T, T]`, or a description for a type that has none.
fn impl_label(ty: &TypeExpr) -> String {
    match &ty.kind {
        TypeKind::Path(p) | TypeKind::Generic(p, _) => p.join("::"),
        TypeKind::Unit => "()".into(),
        TypeKind::Tuple(_) => "a tuple".into(),
        TypeKind::Array(..) => "an array".into(),
        TypeKind::Slice(_) => "a slice".into(),
        TypeKind::Ptr { .. } => "a pointer".into(),
    }
}

/// A trait's items as members: the index is the item's place in the trait.
fn members_of(id: ItemId, t: &TraitDef) -> Vec<TraitMember> {
    t.items
        .iter()
        .enumerate()
        .map(|(i, item)| match item {
            TraitItem::Fn(f) => TraitMember {
                name: f.name.clone(),
                def: Def::TraitMethod(id, i as u32),
                required: f.body.is_none(),
            },
            TraitItem::Type { name, .. } => TraitMember {
                name: name.clone(),
                def: Def::AssocType(id, i as u32),
                required: true,
            },
        })
        .collect()
}

/// The namespaces a path's last segment is looked up in.
fn want_ns(want: Want) -> &'static [Ns] {
    match want {
        Want::Value | Want::Variant | Want::UnitPattern => &[Ns::Value],
        Want::Type | Want::Trait => &[Ns::Type],
        Want::Adt => &[Ns::Type, Ns::Value],
    }
}

fn describe(want: Want) -> &'static str {
    match want {
        Want::Value => "a value",
        Want::Type => "a type",
        Want::Adt => "a struct or an enum variant",
        Want::Variant => "an enum variant",
        Want::UnitPattern => "an enum variant or a Trit value",
        Want::Trait => "a trait",
    }
}

fn item_line(item: &Item) -> usize {
    match item {
        Item::Fn(f) => f.line,
        Item::Extern(f) => f.line,
        Item::Static(s) => s.line,
        _ => 0,
    }
}
