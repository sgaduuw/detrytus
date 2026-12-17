//! The `detrytus` command: `asm`, `link`, `run`, `debug`, `tc` and `ll`.
//!
//! Its output, messages and exit statuses are those of the Python
//! command it replaced (docs/rust-plan.md), held there by the recorded
//! transcripts in tests/golden/.

use std::io::{IsTerminal, Write};
use std::process::ExitCode;
use std::time::Duration;

use detrytus_asm::disasm::disassemble;
use detrytus_core::accel::Accelerator;
use detrytus_core::bus::{Bus, MAX_RAM_PAGES};
use detrytus_core::clock::Source;
use detrytus_core::hart::Event;
use detrytus_core::latency::DeviceLatency;
use detrytus_core::packed::PackedRam;
use detrytus_core::ram::Ram;
use detrytus_core::trits::low;
use detrytus_core::{Hotplug, Machine, Outcome};

mod debug;
mod disk;
mod link;
mod live;
mod ll;
mod mix;
mod nat;
mod net;
mod profile;
mod program;
#[cfg(unix)]
mod pump;
mod tc;
mod threads;
mod tryst;

use disk::DiskSpec;

use program::{Loaded, load_one, load_or_boot, strerror};

const USAGE: &str = "usage: detrytus asm [-c] FILE [-o FILE] [--listing] [--mix]
       detrytus link [-o FILE] [--map] FILE...
       detrytus run [--ram-pages N] [--max-steps N] [--stats] [--trace] [--mix] [--input FILE]
                    [--profile FILE [--symbols ROOT=FILE]...]
                    [--live] [--no-jit] [--harts N] [--plug TIME:HART]... [--unplug TIME:HART]...
                    [--disk FILE [--disk-blocks N]] [--net loop|user|udp:LOCAL,PEER [--mac MAC]]
                    [--forward HOST:GUEST]...
                    [--clock SECONDS] [--seed N] [--console-size ROWSxCOLUMNS]
                    [--device-latency realistic|none] [--ram tryte|packed] [--threads] [FILE...]
       detrytus debug [--ram-pages N] [-b ADDR]... [-x FILE] [--batch] [--input FILE]
                    [--harts N] [--plug TIME:HART]... [--unplug TIME:HART]...
                    [--disk FILE [--disk-blocks N]] [--clock SECONDS]
                    [--device-latency realistic|none] [FILE...]
       detrytus tc [-c] FILE [-o FILE]
       detrytus tryst [--test] FILE [-o FILE]
       detrytus ll [--include FILE]... [--root NAME]... [--signed-pointers] [--sections CODE,DATA]
                   [--no-binary-float] [--prune] FILE... [-o FILE]";

// Exit statuses, as the Python command uses them (sysexits.h where one fits).
const USAGE_ERROR: u8 = 2;
pub(crate) const BAD_INPUT: u8 = 65;
pub(crate) const NO_INPUT: u8 = 66;
const NOT_IMPLEMENTED: u8 = 69;
const UNHANDLED_TRAP: u8 = 70;
const STEP_LIMIT: u8 = 124;
const STOPPED: u8 = 130; // Ctrl-] on a live console, as for Ctrl-C

/// Console output is written out between chunks of this many steps.
const CHUNK: u64 = 100_000;
/// With a live console, smaller chunks, so that typing is answered at once.
const LIVE_CHUNK: u64 = 10_000;
/// How long a stalled machine (Machine::take_stalled) waits for a key
/// before it runs on.
const LIVE_WAIT: Duration = Duration::from_millis(20);
/// The same wait with a network link attached: a frame from the host
/// waits for the next one, so it is short, as long as the link's poll
/// (POLL_ROUNDS at LIVE_TICKS_PER_SECOND).
const LIVE_NET_WAIT: Duration = Duration::from_millis(1);
/// With a live console, how fast the clock moves while every hart
/// waits for it (a timer, a deadline, the disk): ticks per second, so
/// that a program sleeping a million ticks sleeps about a second rather
/// than not at all. Running, the clock still moves a tick per step.
const LIVE_TICKS_PER_SECOND: i64 = 1_000_000;

