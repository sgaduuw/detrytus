//! `--net` and `--mac`: what the network device's link is
//! (docs/platform.md, The network device). `loop` hands every frame back;
//! `user` reaches the host's network through address translation in user
//! space (`nat.rs`);
//! `udp:LOCAL,PEER` carries each frame as one UDP datagram between a
//! local port and a peer, which may be another detrytus, a QEMU
//! `-netdev dgram` or `socket,udp=` backend, or a bridge to the host's
//! network.

use std::collections::VecDeque;
use std::io::ErrorKind;
use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};

use detrytus_core::net::{FRAME_MAX, Link, Loopback};

use crate::program::strerror;
use crate::{Fail, NO_INPUT, usage};

/// The link `--net` names, opened when the run starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NetSpec {
    Loopback,
    User,
    Udp { local: String, peer: String },
}

impl NetSpec {
    pub fn parse(value: Option<String>) -> Result<NetSpec, Fail> {
        let bad = || usage("--net takes loop, user or udp:LOCAL,PEER");
        let value = value.ok_or_else(bad)?;
        if value == "loop" {
            return Ok(NetSpec::Loopback);
        }
        if value == "user" {
            return Ok(NetSpec::User);
        }
        let (local, peer) =
            value.strip_prefix("udp:").and_then(|v| v.split_once(',')).ok_or_else(bad)?;
        if local.is_empty() || peer.is_empty() {
            return Err(bad());
        }
        Ok(NetSpec::Udp { local: endpoint(local), peer: endpoint(peer) })
    }

    /// Open the link, with `forwards` (host port, machine port) for a
    /// user link.
    pub fn open(&self, forwards: &[(u16, u16)]) -> Result<Box<dyn Link>, Fail> {
        match self {
            NetSpec::Loopback => Ok(Box::new(Loopback::default())),
            NetSpec::User => {
                let mut link = crate::nat::UserLink::new();
                for &(host, guest) in forwards {
                    link.forward(host, guest).map_err(|e| {
                        Fail::new(format!("--forward {host}:{guest}: {}", strerror(&e)), NO_INPUT)
                    })?;
                }
                pumped(link)
            }
            NetSpec::Udp { local, peer } => pumped(UdpLink::open(local, peer)?),
        }
    }
}

/// A link to the outside world, with an I/O thread to announce its
/// frames once the machine asks (`pump.rs`).
#[cfg(unix)]
fn pumped(link: impl crate::pump::HostSide) -> Result<Box<dyn Link>, Fail> {
    let link = crate::pump::Pumped::new(link)
        .map_err(|e| Fail::new(format!("--net: {}", strerror(&e)), NO_INPUT))?;
    Ok(Box::new(link))
}

/// Without poll(2), the machine looks on its schedule.
#[cfg(not(unix))]
fn pumped(link: impl Link + 'static) -> Result<Box<dyn Link>, Fail> {
    Ok(Box::new(link))
}

/// A bare port means one on this host.
fn endpoint(text: &str) -> String {
    if text.bytes().all(|b| b.is_ascii_digit()) { format!("127.0.0.1:{text}") } else { text.into() }
}

/// `--forward HOST:GUEST`: two ports, neither 0.
pub fn parse_forward(value: Option<String>) -> Result<(u16, u16), Fail> {
    let bad = || usage("--forward takes HOST:GUEST, two ports, as 2323:23");
    let value = value.ok_or_else(bad)?;
    let (host, guest) = value.split_once(':').ok_or_else(bad)?;
    let port = |p: &str| p.parse::<u16>().ok().filter(|&p| p != 0).ok_or_else(bad);
    Ok((port(host)?, port(guest)?))
}

/// `--mac` as six octets in hexadecimal, separated by colons.
pub fn parse_mac(value: Option<String>) -> Result<u64, Fail> {
    let bad = || usage("--mac takes six hexadecimal octets, as 02:00:00:00:00:01");
    let value = value.ok_or_else(bad)?;
    let octets: Vec<&str> = value.split(':').collect();
    if octets.len() != 6 || octets.iter().any(|o| o.len() != 2) {
        return Err(bad());
    }
    octets.iter().try_fold(0u64, |mac, o| {
        u8::from_str_radix(o, 16).map(|b| mac << 8 | b as u64).map_err(|_| bad())
    })
}

