//! The compiled code that harts share (#203): by physical page, a set
//! of blocks, their visit counts and what compiles them. A hart looks a
//! page's set up, visits a key in it, and the visit that makes the key
//! hot claims it: that hart compiles, under the set's lock, and
//! publishes the block, while other harts find the set busy and
//! interpret. A set whose page was written is retired: unlinked from the
//! store, so the page's next set starts empty, and its blocks released.
//! A block is freed with the last `Arc` to it, so a hart still running
//! it keeps it alive.
//!
//! Generic over the block and the per-set compile state, so Miri runs
//! it with stand-ins and no Cranelift (`cargo miri test -p detrytus-jit
//! --lib store::tests::`).
//!
//! Lock order: a shard's lock, then a set's. A shard's lock is never
//! taken while a set's is held.

use std::hash::{BuildHasher, BuildHasherDefault};
use std::mem;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};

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
    /// The store's count of blocks.
    blocks: Arc<AtomicUsize>,
}

struct Inner<B, K> {
    /// Once set, nothing is found or compiled here again.
    retired: bool,
    /// By key; `None` where nothing compiles.
    blocks: FastMap<Key, Option<Arc<B>>>,
    /// Visits to each key not yet compiled.
    visits: FastMap<Key, u32>,
    /// What compiles the set's blocks: kept from claim to claim, and
    /// freed with the set, not when it is retired.
    kit: K,
}

/// What a visit to a key found.
pub(crate) enum Visit<'a, B, K> {
    /// The key's block, or `None`: nothing compiles there.
    Found(Option<Arc<B>>),
    /// Not yet hot.
    Cold,
    /// Another hart holds the set: interpret this time.
    Busy,
    /// The set was retired: look the page's set up again.
    Retired,
    /// This visit made the key hot: compile it, then publish or decline.
    Claim(Claim<'a, B, K>),
}

/// A key claimed for compiling, holding its set's lock.
pub(crate) struct Claim<'a, B, K> {
    inner: MutexGuard<'a, Inner<B, K>>,
    blocks: &'a AtomicUsize,
    /// The key claimed.
    key: Key,
}

impl<B, K: Default> Store<B, K> {
    pub(crate) fn new(hot: u32) -> Self {
        Store {
            hot,
            shards: (0..SHARDS).map(|_| Mutex::default()).collect(),
            blocks: Arc::default(),
        }
    }

    pub(crate) fn hot(&self) -> u32 {
        self.hot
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
                    kit: K::default(),
                }),
                blocks: Arc::clone(&self.blocks),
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

    /// Retire every set, as a `fence.i` drops all code.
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
}

impl<B, K> PageSet<B, K> {
    /// Count a visit to `key`, and find its block or claim it.
    pub(crate) fn visit(&self, key: Key) -> Visit<'_, B, K> {
        let mut inner = match self.inner.try_lock() {
            Ok(inner) => inner,
            Err(TryLockError::WouldBlock) => return Visit::Busy,
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        };
        if inner.retired {
            return Visit::Retired;
        }
        if let Some(block) = inner.blocks.get(&key) {
            return Visit::Found(block.clone());
        }
        let seen = inner.visits.entry(key).or_default();
        *seen += 1;
        if *seen < self.hot {
            return Visit::Cold;
        }
        Visit::Claim(Claim { inner, blocks: &self.blocks, key })
    }

    /// Mark the set retired and uncount its blocks; their `Arc`s are
    /// returned, for the caller to drop once its locks are released.
    fn close(&self) -> FastMap<Key, Option<Arc<B>>> {
        let mut inner = lock(&self.inner);
        inner.retired = true;
        inner.visits = FastMap::default();
        let blocks = mem::take(&mut inner.blocks);
        self.blocks.fetch_sub(blocks.values().flatten().count(), Relaxed);
        blocks
    }
}

