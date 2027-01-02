// A hash table from what its owner keeps in a list to the places there: an
// open one, about half full at most.

pub struct Index {
    hashes: Vec[Word],          // by place in the owner's list
    table: Vec[Word],           // a place, or -1
}

// A hash of `h` and one more word.
pub fn mix(h: Word, x: Word) -> Word { h.wrapping_mul(7368787).wrapping_add(x) }

impl Index {
    pub fn new() -> Index { Index { hashes: Vec::new(), table: Vec::new() } }

    // The place of the one with hash `h` that `same` says yes to, or -1.
    pub fn find[F: Fn(Word) -> bool](self, h: Word, same: F) -> Word {
        if self.table.is_empty() { return -1; }
        let mut at = self.start(h);
        loop {
            let n = self.table[at];
            if n < 0 || self.hashes[n] == h && same(n) { return n; }
            at = self.after(at);
        }
    }

    // For one that is not there, which its owner puts at the end.
    pub fn add(inout self, h: Word) {
        let n = self.hashes.len();
        self.hashes.push(h);
        if n * 2 >= self.table.len() { self.grow(self.table.len() * 3 + 11); }
        else { self.put(n); }
    }

    fn start(self, h: Word) -> Word {
        ((h.wrapping_mul(2912749145891) >> 9) % self.table.len()).abs()
    }

    fn after(self, at: Word) -> Word { if at + 1 == self.table.len() { 0 } else { at + 1 } }

    fn put(inout self, n: Word) {
        let mut at = self.start(self.hashes[n]);
        while self.table[at] >= 0 { at = self.after(at); }
        self.table[at] = n;
    }

    fn grow(inout self, size: Word) {
        self.table = Vec::new();
        for _ in 0..size { self.table.push(-1); }
        for n in 0..self.hashes.len() { self.put(n); }
    }
}
