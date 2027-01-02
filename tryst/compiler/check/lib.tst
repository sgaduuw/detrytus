// The compiler's type checker: what type everything in a program has. The
// Rust one, rust/tryst/src/check.rs with its modules, types.rs and
// consts.rs, is the reference: this gives the same for every input, errors
// included.
//
// So far it is what comes before any body or static is looked at: what a
// struct or an enum holds and derives, what type an `impl` is for, the
// constants, bounds and signatures.

pub mod checker;
pub mod consts;
pub mod table;
mod agree;
mod bounds;
mod constants;
mod derives;
mod drops;
mod exprs;
mod fns;
mod impls;
mod index;
mod infer;
mod inside;
mod names;
mod search;
mod signatures;
mod sizes;
mod written;
