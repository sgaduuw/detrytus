// The table of types (in types.rs, `Ty`). Each distinct type is held once
// and known by its number, so equal types have equal numbers. So has each
// distinct list of types.

use front::rows::Rows;
use index::Index;
use index::mix;

#[derive(Copy, Clone, Eq)]
pub enum Type {
    Bool, Trit, Tryte, Word, DWord, Float,
    Unit,
    // What `return`, `break` and `panic` give: no value, so it fits
    // wherever a type is expected.
    Never,
    Array(Word, Word),          // element, length
    Slice(Word),
    Ptr(bool, Word),            // whether `*mut`
    Adt(Word, Word),            // a struct or an enum: its item, a list
    Tuple(Word),                // a list
    // A type parameter: its item, and its place among the item's. After a
    // trait's own, its methods' included, is `Self`.
    Param(Word, Word),
    // An associated type of a type not known here: that type, the trait,
    // and which of its items.
    Assoc(Word, Word, Word),
    // A type argument that is being inferred.
    Var(Word),
}

pub const BOOL: Word = 0;
pub const TRIT: Word = 1;
pub const TRYTE: Word = 2;
pub const WORD: Word = 3;
pub const DWORD: Word = 4;
pub const FLOAT: Word = 5;
pub const UNIT: Word = 6;
pub const NEVER: Word = 7;

// As many parts as any type may have that is not refused.
pub const PARTS: Word = 65536;

// What is often asked of a type, itself and all it is made of.
#[derive(Copy, Clone)]
pub struct Facts {
    pub parts: Word,            // how many types; past PARTS, one more than it
    pub params: bool,           // whether there is a type parameter
    pub assocs: bool,
    pub vars: bool,
}

pub struct Types {
    all: Vec[Type],
    facts: Vec[Facts],
    index: Index,
    lists: Rows[Word],
    list_index: Index,          // from list 1, the first that is not empty
}

fn hash(t: Type) -> Word {
    let (kind, a, b, c) = match t {
        Type::Bool => (0, 0, 0, 0),
        Type::Trit => (1, 0, 0, 0),
        Type::Tryte => (2, 0, 0, 0),
        Type::Word => (3, 0, 0, 0),
        Type::DWord => (4, 0, 0, 0),
        Type::Float => (5, 0, 0, 0),
        Type::Unit => (6, 0, 0, 0),
        Type::Never => (7, 0, 0, 0),
        Type::Array(e, n) => (8, e, n, 0),
        Type::Slice(e) => (9, e, 0, 0),
        Type::Ptr(mutable, to) => (if mutable { 10 } else { 11 }, to, 0, 0),
        Type::Adt(item, args) => (12, item, args, 0),
        Type::Tuple(list) => (13, list, 0, 0),
        Type::Param(item, i) => (14, item, i, 0),
        Type::Assoc(of, tr, i) => (15, of, tr, i),
        Type::Var(v) => (16, v, 0, 0),
    };
    mix(mix(mix(kind, a), b), c)
}

fn hash_list(list: [Word]) -> Word {
    let mut h = list.len();
    for x in list { h = mix(h, x); }
    h
}

impl Types {
    pub fn new() -> Types {
        let mut t = Types {
            all: Vec::new(), facts: Vec::new(), index: Index::new(), lists: Rows::new(), list_index: Index::new(),
        };
        for one in [
            Type::Bool, Type::Trit, Type::Tryte, Type::Word, Type::DWord, Type::Float, Type::Unit, Type::Never,
        ][..] { t.id(one); }
        t
    }

    pub fn len(self) -> Word { self.all.len() }

    pub fn of(self, ty: Word) -> Type { self.all[ty] }

    pub fn facts(self, ty: Word) -> Facts { self.facts[ty] }

    pub fn list(self, n: Word) -> [Word] from self { self.lists.row(n) }

    // The number of a type, a new one if there was none.
    pub fn id(inout self, t: Type) -> Word {
        let h = hash(t);
        let old = self.index.find(h, fn(n) self.all[n] == t);
        if old >= 0 { return old; }
        let facts = self.look(t);
        let n = self.all.len();
        self.all.push(t);
        self.facts.push(facts);
        self.index.add(h);
        n
    }

    pub fn list_id(inout self, list: [Word]) -> Word {
        if list.len() == 0 { return 0; }
        let h = hash_list(list);
        let old = self.list_index.find(h, fn(n) self.lists.row(n + 1).same(list));
        if old >= 0 { return old + 1; }
        self.list_index.add(h);
        self.lists.add(list)
    }

    fn look(self, t: Type) -> Facts {
        let mut f = Facts { parts: 1, params: false, assocs: false, vars: false };
        match t {
            Type::Array(e, _) | Type::Slice(e) | Type::Ptr(_, e) => self.join(inout f, e),
            Type::Assoc(of, _, _) => { self.join(inout f, of); f.assocs = true; }
            Type::Adt(_, list) | Type::Tuple(list) => {
                for e in self.lists.row(list) { self.join(inout f, e); }
            }
            Type::Param(..) => { f.params = true; }
            Type::Var(_) => { f.vars = true; }
            _ => {}
        }
        f
    }

