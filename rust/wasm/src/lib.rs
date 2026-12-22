//! The detrytus machine as a WebAssembly module, for a web page: boot a
//! disk, type at its console, read what it prints.
//!
//! The page drives the machine as `detrytus run --live` does, in turns.
//! Each turn it tells the clock the time (a browser's `std::time` has no
//! clock), feeds what was typed, runs up to a budget of steps, and takes
//! the console's output. A turn ends early when the machine waits on the
//! outside (for a key) or has skipped a frame's worth of idle time, so the
//! page waits for the next frame then instead of spinning.
//!
//! [`Session`] is that, in Rust. The `extern "C"` functions below are the
//! module's exports: one session per module instance, bytes passed through
//! buffers the page asks the module for (`buffer`), no generated glue.
//! `docs/wasm.md` says how a page uses them.

use std::cell::RefCell;

use detrytus_asm::assemble;
use detrytus_core::Machine;
use detrytus_core::Outcome;
use detrytus_core::block::{BLOCK_TRYTES, Disk, MemoryDisk};
use detrytus_core::clock::Source;
use detrytus_core::harts::HARTS;
use detrytus_core::trits::TRYTE_MOD;

/// The boot ROM, the same one `detrytus run` boots a disk with.
const BOOT_ROM: &str = include_str!("../../cli/src/boot.s");

/// RAM, in pages: `detrytus run`'s default. Pages are made as they are
/// touched, so an unused page costs nothing.
const RAM_PAGES: i64 = 59_049;

/// Steps between checks for a stall inside one turn.
const CHUNK: u64 = 10_000;

/// Ticks one idle skip may cover before the turn ends: a frame at 60 Hz,
/// at the live console's pace of a million ticks a second.
const TICKS_PER_FRAME: i64 = 16_667;

const TRYTE_MAX: i64 = TRYTE_MOD / 2;

/// How a turn ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Turn {
    /// The step budget ran out with work left: run again soon.
    Busy,
    /// The machine waits: for a key, a timer or the disk. Run again next
    /// frame, or when a key is typed.
    Idle,
    /// It powered off, with this exit code.
    Off(i64),
    /// It stopped on something it cannot go on from.
    Failed(String),
}

pub struct Session {
    machine: Machine,
    /// Where the last turn left off; a finished machine stays finished.
    over: Option<Turn>,
}

impl Session {
    /// A machine with `harts` harts (1 to 729, as `--harts`), the boot ROM
    /// in page 0 and `disk` (the bytes of a `--disk` file: two per tryte,
    /// little-endian) as its block device. `seed` seeds the entropy CSR;
    /// the page draws it from the browser's random source.
    pub fn boot(disk: &[u8], seed: u32, harts: i64) -> Result<Session, String> {
        if !(1..=HARTS).contains(&harts) {
            return Err(format!("a machine has 1 to {HARTS} harts, not {harts}"));
        }
        let mut machine = Machine::with_harts(RAM_PAGES, seed, harts);
        machine.bus.clock.source = Source::Told;
        machine.set_pace(Some(TICKS_PER_FRAME));
        let rom = assemble(BOOT_ROM, Some("boot ROM")).map_err(|e| format!("{e:?}"))?;
        for (&addr, &tryte) in &rom.trytes {
            machine.bus.poke(addr, tryte);
        }
        machine.bus.block.disk = Some(Box::new(memory_disk(disk)?));
        Ok(Session { machine, over: None })
    }

    /// Text typed at the console.
    pub fn feed(&mut self, text: &str) {
        self.machine.bus.console.feed(text);
    }

    /// The size of the terminal showing the console, for programs that
    /// lay out a screen.
    pub fn resize(&mut self, rows: i64, columns: i64) {
        (self.machine.bus.console.rows, self.machine.bus.console.columns) = (rows, columns);
    }

    /// One turn: the time now (microseconds since the epoch, and
    /// nanoseconds since the page started the machine), then up to
    /// `budget` steps.
    pub fn run(&mut self, micros: i64, mono_nanos: i64, budget: u64) -> Turn {
        if let Some(over) = &self.over {
            return over.clone();
        }
        self.machine.bus.clock.tell(micros, mono_nanos);
        let mut done = 0;
        while done < budget {
            let (outcome, ran) = self.machine.run_until_stalled(CHUNK.min(budget - done));
            done += ran;
            let over = match outcome {
                Outcome::StepLimit => None,
                Outcome::Exit { code, .. } => Some(Turn::Off(code)),
                Outcome::Unhandled { hart, cause, tval, pc, ring } => Some(Turn::Failed(format!(
                    "unhandled trap: cause {cause} at pc {pc} in ring {ring}, tval {tval}, hart {hart}"
                ))),
                Outcome::Unsupported(what) => {
                    Some(Turn::Failed(format!("not implemented yet: {what}")))
                }
            };
            if let Some(over) = over {
                self.over = Some(over.clone());
                return over;
            }
            let stalled = self.machine.take_stalled();
            let paced = self.machine.take_paced();
            if stalled || paced {
                return Turn::Idle;
            }
        }
        Turn::Busy
    }

