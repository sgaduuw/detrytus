//! The I/O thread of a link to the outside world (`--net user` and
//! `udp:`, #192). It waits in poll(2) on the host sockets the link would
//! read or write and for the link's next timed work, does the link's
//! host-side work as it comes, and tells the machine when frames wait
//! (`Link::wake_with`), so a machine that can be told need not look on a
//! schedule.
//!
//! The link stays one synchronous `Link` behind a mutex, shared by the
//! machine and the thread: `send` does what it did, under the lock, and
//! the thread runs the host-side pass that `receive` runs when no frame
//! waits; once it runs, it makes every pass, and `receive` only takes
//! what waits. The thread starts when the machine asks the link to
//! announce its frames (parallel mode, and a live rounds run), so a
//! machine that never asks (a rounds run that is not live) works the
//! link as before, when it looks.

use std::io::ErrorKind;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixDatagram;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Instant;

use detrytus_core::net::{Link, Ready};

/// poll(2)'s events: the same on Linux and macOS.
pub const POLLIN: i16 = 0x1;
pub const POLLOUT: i16 = 0x4;
#[cfg(test)]
pub const POLLHUP: i16 = 0x10;

/// One descriptor for poll(2) to wait on, and what for: `struct pollfd`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct PollFd {
    fd: i32,
    events: i16,
    revents: i16,
}

impl PollFd {
    pub fn new(socket: &impl AsRawFd, events: i16) -> PollFd {
        PollFd { fd: socket.as_raw_fd(), events, revents: 0 }
    }

    /// The descriptor waited on.
    #[cfg(test)]
    pub fn fd(&self) -> i32 {
        self.fd
    }
}

/// `nfds_t`: an unsigned long on Linux and some others, an unsigned
/// int on macOS, the BSDs and Android.
#[cfg(any(
    target_os = "linux",
    target_os = "solaris",
    target_os = "illumos",
    target_os = "haiku",
    target_os = "hurd",
    target_os = "redox",
    target_os = "fuchsia"
))]
type Nfds = std::ffi::c_ulong;
#[cfg(not(any(
    target_os = "linux",
    target_os = "solaris",
    target_os = "illumos",
    target_os = "haiku",
    target_os = "hurd",
    target_os = "redox",
    target_os = "fuchsia"
)))]
type Nfds = std::ffi::c_uint;

/// Wait until a descriptor in `set` is ready, or `timeout` milliseconds
/// have passed (-1: no limit). An interrupted wait is a wake like any
/// other: the caller looks again.
fn wait(set: &mut [PollFd], timeout: i32) -> std::io::Result<()> {
    // `std` has no poll; declared by hand, as `socket` and `setsockopt`
    // are, rather than taking a dependency for one call.
    unsafe extern "C" {
        fn poll(fds: *mut PollFd, nfds: Nfds, timeout: i32) -> i32;
    }
    // SAFETY: poll reads and writes `set.len()` pollfds, which the slice
    // holds for the call, and only observes the descriptors. One closed
    // by another thread after the set was built is reported as POLLNVAL
    // (or, closed during the wait on Linux, does not end it); its number
    // reused, poll watches the new object. Either way the worst is a
    // wake for nothing or a wait cut short, and every close outside this
    // thread (a `receive` or `send` that ends a flow) pokes it, so it
    // builds its set again.
    if unsafe { poll(set.as_mut_ptr(), set.len() as Nfds, timeout) } < 0 {
        let e = std::io::Error::last_os_error();
        if e.kind() != ErrorKind::Interrupted {
            return Err(e);
        }
    }
    Ok(())
}

/// The milliseconds until `deadline` for poll(2), rounded up so the wait
/// never ends before the work is due (which would wake it again and
/// again until it is); -1 for no deadline.
fn timeout(deadline: Option<Instant>) -> i32 {
    deadline.map_or(-1, |d| {
        let left = d.saturating_duration_since(Instant::now());
        left.as_nanos().div_ceil(1_000_000).min(i32::MAX as u128) as i32
    })
}

/// What wakes the I/O thread: for a link's helper threads.
pub type Poke = Arc<dyn Fn() + Send + Sync>;

