// What a run has taken so far.

extern fn tryst_brk(end: Word) -> Word;

// Where the heap ends.
pub fn heap() -> Word {
    // SAFETY: 0 only asks where memory ends.
    unsafe { tryst_brk(0) }
}

const INSTRET: Word = -8746;

pub fn steps() -> Word {
    // SAFETY: reading it changes nothing.
    unsafe { builtin::csrr(INSTRET) }
}
