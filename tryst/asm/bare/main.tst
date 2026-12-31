// The program rust/cli/tests/tryst_asm.rs runs: it reads the first file
// on the disk, and writes what it made of it there.

mod disk;

use asm::files::Files;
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

// How far the heap grew, then the error, or the statements: the file
// where another one begins, and for each its line's place in the file,
// its labels, its mnemonic and its operands: the text of each, then what
// was read from it, and after a '!' what could not be.
fn main() {
    let mut disk = Disk::new();
    let name = String::of(disk.first());
    let before = heap();
    let Ok(text) = disk.read(name[..]) else { panic("no first file"); };
    let source = Source::parse(inout disk, text, name[..]);
    let used = heap() - before;
    let mut out = Out::new();
    write(inout out, "{}\n", used);
    match source {
        Ok(s) => statements(s, inout out),
        Err(f) => write(inout out, "error {}", f),
    }
    out.finish();
}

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
                    write(inout out, " ={}", (s.items[at + 2] as DWord << 27) + s.items[at + 1] as DWord);
                    at += 2;
                }
                NAME => write(inout out, " ={}", s.names.text(n)),
                OP => {
                    let c: [Tryte; 1] = [n as Tryte];
                    write(inout out, " ={}", c[..]);
                }
                CMP => comparison(n, inout out),
                UNREAD => write(inout out, " !{}", s.operand(i, arg, n)),
                _ => panic("no item"),
            }
            at += 1;
        }
        out.write("\n");
    }
}

fn comparison(c: Word, inout out: Out) {
    out.write(if c == token::EQ { " ===" }
        else if c == token::NE { " =!=" }
        else if c == token::LE { " =<=" }
        else if c == token::GE { " =>=" }
        else if c == token::LT { " =<" }
        else { " =>" });
}
