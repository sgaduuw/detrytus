//! Type checking (docs/tryst.md sections 3 to 7, 9 and 13 to 16): every
//! expression, pattern and written type gets its type, checked
//! bidirectionally: an expected type flows into literals and type
//! arguments, and an integer literal with none is a `Word`. A generic body
//! is checked once, against its bounds, and never instantiated here; each
//! call infers its own type arguments. Mutable places, `unsafe`,
//! constants, traits and derives are checked here too. Exhaustiveness,
//! moves and exclusivity are not.
//!
//! Public only for the crate's integration tests (tests/), which test it
//! directly; not a stable interface. `compile` is the entry.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use detrytus_asm::csr_name;

use crate::Error;
use crate::consts::fits;
use crate::resolve::{Def, ItemId, LocalId, PRELUDE, Path, Program};
use crate::syntax::*;
use crate::types::{
    Adts, ClosureId, Derived, EnumLayout, Field, Layout, TRYTE_TRITS, Ty, WORD_TRITS, bad_size,
    holds_borrow, is_generic, may_give_read_only, name, subst,
};

/// The largest nine-trit table `tlut` takes (isa.md 7.5).
const TABLE_MAX: i128 = (3i128.pow(TRYTE_TRITS) - 1) / 2;

pub(crate) mod atomic;
mod call;
mod closure;
mod derive;
mod drop;
pub(crate) mod format;
pub(crate) mod heap_place;
mod infer;
mod item;
pub(crate) mod memory;
mod method;
mod pattern;
mod place;
pub(crate) mod traits;
mod try_let;

pub use closure::{FnBoundTy, FnSig};
pub(crate) use place::{Storage, constant_index, is_part, is_place, is_there, storage};

/// How a callee or a binding holds its value (sections 5 and 7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalKind {
    /// `let` or `let mut`.
    Let,
    /// A parameter, or `self`.
    Param(Mode),
    /// A `for` loop's variable: a `Word` of a range or an iterator's
    /// item, owned, or a borrow of a slice's element, shared or (`for
    /// inout`) exclusive (section 25).
    For(Hold),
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
    /// `-> [T] from p` (section 19): the parameter the result views.
    pub from: Option<FromParam>,
}

/// The parameter a function's result is a view of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FromParam {
    Receiver,
    /// `params[n]`.
    Param(usize),
}

impl Sig {
    /// The parameter the result views, as an index into the arguments with
    /// the receiver first (a method call's `x`, or a trait method called
    /// by path's first argument), and that parameter's mode.
    pub fn lends(&self) -> Option<(usize, Mode)> {
        let shift = usize::from(self.receiver.is_some());
        match self.from? {
            FromParam::Receiver => Some((0, self.receiver?.0)),
            FromParam::Param(n) => Some((n + shift, self.params[n].mode)),
        }
    }
}

/// Whether `e` is a call of a function that returns a view of one of its
/// arguments (section 19): that argument, receiver first, and its mode.
fn lends(
    sigs: &HashMap<Def, Sig>,
    calls: &HashMap<ExprId, Callee>,
    e: &Expr,
) -> Option<(usize, Mode)> {
    match e.kind {
        ExprKind::Call { .. } | ExprKind::MethodCall { .. } => {
            sigs.get(&calls.get(&e.id)?.item)?.lends()
        }
        _ => None,
    }
}

/// What a call calls: a function, method, trait method or variant, and
/// its type arguments, one for each type parameter of the item that
/// declares it (in a trait, `Self` last). An argument may be a type
/// parameter of the function the call is in; a parameter of another
/// method of the callee's item is left as itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Callee {
    pub item: Def,
    pub type_args: Vec<Ty>,
    /// The argument for each of the callee's `Order` parameters, in
    /// order (ruling E): a constant, which makes its instance.
    pub orders: Vec<OrderArg>,
}

/// A constant `Order` (docs/tryst.md section 22): a variant, by its index
/// in `Order`, or a parameter of type `Order` of the function it is
/// written in, whose value is the instance's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderArg {
    Variant(usize),
    Param(LocalId),
}

/// `e` as a constant `Order`, if it is one: a path naming a variant of
/// `order`, or a parameter of type `Order` that the function cannot
/// change (`local` gives what is known of a local). Never `self`: an
/// instance is made per value of its parameters, not of its receiver
/// (ruling AL).
pub(crate) fn order_arg<'a>(
    uses: &HashMap<ExprId, Def>,
    local: impl Fn(LocalId) -> Option<&'a LocalTy>,
    order: ItemId,
    e: &Expr,
) -> Option<OrderArg> {
    match &e.kind {
        ExprKind::Path(p) if p.len() == 1 && p[0] == "self" => return None,
        ExprKind::Path(_) => {}
        _ => return None,
    }
    match uses.get(&e.id)? {
        Def::Variant(t, i) if *t == order => Some(OrderArg::Variant(*i)),
        Def::Local(l) => {
            let lt = local(*l)?;
            let fixed = matches!(lt.kind, LocalKind::Param(Mode::Let | Mode::Sink)) && !lt.mutable;
            (fixed && lt.ty == Ty::Adt(order, Vec::new())).then_some(OrderArg::Param(*l))
        }
        _ => None,
    }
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
    /// `Def::Method`, or a `Def::TraitMethod` for one a trait gives. `len`
    /// on an array or slice, `clone` and the methods on primitives
    /// (section 20) have no entry.
    pub methods: HashMap<ExprId, Def>,
    /// Every call of a function, method or trait method, by the call's
    /// id, with its type arguments.
    pub calls: HashMap<ExprId, Callee>,
    /// Every use of `format`, `write` or a print form, by its call's id.
    pub forms: HashMap<ExprId, format::Form>,
    /// What each struct and enum derives, in the order written.
    pub derives: HashMap<ItemId, Vec<Derived>>,
    /// The prelude's compiler-known traits, by item.
    pub known: HashMap<ItemId, Derived>,
    /// The bounds each function's, method's and trait method's body may
    /// use: a type parameter or projection, and a trait it has.
    pub bounds: HashMap<Def, Vec<(Ty, ItemId)>>,
    /// Each `impl`'s type, written in the impl's own parameters.
    pub impl_self: HashMap<ItemId, Ty>,
    /// Each trait impl's associated types, by name.
    pub impl_assoc: HashMap<ItemId, Vec<(String, Ty)>>,
    /// The prelude's `Option` and `Result`, which `?` takes.
    pub option: Option<ItemId>,
    pub result: Option<ItemId>,
    /// The prelude's `Order`, a function parameter of which is a
    /// compile-time constant (ruling E).
    pub order: Option<ItemId>,
    /// The prelude's `Drop` (section 29).
    pub drop: Option<ItemId>,
    /// Every `Fn` bound (section 24), with its types.
    pub fn_bounds: Vec<FnBoundTy>,
    /// Each call of a value (a closure, a function passed as one, or a
    /// parameter with an `Fn` bound), by the call's id: the signature the
    /// call has, and the trait that says how it uses the value.
    pub value_calls: HashMap<ExprId, FnSig>,
    /// `--section PREFIX` (section 28): the prefix every symbol the
    /// program defines carries. Set after the checks, by the driver.
    pub section: Option<String>,
    /// What each body drops, and where (section 29). Set by the driver,
    /// from the move check.
    pub moves: crate::moves::MoveInfo,
}