struct RunArgs {
    files: Vec<String>,
    ram_pages: i64,
    max_steps: Option<u64>,
    stats: bool,
    trace: bool,
    mix: bool,
    /// `--profile FILE`: where the table of steps per function goes, and
    /// `--symbols`: what names user code (profile.rs).
    profile: Option<String>,
    symbols: Vec<(i64, String)>,
    harts: i64,
    hotplug: Vec<(i64, Hotplug)>,
    input: Option<String>,
    live: bool,
    disk: Option<DiskSpec>,
    net: Option<net::NetSpec>,
    mac: Option<u64>,
    /// `--forward`: host ports a user link forwards to the machine's.
    forwards: Vec<(u16, u16)>,
    /// `--no-jit`: interpret every instruction.
    no_jit: bool,
    /// `--ram packed` (true) or `--ram tryte` (false): parallel mode's RAM
    /// layout, in rounds mode, as a diagnostic (platform.md,
    /// Reservations), or the default named.
    packed: Option<bool>,
    /// `--threads`: parallel mode, each running hart on a host thread.
    threads: bool,
    /// Where the real-time clock's time comes from (`--clock`).
    clock: Source,
    /// What a block command and a send cost in rounds (`--device-latency`).
    device_latency: DeviceLatency,
    /// `--seed N`: the entropy CSR's seeded, repeatable stream; without
    /// it, the host's random source.
    seed: Option<u32>,
    /// The console's size, rows and columns, from `--console-size`;
    /// without it a live console on a terminal follows the terminal's.
    console_size: Option<(i64, i64)>,
}

/// A failure that ends the command: its message and exit status.
pub(crate) struct Fail(String, u8);

impl Fail {
    /// A problem with the command or its files.
    pub(crate) fn new(message: String, status: u8) -> Self {
        Fail(format!("detrytus: {message}"), status)
    }

    /// How a run ended badly: on a fresh line, after the program's output.
    fn after_output(message: String, status: u8) -> Self {
        Fail(format!("\ndetrytus: {message}"), status)
    }
}

pub(crate) fn usage(problem: &str) -> Fail {
    Fail(format!("{USAGE}\ndetrytus: {problem}"), USAGE_ERROR)
}

fn number<T: std::str::FromStr>(flag: &str, value: Option<String>) -> Result<T, Fail> {
    value.and_then(|v| v.parse().ok()).ok_or_else(|| usage(&format!("{flag} needs a number")))
}

/// RAM a machine has without `--ram-pages`: 3^10 pages, 1,162,261,467
/// trytes. Pages cost host memory only once written, so a roomy default
/// is free until a program uses it.
const DEFAULT_RAM_PAGES: i64 = 59_049;

/// `--ram-pages`: any count from 1 to the most an 18-trit physical page
/// number reaches. Pages cost host memory only once something writes them.
fn ram_pages(flag: &str, value: Option<String>) -> Result<i64, Fail> {
    let pages: i64 = number(flag, value)?;
    if (1..=MAX_RAM_PAGES).contains(&pages) {
        Ok(pages)
    } else {
        Err(usage(&format!("{flag} must be 1 to {MAX_RAM_PAGES}")))
    }
}

/// `--clock SECONDS`: the real-time clock starts SECONDS after the Unix
/// epoch and moves a microsecond a tick, so a run reads the same time
/// every time. Without it the clock is the host's.
fn clock(flag: &str, value: Option<String>) -> Result<Source, Fail> {
    Ok(Source::Ticks { start: number(flag, value)? })
}

/// `--device-latency realistic|none`: each device's stated latency, or
/// a block command and a send done in the next round (platform.md,
/// Rounds and parallel mode, Options).
fn device_latency(flag: &str, value: Option<String>) -> Result<DeviceLatency, Fail> {
    value
        .and_then(|v| v.parse().ok())
        .ok_or_else(|| usage(&format!("{flag} takes realistic or none")))
}

/// `--ram tryte|packed`: whether the run is on packed RAM.
fn packed(flag: &str, value: Option<String>) -> Result<bool, Fail> {
    match value.as_deref() {
        Some("tryte") => Ok(false),
        Some("packed") => Ok(true),
        _ => Err(usage(&format!("{flag} takes tryte or packed"))),
    }
}

