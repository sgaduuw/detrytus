//! Monomorphisation (docs/tryst.md section 13): the instances lowering
//! makes of the program's functions, found from the ones that are not
//! generic along their calls; each instance's types, signature and
//! symbol; and the limit on how deep a chain of instances may go.
//!
//! A generic body is checked once, in its own parameters (crate::check).
//! An instance is that body at one set of type arguments: every type in it
//! is the checked type with the arguments put in and projections made the
//! types their `impl`s give, so lowering only ever meets known types. A
//! trait method called on a known type is the `impl`'s method, or the
//! trait's default body at that type when the `impl` leaves it out.

use std::collections::HashMap;

use crate::Error;
use crate::check::{Callee, Sig, Typed};
use crate::emit;
use crate::resolve::{Def, ItemId};
use crate::syntax::*;
use crate::types::{Ty, any_part, map_params};
use crate::walk::walk_body;

/// How deep a chain of instances may go, each made by a call in the one
/// before it: a limit of this compiler (section 13).
pub(crate) const DEPTH: usize = 64;

/// A function, method or trait default body at one set of type
/// arguments: what lowering makes one function of, and the key that makes
/// two uses share it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Instance {
    pub def: Def,
    /// One type for each type parameter of the item that declares `def`
    /// (in a trait, `Self` last). A parameter of another method of the
    /// item is `()`, so it never tells two instances apart. A constant
    /// `Order` argument (ruling E) joins the key as a field of its own
    /// beside this one.
    pub types: Vec<Ty>,
}

impl Instance {
    /// `def` at `types`, the parameters out of its scope made `()`.
    pub fn new(t: &Typed, def: Def, mut types: Vec<Ty>) -> Instance {
        for (i, ty) in types.iter_mut().enumerate() {
            if !in_scope(t, def, i) {
                *ty = Ty::Unit;
            }
        }
        Instance { def, types }
    }

