// A function's body from text, as the Rust lowering writes it, and the
// order its registers were made in.

use asm::names::Names;
use asm::text;
use back::line::Body;
use back::line::Line;
use back::line::REGISTERS;
use back::line::ZERO;
use back::ops;
use back::show::Mnemonics;

pub struct Reader { ops: OrdMap[String, Word] }

impl Reader {
    pub fn new(mnemonics: Mnemonics) -> Reader {
        let mut ops: OrdMap[String, Word] = OrdMap::new();
        for op in ops::ADD..ops::COUNT { ops.insert(String::of(mnemonics.of(op)), op); }
        Reader { ops: ops }
    }

    // The next `n` lines of `s`, from `at` on.
    pub fn body(self, s: [Tryte], inout at: Word, n: Word, inout names: Names) -> Body {
        let mut body = Body::new();
        let mut made: OrdMap[Word, Word] = OrdMap::new();
        for _ in 0..n {
            let end = text::run(s, at, fn(c) c != '\n');
            let l = s[at..end];
            at = end + 1;
            let start = text::skip(l, 0);
            if start == l.len() || l[start] == '#' {
                body.push(ops::TEXT, names.id(l), 0, 0);
            } else if start == 0 {
                body.push(ops::LABEL, names.id(l[..l.len() - 1]), 0, 0);
            } else {
                self.line(l[start..], inout body, inout made, inout names);
            }
        }
        // %99999998 is made before %99999997.
        let last = made.len() - 1;
        let mut place: OrdMap[Word, Word] = OrdMap::new();
        for i in 0..made.len() { place.insert(made.values()[i], last - i); }
        body.regs = made.len();
        body.rename(fn(r) place.values()[r]);
        body
    }

    fn line(self, l: [Tryte], inout body: Body, inout made: OrdMap[Word, Word], inout names: Names) {
        let end = text::run(l, 0, fn(c) c != ' ');
        let Some(i) = self.ops.find_text(l[..end]) else { panic("an unknown instruction"); };
        let op = self.ops.values()[i];
        let mut v: [Word; 4] = [0; 4];
        let form = ops::form(op);
        let mut k = 0;
        let mut at = end;
        while at < l.len() {
            at = text::skip(l, at);
            let stop = text::run(l, at, fn(c) c != ',');
            let arg = l[at..stop];
            at = stop + 1;
            if op == ops::JTAB {
                if k == 0 {
                    v[0] = register(arg, inout made);
                } else if k == 1 {
                    v[1] = names.id(arg);
                    v[2] = body.tables.len();
                } else {
                    body.tables.push(names.id(arg));
                    v[3] += 1;
                }
                k += 1;
                continue;
            }
            match ops::letter(form, k) {
                0 if op >= ops::CALL => v[k] = if k == 0 && op != ops::SYS { names.id(arg) } else { number(arg) },
                0 => panic("too many operands"),
                'n' => v[k] = number(arg),
                'l' | 's' => v[k] = names.id(arg),
                'p' => v[k] = register(arg[1..arg.len() - 1], inout made),
                'm' => {
                    let open = text::run(arg, 0, fn(c) c != '(');
                    v[k] = register(arg[open + 1..arg.len() - 1], inout made);
                    k += 1;
                    v[k] = number(arg[..open]);
                }
                _ => v[k] = register(arg, inout made),
            }
            k += 1;
        }
        body.lines.push(Line { op: op, v: v });
    }
}

fn number(s: [Tryte]) -> Word {
    match parse_word(s) {
        Some(n) => n,
        None => panic("not a number"),
    }
}

// One the lowering made is its place among those met so far.
fn register(s: [Tryte], inout made: OrdMap[Word, Word]) -> Word {
    if s[0] == '%' {
        let next = made.len();
        let i = made.slot(number(s[1..]), next);
        return made.values()[i];
    }
    if s.same("zero") { return ZERO; }
    for r in 0..REGISTERS.len() / 3 {
        let name = REGISTERS[r * 3..r * 3 + if REGISTERS[r * 3 + 2] == 0 { 2 } else { 3 }];
        if name.same(s) { return -1 - r; }
    }
    panic("not a register")
}
