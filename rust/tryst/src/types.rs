//! Tryst's types (docs/tryst.md sections 3, 13 and 16), what the
//! compiler-known traits hold of (section 15), and their layout in memory
//! (abi.md section 1).
//!
//! Public only for the crate's integration tests (tests/), which test it
//! directly; not a stable interface. `compile` is the entry.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use crate::check::Sig;
use crate::resolve::{Def, ItemId, LocalId, PRELUDE, Prim, Program};
use crate::syntax::{ExprId, FnKind, Item, TraitItem};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Ty {
    Bool,
    Trit,
    Tryte,
    Word,
    DWord,
    Float,
    Unit,
    /// `[T; N]`
    Array(Box<Ty>, i64),
    /// `[T]`
    Slice(Box<Ty>),
    /// `*mut T` when true, `*const T` when false.
    Ptr(bool, Box<Ty>),
    /// A struct or an enum, with its type arguments: none for one that is
    /// not generic.
    Adt(ItemId, Vec<Ty>),
    /// `(A, B)`: two or more elements (section 16).
    Tuple(Vec<Ty>),
    /// A type parameter: the item that declares it and its index there
    /// (`Def::TypeParam`). In a trait, the index after its methods'
    /// parameters is `Self`, the type the trait is for.
    Param(ItemId, u32),
    /// An associated type of a type that is not known here (`S::Key`): the
    /// type, the trait and the associated type's index among the trait's
    /// items. One of a known type is the type its `impl` gives.
    Assoc(Box<Ty>, ItemId, u32),
    /// A type argument the checker is inferring at one call. Never in a
    /// checked program.
    Var(u32),
    /// What `return`, `break`, `continue` and `panic` give: no value,
    /// so it fits where any type is expected.
    Never,
    /// A closure's own type, which cannot be written (section 24): one
    /// per closure expression, described by `Adts::closures`, at the type
    /// arguments of the function it is written in (its `within`): one per
    /// type parameter of that function's item, a trait's `Self` last, as
    /// an instance holds them. In the function's own body they are its
    /// parameters; each instance of the function makes a closure type of
    /// its own, laid out at its types.
    Closure(ClosureId, Vec<Ty>),
    /// A named function or method passed where an `Fn` bound takes it
    /// (section 24), at its type arguments: a function is no value
    /// otherwise, so this type is met only as such an argument.
    FnItem(Def, Vec<Ty>),
}

/// A closure, by its index in `Adts::closures`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ClosureId(pub u32);

/// How a closure holds a name it takes from the function around it, by
/// how its body uses the name (section 24): a read borrows it, or copies
/// it when its type is `Copy`; a change borrows it exclusively; a move
/// takes it. Ordered weakest first: the strongest use is the capture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CaptureMode {
    Let,
    /// A `Copy` value read: the closure keeps its own copy, made when the
    /// closure is, and holds no borrow of the place.
    Copy,
    Inout,
    Move,
}

/// One name a closure captures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Capture {
    /// The captured local, whole: a closure captures by name, not by
    /// field (section 24), so a change to one field borrows all of it.
    pub place: LocalId,
    pub mode: CaptureMode,
    /// The local's type, as the closure's code sees it: the value for a
    /// move, the borrowed place's type otherwise. Kept here so what the
    /// closure holds is known without the function's locals.
    pub ty: Ty,
}

/// What a closure is, once its body is checked: what lowering reads to
/// make its value and its code, and what the checks read to keep its
/// captures borrowed while it lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClosureInfo {
    /// In the order each name is first used in the body.
    pub captures: Vec<Capture>,
    /// The least capable trait the closure meets, by its body: `FnOnce`
    /// if it moves a capture, else `FnMut` if it changes one, else `Fn`.
    pub kind: FnKind,
    /// Its parameters (modes and types read from the bound it meets
    /// when not written) and result. No receiver, never `from`: a
    /// closure returns no view.
    pub sig: Sig,
    /// The closure expression, whose body is the closure's code.
    pub expr: ExprId,
    /// The function, method or trait default it is written in: its type
    /// parameters are the ones the captures' and signature's types may
    /// name, made at each instance of that function.
    pub within: Def,
    pub line: usize,
}

impl ClosureInfo {
    /// Whether the closure borrows a capture, and so holds a borrow
    /// (section 26) whatever its types are.
    fn borrows(&self) -> bool {
        self.captures.iter().any(|c| matches!(c.mode, CaptureMode::Let | CaptureMode::Inout))
    }

    /// What the closure keeps of each capture, in order, at `args`
    /// (abi.md 2.6): a copy or a move is the value itself; a borrow is the
    /// place's address, as a pointer to it, except a borrowed slice, which
    /// is a view already and is kept as itself, its address and length.
    pub fn fields(&self, args: &[Ty], norm: Norm) -> Vec<Ty> {
        self.captures
            .iter()
            .map(|c| {
                let ty = norm(&subst(&c.ty, args));
                match c.mode {
                    CaptureMode::Copy | CaptureMode::Move => ty,
                    _ if matches!(ty, Ty::Slice(_)) => ty,
                    CaptureMode::Inout => Ty::Ptr(true, Box::new(ty)),
                    CaptureMode::Let => Ty::Ptr(false, Box::new(ty)),
                }
            })
            .collect()
    }
}

/// Trits in a `Tryte`, a `Word` and a `DWord`.
pub const TRYTE_TRITS: u32 = 9;
pub const WORD_TRITS: u32 = 27;
pub const DWORD_TRITS: u32 = 54;

