//! The compiled code that harts share (#203): by physical page, a set
//! of blocks, their visit counts and what compiles them. A hart looks a
//! page's set up, visits a key in it, and the visit that makes the key
//! hot claims it: that hart compiles, outside the set's lock, and
//! publishes the block. A visit to a key being compiled waits for it,
//! and finds the block; visits to the page's other keys go on. A set
//! whose page was written is retired: unlinked from the store, so the
//! page's next set starts empty, and its blocks released. A block is
//! freed with the last `Arc` to it, so a hart still running it keeps it
//! alive.
//!
//! Generic over the block and the per-set compile state, so Miri runs
//! it with stand-ins and no Cranelift (`cargo miri test -p detrytus-jit
//! --lib store::tests::`).
//!
//! Lock order: a shard's lock, then a set's. A shard's lock is never
//! taken while a set's is held, and no visit waits while it holds a
//! shard's. A set's lock is held only to look up, count, claim, publish
//! and retire, and to take or put in its compile state, never to
//! compile or to make that state.

use std::hash::{BuildHasher, BuildHasherDefault};
use std::mem;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use detrytus_core::fastmap::{FastHasher, FastMap};

/// Shards of the store's map, so harts on different pages rarely wait
/// for each other.
const SHARD_BITS: u32 = 6;
const SHARDS: usize = 1 << SHARD_BITS;

/// The hash's top bits a map's control tag takes (hashbrown's).
const TAG_BITS: u32 = 7;

/// A block's key: (virtual pc, physical address).
type Key = (i64, i64);

/// A shard's sets, by physical page.
type Sets<B, K> = FastMap<i64, Arc<PageSet<B, K>>>;

/// The page sets, by physical page, sharded.
pub(crate) struct Store<B, K> {
    /// Visits before code at a key is claimed for compiling.
    hot: u32,
    shards: Box<[Mutex<Sets<B, K>>]>,
    /// Compiled blocks in live sets: counted on publish, uncounted when
    /// their set is retired. Shared with every set, which a `Claim`
    /// publishes through.
    blocks: Arc<AtomicUsize>,
}

/// One physical page's code.
pub(crate) struct PageSet<B, K> {
    pub page: i64,
    /// The page's count of code writes when the set was made.
    pub writes: u64,
    /// The store's `hot`.
    hot: u32,
    inner: Mutex<Inner<B, K>>,
    /// Notified when a key's compile ends, published or not, and when
    /// the set is retired: what a visit to a key being compiled waits on.
    done: Condvar,
    /// The store's count of blocks.
    blocks: Arc<AtomicUsize>,
    /// Visits that have waited, for tests to know a visit is waiting.
    #[cfg(test)]
    waited: AtomicUsize,
}

struct Inner<B, K> {
    /// Once set, nothing is found or compiled here again.
    retired: bool,
    /// By key; `None` where nothing compiles.
    blocks: FastMap<Key, Option<Arc<B>>>,
    /// Visits to each key not yet compiled.
    visits: FastMap<Key, u32>,
    /// Keys claimed and being compiled: neither published nor declined.
    compiling: FastMap<Key, ()>,
    /// What compiles the set's blocks: kept from claim to claim, and
    /// freed with the set, not when it is retired.
    kit: K,
}

/// What a visit to a key found.
pub(crate) enum Visit<B, K> {
    /// The key's block, or `None`: nothing compiles there.
    Found(Option<Arc<B>>),
    /// Not yet hot: the key's count of visits, this one included.
    Cold(u32),
    /// The set was retired: look the page's set up again.
    Retired,
    /// This visit made the key hot: compile it, then publish or decline.
    Claim(Claim<B, K>),
}

/// A key claimed for compiling. It holds no lock: visits to the key wait
/// until it is published, declined or dropped, which a panic mid-compile
/// does too, so none is left waiting.
pub(crate) struct Claim<B, K> {
    set: Arc<PageSet<B, K>>,
    /// The key claimed.
    key: Key,
    /// Not yet published: its `Drop` gives the key up.
    open: bool,
}

impl<B, K: Default> Store<B, K> {
    pub(crate) fn new(hot: u32) -> Self {
        Store {
            hot,
            shards: (0..SHARDS).map(|_| Mutex::default()).collect(),
            blocks: Arc::default(),
        }
    }