/// What the I/O thread asks of a link it drives.
pub trait HostSide: Link + 'static {
    /// The descriptors the next `pass` would read or write, each with
    /// what for. One it would not touch must be left out, not given no
    /// events: a hang-up is reported whatever is asked (on Linux), and an
    /// unread socket stays readable, so the thread would wake at once,
    /// again and again.
    fn interest(&self, set: &mut Vec<PollFd>);
    /// When `pass` next has timed work to do (sending again), if ever.
    fn deadline(&self) -> Option<Instant>;
    /// Move what the host side can move: read what came, write what
    /// waits, send what is due, and queue frames for the machine. What
    /// `receive` does when no frame waits.
    fn pass(&mut self);
    /// Whether frames wait, so `receive` would return one without a pass.
    fn waiting(&self) -> bool;
    /// Given once, before any frame: what a thread of the link's own
    /// calls after it hands the link something (a connect, a lookup).
    fn wake_by(&mut self, _poke: Poke) {}
}

/// A link whose host side an I/O thread drives, once the machine asks it
/// to announce its frames.
///
/// The thread calls the machine's `ready` while it holds the link's lock,
/// so `receive` finds the frame as soon as the machine is told, and a
/// frame queued before the machine asked is found by its first look. That
/// is safe only because `ready` never waits: parallel mode's sets a flag
/// and unparks a thread. A `ready` that took the machine's devices lock
/// would deadlock against a `send` that holds it and waits for this lock.
pub struct Pumped<H: HostSide> {
    shared: Arc<Shared<H>>,
    thread: Option<JoinHandle<()>>,
}

struct Shared<H> {
    link: Mutex<State<H>>,
    /// The thread waits on this end, among the link's sockets.
    wakes: UnixDatagram,
    /// Each datagram sent on this end wakes the thread. Never blocks: a
    /// full buffer means a wake is already on its way.
    pokes: Arc<UnixDatagram>,
    /// Passes the thread has made, for tests that it does not spin, and
    /// waits it has begun, for tests that it waits.
    #[cfg(test)]
    passes: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    polls: std::sync::atomic::AtomicUsize,
}

struct State<H> {
    host: H,
    ready: Option<Ready>,
    /// Set when the link is dropped: the thread ends.
    stop: bool,
}

impl<H> Shared<H> {
    /// The link, under its lock. A panic in the link on either side
    /// poisons it, and the other side then panics too: parallel mode
    /// records that as the host's failure, rather than run on with a
    /// link that has silently stopped.
    fn lock(&self) -> MutexGuard<'_, State<H>> {
        self.link.lock().expect("the network link failed on another thread")
    }

    fn poke(&self) {
        let _ = self.pokes.send(&[0]);
    }
}

impl<H: HostSide> Pumped<H> {
    pub fn new(mut host: H) -> std::io::Result<Pumped<H>> {
        let (wakes, pokes) = UnixDatagram::pair()?;
        wakes.set_nonblocking(true)?;
        pokes.set_nonblocking(true)?;
        let pokes = Arc::new(pokes);
        let end = Arc::clone(&pokes);
        host.wake_by(Arc::new(move || {
            let _ = end.send(&[0]);
        }));
        let link = Mutex::new(State { host, ready: None, stop: false });
        let shared = Shared {
            link,
            wakes,
            pokes,
            #[cfg(test)]
            passes: Default::default(),
            #[cfg(test)]
            polls: Default::default(),
        };
        Ok(Pumped { shared: Arc::new(shared), thread: None })
    }

    /// Wake the thread, if there is one, to wait on what the machine's
    /// side changed: a new socket, a write that waits, a timer.
    fn wake(&self) {
        if self.thread.is_some() {
            self.shared.poke();
        }
    }
}

/// The I/O thread: take the pokes, pass, tell the machine if frames wait,
/// then wait for the host, a poke or the next deadline. A poke that comes
/// after the pokes are taken ends the wait at once, so none is lost.
///
/// Every way out but `stop` is a panic, and every panic but one in poll(2)
/// itself comes under the lock, which poisons it; a failed poll(2) takes
/// the lock to panic. So the machine's next look fails too, and on the
/// way out the thread tells it to look: a machine that waits only for
/// announcements (an idle live run, parallel mode's device thread) would
/// otherwise wait for good.
fn pump<H: HostSide>(shared: Arc<Shared<H>>) {
    let _dying = Dying(&shared);
    let mut set = Vec::new();
    loop {
        let timeout = {
            let mut state = shared.lock();
            while shared.wakes.recv(&mut [0]).is_ok() {}
            if state.stop {
                return;
            }
            state.host.pass();
            #[cfg(test)]
            shared.passes.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if state.host.waiting()
                && let Some(ready) = &state.ready
            {
                ready();
            }
            set.clear();
            set.push(PollFd::new(&shared.wakes, POLLIN));
            state.host.interest(&mut set);
            timeout(state.host.deadline())
        };
        #[cfg(test)]
        shared.polls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if let Err(e) = wait(&mut set, timeout) {
            // Under the lock, so the machine's side sees it.
            let _state = shared.lock();
            panic!("the network link's poll failed: {e}");
        }
    }
}

