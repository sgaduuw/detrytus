//! Parallel mode's RAM layout (#114): each word in one host `AtomicU64`,
//! its three trytes in 15-bit lanes and a reservation epoch in the 19
//! bits above them, so that every access to a word is one host atomic
//! access and a store clears the epoch in that same access
//! (platform.md, Reservations).
//!
//! Parallel mode (`run --threads`) runs on it. The layout also runs
//! in rounds mode as a diagnostic (`run --ram packed`, platform.md), which
//! must give what `TryteRam` gives: the same output, steps and exit
//! status. It may differ only where isa.md 7.9 lets an `sc` fail: after
//! the reserving hart's own store to the word, and on a physical word
//! other than the one `lr` reserved; rounds' `TryteRam` stores in both.
//!
//! Lanes, epochs and host words are this layout's representation, not
//! the machine's: a tryte is still a value of 9 trits, and nothing here
//! reaches the ISA.
//!
//! The word: bits 0..15 hold tryte `a - 1`, 15..30 tryte `a`, 30..45 tryte
//! `a + 1` (`a` the word's address, its middle tryte), each in two's
//! complement; bits 45..64 the epoch, 0 for none. All-zero bits are the
//! zero word with no epoch, so a page comes from a zeroed allocation.
//!
//! `lr` of a word with no epoch puts a fresh one there (one
//! compare-and-swap); of a word that has one, it takes that one, so two
//! harts reserving one word share it, and the first `sc` defeats the
//! other (decision A1, CONTEXT.md). `sc` is one compare-and-swap from the
//! host word `lr` left (`Context::reserved`) to the new trytes with no
//! epoch. An epoch is `1 + (h + 364) + 729 n`, hart h's n-th fresh one,
//! n modulo 719: no two harts make the same one, and a hart's own come
//! round only after 719 of its `lr`s that put one in (A2, A3). The count
//! is the hart's (`Context::epochs`) while it runs, and the machine's
//! between its runs, so a stop, a restart, an unplug and a replug do
//! not start it over (`Machine::keep_epochs`).

use std::alloc::{Layout, alloc_zeroed, handle_alloc_error};
use std::ptr::null_mut;
use std::sync::atomic::Ordering::{self, AcqRel, Acquire, Relaxed, Release, SeqCst};
use std::sync::atomic::{AtomicPtr, AtomicU64};
use std::sync::{Arc, Mutex, PoisonError};

use crate::bus::{Bus, HALF_PAGE, PAGE, page_of};
use crate::hart::{Hart, Stop};
use crate::harts::{HARTS, MAX_HART};
use crate::memory::Context;
use crate::ram::{Ram, RamId, in_page};
use crate::trits::{TRYTE_MOD, TRYTE_TRITS, low};

/// Bits a tryte takes in a host word: 9 trits need 15 (±9,841).
const LANE: u32 = 15;
const LANE_MASK: u64 = (1 << LANE) - 1;
/// Where the epoch starts, above the three lanes.
const EPOCH_AT: u32 = 3 * LANE;
/// The trytes of a host word, without its epoch.
const TRYTE_BITS: u64 = (1 << EPOCH_AT) - 1;
/// Fresh epochs a hart makes before its own come round: the most that
/// fit the 19 bits beside 729 hart numbers.
const EPOCHS: u32 = 719;
const _: () = assert!((1 + (HARTS as u64 - 1) + HARTS as u64 * (EPOCHS as u64 - 1)) >> 19 == 0);

/// Words in a page: a page is whole words (block_ops.rs, "A page starts
/// one tryte below a word's centre").
const PAGE_WORDS: usize = PAGE as usize / 3;
/// Bits of a page's decoded-code map, one a word, in host words.
const CODE_WORDS: usize = PAGE_WORDS.div_ceil(64);
/// Pages a directory chunk points to: 3^9.
const CHUNK: usize = 19_683;

/// Tryte `l` (0 low, 2 high) of a host word.
fn lane(w: u64, l: usize) -> i64 {
    ((w << (64 - LANE * (l as u32 + 1))) as i64) >> (64 - LANE)
}

/// `w` with tryte `l` set to `t` and no epoch.
fn set_lane(w: u64, l: usize, t: i64) -> u64 {
    let at = LANE * l as u32;
    (w & TRYTE_BITS & !(LANE_MASK << at)) | ((t as u64 & LANE_MASK) << at)
}

/// The host word holding three trytes, low first, with no epoch.
fn lanes(lo: i64, mid: i64, hi: i64) -> u64 {
    set_lane(set_lane(set_lane(0, 0, lo), 1, mid), 2, hi)
}

/// The host word holding a word's value, with no epoch.
fn pack(value: i64) -> u64 {
    let lo = low(value, TRYTE_TRITS);
    let rest = (value - lo) / TRYTE_MOD;
    let mid = low(rest, TRYTE_TRITS);
    lanes(lo, mid, low((rest - mid) / TRYTE_MOD, TRYTE_TRITS))
}

/// The value of the word a host word holds.
fn value(w: u64) -> i64 {
    lane(w, 0) + lane(w, 1) * TRYTE_MOD + lane(w, 2) * TRYTE_MOD * TRYTE_MOD
}

fn epoch(w: u64) -> u64 {
    w >> EPOCH_AT
}

/// Hart `h`'s fresh epoch number `n`: never 0, and no other hart's.
fn epoch_for(h: i64, n: u32) -> u64 {
    1 + (h + MAX_HART) as u64 + HARTS as u64 * n as u64
}

/// Where a tryte is: its page, its word in the page, its lane.
fn at(addr: i64) -> (i64, usize, usize) {
    let page = page_of(addr);
    let i = (addr - page * PAGE + HALF_PAGE) as usize;
    (page, i / 3, i % 3)
}

/// Replace the host word in `cell` by `f` of it, as one atomic access
/// (`order` on success), trying again if another thread wrote it first:
/// the word replaced. `f` may run more than once.
fn replace(cell: &AtomicU64, order: Ordering, f: impl Fn(u64) -> u64) -> u64 {
    let mut old = cell.load(Relaxed);
    loop {
        match cell.compare_exchange_weak(old, f(old), order, Relaxed) {
            Ok(_) => return old,
            Err(now) => old = now,
        }
    }
}

/// Whether addr is a word's address, its middle tryte.
fn aligned(addr: i64) -> bool {
    addr.rem_euclid(3) == 0
}

