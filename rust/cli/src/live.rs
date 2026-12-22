//! A live console for `run`: what is typed reaches the machine as it is
//! typed, not queued up front as `--input` is.
//!
//! A thread reads stdin and hands the bytes over. On a terminal, the
//! terminal is put in a raw-ish mode (no line editing, no echo, no
//! signals) so that every key, backspace and Ctrl-C included, goes to
//! the program, which echoes what it wants to; Ctrl-D then closes the
//! console and Ctrl-] stops the machine. The terminal is put back when
//! the run ends. From a pipe, the bytes are passed on as they come and
//! the end of the pipe closes the console.
//!
//! On a terminal the console's size registers follow the terminal's
//! size: `stty size` is asked at the start and every SIZE_EVERY after,
//! so a window made larger or smaller is seen within a second.
//!
//! In rounds mode the console also keeps time while the machine is idle
//! (`turn`): it waits for a key, a frame the network link announces
//! (`Live::ready`) or the time the machine waits for, whichever comes
//! first, then tells the machine how long that took.

use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use detrytus_core::net::Ready;
use detrytus_core::ram::Ram;
use detrytus_core::{Idle, Machine};

/// Ctrl-D: on a terminal, closes the console.
const END: u8 = 0x04;
/// Ctrl-]: on a terminal, stops the machine (as telnet's escape).
const STOP: u8 = 0x1d;
/// How often the terminal's size is asked again.
const SIZE_EVERY: Duration = Duration::from_millis(500);
/// How fast the clock moves while every hart waits in a live rounds run:
/// ticks per second of real time, so that a program sleeping a million
/// ticks sleeps about a second rather than not at all. Running, the
/// clock still moves a tick per step.
const TICKS_PER_SECOND: i64 = 1_000_000;

/// What has been typed since the last look.
#[derive(Default)]
pub struct Typed {
    pub text: String,
    /// No more will come: the console closes once `text` is read.
    pub closed: bool,
    /// Ctrl-] on a terminal: stop the machine.
    pub stop: bool,
    /// The terminal's rows and columns, when they are new.
    pub size: Option<(i64, i64)>,
    /// The network link announced a frame (`Live::ready`).
    pub link: bool,
}

/// What the console's threads, and the link, hand over.
enum Message {
    /// Bytes from stdin.
    Bytes(Vec<u8>),
    /// Stdin has ended.
    End,
    /// The terminal's new size.
    Size((i64, i64)),
    /// The network link has frames for the machine.
    Link,
}

pub struct Live {
    /// Everything the threads and the link hand over, in one channel, so
    /// that a wait ends on whichever comes first.
    messages: Receiver<Message>,
    /// Kept so the channel stays open for the link once stdin has ended,
    /// and handed to it (`ready`).
    sender: Sender<Message>,
    /// Set while a `Message::Link` waits to be taken: the link's calls
    /// coalesce into one.
    announced: Arc<AtomicBool>,
    /// The start of a character whose other bytes are still to come.
    partial: Vec<u8>,
    /// Set on a terminal: the mode to put back, and Ctrl-D/Ctrl-] apply.
    raw: Option<RawMode>,
    ended: bool,
    /// The size asked at the start, until the first look takes it, or
    /// `threads::run` does, whose harts do not wait for a look.
    pub first: Option<(i64, i64)>,
}

impl Live {
    /// `follow_size`: keep the console's size the terminal's.
    pub fn start(terminal: bool, follow_size: bool) -> Live {
        let raw = if terminal { RawMode::enter() } else { None };
        // The first size is asked at once, so the machine never starts
        // without it.
        let first = if follow_size { terminal_size() } else { None };
        let live = Live::new(raw, first);
        if follow_size {
            let send = live.sender.clone();
            std::thread::spawn(move || {
                let mut last = first;
                loop {
                    std::thread::sleep(SIZE_EVERY);
                    let now = terminal_size();
                    if let Some(size) = now
                        && now != last
                    {
                        if send.send(Message::Size(size)).is_err() {
                            break;
                        }
                        last = now;
                    }
                }
            });
        }
        let send = live.sender.clone();
        std::thread::spawn(move || {
            let mut stdin = std::io::stdin();
            let mut buf = [0u8; 256];
            loop {
                match stdin.read(&mut buf) {
                    Ok(0) | Err(_) => {
                        let _ = send.send(Message::End);
                        break;
                    }
                    Ok(n) => {
                        if send.send(Message::Bytes(buf[..n].to_vec())).is_err() {
                            break;
                        }
                    }
                }
            }
        });
        live
    }

