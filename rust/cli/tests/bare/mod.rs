//! Tryst programs that stand in for a tool written in Rust, run on the
//! bare machine for each case: what they read goes in on a disk, and what
//! they make comes back on it (`tryst/asm/bare/disk.tst`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use detrytus_core::block::{BLOCK_TRYTES, Disk, MemoryDisk};
use detrytus_core::{Machine, Outcome};

pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

/// A compiled program: its trytes and the RAM pages it needs.
pub struct Program {
    image: BTreeMap<i64, i64>,
    pages: i64,
}

/// What a run gets beside its input: blocks of disk, pages of RAM and
/// steps.
pub struct Limits {
    pub blocks: i64,
    pub pages: i64,
    pub steps: u64,
}

impl Program {
    pub fn of(main: &Path, crates: &[(String, PathBuf)]) -> Program {
        let options = detrytus_tryst::Options::default();
        let output = detrytus_tryst::compile_with(main, crates, &options)
            .unwrap_or_else(|e| panic!("does not compile: {e}"));
        let image = detrytus_asm::assemble(&output.assembly, Some("main.s")).unwrap().trytes;
        let (&top, _) = image.last_key_value().unwrap();
        Program { image, pages: (top + BLOCK_TRYTES as i64 / 2).div_euclid(BLOCK_TRYTES as i64) }
    }

    /// Runs it with `data` at the start of the disk. What it leaves there
    /// is text to the first -9841, then trytes; the steps it took are last.
    /// An error says how it ended and what it printed.
    pub fn run(&self, mut data: Vec<i16>, more: Limits) -> Result<(String, Vec<i16>, u64), String> {
        data.resize(data.len().next_multiple_of(BLOCK_TRYTES), 0);
        let mut disk = MemoryDisk::new((data.len() / BLOCK_TRYTES) as i64 + more.blocks);
        disk.write(0, &data);
        let mut machine = Machine::with_harts(self.pages + more.pages, 1, 1);
        for (&addr, &tryte) in &self.image {
            machine.bus.poke(addr, tryte);
        }
        machine.bus.block.disk = Some(Box::new(disk));
        // Unoptimised, compiling the code takes longer than it saves.
        if !cfg!(debug_assertions) {
            machine.set_accelerator(Some(Box::new(detrytus_jit::Jit::new())));
        }
        let steps = match machine.run(more.steps) {
            Outcome::Exit { code: 0, steps } => steps,
            other => return Err(format!("{other:?}: {}", machine.bus.console.text())),
        };
        let disk = machine.bus.block.disk.as_mut().unwrap();
        let mut out = disk.read(0, disk.blocks());
        let end = out.iter().position(|&t| t == -9841).expect("a -9841 ends the text");
        let rest = out.split_off(end + 1);
        Ok((text(&out[..end]), rest, steps))
    }
}

/// Text as Tryst holds it: a character past 9,841 is two trytes.
pub fn trytes(text: &str) -> Vec<i16> {
    let mut out = Vec::with_capacity(text.len());
    for c in text.chars().map(|c| c as i32) {
        if c <= 9841 {
            out.push(c as i16);
        } else {
            out.extend([(-1 - (c - 9842) / 9842) as i16, ((c - 9842) % 9842) as i16]);
        }
    }
    out
}

pub fn text(trytes: &[i16]) -> String {
    let mut out = String::new();
    let mut lead = None;
    for &t in trytes {
        let t = i32::from(t);
        match lead.take() {
            Some(l) => out.push(char::from_u32(((-1 - l) * 9842 + t + 9842) as u32).unwrap()),
            None if t < 0 => lead = Some(t),
            None => out.push(char::from_u32(t as u32).unwrap()),
        }
    }
    out
}

pub fn words(values: &[usize]) -> Vec<i16> {
    let mut out = Vec::new();
    for &v in values {
        let mut v = v as i64;
        for _ in 0..3 {
            let t = (v + 9841).rem_euclid(19683) - 9841;
            out.push(t as i16);
            v = (v - t) / 19683;
        }
    }
    out
}

/// Runs f on each case, some at a time.
pub fn each<T: Sync, R>(cases: &[T], f: impl Fn(&T) -> R + Sync) {
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..std::thread::available_parallelism().map_or(1, |n| n.get()).min(8) {
            s.spawn(|| {
                while let Some(c) =
                    cases.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
                {
                    f(c);
                }
            });
        }
    });
}