/// Frames as UDP datagrams to and from one peer. The wire loses frames
/// rather than stopping the machine: a datagram that cannot be sent is
/// dropped, as on a cable with nothing at the other end.
pub struct UdpLink {
    socket: UdpSocket,
    /// Frames read and not yet taken, oldest first: at most `QUEUE`, the
    /// rest wait in the socket, which drops what it cannot hold.
    out: VecDeque<Vec<u8>>,
}

/// The most frames read ahead of the machine: more than the device
/// holds (`RX_QUEUE`), so a look finds all it can take.
const QUEUE: usize = 64;

impl UdpLink {
    fn open(local: &str, peer: &str) -> Result<UdpLink, Fail> {
        let fail = |what: &str, e: std::io::Error| {
            Fail::new(format!("--net: {what}: {}", strerror(&e)), NO_INPUT)
        };
        let resolve = |what: &str| -> Result<SocketAddr, Fail> {
            what.to_socket_addrs()
                .map_err(|e| fail(what, e))?
                .next()
                .ok_or_else(|| Fail::new(format!("--net: {what}: no such address"), NO_INPUT))
        };
        let (local_addr, peer_addr) = (resolve(local)?, resolve(peer)?);
        let socket = UdpSocket::bind(local_addr).map_err(|e| fail(local, e))?;
        socket.connect(peer_addr).map_err(|e| fail(peer, e))?;
        socket.set_nonblocking(true).map_err(|e| fail(local, e))?;
        room_for_frames(&socket);
        Ok(UdpLink { socket, out: VecDeque::new() })
    }

    /// Read the datagrams that have come, while there is room for them.
    fn read(&mut self) {
        // One larger than a frame, so that a datagram too long to be one
        // arrives too long, and the device drops it, rather than cut down.
        let mut buf = [0u8; FRAME_MAX + 1];
        // A refused earlier send can surface here once; try past it.
        let mut errors = 0;
        while self.out.len() < QUEUE && errors < 3 {
            match self.socket.recv(&mut buf) {
                Ok(n) => self.out.push_back(buf[..n].to_vec()),
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(_) => errors += 1,
            }
        }
    }
}

