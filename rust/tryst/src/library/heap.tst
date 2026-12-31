// The heap (docs/tryst.md section 30), under `Vec`, `String` and `Box`.
//
// Its memory comes from the target's `tryst_brk` and is never given
// back. A free block is in one of these lists. Its second word is the
// next one's address, and its first its size, where the list does not
// say that:
//
// - HEAP_LISTS, one for each small size. An allocation takes the first of
//   its size's, with nothing to look through, or else cuts a block from
//   the piece in hand, HEAP_CUT, which came from the next list.
// - HEAP_FREE, in address order, for what is larger. An allocation takes
//   the first that fits and leaves what is left over free.
// - HEAP_GIVEN, larger blocks given back, in any order, at no cost. The
//   next allocation of a large one sorts them by address and merges them
//   into HEAP_FREE in one pass, each with the free blocks either side of
//   it. So N blocks freed together cost N log N, not a walk of the list
//   each.
//
// A free small block serves only its own size, until memory runs out.
// Then `heap_join` gives them all to HEAP_GIVEN, to be merged as the
// large ones are, and what was asked for is tried again.
//
// A block is named by the address of its first word, which is that
// word's middle tryte: the block runs from the tryte before it. 0 is no
// block. Each is a whole number of units, so a free one has room for its
// two fields. Harts share the heap, so each call holds HEAP_LOCK, and
// the statics below are the caller's alone while it does.

extern fn tryst_brk(end: Word) -> Word;

// Two words: a free block's size and link.
const HEAP_UNIT: Word = 6;

// Half of what a Word holds: past any memory, and an address plus this
// is still a Word.
const HEAP_MOST: Word = 1900000000000;

// The largest block with a list for its size, 81 units, and what small
// ones are cut from. A list for larger sizes too would keep memory that
// others could use; a larger piece would be more than most programs need.
const HEAP_SMALL: Word = 486;
const HEAP_PIECE: Word = 4374;

static HEAP_LOCK: AtomicWord = AtomicWord::new(0);
static mut HEAP_FREE: Word = 0;
static mut HEAP_GIVEN: Word = 0;
// Where the heap ends, as a block there would be named; 0 before the
// first allocation asks.
static mut HEAP_TOP: Word = 0;
// The free blocks of each small size, by `heap_list`.
static mut HEAP_LISTS: [Word; HEAP_SMALL / HEAP_UNIT + 1] = [0; HEAP_SMALL / HEAP_UNIT + 1];
// What is left of the piece small blocks are cut from: where, and how
// much. It is in no list.
static mut HEAP_CUT: Word = 0;
static mut HEAP_LEFT: Word = 0;

// `size` trytes, at an address any value may have. What they hold is
// whatever was there.
fn heap_alloc(size: Word) -> Word {
    let at = heap_try_alloc(size);
    if at == 0 { panic("out of memory"); }
    at
}

// The same, or 0 if there is no memory for it.
fn heap_try_alloc(size: Word) -> Word {
    let want = heap_size(size);
    heap_lock();
    let mut at = heap_new(want);
    if at == 0 {
        heap_join();
        at = heap_large(want);
    }
    heap_unlock();
    at
}

// Gives back the block at `at`, which `heap_alloc` or `heap_grow` gave
// for `size` trytes.
fn heap_free(at: Word, size: Word) {
    let had = heap_size(size);
    heap_lock();
    heap_give(at, had);
    heap_unlock();
}

// The block at `at`, given for `old` trytes, made to hold `new`: there
// when it can be, else elsewhere with its contents; or 0 if there is no
// memory for that, the block as it was. Shrinking gives the tail back. A
// large block that ends the heap, or has only free memory after it, grows
// where it is. A small one is moved at once: what is free after it is
// seldom in HEAP_FREE, which would be walked to find out.
//
// A small tail serves only its own size from then on, so blocks taken and
// shrunk over and over use up memory until all are joined. Nothing in the
// library shrinks one.
fn heap_grow(at: Word, old: Word, new: Word) -> Word {
    let had = heap_size(old);
    let want = heap_size(new);
    heap_lock();
    let mut to = at;
    if want < had {
        heap_give(at + want, had - want);
    } else if want > had {
        if heap_list(had) != 0 || !heap_extend(at, had, want) {
            to = heap_new(want);
            if to == 0 {
                // What is after the block may have been free all along, in
                // a small size's list.
                heap_join();
                to = if heap_extend(at, had, want) { at } else { heap_large(want) };
            }
        }
        if to != 0 && to != at {
            // SAFETY: the new block is `had` trytes or more, none of them
            // the old one's.
            unsafe { builtin::copy(to as *mut Word, at as *const Word, had / 3); }
            heap_give(at, had);
        }
    }
    heap_unlock();
    to
}

