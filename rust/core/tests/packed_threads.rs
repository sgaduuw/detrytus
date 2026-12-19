//! Threads racing on one `PackedRam` (#114, stage 2): what parallel mode
//! will rely on, shown on whatever host runs the tests, and one property
//! of this layout that it must not rely on, named as such. Each thread is
//! a hart with its own `Context` and its own clone of an
//! `Arc<PackedRam>`, which is a `Ram` too (packed.rs).
//!
//! The counts are fixed, so what each test asserts does not depend on how
//! the threads interleave; only how likely a broken layout is to be
//! caught does. Under Miri each count is cut to the tens (`miri_or`),
//! as Miri runs thousands of times slower; nothing asserted changes.
//! Each test was seen to fail against a broken variant of packed.rs
//! (CONTEXT.md, #114 stage 2, PR 3, and stage 3, PR 1).

use std::hint::spin_loop;
use std::sync::atomic::Ordering::{Relaxed, SeqCst};
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::{Duration, Instant};

use detrytus_core::bus::PAGE;
use detrytus_core::memory::Context;
use detrytus_core::packed::PackedRam;
use detrytus_core::ram::Ram;
use detrytus_core::trits::TRYTE_MOD;

/// Page 2's centre: a word's address, its middle tryte. W + 3 and W + 6
/// are the next words.
const W: i64 = 2 * PAGE;

/// How long a hart waits for another before the test fails. It only
/// turns a hang into a failure: a correct layout keeps a hart waiting
/// for a few accesses, or for as long as another hart's thread is
/// descheduled.
const GIVE_UP: Duration = Duration::from_secs(20);

/// `full`, or `cut` under Miri (CONTEXT.md, #114 stage 2, PR 3).
const fn miri_or(cut: i64, full: i64) -> i64 {
    if cfg!(miri) { cut } else { full }
}

/// The word of trytes `lo`, `mid`, `hi`.
const fn word(lo: i64, mid: i64, hi: i64) -> i64 {
    lo + mid * TRYTE_MOD + hi * TRYTE_MOD * TRYTE_MOD
}

/// Run `body` as harts 0 to n - 1, each on its own thread with its own
/// handle and context, all starting together; their results in order.
fn harts<T: Send>(
    n: i64,
    ram: &Arc<PackedRam>,
    body: impl Fn(i64, Arc<PackedRam>, Context) -> T + Sync,
) -> Vec<T> {
    let start = Barrier::new(n as usize);
    thread::scope(|s| {
        let threads: Vec<_> = (0..n)
            .map(|h| {
                let (ram, body, start) = (Arc::clone(ram), &body, &start);
                s.spawn(move || {
                    start.wait();
                    body(h, ram, Context::new(h))
                })
            })
            .collect();
        threads.into_iter().map(|t| t.join().expect("a hart panicked")).collect()
    })
}

/// #115's obligation (CONTEXT.md): a tryte store inside a packed host
/// word is an atomic update of that word, so a store to one tryte never
/// puts back an old value of its neighbour. Each hart stores its own
/// tryte of one word, by each way a tryte is stored, and finds it as it
/// left it every time.
#[test]
fn harts_storing_neighbouring_trytes_lose_no_update() {
    const STORES: i64 = miri_or(30, 100_000);
    let ram = Arc::new(PackedRam::new(5));
    let last = harts(3, &ram, |h, mut ram, mut ctx| {
        let addr = W - 1 + h;
        // A tryte for the copies, on another page, one per hart.
        let source = W + PAGE + 3 * h;
        let mut was = 0;
        for i in 1..=STORES {
            assert_eq!(ram.get(addr), was, "hart {h}, before store {i}: a neighbour's put it back");
            let t = (i * (h + 2)) % 9_841 + 1;
            match i % 4 {
                0 => ram.store(&mut ctx, addr, 1, t),
                1 => assert!(ram.fill_trytes(&mut ctx, addr, 1, t)),
                2 => ram.poke(addr, t),
                _ => {
                    ram.store(&mut ctx, source, 1, t);
                    assert!(ram.copy_trytes(&mut ctx, source, addr, 1, false));
                }
            }
            was = t;
        }
        was
    });
    for (h, t) in (0..).zip(last) {
        assert_eq!(ram.get(W - 1 + h), t, "hart {h}'s last store");
    }
}

/// Two words whose trytes all differ, and where to copy each from.
const A: i64 = word(1_000, -2_000, 3_000);
const B: i64 = word(-1_000, 2_000, -3_000);
const FROM_A: i64 = W + PAGE;
const FROM_B: i64 = W + PAGE + 3;

