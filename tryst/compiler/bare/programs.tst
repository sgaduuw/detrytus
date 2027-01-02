// Programs loaded whole. The disk's first file says which, a line each:
// how many crates, the root's path, and each crate's name and path. Its
// own name is the library's directory.

use asm::text;
use check::checker::check;
use cost::heap;
use cost::steps;
use disk::Disk;
use disk::Out;
use front::load::Crate;
use front::load::Program;
use front::load::load;
use front::paths::NO_PATH;
use front::resolve::resolve;
use names::names;
use types::types;

fn line(list: [Tryte], inout at: Word) -> String {
    let start = at;
    at = text::line_end(list, at) + 1;
    String::of(list[start..at - 1])
}

// Each module, a line: its path, its file, the line of its `mod`, and its
// items' names and lines.
fn modules(p: Program, inout out: String) {
    for m in p.modules[..] {
        if m.path != NO_PATH { out.append(p.tree.paths.text(p.names, m.path)[..]); }
        write(inout out, " {} {}:", p.names.text(m.file), m.line);
        for i in p.tree.items[m.first..m.end] {
            match p.tree.item_name(i) {
                Some(i) => write(inout out, " {} {}", p.names.text(i.name), i.line),
                None => out.append(" impl"),
            }
        }
        out.append("\n");
    }
    write(inout out, "{} nodes\n", p.tree.nodes.len());
}

// After each program is a line with the steps it took to load it, if it
// loads to resolve its names, and if they are right to check its types. The
// heap is the most there was of it. What goes to the disk goes over the
// files, so that waits until all are read.
pub fn programs(inout disk: Disk, library: [Tryte], list: [Tryte], inout disk_out: Out) {
    let before = heap();
    let mut out = String::new();
    let mut at = 0;
    while at < list.len() {
        let count = parse_word(line(list, inout at)[..]).unwrap();
        let root = line(list, inout at);
        let mut crates: Vec[Crate] = Vec::new();
        for _ in 0..count {
            let name = line(list, inout at);
            crates.push(Crate { name: name, path: line(list, inout at) });
        }
        let start = steps();
        let done = load(inout disk, root[..], crates[..], library);
        let spent = steps() - start;
        let mut costs = format("= {}", spent);
        match done {
            Ok(p) => {
                if disk.task == 2 { modules(p, inout out); }
                let start = steps();
                let found = resolve(p);
                write(inout costs, " {}", steps() - start);
                match found {
                    Ok(d) => if disk.task == 2 { names(p, d, inout out); } else {
                        let start = steps();
                        let found = check(p, d);
                        write(inout costs, " {}", steps() - start);
                        match found {
                            Ok(c) => { let mut c = c; types(inout c, p, inout out); }
                            Err(e) => write(inout out, "{}\n", e),
                        }
                    },
                    Err(e) => write(inout out, "{}\n", e),
                }
            }
            Err(e) => write(inout out, "{}\n", e),
        }
        write(inout out, "{}\n", costs);
    }
    write(inout disk_out, "{}heap {}", out, heap() - before);
}
