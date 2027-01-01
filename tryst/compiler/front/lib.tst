// The compiler's front end, as far as there is one: a program's text into
// tokens. The Rust one, rust/tryst/src, is the reference: this gives the
// same for every input, errors included.

pub mod fault;
pub mod known;
pub mod lex;
