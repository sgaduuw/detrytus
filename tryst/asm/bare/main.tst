// The program rust/cli/tests/tryst_asm.rs runs: it reads the first file
// on the disk, and writes what it made of it there: the statements and
// the image, only the image, or what isa.tst knows.

mod disk;

use asm::emit::Image;
use asm::fault::Fault;
use asm::files::Files;
use asm::isa;
use asm::isa::Known;
use asm::names::Names;
use asm::source;
use asm::source::Source;
use asm::source::ARG;
use asm::source::CMP;
use asm::source::NAME;
use asm::source::NUMBER;
use asm::source::OP;
use asm::source::TEXT;
use asm::source::UNREAD;
use asm::source::WIDE;
use asm::token;
use disk::Disk;
use disk::Out;

extern fn tryst_brk(end: Word) -> Word;

fn heap() -> Word {
    // SAFETY: 0 only asks where memory ends.
    unsafe { tryst_brk(0) }
}

const BOTH: Word = 0;
const IMAGE: Word = 1;

fn main() {
    let mut disk = Disk::new();
    let mut out = Out::new();
    if disk.task != BOTH && disk.task != IMAGE {
        tables(inout out);
        out.write(END[..]);
        return out.finish();
    }
    let name = String::of(disk.first());
    let before = heap();
    let Ok(text) = disk.read(name[..]) else { panic("no first file"); };
    let image = match Source::parse(inout disk, text, name[..]) {
        Ok(s) => {
            if disk.task == BOTH { statements(s, inout out); }
            asm::build(s)
        }
        Err(f) => Err(f),
    };
    let used = heap() - before;
    write(inout out, "=\n{}\n", used);
    match image {
        Ok(image) => show(image, inout out),
        Err(f) => {
            write(inout out, "error {}", f);
            out.write(END[..]);
        }
    }
    out.finish();
}

// Ends the text.
static END: [Tryte; 1] = [-9841];

// The runs, by address, the symbols and the labels, and after the text
// the runs' trytes.
fn show(image: Image, inout out: Out) {
    for r in image.runs[..] { write(inout out, "run {} {}\n", r.at, r.len); }
    for name in 0..image.symbols.len() {
        if let Some(v) = image.symbols.get(name) { write(inout out, "symbol {} {}\n", v, image.names.text(name)); }
    }
    for name in image.labels[..] { write(inout out, "label {}\n", image.names.text(name)); }
    out.write(END[..]);
    for r in image.runs[..] { out.write(image.data[r.start..r.start + r.len]); }
}

fn tables(inout out: Out) {
    let mut names = Names::new();
    let known = Known::new(inout names);
    for op in known.ops[..] {
        let format: [Tryte; 1] = [op.format];
        write(inout out, "op {} {} {} {}\n", names.text(op.name), op.opcode, format[..], op.syntax[..op.count()]);
    }
    for name in 0..names.len() {
        let t = names.text(name);
        if let Some(r) = isa::get(known.registers, name) { write(inout out, "register {} {}\n", t, r); }
        if let Some(n) = isa::get(known.csrs, name) { write(inout out, "csr {} {}\n", t, n); }
        if let Some(v) = isa::get(known.tables, name) { write(inout out, "table {} {}\n", t, v); }
    }
}

// The statements: the file where another one begins, and for each its
// line's place in the file, its labels, its mnemonic and its operands:
// the text of each, then what was read from it, and after a '!' what
// could not be.
fn statements(s: Source, inout out: Out) {
    let mut last = -1;
    for i in 0..s.stmts.len() {
        let stmt = s.stmts[i];
        let file = s.file(stmt.at);
        if last < 0 || !s.files[file].name[..].same(s.files[last].name[..]) {
            write(inout out, "in {}\n", s.files[file].name);
        }
        last = file;
        write(inout out, "{}", stmt.at - s.files[file].base);
        let end = s.end(i);
        let mut at = stmt.first;
        while at < end && source::kind(s.items[at]) == source::LABEL {
            write(inout out, " {}:", s.names.text(source::number(s.items[at])));
            at += 1;
        }
        write(inout out, " {}", s.names.text(stmt.mnemonic));
        let mut arg = at;
        while at < end {
            let t = s.items[at];
            let n = source::number(t);
            match source::kind(t) {
                ARG | TEXT => {
                    arg = at;
                    write(inout out, "|{}", s.operand(i, arg, n));
                    at += 1;
                }
                NUMBER => write(inout out, " ={}", n),
                WIDE => {
                    write(inout out, " ={}", source::wide(s.items[..], at));
                    at += 2;
                }
                NAME => write(inout out, " ={}", s.names.text(n)),
                OP => {
                    let c: [Tryte; 1] = [n as Tryte];
                    write(inout out, " ={}", c[..]);
                }
                CMP => write(inout out, " ={}", token::comparison(n)),
                UNREAD => write(inout out, " !{}", s.operand(i, arg, n)),
                _ => panic("no item"),
            }
            at += 1;
        }
        out.write("\n");
    }
}