impl Typed {
    /// A symbol the program defines, as the output spells it: in a
    /// section, under the prefix and `$`, so that two sections and a host
    /// never share one (section 28).
    pub fn own(&self, symbol: &str) -> String {
        match &self.section {
            Some(prefix) => format!("{prefix}${symbol}"),
            None => symbol.to_string(),
        }
    }

    /// Whether the body of `def`, a function or a method, is generic: it
    /// has type parameters of its own or of its `impl`, so it is code only
    /// at its instances.
    pub fn generic_body(&self, def: Def) -> bool {
        let (item, method) = match def {
            Def::Fn(id) => (id, None),
            Def::Method(id, k) => (id, Some(k)),
            // A trait's default body is in the trait's `Self`.
            Def::TraitMethod(..) => return true,
            _ => return false,
        };
        self.program
            .type_params
            .get(&item)
            .is_some_and(|ps| ps.iter().any(|p| p.method.is_none() || p.method == method))
    }

    /// Whether a value of `ty` is copied rather than moved in the body of
    /// `within` (section 8), whose bounds may make a parameter `Copy`.
    pub fn is_copy(&self, ty: &Ty, within: Def) -> bool {
        let bounds = self.bounds.get(&within).map_or(&[][..], Vec::as_slice);
        let bounded = |t: &Ty, d| traits::bounded(bounds, &self.known, t, d);
        crate::types::is_copy(ty, &self.derives, &bounded)
    }

    /// Whether `ty` is a `Copy` struct whose one field is a `Word`, a raw
    /// pointer or another such struct: it is held as that word is
    /// (section 7). In generic code a field of a parameter's type is none
    /// of these.
    pub(crate) fn is_one_word(&self, ty: &Ty) -> bool {
        let Ty::Adt(id, args) = ty else { return false };
        let Some([field]) = self.adts.structs.get(id).map(Vec::as_slice) else { return false };
        crate::types::is_copy(ty, &self.derives, &|_, _| false)
            && match &self.field_types(std::slice::from_ref(field), args)[0] {
                Ty::Word | Ty::Ptr(..) => true,
                inner => self.is_one_word(inner),
            }
    }

    /// Whether a value of `ty` holds a borrow (section 26).
    pub fn holds_borrow(&self, ty: &Ty) -> bool {
        let i = self.impls();
        holds_borrow(ty, &self.adts, &|x| i.normalize(x))
    }

    pub(crate) fn may_give_read_only(&self, ty: &Ty, given: &Ty) -> bool {
        let i = self.impls();
        may_give_read_only(ty, given, &self.adts, &|x| i.normalize(x))
    }

    /// The `impl` of `Drop` for `ty` itself, and its arguments there.
    pub(crate) fn drop_impl(&self, ty: &Ty) -> Option<(ItemId, Vec<Ty>)> {
        self.impls().impl_for(self.drop?, ty)
    }

    /// Whether a value of `ty` has anything to run when it is dropped
    /// (section 29). In a generic body a type parameter may.
    pub(crate) fn needs_drop(&self, ty: &Ty) -> bool {
        let i = self.impls();
        let drops = |t: &Ty| self.drop_impl(t).is_some();
        crate::types::needs_drop(ty, &self.adts, &|x| i.normalize(x), &drops)
    }

    /// `needs_drop` in the body of `def`, whose bounds may say that a type
    /// parameter is `Copy`. The graph and the drop list both ask it here.
    pub(crate) fn needs_drop_in(&self, ty: &Ty, def: Def) -> bool {
        !self.is_copy(ty, def) && self.needs_drop(ty)
    }

    /// Whether the parts of `ty` never end (`types::endless`).
    pub(crate) fn endless(&self, ty: &Ty) -> bool {
        let i = self.impls();
        crate::types::endless(ty, &self.adts, &|x| i.normalize(x))
    }

    /// Why `ty` is refused for its size (`types::bad_size`).
    pub(crate) fn bad_size(&self, ty: &Ty, sound: &RefCell<HashSet<Ty>>) -> Option<String> {
        let i = self.impls();
        bad_size(ty, &self.adts, &|x| i.normalize(x), sound, &|t| name(t, &self.program))
    }

    /// The element of an array in `ty` that holds a borrow, which no
    /// collection may (section 26).
    pub(crate) fn collected_borrow(&self, ty: &Ty) -> Option<Ty> {
        let i = self.impls();
        crate::types::collected_borrow(ty, &self.adts, &|x| i.normalize(x))
    }

    /// Whether `e` calls a function that returns a view of an argument
    /// (`Sig::lends`).
    pub fn lends(&self, e: &Expr) -> Option<(usize, Mode)> {
        lends(&self.sigs, &self.calls, e)
    }

    /// Which `impl` gives a type a trait, and what a projection is.
    pub(crate) fn impls(&self) -> traits::Impls<'_> {
        traits::Impls { p: &self.program, impl_self: &self.impl_self, impl_assoc: &self.impl_assoc }
    }

    // The layouts lowering reads, each field's projections made the types
    // their `impl`s give: the one way fields are laid out and read.

    pub(crate) fn layout(&self, ty: &Ty) -> Layout {
        let i = self.impls();
        self.adts.layout(ty, &|x| i.normalize(x))
    }

    pub(crate) fn struct_layout(&self, s: ItemId, args: &[Ty]) -> (Vec<i64>, Layout) {
        let i = self.impls();
        self.adts.struct_layout(s, args, &|x| i.normalize(x))
    }

    pub(crate) fn enum_layout(&self, e: ItemId, args: &[Ty]) -> EnumLayout {
        let i = self.impls();
        self.adts.enum_layout(e, args, &|x| i.normalize(x))
    }

    pub(crate) fn tuple_layout(&self, elems: &[Ty]) -> (Vec<i64>, Layout) {
        let i = self.impls();
        self.adts.tuple_layout(elems, &|x| i.normalize(x))
    }

    /// The offsets of what closure `c` keeps at type arguments `args`, and
    /// its layout (abi.md 2.6).
    pub(crate) fn closure_layout(&self, c: ClosureId, args: &[Ty]) -> (Vec<i64>, Layout) {
        let i = self.impls();
        self.adts.closure_layout(c, args, &|x| i.normalize(x))
    }

    /// What closure `c` keeps of each capture at `args`: the types of the
    /// words of its value.
    pub(crate) fn closure_fields(&self, c: ClosureId, args: &[Ty]) -> Vec<Ty> {
        let i = self.impls();
        self.adts.closures[c.0 as usize].fields(args, &|x| i.normalize(x))
    }

    /// The types of `fields` at `args`, as their layouts have them.
    pub(crate) fn field_types(&self, fields: &[Field], args: &[Ty]) -> Vec<Ty> {
        let i = self.impls();
        Adts::field_types(fields, args, &|x| i.normalize(x))
    }
}

