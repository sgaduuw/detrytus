// The interference graph: which registers are live where another is
// written, and the copies between registers (`graph` in alloc.rs).

use flow::Flow;
use flow::Lists;
use line::bit;
use line::is_tracked;
use line::nones;
use line::zeros;
use line::Body;
use ops;

pub struct Graph {
    // By register: the others of the lowering's beside it, each once.
    pub beside: Lists,
    // And those of the machine's, a set. The machine's have no entry.
    pub fixed: Vec[Word],
    // How many both come to.
    pub degree: Vec[Word],
    // What spilling it costs: a load before each line that reads it and a
    // store after each that writes it. 0 for one no line has.
    pub cost: Vec[Word],
    pub moves: Vec[Word],       // the lines that copy one to another
}

// The registers live at a line: a list, and where each is in it.
struct Live { list: Vec[Word], at: Vec[Word] }

impl Live {
    fn add(inout self, r: Word) {
        if self.at[r] < 0 {
            self.at[r] = self.list.len();
            self.list.push(r);
        }
    }

    fn remove(inout self, r: Word) {
        let i = self.at[r];
        if i < 0 { return; }
        self.at[r] = -1;
        if let Some(last) = self.list.pop() {
            if last != r {
                self.list[i] = last;
                self.at[last] = i;
            }
        }
    }

    fn clear(inout self) {
        for r in self.list[..] { self.at[r] = -1; }
        self.list.truncate(0);
    }
}

impl Graph {
    pub fn new(body: Body, returns: Word, inout labels: Vec[Word]) -> Graph {
        let flow = Flow::new(body, returns, inout labels);
        let regs = body.regs;
        let mut g = Graph {
            beside: Lists::new(regs), fixed: zeros(regs), degree: zeros(regs), cost: zeros(regs), moves: Vec::new(),
        };
        let mut live = Live { list: Vec::new(), at: nones(regs) };
        for b in 0..flow.count() {
            live.clear();
            flow.each_live(b, fn(r) live.add(r));
            let mut fixed = flow.fixed[b];
            let mut i = flow.starts[b + 1];
            while i > flow.starts[b] {
                i -= 1;
                g.line(body, i, inout live, inout fixed);
            }
        }
        for i in 0..body.lines.len() {
            let l = body.lines[i];
            if l.op == ops::MV && is_tracked(l.v[0]) && is_tracked(l.v[1]) { g.moves.push(i); }
        }
        g.count();
        g
    }

    // `live` and `fixed` are what is live after line `i`, and then what is
    // before it.
    fn line(inout self, body: Body, i: Word, inout live: Live, inout fixed: Word) {
        let l = body.lines[i];
        if !l.is_op() { return; }
        let form = ops::form(l.op);
        // A copy's source holds the same value.
        let source = if l.op == ops::MV { l.v[1] } else { NO_SOURCE };
        let all = l.writes_fixed();
        if all != 0 {
            for r in live.list[..] { self.fixed[r] = builtin::bor(self.fixed[r], all); }
            fixed = builtin::band(fixed, 8191 - all);
        }
        for k in 0..3 {
            let c = ops::letter(form, k);
            if c == 0 { break; }
            let d = l.v[k];
            if !ops::writes(c) || !is_tracked(d) { continue; }
            if d < 0 {
                for r in live.list[..] {
                    if r != source { self.fixed[r] = builtin::bor(self.fixed[r], bit(d)); }
                }
                continue;
            }
            let mut near = fixed;
            if source < 0 && is_tracked(source) { near = builtin::band(near, 8191 - bit(source)); }
            self.fixed[d] = builtin::bor(self.fixed[d], near);
            for r in live.list[..] {
                if r != d && r != source { self.join(d, r); }
            }
        }
        // A block operation's registers must differ (isa.md 7.14), though
        // two may hold the same value.
        if l.op >= ops::TMOVE && l.op <= ops::BSUM {
            for j in 0..3 {
                for k in 0..3 {
                    let (a, b) = (l.v[j], l.v[k]);
                    if a == b || a < 0 || !is_tracked(b) { continue; }
                    if b >= 0 { self.beside.push(a, b); } else { self.fixed[a] = builtin::bor(self.fixed[a], bit(b)); }
                }
            }
        }
        for k in 0..3 {
            let c = ops::letter(form, k);
            if c == 0 { break; }
            let d = l.v[k];
            if !ops::writes(c) || !is_tracked(d) { continue; }
            if d < 0 { fixed = builtin::band(fixed, 8191 - bit(d)); } else { live.remove(d); }
            if d >= 0 && !written_before(l.v, form, k) { self.cost[d] += 1; }
        }
        fixed = builtin::bor(fixed, l.reads_fixed());
        for k in 0..4 {
            let c = ops::letter(form, k);
            if c == 0 { break; }
            let u = l.v[k];
            if !ops::reads(c) || !is_tracked(u) { continue; }
            if u < 0 { fixed = builtin::bor(fixed, bit(u)); } else { live.add(u); }
            if u >= 0 && !read_before(l.v, form, k) { self.cost[u] += 1; }
        }
    }

    fn join(inout self, a: Word, b: Word) {
        self.beside.push(a, b);
        self.beside.push(b, a);
    }

    // Leaves each once in a list, and counts them.
    fn count(inout self) {
        let mut met = nones(self.cost.len());
        for r in 0..self.cost.len() {
            let n = self.beside.keep(r, fn(x) {
                if met[x] == r { return false; }
                met[x] = r;
                true
            });
            self.degree[r] = n + bits(self.fixed[r]);
        }
    }

    // How good a register is to spill while it has `degree` beside it: the
    // more it frees a colour for, and the fewer loads and stores it needs,
    // the better. One the allocator made, those from `made` on, is worth
    // nothing: spilling it would only make another like it.
    pub fn worth(self, r: Word, degree: Word, made: Word) -> Word {
        if r >= made { 0 } else { degree * 16777216 / self.cost[r].max(1) }
    }
}

const NO_SOURCE: Word = -99;        // no register

fn read_before(v: [Word; 4], form: Word, k: Word) -> bool {
    for j in 0..k { if v[j] == v[k] && ops::reads(ops::letter(form, j)) { return true; } }
    false
}

fn written_before(v: [Word; 4], form: Word, k: Word) -> bool {
    for j in 0..k { if v[j] == v[k] && ops::writes(ops::letter(form, j)) { return true; } }
    false
}

// How many are in a set.
pub fn bits(set: Word) -> Word {
    let mut n = 0;
    let mut s = set;
    while s != 0 {
        s = builtin::band(s, s - 1);
        n += 1;
    }
    n
}
