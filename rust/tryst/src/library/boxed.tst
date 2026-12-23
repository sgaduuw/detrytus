// `Box`, one value on the heap (docs/tryst.md section 30), so that a type
// can hold itself. The compiler knows it by this item: `*b` is a place,
// what `at` points at.

pub struct Box[T] {
    // 0 once `into_inner` has given the value up.
    at: *mut T,
}

impl[T] Box[T] {
    pub fn new(sink x: T) -> Box[T] {
        // SAFETY: a new block, with room for the value.
        unsafe {
            let at = heap_alloc(builtin::size(0 as *const T)) as *mut T;
            builtin::put(at, x);
            Box { at: at }
        }
    }

    pub fn into_inner(sink mut self) -> T {
        // SAFETY: the value is there until here, and 0 tells `drop` that
        // it no longer is.
        unsafe {
            let x = builtin::take(self.at as *const T);
            heap_free(self.at as Word, builtin::size(self.at as *const T));
            self.at = 0 as *mut T;
            x
        }
    }
}

impl[T] Drop for Box[T] {
    fn drop(inout self) {
        if self.at as Word == 0 { return; }
        // SAFETY: the value is there. Taken and not kept, it drops.
        unsafe {
            builtin::take(self.at as *const T);
            heap_free(self.at as Word, builtin::size(self.at as *const T));
        }
    }
}
