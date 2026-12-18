//! `--net user`: the machine reaches the host's network through network
//! address translation done here, in user space, as QEMU's user
//! networking (slirp) does, so nothing needs root or a TAP device.
//!
//! The link plays a small network: the machine (10.0.0.2 by default,
//! whatever address it uses) and a gateway, 10.0.0.1, which this link
//! answers for. The gateway answers ARP and pings itself, and forwards
//! the rest to the host's own sockets:
//!
//! - **ICMP echo** goes out on a ping socket (an unprivileged ICMP
//!   datagram socket where the host allows one, else a raw socket, which
//!   needs root); with neither, pings past the gateway go unanswered.
//! - **UDP**: each port of the machine's gets a host socket; datagrams
//!   go out from it and what comes back to it comes back, from where it
//!   came.
//! - **TCP**: a connection from the machine is a host `TcpStream`. The
//!   link ends the machine's TCP itself, playing the far host: it
//!   answers the SYN once the host's connect has succeeded (a reset if
//!   it failed), acknowledges and passes on what the machine sends, and
//!   sends what the host reads, retransmitting until acknowledged.
//!
//! The gateway's own address stands for the host: what the machine sends
//! to 10.0.0.1 goes to 127.0.0.1, so `nc 10.0.0.1 8080` reaches a server
//! on the host. Nothing reaches the machine unasked, except through a
//! forwarded port (`--forward HOST:GUEST`): the link listens on the
//! host's 127.0.0.1 port HOST, and makes each connection there one from
//! the gateway to the machine's port GUEST, playing the client's side of
//! the machine's TCP.
//!
//! The gateway is also the network's DHCP server, as slirp's is: it
//! leases the machine 10.0.0.15/24, itself as the router and 10.0.0.3
//! as the name server.
//!
//! Real sockets keep real time, so the machine should run `--live`.

use std::collections::{HashMap, VecDeque};
use std::io::{ErrorKind, Read, Write};
use std::net::{
    Ipv4Addr, Shutdown, SocketAddr, SocketAddrV4, TcpListener, TcpStream, ToSocketAddrs, UdpSocket,
};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};

use detrytus_core::net::{FRAME_MAX, Link};

/// The network the link plays, and the gateway's place on it.
pub const GATEWAY: Ipv4Addr = Ipv4Addr::new(10, 0, 0, 1);
/// The name server the link plays, answering from the host's resolver.
pub const NAMESERVER: Ipv4Addr = Ipv4Addr::new(10, 0, 0, 3);
const GATEWAY_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x00, 0x00, 0xfe];
/// What the DHCP server leases: one address, the network's mask, for
/// this many seconds.
pub const LEASED: Ipv4Addr = Ipv4Addr::new(10, 0, 0, 15);
const NETMASK: Ipv4Addr = Ipv4Addr::new(255, 255, 255, 0);
const LEASE_SECS: u32 = 86400;
const DHCP_SERVER: u16 = 67;
const DHCP_CLIENT: u16 = 68;
/// Where a forwarded connection's host-side ports start, as the
/// gateway's ports in the machine's eyes.
const FORWARD_PORTS: u16 = 32768;

const ETH_ARP: u16 = 0x0806;
const ETH_IP: u16 = 0x0800;
const ICMP: u8 = 1;
const TCP: u8 = 6;
const UDP: u8 = 17;
const FIN: u8 = 1;
const SYN: u8 = 2;
const RST: u8 = 4;
const PSH: u8 = 8;
const ACK: u8 = 16;

/// The largest segment the link sends, and asks for: what a frame
/// carries past its Ethernet, IP and TCP headers.
const MSS: usize = FRAME_MAX - 14 - 20 - 20;
/// The window scale the link asks for (RFC 7323): its windows are
/// counted in units of 2^WSCALE octets when the machine scales too.
const WSCALE: u8 = 4;
/// What a TCP connection holds each way before it stops taking more:
/// the most a scaled window can offer. A machine that does not scale
/// sees at most 65,535 of it.
const BUFFER: usize = 65535 << WSCALE;
/// How long the link waits for an acknowledgment before sending again
/// (`UserLink::rto`), how many times, and how long a host connect may
/// take.
const RTO: Duration = Duration::from_millis(1000);
const TRIES: u32 = 8;
const CONNECT: Duration = Duration::from_secs(10);
/// A UDP port of the machine's keeps its host socket this long unused.
const UDP_IDLE: Duration = Duration::from_secs(120);
/// How long the forwarded ports wait after an accept failed (out of
/// descriptors, say) before the link tries them again.
const ACCEPT_RETRY: Duration = Duration::from_millis(100);

/// A DHCP message: where its options start, past the magic cookie that
/// ends the fixed part, and the message types it uses.
const DHCP_OPTIONS: usize = 240;
const DHCP_MAGIC: [u8; 4] = [99, 130, 83, 99];
const DHCPDISCOVER: u8 = 1;
const DHCPOFFER: u8 = 2;
const DHCPREQUEST: u8 = 3;
const DHCPACK: u8 = 5;
const DHCPNAK: u8 = 6;
const DHCPINFORM: u8 = 8;

pub struct UserLink {
    /// Frames for the machine, oldest first.
    out: VecDeque<Vec<u8>>,
    /// The machine's addresses, as its last packet gave them.
    guest_mac: [u8; 6],
    guest_ip: Ipv4Addr,
    ping: Option<PingSocket>,
    /// Pings under way: (address, sequence number) to the machine's
    /// identifier, which a ping socket may have replaced.
    pings: HashMap<(Ipv4Addr, u16), (u16, Instant)>,
    udp: HashMap<u16, UdpFlow>,
    tcp: HashMap<FlowKey, TcpFlow>,
    /// Name lookups under way on the host: each query's answer comes
    /// back on its channel, for the machine's port.
    lookups: Vec<Lookup>,
    /// Forwarded ports: a host listener for each, and the machine's port.
    forwards: Vec<(TcpListener, u16)>,
    /// After an accept failed: when the listeners are tried again.
    accept_retry: Option<Instant>,
    next_port: u16,
    ident: u16,
    /// How long a connection waits for an acknowledgment before sending
    /// again: `RTO`, shorter in tests.
    rto: Duration,
    /// What a helper thread (a connect, a lookup) calls once it has sent
    /// its answer, so an I/O thread waiting on the host (`pump.rs`)
    /// takes it then, not at its next wake.
    poke: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Held by a test to keep helper threads from starting their work.
    #[cfg(test)]
    hold: Arc<std::sync::Mutex<()>>,
}

struct Lookup {
    port: u16,
    query: Vec<u8>,
    answer: Receiver<Option<Vec<Ipv4Addr>>>,
}

struct PingSocket {
    socket: UdpSocket,
    /// A raw socket gives each packet with its IP header.
    raw: bool,
}

struct UdpFlow {
    socket: UdpSocket,
    used: Instant,
}

/// A connection: the machine's port, and the address and port it went to.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct FlowKey {
    port: u16,
    to: Ipv4Addr,
    to_port: u16,
}

enum Host {
    Connecting(Receiver<std::io::Result<TcpStream>>),
    Open(TcpStream),
}

struct TcpFlow {
    host: Host,
    /// The next octet expected from the machine.
    rcv_nxt: u32,
    /// Our first sequence number, the oldest not acknowledged and the next.
    iss: u32,
    snd_una: u32,
    snd_nxt: u32,
    /// What the host sent, from snd_una on (after the SYN).
    to_guest: VecDeque<u8>,
    /// What the machine sent, not yet written to the host.
    to_host: Vec<u8>,
    /// The machine's window, in octets, and the shift its window field
    /// takes (0 without scaling).
    window: usize,
    snd_shift: u8,
    /// The shift ours takes: WSCALE once both ends scale, else 0.
    rcv_shift: u8,
    mss: usize,
    syn_acked: bool,
    guest_fin: bool,
    host_shut: bool,
    host_eof: bool,
    fin_sent: bool,
    fin_acked: bool,
    sent_at: Instant,
    tries: u32,
    /// A forwarded connection: the link opened it, with a SYN, and the
    /// machine's SYN+ACK sets rcv_nxt.
    active: bool,
}

impl Default for UserLink {
    fn default() -> UserLink {
        UserLink::new()
    }
}

impl UserLink {
    pub fn new() -> UserLink {
        UserLink {
            out: VecDeque::new(),
            guest_mac: [0xff; 6],
            guest_ip: Ipv4Addr::new(10, 0, 0, 2),
            ping: ping_socket(),
            pings: HashMap::new(),
            udp: HashMap::new(),
            tcp: HashMap::new(),
            lookups: Vec::new(),
            forwards: Vec::new(),
            accept_retry: None,
            next_port: FORWARD_PORTS,
            ident: 0,
            rto: RTO,
            poke: None,
            #[cfg(test)]
            hold: Arc::default(),
        }
    }

    /// Run `work` on a thread of its own, then poke the I/O thread, if
    /// there is one, to take what the work sent.
    fn helper(&self, work: impl FnOnce() + Send + 'static) {
        let poke = self.poke.clone();
        #[cfg(test)]
        let hold = Arc::clone(&self.hold);
        std::thread::spawn(move || {
            #[cfg(test)]
            drop(hold.lock());
            work();
            if let Some(poke) = poke {
                poke();
            }
        });
    }