impl Ty {
    pub fn from_prim(p: Prim) -> Ty {
        match p {
            Prim::Bool => Ty::Bool,
            Prim::Trit => Ty::Trit,
            Prim::Tryte => Ty::Tryte,
            Prim::Word => Ty::Word,
            Prim::DWord => Ty::DWord,
            Prim::Float => Ty::Float,
        }
    }

    /// `Tryte`, `Word` or `DWord`: what arithmetic wraps on.
    pub fn is_int(&self) -> bool {
        matches!(self, Ty::Tryte | Ty::Word | Ty::DWord)
    }

    /// The trits of an integer type, or of a `Trit`.
    pub fn trits(&self) -> Option<u32> {
        match self {
            Ty::Trit => Some(1),
            Ty::Tryte => Some(TRYTE_TRITS),
            Ty::Word => Some(WORD_TRITS),
            Ty::DWord => Some(DWORD_TRITS),
            _ => None,
        }
    }

    /// One of the six primitive types (section 3).
    pub fn is_primitive(&self) -> bool {
        matches!(self, Ty::Bool | Ty::Trit | Ty::Tryte | Ty::Word | Ty::DWord | Ty::Float)
    }
}

/// The compiler-known traits a struct or an enum derives (section 15).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Derived {
    Copy,
    Clone,
    Eq,
    Ord,
}

impl Derived {
    pub const ALL: [Derived; 4] = [Derived::Copy, Derived::Clone, Derived::Eq, Derived::Ord];

    pub fn name(self) -> &'static str {
        match self {
            Derived::Copy => "Copy",
            Derived::Clone => "Clone",
            Derived::Eq => "Eq",
            Derived::Ord => "Ord",
        }
    }

    pub fn from_name(name: &str) -> Option<Derived> {
        Derived::ALL.into_iter().find(|d| d.name() == name)
    }
}

/// What a type has of the compiler-known traits by the bounds in scope: a
/// type parameter, a projection, or a whole type (`where S[T]: Copy`).
pub type Bounded<'a> = &'a dyn Fn(&Ty, Derived) -> bool;

/// The innermost part of `ty` that lacks the compiler-known trait `d`
/// (section 15), or `None` when `ty` has it: a struct or enum has what it
/// derives when its type arguments have it too, an array or a tuple what
/// its elements have, a slice nothing. `Copy` types are `Clone`.
pub fn missing(
    ty: &Ty,
    d: Derived,
    derives: &HashMap<ItemId, Vec<Derived>>,
    bounded: Bounded,
) -> Option<Ty> {
    if bounded(ty, d) {
        return None;
    }
    let has = match ty {
        Ty::Trit | Ty::Tryte | Ty::Word | Ty::DWord | Ty::Never => true,
        Ty::Bool | Ty::Unit | Ty::Ptr(..) => d != Derived::Ord,
        // Its `==` has a NaN (section 4).
        Ty::Float => matches!(d, Derived::Copy | Derived::Clone),
        // A closure is none of them; a function item is a name, copied.
        Ty::Slice(_) | Ty::Var(_) | Ty::Closure(..) | Ty::Param(..) | Ty::Assoc(..) => false,
        Ty::FnItem(..) => matches!(d, Derived::Copy | Derived::Clone),
        Ty::Array(t, _) => return missing(t, d, derives, bounded),
        Ty::Tuple(ts) => return ts.iter().find_map(|t| missing(t, d, derives, bounded)),
        Ty::Adt(id, args) => {
            if !derives.get(id).is_some_and(|ds| ds.contains(&d)) {
                return Some(ty.clone());
            }
            return args.iter().find_map(|a| missing(a, d, derives, bounded));
        }
    };
    (!has).then(|| ty.clone())
}

/// Copied when used rather than moved (section 8): the primitives, `()`,
/// raw pointers, a type that derives `Copy`, a parameter bounded by it,
/// and arrays and tuples of these.
pub fn is_copy(ty: &Ty, derives: &HashMap<ItemId, Vec<Derived>>, bounded: Bounded) -> bool {
    missing(ty, Derived::Copy, derives, bounded).is_none()
}

/// `ty` with each type parameter `Param(_, i)` made `args[i]`: `ty` is
/// written in one item's parameters (a callee's signature, a generic
/// type's fields) and `args` are that item's arguments. A parameter past
/// the end of `args` stays. A projection of an argument stays a
/// projection: the checker gives it the type its `impl` names.
pub fn subst(ty: &Ty, args: &[Ty]) -> Ty {
    map_params(ty, &|_, i| args.get(i as usize).cloned())
}

/// `ty` with each type parameter that `f` gives a type for replaced.
pub(crate) fn map_params(ty: &Ty, f: &dyn Fn(ItemId, u32) -> Option<Ty>) -> Ty {
    let m = |t: &Ty| Box::new(map_params(t, f));
    match ty {
        Ty::Param(item, i) => f(*item, *i).unwrap_or_else(|| ty.clone()),
        Ty::Array(t, n) => Ty::Array(m(t), *n),
        Ty::Slice(t) => Ty::Slice(m(t)),
        Ty::Ptr(mutable, t) => Ty::Ptr(*mutable, m(t)),
        Ty::Adt(id, args) => Ty::Adt(*id, args.iter().map(|a| map_params(a, f)).collect()),
        Ty::Tuple(ts) => Ty::Tuple(ts.iter().map(|t| map_params(t, f)).collect()),
        Ty::Assoc(base, tr, i) => Ty::Assoc(m(base), *tr, *i),
        Ty::FnItem(def, args) => Ty::FnItem(*def, args.iter().map(|a| map_params(a, f)).collect()),
        Ty::Closure(c, args) => Ty::Closure(*c, args.iter().map(|a| map_params(a, f)).collect()),
        _ => ty.clone(),
    }
}

