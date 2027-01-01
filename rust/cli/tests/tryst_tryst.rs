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
//!         --test tryst_tryst -- --ignored --nocapture
//!
//! That also runs `the_large_ones`, the programs of the repository
//! itself and what `detrytus ll` makes of its tests, which has the same
//! back end, and `many_random_ones`.

mod bare;
#[path = "random/functions.rs"]
mod functions;
mod random;

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use bare::*;
use detrytus_core::block::BLOCK_TRYTES;
use detrytus_tc::alloc::finish;
use detrytus_tc::alloc::watch::{Seen, watched};
use detrytus_tryst::{Options, compile_watched};
use random::Random;

/// Each crate's name and root.
type Crates = Vec<(String, PathBuf)>;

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
fn unpack(case: &str, dir: &Path) -> Option<(PathBuf, Crates, Options)> {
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
        // One refused before the back end has no functions.
        if let Ok((_, functions)) = compiled
            && !functions.is_empty()
        {
            programs.lock().unwrap().push((name.to_string(), functions));
        }
    });
    let mut programs = programs.into_inner().unwrap();
    println!("{} of {} cases reach the back end", programs.len(), cases.len());
    compare_all(&mut programs);
}

/// What the back end is given for a program with these files as crates.
fn functions_of(path: &Path, crates: &[(&str, &str)]) -> Vec<Seen> {
    let crates: Vec<_> = crates.iter().map(|(n, p)| (n.to_string(), root().join(p))).collect();
    let (out, functions) = compile_watched(path, &crates, &Options::default()).unwrap();
    assert!(!functions.is_empty(), "does not get that far: {}", out.err().unwrap());
    functions
}

fn functions_of_text(name: &str, text: &str) -> Vec<Seen> {
    let path = std::env::temp_dir().join(format!("back-{}-{name}.tst", std::process::id()));
    std::fs::write(&path, text).unwrap();
    let functions = functions_of(&path, &[]);
    std::fs::remove_file(&path).unwrap();
    functions
}

/// A bit of everything the back end does something about: copies of small
/// functions, loops, tables of jumps, calls in a row and last, cold ends,
/// wide and float values, and what the library does with them.
#[test]
fn a_program() {
    let functions = functions_of_text("program", include_str!("back.tst"));
    assert!(functions.iter().any(|f| f.before.as_ref().is_some_and(|b| b.copies > 0)));
    compare(&[&functions]).unwrap_or_else(|e| panic!("{e}"));
}

/// The registers that hold a spilled value and those that hold a far
/// offset come in the order of their names as text, `%far10` before
/// `%far2`. Ten of each, since with nine it is the order of the numbers.
#[test]
fn ten_of_a_kind() {
    let list = |f: &dyn Fn(usize) -> String| (0..40).map(f).collect::<String>();
    let text = format!(
        "fn id(x: Word) -> Word {{ if x > 1000 {{ panic(\"far\"); }} id_(x) }}\n\
         fn id_(x: Word) -> Word {{ if x < 0 {{ return id(-x); }} x + 1 }}\n\
         fn spilled(n: Word) -> Word {{\n{}{}    0{}\n}}\n\
         struct Big {{ a: [Word; 8000000], {} }}\n\
         fn far(b: *mut Big) {{ unsafe {{\n{}}} }}\n\
         fn main() {{ far(3 as *mut Big); println(\"{{}}\", spilled(3)); }}\n",
        list(&|i| format!("    let v{i} = id(n + {i});\n")),
        list(&|i| format!("    let w{i} = id(v{i} * v{});\n", (i * 7 + 3) % 40)),
        list(&|i| format!(" + v{i} * w{i}")),
        list(&|i| format!("b{i}: Word, ")),
        list(&|i| format!("    (*b).b{i} = {i};\n")),
    );
    let functions = functions_of_text("ten", &text);
    // A far offset is built by `li`, and a spilled value is loaded again.
    let count = |name: &str, what: &str| {
        let f = functions.iter().find(|f| f.name.ends_with(name)).unwrap();
        f.code.as_ref().unwrap().iter().filter(|l| l.trim_start().starts_with(what)).count()
    };
    assert!(count("far", "li ") >= 10 && count("spilled", "lw ") >= 10);
    compare(&[&functions]).unwrap_or_else(|e| panic!("{e}"));
}