impl<B, K> Claim<'_, B, K> {
    /// The set's compile state, kept from claim to claim.
    pub(crate) fn kit(&mut self) -> &mut K {
        &mut self.inner.kit
    }

    /// Keep `block` at the key claimed, or that nothing compiles there,
    /// and release the set.
    pub(crate) fn publish(mut self, block: Option<B>) -> Option<Arc<B>> {
        let block = block.map(Arc::new);
        if block.is_some() {
            self.blocks.fetch_add(1, Relaxed);
        }
        let key = self.key;
        self.inner.visits.remove(&key);
        let old = self.inner.blocks.insert(key, block.clone());
        debug_assert!(old.is_none(), "a claimed key has no block");
        block
    }

    /// Release the set without publishing: the key's next visit claims
    /// it again.
    pub(crate) fn decline(self) {}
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
        let Visit::Claim(claim) = set.visit((page, page)) else { panic!("hot is 1: claims") };
        assert!(claim.publish(Some(Payload::new(drops))).is_some());
        set
    }

    /// Visit until the set's lock is free: a test's own visits race only
    /// each other, and each must count once.
    fn visit_once<B, K>(set: &PageSet<B, K>, key: (i64, i64)) -> Visit<'_, B, K> {
        loop {
            match set.visit(key) {
                Visit::Busy => thread::yield_now(),
                seen => return seen,
            }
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
        assert_eq!(store.hot(), 3);
        let set = store.set(5, || 0);
        let key = (5, 6);
        let claims = thread::scope(|s| {
            let visitors: Vec<_> = (0..3)
                .map(|_| {
                    s.spawn(|| match visit_once(&set, key) {
                        Visit::Claim(claim) => {
                            assert_eq!(claim.publish(Some(9)).as_deref(), Some(&9));
                            1
                        }
                        Visit::Cold => 0,
                        _ => panic!("neither cold nor a claim"),
                    })
                })
                .collect();
            visitors.into_iter().map(|v| v.join().unwrap()).sum::<u32>()
        });
        assert_eq!(claims, 1);
        assert!(matches!(set.visit(key), Visit::Found(Some(b)) if *b == 9));
        assert_eq!(store.blocks(), 1);
    }

    #[test]
    fn a_busy_set_declines() {
        let store: Store<u64, u32> = Store::new(1);
        let set = store.set(5, || 0);
        let Visit::Claim(mut claim) = set.visit((5, 6)) else { panic!("hot is 1: claims") };
        *claim.kit() += 1;
        thread::scope(|s| {
            let other = s.spawn(|| matches!(set.visit((5, 7)), Visit::Busy));
            assert!(other.join().unwrap(), "a claimed set is busy");
        });
        claim.decline();
        // Declined, the key is claimed again, and the kit was kept.
        let Visit::Claim(mut claim) = set.visit((5, 6)) else { panic!("declined: claims again") };
        assert_eq!(*claim.kit(), 1);
        assert!(claim.publish(None).is_none());
        assert!(matches!(set.visit((5, 6)), Visit::Found(None)));
        assert_eq!(store.blocks(), 0);
    }

    #[test]
    fn a_retired_set_answers_retired() {
        let store: Store<u64, ()> = Store::new(3);
        let old = store.set(5, || 0);
        assert!(matches!(old.visit((5, 6)), Visit::Cold));
        assert!(store.retire(&old));
        assert!(matches!(old.visit((5, 6)), Visit::Retired));
        let new = store.set(5, || 1);
        assert!(!Arc::ptr_eq(&old, &new));
        assert_eq!(new.writes, 1);
        assert!(matches!(new.visit((5, 6)), Visit::Cold));
    }

    #[test]
    fn retire_unlinks_only_the_set_it_was_given() {
        let store: Store<u64, ()> = Store::new(3);
        let s1 = store.set(5, || 0);
        assert!(store.retire(&s1));
        let s2 = store.set(5, || 1);
        assert!(!store.retire(&s1));
        assert!(Arc::ptr_eq(&store.set(5, || 2), &s2));
        assert!(matches!(s2.visit((5, 6)), Visit::Cold));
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
                let Visit::Found(Some(block)) = set.visit((5, 5)) else { panic!("published") };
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
                let Visit::Found(Some(block)) = five.visit((5, 5)) else { panic!("published") };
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
        assert!(matches!(five.visit((5, 5)), Visit::Retired));
        assert!(matches!(six.visit((6, 6)), Visit::Retired));
        assert!(!Arc::ptr_eq(&store.set(5, || 0), &five));
        assert_eq!(store.blocks(), 0);
    }
}