    fn shard(&self, page: i64) -> MutexGuard<'_, Sets<B, K>> {
        // FxHash's high bits are its well mixed ones, but the top 7 are
        // the control tag the shard's own map probes by (hashbrown's,
        // under `HashMap`): a shard picked by those would hold pages
        // whose tags all but match, and every probe would compare keys.
        // The bits just below the tag are as well mixed.
        let hash = BuildHasherDefault::<FastHasher>::default().hash_one(page);
        let below_tag = hash >> (u64::BITS - TAG_BITS - SHARD_BITS);
        lock(&self.shards[below_tag as usize & (SHARDS - 1)])
    }

    /// The page's current set, or a new one made with `writes()`, read
    /// under the shard's lock so no newer set can be linked meanwhile.
    pub(crate) fn set(&self, page: i64, writes: impl FnOnce() -> u64) -> Arc<PageSet<B, K>> {
        let mut shard = self.shard(page);
        let set = shard.entry(page).or_insert_with(|| {
            Arc::new(PageSet {
                page,
                writes: writes(),
                hot: self.hot,
                inner: Mutex::new(Inner {
                    retired: false,
                    blocks: FastMap::default(),
                    visits: FastMap::default(),
                    compiling: FastMap::default(),
                    kit: K::default(),
                }),
                done: Condvar::new(),
                blocks: Arc::clone(&self.blocks),
                #[cfg(test)]
                waited: AtomicUsize::new(0),
            })
        });
        Arc::clone(set)
    }

    /// Retire `set` if it is still its page's set: true if this call
    /// retired it. A set no longer linked was retired already, and its
    /// page's current set is left alone.
    pub(crate) fn retire(&self, set: &Arc<PageSet<B, K>>) -> bool {
        let mut shard = self.shard(set.page);
        if !shard.get(&set.page).is_some_and(|linked| Arc::ptr_eq(linked, set)) {
            return false;
        }
        shard.remove(&set.page);
        let released = set.close();
        // Blocks may be slow to free (a module each): not under the lock.
        drop(shard);
        drop(released);
        true
    }

    /// Retire every set, as a new RAM or `BLOCKS_MAX` does (a `fence.i`
    /// does not: it drops only its hart's lookaside).
    pub(crate) fn retire_all(&self) {
        for shard in &self.shards {
            let sets = mem::take(&mut *lock(shard));
            for set in sets.into_values() {
                set.close();
            }
        }
    }

    /// Compiled blocks in live sets.
    pub(crate) fn blocks(&self) -> usize {
        self.blocks.load(Relaxed)
    }

    /// Visits that make a key hot.
    pub(crate) fn hot(&self) -> u32 {
        self.hot
    }
}

impl<B, K> PageSet<B, K> {
    /// Count `visits` to `key`, a hart's since it last came here (at
    /// least 1), and find its block or claim it. A key
    /// another hart is compiling is waited for, then looked at again:
    /// found once published, claimable again once declined, or retired.
    ///
    /// The trade-off: a hart that waits is blocked for at most one
    /// compile of one key, never longer than with a store of its own,
    /// where it would have compiled the key itself. Interpreting on
    /// instead, as harts once did while a page's set was locked, left
    /// every hart on the page interpreted for the whole of the compile.
    pub(crate) fn visit(self: &Arc<Self>, key: Key, visits: u32) -> Visit<B, K> {
        let mut inner = lock(&self.inner);
        loop {
            if inner.retired {
                return Visit::Retired;
            }
            if let Some(block) = inner.blocks.get(&key) {
                return Visit::Found(block.clone());
            }
            if !inner.compiling.contains_key(&key) {
                break;
            }
            #[cfg(test)]
            self.waited.fetch_add(1, Relaxed);
            inner = self.done.wait(inner).unwrap_or_else(PoisonError::into_inner);
        }
        let seen = inner.visits.entry(key).or_default();
        *seen = seen.saturating_add(visits);
        if *seen < self.hot {
            return Visit::Cold(*seen);
        }
        inner.compiling.insert(key, ());
        Visit::Claim(Claim { set: Arc::clone(self), key, open: true })
    }

    /// Mark the set retired and uncount its blocks; their `Arc`s are
    /// returned, for the caller to drop once its locks are released.
    /// Visits waiting on a key wake, to find it retired.
    fn close(&self) -> FastMap<Key, Option<Arc<B>>> {
        let mut inner = lock(&self.inner);
        inner.retired = true;
        inner.visits = FastMap::default();
        let blocks = mem::take(&mut inner.blocks);
        self.blocks.fetch_sub(blocks.values().flatten().count(), Relaxed);
        drop(inner);
        self.done.notify_all();
        blocks
    }
}

