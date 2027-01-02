//! Monomorphisation (docs/tryst.md section 13): the instances lowering
//! makes of the program's functions, found from the ones that are not
//! generic along their calls; each instance's types, signature and
//! symbol; and the instances refused: a chain too deep, a loop of calls
//! that would never end, and a value larger than a word can count.
//!
//! A generic body is checked once, in its own parameters (crate::check).
//! An instance is that body at one set of type arguments: every type in it
//! is the checked type with the arguments put in and projections made the
//! types their `impl`s give, so lowering only ever meets known types. A
//! trait method called on a known type is the `impl`'s method, or the
//! trait's default body at that type when the `impl` leaves it out.

use std::collections::HashMap;

use crate::Error;
use crate::check::{Callee, OrderArg, Sig, Typed, atomic, memory, order_arg, traits};
use crate::emit;
use crate::lower::drop;
use crate::resolve::{Def, ItemId, LocalId, PRELUDE};
use crate::syntax::*;
use crate::types::{
    self, ClosureId, DEPTH, NoLayout, PARTS, SIZE_MOST, Ty, any_part, map_params, parts,
};
use crate::walk::{walk_body, walk_expr, walk_with_lets};

/// A function, method or trait default body at one set of type
/// arguments and `Order`s: what lowering makes one function of, and the
/// key that makes two uses share it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Instance {
    pub def: Def,
    /// One type for each type parameter of the item that declares `def`
    /// (in a trait, `Self` last). A parameter of another method of the
    /// item is `()`, so it never tells two instances apart.
    pub types: Vec<Ty>,
    /// The value of each of its `Order` parameters (ruling E), an index
    /// into `check::atomic::ORDERS`, in the order `order_params` gives.
    pub orders: Vec<usize>,
    /// The code of this closure, written in `def`'s body, rather than
    /// `def`'s own (section 24): one per closure type, `Ty::Closure` at
    /// `types`, whose words are in a value of that type.
    pub closure: Option<ClosureId>,
    /// The function that drops a value of `types[0]` (section 29), which
    /// no text gives; `def` is `Drop::drop`, for its name and place.
    pub drops: bool,
}

impl Instance {
    /// `def` at `types`, the parameters out of its scope made `()`.
    pub fn new(t: &Typed, def: Def, mut types: Vec<Ty>) -> Instance {
        for (i, ty) in types.iter_mut().enumerate() {
            if !in_scope(t, def, i) {
                *ty = Ty::Unit;
            }
        }
        Instance { def, types, orders: Vec::new(), closure: None, drops: false }
    }

    /// The code of closure `c` at its type's arguments `args`.
    pub fn closure(t: &Typed, c: ClosureId, args: Vec<Ty>) -> Instance {
        let within = t.adts.closures[c.0 as usize].within;
        Instance { closure: Some(c), ..Instance::new(t, within, args) }
    }

    /// `def` where it is not generic: what a call of it makes too, with a
    /// `()` for each parameter of its item, all another method's.
    pub fn plain(t: &Typed, def: Def) -> Instance {
        let others = t.program.type_params.get(&item_of(def)).map_or(0, |ps| ps.len());
        Instance::new(t, def, vec![Ty::Unit; others])
    }

    /// The function that drops a value of `ty`, which needs it.
    pub fn drops(t: &Typed, ty: Ty) -> Instance {
        let tr = t.drop.expect("the prelude declares `Drop`");
        Instance { drops: true, types: vec![ty], ..Instance::plain(t, Def::TraitMethod(tr, 0)) }
    }
}

/// The locals of `def`'s parameters of type `Order`, in order: each a
/// constant at an instance (ruling E). None for an `extern fn`, which is
/// called with the value.
pub(crate) fn order_params(t: &Typed, def: Def) -> Vec<LocalId> {
    let (Some(order), Some(b)) = (t.order, body(t, def)) else { return Vec::new() };
    let ty = Ty::Adt(order, Vec::new());
    let sig = &t.sigs[&def];
    b.params
        .iter()
        .zip(&sig.params)
        // An impl may write it as an associated type set to `Order`.
        .filter(|(_, p)| t.impls().normalize(&p.ty) == ty)
        .map(|(p, _)| t.program.bindings[&p.id])
        .collect()
}

/// The value of the constant `Order` `a` in the body of `inst`, an index
/// into `ORDERS`. The checker lets through no program without one, so a
/// missing value is the compiler's own error, reported rather than a
/// panic.
pub(crate) fn order_value(t: &Typed, inst: &Instance, a: OrderArg) -> Result<usize, Error> {
    let v = match a {
        OrderArg::Variant(v) => Some(v),
        OrderArg::Param(l) => {
            let k = order_params(t, inst.def).iter().position(|&p| p == l);
            k.and_then(|k| inst.orders.get(k).copied())
        }
    };
    v.filter(|&v| v < atomic::ORDERS.len()).ok_or_else(|| no_order(t, inst))
}

