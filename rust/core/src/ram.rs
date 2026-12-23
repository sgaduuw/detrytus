//! RAM as the bus reaches it: the [`Ram`] trait, and rounds mode's
//! layout, [`TryteRam`].
//!
//! The bus keeps the memory map and the devices, and goes to its `Ram`
//! for every access to the boot page and RAM: a hart's (through
//! [`Memory`](crate::memory::Memory)), a device's (a block command's
//! pages, a received frame) and a loader's. So a second layout (#114:
//! each word packed in one host atomic, with a reservation epoch beside
//! it) reuses the devices and the memory map as they are. The bus is
//! generic over its RAM and compiled for each layout, so rounds mode's
//! `TryteRam` is reached by direct calls, never through a pointer.
//!
//! Addresses are physical, and the region is the bus's to check: a `Ram`
//! is handed only addresses on the boot page or in RAM. Values are
//! trytes and words, as integers; how a layout keeps them is its own.
//!
//! A `Ram` holds the state of memory that every hart shares: the
//! trytes, the reservations as a store must see them, and which words
//! have been decoded. A hart's own side of an access comes in its
//! [`Context`], as for `Memory`.

use std::ptr::NonNull;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use crate::bus::{Bus, HALF_PAGE, PAGE, page_of};
use crate::fastmap::FastMap as HashMap;
use crate::hart::{Hart, Stop};
use crate::memory::Context;
use crate::trits::{TRYTE_MOD, TRYTE_TRITS, low};

/// The boot page and RAM, as one layout keeps them: what the bus needs
/// to give the harts, the devices and loaders their accesses.
///
/// Methods that change memory take `&mut self`, and those that only look
/// take `&self`, but for `read_trytes`, which looks and takes `&mut self`:
/// `TryteRam` reads a run through a pointer to its page, and getting one
/// allocates a page not yet touched (`page_ptr`). A layout to be shared
/// between host threads keeps its state in atomics, takes `&self` in its
/// own methods, and implements this trait for whatever handle each user
/// of it holds.
///
/// Stores keep the contract of isa.md 7.9 and platform.md (Reservations):
/// a hart's store breaks every other hart's reservation on a word it
/// touches and may break the storing hart's own; a device's store breaks
/// every reservation on a word it touches. Every store over a decoded
/// word moves `code_writes`.
pub trait Ram {
    /// How many pages of RAM this layout holds, after the boot page, if
    /// it was built for a count: the bus refuses one built for another
    /// (`Bus::with_ram`). None for a layout that holds any page it is
    /// handed, as `TryteRam` does, by number.
    fn ram_pages(&self) -> Option<i64>;

    /// The tryte at addr.
    fn get(&self, addr: i64) -> i64;

    /// The word centred on addr; its alignment is the caller's.
    fn word(&self, addr: i64) -> i64;

    /// A hart's store of a tryte (width 1, the low tryte of value) or a
    /// word, counting in `ctx.broken` a store that broke another hart's
    /// reservation.
    fn store(&mut self, ctx: &mut Context, addr: i64, width: u32, value: i64);

    /// An AMO on the word at addr, as one access: the old value
    /// ([`Memory::update`](crate::memory::Memory::update)).
    fn update(&mut self, ctx: &mut Context, addr: i64, f: impl Fn(i64) -> i64) -> i64;

    /// `lr` of the word at addr, as one access
    /// ([`Memory::load_reserved`](crate::memory::Memory::load_reserved)).
    fn load_reserved(&mut self, ctx: &mut Context, addr: i64) -> i64;

    /// `sc` of the word at addr, as one access: whether it stored. The
    /// reservation is used up either way
    /// ([`Memory::store_conditional`](crate::memory::Memory::store_conditional)).
    fn store_conditional(&mut self, ctx: &mut Context, addr: i64, value: i64) -> bool;

    /// Whether `ctx`'s hart still holds a reservation.
    fn holds_reservation(&self, ctx: &Context) -> bool;

    /// Use `ctx`'s hart's reservation up: whether it still held.
    fn take_reservation(&mut self, ctx: &mut Context) -> bool;

