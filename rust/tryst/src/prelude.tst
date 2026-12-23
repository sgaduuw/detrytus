// The library that ships with the compiler (docs/tryst.md section 17).
// Every module sees what is declared here, and what this file `use`s,
// unless it declares the same name itself.

// The compiler-known traits (section 14): named in bounds, derived and
// never written with `impl`, so they have no items. `Sync` is marked with
// `unsafe impl Sync for T {}` (section 23).
pub trait Copy {}
pub trait Clone {}
pub trait Eq {}
pub trait Ord {}
pub trait Sync {}

#[derive(Copy, Clone, Eq, Ord)]
pub enum Option[T] {
    None,
    Some(T),
}

#[derive(Copy, Clone, Eq, Ord)]
pub enum Result[T, E] {
    Ok(T),
    Err(E),
}

// A value given up moves into the result, so `unwrap_or`'s default and
// `ok_or`'s error are `sink`, as the receiver is.
impl[T] Option[T] {
    pub fn is_some(self) -> bool {
        match self {
            Some(_) => true,
            None => false,
        }
    }

    pub fn is_none(self) -> bool {
        match self {
            Some(_) => false,
            None => true,
        }
    }

    pub fn unwrap(sink self) -> T {
        match self {
            Some(v) => v,
            None => panic("unwrap on None"),
        }
    }

    pub fn expect(sink self, msg: [Tryte]) -> T {
        match self {
            Some(v) => v,
            None => panic(msg),
        }
    }

    pub fn unwrap_or(sink self, sink default: T) -> T {
        match self {
            Some(v) => v,
            None => default,
        }
    }

    pub fn ok_or[E](sink self, sink err: E) -> Result[T, E] {
        match self {
            Some(v) => Ok(v),
            None => Err(err),
        }
    }

    // The helpers that take a closure (section 25): one on `sink self`
    // gives it the payload, one on `self` a `let` borrow of it.
    pub fn map[U, F: FnOnce(sink T) -> U](sink self, sink f: F) -> Option[U] {
        match self {
            Some(v) => Some(f(v)),
            None => None,
        }
    }

    pub fn and_then[U, F: FnOnce(sink T) -> Option[U]](sink self, sink f: F) -> Option[U] {
        match self {
            Some(v) => f(v),
            None => None,
        }
    }

    pub fn is_some_and[F: FnOnce(T) -> bool](self, sink f: F) -> bool {
        match self {
            Some(v) => f(v),
            None => false,
        }
    }

    pub fn is_none_or[F: FnOnce(T) -> bool](self, sink f: F) -> bool {
        match self {
            Some(v) => f(v),
            None => true,
        }
    }

    pub fn filter[F: FnOnce(T) -> bool](sink self, sink f: F) -> Option[T] {
        if self.is_some_and(f) { self } else { None }
    }

    pub fn unwrap_or_else[F: FnOnce() -> T](sink self, sink f: F) -> T {
        match self {
            Some(v) => v,
            None => f(),
        }
    }

    pub fn ok_or_else[E, F: FnOnce() -> E](sink self, sink f: F) -> Result[T, E] {
        match self {
            Some(v) => Ok(v),
            None => Err(f()),
        }
    }
}

impl[T, E] Result[T, E] {
    pub fn is_ok(self) -> bool {
        match self {
            Ok(_) => true,
            Err(_) => false,
        }
    }

    pub fn is_err(self) -> bool {
        match self {
            Ok(_) => false,
            Err(_) => true,
        }
    }

    pub fn unwrap(sink self) -> T {
        match self {
            Ok(v) => v,
            Err(_) => panic("unwrap on Err"),
        }
    }

    pub fn expect(sink self, msg: [Tryte]) -> T {
        match self {
            Ok(v) => v,
            Err(_) => panic(msg),
        }
    }

    pub fn unwrap_or(sink self, sink default: T) -> T {
        match self {
            Ok(v) => v,
            Err(_) => default,
        }
    }