    /// A console with nothing feeding it yet.
    fn new(raw: Option<RawMode>, first: Option<(i64, i64)>) -> Live {
        let (sender, messages) = channel();
        let announced = Arc::new(AtomicBool::new(false));
        Live { messages, sender, announced, partial: Vec::new(), raw, ended: false, first }
    }

    /// What the network link calls when frames wait for the machine
    /// (`Bus::listen`): it ends a wait, and the next `wait` says so
    /// (`Typed::link`). Calls coalesce until that `wait` takes it.
    pub fn ready(&self) -> Ready {
        let (announced, sender) = (Arc::clone(&self.announced), self.sender.clone());
        Arc::new(move || {
            if !announced.swap(true, Ordering::AcqRel) {
                let _ = sender.send(Message::Link);
            }
        })
    }

    /// What has been typed, waiting up to `wait` for the first of it;
    /// once the console has closed, at once. A new terminal size ends
    /// the wait too, with nothing typed: parallel mode's console loop
    /// then hands the size over and waits again.
    pub fn take(&mut self, wait: Duration) -> Typed {
        self.wait(Some(if self.ended { Duration::ZERO } else { wait }))
    }

    /// What has come, typed or announced, waiting up to `wait` (None:
    /// until something comes) for the first of it, whether or not the
    /// console has closed.
    pub fn wait(&mut self, wait: Option<Duration>) -> Typed {
        let mut typed = Typed { size: self.first.take(), ..Default::default() };
        let first = match wait {
            Some(wait) if wait.is_zero() => self.messages.try_recv().ok(),
            Some(wait) => self.messages.recv_timeout(wait).ok(),
            None => self.messages.recv().ok(),
        };
        let mut bytes = Vec::new();
        let mut next = first;
        while let Some(message) = next {
            match message {
                // Once closed, what is typed goes nowhere.
                Message::Bytes(_) | Message::End if self.ended || typed.closed => {}
                Message::Bytes(b) => bytes.extend_from_slice(&b),
                Message::End => typed.closed = true,
                Message::Size(size) => typed.size = Some(size),
                // Cleared before the machine looks, so a frame that comes
                // after the look is announced again.
                Message::Link => {
                    self.announced.store(false, Ordering::Release);
                    typed.link = true;
                }
            }
            next = self.messages.try_recv().ok();
        }
        if self.ended {
            return typed;
        }
        if self.raw.is_some()
            && let Some(i) = bytes.iter().position(|&b| b == END || b == STOP)
        {
            typed.stop = bytes[i] == STOP;
            typed.closed = true;
            bytes.truncate(i);
        }
        self.partial.extend_from_slice(&bytes);
        typed.text = self.decode(typed.closed);
        self.ended = typed.closed;
        typed
    }

    /// The whole characters in `partial`, leaving an unfinished one there
    /// unless nothing more will come. Bytes that are not UTF-8 become
    /// U+FFFD.
    fn decode(&mut self, last: bool) -> String {
        let mut text = String::new();
        loop {
            match std::str::from_utf8(&self.partial) {
                Ok(s) => {
                    text.push_str(s);
                    self.partial.clear();
                    return text;
                }
                Err(e) => {
                    let good = e.valid_up_to();
                    text.push_str(std::str::from_utf8(&self.partial[..good]).unwrap());
                    match e.error_len() {
                        Some(bad) => {
                            text.push('\u{FFFD}');
                            self.partial.drain(..good + bad);
                        }
                        None => {
                            self.partial.drain(..good);
                            if last {
                                text.push('\u{FFFD}');
                                self.partial.clear();
                            }
                            return text;
                        }
                    }
                }
            }
        }
    }
}

/// The terminal's rows and columns, from `stty size`; None where it
/// cannot say (no stty, or a size of 0 by 0, as some terminals report).
fn terminal_size() -> Option<(i64, i64)> {
    let out = Command::new("stty").arg("size").stdin(Stdio::inherit()).output().ok()?;
    let text = String::from_utf8(out.stdout).ok()?;
    let mut words = text.split_whitespace().map(|w| w.parse::<i64>().ok());
    let (rows, columns) = (words.next()??, words.next()??);
    (out.status.success() && rows > 0 && columns > 0).then_some((rows, columns))
}