    /// A hart's block copy, as
    /// [`Memory::copy_trytes`](crate::memory::Memory::copy_trytes): a run
    /// that is empty or leaves its page is refused here, not only by the
    /// caller.
    fn copy_trytes(&mut self, ctx: &mut Context, from: i64, to: i64, k: i64, down: bool) -> bool;

    /// A hart's block fill, as
    /// [`Memory::fill_trytes`](crate::memory::Memory::fill_trytes).
    fn fill_trytes(&mut self, ctx: &mut Context, to: i64, k: i64, tryte: i64) -> bool;

    /// A hart's block read, as
    /// [`Memory::read_trytes`](crate::memory::Memory::read_trytes).
    /// `&mut self`, though it changes no tryte: `TryteRam` may allocate
    /// the page it reads (the trait's docs).
    fn read_trytes<const N: usize>(
        &mut self,
        first: i64,
        chunks: i64,
        each: impl FnMut(&[i16; N]),
    ) -> bool;

    /// A loader's write of a tryte: no hart has run, so no reservation
    /// can be broken.
    fn poke(&mut self, addr: i64, tryte: i64);

    /// A device's store of a whole page (a block read): `trytes` holds
    /// `PAGE` of them, lowest address first.
    fn dma_page_in(&mut self, page: i64, trytes: &[i16]);

    /// A device's read of a whole page (a block write): its `PAGE`
    /// trytes, lowest address first, appended to `out`.
    fn dma_page_out(&self, page: i64, out: &mut Vec<i16>);

    /// A device's store of trytes from addr up (a received frame), at
    /// least one.
    fn dma_in(&mut self, addr: i64, trytes: impl ExactSizeIterator<Item = i64>);

    /// Note that a hart has decoded the word centred on addr
    /// ([`Memory::mark_code`](crate::memory::Memory::mark_code)).
    fn mark_code(&mut self, addr: i64);

    /// How many code writes there have been: a store over decoded code
    /// counts one for each page it hit (a binary store can reach two).
    fn code_writes(&self) -> u64;

    /// How many of those hit page `page`, of RAM or the boot page:
    /// code decoded from the page before this last moved may be stale,
    /// and code decoded from any other page is not, for this write.
    fn code_writes_on(&self, page: i64) -> u64;

    /// How many of those hit page `page` and have been counted on the RAM
    /// too (`code_writes`), as a code write counts on the page, then the
    /// RAM, then here; on one thread, `code_writes_on`. A hart that reads
    /// this, then its decoded code, finds every write counted here
    /// already in its decoded code, which `code_writes_on` does not
    /// promise while a write is between the two.
    fn code_writes_settled_on(&self, page: i64) -> u64;

    /// Step `hart` on a bus of this layout: `hart.step(bus)`, and every
    /// layout rounds mode runs on implements it as just that (a handle
    /// that threads share, `Arc<PackedRam>`, refuses it). Not about RAM, but where the
    /// interpreter is compiled. `Machine<R>` is generic, so its code is
    /// compiled in the crate that runs it (the CLI); calling `Hart::step`
    /// there would compile the whole interpreter there too, where the
    /// core's small helpers (`page_of`, `Hart::record`, ...) are calls,
    /// not inlined: `--no-jit` ran about 7% slower that way (CONTEXT.md,
    /// #114 stage 2). A non-generic method of each layout's impl is
    /// compiled where the layout is defined, here in the core, with the
    /// interpreter as before.
    ///
    /// The hazard: implement it as exactly `hart.step(bus)`, and give it
    /// no `#[inline]`. That is also why the trait has no default body: a
    /// default body, or an inline one, is compiled in the crate that
    /// calls it, which brings the interpreter, and the 7%, back there.
    /// Nothing checks this but the wall time.
    fn step(hart: &mut Hart, bus: &mut Bus<Self>) -> Result<(), Stop>
    where
        Self: Sized;
}

