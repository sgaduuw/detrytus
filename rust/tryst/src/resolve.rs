//! Name resolution (docs/tryst.md sections 2 and 6): what every name in
//! every expression, type and pattern stands for.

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
}

/// A file read and parsed, with its module's place in the program.
pub(crate) struct LoadedModule {
    pub path: Path,
    pub file: String,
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
    /// One per item.
    pub meta: Vec<ItemMeta>,
    /// What each name stands for, by the node that holds it: a path
    /// expression, a struct literal, a type, a path or variant pattern.
    pub uses: HashMap<ExprId, Def>,
    /// The local each binding site declares, by the site's id: a
    /// parameter, `self`, a `let`, a loop variable, a name in a pattern.
    pub bindings: HashMap<ExprId, LocalId>,
    pub locals: Vec<LocalInfo>,
    /// Methods and associated functions by type and name.
    pub(crate) methods: HashMap<(ItemId, String), Def>,
}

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
    "tins", "lzt", "tzt", "nzt", "band", "bor", "bxor", "bsh", "sys",
];

/// Names in scope everywhere, below a module's own: the primitive types
/// and the panicking functions (section 9).
fn prelude(name: &str) -> Option<Def> {
    Some(match name {
        "bool" => Def::Prim(Prim::Bool),
        "Trit" => Def::Prim(Prim::Trit),
        "Tryte" => Def::Prim(Prim::Tryte),
        "Word" => Def::Prim(Prim::Word),
        "DWord" => Def::Prim(Prim::DWord),
        "Float" => Def::Prim(Prim::Float),
        "panic" => Def::Builtin("panic"),
        "assert" => Def::Builtin("assert"),
        "assert_eq" => Def::Builtin("assert_eq"),
        _ => return None,
    })
}

/// Symbols the start code defines (section 6): a root item may not take
/// them, unless it is the `extern fn` that declares one.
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
    names: HashMap<String, Decl>,
    /// Names its `use` items bring in: seen from inside the module only.
    imports: HashMap<String, Decl>,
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
    enum_variants: HashMap<ItemId, Vec<String>>,
    methods: HashMap<(ItemId, String), MethodDecl>,
    uses: HashMap<ExprId, Def>,
    bindings: HashMap<ExprId, LocalId>,
    locals: Vec<LocalInfo>,
    /// Where the walk is: the module and its file.
    cur_mod: usize,
    file: String,
    /// The names in scope in the body being walked, innermost last.
    scopes: Vec<(String, LocalId)>,
}

/// Names declared, with what the declarer wrote about it.
struct Declared {
    items: Vec<(Path, Item)>,
    item_mod: Vec<usize>,
    uses: Vec<(usize, Vec<String>, usize)>,
    impls: Vec<(ItemId, usize)>,
    externs: Vec<(usize, String, usize)>,
}

pub(crate) fn resolve(modules: Vec<LoadedModule>) -> R<Program> {
    let mut r = Resolver {
        mods: Vec::new(),
        item_names: Vec::new(),
        enum_variants: HashMap::new(),
        methods: HashMap::new(),
        uses: HashMap::new(),
        bindings: HashMap::new(),
        locals: Vec::new(),
        cur_mod: 0,
        file: String::new(),
        scopes: Vec::new(),
    };
    let d = r.declare(modules)?;
    r.check_extern_symbols(&d.externs)?;
    r.import(&d.uses)?;
    let mut items = d.items;
    r.collect_impls(&mut items, &d.impls)?;
    for (i, (_, item)) in items.iter().enumerate() {
        r.cur_mod = d.item_mod[i];
        r.file = r.mods[r.cur_mod].file.clone();
        r.item(item)?;
    }
    let meta = d
        .item_mod
        .iter()
        .map(|&m| ItemMeta { file: r.mods[m].file.clone(), module: r.mods[m].path.clone() })
        .collect();
    let methods = r.methods.into_iter().map(|(k, m)| (k, m.def)).collect();
    Ok(Program { items, meta, uses: r.uses, bindings: r.bindings, locals: r.locals, methods })
}

impl Resolver {
    fn err<T>(&self, line: usize, message: impl Into<String>) -> R<T> {
        Err(Error::new(&self.file, line, message.into()))
    }

    /// Identifiers may not be register names: a root item's name is its
    /// assembly symbol (section 2).
    fn check_ident(&self, name: &str, line: usize) -> R<()> {
        if Operands::reg(name).is_ok() {
            return self
                .err(line, format!("`{name}` is a register name, so it cannot name anything"));
        }
        Ok(())
    }