type R<T> = Result<T, Error>;

/// Where the walk is: the item being checked.
#[derive(Default)]
struct Body {
    /// The item being checked.
    item: Option<ItemId>,
    /// The function, method or trait default whose body is being
    /// checked; `None` outside a body.
    def: Option<Def>,
    /// The method whose own `where` clause or `Fn` bounds are being read.
    method: Option<usize>,
    file: String,
    module: Path,
    /// The bounds the code being checked may use (`Typed::bounds`).
    bounds: Vec<(Ty, ItemId)>,
    /// The `Fn` bounds it may use: a type parameter, and how it is called.
    fn_bounds: Vec<(Ty, FnSig)>,
    /// The function's result type; `None` outside a function.
    ret: Option<Ty>,
    unsafe_depth: u32,
    /// How many closures the code being checked is inside.
    closures: u32,
    /// One per enclosing loop: whether a `break` leaves it.
    loops: Vec<bool>,
    /// For each `while` condition being checked, how many loops enclose
    /// it: a `break` or `continue` with no loop of its own inside the
    /// condition is refused.
    while_conds: Vec<usize>,
}

struct Checker<'p> {
    p: &'p Program,
    body: Body,
    types: HashMap<ExprId, Ty>,
    locals: Vec<Option<LocalTy>>,
    sigs: HashMap<Def, Sig>,
    adts: Adts,
    /// The types found not to contain themselves (`types::inside_itself`).
    sized: RefCell<HashSet<Ty>>,
    consts: HashMap<ItemId, i128>,
    /// Constants being evaluated, to catch one that needs itself.
    evaluating: Vec<ItemId>,
    statics: HashMap<ItemId, Ty>,
    methods: HashMap<ExprId, Def>,
    /// Immutable locals declared without a value (`let y: T;`), which a
    /// plain `=` may assign (section 5; Task 7 checks it is once).
    deferred: HashSet<LocalId>,
    /// Set once every struct and enum has its fields, so sizes can be
    /// computed and borrows found; types made before then wait in
    /// `to_size`, and arrays' elements in `to_collect`.
    adts_ready: bool,
    to_size: Vec<(Ty, String, usize)>,
    to_collect: Vec<(Ty, String, usize)>,
    /// Set once every bound's types are known, so bounds can be checked;
    /// types written before then wait in `to_bound`.
    bounds_ready: bool,
    to_bound: Vec<Written>,
    forms: HashMap<ExprId, format::Form>,
    calls: HashMap<ExprId, Callee>,
    derives: HashMap<ItemId, Vec<Derived>>,
    known: HashMap<ItemId, Derived>,
    /// The prelude's `Sync` and `UnsafeCell`, which a static's type is
    /// checked for (section 23), and its `Option` and `Result`: the
    /// methods on primitives give an `Option`, and `?` takes either.
    sync: Option<ItemId>,
    unsafe_cell: Option<ItemId>,
    option: Option<ItemId>,
    result: Option<ItemId>,
    order: Option<ItemId>,
    /// The prelude's `Drop` (section 29).
    drop: Option<ItemId>,
    /// The prelude's `Iterator`, which a `for` runs over, and `Range`,
    /// which `a..b` is as a method's receiver (section 25).
    iterator: Option<ItemId>,
    range: Option<ItemId>,
    bounds: HashMap<Def, Vec<(Ty, ItemId)>>,
    impl_self: HashMap<ItemId, Ty>,
    /// Each trait `impl`'s associated types, by name.
    impl_assoc: HashMap<ItemId, Vec<(String, Ty)>>,
    /// The type variables of the calls being checked (crate::check::infer).
    vars: Vec<Option<Ty>>,
    fn_bounds: Vec<FnBoundTy>,
    /// The `Fn` bound a closure or a function passed as an argument
    /// meets, by the argument's id, set by the call before its arguments
    /// are checked: a closure reads its parameters from it.
    fn_hints: HashMap<ExprId, FnSig>,
    /// Closures whose bodies wait for the bound they meet (section 24),
    /// in the order made: checked when a bound or a call needs them, and
    /// at the latest when their function's body is done.
    pending: Vec<closure::Pending>,
    /// Closures whose signatures may still hold the variables of a use
    /// being checked, put in when that use is finished.
    open_closures: Vec<ClosureId>,
    value_calls: HashMap<ExprId, FnSig>,
}

/// A struct or enum written with arguments, in the item (and the method's
/// bounds) `scope`, whose bounds are still to be checked.
struct Written {
    scope: (ItemId, Option<usize>),
    id: ItemId,
    args: Vec<Ty>,
    line: usize,
}

pub fn check(p: Program) -> Result<Typed, Error> {
    let mut c = Checker {
        p: &p,
        body: Body::default(),
        types: HashMap::new(),
        locals: vec![None; p.locals.len()],
        sigs: HashMap::new(),
        adts: Adts::default(),
        sized: RefCell::default(),
        consts: HashMap::new(),
        evaluating: Vec::new(),
        statics: HashMap::new(),
        methods: HashMap::new(),
        deferred: HashSet::new(),
        adts_ready: false,
        to_size: Vec::new(),
        to_collect: Vec::new(),
        bounds_ready: false,
        to_bound: Vec::new(),
        calls: HashMap::new(),
        forms: HashMap::new(),
        derives: HashMap::new(),
        known: HashMap::new(),
        sync: None,
        unsafe_cell: None,
        option: None,
        result: None,
        order: None,
        drop: None,
        iterator: None,
        range: None,
        bounds: HashMap::new(),
        impl_self: HashMap::new(),
        impl_assoc: HashMap::new(),
        vars: Vec::new(),
        fn_bounds: Vec::new(),
        fn_hints: HashMap::new(),
        pending: Vec::new(),
        open_closures: Vec::new(),
        value_calls: HashMap::new(),
    };
    c.program()?;
    let Checker {
        types,
        locals,
        sigs,
        adts,
        consts,
        statics,
        methods,
        calls,
        forms,
        derives,
        known,
        bounds,
        impl_self,
        impl_assoc,
        option,
        result,
        order,
        drop,
        fn_bounds,
        value_calls,
        ..
    } = c;
    let locals = locals.into_iter().map(|l| l.expect("every local is checked")).collect();
    Ok(Typed {
        program: p,
        types,
        locals,
        sigs,
        adts,
        consts,
        statics,
        methods,
        calls,
        forms,
        derives,
        known,
        bounds,
        impl_self,
        impl_assoc,
        option,
        result,
        order,
        drop,
        fn_bounds,
        value_calls,
        section: None,
        moves: Default::default(),
    })
}

// --- shared helpers ------------------------------------------------------