impl<B, K> Claim<B, K> {
    /// `take` given the set's compile state, kept from claim to claim,
    /// under the set's lock: take what compiling needs, or put in what
    /// was made outside it, and compile after.
    pub(crate) fn kit<T>(&self, take: impl FnOnce(&mut K) -> T) -> T {
        take(&mut lock(&self.set.inner).kit)
    }

    /// Keep `block` at the key claimed, or that nothing compiles there,
    /// and wake the visits waiting on it. `None` if the set was retired
    /// meanwhile: nothing is kept, and the block is not to be run.
    pub(crate) fn publish(mut self, block: Option<B>) -> Option<Option<Arc<B>>> {
        self.open = false;
        let mut inner = lock(&self.set.inner);
        inner.compiling.remove(&self.key);
        if inner.retired {
            drop(inner);
            self.set.done.notify_all();
            // The block, unrun, is dropped here, outside the lock.
            return None;
        }
        let block = block.map(Arc::new);
        if block.is_some() {
            self.set.blocks.fetch_add(1, Relaxed);
        }
        inner.visits.remove(&self.key);
        let old = inner.blocks.insert(self.key, block.clone());
        debug_assert!(old.is_none(), "a claimed key has no block");
        drop(inner);
        self.set.done.notify_all();
        Some(block)
    }

    /// Give the key up unpublished: its next visit claims it again.
    pub(crate) fn decline(self) {}
}

impl<B, K> Drop for Claim<B, K> {
    fn drop(&mut self) {
        if self.open {
            lock(&self.set.inner).compiling.remove(&self.key);
            self.set.done.notify_all();
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Barrier;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    use std::thread;

    /// A stand-in for compiled code: its box is what a hart reads while
    /// it runs the block, and its drop is counted.
    struct Payload<'a> {
        code: Box<u64>,
        drops: &'a AtomicUsize,
    }

    impl<'a> Payload<'a> {
        fn new(drops: &'a AtomicUsize) -> Self {
            Payload { code: Box::new(42), drops }
        }
    }

    impl Drop for Payload<'_> {
        fn drop(&mut self) {
            self.drops.fetch_add(1, SeqCst);
        }
    }

