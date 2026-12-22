//! `run --threads`: parallel mode (#114, docs/platform.md, Rounds and
//! parallel mode), each running hart on a host thread of its own
//! (detrytus-parallel). Kept apart from rounds mode's `run_on`: the two
//! share the setup's options and the way an outcome is told, not a loop.
//!
//! This thread keeps the console: it waits for keys (a live console
//! still open) or for the run's end, then under the devices' lock hands
//! over what was typed and takes what was written.

use std::collections::BTreeMap;
use std::io::Write;
use std::time::Duration;

use detrytus_core::bus::Console;
use detrytus_parallel::{Ended, Parallel, Tend};

use crate::live::Typed;
use crate::program::load_or_boot;
use crate::{
    Fail, LIVE_WAIT, NOT_IMPLEMENTED, RunArgs, STEP_LIMIT, STOPPED, UNHANDLED_TRAP, live,
    read_input, unhandled,
};

/// Run `args` in parallel mode.
pub(crate) fn run(args: &RunArgs) -> Result<u8, Fail> {
    let mut machine = Parallel::new(args.ram_pages, args.seed.unwrap_or(0), args.harts);
    if args.seed.is_none() {
        machine.use_host_entropy();
    }
    // Each hart's thread compiles its hot code, as rounds mode does,
    // unless --no-jit.
    if !args.no_jit {
        machine.use_jit(detrytus_jit::HOT);
    }
    for &(time, change) in &args.hotplug {
        machine.schedule(time, change).expect("checked when parsed");
    }
    let bus = machine.bus();
    bus.clock.source = args.clock;
    bus.latency = args.device_latency;
    for (addr, tryte) in load_or_boot(&args.files)?.trytes {
        bus.poke(addr, tryte);
    }
    if let Some(path) = &args.input {
        bus.console.feed(&read_input(path)?);
    }
    // As in rounds mode: without a live console no more input comes.
    if !args.live {
        bus.console.closed = true;
    }
    if let Some((rows, columns)) = args.console_size {
        (bus.console.rows, bus.console.columns) = (rows, columns);
    }
    if let Some(spec) = &args.disk {
        bus.block.disk = Some(Box::new(spec.open()?));
    }
    if let Some(spec) = &args.net {
        bus.net.link = Some(spec.open(&args.forwards)?);
    }
    if let Some(mac) = args.mac {
        bus.net.mac = mac;
    }
    let mut live = args.live.then(|| {
        let terminal = std::io::IsTerminal::is_terminal(&std::io::stdin());
        live::Live::start(terminal, terminal && args.console_size.is_none())
    });
    // Before the harts start: the boot ROM asks at once whether there is
    // a terminal.
    if let Some((rows, columns)) = live.as_mut().and_then(|live| live.first.take()) {
        let console = &mut machine.bus().console;
        (console.rows, console.columns) = (rows, columns);
    }
    // This thread waits only for keys: the device thread looks at the
    // link, when it announces a frame or on its schedule.
    let take = live.as_mut().map(|live| move |wait| live.take(wait));
    let report = machine.run_with(|tend| keep_console(tend, take, LIVE_WAIT));
    drop(live); // the terminal as it was, before the last output
    write_out(std::mem::take(&mut machine.bus().console.output));
    if let (true, Ended::Exit(code)) = (args.stats, &report.ended) {
        let harts = |counts: &BTreeMap<i64, i64>| {
            counts.iter().map(|(h, n)| format!("{h}:{n}")).collect::<Vec<_>>().join(" ")
        };
        eprintln!(
            "\ndetrytus: {:.3} s, exit {code}, instret {}, compiled {}, compiles {}, drops {}",
            report.wall.as_secs_f64(),
            harts(&report.instret),
            harts(&report.compiled),
            harts(&report.compiles),
            harts(&report.drops)
        );
    }
    told(report.ended)
}

