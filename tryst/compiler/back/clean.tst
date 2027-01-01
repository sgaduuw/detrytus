// Values computed already are used again, and copies read through
// (`reuse` in alloc.rs); and what nothing reads goes (`dead_code`).

use flow::Flow;
use fold;
use line::bit;
use line::is_tracked;
use line::nones;
use line::zeros;
use line::Body;
use line::Line;
use line::A0;
use line::FIXED;
use line::TEMPS;
use ops;
use ops::LABEL;

// Until neither finds more: a fold can make a copy that is read through,
// and a value used again can make a register written once.
pub fn clean(inout body: Body) {
    reuse(inout body);
    while fold::fold(inout body) { reuse(inout body); }
}

// How many lines write each register.
pub fn writes(lines: [Line], regs: Word) -> Vec[Word] {
    let mut n = zeros(regs);
    for l in lines {
        let form = ops::form(l.op);
        for k in 0..3 {
            let c = ops::letter(form, k);
            if c == 0 { break; }
            if ops::writes(c) && l.v[k] >= 0 { n[l.v[k]] += 1; }
        }
    }
    n
}

// The lines that computed a value, hashed by how: the operation and what
// it was of. One still holds if nothing it names changed since.
struct Held {
    table: Vec[Word],           // a line, or -1
    changed: Vec[Word],         // by register, from A0 on: the last line that wrote it
    since: Word,                // none before this line holds
}

impl Held {
    // Where the line that computed what `l` does is, or would go.
    fn place(self, lines: [Line], l: Line) -> Word {
        let size = self.table.len();
        let h = ((l.v[1].wrapping_mul(9973).wrapping_add(l.v[2])).wrapping_mul(9973)
            .wrapping_add(l.v[3])).wrapping_mul(9973).wrapping_add(l.op);
        let mut at = ((h.wrapping_mul(2912749145891) >> 9) % size).abs();
        loop {
            let i = self.table[at];
            if i < 0 || same(lines[i], l) { return at; }
            at += 1;
            if at == size { at = 0; }
        }
    }

    // Whether what line `i` computed is still in its register.
    fn holds(self, i: Word, l: Line, form: Word) -> bool {
        if i < self.since || self.changed[l.v[0] - A0] > i { return false; }
        for k in 1..4 {
            if !ops::is_register(ops::letter(form, k)) { break; }
            if is_tracked(l.v[k]) && self.changed[l.v[k] - A0] > i { return false; }
        }
        true
    }
}

fn same(a: Line, b: Line) -> bool {
    a.op == b.op && a.v[1] == b.v[1] && a.v[2] == b.v[2] && a.v[3] == b.v[3]
}

// Whether `l` computes a value that depends only on what it names, and
// that it does not change itself.
fn is_value(l: Line, form: Word) -> bool {
    if !(ops::is_pure(l.op) || l.op >= ops::DIV && l.op <= ops::REMR) || l.op == ops::MV || l.op == ops::TINS || l.v[0] < 0 {
        return false;
    }
    for k in 1..4 {
        if !ops::is_register(ops::letter(form, k)) { break; }
        if l.v[k] == l.v[0] { return false; }
    }
    true
}

fn reuse(inout body: Body) {
    let regs = body.regs;
    let n = body.lines.len();
    let mut held = Held { table: nones(n * 2 + 1), changed: nones(regs + FIXED), since: 0 };
    for i in 0..n {
        let l = body.lines[i];
        let form = ops::form(l.op);
        let mut place = -1;
        if is_value(l, form) {
            place = held.place(body.lines[..], l);
            let before = held.table[place];
            if before >= 0 {
                let b = body.lines[before];
                if held.holds(before, b, form) {
                    body.lines[i] = Line { op: ops::MV, v: [l.v[0], b.v[0], 0, 0] };
                    place = -1;
                }
            }
        }
        // Control from elsewhere, or a call, ends what is held: kept over
        // a call a value would cost a saved register.
        if l.op == LABEL || l.op == ops::CALL {
            held.since = i + 1;
            continue;
        }
        if l.op == ops::SYS {
            for k in 0..6 { held.changed[k] = i; }
        }
        let mut temp = false;
        for k in 0..3 {
            let c = ops::letter(form, k);
            if c == 0 { break; }
            if ops::writes(c) && is_tracked(l.v[k]) {
                held.changed[l.v[k] - A0] = i;
                if l.v[k] < 0 && builtin::band(bit(l.v[k]), TEMPS) != 0 { temp = true; }
            }
        }
        if temp { held.since = i + 1; } else if place >= 0 { held.table[place] = i; }
    }
    read_through(inout body);
}

// Once `b = a` with both written once, b is a.
fn read_through(inout body: Body) {
    let count = writes(body.lines[..], body.regs);
    let mut alias = nones(body.regs);
    let mut any = false;
    for l in body.lines[..] {
        if l.op == ops::MV && l.v[0] >= 0 && l.v[1] >= 0 && count[l.v[0]] == 1 && count[l.v[1]] == 1 {
            alias[l.v[0]] = l.v[1];
            any = true;
        }
    }
    if !any { return; }
    for i in 0..body.lines.len() {
        let form = ops::form(body.lines[i].op);
        for k in 0..4 {
            let c = ops::letter(form, k);
            if c == 0 { break; }
            if !ops::is_register(c) || k == 0 && ops::writes(c) { continue; }
            let r = body.lines[i].v[k];
            if r >= 0 && alias[r] >= 0 { body.lines[i].v[k] = start(inout alias, r); }
        }
    }
}

// The start of the chain of copies that ends in `r`. Each on the way is
// pointed straight at it.
fn start(inout alias: Vec[Word], r: Word) -> Word {
    let mut start = r;
    while alias[start] >= 0 { start = alias[start]; }
    let mut at = r;
    while alias[at] >= 0 {
        let next = alias[at];
        alias[at] = start;
        at = next;
        if at == start { break; }
    }
    start
}

// Takes out what computes a value nothing reads, until there is none. A
// round goes back through each block, and what only a line it takes out
// reads is not read.
pub fn dead_code(inout body: Body, returns: Word, inout labels: Vec[Word]) {
    loop {
        let flow = Flow::new(body, returns, inout labels);
        // By register: the block, from 1, it was last seen live in.
        let mut live = zeros(body.regs);
        let mut dead = false;
        for b in 0..flow.count() {
            flow.each_live(b, fn(r) live[r] = b + 1);
            let mut i = flow.starts[b + 1];
            while i > flow.starts[b] {
                i -= 1;
                let l = body.lines[i];
                if ops::is_pure(l.op) && l.v[0] >= 0 && live[l.v[0]] != b + 1 {
                    body.lines[i].op = -1;
                    dead = true;
                    continue;
                }
                let form = ops::form(l.op);
                // All it writes, and then what it reads.
                for k in 0..3 {
                    let c = ops::letter(form, k);
                    if c == 0 { break; }
                    if ops::writes(c) && l.v[k] >= 0 { live[l.v[k]] = 0; }
                }
                for k in 0..4 {
                    let c = ops::letter(form, k);
                    if c == 0 { break; }
                    if ops::reads(c) && l.v[k] >= 0 { live[l.v[k]] = b + 1; }
                }
            }
        }
        if !dead { return; }
        body.lines.retain(fn(l) l.op >= 0);
    }
}