/// Whether `ty` holds anything `f` says yes to, itself included.
pub(crate) fn any_part(ty: &Ty, f: &dyn Fn(&Ty) -> bool) -> bool {
    f(ty)
        || match ty {
            Ty::Array(t, _) | Ty::Slice(t) | Ty::Ptr(_, t) | Ty::Assoc(t, ..) => any_part(t, f),
            Ty::Adt(_, ts) | Ty::Tuple(ts) | Ty::FnItem(_, ts) | Ty::Closure(_, ts) => {
                ts.iter().any(|t| any_part(t, f))
            }
            _ => false,
        }
}

/// What `search` does at a type it meets.
pub(crate) enum At<R> {
    /// The answer: the search ends.
    Found(R),
    /// Its parts are looked at next.
    Into,
    /// Its parts are, but not a struct's or enum's type arguments, which
    /// it may name without holding a value of them.
    Held,
    /// Nothing in it is looked at.
    Past,
}

/// A type whose parts, each at the arguments it is held at, never end:
/// `struct S[T] { p: Hold[S[(T, T)]] }`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Endless;

/// How many times a type may meet itself inside itself at larger
/// arguments, and how many parts the types of one search may come to: past
/// either it is taken to grow without end. The first stops a type that
/// grows slowly, the second one that doubles or that grows in several ways
/// at once. The limits of a chain of instances, for the same reason
/// (`lower::mono`).
pub(crate) const DEPTH: usize = 64;
pub(crate) const PARTS: usize = 1 << 16;

/// The one walk over what a value of `ty` is made of: elements, fields,
/// every variant's payload, what a closure keeps, then type arguments,
/// depth first in the order written, `at` saying what to do at each. A
/// struct or enum is looked into once at each set of arguments, so a type
/// that reaches itself through a generic pointer ends the walk, having
/// nothing to add the second time.
pub(crate) fn search<R>(
    ty: &Ty,
    adts: &Adts,
    norm: Norm,
    at: &dyn Fn(&Ty) -> At<R>,
) -> Result<Option<R>, Endless> {
    let mut s = Search { adts, norm, at, seen: HashSet::new(), path: Vec::new(), parts: 0 };
    s.look(ty)
}

struct Search<'a, R> {
    adts: &'a Adts,
    norm: Norm<'a>,
    at: &'a dyn Fn(&Ty) -> At<R>,
    seen: HashSet<Ty>,
    /// The structs and enums the walk is inside, each with its parts.
    path: Vec<(ItemId, usize)>,
    /// The parts of every type in `seen`.
    parts: usize,
}

impl<R> Search<'_, R> {
    fn look(&mut self, ty: &Ty) -> Result<Option<R>, Endless> {
        match (self.at)(ty) {
            At::Found(r) => return Ok(Some(r)),
            At::Past => return Ok(None),
            At::Into | At::Held => {}
        }
        match ty {
            Ty::Array(t, _) | Ty::Slice(t) => self.look(t),
            Ty::Tuple(ts) => self.all(ts),
            Ty::Closure(c, args) => {
                self.all(&self.adts.closures[c.0 as usize].fields(args, self.norm))
            }
            Ty::Adt(id, args) => {
                if self.seen.contains(ty) {
                    return Ok(None);
                }
                let size = parts(ty);
                self.parts += size;
                let grown = self.path.iter().filter(|(i, n)| i == id && *n < size).count();
                if grown > DEPTH || self.parts > PARTS {
                    return Err(Endless);
                }
                self.seen.insert(ty.clone());
                self.path.push((*id, size));
                for f in self.adts.variants(*id).iter().flatten() {
                    let found = self.look(&(self.norm)(&subst(&f.ty, args)))?;
                    if found.is_some() {
                        return Ok(found);
                    }
                }
                let held = matches!((self.at)(ty), At::Held);
                let found = if held { None } else { self.all(args)? };
                self.path.pop();
                Ok(found)
            }
            _ => Ok(None),
        }
    }

    fn all(&mut self, tys: &[Ty]) -> Result<Option<R>, Endless> {
        for t in tys {
            if let Some(r) = self.look(t)? {
                return Ok(Some(r));
            }
        }
        Ok(None)
    }
}

/// The type in `ty` that has no size, since a value of it holds another
/// not through a pointer: met again inside itself, or taken to grow without
/// end as `Search` does. One that `ty` only names, behind a pointer or as
/// an argument, counts: what has such a pointer may ask for its size.
/// `sound` has the types found to have none such in them, to be kept from
/// one question to the next while `adts` and `norm` stay as they are.
pub(crate) fn inside_itself(
    ty: &Ty,
    adts: &Adts,
    norm: Norm,
    sound: &RefCell<HashSet<Ty>>,
) -> Option<Ty> {
    let found = std::cell::OnceCell::new();
    any_part(ty, &|t| {
        held_again(t, adts, norm, &mut Vec::new(), &mut sound.borrow_mut())
            .is_some_and(|x| found.set(x).is_ok())
    });
    found.into_inner()
}