/// Hart 0 stores the word at W `STORES` times, A and B in turn, by
/// `write(ram, ctx, i)`; harts 1 and 2 read it, by load and by `lr`,
/// until it is done, and must find A or B every time.
fn readers_see_a_or_b(write: impl Fn(&mut Arc<PackedRam>, &mut Context, i64) + Sync) {
    const STORES: i64 = miri_or(40, 150_000);
    let ram = Arc::new(PackedRam::new(5));
    let (mut ram0, ctx0) = (Arc::clone(&ram), &mut Context::new(9));
    ram0.store(ctx0, W, 3, A);
    ram0.store(ctx0, FROM_A, 3, A);
    ram0.store(ctx0, FROM_B, 3, B);
    let done = AtomicBool::new(false);
    let reads = harts(3, &ram, |h, mut ram, mut ctx| {
        if h == 0 {
            // Set by a return or a panic: a writer that stops lets the
            // readers stop too.
            let _done = Stopped(&done);
            for i in 0..STORES {
                write(&mut ram, &mut ctx, i);
            }
            return 0;
        }
        let mut reads = 0_u64;
        while !done.load(Relaxed) {
            let v = if reads.is_multiple_of(2) {
                ram.word(W)
            } else {
                let v = ram.load_reserved(&mut ctx, W);
                ram.take_reservation(&mut ctx);
                v
            };
            assert!(v == A || v == B, "hart {h}, read {reads}: {v}, neither word");
            reads += 1;
        }
        reads
    });
    // Not asserted, as it depends on timing: that the readers read at all.
    eprintln!("reads while the writer stored: {:?}", &reads[1..]);
}

/// An aligned word is single-copy atomic (isa.md 5.5): a hart reading the
/// word while another stores it, by word store or by swap, sees the old
/// word or the new one, never trytes of both.
#[test]
fn readers_never_see_a_word_half_stored() {
    readers_see_a_or_b(|ram, ctx, i| {
        let v = if i % 2 == 0 { B } else { A };
        if i % 4 < 2 {
            ram.store(ctx, W, 3, v);
        } else {
            ram.update(ctx, W, |_| v);
        }
    });
}

/// A property of `PackedRam`, not of the machine: a block run that covers
/// a whole word stores it in one host store (`store_run`), so a reader
/// sees the old word or the new one. isa.md 5.5 makes a block operation
/// single-copy atomic per tryte only, so parallel mode and programs may
/// not rely on this; it is here to keep the layout's whole-word path one
/// store, as its doc says.
#[test]
fn a_run_covering_a_whole_word_stores_it_in_one_host_store() {
    readers_see_a_or_b(|ram, ctx, i| {
        let from = if i % 2 == 0 { FROM_B } else { FROM_A };
        assert!(ram.copy_trytes(ctx, from - 1, W - 1, 3, false));
    });
}

/// Counters made by `lr`/`sc` retried until it succeeds, and by an
/// atomic add, on neighbouring words: every increment counts once. A
/// hart's retries are bounded in time (`GIVE_UP`), which only turns a
/// hang into a failure: a correct `sc` fails only when another hart's
/// succeeded.
#[test]
fn lr_sc_and_amoadd_counters_sum_exactly() {
    const HARTS: i64 = 4;
    const ADDS: i64 = miri_or(20, 25_000);
    let (by_sc, by_add) = (W, W + 3);
    let ram = Arc::new(PackedRam::new(5));
    let retries = harts(HARTS, &ram, |h, mut ram, mut ctx| {
        let mut retries = 0_u64;
        for add in 0..ADDS {
            let since = Instant::now();
            loop {
                let v = ram.load_reserved(&mut ctx, by_sc);
                if ram.store_conditional(&mut ctx, by_sc, v + 1) {
                    break;
                }
                assert!(since.elapsed() < GIVE_UP, "hart {h}, add {add}: no sc succeeds");
                retries += 1;
            }
            ram.update(&mut ctx, by_add, |v| v + 1);
        }
        retries
    });
    eprintln!("failed scs: {retries:?}");
    assert_eq!(ram.word(by_sc), HARTS * ADDS, "the lr/sc counter");
    assert_eq!(ram.word(by_add), HARTS * ADDS, "the amoadd counter");
}

