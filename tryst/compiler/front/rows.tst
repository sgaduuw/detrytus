// Lists of any length, one after another, each known by a number. List 0
// is empty.

pub const EMPTY: Word = 0;

pub struct Rows[T] {
    all: Vec[T],
    ends: Vec[Word],        // by number: where it ends in `all`
}

impl[T: Copy] Rows[T] {
    pub fn new() -> Rows[T] {
        let mut ends: Vec[Word] = Vec::new();
        ends.push(0);
        Rows { all: Vec[T]::new(), ends: ends }
    }

    pub fn add(inout self, list: [T]) -> Word {
        if list.len() == 0 { return EMPTY; }
        self.all.append(list);
        self.ends.push(self.all.len());
        self.ends.len() - 1
    }

    pub fn row(self, n: Word) -> [T] from self {
        self.all[if n == 0 { 0 } else { self.ends[n - 1] }..self.ends[n]]
    }
}