/// The walk of `inside_itself` over what a value of `ty` is made of: `path`
/// has the structs and enums it is inside, each with its `parts`.
fn held_again(
    ty: &Ty,
    adts: &Adts,
    norm: Norm,
    path: &mut Vec<(Ty, usize)>,
    sound: &mut HashSet<Ty>,
) -> Option<Ty> {
    let (id, args) = match ty {
        Ty::Array(t, _) => return held_again(t, adts, norm, path, sound),
        Ty::Tuple(ts) => return ts.iter().find_map(|t| held_again(t, adts, norm, path, sound)),
        Ty::Adt(id, args) if !sound.contains(ty) => (*id, args),
        // What a closure keeps is a type in the code it is written in.
        _ => return None,
    };
    if path.iter().any(|(t, _)| t == ty) {
        return Some(ty.clone());
    }
    let size = parts(ty);
    let is = |t: &Ty, id: ItemId| matches!(t, Ty::Adt(i, _) if *i == id);
    let smaller = path.iter().filter(|(t, n)| is(t, id) && *n < size).count();
    if smaller > DEPTH || size > PARTS {
        // It grows: named is the first that came back, as it was.
        let twice = |t: &Ty| match t {
            Ty::Adt(i, _) => path.iter().filter(|(t, _)| is(t, *i)).count() > 1,
            _ => false,
        };
        return Some(path.iter().map(|(t, _)| t).find(|t| twice(t)).unwrap_or(ty).clone());
    }
    path.push((ty.clone(), size));
    let found = adts
        .variants(id)
        .iter()
        .flatten()
        .find_map(|f| held_again(&norm(&subst(&f.ty, args)), adts, norm, path, sound));
    path.pop();
    if found.is_none() {
        sound.insert(ty.clone());
    }
    found
}

/// The refusal of a type `inside_itself` found.
pub(crate) fn no_size(name: &str) -> String {
    format!("`{name}` contains itself, so it has no size")
}

/// Why `ty` is refused for its size, if it is; `name` writes a type.
pub(crate) fn bad_size(
    ty: &Ty,
    adts: &Adts,
    norm: Norm,
    sound: &RefCell<HashSet<Ty>>,
    name: &dyn Fn(&Ty) -> String,
) -> Option<String> {
    if let Some(t) = inside_itself(ty, adts, norm, sound) {
        return Some(no_size(&name(&t)));
    }
    // A generic type's size is its instances' (lowering's).
    (!is_generic(ty) && adts.try_layout(ty, norm) == Err(NoLayout::TooLarge))
        .then(|| format!("`{}` is larger than a word can count, {SIZE_MOST} trytes", name(ty)))
}

/// How many types `ty` is made of, itself included.
pub(crate) fn parts(ty: &Ty) -> usize {
    1 + match ty {
        Ty::Array(e, _) | Ty::Slice(e) | Ty::Ptr(_, e) | Ty::Assoc(e, ..) => parts(e),
        Ty::Adt(_, ts) | Ty::Tuple(ts) | Ty::Closure(_, ts) | Ty::FnItem(_, ts) => {
            ts.iter().map(parts).sum()
        }
        _ => 0,
    }
}

/// Whether the parts of `ty` grow without end. Such a program is refused,
/// where the type is declared or, when only an `impl`'s associated type
/// makes it grow, at the instance that has it; so the answers below need
/// not be right about such a type, only end.
pub(crate) fn endless(ty: &Ty, adts: &Adts, norm: Norm) -> bool {
    search(ty, adts, norm, &|_| At::<()>::Into).is_err()
}

/// The refusal of an `endless` type.
pub(crate) fn grows_for_ever(name: &str) -> String {
    format!("`{name}` holds types that grow without end: each holds itself at larger arguments")
}

/// Whether a value of `ty` holds a borrow (docs/tryst.md section 26), and
/// so stays in a local to the end of its block: a slice, or a struct,
/// enum, tuple or array with a part that holds one, a type argument
/// included. Inferred, never written, as `Sync` is. A raw pointer is not a
/// borrow; a type parameter is its instances' to answer for, so a generic
/// body treats it as holding none.
pub fn holds_borrow(ty: &Ty, adts: &Adts, norm: Norm) -> bool {
    let at = |t: &Ty| match t {
        Ty::Slice(_) => At::Found(()),
        // One that copies or moves a capture in holds what that holds.
        Ty::Closure(c, _) if adts.closures[c.0 as usize].borrows() => At::Found(()),
        _ => At::Into,
    };
    matches!(search(ty, adts, norm, &at), Ok(Some(())))
}

/// Whether a call that only reads a `ty` may give, as `given`, a view that
/// nothing may write through: of a slice the value holds, or, as trytes, of
/// a `String` in it. A type parameter may be a type that has either. A
/// collection holds no borrow (section 26), so a `[T]` or a `Vec[T]` has no
/// slice to give.
pub fn may_give_read_only(ty: &Ty, given: &Ty, adts: &Adts, norm: Norm) -> bool {
    let text = matches!(given, Ty::Slice(t) if **t == Ty::Tryte);
    let at = |t: &Ty| match t {
        Ty::Adt(..) if text && adts.is_string(t) => At::Found(()),
        Ty::Array(..) if !text => At::Past,
        Ty::Adt(..) if !text && adts.on_heap(t).is_some() => At::Past,
        Ty::Slice(_) | Ty::Param(..) | Ty::Assoc(..) => At::Found(()),
        Ty::Closure(c, _) if adts.closures[c.0 as usize].borrows() => At::Found(()),
        Ty::Ptr(..) => At::Past,
        _ => At::Into,
    };
    let of = match ty {
        Ty::Slice(_) if !text => return false,
        Ty::Slice(t) => t,
        _ => ty,
    };
    matches!(search(of, adts, norm, &at), Ok(Some(())))
}