    /// Forward the host's 127.0.0.1 port `host` to the machine's port
    /// `guest`.
    pub fn forward(&mut self, host: u16, guest: u16) -> std::io::Result<()> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, host))?;
        listener.set_nonblocking(true)?;
        self.forwards.push((listener, guest));
        Ok(())
    }

    // --- from the machine ---------------------------------------------------

    fn arp(&mut self, f: &[u8]) {
        if f.len() < 42 || be16(&f[14..]) != 1 || be16(&f[16..]) != ETH_IP || be16(&f[20..]) != 1 {
            return;
        }
        let (sha, spa, tpa) = (&f[22..28], ip_at(&f[28..]), ip_at(&f[38..]));
        if (tpa != GATEWAY && tpa != NAMESERVER) || spa == tpa {
            return;
        }
        let mut r = Vec::with_capacity(42);
        r.extend_from_slice(sha);
        r.extend_from_slice(&GATEWAY_MAC);
        r.extend_from_slice(&ETH_ARP.to_be_bytes());
        r.extend_from_slice(&[0, 1, 8, 0, 6, 4, 0, 2]);
        r.extend_from_slice(&GATEWAY_MAC);
        r.extend_from_slice(&tpa.octets());
        r.extend_from_slice(sha);
        r.extend_from_slice(&spa.octets());
        self.out.push_back(r);
    }

    fn ipv4(&mut self, f: &[u8], to_everyone: bool) {
        let p = &f[14..];
        if p.len() < 20 || p[0] >> 4 != 4 {
            return;
        }
        let hl = (p[0] & 15) as usize * 4;
        let total = be16(&p[2..]) as usize;
        if hl < 20 || total < hl || total > p.len() || checksum(&p[..hl], 0) != 0 {
            return;
        }
        if be16(&p[6..]) & 0x3fff != 0 {
            return; // a fragment: the machine sends none
        }
        let (src, dst) = (ip_at(&p[12..]), ip_at(&p[16..]));
        if (to_everyone || dst.is_broadcast()) && !(dst.is_broadcast() && p[9] == UDP) {
            return; // only DHCP goes to everyone
        }
        self.guest_mac.copy_from_slice(&f[6..12]);
        if !src.is_unspecified() {
            self.guest_ip = src;
        }
        let body = &p[hl..total];
        match p[9] {
            ICMP => self.icmp(dst, body),
            UDP => self.udp_out(src, dst, body),
            TCP => self.tcp_in(src, dst, body),
            _ => {}
        }
    }

    fn icmp(&mut self, dst: Ipv4Addr, m: &[u8]) {
        if m.len() < 8 || m[0] != 8 || checksum(m, 0) != 0 {
            return;
        }
        if dst == GATEWAY || dst == NAMESERVER {
            let mut reply = m.to_vec();
            reply[0] = 0;
            set_checksum(&mut reply, 2, 0);
            self.send_ip(dst, ICMP, &reply);
            return;
        }
        let Some(ping) = &self.ping else { return };
        let (id, seq) = (be16(&m[4..]), be16(&m[6..]));
        let now = Instant::now();
        self.pings.retain(|_, (_, at)| now.duration_since(*at) < Duration::from_secs(30));
        self.pings.insert((dst, seq), (id, now));
        let _ = ping.socket.send_to(m, SocketAddrV4::new(host_side(dst), 0));
    }

    fn udp_out(&mut self, src: Ipv4Addr, dst: Ipv4Addr, d: &[u8]) {
        if d.len() < 8 || (be16(&d[4..]) as usize) < 8 || be16(&d[4..]) as usize > d.len() {
            return;
        }
        let len = be16(&d[4..]) as usize;
        if be16(&d[6..]) != 0 && checksum(&d[..len], pseudo(src, dst, UDP, len)) != 0 {
            return;
        }
        let (sport, dport) = (be16(d), be16(&d[2..]));
        if dport == DHCP_SERVER && sport == DHCP_CLIENT && (dst.is_broadcast() || dst == GATEWAY) {
            self.dhcp(&d[8..len]);
            return;
        }
        if dst.is_broadcast() || dst.octets()[3] == 255 {
            return;
        }
        if dst == NAMESERVER {
            if dport == 53 {
                self.dns_query(sport, &d[8..len]);
            }
            return;
        }
        let now = Instant::now();
        let flow = match self.udp.entry(sport) {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(e) => {
                let Ok(socket) = UdpSocket::bind("0.0.0.0:0") else { return };
                if socket.set_nonblocking(true).is_err() {
                    return;
                }
                e.insert(UdpFlow { socket, used: now })
            }
        };
        flow.used = now;
        let _ = flow.socket.send_to(&d[8..len], SocketAddrV4::new(host_side(dst), dport));
    }

    /// A DNS query from the machine's port `port`. A question for an
    /// address (type A, class IN) is looked up with the host's resolver,
    /// on a thread, since that may wait on the network; any other is
    /// answered at once with no answers.
    fn dns_query(&mut self, port: u16, q: &[u8]) {
        let Some((name, end)) = dns_question(q) else { return };
        let query = q[..end].to_vec();
        if be16(&q[end - 4..]) != 1 || be16(&q[end - 2..]) != 1 {
            let reply = dns_reply(&query, Some(&[]));
            self.send_udp(NAMESERVER, 53, port, &reply);
            return;
        }
        let (tell, told) = channel();
        self.helper(move || {
            let found = (name.as_str(), 0).to_socket_addrs().ok().map(|addrs| {
                let mut v4: Vec<Ipv4Addr> = Vec::new();
                for a in addrs {
                    if let SocketAddr::V4(a) = a
                        && !v4.contains(a.ip())
                    {
                        v4.push(*a.ip());
                    }
                }
                v4
            });
            let _ = tell.send(found);
        });
        if self.lookups.len() < 16 {
            self.lookups.push(Lookup { port, query, answer: told });
        }
    }

    /// A DHCP message from the machine (RFC 2131). A DISCOVER is
    /// offered LEASED; a REQUEST for it, ours or nobody's in particular,
    /// is acknowledged, and one for any other address refused (NAK); an
    /// INFORM is acknowledged with the options alone. The answers go to
    /// everyone, as the machine has no address to send them to yet.
    fn dhcp(&mut self, m: &[u8]) {
        if m.len() < DHCP_OPTIONS || m[0] != 1 || m[1] != 1 || m[2] != 6 {
            return;
        }
        if m[DHCP_OPTIONS - 4..DHCP_OPTIONS] != DHCP_MAGIC {
            return;
        }
        let (mut kind, mut requested, mut server) = (0, None, None);
        let mut o = &m[DHCP_OPTIONS..];
        while let [code, rest @ ..] = o {
            match code {
                0 => o = rest,
                255 => break,
                _ => {
                    let [len, rest @ ..] = rest else { break };
                    let len = *len as usize;
                    if rest.len() < len {
                        break;
                    }
                    let value = &rest[..len];
                    match (code, len) {
                        (53, 1) => kind = value[0],
                        (50, 4) => requested = Some(ip_at(value)),
                        (54, 4) => server = Some(ip_at(value)),
                        _ => {}
                    }
                    o = &rest[len..];
                }
            }
        }
        let ciaddr = ip_at(&m[12..]);
        let answer = match kind {
            DHCPDISCOVER => DHCPOFFER,
            DHCPREQUEST => {
                if server.is_some_and(|s| s != GATEWAY) {
                    return; // the machine chose another server's offer
                }
                let wanted = requested.unwrap_or(ciaddr);
                if wanted == LEASED { DHCPACK } else { DHCPNAK }
            }
            DHCPINFORM => DHCPACK,
            _ => return, // DECLINE, RELEASE: nothing to answer
        };
        let mut r = vec![0u8; DHCP_OPTIONS];
        r[..4].copy_from_slice(&[2, 1, 6, 0]);
        r[4..8].copy_from_slice(&m[4..8]); // the transaction
        r[10..12].copy_from_slice(&m[10..12]); // the flags
        if kind == DHCPINFORM {
            r[12..16].copy_from_slice(&ciaddr.octets());
        } else if answer != DHCPNAK {
            r[16..20].copy_from_slice(&LEASED.octets());
        }
        r[20..24].copy_from_slice(&GATEWAY.octets());
        r[28..44].copy_from_slice(&m[28..44]); // the client's hardware address
        r[DHCP_OPTIONS - 4..].copy_from_slice(&DHCP_MAGIC);
        r.extend_from_slice(&[53, 1, answer, 54, 4]);
        r.extend_from_slice(&GATEWAY.octets());
        if answer != DHCPNAK {
            if kind != DHCPINFORM {
                r.extend_from_slice(&[51, 4]);
                r.extend_from_slice(&LEASE_SECS.to_be_bytes());
            }
            r.extend_from_slice(&[1, 4]);
            r.extend_from_slice(&NETMASK.octets());
            r.extend_from_slice(&[3, 4]);
            r.extend_from_slice(&GATEWAY.octets());
            r.extend_from_slice(&[6, 4]);
            r.extend_from_slice(&NAMESERVER.octets());
        }
        r.push(255);
        if answer == DHCPACK && kind != DHCPINFORM {
            // The machine has the address now, before it sends from it:
            // what the link sends it (a forwarded connection) goes there.
            self.guest_ip = LEASED;
        }
        while r.len() < 300 {
            r.push(0); // the least a BOOTP message is
        }
        let mut d = Vec::with_capacity(8 + r.len());
        d.extend_from_slice(&DHCP_SERVER.to_be_bytes());
        d.extend_from_slice(&DHCP_CLIENT.to_be_bytes());
        d.extend_from_slice(&((8 + r.len()) as u16).to_be_bytes());
        d.extend_from_slice(&[0, 0]);
        d.extend_from_slice(&r);
        let sum = pseudo(GATEWAY, Ipv4Addr::BROADCAST, UDP, d.len());
        set_checksum(&mut d, 6, sum);
        if be16(&d[6..]) == 0 {
            d[6..8].copy_from_slice(&[0xff, 0xff]);
        }
        self.send_ip_to([0xff; 6], Ipv4Addr::BROADCAST, GATEWAY, UDP, &d);
    }

    fn tcp_in(&mut self, src: Ipv4Addr, dst: Ipv4Addr, s: &[u8]) {
        if s.len() < 20 || checksum(s, pseudo(src, dst, TCP, s.len())) != 0 {
            return;
        }
        let off = (s[12] >> 4) as usize * 4;
        if off < 20 || off > s.len() {
            return;
        }
        let key = FlowKey { port: be16(s), to: dst, to_port: be16(&s[2..]) };
        let (seq, ack, flags) = (be32(&s[4..]), be32(&s[8..]), s[13]);
        let window = be16(&s[14..]) as usize;
        let data = &s[off..];
        let Some(flow) = self.tcp.get_mut(&key) else {
            if flags & RST != 0 {
                return;
            }
            if flags & SYN != 0 && flags & ACK == 0 {
                self.tcp_open(key, seq, window, syn_options(&s[20..off]));
            } else {
                self.reset_reply(key, seq, ack, flags, data.len());
            }
            return;
        };
        if flags & RST != 0 {
            // A forwarded connection's SYN refused: nobody listens.
            if seq == flow.rcv_nxt || (flow.active && !flow.syn_acked) {
                self.tcp.remove(&key); // the host stream closes with it
            }
            return;
        }
        if flags & SYN != 0 && flow.active {
            // The machine's answer to a forwarded connection's SYN.
            if flags & ACK != 0 && !flow.syn_acked && ack == flow.iss.wrapping_add(1) {
                flow.rcv_nxt = seq.wrapping_add(1);
                flow.syn_acked = true;
                flow.snd_una = ack;
                flow.window = window; // a SYN's window is never scaled
                let (mss, wscale) = syn_options(&s[20..off]);
                flow.mss = mss;
                if let Some(shift) = wscale {
                    flow.snd_shift = shift;
                    flow.rcv_shift = WSCALE;
                }
                flow.tries = 0;
            }
            let (snd_nxt, rcv_nxt, room) = (flow.snd_nxt, flow.rcv_nxt, flow.offer());
            self.send_tcp(key, ACK, snd_nxt, rcv_nxt, room, &[], None);
            return;
        }
        if flags & SYN != 0 {
            // The machine's SYN again: our SYN+ACK went missing, or it
            // has not come yet.
            if !flow.syn_acked && matches!(flow.host, Host::Open(_)) {
                flow.snd_nxt = flow.iss;
            }
            return;
        }
        if flags & ACK == 0 {
            return;
        }
        let acked = ack.wrapping_sub(flow.snd_una);
        if acked <= flow.snd_nxt.wrapping_sub(flow.snd_una) {
            flow.window = window << flow.snd_shift;
            let mut n = acked as usize;
            if n > 0 && !flow.syn_acked {
                flow.syn_acked = true;
                n -= 1;
            }
            let data_out = flow.to_guest.len();
            if n > data_out {
                flow.fin_acked = true;
                n = data_out;
            }
            flow.to_guest.drain(..n);
            if acked > 0 {
                flow.snd_una = ack;
                flow.tries = 0;
                flow.sent_at = Instant::now();
            }
        }
        if data.is_empty() && flags & FIN == 0 {
            return;
        }
        let fin = flags & FIN != 0;
        if seq == flow.rcv_nxt && !flow.guest_fin && flow.to_host.len() + data.len() <= BUFFER {
            flow.to_host.extend_from_slice(data);
            flow.rcv_nxt = flow.rcv_nxt.wrapping_add(data.len() as u32);
            if fin {
                flow.guest_fin = true;
                flow.rcv_nxt = flow.rcv_nxt.wrapping_add(1);
            }
        }
        let (snd_nxt, rcv_nxt, room) = (flow.snd_nxt, flow.rcv_nxt, flow.offer());
        self.send_tcp(key, ACK, snd_nxt, rcv_nxt, room, &[], None);
    }

    fn tcp_open(
        &mut self,
        key: FlowKey,
        seq: u32,
        window: usize,
        (mss, wscale): (usize, Option<u8>),
    ) {
        if self.tcp.len() >= 64 {
            return;
        }
        let to = SocketAddr::V4(SocketAddrV4::new(host_side(key.to), key.to_port));
        let (tell, told) = channel();
        self.helper(move || {
            let _ = tell.send(TcpStream::connect_timeout(&to, CONNECT));
        });
        let iss = initial_sequence(key.port);
        self.tcp.insert(
            key,
            TcpFlow {
                host: Host::Connecting(told),
                rcv_nxt: seq.wrapping_add(1),
                iss,
                snd_una: iss,
                snd_nxt: iss,
                to_guest: VecDeque::new(),
                to_host: Vec::new(),
                window,
                snd_shift: wscale.unwrap_or(0),
                rcv_shift: if wscale.is_some() { WSCALE } else { 0 },
                mss,
                syn_acked: false,
                guest_fin: false,
                host_shut: false,
                host_eof: false,
                fin_sent: false,
                fin_acked: false,
                sent_at: Instant::now(),
                tries: 0,
                active: false,
            },
        );
    }

    /// Connections to forwarded ports: each one a connection from the
    /// gateway to the machine, its SYN sent at the next step.
    /// An accept that fails, other than for want of a connection, holds
    /// them all off for `ACCEPT_RETRY`: out of descriptors, a Linux host
    /// leaves the connection queued and the listener readable, so trying
    /// again at once would only fail again.
    fn poll_forward(&mut self) {
        let now = Instant::now();
        if self.accept_retry.is_some_and(|at| now < at) {
            return;
        }
        self.accept_retry = None;
        let mut new = Vec::new();
        for (listener, guest) in &self.forwards {
            loop {
                match listener.accept() {
                    Ok((stream, _)) => new.push((stream, *guest)),
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    // Reset before it was taken: gone from the queue.
                    Err(e) if e.kind() == ErrorKind::ConnectionAborted => {}
                    Err(_) => {
                        self.accept_retry = Some(now + ACCEPT_RETRY);
                        break;
                    }
                }
            }
        }
        for (stream, guest) in new {
            if self.tcp.len() >= 64 || stream.set_nonblocking(true).is_err() {
                continue;
            }
            let _ = stream.set_nodelay(true);
            let key = loop {
                let port = self.next_port;
                self.next_port = if port == u16::MAX { FORWARD_PORTS } else { port + 1 };
                let key = FlowKey { port: guest, to: GATEWAY, to_port: port };
                if !self.tcp.contains_key(&key) {
                    break key;
                }
            };
            let iss = initial_sequence(key.to_port);
            self.tcp.insert(
                key,
                TcpFlow {
                    host: Host::Open(stream),
                    rcv_nxt: 0,
                    iss,
                    snd_una: iss,
                    snd_nxt: iss,
                    to_guest: VecDeque::new(),
                    to_host: Vec::new(),
                    window: 0,
                    snd_shift: 0,
                    rcv_shift: 0,
                    mss: 536,
                    syn_acked: false,
                    guest_fin: false,
                    host_shut: false,
                    host_eof: false,
                    fin_sent: false,
                    fin_acked: false,
                    sent_at: Instant::now() - self.rto, // send the SYN now
                    tries: 0,
                    active: true,
                },
            );
        }
    }

    /// Answer a segment that has no connection with a reset.
    fn reset_reply(&mut self, key: FlowKey, seq: u32, ack: u32, flags: u8, len: usize) {
        if flags & ACK != 0 {
            self.send_tcp(key, RST, ack, 0, 0, &[], None);
        } else {
            let end = seq.wrapping_add(len as u32 + (flags & (SYN | FIN) != 0) as u32);
            self.send_tcp(key, RST | ACK, 0, end, 0, &[], None);
        }
    }

    // --- from the host ------------------------------------------------------

    fn poll(&mut self) {
        self.poll_ping();
        self.poll_udp();
        self.poll_tcp();
        self.poll_dns();
        self.poll_forward();
    }

    fn poll_dns(&mut self) {
        let mut i = 0;
        while i < self.lookups.len() {
            let found = match self.lookups[i].answer.try_recv() {
                Err(TryRecvError::Empty) => {
                    i += 1;
                    continue;
                }
                Ok(found) => found,
                Err(TryRecvError::Disconnected) => None,
            };
            let lookup = self.lookups.swap_remove(i);
            let reply = dns_reply(&lookup.query, found.as_deref());
            self.send_udp(NAMESERVER, 53, lookup.port, &reply);
        }
    }

    fn poll_ping(&mut self) {
        let mut buf = [0u8; FRAME_MAX];
        loop {
            let Some(ping) = &self.ping else { return };
            let (n, from) = match ping.socket.recv_from(&mut buf) {
                Ok(got) => got,
                Err(_) => return,
            };
            let SocketAddr::V4(from) = from else { continue };
            let mut m = &buf[..n];
            if ping.raw || (m.len() >= 20 && m[0] >> 4 == 4) {
                let hl = (m[0] & 15) as usize * 4;
                if m.len() < hl {
                    continue;
                }
                m = &m[hl..];
            }
            if m.len() < 8 || m[0] != 0 {
                continue;
            }
            let addr = guest_side(*from.ip());
            let Some((id, _)) = self.pings.remove(&(addr, be16(&m[6..]))) else { continue };
            let mut reply = m.to_vec();
            reply[4..6].copy_from_slice(&id.to_be_bytes());
            set_checksum(&mut reply, 2, 0);
            self.send_ip(addr, ICMP, &reply);
        }
    }

    fn poll_udp(&mut self) {
        let mut buf = [0u8; FRAME_MAX - 14 - 20 - 8];
        let now = Instant::now();
        self.udp.retain(|_, f| now.duration_since(f.used) < UDP_IDLE);
        let mut got = Vec::new();
        for (&port, flow) in &self.udp {
            while let Ok((n, SocketAddr::V4(from))) = flow.socket.recv_from(&mut buf) {
                got.push((port, from, buf[..n].to_vec()));
            }
        }
        for (port, from, data) in got {
            self.send_udp(guest_side(*from.ip()), from.port(), port, &data);
        }
    }

    fn poll_tcp(&mut self) {
        let keys: Vec<FlowKey> = self.tcp.keys().copied().collect();
        for key in keys {
            let mut flow = self.tcp.remove(&key).unwrap();
            if self.step(key, &mut flow) {
                self.tcp.insert(key, flow);
            }
        }
    }

    /// Move what connection `key` can move: false once it is over.
    fn step(&mut self, key: FlowKey, f: &mut TcpFlow) -> bool {
        if let Host::Connecting(told) = &f.host {
            match told.try_recv() {
                Err(TryRecvError::Empty) => return true,
                Ok(Ok(stream)) if stream.set_nonblocking(true).is_ok() => {
                    let _ = stream.set_nodelay(true);
                    f.host = Host::Open(stream);
                    f.sent_at = Instant::now() - self.rto; // send the SYN+ACK now
                }
                _ => {
                    self.send_tcp(key, RST | ACK, 0, f.rcv_nxt, 0, &[], None);
                    return false;
                }
            }
        }
        let Host::Open(stream) = &mut f.host else { return false };
        // The machine's data to the host, and its end.
        while !f.to_host.is_empty() {
            match stream.write(&f.to_host) {
                Ok(0) => break,
                Ok(n) => {
                    f.to_host.drain(..n);
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(_) => return self.abort(key, f),
            }
        }
        if f.guest_fin && f.to_host.is_empty() && !f.host_shut {
            let _ = stream.shutdown(Shutdown::Write);
            f.host_shut = true;
        }
        // The host's data for the machine.
        let mut buf = [0u8; 4096];
        while f.reads() {
            let Host::Open(stream) = &mut f.host else { break };
            match stream.read(&mut buf) {
                Ok(0) => f.host_eof = true,
                Ok(n) => f.to_guest.extend(&buf[..n]),
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(_) => return self.abort(key, f),
            }
        }
        if f.fin_acked && f.guest_fin {
            return false; // closed both ways
        }
        // Sending again, from the oldest not acknowledged.
        let now = Instant::now();
        if f.unacknowledged() && now.duration_since(f.sent_at) >= self.rto {
            f.tries += 1;
            if f.tries > TRIES {
                return self.abort(key, f);
            }
            f.snd_nxt = f.snd_una;
            if !f.fin_acked {
                f.fin_sent = false;
            }
        }
        if !f.syn_acked {
            if f.snd_nxt == f.iss {
                // A SYN's window is never scaled. Ours asks to scale when
                // we open the connection, or when the machine asked.
                let room = f.room().min(65535);
                let (flags, ack) = if f.active { (SYN, 0) } else { (SYN | ACK, f.rcv_nxt) };
                let scale = (f.active || f.rcv_shift > 0).then_some(WSCALE);
                self.send_tcp(key, flags, f.iss, ack, room, &[], Some(scale));
                f.snd_nxt = f.iss.wrapping_add(1);
                f.sent_at = now;
            }
            return true;
        }
        // New segments, as far as the machine's window goes (one octet
        // into a closed one, to learn when it opens).
        loop {
            let out = f.snd_nxt.wrapping_sub(f.snd_una) as usize - f.fin_sent as usize;
            let unsent = f.to_guest.len() - out.min(f.to_guest.len());
            let window = f.window.max(if out == 0 { 1 } else { 0 });
            let n = unsent.min(f.mss).min(window.saturating_sub(out));
            let fin = f.host_eof && !f.fin_sent && n == unsent;
            if n == 0 && !fin {
                break;
            }
            let data: Vec<u8> = f.to_guest.range(out..out + n).copied().collect();
            let flags = ACK | if n > 0 { PSH } else { 0 } | if fin { FIN } else { 0 };
            let room = f.offer();
            self.send_tcp(key, flags, f.snd_nxt, f.rcv_nxt, room, &data, None);
            if f.snd_nxt == f.snd_una {
                f.sent_at = now;
            }
            f.snd_nxt = f.snd_nxt.wrapping_add(n as u32 + fin as u32);
            f.fin_sent |= fin;
            if fin || n == 0 {
                break;
            }
        }
        true
    }

    fn abort(&mut self, key: FlowKey, f: &TcpFlow) -> bool {
        self.send_tcp(key, RST | ACK, f.snd_nxt, f.rcv_nxt, 0, &[], None);
        false
    }

    // --- frames for the machine ---------------------------------------------

    #[allow(clippy::too_many_arguments)]
    fn send_tcp(
        &mut self,
        key: FlowKey,
        flags: u8,
        seq: u32,
        ack: u32,
        window: usize,
        data: &[u8],
        syn: Option<Option<u8>>,
    ) {
        // A SYN's options: the MSS, and the window scale if asked for.
        let hl = match syn {
            None => 20,
            Some(None) => 24,
            Some(Some(_)) => 28,
        };
        let mut s = Vec::with_capacity(hl + data.len());
        s.extend_from_slice(&key.to_port.to_be_bytes());
        s.extend_from_slice(&key.port.to_be_bytes());
        s.extend_from_slice(&seq.to_be_bytes());
        s.extend_from_slice(&ack.to_be_bytes());
        s.push((hl as u8 / 4) << 4);
        s.push(flags);
        s.extend_from_slice(&(window.min(65535) as u16).to_be_bytes());
        s.extend_from_slice(&[0, 0, 0, 0]);
        if let Some(scale) = syn {
            s.extend_from_slice(&[2, 4]);
            s.extend_from_slice(&(MSS as u16).to_be_bytes());
            if let Some(shift) = scale {
                s.extend_from_slice(&[1, 3, 3, shift]);
            }
        }
        s.extend_from_slice(data);
        let sum = pseudo(key.to, self.guest_ip, TCP, s.len());
        set_checksum(&mut s, 16, sum);
        self.send_ip(key.to, TCP, &s);
    }

    fn send_udp(&mut self, src: Ipv4Addr, sport: u16, port: u16, data: &[u8]) {
        let mut d = Vec::with_capacity(8 + data.len());
        d.extend_from_slice(&sport.to_be_bytes());
        d.extend_from_slice(&port.to_be_bytes());
        d.extend_from_slice(&((8 + data.len()) as u16).to_be_bytes());
        d.extend_from_slice(&[0, 0]);
        d.extend_from_slice(data);
        let sum = pseudo(src, self.guest_ip, UDP, d.len());
        set_checksum(&mut d, 6, sum);
        if be16(&d[6..]) == 0 {
            d[6..8].copy_from_slice(&[0xff, 0xff]);
        }
        self.send_ip(src, UDP, &d);
    }

    fn send_ip(&mut self, src: Ipv4Addr, proto: u8, body: &[u8]) {
        self.send_ip_to(self.guest_mac, self.guest_ip, src, proto, body);
    }

    fn send_ip_to(&mut self, mac: [u8; 6], dst: Ipv4Addr, src: Ipv4Addr, proto: u8, body: &[u8]) {
        let mut f = Vec::with_capacity(34 + body.len());
        f.extend_from_slice(&mac);
        f.extend_from_slice(&GATEWAY_MAC);
        f.extend_from_slice(&ETH_IP.to_be_bytes());
        f.extend_from_slice(&[0x45, 0]);
        f.extend_from_slice(&((20 + body.len()) as u16).to_be_bytes());
        f.extend_from_slice(&self.ident.to_be_bytes());
        self.ident = self.ident.wrapping_add(1);
        f.extend_from_slice(&[0x40, 0, 64, proto, 0, 0]);
        f.extend_from_slice(&src.octets());
        f.extend_from_slice(&dst.octets());
        let sum = checksum(&f[14..34], 0);
        f[24..26].copy_from_slice(&sum.to_be_bytes());
        f.extend_from_slice(body);
        self.out.push_back(f);
    }
}