/// A page: its words, and which of them some hart has decoded.
///
/// `repr(C)`: compiled code reads a page's words and its marks at fixed
/// offsets from the page's address ([`jit`]).
#[repr(C)]
struct Page {
    words: [AtomicU64; PAGE_WORDS],
    /// One bit a word, current only while `code_at` is no less than
    /// the page's `writes` as read after it (`current`): a code write
    /// on the page makes its marks stale, and no other page's, as
    /// `TryteRam` forgets the page's marks (#203).
    code: [AtomicU64; CODE_WORDS],
    code_at: AtomicU64,
    /// How many code writes have hit this page (`Ram::code_writes_on`),
    /// each counted here before it is counted on the RAM (`hit_code`).
    writes: AtomicU64,
    /// How many of them have also been counted on the RAM, each counted
    /// here last (`Ram::code_writes_settled_on`, `hit_code`).
    settled: AtomicU64,
}

/// What compiled code needs to know of the layout to load and store a
/// page's words in place and check its marks, as the methods above do
/// (the JIT's lowering, rust/jit/src/lower/packed.rs). For the JIT,
/// not a stable interface.
#[doc(hidden)]
pub mod jit {
    use super::{CODE_WORDS, Page};
    use std::mem::offset_of;

    /// Bits a tryte takes in a host word; tryte `l` is at `l * LANE`.
    pub const LANE: u32 = super::LANE;
    /// The trytes of a host word: a word above this has an epoch.
    pub const TRYTE_BITS: u64 = super::TRYTE_BITS;
    /// Where a page's decoded-code map starts, in bytes from the page's
    /// address, which is that of its first word.
    pub const CODE: i32 = offset_of!(Page, code) as i32;
    /// Where the page's code-write count stood when its marks were last
    /// made current: they are current while it is no less than the
    /// count now (`WRITES`).
    pub const CODE_AT: i32 = offset_of!(Page, code_at) as i32;
    /// The page's count of code writes (`Ram::code_writes_on`), beside
    /// `CODE_AT`, in the same cache line.
    pub const WRITES: i32 = offset_of!(Page, writes) as i32;
    const _: () = assert!(CODE_AT / 64 == WRITES / 64);
    const _: () = assert!(offset_of!(Page, words) == 0);
    const _: () = assert!(CODE_WORDS * 64 >= super::PAGE_WORDS);
}

/// A directory chunk: pointers to `CHUNK` pages, null until first written.
struct Chunk([AtomicPtr<Page>; CHUNK]);

/// A boxed `T` of all-zero bits, from a zeroed allocation, which the host
/// commits only as it is touched.
///
/// # Safety
///
/// All-zero bits must be a valid `T` (atomics, null pointers), and `T`
/// must not be zero-sized.
unsafe fn zeroed<T>() -> Box<T> {
    let layout = Layout::new::<T>();
    // SAFETY: the layout is not zero-sized, and zero bits are a valid T
    // (the caller's promise); the pointer comes from the global
    // allocator with T's layout, as `Box` needs.
    unsafe {
        let p = alloc_zeroed(layout).cast::<T>();
        if p.is_null() {
            handle_alloc_error(layout)
        }
        Box::from_raw(p)
    }
}

/// What `slot` points to, put there by `make` if it was null. Two threads
/// may race to fill it: one wins, the other frees its own.
fn installed<T>(slot: &AtomicPtr<T>, make: impl FnOnce() -> Box<T>) -> &T {
    let p = slot.load(Acquire);
    if !p.is_null() {
        // SAFETY: a non-null slot points to a live T, freed only when the
        // RAM is dropped, which outlives this borrow.
        return unsafe { &*p };
    }
    let new = Box::into_raw(make());
    match slot.compare_exchange(null_mut(), new, AcqRel, Acquire) {
        // SAFETY: as above; `new` is now the slot's.
        Ok(_) => unsafe { &*new },
        Err(theirs) => {
            // SAFETY: `new` came from `Box::into_raw` and never left here.
            drop(unsafe { Box::from_raw(new) });
            // SAFETY: as above.
            unsafe { &*theirs }
        }
    }
}

/// Parallel mode's RAM, the boot page and `ram_pages` pages: one host
/// atomic a word, in pages allocated on first write and found through a
/// two-level directory sized to `ram_pages`. Every method needs only
/// `&self` but `Ram`'s, so the layout can be shared between threads
/// (parallel mode); it is `Send` and `Sync`.
pub struct PackedRam {
    /// Which RAM this is: compiled code keeps its pointers into the pages
    /// with it, and every handle to one RAM (parallel mode's) gives it.
    id: RamId,
    ram_pages: i64,
    chunks: Box<[AtomicPtr<Chunk>]>,
    /// How many code writes there have been, one for each page a store
    /// over decoded code hit (`Ram::code_writes`).
    code_writes: AtomicU64,
    /// Held to clear a page's stale marks and tag it with its count
    /// (`shared_mark_code`): a page is cleared once per code write on it,
    /// and each hart that sees it stale before then waits once. A leaf
    /// lock.
    clearing: Mutex<()>,
}

impl PackedRam {
    /// The boot page and `ram_pages` pages of RAM, every tryte 0.
    pub fn new(ram_pages: i64) -> Self {
        assert!(ram_pages >= 0, "a RAM of {ram_pages} pages");
        let chunks = (ram_pages as usize + 1).div_ceil(CHUNK);
        PackedRam {
            id: RamId::fresh(),
            ram_pages,
            chunks: (0..chunks).map(|_| AtomicPtr::new(null_mut())).collect(),
            code_writes: AtomicU64::new(0),
            clearing: Mutex::new(()),
        }
    }

    /// The directory slot of a page: a page not in this RAM is a bug in
    /// the caller, and panics rather than reach past the directory.
    fn slot(&self, page: i64) -> (&AtomicPtr<Chunk>, usize) {
        assert!(
            (0..=self.ram_pages).contains(&page),
            "page {page} is not in a RAM of {} pages",
            self.ram_pages
        );
        let p = page as usize;
        (&self.chunks[p / CHUNK], p % CHUNK)
    }

    /// A page, if it was ever written.
    fn page(&self, page: i64) -> Option<&Page> {
        let (chunk, i) = self.slot(page);
        let c = chunk.load(Acquire);
        if c.is_null() {
            return None;
        }
        // SAFETY: a non-null chunk is live until the RAM is dropped.
        let p = unsafe { &*c }.0[i].load(Acquire);
        // SAFETY: likewise a non-null page.
        (!p.is_null()).then(|| unsafe { &*p })
    }

    /// A page, allocated (all zero) if it was not yet.
    fn page_or_new(&self, page: i64) -> &Page {
        let (chunk, i) = self.slot(page);
        // SAFETY: zero bits are null pointers and zero atomics.
        let c = installed(chunk, || unsafe { zeroed::<Chunk>() });
        // SAFETY: as above.
        installed(&c.0[i], || unsafe { zeroed::<Page>() })
    }

