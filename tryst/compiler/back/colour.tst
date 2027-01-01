// A colour for every register of the lowering's, or those to spill
// (`simplify` and `colour` in alloc.rs). A colour is a register of the
// machine's (line.tst).

use flow::Lists;
use graph::Graph;
use line::has;
use line::nones;
use line::zeros;
use line::Body;
use line::colour_bit;
use line::COLOURS;
use line::S8;
use line::SAVED;
use ops;

// Registers of which the first by `before` comes out first.
struct Heap { of: Vec[Word] }

impl Heap {
    fn push[F: Fn(Word, Word) -> bool](inout self, r: Word, before: F) {
        let mut i = self.of.len();
        self.of.push(r);
        while i > 0 {
            let up = (i - 1) / 2;
            if !before(r, self.of[up]) { break; }
            self.of[i] = self.of[up];
            i = up;
        }
        self.of[i] = r;
    }

    fn pop[F: Fn(Word, Word) -> bool](inout self, before: F) -> Option[Word] {
        let last = self.of.pop()?;
        if self.of.is_empty() { return Some(last); }
        let top = self.of[0];
        self.sink_to(0, last, before);
        Some(top)
    }

    // Puts `r` at `at`, or below it those that come before.
    fn sink_to[F: Fn(Word, Word) -> bool](inout self, at: Word, r: Word, before: F) {
        let n = self.of.len();
        let mut i = at;
        loop {
            let mut down = i * 2 + 1;
            if down >= n { break; }
            if down + 1 < n && before(self.of[down + 1], self.of[down]) { down += 1; }
            if !before(self.of[down], r) { break; }
            self.of[i] = self.of[down];
            i = down;
        }
        self.of[i] = r;
    }
}

// The order to take the registers out of the graph in: one with fewer
// beside it than colours, the first; or else the best to spill, the last
// of those. Colouring goes back through it.
fn simplify(g: Graph, made: Word) -> Vec[Word] {
    let n = g.cost.len();
    let mut degree = Vec::of(g.degree[..]);
    let mut low = Heap { of: Vec::new() };
    let mut high = Heap { of: Vec::new() };
    let mut worth = zeros(n);
    let mut gone = zeros(n);
    for r in 0..n {
        if g.cost[r] == 0 { continue; }
        if degree[r] < COLOURS {
            low.push(r, fn(a, b) a < b);
        } else {
            worth[r] = g.worth(r, degree[r], made);
            high.push(r, fn(a, b) worth[a] > worth[b] || worth[a] == worth[b] && a > b);
        }
    }
    let mut order: Vec[Word] = Vec::new();
    loop {
        let r = match low.pop(fn(a, b) a < b) {
            Some(r) => r,
            None => {
                let better = fn(a: Word, b: Word) worth[a] > worth[b] || worth[a] == worth[b] && a > b;
                let Some(r) = high.pop(better) else { return order; };
                if gone[r] != 0 || degree[r] < COLOURS { continue; }
                r
            }
        };
        // One whose worth fell since it went in goes back in its place.
        if degree[r] >= COLOURS {
            let now = g.worth(r, degree[r], made);
            if now != worth[r] {
                worth[r] = now;
                high.push(r, fn(a, b) worth[a] > worth[b] || worth[a] == worth[b] && a > b);
                continue;
            }
        }
        gone[r] = 1;
        let mut i = g.beside.first(r);
        while i >= 0 {
            let x = g.beside.at(i);
            i = g.beside.after(i);
            if gone[x] != 0 { continue; }
            degree[x] -= 1;
            if degree[x] == COLOURS - 1 { low.push(x, fn(a, b) a < b); }
        }
        order.push(r);
    }
}

pub enum Coloured {
    All(Vec[Word], Word),       // by register, and the saved ones given
    Spill(Vec[Word]),
}

// The colour of `r`, or -1.
fn place(r: Word, given: [Word]) -> Word {
    if r >= 0 { given[r] } else if r >= S8 { -1 - r } else { -1 }
}

