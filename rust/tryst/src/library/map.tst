// `OrdMap`, values found by a key and kept in the order of the keys, and
// `Key`, what says that order (docs/tryst.md section 30).
//
// The keys and the values are a `Vec` each: a search reads keys only, so
// they lie close together, and each is seen whole as a slice. Value `i`
// is key `i`'s, and the keys ascend with none twice: `keys` gives them to
// look at only, since one changed in place could break that. A `Key`
// whose answers contradict each other gives a map that finds the wrong
// key or none, and no worse: every index is checked.

pub trait Key {
    fn order(self, other: Self) -> Trit;
}

impl Key for Word {
    fn order(self, other: Word) -> Trit { self <=> other }
}

impl Key for Tryte {
    fn order(self, other: Tryte) -> Trit { self <=> other }
}

impl Key for String {
    fn order(self, other: String) -> Trit { compare_text(self[..], other[..]) }
}

impl[A: Key, B: Key] Key for (A, B) {
    fn order(self, other: (A, B)) -> Trit {
        match self.0.order(other.0) {
            Trit::Zero => self.1.order(other.1),
            t => t,
        }
    }
}

pub struct OrdMap[K, V] {
    keys: Vec[K],
    values: Vec[V],
}

impl[K: Key, V] OrdMap[K, V] {
    pub fn new() -> OrdMap[K, V] {
        OrdMap { keys: Vec::new(), values: Vec::new() }
    }

    pub fn len(self) -> Word { self.keys.len() }

    pub fn is_empty(self) -> bool { self.keys.is_empty() }

    pub fn keys(self) -> [K] from self { self.keys[..] }

    pub fn values(self) -> [V] from self { self.values[..] }

    pub fn values_mut(inout self) -> [V] from self { self.values[..] }

    // The index of the key `f` gives `Zero` for, or where one would go:
    // `f` says where a key lies from the one looked for, as
    // `key.order(k)` does.
    pub fn search[F: FnMut(K) -> Trit](self, inout f: F) -> Result[Word, Word] {
        let mut start = 0;
        let mut end = self.keys.len();
        while start < end {
            let mid = (start + end) / 2;
            match f(self.keys[mid]) {
                Trit::Neg => start = mid + 1,
                Trit::Zero => return Ok(mid),
                Trit::Pos => end = mid,
            }
        }
        Err(start)
    }

    pub fn find(self, k: K) -> Option[Word] {
        match self.search(fn(x) x.order(k)) {
            Ok(i) => Some(i),
            Err(_) => None,
        }
    }

    pub fn insert(inout self, sink k: K, sink v: V) -> Option[V] {
        match self.search(fn(x) x.order(k)) {
            Ok(i) => Some(replace(inout self.values[i], v)),
            Err(i) => {
                self.put(i, k, v);
                None
            }
        }
    }

    pub fn slot(inout self, sink k: K, sink v: V) -> Word {
        match self.search(fn(x) x.order(k)) {
            Ok(i) => i,
            Err(i) => {
                self.put(i, k, v);
                i
            }
        }
    }

    pub fn remove(inout self, k: K) -> Option[V] {
        let i = self.find(k)?;
        self.keys.remove(i);
        Some(self.values.remove(i))
    }

    fn put(inout self, i: Word, sink k: K, sink v: V) {
        self.keys.insert(i, k);
        self.values.insert(i, v);
    }
}

impl[V] OrdMap[String, V] {
    pub fn find_text(self, k: [Tryte]) -> Option[Word] {
        match self.search(fn(x) compare_text(x[..], k)) {
            Ok(i) => Some(i),
            Err(_) => None,
        }
    }
}