/// What the back end cleans up, in a function small enough to copy, whose
/// cost shows it: a `tins` nothing reads, two alike into different words, a far offset that folds into
/// reach, and two offsets whose sum no word holds. And a call, a jump to
/// the return and a tail call, which keeps `ra` with no other register.
#[test]
fn small_ones() {
    let programs = [
        "fn f(a: Word, b: Word) -> Word { let x = builtin::tins(a, b, 0, 3); a + b }\n\
         fn main() { println(\"{}\", f(3, 4)); }\n",
        "fn f(a: Word, b: Word, c: Word) -> Word {\n\
             let x = builtin::tins(a, b, 0, 3);\n\
             let y = builtin::tins(c, b, 0, 3);\n\
             x * y\n\
         }\n\
         fn main() { println(\"{}\", f(3, 4, 5)); }\n",
        "struct Big { a: [Word; 8000000], b: Word }\n\
         fn g(p: Word) -> Word { unsafe { let q = (p - 3000000) as *mut Big; (*q).b } }\n\
         fn main() { println(\"{}\", g(3)); }\n",
        "struct Big { a: [Tryte; 3812798742000], b: [Word; 2] }\n\
         fn g(p: *mut Big) -> Word { unsafe {\n\
             let q = builtin::addr((*p).b) as *mut Big;\n\
             let r = builtin::addr((*q).b) as *mut Word;\n\
             *r\n\
         } }\n\
         fn main() { println(\"{}\", g(3 as *mut Big)); }\n",
        "static mut LAST: Word = 0;\n\
         fn up(n: Word) { println(\"{} {} {}\", n, n + 1, n + 2); println(\"{} {}\", n, n + 3); }\n\
         fn down(n: Word) { println(\"{} {} {}\", n, n - 1, n - 2); println(\"{} {}\", n, n - 3); }\n\
         fn both(n: Word) { if n > 0 { up(n); unsafe { LAST = 7; } } else { down(n); } }\n\
         fn main() { both(1); both(-1); both(2); up(3); down(4); }\n",
    ];
    let wrong: Vec<String> = programs
        .iter()
        .enumerate()
        .filter_map(|(i, p)| compare(&[&functions_of_text(&format!("small{i}"), p)]).err())
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// What the back end refuses, with the same words: a frame larger than the
/// RAM, and more far offsets at a time than there are registers, which it
/// cannot keep in the frame.
#[test]
fn refused() {
    let list = |f: &dyn Fn(usize) -> String| (0..40).map(f).collect::<String>();
    let frame = "fn big() -> Word { let a = [1; 1000000000000]; a[1] }\n\
                 fn main() { println(\"{}\", big()); }\n";
    let far = format!(
        "struct Big {{ a: [Word; 8000000], {} }}\n\
         fn far(b: *mut Big) {{ unsafe {{\n{}}} }}\n\
         fn main() {{ far(3 as *mut Big); }}\n",
        list(&|i| format!("b{i}: Word, ")),
        list(&|i| format!("    (*b).b{i} = (*b).b{} + {i};\n", (i * 7 + 3) % 40)),
    );
    for (name, text) in [("frame", frame), ("far", &far)] {
        let functions = functions_of_text(name, text);
        assert!(functions.iter().any(|f| f.code.is_err()), "{name} is not refused");
        compare(&[&functions]).unwrap_or_else(|e| panic!("{name}: {e}"));
    }
}

/// Random functions, whose registers are in each other's way as no
/// program's are.
#[test]
fn random_ones() {
    random_functions(20);
}

#[test]
#[ignore = "slow without optimisation"]
fn many_random_ones() {
    random_functions(600);
}

/// SEED names others, for a longer hunt.
fn random_functions(count: usize) {
    let seed = std::env::var("SEED").map_or(1, |s| s.parse().unwrap());
    let mut random = Random(seed * 7919 + 88_172_645_463_325_252);
    let ((), seen) = watched(|| {
        for i in 0..count {
            // Refused or not, it is seen.
            let _ = finish(random.function(&format!("f{i}")));
        }
    });
    assert_eq!(seen.len(), count);
    compare(&[&seen]).unwrap_or_else(|e| panic!("seed {seed}: {e}"));
}

/// What only `ll` and Trice write: 32-bit loads and stores, calls through
/// a register, the hypervisor's, and text of their own, which begins with
/// a character 1. The back end in Tryst does not know these.
const OTHERS: [&str; 8] =
    ["bld", "bst ", "callr ", "csrw ", "fence.vm", "hcall ", "hload ", "\u{1}"];

/// The largest programs there are here. Left out of `cargo test`, as an
/// unoptimised build takes minutes.
#[test]
#[ignore = "slow without optimisation"]
fn the_large_ones() {
    let asm = ("asm", "tryst/asm/lib.tst");
    let disk = ("disk", "tryst/asm/bare/disk.tst");
    let back = ("back", "tryst/compiler/back/lib.tst");
    let mut programs = vec![
        (
            "the assembler".to_string(),
            functions_of(&root().join("tryst/asm/bare/main.tst"), &[asm]),
        ),
        (
            "the back end".to_string(),
            functions_of(&root().join("tryst/compiler/bare/main.tst"), &[asm, disk, back]),
        ),
    ];
    let ll = root().join("rust/tc/tests/ll");
    let (mut all, mut left) = (0, 0);
    for f in std::fs::read_dir(&ll).unwrap() {
        let path = f.unwrap().path();
        if path.extension().is_some_and(|e| e == "ll") {
            let bare = ll.join("bare.s").display().to_string();
            let (out, mut functions) = watched(|| detrytus_tc::ll::translate(&[&path], &[bare]));
            out.unwrap_or_else(|e| panic!("does not translate: {e}"));
            all += functions.len();
            functions.retain(|f| {
                !f.body.iter().any(|l| OTHERS.iter().any(|o| l.trim_start().starts_with(o)))
            });
            left += functions.len();
            if functions.is_empty() {
                continue;
            }
            programs.push((path.file_name().unwrap().to_str().unwrap().to_string(), functions));
        }
    }
    println!("{left} of the {all} functions of ll's tests");
    assert!(left >= 70);
    compare_all(&mut programs);
}

/// Compares every program, the largest first, and prints what they cost.
fn compare_all(programs: &mut [(String, Vec<Seen>)]) {
    assert!(!programs.is_empty(), "no programs");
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
        println!("{name}: {steps} steps, {n} lines; its run took {heap} trytes of heap");
    }
    let wrong = wrong.into_inner().unwrap();
    assert!(wrong.is_empty(), "{} runs wrong:\n{}", wrong.len(), wrong.join("\n\n"));
}