/// How a run that ended so is told: the status, or the message and
/// status, as rounds mode tells its outcomes.
fn told(ended: Ended) -> Result<u8, Fail> {
    match ended {
        // The low byte, as rounds mode gives it.
        Ended::Exit(code) => Ok((code & 0xFF) as u8),
        Ended::Unhandled { hart, cause, tval, pc, ring } => {
            Err(unhandled(hart, cause, tval, pc, ring))
        }
        Ended::Unsupported(what) => {
            Err(Fail::after_output(format!("not implemented yet: {what}"), NOT_IMPLEMENTED))
        }
        // No hart can run again and nothing will power off; rounds mode
        // would run on to its step limit, so the status is the step
        // limit's (CONTEXT.md, #114 stage 3).
        Ended::AllStopped => {
            Err(Fail::after_output("every hart has stopped".to_string(), STEP_LIMIT))
        }
        Ended::Stopped => Err(Fail::after_output("stopped".to_string(), STOPPED)),
        Ended::Host(what) => {
            Err(Fail::after_output(format!("internal error: {what}"), UNHANDLED_TRAP))
        }
    }
}

/// What the console's loop needs of a run: `Tend`, or a fake in tests.
trait Tending {
    fn wait(&self, timeout: Duration) -> bool;
    fn stop(&self);
    /// `f` with the console under the devices' lock; None once the run
    /// has ended.
    fn console<T>(&self, f: impl FnOnce(&mut Console) -> T) -> Option<T>;
}

impl Tending for Tend<'_> {
    fn wait(&self, timeout: Duration) -> bool {
        Tend::wait(self, timeout)
    }

    fn stop(&self) {
        Tend::stop(self)
    }

    fn console<T>(&self, f: impl FnOnce(&mut Console) -> T) -> Option<T> {
        self.devices(|bus| f(&mut bus.console))
    }
}

/// The console, from this thread, until the run ends: wait for keys (or,
/// with no live console or once it has closed, for the end), then hand
/// them over and take the output, under the devices' lock. `take` is the
/// live console's `Live::take`.
fn keep_console(
    tend: &impl Tending,
    mut take: Option<impl FnMut(Duration) -> Typed>,
    wait: Duration,
) {
    // Set once the live console has closed (Ctrl-D, or the end of a
    // pipe): `take` no longer waits then, so the run is waited on, and
    // `take` only looked at for a new size.
    let mut closed = false;
    loop {
        let typed = match take.as_mut() {
            Some(take) if !closed => Some(take(wait)),
            Some(take) => {
                tend.wait(wait);
                Some(take(Duration::ZERO))
            }
            None => {
                tend.wait(wait);
                None
            }
        };
        // Ctrl-]: stopped before the machine sees anything more, as
        // rounds mode stops before it steps again.
        if typed.as_ref().is_some_and(|t| t.stop) {
            tend.stop();
        }
        closed |= typed.as_ref().is_some_and(|t| t.closed);
        let output = tend.console(|console| {
            if let Some(typed) = &typed {
                console.feed(&typed.text);
                console.closed |= typed.closed;
                if let Some((rows, columns)) = typed.size {
                    (console.rows, console.columns) = (rows, columns);
                }
            }
            std::mem::take(&mut console.output)
        });
        let Some(output) = output else { return };
        write_out(output);
    }
}