/// `--console-size ROWSxCOLUMNS`: what the console's size registers say,
/// as for a terminal of that size.
fn console_size(flag: &str, value: Option<String>) -> Result<(i64, i64), Fail> {
    let wrong = || usage(&format!("{flag} needs ROWSxCOLUMNS, such as 24x80"));
    let value = value.ok_or_else(wrong)?;
    let (rows, columns) = value.split_once('x').ok_or_else(wrong)?;
    let size = |n: &str| n.parse::<i64>().ok().filter(|n| (1..=9999).contains(n));
    Ok((size(rows).ok_or_else(wrong)?, size(columns).ok_or_else(wrong)?))
}

fn parse_run(args: impl Iterator<Item = String>) -> Result<RunArgs, Fail> {
    let mut run = RunArgs {
        files: Vec::new(),
        ram_pages: DEFAULT_RAM_PAGES,
        max_steps: None,
        stats: false,
        trace: false,
        mix: false,
        profile: None,
        symbols: Vec::new(),
        harts: 1,
        hotplug: Vec::new(),
        input: None,
        live: false,
        disk: None,
        net: None,
        mac: None,
        forwards: Vec::new(),
        no_jit: false,
        packed: None,
        threads: false,
        clock: Source::Host,
        device_latency: DeviceLatency::default(),
        seed: None,
        console_size: None,
    };
    let mut disk = DiskArgs::default();
    let mut args = args.peekable();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--ram-pages" => run.ram_pages = ram_pages(&arg, args.next())?,
            "--max-steps" => run.max_steps = Some(number(&arg, args.next())?),
            "--live" => run.live = true,
            "--no-jit" => run.no_jit = true,
            "--ram" => run.packed = Some(packed(&arg, args.next())?),
            "--threads" => run.threads = true,
            "--stats" => run.stats = true,
            "--trace" => run.trace = true,
            "--mix" => run.mix = true,
            "--profile" => {
                run.profile = Some(args.next().ok_or_else(|| usage("--profile needs a file"))?)
            }
            "--symbols" => run.symbols.push(symbols_option(args.next())?),
            "--input" => {
                run.input = Some(args.next().ok_or_else(|| usage("--input needs a file"))?)
            }
            "--harts" | "--plug" | "--unplug" => {
                hart_option(&arg, args.next(), &mut run.harts, &mut run.hotplug)?
            }
            "--disk" | "--disk-blocks" => disk.option(&arg, args.next())?,
            "--net" => run.net = Some(net::NetSpec::parse(args.next())?),
            "--mac" => run.mac = Some(net::parse_mac(args.next())?),
            "--forward" => run.forwards.push(net::parse_forward(args.next())?),
            "--clock" => run.clock = clock(&arg, args.next())?,
            "--device-latency" => run.device_latency = device_latency(&arg, args.next())?,
            "--seed" => run.seed = Some(seed(&arg, args.next())?),
            "--console-size" => run.console_size = Some(console_size(&arg, args.next())?),
            flag if flag.starts_with('-') && flag != "-" => {
                return Err(usage(&format!("unknown option {flag}")));
            }
            _ => run.files.push(arg),
        }
    }
    run.disk = disk.spec()?;
    if run.profile.is_none() && !run.symbols.is_empty() {
        return Err(usage("--symbols needs --profile"));
    }
    // Two files for one space would leave it to the order which names a row.
    for (i, (space, _)) in run.symbols.iter().enumerate() {
        if run.symbols[..i].iter().any(|(s, _)| s == space) {
            return Err(usage(&format!("--symbols names address space {space} twice")));
        }
    }
    // Steps are counted as the harts report them, which compiled code does not.
    run.no_jit |= run.profile.is_some();
    if run.threads {
        threads_refusals(&run)?;
    }
    if run.mac.is_some() && run.net.is_none() {
        return Err(usage("--mac needs --net"));
    }
    if !run.forwards.is_empty() && run.net != Some(net::NetSpec::User) {
        return Err(usage("--forward needs --net user"));
    }
    // With no file the boot ROM loads a program from the disk.
    if run.files.is_empty() && run.disk.is_none() {
        return Err(usage("run needs at least one file, or a disk to boot from"));
    }
    if run.input.as_deref() == Some("-") && run.files.iter().any(|f| f == "-") {
        return Err(usage("stdin can be a FILE or the --input, not both"));
    }
    if run.live && run.input.is_some() {
        return Err(usage("--input and --live both give the console its input"));
    }
    // Typed at a terminal, with the output on one, the console is live.
    let terminal = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    if run.input.is_none() && terminal {
        run.live = true;
    }
    if run.live && run.files.iter().any(|f| f == "-") {
        return Err(usage("stdin can be a FILE or the live console, not both"));
    }
    Ok(run)
}