pub fn colour(body: Body, returns: Word, made: Word, inout labels: Vec[Word]) -> Coloured {
    let g = Graph::new(body, returns, inout labels);
    let order = simplify(g, made);
    let mut given = nones(body.regs);
    // The copies and the instructions each register is in, in order.
    let mut moves = Lists::new(body.regs);
    let mut i = g.moves.len();
    while i > 0 {
        i -= 1;
        let v = body.lines[g.moves[i]].v;
        if v[0] >= 0 { moves.push(v[0], v[1]); }
        if v[1] >= 0 && v[1] != v[0] { moves.push(v[1], v[0]); }
    }
    let mut lines = Lists::new(body.regs);
    let mut i = body.lines.len();
    while i > 0 {
        i -= 1;
        let l = body.lines[i];
        if !pairs(l.op) { continue; }
        for k in 0..3 {
            let r = l.v[k];
            if k == 2 && l.op > ops::TLUT { break; }
            if r < 0 { continue; }
            if lines.first(r) < 0 || lines.at(lines.first(r)) != i { lines.push(r, i); }
        }
    }
    let mut spills: Vec[Word] = Vec::new();
    let mut saved: Word = 0;
    let mut o = order.len();
    while o > 0 {
        o -= 1;
        let r = order[o];
        let mut taken = g.fixed[r];
        let mut i = g.beside.first(r);
        while i >= 0 {
            let c = given[g.beside.at(i)];
            if c >= 0 { taken = builtin::bor(taken, colour_bit(c)); }
            i = g.beside.after(i);
        }
        let mut free = 0;
        while free < COLOURS && has(taken, free) { free += 1; }
        if free == COLOURS {
            let pick = if r >= made { other(g, r, made) } else { r };
            if !spills[..].any(fn(s) s == pick) { spills.push(pick); }
            continue;
        }
        let mut c = partner(moves, r, taken, given[..]);
        if c < 0 { c = operand(body, lines, r, taken, given[..]); }
        if c < 0 {
            c = free;
            // A saved register that is used already costs no more.
            if free >= SAVED {
                for s in free..COLOURS {
                    if !has(taken, s) && has(saved, s) {
                        c = s;
                        break;
                    }
                }
            }
        }
        if c >= SAVED { saved = builtin::bor(saved, colour_bit(c)); }
        given[r] = c;
    }
    if spills.is_empty() { Coloured::All(given, saved) } else { Coloured::Spill(spills) }
}

// The best to spill beside `r`, which the allocator made.
fn other(g: Graph, r: Word, made: Word) -> Word {
    let mut best = -1;
    let mut most = -1;
    let mut i = g.beside.first(r);
    while i >= 0 {
        let x = g.beside.at(i);
        i = g.beside.after(i);
        if x >= made { continue; }
        let worth = g.worth(x, g.degree[x], made);
        if worth > most || worth == most && x > best {
            best = x;
            most = worth;
        }
    }
    if best < 0 { r } else { best }
}

// The colour of a register `r` is copied from or to, if it is free.
fn partner(moves: Lists, r: Word, taken: Word, given: [Word]) -> Word {
    let mut i = moves.first(r);
    while i >= 0 {
        let c = place(moves.at(i), given);
        if c >= 0 && !has(taken, c) { return c; }
        i = moves.after(i);
    }
    -1
}

// The instructions with a compressed form when the result's register is
// the first operand's (isa.md 6.1).
fn pairs(op: Word) -> bool { op >= ops::ADD && op <= ops::CMPI && op != ops::MV }

// The colour of an operand of the instruction that writes `r`, or of the
// result of one that reads it.
fn operand(body: Body, lines: Lists, r: Word, taken: Word, given: [Word]) -> Word {
    let mut i = lines.first(r);
    while i >= 0 {
        let l = body.lines[lines.at(i)];
        i = lines.after(i);
        let swaps = ops::commutes(l.op);
        if l.v[0] == r {
            let c = place(l.v[1], given);
            if c >= 0 && !has(taken, c) { return c; }
            if swaps {
                let c = place(l.v[2], given);
                if c >= 0 && !has(taken, c) { return c; }
            }
        } else if l.v[1] == r || swaps && l.v[2] == r {
            let c = place(l.v[0], given);
            if c >= 0 && !has(taken, c) { return c; }
        }
    }
    -1
}
