// Paths as numbers: each distinct one, `a::b::c`, is held once, as the
// path before its last name and that name.

use asm::names::Names;

pub const NO_PATH: Word = -1;       // before a path's first name

#[derive(Copy, Clone)]
struct Entry { before: Word, name: Word }

pub struct Paths {
    entries: Vec[Entry],
    table: Vec[Word],       // hashed: a number, or -1; about half full at most
}

impl Paths {
    pub fn new() -> Paths {
        let mut p = Paths { entries: Vec::new(), table: Vec::new() };
        p.grow(101);
        p
    }

    // The path `before` with `name` after it.
    pub fn id(inout self, before: Word, name: Word) -> Word {
        let at = self.place(before, name);
        if self.table[at] >= 0 { return self.table[at]; }
        let id = self.entries.len();
        self.table[at] = id;
        self.entries.push(Entry { before: before, name: name });
        if id * 2 > self.table.len() { self.grow(self.table.len() * 3 + 2); }
        id
    }

    pub fn before(self, id: Word) -> Word { self.entries[id].before }

    pub fn name(self, id: Word) -> Word { self.entries[id].name }

    // The number of a path, if it has one.
    pub fn find(self, before: Word, name: Word) -> Option[Word] {
        let id = self.table[self.place(before, name)];
        if id < 0 { None } else { Some(id) }
    }

    // How many names a path has.
    pub fn len(self, path: Word) -> Word {
        let mut n = 0;
        let mut at = path;
        while at != NO_PATH { n += 1; at = self.before(at); }
        n
    }

    // The path of its first `n` names.
    pub fn first(self, path: Word, n: Word) -> Word {
        let mut at = path;
        for _ in n..self.len(path) { at = self.before(at); }
        at
    }

    // As it is written.
    pub fn text(self, names: Names, path: Word) -> String {
        let mut parts: Vec[Word] = Vec::new();
        let mut at = path;
        while at != NO_PATH { parts.push(self.name(at)); at = self.before(at); }
        let mut out = String::new();
        while let Some(name) = parts.pop() {
            if !out.is_empty() { out.append("::"); }
            out.append(names.text(name));
        }
        out
    }

    fn place(self, before: Word, name: Word) -> Word {
        let size = self.table.len();
        let h = before.wrapping_mul(7368787).wrapping_add(name);
        let mut at = ((h.wrapping_mul(2912749145891) >> 9) % size).abs();
        loop {
            let id = self.table[at];
            if id < 0 { return at; }
            let e = self.entries[id];
            if e.before == before && e.name == name { return at; }
            at = if at + 1 == size { 0 } else { at + 1 };
        }
    }

    fn grow(inout self, size: Word) {
        self.table = Vec::new();
        for _ in 0..size { self.table.push(-1); }
        for id in 0..self.entries.len() {
            let at = self.place(self.before(id), self.name(id));
            self.table[at] = id;
        }
    }
}

#[test]
fn a_path_keeps_its_number_as_the_table_grows() {
    let mut p = Paths::new();
    let a = p.id(NO_PATH, 7);
    for i in 0..2000 {
        for _ in 0..2 { assert_eq(p.id(a, i), i + 1); }
    }
    assert(p.table.len() > 3000);
    assert_eq(p.id(NO_PATH, 7), a);
    assert_eq(p.id(a, 1234), 1235);
    assert_eq(p.before(1235), a);
    assert_eq(p.name(1235), 1234);
}