impl Checker<'_> {
    fn err<T>(&self, line: usize, message: impl Into<String>) -> R<T> {
        Err(Error::new(&self.body.file, line, message.into()))
    }

    fn show(&self, ty: &Ty) -> String {
        name(ty, self.p)
    }

    /// Whether a value of `ty` is copied when used, with the bounds in
    /// scope (section 8).
    fn copy(&self, ty: &Ty) -> bool {
        self.lacks_known(ty, Derived::Copy).is_none()
    }

    /// Runs `f` as the walk of item `id`, in its file and module.
    fn set_local(&mut self, l: LocalId, t: LocalTy) {
        self.locals[l.0 as usize] = Some(t);
    }

    fn local(&self, l: LocalId) -> &LocalTy {
        self.locals[l.0 as usize].as_ref().expect("a local is bound before it is used")
    }

    // --- types ---------------------------------------------------------------

    fn ty(&mut self, t: &TypeExpr) -> R<Ty> {
        let ty = match &t.kind {
            TypeKind::Unit => Ty::Unit,
            TypeKind::Path(path) => match self.p.uses[&t.id] {
                Def::Prim(p) => Ty::from_prim(p),
                Def::Struct(id) | Def::Enum(id) => {
                    self.type_args(id, &path.join("::"), &[], t.line)?;
                    Ty::Adt(id, Vec::new())
                }
                Def::TypeParam(item, i) => Ty::Param(item, i),
                Def::SelfTy(i) => self.self_ty(i, t.line)?,
                Def::AssocType(tr, i) => {
                    let base = match self.p.assoc_of[&t.id] {
                        Def::TypeParam(item, n) => Ty::Param(item, n),
                        Def::SelfTy(x) => self.self_ty(x, t.line)?,
                        other => unreachable!("a projection of a parameter, not {other:?}"),
                    };
                    self.normalize(&Ty::Assoc(Box::new(base), tr, i))
                }
                other => unreachable!("the resolver gives a type, not {other:?}"),
            },
            TypeKind::Generic(path, args) => {
                let (Def::Struct(id) | Def::Enum(id)) = self.p.uses[&t.id] else {
                    unreachable!("the resolver gives type arguments only to a struct or enum")
                };
                let mut tys = Vec::new();
                for a in args {
                    tys.push(self.ty(a)?);
                }
                self.type_args(id, &path.join("::"), &tys, t.line)?;
                self.written(id, &tys, t.line)?;
                let ty = Ty::Adt(id, tys);
                if let Some(held) = self.adts.on_heap(&ty).cloned() {
                    self.no_collected_borrow(&held, t.line)?;
                }
                ty
            }
            TypeKind::Tuple(elems) => {
                let mut tys = Vec::new();
                for e in elems {
                    let ty = self.ty(e)?;
                    self.no_borrow(&ty, "a tuple element", e.line)?;
                    tys.push(ty);
                }
                Ty::Tuple(tys)
            }
            TypeKind::Array(elem, len) => {
                let el = self.ty(elem)?;
                self.no_slice(&el, "an array's element", t.line)?;
                self.no_collected_borrow(&el, t.line)?;
                let ty = Ty::Array(Box::new(el), self.length(len)?);
                self.sized(&ty, t.line)?;
                ty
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

    /// A slice is a borrow, which no value stores (section 13): not a
    /// type argument, not a tuple element.
    fn no_borrow(&self, ty: &Ty, what: &str, line: usize) -> R<()> {
        if matches!(ty, Ty::Slice(_)) {
            return self
                .err(line, format!("a borrow cannot be {what}: `{}` is a slice", self.show(ty)));
        }
        Ok(())
    }

    /// `Self` as a type: an impl's type, or the parameter a trait has for
    /// the type it is for.
    fn self_ty(&self, item: ItemId, line: usize) -> R<Ty> {
        if let Item::Trait(_) = &self.p.items[item.0].1 {
            return Ok(self.trait_self(item));
        }
        // None yet only while that type itself is read.
        self.impl_self.get(&item).cloned().map_or_else(
            || self.err(line, "`Self` cannot be part of the type its `impl` is for"),
            Ok,
        )
    }

    /// `Self` in trait `tr`: its parameter after its methods' own.
    fn trait_self(&self, tr: ItemId) -> Ty {
        Ty::Param(tr, self.p.type_params.get(&tr).map_or(0, Vec::len) as u32)
    }

    /// Refuses `args` given to the struct or enum `id` unless there is one
    /// for each of its parameters, and a borrow among them.
    fn type_args(&self, id: ItemId, shown: &str, args: &[Ty], line: usize) -> R<()> {
        let want = self.p.type_params.get(&id).map_or(0, Vec::len);
        if want != args.len() {
            let n = plural(want, "type argument");
            let hint = if args.is_empty() {
                format!(": write `{shown}[..]`")
            } else {
                format!(", but {} are given", args.len())
            };
            return self.err(line, format!("`{shown}` takes {n}{hint}"));
        }
        args.iter().try_for_each(|a| self.no_borrow(a, "a type argument", line))
    }

    /// Refuses the struct or enum `id` at `args` unless its bounds hold of
    /// them, once bounds can be checked.
    fn written(&mut self, id: ItemId, args: &[Ty], line: usize) -> R<()> {
        if self.bounds_ready {
            return self.meets_bounds(id, args, line);
        }
        let scope = (self.body.item.expect("a type is in an item"), self.body.method);
        self.to_bound.push(Written { scope, id, args: args.to_vec(), line });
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
            (_, Ty::Slice(b)) if self.adts.row(got) == Some(&**b) => {
                ": write `x[..]` to pass its elements as a slice"
            }
            // Two closures, or two types alike but for the closures in
            // them, are told apart by why (section 24).
            _ if self.show(got) == self.show(want) && self.show(got).contains("closure") => {
                ": each closure has a type of its own"
            }
            _ => "",
        };
        let (want_shown, got_shown) = self.show_apart(want, got);
        self.err(line, format!("expected {want_shown}, found {got_shown}{hint}"))
    }

    /// Two types quoted for an error, told apart when they are shown
    /// alike: a program's own `Order` beside the prelude's, which is then
    /// called the prelude's.
    fn show_apart(&self, a: &Ty, b: &Ty) -> (String, String) {
        let (sa, sb) = (format!("`{}`", self.show(a)), format!("`{}`", self.show(b)));
        if sa != sb {
            return (sa, sb);
        }
        let mark = |t: &Ty, s: String| match t {
            Ty::Adt(id, _) if self.p.items[id.0].0[0] == crate::resolve::PRELUDE => {
                format!("the prelude's {s}")
            }
            _ => s,
        };
        (mark(a, sa), mark(b, sb))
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

    /// Refuses a type larger than a word can count, once sizes can be computed.
    fn sized(&mut self, ty: &Ty, line: usize) -> R<()> {
        if self.adts_ready {
            let file = self.body.file.clone();
            self.fits_memory(ty, &file, line)
        } else {
            self.to_size.push((ty.clone(), self.body.file.clone(), line));
            Ok(())
        }
    }

    /// Whether a value of `ty` holds a borrow (section 26), its
    /// projections made the types their `impl`s give.
    fn holds(&self, ty: &Ty) -> bool {
        holds_borrow(ty, &self.adts, &|x| self.normalize(x))
    }

    /// Refuses an array type written with an element that holds a borrow:
    /// a collection never holds one (section 26). A value's own array is
    /// refused by the move check, which names the borrow.
    fn no_collected_borrow(&mut self, el: &Ty, line: usize) -> R<()> {
        if !self.adts_ready {
            self.to_collect.push((el.clone(), self.body.file.clone(), line));
            return Ok(());
        }
        let file = self.body.file.clone();
        self.collects_no_borrow(el, &file, line)
    }

    fn collects_no_borrow(&self, el: &Ty, file: &str, line: usize) -> R<()> {
        if self.holds(el) {
            return Err(Error::new(
                file,
                line,
                format!("`{}` holds a borrow, so it cannot go into a collection", self.show(el)),
            ));
        }
        Ok(())
    }

    fn fits_memory(&self, ty: &Ty, file: &str, line: usize) -> R<()> {
        match bad_size(ty, &self.adts, &|x| self.normalize(x), &self.sized, &|t| self.show(t)) {
            Some(message) => Err(Error::new(file, line, message)),
            None => Ok(()),
        }
    }

    /// Refuses moving a non-Copy value out of an array or slice element,
    /// which a move check cannot follow at a run-time index (Rust's
    /// E0508, R33). `e` is in a place that moves its value, as the end of a
    /// block or a `match` arm is, whatever then uses the block.
    fn no_move_by_index(&self, e: &Expr) -> R<()> {
        match self.stays_in(e) {
            Some(place) if !self.copy(&self.types[&e.id]) => self.err(
                e.line,
                format!("a `{}` cannot be moved out of {place}", self.show(&self.types[&e.id])),
            ),
            _ => Ok(()),
        }
    }

    /// What part `e` is reached through that nothing moves out of, and
    /// what to do instead: an element, `a[i]` or `a[i].f`, or a box's
    /// contents. A slice expression `a[i..j]` is a projection, neither.
    fn stays_in(&self, e: &Expr) -> Option<&'static str> {
        match &e.kind {
            ExprKind::Field { expr, .. } | ExprKind::TupleField { expr, .. } => self.stays_in(expr),
            ExprKind::Index { index, .. } if matches!(index.kind, ExprKind::Range { .. }) => None,
            ExprKind::Index { expr, .. } if self.adts.row(&self.types[&expr.id]).is_some() => Some(
                "a `Vec` by index: match on it, pass it to a `let` parameter, or take it out with `remove`",
            ),
            ExprKind::Index { .. } => {
                Some("an array or slice by index: match on it, or pass it to a `let` parameter")
            }
            ExprKind::Unary { op: UnOp::Deref, expr } if self.is_box(expr) => {
                Some("a `Box` through `*`: `into_inner()` gives up the box for what it holds")
            }
            _ => None,
        }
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

    /// The kinds that chain, which alone reach the parser's 1,000 levels
    /// (R30), are here; the rest nest through its 128-level limit and are
    /// in `other_kind`. So a level of a chain costs only this small frame,
    /// not every kind's locals, which a debug build does not share
    /// (detrytus #164).
    fn expr_kind(&mut self, e: &Expr, want: Option<&Ty>) -> R<Ty> {
        let line = e.line;
        match &e.kind {
            ExprKind::Try(x) => self.try_expr(x, want, line),
            ExprKind::TupleField { expr, index } => self.tuple_field(expr, *index, line),
            ExprKind::Binary { op, lhs, rhs } => self.binary(*op, lhs, rhs, want, line),
            ExprKind::Cast { expr, ty } => self.cast(expr, ty, line),
            ExprKind::Call { callee, args } => self.call(e.id, callee, args, want, line),
            ExprKind::MethodCall { recv, name, args } => {
                self.method_call(e.id, recv, name, args, want, line)
            }
            ExprKind::Field { expr, name } => self.field(expr, name, line),
            ExprKind::Index { expr, index } => self.index(expr, index),
            _ => self.other_kind(e, want),
        }
    }

    #[inline(never)]
    fn other_kind(&mut self, e: &Expr, want: Option<&Ty>) -> R<Ty> {
        let line = e.line;
        Ok(match &e.kind {
            ExprKind::IfLet { pat, scrutinee, then, otherwise } => {
                self.if_let(pat, scrutinee, then, otherwise.as_ref(), want)?
            }
            ExprKind::WhileLet { pat, scrutinee, body } => self.while_let(pat, scrutinee, body)?,
            ExprKind::GenericPath { path, args } => self.path(e, path, args, want)?,
            ExprKind::Tuple(elems) => self.tuple(elems, want)?,
            ExprKind::Unit => Ty::Unit,
            ExprKind::Int(v) => self.int_literal(*v, want, line)?,
            ExprKind::Char(c) => self.int_literal(*c as i128, want, line)?,
            ExprKind::Float(_) => Ty::Float,
            ExprKind::Str(_) => Ty::Slice(Box::new(Ty::Tryte)),
            ExprKind::Bool(_) => Ty::Bool,
            ExprKind::Path(p) => self.path(e, p, &[], want)?,
            ExprKind::Unary { op, expr } => self.unary(*op, expr, want, line)?,
            ExprKind::Assign { op, target, value } => {
                self.assign(*op, target, value, line)?;
                Ty::Unit
            }
            ExprKind::Closure { .. } => self.closure(e)?,
            ExprKind::Range { .. } => {
                return self.err(
                    line,
                    "a range is written only as a slice index, in a `for`, or before a method: `(a..b).sum()`",
                );
            }
            ExprKind::StructLit { path, fields } => self.struct_lit(e, path, fields, want)?,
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
                if !self.copy(&el) {
                    return self.err(
                        line,
                        format!(
                            "`[x; N]` repeats a Copy value, and `{}` is not Copy",
                            self.show(&el)
                        ),
                    );
                }
                let ty = Ty::Array(Box::new(el), n);
                self.sized(&ty, line)?;
                ty
            }
            ExprKind::If { links, otherwise } => self.if_chain(links, otherwise.as_ref(), want)?,
            ExprKind::While { cond, body } => {
                self.body.while_conds.push(self.body.loops.len());
                let c = self.cond(cond);
                self.body.while_conds.pop();
                c?;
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
            ExprKind::For { mode, var_id, iter, body, .. } => {
                let local = self.for_subject(e.id, *mode, iter)?;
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
                    // A closure's result may wait for its body (section 24).
                    Some(x) => {
                        self.arg_against(x, &ret)?;
                        self.no_move_by_index(x)?;
                    }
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
                // As Rust (E0590): which loop it would leave is not plain.
                if self.body.while_conds.last() == Some(&self.body.loops.len()) {
                    return self.err(
                        line,
                        format!("`{what}` in the condition of a `while`: put the test in the body"),
                    );
                }
                let Some(broke) = self.body.loops.last_mut() else {
                    return self.err(line, format!("`{what}` outside a loop"));
                };
                *broke |= what == "break";
                Ty::Never
            }
            ExprKind::Try(_)
            | ExprKind::TupleField { .. }
            | ExprKind::Binary { .. }
            | ExprKind::Cast { .. }
            | ExprKind::Call { .. }
            | ExprKind::MethodCall { .. }
            | ExprKind::Field { .. }
            | ExprKind::Index { .. } => unreachable!("a chain's kind, which `expr_kind` takes"),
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
                if matches!(t, Ty::Param(..) | Ty::Assoc(..)) {
                    return self.err(
                        line,
                        format!(
                            "`{}` has no `-`: a type parameter has only what its bounds give",
                            self.show(&t)
                        ),
                    );
                }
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
                let t = self.expr(x, None)?;
                if let Some(held) = self.adts.boxed(&t) {
                    return Ok(held.clone());
                }
                self.need_unsafe(line, "dereferencing a raw pointer")?;
                match t {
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
                let want = if compares(op) { None } else { want };
                self.operands(lhs, rhs, want)?
            }
        };
        self.operator(op, &l, &r, line)
    }

    /// Two operands of one type. A literal takes the other side's type,
    /// so `1 + t` is a Tryte when `t` is.
    fn operands(&mut self, lhs: &Expr, rhs: &Expr, want: Option<&Ty>) -> R<(Ty, Ty)> {
        if flexible(lhs) && !flexible(rhs) {
            let r = self.expr(rhs, want)?;
            Ok((self.expr(lhs, Some(&r))?, r))
        } else {
            let l = self.expr(lhs, want)?;
            let r = self.expr(rhs, Some(&l))?;
            Ok((l, r))
        }
    }

    /// What `l op r` gives, or why it is refused (section 4).
    fn operator(&mut self, op: BinOp, l: &Ty, r: &Ty, line: usize) -> R<Ty> {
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
            BinOp::Cmp | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                number || *ty == Ty::Trit || (!ty.is_primitive() && self.derived(op, ty, line)?)
            }
            // `Float` is not `Eq`, but has `==` (section 4).
            BinOp::Eq | BinOp::Ne => {
                ty.is_primitive() || matches!(ty, Ty::Ptr(..)) || self.derived(op, ty, line)?
            }
            BinOp::Shl | BinOp::Shr | BinOp::LogAnd | BinOp::LogOr => unreachable!("handled above"),
        };
        if !ok && *ty != Ty::Never {
            if matches!(ty, Ty::Param(..) | Ty::Assoc(..)) {
                return self.err(
                    line,
                    format!(
                        "`{}` has no `{sym}`: a type parameter has only what its bounds give",
                        self.show(ty)
                    ),
                );
            }
            return self.err(line, format!("`{sym}` does not take `{}`", self.show(ty)));
        }
        Ok(match op {
            BinOp::Cmp => Ty::Trit,
            _ if compares(op) => Ty::Bool,
            _ => ty.clone(),
        })
    }

    /// Whether `ty`, not a primitive, has `op` from the trait it is
    /// derived from (section 15): `==` and `!=` from `Eq`, the orderings
    /// and `<=>` from `Ord`; refused when it lacks the trait.
    fn derived(&mut self, op: BinOp, ty: &Ty, line: usize) -> R<bool> {
        if *ty == Ty::Never {
            return Ok(true);
        }
        let d = if matches!(op, BinOp::Eq | BinOp::Ne) { Derived::Eq } else { Derived::Ord };
        if let Some(part) = self.lacks_known(ty, d) {
            let sym = format!("`{}`", op_symbol(op));
            return self.err(line, self.lacks_message(&sym, ty, &part, d));
        }
        Ok(true)
    }

    /// Why `what` (an operator or `clone`) is refused on `ty`, whose part
    /// `part` lacks the compiler-known trait `d`.
    fn lacks_message(&self, what: &str, ty: &Ty, part: &Ty, d: Derived) -> String {
        let (t, p, dn) = (self.show(ty), self.show(part), d.name());
        if d == Derived::Clone && self.holds_cell(ty) {
            let is = match ty {
                Ty::Adt(id, _) if Some(*id) == self.unsafe_cell => "is",
                _ => "holds",
            };
            return format!("`{t}` {is} a cell, so it cannot be cloned");
        }
        match part {
            Ty::Param(..) | Ty::Assoc(..) if part == ty => {
                format!("`{t}` has no {what}: bound it `{t}: {dn}`")
            }
            _ if part == ty && !self.instead(ty, d).is_empty() => {
                format!("`{t}` is not `{dn}`, so it has no {what}{}", self.instead(ty, d))
            }
            Ty::Adt(..) if part == ty => format!(
                "`{t}` is not `{dn}`, so it has no {what}: derive `{dn}` on it{}",
                if d == Derived::Eq { ", or compare it by `match` or field by field" } else { "" }
            ),
            _ if part == ty => format!("`{t}` is not `{dn}`, so it has no {what}"),
            _ => format!(
                "{what} needs `{t}` to be `{dn}`, and `{p}` is not `{dn}`{}",
                if matches!(part, Ty::Param(..) | Ty::Assoc(..)) {
                    format!(": bound it `{p}: {dn}`")
                } else {
                    self.instead(part, d).to_string()
                }
            ),
        }
    }

    fn assign(&mut self, op: Option<BinOp>, target: &Expr, value: &Expr, line: usize) -> R<()> {
        let t = self.expr(target, None)?;
        // `let y: T;` is assigned with a plain `=` (section 5); Task 7
        // checks that happens once on every path.
        let deferred = op.is_none()
            && matches!(target.kind, ExprKind::Path(_))
            && matches!(self.p.uses[&target.id], Def::Local(l) if self.deferred.contains(&l));
        if !deferred {
            self.mutable_place(target, "assigned to")?;
        }
        if matches!(t, Ty::Slice(_)) {
            return self.err(line, "a slice is not assigned as a whole: assign its elements");
        }
        match op {
            None => {
                self.expect(value, &t)?;
                self.no_move_by_index(value)
            }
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
        // Only within these groups, a type to itself included: `bool`,
        // `()` and aggregates convert to nothing.
        let int = |t: &Ty| t.is_int() || *t == Ty::Trit;
        let ok = from == Ty::Never
            || (int(&from) && int(&to))
            || matches!(
                (&from, &to),
                (Ty::Word | Ty::Float, Ty::Float)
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

    /// `panic`, `assert`, `assert_eq`, their debug forms and
    /// `builtin::NAME` (section 9). A debug assert is checked as its
    /// `assert` is in every build, whether it runs or not.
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
            "assert" | "debug_assert" => {
                count(self, 1)?;
                self.expect(&args[0].expr, &Ty::Bool)?;
                return Ok(Ty::Unit);
            }
            "assert_eq" | "debug_assert_eq" => {
                count(self, 2)?;
                let (l, r) = self.operands(&args[0].expr, &args[1].expr, None)?;
                self.coerce(&r, &l, args[1].expr.line)?;
                if !l.is_primitive() {
                    return self.err(
                        line,
                        format!(
                            "`{shown}` compares two values of one primitive type, not `{}`",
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
        if b == "bsum" {
            count(self, 2)?;
            self.expect(&args[0].expr, &Ty::Word)?;
            self.expect(&args[1].expr, &Ty::Slice(Box::new(Ty::Tryte)))?;
            return Ok(Ty::Word);
        }
        if let "addr" | "addr_mut" = b {
            return self.address_of(shown, b == "addr_mut", args, line);
        }
        if let Some((params, ret)) = float_builtin(b) {
            count(self, params.len())?;
            for (a, ty) in args.iter().zip(params) {
                self.expect(&a.expr, ty)?;
            }
            return Ok(ret);
        }
        if let Some(sig) = atomic::signature(b) {
            return self.atomic((b, shown), sig, args, line);
        }
        if let Some(params) = memory::parameters(b) {
            return self.memory((b, shown), params, args, line);
        }
        // Positions that must be constants: tlut's table, tex's and
        // tins's position and length, csrr's CSR.
        let (arity, constant): (std::ops::RangeInclusive<usize>, &[usize]) = match b {
            "abs" | "tabs" | "lzt" | "tzt" | "nzt" => (1..=1, &[]),
            "tlut" => (3..=3, &[2]),
            "tex" => (3..=3, &[1, 2]),
            "tins" => (4..=4, &[2, 3]),
            "sys" => (1..=6, &[]),
            "csrr" => (1..=1, &[0]),
            _ => (2..=2, &[]),
        };
        if let "sys" | "csrr" = b {
            self.need_unsafe(line, format!("`{shown}`"))?;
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
        let mut consts = Vec::new();
        for (i, a) in args.iter().enumerate() {
            self.expect(&a.expr, &Ty::Word)?;
            if constant.contains(&i) {
                consts.push(self.const_eval(&a.expr)?);
            }
        }
        // The ISA's limits on them (R32): checked here rather than when
        // code is made, so code a build leaves out, a test or an arm no
        // value reaches, is held to them too.
        match b {
            "tlut" if consts[0].abs() > TABLE_MAX => {
                return self.err(
                    line,
                    format!(
                        "`{shown}` takes a nine-trit table, from {} to {TABLE_MAX} (isa.md 7.5), not {}",
                        -TABLE_MAX, consts[0]
                    ),
                );
            }
            "csrr" if i64::try_from(consts[0]).ok().and_then(csr_name).is_none() => {
                return self.err(
                    line,
                    format!("`{shown}` takes the number of a CSR, and {} is none", consts[0]),
                );
            }
            "tex" | "tins" => {
                let (pos, len) = (consts[0], consts[1]);
                if pos < 0 || len < 1 || pos + len > i128::from(WORD_TRITS) {
                    return self.err(
                        line,
                        format!(
                            "`{shown}` takes a field with 0 <= pos, 1 <= len and pos + len <= 27 (isa.md 7.3), not pos {pos} and len {len}"
                        ),
                    );
                }
            }
            _ => {}
        }
        Ok(Ty::Word)
    }

    fn field(&mut self, x: &Expr, name: &str, line: usize) -> R<Ty> {
        let t = self.expr(x, None)?;
        match &t {
            Ty::Adt(s, args) if self.adts.structs.contains_key(s) => {
                let s = *s;
                let Some(f) = self.adts.structs[&s].iter().find(|f| f.name == name) else {
                    return self.err(line, format!("`{}` has no field `{name}`", self.show(&t)));
                };
                if !self.visible(f.public, &self.p.meta[s.0].module) {
                    return self
                        .err(line, format!("field `{name}` of `{}` is private", self.show(&t)));
                }
                Ok(self.normalize(&subst(&f.ty, args)))
            }
            Ty::Adt(..) => self.err(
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
            _ if self.adts.row(&base).is_some() => self.adts.row(&base).expect("asked").clone(),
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

    /// `(a, b)`: each element takes the type expected of it, if any.
    fn tuple(&mut self, elems: &[Expr], want: Option<&Ty>) -> R<Ty> {
        let wants = match want {
            Some(Ty::Tuple(ts)) if ts.len() == elems.len() => Some(ts.clone()),
            _ => None,
        };
        let mut tys = Vec::new();
        for (k, x) in elems.iter().enumerate() {
            let t = self.expr(x, wants.as_ref().map(|ts| &ts[k]))?;
            self.no_borrow(&t, "a tuple element", x.line)?;
            self.no_move_by_index(x)?;
            tys.push(t);
        }
        Ok(Ty::Tuple(tys))
    }

    /// `t.0`.
    fn tuple_field(&mut self, x: &Expr, index: u32, line: usize) -> R<Ty> {
        let t = self.expr(x, None)?;
        match &t {
            Ty::Tuple(ts) => match ts.get(index as usize) {
                Some(e) => Ok(e.clone()),
                None => self.err(
                    line,
                    format!("`{}` has no element {index}: it has {}", self.show(&t), ts.len()),
                ),
            },
            _ => self.err(
                line,
                format!("`{}` is not a tuple, so it has no element {index}", self.show(&t)),
            ),
        }
    }

    fn array(&mut self, elems: &[Expr], want: Option<&Ty>, line: usize) -> R<Ty> {
        let want_elem = match want {
            Some(Ty::Array(t, _)) => Some((**t).clone()),
            _ => None,
        };
        // Without an expected type the first element gives it, and is
        // checked once: checking it again would double the work at each
        // level of nested arrays.
        let (elem, checked) = match (want_elem, elems.first()) {
            (Some(t), _) => (t, 0),
            (None, Some(first)) => (self.expr(first, None)?, 1),
            (None, None) => {
                return self
                    .err(line, "the element type of `[]` is not known: write the array's type");
            }
        };
        self.no_slice(&elem, "an array's element", line)?;
        for (i, x) in elems.iter().enumerate() {
            if i >= checked {
                self.expect(x, &elem)?;
            }
            self.no_move_by_index(x)?;
        }
        let ty = Ty::Array(Box::new(elem), elems.len() as i64);
        self.sized(&ty, line)?;
        Ok(ty)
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
    /// What a `for` binds, from what it runs over (section 25): a range's
    /// `Word`, a borrow of each element of a slice, shared or, for `for
    /// inout`, exclusive, which needs a mutable slice, or an iterator's
    /// item, whose `next` is recorded as the loop's call.
    fn for_subject(&mut self, id: ExprId, mode: Mode, iter: &Expr) -> R<LocalTy> {
        let owned = |ty| LocalTy { ty, kind: LocalKind::For(Hold::Owned), mutable: false };
        if let (Mode::Let, ExprKind::Range { lo: Some(lo), hi: Some(hi) }) = (mode, &iter.kind) {
            self.expect(lo, &Ty::Word)?;
            self.expect(hi, &Ty::Word)?;
            return Ok(owned(Ty::Word));
        }
        if let ExprKind::Range { .. } = iter.kind {
            let what = match mode {
                Mode::Inout => "`for inout` runs over a slice, not a range",
                _ => "a `for` runs over a range `a..b` with both ends",
            };
            return self.err(iter.line, what);
        }
        let ty = self.expr(iter, None)?;
        let ty = self.resolved(&ty);
        let iterator = self.iterator.expect("the prelude declares `Iterator`");
        match (mode, ty) {
            (Mode::Inout, Ty::Slice(el)) => {
                self.mutable_place(iter, "run over by `for inout`")?;
                Ok(LocalTy { ty: *el, kind: LocalKind::For(Hold::Exclusive), mutable: true })
            }
            (_, Ty::Slice(el)) => {
                Ok(LocalTy { ty: *el, kind: LocalKind::For(Hold::Shared), mutable: false })
            }
            (Mode::Inout, ty) => self.err(
                iter.line,
                format!("`for inout` runs over a slice, and this is a `{}`", self.show(&ty)),
            ),
            (_, Ty::Array(..)) => {
                self.err(iter.line, "a `for` runs over a slice, not an array: write `a[..]`")
            }
            (_, ty) if self.adts.row(&ty).is_some() => self.err(
                iter.line,
                format!("a `for` runs over a slice, not a `{}`: write `v[..]`", self.show(&ty)),
            ),
            (_, ty) if self.lacking(&ty, iterator).is_none() => {
                let item = self.for_next(id, &ty, iter.line)?;
                Ok(owned(item))
            }
            (_, ty) => self.err(
                iter.line,
                format!(
                    "a `for` runs over a range `a..b`, a slice or an iterator, and this is a `{}`",
                    self.show(&ty)
                ),
            ),
        }
    }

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
            if let Some(g) = &arm.guard {
                self.guard(arm.pat.id, g)?;
            }
            let t = self.expr(&arm.body, acc.as_ref().or(want))?;
            self.no_move_by_index(&arm.body)?;
            self.join(&mut acc, t, arm.body.line)?;
        }
        Ok(acc.unwrap_or(Ty::Never))
    }

    /// The guard `g` of the arm with pattern `pat`. To it each name is a
    /// read-only view, or a copy, of what the arm will get (section 5), so
    /// what refuses a change or a move of those refuses it here.
    fn guard(&mut self, pat: ExprId, g: &Expr) -> R<()> {
        for &(l, own) in &self.p.guard_names[&pat] {
            let ty = self.local(l).ty.clone();
            let kind = LocalKind::Pattern(Hold::Shared);
            self.set_local(own, LocalTy { ty, kind, mutable: false });
        }
        self.cond(g)
    }

    fn block(&mut self, b: &Block, want: Option<&Ty>) -> R<Ty> {
        let mut diverges = false;
        for s in &b.stmts {
            let t = match s {
                Stmt::Let { id, name, mutable, ty, init, line } => {
                    self.let_stmt(*id, name, *mutable, ty.as_ref(), init.as_ref(), *line)?
                }
                Stmt::LetPat { pat, ty, init, otherwise, .. } => {
                    let declared = ty.as_ref().map(|t| self.ty(t)).transpose()?;
                    let t = match declared {
                        Some(d) => {
                            self.expect(init, &d)?;
                            d
                        }
                        None => self.expr(init, None)?,
                    };
                    let hold = self.hold(init);
                    self.pattern(pat, &t, hold)?;
                    if let Some(e) = otherwise {
                        self.let_else(e)?;
                    }
                    self.types[&init.id].clone()
                }
                Stmt::Expr { expr, semi } => {
                    let t = self.expr(expr, if *semi { None } else { Some(&Ty::Unit) })?;
                    if !semi {
                        self.coerce(&t, &Ty::Unit, expr.line)?;
                    }
                    // An expression statement moves its value, as Rust's
                    // does, so `a[0];` would move an element (R33 M1).
                    self.no_move_by_index(expr)?;
                    t
                }
            };
            diverges |= t == Ty::Never;
        }
        match &b.tail {
            Some(e) => {
                let t = self.expr(e, want)?;
                self.no_move_by_index(e)?;
                Ok(t)
            }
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
        // A view from an `inout` parameter (section 19) writes through.
        let mut writes = mutable;
        if matches!(ty, Ty::Slice(_)) {
            let view = init.and_then(|e| lends(&self.sigs, &self.calls, e));
            let slice_init = view.is_some()
                || init.is_some_and(|e| {
                    matches!(&e.kind, ExprKind::Str(_))
                        || matches!(&e.kind, ExprKind::Index { index, .. } if matches!(index.kind, ExprKind::Range { .. }))
                });
            if !slice_init {
                return self.err(
                    line,
                    "a slice is bound by `let` only from a slice expression `a[i..j]`, a string literal, or a call that returns a projection",
                );
            }
            writes = matches!(view, Some((_, Mode::Inout)));
            if mutable && writes {
                return self.err(
                    line,
                    "a slice bound by `let` cannot be `mut`: this one views an `inout` argument, so it writes through without it",
                );
            }
            if mutable {
                return self
                    .err(line, "a slice bound by `let` is read-only, so it cannot be `mut`");
            }
        }
        if let Some(e) = init {
            self.no_move_by_index(e)?;
        } else if !mutable {
            self.deferred.insert(self.p.bindings[&id]);
        }
        self.set_local(self.p.bindings[&id], LocalTy { ty, kind: LocalKind::Let, mutable: writes });
        Ok(init_ty)
    }
}

/// The parameters and result of a float builtin (section 9): one
/// signature each, not overloads of the `Word` ones.
fn float_builtin(b: &str) -> Option<(&'static [Ty], Ty)> {
    Some(match b {
        "fsqrt" => (&[Ty::Float], Ty::Float),
        "fma" => (&[Ty::Float, Ty::Float, Ty::Float], Ty::Float),
        "fmin" | "fmax" => (&[Ty::Float, Ty::Float], Ty::Float),
        "fclass" | "fround" | "trits" => (&[Ty::Float], Ty::Word),
        "float" => (&[Ty::Word], Ty::Float),
        _ => return None,
    })
}

/// An expression whose type comes from where it is used: an integer or
/// character literal, or arithmetic on them.
fn flexible(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Int(_) | ExprKind::Char(_) => true,
        ExprKind::Unary { op: UnOp::Neg, expr } => flexible(expr),
        ExprKind::Binary { op, lhs, rhs } => {
            !compares(*op)
                && !matches!(op, BinOp::LogAnd | BinOp::LogOr)
                && flexible(lhs)
                && flexible(rhs)
        }
        _ => false,
    }
}

/// An operator that gives a `bool` or a `Trit` from two operands of one type.
pub(crate) fn compares(op: BinOp) -> bool {
    op == BinOp::Cmp || op.is_comparison()
}

/// `n` of `what`: "1 type argument", "2 type arguments".
fn plural(n: usize, what: &str) -> String {
    if n == 1 { format!("1 {what}") } else { format!("{n} {what}s") }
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