/// Which RAM this is, for pointers into it kept across calls: compiled
/// code's ([`JitMemory`](crate::accel::JitMemory)). Each RAM is given
/// its own when it is made, and no other RAM is ever given it, so a
/// pointer kept with the id of a RAM can never be taken for one into
/// another, even one made where the first was after it was dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RamId(u64);

impl RamId {
    /// An id no RAM has had.
    pub(crate) fn fresh() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        // A u64 counted up by 1 never wraps in practice.
        RamId(NEXT.fetch_add(1, Relaxed))
    }
}

/// A fresh id: each RAM made with `Default` is a RAM of its own.
impl Default for RamId {
    fn default() -> Self {
        Self::fresh()
    }
}

/// Rounds mode's RAM: one `i16` per tryte, a page allocated on first
/// write so that a large RAM costs nothing until it is touched; each
/// hart's reservation in a table that a store looks in; the decoded
/// words in a bitmap per page. Compiled code loads and stores the pages
/// directly ([`JitMemory::ram_page`](crate::accel::JitMemory)), through
/// pointers it keeps across calls, which is why a page is never
/// borrowed as `&mut` ([`Page`]).
#[derive(Default)]
pub struct TryteRam {
    /// Which RAM this is: compiled code's pointers into its pages are
    /// kept with it.
    id: RamId,
    pages: HashMap<i64, Page>,
    /// Each hart's reserved word, by physical address.
    reservations: HashMap<i64, i64>,
    /// Words some hart has decoded and cached, by page: one bit per
    /// word. A store to one of them bumps `code_writes` and the page's
    /// count, forgets the page's words, and every hart drops its decoded
    /// code before its next fetch, and compiled code built from the page.
    code: HashMap<i64, Box<[u64]>>,
    /// How many code writes there have been, one for each page a store
    /// over decoded code hit (`Ram::code_writes`).
    code_writes: u64,
    /// How many of them hit each page, by page (`Ram::code_writes_on`).
    page_writes: HashMap<i64, u64>,
    /// How many times a page first had a word decoded in it: compiled
    /// code that stores straight to pages without decoded code
    /// (`Hart::jit_page`) must look again when it moves.
    code_pages: u64,
}

// The JIT runs on the thread that owns the machine, but a TryteRam may
// move between threads as before: `Page`'s raw pointer must not take
// that away.
const _: () = {
    const fn can_share<T: Send + Sync>() {}
    can_share::<TryteRam>()
};

/// One page of a [`TryteRam`]: `PAGE` trytes, lowest address first, in
/// an allocation of its own, reached only through the one pointer it
/// was made with.
///
/// Compiled code keeps pointers into a page across calls
/// ([`TryteRam::page_ptr`]) while Rust stores to the same page: the
/// interpreter, the JIT's helpers, loaders and devices. A `&mut` to the
/// trytes, as a `Box<[i16]>` gave, would invalidate those pointers
/// under Rust's aliasing rules (Stacked Borrows and Tree Borrows both;
/// #173, tests/jit_pointers.rs under Miri). So every access, Rust's and
/// compiled code's, goes through `base` by offset, never through a
/// `&mut`, and each pointer carries the provenance `base` has, which
/// only `drop` ends. A shared slice (`trytes`) is made only for a read
/// that ends before anything stores to the page.
struct Page {
    base: NonNull<i16>,
}

// SAFETY: a Page owns its allocation as the `Box<[i16]>` it replaced
// did, and Rust reaches it only through `&self` to read and `&mut self`
// to write, so it moves and shares as that box did. Raw pointers handed
// out (`centre`) are their holder's to use rightly.
unsafe impl Send for Page {}
unsafe impl Sync for Page {}

impl Page {
    /// A page of zeros.
    fn new() -> Self {
        let trytes = vec![0i16; PAGE as usize].into_boxed_slice();
        Page { base: NonNull::from(Box::leak(trytes)).cast() }
    }

    /// The tryte at index i, from the page's lowest address. The check
    /// is the one a slice index made, and carries no message on purpose:
    /// with one, `<TryteRam as Ram>::get` was no longer inlined, so every
    /// tryte load became a call, and the interpreter ran about 0.7% more
    /// instructions on the benchmark (CONTEXT.md, #173).
    #[inline]
    fn get(&self, i: usize) -> i16 {
        assert!(i < PAGE as usize);
        // SAFETY: i is within the page's allocation, which lives as
        // long as self.
        unsafe { self.base.as_ptr().add(i).read() }
    }

