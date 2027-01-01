// Lines as the text the assembler reads (`render` in alloc.rs).

use asm::names::Names;
use line::Body;
use line::Line;
use line::REGISTERS;
use line::ZERO;
use ops;
use ops::CALL;
use ops::CALLNR;
use ops::JTAB;
use ops::LABEL;
use ops::RET;
use ops::SYS;
use ops::TEXT;

// The instructions' names, and where each begins.
pub struct Mnemonics { text: String, ends: Vec[Word] }

impl Mnemonics {
    pub fn new() -> Mnemonics {
        let text = ops::names();
        let mut ends: Vec[Word] = Vec::new();
        for _ in 0..ops::ADD { ends.push(-1); }
        for i in 0..text.len() { if text[i] == ' ' { ends.push(i); } }
        ends.push(text.len());
        Mnemonics { text: text, ends: ends }
    }

    pub fn of(self, op: Word) -> [Tryte] from self {
        self.text.as_str()[self.ends[op - 1] + 1..self.ends[op]]
    }
}

// Writes the lines of a finished function.
pub fn write_lines[W: Writer](body: Body, names: Names, mnemonics: Mnemonics, inout w: W) {
    for l in body.lines[..] { line(l, body.tables[..], names, mnemonics, inout w); }
}

fn line[W: Writer](l: Line, tables: [Word], names: Names, mnemonics: Mnemonics, inout w: W) {
    let v = l.v;
    match l.op {
        TEXT => return write(inout w, "{}\n", names.text(v[0])),
        LABEL => return write(inout w, "{}:\n", names.text(v[0])),
        RET => return w.write("        ret\n"),
        SYS => return w.write("        sys\n"),
        CALL | CALLNR => return write(inout w, "        call  {}\n", names.text(v[0])),
        JTAB => {
            w.write("        jalr  zero, 0(");
            register(v[0], inout w);
            write(inout w, ")\n{}:", names.text(v[1]));
            for i in 0..v[3] {
                w.write(if i % 8 == 0 { "\n        .word " } else { ", " });
                w.write(names.text(tables[v[2] + i]));
            }
            return w.write("\n");
        }
        _ => {}
    }
    let name = mnemonics.of(l.op);
    w.write("        ");
    w.write(name);
    w.write("     "[..(5 - name.len()).max(0)]);
    let form = ops::form(l.op);
    let mut k = 0;
    while k < 4 {
        let c = ops::letter(form, k);
        if c == 0 { break; }
        w.write(if k == 0 { " " } else { ", " });
        match c {
            'n' => write(inout w, "{}", v[k]),
            'l' | 's' => w.write(names.text(v[k])),
            'm' => {
                write(inout w, "{}(", v[k + 1]);
                register(v[k], inout w);
                w.write(")");
                k += 1;
            }
            'p' => {
                w.write("(");
                register(v[k], inout w);
                w.write(")");
            }
            _ => register(v[k], inout w),
        }
        k += 1;
    }
    w.write("\n");
}

fn register[W: Writer](r: Word, inout w: W) {
    if r == ZERO { return w.write("zero"); }
    let at = -3 * (r + 1);
    w.write(REGISTERS[at..at + if REGISTERS[at + 2] == 0 { 2 } else { 3 }]);
}