    /// Whether word `w` of `pg` is decoded code, as of now: its bit is
    /// set and the page's marks are current. Marks tagged with a count
    /// newer than the one read here are current too: under threads the
    /// page's count can be read older than a `code_at` another hart has
    /// just tagged (both `Relaxed`), and with `==` a store over that
    /// fresh mark counted nothing. In rounds mode no `code_at` is ever
    /// above the count, so `>=` is `==` there (#114, stage 5, PR 4).
    fn is_code(&self, pg: &Page, w: usize) -> bool {
        self.current(pg) && pg.code[w / 64].load(Relaxed) & 1 << (w % 64) != 0
    }

    /// Whether `pg`'s marks are current (`is_code`): its tag, then its
    /// count, as they were always read.
    fn current(&self, pg: &Page) -> bool {
        pg.code_at.load(Relaxed) >= pg.writes.load(Relaxed)
    }

    /// A store hit decoded code on `pg`, its words already stored: every
    /// hart drops what it decoded, and compiled code built from `pg`.
    /// Three counts, in this order:
    /// - the page's `writes`, which makes its marks stale;
    /// - the RAM's, with Release: a hart that reads it moved and then
    ///   fences with Acquire reads `writes` moved too (`Jit::refresh`);
    /// - the page's `settled`, with Release: a hart that reads it with
    ///   Acquire then reads the RAM's count moved, so drops its decoded
    ///   code, and the new words (`Jit::track`).
    ///
    /// Between the first and the last a hart can see the page's `writes`
    /// moved while its decoded code is still current by the RAM's count;
    /// a block it gathers then is counted by `settled`, which leaves this
    /// write out, so the JIT drops it once it sees `writes` (#203).
    fn hit_code(&self, pg: &Page) {
        pg.writes.fetch_add(1, Relaxed);
        self.code_writes.fetch_add(1, Release);
        pg.settled.fetch_add(1, Release);
    }

    /// Store tryte `t` at addr, clearing its word's epoch in the same
    /// host access: whether there was one.
    fn store_tryte(&self, addr: i64, t: i64) -> bool {
        let (page, w, l) = at(addr);
        let pg = self.page_or_new(page);
        let old = replace(&pg.words[w], Relaxed, |old| set_lane(old, l, t));
        if self.is_code(pg, w) {
            self.hit_code(pg);
        }
        epoch(old) != 0
    }

    /// Store `k` trytes from `lo` up, all in one page, tryte `lo + j`
    /// being `tryte(j)`: a word the run covers whole in one host store,
    /// one it covers in part by compare-and-swap, every epoch cleared.
    /// Whether one was there.
    fn store_run(&self, lo: i64, k: i64, tryte: impl Fn(i64) -> i64) -> bool {
        let hi = lo + k - 1;
        let (page, first, _) = at(lo);
        let (_, last, _) = at(hi);
        let pg = self.page_or_new(page);
        let (mut broke, mut code) = (false, false);
        for w in first..=last {
            let base = page * PAGE - HALF_PAGE + 3 * w as i64;
            let cell = &pg.words[w];
            let old = if base >= lo && base + 2 <= hi {
                let new = lanes(tryte(base - lo), tryte(base + 1 - lo), tryte(base + 2 - lo));
                let old = cell.load(Relaxed);
                cell.store(new, Relaxed);
                old
            } else {
                replace(cell, Relaxed, |mut v| {
                    for l in 0..3 {
                        let a = base + l as i64;
                        if (lo..=hi).contains(&a) {
                            v = set_lane(v, l, tryte(a - lo));
                        }
                    }
                    v
                })
            };
            broke |= epoch(old) != 0;
            code |= self.is_code(pg, w);
        }
        if code {
            self.hit_code(pg);
        }
        broke
    }

    /// The tryte at addr in a page known to hold it.
    fn tryte_in(pg: &Page, addr: i64) -> i64 {
        let (_, w, l) = at(addr);
        lane(pg.words[w].load(Relaxed), l)
    }

    /// Which RAM this is ([`JitMemory::ram_id`](crate::accel::JitMemory)).
    /// For the JIT and detrytus-parallel, not a stable interface.
    #[doc(hidden)]
    pub fn jit_id(&self) -> RamId {
        self.id
    }

    /// Where page `page` lives in host memory, for compiled code to load
    /// and store its words in place ([`jit`] gives the layout): its
    /// first word. The page is allocated if it was not yet; pages are
    /// freed only with the RAM, and every access Rust makes to one is
    /// through `&self`, to atomics, so the pointer stays valid as long as
    /// the RAM and no access invalidates it. A page not in this RAM
    /// panics. For the JIT and detrytus-parallel, not a stable interface.
    #[doc(hidden)]
    pub fn jit_page(&self, page: i64) -> *mut u8 {
        std::ptr::from_ref(self.page_or_new(page)).cast_mut().cast()
    }

    /// A tryte (width 1) or a word as the page walk reads it in parallel
    /// mode (`Port::walk_read`): each host word loaded with Acquire, so a
    /// walk that finds an entry another hart stored with Release (`rl`,
    /// or after a fence) also sees the stores made before it, such as the
    /// table the entry points to.
    /// For detrytus-parallel, not a stable interface.
    #[doc(hidden)]
    pub fn walk_load(&self, addr: i64, width: u32) -> i64 {
        let host = |a: i64| {
            let (page, w, _) = at(a);
            self.page(page).map_or(0, |pg| pg.words[w].load(Acquire))
        };
        let tryte = |a: i64| lane(host(a), at(a).2);
        if width == 1 {
            tryte(addr)
        } else if aligned(addr) {
            value(host(addr))
        } else {
            tryte(addr - 1) + tryte(addr) * TRYTE_MOD + tryte(addr + 1) * TRYTE_MOD * TRYTE_MOD
        }
    }
}

impl Drop for PackedRam {
    fn drop(&mut self) {
        for chunk in self.chunks.iter_mut() {
            let c = *chunk.get_mut();
            if c.is_null() {
                continue;
            }
            // SAFETY: the chunk and its pages came from `Box`es installed
            // by `installed`, and nothing borrows them past `&mut self`.
            let chunk = unsafe { Box::from_raw(c) };
            for page in chunk.0.iter() {
                let p = page.load(Relaxed);
                if !p.is_null() {
                    // SAFETY: as above.
                    drop(unsafe { Box::from_raw(p) });
                }
            }
        }
    }
}

/// The layout's operations, each through `&self` alone: `Ram`'s, for
/// `PackedRam` and for an `Arc` of one (`ram_through`, below).
///
/// `H` is the type whose `Ram` impl calls the method, and is otherwise
/// unused: it gives rounds mode's `PackedRam` and parallel mode's handle
/// an instance each, so that one caller of the other's cannot change
/// what LLVM inlines into rounds mode (CONTEXT.md, `run --threads`).
#[allow(clippy::extra_unused_type_parameters)] // `H` is unused on purpose
impl PackedRam {
    fn shared_ram_pages<H>(&self) -> Option<i64> {
        Some(self.ram_pages)
    }