/// A lock taken by `cas` (an update that stores 1 where it finds 0) and
/// given back by a swap, as a program would with `cas` and `amoswap`: one
/// hart at a time holds it. Each holder names itself in one word and adds
/// to another by a plain load and store.
///
/// It relies on `update` being SeqCst, as `PackedRam`'s AMOs are: that
/// orders the holder's plain accesses between the `cas` that takes the
/// lock and the swap that gives it back. The ISA promises less (an AMO
/// orders other accesses only with `aq`, `rl` or a fence, isa.md 5.5), and
/// a relaxed `update` still passes every test here, so relaxing it needs
/// fences with it (CONTEXT.md).
///
/// A broken `cas` can also store 1 over a release, and then no hart
/// holds the lock and none can take it. The wait is bounded in time
/// (`GIVE_UP`), which only turns that hang into a failure.
#[test]
fn a_cas_lock_lets_one_hart_in_at_a_time() {
    const HARTS: i64 = 4;
    const TURNS: i64 = miri_or(20, 10_000);
    let (lock, count, owner) = (W, W + 3, W + 6);
    let ram = Arc::new(PackedRam::new(5));
    harts(HARTS, &ram, |h, mut ram, mut ctx| {
        for turn in 0..TURNS {
            let since = Instant::now();
            while ram.update(&mut ctx, lock, |v| if v == 0 { 1 } else { v }) != 0 {
                assert!(since.elapsed() < GIVE_UP, "hart {h}, turn {turn}: the lock was lost");
                spin_loop();
                thread::yield_now();
            }
            ram.store(&mut ctx, owner, 3, h + 1);
            let n = ram.word(count);
            ram.store(&mut ctx, count, 3, n + 1);
            assert_eq!(ram.word(owner), h + 1, "hart {h}, turn {turn}: another hart in the lock");
            ram.update(&mut ctx, lock, |_| 0);
        }
    });
    assert_eq!(ram.word(count), HARTS * TURNS);
}

/// Sets its flag when dropped, by a return or a panic: a hart that stops
/// tells the other not to wait for it.
struct Stopped<'a>(&'a AtomicBool);

impl Drop for Stopped<'_> {
    fn drop(&mut self) {
        self.0.store(true, Relaxed);
    }
}

/// isa.md 7.9: another hart's store between `lr` and `sc` makes the `sc`
/// fail, even one that stores the value already there, which only the
/// epoch can tell. A value compare-and-swap would miss it, and so would
/// a store that kept the epoch; the four tests above cannot see either,
/// since a value compare-and-swap is correct for counters and locks
/// (platform.md, Reservations).
///
/// Hart 1 stores the word's own value to it, by each way a store is
/// made, in runs of one kind so that whole windows see only one, and
/// counts each store in a host atomic of the test's own. Hart 0 reserves
/// the word, reads the count, waits until it has gone up by two and
/// makes its `sc`, which must fail. Hart 0 reads the count by adding 0,
/// a read-modify-write, and hart 1 adds 1 after each store, both SeqCst:
/// hart 1's next add synchronizes with hart 0's read, and hart 0's last
/// read with hart 1's add. So the store before the second add happens
/// after the `lr` and before the `sc`, whatever the timing, and the test
/// rests on nothing about how the RAM orders its own accesses.
#[test]
fn a_store_between_lr_and_sc_breaks_it_even_of_the_same_value() {
    const WINDOWS: i64 = miri_or(10, 2_000);
    // A fill or a tryte store of 5 stores this word's value too.
    const V: i64 = word(5, 5, 5);
    let (count, from) = (AtomicU64::new(0), W + PAGE + 3);
    let ram = Arc::new(PackedRam::new(5));
    let (mut ram0, ctx0) = (Arc::clone(&ram), &mut Context::new(9));
    ram0.store(ctx0, W, 3, V);
    ram0.store(ctx0, from, 3, V);
    let stopped = AtomicBool::new(false);
    harts(2, &ram, |h, mut ram, mut ctx| {
        let _stop = Stopped(&stopped);
        if h == 1 {
            let mut i = 0;
            while !stopped.load(Relaxed) {
                match i / 50 % 5 {
                    0 => ram.store(&mut ctx, W, 3, V),
                    1 => ram.store(&mut ctx, W + 1, 1, 5),
                    2 => assert!(ram.copy_trytes(&mut ctx, from - 1, W - 1, 3, false)),
                    3 => assert!(ram.fill_trytes(&mut ctx, W - 1, 3, 5)),
                    _ => ram.poke(W - 1, 5),
                }
                count.fetch_add(1, SeqCst);
                i += 1;
            }
            return;
        }
        for window in 0..WINDOWS {
            assert_eq!(ram.load_reserved(&mut ctx, W), V);
            let seen = count.fetch_add(0, SeqCst);
            while count.fetch_add(0, SeqCst) < seen + 2 {
                assert!(!stopped.load(Relaxed), "the storing hart stopped");
                spin_loop();
            }
            assert!(
                !ram.store_conditional(&mut ctx, W, V),
                "window {window}: the sc succeeded after another hart's store"
            );
        }
    });
}