/// The element of an array, a `Vec` or a `Box` within `ty` (through its
/// elements, fields and type arguments) that holds a borrow: a collection
/// never holds one
/// (section 26). `None` when there is none.
pub fn collected_borrow(ty: &Ty, adts: &Adts, norm: Norm) -> Option<Ty> {
    let at = |t: &Ty| match t {
        Ty::Array(e, _) if holds_borrow(e, adts, norm) => At::Found((**e).clone()),
        Ty::Adt(..) => match adts.on_heap(t).filter(|e| holds_borrow(e, adts, norm)) {
            Some(e) => At::Found(e.clone()),
            None => At::Into,
        },
        Ty::Slice(_) | Ty::Closure(..) => At::Past,
        _ => At::Into,
    };
    search(ty, adts, norm, &at).ok().flatten()
}

/// Whether dropping a value of `ty` runs anything (docs/tryst.md section
/// 29): it, or a value it holds, is of a type that implements `Drop`,
/// which `drops` tells. What a slice or a raw pointer leads to is not the
/// value's. A type parameter may be such a type, so a generic body takes
/// it to be one, and its instances ask again.
pub fn needs_drop(ty: &Ty, adts: &Adts, norm: Norm, drops: &dyn Fn(&Ty) -> bool) -> bool {
    let at = |t: &Ty| match t {
        Ty::Slice(_) | Ty::Ptr(..) => At::Past,
        Ty::Param(..) | Ty::Assoc(..) => At::Found(()),
        Ty::Adt(..) if drops(t) => At::Found(()),
        _ => At::Held,
    };
    matches!(search(ty, adts, norm, &at), Ok(Some(())))
}

/// Whether `ty` is generic: it holds a type parameter or a projection, so
/// its layout is known only once instantiated.
pub fn is_generic(ty: &Ty) -> bool {
    any_part(ty, &|t| matches!(t, Ty::Param(..) | Ty::Assoc(..) | Ty::Var(_)))
}

/// A type as the programmer writes it, for messages.
pub fn name(ty: &Ty, p: &Program) -> String {
    match ty {
        Ty::Bool => "bool".into(),
        Ty::Trit => "Trit".into(),
        Ty::Tryte => "Tryte".into(),
        Ty::Word => "Word".into(),
        Ty::DWord => "DWord".into(),
        Ty::Float => "Float".into(),
        Ty::Unit => "()".into(),
        Ty::Array(t, n) => format!("[{}; {n}]", name(t, p)),
        Ty::Slice(t) => format!("[{}]", name(t, p)),
        Ty::Ptr(true, t) => format!("*mut {}", name(t, p)),
        Ty::Ptr(false, t) => format!("*const {}", name(t, p)),
        Ty::Adt(id, args) => {
            // The prelude's types are named as a program names them.
            let path = &p.items[id.0].0;
            let path = if path[0] == PRELUDE { &path[1..] } else { &path[..] };
            if args.is_empty() {
                path.join("::")
            } else {
                format!("{}[{}]", path.join("::"), list(args, p))
            }
        }
        Ty::Tuple(ts) => format!("({})", list(ts, p)),
        Ty::Param(item, i) => match p.type_params.get(item).and_then(|ps| ps.get(*i as usize)) {
            Some(info) => info.name.clone(),
            None => "Self".into(),
        },
        Ty::Assoc(base, tr, i) => {
            let Item::Trait(t) = &p.items[tr.0].1 else { unreachable!("a trait") };
            let TraitItem::Type { name: n, .. } = &t.items[*i as usize] else {
                unreachable!("an associated type")
            };
            format!("{}::{n}", name(base, p))
        }
        Ty::Var(_) => "_".into(),
        Ty::Never => "!".into(),
        Ty::Closure(..) => "closure".into(),
        Ty::FnItem(def, _) => fn_name(*def, p),
    }
}

/// A function's or method's path as a program writes it: `double`,
/// `Dev::twice`.
pub fn fn_name(def: Def, p: &Program) -> String {
    let own = |id: ItemId| {
        let path = &p.items[id.0].0;
        let path = if path[0] == PRELUDE { &path[1..] } else { &path[..] };
        path.join("::")
    };
    match def {
        Def::Method(imp, k) => match &p.items[imp.0].1 {
            Item::Impl(i) => format!("{}::{}", own(imp), i.methods[k].name),
            _ => unreachable!("a method's impl"),
        },
        Def::TraitMethod(tr, j) => match &p.items[tr.0].1 {
            Item::Trait(t) => match &t.items[j as usize] {
                TraitItem::Fn(f) => format!("{}::{}", own(tr), f.name),
                TraitItem::Type { name, .. } => format!("{}::{name}", own(tr)),
            },
            _ => unreachable!("a trait"),
        },
        Def::Fn(id) => own(id),
        other => unreachable!("a function, not {other:?}"),
    }
}

