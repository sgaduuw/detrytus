// The compiler's back end: registers for a function's code, its frame,
// and small functions copied into their callers. The Rust one,
// rust/tc/src/alloc.rs, is the reference: this gives the same lines for
// every function.

pub mod clean;
pub mod cold;
pub mod colour;
pub mod flow;
pub mod fold;
pub mod frame;
pub mod graph;
pub mod inline;
pub mod line;
pub mod merge;
pub mod ops;
pub mod show;
pub mod spill;
pub mod tidy;
