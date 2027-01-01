//! The compiler in Tryst (tryst/compiler), held to the Rust one.
//!
//! Its back end: `tryst/compiler/bare/main.tst` is compiled once and run
//! on the bare machine for each program. It gets the program's functions
//! as the Rust lowering made them, and what it makes of each must be what
//! `detrytus_tc::alloc` makes, line for line.
//!
//! `every_case` takes the programs the compiler's own tests compile, kept
//! in a directory by TRYST_CASES, and prints what they cost:
//!
//!     TRYST_CASES=/tmp/cases cargo test --release -p detrytus-tryst
//!     TRYST_CASES=/tmp/cases cargo test --release -p detrytus-cli \
//!         --test tryst_tryst every_case -- --ignored --nocapture

mod bare;

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use bare::*;
use detrytus_core::block::BLOCK_TRYTES;
use detrytus_tc::alloc::watch::Seen;
use detrytus_tryst::{Options, compile_watched};

/// The back end in Tryst, compiled once.
fn program() -> &'static Program {
    static PROGRAM: OnceLock<Program> = OnceLock::new();
    PROGRAM.get_or_init(|| {
        let tryst = root().join("tryst");
        let crates = [
            ("asm", "asm/lib.tst"),
            ("back", "compiler/back/lib.tst"),
            ("disk", "asm/bare/disk.tst"),
        ];
        let crates = crates.map(|(name, path)| (name.to_string(), tryst.join(path)));
        Program::of(&tryst.join("compiler/bare/main.tst"), &crates)
    })
}

/// What a program's functions cost, in steps and trytes of heap.
struct Cost {
    steps: u64,
    /// Of those, what reading the text took.
    reading: u64,
    heap: i64,
}

/// The functions as `bare/main.tst` reads them.
fn source(functions: &[Seen]) -> String {
    let mut out = String::new();
    for f in functions {
        let (body, copies, calls) = match &f.before {
            Some(b) => (&b.body, b.copies as i64, b.calls.map_or(-1, |n| n as i64)),
            None => (&f.body, -1, -1),
        };
        let stack = i32::from(f.stack_params);
        out.push_str(&format!(
            "{} {} {} {stack} {copies} {calls} {}\n",
            body.len(),
            f.results,
            f.slots,
            f.name
        ));
        for l in body {
            out.push_str(l);
            out.push('\n');
        }
    }
    out
}

/// What `bare/main.tst` should write of each.
fn expected(f: &Seen) -> String {
    let mut out = format!("= {}", f.name);
    if let Some(cost) = f.before.as_ref().and_then(|b| b.cost) {
        out.push_str(&format!(" {cost}"));
    }
    match &f.code {
        Ok(code) => code.iter().for_each(|l| out.push_str(&format!("\n{l}"))),
        Err(e) => out.push_str(&format!("\nerror {e}")),
    }
    out.push('\n');
    out
}

fn run(functions: &[Seen], task: usize) -> Result<(String, u64), String> {
    let source = trytes(&source(functions));
    let mut data = words(&[task, 1, 1, 1, source.len()]);
    data.extend(trytes("/"));
    data.extend(trytes("f"));
    data.extend(&source);
    let blocks = data.len().div_ceil(BLOCK_TRYTES) as i64;
    let steps = 1_000_000_000 + 100_000 * source.len() as u64;
    let limits = Limits { blocks: 4 * blocks + 4, pages: 100 * blocks + 200, steps };
    program().run(data, limits).map(|(text, _, steps)| (text, steps))
}

/// Holds the back end to the Rust one on a program's functions.
fn compare(functions: &[Seen]) -> Result<Cost, String> {
    let (text, steps) = run(functions, 0)?;
    let (got, heap) = text.rsplit_once("heap ").ok_or("no end")?;
    let mut got = got;
    for f in functions {
        let want = expected(f);
        let Some(rest) = got.strip_prefix(want.as_str()) else {
            let end = got[1..].find("\n= ").map_or(got.len(), |i| i + 2);
            let (got, want): (Vec<_>, Vec<_>) =
                (got[..end].lines().collect(), want.lines().collect());
            let at = got.iter().zip(&want).take_while(|(a, b)| a == b).count();
            let show = |l: &[&str]| l[at.saturating_sub(4)..(at + 4).min(l.len())].join("\n");
            return Err(format!(
                "{} differs at line {at}: Tryst has\n{}\nand Rust\n{}",
                f.name,
                show(&got),
                show(&want)
            ));
        };
        got = rest;
    }
    let (_, reading) = run(functions, 1)?;
    Ok(Cost { steps, reading, heap: heap.parse().unwrap() })
}