/// The terminal's settings before the run, put back when dropped.
struct RawMode(String);

impl RawMode {
    /// None where stty is missing or refuses: the run goes on with the
    /// terminal as it is.
    fn enter() -> Option<RawMode> {
        let saved = Command::new("stty").arg("-g").stdin(Stdio::inherit()).output().ok()?;
        if !saved.status.success() {
            return None;
        }
        let saved = String::from_utf8(saved.stdout).ok()?.trim().to_string();
        // icrnl: Enter is a newline to a program, whatever the terminal did.
        let set = Command::new("stty")
            .args([
                "icrnl", "-icanon", "-echo", "-isig", "-iexten", "-ixon", "min", "1", "time", "0",
            ])
            .stdin(Stdio::inherit())
            .status()
            .ok()?;
        set.success().then_some(RawMode(saved))
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        let _ = Command::new("stty").arg(&self.0).stdin(Stdio::inherit()).status();
    }
}

/// Between two chunks of a live rounds run: wait as long as the machine
/// does, then hand it what came and the real time that passed. `take`
/// waits (None: until something comes) and says how long it waited.
/// True if Ctrl-] stopped the machine.
pub fn turn<R: Ram>(
    machine: &mut Machine<R>,
    take: impl FnOnce(Option<Duration>) -> (Typed, Duration),
) -> bool {
    let stalled = machine.take_stalled();
    let console = &machine.bus.console;
    // A key may come, and none waits to be read.
    let keys = console.input.is_empty() && !console.closed;
    let wait = match machine.idle() {
        Some(Idle::Until(t)) => Some(real_time(t - machine.time)),
        Some(Idle::Outside) => None,
        // Nothing inside the machine can wake a hart: a little wait for
        // a key, rather than spin.
        None if stalled && keys => Some(crate::LIVE_WAIT),
        None => Some(Duration::ZERO),
    };
    let (typed, waited) = take(wait);
    machine.pass_idle(ticks(waited));
    // Every announcement brings a look: the link announces a frame once,
    // and a frame left in it would wait for the next.
    if typed.link {
        machine.bus.look_at_link();
    }
    let console = &mut machine.bus.console;
    console.feed(&typed.text);
    console.closed |= typed.closed;
    if let Some((rows, columns)) = typed.size {
        (console.rows, console.columns) = (rows, columns);
    }
    typed.stop
}

/// `ticks` of an idle machine's clock as real time.
fn real_time(ticks: i64) -> Duration {
    let micros = i128::from(ticks.max(0)) * 1_000_000 / i128::from(TICKS_PER_SECOND);
    Duration::from_micros(u64::try_from(micros).unwrap_or(u64::MAX))
}