/// What `--threads` cannot be given with (platform.md, Options): what
/// counts rounds or reads one order of every instruction, which parallel
/// mode has not, the RAM layout it does not run on, and the JIT, refused
/// rather than turned off quietly, so a run without it is never taken for
/// one with it.
fn threads_refusals(run: &RunArgs) -> Result<(), Fail> {
    let refused = if run.max_steps.is_some() {
        "--threads takes no --max-steps: parallel mode has no rounds to count"
    } else if run.trace {
        "--threads takes no --trace: parallel mode has no one order of instructions"
    } else if run.mix {
        "--threads takes no --mix: parallel mode has no one order of instructions"
    } else if run.profile.is_some() {
        "--threads takes no --profile: parallel mode has no one order of instructions"
    } else if run.packed == Some(false) {
        "--threads runs on packed RAM, not --ram tryte"
    } else {
        return Ok(());
    };
    Err(usage(refused))
}

/// --harts N, --plug TIME:HART or --unplug TIME:HART, checked here so
/// that a bad one is a usage error before anything runs.
fn hart_option(
    flag: &str,
    value: Option<String>,
    harts: &mut i64,
    hotplug: &mut Vec<(i64, Hotplug)>,
) -> Result<(), Fail> {
    if flag == "--harts" {
        *harts = number(flag, value)?;
        if !(1..=729).contains(harts) {
            return Err(usage("--harts takes 1 to 729"));
        }
        return Ok(());
    }
    let (time, hart) = value
        .as_deref()
        .and_then(|v| v.split_once(':'))
        .and_then(|(t, h)| Some((t.parse().ok()?, h.parse().ok()?)))
        .ok_or_else(|| usage(&format!("{flag} needs TIME:HART")))?;
    let change = if flag == "--plug" { Hotplug::Add(hart) } else { Hotplug::Remove(hart) };
    Machine::new(1, 1).schedule(time, change).map_err(|e| usage(&e))?;
    hotplug.push((time, change));
    Ok(())
}

/// --disk FILE and --disk-blocks N, gathered while parsing.
#[derive(Default)]
struct DiskArgs {
    path: Option<String>,
    blocks: Option<i64>,
}

impl DiskArgs {
    fn option(&mut self, flag: &str, value: Option<String>) -> Result<(), Fail> {
        if flag == "--disk" {
            self.path = Some(value.ok_or_else(|| usage("--disk needs a file"))?);
            return Ok(());
        }
        let blocks: i64 = number(flag, value)?;
        if blocks < 1 {
            return Err(usage("--disk-blocks takes 1 or more"));
        }
        self.blocks = Some(blocks);
        Ok(())
    }

    /// The disk, checked when it opens; --disk-blocks alone is a mistake.
    fn spec(self) -> Result<Option<DiskSpec>, Fail> {
        match (self.path, self.blocks) {
            (None, Some(_)) => Err(usage("--disk-blocks needs --disk")),
            (path, blocks) => Ok(path.map(|path| DiskSpec { path, blocks })),
        }
    }
}

/// The text --input names, to queue on the console before the first
/// step; `-` is stdin.
fn read_input(path: &str) -> Result<String, Fail> {
    let data = if path == "-" {
        let mut data = Vec::new();
        std::io::Read::read_to_end(&mut std::io::stdin(), &mut data)
            .map_err(|e| Fail::new(format!("<stdin>: {e}"), NO_INPUT))?;
        data
    } else {
        std::fs::read(path).map_err(|e| Fail::new(format!("{path}: {}", strerror(&e)), NO_INPUT))?
    };
    String::from_utf8(data).map_err(|_| Fail::new(format!("{path}: not UTF-8 text"), BAD_INPUT))
}

fn format_trits(word: i64) -> String {
    let mut x = word;
    let mut trits = Vec::with_capacity(27);
    for _ in 0..27 {
        let t = low(x, 1);
        trits.push(match t {
            -1 => '-',
            0 => '0',
            _ => '+',
        });
        x = (x - t) / 3;
    }
    trits.iter().rev().collect()
}

