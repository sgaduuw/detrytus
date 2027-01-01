// The program rust/cli/tests/tryst_front.rs runs: it reads sources from
// the one file on the disk, and writes there what the front end makes of
// each.
//
// Before each source is a line with its length. The disk's task is 0 to
// write the tokens, or what is refused; and 1 only to measure.

mod cost;
mod tokens;

use asm::names::Names;
use asm::text;
use cost::heap;
use cost::steps;
use disk::Disk;
use disk::Out;
use front::lex;
use front::lex::Token;
use front::known;

fn main() {
    let mut disk = Disk::new();
    let mut out = Out::new();
    let name = String::of(disk.first());
    let Ok(source) = disk.read(name[..]) else { panic("no first file"); };
    let s = source[..];
    // Reading took the file's size twice. What is free again is kept from
    // use, so that the heap's top says what the tokens took.
    let mut hole: Vec[Tryte] = Vec::new();
    if !hole.try_reserve(s.len()) { panic("no memory"); }
    let before = heap();
    let mut names = known::names();
    let mut kept: Vec[Vec[Token]] = Vec::new();
    let mut at = 0;
    while at < s.len() {
        let end = text::line_end(s, at);
        let len = parse_word(text::word(s[..end], inout at)).unwrap();
        at = end + 1 + len;
        let start = steps();
        let done = lex::tokens(s[end + 1..at], inout names);
        let spent = steps() - start;
        let mut count = 0;
        match done {
            Ok(toks) => {
                count = toks.len();
                // Kept, so that the heap says what a program's tokens take.
                if disk.task == 0 { tokens::tokens(names, toks[..], inout out); } else { kept.push(toks); }
            }
            Err(e) => write(inout out, "{}: {}", e.line, e.message),
        }
        write(inout out, "\n{} {}\n", count, spent);
    }
    let end: [Tryte; 1] = [-9841];
    write(inout out, "heap {}{}", heap() - before, end[..]);
    out.finish();
}
