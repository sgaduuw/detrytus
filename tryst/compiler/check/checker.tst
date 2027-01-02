// The checker's state, and the order it goes in (check.rs, check/item.rs).

use consts::Const;
use fns::Called;
use front::defs::Defs;
use front::defs::Span;
use front::fault::Error;
use front::fault::Fault;
use front::fault::refuse;
use front::load::Program;
use front::rows::EMPTY;
use front::rows::Rows;
use front::syntax::Item;
use front::syntax::NO;
use front::syntax::Parts;
use impls::Given;
use inside;
use signatures::Sig;
use sizes::Size;
use table::FLOAT;
use table::Type;
use table::Types;

// A type that is still to be asked about.
#[derive(Copy, Clone)]
pub struct Later { pub ty: Word, pub at: Word, pub line: Word }

// A struct or an enum written at some arguments, in the item `at` or its
// method, whose bounds are still to be checked.
#[derive(Copy, Clone)]
pub struct Written { pub at: Word, pub method: Word, pub item: Word, pub args: Word, pub line: Word }

// That a type has a trait.
#[derive(Copy, Clone)]
pub struct Bound { pub ty: Word, pub trait_: Word }

pub struct Checker {
    pub defs: Defs,
    pub types: Types,
    pub of: Vec[Word],          // by node: its type, or NO
    pub here: Word,             // the item being checked
    pub method: Word,           // and which of its methods, or NO
    pub bounds: Vec[Bound],     // what its code may use
    pub params: Vec[Span],      // by item: its type parameters, in `defs.params`
    // By item: what each variant holds, a list of lists of types. A struct
    // is as an enum of one variant.
    pub variants: Vec[Word],
    pub held: Rows[Word],
    pub derives: Vec[Word],     // by item: the traits' names, in order
    pub derived: Rows[Word],
    pub impl_self: Vec[Word],   // by item: the type an `impl` is for, or NO
    pub given: Vec[Given],      // the associated types of each `impl` of a trait
    pub consts: Vec[Const],     // by item
    pub vars: Vec[Word],        // what each `Var` is, or NO
    // Whether every struct's and enum's parts are known, so that sizes can
    // be asked for; what was written before waits here.
    pub ready: bool,
    pub to_size: Vec[Later],
    pub to_collect: Vec[Later],
    // Whether every bound's types are known, so that bounds can be checked.
    pub bounded: bool,
    pub to_bound: Vec[Written],
    pub called: Vec[Called],    // as `defs.fn_bounds`
    pub sigs: Vec[Sig],         // by function
    pub walked: Vec[Trit],      // by type (inside.tst)
    pub sizes: Vec[Size],       // by type (sizes.tst)
    // The library's on the heap.
    pub vec: Word,
    pub boxed: Word,
    pub string: Word,
    // And these of the prelude's.
    pub sync: Word,
    pub drop: Word,
    pub order: Word,
}

pub fn check(p: Program, sink defs: Defs) -> Result[Checker, Error] {
    let mut c = Checker::new(p, defs);
    let Err(Fault { line, message }) = c.program(p) else { return Ok(c); };
    let file = String::of(p.names.text(p.modules[c.defs.item_mod[c.here]].file));
    Err(Error { file: file, line: line, message: message })
}

fn filled[T: Copy](n: Word, with: T) -> Vec[T] {
    let mut v: Vec[T] = Vec::new();
    for _ in 0..n { v.push(with); }
    v
}

impl Checker {
    fn new(p: Program, sink defs: Defs) -> Checker {
        let items = p.tree.items.len();
        let mut params = filled(items, Span { first: 0, end: 0 });
        for i in defs.params[..].indices() {
            let owner = defs.params[i].owner;
            if params[owner].end == 0 { params[owner].first = i; }
            params[owner].end = i + 1;
        }
        Checker {
            defs: defs,
            types: Types::new(),
            of: filled(p.tree.nodes.len(), NO),
            here: 0,
            method: NO,
            bounds: Vec::new(),
            params: params,
            variants: filled(items, EMPTY),
            held: Rows::new(),
            derives: filled(items, EMPTY),
            derived: Rows::new(),
            impl_self: filled(items, NO),
            given: Vec::new(),
            consts: filled(items, Const::Unknown),
            vars: Vec::new(),
            ready: false,
            to_size: Vec::new(),
            to_collect: Vec::new(),
            bounded: false,
            to_bound: Vec::new(),
            called: Vec::new(),
            sigs: filled(p.tree.fns.len(), Sig { params: EMPTY, ret: NO, views: NO }),
            walked: Vec::new(),
            sizes: Vec::new(),
            vec: NO,
            boxed: NO,
            string: NO,
            sync: NO,
            drop: NO,
            order: NO,
        }
    }

