// The program rust/cli/tests/tryst_asm.rs runs: it reads the first file
// on the disk, and writes what it made of it there.

mod disk;

use asm::files::Files;
use asm::source;
use asm::source::Source;
use disk::Disk;
use disk::Out;

extern fn tryst_brk(end: Word) -> Word;

fn heap() -> Word {
    // SAFETY: 0 only asks where memory ends.
    unsafe { tryst_brk(0) }
}

// How far the heap grew, then the error, or the statements: the file
// where another one begins, and for each its line's place in the file,
// its labels, its mnemonic and its operands.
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
        while at < end {
            // The words of a wide value are no items.
            let k = source::kind(s.items[at]);
            if k == source::ARG {
                // A name alone comes from its item, to check that too.
                let one = at + 1 < end && source::kind(s.items[at + 1]) == source::NAME
                    && (at + 2 == end || source::kind(s.items[at + 2]) == source::ARG);
                if one {
                    write(inout out, "|{}", s.names.text(source::number(s.items[at + 1])));
                } else {
                    write(inout out, "|{}", s.operand(i, at));
                }
            }
            at += if k == source::WIDE { 3 } else { 1 };
        }
        out.write("\n");
    }
}
