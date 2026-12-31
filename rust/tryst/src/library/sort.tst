// The methods of a slice that move its elements or compare them
// (docs/tryst.md section 30), and the functions that exchange values.

// Stores `x` at `at` and gives what was there.
pub fn replace[T](inout at: T, sink x: T) -> T {
    // SAFETY: `at` holds a value again before anything can look.
    unsafe {
        let old = builtin::take(builtin::addr(at));
        builtin::put(builtin::addr_mut(at), x);
        old
    }
}

pub fn swap[T](inout a: T, inout b: T) {
    // SAFETY: as `replace`; two `inout` places are apart.
    unsafe {
        let x = builtin::take(builtin::addr(a));
        builtin::copy(builtin::addr_mut(a), builtin::addr(b), 1);
        builtin::put(builtin::addr_mut(b), x);
    }
}

impl[T] Option[T] {
    pub fn take(inout self) -> Option[T] { replace(inout self, None) }
}

impl[T: Eq] [T] {
    pub fn same(self, other: [T]) -> bool {
        if self.len() != other.len() { return false; }
        for i in 0..self.len() {
            if self[i] != other[i] { return false; }
        }
        true
    }

    pub fn starts_with(self, p: [T]) -> bool {
        self.len() >= p.len() && self[..p.len()].same(p)
    }

    pub fn ends_with(self, p: [T]) -> bool {
        self.len() >= p.len() && self[self.len() - p.len()..].same(p)
    }

    pub fn find(self, p: [T]) -> Option[Word] {
        // No rounds at all when `p` is the longer.
        for i in 0..self.len() - p.len() + 1 {
            if self[i..].starts_with(p) { return Some(i); }
        }
        None
    }
}

impl[T] [T] {
    pub fn swap(inout self, i: Word, j: Word) {
        // SAFETY: both are elements, and `i` may be `j`: then what is put
        // back is what was taken.
        unsafe {
            let a = builtin::addr_mut(self[i]);
            let b = builtin::addr_mut(self[j]);
            let x = builtin::take(a as *const T);
            builtin::copy(a, b as *const T, 1);
            builtin::put(b, x);
        }
    }

    pub fn reverse(inout self) {
        for i in 0..self.len() / 2 { self.swap(i, self.len() - 1 - i); }
    }

    // Merges runs of 1, 2, 4 and so on between the slice and a block as
    // large, so N elements take about N * log N comparisons. Each pass
    // moves every element once whatever `f` answers, so an `f` that
    // contradicts itself gives a bad order and loses nothing.
    pub fn sort_by[F: FnMut(T, T) -> Trit](inout self, inout f: F) {
        let n = self.len();
        if n < 2 { return; }
        // SAFETY: before and after each pass all `n` are at `source`, and
        // none is anywhere else.
        unsafe {
            let here = builtin::addr_mut(self[0]);
            let size = builtin::size(here as *const T);
            if size == 0 { return; }
            let room = heap_alloc(n * size);
            let mut source = here as Word;
            let mut to = room;
            let mut run = 1;
            while run < n {
                let mut at = 0;
                while at < n {
                    let mid = (at + run).min(n) * size;
                    let end = (at + 2 * run).min(n) * size;
                    sort_merge(
                        (source + at * size) as *const T, source + mid, source + end, to + at * size, inout f,
                    );
                    at += 2 * run;
                }
                swap(inout source, inout to);
                run *= 2;
            }
            if source == room { builtin::copy(here, room as *const T, n); }
            heap_free(room, n * size);
        }
    }
}

// Moves the runs at `[a, mid)` and `[mid, end)`, each in order, to `to`
// as one in order. The left run's goes first unless it is the greater,
// which keeps equal ones as they were.
fn sort_merge[T, F: FnMut(T, T) -> Trit](
    a: *const T, mid: Word, end: Word, to: Word, inout f: F,
) {
    // SAFETY: `sort_by` gives runs of values, and room for both at `to`.
    unsafe {
        let size = builtin::size(a);
        let mut left = a as Word;
        let mut right = mid;
        let mut to = to;
        while left < mid && right < end {
            if f(*(left as *const T), *(right as *const T)) == Trit::Pos {
                builtin::copy(to as *mut T, right as *const T, 1);
                right += size;
            } else {
                builtin::copy(to as *mut T, left as *const T, 1);
                left += size;
            }
            to += size;
        }
        builtin::copy(to as *mut T, left as *const T, (mid - left) / size);
        builtin::copy((to + mid - left) as *mut T, right as *const T, (end - right) / size);
    }
}