fn cmd_asm(args: impl Iterator<Item = String>) -> Result<u8, Fail> {
    let (mut file, mut output, mut listing, mut mix, mut object) =
        (None, None, false, false, false);
    let mut args = args;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-o" | "--output" => {
                output = Some(args.next().ok_or_else(|| usage("-o needs a file"))?)
            }
            "--listing" => listing = true,
            "--mix" => mix = true,
            "-c" => object = true,
            flag if flag.starts_with('-') && flag != "-" => {
                return Err(usage(&format!("unknown option {flag}")));
            }
            _ if file.is_some() => return Err(usage("asm takes one file")),
            _ => file = Some(arg),
        }
    }
    let file = file.ok_or_else(|| usage("asm needs a file"))?;
    let loaded = if object {
        let (o, image) = program::load_object(&file)?;
        let Some(image) = image else {
            return Err(Fail::new(format!("{file}: already an object"), BAD_INPUT));
        };
        if let Some(out) = &output {
            std::fs::write(out, o.to_text())
                .map_err(|e| Fail::new(format!("{out}: {}", strerror(&e)), NO_INPUT))?;
            if !listing && !mix {
                return Ok(0);
            }
            output = None;
        }
        Loaded::Source(image)
    } else {
        load_one(&file)?
    };
    if let Some(out) = &output {
        let bytes = match &loaded {
            Loaded::Source(image) => image.to_bytes(),
            Loaded::Image(data) => data.clone(),
            Loaded::Object(_) => {
                let message =
                    format!("{file}: an object: link it into an image with detrytus link");
                return Err(Fail::new(message, BAD_INPUT));
            }
        };
        std::fs::write(out, bytes)
            .map_err(|e| Fail::new(format!("{out}: {}", strerror(&e)), NO_INPUT))?;
        if !listing && !mix {
            return Ok(0);
        }
    }
    let Loaded::Source(image) = loaded else {
        return if mix {
            Err(Fail::new(format!("{file}: --mix needs source"), BAD_INPUT))
        } else {
            Ok(0)
        };
    };
    let mut stdout = std::io::stdout().lock();
    if mix {
        let _ = stdout
            .write_all(mix::of_listing(&image.listing, image.labels.values().copied()).as_bytes());
        if !listing {
            return Ok(0);
        }
    }
    for e in &image.listing {
        // A section that runs somewhere other than where it loads shows both.
        let at =
            if e.load == e.addr { e.addr.to_string() } else { format!("{}@{}", e.addr, e.load) };
        let trits = e.word.map(format_trits).unwrap_or_default();
        let source = detrytus_asm::text::strip(&e.source);
        let _ = writeln!(stdout, "{at:>22}  {trits:27}  {:28}  {source}", e.text);
    }
    Ok(0)
}

fn sign(n: i64) -> String {
    format!("{n:+}")
}

/// An unhandled trap, as both modes tell it.
fn unhandled(hart: i64, cause: i64, tval: i64, pc: i64, ring: i64) -> Fail {
    let mut what = format!("cause {} at pc {pc} in ring {}, tval {tval}", sign(cause), sign(ring));
    if hart != 0 {
        what += &format!(" on hart {hart}");
    }
    Fail::after_output(format!("unhandled trap: {what}"), UNHANDLED_TRAP)
}

fn run(args: RunArgs) -> Result<u8, Fail> {
    if args.threads {
        return threads::run(&args);
    }
    let seed = args.seed.unwrap_or(0);
    if args.packed == Some(true) {
        let ram = PackedRam::new(args.ram_pages);
        let jit = (!args.no_jit).then(|| {
            Box::new(detrytus_jit::Jit::<Bus<PackedRam>>::new()) as Box<dyn Accelerator<_>>
        });
        return run_on(&args, Machine::with_ram(args.ram_pages, seed, args.harts, ram), jit);
    }
    let jit = (!args.no_jit).then(|| Box::new(detrytus_jit::Jit::new()) as Box<dyn Accelerator>);
    run_on(&args, Machine::with_harts(args.ram_pages, seed, args.harts), jit)
}

