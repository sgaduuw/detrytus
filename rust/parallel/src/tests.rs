//! The halt's rules, which no guest program can see the moment of: the
//! first outcome wins, nothing reaches a device after it, and a thread
//! that panics halts the machine. Guest-level tests of parallel mode
//! are in tests/guests.rs, where programs can be assembled.

use std::sync::mpsc;
use std::time::Duration;

use super::*;
use detrytus_core::block::{MemoryDisk, Transfer};
use detrytus_core::bus::{Access, BusError, CONSOLE_OUT};
use detrytus_core::isa;
use detrytus_core::memory::Context;
use detrytus_core::net::net_addr;
use detrytus_core::trits::{TRYTE_MOD, TRYTE_TRITS, low};

/// How long a test waits for a run: it only turns a hang into a failure.
const GIVE_UP: Duration = Duration::from_secs(20);

/// Run `f` on a thread of its own and wait for it at most `GIVE_UP`.
fn within<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx.recv_timeout(GIVE_UP).expect("the run ended in time")
}

/// Put `word` at the word address `at`, low tryte first.
fn poke_word(m: &mut Parallel, at: i64, word: i64) {
    let lo = low(word, TRYTE_TRITS);
    let rest = (word - lo) / TRYTE_MOD;
    let mid = low(rest, TRYTE_TRITS);
    let hi = (rest - mid) / TRYTE_MOD;
    for (a, t) in [(at - 1, lo), (at, mid), (at + 1, hi)] {
        m.bus().poke(a, t);
    }
}

#[test]
fn after_the_first_outcome_devices_act_as_power_off_and_it_stands() {
    let m = Parallel::new(1, 1, 1);
    let shared = &m.shared;
    shared.end(Ended::Exit(3));
    let mut port = Port::new(Arc::clone(shared), Fpu::default());
    let ctx = &mut Context::new(0);
    assert_eq!(port.write(ctx, CONSOLE_OUT, 3, 'x' as i64), Err(BusError::Halt(0)));
    assert!(matches!(port.read(ctx, CONSOLE_OUT, 3, Access::Load), Err(BusError::Halt(_))));
    shared.end(Ended::Unhandled { hart: 0, cause: 1, tval: 0, pc: 0, ring: 1 });
    let d = shared.lock();
    assert!(d.bus.console.output.is_empty(), "nothing reached the console");
    assert_eq!(d.ended, Some(Ended::Exit(3)), "the first outcome stands");
    assert_ne!(shared.signals.bits(0) & HALT, 0, "the harts are told");
}

/// Hart 0 stores to a word of RAM, then loops on one `jal` for ever;
/// another thread panics once it sees the store, so hart 0 has retired
/// instructions whatever the schedule (a sleep did not, under Miri).
/// The run must end, with the panic as its outcome.
#[test]
fn a_thread_that_panics_halts_the_machine() {
    const SEEN: i64 = 19683; // RAM page 1's centre
    let mut m = Parallel::new(1, 1, 2);
    let op =
        |name, fields: &[(&str, i64)]| isa::encode(isa::by_name(name).unwrap(), fields).unwrap();
    let program = [
        op("addi", &[("rd", 5), ("rs1", 0), ("imm", 1)]),
        op("addi", &[("rd", 6), ("rs1", 0), ("imm", SEEN)]),
        op("sw", &[("rs2", 5), ("rs1", 6), ("imm", 0)]),
        op("jal", &[("rd", 0), ("imm", 0)]),
    ];
    for (at, word) in (0..).step_by(3).zip(program) {
        poke_word(&mut m, at, word);
    }
    let shared = Arc::clone(&m.shared);
    let panics = thread::spawn(move || {
        // Or until the run has ended some other way, which fails below.
        while detrytus_core::ram::Ram::word(&*shared.ram, SEEN) == 0
            && shared.lock().ended.is_none()
        {
            thread::yield_now();
        }
        guarded(&shared, "hart 1's thread", || panic!("on purpose"))
    });
    let report = within(move || m.run());
    assert!(panics.join().unwrap().is_err(), "the panic is handed back");
    match report.ended {
        Ended::Host(what) => assert!(what.contains("on purpose"), "{what}"),
        other => panic!("ended {other:?}"),
    }
    assert!(report.instret[&0] > 0, "hart 0 ran");
}

