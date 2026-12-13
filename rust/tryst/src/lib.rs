//! The Tryst compiler (docs/tryst.md): Tryst source to detrytus
//! assembly that follows docs/abi.md.

pub mod check;
pub mod consts;
mod error;
pub mod exhaust;
pub mod lex;
pub mod load;
pub mod parse;
pub mod resolve;
pub mod syntax;
pub mod types;
pub mod walk;

pub use error::Error;
pub use load::load;