    pub fn map[U, F: FnOnce(sink T) -> U](sink self, sink f: F) -> Result[U, E] {
        match self {
            Ok(v) => Ok(f(v)),
            Err(e) => Err(e),
        }
    }

    pub fn and_then[U, F: FnOnce(sink T) -> Result[U, E]](sink self, sink f: F) -> Result[U, E] {
        match self {
            Ok(v) => f(v),
            Err(e) => Err(e),
        }
    }

    pub fn map_err[E2, F: FnOnce(sink E) -> E2](sink self, sink f: F) -> Result[T, E2] {
        match self {
            Ok(v) => Ok(v),
            Err(e) => Err(f(e)),
        }
    }

    pub fn unwrap_or_else[F: FnOnce(sink E) -> T](sink self, sink f: F) -> T {
        match self {
            Ok(v) => v,
            Err(e) => f(e),
        }
    }
}

// The memory ordering of an atomic operation (section 22).
#[derive(Copy, Clone, Eq)]
pub enum Order {
    Relaxed,
    Acquire,
    Release,
    AcqRel,
    SeqCst,
}

// The cell whose contents may change under a shared borrow (section 22).
// The compiler passes a borrowed aggregate by its place, never a copy, so
// `get` gives the address of the cell itself; no `Copy` or `Clone` is
// derived, so a copy is never made by name either. A static that holds
// one is refused unless a type on the way is marked `Sync` (section 23).
pub struct UnsafeCell[T] {
    value: T,
}

impl[T] UnsafeCell[T] {
    pub const fn new(sink v: T) -> UnsafeCell[T] {
        UnsafeCell { value: v }
    }

    // The address of the contents; using it needs `unsafe`.
    pub fn get(self) -> *mut T {
        // SAFETY: the address is only taken here. A shared borrow of the
        // cell may write through it, which is what the cell is for.
        unsafe { builtin::addr(self.value) as *mut T }
    }
}

// A word changed only by atomic operations: lock free, for every
// operation and ordering. `self` is shared, as the cell does the changing,
// and each `o` is a constant `Order` passed on to the builtin (ruling E).
pub struct AtomicWord {
    cell: UnsafeCell[Word],
}

unsafe impl Sync for AtomicWord {}

impl AtomicWord {
    pub const fn new(w: Word) -> AtomicWord {
        AtomicWord { cell: UnsafeCell::new(w) }
    }

    pub fn load(self, o: Order) -> Word {
        // SAFETY: the cell's word is reached only by atomics.
        unsafe { builtin::load(self.cell.get(), o) }
    }

    pub fn store(self, w: Word, o: Order) {
        // SAFETY: as `load`.
        unsafe { builtin::store(self.cell.get(), w, o); }
    }

    pub fn swap(self, w: Word, o: Order) -> Word {
        // SAFETY: as `load`.
        unsafe { builtin::amoswap(self.cell.get(), w, o) }
    }

    // `Ok` with the old word when it was `current` and `new` is stored,
    // `Err` with the word found otherwise.
    pub fn compare_exchange(self, current: Word, new: Word, o: Order) -> Result[Word, Word] {
        // SAFETY: as `load`.
        let old = unsafe { builtin::cas(self.cell.get(), current, new, o) };
        if old == current { Ok(old) } else { Err(old) }
    }

    // Wraps in every build, as `amoadd` does (section 22).
    pub fn fetch_add(self, w: Word, o: Order) -> Word {
        // SAFETY: as `load`.
        unsafe { builtin::amoadd(self.cell.get(), w, o) }
    }

    pub fn fetch_min(self, w: Word, o: Order) -> Word {
        // SAFETY: as `load`.
        unsafe { builtin::amomin(self.cell.get(), w, o) }
    }

    pub fn fetch_max(self, w: Word, o: Order) -> Word {
        // SAFETY: as `load`.
        unsafe { builtin::amomax(self.cell.get(), w, o) }
    }
}