/// Run on `machine`, with the JIT if one is given.
fn run_on<R: Ram>(
    args: &RunArgs,
    mut machine: Machine<R>,
    jit: Option<Box<dyn Accelerator<Bus<R>>>>,
) -> Result<u8, Fail> {
    if args.seed.is_none() {
        machine.use_host_entropy();
    }
    machine.bus.clock.source = args.clock;
    machine.bus.latency = args.device_latency;
    for &(time, change) in &args.hotplug {
        machine.schedule(time, change).expect("checked when parsed");
    }
    let program = load_or_boot(&args.files)?;
    let symbols = read_symbols(&args.symbols)?;
    for (&addr, &tryte) in &program.trytes {
        machine.bus.poke(addr, tryte);
    }
    if let Some(path) = &args.input {
        machine.bus.console.feed(&read_input(path)?);
    }
    // Without a live console nothing can type into a run: once its input
    // is read, no more comes. A live one runs until it powers off.
    let mut live = None;
    let wait = if args.net.is_some() { LIVE_NET_WAIT } else { LIVE_WAIT };
    if args.live {
        let terminal = std::io::stdin().is_terminal();
        live = Some(live::Live::start(terminal, terminal && args.console_size.is_none()));
        let per_wait = LIVE_TICKS_PER_SECOND * wait.as_micros() as i64 / 1_000_000;
        machine.set_pace(Some(per_wait));
    } else {
        machine.bus.console.closed = true;
    }
    if let Some((rows, columns)) = args.console_size {
        (machine.bus.console.rows, machine.bus.console.columns) = (rows, columns);
    }
    let max_steps = args.max_steps.unwrap_or(if args.live { u64::MAX } else { 10_000_000 });
    if let Some(spec) = &args.disk {
        machine.bus.block.disk = Some(Box::new(spec.open()?));
    }
    if let Some(spec) = &args.net {
        machine.bus.net.link = Some(spec.open(&args.forwards)?);
    }
    if let Some(mac) = args.mac {
        machine.bus.net.mac = mac;
    }
    // With more than one hart, trace lines say which ran each instruction.
    let several = args.harts > 1 || !args.hotplug.is_empty();
    if args.trace || args.mix || args.profile.is_some() {
        machine.record_events(true);
    }
    machine.set_accelerator(jit);
    let mut mix = mix::Mix::default();
    let mut profile = profile::Profile::default();
    let mut stdout = std::io::stdout();
    let mut done = 0u64;
    let mut result = loop {
        if let Some(live) = &mut live {
            // A machine waiting on the outside waits a little for a key,
            // rather than spin.
            let stalled = machine.take_stalled();
            let paced = machine.take_paced();
            let console = &mut machine.bus.console;
            // A paced skip waits its share of real time too: for a key, or
            // just waits if no key can come.
            let keys = console.input.is_empty() && !console.closed;
            let waiting = (stalled || paced) && keys;
            let typed = live.take(if waiting { wait } else { Duration::ZERO });
            if paced && !keys {
                std::thread::sleep(wait);
            }
            console.feed(&typed.text);
            console.closed |= typed.closed;
            if let Some((rows, columns)) = typed.size {
                (console.rows, console.columns) = (rows, columns);
            }
            if typed.stop {
                break Err(Fail::after_output("stopped".to_string(), STOPPED));
            }
        }
        // Tracing runs one step at a time, printing what each executed, and
        // so does profiling: the ring and the address space a step ran in
        // are read before it, and the harts take them elsewhere after.
        let size = if live.is_some() { LIVE_CHUNK } else { CHUNK };
        let chunk =
            if args.trace || args.profile.is_some() { 1 } else { size.min(max_steps - done) };
        let modes: Vec<(i64, i64, Option<i64>)> =
            machine.harts().map(|(h, hart)| (h, hart.ring, hart.space())).collect();
        // A live run stops as soon as the machine waits on the outside.
        let (outcome, ran) = if live.is_some() {
            machine.run_until_stalled(chunk)
        } else {
            (machine.run(chunk), chunk)
        };
        for (h, event) in machine.take_events() {
            if let Event::Execute { pc, word } = event {
                mix.add(word);
                if args.profile.is_none() && !args.trace {
                    continue;
                }
                // A hart started this step has no mode recorded: it began in +1, untranslated.
                let (ring, space) =
                    modes.iter().find(|m| m.0 == h).map_or((1, None), |m| (m.1, m.2));
                if args.profile.is_some() {
                    profile.add(h, ring, space, pc);
                }
                if args.trace {
                    let who = if several { format!("{h:>4} ") } else { String::new() };
                    eprintln!("[{who}{pc:>12} r{ring:+}] {}", disassemble(word, Some(pc)));
                }
            }
        }
        emit_console(&mut machine.bus.console, &mut stdout);
        match outcome {
            Outcome::Exit { code, steps } => {
                if args.stats {
                    eprintln!("\ndetrytus: {} steps, exit {code}", done + steps);
                }
                // The low byte, as Python's sys.exit gives the system.
                break Ok((code & 0xFF) as u8);
            }
            Outcome::StepLimit => {
                done += ran;
                if done >= max_steps {
                    let message = format!("no power-off after {done} steps");
                    break Err(Fail::after_output(message, STEP_LIMIT));
                }
            }
            Outcome::Unhandled { hart, cause, tval, pc, ring } => {
                break Err(unhandled(hart, cause, tval, pc, ring));
            }
            Outcome::Unsupported(what) => {
                let message = format!("not implemented yet: {what}");
                break Err(Fail::after_output(message, NOT_IMPLEMENTED));
            }
        }
    };
    // However the run ended, what ran is worth seeing.
    if args.mix {
        eprint!("\n{}", mix.report("executed"));
    }
    if let Some(path) = &args.profile {
        // A run that failed is the one most worth profiling, so a failure
        // writing the table does not replace the run's own.
        let table = profile.report(&profile::Labels::new(&program.labels), &symbols);
        if let Err(e) = program::write_file(path, table.as_bytes()) {
            result = result.and(Err(e));
        }
    }
    result
}