    /// Store the tryte at index i.
    #[inline]
    fn set(&mut self, i: usize, tryte: i16) {
        assert!(i < PAGE as usize);
        // SAFETY: as for `get`.
        unsafe { self.base.as_ptr().add(i).write(tryte) }
    }

    /// Where the tryte at the page's centre lives, for pointers kept
    /// beyond this call: compiled code's, and the block runs'. `&mut
    /// self`, as the pointer may be written through.
    #[inline]
    fn centre(&mut self) -> *mut i16 {
        // SAFETY: HALF_PAGE is within the page.
        unsafe { self.base.as_ptr().add(HALF_PAGE as usize) }
    }

    /// Every tryte, lowest address first, for a read that ends before
    /// anything stores to the page.
    fn trytes(&self) -> &[i16] {
        // SAFETY: the allocation holds PAGE trytes and lives as long as
        // self. Rust stores to it only through `&mut self`, which this
        // borrow excludes, and compiled code runs only between calls
        // into this RAM, never during one.
        unsafe { std::slice::from_raw_parts(self.base.as_ptr(), PAGE as usize) }
    }

    /// Overwrite every tryte with `trytes`, which holds `PAGE`.
    fn overwrite(&mut self, trytes: &[i16]) {
        assert_eq!(trytes.len(), PAGE as usize, "a page of trytes");
        // SAFETY: both hold PAGE trytes, and trytes, borrowed while self
        // is borrowed mutably, cannot lie in this page.
        unsafe { std::ptr::copy_nonoverlapping(trytes.as_ptr(), self.base.as_ptr(), PAGE as usize) }
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        let trytes = std::ptr::slice_from_raw_parts_mut(self.base.as_ptr(), PAGE as usize);
        // SAFETY: base came from a leaked Box of PAGE trytes (`new`),
        // which is taken back once, here.
        drop(unsafe { Box::from_raw(trytes) });
    }
}

/// Words in a page, and so bits in a page's code map.
const PAGE_WORDS: usize = PAGE as usize / 3;

/// A word's index in its page, from the address of its middle tryte.
fn word_index(addr: i64) -> (i64, usize) {
    let page = page_of(addr);
    (page, ((addr - page * PAGE + HALF_PAGE) / 3) as usize)
}

impl TryteRam {
    /// Reserve the word at a physical address for hart h.
    pub fn reserve(&mut self, h: i64, addr: i64) {
        self.reservations.insert(h, addr);
    }

    /// Whether a hart other than hart h holds a reservation.
    pub(crate) fn reserved_by_others(&self, h: i64) -> bool {
        self.reservations.keys().any(|&r| r != h)
    }

    pub(crate) fn code_pages(&self) -> u64 {
        self.code_pages
    }

    pub(crate) fn id(&self) -> RamId {
        self.id
    }

    /// Where a page's trytes live in host memory: a pointer to the
    /// tryte at the page's centre, so tryte `addr` is at
    /// `addr - page * PAGE` from it. The page is allocated if it was
    /// not yet; pages are never freed, so the pointer stays valid as
    /// long as this RAM, and no access this RAM makes, to that page or
    /// another, invalidates it ([`Page`]).
    ///
    /// For a store, by hart `store_by`, None where the page holds decoded
    /// code or another hart holds a reservation, as such a store must do
    /// more than write (`store`).
    pub(crate) fn page_ptr(&mut self, page: i64, store_by: Option<i64>) -> Option<*mut i16> {
        if let Some(h) = store_by
            && (self.code.contains_key(&page) || self.reserved_by_others(h))
        {
            return None;
        }
        Some(self.page(page * PAGE).0.centre())
    }

