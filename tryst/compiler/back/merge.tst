// Merges the two sides of a copy when they never hold different values
// at once, so that the copy goes (`coalesce` in alloc.rs). Two of the
// lowering's registers merge only when the merged one has fewer busy
// registers beside it than there are colours (Briggs), so that no merge
// forces a spill. One of them merges with the machine's whenever they do
// not interfere.

use flow::Lists;
use graph::Graph;
use graph::bits;
use line::bit;
use line::zeros;
use line::Body;
use line::COLOURS;
use ops;

// Each class of merged registers is known by one of them, its root. A
// register merged into another stays in the lists it was in, and is
// looked up there.
struct Classes {
    into: Vec[Word],        // by register: what it was merged into, or itself
    name: Vec[Word],        // by root: the register the class is to be
    beside: Lists,
    fixed: Vec[Word],
    degree: Vec[Word],
    busy: Vec[Word],        // by root: how many of the lowering's beside it are busy
    near: Vec[Word],        // by root: `mark` if it is beside `marked`
    marked: Word,           // a root, or -1
    mark: Word,
    met: Vec[Word],         // by root: the last walk that met it
    walk: Word,
    list: Word,             // the one walked, and the last place in it that stays
    last: Word,
}

enum Verdict {
    Never,                  // no later merge changes that
    Refused,                // a later merge may
    Take(Word, Word),       // the second into the first
}

impl Classes {
    fn new(sink g: Graph) -> Classes {
        let n = g.cost.len();
        let Graph { beside, fixed, degree, .. } = g;
        let mut into: Vec[Word] = Vec::new();
        let mut busy: Vec[Word] = Vec::new();
        for r in 0..n {
            into.push(r);
            let mut b = 0;
            let mut i = beside.first(r);
            while i >= 0 {
                if degree[beside.at(i)] >= COLOURS { b += 1; }
                i = beside.after(i);
            }
            busy.push(b);
        }
        Classes {
            name: Vec::of(into[..]), into: into, beside: beside, fixed: fixed, degree: degree, busy: busy,
            near: zeros(n), marked: -1, mark: 0, met: zeros(n), walk: 0, list: 0, last: -1,
        }
    }

    fn find(inout self, r: Word) -> Word {
        let mut root = r;
        while root >= 0 && self.into[root] != root { root = self.into[root]; }
        let mut at = r;
        while at != root {
            let next = self.into[at];
            self.into[at] = root;
            at = next;
        }
        root
    }

    // Begins a walk of what is beside `r`: the first place. One walk ends
    // before the next begins.
    fn start(inout self, r: Word) -> Word {
        self.walk += 1;
        self.list = r;
        self.last = -1;
        self.beside.first(r)
    }

    // The next root in the walk, each once, or -1 at the end. What was
    // merged into a register of the machine's or into one met before
    // leaves the list, so that no later walk passes it.
    fn next(inout self, inout i: Word) -> Word {
        while i >= 0 {
            let at = i;
            let u = self.find(self.beside.at(at));
            i = self.beside.after(at);
            if u >= 0 && self.met[u] != self.walk {
                self.met[u] = self.walk;
                self.last = at;
                return u;
            }
            self.beside.skip(self.list, self.last, i);
        }
        -1
    }

    fn is_busy(self, r: Word) -> bool { self.degree[r] >= COLOURS }

    // Marks what is beside `r`: kept while it is asked about the same one.
    fn mark_near(inout self, r: Word) {
        if self.marked == r { return; }
        self.marked = r;
        self.mark += 1;
        let mut i = self.start(r);
        loop {
            let u = self.next(inout i);
            if u < 0 { return; }
            self.near[u] = self.mark;
        }
    }

    fn by_size(self, a: Word, b: Word) -> (Word, Word) {
        if self.degree[a] >= self.degree[b] { (a, b) } else { (b, a) }
    }