/// Tells the machine, when the I/O thread panics, to look at the link,
/// which it then finds failed. Made first, so dropped last, after the
/// thread's own hold on the lock.
struct Dying<'a, H>(&'a Shared<H>);

impl<H> Drop for Dying<'_, H> {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            return;
        }
        let state = self.0.link.lock().unwrap_or_else(PoisonError::into_inner);
        let ready = state.ready.clone();
        drop(state);
        if let Some(ready) = ready {
            ready();
        }
    }
}

impl<H: HostSide> Link for Pumped<H> {
    fn send(&mut self, frame: &[u8]) {
        self.shared.lock().host.send(frame);
        self.wake();
    }

    /// With the thread running, a look takes only what waits: the thread
    /// makes every pass, and announces what it queues. A pass here as
    /// well, and the poke it needs, cost more than the frame (a look every
    /// 1,000 rounds while a hart runs). A frame taken may let the thread
    /// read again (a full queue), so taking one wakes it.
    fn receive(&mut self) -> Option<Vec<u8>> {
        let mut state = self.shared.lock();
        if self.thread.is_none() {
            return state.host.receive();
        }
        if !state.host.waiting() {
            return None;
        }
        let frame = state.host.receive();
        drop(state);
        self.shared.poke();
        frame
    }

    fn may_receive(&self) -> bool {
        self.shared.lock().host.may_receive()
    }

    /// Starts the I/O thread. False only if it cannot start: the machine
    /// then looks on its schedule.
    fn wake_with(&mut self, ready: Ready) -> bool {
        let mut state = self.shared.lock();
        state.ready = Some(ready);
        if self.thread.is_none() {
            let shared = Arc::clone(&self.shared);
            let spawn = std::thread::Builder::new().name("net-link".into()).spawn(|| pump(shared));
            match spawn {
                Ok(thread) => self.thread = Some(thread),
                Err(_) => {
                    state.ready = None;
                    return false;
                }
            }
        }
        true
    }
}

impl<H: HostSide> Drop for Pumped<H> {
    /// Stops the thread and waits for it, so the link's sockets close
    /// now, with the link (a forwarded port can be listened on again).
    fn drop(&mut self) {
        let Some(thread) = self.thread.take() else { return };
        self.shared.link.lock().unwrap_or_else(PoisonError::into_inner).stop = true;
        self.shared.poke();
        let _ = thread.join();
    }
}

#[cfg(test)]
impl<H: HostSide> Pumped<H> {
    /// Passes the thread has made.
    pub fn passes(&self) -> usize {
        self.shared.passes.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Whether the thread waits in poll(2), or is about to, with no poke
    /// to take: only what a test does next can wake it then (or a
    /// deadline). Under the lock, so the thread is not mid-pass; it takes
    /// its pokes under the lock too, so an untaken one shows here.
    pub fn idle(&self) -> bool {
        let _state = self.shared.lock();
        let passes = self.shared.passes.load(std::sync::atomic::Ordering::Relaxed);
        let polls = self.shared.polls.load(std::sync::atomic::Ordering::Relaxed);
        polls == passes && testing::events_now(&self.shared.wakes, POLLIN) == 0
    }

    /// Whether frames wait where `receive` takes them without a pass.
    pub fn waiting(&self) -> bool {
        self.shared.lock().host.waiting()
    }

    /// Look at or change the link, under its lock.
    pub fn with<T>(&self, f: impl FnOnce(&mut H) -> T) -> T {
        f(&mut self.shared.lock().host)
    }
}

/// For the links' tests of their I/O threads.
#[cfg(test)]
pub mod testing {
    use std::sync::mpsc::{Receiver, channel};
    use std::time::{Duration, Instant};

    use super::*;

    /// How long a test waits for what must come before it fails.
    pub const GIVE_UP: Duration = Duration::from_secs(10);