/// Socket buffers that hold a few of the longest frames each way. macOS
/// and the BSDs refuse to send a datagram longer than the send buffer,
/// 9,216 octets by default on macOS, which is shorter than a frame. A
/// host that refuses a larger buffer keeps its own, and the longest
/// frames are then dropped, as a wire that cannot carry them would.
#[cfg(unix)]
fn room_for_frames(socket: &UdpSocket) {
    use std::os::fd::AsRawFd;
    unsafe extern "C" {
        fn setsockopt(fd: i32, level: i32, name: i32, value: *const i32, len: u32) -> i32;
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    const OPTS: (i32, i32, i32) = (1, 7, 8); // SOL_SOCKET, SO_SNDBUF, SO_RCVBUF
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    const OPTS: (i32, i32, i32) = (0xffff, 0x1001, 0x1002);
    let (level, send, receive) = OPTS;
    let size = (4 * FRAME_MAX) as i32;
    for name in [send, receive] {
        // SAFETY: setsockopt reads one i32 from a pointer valid for the
        // call, on a descriptor the socket owns; its result is ignored, as
        // a refused size leaves the host's own.
        unsafe { setsockopt(socket.as_raw_fd(), level, name, &size, 4) };
    }
}

#[cfg(not(unix))]
fn room_for_frames(_: &UdpSocket) {}

/// What the I/O thread waits on (`pump.rs`): the socket, while the queue
/// has room. A full queue leaves the rest in the socket until the machine
/// has taken it, and its last `receive` reads again and wakes the thread.
#[cfg(unix)]
impl crate::pump::HostSide for UdpLink {
    fn interest(&self, set: &mut Vec<crate::pump::PollFd>) {
        if self.out.len() < QUEUE {
            set.push(crate::pump::PollFd::new(&self.socket, crate::pump::POLLIN));
        }
    }

    fn deadline(&self) -> Option<std::time::Instant> {
        None
    }

    fn pass(&mut self) {
        self.read();
    }

    fn waiting(&self) -> bool {
        !self.out.is_empty()
    }
}

impl Link for UdpLink {
    fn send(&mut self, frame: &[u8]) {
        let _ = self.socket.send(frame);
    }

    fn receive(&mut self) -> Option<Vec<u8>> {
        if self.out.is_empty() {
            self.read();
        }
        self.out.pop_front()
    }

    fn may_receive(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn net_specs_parse() {
        assert_eq!(NetSpec::parse(Some("loop".into())).ok().unwrap(), NetSpec::Loopback);
        assert_eq!(NetSpec::parse(Some("user".into())).ok().unwrap(), NetSpec::User);
        assert_eq!(
            NetSpec::parse(Some("udp:5555,10.0.0.2:5556".into())).ok().unwrap(),
            NetSpec::Udp { local: "127.0.0.1:5555".into(), peer: "10.0.0.2:5556".into() }
        );
        for bad in ["", "tap0", "udp:5555", "udp:,5556", "udp:5555,"] {
            assert!(NetSpec::parse(Some(bad.into())).is_err(), "{bad}");
        }
    }

    #[test]
    fn macs_parse() {
        assert_eq!(parse_mac(Some("02:00:00:00:00:2a".into())).ok().unwrap(), 0x02_00_00_00_00_2a);
        for bad in ["02:00:00:00:00", "02:00:00:00:00:0g", "2:00:00:00:00:01:"] {
            assert!(parse_mac(Some(bad.into())).is_err(), "{bad}");
        }
    }

    #[test]
    fn two_udp_links_carry_frames_both_ways() {
        let a_port = UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let b_port = UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let (a, b) = (format!("127.0.0.1:{a_port}"), format!("127.0.0.1:{b_port}"));
        let mut left = UdpLink::open(&a, &b).ok().unwrap();
        let mut right = UdpLink::open(&b, &a).ok().unwrap();
        left.send(&[1, 2, 3]);
        right.send(&[4, 5]);
        let wait = |link: &mut UdpLink| {
            for _ in 0..200 {
                if let Some(f) = link.receive() {
                    return f;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            panic!("no frame");
        };
        assert_eq!(wait(&mut right), vec![1, 2, 3]);
        assert_eq!(wait(&mut left), vec![4, 5]);
        assert_eq!(left.receive(), None);
        // The longest frame, a page, longer than macOS sends by default.
        let page: Vec<u8> = (0..FRAME_MAX).map(|i| (i % 251) as u8).collect();
        left.send(&page);
        assert_eq!(wait(&mut right), page);
    }

    /// The UDP link on its I/O thread (`pump.rs`, #192).
    #[cfg(unix)]
    mod pumped {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        use std::sync::mpsc::channel;
        use std::time::Duration;

        use detrytus_core::net::Ready;
        use detrytus_parallel::{Ended, Parallel};

        use super::*;
        use crate::pump::testing::{
            GIVE_UP, announced, events_now, passes_while_quiet, pumped, settled, until,
        };
        use crate::pump::{POLLIN, Pumped};

        /// A UDP link on a port of its own, and a socket as its peer.
        fn link_and_peer() -> (UdpLink, UdpSocket) {
            let peer = UdpSocket::bind("127.0.0.1:0").unwrap();
            let link = UdpLink::open("127.0.0.1:0", &peer.local_addr().unwrap().to_string());
            let link = link.ok().unwrap();
            peer.connect(link.socket.local_addr().unwrap()).unwrap();
            (link, peer)
        }

        #[test]
        fn a_frame_from_the_peer_is_announced() {
            let (link, peer) = link_and_peer();
            let (mut link, told) = pumped(link);
            settled(&link);
            peer.send(&[1, 2, 3]).unwrap();
            announced(&link, &told);
            assert_eq!(link.receive(), Some(vec![1, 2, 3]));
        }

        #[test]
        fn frames_that_wait_before_the_machine_asks_are_found_and_announced() {
            let (mut link, peer) = link_and_peer();
            peer.send(&[4, 5]).unwrap();
            until("the frame read", || {
                link.read();
                !link.out.is_empty()
            });
            let mut link = Pumped::new(link).unwrap();
            let (tell, told) = channel();
            assert!(link.wake_with(Arc::new(move || {
                let _ = tell.send(());
            })));
            announced(&link, &told);
            assert_eq!(link.receive(), Some(vec![4, 5]));
        }

        #[test]
        fn a_full_queue_leaves_the_rest_in_the_socket_until_taken() {
            let (link, peer) = link_and_peer();
            let sent = QUEUE + 6;
            for i in 0..sent {
                peer.send(&[i as u8; 20]).unwrap();
            }
            let (mut link, _told) = pumped(link);
            until("a full queue", || link.with(|udp| udp.out.len() == QUEUE));
            settled(&link);
            let unread = link.with(|udp| events_now(&udp.socket, POLLIN) & POLLIN != 0);
            assert!(unread, "the rest waits in the socket");
            let passes = passes_while_quiet(&link, Duration::from_millis(100));
            assert!(passes <= 1, "{passes} passes with the queue full");
            let mut got = Vec::new();
            until("every frame taken", || {
                got.extend(std::iter::from_fn(|| link.receive()));
                got.len() >= sent
            });
            assert!(got.iter().enumerate().all(|(i, f)| f == &[i as u8; 20]), "in order");
        }

        /// Hart 0 arms a receive buffer and sleeps in `wfi`; the frame's
        /// length is its exit code.
        const WFI: &str = r#"
        .equ  POWER, -39366
        .equ  DATA, 19683
        .equ  IRQ, -255879
        .equ  CLAIM, -3
        .equ  ENABLE3, 27
        .equ  NET, -314928
        .equ  RX_ADDR, 3
        .equ  RX_SIZE, 6
        .equ  RX_COMMAND, 9
        .equ  RX_STATUS, 12
        .equ  RX_LEN, 15
        li    s1, NET
        li    t0, 0t+00           # ie trit 2: an external interrupt ends a wfi
        csrw  mie, t0
        li    s0, IRQ
        li    t0, 1
        sw    t0, ENABLE3(s0)
        li    t0, DATA
        sw    t0, RX_ADDR(s1)
        li    t0, 100
        sw    t0, RX_SIZE(s1)
        li    t0, 1
        sw    t0, RX_COMMAND(s1)
1:      wfi
        lw    t0, CLAIM(s0)
        beqz  t0, 1b
        lw    t0, RX_STATUS(s1)
        bnez  t0, fail
        lw    a0, RX_LEN(s1)
        li    t6, POWER
        sw    a0, 0(t6)
fail:   li    t6, POWER
        li    a0, -1
        sw    a0, 0(t6)
"#;

        /// A link that counts the looks made at it before its frame came.
        struct Counted<L> {
            link: L,
            came: Arc<AtomicBool>,
            early: Arc<AtomicUsize>,
        }

        impl<L: Link> Link for Counted<L> {
            fn send(&mut self, frame: &[u8]) {
                self.link.send(frame);
            }
            fn receive(&mut self) -> Option<Vec<u8>> {
                if !self.came.load(Ordering::Acquire) {
                    self.early.fetch_add(1, Ordering::Relaxed);
                }
                self.link.receive()
            }
            fn may_receive(&self) -> bool {
                self.link.may_receive()
            }
            fn wake_with(&mut self, ready: Ready) -> bool {
                self.link.wake_with(ready)
            }
        }

        /// End to end, in parallel mode, as rust/parallel/tests/guests.rs's
        /// `the_device_thread_looks_at_a_link_when_it_announces_a_frame_for_a_hart_in_wfi`
        /// but with a real link: the peer's datagram comes 5 ms after the
        /// buffer is armed, five scheduled looks' worth. The link announces
        /// it, so the only look before it is the one at the start.
        #[test]
        fn parallel_mode_looks_at_a_udp_link_only_when_it_announces() {
            let (link, peer) = link_and_peer();
            let came = Arc::new(AtomicBool::new(false));
            let early = Arc::new(AtomicUsize::new(0));
            let link = Pumped::new(link).unwrap();
            let link = Counted { link, came: Arc::clone(&came), early: Arc::clone(&early) };
            let image = detrytus_asm::assemble(WFI, None).expect("assembles");
            let mut m = Parallel::new(10, 1958, 1);
            for (&addr, &tryte) in &image.trytes {
                m.bus().poke(addr, tryte);
            }
            m.bus().net.link = Some(Box::new(link));
            let (tx, rx) = channel();
            std::thread::spawn(move || {
                let report = m.run_with(|tend| {
                    while tend.devices(|bus| bus.net.armed.is_none()) == Some(true) {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    std::thread::sleep(Duration::from_millis(5));
                    came.store(true, Ordering::Release);
                    peer.send(&(1..=20).collect::<Vec<u8>>()).unwrap();
                });
                let _ = tx.send(report);
            });
            let report = rx.recv_timeout(GIVE_UP).expect("the run ended in time");
            assert_eq!(report.ended, Ended::Exit(20));
            let early = early.load(Ordering::Relaxed);
            assert_eq!(early, 1, "looked at {early} times before the frame came, not once");
        }
    }
}