fn list(tys: &[Ty], p: &Program) -> String {
    tys.iter().map(|t| name(t, p)).collect::<Vec<_>>().join(", ")
}

/// A field of a struct or of an enum variant. A tuple variant's fields
/// are named by their index, `0`, `1` and on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    pub name: String,
    pub public: bool,
    pub ty: Ty,
}

/// Every struct's fields and every enum's variants, by item.
#[derive(Debug, Clone, Default)]
pub struct Adts {
    pub structs: HashMap<ItemId, Vec<Field>>,
    /// Each variant's fields, in declaration order.
    pub enums: HashMap<ItemId, Vec<Vec<Field>>>,
    /// Every closure, by `ClosureId`: an anonymous type, of its captures.
    pub closures: Vec<ClosureInfo>,
    /// The library's types whose values are on the heap (section 30).
    pub heap: crate::check::heap_place::HeapTypes,
}

/// How much room a value takes, and whether it is centred on a word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    /// In trytes.
    pub size: i64,
    pub word_aligned: bool,
}

const TRYTE: Layout = Layout { size: 1, word_aligned: false };
const WORD: Layout = Layout { size: 3, word_aligned: true };
const TWO_WORDS: Layout = Layout { size: 6, word_aligned: true };

/// The largest size of a type, in trytes: the largest `Word`, since a
/// size is one. Memory is twice that, from the least address to the most.
pub const SIZE_MOST: i64 = 3_812_798_742_493;

/// How a field's type, written in its struct's or enum's parameters, is
/// made the type it is at the arguments put in: each projection the type
/// its `impl` gives (`Impls::normalize`). Layouts take it so a field of
/// an associated type is laid out as the field is read.
pub type Norm<'a> = &'a dyn Fn(&Ty) -> Ty;

/// The `Norm` of a program without associated types: a type as written.
pub fn as_written(ty: &Ty) -> Ty {
    ty.clone()
}

/// Why a type has no layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoLayout {
    /// It is larger than `SIZE_MOST`.
    TooLarge,
    /// It is generic, or holds a projection not yet known: its instances
    /// have layouts.
    Generic,
}

impl Adts {
    /// The fields of each variant of an enum, or of a struct as its one
    /// variant.
    pub(crate) fn variants(&self, id: ItemId) -> &[Vec<Field>] {
        match self.structs.get(&id) {
            Some(fields) => std::slice::from_ref(fields),
            None => self.enums.get(&id).map_or(&[][..], Vec::as_slice),
        }
    }

    /// A type's size and alignment (abi.md 1). The checker refuses a type
    /// that contains itself, and it and monomorphisation one larger than
    /// `SIZE_MOST`, so for a lowered program this always ends and never
    /// overflows.
    pub fn layout(&self, ty: &Ty, norm: Norm) -> Layout {
        self.try_layout(ty, norm).expect("a lowered type has a size")
    }

    /// A type's layout, or why it has none.
    pub fn try_layout(&self, ty: &Ty, norm: Norm) -> Result<Layout, NoLayout> {
        let l = match ty {
            Ty::Bool | Ty::Trit | Ty::Tryte => TRYTE,
            Ty::Word | Ty::Float | Ty::Ptr(..) => WORD,
            Ty::DWord | Ty::Slice(_) => TWO_WORDS,
            Ty::Unit | Ty::Never => Layout { size: 0, word_aligned: false },
            Ty::Array(t, n) => {
                let e = self.try_layout(t, norm)?;
                let size = e.size.checked_mul(*n).ok_or(NoLayout::TooLarge)?;
                Layout { size, word_aligned: e.word_aligned }
            }
            Ty::Adt(id, args) if self.enums.contains_key(id) => {
                self.try_enum_layout(*id, args, norm)?.layout
            }
            Ty::Adt(id, args) => self.try_struct_layout(*id, args, norm)?.1,
            // Laid out as a struct of the same fields (section 16).
            Ty::Tuple(ts) => place(&self.try_layouts(ts.iter(), norm)?).1,
            Ty::Param(..) | Ty::Assoc(..) | Ty::Var(_) => return Err(NoLayout::Generic),
            // A struct of what it keeps (abi.md 2.6).
            Ty::Closure(c, args) => {
                let fields = self.closures[c.0 as usize].fields(args, norm);
                place(&self.try_layouts(fields.iter(), norm)?).1
            }
            // A function passed as a closure keeps nothing: its type says
            // which function it is.
            Ty::FnItem(..) => Layout { size: 0, word_aligned: false },
        };
        if l.size <= SIZE_MOST { Ok(l) } else { Err(NoLayout::TooLarge) }
    }