    fn join(self, inout f: Facts, ty: Word) {
        let g = self.facts[ty];
        f.parts = (f.parts + g.parts).min(PARTS + 1);
        f.params = f.params || g.params;
        f.assocs = f.assocs || g.assocs;
        f.vars = f.vars || g.vars;
    }

    // What a type is directly made of.
    pub fn parts(self, ty: Word) -> Vec[Word] {
        match self.all[ty] {
            Type::Array(e, _) | Type::Slice(e) | Type::Ptr(_, e) | Type::Assoc(e, _, _) => Vec::of([e][..]),
            Type::Adt(_, list) | Type::Tuple(list) => Vec::of(self.lists.row(list)),
            _ => Vec::new(),
        }
    }

    // `ty` made of `parts` instead.
    pub fn with(inout self, ty: Word, parts: [Word]) -> Word {
        let t = self.all[ty];
        let t = match t {
            Type::Array(_, n) => Type::Array(parts[0], n),
            Type::Slice(_) => Type::Slice(parts[0]),
            Type::Ptr(mutable, _) => Type::Ptr(mutable, parts[0]),
            Type::Assoc(_, tr, i) => Type::Assoc(parts[0], tr, i),
            Type::Adt(item, _) => Type::Adt(item, self.list_id(parts)),
            Type::Tuple(_) => Type::Tuple(self.list_id(parts)),
            t => t,
        };
        self.id(t)
    }

    // `ty`, written in one item's parameters, at that item's arguments
    // `args`. A parameter past their end stays, and so does a projection.
    pub fn subst(inout self, ty: Word, args: [Word]) -> Word {
        if !self.facts[ty].params { return ty; }
        if let Type::Param(_, i) = self.all[ty] {
            return if i < args.len() { args[i] } else { ty };
        }
        let mut parts = self.parts(ty);
        for i in 0..parts.len() {
            let part = self.subst(parts[i], args);
            parts[i] = part;
        }
        self.with(ty, parts[..])
    }

    // Whether `f` says yes to `ty` or to anything it is made of.
    pub fn any[F: Fn(Word) -> bool](self, ty: Word, f: F) -> bool {
        if f(ty) { return true; }
        let parts = self.parts(ty);
        for e in parts[..] {
            if self.any(e, f) { return true; }
        }
        false
    }

    // Whether its size waits for what its parameters are.
    pub fn is_generic(self, ty: Word) -> bool {
        let f = self.facts[ty];
        f.params || f.assocs || f.vars
    }
}

// What arithmetic wraps on.
pub fn is_int(ty: Word) -> bool { ty >= TRYTE && ty <= DWORD }

#[test]
fn equal_types_have_one_number() {
    let mut t = Types::new();
    assert_eq(t.id(Type::Bool), BOOL);
    assert_eq(t.id(Type::Float), FLOAT);
    assert_eq(t.id(Type::Never), NEVER);
    let first = t.len();
    for _ in 0..2 {
        let mut ty = WORD;
        for i in 0..600 {
            let list = t.list_id([ty, i][..]);
            ty = t.id(Type::Adt(i, list));
            assert_eq(ty, first + i);
        }
    }
    assert_eq(t.len(), first + 600);
    assert(t.id(Type::Ptr(true, WORD)) != t.id(Type::Ptr(false, WORD)));
    assert(t.list_id([1, 2][..]) != t.list_id([2, 1][..]));
    assert(t.list_id([1][..]) != t.list_id([1, 1][..]));
}

#[test]
fn arguments_are_put_in() {
    let mut t = Types::new();
    let (a, b, c) = (t.id(Type::Param(9, 0)), t.id(Type::Param(9, 1)), t.id(Type::Param(9, 2)));
    let of = t.id(Type::Assoc(b, 4, 1));
    let list = t.list_id([a, of, c, WORD][..]);
    let tuple = t.id(Type::Tuple(list));
    let ty = t.id(Type::Array(tuple, 5));
    let got = t.subst(ty, [BOOL, TRIT][..]);
    let of = t.id(Type::Assoc(TRIT, 4, 1));
    let list = t.list_id([BOOL, of, c, WORD][..]);
    let tuple = t.id(Type::Tuple(list));
    assert_eq(got, t.id(Type::Array(tuple, 5)));
    assert_eq(t.facts(got).parts, 7);
    assert(t.is_generic(got) && t.facts(got).assocs && !t.facts(got).vars);
    assert(t.any(got, fn(x) x == TRIT) && !t.any(got, fn(x) x == TRYTE));
}

// A type that doubles at each level has too many parts to count.
#[test]
fn parts_are_counted_to_a_limit() {
    let mut t = Types::new();
    let mut ty = WORD;
    for _ in 0..200 {
        let list = t.list_id([ty, ty][..]);
        ty = t.id(Type::Tuple(list));
    }
    assert_eq(t.facts(ty).parts, PARTS + 1);
}