    /// Every non-zero tryte, in address order.
    pub fn trytes(&self) -> Vec<(i64, i64)> {
        let mut out: Vec<(i64, i64)> = self
            .pages
            .iter()
            .flat_map(|(&page, mem)| {
                mem.trytes()
                    .iter()
                    .enumerate()
                    .filter(|(_, t)| **t != 0)
                    .map(move |(i, &t)| (page * PAGE + i as i64 - HALF_PAGE, t as i64))
            })
            .collect();
        out.sort_unstable();
        out
    }

    /// Break other harts' reservations on any word a store by
    /// `ctx.hart` touches, counting the store in `ctx.broken` if it
    /// broke one.
    fn break_reservations(&mut self, ctx: &mut Context, addr: i64, width: u32) {
        let (lo, hi) = if width == 3 { (addr - 1, addr + 1) } else { (addr, addr) };
        let current = ctx.hart;
        let held = self.reservations.len();
        self.reservations.retain(|&h, &mut r| h == current || r + 1 < lo || r - 1 > hi);
        if self.reservations.len() != held {
            ctx.broken += 1;
        }
    }

    /// A device's store has changed trytes lo..=hi: break every
    /// reservation on a word it touched.
    fn break_all(&mut self, lo: i64, hi: i64) {
        self.reservations.retain(|_, r| *r + 1 < lo || *r - 1 > hi);
    }

    /// A store or copy is about to change trytes lo..=hi: for each page
    /// where any is part of a decoded word, count a code write and forget
    /// the page's words (`hit_code`).
    fn code_store(&mut self, lo: i64, hi: i64) {
        if self.code.is_empty() {
            return;
        }
        // Each tryte belongs to the aligned word centred within one of it.
        let mut centre = lo - (lo + 1).rem_euclid(3) + 1;
        while centre - 1 <= hi {
            let (page, i) = word_index(centre);
            if let Some(bits) = self.code.get(&page)
                && bits[i / 64] & 1 << (i % 64) != 0
            {
                self.hit_code(page);
            }
            centre += 3;
        }
    }

    /// A store hit decoded code on `page`: count a code write there and
    /// forget the page's words. Every hart drops all its decoded code on
    /// seeing the RAM's count move (unless strict,
    /// `Memory::strict_fence_i`), and its compiled code built from this
    /// page; other pages' words stay decoded (#203).
    fn hit_code(&mut self, page: i64) {
        self.code_writes += 1;
        *self.page_writes.entry(page).or_insert(0) += 1;
        self.code.remove(&page);
    }

    /// The page holding addr, allocated if it was not yet, and addr's
    /// index in it.
    fn page(&mut self, addr: i64) -> (&mut Page, usize) {
        let page = page_of(addr);
        let mem = self.pages.entry(page).or_insert_with(Page::new);
        (mem, (addr - page * PAGE + HALF_PAGE) as usize)
    }
}

impl Ram for TryteRam {
    fn ram_pages(&self) -> Option<i64> {
        None
    }

    fn get(&self, addr: i64) -> i64 {
        let page = page_of(addr);
        self.pages.get(&page).map_or(0, |p| p.get((addr - page * PAGE + HALF_PAGE) as usize) as i64)
    }

    fn word(&self, addr: i64) -> i64 {
        let page = page_of(addr);
        let i = addr - page * PAGE + HALF_PAGE;
        if (1..PAGE - 1).contains(&i) {
            // All three trytes in one page: one lookup, not three. An
            // aligned word always is (PAGE and HALF_PAGE + 1 are
            // multiples of 3).
            let Some(mem) = self.pages.get(&page) else { return 0 };
            let i = i as usize;
            return mem.get(i - 1) as i64
                + mem.get(i) as i64 * TRYTE_MOD
                + mem.get(i + 1) as i64 * TRYTE_MOD * TRYTE_MOD;
        }
        self.get(addr - 1) + self.get(addr) * TRYTE_MOD + self.get(addr + 1) * TRYTE_MOD * TRYTE_MOD
    }

