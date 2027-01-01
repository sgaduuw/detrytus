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

// A register merged into another stays in the lists it was in, and is
// looked up there.
struct Merged {
    into: Vec[Word],        // by register: what it was merged into, or itself
    beside: Lists,
    fixed: Vec[Word],
    degree: Vec[Word],
    met: Vec[Word],         // by register: the last look that met it
    look: Word,
}

enum Verdict {
    Never,                  // no later merge changes that
    Refused,                // a later merge may
    Take(Word, Word),       // the second into the first
}

impl Merged {
    fn find(inout self, r: Word) -> Word {
        if r < 0 { return r; }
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

    fn verdict(inout self, a: Word, b: Word) -> Verdict {
        let (a, b) = (self.find(a), self.find(b));
        if a == b || a < 0 && b < 0 { return Verdict::Never; }
        let (keep, gone) = if a < 0 || b >= 0 { (a, b) } else { (b, a) };
        if keep < 0 {
            return if builtin::band(self.fixed[gone], bit(keep)) != 0 { Verdict::Never } else { Verdict::Take(keep, gone) };
        }
        // The busy ones beside both, one beside each counted once.
        let mut busy = bits(builtin::bor(self.fixed[keep], self.fixed[gone]));
        self.look += 1;
        for side in 0..2 {
            let (one, other) = if side == 0 { (keep, gone) } else { (gone, keep) };
            let mut i = self.beside.first(one);
            while i >= 0 {
                let u = self.find(self.beside.at(i));
                i = self.beside.after(i);
                if u < 0 || self.met[u] == self.look { continue; }
                if u == other { return Verdict::Never; }
                self.met[u] = self.look;
                if self.degree[u] >= COLOURS { busy += 1; }
            }
        }
        if busy >= COLOURS { Verdict::Refused } else { Verdict::Take(keep, gone) }
    }

    fn merge(inout self, keep: Word, gone: Word) {
        self.look += 1;
        if keep >= 0 {
            let mut i = self.beside.first(keep);
            while i >= 0 {
                let u = self.find(self.beside.at(i));
                if u >= 0 { self.met[u] = self.look; }
                i = self.beside.after(i);
            }
            self.look += 1;
        }
        // One beside both has one fewer beside it now.
        let look = self.look;
        let b = if keep < 0 { bit(keep) } else { 0 };
        let mut more = 0;
        let mut i = self.beside.first(gone);
        while i >= 0 {
            let u = self.find(self.beside.at(i));
            i = self.beside.after(i);
            if u < 0 || self.met[u] == look { continue; }
            let both = if keep < 0 { builtin::band(self.fixed[u], b) != 0 } else { self.met[u] == look - 1 };
            self.met[u] = look;
            if both { self.degree[u] -= 1; } else { more += 1; }
            if keep < 0 { self.fixed[u] = builtin::bor(self.fixed[u], b); }
        }
        self.into[gone] = keep;
        if keep >= 0 {
            self.beside.join(keep, gone);
            let had = bits(self.fixed[keep]);
            self.fixed[keep] = builtin::bor(self.fixed[keep], self.fixed[gone]);
            self.degree[keep] += more + bits(self.fixed[keep]) - had;
        }
    }
}

pub fn merge_copies(inout body: Body, returns: Word, inout labels: Vec[Word]) {
    let g = Graph::new(body, returns, inout labels);
    let n = g.moves.len();
    if n == 0 { return; }
    let mut into: Vec[Word] = Vec::new();
    for r in 0..body.regs { into.push(r); }
    let Graph { beside, fixed, degree, moves, .. } = g;
    let mut m = Merged { into: into, beside: beside, fixed: fixed, degree: degree, met: zeros(body.regs), look: 0 };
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
    if merged { body.rename(fn(r) m.find(r)); }
}