/// Real time as ticks of an idle machine's clock.
fn ticks(waited: Duration) -> i64 {
    let ticks = waited.as_micros() * TICKS_PER_SECOND as u128 / 1_000_000;
    i64::try_from(ticks).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use detrytus_asm::assemble;

    use super::*;

    /// Waits (wrs) until a deadline 100,000 ticks away.
    const SLEEPER: &str = "
            .equ  DATA, 19683
            li    s0, DATA
            lr    t0, (s0)
            csrr  t1, time
            li    t2, 100000
            add   s1, t1, t2
            wrs   s1
        1:  j     1b
    ";

    /// Waits in `wfi` for good.
    const WAITER: &str = "1: wfi\n j 1b\n";

    fn machine(source: &str) -> Machine {
        let mut m = Machine::new(729, 1);
        for (addr, tryte) in assemble(source, None).unwrap().trytes {
            m.bus.poke(addr, tryte);
        }
        m.set_real_time(true);
        m
    }

    /// A link the outside world may send on, which announces its frames.
    struct Outside;

    impl detrytus_core::net::Link for Outside {
        fn send(&mut self, _: &[u8]) {}
        fn receive(&mut self) -> Option<Vec<u8>> {
            None
        }
        fn may_receive(&self) -> bool {
            true
        }
        fn wake_with(&mut self, _: Ready) -> bool {
            true
        }
    }

    /// Runs a chunk, then one turn whose wait gives `came` after
    /// `waited`: the wait asked for, and the clock before and after the
    /// turn.
    fn one_turn(m: &mut Machine, came: Typed, waited: Duration) -> (Option<Duration>, i64, i64) {
        m.run_until_stalled(1000);
        let asked = RefCell::new(None);
        let before = m.time;
        turn(m, |wait| {
            *asked.borrow_mut() = Some(wait);
            (came, waited)
        });
        (asked.into_inner().expect("never waited"), before, m.time)
    }

    #[test]
    fn an_idle_machine_is_waited_for_until_its_deadline_and_no_further() {
        let mut m = machine(SLEEPER);
        let (asked, before, after) = one_turn(&mut m, Typed::default(), Duration::from_secs(1));
        let deadline = m.boot_hart().reg("s1").unwrap();
        let left = u64::try_from(deadline - before).unwrap();
        assert_eq!(asked, Some(Duration::from_micros(left)));
        assert_eq!(after, deadline, "the wait overran; the clock stops at the deadline");
    }

    #[test]
    fn a_key_ends_the_wait_and_the_clock_moves_by_the_time_waited() {
        let mut m = machine(SLEEPER);
        let typed = Typed { text: "x".to_string(), ..Default::default() };
        let (_, before, after) = one_turn(&mut m, typed, Duration::from_micros(300));
        assert_eq!(after, before + 300);
        assert_eq!(m.bus.console.input.len(), 1, "the key reached the console");
    }

    #[test]
    fn waiting_on_the_outside_waits_until_something_comes_then_looks() {
        let mut m = machine(WAITER);
        m.bus.net.link = Some(Box::new(Outside));
        assert!(m.bus.listen(Arc::new(|| {})));
        let came = Typed { link: true, ..Default::default() };
        let (asked, before, after) = one_turn(&mut m, came, Duration::from_micros(300));
        assert_eq!(asked, None, "a wait with no end");
        assert_eq!(after, before + 300);
        assert!(m.bus.net.look, "the next round looks at the link");
    }

    #[test]
    fn a_frame_announced_while_running_is_looked_at_next_round() {
        let mut m = machine("1: j 1b\n");
        let came = Typed { link: true, ..Default::default() };
        let (asked, before, after) = one_turn(&mut m, came, Duration::from_millis(5));
        assert_eq!(asked, Some(Duration::ZERO), "running: no wait");
        assert_eq!(after, before, "running, the clock counts steps, not real time");
        assert!(m.bus.net.look);
    }

    #[test]
    fn a_stalled_machine_waits_a_little_for_a_key_if_one_can_come() {
        let mut m = machine(WAITER);
        let (asked, before, after) = one_turn(&mut m, Typed::default(), crate::LIVE_WAIT);
        assert_eq!(asked, Some(crate::LIVE_WAIT));
        assert_eq!(after, before, "a stall moves no clock");
        let mut m = machine(WAITER);
        m.bus.console.closed = true;
        let (asked, ..) = one_turn(&mut m, Typed::default(), Duration::ZERO);
        assert_eq!(asked, Some(Duration::ZERO), "no key can come");
    }

    #[test]
    fn the_link_s_calls_coalesce_until_a_wait_takes_one() {
        let mut live = Live::new(None, None);
        let ready = live.ready();
        ready();
        ready();
        assert!(live.wait(Some(Duration::ZERO)).link);
        assert!(!live.wait(Some(Duration::ZERO)).link, "two calls, one message");
        ready();
        assert!(live.wait(Some(Duration::ZERO)).link, "a call after the wait took one");
    }

    #[test]
    fn a_closed_console_still_hears_the_link() {
        let mut live = Live::new(None, None);
        live.sender.send(Message::End).unwrap();
        assert!(live.wait(Some(Duration::ZERO)).closed);
        live.ready()();
        // Bounded only so that a broken `ready` fails rather than hangs.
        let typed = live.wait(Some(Duration::from_secs(10)));
        assert!(typed.link && !typed.closed);
        live.sender.send(Message::Bytes(b"late".to_vec())).unwrap();
        assert!(live.take(Duration::from_secs(10)).text.is_empty(), "take waits no more");
    }
}