impl TcpFlow {
    /// Whether the link reads what the host sends: not before the
    /// machine has the connection, nor past the end, nor more than the
    /// buffer holds.
    fn reads(&self) -> bool {
        !self.host_eof && self.syn_acked && self.to_guest.len() < BUFFER
    }

    /// Whether something sent waits for the machine's acknowledgment (a
    /// SYN counts until acknowledged), so the link sends it again
    /// `rto` after it last sent.
    fn unacknowledged(&self) -> bool {
        self.snd_nxt != self.snd_una || !self.syn_acked
    }

    /// The window to offer the machine.
    fn room(&self) -> usize {
        BUFFER - self.to_host.len()
    }

    /// The window field to offer: the room in units of our scale.
    fn offer(&self) -> usize {
        (self.room() >> self.rcv_shift).min(65535)
    }
}

impl Link for UserLink {
    fn send(&mut self, frame: &[u8]) {
        if frame.len() < 14 {
            return;
        }
        let dst = &frame[..6];
        if dst != GATEWAY_MAC && dst != [0xff; 6] {
            return;
        }
        match be16(&frame[12..]) {
            ETH_ARP => self.arp(frame),
            // To everyone: a DHCP message is the one IP packet for us.
            ETH_IP => self.ipv4(frame, dst != GATEWAY_MAC),
            _ => {}
        }
    }