    fn shared_get<H>(&self, addr: i64) -> i64 {
        self.page(page_of(addr)).map_or(0, |pg| Self::tryte_in(pg, addr))
    }

    fn shared_word<H>(&self, addr: i64) -> i64 {
        if aligned(addr) {
            let (page, w, _) = at(addr);
            return self.page(page).map_or(0, |pg| value(pg.words[w].load(Relaxed)));
        }
        self.shared_get::<H>(addr - 1)
            + self.shared_get::<H>(addr) * TRYTE_MOD
            + self.shared_get::<H>(addr + 1) * TRYTE_MOD * TRYTE_MOD
    }

    fn shared_store<H>(&self, ctx: &mut Context, addr: i64, width: u32, value: i64) {
        // An epoch cleared may be any hart's, the storing hart's own
        // included, or one no hart holds now: `broken` counts more than
        // `TryteRam` would, which ends a batch of rounds early, never late.
        let broke = if width == 1 {
            self.store_tryte(addr, low(value, TRYTE_TRITS))
        } else if aligned(addr) {
            let (page, w, _) = at(addr);
            let pg = self.page_or_new(page);
            let old = pg.words[w].load(Relaxed);
            pg.words[w].store(pack(value), Relaxed);
            if self.is_code(pg, w) {
                self.hit_code(pg);
            }
            epoch(old) != 0
        } else {
            let w = pack(value);
            self.store_tryte(addr - 1, lane(w, 0))
                | self.store_tryte(addr, lane(w, 1))
                | self.store_tryte(addr + 1, lane(w, 2))
        };
        if broke {
            ctx.broken += 1;
        }
    }

    fn shared_update<H>(&self, ctx: &mut Context, addr: i64, f: impl Fn(i64) -> i64) -> i64 {
        let (page, w, _) = at(addr);
        let pg = self.page_or_new(page);
        let old = replace(&pg.words[w], SeqCst, |old| pack(f(value(old))));
        if self.is_code(pg, w) {
            self.hit_code(pg);
        }
        if epoch(old) != 0 {
            ctx.broken += 1;
        }
        value(old)
    }

    fn shared_load_reserved<H>(&self, ctx: &mut Context, addr: i64) -> i64 {
        let (page, w, _) = at(addr);
        let cell = &self.page_or_new(page).words[w];
        let mut old = cell.load(SeqCst);
        loop {
            // A live epoch is shared (A1); otherwise put a fresh one in.
            if epoch(old) != 0 {
                ctx.reserved = Some((addr, old));
                return value(old);
            }
            let fresh = old | epoch_for(ctx.hart, ctx.epochs) << EPOCH_AT;
            match cell.compare_exchange(old, fresh, SeqCst, SeqCst) {
                Ok(_) => {
                    ctx.epochs = (ctx.epochs + 1) % EPOCHS;
                    ctx.reserved = Some((addr, fresh));
                    return value(old);
                }
                Err(now) => old = now,
            }
        }
    }

    fn shared_store_conditional<H>(&self, ctx: &mut Context, addr: i64, value: i64) -> bool {
        // One compare-and-swap of the word `lr` reserved; an `sc` that
        // reaches another word fails (isa.md 7.9 allows it).
        let Some((reserved, seen)) = ctx.reserved.take() else { return false };
        let (page, w, _) = at(addr);
        let Some(pg) = self.page(page).filter(|_| reserved == addr) else { return false };
        // Strong, not weak: a spurious failure is not one 7.9 lists.
        if pg.words[w].compare_exchange(seen, pack(value), SeqCst, SeqCst).is_err() {
            return false;
        }
        if self.is_code(pg, w) {
            self.hit_code(pg);
        }
        // It cleared its epoch, which other harts may share.
        ctx.broken += 1;
        true
    }

    fn shared_holds_reservation<H>(&self, ctx: &Context) -> bool {
        ctx.reserved.is_some_and(|(addr, seen)| {
            let (page, w, _) = at(addr);
            self.page(page).is_some_and(|pg| pg.words[w].load(Relaxed) == seen)
        })
    }

    fn shared_take_reservation<H>(&self, ctx: &mut Context) -> bool {
        let held = self.shared_holds_reservation::<H>(ctx);
        ctx.reserved = None;
        held
    }

    fn shared_copy_trytes<H>(
        &self,
        ctx: &mut Context,
        from: i64,
        to: i64,
        k: i64,
        down: bool,
    ) -> bool {
        if !in_page(from, k, down) || !in_page(to, k, down) {
            return false;
        }
        let (s, t) = if down { (from - (k - 1), to - (k - 1)) } else { (from, to) };
        let broke = if page_of(s) == page_of(t) && s < t + k && t < s + k {
            // Overlapping runs (two virtual pages on one physical page): a
            // tryte at a time in the run's order, as the copy defines it.
            let mut broke = false;
            for j in 0..k {
                let d = if down { -j } else { j };
                broke |= self.store_tryte(to + d, self.shared_get::<H>(from + d));
            }
            broke
        } else {
            let source = self.page(page_of(s));
            self.store_run(t, k, |j| source.map_or(0, |pg| Self::tryte_in(pg, s + j)))
        };
        if broke {
            ctx.broken += 1;
        }
        true
    }

    fn shared_fill_trytes<H>(&self, ctx: &mut Context, to: i64, k: i64, tryte: i64) -> bool {
        if !in_page(to, k, false) {
            return false;
        }
        let tryte = low(tryte, TRYTE_TRITS);
        if self.store_run(to, k, |_| tryte) {
            ctx.broken += 1;
        }
        true
    }

    fn shared_read_trytes<const N: usize, H>(
        &self,
        first: i64,
        chunks: i64,
        mut each: impl FnMut(&[i16; N]),
    ) -> bool {
        if !in_page(first, N as i64 * chunks, false) {
            return false;
        }
        let page = self.page(page_of(first));
        let mut chunk = [0; N];
        for c in 0..chunks {
            for (j, t) in chunk.iter_mut().enumerate() {
                let addr = first + c * N as i64 + j as i64;
                *t = page.map_or(0, |pg| Self::tryte_in(pg, addr)) as i16;
            }
            each(&chunk);
        }
        true
    }

    fn shared_poke<H>(&self, addr: i64, tryte: i64) {
        self.store_tryte(addr, low(tryte, TRYTE_TRITS));
    }

