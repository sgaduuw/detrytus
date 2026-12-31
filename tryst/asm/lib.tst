// The assembler of docs/assembler.md, in Tryst. The Rust one, rust/asm,
// is the reference: this gives the same for every input, errors
// included. A file names the Rust file it follows, if
// there is one.

pub mod fault;
pub mod files;
pub mod names;
pub mod source;
pub mod text;
pub mod token;
