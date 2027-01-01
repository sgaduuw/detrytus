// Names as numbers: each distinct one is held once, and known by the
// order it was first met in.

use text;

// Those the assembler looks for itself come first, in this order
// (`Names::new`).
pub const NONE: Word = 0;
pub const INCLUDE: Word = 1;
pub const STRING: Word = 2;
pub const ASCII: Word = 3;
pub const EQU: Word = 4;
pub const SET: Word = 5;
pub const GLOBAL: Word = 6;
pub const PART: Word = 7;
pub const ORG: Word = 8;
pub const ALIGN: Word = 9;
pub const BALIGN: Word = 10;
pub const SECTION: Word = 11;
pub const ASSERT: Word = 12;
pub const GP: Word = 13;
pub const NOGP: Word = 14;
pub const COMPRESS: Word = 15;
pub const NOCOMPRESS: Word = 16;
pub const TRYTE: Word = 17;
pub const ZERO: Word = 18;
pub const WORD: Word = 19;
pub const WORDS: Word = 20;
pub const FLOAT: Word = 21;
pub const DIRECTIVES: Word = 22;    // those before this
pub const HERE: Word = 22;
pub const DEFINED: Word = 23;
pub const TEXT: Word = 24;

pub struct Names {
    text: String,           // all of them, one after another
    ends: Vec[Word],        // by number: where it ends in `text`
    table: Vec[Word],       // hashed: a number, or -1; about half full at most
}

impl Names {
    pub fn new() -> Names {
        let mut n = Names { text: String::new(), ends: Vec::new(), table: Vec::new() };
        n.grow(1001);
        n.id("");
        n.all(".include .string .ascii .equ .set .global .part .org .align .balign .section");
        n.all(".assert .gp .nogp .compress .nocompress .tryte .zero .word .words .float");
        n.all(". defined text");
        n
    }

    // Meets each word of `list`.
    pub fn all(inout self, list: [Tryte]) {
        let mut at = 0;
        while at < list.len() { self.id(text::word(list, inout at)); }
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
        // More than two ASCII characters differ by, or short names meet.
        for c in s { h = h.wrapping_mul(9973).wrapping_add(c as Word); }
        let size = self.table.len();
        // Its high trits: those of names that differ in the last character
        // are far apart, and fill no run of places.
        let mut at = ((h.wrapping_mul(2912749145891) >> 9) % size).abs();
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
    assert_eq(n.id(".float"), FLOAT);
    assert_eq(n.id("."), HERE);
    assert_eq(n.id("text"), TEXT);
    let first = n.len();
    let size = n.table.len();
    for i in 0..2000 { assert_eq(n.id(format("name{}", i)[..]), first + i); }
    assert(n.table.len() > size * 3);
    for i in 0..2000 { assert_eq(n.find(format("name{}", i)[..]), first + i); }
    assert(n.text(first + 1234).same("name1234"));
    assert_eq(n.find("name"), -1);
    assert_eq(n.find(""), NONE);
}