    /// The page's set, with a block published at `(page, page)`.
    fn published<'a>(
        store: &Store<Payload<'a>, ()>,
        page: i64,
        drops: &'a AtomicUsize,
    ) -> Arc<PageSet<Payload<'a>, ()>> {
        let set = store.set(page, || 0);
        let Visit::Claim(claim) = set.visit((page, page), 1) else { panic!("hot is 1: claims") };
        assert!(claim.publish(Some(Payload::new(drops))).flatten().is_some());
        set
    }

    /// Wait until `visitor`'s visit to `set` waits on a key being
    /// compiled, so the test knows it is waiting, not yet to come; or
    /// until it has returned without waiting, for its result to fail.
    fn until_waiting<B, K, T>(set: &PageSet<B, K>, visitor: &thread::ScopedJoinHandle<'_, T>) {
        while set.waited.load(SeqCst) == 0 && !visitor.is_finished() {
            thread::yield_now();
        }
    }

    #[test]
    fn a_set_is_made_once_per_page() {
        let store: Store<u64, ()> = Store::new(3);
        let made = AtomicUsize::new(0);
        let writes = || {
            made.fetch_add(1, SeqCst);
            7
        };
        let (a, b) = thread::scope(|s| {
            let a = s.spawn(|| store.set(5, writes));
            let b = s.spawn(|| store.set(5, writes));
            (a.join().unwrap(), b.join().unwrap())
        });
        assert!(Arc::ptr_eq(&a, &b));
        assert_eq!(made.load(SeqCst), 1);
        assert_eq!((a.page, a.writes), (5, 7));
    }

    #[test]
    fn visits_reach_hot_once_and_one_thread_claims() {
        let store: Store<u64, ()> = Store::new(3);
        let set = store.set(5, || 0);
        let key = (5, 6);
        let claims = thread::scope(|s| {
            let visitors: Vec<_> = (0..3)
                .map(|_| {
                    s.spawn(|| match set.visit(key, 1) {
                        Visit::Claim(claim) => {
                            assert_eq!(claim.publish(Some(9)).flatten().as_deref(), Some(&9));
                            1
                        }
                        Visit::Cold(_) => 0,
                        _ => panic!("neither cold nor a claim"),
                    })
                })
                .collect();
            visitors.into_iter().map(|v| v.join().unwrap()).sum::<u32>()
        });
        assert_eq!(claims, 1);
        assert!(matches!(set.visit(key, 1), Visit::Found(Some(b)) if *b == 9));
        assert_eq!(store.blocks(), 1);
    }

    /// A hart brings the visits it counted on its own in one visit: they
    /// count toward `hot` as so many visits, the count is answered while
    /// the key is cold, and the visit that brings the count to `hot`
    /// claims it.
    #[test]
    fn visits_brought_together_count_as_many() {
        let store: Store<u64, ()> = Store::new(100);
        let set = store.set(5, || 0);
        let key = (5, 6);
        assert!(matches!(set.visit(key, 1), Visit::Cold(1)));
        assert!(matches!(set.visit(key, 64), Visit::Cold(65)));
        assert!(matches!(set.visit(key, 34), Visit::Cold(99)));
        let Visit::Claim(claim) = set.visit(key, 1) else { panic!("the 100th visit claims") };
        claim.decline();
        let Visit::Claim(claim) = set.visit(key, u32::MAX) else { panic!("hot still: claims") };
        claim.decline();
    }

    #[test]
    fn a_visit_to_a_key_being_compiled_waits_for_it() {
        let store: Store<u64, ()> = Store::new(1);
        let set = store.set(5, || 0);
        let Visit::Claim(claim) = set.visit((5, 6), 1) else { panic!("hot is 1: claims") };
        thread::scope(|s| {
            let waiter =
                s.spawn(|| matches!(set.visit((5, 6), 1), Visit::Found(Some(b)) if *b == 9));
            until_waiting(&set, &waiter);
            assert_eq!(claim.publish(Some(9)).flatten().as_deref(), Some(&9));
            assert!(waiter.join().unwrap(), "the waiter finds the block published");
        });
        assert_eq!(store.blocks(), 1);
    }

    #[test]
    fn other_keys_on_a_page_being_compiled_are_not_blocked() {
        let store: Store<u64, u32> = Store::new(1);
        let set = store.set(5, || 0);
        let Visit::Claim(first) = set.visit((5, 6), 1) else { panic!("hot is 1: claims") };
        first.kit(|kit| *kit += 1);
        // On another thread, so a visit that waited would hang the test
        // rather than pass it.
        let second = thread::scope(|s| s.spawn(|| set.visit((5, 7), 1)).join().unwrap());
        let Visit::Claim(second) = second else { panic!("another key: claimed at once") };
        assert_eq!(second.kit(|kit| *kit), 1, "one kit for the page's claims");
        assert!(second.publish(Some(7)).flatten().is_some());
        assert!(first.publish(Some(6)).flatten().is_some());
        assert!(matches!(set.visit((5, 6), 1), Visit::Found(Some(b)) if *b == 6));
        assert!(matches!(set.visit((5, 7), 1), Visit::Found(Some(b)) if *b == 7));
        assert_eq!(store.blocks(), 2);
    }

    #[test]
    fn a_claim_dropped_unpublished_wakes_its_waiters() {
        let store: Store<u64, u32> = Store::new(1);
        let set = store.set(5, || 0);
        let Visit::Claim(claim) = set.visit((5, 6), 1) else { panic!("hot is 1: claims") };
        claim.kit(|kit| *kit += 1);
        thread::scope(|s| {
            let waiter = s.spawn(|| {
                // Woken, the key is not being compiled and has no block:
                // the waiter's own visit claims it, with the kit kept.
                let Visit::Claim(claim) = set.visit((5, 6), 1) else { panic!("claims once woken") };
                assert_eq!(claim.kit(|kit| *kit), 1);
                assert!(claim.publish(None).is_some_and(|b| b.is_none()));
            });
            until_waiting(&set, &waiter);
            // As a compile that panicked leaves it: dropped, unpublished.
            drop(claim);
            waiter.join().unwrap();
        });
        assert!(matches!(set.visit((5, 6), 1), Visit::Found(None)));
        assert_eq!(store.blocks(), 0);
    }

    #[test]
    fn a_retire_during_a_compile_wakes_waiters_and_drops_the_publish() {
        let drops = AtomicUsize::new(0);
        let store: Store<Payload<'_>, ()> = Store::new(1);
        let set = store.set(5, || 0);
        let Visit::Claim(claim) = set.visit((5, 5), 1) else { panic!("hot is 1: claims") };
        thread::scope(|s| {
            let waiter = s.spawn(|| matches!(set.visit((5, 5), 1), Visit::Retired));
            until_waiting(&set, &waiter);
            assert!(store.retire(&set));
            assert!(waiter.join().unwrap(), "the waiter finds the set retired");
        });
        assert!(claim.publish(Some(Payload::new(&drops))).is_none(), "nothing kept");
        assert_eq!(drops.load(SeqCst), 1, "the block, unrun, dropped");
        assert_eq!(store.blocks(), 0);
        assert!(matches!(set.visit((5, 5), 1), Visit::Retired));
    }

    #[test]
    fn a_retired_set_answers_retired() {
        let store: Store<u64, ()> = Store::new(3);
        let old = store.set(5, || 0);
        assert!(matches!(old.visit((5, 6), 1), Visit::Cold(_)));
        assert!(store.retire(&old));
        assert!(matches!(old.visit((5, 6), 1), Visit::Retired));
        let new = store.set(5, || 1);
        assert!(!Arc::ptr_eq(&old, &new));
        assert_eq!(new.writes, 1);
        assert!(matches!(new.visit((5, 6), 1), Visit::Cold(_)));
    }

    #[test]
    fn retire_unlinks_only_the_set_it_was_given() {
        let store: Store<u64, ()> = Store::new(3);
        let s1 = store.set(5, || 0);
        assert!(store.retire(&s1));
        let s2 = store.set(5, || 1);
        assert!(!store.retire(&s1));
        assert!(Arc::ptr_eq(&store.set(5, || 2), &s2));
        assert!(matches!(s2.visit((5, 6), 1), Visit::Cold(_)));
    }

    #[test]
    fn retired_code_is_freed_after_the_last_holder() {
        let drops = AtomicUsize::new(0);
        let store = Store::new(1);
        let set = published(&store, 5, &drops);
        let holding = Barrier::new(2);
        let retired = Barrier::new(2);
        thread::scope(|s| {
            s.spawn(|| {
                let Visit::Found(Some(block)) = set.visit((5, 5), 1) else { panic!("published") };
                holding.wait();
                let mut sum = 0;
                for _ in 0..8 {
                    sum += *block.code;
                }
                retired.wait();
                sum += *block.code;
                assert_eq!(sum, 9 * 42);
                assert_eq!(drops.load(SeqCst), 0, "held: not freed");
                drop(block);
                assert_eq!(drops.load(SeqCst), 1, "the last holder frees it");
            });
            s.spawn(|| {
                holding.wait();
                assert!(store.retire(&set));
                retired.wait();
            });
        });
        assert_eq!(store.blocks(), 0);
    }

    #[test]
    fn retire_all_retires_every_set() {
        let held = AtomicUsize::new(0);
        let free = AtomicUsize::new(0);
        let store = Store::new(1);
        let five = published(&store, 5, &held);
        let six = published(&store, 6, &free);
        assert_eq!(store.blocks(), 2);
        let holding = Barrier::new(2);
        let retired = Barrier::new(2);
        thread::scope(|s| {
            s.spawn(|| {
                let Visit::Found(Some(block)) = five.visit((5, 5), 1) else { panic!("published") };
                holding.wait();
                let mut sum = 0;
                for _ in 0..8 {
                    sum += *block.code;
                }
                retired.wait();
                sum += *block.code;
                assert_eq!(sum, 9 * 42);
                assert_eq!(held.load(SeqCst), 0, "held: not freed");
                drop(block);
                assert_eq!(held.load(SeqCst), 1, "the last holder frees it");
            });
            s.spawn(|| {
                holding.wait();
                store.retire_all();
                retired.wait();
            });
        });
        assert_eq!(free.load(SeqCst), 1, "no holder: freed at once");
        assert!(matches!(five.visit((5, 5), 1), Visit::Retired));
        assert!(matches!(six.visit((6, 6), 1), Visit::Retired));
        assert!(!Arc::ptr_eq(&store.set(5, || 0), &five));
        assert_eq!(store.blocks(), 0);
    }
}