    /// What the console printed since the last call.
    pub fn take_output(&mut self) -> String {
        self.machine.bus.console.take_text()
    }
}

/// A `--disk` file's bytes as a disk in memory, checked as the CLI checks
/// the file.
fn memory_disk(bytes: &[u8]) -> Result<MemoryDisk, String> {
    if !bytes.len().is_multiple_of(2) {
        return Err("the disk has an odd number of bytes, so not whole trytes".into());
    }
    let trytes: Vec<i16> = bytes.chunks(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
    if let Some(at) = trytes.iter().position(|&t| i64::from(t).abs() > TRYTE_MAX) {
        return Err(format!("byte {} of the disk holds a value that is not a tryte", 2 * at));
    }
    let blocks = trytes.len().div_ceil(BLOCK_TRYTES);
    let mut disk = MemoryDisk::new(blocks as i64);
    for (n, block) in trytes.chunks(BLOCK_TRYTES).enumerate() {
        // Blocks of zeros are what a fresh MemoryDisk reads anyway.
        if block.iter().any(|&t| t != 0) {
            let mut whole = block.to_vec();
            whole.resize(BLOCK_TRYTES, 0);
            disk.write(n as i64, &whole);
        }
    }
    Ok(disk)
}

// The exports. The page owns the timing; the module keeps the session and
// two buffers: `input` for bytes going in (the disk, typed text), `output`
// for bytes coming out (console text, a failure's message).

#[derive(Default)]
struct Module {
    session: Option<Session>,
    input: Vec<u8>,
    output: Vec<u8>,
}

thread_local! {
    static MODULE: RefCell<Module> = RefCell::default();
}

/// A buffer of `len` bytes for the page to write the next `boot` or
/// `feed` argument into; its address.
#[unsafe(no_mangle)]
pub extern "C" fn buffer(len: usize) -> *mut u8 {
    MODULE.with_borrow_mut(|m| {
        m.input = vec![0; len];
        m.input.as_mut_ptr()
    })
}

/// Boot the disk in the buffer on `harts` harts. 0 on success; otherwise
/// -1, with the reason in the output buffer.
#[unsafe(no_mangle)]
pub extern "C" fn boot(seed: u32, harts: i32) -> i32 {
    MODULE.with_borrow_mut(|m| {
        let disk = std::mem::take(&mut m.input);
        match Session::boot(&disk, seed, harts.into()) {
            Ok(session) => {
                m.session = Some(session);
                0
            }
            Err(why) => {
                m.session = None;
                m.output = why.into_bytes();
                -1
            }
        }
    })
}

/// Type the UTF-8 text in the buffer.
#[unsafe(no_mangle)]
pub extern "C" fn feed() {
    MODULE.with_borrow_mut(|m| {
        let text = String::from_utf8_lossy(&m.input).into_owned();
        m.input.clear();
        if let Some(session) = &mut m.session {
            session.feed(&text);
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn resize(rows: i32, columns: i32) {
    MODULE.with_borrow_mut(|m| {
        if let Some(session) = &mut m.session {
            session.resize(rows.into(), columns.into());
        }
    })
}

/// One turn (`Session::run`); times come as f64, which is what a page's
/// `Date.now()` and `performance.now()` give. Afterwards the output
/// buffer holds what the console printed, or a failure's message.
/// Returns 0 busy, 1 idle, 2 powered off (`exit_code` says how), 3
/// failed, -1 with no machine booted.
#[unsafe(no_mangle)]
pub extern "C" fn run(micros: f64, mono_nanos: f64, budget: u32) -> i32 {
    MODULE.with_borrow_mut(|m| {
        let Some(session) = &mut m.session else { return -1 };
        let turn = session.run(micros as i64, mono_nanos as i64, budget.into());
        let mut text = session.take_output();
        let code = match turn {
            Turn::Busy => 0,
            Turn::Idle => 1,
            Turn::Off(_) => 2,
            Turn::Failed(why) => {
                text.push_str(&format!("\r\ndetrytus: {why}\r\n"));
                3
            }
        };
        m.output = text.into_bytes();
        code
    })
}

/// The exit code of a machine that powered off, else 0.
#[unsafe(no_mangle)]
pub extern "C" fn exit_code() -> i64 {
    MODULE.with_borrow(|m| match m.session.as_ref().and_then(|s| s.over.clone()) {
        Some(Turn::Off(code)) => code,
        _ => 0,
    })
}

/// The output buffer's address and length, for the page to read after
/// `boot` or `run`.
#[unsafe(no_mangle)]
pub extern "C" fn output_ptr() -> *const u8 {
    MODULE.with_borrow(|m| m.output.as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn output_len() -> usize {
    MODULE.with_borrow(|m| m.output.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_disk_must_be_whole_trytes() {
        assert!(memory_disk(&[0, 0, 0]).err().unwrap().contains("odd number"));
        let too_big = (TRYTE_MAX as i16 + 1).to_le_bytes();
        assert!(memory_disk(&too_big).err().unwrap().contains("byte 0"));
    }

    #[test]
    fn a_disk_reads_back_what_its_file_held() {
        let mut bytes = vec![0u8; 2 * BLOCK_TRYTES + 4];
        bytes[2 * BLOCK_TRYTES..].copy_from_slice(&[5, 0, 0xFB, 0xFF]); // 5, -5
        let mut disk = memory_disk(&bytes).unwrap();
        assert_eq!(disk.blocks(), 2);
        let second = disk.read(1, 1);
        assert_eq!(&second[..3], &[5, -5, 0]);
        assert!(disk.read(0, 1).iter().all(|&t| t == 0));
    }

    #[test]
    fn a_machine_has_1_to_729_harts() {
        let disk = vec![0; 2 * BLOCK_TRYTES];
        assert!(Session::boot(&disk, 1, 3).is_ok());
        assert!(Session::boot(&disk, 1, HARTS).is_ok());
        for bad in [0, -1, HARTS + 1] {
            let why = Session::boot(&disk, 1, bad).err().unwrap();
            assert!(why.contains("1 to 729 harts"), "{why}");
        }
    }

    #[test]
    fn an_empty_disk_boots_and_fails_without_a_program() {
        // The boot ROM finds no program on a blank disk; whatever it does,
        // the session ends or waits rather than panicking, and a finished
        // session stays finished.
        let Ok(mut s) = Session::boot(&vec![0; 2 * BLOCK_TRYTES], 1, 1) else { panic!("boot") };
        let mut turn = Turn::Busy;
        for _ in 0..100 {
            turn = s.run(0, 0, 1_000_000);
            if !matches!(turn, Turn::Busy) {
                break;
            }
        }
        assert_ne!(turn, Turn::Busy);
        if matches!(turn, Turn::Off(_) | Turn::Failed(_)) {
            assert_eq!(s.run(0, 0, 10), turn);
        }
    }

    /// A blank disk at the boot prompt, on a page that has given its size.
    fn at_the_prompt() -> Session {
        let Ok(mut s) = Session::boot(&vec![0; 2 * BLOCK_TRYTES], 1, 1) else { panic!("boot") };
        s.resize(24, 80);
        assert_eq!(s.run(0, 0, 1_000_000), Turn::Idle);
        assert_eq!(s.take_output(), ">> Detrytus BOOT 1.0\nboot> ");
        s
    }

    #[test]
    fn the_boot_prompt_boots_by_itself_after_five_seconds() {
        let mut s = at_the_prompt();
        assert_eq!(s.run(0, 4_999_000_000, 1_000_000), Turn::Idle);
        assert_eq!(s.take_output(), "", "too early");
        // It looks at the clock every 20,000 ticks, more than one turn's.
        for _ in 0..3 {
            assert_eq!(s.run(0, 5_000_000_000, 1_000_000), Turn::Idle);
        }
        // The disk is blank, so booting it fails, which asks again.
        assert_eq!(s.take_output(), "\nboot: no boot record in block 0\nboot> ");
        // It gives up once: the second prompt waits for good.
        for second in 5..100 {
            assert_eq!(s.run(0, second * 1_000_000_000, 1_000_000), Turn::Idle);
        }
        assert_eq!(s.take_output(), "");
    }

    #[test]
    fn a_key_at_the_boot_prompt_stops_the_countdown() {
        let mut s = at_the_prompt();
        s.feed("h");
        for second in 0..100 {
            assert_eq!(s.run(0, second * 1_000_000_000, 1_000_000), Turn::Idle);
        }
        assert_eq!(s.take_output(), "h");
        s.feed("alt\n");
        let off = (0..3).map(|_| s.run(0, 0, 1_000_000)).last().unwrap();
        assert_eq!(off, Turn::Off(0));
    }
}