// Iteration (section 25). An iterator yields owned values; the methods
// with default bodies are the whole of its library.
pub trait Iterator {
    type Item;

    fn next(inout self) -> Option[Self::Item];

    fn map[B, F: FnMut(sink Self::Item) -> B](sink self, sink f: F) -> Map[Self, F, B] {
        Map { it: self, f: f }
    }

    fn filter[F: FnMut(Self::Item) -> bool](sink self, sink f: F) -> Filter[Self, F] {
        Filter { it: self, f: f }
    }

    fn enumerate(sink self) -> Enumerate[Self] {
        Enumerate { it: self, n: 0 }
    }

    fn take(sink self, n: Word) -> Take[Self] {
        Take { it: self, left: n }
    }

    fn sum(sink self) -> Self::Item where Self::Item: Sum {
        let mut it = self;
        let mut t: Self::Item = Sum::zero();
        while let Some(item) = it.next() {
            t = t.add(item);
        }
        t
    }

    fn max(sink self) -> Option[Self::Item] where Self::Item: Ord {
        let mut it = self;
        let mut best = match it.next() {
            Some(item) => item,
            None => return None,
        };
        while let Some(item) = it.next() {
            if item > best {
                best = item;
            }
        }
        Some(best)
    }

    fn min(sink self) -> Option[Self::Item] where Self::Item: Ord {
        let mut it = self;
        let mut best = match it.next() {
            Some(item) => item,
            None => return None,
        };
        while let Some(item) = it.next() {
            if item < best {
                best = item;
            }
        }
        Some(best)
    }

    fn count(sink self) -> Word {
        let mut it = self;
        let mut n = 0;
        while let Some(_) = it.next() {
            n += 1;
        }
        n
    }

    // These four take the iterator `inout`, so what they leave can be
    // read on.
    fn all[F: FnMut(sink Self::Item) -> bool](inout self, inout f: F) -> bool {
        while let Some(item) = self.next() {
            if !f(item) {
                return false;
            }
        }
        true
    }

    fn any[F: FnMut(sink Self::Item) -> bool](inout self, inout f: F) -> bool {
        while let Some(item) = self.next() {
            if f(item) {
                return true;
            }
        }
        false
    }

    fn position[F: FnMut(sink Self::Item) -> bool](inout self, inout f: F) -> Option[Word] {
        let mut i = 0;
        while let Some(item) = self.next() {
            if f(item) {
                return Some(i);
            }
            i += 1;
        }
        None
    }

    fn find[F: FnMut(Self::Item) -> bool](inout self, inout f: F) -> Option[Self::Item] {
        while let Some(item) = self.next() {
            if f(item) {
                return Some(item);
            }
        }
        None
    }
}

// What `sum` adds with: an ordinary trait a program may implement.
pub trait Sum {
    fn zero() -> Self;
    fn add(self, other: Self) -> Self;
}

impl Sum for Word {
    fn zero() -> Word {
        0
    }

    fn add(self, other: Word) -> Word {
        self + other
    }
}

// `a..b` when a method is called on it or a `for` runs over it.
pub struct Range {
    start: Word,
    end: Word,
}

impl Iterator for Range {
    type Item = Word;

    fn next(inout self) -> Option[Word] {
        if self.start >= self.end {
            return None;
        }
        self.start += 1;
        Some(self.start - 1)
    }
}

// The positions of a slice, from `v.indices()`.
pub struct Indices {
    at: Word,
    end: Word,
}

impl Iterator for Indices {
    type Item = Word;

    fn next(inout self) -> Option[Word] {
        if self.at >= self.end {
            return None;
        }
        self.at += 1;
        Some(self.at - 1)
    }
}

// A copy of each element of a slice, from `v.copied()`: it holds the
// slice, so it is borrow-holding (section 26).
pub struct Copied[T] {
    v: [T],
    at: Word,
}

