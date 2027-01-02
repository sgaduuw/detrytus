// The one walk over what a value is made of (types.rs, `search`), and what
// it is asked.

use checker::Checker;
use front::load::Program;
use front::syntax::NO;
use index::Index;
use index::mix;
use table::PARTS;
use table::Type;

// What a search does at a type it meets.
#[derive(Copy, Clone)]
pub enum At {
    Found(Word),                // the answer: the search ends
    Into,                       // its parts are looked at next
    // Those too, but not a struct's or an enum's type arguments, which it
    // may name without holding a value of them.
    Held,
    Past,                       // nothing in it is looked at
}

// The answer of a search whose types never end: `struct S[T] { p:
// Hold[S[(T, T)]] }`.
pub const ENDLESS: Word = -2;

// How many times a type may meet itself inside itself at larger arguments:
// past that, or past PARTS for all a search has met, it is taken to grow
// without end. The first stops one that grows slowly, the second one that
// doubles.
pub const DEPTH: Word = 64;

// After a type's parts: the walk leaves it.
const LEAVE: Word = NO;

impl Checker {
    // Elements, fields, every variant's, then type arguments, depth first
    // in the order written, `at` saying what to do at each. Gives what it
    // found, NO or ENDLESS. A struct or enum is looked into once at each
    // set of arguments.
    pub fn search[F: Fn(inout Checker, Word) -> At](inout self, p: Program, ty: Word, at: F) -> Word {
        let mut next = Vec::of([ty][..]);
        let mut path: Vec[(Word, Word)] = Vec::new();   // the items it is inside, and their sizes
        let mut seen: Vec[Word] = Vec::new();
        let mut index = Index::new();
        let mut total = 0;
        while let Some(ty) = next.pop() {
            if ty == LEAVE { path.pop(); continue; }
            let held = match at(inout self, ty) {
                At::Found(found) => return found,
                At::Past => continue,
                At::Held => true,
                At::Into => false,
            };
            match self.types.of(ty) {
                Type::Array(e, _) | Type::Slice(e) => next.push(e),
                Type::Tuple(list) => push_all(self.types.list(list), inout next),
                Type::Adt(item, args) => {
                    let h = mix(0, ty);
                    if index.find(h, fn(n) seen[n] == ty) >= 0 { continue; }
                    let size = self.types.facts(ty).parts;
                    total += size;
                    let grown = path[..].count(fn(o) o.0 == item && o.1 < size);
                    if grown > DEPTH || total > PARTS { return ENDLESS; }
                    index.add(h);
                    seen.push(ty);
                    path.push((item, size));
                    next.push(LEAVE);
                    if !held { push_all(self.types.list(args), inout next); }
                    push_all(self.held_by(p, item, args)[..], inout next);
                }
                _ => {}
            }
        }
        NO
    }

    pub fn endless(inout self, p: Program, ty: Word) -> bool {
        self.search(p, ty, fn(inout _c, _) At::Into) == ENDLESS
    }

    // Whether a value of `ty` holds a borrow (section 26): a slice, or a
    // part that holds one, a type argument included. A raw pointer is not a
    // borrow; a type parameter is its instances' to answer for.
    pub fn holds_borrow(inout self, p: Program, ty: Word) -> bool {
        self.search(p, ty, fn(inout c, ty) match c.types.of(ty) {
            Type::Slice(_) => At::Found(ty),
            _ => At::Into,
        }) >= 0
    }
}

// So that the first is the next to be taken.
pub fn push_all(list: [Word], inout next: Vec[Word]) {
    for i in list.indices() {
        let ty = list[list.len() - 1 - i];
        if ty != NO { next.push(ty); }
    }
}