    fn program(inout self, p: Program) -> Result[(), Fault] {
        self.known_items(p);
        // First, so that none is asked for from deep in what names it: the
        // stack has room for one expression as deep as they may be. A
        // `Float` may name others in a cast's type, and no value comes of it.
        let mut floats: Vec[Word] = Vec::new();
        for i in p.tree.items[..].indices() {
            let Item::Const(_) = p.tree.items[i] else { continue; };
            if self.const_ty(p, i)? == FLOAT { floats.push(i); } else { self.const_value(p, i)?; }
        }
        for i in floats[..] { self.float_const(p, i)?; }
        for i in p.tree.items[..].indices() {
            self.enter(i);
            self.adt(p, i)?;
        }
        // Before any size is asked for. Of an associated type nothing is
        // known yet: `fits_memory` asks again.
        for i in p.tree.items[..].indices() {
            if type_line(p, i) == NO { continue; }
            let ty = self.own_type(i);
            let found = self.inside_itself(p, ty);
            if found == NO { continue; }
            if let Type::Adt(t, _) = self.types.of(found) {
                self.enter(t);
                return refuse(type_line(p, t), inside::no_size(self.path_of(p, t)[..]));
            }
        }
        self.walked = Vec::new();
        // What is asked of a type waits for the associated types in it.
        self.derive_all(p)?;
        self.impl_types(p)?;
        self.ready = true;
        for i in 0..self.to_size.len() {
            let w = self.to_size[i];
            self.enter(w.at);
            self.fits_memory(p, w.ty, w.line)?;
        }
        for i in 0..self.to_collect.len() {
            let w = self.to_collect[i];
            self.enter(w.at);
            self.collects_no_borrow(p, w.ty, w.line)?;
        }
        self.coherent(p)?;
        for i in p.tree.items[..].indices() {
            let line = type_line(p, i);
            if line == NO { continue; }
            self.enter(i);
            let ty = self.own_type(i);
            self.fits_memory(p, ty, line)?;
            if self.endless(p, ty) {
                return refuse(line, format(
                    "`{}` holds types that grow without end: each holds itself at larger arguments",
                    self.path_of(p, i)
                ));
            }
        }
        for i in p.tree.items[..].indices() { self.where_types(p, i)?; }
        self.fn_bound_types(p)?;
        self.bounded = true;
        for i in 0..self.to_bound.len() {
            let w = self.to_bound[i];
            self.enter_scope(p, w.at, w.method);
            self.meets_bounds(p, w.item, w.args, w.line)?;
        }
        self.drop_impls(p)?;
        self.concrete_bounds(p)?;
        for i in p.tree.items[..].indices() { self.signatures(p, i)?; }
        self.impl_signatures(p)
    }

    // To `item`, with no bounds in scope.
    pub fn enter(inout self, item: Word) {
        self.here = item;
        self.method = NO;
        self.bounds.truncate(0);
    }

    // How many type parameters an item has, those of its methods too.
    pub fn count(self, item: Word) -> Word { self.params[item].end - self.params[item].first }

    // A struct or enum in its own type parameters: `P[A, B]` in `P`.
    pub fn own_type(inout self, item: Word) -> Word {
        let mut args: Vec[Word] = Vec::new();
        for i in 0..self.count(item) { args.push(self.types.id(Type::Param(item, i))); }
        let list = self.types.list_id(args[..]);
        self.types.id(Type::Adt(item, list))
    }

    // A struct's fields or an enum's variants.
    fn adt(inout self, p: Program, item: Word) -> Result[(), Fault] {
        let mut lists: Vec[Word] = Vec::new();
        match p.tree.items[item] {
            Item::Struct(s) => lists.push(self.fields(p, s.parts)?),
            Item::Enum(e) => {
                for v in p.tree.variants.row(e.parts) {
                    lists.push(match v.parts {
                        Parts::Unit => EMPTY,
                        Parts::Struct(fields) => self.fields(p, fields)?,
                        Parts::Tuple(list) => {
                            let mut types: Vec[Word] = Vec::new();
                            for t in p.tree.lists.row(list) { types.push(self.ty(p, t)?); }
                            self.types.list_id(types[..])
                        }
                    });
                }
            }
            _ => return Ok(()),
        }
        self.variants[item] = self.held.add(lists[..]);
        Ok(())
    }

    // A field may hold a slice, which makes its type borrow-holding
    // (section 26): where that type may go is the move check's.
    fn fields(inout self, p: Program, fields: Word) -> Result[Word, Fault] {
        let mut types: Vec[Word] = Vec::new();
        for f in p.tree.fields.row(fields) { types.push(self.ty(p, f.ty)?); }
        Ok(self.types.list_id(types[..]))
    }

    // What a value of `ty`, a struct or an enum, holds: the types of each
    // variant's fields, and NO after them.
    pub fn held_by(inout self, p: Program, item: Word, args: Word) -> Vec[Word] {
        let mut out: Vec[Word] = Vec::new();
        let args = Vec::of(self.types.list(args));
        let lists = Vec::of(self.held.row(self.variants[item]));
        for list in lists[..] {
            let fields = Vec::of(self.types.list(list));
            for f in fields[..] {
                out.push(self.type_at(p, f, args[..]));
            }
            out.push(NO);
        }
        out
    }
}

// The line of a struct or an enum; NO for any other item.
fn type_line(p: Program, item: Word) -> Word {
    match p.tree.items[item] {
        Item::Struct(t) | Item::Enum(t) => t.line,
        _ => NO,
    }
}