    fn shared_dma_page_in<H>(&self, page: i64, trytes: &[i16]) {
        let pg = self.page_or_new(page);
        let code = self.current(pg) && pg.code.iter().any(|bits| bits.load(Relaxed) != 0);
        for (cell, &[lo, mid, hi]) in pg.words.iter().zip(trytes.as_chunks::<3>().0) {
            cell.store(lanes(lo as i64, mid as i64, hi as i64), Relaxed);
        }
        if code {
            self.hit_code(pg);
        }
    }

    fn shared_dma_page_out<H>(&self, page: i64, out: &mut Vec<i16>) {
        match self.page(page) {
            Some(pg) => {
                for cell in &pg.words {
                    let w = cell.load(Relaxed);
                    out.extend((0..3).map(|l| lane(w, l) as i16));
                }
            }
            None => out.extend(std::iter::repeat_n(0, PAGE as usize)),
        }
    }

    fn shared_dma_in<H>(&self, addr: i64, trytes: impl ExactSizeIterator<Item = i64>) {
        for (i, tryte) in trytes.enumerate() {
            self.store_tryte(addr + i as i64, low(tryte, TRYTE_TRITS));
        }
    }

    fn shared_mark_code<H>(&self, addr: i64) {
        let (page, w, _) = at(addr);
        let pg = self.page_or_new(page);
        // Acquire: a hart that sees the page current sets its bit after
        // the clear that made it so, never before.
        if pg.code_at.load(Acquire) != pg.writes.load(Relaxed) {
            // The first mark after a code write on the page clears its
            // stale marks. Harts doing so at once, or with counts read
            // either side of a code write, would clear each other's fresh
            // bits, or tag the page with an older count, as separate steps.
            let _one = self.clearing.lock().unwrap_or_else(PoisonError::into_inner);
            let now = pg.writes.load(Relaxed);
            if pg.code_at.load(Relaxed) != now {
                for bits in &pg.code {
                    bits.store(0, Relaxed);
                }
                pg.code_at.store(now, Release);
            }
        }
        // A later code write may clear the page before this bit lands,
        // which leaves a spare mark: one write counted too many. One that
        // clears it after it lands moved the RAM's count past what the
        // hart read before decoding, so the hart drops its decoded code
        // anyway.
        pg.code[w / 64].fetch_or(1 << (w % 64), Relaxed);
    }

    fn shared_code_writes<H>(&self) -> u64 {
        self.code_writes.load(Relaxed)
    }

    fn shared_code_writes_on<H>(&self, page: i64) -> u64 {
        self.page(page).map_or(0, |pg| pg.writes.load(Relaxed))
    }

    fn shared_code_writes_settled_on<H>(&self, page: i64) -> u64 {
        // Acquire: every write counted here was counted on the RAM first,
        // with Release (`hit_code`).
        self.page(page).map_or(0, |pg| pg.settled.load(Acquire))
    }
}

/// Implements `Ram` on `$t`, a type that derefs to a `PackedRam`: each
/// method calls the `&self` method above whose name is `shared_` and its
/// own, and `step` is `$step`. It is used twice. On `PackedRam`, it is the
/// layout rounds mode runs on. On `Arc<PackedRam>`, it is a handle that
/// threads share, each holding its own clone: `Ram` takes `&mut self`, and
/// the RAM needs only `&self`. Parallel mode's harts reach memory through
/// it (rust/parallel/src/port.rs), and packed_threads.rs uses it.
macro_rules! ram_through {
    ($t:ty, $step:item) => {
        impl Ram for $t {
            fn ram_pages(&self) -> Option<i64> {
                PackedRam::shared_ram_pages::<$t>(self)
            }

            fn get(&self, addr: i64) -> i64 {
                PackedRam::shared_get::<$t>(self, addr)
            }

            fn word(&self, addr: i64) -> i64 {
                PackedRam::shared_word::<$t>(self, addr)
            }

            fn store(&mut self, ctx: &mut Context, addr: i64, width: u32, value: i64) {
                PackedRam::shared_store::<$t>(self, ctx, addr, width, value)
            }

            fn update(&mut self, ctx: &mut Context, addr: i64, f: impl Fn(i64) -> i64) -> i64 {
                PackedRam::shared_update::<$t>(self, ctx, addr, f)
            }

            fn load_reserved(&mut self, ctx: &mut Context, addr: i64) -> i64 {
                PackedRam::shared_load_reserved::<$t>(self, ctx, addr)
            }

            fn store_conditional(&mut self, ctx: &mut Context, addr: i64, value: i64) -> bool {
                PackedRam::shared_store_conditional::<$t>(self, ctx, addr, value)
            }

            fn holds_reservation(&self, ctx: &Context) -> bool {
                PackedRam::shared_holds_reservation::<$t>(self, ctx)
            }

            fn take_reservation(&mut self, ctx: &mut Context) -> bool {
                PackedRam::shared_take_reservation::<$t>(self, ctx)
            }

            fn copy_trytes(
                &mut self,
                ctx: &mut Context,
                from: i64,
                to: i64,
                k: i64,
                down: bool,
            ) -> bool {
                PackedRam::shared_copy_trytes::<$t>(self, ctx, from, to, k, down)
            }

            fn fill_trytes(&mut self, ctx: &mut Context, to: i64, k: i64, tryte: i64) -> bool {
                PackedRam::shared_fill_trytes::<$t>(self, ctx, to, k, tryte)
            }

            fn read_trytes<const N: usize>(
                &mut self,
                first: i64,
                chunks: i64,
                each: impl FnMut(&[i16; N]),
            ) -> bool {
                PackedRam::shared_read_trytes::<N, $t>(self, first, chunks, each)
            }

            fn poke(&mut self, addr: i64, tryte: i64) {
                PackedRam::shared_poke::<$t>(self, addr, tryte)
            }

            fn dma_page_in(&mut self, page: i64, trytes: &[i16]) {
                PackedRam::shared_dma_page_in::<$t>(self, page, trytes)
            }

            fn dma_page_out(&self, page: i64, out: &mut Vec<i16>) {
                PackedRam::shared_dma_page_out::<$t>(self, page, out)
            }

            fn dma_in(&mut self, addr: i64, trytes: impl ExactSizeIterator<Item = i64>) {
                PackedRam::shared_dma_in::<$t>(self, addr, trytes)
            }

            fn mark_code(&mut self, addr: i64) {
                PackedRam::shared_mark_code::<$t>(self, addr)
            }

            fn code_writes(&self) -> u64 {
                PackedRam::shared_code_writes::<$t>(self)
            }

            fn code_writes_on(&self, page: i64) -> u64 {
                PackedRam::shared_code_writes_on::<$t>(self, page)
            }

            fn code_writes_settled_on(&self, page: i64) -> u64 {
                PackedRam::shared_code_writes_settled_on::<$t>(self, page)
            }

            $step
        }
    };
}