/// The value of `e`, a constant `Order` the checker accepted, in the body
/// of `inst`.
pub(crate) fn order_of(t: &Typed, inst: &Instance, e: &Expr) -> Result<usize, Error> {
    let a = t
        .order
        .and_then(|order| order_arg(&t.program.uses, |l| t.locals.get(l.0 as usize), order, e));
    order_value(t, inst, a.ok_or_else(|| no_order(t, inst))?)
}

/// The error for an `Order` with no constant in `inst`.
fn no_order(t: &Typed, inst: &Instance) -> Error {
    let file = &t.program.meta[item_of(inst.def).0].file;
    let line = body(t, inst.def).map_or(0, |b| b.line);
    let message = format!(
        "internal error: {} was made with no value for an `Order` parameter",
        name(t, inst.def)
    );
    Error::new(file, line, message)
}

/// Why `inst` cannot be made, if a load or store in its body takes, from
/// one of its `Order` parameters, an ordering it refuses (the checker
/// refuses a variant written there).
fn refused_order(t: &Typed, inst: &Instance) -> Result<Option<String>, Error> {
    if inst.orders.is_empty() {
        return Ok(None);
    }
    let Some(b) = body(t, inst.def) else { return Ok(None) };
    let mut found = Ok(None);
    let _ = walk_body(b.block, &mut |e: &Expr| -> Result<(), ()> {
        if let ExprKind::Call { callee, args } = &e.kind
            && let Some(Def::Builtin(name)) = t.program.uses.get(&callee.id)
            && let Some(o) = args.last()
            && matches!(*name, "load" | "store")
        {
            found = order_of(t, inst, &o.expr).map(|v| atomic::refused_order(name, v));
            if !matches!(found, Ok(None)) {
                return Err(());
            }
        }
        Ok(())
    });
    found
}

/// The `drop` the program gives `ty` itself, if it does.
pub(crate) fn own_drop(t: &Typed, ty: &Ty) -> Option<Instance> {
    t.drop_impl(ty)?;
    trait_method(t, t.drop?, 0, vec![ty.clone()]).ok()
}

/// The item that declares a function, method or trait method.
pub(crate) fn item_of(def: Def) -> ItemId {
    match def {
        Def::Fn(id) | Def::Method(id, _) | Def::TraitMethod(id, _) => id,
        other => unreachable!("only functions have instances, not {other:?}"),
    }
}

/// Whether type parameter `i` of `def`'s item is one `def` may use: the
/// item's own, or `def`'s as a method; in a trait, `Self` too.
fn in_scope(t: &Typed, def: Def, i: usize) -> bool {
    let method = match def {
        Def::Method(_, k) => Some(k),
        Def::TraitMethod(_, j) => Some(j as usize),
        _ => None,
    };
    match t.program.type_params.get(&item_of(def)).and_then(|ps| ps.get(i)) {
        Some(p) => p.method.is_none() || p.method == method,
        // Past the item's own parameters: a trait's `Self`.
        None => true,
    }
}

/// `ty`, written in the parameters of `inst`'s item, at `inst`'s types,
/// with each projection made the type its `impl` gives.
pub(crate) fn concrete(t: &Typed, inst: &Instance, ty: &Ty) -> Ty {
    let item = item_of(inst.def);
    let ty = map_params(ty, &|it, i| {
        if it == item { inst.types.get(i as usize).cloned() } else { None }
    });
    t.impls().normalize(&ty)
}

/// The instance a call recorded as `callee` makes, in the body of
/// `caller`; `None` for an `extern fn`, which has no body. Its `Order`s
/// are the call's, read in `caller` (ruling E); a trait method's are its
/// impl's, in order, since ruling AJ has the trait write each as `Order`.
pub(crate) fn resolve(
    t: &Typed,
    caller: &Instance,
    callee: &Callee,
) -> Result<Option<Instance>, Error> {
    let found = try_resolve(t, caller, callee)
        .unwrap_or_else(|_| unreachable!("the checker finds each impl"));
    let Some(mut inst) = found else { return Ok(None) };
    inst.orders =
        callee.orders.iter().map(|&a| order_value(t, caller, a)).collect::<Result<_, _>>()?;
    if inst.orders.len() != order_params(t, inst.def).len() {
        return Err(no_order(t, &inst));
    }
    Ok(Some(inst))
}

