//! `run --threads`: parallel mode (#114, docs/platform.md, Rounds and
//! parallel mode), each running hart on a host thread of its own
//! (detrytus-parallel). Kept apart from rounds mode's `run_on`: the two
//! share the setup's options and the way an outcome is told, not a loop.
//!
//! This thread keeps the console, as rounds mode's loop does: it waits
//! for keys (a live console) or for the run's end, then under the
//! devices' lock hands over what was typed and takes what was written.

use std::io::Write;
use std::time::Duration;

use detrytus_parallel::{Ended, Parallel, Tend};

use crate::program::load_or_boot;
use crate::{
    Fail, LIVE_NET_WAIT, LIVE_WAIT, NOT_IMPLEMENTED, RunArgs, STEP_LIMIT, STOPPED, UNHANDLED_TRAP,
    live, read_input, sign,
};

/// Run `args` in parallel mode.
pub(crate) fn run(args: &RunArgs) -> Result<u8, Fail> {
    let mut machine = Parallel::new(args.ram_pages, args.seed.unwrap_or(0), args.harts);
    if args.seed.is_none() {
        machine.use_host_entropy();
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
    let wait = if args.net.is_some() { LIVE_NET_WAIT } else { LIVE_WAIT };
    let report = machine.run_with(|tend| keep_console(tend, live.as_mut(), wait));
    drop(live); // the terminal as it was, before the last output
    write_out(std::mem::take(&mut machine.bus().console.output));
    match report.ended {
        Ended::Exit(code) => {
            if args.stats {
                let harts: Vec<String> =
                    report.instret.iter().map(|(h, n)| format!("{h}:{n}")).collect();
                eprintln!(
                    "\ndetrytus: {:.3} s, exit {code}, instret {}",
                    report.wall.as_secs_f64(),
                    harts.join(" ")
                );
            }
            // The low byte, as rounds mode gives it.
            Ok((code & 0xFF) as u8)
        }
        Ended::Unhandled { hart, cause, tval, pc, ring } => {
            let mut what =
                format!("cause {} at pc {pc} in ring {}, tval {tval}", sign(cause), sign(ring));
            if hart != 0 {
                what += &format!(" on hart {hart}");
            }
            Err(Fail::after_output(format!("unhandled trap: {what}"), UNHANDLED_TRAP))
        }
        Ended::Unsupported(what) => {
            Err(Fail::after_output(format!("not implemented yet: {what}"), NOT_IMPLEMENTED))
        }
        // Decision D9: no hart can run again and nothing will power off;
        // rounds mode would run on to its step limit, so the status is
        // the step limit's.
        Ended::AllStopped => {
            Err(Fail::after_output("every hart has stopped".to_string(), STEP_LIMIT))
        }
        Ended::Stopped => Err(Fail::after_output("stopped".to_string(), STOPPED)),
        Ended::Host(what) => {
            Err(Fail::after_output(format!("internal error: {what}"), UNHANDLED_TRAP))
        }
    }
}

/// The console, from this thread, until the run ends: wait for keys (or,
/// with no live console, for the end), then hand them over and take
/// the output, under the devices' lock.
fn keep_console(tend: &Tend, mut live: Option<&mut live::Live>, wait: Duration) {
    loop {
        let typed = match live.as_deref_mut() {
            Some(live) => Some(live.take(wait)),
            None => {
                tend.wait(wait);
                None
            }
        };
        let output = tend.devices(|bus| {
            if let Some(typed) = &typed {
                bus.console.feed(&typed.text);
                bus.console.closed |= typed.closed;
                if let Some((rows, columns)) = typed.size {
                    (bus.console.rows, bus.console.columns) = (rows, columns);
                }
            }
            std::mem::take(&mut bus.console.output)
        });
        let Some(output) = output else { return };
        write_out(output);
        if typed.is_some_and(|t| t.stop) {
            tend.stop();
        }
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