/// A program the compiler's tests compile, written into `dir`: its root,
/// its crates and its options. None for one that is only lexed.
fn unpack(case: &str, dir: &Path) -> Option<(PathBuf, Vec<(String, PathBuf)>, Options)> {
    let mut opts = Options::default();
    let (mut crates, mut root) = (Vec::new(), None);
    let mut rest = case;
    while let Some((line, after)) = rest.split_once('\n') {
        rest = after;
        let (word, arg) = line.split_once(' ').unwrap_or((line, ""));
        match word {
            "tests" => opts.tests = true,
            "checks" => opts.checks = true,
            "section" => opts.section = Some(arg.into()),
            "crate" => {
                let (name, path) = arg.split_once(' ')?;
                crates.push((name.to_string(), dir.join(path)));
            }
            "root" => root = Some(dir.join(arg)),
            "file" => {
                let (n, path) = arg.split_once(' ')?;
                let (n, path) = (n.parse::<usize>().ok()?, dir.join(path));
                // One named from the root of the disk is read from there.
                if path.starts_with(dir) {
                    std::fs::create_dir_all(path.parent()?).unwrap();
                    std::fs::write(&path, &rest[..n]).unwrap();
                }
                rest = &rest[n + 1..];
            }
            _ => return None,
        }
    }
    root.map(|r| (r, crates, opts))
}

/// A line of assembly is one a function's code has; a `.word` line of a
/// table is one too.
fn lines(functions: &[Seen]) -> u64 {
    let code = functions.iter().filter_map(|f| f.code.as_ref().ok()).flatten();
    code.map(|l| l.lines().count() as u64).sum()
}

#[test]
#[ignore = "takes the cases TRYST_CASES kept"]
fn every_case() {
    let dir = std::env::var("TRYST_CASES").expect("TRYST_CASES names the directory");
    let mut cases: Vec<PathBuf> =
        std::fs::read_dir(dir).unwrap().map(|f| f.unwrap().path()).collect();
    cases.sort();
    // Programs, functions, lines, steps and steps of reading.
    let all = Mutex::new([0u64; 5]);
    let worst = Mutex::new((0u64, String::new()));
    let wrong = Mutex::new(Vec::new());
    each(&cases, |path| {
        let name = path.file_name().unwrap().to_str().unwrap();
        let dir = std::env::temp_dir().join(format!("back-{}-{name}", std::process::id()));
        let case = std::fs::read_to_string(path).unwrap();
        let Some((root, crates, opts)) = unpack(&case, &dir) else { return };
        let compiled = compile_watched(&root, &crates, &opts);
        let _ = std::fs::remove_dir_all(&dir);
        let Ok((_, functions)) = compiled else { return };
        match compare(&functions) {
            Ok(c) => {
                let n = lines(&functions);
                let more = [1, functions.len() as u64, n, c.steps, c.reading];
                all.lock().unwrap().iter_mut().zip(more).for_each(|(a, b)| *a += b);
                let each = (c.steps - c.reading) / n.max(1);
                let mut worst = worst.lock().unwrap();
                if each > worst.0 {
                    *worst = (each, format!("{name}, {n} lines, {} trytes of heap", c.heap));
                }
            }
            Err(e) => wrong.lock().unwrap().push(format!("{name}: {e}")),
        }
    });
    let wrong = wrong.into_inner().unwrap();
    let [programs, functions, n, steps, reading] = all.into_inner().unwrap();
    println!("{programs} programs, {functions} functions, {n} lines");
    println!("{} steps a line, and {} reading", (steps - reading) / n.max(1), reading / n.max(1));
    println!("worst: {:?}", worst.lock().unwrap());
    assert!(wrong.is_empty(), "{} wrong, the first:\n{}", wrong.len(), wrong[..wrong.len().min(5)].join("\n\n"));
}
