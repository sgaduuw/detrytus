// The library that ships with the compiler (docs/tryst.md section 17).
// Every module sees what is declared here, and what this file `use`s,
// unless it declares the same name itself. Declarations only so far: the
// methods, `UnsafeCell` and `AtomicWord` come with the tasks that need
// them.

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