    fn try_layouts<'t>(
        &self,
        tys: impl Iterator<Item = &'t Ty>,
        norm: Norm,
    ) -> Result<Vec<Layout>, NoLayout> {
        tys.map(|t| self.try_layout(t, norm)).collect()
    }

    /// A struct's field offsets from its address, and its layout, at
    /// type arguments `args` (none for a struct that is not generic).
    pub fn struct_layout(&self, s: ItemId, args: &[Ty], norm: Norm) -> (Vec<i64>, Layout) {
        self.try_struct_layout(s, args, norm).expect("a lowered type has a size")
    }

    /// A closure's offsets of what it keeps, one per capture, and its
    /// layout (abi.md 2.6).
    pub fn closure_layout(&self, c: ClosureId, args: &[Ty], norm: Norm) -> (Vec<i64>, Layout) {
        let fields = self.closures[c.0 as usize].fields(args, norm);
        place(&self.try_layouts(fields.iter(), norm).expect("a lowered type has a size"))
    }

    /// A tuple's element offsets from its address, and its layout: a
    /// struct's of the same fields (section 16).
    pub fn tuple_layout(&self, elems: &[Ty], norm: Norm) -> (Vec<i64>, Layout) {
        place(&self.try_layouts(elems.iter(), norm).expect("a lowered type has a size"))
    }

    /// The types of `fields` at `args`, as `norm` makes them: the types
    /// lowering reads the fields at, and lays them out at.
    pub fn field_types(fields: &[Field], args: &[Ty], norm: Norm) -> Vec<Ty> {
        fields.iter().map(|f| norm(&subst(&f.ty, args))).collect()
    }

    fn try_struct_layout(
        &self,
        s: ItemId,
        args: &[Ty],
        norm: Norm,
    ) -> Result<(Vec<i64>, Layout), NoLayout> {
        let tys = Adts::field_types(&self.structs[&s], args, norm);
        Ok(place(&self.try_layouts(tys.iter(), norm)?))
    }

    /// An enum's tag and each variant's payload offsets (abi.md 1.3) at
    /// type arguments `args`: the one place the enum layout is decided
    /// (R41), so a change to abi.md's rule changes only this.
    pub fn enum_layout(&self, e: ItemId, args: &[Ty], norm: Norm) -> EnumLayout {
        self.try_enum_layout(e, args, norm).expect("a lowered type has a size")
    }

    fn try_enum_layout(&self, e: ItemId, args: &[Ty], norm: Norm) -> Result<EnumLayout, NoLayout> {
        let variants = self.enums[&e]
            .iter()
            .map(|v| self.try_layouts(Adts::field_types(v, args, norm).iter(), norm))
            .collect::<Result<Vec<_>, _>>()?;
        let tag = if variants.iter().flatten().any(|l| l.word_aligned) { WORD } else { TRYTE };
        let mut payloads = Vec::new();
        let mut size = tag.size;
        let mut tag_offset = 0;
        for v in &variants {
            let mut fields = vec![tag];
            fields.extend(v);
            let (offs, l) = place(&fields);
            tag_offset = offs[0];
            payloads.push(offs[1..].to_vec());
            size = size.max(l.size);
        }
        let layout = Layout { size: round(size, tag.word_aligned), word_aligned: tag.word_aligned };
        Ok(EnumLayout { tag, tag_offset, payloads, layout })
    }
}

/// Where an enum keeps its tag and each variant's fields (abi.md 1.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumLayout {
    /// A tryte, or a word when any variant has a word-aligned field.
    pub tag: Layout,
    /// The tag's offset from the enum's address: 0, the first field's.
    pub tag_offset: i64,
    /// Each variant's field offsets, in declaration order.
    pub payloads: Vec<Vec<i64>>,
    pub layout: Layout,
}

/// Fields placed in order as the assembler lays out `.word` and `.tryte`
/// (abi.md 1.2): their offsets from the object's address, and its layout.
fn place(fields: &[Layout]) -> (Vec<i64>, Layout) {
    let word_aligned = fields.iter().any(|f| f.word_aligned);
    let first = if word_aligned { -1 } else { 0 };
    let mut cursor = first;
    let mut offsets = Vec::with_capacity(fields.len());
    for f in fields {
        if f.word_aligned {
            // The first multiple of 3 whose tryte below is at or after
            // the cursor; the cursor is never below -1.
            let at = up_to_word(cursor + 1);
            offsets.push(at);
            // Each field is at most `SIZE_MOST`; saturating keeps a sum
            // of very many from wrapping, and try_layout refuses it.
            cursor = (at - 1).saturating_add(f.size);
        } else {
            offsets.push(cursor);
            cursor = cursor.saturating_add(f.size);
        }
    }
    (offsets, Layout { size: round(cursor - first, word_aligned), word_aligned })
}

/// A word-aligned size rounds up to whole words, so arrays tile.
fn round(size: i64, word_aligned: bool) -> i64 {
    if word_aligned { up_to_word(size.min(i64::MAX - 2)) } else { size }
}

