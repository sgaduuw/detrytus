//! The compiler in Tryst (tryst/compiler), held to the Rust one.
//!
//! Its back end: `tryst/compiler/bare/main.tst` is compiled once and run
//! on the bare machine for each program. It gets the program's functions
//! as the Rust lowering made them, and what it makes of each must be what
//! `detrytus_tc::alloc` makes, line for line.
//!
//! `every_case` takes the programs the compiler's own tests compile, kept
//! in a directory by TRYST_CASES, and prints what they cost. It has a
//! variable of its own, since with TRYST_CASES set the compiler would
//! keep what this compiles too:
//!
//!     TRYST_CASES=/tmp/cases cargo test --release -p detrytus-tryst
//!     CASES=/tmp/cases cargo test --release -p detrytus-cli \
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

/// Holds the back end to the Rust one on the functions of some programs.
/// Gives the steps each took and the heap all did, and what is wrong.
fn compare(programs: &[&[Seen]]) -> Result<(Vec<u64>, i64), String> {
    let mut text: String = programs.iter().map(|p| source(p) + "-\n").collect();
    // A file is not empty.
    text.push_str("-\n");
    let source = trytes(&text);
    let mut data = words(&[0, 1, 1, 1, source.len()]);
    data.extend(trytes("/f"));
    data.extend(&source);
    let blocks = data.len().div_ceil(BLOCK_TRYTES) as i64;
    let steps = 1_000_000_000 + 100_000 * source.len() as u64;
    let limits = Limits { blocks: 4 * blocks + 4, pages: 100 * blocks + 200, steps };
    let (text, ..) = program().run(data, limits)?;
    let mut got = text.as_str();
    let mut steps = Vec::new();
    for functions in programs {
        for f in *functions {
            got = after(got, f)?;
        }
        let (line, rest) = got.split_once('\n').ok_or("no end")?;
        steps.push(line.strip_prefix("- ").and_then(|n| n.parse().ok()).ok_or(line)?);
        got = rest;
    }
    let heap = got.strip_prefix("- 0\nheap ").and_then(|n| n.parse().ok());
    Ok((steps, heap.ok_or(got)?))
}

/// What comes after function `f` in `got`, if that is right.
fn after<'a>(got: &'a str, f: &Seen) -> Result<&'a str, String> {
    let want = expected(f);
    if let Some(rest) = got.strip_prefix(want.as_str()) {
        return Ok(rest);
    }
    let end = got.find("\n= ").unwrap_or(got.len());
    let (got, want): (Vec<_>, Vec<_>) = (got[..end].lines().collect(), want.lines().collect());
    let at = got.iter().zip(&want).take_while(|(a, b)| a == b).count();
    let show = |l: &[&str]| l[at.saturating_sub(4)..(at + 4).min(l.len())].join("\n");
    Err(format!(
        "{} differs at line {at}: Tryst has\n{}\nand Rust\n{}",
        f.name,
        show(&got),
        show(&want)
    ))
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
#[ignore = "takes the cases TRYST_CASES kept, from CASES"]
fn every_case() {
    let dir = std::env::var("CASES").expect("CASES names the directory");
    let cases: Vec<PathBuf> = std::fs::read_dir(dir).unwrap().map(|f| f.unwrap().path()).collect();
    let programs = Mutex::new(Vec::new());
    each(&cases, |path| {
        let name = path.file_name().unwrap().to_str().unwrap();
        let dir = std::env::temp_dir().join(format!("back-{}-{name}", std::process::id()));
        let case = std::fs::read_to_string(path).unwrap();
        let Some((root, crates, opts)) = unpack(&case, &dir) else { return };
        let compiled = compile_watched(&root, &crates, &opts);
        let _ = std::fs::remove_dir_all(&dir);
        if let Ok((_, functions)) = compiled {
            programs.lock().unwrap().push((name.to_string(), functions));
        }
    });
    let mut programs = programs.into_inner().unwrap();
    compare_all(&mut programs);
}

/// Compares every program, the largest first, and prints what they cost.
fn compare_all(programs: &mut [(String, Vec<Seen>)]) {
    let size = |p: &(String, Vec<Seen>)| p.1.iter().map(|f| f.body.len()).sum::<usize>();
    programs.sort_by_cached_key(|p| std::cmp::Reverse(size(p)));
    // As many to a run as make it worth starting one.
    let mut runs: Vec<&[(String, Vec<Seen>)]> = Vec::new();
    let mut rest = &programs[..];
    while !rest.is_empty() {
        let mut total = 0;
        let n = rest.iter().take_while(|p| total < 20_000 && (total += size(p), true).1).count();
        let (run, after) = rest.split_at(n);
        runs.push(run);
        rest = after;
    }
    let costs = Mutex::new(Vec::new());
    let wrong = Mutex::new(Vec::new());
    each(&runs, |run| {
        let functions: Vec<&[Seen]> = run.iter().map(|p| &p.1[..]).collect();
        match compare(&functions) {
            Ok((steps, heap)) => {
                let all =
                    steps.iter().zip(*run).map(|(s, p)| (*s, lines(&p.1), heap, p.0.as_str()));
                costs.lock().unwrap().extend(all);
            }
            Err(e) => wrong.lock().unwrap().push(format!("{} or one after: {e}", run[0].0)),
        }
    });
    let mut costs = costs.into_inner().unwrap();
    costs.sort();
    let (steps, n) = costs.iter().fold((0, 0), |(s, n), c| (s + c.0, n + c.1));
    let functions: usize = programs.iter().map(|p| p.1.len()).sum();
    println!(
        "{} programs, {functions} functions, {n} lines, {} steps a line",
        programs.len(),
        steps / n.max(1)
    );
    for (steps, n, heap, name) in costs.iter().rev().take(10) {
        println!("{name}: {steps} steps, {n} lines, {heap} trytes of heap");
    }
    let wrong = wrong.into_inner().unwrap();
    assert!(wrong.is_empty(), "{} runs wrong:\n{}", wrong.len(), wrong.join("\n\n"));
}
