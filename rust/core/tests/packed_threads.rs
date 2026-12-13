//! Threads racing on one `PackedRam` (#114, stage 2): what parallel mode
//! will rely on, shown on whatever host runs the tests. Each thread is a
//! hart with its own `Context` and its own clone of an `Arc<PackedRam>`,
//! which is a `Ram` too (packed.rs).
//!
//! The counts are fixed, so what each test asserts does not depend on how
//! the threads interleave; only how likely a broken layout is to be
//! caught does. Each test was seen to fail against a broken variant of
//! packed.rs (CONTEXT.md, #114 stage 2, PR 3).

use std::hint::spin_loop;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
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
    const STORES: i64 = 100_000;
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

/// A word store is one host store: a hart reading the word while another
/// stores it, by each way a whole word is stored, sees the old word or
/// the new one, never trytes of both.
#[test]
fn readers_never_see_a_word_half_stored() {
    const STORES: i64 = 150_000;
    const A: i64 = word(1_000, -2_000, 3_000);
    const B: i64 = word(-1_000, 2_000, -3_000);
    let ram = Arc::new(PackedRam::new(5));
    let (mut ram0, ctx0) = (Arc::clone(&ram), &mut Context::new(9));
    ram0.store(ctx0, W, 3, A);
    // Sources for the copies, on another page.
    let (from_a, from_b) = (W + PAGE, W + PAGE + 3);
    ram0.store(ctx0, from_a, 3, A);
    ram0.store(ctx0, from_b, 3, B);
    let done = AtomicBool::new(false);
    let reads = harts(3, &ram, |h, mut ram, mut ctx| {
        if h == 0 {
            // Set by a return or a panic: a writer that stops lets the
            // readers stop too.
            let _done = Stopped(&done);
            for i in 0..STORES {
                let (v, from) = if i % 2 == 0 { (B, from_b) } else { (A, from_a) };
                match i % 6 / 2 {
                    0 => ram.store(&mut ctx, W, 3, v),
                    1 => _ = ram.update(&mut ctx, W, |_| v),
                    _ => assert!(ram.copy_trytes(&mut ctx, from - 1, W - 1, 3, false)),
                }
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

/// Counters made by `lr`/`sc` retried until it succeeds, and by an
/// atomic add, on neighbouring words: every increment counts once.
#[test]
fn lr_sc_and_amoadd_counters_sum_exactly() {
    const HARTS: i64 = 4;
    const ADDS: i64 = 25_000;
    let (by_sc, by_add) = (W, W + 3);
    let ram = Arc::new(PackedRam::new(5));
    let retries = harts(HARTS, &ram, |_, mut ram, mut ctx| {
        let mut retries = 0_u64;
        for _ in 0..ADDS {
            loop {
                let v = ram.load_reserved(&mut ctx, by_sc);
                if ram.store_conditional(&mut ctx, by_sc, v + 1) {
                    break;
                }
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
/// A broken `cas` can also store 1 over a release, and then no hart
/// holds the lock and none can take it. The 20-second bound on the wait
/// only turns that hang into a failure: it asserts nothing a correct
/// lock could miss, since one is held for a few accesses, or for as long
/// as its holder's thread is descheduled.
#[test]
fn a_cas_lock_lets_one_hart_in_at_a_time() {
    const HARTS: i64 = 4;
    const TURNS: i64 = 10_000;
    const GIVE_UP: Duration = Duration::from_secs(20);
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
/// counts each store in another word. Hart 0 reserves the
/// word, reads the count, waits until it has gone up by two and makes
/// its `sc`, which must fail. The count is read and added to by atomic
/// updates (SeqCst read-modify-writes), so the store before the second
/// addition comes after the `lr` and before the `sc`, in any host's
/// ordering, whatever the timing.
#[test]
fn a_store_between_lr_and_sc_breaks_it_even_of_the_same_value() {
    const WINDOWS: i64 = 2_000;
    // A fill or a tryte store of 5 stores this word's value too.
    const V: i64 = word(5, 5, 5);
    let (count, from) = (W + PAGE, W + PAGE + 3);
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
                ram.update(&mut ctx, count, |n| n + 1);
                i += 1;
            }
            return;
        }
        for window in 0..WINDOWS {
            assert_eq!(ram.load_reserved(&mut ctx, W), V);
            let seen = ram.update(&mut ctx, count, |n| n);
            while ram.update(&mut ctx, count, |n| n) < seen + 2 {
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

/// Harts that first touch a page at the same moment all keep their
/// stores: the directory installs one page however many race for it
/// (`installed`, packed.rs). Each round the harts store, together, each
/// to its own word of a page none has touched; then every store is
/// checked. No assertion inside the rounds, so a failing hart cannot
/// leave the others waiting at the barrier.
#[test]
fn harts_first_touching_a_page_together_keep_their_stores() {
    const HARTS: i64 = 4;
    const PAGES: i64 = 300;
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