    // Inlined into `Bus::write`, where this code was before it moved
    // here: as its own function it cost every store a call.
    #[inline]
    fn store(&mut self, ctx: &mut Context, addr: i64, width: u32, value: i64) {
        if width == 1 {
            self.break_reservations(ctx, addr, 1);
            self.poke(addr, value);
            return;
        }
        self.break_reservations(ctx, addr, 3);
        let lo = low(value, TRYTE_TRITS);
        let rest = (value - lo) / TRYTE_MOD;
        let mid = low(rest, TRYTE_TRITS);
        let hi = low((rest - mid) / TRYTE_MOD, TRYTE_TRITS);
        self.code_store(addr - 1, addr + 1);
        match self.page(addr) {
            (mem, i) if (1..PAGE as usize - 1).contains(&i) => {
                mem.set(i - 1, lo as i16);
                mem.set(i, mid as i16);
                mem.set(i + 1, hi as i16);
            }
            _ => {
                self.poke(addr - 1, lo);
                self.poke(addr, mid);
                self.poke(addr + 1, hi);
            }
        }
    }

    fn update(&mut self, ctx: &mut Context, addr: i64, f: impl Fn(i64) -> i64) -> i64 {
        // One hart runs at a time, so a read and a write are one access.
        let old = self.word(addr);
        self.store(ctx, addr, 3, f(old));
        old
    }

    fn load_reserved(&mut self, ctx: &mut Context, addr: i64) -> i64 {
        let value = self.word(addr);
        self.reserve(ctx.hart, addr);
        value
    }

    fn store_conditional(&mut self, ctx: &mut Context, addr: i64, value: i64) -> bool {
        let held = self.take_reservation(ctx);
        if held {
            self.store(ctx, addr, 3, value);
        }
        held
    }

    #[inline]
    fn holds_reservation(&self, ctx: &Context) -> bool {
        self.reservations.contains_key(&ctx.hart)
    }

    #[inline]
    fn take_reservation(&mut self, ctx: &mut Context) -> bool {
        self.reservations.remove(&ctx.hart).is_some()
    }

    fn copy_trytes(&mut self, ctx: &mut Context, from: i64, to: i64, k: i64, down: bool) -> bool {
        // The bounds are this method's to keep, not the caller's: a run
        // that is empty or leaves its page is refused.
        if !in_page(from, k, down) || !in_page(to, k, down) {
            return false;
        }
        // The target first, with its store check; on the same page the
        // source is that one pointer, which saves a lookup. (A second
        // `page_ptr` there once made a fresh `&mut` to the page and left
        // the first pointer invalid, tests/tryte_ram_copy.rs under Miri,
        // #172; no page is borrowed as `&mut` now, `Page`.)
        let Some(t) = self.page_ptr(page_of(to), Some(ctx.hart)) else { return false };
        let s = if page_of(from) == page_of(to) {
            t
        } else {
            let Some(s) = self.page_ptr(page_of(from), None) else { return false };
            s
        };
        // SAFETY: both runs of k trytes, at least one, lie within their
        // pages (`in_page`, above), which live as long as this RAM.
        unsafe { copy(s.offset(from_centre(from)), t.offset(from_centre(to)), k as usize, down) };
        true
    }

    fn fill_trytes(&mut self, ctx: &mut Context, to: i64, k: i64, tryte: i64) -> bool {
        if !in_page(to, k, false) {
            return false;
        }
        let Some(t) = self.page_ptr(page_of(to), Some(ctx.hart)) else { return false };
        // SAFETY: the run lies within the page (`in_page`, above), which
        // lives as long as this RAM. A tryte at a time through the
        // pointer, as `Page` asks, not through a `&mut` slice.
        unsafe {
            let t = t.offset(from_centre(to));
            for j in 0..k as usize {
                t.add(j).write(tryte as i16);
            }
        }
        true
    }

    fn read_trytes<const N: usize>(
        &mut self,
        first: i64,
        chunks: i64,
        mut each: impl FnMut(&[i16; N]),
    ) -> bool {
        if !in_page(first, N as i64 * chunks, false) {
            return false;
        }
        let Some(p) = self.page_ptr(page_of(first), None) else { return false };
        // SAFETY: the run lies within the page (`in_page`, above), which
        // lives as long as this RAM.
        let run = unsafe {
            std::slice::from_raw_parts(p.offset(from_centre(first)), N * chunks as usize)
        };
        for chunk in run.as_chunks::<N>().0 {
            each(chunk);
        }
        true
    }

