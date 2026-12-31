// The assembler of docs/assembler.md, in Tryst. The Rust one, rust/asm,
// is the reference: this gives the same for every input, errors
// included. A file names the Rust file it follows, if there is one.

pub mod decimal;
pub mod emit;
pub mod expr;
pub mod fault;
pub mod files;
pub mod isa;
pub mod layout;
pub mod names;
pub mod operands;
pub mod pointer;
pub mod pseudo;
pub mod slots;
pub mod source;
pub mod text;
pub mod token;

use emit::Image;
use fault::Fault;
use files::Files;
use layout::Layout;
use source::Source;

// Assembles `text`, from the file `name`, or from none if that is empty.
pub fn assemble[F: Files](inout disk: F, sink text: String, name: [Tryte]) -> Result[Image, Fault] {
    build(Source::parse(inout disk, text, name)?)
}

// Assembles what has been read.
pub fn build(sink source: Source) -> Result[Image, Fault] {
    let mut l = Layout::new(source);
    match pointer::check(l.ops).and_then(fn(_) l.run()) {
        Ok(_) => {}
        Err(bad) => return Err(l.ops.source.fault(bad)),
    }
    emit::emit(l)
}