    fn receive(&mut self) -> Option<Vec<u8>> {
        if self.out.is_empty() {
            self.poll();
        }
        self.out.pop_front()
    }

    fn may_receive(&self) -> bool {
        true
    }
}

/// What the I/O thread waits on (`pump.rs`): the ping socket, each UDP
/// port's socket and each forwarded port's listener (unless an accept
/// failed and they wait for `accept_retry`) for reading; each
/// connection for reading while `step` would read it, and for writing
/// while the machine's data waits for the host. A connection with
/// neither is left out, so one held back or hung up does not wake the
/// thread again and again. Connects and lookups are not sockets: their
/// threads poke it (`helper`).
#[cfg(unix)]
impl crate::pump::HostSide for UserLink {
    fn interest(&self, set: &mut Vec<crate::pump::PollFd>) {
        use crate::pump::{POLLIN, POLLOUT, PollFd};
        if let Some(ping) = &self.ping {
            set.push(PollFd::new(&ping.socket, POLLIN));
        }
        set.extend(self.udp.values().map(|f| PollFd::new(&f.socket, POLLIN)));
        if self.accept_retry.is_none() {
            set.extend(self.forwards.iter().map(|(l, _)| PollFd::new(l, POLLIN)));
        }
        for f in self.tcp.values() {
            let Host::Open(stream) = &f.host else { continue };
            let read = if f.reads() { POLLIN } else { 0 };
            let write = if f.to_host.is_empty() { 0 } else { POLLOUT };
            if read | write != 0 {
                set.push(PollFd::new(stream, read | write));
            }
        }
    }

    /// The first connection due to send again (a forwarded connection's
    /// first SYN is due at once), UDP port to close, or retry of the
    /// forwarded ports.
    fn deadline(&self) -> Option<Instant> {
        let resend = self.tcp.values().filter(|f| matches!(f.host, Host::Open(_)));
        let resend = resend.filter(|f| f.unacknowledged()).map(|f| f.sent_at + self.rto);
        let close = self.udp.values().map(|f| f.used + UDP_IDLE);
        resend.chain(close).chain(self.accept_retry).min()
    }

    fn pass(&mut self) {
        self.poll();
    }

    fn waiting(&self) -> bool {
        !self.out.is_empty()
    }

    fn wake_by(&mut self, poke: crate::pump::Poke) {
        self.poke = Some(poke);
    }
}

// --- helpers -----------------------------------------------------------------

/// A first sequence number, from the clock and a port.
fn initial_sequence(port: u16) -> u32 {
    let clock = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    clock.map_or(0, |d| d.as_nanos() as u32) ^ (port as u32) << 16
}

/// The host's address for one the machine used: the gateway is the host.
fn host_side(a: Ipv4Addr) -> Ipv4Addr {
    if a == GATEWAY { Ipv4Addr::LOCALHOST } else { a }
}

/// The machine's address for one on the host's side.
fn guest_side(a: Ipv4Addr) -> Ipv4Addr {
    if a.is_loopback() { GATEWAY } else { a }
}

fn be16(b: &[u8]) -> u16 {
    u16::from_be_bytes([b[0], b[1]])
}

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

fn ip_at(b: &[u8]) -> Ipv4Addr {
    Ipv4Addr::new(b[0], b[1], b[2], b[3])
}

