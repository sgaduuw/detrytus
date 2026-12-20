//! Name resolution (docs/tryst.md sections 2 and 6): what every name in
//! every expression, type and pattern stands for.
//!
//! Public only for the crate's integration tests (tests/), which test it
//! directly; not a stable interface. `compile` is the entry.

use std::collections::HashMap;

use detrytus_asm::operands::Operands;

use crate::Error;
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
    /// The first construct a later pass cannot handle yet, which `check`
    /// refuses at once: stage 2 syntax the parser noted
    /// (`Module::unsupported`), and a use of the prelude, whose types are
    /// generic. Each pass that learns a construct stops noting it.
    pub unsupported: Option<Error>,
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
}

/// The path the prelude's module has, and its file.
pub(crate) const PRELUDE: &str = "prelude";

impl Program {
    /// The method or associated function `name` of a struct or enum.
    pub fn method(&self, ty: ItemId, name: &str) -> Option<Def> {
        self.methods.get(&(ty, name.to_string())).copied()
    }
}

// --- what the program declares ------------------------------------------------

/// The builtins `builtin::NAME` reaches (docs/tryst.md section 9).
const BUILTINS: &[&str] = &[
    "abs", "min", "max", "divr", "remr", "tmul", "tsum", "tcons", "tany", "tabs", "tlut", "tex",
    "tins", "lzt", "tzt", "nzt", "band", "bor", "bxor", "bsh", "sys", "fsqrt", "fma", "fmin",
    "fmax", "fclass", "fround", "trits", "float",
];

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
const START_SYMBOLS: &[&str] = &["_start", "putc", "tryst_panic"];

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
    uses: HashMap<ExprId, Def>,
    bindings: HashMap<ExprId, LocalId>,
    locals: Vec<LocalInfo>,
    /// Where the walk is: the module and its file.
    cur_mod: usize,
    file: String,
    /// The names in scope in the body being walked, innermost last.
    scopes: Vec<(String, LocalId)>,
    /// The prelude's module, which every other module reads below its own
    /// names and imports (section 17).
    prelude: Option<usize>,
    /// The module of each item.
    item_mod: Vec<usize>,
    /// The first use of the prelude from another module, if any: the
    /// checker refuses it until it learns generics, and the prelude's
    /// items are in the program only when something uses them.
    prelude_use: Option<Error>,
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

pub(crate) fn resolve(modules: Vec<LoadedModule>) -> R<Program> {
    let mut r = Resolver {
        mods: Vec::new(),
        item_names: Vec::new(),
        enum_variants: HashMap::new(),
        impl_type: HashMap::new(),
        const_ctx: false,
        methods: HashMap::new(),
        uses: HashMap::new(),
        bindings: HashMap::new(),
        locals: Vec::new(),
        cur_mod: 0,
        file: String::new(),
        scopes: Vec::new(),
        prelude: None,
        item_mod: Vec::new(),
        prelude_use: None,
        trait_members: HashMap::new(),
        tparams: Vec::new(),
        scope_bounds: Vec::new(),
        self_ctx: None,
        self_adt: None,
        impls: Vec::new(),
        type_params: HashMap::new(),
        where_bounds: Vec::new(),
        assoc_of: HashMap::new(),
    };
    r.prelude = modules.iter().position(|m| m.path == [PRELUDE]);
    // Stage 2 syntax the checker cannot handle yet is noted here, in the
    // program's own files, and refused there by name (the prelude's own
    // generics are not the program's).
    let unsupported = modules
        .iter()
        .enumerate()
        .filter(|(i, _)| Some(*i) != r.prelude)
        .find_map(|(_, m)| m.ast.unsupported.as_ref().map(|u| (m, u)))
        .map(|(m, u)| Error::new(&m.file, u.line, u.message.into()));
    let root_file = modules[0].file.clone();
    let mod_lines = modules.iter().map(|m| (m.path.clone(), m.mod_line)).collect();
    let d = r.declare(modules)?;
    r.item_mod = d.item_mod;
    r.import(&d.uses)?;
    let mut items = d.items;
    r.collect_impls(&mut items, &d.impls)?;
    // The program's items, then the prelude's if anything used one: the
    // prelude is generic, so a program that does not name it has no use
    // for it in the passes after this one. Its items come last, since it
    // is the last module loaded.
    let own = r.item_mod.iter().take_while(|&&m| Some(m) != r.prelude).count();
    for (i, (_, item)) in items.iter().enumerate().take(own) {
        r.walk_item(ItemId(i), item)?;
    }
    if r.prelude_use.is_some() {
        for (i, (_, item)) in items.iter().enumerate().skip(own) {
            r.walk_item(ItemId(i), item)?;
        }
    } else {
        items.truncate(own);
        r.item_mod.truncate(own);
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
        impls: r.impls,
        type_params: r.type_params,
        where_bounds: r.where_bounds,
        assoc_of: r.assoc_of,
        unsupported: unsupported.or(r.prelude_use),
    })
}

