//! The front end in Tryst (tryst/compiler/front), held to the Rust one.
//!
//! `tryst/compiler/bare/front.tst` is compiled once and run on the bare
//! machine for many sources at a time. Of each it writes the tokens, or
//! what is refused, as the `{:?}` of the Rust's has them.
//!
//! `every_case` takes the sources the compiler's own tests use, kept in a
//! directory by TRYST_CASES, as in `tryst_tryst.rs`:
//!
//!     CASES=/tmp/cases cargo test --release -p detrytus-cli \
//!         --test tryst_front -- --ignored --nocapture

mod bare;
mod random;

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use bare::*;
use detrytus_core::block::BLOCK_TRYTES;
use detrytus_core::{Machine, Outcome};
use detrytus_tryst::lex;
use random::Random;

/// The front end in Tryst, compiled once.
fn program() -> &'static Program {
    static PROGRAM: OnceLock<Program> = OnceLock::new();
    PROGRAM.get_or_init(|| {
        let tryst = root().join("tryst");
        let crates = [
            ("asm", "asm/lib.tst"),
            ("front", "compiler/front/lib.tst"),
            ("disk", "asm/bare/disk.tst"),
        ];
        let crates = crates.map(|(name, path)| (name.to_string(), tryst.join(path)));
        Program::of(&tryst.join("compiler/bare/front.tst"), &crates)
    })
}

/// What `bare/front.tst` should write of a source, but for its costs.
fn expected(source: &str) -> String {
    match lex::tokens(source, "") {
        Ok(t) => format!("{t:?}"),
        Err(e) => format!("{}: {}", e.line, e.message),
    }
}

fn refused(source: &str) -> bool {
    lex::tokens(source, "").is_err()
}

/// Runs the front end on some sources, for what it makes of them or only
/// for what they cost. Gives what it wrote, and the heap it took.
fn run(sources: &[String], measure: bool) -> Result<(String, u64), String> {
    let mut source = Vec::new();
    for s in sources {
        let s = trytes(s);
        source.extend(trytes(&format!("{}\n", s.len())));
        source.extend(s);
    }
    let mut data = words(&[usize::from(measure), 1, 1, 1, source.len()]);
    data.extend(trytes("/f"));
    data.extend(&source);
    let blocks = data.len().div_ceil(BLOCK_TRYTES) as i64;
    let steps = 1_000_000_000 + 1_000_000 * source.len() as u64;
    let limits = Limits { blocks: 200 * blocks + 4, pages: 100 * blocks + 400, steps };
    let (text, ..) = program().run(data, limits)?;
    let (text, heap) = text.rsplit_once("heap ").ok_or("no end")?;
    Ok((text.to_string(), heap.parse().map_err(|_| "no heap")?))
}

/// Holds the front end to the Rust one on some sources.
fn compare(sources: &[String]) -> Result<(), String> {
    let (got, _) = run(sources, false)?;
    // Every other line has the costs.
    let mut got = got.split('\n').step_by(2);
    for source in sources {
        let (got, want) = (got.next().ok_or("it ends early")?, expected(source));
        if got != want {
            let at = got.bytes().zip(want.bytes()).take_while(|(a, b)| a == b).count();
            let show = |s: &str| {
                let s = &s.as_bytes()[at.saturating_sub(200)..(at + 100).min(s.len())];
                String::from_utf8_lossy(s).into_owned()
            };
            let source: String = source.chars().take(2000).collect();
            return Err(format!(
                "Tryst has\n{}\nand Rust\n{}\nof\n{source}",
                show(got),
                show(&want)
            ));
        }
    }
    Ok(())
}

/// Every `.tst` file under `dir`.
fn files_in(dir: &Path, out: &mut Vec<PathBuf>) {
    for f in std::fs::read_dir(dir).unwrap() {
        let path = f.unwrap().path();
        if path.is_dir() {
            files_in(&path, out);
        } else if path.extension().is_some_and(|e| e == "tst") {
            out.push(path);
        }
    }
}