ram_through!(
    PackedRam,
    // Not #[inline]: the point is that it is compiled here (`Ram::step`).
    fn step(hart: &mut Hart, bus: &mut Bus<Self>) -> Result<(), Stop> {
        hart.step(bus)
    }
);

ram_through!(
    Arc<PackedRam>,
    // No rounds machine runs on a handle: parallel mode steps its harts on
    // a `Port` (rust/parallel/src/port.rs). Each interpreter compiled into the core
    // is a caller LLVM weighs when it decides what to inline, and one more
    // cost rounds mode 5.6% once (CONTEXT.md, #114 stage 2, PR 2), so this
    // one is not compiled: rounds on a handle fails loudly instead.
    fn step(_: &mut Hart, _: &mut Bus<Self>) -> Result<(), Stop> {
        panic!("rounds mode runs on a PackedRam, not on a handle to one")
    }
);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ram::TryteRam;
    use std::collections::HashSet;

    /// A word's address in RAM, the middle of page 2.
    const W: i64 = 2 * PAGE;

    fn ram() -> PackedRam {
        PackedRam::new(5)
    }

    #[test]
    fn every_tryte_round_trips_in_every_lane_and_leaves_the_others() {
        for l in 0..3 {
            for t in -9841..=9841 {
                let w = set_lane(u64::MAX, l, t);
                assert_eq!(lane(w, l), t);
                assert_eq!(epoch(w), 0, "a tryte stored clears the epoch");
                for other in (0..3).filter(|&o| o != l) {
                    assert_eq!(lane(w, other), -1, "lane {other} kept");
                }
            }
        }
    }

    #[test]
    fn words_round_trip() {
        let max = (TRYTE_MOD * TRYTE_MOD * TRYTE_MOD - 1) / 2;
        for v in [0, 1, -1, max, -max, 9841, -9842, 123_456_789, -987_654_321] {
            assert_eq!(value(pack(v)), v);
            assert_eq!(epoch(pack(v)), 0);
        }
    }

    /// Words, trytes, unaligned words, one across two pages, and the boot
    /// page land where `TryteRam` puts them.
    #[test]
    fn stores_land_where_tryte_ram_puts_them() {
        let (mut p, mut t) = (ram(), TryteRam::default());
        let ctx = &mut Context::new(0);
        let top = PAGE + HALF_PAGE; // page 1's last tryte
        // The word at W last, so a store spilling into the next is seen.
        let stores = [
            (W + 4, 1, -77),
            (W + 3, 1, 9841),
            (W + 8, 3, -55_555),
            (W, 3, 1_234_567),
            (top, 3, 987_654_321),
            (-HALF_PAGE, 1, 5),
        ];
        for (addr, width, v) in stores {
            p.store(ctx, addr, width, v);
            t.store(ctx, addr, width, v);
        }
        for a in (W - 6..W + 12).chain(top - 3..top + 4).chain(-HALF_PAGE + 1..-HALF_PAGE + 4) {
            assert_eq!((p.get(a), p.word(a)), (t.get(a), t.word(a)), "at {a}");
        }
        assert_eq!(p.get(-HALF_PAGE), 5, "the boot page's lowest tryte");
        assert_eq!(p.get(4 * PAGE), 0, "a page never written");
    }

    #[test]
    fn pages_in_the_second_chunk_of_the_directory_hold() {
        let mut p = PackedRam::new(CHUNK as i64);
        let ctx = &mut Context::new(0);
        p.store(ctx, CHUNK as i64 * PAGE, 3, 42);
        p.store(ctx, 0, 3, 7);
        assert_eq!(p.word(CHUNK as i64 * PAGE), 42);
        assert_eq!(p.word(0), 7, "page 0 is its own");
        assert_eq!(p.word((CHUNK as i64 - 1) * PAGE), 0);
    }

    #[test]
    fn it_reports_its_pages() {
        assert_eq!(ram().ram_pages(), Some(5));
    }

    #[test]
    #[should_panic(expected = "page 6 is not in a RAM of 5 pages")]
    fn a_page_past_the_ram_is_refused() {
        ram().get(6 * PAGE);
    }

    /// Each RAM its own id; every handle to one RAM, the one id, as the
    /// pages compiled code keeps are the same through each.
    #[test]
    fn a_ram_has_its_own_id_and_its_handles_share_it() {
        let (a, b) = (Arc::new(ram()), ram());
        assert_ne!(a.jit_id(), b.jit_id());
        assert_eq!(Arc::clone(&a).jit_id(), a.jit_id());
    }

    #[test]
    fn it_can_be_shared_between_threads() {
        fn shared<T: Send + Sync>() {}
        shared::<PackedRam>();
    }

    /// `lr` of W by hart 1 over the word 42.
    fn reserved() -> (PackedRam, Context) {
        reserved_over(42)
    }

    /// `lr` of W by hart 1 over the word `v`.
    fn reserved_over(v: i64) -> (PackedRam, Context) {
        let mut p = ram();
        p.store(&mut Context::new(0), W, 3, v);
        let mut a = Context::new(1);
        assert_eq!(p.load_reserved(&mut a, W), v);
        assert!(p.holds_reservation(&a));
        (p, a)
    }

    /// Another hart's store, even of the value already there, its tryte
    /// store, a device's, and the reserving hart's own store each clear
    /// the epoch, so the `sc` fails.
    #[test]
    fn any_store_to_the_word_fails_the_sc_even_of_the_same_value() {
        for case in 0..4 {
            let (mut p, mut a) = reserved();
            let mut b = Context::new(-1);
            match case {
                0 => p.store(&mut b, W, 3, 42),
                1 => p.store(&mut b, W + 1, 1, 0), // its high tryte, 0 already
                2 => p.dma_in(W - 1, [42].into_iter()), // its low tryte, 42 already
                _ => p.store(&mut a, W, 3, 42),
            }
            assert!(!p.holds_reservation(&a), "case {case}");
            assert!(!p.store_conditional(&mut a, W, 7), "case {case}");
            assert_eq!(p.word(W), 42, "case {case}");
            if case < 2 {
                assert_eq!(b.broken, 1, "case {case} counted");
            }
        }
    }

    #[test]
    fn stores_to_the_words_beside_it_keep_the_reservation() {
        let (mut p, mut a) = reserved();
        let mut b = Context::new(-1);
        p.store(&mut b, W + 3, 3, 1);
        p.store(&mut b, W - 2, 1, 1);
        p.store(&mut b, W + 2, 1, 1);
        assert_eq!(b.broken, 0);
        assert!(p.holds_reservation(&a));
        assert!(p.store_conditional(&mut a, W, 7));
        assert_eq!(p.word(W), 7);
        assert!(!p.holds_reservation(&a), "used up");
    }

    /// A second `lr` takes the live epoch (A1): it breaks nothing, the
    /// first `sc` wins, the other fails, whichever comes first.
    #[test]
    fn a_second_lr_shares_the_epoch_and_the_first_sc_wins() {
        for first in [1, 2] {
            let (mut p, mut a) = reserved();
            let mut b = Context::new(2);
            assert_eq!(p.load_reserved(&mut b, W), 42);
            assert_eq!(a.reserved, b.reserved, "the same epoch");
            assert_eq!((a.epochs, b.epochs), (1, 0), "only the first put one in");
            assert!(p.holds_reservation(&a) && p.holds_reservation(&b));
            let (winner, loser) = if first == 1 { (&mut a, &mut b) } else { (&mut b, &mut a) };
            assert!(p.store_conditional(winner, W, 5));
            assert_eq!(winner.broken, 1, "counted: other harts may share the epoch");
            assert!(!p.holds_reservation(loser));
            assert!(!p.store_conditional(loser, W, 6));
            assert_eq!(p.word(W), 5);
        }
    }

    #[test]
    fn an_sc_on_another_word_fails_and_uses_the_reservation_up() {
        let (mut p, mut a) = reserved();
        assert!(!p.store_conditional(&mut a, W + 3, 7));
        assert_eq!(p.word(W + 3), 0);
        assert!(!p.holds_reservation(&a));
        assert!(!p.store_conditional(&mut a, W, 7), "nothing left to use");
    }

    /// A hart's epochs come round: after 719 of them, its `lr` of W can
    /// leave W the host word an earlier `lr` left in W + 3. The `sc` still
    /// knows its word by address.
    #[test]
    fn an_sc_on_another_word_fails_though_that_word_holds_the_same_bits() {
        let mut p = ram();
        let mut a = Context::new(1);
        p.load_reserved(&mut a, W + 3);
        let theirs = a.reserved.unwrap().1;
        for _ in 1..EPOCHS {
            p.load_reserved(&mut a, W + 6);
            p.store(&mut a, W + 6, 3, 0);
        }
        p.load_reserved(&mut a, W);
        assert_eq!(a.reserved.unwrap().1, theirs, "the same bits in both words");
        assert!(!p.store_conditional(&mut a, W + 3, 7));
        assert_eq!(p.word(W + 3), 0);
    }

    #[test]
    fn taking_a_reservation_uses_it_up() {
        let (mut p, mut a) = reserved();
        assert!(p.take_reservation(&mut a));
        assert!(!p.holds_reservation(&a));
        assert!(!p.take_reservation(&mut a));
        assert!(!p.store_conditional(&mut a, W, 7));
    }

    #[test]
    fn epochs_are_never_zero_never_another_harts_and_come_round_after_719() {
        let mut seen = HashSet::new();
        for h in -MAX_HART..=MAX_HART {
            for n in 0..EPOCHS {
                let e = epoch_for(h, n);
                assert!(e != 0 && e >> 19 == 0, "{e}");
                assert!(seen.insert(e), "{e} twice");
            }
        }
        let mut p = ram();
        let mut a = Context::new(MAX_HART);
        let mut epochs = Vec::new();
        for _ in 0..=EPOCHS {
            p.load_reserved(&mut a, W);
            epochs.push(epoch(a.reserved.unwrap().1));
            p.store(&mut a, W, 3, 0);
        }
        let n = EPOCHS as usize;
        assert_eq!(epochs[n], epochs[0], "round again after {n}");
        assert_eq!(epochs[..n].iter().collect::<HashSet<_>>().len(), n, "all different before");
    }

    #[test]
    fn an_amo_returns_the_old_word_stores_the_new_and_breaks_reservations() {
        let (mut p, mut a) = reserved();
        let mut b = Context::new(-1);
        assert_eq!(p.update(&mut b, W, |x| x + 5), 42);
        assert_eq!(p.word(W), 47);
        assert_eq!(b.broken, 1);
        assert!(!p.store_conditional(&mut a, W, 7));
        // A `cas` that fails writes the old value back: a store too.
        let (mut p, mut a) = reserved();
        assert_eq!(p.update(&mut b, W, |x| x), 42);
        assert!(!p.store_conditional(&mut a, W, 7));
    }

    /// Each run or device store over the reserved word breaks it, though
    /// it writes the trytes already there (zeros), so only the epoch can
    /// tell; a run beside it does not, and a read never does.
    #[test]
    fn runs_and_devices_break_reservations_on_words_they_touch() {
        type Act = fn(&mut PackedRam, &mut Context);
        let acts: [(&str, Act, bool); 7] = [
            (
                "copy onto its high tryte",
                |p, c| assert!(p.copy_trytes(c, PAGE, W + 1, 4, false)),
                true,
            ),
            ("fill over the whole word", |p, c| assert!(p.fill_trytes(c, W - 1, 3, 0)), true),
            ("fill onto its low tryte", |p, c| assert!(p.fill_trytes(c, W - 5, 5, 0)), true),
            ("fill beside it", |p, c| assert!(p.fill_trytes(c, W + 2, 9, 1)), false),
            ("block read of its page", |p, _| p.dma_page_in(2, &[0; PAGE as usize]), true),
            ("block read of another", |p, _| p.dma_page_in(3, &[0; PAGE as usize]), false),
            ("read of it", |p, _| assert!(p.read_trytes::<3>(W - 1, 1, |_| {})), false),
        ];
        for (what, act, breaks) in acts {
            let (mut p, a) = reserved_over(0);
            let mut b = Context::new(-1);
            act(&mut p, &mut b);
            assert_eq!(p.holds_reservation(&a), !breaks, "{what}");
            assert_eq!(b.broken, u64::from(breaks && !what.starts_with("block")), "{what} counted");
        }
    }

    /// Copies, overlapping or not, up or down, whole words and parts,
    /// end as `TryteRam`'s do.
    #[test]
    fn copies_and_fills_match_tryte_ram() {
        type Run = (i64, i64, i64, bool);
        let runs: [Run; 7] = [
            (W - 20, W + 40, 17, false),
            (W - 20, W + 40, 17, true),
            (W, W + 2, 30, false), // overlapping, up
            (W + 2, W, 30, false),
            (W, W + 2, 30, true), // overlapping, down
            (W + 30, W + 31, 31, true),
            (PAGE, W + 7, 9, false),
        ];
        for (from, to, k, down) in runs {
            let (mut p, mut t) = (ram(), TryteRam::default());
            let ctx = &mut Context::new(0);
            for a in (PAGE - 50..PAGE + 50).chain(W - 60..W + 80) {
                p.store(ctx, a, 1, a % 9000);
                t.store(ctx, a, 1, a % 9000);
            }
            assert!(p.copy_trytes(ctx, from, to, k, down));
            assert!(t.copy_trytes(ctx, from, to, k, down));
            assert!(p.fill_trytes(ctx, W + 70, 5, -3));
            assert!(t.fill_trytes(ctx, W + 70, 5, -3));
            for a in W - 60..W + 80 {
                assert_eq!(p.get(a), t.get(a), "{from} to {to}, {k} down {down}: at {a}");
            }
        }
    }

    #[test]
    fn a_run_that_leaves_its_page_or_is_empty_is_refused() {
        let mut p = ram();
        let ctx = &mut Context::new(0);
        let top = W + HALF_PAGE;
        assert!(!p.copy_trytes(ctx, W, top - 2, 4, false));
        assert!(!p.fill_trytes(ctx, top - 2, 4, 1));
        assert!(!p.fill_trytes(ctx, W, 0, 1));
        assert!(!p.read_trytes::<2>(top - 2, 2, |_| {}));
        assert_eq!(p.get(top + 1), 0);
    }

    /// A fill stores the low tryte of what it is handed, as a tryte
    /// store does (tryte_store_low.rs).
    #[test]
    fn a_fill_stores_the_low_tryte() {
        let mut p = ram();
        assert!(p.fill_trytes(&mut Context::new(0), W, 4, 19_683 + 5));
        let got: Vec<i64> = (W..W + 4).map(|a| p.get(a)).collect();
        assert_eq!(got, [5; 4]);
    }

    #[test]
    fn reads_hand_their_runs_in_order() {
        let mut p = ram();
        let ctx = &mut Context::new(0);
        for a in W - 4..W + 8 {
            p.store(ctx, a, 1, a - W);
        }
        let mut got = Vec::new();
        assert!(p.read_trytes::<2>(W - 3, 4, |&[x, y]| got.push((x, y))));
        assert_eq!(got, [(-3, -2), (-1, 0), (1, 2), (3, 4)]);
        let mut zeros = 0;
        assert!(
            p.read_trytes::<3>(4 * PAGE - 1, 2, |c| zeros += c.iter().filter(|&&t| t == 0).count())
        );
        assert_eq!(zeros, 6, "a page never written reads 0");
    }

    #[test]
    fn a_block_read_and_write_round_trip_a_page() {
        let mut p = ram();
        let trytes: Vec<i16> = (0..PAGE).map(|i| (i * 7 % 19_683 - 9841) as i16).collect();
        p.dma_page_in(3, &trytes);
        let mut out = Vec::new();
        p.dma_page_out(3, &mut out);
        p.dma_page_out(4, &mut out);
        assert_eq!(out[..PAGE as usize], trytes[..]);
        assert!(out[PAGE as usize..].iter().all(|&t| t == 0), "a page never written");
        assert_eq!(out.len(), 2 * PAGE as usize);
    }

    /// As `TryteRam`: the first store to a decoded word counts once, on
    /// the RAM and on the word's page and no other, and makes the page's
    /// marks stale, not another page's; marks after it count again.
    #[test]
    fn a_store_to_decoded_code_is_one_code_write() {
        let mut p = ram();
        let ctx = &mut Context::new(0);
        // The RAM's count, then pages 2 (W's) and 3's, and pages 1 and 4's
        // summed, which nothing here writes over code.
        let counts = |p: &PackedRam| {
            let on = |page| p.code_writes_on(page);
            (p.code_writes(), on(2), on(3), on(1) + on(4))
        };
        p.mark_code(W);
        p.mark_code(W + 3);
        p.store(ctx, W - 3, 3, 1);
        assert_eq!(counts(&p), (0, 0, 0, 0), "not decoded");
        p.store(ctx, W + 1, 1, 1);
        assert_eq!(counts(&p), (1, 1, 0, 0), "a tryte of a decoded word");
        p.store(ctx, W + 3, 3, 1);
        assert_eq!(counts(&p), (1, 1, 0, 0), "its mark went with the first");
        p.mark_code(W + 12);
        p.store(ctx, W + 12, 3, 1);
        assert_eq!(counts(&p), (2, 2, 0, 0), "a decoded word");
        p.mark_code(W + 6);
        p.update(ctx, W + 6, |x| x + 1);
        assert_eq!(counts(&p), (3, 3, 0, 0), "an AMO");
        p.mark_code(W + 9);
        assert!(p.fill_trytes(ctx, W + 10, 3, 0));
        assert_eq!(counts(&p), (4, 4, 0, 0), "a run");
        p.mark_code(3 * PAGE);
        p.dma_page_in(2, &[0; PAGE as usize]);
        assert_eq!(counts(&p), (4, 4, 0, 0), "a block read of a page with no marks");
        p.dma_page_in(3, &[0; PAGE as usize]);
        assert_eq!(counts(&p), (5, 4, 1, 0), "a block read of a page with one");
        p.mark_code(W);
        p.dma_in(W + 1, [5].into_iter());
        assert_eq!(counts(&p), (6, 5, 1, 0), "a received frame");
        p.mark_code(W);
        let mut a = Context::new(1);
        p.load_reserved(&mut a, W);
        assert_eq!(counts(&p), (6, 5, 1, 0), "an lr writes no tryte");
        assert!(p.store_conditional(&mut a, W, 9));
        assert_eq!(counts(&p), (7, 6, 1, 0), "an sc");
        p.mark_code(3 * PAGE);
        p.poke(3 * PAGE + 1, 2);
        assert_eq!(counts(&p), (8, 6, 2, 0), "a loader's poke");
    }

    /// Under threads a store can load a page's `code_at` after another
    /// hart tagged it with a newer count, and the page's count itself
    /// before that hart's code write: marks newer than the count it read
    /// are current, not stale (#114, stage 5, PR 4; the JIT's lowering
    /// tests `>=` too). Set up here as such a store would see it.
    #[test]
    fn marks_newer_than_the_count_read_are_current() {
        let mut p = ram();
        let ctx = &mut Context::new(0);
        p.mark_code(W);
        p.mark_code(3 * PAGE);
        let tag = |p: &PackedRam, page: i64| {
            let pg = p.page(page).unwrap();
            pg.code_at.store(pg.writes.load(Relaxed) + 1, Relaxed);
        };
        tag(&p, 2);
        p.store(ctx, W, 3, 1);
        assert_eq!((p.code_writes(), p.code_writes_on(2)), (1, 1), "a store over the newer mark");
        tag(&p, 3);
        p.dma_page_in(3, &[0; PAGE as usize]);
        assert_eq!((p.code_writes(), p.code_writes_on(3)), (2, 1), "a block read over it");
    }
}