/// `resolve`, at types that may hold holes (`endless`): `Err` with the
/// `Self` of a trait method no `impl` is known for until more of a hole
/// is known.
fn try_resolve(t: &Typed, caller: &Instance, callee: &Callee) -> Result<Option<Instance>, Ty> {
    let args: Vec<Ty> = callee.type_args.iter().map(|a| concrete(t, caller, a)).collect();
    Ok(Some(match callee.item {
        Def::Fn(id) if matches!(t.program.items[id.0].1, Item::Extern(_)) => return Ok(None),
        Def::Fn(_) | Def::Method(..) => Instance::new(t, callee.item, args),
        Def::TraitMethod(tr, j) => trait_method(t, tr, j, args)?,
        other => unreachable!("the checker records calls of functions, not {other:?}"),
    }))
}

/// Trait `tr`'s method `j` at `args` (its own parameters, then `Self`):
/// the method of the `impl` for `Self`, or the default body there; `Err`
/// with `Self` when no `impl` is known for it.
fn trait_method(t: &Typed, tr: ItemId, j: u32, args: Vec<Ty>) -> Result<Instance, Ty> {
    let me = args.last().expect("a trait's Self");
    let Some((imp, mut types)) = t.impls().impl_for(tr, me) else { return Err(me.clone()) };
    let name = &trait_fn(t, tr, j).name;
    let Item::Impl(i) = &t.program.items[imp.0].1 else { unreachable!("an impl") };
    let Some(k) = i.methods.iter().position(|m| m.name == *name) else {
        return Ok(Instance::new(t, Def::TraitMethod(tr, j), args));
    };
    // The trait method's own parameters are the impl method's, in order.
    for (a, b) in own_params(t, tr, j as usize).into_iter().zip(own_params(t, imp, k)) {
        types[b] = args[a].clone();
    }
    Ok(Instance::new(t, Def::Method(imp, k), types))
}

fn trait_fn(t: &Typed, tr: ItemId, j: u32) -> &TraitFn {
    let Item::Trait(d) = &t.program.items[tr.0].1 else { unreachable!("a trait") };
    let TraitItem::Fn(f) = &d.items[j as usize] else { unreachable!("a trait method") };
    f
}

/// What lowering needs of a function's text.
pub(crate) struct Body<'a> {
    pub receiver: Option<&'a Receiver>,
    pub params: &'a [Param],
    pub block: &'a Block,
    pub line: usize,
}

/// The text of `def`; `None` for an `extern fn`.
pub(crate) fn body(t: &Typed, def: Def) -> Option<Body<'_>> {
    let item = &t.program.items[item_of(def).0].1;
    Some(match (def, item) {
        (Def::Fn(_), Item::Fn(f)) => {
            Body { receiver: f.receiver.as_ref(), params: &f.params, block: &f.body, line: f.line }
        }
        (Def::Fn(_), Item::Extern(_)) => return None,
        (Def::Method(_, k), Item::Impl(i)) => {
            let f = &i.methods[k];
            Body { receiver: f.receiver.as_ref(), params: &f.params, block: &f.body, line: f.line }
        }
        (Def::TraitMethod(tr, j), _) => {
            let f = trait_fn(t, tr, j);
            let block = f.body.as_ref().expect("a default body is the only trait method lowered");
            Body { receiver: f.receiver.as_ref(), params: &f.params, block, line: f.line }
        }
        (other, _) => unreachable!("only functions have bodies, not {other:?}"),
    })
}

/// `inst`'s signature, at its types: a closure's as its body has it.
pub(crate) fn sig(t: &Typed, inst: &Instance) -> Sig {
    let mut sig = match inst.closure {
        Some(c) => t.adts.closures[c.0 as usize].sig.clone(),
        None => t.sigs[&inst.def].clone(),
    };
    for p in &mut sig.params {
        p.ty = concrete(t, inst, &p.ty);
    }
    sig.ret = concrete(t, inst, &sig.ret);
    sig
}

/// The type of `inst`'s `self`, if it is a method.
pub(crate) fn receiver(t: &Typed, inst: &Instance) -> Option<Ty> {
    if inst.closure.is_some() {
        return None;
    }
    t.sigs[&inst.def].receiver?;
    Some(match inst.def {
        Def::Method(imp, _) => concrete(t, inst, &t.impl_self[&imp]),
        Def::TraitMethod(..) => inst.types.last().expect("a trait's Self").clone(),
        other => unreachable!("a method, not {other:?}"),
    })
}

/// The trait an `impl`'s methods give, if it is a trait `impl`.
fn impl_trait(t: &Typed, imp: ItemId) -> Option<ItemId> {
    t.program.impls.iter().find(|i| i.item == imp)?.trait_
}