/// Compares many sources, as many to a run as make it worth starting one.
fn compare_all(mut sources: Vec<String>) {
    sources.sort_by_cached_key(|s| std::cmp::Reverse(s.len()));
    let mut runs: Vec<&[String]> = Vec::new();
    let mut rest = &sources[..];
    while !rest.is_empty() {
        let mut total = 0;
        let n = rest.iter().take(60).take_while(|s| total < 200_000 && (total += s.len(), true).1);
        let n = n.count();
        let (run, after) = rest.split_at(n);
        runs.push(run);
        rest = after;
    }
    let wrong = Mutex::new(Vec::new());
    each(&runs, |run| {
        if let Err(e) = compare(run) {
            wrong.lock().unwrap().push(e);
        }
    });
    let wrong = wrong.into_inner().unwrap();
    assert!(
        wrong.is_empty(),
        "{} of {} runs wrong:\n{}",
        wrong.len(),
        runs.len(),
        wrong[..wrong.len().min(5)].join("\n\n")
    );
}

#[test]
fn the_crates_own_tests() {
    let crates = [("asm".to_string(), root().join("tryst/asm/lib.tst"))];
    let options = detrytus_tryst::Options { tests: true, ..Default::default() };
    let lib = root().join("tryst/compiler/front/lib.tst");
    let output = detrytus_tryst::compile_with(&lib, &crates, &options)
        .unwrap_or_else(|e| panic!("does not compile: {e}"));
    let mut machine = Machine::with_harts(400, 1, 1);
    for (addr, tryte) in detrytus_asm::assemble(&output.assembly, None).unwrap().trytes {
        machine.bus.poke(addr, tryte);
    }
    let ran = machine.run(100_000_000);
    let text = machine.bus.console.text();
    assert!(matches!(ran, Outcome::Exit { code: 0, .. }), "{ran:?}\n{text}");
    assert!(text.contains("... ok"), "no test ran");
}

#[test]
fn every_token() {
    let sample = include_str!("front.tst").to_string();
    let tokens = expected(&sample);
    for kind in ["Ident", "Int", "Float", "Str", "Char", "Keyword", "Punct"] {
        assert!(tokens.contains(&format!("tok: {kind}(")), "no {kind} in {tokens}");
    }
    compare(&[sample]).unwrap_or_else(|e| panic!("{e}"));
}

/// The constants of `known.tst` are the numbers its lists give: each word
/// stands beside its constant, or is a keyword's name.
#[test]
fn the_known_numbers() {
    let path = root().join("tryst/compiler/front/known.tst");
    let text = std::fs::read_to_string(path).unwrap();
    let lists =
        text.lines().filter_map(|l| l.trim().strip_prefix("n.all(\"")?.strip_suffix("\");"));
    let words: Vec<(usize, String)> =
        (25..).zip(lists.flat_map(str::split_whitespace).map(str::to_string)).collect();
    let constants = text.lines().filter_map(|l| {
        let (name, rest) = l.strip_prefix("pub const ")?.split_once(": Word = ")?;
        let (number, word) = rest.split_once(';')?;
        let word = word.trim().strip_prefix("// ").map_or(name.to_lowercase(), str::to_string);
        Some((number.parse().ok()?, word))
    });
    assert_eq!(constants.collect::<Vec<_>>(), words);
    assert_eq!(words.len(), 91);
}

/// Forms that are easy to get wrong. The second tryte of a wide character
/// may be a line end's (U+267C), or that of `*` (U+269C), `"` (U+2694),
/// `'` (U+2699) or `\` (U+26CE).
#[test]
fn easy_to_get_wrong() {
    let sources = [
        "/* \u{267c} */ x",
        "// \u{267c} x\ny",
        "/* \u{269c}/ */ x",
        "/*\n\n*/ x",
        "\"\u{267c}\u{2694}\u{26ce}\" x",
        "'\u{2699}' '\u{267c}' '\u{10ffff}'",
        "a\u{c}b\rc\td",
        "a\u{b}b",
        "/* \0*/ x",
        "0X1f 0T+-",
        "1..2 1..2.5 1..0x1 x.1.5 t.0.1 1.x 1.5e3",
        "x.99999999999999999999999999999",
        "99999999999999999999999999999z",
        "x\n/* \n\n",
        "29074868501520029845195084",
        "29074868501520029845195085",
        "async await dyn",
        "",
        "\n",
    ];
    compare_all(sources.map(String::from).to_vec());
}

/// Sources refused, a line each; `\n` in one is a line's end.
const REFUSED: &str = include_str!("front_refused.txt");

