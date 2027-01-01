// The program rust/cli/tests/tryst_tryst.rs runs: it reads functions as
// the Rust lowering made them from the one file on the disk, and writes
// there what the back end makes of each.
//
// The file has a line for each function, and then its body's lines: how
// many these are, its words of result and of locals, whether it has
// parameters on the stack, how many copies the program had before it, or
// -1 for one nothing is copied into, how often it is called, or -1 for
// one never copied, and its name. A line of `-` ends a program, and
// there this says how many steps its functions took, but for reading and
// writing. Last is the trytes of heap they all took beside the file.

mod read;

use asm::names::Names;
use asm::text;
use back::frame;
use back::frame::Func;
use back::inline;
use back::inline::Kept;
use back::show;
use back::show::Mnemonics;
use disk::Disk;
use disk::Out;
use read::Reader;

extern fn tryst_brk(end: Word) -> Word;

fn heap() -> Word {
    // SAFETY: 0 only asks where memory ends.
    unsafe { tryst_brk(0) }
}

const INSTRET: Word = -8746;

fn steps() -> Word {
    // SAFETY: reading it changes nothing.
    unsafe { builtin::csrr(INSTRET) }
}

const INLINE_MAX: Word = 40;        // lower.rs

fn main() {
    let mut disk = Disk::new();
    let mut out = Out::new();
    let name = String::of(disk.first());
    let Ok(source) = disk.read(name[..]) else { panic("no first file"); };
    let s = source[..];
    // Reading took the file's size twice. What is free again is kept from
    // use, so that the heap's top says what the functions took.
    let mut hole: Vec[Tryte] = Vec::new();
    if !hole.try_reserve(s.len()) { panic("no memory"); }
    let before = heap();
    let mnemonics = Mnemonics::new();
    let reader = Reader::new(mnemonics);
    let mut names = Names::new();
    let mut labels: Vec[Word] = Vec::new();
    let mut kept = Kept::new();
    let mut spent = 0;
    let mut at = 0;
    while at < s.len() {
        let mut head: [Word; 6] = [0; 6];
        let end = text::line_end(s, at);
        if s[at] == '-' {
            if labels[..].any(fn(l) l != -1) { panic("a label left behind"); }
            write(inout out, "- {}\n", spent);
            spent = 0;
            kept = Kept::new();
            at = end + 1;
            continue;
        }
        for inout h in head[..] { h = parse_word(text::word(s[..end], inout at)).unwrap(); }
        let name = s[at..end];
        at = end + 1;
        let ret = names.id(format("{}$ret", name)[..]);
        let name = names.id(name);
        let mut body = reader.body(s, inout at, head[0], inout names);
        let f = Func { ret: ret, results: head[1], slots: head[2], stack_params: head[3] == 1 };
        let start = steps();
        let mut cost: Option[Word] = None;
        if head[4] >= 0 {
            kept.copies = head[4];
            body = kept.inline(body, inout names);
            while labels.len() < names.len() { labels.push(-1); }
            if head[5] >= 0 {
                if let Some((copy, n)) = inline::candidate(f, body, inout labels) {
                    cost = Some(n);
                    if n <= INLINE_MAX || head[5] == 1 { kept.keep(name, ret, copy, inout labels); }
                }
            }
        }
        while labels.len() < names.len() { labels.push(-1); }
        let done = frame::finish(f, body, inout labels);
        spent += steps() - start;
        write(inout out, "= {}", names.text(name));
        if let Some(n) = cost { write(inout out, " {}", n); }
        out.write("\n");
        match done {
            Ok(body) => show::write_lines(body, names, mnemonics, inout out),
            Err(e) => write(inout out, "error {}\n", e),
        }
    }
    let end: [Tryte; 1] = [-9841];
    write(inout out, "heap {}{}", heap() - before, end[..]);
    out.finish();
}
