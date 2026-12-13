//! The Tryst compiler (docs/tryst.md): Tryst source to detrytus
//! assembly that follows docs/abi.md.

mod error;
pub mod lex;
pub mod parse;
pub mod syntax;

pub use error::Error;
