// The compiler's front end: a program's files into tokens and a tree, and
// what each name in it stands for. The
// Rust one, rust/tryst/src, is the reference: this gives the same for
// every input, errors included.

pub mod defs;
pub mod fault;
pub mod known;
pub mod lex;
pub mod load;
pub mod parse;
pub mod paths;
pub mod resolve;
pub mod rows;
pub mod syntax;
pub mod walk;
mod binders;
mod blocks;
mod bodies;
mod exprs;
mod generics;
mod impls;
mod items;
mod lookup;
mod patterns;
mod signatures;
mod symbols;
mod types;