#[test]
fn every_refusal() {
    let mut sources: Vec<String> = REFUSED.lines().map(|l| l.replace("\\n", "\n")).collect();
    // Each of these is shown in its own way.
    for c in (1..32).chain(127..162).chain([9841, 9842, 0x10ffff]).filter_map(char::from_u32) {
        if !"\n\t".contains(c) {
            sources.push(format!("'\\{c}'"));
        }
    }
    let good: Vec<_> = sources.iter().filter(|s| !refused(s)).collect();
    assert!(good.is_empty(), "not refused: {good:?}");
    compare_all(sources);
}

/// Takes `source` apart: words, white space, and every other character.
fn pieces(source: &str) -> Vec<&str> {
    let kind = |c: char| if c.is_alphanumeric() || c == '_' { 1 } else { 2 * u8::from(c == ' ') };
    let mut out = Vec::new();
    let mut start = 0;
    let mut before = 0;
    for (i, c) in source.char_indices() {
        if i > 0 && (kind(c) == 0 || kind(c) != before) {
            out.push(&source[start..i]);
            start = i;
        }
        before = kind(c);
    }
    out.push(&source[start..]);
    out
}

/// `source` with one of its pieces taken out, doubled, or exchanged for
/// another.
fn broken(source: &str, random: &mut Random) -> String {
    let mut all = pieces(source);
    let at = random.below(all.len());
    match random.below(3) {
        0 => drop(all.remove(at)),
        1 => all.insert(at, all[at]),
        _ => all[at] = random.of(&all),
    }
    all.concat()
}

/// Both answer alike where a good program is broken in one place.
fn break_some(count: usize) {
    let seed = std::env::var("SEED").map_or(1, |s| s.parse().unwrap());
    let mut random = Random(seed);
    let samples = [include_str!("front.tst"), include_str!("back.tst")];
    compare_all((0..count).map(|i| broken(samples[i % 2], &mut random)).collect());
}

#[test]
fn broken_sources() {
    break_some(8);
}

/// SEED, in the environment, gives other ones.
#[test]
#[ignore = "slow without optimisation"]
fn many_broken_sources() {
    break_some(3000);
}

/// The files of one kept case: a program's, or a text by itself.
fn sources_of(case: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = case;
    while let Some((line, after)) = rest.split_once('\n') {
        rest = after;
        if line.starts_with("file ") || line.starts_with("text ") {
            let n: usize = line.split(' ').nth(1).unwrap().parse().unwrap();
            out.push(rest[..n].to_string());
            rest = &rest[n + 1..];
        }
    }
    out
}

#[test]
#[ignore = "takes the cases TRYST_CASES kept, from CASES"]
fn every_case() {
    let dir = std::env::var("CASES").expect("CASES names the directory");
    let mut sources = Vec::new();
    for f in std::fs::read_dir(dir).unwrap() {
        sources.extend(sources_of(&std::fs::read_to_string(f.unwrap().path()).unwrap()));
    }
    let refused = sources.iter().filter(|s| refused(s)).count();
    println!("{} sources, {refused} of them refused", sources.len());
    assert!(sources.len() > 3000, "too few");
    compare_all(sources);
}

/// The Tryst of this repository, and what it costs to read it; or that in
/// the directory SOURCES names.
#[test]
#[ignore = "slow without optimisation"]
fn the_repository() {
    let mut files = Vec::new();
    match std::env::var("SOURCES") {
        Ok(dir) => files_in(Path::new(&dir), &mut files),
        Err(_) => {
            files_in(&root().join("tryst"), &mut files);
            files_in(&root().join("rust/tryst/src"), &mut files);
        }
    }
    let sources = files.iter().map(|f| std::fs::read_to_string(f).unwrap()).collect::<Vec<_>>();
    compare(&sources).unwrap_or_else(|e| panic!("{e}"));
    let (out, heap) = run(&sources, true).unwrap();
    let (mut tokens, mut steps) = (0, 0);
    for line in out.lines().skip(1).step_by(2) {
        let n: Vec<u64> = line.split(' ').map(|n| n.parse().unwrap()).collect();
        (tokens, steps) = (tokens + n[0], steps + n[1]);
    }
    let lines: u64 = sources.iter().map(|s| s.lines().count() as u64).sum();
    println!(
        "{} files, {lines} lines, {tokens} tokens: {} steps and {} trytes a line",
        files.len(),
        steps / lines,
        heap / lines
    );
}
