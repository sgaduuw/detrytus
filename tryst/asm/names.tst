// Names as numbers: each distinct one is held once, and known by the
// order it was first met in.

use text;

// Those the assembler looks for itself come first, in this order
// (`Names::new`).
pub const NONE: Word = 0;
pub const INCLUDE: Word = 1;
pub const STRING: Word = 2;
pub const ASCII: Word = 3;

pub struct Names {
    text: String,           // all of them, one after another
    ends: Vec[Word],        // by number: where it ends in `text`
    table: Vec[Word],       // hashed: a number, or -1; about half full at most
}

impl Names {
    pub fn new() -> Names {
        let mut n = Names { text: String::new(), ends: Vec::new(), table: Vec::new() };
        n.grow(1001);
        let known = " .include .string .ascii";
        let mut at = 0;
        while at <= known.len() {
            let end = text::word_end(known, at);
            n.id(known[at..end]);
            at = end + 1;
        }
        n
    }

    pub fn len(self) -> Word { self.ends.len() }

    pub fn text(self, id: Word) -> [Tryte] from self {
        self.text.as_str()[if id == 0 { 0 } else { self.ends[id - 1] }..self.ends[id]]
    }

    // The number of `s`, a new one if it was not met before.
    pub fn id(inout self, s: [Tryte]) -> Word {
        let at = self.place(s);
        if self.table[at] >= 0 { return self.table[at]; }
        let id = self.len();
        self.table[at] = id;
        self.text.append(s);
        self.ends.push(self.text.len());
        // Never a multiple of 3: the hash's low trits are the last
        // characters alone.
        if id * 2 > self.table.len() { self.grow(self.table.len() * 3 + 2); }
        id
    }

    // The number of `s`, or -1.
    pub fn find(self, s: [Tryte]) -> Word { self.table[self.place(s)] }

    // Where `s` is in the table, or the free place it would go in.
    fn place(self, s: [Tryte]) -> Word {
        let mut h = 0;
        for c in s { h = h.wrapping_mul(29).wrapping_add(c as Word); }
        let size = self.table.len();
        let mut at = (h % size).abs();
        while self.table[at] >= 0 && !self.text(self.table[at]).same(s) {
            at = if at + 1 == size { 0 } else { at + 1 };
        }
        at
    }

    fn grow(inout self, size: Word) {
        self.table = Vec::new();
        for _ in 0..size { self.table.push(-1); }
        for id in 0..self.len() {
            let at = self.place(self.text(id));
            self.table[at] = id;
        }
    }
}

#[test]
fn a_name_keeps_its_number_as_the_table_grows() {
    let mut n = Names::new();
    assert_eq(n.id(".include"), INCLUDE);
    assert_eq(n.id(".string"), STRING);
    assert_eq(n.id(".ascii"), ASCII);
    let first = n.len();
    let size = n.table.len();
    for i in 0..2000 { assert_eq(n.id(format("name{}", i)[..]), first + i); }
    assert(n.table.len() > size * 3);
    for i in 0..2000 { assert_eq(n.find(format("name{}", i)[..]), first + i); }
    assert(n.text(first + 1234).same("name1234"));
    assert_eq(n.find("name"), -1);
    assert_eq(n.find(""), NONE);
}
