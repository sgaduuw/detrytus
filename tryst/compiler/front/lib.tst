// The compiler's front end: a program's files into tokens and a tree. The
// Rust one, rust/tryst/src, is the reference: this gives the same for
// every input, errors included.

pub mod fault;
pub mod known;
pub mod lex;
pub mod load;
pub mod parse;
pub mod paths;
pub mod rows;
pub mod syntax;
pub mod walk;
mod blocks;
mod exprs;
mod items;
mod patterns;
mod signatures;
mod types;