/// A hart thread that panics while it holds the devices' lock (a device
/// bug, the likeliest place for one) reports its own panic, not only
/// that the lock was poisoned.
#[test]
fn a_panic_under_the_devices_lock_reports_its_message() {
    let m = Parallel::new(1, 1, 1);
    let shared = Arc::clone(&m.shared);
    let panics = Arc::clone(&shared);
    let guarded = within(move || {
        guarded(&panics, "hart 0's thread", || {
            let _devices = panics.lock();
            panic!("a device bug")
        })
    });
    assert!(guarded.is_err(), "the panic is handed back");
    match shared.lock().ended.clone() {
        Some(Ended::Host(what)) => assert!(what.contains("a device bug"), "{what}"),
        other => panic!("ended {other:?}"),
    }
}

/// A hart sleeping in `wrs` on a thread of its own (`sleeper`).
struct Sleeper {
    woke: mpsc::Receiver<()>,
    thread: thread::JoinHandle<()>,
}

impl Sleeper {
    /// Wait up to 10 s for it to wake, failing with `why` otherwise, and
    /// for its thread to end, so that none outlives the test (Miri
    /// reports one that does).
    fn wakes(self, why: &str) {
        self.woke.recv_timeout(Duration::from_secs(10)).expect(why);
        self.thread.join().unwrap();
    }
}

/// Hart `h`, on a thread of its own, reserves the word at `addr` and
/// sleeps in `wrs` for 60 s, far past any re-check. Returns once it has
/// looked at its reservation and found it held, so whatever clears the
/// epoch next lands while it sleeps (or just before, when `held` sees
/// it).
fn sleeper(shared: &Arc<Shared>, h: i64, addr: i64) -> Sleeper {
    let (looked_tx, looked_rx) = mpsc::channel();
    let (woke_tx, woke_rx) = mpsc::channel();
    let sleeper = Arc::clone(shared);
    let thread = thread::spawn(move || {
        sleeper.signals.attach(h, thread::current());
        let mut port = Port::new(Arc::clone(&sleeper), Fpu::default());
        let mut ctx = Context::new(h);
        port.load_reserved(&mut ctx, addr).unwrap();
        let held = || {
            let held = port.holds_reservation(&ctx);
            looked_tx.send(held).unwrap();
            held
        };
        sleeper.signals.watch(h, held, || thread::park_timeout(Duration::from_secs(60)));
        let _ = woke_tx.send(());
    });
    assert!(looked_rx.recv_timeout(GIVE_UP).expect("the sleeper looked"), "its reservation held");
    Sleeper { woke: woke_rx, thread }
}

/// A store that clears the epoch a `wrs` sleeper holds wakes it at once,
/// not only at its re-check.
#[test]
fn a_store_that_clears_an_epoch_wakes_a_wrs_sleeper() {
    let m = Parallel::new(2, 1, 2);
    let shared = Arc::clone(&m.shared);
    let woke = sleeper(&shared, 0, 19683);
    let mut port = Port::new(Arc::clone(&shared), Fpu::default());
    let mut ctx = Context::new(1);
    port.update(&mut ctx, 19683, |_| 7).unwrap();
    woke.wakes("the store woke the sleeper");
}

/// A block read that lands on a word a `wrs` sleeper reserved clears its
/// epoch as a store would, and wakes it as a store does: here as the
/// device thread finishes the read.
#[test]
fn a_block_read_into_ram_wakes_a_wrs_sleeper() {
    let mut m = Parallel::new(2, 1, 1);
    m.bus().block.disk = Some(Box::new(MemoryDisk::new(1)));
    let shared = Arc::clone(&m.shared);
    let woke = sleeper(&shared, 0, 19683);
    let mut d = shared.lock();
    d.bus.block.transfer =
        Some(Transfer { command: BLOCK_READ, first: 0, pages: vec![1], done_at: 5 });
    shared.catch_up(&mut d, 5);
    assert!(d.bus.block.finished, "the read finished");
    drop(d);
    woke.wakes("the read woke the sleeper");
}