/// Write what the console printed since the last call.
fn emit_console(console: &mut detrytus_core::bus::Console, out: &mut impl Write) {
    let text = console.take_text();
    // Output is best effort, as in Python: a closed pipe ends nothing.
    let _ = out.write_all(text.as_bytes()).and_then(|()| out.flush());
}

/// `--symbols ROOT=FILE`: the address space it names and the file. The root
/// is required: programs share link addresses, so a file without one would
/// name other processes' code without saying so.
fn symbols_option(value: Option<String>) -> Result<(i64, String), Fail> {
    let value = value.ok_or_else(|| usage("--symbols needs ROOT=FILE"))?;
    let (root, file) = value.split_once('=').ok_or_else(|| {
        usage(
            "--symbols needs ROOT=FILE, the address space (the N of a `space N` row) and the file",
        )
    })?;
    let root = root.parse().map_err(|_| usage("--symbols ROOT= needs a number"))?;
    Ok((root, file.to_string()))
}

/// The `--symbols` files, read before the run so that a bad one costs no run.
fn read_symbols(symbols: &[(i64, String)]) -> Result<Vec<profile::Symbols>, Fail> {
    let one = |(space, file): &(i64, String)| {
        Ok(profile::Symbols::new(*space, &program::load(std::slice::from_ref(file))?))
    };
    symbols.iter().map(one).collect()
}

/// `--seed N`: the entropy CSR's seed, 0 to 2^32 - 1.
fn seed(flag: &str, value: Option<String>) -> Result<u32, Fail> {
    value
        .and_then(|v| v.parse().ok())
        .ok_or_else(|| usage(&format!("{flag} needs a number from 0 to 4294967295")))
}

