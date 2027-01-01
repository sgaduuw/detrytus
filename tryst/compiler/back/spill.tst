// Registers the allocator makes: for a value kept in the frame (`spill`
// in alloc.rs), and for an immediate out of reach (`legalise`).

use fold::fits;
use line::nones;
use line::zeros;
use line::Body;
use line::Line;
use line::S0;
use ops;

const FAR: Word = 0;
const SPILL: Word = 1;

// Those made so far, which come after the lowering's. The Rust takes
// registers in the order of their names, %far1, %far10, %far2 and then
// %spill3, so these are kept in that order.
pub struct Made { pub base: Word, keys: Vec[Word], last: Word }

// Where name `n` of a kind comes: its digits from the left, in base 11
// so that none comes before 0.
fn key(kind: Word, n: Word) -> Word {
    let mut ten = 1;
    while ten * 10 <= n { ten *= 10; }
    let mut k = kind;
    let mut ten = ten;
    for _ in 0..9 {
        k *= 11;
        if ten > 0 { k += n / ten % 10 + 1; }
        ten = ten / 10;
    }
    k
}

impl Made {
    pub fn new(base: Word) -> Made { Made { base: base, keys: Vec::new(), last: 0 } }

    fn one(inout self, kind: Word, n: Word) -> Word {
        self.keys.push(key(kind, n));
        self.base + self.keys.len() - 1
    }

    fn far(inout self) -> Word {
        self.last += 1;
        self.one(FAR, self.last)
    }

    // Numbers them in order again.
    fn settle(inout self, inout body: Body) {
        let n = self.keys.len();
        let mut order: Vec[Word] = Vec::new();
        for i in 0..n { order.push(i); }
        order[..].sort_by(fn(a, b) self.keys[a] <=> self.keys[b]);
        let mut place = zeros(n);
        let mut keys: Vec[Word] = Vec::new();
        for i in 0..n {
            place[order[i]] = i;
            keys.push(self.keys[order[i]]);
        }
        self.keys = keys;
        let base = self.base;
        body.rename(fn(r) if r >= base { base + place[r - base] } else { r });
        body.regs = base + n;
    }
}

fn is_far(l: Line) -> bool { (l.op == ops::ADDI || l.op >= ops::LW && l.op <= ops::ST) && !fits(l.v[2]) }

// Builds in a register each offset and immediate past what an
// instruction holds. Folding keeps them apart, since it makes only those
// that fit.
pub fn legalise(inout body: Body, inout made: Made) {
    if !body.lines[..].any(is_far) { return; }
    let old = replace(inout body.lines, Vec::new());
    for l in old[..] {
        if !is_far(l) {
            body.lines.push(l);
            continue;
        }
        let x = made.far();
        if l.op == ops::ADDI {
            body.push(ops::LI, x, l.v[2], 0);
            body.push(ops::ADD, l.v[0], l.v[1], x);
        } else {
            let y = made.far();
            body.push(ops::LI, x, l.v[2], 0);
            body.push(ops::ADD, y, l.v[1], x);
            body.push(l.op, l.v[0], y, 0);
        }
    }
    made.settle(inout body);
}

// Keeps each of `spills` in the frame, the first at `off` from s0 and
// each a word below the one before: loaded before each line that reads
// it and stored after each that writes it, through a new register.
pub fn spill(inout body: Body, spills: [Word], off: Word, inout made: Made) {
    let mut at = nones(body.regs);          // by register: where it is in `spills`
    for s in 0..spills.len() { at[spills[s]] = s; }
    // The new registers are numbered by what they are for, and then by
    // line: first how many each needs.
    let mut next = zeros(spills.len());
    for l in body.lines[..] {
        let found = Found::of(l, at[..]);
        for k in 0..found.n { next[found.s[k]] += 1; }
    }
    for s in 0..spills.len() {
        let n = next[s];
        next[s] = made.last + 1;
        made.last += n;
    }
    let old = replace(inout body.lines, Vec::new());
    for l in old[..] {
        let found = Found::of(l, at[..]);
        if found.n == 0 {
            body.lines.push(l);
            continue;
        }
        let mut l = l;
        let form = ops::form(l.op);
        let mut regs: [Word; 4] = [-1; 4];          // the new one of each that is written
        for k in 0..found.n {
            let s = found.s[k];
            let t = made.one(SPILL, next[s]);
            next[s] += 1;
            let mut read = false;
            for j in 0..4 {
                let c = ops::letter(form, j);
                if c == 0 { break; }
                if !ops::is_register(c) || l.v[j] != spills[s] { continue; }
                if ops::reads(c) { read = true; }
                if ops::writes(c) { regs[k] = t; }
                l.v[j] = t;
            }
            if read { body.push(ops::LW, t, S0, off - 3 * s); }
        }
        body.lines.push(l);
        let mut k = found.n;
        while k > 0 {
            k -= 1;
            if regs[k] >= 0 { body.push(ops::SW, regs[k], S0, off - 3 * found.s[k]); }
        }
    }
    made.settle(inout body);
}

// The places in `spills` of the registers a line names, lowest first.
struct Found { s: [Word; 4], n: Word }

impl Found {
    fn of(l: Line, at: [Word]) -> Found {
        let mut f = Found { s: [0; 4], n: 0 };
        let form = ops::form(l.op);
        for k in 0..4 {
            let c = ops::letter(form, k);
            if c == 0 { break; }
            if !ops::is_register(c) || l.v[k] < 0 || at[l.v[k]] < 0 { continue; }
            let s = at[l.v[k]];
            if f.s[..f.n].any(fn(x) x == s) { continue; }
            let mut i = f.n;
            while i > 0 && f.s[i - 1] > s {
                f.s[i] = f.s[i - 1];
                i -= 1;
            }
            f.s[i] = s;
            f.n += 1;
        }
        f
    }
}
