// A function's blocks, and which registers are live at the end of each
// (`Flow` in alloc.rs).

use line::each_target;
use line::nones;
use line::zeros;
use line::Body;
use line::bit;
use line::is_tracked;
use line::CLOBBERED;
use ops;
use ops::LABEL;

// Lists of numbers, each list begun at an index and each number put
// first in its own.
pub struct Lists { head: Vec[Word], next: Vec[Word], of: Vec[Word] }

impl Lists {
    pub fn new(n: Word) -> Lists { Lists { head: nones(n), next: Vec::new(), of: Vec::new() } }

    pub fn push(inout self, list: Word, x: Word) {
        self.next.push(self.head[list]);
        self.head[list] = self.of.len();
        self.of.push(x);
    }

    // Takes out those `f` does not hold for, and gives how many are left.
    pub fn keep[F: FnMut(Word) -> bool](inout self, list: Word, inout f: F) -> Word {
        let mut n = 0;
        let mut last = -1;
        let mut i = self.head[list];
        while i >= 0 {
            let next = self.next[i];
            if f(self.of[i]) {
                n += 1;
                last = i;
            } else {
                self.skip(list, last, next);
            }
            i = next;
        }
        n
    }

    // Makes `i` the place after `last`, or the first if that is -1.
    pub fn skip(inout self, list: Word, last: Word, i: Word) {
        if last < 0 { self.head[list] = i; } else { self.next[last] = i; }
    }

    // Puts all of list `b` before those of `a`.
    pub fn join(inout self, a: Word, b: Word) {
        let mut last = self.head[b];
        if last < 0 { return; }
        while self.next[last] >= 0 { last = self.next[last]; }
        self.next[last] = self.head[a];
        self.head[a] = self.head[b];
        self.head[b] = -1;
    }

    // The first of a list, or -1, and the one after: places for `at`.
    pub fn first(self, list: Word) -> Word { self.head[list] }

    pub fn after(self, i: Word) -> Word { self.next[i] }

    pub fn at(self, i: Word) -> Word { self.of[i] }
}

pub struct Flow {
    pub starts: Vec[Word],      // each block's first line, and the end
    succ_at: Vec[Word],         // where a block's are in `succs`, and the end
    succs: Vec[Word],           // the blocks it may go to, count() for the end
    live: Lists,                // by block: those the lowering made
    pub fixed: Vec[Word],       // by block: the machine's, a set
}

impl Flow {
    // `labels` is -1 by name, before and after.
    pub fn new(body: Body, returns: Word, inout labels: Vec[Word]) -> Flow {
        let mut f = Flow::blocks(body, inout labels);
        f.run(body, returns);
        f
    }

    // The blocks alone, with nothing live.
    pub fn blocks(body: Body, inout labels: Vec[Word]) -> Flow {
        let n = body.lines.len();
        let mut starts: Vec[Word] = Vec::new();
        starts.push(0);
        for i in 0..n {
            let op = body.lines[i].op;
            if op == LABEL {
                if i > starts[starts.len() - 1] { starts.push(i); }
                labels[body.lines[i].v[0]] = starts.len() - 1;
            } else if ops::ends(op) && i + 1 < n {
                starts.push(i + 1);
            }
        }
        let count = starts.len();
        starts.push(n);
        let mut succ_at: Vec[Word] = Vec::new();
        let mut succs: Vec[Word] = Vec::new();
        for b in 0..count {
            succ_at.push(succs.len());
            let mut i = starts[b + 1] - 1;
            while i >= starts[b] && !body.lines[i].is_op() { i -= 1; }
            let mut falls = true;
            if i >= starts[b] {
                let l = body.lines[i];
                each_target(l, body.tables[..], fn(t) {
                    succs.push(if labels[t] < 0 { count } else { labels[t] });
                });
                falls = ops::falls(l.op);
            }
            if falls { succs.push(b + 1); }
        }
        succ_at.push(succs.len());
        for l in body.lines[..] {
            if l.op == LABEL { labels[l.v[0]] = -1; }
        }
        Flow { starts: starts, succ_at: succ_at, succs: succs, live: Lists::new(count), fixed: zeros(count) }
    }

