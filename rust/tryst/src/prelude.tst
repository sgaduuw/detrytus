// The library that ships with the compiler (docs/tryst.md section 17).
// Every module sees what is declared here, and what this file `use`s,
// unless it declares the same name itself. `UnsafeCell` and `AtomicWord`
// come with the tasks that need them.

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

// The variants of `Option` and `Result` are in scope by their own names.
use Option::None;
use Option::Some;
use Result::Ok;
use Result::Err;