/// The assembly symbol of `inst` (ruling F): the function's own (section
/// 6), then `$` and each type argument it is instantiated at, then `$`
/// and the variant of each `Order` it is made at. A trait
/// method, an impl's or the default body, is named under the trait and
/// `Self`, since one `impl` gives a trait to a type: `Shape.area$Sq`.
///
/// A closure's code is its type's (section 24): the symbol of the
/// instance it is written in, then `.$c` and its number. No function's
/// symbol and `$` begins it, so inlining that function, which renames
/// what begins so, leaves a call of it as it is.
pub(crate) fn symbol(t: &Typed, inst: &Instance) -> String {
    if let Some(c) = inst.closure {
        let within = Instance { closure: None, ..inst.clone() };
        return format!("{}.$c{}", symbol(t, &within), c.0);
    }
    if inst.drops {
        // Beside the type's own `drop`, and like a closure's code no
        // symbol that begins with it and `$`.
        let own = Instance { drops: false, ..inst.clone() };
        return format!("{}.$all", symbol(t, &own));
    }
    let p = &t.program;
    let in_trait = |tr: ItemId, name: &str, me: &Ty| {
        let mut s = t.own(&format!("{}.{name}$", p.spelled(&p.items[tr.0].0, "$")));
        spell(t, me, &mut s);
        s
    };
    let trait_impl = match inst.def {
        Def::Method(imp, k) => impl_trait(t, imp).map(|tr| (tr, imp, k)),
        _ => None,
    };
    // `Self` and an impl's parameters are in the type already.
    let (mut s, own) = match (inst.def, trait_impl) {
        (_, Some((tr, imp, k))) => {
            let Item::Impl(i) = &p.items[imp.0].1 else { unreachable!("an impl") };
            let me = concrete(t, inst, &t.impl_self[&imp]);
            (in_trait(tr, &i.methods[k].name, &me), own_params(t, imp, k))
        }
        (Def::TraitMethod(tr, j), _) => {
            let me = inst.types.last().expect("a trait's Self");
            (in_trait(tr, &trait_fn(t, tr, j).name, me), own_params(t, tr, j as usize))
        }
        (def, _) => {
            let own = (0..inst.types.len()).filter(|&i| in_scope(t, def, i)).collect();
            (emit::symbol(t, def), own)
        }
    };
    for i in own {
        s.push('$');
        spell(t, &inst.types[i], &mut s);
    }
    for &v in &inst.orders {
        s.push('$');
        s.push_str(atomic::ORDERS[v]);
    }
    s
}

/// The type parameters method `m` of `item` declares itself.
fn own_params(t: &Typed, item: ItemId, m: usize) -> Vec<usize> {
    let ps = t.program.type_params.get(&item).into_iter().flatten();
    ps.enumerate().filter(|(_, p)| p.method == Some(m)).map(|(i, _)| i).collect()
}

/// A type as `types::name` writes it, with a struct's or enum's whole
/// path joined by `.`, no spaces, and each other character an assembly
/// symbol cannot hold made `$` and a digit: `(` 0, `)` 1, `[` 2, `]` 3,
/// `;` 4, `,` 5, `*` 6, `!` 7, and a crate's `$` (section 27) 8. A
/// closure's type is `$9c` and its number, a function passed as one `$9f`
/// and its item (with `m` and the method's index), each with its type
/// arguments. A spelling never begins with a digit, so a `$` and a digit
/// is one of these and any other `$` starts the next argument: two
/// instances never share a symbol.
fn spell(t: &Typed, ty: &Ty, s: &mut String) {
    let list = |tys: &[Ty], s: &mut String| {
        for (i, x) in tys.iter().enumerate() {
            if i > 0 {
                s.push_str("$5");
            }
            spell(t, x, s);
        }
    };
    match ty {
        Ty::Bool => s.push_str("bool"),
        Ty::Trit => s.push_str("Trit"),
        Ty::Tryte => s.push_str("Tryte"),
        Ty::Word => s.push_str("Word"),
        Ty::DWord => s.push_str("DWord"),
        Ty::Float => s.push_str("Float"),
        Ty::Unit => s.push_str("$0$1"),
        Ty::Never => s.push_str("$7"),
        Ty::Array(e, n) => {
            s.push_str("$2");
            spell(t, e, s);
            s.push_str(&format!("$4{n}$3"));
        }
        Ty::Slice(e) => {
            s.push_str("$2");
            spell(t, e, s);
            s.push_str("$3");
        }
        Ty::Ptr(mutable, e) => {
            s.push_str(if *mutable { "$6mut" } else { "$6const" });
            spell(t, e, s);
        }
        Ty::Adt(id, args) => {
            s.push_str(&t.program.spelled(&t.program.items[id.0].0, "$8"));
            if !args.is_empty() {
                s.push_str("$2");
                list(args, s);
                s.push_str("$3");
            }
        }
        Ty::Tuple(ts) => {
            s.push_str("$0");
            list(ts, s);
            s.push_str("$1");
        }
        Ty::Param(..) | Ty::Assoc(..) | Ty::Var(_) => {
            unreachable!("an instance's types are known")
        }
        Ty::Closure(c, args) => {
            s.push_str(&format!("$9c{}", c.0));
            if !args.is_empty() {
                s.push_str("$2");
                list(args, s);
                s.push_str("$3");
            }
        }
        Ty::FnItem(def, args) => {
            s.push_str(&match def {
                Def::Fn(id) => format!("$9f{}", id.0),
                Def::Method(imp, k) => format!("$9f{}m{k}", imp.0),
                other => unreachable!("a function passed as a closure, not {other:?}"),
            });
            if !args.is_empty() {
                s.push_str("$2");
                list(args, s);
                s.push_str("$3");
            }
        }
    }
}

