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
    later(source)?;
    let mut l = Layout::new(source);
    match pointer::check(l.ops).and_then(fn(_) l.run()) {
        Ok(_) => {}
        Err(bad) => return Err(l.ops.source.fault(bad)),
    }
    emit::emit(l)
}

// ponytail: what this does not do yet is refused, not passed over.
fn later(s: Source) -> Result[(), Fault] {
    for i in 0..s.stmts.len() {
        let m = s.stmts[i].mnemonic;
        if m == names::COMPRESS || m == names::NOCOMPRESS || starts_with(s.names.text(m), "c.") {
            let message = format("{} is not in this assembler yet", s.names.text(m));
            return Err(s.fault(source::Bad { stmt: i, message: message }));
        }
    }
    Ok(())
}