    fn verdict(inout self, a: Word, b: Word) -> Verdict {
        let (a, b) = (self.find(a), self.find(b));
        if a == b || a < 0 && b < 0 { return Verdict::Never; }
        if a < 0 || b < 0 {
            let (keep, gone) = if a < 0 { (a, b) } else { (b, a) };
            return if builtin::band(self.fixed[gone], bit(keep)) != 0 { Verdict::Never } else { Verdict::Take(keep, gone) };
        }
        // The busy ones beside both, but for one beside each, which
        // counts once.
        let (large, small) = self.by_size(a, b);
        let mut busy = bits(builtin::bor(self.fixed[a], self.fixed[b])) + self.busy[a] + self.busy[b];
        if busy - self.busy[a].min(self.busy[b]) >= COLOURS { return Verdict::Refused; }
        let count = busy >= COLOURS;
        if count { self.mark_near(large); }
        let mut i = self.start(small);
        loop {
            let u = self.next(inout i);
            if u < 0 { break; }
            if u == large { return Verdict::Never; }
            if count && self.is_busy(u) && self.near[u] == self.mark { busy -= 1; }
        }
        if busy >= COLOURS { Verdict::Refused } else { Verdict::Take(a, b) }
    }

    fn merge(inout self, keep: Word, gone: Word) {
        if keep < 0 {
            let b = bit(keep);
            self.replace(keep, gone, fn(c, u) {
                let both = builtin::band(c.fixed[u], b) != 0;
                c.fixed[u] = builtin::bor(c.fixed[u], b);
                both
            });
            return;
        }
        let name = self.name[keep];
        let (large, small) = self.by_size(keep, gone);
        self.mark_near(large);
        let was = self.is_busy(large);
        let mut more = 0;
        self.replace(large, small, fn(c, u) {
            if c.near[u] == c.mark { return true; }
            c.near[u] = c.mark;
            more += 1;
            if c.is_busy(u) { c.busy[large] += 1; }
            if was { c.busy[u] += 1; }
            false
        });
        self.beside.join(large, small);
        self.name[large] = name;
        let had = bits(self.fixed[large]);
        self.fixed[large] = builtin::bor(self.fixed[large], self.fixed[small]);
        self.degree[large] += more + bits(self.fixed[large]) - had;
        if !was && self.is_busy(large) { self.tell(large, 1); }
    }

    // Takes `gone` out from beside each that it was beside, and puts
    // `keep` there: `f` does, and says whether it was there already. Such
    // a one has one fewer beside it, and may be busy no more.
    fn replace[F: FnMut(inout Classes, Word) -> bool](inout self, keep: Word, gone: Word, inout f: F) {
        let was = self.is_busy(gone);
        let mut fell: Vec[Word] = Vec::new();
        let mut i = self.start(gone);
        loop {
            let u = self.next(inout i);
            if u < 0 { break; }
            if was { self.busy[u] -= 1; }
            if f(inout self, u) {
                self.degree[u] -= 1;
                if self.degree[u] == COLOURS - 1 { fell.push(u); }
            }
        }
        self.into[gone] = keep;
        if self.marked == gone { self.marked = -1; }
        for u in fell[..] { self.tell(u, -1); }
    }

    // Tells those beside `r` that it is busy now, or no more.
    fn tell(inout self, r: Word, change: Word) {
        let mut i = self.start(r);
        loop {
            let u = self.next(inout i);
            if u < 0 { return; }
            self.busy[u] += change;
        }
    }
}

pub fn merge_copies(inout body: Body, returns: Word, inout labels: Vec[Word]) {
    let mut g = Graph::new(body, returns, inout labels);
    let moves = replace(inout g.moves, Vec::new());
    let n = moves.len();
    if n == 0 { return; }
    let mut m = Classes::new(g);
    // Each round takes the first copy that can be. One that never can
    // leaves the list, so a round looks again only at those refused and
    // those not yet looked at.
    let mut next: Vec[Word] = Vec::new();
    for i in 0..n { next.push(i + 1); }
    let mut head = 0;
    let mut merged = false;
    loop {
        let mut pick = false;
        let mut before = -1;
        let mut i = head;
        while i < n && !pick {
            let l = body.lines[moves[i]];
            match m.verdict(l.v[0], l.v[1]) {
                Verdict::Refused => before = i,
                v => {
                    if before < 0 { head = next[i]; } else { next[before] = next[i]; }
                    if let Verdict::Take(keep, gone) = v {
                        m.merge(keep, gone);
                        pick = true;
                    }
                }
            }
            i = next[i];
        }
        if !pick { break; }
        merged = true;
    }
    if merged {
        body.rename(fn(r) {
            let root = m.find(r);
            if root < 0 { root } else { m.name[root] }
        });
    }
}
