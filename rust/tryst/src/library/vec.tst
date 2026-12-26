// `Vec`, a row of values that grows (docs/tryst.md section 30). The
// compiler knows it by this item: `v[i]`, `v[a..b]` and `v[..]` are
// places in it, checked against `len` and read from `at`.
//
// The first `len` values at `at` are there, and nothing else is: a
// function that takes one out shortens `len` or puts another in its
// place before anything can look. `cap` is how many there is memory for,
// which `heap_free` is told. Values of no size need none: their `cap`
// stays 0.

pub struct Vec[T] {
    at: *mut T,
    cap: Word,
    len: Word,
}

impl[T] Vec[T] {
    pub fn new() -> Vec[T] {
        Vec { at: 0 as *mut T, cap: 0, len: 0 }
    }

    pub fn len(self) -> Word { self.len }

    pub fn is_empty(self) -> bool { self.len == 0 }

    // How many it has memory for, those it holds among them: values of no
    // size need none, so more of those than there can be.
    pub fn capacity(self) -> Word { if self.size() == 0 { HEAP_MOST } else { self.cap } }

    // Makes memory for `n` more values, as many `push`es or an `append` of
    // them will want, or gives false and changes nothing if there is not
    // enough. It asks for what those would, twice what there was at least,
    // so that N pushes copy N values and not N * N.
    pub fn try_reserve(inout self, n: Word) -> bool {
        let size = self.size();
        if size == 0 || self.cap - self.len >= n { return true; }
        // Before the sums, so that they stay in a Word.
        if n > HEAP_MOST { return false; }
        let cap = (self.len + n).max(self.cap * 2).max(4);
        if cap > HEAP_MOST / size { return false; }
        let at = if self.cap == 0 {
            heap_try_alloc(cap * size)
        } else {
            heap_grow(self.at as Word, self.cap * size, cap * size)
        };
        if at == 0 { return false; }
        self.at = at as *mut T;
        self.cap = cap;
        true
    }

    pub fn push(inout self, sink x: T) {
        self.room(1);
        // SAFETY: `room` made it, and nothing is there.
        unsafe { builtin::put(self.slot(self.len), x); }
        self.len += 1;
    }

    pub fn pop(inout self) -> Option[T] {
        if self.len == 0 { return None; }
        self.len -= 1;
        // SAFETY: it was the last, and `len` leaves it out now.
        Some(unsafe { builtin::take(self.slot(self.len) as *const T) })
    }

    pub fn insert(inout self, i: Word, sink x: T) {
        if i < 0 || i > self.len { panic("index out of bounds"); }
        self.room(1);
        // SAFETY: the ones from `i` on move up by one, into the room
        // made, and `x` goes where the first of them was.
        unsafe {
            builtin::copy(self.slot(i + 1), self.slot(i) as *const T, self.len - i);
            builtin::put(self.slot(i), x);
        }
        self.len += 1;
    }

    pub fn remove(inout self, i: Word) -> T {
        if i < 0 || i >= self.len { panic("index out of bounds"); }
        self.len -= 1;
        // SAFETY: `i` is taken out, and the ones after it move down over
        // where it was.
        unsafe {
            let x = builtin::take(self.slot(i) as *const T);
            builtin::copy(self.slot(i), self.slot(i + 1) as *const T, self.len - i);
            x
        }
    }

    pub fn truncate(inout self, n: Word) {
        if n < 0 { panic("index out of bounds"); }
        let had = self.len;
        if n >= had { return; }
        self.len = n;
        for i in n..had {
            // SAFETY: `len` leaves it out. Taken and not kept, it drops.
            unsafe { builtin::take(self.slot(i) as *const T); }
        }
    }

    pub fn retain[F: FnMut(T) -> bool](inout self, inout f: F) {
        let mut kept = 0;
        for i in 0..self.len {
            if f(self[i]) {
                // SAFETY: `kept` is `i`, or one that was dropped or moved.
                unsafe { builtin::copy(self.slot(kept), self.slot(i) as *const T, 1); }
                kept += 1;
            } else {
                // SAFETY: nothing looks at `i` again.
                unsafe { builtin::take(self.slot(i) as *const T); }
            }
        }
        self.len = kept;
    }

    // Where value `i` is, or would be.
    fn slot(self, i: Word) -> *mut T {
        (self.at as Word + i * self.size()) as *mut T
    }

    // The trytes from one value to the next.
    fn size(self) -> Word {
        // SAFETY: it reads nothing.
        unsafe { builtin::size(self.at as *const T) }
    }

    // `try_reserve`, for what cannot go on without. The first test is only
    // so that a push with room makes no call.
    fn room(inout self, more: Word) {
        if self.cap - self.len < more && !self.try_reserve(more) { panic("out of memory"); }
    }
}

impl[T: Copy] Vec[T] {
    pub fn of(s: [T]) -> Vec[T] {
        let mut v: Vec[T] = Vec::new();
        v.append(s);
        v
    }

    pub fn last(self) -> Option[T] {
        if self.len == 0 { None } else { Some(self[self.len - 1]) }
    }

    pub fn append(inout self, s: [T]) {
        if s.len() == 0 { return; }
        self.room(s.len());
        // SAFETY: `room` made it, and `s` is not in it: a view of this
        // `Vec` cannot be given to a call that changes it.
        unsafe { builtin::copy(self.slot(self.len), builtin::addr(s[0]), s.len()); }
        self.len += s.len();
    }
}

impl[T] Drop for Vec[T] {
    fn drop(inout self) {
        self.truncate(0);
        if self.cap > 0 { heap_free(self.at as Word, self.cap * self.size()); }
    }
}
