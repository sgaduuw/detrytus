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
use detrytus_core::net::{Buffer, Loopback, Sending, net_addr};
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

/// A tryte store in compiled code that clears the epoch a `wrs` sleeper
/// holds wakes it at once too: the compiled store clears it in place
/// and tells the Port (`JitMemory::cleared`), which wakes as
/// `after_store` does (#114, stage 5, PR 4). The first store, to
/// another word of the page, goes through the core and shows compiled
/// code the page; the second is the compiled one. Not under Miri: Miri
/// runs no compiled code.
#[cfg(not(miri))]
#[test]
fn a_compiled_store_that_clears_an_epoch_wakes_a_wrs_sleeper() {
    use detrytus_jit::Jit;
    let image = detrytus_asm::assemble(
        "        li    t0, 19683\n        li    t1, 5\n\
         under:  st    t1, 30(t0)\n        st    t1, 1(t0)\n        wfi\n",
        None,
    )
    .expect("assembles");
    let mut m = Parallel::new(2, 1, 2);
    for (&addr, &tryte) in &image.trytes {
        m.bus().poke(addr, tryte);
    }
    let shared = Arc::clone(&m.shared);
    let woke = sleeper(&shared, 0, 19683);
    let mut port = Port::new(Arc::clone(&shared), Fpu::default());
    let mut hart = Hart::new(1);
    while hart.pc != image.labels["under"] as i64 {
        hart.step(&mut port).expect("the setup runs");
    }
    let mut jit = Jit::<Port>::with_threshold(1);
    assert_eq!(jit.run(&mut hart, &mut port, 3), 2, "the stores ran compiled");
    woke.wakes("the compiled store woke the sleeper");
}