/// The name of `def` as its text gives it, for messages.
fn name(t: &Typed, def: Def) -> String {
    match def {
        Def::Fn(id) => t.program.items[id.0].0.last().expect("a named function").clone(),
        Def::Method(imp, k) => {
            let Item::Impl(i) = &t.program.items[imp.0].1 else { unreachable!("an impl") };
            i.methods[k].name.clone()
        }
        Def::TraitMethod(tr, j) => trait_fn(t, tr, j).name.clone(),
        other => unreachable!("a function, not {other:?}"),
    }
}

/// One instance to lower, and the instances its body calls.
pub(crate) struct Node<'t> {
    pub inst: Instance,
    /// Indices into the list `instances` gives.
    pub calls: Vec<usize>,
    /// How many instances lead to it from one that is not generic.
    depth: usize,
    /// The instance whose call first made it, and that call: none for a
    /// call of a value (section 24), whose callee its type gives.
    parent: Option<(usize, Option<&'t Callee>)>,
    /// The line of that call.
    line: usize,
}

/// Where to report that the call at `line` of `nodes[here]` makes an
/// instance of `callee` that is refused: there, or where it is in the
/// library, at the nearest call outside it that led there. Gives the
/// file and the line, and the function that call names.
fn outside(
    t: &Typed,
    nodes: &[Node],
    mut here: usize,
    mut line: usize,
    mut callee: Def,
) -> (String, usize, Def) {
    loop {
        let node = &nodes[here];
        let meta = &t.program.meta[item_of(node.inst.def).0];
        match node.parent {
            Some((parent, _)) if meta.module == [PRELUDE] => {
                callee = node.inst.def;
                line = node.line;
                here = parent;
            }
            _ => return (meta.file.clone(), line, callee),
        }
    }
}

/// The value `inst` moves through a pointer though it holds a borrow, as
/// `memory::refused_move` says it of `who`. The checker has asked it of
/// what is not generic, and the body a closure is in asks it of the
/// closure's code.
fn moved_borrow(t: &Typed, inst: &Instance, who: &str) -> Option<String> {
    if inst.closure.is_some() || inst.drops {
        return None;
    }
    let mut found = None;
    let _ = walk_body(body(t, inst.def)?.block, &mut |e: &Expr| -> Result<(), ()> {
        if let ExprKind::Call { callee, args } = &e.kind
            && let Some((b, of)) = memory::called(t, callee, args)
        {
            found = memory::refused_move(t, who, b, &concrete(t, inst, of));
        }
        if found.is_some() { Err(()) } else { Ok(()) }
    });
    found
}