    fn poke(&mut self, addr: i64, tryte: i64) {
        self.code_store(addr, addr);
        let (mem, i) = self.page(addr);
        mem.set(i, low(tryte, TRYTE_TRITS) as i16);
    }

    fn dma_page_in(&mut self, page: i64, trytes: &[i16]) {
        self.page(page * PAGE).0.overwrite(trytes);
        // The whole page is overwritten, so any word decoded in it was.
        if self.code.contains_key(&page) {
            self.hit_code(page);
        }
        let lo = page * PAGE - HALF_PAGE;
        self.break_all(lo, lo + PAGE - 1);
    }

    fn dma_page_out(&self, page: i64, out: &mut Vec<i16>) {
        match self.pages.get(&page) {
            Some(mem) => out.extend_from_slice(mem.trytes()),
            None => out.extend(std::iter::repeat_n(0, PAGE as usize)),
        }
    }

    fn dma_in(&mut self, addr: i64, trytes: impl ExactSizeIterator<Item = i64>) {
        let len = trytes.len() as i64;
        for (i, tryte) in trytes.enumerate() {
            self.poke(addr + i as i64, tryte);
        }
        self.break_all(addr, addr + len - 1);
    }

    fn mark_code(&mut self, addr: i64) {
        let (page, i) = word_index(addr);
        let bits = self.code.entry(page).or_insert_with(|| {
            self.code_pages += 1;
            vec![0; PAGE_WORDS.div_ceil(64)].into()
        });
        bits[i / 64] |= 1 << (i % 64);
    }

    #[inline]
    fn code_writes(&self) -> u64 {
        self.code_writes
    }

    fn code_writes_on(&self, page: i64) -> u64 {
        self.page_writes.get(&page).copied().unwrap_or(0)
    }

    /// One thread counts a code write whole: the page's count.
    fn code_writes_settled_on(&self, page: i64) -> u64 {
        self.code_writes_on(page)
    }

    // Not #[inline]: the point is that it is compiled here (`Ram::step`).
    fn step(hart: &mut Hart, bus: &mut Bus<Self>) -> Result<(), Stop> {
        hart.step(bus)
    }
}

/// Whether a run of k trytes, at least one, from addr up (or down,
/// `down`) lies within addr's page: what the block runs' raw pointers
/// rest on, and `PackedRam`'s runs too.
pub(crate) fn in_page(addr: i64, k: i64, down: bool) -> bool {
    let at = from_centre(addr) as i64;
    k >= 1 && if down { at - (k - 1) >= -HALF_PAGE } else { at + (k - 1) <= HALF_PAGE }
}

/// Where a physical address is from its page's centre, which is where
/// `TryteRam::page_ptr` points.
fn from_centre(physical: i64) -> isize {
    (physical - page_of(physical) * PAGE) as isize
}

/// Copy k trytes from s to t, upward from each, or downward (`down`,
/// s and t then the highest), one at a time in that order where the
/// two overlap in host memory, as they do when two virtual pages map
/// to one physical page; so the copy is exactly the one a tryte at a
/// time would make.
///
/// # Safety
///
/// k must be at least 1, and both runs must lie within live memory.
unsafe fn copy(s: *mut i16, t: *mut i16, k: usize, down: bool) {
    unsafe {
        let (s0, t0) = if down { (s.sub(k - 1), t.sub(k - 1)) } else { (s, t) };
        let (a, b) = (s0 as usize, t0 as usize);
        let bytes = 2 * k;
        if a + bytes <= b || b + bytes <= a {
            std::ptr::copy_nonoverlapping(s0, t0, k);
        } else if down {
            for j in 0..k {
                *t.sub(j) = *s.sub(j);
            }
        } else {
            for j in 0..k {
                *t.add(j) = *s.add(j);
            }
        }
    }
}