    /// `link` on its I/O thread, which announces frames on the channel
    /// returned.
    pub fn pumped<H: HostSide>(link: H) -> (Pumped<H>, Receiver<()>) {
        let mut link = Pumped::new(link).expect("a socket pair");
        let (tell, told) = channel();
        assert!(link.wake_with(Arc::new(move || {
            let _ = tell.send(());
        })));
        (link, told)
    }

    /// Wait until the link announces a frame and the frame waits where
    /// `receive` takes it without a pass. An announcement made before the
    /// test took the frames it was for is passed over.
    pub fn announced<H: HostSide>(link: &Pumped<H>, told: &Receiver<()>) {
        let end = Instant::now() + GIVE_UP;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            told.recv_timeout(left).expect("a frame announced in time");
            if link.waiting() {
                return;
            }
        }
    }

    /// Wait until `done` holds, failing after `GIVE_UP`.
    pub fn until(what: &str, mut done: impl FnMut() -> bool) {
        let end = Instant::now() + GIVE_UP;
        while !done() {
            assert!(Instant::now() < end, "{what}: not in time");
            std::thread::yield_now();
        }
    }

    /// Wait until the thread has done what it was woken for and waits
    /// with nothing to wake it (`Pumped::idle`), so what the test does next
    /// is the only thing that can.
    pub fn settled<H: HostSide>(link: &Pumped<H>) {
        until("the thread waits with nothing to do", || link.idle());
    }

    /// The passes the thread makes over `window` in which nothing happens:
    /// a thread that spins makes thousands.
    pub fn passes_while_quiet<H: HostSide>(link: &Pumped<H>, window: Duration) -> usize {
        let before = link.passes();
        std::thread::sleep(window);
        link.passes() - before
    }

    /// What poll(2) reports for `socket` at once, asked for `events`.
    pub fn events_now(socket: &impl AsRawFd, events: i16) -> i16 {
        let mut set = [PollFd::new(socket, events)];
        wait(&mut set, 0).expect("poll");
        set[0].revents
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::testing::{GIVE_UP, pumped, settled};
    use super::*;

    /// A host side whose first pass after a frame is sent panics, as a bug
    /// in the link's host-side work would. (Failing on the second pass, as
    /// first written, raced: `settled` holds before the thread's first
    /// pass, which could then take the send's poke and never fail.)
    #[derive(Default)]
    struct FailsAfterASend {
        sent: bool,
    }

    impl Link for FailsAfterASend {
        fn send(&mut self, _: &[u8]) {
            self.sent = true;
        }
        fn receive(&mut self) -> Option<Vec<u8>> {
            None
        }
        fn may_receive(&self) -> bool {
            true
        }
    }

    impl HostSide for FailsAfterASend {
        fn interest(&self, _: &mut Vec<PollFd>) {}
        fn deadline(&self) -> Option<Instant> {
            None
        }
        fn pass(&mut self) {
            assert!(!self.sent, "the host side failed");
        }
        fn waiting(&self) -> bool {
            false
        }
    }

    /// A host side that counts the looks that reach it: `receive` with
    /// nothing waiting, which is a pass on the machine's side.
    #[derive(Default)]
    struct Counted {
        looks: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl Link for Counted {
        fn send(&mut self, _: &[u8]) {}
        fn receive(&mut self) -> Option<Vec<u8>> {
            self.looks.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            None
        }
        fn may_receive(&self) -> bool {
            true
        }
    }

    impl HostSide for Counted {
        fn interest(&self, _: &mut Vec<PollFd>) {}
        fn deadline(&self) -> Option<Instant> {
            None
        }
        fn pass(&mut self) {}
        fn waiting(&self) -> bool {
            false
        }
    }

    #[test]
    fn a_look_at_a_link_its_thread_drives_leaves_the_host_side_to_it() {
        let looks = Arc::default();
        let (mut link, _told) = pumped(Counted { looks: Arc::clone(&looks) });
        settled(&link);
        assert_eq!(link.receive(), None);
        let passed = looks.load(std::sync::atomic::Ordering::Relaxed);
        assert_eq!(passed, 0, "the machine's look passed over the host side");
        assert!(link.idle(), "the machine's look woke the thread");
    }

    #[test]
    fn a_link_thread_that_fails_tells_the_machine() {
        let (mut link, told) = pumped(FailsAfterASend::default());
        settled(&link);
        link.send(&[0; 60]); // wakes the thread: its next pass panics
        told.recv_timeout(GIVE_UP).expect("the machine was told the link failed");
        let look = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| link.receive()));
        assert!(look.is_err(), "the look finds the failure");
    }
}