/// Every instance the program needs: `roots`, the functions that are not
/// generic, then what their calls make, breadth first, so each instance's
/// depth is its shortest chain. A chain deeper than `DEPTH` (a limit of
/// this compiler, section 13), one that would grow without end, one whose
/// types pass `PARTS`, and an instance with a value larger than a word can count, or
/// of a type whose parts never end, are refused at the call that makes it.
/// `PARTS` is a backstop: a loop of calls whose types grow that `endless`
/// cannot tell grows (it gives up rather than guess) reaches it long
/// before `DEPTH` when they grow fast, as `(T, T)` does, so that no
/// program makes the compiler build types past its memory.
pub(crate) fn instances<'t>(t: &'t Typed, roots: Vec<Instance>) -> Result<Vec<Node<'t>>, Error> {
    let mut nodes: Vec<Node> = roots
        .into_iter()
        .map(|inst| Node { inst, calls: Vec::new(), depth: 0, parent: None, line: 0 })
        .collect();
    for n in &nodes {
        // The checker sizes what is not generic, but not a type with a
        // projection it laid out before the `impl`s were known.
        if let Some((message, line)) = no_size(t, &n.inst) {
            let file = &t.program.meta[item_of(n.inst.def).0].file;
            return Err(Error::new(file, line, message));
        }
    }
    let mut index: HashMap<Instance, usize> =
        nodes.iter().enumerate().map(|(i, n)| (n.inst.clone(), i)).collect();
    let mut next = 0;
    while next < nodes.len() {
        let here = next;
        next += 1;
        let mut calls = Vec::new();
        for (call, line) in calls_of(t, &nodes[here].inst) {
            let (inst, via) = match call {
                Call::Named(callee) => match resolve(t, &nodes[here].inst, callee)? {
                    Some(inst) => (inst, Some(callee)),
                    None => continue,
                },
                Call::Value(inst) => (inst, None),
            };
            if let Some(&k) = index.get(&inst) {
                calls.push(k);
                continue;
            }
            let depth = nodes[here].depth + 1;
            let name = name(t, inst.def);
            let refused = if via.is_some_and(|c| endless(t, &nodes, here, c, &inst)) {
                Some(format!(
                    "instantiating {name} never ends: its type arguments grow each time round"
                ))
            } else if depth > DEPTH {
                Some(format!("instantiating {name} goes deeper than {DEPTH} levels"))
            } else if inst.types.iter().map(parts).sum::<usize>() > PARTS {
                Some(format!("instantiating {name} makes types of more than {PARTS} parts"))
            } else if let Some((message, _)) = no_size(t, &inst) {
                Some(message)
            } else if let Some(message) = {
                let named = outside(t, &nodes, here, line, inst.def).2;
                moved_borrow(t, &inst, &format!("`{}`", self::name(t, named)))
            } {
                Some(message)
            } else {
                refused_order(t, &inst)?
            };
            if let Some(message) = refused {
                let (file, line, _) = outside(t, &nodes, here, line, inst.def);
                return Err(Error::new(&file, line, message));
            }
            index.insert(inst.clone(), nodes.len());
            calls.push(nodes.len());
            nodes.push(Node { inst, calls: Vec::new(), depth, parent: Some((here, via)), line });
        }
        nodes[here].calls = calls;
    }
    Ok(nodes)
}

/// A call an instance's code makes.
enum Call<'t> {
    /// Of a function or method, by name, at the type arguments it has
    /// in the caller.
    Named(&'t Callee),
    /// Of a value (section 24): the closure's code, or the function, its
    /// type at the caller's types gives.
    Value(Instance),
}

/// The calls the code of `inst` makes, in source order, with their lines.
/// A function's body holds its closures' bodies, whose calls are at the
/// function's types too, so their callees are made with it.
fn calls_of<'t>(t: &'t Typed, inst: &Instance) -> Vec<(Call<'t>, usize)> {
    let mut out = Vec::new();
    if inst.drops {
        let ty = &inst.types[0];
        let parts = drop::parts(t, ty);
        let parts = parts.types().into_iter().map(|p| Instance::drops(t, p.clone()));
        out.extend(own_drop(t, ty).into_iter().chain(parts).map(|i| (Call::Value(i), 0)));
        return out;
    }
    let mut f = |e: &Expr| -> Result<(), ()> {
        if let Some(c) = t.calls.get(&e.id) {
            out.push((Call::Named(c), e.line));
        } else if let Some(form) = t.forms.get(&e.id) {
            let steps = form.steps.iter().map(|(_, c)| c);
            let all = form.start.iter().chain(steps).chain(&form.end);
            out.extend(all.map(|c| (Call::Named(c), e.line)));
        } else if let ExprKind::Call { callee, .. } = &e.kind
            && t.value_calls.contains_key(&e.id)
            && let Some(v) = value_callee(t, &concrete(t, inst, &t.types[&callee.id]))
        {
            out.push((Call::Value(v), e.line));
        }
        Ok(())
    };
    let _ = match inst.closure {
        Some(c) => walk_expr(closure_body(t, c).1, &mut f),
        None => match body(t, inst.def) {
            Some(b) => walk_body(b.block, &mut f),
            None => Ok(()),
        },
    };
    let line = body(t, inst.def).map_or(0, |b| b.line);
    let dropped = drop::dropped(t, inst).into_iter();
    out.extend(dropped.map(|ty| (Call::Value(Instance::drops(t, ty)), line)));
    out
}

/// What a call of a value of type `ty`, known, runs: a closure's code or
/// a function's instance. `None` for what never finishes.
pub(crate) fn value_callee(t: &Typed, ty: &Ty) -> Option<Instance> {
    match ty {
        Ty::Closure(c, args) => Some(Instance::closure(t, *c, args.clone())),
        Ty::FnItem(def, args) => Some(Instance::new(t, *def, args.clone())),
        Ty::Never => None,
        other => unreachable!("the checker calls closures and functions, not {other:?}"),
    }
}

