// A server's code as a section (docs/tryst.md section 28): its `pub fn`
// is an entry the host calls, and what the host provides is named as
// written.
extern fn host_add(a: Word, b: Word) -> Word;
extern static HOST_CELL: Word;

static TABLE: [Word; 3] = [1, 2, 4];

pub fn entry(n: Word) -> Word {
    unsafe { host_add(TABLE[n], HOST_CELL) }
}