// The trytes a block for `size` has. One more than asked for, as a value
// of trytes starts at the block's address and not at its first tryte.
fn heap_size(size: Word) -> Word {
    if size < 0 || size > HEAP_MOST { panic("out of memory"); }
    (size + HEAP_UNIT) / HEAP_UNIT * HEAP_UNIT
}

// Which of HEAP_LISTS is for blocks of `size`: 0, which is no size's, if
// it is too large for one.
fn heap_list(size: Word) -> Word {
    if size > HEAP_SMALL { 0 } else { size / HEAP_UNIT }
}

fn heap_lock() {
    while HEAP_LOCK.compare_exchange(0, 1, Order::Acquire).is_err() {}
}

fn heap_unlock() {
    HEAP_LOCK.store(0, Order::Release);
}

// Every function below is called with the lock held, and with free
// blocks of the heap's own: that is what makes their pointers sound.

fn heap_word(at: Word) -> Word {
    // SAFETY: a word of a free block.
    unsafe { *(at as *const Word) }
}

fn heap_set(at: Word, w: Word) {
    // SAFETY: as `heap_word`.
    unsafe { *(at as *mut Word) = w; }
}

fn heap_block_size(at: Word) -> Word { heap_word(at) }
fn heap_next(at: Word) -> Word { heap_word(at + 3) }
fn heap_link(at: Word, next: Word) { heap_set(at + 3, next); }

// Puts `next` after `prev` in the free list, first when `prev` is 0.
fn heap_after(prev: Word, next: Word) {
    if prev == 0 {
        // SAFETY: the lock is held.
        unsafe { HEAP_FREE = next; }
    } else {
        heap_link(prev, next);
    }
}

// Puts a free block where its size belongs.
fn heap_give(at: Word, size: Word) {
    let list = heap_list(size);
    if list == 0 {
        heap_give_large(at, size);
        return;
    }
    // SAFETY: the lock is held.
    unsafe {
        heap_link(at, HEAP_LISTS[list]);
        HEAP_LISTS[list] = at;
    }
}

// Puts a free block, of any size, with those to be merged by address.
fn heap_give_large(at: Word, size: Word) {
    heap_set(at, size);
    // SAFETY: the lock is held.
    unsafe {
        heap_link(at, HEAP_GIVEN);
        HEAP_GIVEN = at;
    }
}

// `size` trytes, with the free small blocks of other sizes left as they
// are; 0 if that takes more memory than there is.
fn heap_new(size: Word) -> Word {
    let list = heap_list(size);
    if list == 0 { return heap_large(size); }
    // SAFETY: the lock is held.
    unsafe {
        let at = HEAP_LISTS[list];
        if at != 0 {
            HEAP_LISTS[list] = heap_next(at);
            return at;
        }
        if HEAP_LEFT < size {
            let piece = heap_large(HEAP_PIECE);
            // Near the end of memory there may be room for the block and
            // not for a piece.
            if piece == 0 { return heap_large(size); }
            if HEAP_LEFT > 0 { heap_give(HEAP_CUT, HEAP_LEFT); }
            HEAP_CUT = piece;
            HEAP_LEFT = HEAP_PIECE;
        }
        let at = HEAP_CUT;
        HEAP_CUT += size;
        HEAP_LEFT -= size;
        at
    }
}

// Gives every free small block, and the rest of the piece, to be merged
// with the free memory around it.
fn heap_join() {
    // SAFETY: the lock is held.
    unsafe {
        if HEAP_LEFT > 0 { heap_give_large(HEAP_CUT, HEAP_LEFT); }
        HEAP_LEFT = 0;
        for list in 1..HEAP_LISTS.len() {
            let mut at = HEAP_LISTS[list];
            HEAP_LISTS[list] = 0;
            while at != 0 {
                let next = heap_next(at);
                heap_give_large(at, list * HEAP_UNIT);
                at = next;
            }
        }
    }
}

// `size` trytes from HEAP_FREE, or from more memory; 0 if there is not as
// much.
fn heap_large(size: Word) -> Word {
    let mut at = heap_take(size);
    if at == 0 && heap_more(size - heap_spare()) { at = heap_take(size); }
    at
}

// Makes the block at `at`, of `had` trytes, one of `want` where it is, if
// what follows it is free or past the top.
fn heap_extend(at: Word, had: Word, want: Word) -> bool {
    heap_settle();
    let spare = heap_spare();
    // SAFETY: the lock is held.
    if at + had + spare == unsafe { HEAP_TOP } && spare < want - had {
        heap_more(want - had - spare);
    }
    heap_take_at(at + had, want - had)
}