    pub fn count(self) -> Word { self.starts.len() - 1 }

    pub fn succs(self, b: Word) -> [Word] from self { self.succs[self.succ_at[b]..self.succ_at[b + 1]] }

    pub fn each_live[F: FnMut(Word)](self, b: Word, inout f: F) {
        let mut i = self.live.first(b);
        while i >= 0 {
            f(self.live.at(i));
            i = self.live.after(i);
        }
    }

    fn run(inout self, body: Body, returns: Word) {
        let count = self.count();
        // By register: the blocks that read it before they write it, and
        // those that write it.
        let mut reads = Lists::new(body.regs);
        let mut writes = Lists::new(body.regs);
        let mut read = nones(body.regs);
        let mut written = nones(body.regs);
        let mut fixed_reads = zeros(count);
        let mut fixed_writes = zeros(count);
        let mut waiting: Vec[Word] = Vec::new();        // the registers in `reads`
        for b in 0..count {
            let mut r: Word = 0;
            let mut w: Word = 0;
            for i in self.starts[b]..self.starts[b + 1] {
                let l = body.lines[i];
                let form = ops::form(l.op);
                for k in 0..4 {
                    let c = ops::letter(form, k);
                    if c == 0 { break; }
                    if !ops::reads(c) { continue; }
                    let x = l.v[k];
                    if x < 0 {
                        if is_tracked(x) && builtin::band(w, bit(x)) == 0 { r = builtin::bor(r, bit(x)); }
                    } else if written[x] != b && read[x] != b {
                        read[x] = b;
                        if reads.first(x) < 0 { waiting.push(x); }
                        reads.push(x, b);
                    }
                }
                if l.op >= ops::CALL {
                    r = builtin::bor(r, builtin::band(l.reads_fixed(), CLOBBERED - w));
                    w = builtin::bor(w, l.writes_fixed());
                }
                for k in 0..3 {
                    let c = ops::letter(form, k);
                    if c == 0 { break; }
                    if !ops::writes(c) { continue; }
                    let x = l.v[k];
                    if x < 0 {
                        if is_tracked(x) { w = builtin::bor(w, bit(x)); }
                    } else if written[x] != b {
                        written[x] = b;
                        writes.push(x, b);
                    }
                }
            }
            fixed_reads[b] = r;
            fixed_writes[b] = w;
        }
        self.run_fixed(fixed_reads[..], fixed_writes[..], returns);
        // Each register back from where it is read to where it is written.
        let mut preds = Lists::new(count + 1);
        for b in 0..count {
            for s in self.succs(b) { preds.push(s, b); }
        }
        let mut stops = nones(count);       // by block: the register last found written there
        let mut ends = nones(count);        // and last found live at its end
        let mut todo: Vec[Word] = Vec::new();
        for r in waiting[..] {
            let mut i = writes.first(r);
            while i >= 0 {
                stops[writes.at(i)] = r;
                i = writes.after(i);
            }
            let mut i = reads.first(r);
            while i >= 0 {
                todo.push(reads.at(i));
                i = reads.after(i);
            }
            while let Some(b) = todo.pop() {
                let mut i = preds.first(b);
                while i >= 0 {
                    let p = preds.at(i);
                    if ends[p] != r {
                        ends[p] = r;
                        self.live.push(p, r);
                        if stops[p] != r { todo.push(p); }
                    }
                    i = preds.after(i);
                }
            }
        }
    }

    fn run_fixed(inout self, reads: [Word], writes: [Word], returns: Word) {
        let count = self.count();
        let mut starts = zeros(count + 1);      // what is live where a block begins
        starts[count] = returns;
        let mut changed = true;
        while changed {
            changed = false;
            let mut b = count;
            while b > 0 {
                b -= 1;
                let mut out: Word = 0;
                for s in self.succs(b) { out = builtin::bor(out, starts[s]); }
                self.fixed[b] = out;
                let live = builtin::bor(reads[b], builtin::band(out, CLOBBERED - writes[b]));
                if live != starts[b] {
                    starts[b] = live;
                    changed = true;
                }
            }
        }
    }
}