    fn check_item_name(&self, name: &str, line: usize, extern_fn: bool) -> R<()> {
        self.check_ident(name, line)?;
        if name == "builtin" {
            return self
                .err(line, "`builtin` names the builtins and may not name an item or a module");
        }
        if prelude(name).is_some() {
            return self.err(line, format!("`{name}` is a built-in name and may not name an item"));
        }
        if self.cur_mod == 0 && !extern_fn && START_SYMBOLS.contains(&name) {
            return self.err(
                line,
                format!(
                    "`{name}` is a symbol of the start code: only an `extern fn` may declare it"
                ),
            );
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
            externs: Vec::new(),
        };
        for (mi, m) in modules.into_iter().enumerate() {
            self.cur_mod = mi;
            self.file = m.file;
            for item in m.ast.items {
                let id = ItemId(d.items.len());
                let (name, public, line, def, extern_fn) = match &item {
                    Item::Mod { name, public, line } => {
                        let mut child = m.path.clone();
                        child.push(name.clone());
                        let target = Target::Module(index[&child]);
                        self.add_name(name, target, *public, *line, false)?;
                        continue;
                    }
                    Item::Use { path, line } => {
                        d.uses.push((mi, path.clone(), *line));
                        continue;
                    }
                    Item::Impl(i) => {
                        self.item_names.push(i.target.join("::"));
                        d.impls.push((id, mi));
                        d.item_mod.push(mi);
                        d.items.push((m.path.clone(), item));
                        continue;
                    }
                    Item::Fn(f) => (f.name.clone(), f.public, f.line, Def::Fn(id), false),
                    Item::Extern(f) => {
                        d.externs.push((mi, f.name.clone(), f.line));
                        (f.name.clone(), f.public, f.line, Def::Fn(id), true)
                    }
                    Item::Struct(s) => {
                        self.check_unique(
                            "field",
                            s.fields.iter().map(|f| (f.name.as_str(), f.line)),
                        )?;
                        (s.name.clone(), s.public, s.line, Def::Struct(id), false)
                    }
                    Item::Enum(e) => {
                        self.check_variants(e)?;
                        let names = e.variants.iter().map(|v| v.name.clone()).collect();
                        self.enum_variants.insert(id, names);
                        (e.name.clone(), e.public, e.line, Def::Enum(id), false)
                    }
                    Item::Const(c) => (c.name.clone(), c.public, c.line, Def::Const(id), false),
                    Item::Static(s) => (s.name.clone(), s.public, s.line, Def::Static(id), false),
                };
                self.add_name(&name, Target::Def(def), public, line, extern_fn)?;
                let mut path = m.path.clone();
                path.push(name.clone());
                self.item_names.push(name);
                d.item_mod.push(mi);
                d.items.push((path, item));
            }
        }
        Ok(d)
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

    fn add_name(
        &mut self,
        name: &str,
        target: Target,
        public: bool,
        line: usize,
        extern_fn: bool,
    ) -> R<()> {
        self.check_item_name(name, line, extern_fn)?;
        let here = self.cur_mod;
        let decl = Decl { target, public, module: here, line };
        if let Some(old) = self.mods[here].names.insert(name.to_string(), decl) {
            return self.err(
                line,
                format!("`{name}` is already declared in this module, on line {}", old.line),
            );
        }
        Ok(())
    }

    /// An `extern fn` is its bare assembly symbol wherever it is written,
    /// which a root item of that name would share (section 6).
    fn check_extern_symbols(&mut self, externs: &[(usize, String, usize)]) -> R<()> {
        for (mi, name, line) in externs {
            if *mi == 0 {
                continue;
            }
            if let Some(root) = self.mods[0].names.get(name) {
                self.file = self.mods[*mi].file.clone();
                return self.err(
                    *line,
                    format!(
                        "`extern fn {name}` is the assembly symbol `{name}`, which the root \
                         item on line {} has too",
                        root.line
                    ),
                );
            }
        }
        Ok(())
    }

    /// Phase two: `use` items, each a path from the root to a declared
    /// name. Only declared names can be reached, so `use` items never
    /// depend on each other and may form cycles between modules.
    fn import(&mut self, uses: &[(usize, Vec<String>, usize)]) -> R<()> {
        for (mi, path, line) in uses {
            self.cur_mod = *mi;
            self.file = self.mods[*mi].file.clone();
            let mut cur = Cursor::Module(0);
            for (i, seg) in path.iter().enumerate() {
                let shown = path[..=i].join("::");
                cur = match cur {
                    Cursor::Module(m) => self.in_module(m, seg, &shown, *line)?,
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
            let name = path.last().expect("a use path has a segment");
            let target = match cur {
                Cursor::Module(m) => Target::Module(m),
                Cursor::Def(d) => Target::Def(d),
            };
            let decl = Decl { target, public: false, module: *mi, line: *line };
            let scope = &mut self.mods[*mi];
            if let Some(old) = scope.names.get(name).or_else(|| scope.imports.get(name)) {
                let old_line = old.line;
                return self.err(
                    *line,
                    format!("`{name}` is already declared in this module, on line {old_line}"),
                );
            }
            scope.imports.insert(name.clone(), decl);
        }
        Ok(())
    }

    /// Phase three: each `impl` names its type, whose methods it adds.
    fn collect_impls(&mut self, items: &mut [(Path, Item)], impls: &[(ItemId, usize)]) -> R<()> {
        for &(id, mi) in impls {
            self.cur_mod = mi;
            self.file = self.mods[mi].file.clone();
            let Item::Impl(imp) = &items[id.0].1 else { unreachable!("an impl id") };
            let target = match self.resolve_path(&imp.target, Want::Type, imp.line)? {
                Def::Struct(t) | Def::Enum(t) => t,
                _ => {
                    return self.err(
                        imp.line,
                        format!(
                            "`{}` is not a struct or an enum, so it cannot have methods",
                            imp.target.join("::")
                        ),
                    );
                }
            };
            for (idx, m) in imp.methods.iter().enumerate() {
                self.check_ident(&m.name, m.line)?;
                self.add_method(target, &m.name, idx, id, m.public, m.line)?;
            }
            let path = items[target.0].0.clone();
            items[id.0].0 = path;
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
        if self.enum_variants.get(&ty).is_some_and(|v| v.iter().any(|n| n == name)) {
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

    /// `seg` in module `m`, as a path through the module reaches it.
    fn in_module(&self, m: usize, seg: &str, shown: &str, line: usize) -> R<Cursor> {
        let Some(decl) = self.mods[m].names.get(seg) else {
            return self
                .err(line, format!("`{shown}`: there is no `{seg}` in {}", self.module_name(m)));
        };
        if !self.visible(decl.public, decl.module) {
            return self
                .err(line, format!("`{shown}` is private to {}", self.module_name(decl.module)));
        }
        Ok(match decl.target {
            Target::Module(m) => Cursor::Module(m),
            Target::Def(d) => Cursor::Def(d),
        })
    }

    /// A name with no path before it: this module's own, then what it
    /// imports, then the prelude.
    fn head(&self, name: &str, line: usize) -> R<Cursor> {
        let scope = &self.mods[self.cur_mod];
        if let Some(decl) = scope.names.get(name).or_else(|| scope.imports.get(name)) {
            return Ok(match decl.target {
                Target::Module(m) => Cursor::Module(m),
                Target::Def(d) => Cursor::Def(d),
            });
        }
        match prelude(name) {
            Some(d) => Ok(Cursor::Def(d)),
            None => self.err(line, format!("unknown name `{name}`")),
        }
    }

    /// The variant or function `seg` of a struct or enum.
    fn member(&self, ty: ItemId, seg: &str, shown: &str, line: usize) -> R<Def> {
        if let Some(i) = self.enum_variants.get(&ty).and_then(|v| v.iter().position(|n| n == seg)) {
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
                return Ok(Def::Local(l));
            }
            if name == "self" {
                return self.err(line, "`self` is only available inside a method");
            }
        }
        if path[0] == "builtin" {
            return self.builtin(path, want, line);
        }
        let mut cur = self.head(&path[0], line)?;
        for (i, seg) in path.iter().enumerate().skip(1) {
            let so_far = path[..=i].join("::");
            cur = match cur {
                Cursor::Module(m) => self.in_module(m, seg, &so_far, line)?,
                Cursor::Def(Def::Struct(t) | Def::Enum(t)) => {
                    Cursor::Def(self.member(t, seg, &so_far, line)?)
                }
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
            Want::Value => !matches!(def, Def::Struct(_) | Def::Enum(_) | Def::Prim(_)),
            Want::Type => matches!(def, Def::Struct(_) | Def::Enum(_) | Def::Prim(_)),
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

    // --- bodies --------------------------------------------------------------

    fn item(&mut self, item: &Item) -> R<()> {
        self.scopes.clear();
        match item {
            Item::Fn(f) => self.function(f),
            Item::Extern(f) => {
                self.check_unique("parameter", f.params.iter().map(|p| (p.name.as_str(), p.line)))?;
                for p in &f.params {
                    self.ty(&p.ty)?;
                }
                f.ret.as_ref().map_or(Ok(()), |t| self.ty(t))
            }
            Item::Struct(s) => s.fields.iter().try_for_each(|f| self.ty(&f.ty)),
            Item::Enum(e) => {
                for v in &e.variants {
                    match &v.kind {
                        VariantKind::Unit => {}
                        VariantKind::Tuple(tys) => tys.iter().try_for_each(|t| self.ty(t))?,
                        VariantKind::Struct(fields) => {
                            fields.iter().try_for_each(|f| self.ty(&f.ty))?
                        }
                    }
                }
                Ok(())
            }
            Item::Const(c) => {
                self.ty(&c.ty)?;
                self.expr(&c.value)
            }
            Item::Static(s) => {
                self.ty(&s.ty)?;
                self.expr(&s.init)
            }
            Item::Impl(i) => i.methods.iter().try_for_each(|m| self.function(m)),
            Item::Mod { .. } | Item::Use { .. } => unreachable!("consumed by declare"),
        }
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
        self.scopes.clear();
        self.check_unique("parameter", f.params.iter().map(|p| (p.name.as_str(), p.line)))?;
        if let Some(r) = &f.receiver {
            let l = self.bind("self", r.id, r.line)?;
            self.scopes.push(("self".to_string(), l));
        }
        for p in &f.params {
            self.ty(&p.ty)?;
            let l = self.bind(&p.name, p.id, p.line)?;
            self.scopes.push((p.name.clone(), l));
        }
        if let Some(t) = &f.ret {
            self.ty(t)?;
        }
        self.block(&f.body)?;
        self.scopes.clear();
        Ok(())
    }

    fn ty(&mut self, t: &TypeExpr) -> R<()> {
        match &t.kind {
            TypeKind::Unit => {}
            TypeKind::Path(p) => {
                let def = self.resolve_path(p, Want::Type, t.line)?;
                self.uses.insert(t.id, def);
            }
            TypeKind::Array(elem, len) => {
                self.ty(elem)?;
                // A length is a constant: no local is in scope for it.
                let saved = std::mem::take(&mut self.scopes);
                let r = self.expr(len);
                self.scopes = saved;
                r?;
            }
            TypeKind::Slice(elem) => self.ty(elem)?,
            TypeKind::Ptr { to, .. } => self.ty(to)?,
        }
        Ok(())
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
            ExprKind::Path(p) => {
                let def = self.resolve_path(p, Want::Value, e.line)?;
                self.uses.insert(e.id, def);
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
                let def = self.resolve_path(path, Want::Adt, e.line)?;
                self.uses.insert(e.id, def);
                fields.iter().try_for_each(|f| self.expr(&f.value))?;
            }
            ExprKind::Array(elems) => elems.iter().try_for_each(|x| self.expr(x))?,
            ExprKind::Repeat { elem, count } => {
                self.expr(elem)?;
                let saved = std::mem::take(&mut self.scopes);
                let r = self.expr(count);
                self.scopes = saved;
                r?;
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
                    let mark = self.scopes.len();
                    let mut binder = Binder { reuse: None, introduced: Vec::new() };
                    self.pattern(&arm.pat, &mut binder)?;
                    self.scopes.extend(binder.introduced);
                    self.expr(&arm.body)?;
                    self.scopes.truncate(mark);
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

    fn pattern(&mut self, p: &Pattern, b: &mut Binder) -> R<()> {
        match &p.kind {
            PatKind::Wild | PatKind::Bool(_) | PatKind::Int(_) | PatKind::Range { .. } => {}
            PatKind::Bind(name) => {
                if b.introduced.iter().any(|(n, _)| n == name) {
                    return self
                        .err(p.line, format!("`{name}` is bound more than once in this pattern"));
                }
                let local = match &b.reuse {
                    // A later alternative binds what the first did.
                    Some(known) => {
                        match known.get(name) {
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
                        }
                    }
                    None => self.bind(name, p.id, p.line)?,
                };
                b.introduced.push((name.clone(), local));
            }
            PatKind::Path(path) => {
                let def = self.resolve_path(path, Want::UnitPattern, p.line)?;
                self.uses.insert(p.id, def);
            }
            PatKind::Tuple { path, pats, .. } => {
                let def = self.resolve_path(path, Want::Variant, p.line)?;
                self.uses.insert(p.id, def);
                pats.iter().try_for_each(|q| self.pattern(q, b))?;
            }
            PatKind::Struct { path, fields, .. } => {
                let def = self.resolve_path(path, Want::Adt, p.line)?;
                self.uses.insert(p.id, def);
                fields.iter().try_for_each(|f| self.pattern(&f.pat, b))?;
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

fn describe(want: Want) -> &'static str {
    match want {
        Want::Value => "a value",
        Want::Type => "a type",
        Want::Adt => "a struct or an enum variant",
        Want::Variant => "an enum variant",
        Want::UnitPattern => "an enum variant or a Trit value",
    }
}