// How much is free at the top of the heap, of a settled list: what is
// asked for joins it.
fn heap_spare() -> Word {
    // SAFETY: the lock is held.
    let top = unsafe { HEAP_TOP };
    let mut at = unsafe { HEAP_FREE };
    while at != 0 {
        if at + heap_block_size(at) == top { return heap_block_size(at); }
        at = heap_next(at);
    }
    0
}

// The first free block of `size` or more, its tail left free, or 0.
fn heap_take(size: Word) -> Word {
    heap_settle();
    let mut prev = 0;
    // SAFETY: the lock is held.
    let mut at = unsafe { HEAP_FREE };
    while at != 0 && heap_block_size(at) < size {
        prev = at;
        at = heap_next(at);
    }
    if at != 0 { heap_cut(prev, at, size); }
    at
}

// The first `size` trytes of what is free at `at`, if that many are.
fn heap_take_at(at: Word, size: Word) -> bool {
    heap_settle();
    let mut prev = 0;
    // SAFETY: the lock is held.
    let mut cur = unsafe { HEAP_FREE };
    while cur != 0 && cur < at {
        prev = cur;
        cur = heap_next(cur);
    }
    if cur != at || heap_block_size(at) < size { return false; }
    heap_cut(prev, at, size);
    true
}

// Takes the free block at `at`, which follows `prev`, off the list but
// for what is past its first `size` trytes.
fn heap_cut(prev: Word, at: Word, size: Word) {
    let left = heap_block_size(at) - size;
    let mut next = heap_next(at);
    if left > 0 {
        let tail = at + size;
        heap_set(tail, left);
        heap_link(tail, next);
        next = tail;
    }
    heap_after(prev, next);
}

// Asks for `more` trytes past the top: false if there are not as many.
fn heap_more(more: Word) -> bool {
    // SAFETY: the lock is held, and the memory `tryst_brk` adds is the
    // heap's.
    unsafe {
        // The first word all of whose trytes are past the end.
        if HEAP_TOP == 0 { HEAP_TOP = (tryst_brk(0) + 3) / 3 * 3; }
        let first = HEAP_TOP - 1;
        let got = (tryst_brk(first + more) - first) / HEAP_UNIT * HEAP_UNIT;
        if got < more { return false; }
        heap_give_large(HEAP_TOP, got);
        HEAP_TOP += got;
    }
    true
}

// Merges the blocks given back into the free list: sorted by address,
// each joined to a free neighbour it touches. The walk stops at the last
// of them.
fn heap_settle() {
    // SAFETY: the lock is held.
    let mut given = heap_sort(unsafe { HEAP_GIVEN });
    if given == 0 { return; }
    let mut list = 0;
    unsafe {
        HEAP_GIVEN = 0;
        list = HEAP_FREE;
    }
    let mut tail = 0;
    while given != 0 {
        let at = if list == 0 || given < list { given } else { list };
        if at == given { given = heap_next(at); } else { list = heap_next(at); }
        if !heap_joined(tail, at) {
            heap_after(tail, at);
            tail = at;
        }
    }
    // The rest of the list is in order as it is; only its first block may
    // touch the last one placed.
    if list != 0 && heap_joined(tail, list) { list = heap_next(list); }
    heap_link(tail, list);
}

// Makes `at` part of `tail`, the block before it, if they touch.
fn heap_joined(tail: Word, at: Word) -> bool {
    if tail == 0 || tail + heap_block_size(tail) != at { return false; }
    heap_set(tail, heap_block_size(tail) + heap_block_size(at));
    true
}

// The blocks linked from `head`, sorted by address: a merge sort of the
// links, which takes no memory.
fn heap_sort(head: Word) -> Word {
    if head == 0 || heap_next(head) == 0 { return head; }
    // `slow` ends at the end of the first half.
    let mut slow = head;
    let mut fast = heap_next(head);
    while fast != 0 && heap_next(fast) != 0 {
        slow = heap_next(slow);
        fast = heap_next(heap_next(fast));
    }
    let back = heap_next(slow);
    heap_link(slow, 0);
    let mut a = heap_sort(head);
    let mut b = heap_sort(back);
    let mut first = 0;
    let mut tail = 0;
    while a != 0 || b != 0 {
        let mut next = a;
        if a == 0 || (b != 0 && b < a) {
            next = b;
            b = heap_next(b);
        } else {
            a = heap_next(a);
        }
        if tail == 0 { first = next; } else { heap_link(tail, next); }
        tail = next;
    }
    first
}