/// The closure expression `c`: its parameters and its body.
pub(crate) fn closure_body(t: &Typed, c: ClosureId) -> (&[ClosureParam], &Expr) {
    let info = &t.adts.closures[c.0 as usize];
    let b = body(t, info.within).expect("a closure is in a body");
    let mut found = None;
    let _ = walk_body(b.block, &mut |e: &Expr| {
        if e.id == info.expr
            && let ExprKind::Closure { params, body } = &e.kind
        {
            found = Some((&params[..], &**body));
            return Err(());
        }
        Ok(())
    });
    found.expect("a closure is in the body it was made in")
}

/// The holes in `ty`, each once, in order.
fn holes(ty: &Ty, out: &mut Vec<u32>) {
    match ty {
        Ty::Param(HOLE, i) if !out.contains(i) => out.push(*i),
        Ty::Array(e, _) | Ty::Slice(e) | Ty::Ptr(_, e) | Ty::Assoc(e, ..) => holes(e, out),
        Ty::Adt(_, ts) | Ty::Tuple(ts) => ts.iter().for_each(|x| holes(x, out)),
        _ => {}
    }
}

/// Why a type in `inst`, at its types, is refused, too large or
/// of parts that never end, and the line of the code that has it: a
/// parameter, the result, a local or the value of an expression. A
/// closure's code is part of the body it is written in, whose instance at
/// the same types has looked.
fn no_size(t: &Typed, inst: &Instance) -> Option<(String, usize)> {
    if inst.drops {
        // The `impl` is for every instance of the type, and this one may
        // hold a borrow that the type as declared does not.
        let ty = &inst.types[0];
        return (t.drop_impl(ty).is_some() && t.holds_borrow(ty)).then(|| {
            let n = types::name(ty, &t.program);
            (format!("`{n}` holds a borrow, so it cannot implement `Drop`"), 0)
        });
    }
    if inst.closure.is_some() {
        return None;
    }
    let b = body(t, inst.def)?;
    let refused = |ty: &Ty| {
        let ty = concrete(t, inst, ty);
        let name = |ty| types::name(ty, &t.program);
        if let Some(x) = t.inside_itself(&ty) {
            Some(types::no_size(&name(&x)))
        } else if t.try_layout(&ty) == Err(NoLayout::TooLarge) {
            Some(format!("`{}` is larger than a word can count, {SIZE_MOST} trytes", name(&ty)))
        } else if any_part(&ty, &|x| matches!(x, Ty::Adt(_, args) if !args.is_empty()))
            && t.endless(&ty)
        {
            // The checker has asked it of each type that is not generic.
            Some(types::grows_for_ever(&name(&ty)))
        } else {
            None
        }
    };
    let sig = &t.sigs[&inst.def];
    let at_sig = sig.params.iter().map(|p| &p.ty).chain([&sig.ret]);
    if let Some(message) = at_sig.into_iter().find_map(refused) {
        return Some((message, b.line));
    }
    let mut lets = Vec::new();
    let mut found = None;
    let _ = walk_with_lets(
        b.block,
        // What a pointer points at has a size only where a builtin
        // moves it, or asks for its size.
        &mut |e: &Expr| match t.types.get(&e.id).and_then(refused).or_else(|| match &e.kind {
            ExprKind::Call { callee, args } => refused(memory::called(t, callee, args)?.1),
            _ => None,
        }) {
            Some(message) => {
                found = Some((message, e.line));
                Err(())
            }
            None => Ok(()),
        },
        &mut lets,
    );
    found.or_else(|| {
        lets.iter().find_map(|id| {
            let l = t.program.bindings[id];
            let line = t.program.locals[l.0 as usize].line;
            refused(&t.locals[l.0 as usize].ty).map(|message| (message, line))
        })
    })
}

/// The item the holes of `endless` are parameters of: none of the
/// program's.
const HOLE: ItemId = ItemId(usize::MAX);

fn hole(i: usize) -> Ty {
    Ty::Param(HOLE, i as u32)
}

/// Whether `new`, which the call `last` in `nodes[here]` makes, is one
/// more round of a loop of calls that would make instances for ever,
/// their type arguments growing each time round: `f[T]` calling
/// `f[(T, T)]`, directly or through other functions and trait `impl`s.
/// Refused at once, rather than after the types have grown past memory.
///
/// For each instance `A` of `new`'s function on the chain that leads to
/// `new`, the chain's calls are made again from `A` at types that are
/// holes: each of `A`'s types a hole, filled in only as far as choosing
/// an `impl` needs. If that makes `new` at `A`'s types with something put
/// in each hole, every round makes the same calls at the same `impl`s
/// (an `impl` chosen with a hole open is the one for every type there,
/// as impls do not overlap), and the holes are given what they were given
/// before; when one grows (the expanding cycle of ECMA-335 II.9.2), no
/// two rounds make the same instance, and the loop never ends.
fn endless(t: &Typed, nodes: &[Node], here: usize, last: &Callee, new: &Instance) -> bool {
    // The calls from `nodes[k]` to `new`, last first.
    let mut hops = vec![(last, new.def)];
    let mut k = here;
    loop {
        if nodes[k].inst.def == new.def {
            let path: Vec<_> = hops.iter().rev().copied().collect();
            if repeats(t, &nodes[k].inst, &path) {
                return true;
            }
        }
        // A call of a value is not followed: the depth limit stops a loop
        // through one.
        let Some((parent, Some(via))) = nodes[k].parent else { return false };
        hops.push((via, nodes[k].inst.def));
        k = parent;
    }
}

