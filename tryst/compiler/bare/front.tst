// The program rust/cli/tests/tryst_front.rs runs: it reads sources from
// the one file on the disk, and writes there what the front end makes of
// each.
//
// Before each source is a line with its length, and 1 if it is another
// file of the same program or 0 for a new one. The disk's task is 0 to
// write the tokens, the tree and a walk of it, a line each, or what is
// refused; and 1 only to measure. Tasks 2 and 3 are others: programs.tst.

mod cost;
mod names;
mod programs;
mod tokens;
mod tree;
mod types;

use asm::text;
use cost::heap;
use cost::steps;
use disk::Disk;
use disk::Out;
use front::lex;
use front::parse::Parser;
use front::syntax::Kind;
use front::syntax::NO;
use front::walk::Walk;

// Each body's expressions, as they are met, and then its `let`s.
fn walks(p: Parser, first: Word, inout w: Out) {
    for f in p.tree.fns[first..] {
        if f.body == NO { continue; }
        let mut lets: Vec[Word] = Vec::new();
        let mut walk = Walk::new(f.body);
        while let Some(n) = walk.next(p.tree) {
            match p.tree.nodes[n].kind {
                Kind::Let(..) | Kind::LetMut(..) => lets.push(n),
                _ => write(inout w, "{} ", n),
            }
        }
        lets[..].sort_by(fn(a, b) a <=> b);
        w.write("|");
        for n in lets[..] { write(inout w, " {}", n); }
        w.write(";");
    }
}

fn main() {
    let mut disk = Disk::new();
    let mut out = Out::new();
    let name = String::of(disk.first());
    let Ok(source) = disk.read(name[..]) else { panic("no first file"); };
    let s = source[..];
    let end: [Tryte; 1] = [-9841];
    if disk.task >= 2 {
        programs::programs(inout disk, name[..], s, inout out);
        out.write(end[..]);
        out.finish();
        return;
    }
    // Reading took the file's size twice. What is free again is kept from
    // use, so that the heap's top says what the trees took.
    let mut hole: Vec[Tryte] = Vec::new();
    if !hole.try_reserve(s.len()) { panic("no memory"); }
    let before = heap();
    let mut p = Parser::new();
    let mut at = 0;
    while at < s.len() {
        let end = text::line_end(s, at);
        let len = parse_word(text::word(s[..end], inout at)).unwrap();
        if s[at] == '0' { p = Parser::new(); }
        at = end + 1 + len;
        let source = s[end + 1..at];
        if disk.task == 0 {
            match lex::tokens(source, inout p.names) {
                Ok(toks) => tokens::tokens(p.names, toks[..], inout out),
                Err(e) => write(inout out, "{}: {}", e.line, e.message),
            }
            out.write("\n");
        }
        let (items, fns) = (p.tree.items.len(), p.tree.fns.len());
        let start = steps();
        let done = p.file(source);
        let spent = steps() - start;
        if disk.task == 0 {
            match done {
                Ok(_) => {
                    tree::module(p, items, inout out);
                    out.write("\n");
                    walks(p, fns, inout out);
                }
                Err(e) => write(inout out, "{}: {}\n", e.line, e.message),
            }
            out.write("\n");
        }
        write(inout out, "{} {} {}\n", p.toks.len(), p.tree.nodes.len(), spent);
    }
    write(inout out, "heap {}{}", heap() - before, end[..]);
    out.finish();
}