/// The first multiple of 3 at or above `n`, which is never negative.
fn up_to_word(n: i64) -> i64 {
    (n + 2) / 3 * 3
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(ty: Ty) -> Field {
        Field { name: String::new(), public: true, ty }
    }

    #[test]
    fn struct_layout_follows_abi_example() {
        // abi.md 1.2: int a; tryte b; tryte c; int d;
        let mut adts = Adts::default();
        let s = ItemId(0);
        adts.structs.insert(s, [Ty::Word, Ty::Tryte, Ty::Tryte, Ty::Word].map(field).to_vec());
        let (offsets, l) = adts.struct_layout(s, &[], &as_written);
        assert_eq!(offsets, vec![0, 2, 3, 6]);
        assert_eq!(l, Layout { size: 9, word_aligned: true });
        assert_eq!(adts.layout(&Ty::Array(Box::new(Ty::Adt(s, vec![])), 2), &as_written).size, 18);
    }

    #[test]
    fn enum_layout_follows_abi_examples() {
        // abi.md 1.3: Shape { Dot, Circle(Word), Line(Word, Tryte) }
        let mut adts = Adts::default();
        let shape = ItemId(0);
        adts.enums.insert(
            shape,
            vec![vec![], vec![field(Ty::Word)], vec![field(Ty::Word), field(Ty::Tryte)]],
        );
        let shape = adts.enum_layout(shape, &[], &as_written);
        assert_eq!((shape.tag, shape.tag_offset), (WORD, 0));
        assert_eq!(shape.payloads, vec![vec![], vec![3], vec![3, 5]]);
        assert_eq!(shape.layout, Layout { size: 9, word_aligned: true });
        // Key { None, Char(Tryte), Pair(Trit, Tryte) }
        let key = ItemId(1);
        adts.enums.insert(
            key,
            vec![vec![], vec![field(Ty::Tryte)], vec![field(Ty::Trit), field(Ty::Tryte)]],
        );
        let key = adts.enum_layout(key, &[], &as_written);
        assert_eq!((key.tag, key.tag_offset), (TRYTE, 0));
        assert_eq!(key.payloads, vec![vec![], vec![1], vec![1, 2]]);
        assert_eq!(key.layout, Layout { size: 3, word_aligned: false });
        // A fieldless enum is its tag alone.
        let unit = ItemId(2);
        adts.enums.insert(unit, vec![vec![], vec![]]);
        assert_eq!(adts.layout(&Ty::Adt(unit, vec![]), &as_written), TRYTE);
    }

    #[test]
    fn copy_types() {
        let none = HashMap::new();
        let unbounded = |_: &Ty, _| false;
        let copy = |t: &Ty| is_copy(t, &none, &unbounded);
        assert!(copy(&Ty::Array(Box::new(Ty::Ptr(false, Box::new(Ty::Word))), 3)));
        assert!(!copy(&Ty::Array(Box::new(Ty::Adt(ItemId(0), vec![])), 3)));
        assert!(!copy(&Ty::Slice(Box::new(Ty::Word))));
        assert!(!copy(&Ty::Adt(ItemId(0), vec![])));
        assert!(!copy(&Ty::Param(ItemId(0), 0)));
        assert!(copy(&Ty::Tuple(vec![Ty::Word, Ty::Bool])));
        // A derived Copy holds when the type arguments are Copy.
        let derives = HashMap::from([(ItemId(0), vec![Derived::Copy])]);
        let pair = |t: Ty| Ty::Adt(ItemId(0), vec![t]);
        assert!(is_copy(&pair(Ty::Word), &derives, &unbounded));
        let slice = Ty::Slice(Box::new(Ty::Word));
        assert_eq!(missing(&pair(slice.clone()), Derived::Copy, &derives, &unbounded), Some(slice));
        let bounded = |t: &Ty, d| *t == Ty::Param(ItemId(1), 0) && d == Derived::Copy;
        assert!(is_copy(&pair(Ty::Param(ItemId(1), 0)), &derives, &bounded));
    }

    #[test]
    fn subst_replaces_the_items_parameters() {
        let t = Ty::Tuple(vec![Ty::Param(ItemId(0), 1), Ty::Param(ItemId(0), 0)]);
        assert_eq!(subst(&t, &[Ty::Word, Ty::Bool]), Ty::Tuple(vec![Ty::Bool, Ty::Word]));
        assert_eq!(subst(&t, &[Ty::Word]), Ty::Tuple(vec![Ty::Param(ItemId(0), 1), Ty::Word]));
    }

    #[test]
    fn a_generic_types_layout_is_its_instances() {
        // Option[T] { None, Some(T) } at Tryte and at Word.
        let mut adts = Adts::default();
        let opt = ItemId(0);
        adts.enums.insert(opt, vec![vec![], vec![field(Ty::Param(opt, 0))]]);
        let at = |t| adts.layout(&Ty::Adt(opt, vec![t]), &as_written);
        assert_eq!(at(Ty::Tryte), Layout { size: 2, word_aligned: false });
        assert_eq!(at(Ty::Word), Layout { size: 6, word_aligned: true });
        let pair = Ty::Tuple(vec![Ty::Word, Ty::Tryte]);
        assert_eq!(adts.layout(&pair, &as_written), Layout { size: 6, word_aligned: true });
    }

    #[test]
    fn a_type_larger_than_a_word_counts_has_no_layout() {
        let adts = Adts::default();
        let words = |n| Ty::Array(Box::new(Ty::Word), n);
        let trytes = |n| Ty::Array(Box::new(Ty::Tryte), n);
        let size = |ty: &Ty| adts.try_layout(ty, &as_written).map(|l| l.size);
        assert_eq!(size(&trytes(SIZE_MOST)), Ok(SIZE_MOST));
        assert_eq!(size(&trytes(SIZE_MOST + 1)), Err(NoLayout::TooLarge));
        // No multiple of three.
        assert_eq!(size(&words(SIZE_MOST / 3)), Ok(SIZE_MOST - 1));
        assert_eq!(size(&words(SIZE_MOST / 3 + 1)), Err(NoLayout::TooLarge));
        let and = |n| Ty::Tuple(vec![trytes(SIZE_MOST - 1), trytes(n)]);
        assert_eq!(size(&and(1)), Ok(SIZE_MOST));
        assert_eq!(size(&and(2)), Err(NoLayout::TooLarge));
        let huge = Ty::Array(Box::new(words(i64::MAX / 2)), i64::MAX / 2);
        assert_eq!(adts.try_layout(&huge, &as_written), Err(NoLayout::TooLarge));
    }
}