/// A frame waits for a buffer; a hart arms one over a word a `wrs`
/// sleeper reserved. The access that arms it hands it the frame (no
/// device thread runs here to do it later), and the frame landing wakes
/// the sleeper.
#[test]
fn arming_a_buffer_delivers_a_frame_that_waits_and_wakes_a_wrs_sleeper() {
    const RX_ADDR: i64 = 3;
    const RX_SIZE: i64 = 6;
    const RX_COMMAND: i64 = 9;
    let mut m = Parallel::new(2, 1, 2);
    m.bus().net.arrived.push_back((1..=20).collect());
    let shared = Arc::clone(&m.shared);
    let woke = sleeper(&shared, 0, 19683);
    let mut port = Port::new(Arc::clone(&shared), Fpu::default());
    let ctx = &mut Context::new(1);
    port.write(ctx, net_addr(RX_ADDR), 3, 19683 - 6).unwrap();
    port.write(ctx, net_addr(RX_SIZE), 3, 100).unwrap();
    port.write(ctx, net_addr(RX_COMMAND), 3, 1).unwrap();
    {
        let mut d = shared.lock();
        assert!(d.bus.net.armed.is_none(), "the buffer took the frame");
        assert_eq!(d.bus.peek(19683 + 13, 1).unwrap(), 20, "the frame's last octet");
    }
    woke.wakes("the frame woke the sleeper");
}

/// A hart plugged in while the machine runs is one a store can wake from
/// `wrs`, as the harts it was built with are.
#[test]
fn a_store_wakes_a_hot_plugged_hart_in_wrs() {
    let mut m = Parallel::new(2, 1, 1);
    m.schedule(0, Hotplug::Add(1)).unwrap();
    let shared = Arc::clone(&m.shared);
    shared.catch_up(&mut shared.lock(), 0);
    assert_eq!(shared.lock().bus.harts.state(1), harts::STOPPED, "plugged in");
    let woke = sleeper(&shared, 1, 19683);
    let mut port = Port::new(Arc::clone(&shared), Fpu::default());
    let mut ctx = Context::new(0);
    port.update(&mut ctx, 19683, |_| 7).unwrap();
    woke.wakes("the store woke the sleeper");
}

/// A device access first brings the devices to now: a hart that reads a
/// block command's STATUS after its `done_at` sees it done, though no
/// device thread has run (none runs here), as a round's `advance` does
/// before the hart steps in rounds mode.
#[test]
fn an_access_after_done_at_sees_the_block_command_finished() {
    let mut m = Parallel::new(2, 1, 1);
    m.bus().block.disk = Some(Box::new(MemoryDisk::new(1)));
    let shared = Arc::clone(&m.shared);
    let past = Instant::now().checked_sub(Duration::from_millis(10)).expect("a clock 10 ms old");
    assert!(shared.start.set(past).is_ok());
    let transfer = Transfer { command: BLOCK_READ, first: 0, pages: vec![1], done_at: 5 };
    shared.lock().bus.block.begin(transfer);
    let mut port = Port::new(Arc::clone(&shared), Fpu::default());
    let mut ctx = Context::new(0);
    let status = port.read(&mut ctx, detrytus_core::block::block_addr(6), 3, Access::Load).unwrap();
    assert_eq!(status, detrytus_core::block::BLOCK_DONE, "STATUS read 10 ms after done_at");
}