/// The page pointers a Port gives compiled code (`JitMemory::ram_page`),
/// modelled without the JIT so that Miri can judge them, as
/// detrytus-core's tests/packed_jit_pointers.rs does for one thread
/// (#114, stage 5, PR 4). Two Ports on one RAM give one id and one
/// pointer a page. This hart uses the pointer as compiled code does,
/// with its accesses as Relaxed atomics, the instructions it emits
/// (port.rs, the impl's SAFETY): a load, and a tryte store by
/// compare-and-swap that clears the epoch. Meanwhile another hart's
/// Port, moved to a thread of its own, stores to the same words. Under
/// Miri a pointer some access or move invalidated, or a race, is
/// undefined behaviour; natively, the end checks that neither side
/// lost the other's trytes.
#[test]
fn page_pointers_a_port_gives_compiled_code_stay_good_while_other_harts_store() {
    use detrytus_core::accel::JitMemory;
    use std::sync::atomic::AtomicU64;
    use std::sync::atomic::Ordering::{Relaxed, SeqCst};
    const N: i64 = if cfg!(miri) { 20 } else { 2000 };
    // Word 3,280 is the one centred on 19,683, page 1's centre.
    const CENTRE: usize = 3280;
    let m = Parallel::new(2, 1, 2);
    let shared = Arc::clone(&m.shared);
    let mut a = Port::new(Arc::clone(&shared), Fpu::default());
    let mut b = Port::new(Arc::clone(&shared), Fpu::default());
    assert_eq!(a.ram_id(), b.ram_id(), "one RAM, one id");
    let kept = a.ram_page(1, None).expect("a RAM page").cast::<AtomicU64>();
    assert_eq!(b.ram_page(1, Some(1)).map(<*mut u8>::cast), Some(kept), "one page, one pointer");
    assert!(a.ram_page(0, None).is_none() && a.ram_page(3, None).is_none(), "not RAM");
    let other = thread::spawn(move || {
        let mut ctx = Context::new(1);
        for i in 0..N {
            b.write(&mut ctx, 19_682, 1, i).unwrap();
            b.write(&mut ctx, 19_686, 3, i).unwrap();
            b.load_reserved(&mut ctx, 19_683).unwrap();
        }
        b
    });
    // SAFETY: the words are in the page kept points to, which lives as
    // long as the RAM, which `shared` keeps.
    let word = |k: usize| unsafe { &*kept.add(CENTRE + k) };
    let lane = |w: u64, l: u32| ((w << (64 - LANE * (l + 1))) as i64) >> (64 - LANE);
    const LANE: u32 = detrytus_core::packed::jit::LANE;
    let mut seen = 0;
    for i in 0..N {
        let w = word(0);
        let mut old = w.load(Relaxed);
        loop {
            let at = 2 * LANE;
            let new = (old & detrytus_core::packed::jit::TRYTE_BITS & !(0x7fff << at))
                | ((i as u64 & 0x7fff) << at);
            match w.compare_exchange(old, new, SeqCst, SeqCst) {
                Ok(_) => break,
                Err(now) => old = now,
            }
        }
        seen = seen.max(lane(word(1).load(Relaxed), 0));
    }
    let mut b = other.join().unwrap();
    assert!(seen < N, "a word the other hart stored: {seen}");
    let mut ctx = Context::new(0);
    for port in [&mut a, &mut b] {
        assert_eq!(port.read(&mut ctx, 19_682, 1, Access::Load), Ok(N - 1), "the Port's tryte");
        assert_eq!(port.read(&mut ctx, 19_684, 1, Access::Load), Ok(N - 1), "the pointer's tryte");
    }
    assert_eq!(lane(word(0).load(Relaxed), 0), N - 1, "the Port's tryte, through the pointer");
    assert_eq!(lane(word(1).load(Relaxed), 0), N - 1, "the Port's word, through the pointer");
    drop(m);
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

/// A parallel machine's devices count host microseconds, so `realistic`
/// is parallel mode's figures there, not rounds mode's (#192 PR 4): a
/// one-block command takes 30 us, not 1,100, and a send of the smallest
/// frame 6 us, not 114. No run has begun, so the host's clock reads 0.
#[test]
fn a_parallel_machine_takes_parallel_mode_s_figures() {
    const TX_ADDR: i64 = -12;
    const TX_LEN: i64 = -9;
    const TX_COMMAND: i64 = -6;
    let mut m = Parallel::new(2, 1, 1);
    m.bus().latency = detrytus_core::latency::DeviceLatency::Realistic; // as threads.rs assigns the parsed word
    m.bus().block.disk = Some(Box::new(MemoryDisk::new(1)));
    m.bus().net.link = Some(Box::new(Loopback::default()));
    poke_word(&mut m, 19683, 2); // the scatter list: page 2
    let shared = Arc::clone(&m.shared);
    let mut port = Port::new(Arc::clone(&shared), Fpu::default());
    let ctx = &mut Context::new(0);
    let block = detrytus_core::block::block_addr;
    port.write(ctx, block(0), 3, 19683).unwrap(); // LIST
    port.write(ctx, block(-3), 3, 1).unwrap(); // COUNT
    port.write(ctx, block(3), 3, BLOCK_READ).unwrap(); // COMMAND
    port.write(ctx, net_addr(TX_ADDR), 3, 19683).unwrap();
    port.write(ctx, net_addr(TX_LEN), 3, 14).unwrap();
    port.write(ctx, net_addr(TX_COMMAND), 3, detrytus_core::net::NET_SEND).unwrap();
    let d = shared.lock();
    assert_eq!(d.bus.now, 0, "the host's clock before the run");
    assert_eq!(d.bus.block.done_at(), Some(30), "a one-block command");
    assert_eq!(d.bus.net.done_at(), Some(6), "a send of 14 octets");
}

/// `--device-latency none` is one microsecond under threads too, and the
/// command line's assignment of the word leaves the figures parallel mode's.
#[test]
fn none_in_a_parallel_machine_is_one_microsecond() {
    use detrytus_core::latency::DeviceLatency;
    const TX_ADDR: i64 = -12;
    const TX_LEN: i64 = -9;
    const TX_COMMAND: i64 = -6;
    let mut m = Parallel::new(2, 1, 1);
    m.bus().block.disk = Some(Box::new(MemoryDisk::new(1)));
    m.bus().net.link = Some(Box::new(Loopback::default()));
    m.bus().latency = DeviceLatency::Dropped;
    poke_word(&mut m, 19683, 2);
    let shared = Arc::clone(&m.shared);
    let mut port = Port::new(Arc::clone(&shared), Fpu::default());
    let ctx = &mut Context::new(0);
    let block = detrytus_core::block::block_addr;
    port.write(ctx, block(0), 3, 19683).unwrap();
    port.write(ctx, block(-3), 3, 1).unwrap();
    port.write(ctx, block(3), 3, BLOCK_READ).unwrap();
    port.write(ctx, net_addr(TX_ADDR), 3, 19683).unwrap();
    port.write(ctx, net_addr(TX_LEN), 3, 14).unwrap();
    port.write(ctx, net_addr(TX_COMMAND), 3, detrytus_core::net::NET_SEND).unwrap();
    let d = shared.lock();
    assert_eq!(d.bus.block.done_at(), Some(1), "a block command under none");
    assert_eq!(d.bus.net.done_at(), Some(1), "a send under none");
}

/// A send finishing is a look at the link: a frame sent over the
/// loopback link fills the armed buffer in the same catch-up that ends
/// the send, long before the link's next scheduled look, so a loopback
/// round trip waits for no look (#192).
#[test]
fn a_send_that_finishes_is_followed_by_a_look_at_the_link() {
    let mut m = Parallel::new(2, 1, 1);
    m.bus().net.link = Some(Box::new(Loopback::default()));
    let shared = Arc::clone(&m.shared);
    let mut d = shared.lock();
    shared.catch_up(&mut d, 0);
    assert!(d.next_poll > 5, "the next scheduled look is after the send ends");
    d.bus.net.arm(Buffer { addr: 19683, size: 100 });
    d.bus.net.begin_send(Sending { frame: (1..=20).collect(), done_at: 5 });
    shared.catch_up(&mut d, 5);
    assert!(d.bus.net.tx_finished, "the send finished");
    assert!(d.bus.net.armed.is_none(), "the frame came back into the buffer");
    assert_eq!(d.bus.peek(19683 + 19, 1).unwrap(), 20, "the frame's last octet");
}

/// A link that announces its frames, with one already waiting when the
/// machine asks it to (`Link::wake_with`): there was no `ready` to call
/// when that frame came, so nothing will announce it.
struct WaitingBeforeAsked {
    frame: Option<Vec<u8>>,
}

impl detrytus_core::net::Link for WaitingBeforeAsked {
    fn send(&mut self, _: &[u8]) {}
    fn receive(&mut self) -> Option<Vec<u8>> {
        self.frame.take()
    }
    fn may_receive(&self) -> bool {
        true
    }
    fn wake_with(&mut self, _ready: detrytus_core::net::Ready) -> bool {
        true
    }
}

/// A frame that waits on an announcing link before the machine starts
/// listening is looked at by the first catch-up, not left until the
/// link's next announcement or the guest's next send (#192).
#[test]
fn a_frame_waiting_before_the_link_is_asked_to_announce_is_looked_at() {
    let mut m = Parallel::new(2, 1, 1);
    m.bus().net.link = Some(Box::new(WaitingBeforeAsked { frame: Some((1..=20).collect()) }));
    let shared = Arc::clone(&m.shared);
    let mut d = shared.lock();
    shared.listen(&mut d, &thread::current());
    d.bus.net.arm(Buffer { addr: 19683, size: 100 });
    shared.catch_up(&mut d, 0);
    assert!(d.bus.net.armed.is_none(), "the frame that waited came into the buffer");
}

/// A link that announces its frames is never looked at on a schedule,
/// so the device thread plans no wake for one: with nothing else due it
/// sleeps until told, rather than waking for a look it will not make
/// (`next_poll` stays where it was, so a planned look would be due at
/// once, every time).
#[test]
fn an_idle_machine_with_an_announcing_link_plans_no_wake() {
    let mut m = Parallel::new(2, 1, 1);
    m.bus().net.link = Some(Box::new(WaitingBeforeAsked { frame: None }));
    let shared = Arc::clone(&m.shared);
    let mut d = shared.lock();
    shared.listen(&mut d, &thread::current());
    shared.catch_up(&mut d, 5_000);
    assert_eq!(d.next_event(), i64::MAX, "nothing is due");
}

/// A link whose `wake_with` panics.
struct PanicsWhenAsked;

impl detrytus_core::net::Link for PanicsWhenAsked {
    fn send(&mut self, _: &[u8]) {}
    fn receive(&mut self) -> Option<Vec<u8>> {
        None
    }
    fn may_receive(&self) -> bool {
        true
    }
    fn wake_with(&mut self, _ready: detrytus_core::net::Ready) -> bool {
        panic!("a link bug")
    }
}

/// The link's own code runs when the run asks it to announce, under the
/// devices' lock and outside every thread's guard: a panic there must
/// still end the run with its message, as any thread's panic does, and
/// leave no thread of the machine running.
#[test]
fn a_link_that_panics_when_asked_to_announce_ends_the_run() {
    let mut m = Parallel::new(1, 1, 1);
    m.bus().net.link = Some(Box::new(PanicsWhenAsked));
    let report = within(move || m.run());
    match report.ended {
        Ended::Host(what) => assert!(what.contains("a link bug"), "{what}"),
        other => panic!("ended {other:?}"),
    }
}

/// A hart in `wrs` whose word another hart stores to while it is still
/// looking wakes without parking its thread: the look before the park
/// (`sleep_with`'s poll, #201) sees the reservation gone. The poll here
/// is far longer than the store's delay, so the test does not depend on
/// the host's timing; a park panics. Not under Miri: the assembler reads
/// the working directory, which Miri's isolation refuses.
#[cfg(not(miri))]
#[test]
fn a_hart_in_wrs_sees_a_store_while_it_looks_and_never_parks() {
    let image = detrytus_asm::assemble(
        "        li    t0, 19683\n        lr    t1, (t0)\n        wrs   zero\n",
        None,
    )
    .expect("assembles");
    let mut m = Parallel::new(2, 1, 2);
    for (&addr, &tryte) in &image.trytes {
        m.bus().poke(addr, tryte);
    }
    let shared = Arc::clone(&m.shared);
    within(move || {
        let mut port = Port::new(Arc::clone(&shared), Fpu::default());
        let mut hart = Hart::new(0);
        while !hart.waiting() {
            hart.step(&mut port).expect("the setup runs");
        }
        assert!(hart.watching(), "in wrs, watching its word");
        let storer = Arc::clone(&shared);
        let other = thread::spawn(move || {
            thread::sleep(Duration::from_millis(20));
            let mut port = Port::new(storer, Fpu::default());
            port.update(&mut Context::new(1), 19683, |_| 7).unwrap();
        });
        let parked = |_| panic!("the hart parked while it should still look");
        assert!(sleep_with(&shared, &mut hart, &port, Duration::from_secs(10), parked));
        other.join().unwrap();
        assert!(!hart.waiting(), "woken");
    });
}

/// Only `wrs` looks before it parks; `wfi`, which mostly waits long,
/// parks at once (`poll_for`, #201). Not under Miri: the assembler reads
/// the working directory, which Miri's isolation refuses.
#[cfg(not(miri))]
#[test]
fn only_wrs_looks_before_it_parks() {
    let image = detrytus_asm::assemble(
        "        li    t0, 19683\n        lr    t1, (t0)\n        wrs   zero\n        wfi\n",
        None,
    )
    .expect("assembles");
    let mut m = Parallel::new(2, 1, 1);
    for (&addr, &tryte) in &image.trytes {
        m.bus().poke(addr, tryte);
    }
    let shared = Arc::clone(&m.shared);
    let mut port = Port::new(Arc::clone(&shared), Fpu::default());
    let mut hart = Hart::new(0);
    while !hart.waiting() {
        hart.step(&mut port).expect("the setup runs");
    }
    assert_eq!(poll_for(&hart), POLL_WRS, "wrs looks");
    port.update(&mut Context::new(0), 19683, |_| 7).unwrap();
    assert!(sleep_with(&shared, &mut hart, &port, Duration::ZERO, |_| panic!("parked")));
    while !hart.waiting() {
        hart.step(&mut port).expect("on to wfi");
    }
    assert!(!hart.watching(), "in wfi");
    assert_eq!(poll_for(&hart), Duration::ZERO, "wfi does not");
}