/// How many holes `repeats` may make before it gives up: a bound on its
/// work, which the depth limit and `PARTS` back.
const HOLES: usize = 1 << 10;

/// Whether the calls `path` (each with the function it reached) from
/// `from` make `from`'s function again at types that put something in
/// each of `from`'s and grow (see `endless`).
fn repeats(t: &Typed, from: &Instance, path: &[(&Callee, Def)]) -> bool {
    // Each hole's type in `from`, and `from`'s types as holes.
    let mut known: Vec<Ty> = from.types.clone();
    let mut shape: Vec<Ty> = (0..known.len()).map(hole).collect();
    'again: loop {
        // `Order`s never grow, so the holes are in the types alone.
        let mut at = Instance { types: shape.clone(), ..Instance::plain(t, from.def) };
        for &(callee, def) in path {
            let open = match try_resolve(t, &at, callee) {
                Ok(Some(next)) if next.def == def => {
                    at = next;
                    // A projection of a hole is known once the hole is.
                    let assoc = |x: &Ty| matches!(x, Ty::Assoc(..)) && any_part(x, &is_hole);
                    match at.types.iter().find(|ty| any_part(ty, &assoc)) {
                        Some(ty) => ty.clone(),
                        None => continue,
                    }
                }
                Err(me) => me,
                // Another function than the chain's: not this loop.
                Ok(_) => return false,
            };
            // Fill in each hole in `open` one level, and start again.
            let mut fill = Vec::new();
            holes(&open, &mut fill);
            if fill.is_empty() || known.len() > HOLES {
                return false;
            }
            let mut filled = HashMap::new();
            for i in fill {
                let ty = known[i as usize].clone();
                filled.insert(i, one_level(&ty, &mut known));
            }
            let put = |it: ItemId, i: u32| if it == HOLE { filled.get(&i).cloned() } else { None };
            shape = shape.iter().map(|ty| map_params(ty, &put)).collect();
            continue 'again;
        }
        // `at` is `new` in the holes: is it `from` with each filled in?
        let mut given = vec![None; known.len()];
        let fits =
            shape.iter().zip(&at.types).all(|(s, ty)| traits::shape(s, ty, HOLE, &mut given));
        return fits && grows(&given);
    }
}

fn is_hole(ty: &Ty) -> bool {
    matches!(ty, Ty::Param(HOLE, _))
}

/// `ty` with its parts made new holes, which `known` records: one level
/// of a hole filled in.
fn one_level(ty: &Ty, known: &mut Vec<Ty>) -> Ty {
    let mut part = |x: &Ty| {
        known.push(x.clone());
        Box::new(hole(known.len() - 1))
    };
    match ty {
        Ty::Array(e, n) => Ty::Array(part(e), *n),
        Ty::Slice(e) => Ty::Slice(part(e)),
        Ty::Ptr(m, e) => Ty::Ptr(*m, part(e)),
        Ty::Adt(id, args) => Ty::Adt(*id, args.iter().map(|a| *part(a)).collect()),
        Ty::Tuple(ts) => Ty::Tuple(ts.iter().map(|a| *part(a)).collect()),
        other => other.clone(),
    }
}

/// Whether what a round gives the holes, `given` (in terms of the holes
/// the round before), makes one grow for ever: a hole put inside a larger
/// type, on a loop that leads back to that hole.
fn grows(given: &[Option<Ty>]) -> bool {
    // Hole `j` flows into hole `i`: as itself, or inside a larger type.
    let flows =
        |j: usize, i: usize| given[i].as_ref().is_some_and(|g| any_part(g, &|x| *x == hole(j)));
    let reaches = |from: usize, to: usize| {
        let mut seen = vec![from];
        let mut work = vec![from];
        while let Some(j) = work.pop() {
            for i in 0..given.len() {
                if flows(j, i) && !seen.contains(&i) {
                    seen.push(i);
                    work.push(i);
                }
            }
        }
        seen.contains(&to)
    };
    let n = given.len();
    (0..n).any(|i| {
        (0..n).any(|j| flows(j, i) && given[i].as_ref() != Some(&hole(j)) && reaches(i, j))
    })
}