impl Resolver {
    fn err<T>(&self, line: usize, message: impl Into<String>) -> R<T> {
        Err(Error::new(&self.file, line, message.into()))
    }

    /// Identifiers may not be register names: a root item's name is its
    /// assembly symbol (section 2).
    fn check_ident(&self, name: &str, line: usize) -> R<()> {
        // Exact case, as Trice's rule is: `Zero` and `S1` are names.
        if name.bytes().all(|b| !b.is_ascii_uppercase()) && Operands::reg(name).is_ok() {
            return self
                .err(line, format!("`{name}` is a register name, so it cannot name anything"));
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
        // function's a function.
        let is_fn = matches!(target, Target::Def(Def::Fn(_)));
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
            self.check_ident(name, line)?;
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
            self.mods.push(ModuleScope {
                path: m.path.clone(),
                file: m.file.clone(),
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
            self.check_ident(name, line)?;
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
            // A path starts at the root; the prelude's own start at itself.
            let mut cur = Cursor::Module(if Some(*mi) == self.prelude { *mi } else { 0 });
            for (i, seg) in init.iter().enumerate() {
                let shown = path[..=i].join("::");
                cur = match cur {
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

    /// Phase three: each `impl` names its trait and its type. An inherent
    /// one adds its methods to the type; a trait one is checked against
    /// the trait (coherence, and that it gives what the trait names).
    fn collect_impls(&mut self, items: &mut [(Path, Item)], impls: &[(ItemId, usize)]) -> R<()> {
        for &(id, mi) in impls {
            self.cur_mod = mi;
            self.file = self.mods[mi].file.clone();
            let Item::Impl(imp) = &items[id.0].1 else { unreachable!("an impl id") };
            let adt = self.impl_type_head(imp)?;
            let trait_ = match &imp.trait_ {
                Some(p) => match self.path_def(p, Want::Trait, imp.line)? {
                    Def::Trait(t) => Some(t),
                    _ => unreachable!("Want::Trait gives a trait"),
                },
                None => None,
            };
            self.check_impl(imp, trait_, adt)?;
            if trait_.is_none() {
                let target = adt.expect("an inherent impl is for a struct or an enum");
                for (idx, m) in imp.methods.iter().enumerate() {
                    self.check_ident(&m.name, m.line)?;
                    self.add_method(target, &m.name, idx, id, m.public, m.line)?;
                }
            }
            self.impls.push(ImplInfo { item: id, trait_, generics: Vec::new() });
            if let Some(target) = adt {
                let path = items[target.0].0.clone();
                items[id.0].0 = path;
                self.impl_type.insert(id, target);
            }
        }
        Ok(())
    }

    /// The struct or enum an `impl` is for: `None` for a type that is not
    /// one (a primitive, a tuple, an array), and for a blanket `impl[T]
    /// Trait for T`, which only a trait `impl` may be.
    fn impl_type_head(&mut self, imp: &ImplDef) -> R<Option<ItemId>> {
        let (TypeKind::Path(head) | TypeKind::Generic(head, _)) = &imp.self_ty.kind else {
            return Ok(None);
        };
        if let [name] = head.as_slice()
            && imp.generics.params.iter().any(|g| g.name == *name)
        {
            return Ok(None);
        }
        Ok(match self.path_def(head, Want::Type, imp.line)? {
            Def::Struct(t) | Def::Enum(t) => Some(t),
            _ => None,
        })
    }

    /// The compiler-known trait `tr` is, if it is one: they are in the
    /// prelude and have no items (section 14).
    fn known_trait(&self, tr: ItemId) -> Option<&'static str> {
        if Some(self.item_mod[tr.0]) != self.prelude {
            return None;
        }
        ["Copy", "Clone", "Eq", "Ord", "Sync"].into_iter().find(|n| self.item_names[tr.0] == *n)
    }

    /// What may be written as an `impl` (sections 14 and 23).
    fn check_impl(&self, imp: &ImplDef, trait_: Option<ItemId>, adt: Option<ItemId>) -> R<()> {
        let line = imp.line;
        let label = impl_label(&imp.self_ty);
        let in_prelude = |m: usize| Some(m) == self.prelude;
        let Some(tr) = trait_ else {
            if imp.unsafe_ {
                return self.err(line, ONLY_SYNC);
            }
            let Some(t) = adt else {
                return self.err(
                    line,
                    format!("`{label}` is not a struct or an enum, so it cannot have methods"),
                );
            };
            if in_prelude(self.item_mod[t.0]) && !in_prelude(self.cur_mod) {
                return self.err(
                    line,
                    format!("an impl belongs with its type: `{label}` is declared in the prelude"),
                );
            }
            return Ok(());
        };
        let tname = &self.item_names[tr.0];
        match self.known_trait(tr) {
            Some("Sync") => {
                if !imp.unsafe_ {
                    return self.err(
                        line,
                        "`Sync` is marked, not implemented: write `unsafe impl Sync for T {}`",
                    );
                }
                let Some(t) = adt else {
                    return self.err(line, "`unsafe impl Sync` is for a struct or an enum");
                };
                if self.item_mod[t.0] != self.cur_mod {
                    return self.err(
                        line,
                        format!(
                            "an `unsafe impl Sync` goes in the module that declares the type: `{label}` is declared in {}",
                            self.module_name(self.item_mod[t.0])
                        ),
                    );
                }
                return Ok(());
            }
            Some(known) => {
                return self.err(
                    line,
                    format!(
                        "`{known}` is derived, not implemented: write `#[derive({known})]` on the type"
                    ),
                );
            }
            None if imp.unsafe_ => return self.err(line, ONLY_SYNC),
            None => {}
        }
        let trait_mod = self.item_mod[tr.0];
        let type_mod = adt.map(|t| self.item_mod[t.0]);
        if self.cur_mod != trait_mod && Some(self.cur_mod) != type_mod {
            let of_type = type_mod
                .map(|m| format!(", `{label}` in {}", self.module_name(m)))
                .unwrap_or_default();
            return self.err(
                line,
                format!(
                    "an impl belongs with its trait or its type: `{tname}` is declared in {}{of_type}",
                    self.module_name(trait_mod)
                ),
            );
        }
        self.check_gives(tr, imp, &label)
    }

    /// An `impl` of a trait gives every method with no default and every
    /// associated type, and nothing the trait does not name. (Signatures
    /// are the checker's.)
    fn check_gives(&self, tr: ItemId, imp: &ImplDef, label: &str) -> R<()> {
        let tname = &self.item_names[tr.0];
        let members = &self.trait_members[&tr];
        let has = |name: &str, assoc: bool| {
            members.iter().any(|t| t.name == name && matches!(t.def, Def::AssocType(..)) == assoc)
        };
        self.check_unique("method", imp.methods.iter().map(|m| (m.name.as_str(), m.line)))?;
        self.check_unique(
            "associated type",
            imp.assoc_types.iter().map(|a| (a.name.as_str(), a.line)),
        )?;
        for m in &imp.methods {
            if !has(&m.name, false) {
                return self.err(m.line, format!("`{tname}` has no method `{}`", m.name));
            }
        }
        for a in &imp.assoc_types {
            if !has(&a.name, true) {
                return self.err(a.line, format!("`{tname}` has no associated type `{}`", a.name));
            }
        }
        for t in members.iter().filter(|t| t.required) {
            let given = match t.def {
                Def::AssocType(..) => imp.assoc_types.iter().any(|a| a.name == t.name),
                _ => imp.methods.iter().any(|m| m.name == t.name),
            };
            if !given {
                return self.err(
                    imp.line,
                    format!("the impl of `{tname}` for `{label}` is missing `{}`", t.name),
                );
            }
        }
        Ok(())
    }

    fn add_method(
        &mut self,
        ty: ItemId,
        name: &str,
        idx: usize,
        imp: ItemId,
        public: bool,
        line: usize,
    ) -> R<()> {
        if self.variant_index(ty, name).is_some() {
            return self.err(
                line,
                format!(
                    "`{name}` is a variant of `{}`, so no function can have that name",
                    self.item_names[ty.0]
                ),
            );
        }
        let decl = MethodDecl { def: Def::Method(imp, idx), public, module: self.cur_mod, line };
        if let Some(old) = self.methods.insert((ty, name.to_string()), decl) {
            return self.err(
                line,
                format!(
                    "`{}::{name}` is already defined, on line {}",
                    self.item_names[ty.0], old.line
                ),
            );
        }
        Ok(())
    }

    // --- paths ---------------------------------------------------------------

    fn module_name(&self, m: usize) -> String {
        if m == 0 {
            "the root module".into()
        } else {
            format!("module `{}`", self.mods[m].path.join("::"))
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
            if let Some(p) = self.prelude
                && let Some(decl) =
                    self.mods[p].names.get(&key).or_else(|| self.mods[p].imports.get(&key))
            {
                return Some(match decl.target {
                    Target::Module(m) => Cursor::Module(m),
                    Target::Def(d) => Cursor::Def(d),
                });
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
            None => self.err(
                line,
                format!("`{}` has no variant or function `{seg}`", self.item_names[ty.0]),
            ),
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
                Item::Static(st) if item_mod[i] == 0 => (&st.name, st.line, true),
                Item::Extern(f) => (&f.name, f.line, false),
                _ => continue,
            };
            self.cur_mod = item_mod[i];
            self.file = self.mods[item_mod[i]].file.clone();
            if is_def && START_SYMBOLS.contains(&name.as_str()) {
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
            let (Item::Extern(a), Item::Extern(b)) = (&items[j].1, item) else { unreachable!() };
            if !self.same_signature(a, b) {
                return self.err(
                    line,
                    format!("`extern fn {name}` is declared at {there} with a different signature"),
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
                self.expr(&s.init)
            }
            Item::Impl(i) => self.impl_body(id, i),
            Item::Trait(t) => self.trait_body(id, t),
            Item::Mod { .. } | Item::Use { .. } => unreachable!("consumed by declare"),
        }
    }

    /// `f` with the type parameters `generics` declares in scope: an
    /// item's own, or one method's (`method` is its index in its `impl`
    /// or trait).
    fn with_generics<T>(
        &mut self,
        owner: ItemId,
        generics: &Generics,
        method: Option<usize>,
        f: impl FnOnce(&mut Self) -> R<T>,
    ) -> R<T> {
        let (params, bounds) = (self.tparams.len(), self.scope_bounds.len());
        self.declare_params(owner, generics, method)?;
        let out = f(self);
        self.tparams.truncate(params);
        self.scope_bounds.truncate(bounds);
        out
    }

    /// Brings `g`'s parameters into scope, each a new `Def::TypeParam` of
    /// `owner`, then resolves their bounds. A `where` clause on one of
    /// `g`'s own parameters is that parameter's bound; any other (a
    /// projection, or a parameter of the `impl` around a method) is kept
    /// apart, since it says nothing about the parameter's declaration.
    fn declare_params(&mut self, owner: ItemId, g: &Generics, method: Option<usize>) -> R<()> {
        let first = self.type_params.get(&owner).map_or(0, Vec::len);
        for (i, p) in g.params.iter().enumerate() {
            self.check_ident(&p.name, p.line)?;
            if built_in(&p.name, Ns::Type).is_some() {
                return self.err(
                    p.line,
                    format!("`{}` is a built-in name and may not be redeclared", p.name),
                );
            }
            if g.params[..i].iter().any(|q| q.name == p.name) {
                return self.err(p.line, format!("type parameter `{}` is declared twice", p.name));
            }
            if self.tparams.iter().any(|(n, _)| *n == p.name) {
                return self.err(p.line, format!("type parameter `{}` hides an outer one", p.name));
            }
            let at = (first + i) as u32;
            self.tparams.push((p.name.clone(), Def::TypeParam(owner, at)));
            self.type_params.entry(owner).or_default().push(TypeParamInfo {
                name: p.name.clone(),
                line: p.line,
                bounds: Vec::new(),
                method,
            });
        }
        for (i, p) in g.params.iter().enumerate() {
            for b in &p.bounds {
                self.bound(owner, first + i, b, p.line)?;
            }
        }
        for (lhs, bounds) in &g.wheres {
            self.ty(lhs)?;
            let own = match &lhs.kind {
                TypeKind::Path(p) if p.len() == 1 => g.params.iter().position(|q| q.name == p[0]),
                _ => None,
            };
            if let Some(i) = own {
                for b in bounds {
                    self.bound(owner, first + i, b, lhs.line)?;
                }
                continue;
            }
            let mut traits = Vec::new();
            for b in bounds {
                traits.push(self.trait_bound(b, lhs.line)?);
            }
            if let Some(&def @ Def::TypeParam(..)) = self.uses.get(&lhs.id) {
                self.scope_bounds.extend(traits.iter().map(|&t| (def, t)));
            }
            self.where_bounds.push(WhereBound { owner, ty: lhs.id, bounds: traits });
        }
        Ok(())
    }

    fn trait_bound(&mut self, path: &[String], line: usize) -> R<ItemId> {
        match self.path_def(path, Want::Trait, line)? {
            Def::Trait(t) => Ok(t),
            _ => unreachable!("Want::Trait gives a trait"),
        }
    }

    /// `owner`'s parameter number `at` is bounded by the trait `path` names.
    fn bound(&mut self, owner: ItemId, at: usize, path: &[String], line: usize) -> R<()> {
        let tr = self.trait_bound(path, line)?;
        self.type_params.get_mut(&owner).expect("declared")[at].bounds.push(tr);
        self.scope_bounds.push((Def::TypeParam(owner, at as u32), tr));
        Ok(())
    }

    fn impl_body(&mut self, id: ItemId, imp: &ImplDef) -> R<()> {
        let (params, bounds) = (self.tparams.len(), self.scope_bounds.len());
        self.self_ctx = Some(SelfCtx::Impl(id));
        self.self_adt = self.impl_type.get(&id).copied();
        self.declare_params(id, &imp.generics, None)?;
        let own = self.type_params.get(&id).map_or(Vec::new(), Vec::clone);
        self.impls.iter_mut().find(|i| i.item == id).expect("collected").generics = own;
        self.ty(&imp.self_ty)?;
        for a in &imp.assoc_types {
            self.ty(&a.ty)?;
        }
        for (idx, m) in imp.methods.iter().enumerate() {
            self.with_generics(id, &m.generics, Some(idx), |r| r.function(m))?;
        }
        self.tparams.truncate(params);
        self.scope_bounds.truncate(bounds);
        self.self_ctx = None;
        self.self_adt = None;
        Ok(())
    }

    fn trait_body(&mut self, id: ItemId, t: &TraitDef) -> R<()> {
        self.self_ctx = Some(SelfCtx::Trait(id));
        for (idx, item) in t.items.iter().enumerate() {
            if let TraitItem::Fn(f) = item {
                self.with_generics(id, &f.generics, Some(idx), |r| {
                    r.signature(
                        f.receiver.as_ref(),
                        &f.params,
                        f.ret.as_ref(),
                        f.returns_from.as_deref(),
                        f.line,
                        f.body.as_ref(),
                    )
                })?;
            }
        }
        self.self_ctx = None;
        Ok(())
    }

    /// A new local for a binding site.
    fn bind(&mut self, name: &str, id: ExprId, line: usize) -> R<LocalId> {
        self.check_ident(name, line)?;
        let local = LocalId(self.locals.len() as u32);
        self.locals.push(LocalInfo { name: name.to_string(), line });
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
                self.record(t.id, def, t.line);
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

    /// A type named by a path: a primitive, a struct or an enum, a type
    /// parameter, `Self`, or a projection of one (`S::Key`).
    fn type_path(&mut self, t: &TypeExpr, p: &[String]) -> R<()> {
        let Some(base) = self.param_head(&p[0]).or_else(|| self.self_head(&p[0])) else {
            if p[0] == "Self" {
                return self.err(t.line, SELF_OUTSIDE);
            }
            let def = self.path_def(p, Want::Type, t.line)?;
            self.record(t.id, def, t.line);
            return Ok(());
        };
        match p {
            [_] => self.record(t.id, base, t.line),
            [_, name] => {
                let def = self.projection(base, &p[0], name, t.line)?;
                self.record(t.id, def, t.line);
                self.assoc_of.insert(t.id, base);
            }
            _ => return self.err(t.line, format!("`{}` is not a type", p.join("::"))),
        }
        Ok(())
    }

    /// The type parameter `name`, if one is in scope.
    fn param_head(&self, name: &str) -> Option<Def> {
        self.tparams.iter().rev().find(|(n, _)| n == name).map(|(_, d)| *d)
    }

    /// `Self` as a type, inside a trait or an `impl`.
    fn self_head(&self, name: &str) -> Option<Def> {
        if name != "Self" {
            return None;
        }
        self.self_ctx.map(|c| match c {
            SelfCtx::Trait(i) | SelfCtx::Impl(i) => Def::SelfTy(i),
        })
    }

    /// The traits whose items `base` (a type parameter, or `Self`) has: the
    /// ones that bound it, or the one a trait is for.
    fn bounding_traits(&self, base: Def) -> Vec<ItemId> {
        match (base, self.self_ctx) {
            (Def::SelfTy(_), Some(SelfCtx::Trait(t))) => vec![t],
            (Def::SelfTy(_), Some(SelfCtx::Impl(i))) => {
                self.impls.iter().find(|x| x.item == i).and_then(|x| x.trait_).into_iter().collect()
            }
            _ => self.scope_bounds.iter().filter(|(d, _)| *d == base).map(|(_, t)| *t).collect(),
        }
    }

    /// The one item `name` (an associated type, or a function) of a trait
    /// that `base` has, as `shown::name`.
    fn assoc_item(&self, base: Def, shown: &str, name: &str, ty: bool, line: usize) -> R<Def> {
        let mut found = Vec::new();
        for tr in self.bounding_traits(base) {
            for m in &self.trait_members[&tr] {
                if m.name == name
                    && matches!(m.def, Def::AssocType(..)) == ty
                    && !found.contains(&m.def)
                {
                    found.push(m.def);
                }
            }
        }
        let what = if ty { "an associated type" } else { "a function" };
        match found[..] {
            [def] => Ok(def),
            [] => self.err(
                line,
                format!("`{shown}` has no {what} `{name}`: no trait that bounds it declares one"),
            ),
            _ => self.err(
                line,
                format!("`{shown}::{name}` is ambiguous: more than one trait that bounds `{shown}` declares it"),
            ),
        }
    }

    fn projection(&self, base: Def, shown: &str, name: &str, line: usize) -> R<Def> {
        self.assoc_item(base, shown, name, true, line)
    }

    /// The use of `def` at `id`, where `line` names it.
    fn record(&mut self, id: ExprId, def: Def, line: usize) {
        self.reach(def, line);
        self.uses.insert(id, def);
    }

    /// `path`, as `resolve_path` finds it, noting a use of the prelude.
    fn path_def(&mut self, path: &[String], want: Want, line: usize) -> R<Def> {
        let def = self.resolve_path(path, want, line)?;
        self.reach(def, line);
        Ok(def)
    }

    /// A name outside the prelude that reaches into it makes the prelude's
    /// items part of the program (and, until the checker knows generics,
    /// makes the program one it refuses).
    fn reach(&mut self, def: Def, line: usize) {
        let item = match def {
            Def::Fn(i)
            | Def::Struct(i)
            | Def::Enum(i)
            | Def::Variant(i, _)
            | Def::Const(i)
            | Def::Static(i)
            | Def::Method(i, _)
            | Def::Trait(i)
            | Def::AssocType(i, _)
            | Def::TraitMethod(i, _)
            | Def::TypeParam(i, _)
            | Def::SelfTy(i) => i,
            Def::Local(_) | Def::Builtin(_) | Def::Prim(_) => return,
        };
        if Some(self.item_mod[item.0]) == self.prelude
            && Some(self.cur_mod) != self.prelude
            && self.prelude_use.is_none()
        {
            self.prelude_use = Some(Error::new(
                &self.file,
                line,
                format!(
                    "`{}` is in the prelude, which is not supported yet (stage 2)",
                    self.item_names[item.0]
                ),
            ));
        }
    }

    /// A path expression: a value, or the function a type parameter's
    /// bound gives (`T::zero`).
    fn value_path(&mut self, id: ExprId, path: &[String], line: usize) -> R<()> {
        let base = self.param_head(&path[0]).or_else(|| match self.self_ctx {
            Some(SelfCtx::Trait(_)) => self.self_head(&path[0]),
            _ => None,
        });
        if let (Some(base), [_, name]) = (base, path) {
            let def = self.assoc_item(base, &path[0], name, false, line)?;
            self.record(id, def, line);
            self.assoc_of.insert(id, base);
            return Ok(());
        }
        let def = self.path_def(path, Want::Value, line)?;
        self.record(id, def, line);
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
                Stmt::LetPat { pat, ty, init, .. } => {
                    if let Some(t) = ty {
                        self.ty(t)?;
                    }
                    self.expr(init)?;
                    let mut binder = Binder { reuse: None, introduced: Vec::new() };
                    self.pattern(pat, &mut binder)?;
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

    fn expr(&mut self, e: &Expr) -> R<()> {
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
            ExprKind::TupleField { expr, .. } | ExprKind::Try(expr) => self.expr(expr)?,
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
            ExprKind::Binary { lhs, rhs, .. } => {
                self.expr(lhs)?;
                self.expr(rhs)?;
            }
            ExprKind::Assign { target, value, .. } => {
                self.expr(target)?;
                self.expr(value)?;
            }
            ExprKind::Cast { expr, ty } => {
                self.expr(expr)?;
                self.ty(ty)?;
            }
            ExprKind::Call { callee, args } => {
                self.expr(callee)?;
                args.iter().try_for_each(|a| self.expr(&a.expr))?;
            }
            ExprKind::MethodCall { recv, args, .. } => {
                self.expr(recv)?;
                args.iter().try_for_each(|a| self.expr(&a.expr))?;
            }
            ExprKind::Field { expr, .. } => self.expr(expr)?,
            ExprKind::Index { expr, index } => {
                self.expr(expr)?;
                self.expr(index)?;
            }
            ExprKind::Range { lo, hi } => {
                for x in [lo, hi].into_iter().flatten() {
                    self.expr(x)?;
                }
            }
            ExprKind::StructLit { path, fields } => {
                let def = self.path_def(path, Want::Adt, e.line)?;
                self.record(e.id, def, e.line);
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
            ExprKind::For { var, var_id, iter, body } => {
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
                    self.arm(&arm.pat, |r| r.expr(&arm.body))?;
                }
            }
            ExprKind::Block(b) | ExprKind::Unsafe(b) => self.block(b)?,
            ExprKind::Return(v) => {
                if let Some(x) = v {
                    self.expr(x)?;
                }
            }
        }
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
                    self.record(p.id, def, p.line);
                    return Ok(());
                }
                Def::Variant(t, i) if self.enum_variants[&t][i].1 => {
                    self.record(p.id, def, p.line);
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
                self.record(p.id, def, p.line);
            }
            PatKind::Tuple { path, pats, .. } => {
                let def = self.path_def(path, Want::Variant, p.line)?;
                self.record(p.id, def, p.line);
                pats.iter().try_for_each(|q| self.pattern(q, b))?;
            }
            PatKind::Struct { path, fields, .. } => {
                let def = self.path_def(path, Want::Adt, p.line)?;
                self.record(p.id, def, p.line);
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