/// isa.md 5.5 rule 4, store buffering through two ports. Hart 0 stores
/// to x, then takes `lr` of y, which already carries an epoch (another
/// hart reserved it); hart 1 stores to y, then loads x. Both loads seeing
/// 0 puts hart 0's store after its `lr` in every global memory order,
/// which an `lr` with `rl` forbids. Hart 1's store clears y's epoch, so
/// `after_store` puts a full barrier between its store and its load,
/// and only hart 0's side is tested: a store to a word that a later
/// `lr` of the other hart finds an epoch in always clears it, so through
/// ports only one side of the pair can lack a barrier.
///
/// An `lr` of a word with an epoch is a plain SeqCst host load, which on
/// arm64 lets the earlier Relaxed store pass it; the Port's barrier
/// before every `lr` keeps it in order. Hart 1 writes x before each try,
/// so hart 0's store must take the line from it and lingers. Without the
/// barrier, an optimised build on an arm64 Mac ended a third to nine
/// tenths of these tries with both loads 0 (CONTEXT.md, #114 stage 3);
/// x86's store buffer allows it too, not measured. A debug build runs
/// too many instructions between the store and the load for the store
/// still to be waiting, and never showed it in 3,000,000 tries, so it
/// skips this test: run it with `cargo test --release`. Miri runs it:
/// its emulated store buffers gave both-0 in 5 of 20 tries without the
/// barrier. With the barrier no try may end both-0, so it passes on any
/// host.
#[test]
#[cfg_attr(
    all(debug_assertions, not(miri)),
    ignore = "needs an optimised build to see the reordering: cargo test --release"
)]
fn an_lr_orders_the_harts_earlier_store_before_it() {
    use std::sync::atomic::Ordering::{AcqRel, Acquire, Relaxed};
    use std::sync::atomic::{AtomicI64, AtomicU64};
    const X: i64 = 19683;
    const Y: i64 = 19683 + 3 * 27; // another host cache line
    let tries: u64 = if cfg!(miri) { 20 } else { 200_000 };
    let m = Parallel::new(2, 1, 2);
    let shared = Arc::clone(&m.shared);
    // Not `within`: the thread is joined, so none outlives the test,
    // which Miri reports.
    let (tx, rx) = mpsc::channel();
    let leader = thread::spawn(move || {
        let met = Arc::new(AtomicU64::new(0));
        let seen = Arc::new(AtomicI64::new(0));
        // Both threads arrive before either goes on: `n` arrivals in all.
        let meet = |met: &AtomicU64, n: u64| {
            met.fetch_add(1, AcqRel);
            while met.load(Acquire) < n {
                std::hint::spin_loop();
            }
        };
        let other = {
            let (shared, met, seen) = (Arc::clone(&shared), Arc::clone(&met), Arc::clone(&seen));
            thread::spawn(move || {
                let mut port = Port::new(shared, Fpu::default());
                let mut ctx = Context::new(1);
                for i in 0..tries {
                    // x's line is then this core's, so hart 0's store to
                    // it waits for it, and its `lr` may go first.
                    port.write(&mut ctx, X, 3, 0).unwrap();
                    meet(&met, 4 * i + 2);
                    port.write(&mut ctx, Y, 3, 1).unwrap();
                    let x = port.read(&mut ctx, X, 3, Access::Load).unwrap();
                    seen.store(x, Relaxed);
                    meet(&met, 4 * i + 4);
                }
            })
        };
        let mut port = Port::new(shared, Fpu::default());
        let (mut ctx, mut reserver) = (Context::new(0), Context::new(-1));
        let mut forbidden = 0;
        for i in 0..tries {
            port.write(&mut reserver, Y, 3, 0).unwrap();
            port.load_reserved(&mut reserver, Y).unwrap();
            meet(&met, 4 * i + 2);
            port.write(&mut ctx, X, 3, 1).unwrap();
            let y = port.load_reserved(&mut ctx, Y).unwrap();
            meet(&met, 4 * i + 4);
            if y == 0 && seen.load(Relaxed) == 0 {
                forbidden += 1;
            }
        }
        other.join().unwrap();
        let _ = tx.send(forbidden);
    });
    let forbidden = rx.recv_timeout(GIVE_UP).expect("the tries ended in time");
    leader.join().unwrap();
    assert_eq!(forbidden, 0, "of {tries} tries, both loads saw 0 in {forbidden}");
}