fn cmd_debug(args: impl Iterator<Item = String>) -> Result<u8, Fail> {
    let (mut files, mut ram_pages, mut breaks, mut commands, mut batch) =
        (Vec::new(), DEFAULT_RAM_PAGES, Vec::new(), None, false);
    let (mut harts, mut hotplug, mut input, mut clock) = (1, Vec::new(), None, Source::Host);
    let mut latency = DeviceLatency::default();
    let mut disk = DiskArgs::default();
    let mut args = args;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--ram-pages" => ram_pages = self::ram_pages(&arg, args.next())?,
            "-b" | "--break" => {
                breaks.push(args.next().ok_or_else(|| usage("-b needs an address"))?)
            }
            "-x" | "--commands" => {
                commands = Some(args.next().ok_or_else(|| usage("-x needs a file"))?)
            }
            "--batch" => batch = true,
            "--input" => input = Some(args.next().ok_or_else(|| usage("--input needs a file"))?),
            "--harts" | "--plug" | "--unplug" => {
                hart_option(&arg, args.next(), &mut harts, &mut hotplug)?
            }
            "--disk" | "--disk-blocks" => disk.option(&arg, args.next())?,
            "--clock" => clock = self::clock(&arg, args.next())?,
            "--device-latency" => latency = device_latency(&arg, args.next())?,
            flag if flag.starts_with('-') && flag != "-" => {
                return Err(usage(&format!("unknown option {flag}")));
            }
            _ => files.push(arg),
        }
    }
    let disk = disk.spec()?;
    if files.is_empty() && disk.is_none() {
        return Err(usage("debug needs at least one file, or a disk to boot from"));
    }
    if input.as_deref() == Some("-") {
        return Err(usage("debug reads its commands from stdin; give --input a file"));
    }
    let program = load_or_boot(&files)?;
    let input = input.as_deref().map(read_input).transpose()?.unwrap_or_default();
    if let Some(spec) = &disk {
        spec.open()?; // a bad disk is a startup error, not a debugger message
    }
    let mut shell = debug::shell::Shell {
        dbg: debug::engine::Debugger::new(
            program,
            ram_pages,
            harts,
            hotplug,
            input,
            disk,
            debug::engine::Timing { clock, latency },
        ),
    };
    for expr in &breaks {
        shell.onecmd(&format!("break {expr}"));
    }
    if let Some(path) = commands {
        let text = std::fs::read_to_string(&path)
            .map_err(|e| Fail::new(format!("{path}: {}", strerror(&e)), NO_INPUT))?;
        for line in text.split_inclusive('\n') {
            if shell.onecmd(&debug::shell::Shell::precmd(line.trim_end_matches('\n'))) {
                return Ok(0);
            }
        }
    }
    if batch {
        return Ok(0);
    }
    println!("{}", debug::shell::INTRO);
    shell.show_current();
    shell.cmdloop();
    Ok(0)
}

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let result = match args.next().as_deref() {
        Some("asm") => cmd_asm(args),
        Some("link") => link::cmd_link(args),
        Some("run") => parse_run(args).and_then(run),
        Some("debug") => cmd_debug(args),
        Some("tc") => tc::cmd_tc(args),
        Some("tryst") => tryst::cmd_tryst(args),
        Some("ll") => ll::cmd_ll(args),
        Some("--version") => {
            println!("detrytus {}", env!("CARGO_PKG_VERSION"));
            Ok(0)
        }
        Some(other) => Err(usage(&format!("unknown command {other}"))),
        None => Err(usage("a command is needed")),
    };
    match result {
        Ok(status) => ExitCode::from(status),
        Err(Fail(message, status)) => {
            eprintln!("{message}");
            ExitCode::from(status)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The work of a pass follows the new output only: the console holds
    /// nothing once a pass has written it (#194).
    #[test]
    fn a_pass_leaves_no_console_history() {
        let mut console = detrytus_core::bus::Console::default();
        let mut out = Vec::new();
        for pass in 0..3 {
            console.output.extend("ab\u{e9}".chars().map(|c| c as u32));
            emit_console(&mut console, &mut out);
            assert!(console.output.is_empty(), "pass {pass} kept its output");
        }
        assert_eq!(String::from_utf8(out).unwrap(), "ab\u{e9}".repeat(3));
    }

    /// Passes print what the whole history would, invalid code points
    /// included: each becomes U+FFFD, as `Console::text` makes it.
    #[test]
    fn passes_print_what_the_whole_history_would() {
        let points = [0x61, 0xE9, 0xD800, 0x1F600, 0x110000, u32::MAX, 0x0A];
        let mut whole = detrytus_core::bus::Console::default();
        whole.output.extend(points);
        let mut console = detrytus_core::bus::Console::default();
        let mut out = Vec::new();
        for chunk in points.chunks(2) {
            console.output.extend(chunk);
            emit_console(&mut console, &mut out);
        }
        assert_eq!(out, whole.text().into_bytes());
        assert_eq!(String::from_utf8(out).unwrap(), "a\u{e9}\u{fffd}\u{1f600}\u{fffd}\u{fffd}\n");
    }
}
