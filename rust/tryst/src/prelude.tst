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

// The variants of `Option` and `Result` are in scope by their own names.
use Option::None;
use Option::Some;
use Result::Ok;
use Result::Err;