impl[T: Copy] Iterator for Copied[T] {
    type Item = T;

    fn next(inout self) -> Option[T] {
        if self.at >= self.v.len() {
            return None;
        }
        self.at += 1;
        Some(self.v[self.at - 1])
    }
}

// The adapters keep the iterator they were given, and the closure. `B`,
// the closure's result, is a parameter of `Map` so that the impl can
// name it.
pub struct Map[I, F, B] {
    it: I,
    f: F,
}

impl[I: Iterator, F: FnMut(sink I::Item) -> B, B] Iterator for Map[I, F, B] {
    type Item = B;

    fn next(inout self) -> Option[B] {
        match self.it.next() {
            Some(item) => Some((self.f)(item)),
            None => None,
        }
    }
}

pub struct Filter[I, F] {
    it: I,
    f: F,
}

impl[I: Iterator, F: FnMut(I::Item) -> bool] Iterator for Filter[I, F] {
    type Item = I::Item;

    fn next(inout self) -> Option[I::Item] {
        while let Some(item) = self.it.next() {
            if (self.f)(item) {
                return Some(item);
            }
        }
        None
    }
}

pub struct Enumerate[I] {
    it: I,
    n: Word,
}

impl[I: Iterator] Iterator for Enumerate[I] {
    type Item = (Word, I::Item);

    fn next(inout self) -> Option[(Word, I::Item)] {
        match self.it.next() {
            Some(item) => {
                self.n += 1;
                Some((self.n - 1, item))
            }
            None => None,
        }
    }
}

pub struct Take[I] {
    it: I,
    left: Word,
}

impl[I: Iterator] Iterator for Take[I] {
    type Item = I::Item;

    fn next(inout self) -> Option[I::Item] {
        if self.left <= 0 {
            return None;
        }
        self.left -= 1;
        self.it.next()
    }
}

// The methods of a slice (section 25). A closure looks at each element
// through a `let` borrow, or an `inout` one for `for_each_mut`.
impl[T: Copy] [T] {
    pub fn copied(self) -> Copied[T] from self {
        Copied { v: self, at: 0 }
    }
}

impl[T] [T] {
    pub fn indices(self) -> Indices {
        Indices { at: 0, end: self.len() }
    }

    pub fn any[F: FnMut(T) -> bool](self, inout f: F) -> bool {
        for item in self {
            if f(item) {
                return true;
            }
        }
        false
    }

    pub fn all[F: FnMut(T) -> bool](self, inout f: F) -> bool {
        for item in self {
            if !f(item) {
                return false;
            }
        }
        true
    }

    pub fn position[F: FnMut(T) -> bool](self, inout f: F) -> Option[Word] {
        let mut i = 0;
        for item in self {
            if f(item) {
                return Some(i);
            }
            i += 1;
        }
        None
    }

    pub fn rposition[F: FnMut(T) -> bool](self, inout f: F) -> Option[Word] {
        let mut i = self.len();
        while i > 0 {
            i -= 1;
            if f(self[i]) {
                return Some(i);
            }
        }
        None
    }

    pub fn count[F: FnMut(T) -> bool](self, inout f: F) -> Word {
        let mut n = 0;
        for item in self {
            if f(item) {
                n += 1;
            }
        }
        n
    }

    pub fn for_each[F: FnMut(T)](self, inout f: F) {
        for item in self {
            f(item);
        }
    }

    pub fn for_each_mut[F: FnMut(inout T)](inout self, inout f: F) {
        for inout item in self {
            f(inout item);
        }
    }
}

// The variants of `Option` and `Result` are in scope by their own names.
use Option::None;
use Option::Some;
use Result::Ok;
use Result::Err;

// What runs when a value's scope ends (section 29): never called by name.
pub trait Drop {
    fn drop(inout self);
}

// Drops `value` now: it is moved here, and this is where its scope ends.
pub fn drop[T](sink value: T) {}
