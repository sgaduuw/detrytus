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

mod litmus;
// One hart and no threads, so Miri adds nothing; and the assembler
// reads the working directory, which Miri's isolation refuses.
#[cfg(not(miri))]
mod mapping;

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