/// The Internet checksum of `b`, starting from the sum `start`.
fn checksum(b: &[u8], start: u32) -> u16 {
    let mut sum = start;
    for pair in b.chunks(2) {
        sum += (pair[0] as u32) << 8 | *pair.get(1).unwrap_or(&0) as u32;
    }
    while sum >> 16 != 0 {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

fn set_checksum(b: &mut [u8], at: usize, start: u32) {
    b[at] = 0;
    b[at + 1] = 0;
    let sum = checksum(b, start);
    b[at..at + 2].copy_from_slice(&sum.to_be_bytes());
}

/// The sum of the pseudo-header for UDP and TCP.
fn pseudo(src: Ipv4Addr, dst: Ipv4Addr, proto: u8, len: usize) -> u32 {
    let (s, d) = (u32::from(src), u32::from(dst));
    (s >> 16) + (s & 0xffff) + (d >> 16) + (d & 0xffff) + proto as u32 + len as u32
}

/// A DNS query's one question: its name, dotted, and where the question
/// ends (past its type and class). None for anything but a standard
/// query with one question.
fn dns_question(q: &[u8]) -> Option<(String, usize)> {
    if q.len() < 12 || q[2] & 0xf8 != 0 || be16(&q[4..]) != 1 {
        return None; // a response, not QUERY, or not one question
    }
    let mut name = String::new();
    let mut at = 12;
    loop {
        let len = *q.get(at)? as usize;
        at += 1;
        if len == 0 {
            break;
        }
        if len > 63 || at + len > q.len() {
            return None; // a pointer, which a question does not use
        }
        if !name.is_empty() {
            name.push('.');
        }
        name.push_str(std::str::from_utf8(&q[at..at + len]).ok()?);
        at += len;
    }
    if name.is_empty() || at + 4 > q.len() || name.len() > 253 {
        return None;
    }
    Some((name, at + 4))
}

/// The response to `query` (header and question): these addresses, or
/// with None, no such name.
fn dns_reply(query: &[u8], found: Option<&[Ipv4Addr]>) -> Vec<u8> {
    let addrs = found.unwrap_or(&[]);
    let mut r = query.to_vec();
    r[2] = 0x80 | (query[2] & 0x01); // a response, RD as asked
    r[3] = 0x80 | if found.is_none() { 3 } else { 0 }; // RA; NXDOMAIN
    r[6..8].copy_from_slice(&(addrs.len() as u16).to_be_bytes());
    r[8..12].fill(0);
    for a in addrs {
        r.extend_from_slice(&[0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4]);
        r.extend_from_slice(&a.octets());
    }
    r
}

/// The MSS a SYN's options give, or TCP's default; and its window
/// scale, if it has one (at most 14, RFC 7323).
fn syn_options(mut o: &[u8]) -> (usize, Option<u8>) {
    let (mut mss, mut wscale) = (536, None);
    while !o.is_empty() {
        match o[0] {
            0 => break,
            1 => o = &o[1..],
            kind => {
                let len = *o.get(1).unwrap_or(&0) as usize;
                if len < 2 || len > o.len() {
                    break;
                }
                if kind == 2 && len == 4 {
                    mss = (be16(&o[2..]) as usize).clamp(64, MSS);
                }
                if kind == 3 && len == 3 {
                    wscale = Some(o[2].min(14));
                }
                o = &o[len..];
            }
        }
    }
    (mss, wscale)
}

/// A socket for ICMP echo: an unprivileged ping socket if the host
/// allows one, else a raw socket, which needs root; None if neither.
#[cfg(unix)]
fn ping_socket() -> Option<PingSocket> {
    use std::os::fd::FromRawFd;
    unsafe extern "C" {
        fn socket(domain: i32, kind: i32, protocol: i32) -> i32;
    }
    const AF_INET: i32 = 2;
    const SOCK_DGRAM: i32 = 2;
    const SOCK_RAW: i32 = 3;
    const IPPROTO_ICMP: i32 = 1;
    for (kind, raw) in [(SOCK_DGRAM, false), (SOCK_RAW, true)] {
        // SAFETY: socket() takes plain integers and returns a new
        // descriptor or -1; a new descriptor is ours to own.
        let fd = unsafe { socket(AF_INET, kind, IPPROTO_ICMP) };
        if fd >= 0 {
            // SAFETY: fd is a fresh socket nothing else owns.
            let socket = unsafe { UdpSocket::from_raw_fd(fd) };
            if socket.set_nonblocking(true).is_ok() {
                return Some(PingSocket { socket, raw });
            }
        }
    }
    None
}

#[cfg(not(unix))]
fn ping_socket() -> Option<PingSocket> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    const GUEST: Ipv4Addr = Ipv4Addr::new(10, 0, 0, 2);
    const GUEST_MAC: [u8; 6] = [2, 0, 0, 0, 0, 1];

    fn ip_frame(dst: Ipv4Addr, proto: u8, body: &[u8]) -> Vec<u8> {
        let mut f = Vec::new();
        f.extend_from_slice(&GATEWAY_MAC);
        f.extend_from_slice(&GUEST_MAC);
        f.extend_from_slice(&ETH_IP.to_be_bytes());
        f.extend_from_slice(&[0x45, 0]);
        f.extend_from_slice(&((20 + body.len()) as u16).to_be_bytes());
        f.extend_from_slice(&[0, 0, 0, 0, 64, proto, 0, 0]);
        f.extend_from_slice(&GUEST.octets());
        f.extend_from_slice(&dst.octets());
        let sum = checksum(&f[14..34], 0);
        f[24..26].copy_from_slice(&sum.to_be_bytes());
        f.extend_from_slice(body);
        f
    }

    fn segment(
        dst: Ipv4Addr,
        sport: u16,
        dport: u16,
        seq: u32,
        ack: u32,
        flags: u8,
        data: &[u8],
    ) -> Vec<u8> {
        let mut s = Vec::new();
        s.extend_from_slice(&sport.to_be_bytes());
        s.extend_from_slice(&dport.to_be_bytes());
        s.extend_from_slice(&seq.to_be_bytes());
        s.extend_from_slice(&ack.to_be_bytes());
        s.extend_from_slice(&[0x50, flags, 0x05, 0xb4, 0, 0, 0, 0]);
        s.extend_from_slice(data);
        let sum = pseudo(GUEST, dst, TCP, s.len());
        set_checksum(&mut s, 16, sum);
        ip_frame(dst, TCP, &s)
    }

    /// The next frame, waiting for the host up to two seconds.
    fn next(link: &mut UserLink) -> Vec<u8> {
        for _ in 0..400 {
            if let Some(f) = link.receive() {
                return f;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("no frame");
    }

    /// A frame for the machine: its IP payload, checked.
    fn payload(f: &[u8]) -> (Ipv4Addr, u8, Vec<u8>) {
        assert_eq!(&f[..6], &GUEST_MAC);
        assert_eq!(&f[6..12], &GATEWAY_MAC);
        assert_eq!(checksum(&f[14..34], 0), 0);
        let total = be16(&f[16..]) as usize;
        let src = ip_at(&f[26..]);
        let body = f[34..14 + total].to_vec();
        if f[23] != ICMP {
            assert_eq!(checksum(&body, pseudo(src, GUEST, f[23], body.len())), 0);
        }
        (src, f[23], body)
    }

    /// A DHCP message of type `kind` from the machine, which has no
    /// address yet, to everyone, with these options after the type.
    fn dhcp_frame(kind: u8, options: &[u8]) -> Vec<u8> {
        let mut m = vec![0u8; DHCP_OPTIONS];
        m[..4].copy_from_slice(&[1, 1, 6, 0]);
        m[4..8].copy_from_slice(&[0xde, 0xad, 0xbe, 0xef]);
        m[10] = 0x80; // answer to everyone
        m[28..34].copy_from_slice(&GUEST_MAC);
        m[DHCP_OPTIONS - 4..].copy_from_slice(&DHCP_MAGIC);
        m.extend_from_slice(&[53, 1, kind]);
        m.extend_from_slice(options);
        m.push(255);
        let mut d = vec![0, 68, 0, 67];
        d.extend_from_slice(&((8 + m.len()) as u16).to_be_bytes());
        d.extend_from_slice(&[0, 0]);
        d.extend_from_slice(&m);
        let unspecified = Ipv4Addr::UNSPECIFIED;
        let sum = pseudo(unspecified, Ipv4Addr::BROADCAST, UDP, d.len());
        set_checksum(&mut d, 6, sum);
        let mut f = ip_frame(Ipv4Addr::BROADCAST, UDP, &d);
        f[..6].copy_from_slice(&[0xff; 6]);
        f[26..30].copy_from_slice(&unspecified.octets());
        f[24..26].copy_from_slice(&[0, 0]);
        let sum = checksum(&f[14..34], 0);
        f[24..26].copy_from_slice(&sum.to_be_bytes());
        f
    }

    /// The DHCP answer in frame `f`, to everyone: its type, the address
    /// it gives, and its options.
    fn dhcp_answer(f: &[u8]) -> (u8, Ipv4Addr, Vec<u8>) {
        assert_eq!(&f[..6], &[0xff; 6]);
        assert_eq!((ip_at(&f[26..]), ip_at(&f[30..])), (GATEWAY, Ipv4Addr::BROADCAST));
        let d = &f[34..];
        assert_eq!((be16(d), be16(&d[2..])), (67, 68));
        let m = &d[8..be16(&d[4..]) as usize];
        assert_eq!(
            checksum(&d[..m.len() + 8], pseudo(GATEWAY, Ipv4Addr::BROADCAST, UDP, m.len() + 8)),
            0
        );
        assert_eq!(m[0], 2);
        assert_eq!(&m[4..8], &[0xde, 0xad, 0xbe, 0xef]);
        assert_eq!(&m[28..34], &GUEST_MAC);
        let options = m[DHCP_OPTIONS..].to_vec();
        assert_eq!(&options[..2], &[53, 1]);
        (options[2], ip_at(&m[16..]), options)
    }

    #[test]
    fn the_gateway_leases_an_address_by_dhcp() {
        let mut link = UserLink::new();
        link.send(&dhcp_frame(DHCPDISCOVER, &[]));
        let (kind, offered, options) = dhcp_answer(&link.receive().unwrap());
        assert_eq!((kind, offered), (DHCPOFFER, LEASED));
        let mut wanted = vec![54, 4, 10, 0, 0, 1, 51, 4];
        wanted.extend_from_slice(&LEASE_SECS.to_be_bytes());
        wanted.extend_from_slice(&[
            1, 4, 255, 255, 255, 0, 3, 4, 10, 0, 0, 1, 6, 4, 10, 0, 0, 3, 255,
        ]);
        assert_eq!(&options[3..3 + wanted.len()], &wanted[..]);

        link.send(&dhcp_frame(DHCPREQUEST, &[50, 4, 10, 0, 0, 15, 54, 4, 10, 0, 0, 1]));
        let (kind, given, _) = dhcp_answer(&link.receive().unwrap());
        assert_eq!((kind, given), (DHCPACK, LEASED));
        assert_eq!(link.guest_ip, LEASED); // forwarded connections go there

        link.send(&dhcp_frame(DHCPREQUEST, &[50, 4, 10, 0, 0, 99]));
        let (kind, given, _) = dhcp_answer(&link.receive().unwrap());
        assert_eq!((kind, given), (DHCPNAK, Ipv4Addr::UNSPECIFIED));

        // Another server's offer taken: nothing to say.
        link.send(&dhcp_frame(DHCPREQUEST, &[50, 4, 10, 0, 0, 15, 54, 4, 10, 0, 0, 9]));
        assert!(link.receive().is_none());
    }

    #[test]
    fn a_forwarded_port_reaches_the_machine() {
        let mut link = UserLink::new();
        link.forward(0, 23).unwrap_or_else(|e| panic!("{e}"));
        link.guest_mac = GUEST_MAC; // as the machine's earlier frames said
        let port = link.forwards[0].0.local_addr().unwrap().port();
        let mut host = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        let (src, _, syn) = payload(&next(&mut link));
        assert_eq!((src, be16(&syn[2..]), syn[13]), (GATEWAY, 23, SYN));
        let from = be16(&syn);
        let iss = be32(&syn[4..]);
        let tcp = |seq, ack, flags, data: &[u8]| segment(GATEWAY, 23, from, seq, ack, flags, data);
        link.send(&tcp(500, iss + 1, SYN | ACK, &[]));
        let (_, _, ack) = payload(&link.receive().unwrap());
        assert_eq!((ack[13], be32(&ack[4..]), be32(&ack[8..])), (ACK, iss + 1, 501));

        host.write_all(b"hi").unwrap();
        let (_, _, data) = payload(&next(&mut link));
        assert_eq!(&data[20..], b"hi");
        link.send(&tcp(501, iss + 3, ACK | PSH, b"there"));
        let (_, _, ack) = payload(&link.receive().unwrap());
        assert_eq!(be32(&ack[8..]), 506);
        link.poll();
        let mut buf = [0u8; 5];
        host.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        host.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"there");
    }

    #[test]
    fn a_forwarded_connection_nobody_takes_is_closed() {
        let mut link = UserLink::new();
        link.forward(0, 23).unwrap_or_else(|e| panic!("{e}"));
        link.guest_mac = GUEST_MAC; // as the machine's earlier frames said
        let port = link.forwards[0].0.local_addr().unwrap().port();
        let mut host = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        let (_, _, syn) = payload(&next(&mut link));
        let iss = be32(&syn[4..]);
        link.send(&segment(GATEWAY, 23, be16(&syn), 0, iss + 1, RST | ACK, &[]));
        assert!(link.tcp.is_empty());
        host.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        assert_eq!(host.read(&mut [0u8; 1]).unwrap_or(0), 0);
    }

    /// The machine asks who has the gateway's address.
    fn arp_request() -> Vec<u8> {
        let mut arp = vec![0xff; 6];
        arp.extend_from_slice(&GUEST_MAC);
        arp.extend_from_slice(&[8, 6, 0, 1, 8, 0, 6, 4, 0, 1]);
        arp.extend_from_slice(&GUEST_MAC);
        arp.extend_from_slice(&GUEST.octets());
        arp.extend_from_slice(&[0; 6]);
        arp.extend_from_slice(&GATEWAY.octets());
        arp
    }

    /// The gateway's answer to `arp_request`, checked.
    fn arp_reply(r: &[u8]) {
        assert_eq!(&r[..6], &GUEST_MAC);
        assert_eq!(be16(&r[20..]), 2);
        assert_eq!(&r[22..28], &GATEWAY_MAC);
        assert_eq!(ip_at(&r[28..]), GATEWAY);
    }

    #[test]
    fn the_gateway_answers_arp_and_pings() {
        let mut link = UserLink::new();
        link.send(&arp_request());
        arp_reply(&link.receive().unwrap());

        let mut echo = vec![8, 0, 0, 0, 0x12, 0x34, 0, 7, 1, 2, 3];
        set_checksum(&mut echo, 2, 0);
        link.send(&ip_frame(GATEWAY, ICMP, &echo));
        let (src, proto, body) = payload(&link.receive().unwrap());
        assert_eq!((src, proto, body[0]), (GATEWAY, ICMP, 0));
        assert_eq!(&body[4..], &echo[4..]);
        assert_eq!(checksum(&body, 0), 0);
    }

    /// "hello" from the machine's UDP port 5000 to the host's `port`.
    fn hello(port: u16) -> Vec<u8> {
        let mut d = vec![0x13, 0x88, (port >> 8) as u8, port as u8, 0, 13, 0, 0];
        d.extend_from_slice(b"hello");
        let sum = pseudo(GUEST, GATEWAY, UDP, d.len());
        set_checksum(&mut d, 6, sum);
        ip_frame(GATEWAY, UDP, &d)
    }

    #[test]
    fn udp_goes_to_the_host_and_answers_come_back() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        let mut link = UserLink::new();
        link.send(&hello(port));
        let mut buf = [0u8; 100];
        let (n, from) = server.recv_from(&mut buf).unwrap();
        assert_eq!(&buf[..n], b"hello");
        server.send_to(b"back", from).unwrap();
        let (src, proto, body) = payload(&next(&mut link));
        assert_eq!((src, proto), (GATEWAY, UDP));
        assert_eq!((be16(&body), be16(&body[2..])), (port, 5000));
        assert_eq!(&body[8..], b"back");
    }

    #[test]
    fn a_tcp_connection_carries_data_both_ways_and_closes() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut link = UserLink::new();
        let tcp =
            |seq, ack, flags, data: &[u8]| segment(GATEWAY, 40000, port, seq, ack, flags, data);
        link.send(&tcp(100, 0, SYN, &[]));
        let (mut host, _) = listener.accept().unwrap();
        let (_, _, synack) = payload(&next(&mut link));
        assert_eq!(synack[13], SYN | ACK);
        assert_eq!(be32(&synack[8..]), 101);
        let iss = be32(&synack[4..]);
        link.send(&tcp(101, iss + 1, ACK, &[]));
        link.send(&tcp(101, iss + 1, ACK | PSH, b"ping"));
        let (_, _, ack) = payload(&next(&mut link));
        assert_eq!((ack[13], be32(&ack[8..])), (ACK, 105));
        link.poll(); // writes it to the host
        let mut buf = [0u8; 4];
        host.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        host.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"ping");

        host.write_all(b"pong").unwrap();
        drop(host); // and the host closes
        let (_, _, data) = payload(&next(&mut link));
        assert_eq!(be32(&data[4..]), iss + 1);
        let mut got = data[20..].to_vec();
        let mut fin = data[13] & FIN != 0;
        while !fin {
            let (_, _, more) = payload(&next(&mut link));
            got.extend_from_slice(&more[20..]);
            fin = more[13] & FIN != 0;
        }
        assert_eq!(got, b"pong");
        link.send(&tcp(105, iss + 6, ACK | FIN, &[]));
        let (_, _, last) = payload(&next(&mut link));
        assert_eq!((last[13], be32(&last[8..])), (ACK, 106));
        link.receive();
        assert!(link.tcp.is_empty(), "closed both ways");
    }

    /// A segment from the machine with this window field and SYN options.
    fn segment_opts(
        dport: u16,
        seq: u32,
        ack: u32,
        flags: u8,
        window: u16,
        opts: &[u8],
        data: &[u8],
    ) -> Vec<u8> {
        let mut s = Vec::new();
        s.extend_from_slice(&40000u16.to_be_bytes());
        s.extend_from_slice(&dport.to_be_bytes());
        s.extend_from_slice(&seq.to_be_bytes());
        s.extend_from_slice(&ack.to_be_bytes());
        s.push(((20 + opts.len()) as u8 / 4) << 4);
        s.push(flags);
        s.extend_from_slice(&window.to_be_bytes());
        s.extend_from_slice(&[0, 0, 0, 0]);
        s.extend_from_slice(opts);
        s.extend_from_slice(data);
        let sum = pseudo(GUEST, GATEWAY, TCP, s.len());
        set_checksum(&mut s, 16, sum);
        ip_frame(GATEWAY, TCP, &s)
    }

    /// Octets the link sends the machine before it stops for an ACK.
    fn sent_before_stall(link: &mut UserLink) -> usize {
        let mut n = 0;
        for _ in 0..40 {
            link.poll();
            while let Some(f) = link.receive() {
                let (_, _, s) = payload(&f);
                n += s.len() - (s[12] >> 4) as usize * 4;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        n
    }

    #[test]
    fn a_machine_that_scales_its_window_gets_scaled_windows() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut link = UserLink::new();
        // MSS 1,000; window scale 2; a window field of 1,000.
        let opts = [2, 4, 0x03, 0xe8, 1, 3, 3, 2];
        link.send(&segment_opts(port, 100, 0, SYN, 1000, &opts, &[]));
        let (mut host, _) = listener.accept().unwrap();
        let (_, _, synack) = payload(&next(&mut link));
        assert_eq!(synack[12] >> 4, 7, "MSS and window scale");
        assert_eq!(&synack[24..28], &[1, 3, 3, WSCALE]);
        assert_eq!(be16(&synack[14..]), 65535, "a SYN's window is not scaled");
        let iss = be32(&synack[4..]);
        link.send(&segment_opts(port, 101, iss + 1, ACK | PSH, 1000, &[], b"ping"));
        let (_, _, ack) = payload(&next(&mut link));
        assert_eq!(be16(&ack[14..]) as usize, (BUFFER - 4) >> WSCALE);
        // The machine's window: 1,000 in units of 4.
        host.write_all(&[7u8; 10_000]).unwrap();
        assert_eq!(sent_before_stall(&mut link), 4000);
    }

    #[test]
    fn a_machine_that_does_not_scale_gets_plain_windows() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut link = UserLink::new();
        link.send(&segment_opts(port, 100, 0, SYN, 1000, &[2, 4, 0x03, 0xe8], &[]));
        let (mut host, _) = listener.accept().unwrap();
        let (_, _, synack) = payload(&next(&mut link));
        assert_eq!(synack[12] >> 4, 6, "the MSS alone");
        let iss = be32(&synack[4..]);
        link.send(&segment_opts(port, 101, iss + 1, ACK | PSH, 1000, &[], b"ping"));
        let (_, _, ack) = payload(&next(&mut link));
        assert_eq!(be16(&ack[14..]), 65535);
        host.write_all(&[7u8; 10_000]).unwrap();
        assert_eq!(sent_before_stall(&mut link), 1000);
    }

    /// A DNS query from the machine's port 0xc001 to the name server.
    fn query(id: u8, name: &[&str], qtype: u8) -> Vec<u8> {
        let mut q = vec![0, id, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        for label in name {
            q.push(label.len() as u8);
            q.extend_from_slice(label.as_bytes());
        }
        q.extend_from_slice(&[0, 0, qtype, 0, 1]);
        let mut d = vec![0xc0, 0x01, 0, 53, 0, (8 + q.len()) as u8, 0, 0];
        d.extend_from_slice(&q);
        let sum = pseudo(GUEST, NAMESERVER, UDP, d.len());
        set_checksum(&mut d, 6, sum);
        ip_frame(NAMESERVER, UDP, &d)
    }

    #[test]
    fn the_name_server_answers_from_the_host() {
        let mut link = UserLink::new();
        link.send(&query(1, &["localhost"], 1));
        let (src, proto, body) = payload(&next(&mut link));
        assert_eq!((src, proto, be16(&body), be16(&body[2..])), (NAMESERVER, UDP, 53, 0xc001));
        let r = &body[8..];
        assert_eq!((r[1], r[2] & 0x80, r[3] & 15), (1, 0x80, 0), "a response, no error");
        assert!(be16(&r[6..]) >= 1, "an answer");
        let answer = 12 + 11 + 4; // header, question
        assert_eq!(&r[answer..answer + 12], &[0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4]);
        assert_eq!(ip_at(&r[answer + 12..]), Ipv4Addr::LOCALHOST);

        link.send(&query(2, &["localhost"], 28)); // AAAA: none given
        let (_, _, body) = payload(&next(&mut link));
        assert_eq!((body[9], be16(&body[14..])), (2, 0));

        link.send(&query(3, &["no-such-name", "invalid"], 1));
        let (_, _, body) = payload(&next(&mut link));
        assert_eq!((body[9], body[11] & 15), (3, 3), "NXDOMAIN");
    }

    #[test]
    fn a_refused_connection_is_reset() {
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let mut link = UserLink::new(); // the listener has gone
        link.send(&segment(GATEWAY, 40001, port, 7, 0, SYN, &[]));
        let (_, _, rst) = payload(&next(&mut link));
        assert_eq!((rst[13], be32(&rst[8..])), (RST | ACK, 8));
        assert!(link.tcp.is_empty());
    }

    /// The user link on its I/O thread (`pump.rs`, #192): what the host
    /// sends comes to the machine announced, with no look between, and
    /// what the machine sends reaches the host with none.
    #[cfg(unix)]
    mod pumped {
        use std::sync::mpsc::{Receiver, channel};

        use super::*;
        use crate::pump::testing::{
            GIVE_UP, announced, events_now, passes_while_quiet, pumped, settled, until,
        };
        use crate::pump::{POLLHUP, POLLIN, Pumped};

        /// Long enough for a thread that spins to make thousands of passes.
        const QUIET: Duration = Duration::from_millis(100);

        /// A user link without its ping socket. On macOS an ICMP datagram
        /// socket also gets ICMP meant for other sockets (MEASURED: another
        /// socket's port unreachable), so the other tests would wake the
        /// thread and hide a wake that is missing.
        fn without_ping() -> UserLink {
            let mut nat = UserLink::new();
            nat.ping = None;
            nat
        }

        /// The machine's port 40000 connected to a host listener through a
        /// user link on its thread, the handshake done: the link, its
        /// announcements, the host's end, the link's first sequence number,
        /// and the host's port. With no timer due for a minute, so only
        /// the wake a test is about can move the link.
        fn connected() -> (Pumped<UserLink>, Receiver<()>, TcpStream, u32, u16) {
            let mut nat = without_ping();
            nat.rto = Duration::from_secs(60);
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let (mut link, told) = pumped(nat);
            link.send(&segment(GATEWAY, 40000, port, 100, 0, SYN, &[]));
            let (host, _) = listener.accept().unwrap();
            announced(&link, &told);
            let (_, _, synack) = payload(&link.receive().unwrap());
            assert_eq!(synack[13], SYN | ACK);
            let iss = be32(&synack[4..]);
            link.send(&segment(GATEWAY, 40000, port, 101, iss + 1, ACK, &[]));
            (link, told, host, iss, port)
        }

        /// The one connection's host stream, under the link's lock.
        fn stream<T>(link: &Pumped<UserLink>, f: impl FnOnce(&TcpStream) -> T) -> T {
            link.with(|nat| {
                let flow = nat.tcp.values().next().expect("a connection");
                let Host::Open(stream) = &flow.host else { panic!("not open") };
                f(stream)
            })
        }

        /// The machine looks as a send finishes (`Link::wake_with`): rounds
        /// mode's `advance` and parallel mode's `catch_up`. The gateway's
        /// ARP and ping answers are made in `send`, so that look finds them
        /// with the thread running, with no pass and no announcement.
        #[test]
        fn a_reply_made_as_the_link_takes_a_frame_is_found_by_the_look_after_it() {
            let (mut link, _told) = pumped(without_ping());
            settled(&link);
            link.send(&arp_request());
            arp_reply(&link.receive().expect("the ARP answer, at the look after the send"));
            let mut echo = vec![8, 0, 0, 0, 0x12, 0x34, 0, 7, 1, 2, 3];
            set_checksum(&mut echo, 2, 0);
            link.send(&ip_frame(GATEWAY, ICMP, &echo));
            let answer = link.receive().expect("the echo reply, at the look after the send");
            let (src, proto, body) = payload(&answer);
            assert_eq!((src, proto, body[0]), (GATEWAY, ICMP, 0));
        }

        #[test]
        fn a_forwarded_connection_is_announced_with_its_syn() {
            let mut nat = without_ping();
            nat.forward(0, 23).unwrap_or_else(|e| panic!("{e}"));
            nat.guest_mac = GUEST_MAC; // as the machine's earlier frames said
            let port = nat.forwards[0].0.local_addr().unwrap().port();
            let (mut link, told) = pumped(nat);
            settled(&link);
            let _host = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
            // The accept and the SYN come in two passes: the second is due
            // at once, not at the thread's next wake.
            announced(&link, &told);
            let (src, _, syn) = payload(&link.receive().unwrap());
            assert_eq!((src, be16(&syn[2..]), syn[13]), (GATEWAY, 23, SYN));
        }

        #[test]
        fn a_host_connect_is_announced_with_the_syn_ack() {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let nat = without_ping();
            let hold = Arc::clone(&nat.hold);
            let (mut link, told) = pumped(nat);
            // The connect is held back until the thread has passed after the
            // SYN and gone back to wait: only the connect's thread can wake it.
            let held = hold.lock().unwrap();
            link.send(&segment(GATEWAY, 40000, port, 100, 0, SYN, &[]));
            settled(&link);
            let connecting = |nat: &mut UserLink| {
                nat.tcp.len() == 1
                    && matches!(nat.tcp.values().next().unwrap().host, Host::Connecting(_))
            };
            assert!(link.with(connecting), "the connect is under way");
            drop(held);
            announced(&link, &told);
            let (_, _, synack) = payload(&link.receive().unwrap());
            assert_eq!((synack[13], be32(&synack[8..])), (SYN | ACK, 101));
            drop(listener);
        }

        #[test]
        fn a_name_lookup_is_announced_with_its_answer() {
            let nat = without_ping();
            let hold = Arc::clone(&nat.hold);
            let (mut link, told) = pumped(nat);
            // As for a connect: only the lookup's thread can wake it.
            let held = hold.lock().unwrap();
            link.send(&query(1, &["localhost"], 1));
            settled(&link);
            assert_eq!(link.with(|nat| nat.lookups.len()), 1, "the lookup is under way");
            drop(held);
            announced(&link, &told);
            let (src, proto, body) = payload(&link.receive().unwrap());
            assert_eq!((src, proto, be16(&body), be16(&body[2..])), (NAMESERVER, UDP, 53, 0xc001));
            assert_eq!(body[9], 1, "the query's answer");
        }

        #[test]
        fn a_udp_answer_is_announced() {
            let server = UdpSocket::bind("127.0.0.1:0").unwrap();
            let port = server.local_addr().unwrap().port();
            let (mut link, told) = pumped(without_ping());
            link.send(&hello(port));
            let mut buf = [0u8; 100];
            server.set_read_timeout(Some(GIVE_UP)).unwrap();
            let (n, from) = server.recv_from(&mut buf).unwrap();
            assert_eq!(&buf[..n], b"hello");
            // Only the answer can wake the thread now.
            settled(&link);
            server.send_to(b"back", from).unwrap();
            announced(&link, &told);
            let (src, proto, body) = payload(&link.receive().unwrap());
            assert_eq!((src, proto, &body[8..]), (GATEWAY, UDP, &b"back"[..]));
        }

        #[test]
        fn data_from_the_host_is_announced() {
            let (mut link, told, mut host, iss, _) = connected();
            settled(&link);
            host.write_all(b"pong").unwrap();
            announced(&link, &told);
            let (_, _, data) = payload(&link.receive().unwrap());
            assert_eq!((be32(&data[4..]), &data[20..]), (iss + 1, &b"pong"[..]));
        }

        #[test]
        fn what_the_machine_sends_reaches_the_host_with_no_look() {
            let (mut link, _told, mut host, iss, port) = connected();
            settled(&link);
            link.send(&segment(GATEWAY, 40000, port, 101, iss + 1, ACK | PSH, b"there"));
            // No receive from here on: the thread writes it.
            let mut buf = [0u8; 5];
            host.set_read_timeout(Some(GIVE_UP)).unwrap();
            host.read_exact(&mut buf).unwrap();
            assert_eq!(&buf, b"there");
        }

        /// More than the host's socket takes waits in the link, and goes as
        /// the host reads, with no look: the thread waits for room to write
        /// (POLLOUT). Granny's review.
        #[test]
        fn what_waits_for_the_host_reaches_it_as_it_reads_with_no_look() {
            let (mut link, _told, mut host, iss, port) = connected();
            settled(&link);
            // The machine sends until the host's socket is full and the rest
            // waits in the link; the host reads nothing yet.
            let chunk = [5u8; 16384];
            let waits = |link: &Pumped<UserLink>| {
                link.with(|nat| nat.tcp.values().any(|f| !f.to_host.is_empty()))
            };
            let (mut seq, mut sent) = (101u32, 0usize);
            for _ in 0..2000 {
                link.send(&segment(GATEWAY, 40000, port, seq, iss + 1, ACK | PSH, &chunk));
                seq = seq.wrapping_add(chunk.len() as u32);
                sent += chunk.len();
                settled(&link);
                if waits(&link) {
                    break;
                }
            }
            assert!(waits(&link), "data waits in the link for the host");
            // No send and no receive from here on: only the host's reading
            // can make room, and the thread must wait for that room.
            let mut got = vec![0u8; sent];
            host.set_read_timeout(Some(GIVE_UP)).unwrap();
            host.read_exact(&mut got).expect("everything reaches the host");
            assert!(got.iter().all(|&b| b == 5));
        }

        #[test]
        fn an_unacknowledged_syn_ack_is_sent_again_unasked() {
            let mut nat = without_ping();
            nat.rto = Duration::from_millis(50);
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let (mut link, told) = pumped(nat);
            link.send(&segment(GATEWAY, 40000, port, 100, 0, SYN, &[]));
            announced(&link, &told);
            let (_, _, synack) = payload(&link.receive().unwrap());
            assert_eq!(synack[13], SYN | ACK);
            // Not acknowledged: only the timer can bring it again.
            settled(&link);
            announced(&link, &told);
            let (_, _, again) = payload(&link.receive().unwrap());
            assert_eq!((again[13], be32(&again[4..])), (SYN | ACK, be32(&synack[4..])));
            drop(listener);
        }

        #[test]
        fn frames_that_wait_before_the_machine_asks_are_found_and_announced() {
            let mut link = Pumped::new(without_ping()).unwrap();
            link.send(&arp_request()); // its answer waits
            let (tell, told) = channel();
            assert!(link.wake_with(Arc::new(move || {
                let _ = tell.send(());
            })));
            announced(&link, &told);
            arp_reply(&link.receive().unwrap());
        }

        #[test]
        fn dropping_the_link_stops_its_thread_and_closes_its_ports() {
            let mut nat = without_ping();
            nat.forward(0, 23).unwrap_or_else(|e| panic!("{e}"));
            let port = nat.forwards[0].0.local_addr().unwrap().port();
            let (link, _told) = pumped(nat);
            settled(&link);
            let (done, dropped) = channel();
            std::thread::spawn(move || {
                drop(link);
                let _ = done.send(());
            });
            dropped.recv_timeout(GIVE_UP).expect("the thread stopped in time");
            TcpListener::bind((Ipv4Addr::LOCALHOST, port)).expect("the forwarded port is free");
        }

        /// An accept that fails, other than for want of a connection,
        /// leaves the listeners out of the poll set until a retry time,
        /// which the deadline holds. Out of descriptors (EMFILE), a Linux
        /// host leaves the connection in the listener's queue, which stays
        /// readable and would wake the thread again and again (Granny's
        /// review). Forced here with a socket that cannot accept at all.
        #[test]
        fn a_failed_accept_leaves_the_listeners_out_until_a_retry() {
            use crate::pump::HostSide;
            use std::os::fd::{AsRawFd, OwnedFd};
            let mut nat = without_ping();
            let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
            udp.set_nonblocking(true).unwrap();
            let cannot = TcpListener::from(OwnedFd::from(udp));
            let fd = cannot.as_raw_fd();
            let failed = cannot.accept().err().map(|e| e.kind());
            assert!(failed.is_some_and(|k| k != ErrorKind::WouldBlock), "{failed:?}");
            nat.forwards.push((cannot, 23));
            let before = Instant::now();
            nat.pass();
            let after = Instant::now();
            let mut set = Vec::new();
            nat.interest(&mut set);
            assert!(set.iter().all(|p| p.fd() != fd), "the listener is left out");
            let retry = nat.deadline().expect("a retry time");
            assert!(retry >= before + ACCEPT_RETRY && retry <= after + ACCEPT_RETRY);
        }

        /// After the retry time a connection waiting in a listener is
        /// accepted, the hold is cleared and the listener is waited on
        /// again; before it, nothing is accepted (Granny's re-review: with
        /// the hold never cleared the thread would spin on a past deadline
        /// and forwards would never accept again).
        #[test]
        fn after_the_retry_a_waiting_connection_is_accepted_and_the_hold_ends() {
            use crate::pump::HostSide;
            use std::os::fd::{AsRawFd, OwnedFd};
            let mut nat = without_ping();
            let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
            udp.set_nonblocking(true).unwrap();
            nat.forwards.push((TcpListener::from(OwnedFd::from(udp)), 23));
            nat.pass();
            assert!(nat.accept_retry.is_some(), "the failed accept holds the ports off");
            // The failing listener goes; a real one arrives with a connection.
            nat.forwards.clear();
            nat.forward(0, 24).unwrap_or_else(|e| panic!("{e}"));
            let port = nat.forwards[0].0.local_addr().unwrap().port();
            let _host = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
            nat.pass();
            assert_eq!(nat.tcp.len(), 0, "nothing is accepted while the ports are held off");
            // The retry time is host time, so the test waits it out.
            std::thread::sleep(ACCEPT_RETRY + Duration::from_millis(30));
            nat.pass();
            assert_eq!(nat.tcp.len(), 1, "the waiting connection is accepted after the retry");
            assert!(nat.accept_retry.is_none(), "the hold ends");
            let fd = nat.forwards[0].0.as_raw_fd();
            let mut set = Vec::new();
            nat.interest(&mut set);
            assert!(set.iter().any(|p| p.fd() == fd), "the listener is waited on again");
        }

        /// Out of descriptors, a host connection to a forwarded port
        /// cannot be accepted and stays in the listener's queue, so the
        /// listener stays readable. The thread must not wake for it again
        /// and again. Lowers the process's descriptor limit: run alone,
        /// `cargo test -p detrytus-cli --bin detrytus -- --ignored --exact
        /// nat::tests::pumped::a_connection_that_cannot_be_accepted_leaves_the_thread_waiting`.
        /// (Granny's review; a macOS host takes the connection off the
        /// queue and closes it, so it passes there either way.)
        #[test]
        #[ignore = "lowers the process's descriptor limit: run alone"]
        fn a_connection_that_cannot_be_accepted_leaves_the_thread_waiting() {
            #[repr(C)]
            struct Rlimit {
                cur: u64,
                max: u64,
            }
            unsafe extern "C" {
                fn getrlimit(resource: i32, rlp: *mut Rlimit) -> i32;
                fn setrlimit(resource: i32, rlp: *const Rlimit) -> i32;
            }
            #[cfg(target_os = "linux")]
            const RLIMIT_NOFILE: i32 = 7;
            #[cfg(not(target_os = "linux"))]
            const RLIMIT_NOFILE: i32 = 8;

            let mut nat = without_ping();
            nat.forward(0, 23).unwrap_or_else(|e| panic!("{e}"));
            nat.guest_mac = GUEST_MAC;
            let port = nat.forwards[0].0.local_addr().unwrap().port();
            let (link, _told) = pumped(nat);
            settled(&link);

            let mut was = Rlimit { cur: 0, max: 0 };
            // SAFETY: both read or write one Rlimit, valid for the call.
            assert_eq!(unsafe { getrlimit(RLIMIT_NOFILE, &mut was) }, 0);
            let low = Rlimit { cur: 256.min(was.cur), max: was.max };
            assert_eq!(unsafe { setrlimit(RLIMIT_NOFILE, &low) }, 0);
            // Every descriptor taken but one, which the host's connect takes.
            let mut taken = Vec::new();
            while let Ok(f) = std::fs::File::open("/dev/null") {
                taken.push(f);
            }
            taken.pop();
            let host = TcpStream::connect((Ipv4Addr::LOCALHOST, port));
            let passes = passes_while_quiet(&link, QUIET);
            drop(taken);
            assert_eq!(unsafe { setrlimit(RLIMIT_NOFILE, &was) }, 0);
            host.expect("the host connects, into the listener's queue");
            // One pass as the connect arrives and at most one more as the
            // retry time ends inside the window; a spin makes thousands.
            assert!(passes <= 2, "{passes} passes while the accept fails");
        }

        #[test]
        fn an_idle_link_leaves_its_thread_waiting() {
            let mut nat = without_ping();
            nat.forward(0, 23).unwrap_or_else(|e| panic!("{e}"));
            let server = UdpSocket::bind("127.0.0.1:0").unwrap();
            let (mut link, _told) = pumped(nat);
            // A UDP port of the machine's, so its socket is waited on too.
            link.send(&hello(server.local_addr().unwrap().port()));
            settled(&link);
            assert_eq!(link.with(|nat| nat.udp.len()), 1);
            let passes = passes_while_quiet(&link, QUIET);
            assert!(passes <= 1, "{passes} passes with nothing to do");
        }

        /// A connection whose reads the link holds back, its buffer for the
        /// machine full and more from the host unread in the socket.
        fn held_back() -> (Pumped<UserLink>, TcpStream, u32, u16) {
            let (link, _told, mut host, iss, port) = connected();
            host.set_nonblocking(true).unwrap();
            let chunk = [7u8; 65536];
            let mut left = BUFFER + chunk.len();
            until("the link holds back its reads", || {
                match host.write(&chunk[..left.min(chunk.len())]) {
                    Ok(n) => left -= n,
                    Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                    Err(e) => panic!("{e}"),
                }
                left == 0 && link.with(|nat| nat.tcp.values().all(|f| !f.reads()))
            });
            // What the host wrote may still be on its way.
            let unread = || stream(&link, |s| events_now(s, POLLIN) & POLLIN != 0);
            until("the host's data waits in the socket", unread);
            settled(&link);
            (link, host, iss, port)
        }

        /// Make closing `stream` send a reset (SO_LINGER with no time).
        fn reset_on_close(stream: &TcpStream) {
            use std::os::fd::AsRawFd;
            #[repr(C)]
            struct Linger {
                on: i32,
                secs: i32,
            }
            unsafe extern "C" {
                // As net.rs declares it; the value is cast to its pointer.
                fn setsockopt(fd: i32, level: i32, name: i32, value: *const i32, len: u32) -> i32;
            }
            #[cfg(target_os = "linux")]
            const SOL_SOCKET_SO_LINGER: (i32, i32) = (1, 13);
            #[cfg(not(target_os = "linux"))]
            const SOL_SOCKET_SO_LINGER: (i32, i32) = (0xffff, 0x80);
            let (level, name) = SOL_SOCKET_SO_LINGER;
            let linger = Linger { on: 1, secs: 0 };
            let len = std::mem::size_of::<Linger>() as u32;
            // SAFETY: `linger` is valid for `len` bytes for the call, and
            // the descriptor is the stream's own, open while it lives.
            let got = unsafe {
                setsockopt(stream.as_raw_fd(), level, name, (&raw const linger).cast(), len)
            };
            assert_eq!(got, 0, "SO_LINGER: {}", std::io::Error::last_os_error());
        }

        #[test]
        fn a_connection_held_back_leaves_the_thread_waiting() {
            let (link, _host, _, _) = held_back();
            let passes = passes_while_quiet(&link, QUIET);
            assert!(passes <= 1, "{passes} passes while the reads are held back");
        }

        #[test]
        fn a_connection_held_back_and_hung_up_leaves_the_thread_waiting() {
            let (mut link, host, iss, port) = held_back();
            // The host resets rather than ending: a FIN would wait behind
            // the data the link holds back, in a window that is shut, and
            // Linux reports a hang-up only once both ways are closed.
            reset_on_close(&host);
            drop(host);
            // The machine's end too, so the socket is closed both ways.
            link.send(&segment(GATEWAY, 40000, port, 101, iss + 1, ACK | FIN, &[]));
            until("the socket hangs up", || {
                stream(&link, |s| events_now(s, POLLIN) & POLLHUP != 0)
            });
            settled(&link);
            let passes = passes_while_quiet(&link, QUIET);
            assert!(passes <= 1, "{passes} passes after the hang-up");
        }
    }
}