/// Write console output, best effort, as rounds mode does: a closed
/// pipe ends nothing.
fn write_out(output: Vec<u32>) {
    if output.is_empty() {
        return;
    }
    let text: String = output.iter().map(|&c| char::from_u32(c).unwrap_or('\u{FFFD}')).collect();
    let mut stdout = std::io::stdout();
    let _ = stdout.write_all(text.as_bytes()).and_then(|()| stdout.flush());
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use super::*;

    /// `told`'s message and status, or the status of a run that exited.
    fn tell(ended: Ended) -> (String, u8) {
        match told(ended) {
            Ok(status) => (String::new(), status),
            Err(Fail(message, status)) => (message, status),
        }
    }

    #[test]
    fn each_way_a_run_ends_is_told_as_in_rounds_mode() {
        assert_eq!(tell(Ended::Exit(3)), (String::new(), 3));
        assert_eq!(tell(Ended::Exit(259)), (String::new(), 3), "the low byte");
        assert_eq!(tell(Ended::Exit(-1)), (String::new(), 255), "the low byte");
        let trap = Ended::Unhandled { hart: -1, cause: 7, tval: 300, pc: 9, ring: -1 };
        assert_eq!(
            tell(trap),
            (
                "\ndetrytus: unhandled trap: cause +7 at pc 9 in ring -1, tval 300 on hart -1"
                    .to_string(),
                70
            )
        );
        let what = "an instruction".to_string();
        assert_eq!(
            tell(Ended::Unsupported(what)),
            ("\ndetrytus: not implemented yet: an instruction".to_string(), 69)
        );
        assert_eq!(
            tell(Ended::AllStopped),
            ("\ndetrytus: every hart has stopped".to_string(), 124)
        );
        assert_eq!(tell(Ended::Stopped), ("\ndetrytus: stopped".to_string(), 130));
        assert_eq!(
            tell(Ended::Host("a panic".to_string())),
            ("\ndetrytus: internal error: a panic".to_string(), 70)
        );
    }

    /// A run, as far as the console's loop sees it: what it was asked,
    /// in order, and a console. It ends after `turns` waits, when
    /// stopped, or after 20 looks, so that a loop that spins fails.
    #[derive(Default)]
    struct Fake {
        calls: RefCell<Vec<String>>,
        console: RefCell<Console>,
        turns: Cell<u32>,
        ended: Cell<bool>,
    }

    impl Tending for Fake {
        fn wait(&self, timeout: Duration) -> bool {
            self.calls.borrow_mut().push(format!("wait {timeout:?}"));
            self.turns.set(self.turns.get().saturating_sub(1));
            self.ended.set(self.ended.get() || self.turns.get() == 0);
            self.ended.get()
        }

        fn stop(&self) {
            self.calls.borrow_mut().push("stop".to_string());
            self.ended.set(true);
        }

        fn console<T>(&self, f: impl FnOnce(&mut Console) -> T) -> Option<T> {
            self.calls.borrow_mut().push("console".to_string());
            let looks = self.calls.borrow().iter().filter(|c| *c == "console").count();
            self.ended.set(self.ended.get() || looks > 20);
            (!self.ended.get()).then(|| f(&mut self.console.borrow_mut()))
        }
    }

    const WAIT: Duration = Duration::from_millis(20);

    /// Once the live console has closed, `take` returns at once; the loop
    /// then waits on the run before each look, and looks without waiting,
    /// so it does not spin on the devices' lock.
    #[test]
    fn a_closed_live_console_waits_on_the_run() {
        let fake = Fake { turns: Cell::new(3), ..Default::default() };
        let takes = RefCell::new(Vec::new());
        let take = |wait: Duration| {
            takes.borrow_mut().push(wait);
            Typed {
                text: "ok".to_string(),
                closed: takes.borrow().len() == 1,
                ..Default::default()
            }
        };
        keep_console(&fake, Some(take), WAIT);
        assert_eq!(*takes.borrow(), [WAIT, Duration::ZERO, Duration::ZERO, Duration::ZERO]);
        let calls = fake.calls.borrow().join(", ");
        let wait = format!("wait {WAIT:?}");
        assert_eq!(
            calls,
            format!("console, {wait}, console, {wait}, console, {wait}, console"),
            "a wait on the run before each look once closed"
        );
        assert!(fake.console.borrow().closed);
    }

    /// Ctrl-] stops the run before what was typed with it, or the close,
    /// reaches the machine: a guest that powers off at the end of its
    /// input must not end the run first.
    #[test]
    fn ctrl_close_bracket_stops_before_the_machine_sees_more() {
        let fake = Fake { turns: Cell::new(10), ..Default::default() };
        let take = |_: Duration| Typed {
            text: "typed".to_string(),
            closed: true,
            stop: true,
            ..Default::default()
        };
        keep_console(&fake, Some(take), WAIT);
        assert_eq!(fake.calls.borrow().join(", "), "stop, console");
        let console = fake.console.borrow();
        assert!(console.input.is_empty() && !console.closed, "the machine saw it");
    }

    /// With no live console the loop waits on the run and takes the
    /// output, until the run has ended.
    #[test]
    fn with_no_live_console_the_loop_waits_on_the_run() {
        let fake = Fake { turns: Cell::new(2), ..Default::default() };
        fake.console.borrow_mut().output = "hi".chars().map(u32::from).collect();
        keep_console(&fake, None::<fn(Duration) -> Typed>, WAIT);
        let wait = format!("wait {WAIT:?}");
        assert_eq!(fake.calls.borrow().join(", "), format!("{wait}, console, {wait}, console"));
        assert!(fake.console.borrow().output.is_empty(), "the output was taken");
    }
}