    /// `def` where it is not generic.
    pub fn plain(def: Def) -> Instance {
        Instance { def, types: Vec::new() }
    }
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
/// `caller`; `None` for an `extern fn`, which has no body.
pub(crate) fn resolve(t: &Typed, caller: &Instance, callee: &Callee) -> Option<Instance> {
    let args: Vec<Ty> = callee.type_args.iter().map(|a| concrete(t, caller, a)).collect();
    Some(match callee.item {
        Def::Fn(id) if matches!(t.program.items[id.0].1, Item::Extern(_)) => return None,
        Def::Fn(_) | Def::Method(..) => Instance::new(t, callee.item, args),
        Def::TraitMethod(tr, j) => trait_method(t, tr, j, args),
        other => unreachable!("the checker records calls of functions, not {other:?}"),
    })
}

/// Trait `tr`'s method `j` at `args` (its own parameters, then `Self`):
/// the method of the `impl` for `Self`, or the default body there.
fn trait_method(t: &Typed, tr: ItemId, j: u32, args: Vec<Ty>) -> Instance {
    let me = args.last().expect("a trait's Self");
    let (imp, mut types) =
        t.impls().impl_for(tr, me).expect("the checker finds an impl for each use");
    let name = &trait_fn(t, tr, j).name;
    let Item::Impl(i) = &t.program.items[imp.0].1 else { unreachable!("an impl") };
    let Some(k) = i.methods.iter().position(|m| m.name == *name) else {
        return Instance::new(t, Def::TraitMethod(tr, j), args);
    };
    // The trait method's own parameters are the impl method's, in order.
    let own = |item: ItemId, m: usize| -> Vec<usize> {
        let ps = t.program.type_params.get(&item).into_iter().flatten();
        ps.enumerate().filter(|(_, p)| p.method == Some(m)).map(|(n, _)| n).collect()
    };
    for (a, b) in own(tr, j as usize).into_iter().zip(own(imp, k)) {
        types[b] = args[a].clone();
    }
    Instance::new(t, Def::Method(imp, k), types)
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

/// `inst`'s signature, at its types.
pub(crate) fn sig(t: &Typed, inst: &Instance) -> Sig {
    let mut sig = t.sigs[&inst.def].clone();
    for p in &mut sig.params {
        p.ty = concrete(t, inst, &p.ty);
    }
    sig.ret = concrete(t, inst, &sig.ret);
    sig
}

/// The type of `inst`'s `self`, if it is a method.
pub(crate) fn receiver(t: &Typed, inst: &Instance) -> Option<Ty> {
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
/// 6), then `$` and each type argument it is instantiated at. A trait
/// method, an impl's or the default body, is named under the trait and
/// `Self`, since one `impl` gives a trait to a type: `Shape.area$Sq`.
pub(crate) fn symbol(t: &Typed, inst: &Instance) -> String {
    let p = &t.program;
    let in_trait = |tr: ItemId, name: &str, me: &Ty| {
        let mut s = format!("{}.{name}$", p.items[tr.0].0.join("."));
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
/// `;` 4, `,` 5, `*` 6, `!` 7. A spelling never begins with a digit, so a
/// `$` and a digit is one of these and any other `$` starts the next
/// argument: two instances never share a symbol.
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
            s.push_str(&t.program.items[id.0].0.join("."));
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
pub(crate) struct Node {
    pub inst: Instance,
    /// Indices into the list `instances` gives.
    pub calls: Vec<usize>,
    /// How many instances lead to it from one that is not generic.
    depth: usize,
    /// The instance whose call first made it.
    parent: Option<usize>,
    /// Its types as the call wrote them, in its parent's parameters; none
    /// when the call reached it through a trait's `impl`.
    link: Option<Vec<Ty>>,
}

/// Every instance the program needs: `roots`, the functions that are not
/// generic, then what their calls make, breadth first, so each instance's
/// depth is its shortest chain. A chain deeper than `DEPTH`, or one that
/// would grow without end, is refused at the call that makes it.
pub(crate) fn instances(t: &Typed, roots: Vec<Instance>) -> Result<Vec<Node>, Error> {
    let mut nodes: Vec<Node> = roots
        .into_iter()
        .map(|inst| Node { inst, calls: Vec::new(), depth: 0, parent: None, link: None })
        .collect();
    let mut index: HashMap<Instance, usize> =
        nodes.iter().enumerate().map(|(i, n)| (n.inst.clone(), i)).collect();
    let mut next = 0;
    while next < nodes.len() {
        let here = next;
        next += 1;
        let Some(b) = body(t, nodes[here].inst.def) else { continue };
        let mut calls = Vec::new();
        for (callee, line) in calls_in(t, b.block) {
            let Some(inst) = resolve(t, &nodes[here].inst, callee) else { continue };
            if let Some(&k) = index.get(&inst) {
                calls.push(k);
                continue;
            }
            let link = match callee.item {
                Def::TraitMethod(..) if !matches!(inst.def, Def::TraitMethod(..)) => None,
                _ => Some(callee.type_args.clone()),
            };
            let depth = nodes[here].depth + 1;
            if depth > DEPTH || endless(t, &nodes, here, &inst, link.as_deref()) {
                let file = &t.program.meta[item_of(nodes[here].inst.def).0].file;
                let message =
                    format!("instantiating {} goes deeper than {DEPTH} levels", name(t, inst.def));
                return Err(Error::new(file, line, message));
            }
            index.insert(inst.clone(), nodes.len());
            calls.push(nodes.len());
            nodes.push(Node { inst, calls: Vec::new(), depth, parent: Some(here), link });
        }
        nodes[here].calls = calls;
    }
    Ok(nodes)
}

/// The calls of functions in `block`, in source order, with their lines.
fn calls_in<'t>(t: &'t Typed, block: &Block) -> Vec<(&'t Callee, usize)> {
    let mut out = Vec::new();
    let _ = walk_body(block, &mut |e: &Expr| -> Result<(), ()> {
        if matches!(e.kind, ExprKind::Call { .. } | ExprKind::MethodCall { .. })
            && let Some(c) = t.calls.get(&e.id)
        {
            out.push((c, e.line));
        }
        Ok(())
    });
    out
}

/// Whether making `new` from the call in `nodes[here]` whose types are
/// `link` closes a loop of calls back to an instance of the same function
/// whose types grow each time round: `f[T]` calling `f[(T, T)]`. Each
/// round would make another instance, deeper than any limit, so it is
/// refused at once rather than after the types have grown past memory.
fn endless(t: &Typed, nodes: &[Node], here: usize, new: &Instance, link: Option<&[Ty]>) -> bool {
    let Some(link) = link else { return false };
    // `new`'s types, written in the parameters of `nodes[at]`'s item.
    let mut written = link.to_vec();
    let mut at = here;
    loop {
        if nodes[at].inst.def == new.def && grows(t, new.def, &written) {
            return true;
        }
        let (Some(parent), Some(up)) = (nodes[at].parent, &nodes[at].link) else {
            return false;
        };
        let item = item_of(nodes[at].inst.def);
        let put = |it: ItemId, i: u32| if it == item { up.get(i as usize).cloned() } else { None };
        written = written.iter().map(|w| map_params(w, &put)).collect();
        at = parent;
    }
}

/// Whether `written`, the types a loop of calls gives `def`'s parameters
/// in terms of their values the round before, makes some of them grow
/// for ever: a parameter put inside a larger type, on a loop that leads
/// back to that parameter (the expanding cycle of ECMA-335 II.9.2).
fn grows(t: &Typed, def: Def, written: &[Ty]) -> bool {
    let item = item_of(def);
    let params: Vec<usize> = (0..written.len()).filter(|&i| in_scope(t, def, i)).collect();
    let param = |j: usize| Ty::Param(item, j as u32);
    // `j` flows into `i`: as itself, or inside a larger type.
    let flows = |j: usize, i: usize| any_part(&written[i], &|x| *x == param(j));
    let reaches = |from: usize, to: usize| {
        let mut seen = vec![from];
        let mut work = vec![from];
        while let Some(j) = work.pop() {
            for &i in &params {
                if flows(j, i) && !seen.contains(&i) {
                    seen.push(i);
                    work.push(i);
                }
            }
        }
        seen.contains(&to)
    };
    params
        .iter()
        .any(|&i| params.iter().any(|&j| flows(j, i) && written[i] != param(j) && reaches(i, j)))
}