/// A spin barrier: harts leave it as close together as the host allows,
/// where a sleeping barrier wakes them one at a time. Waiting is bounded
/// in time (`GIVE_UP`), so a hart that panicked turns into a failure, not
/// a hang.
struct Together {
    arrived: AtomicU64,
    harts: u64,
}

impl Together {
    fn new(harts: i64) -> Self {
        Together { arrived: AtomicU64::new(0), harts: harts as u64 }
    }

    /// The `n`th wait, counting from 1.
    fn wait(&self, n: u64) {
        self.arrived.fetch_add(1, SeqCst);
        let since = Instant::now();
        let mut spins = 0_u32;
        while self.arrived.load(SeqCst) < self.harts * n {
            spins = spins.wrapping_add(1);
            if spins.is_multiple_of(1 << 10) {
                assert!(since.elapsed() < GIVE_UP, "a hart never reached wait {n}");
                thread::yield_now();
            }
            spin_loop();
        }
    }
}

/// A hart that decodes a word marks it (`mark_code`), so that a store to
/// it counts as a code write and every hart drops what it decoded. A code
/// write on a page makes that page's marks stale (#203), and the first
/// mark on the page after one clears them. Harts that mark one page
/// together, right after a code write on it and while another moves its
/// count again, must not clear each other's fresh marks: a lost mark lets
/// a store over that word go unseen, and the hart runs the old code
/// (platform.md, Code written at run time).
///
/// Each round, hart 0 makes a code write on page 2, on a word of its own,
/// while every hart notes the count, as a hart's code cache does, and
/// marks its own word of page 2. Every code write here is on page 2, so
/// the RAM's count moves with the page's. Then hart 0 stores over one
/// marked word whose hart noted the count as it still is, a different
/// hart's each round where it can: that store must count. It is also the
/// code write that makes the page's marks stale for the next round.
/// Misses are counted and asserted after the rounds, so a failure cannot
/// leave a hart waiting.
#[test]
fn marks_made_together_after_a_code_write_are_all_kept() {
    const HARTS: i64 = 4;
    const ROUNDS: i64 = miri_or(10, 20_000);
    let other = W + 3 * HARTS;
    let ram = Arc::new(PackedRam::new(5));
    let noted: Vec<AtomicU64> = (0..HARTS).map(|_| AtomicU64::new(0)).collect();
    let together = Together::new(HARTS);
    let missed = harts(HARTS, &ram, |h, mut ram, mut ctx| {
        let mut missed = Vec::new();
        for r in 0..ROUNDS {
            together.wait(2 * r as u64 + 1);
            if h == 0 {
                ram.mark_code(other);
                ram.store(&mut ctx, other, 3, r);
            }
            noted[h as usize].store(ram.code_writes(), Relaxed);
            ram.mark_code(W + 3 * h);
            together.wait(2 * r as u64 + 2);
            if h != 0 {
                continue;
            }
            let now = ram.code_writes();
            // Hart 0 noted the count after the round's only other code
            // write, so some hart always qualifies.
            let k = (0..HARTS)
                .map(|i| (r + i) % HARTS)
                .find(|&k| noted[k as usize].load(Relaxed) == now)
                .unwrap_or(0);
            ram.store(&mut ctx, W + 3 * k, 3, r);
            if ram.code_writes() != now + 1 {
                missed.push((r, k));
            }
        }
        missed
    });
    let missed = &missed[0];
    assert!(
        missed.is_empty(),
        "{} of {ROUNDS} rounds lost a mark; the first (round, hart): {:?}",
        missed.len(),
        &missed[..missed.len().min(5)]
    );
}

/// Harts that first touch a page at the same moment all keep their
/// stores: the directory installs one page however many race for it
/// (`installed`, packed.rs). Each round the harts store, together, each
/// to its own word of a page none has touched; then every store is
/// checked. No assertion inside the rounds, so a failing hart cannot
/// leave the others waiting at the barrier.
#[test]
fn harts_first_touching_a_page_together_keep_their_stores() {
    const HARTS: i64 = 4;
    const PAGES: i64 = miri_or(10, 300);
    let ram = Arc::new(PackedRam::new(PAGES));
    let round = Barrier::new(HARTS as usize);
    harts(HARTS, &ram, |h, mut ram, mut ctx| {
        for p in 1..=PAGES {
            round.wait();
            ram.store(&mut ctx, p * PAGE + 3 * h, 1, h + 1);
        }
    });
    for p in 1..=PAGES {
        for h in 0..HARTS {
            assert_eq!(ram.get(p * PAGE + 3 * h), h + 1, "page {p}: hart {h}'s store was lost");
        }
    }
}
