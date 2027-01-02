//! The front end in Tryst (tryst/compiler/front), held to the Rust one.
//!
//! `tryst/compiler/bare/front.tst` is compiled once and run on the bare
//! machine for many sources at a time. Of each it writes the tokens, the
//! tree and a walk of it, or what is refused, as the `{:?}` of the Rust's
//! has them.
//!
//! `every_case` takes the sources the compiler's own tests use, kept in a
//! directory by TRYST_CASES, as in `tryst_tryst.rs`:
//!
//!     CASES=/tmp/cases cargo test --release -p detrytus-cli \
//!         --test tryst_front -- --ignored --nocapture

mod bare;
#[path = "front/names.rs"]
mod names;
#[path = "front/programs.rs"]
mod programs;
mod random;
#[path = "front/types.rs"]
mod types;

use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use bare::*;
use detrytus_core::block::BLOCK_TRYTES;
use detrytus_core::{Machine, Outcome};
use detrytus_tryst::syntax::{Block, Item, Module, TraitItem};
use detrytus_tryst::walk::walk_with_lets;
use detrytus_tryst::{Error, lex, parse};
use random::Random;

/// The files of one program, in order: ids go on from one to the next.
type Sources = Vec<String>;

/// The front end in Tryst, compiled once.
fn program() -> &'static Program {
    static PROGRAM: OnceLock<Program> = OnceLock::new();
    PROGRAM.get_or_init(|| {
        let tryst = root().join("tryst");
        let crates = [
            ("asm", "asm/lib.tst"),
            ("front", "compiler/front/lib.tst"),
            ("check", "compiler/check/lib.tst"),
            ("disk", "asm/bare/disk.tst"),
        ];
        let crates = crates.map(|(name, path)| (name.to_string(), tryst.join(path)));
        Program::of(&tryst.join("compiler/bare/front.tst"), &crates)
    })
}

/// Printing and dropping a deep tree takes more stack than a test has.
fn with_stack<T: Send>(f: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|s| {
        std::thread::Builder::new().stack_size(256 << 20).spawn_scoped(s, f).unwrap().join()
    })
    .unwrap_or_else(|e| std::panic::resume_unwind(e))
}

/// What a source in `sources` is refused for, or its tree.
fn parsed(source: &str, first_id: u32) -> Result<Module, Error> {
    parse::parse_from(&lex::tokens(source, "")?, "", first_id)
}

fn refusal(e: &Error) -> String {
    format!("{}: {}", e.line, e.message)
}

/// The ids of each body's expressions as they are met, and its `let`s.
fn walks(module: &Module) -> String {
    let mut out = String::new();
    let mut walk = |body: &Block| {
        let mut lets = Vec::new();
        let print = &mut |e: &detrytus_tryst::syntax::Expr| {
            write!(out, "{} ", e.id.0).map_err(|_| unreachable!("a string"))
        };
        walk_with_lets::<()>(body, print, &mut lets).unwrap();
        lets.sort();
        out.push('|');
        lets.iter().for_each(|l| write!(out, " {}", l.0).unwrap());
        out.push(';');
    };
    for item in &module.items {
        match item {
            Item::Fn(f) => walk(&f.body),
            Item::Impl(d) => d.methods.iter().for_each(|m| walk(&m.body)),
            Item::Trait(t) => t.items.iter().for_each(|i| match i {
                TraitItem::Fn(f) => f.body.iter().for_each(&mut walk),
                TraitItem::Type { .. } => {}
            }),
            _ => {}
        }
    }
    out
}

/// What `bare/front.tst` should write of each source, but for its costs.
fn expected(sources: &Sources) -> Vec<[String; 3]> {
    let mut first_id = 0;
    let mut out = Vec::new();
    for s in sources {
        let tokens = match lex::tokens(s, "") {
            Ok(t) => format!("{t:?}"),
            Err(e) => refusal(&e),
        };
        out.push(match parsed(s, first_id) {
            Ok(m) => {
                first_id = m.next_expr_id;
                [tokens, format!("{m:?}"), walks(&m)]
            }
            Err(e) => [tokens, refusal(&e), String::new()],
        });
    }
    out
}

/// Runs the front end on some programs, for what it makes of them or only
/// for what they cost. Gives what it wrote, and the heap it took.
fn run(programs: &[Sources], measure: bool) -> Result<(String, u64), String> {
    let mut source = Vec::new();
    for p in programs {
        for (i, s) in p.iter().enumerate() {
            let s = trytes(s);
            source.extend(trytes(&format!("{} {}\n", s.len(), u8::from(i > 0))));
            source.extend(s);
        }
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

/// Holds the front end to the Rust one on some programs.
fn compare(programs: &[Sources]) -> Result<(), String> {
    let (got, _) = run(programs, false)?;
    let mut got = got.split('\n');
    let what = ["tokens", "tree", "walk"];
    for p in programs {
        for (source, want) in p.iter().zip(with_stack(|| expected(p))) {
            for (what, want) in what.iter().zip(want) {
                let got = got.next().ok_or("it ends early")?;
                if got != want {
                    let at = got.bytes().zip(want.bytes()).take_while(|(a, b)| a == b).count();
                    let show = |s: &str| {
                        let s = &s.as_bytes()[at.saturating_sub(200)..(at + 100).min(s.len())];
                        String::from_utf8_lossy(s).into_owned()
                    };
                    let source: String = source.chars().take(2000).collect();
                    return Err(format!(
                        "the {what} differ: Tryst has\n{}\nand Rust\n{}\nof\n{source}",
                        show(got),
                        show(&want)
                    ));
                }
            }
            got.next().ok_or("no costs")?;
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

/// Compares many programs, as many to a run as make it worth starting one.
fn compare_all(mut programs: Vec<Sources>) {
    let size = |p: &Sources| p.iter().map(|s| s.len()).sum::<usize>();
    programs.sort_by_cached_key(|p| std::cmp::Reverse(size(p)));
    let mut runs: Vec<&[Sources]> = Vec::new();
    let mut rest = &programs[..];
    while !rest.is_empty() {
        let mut total = 0;
        let n = rest.iter().take(60).take_while(|p| total < 200_000 && (total += size(p), true).1);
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
    let at = |path| root().join("tryst").join(path);
    let (front, check) = (at("compiler/front/lib.tst"), at("compiler/check/lib.tst"));
    let crates = [("asm".to_string(), at("asm/lib.tst")), ("front".to_string(), front.clone())];
    own_tests(&front, &crates[..1]);
    own_tests(&check, &crates);
}

fn own_tests(lib: &Path, crates: &[(String, PathBuf)]) {
    let options = detrytus_tryst::Options { tests: true, ..Default::default() };
    let output = detrytus_tryst::compile_with(lib, crates, &options)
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

/// Every name the tree has for a kind of node, as `{:?}` writes it after
/// `kind: `; what `front.tst` has to have.
const KINDS: &str = "Unit Int Float Str Char Bool Path GenericPath Tuple TupleField Array Try \
    IfLet WhileLet Unary Binary Assign Cast Call MethodCall Field Index Range StructLit Repeat If \
    While Loop Closure For Match Block Unsafe Return Break Continue Generic Slice Ptr Wild Bind \
    Struct Elems Or";

#[test]
fn every_kind() {
    let sample = vec![include_str!("front.tst").to_string()];
    let tree = &with_stack(|| expected(&sample))[0][1];
    for kind in KINDS.split_whitespace() {
        let has =
            [" ", "(", ",", "}"].iter().any(|end| tree.contains(&format!("kind: {kind}{end}")));
        assert!(has, "no {kind} in {tree}");
    }
    compare(&[sample]).unwrap_or_else(|e| panic!("{e}"));
}

/// The files of one program go into one tree.
#[test]
fn some_files() {
    let (a, b) = (include_str!("front.tst"), include_str!("back.tst"));
    let of = |files: &[&str]| files.iter().map(|f| f.to_string()).collect();
    // One file's heights are nothing to the next, nor how deep in a block
    // or a condition it was when it was refused. (Refused before any node,
    // since those stay in the tree here and the Rust has none.)
    let high = format!("fn f() {{ 1{} }}", " + 1".repeat(998));
    let low = format!("fn f() {{ 1; {} }}", "(a as T)???;".repeat(400));
    let deep = format!("fn f() {{ {}", "{".repeat(60));
    let programs = [
        of(&[b, a, "", b]),
        of(&[b, "fn f() {\n"]),
        of(&[&high, &low]),
        of(&[&deep, "fn g() { ((1)) }"]),
        of(&["fn f() { if } }", "fn g() { 1 } const A: S = S { a: 1 };"]),
    ];
    compare(&programs).unwrap_or_else(|e| panic!("{e}"));
}

/// The constants of `known.tst` are the numbers its lists give: each word
/// stands beside its constant, or is a keyword's name. After them
/// are the registers and the built-in functions.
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
    let (first, rest) = words.split_at(112);
    let (registers, builtins) = rest.split_at(42);
    assert_eq!(constants.collect::<Vec<_>>(), first);
    assert!(registers.iter().all(|(_, r)| detrytus_core::isa::reg_number(r).is_some()));
    assert!(builtins.iter().map(|(_, b)| b).eq(detrytus_tryst::resolve::BUILTINS));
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
    compare_all(sources.map(|s| vec![s.to_string()]).to_vec());
}

/// Sources taken, each of which tells the parser from one with a mistake
/// that the sample does not show. Lines as in REFUSED.
const TAKEN: &str = r"fn f() { if fn() S { a: 1 } {} }
fn f() { if [1; S { a: 1 }.a] {} }
fn f() { if a as [Word; S { a: 1 }.a] {} }
fn f() { return continue; }
fn f() { 1..continue; }
fn f() { return ..2; }
fn f() { return { 1 }; }
fn f() { let a | b = c; let a::b = c; }
fn f() { if let 1 = a {} if let 1 = a {} -1; unsafe {} unsafe {} 1 }
fn f() { if S { a; } {} }
fn f() { if match a { b => S { a: 1 } } {} }
fn f() { for\ni in a {} }
fn f() { a\n+ b\n.. c\n+ d\n}
fn f() { \n..\nc }
fn f() { a as T < 1 }
fn f() { let S { _ } = b; }
fn f() { let _ = a else {}; }
fn f() { if a {} else\nif let 1 = b {} }
fn f() { let a: [Word; 1] = 2; 3 as [Word; 4]; }";

#[test]
fn every_form() {
    let mut programs = lines_of(TAKEN);
    let bad: Vec<_> = programs.iter().filter(|p| parsed(&p[0], 0).is_err()).collect();
    assert!(bad.is_empty(), "refused: {bad:?}");
    // Too high by the operator on the line before the last.
    programs.push(vec![format!("fn f() {{ 1{}\n+ 1\n}}", " + 1".repeat(999))]);
    compare_all(programs);
}

fn lines_of(list: &str) -> Vec<Sources> {
    list.lines().map(|l| vec![l.replace("\\n", "\n")]).collect()
}

/// Sources refused, a line each; `\n` in one is a line's end.
const REFUSED: &str = include_str!("front_refused.txt");

#[test]
fn every_refusal() {
    let mut programs = lines_of(REFUSED);
    // Each of these is shown in its own way.
    for c in (1..32).chain(127..162).chain([9841, 9842, 0x10ffff]).filter_map(char::from_u32) {
        if !"\n\t".contains(c) {
            programs.push(vec![format!("fn f() {{ '\\{c}' }}")]);
        }
    }
    let good: Vec<_> = programs.iter().filter(|p| parsed(&p[0], 0).is_ok()).collect();
    assert!(good.is_empty(), "not refused: {good:?}");
    compare_all(programs);
}

/// Sources as deep as they may be and one deeper.
#[test]
#[ignore = "slow without optimisation"]
fn deep() {
    let f = |body: String| format!("fn f() {{ {body} }}");
    let around = |open: &str, mid: &str, close: &str, n: usize| {
        format!("{}{mid}{}", open.repeat(n), close.repeat(n))
    };
    let mut programs = Vec::new();
    for n in [126, 127, 128, 129, 999, 1000, 1001, 30_000] {
        programs.push(f(around("", "1", " + 1", n)));
        programs.push(f(around("", "x", ".f()", n)));
        programs.push(f(around("", "x", "?", n)));
        programs.push(f(around("", "x", " as Word", n)));
        programs.push(f(format!("x = {}", around("if a { 1 } else ", "{ 2 }", "", n))));
    }
    // Some of these take more than one level each.
    for n in [20, 31, 32, 33, 41, 42, 43, 62, 63, 64, 65, 125, 126, 127, 128, 129, 30_000] {
        programs.push(f(around("(", "1", ")", n)));
        programs.push(f(around("-", "1", "", n)));
        programs.push(f(around("{", "", "}", n)));
        programs.push(f(around("[", "1", "]", n)));
        programs.push(f(around("f(", "1", ")", n)));
        programs.push(f(around("fn() ", "1", "", n)));
        programs.push(f(around("if let 1 = a {} else ", "{}", "", n)));
        programs.push(f(format!("let {} = 1;", around("(", "a", ", b)", n))));
        programs.push(f(format!("let x: {};", around("[", "Word", "]", n))));
        programs.push(around("/*", "", "*/", n));
        // With an operator of each level before each, this takes most stack.
        let open = "1 || 1 && 1 == 1 <=> 1 | 1 & 1 << 1 + 1 * S { a: ";
        programs.push(f(around(open, "1", " }", n.min(200))));
    }
    // Side by side they are no deeper.
    for s in [
        "{}",
        "(1);",
        "-1;",
        "[1];",
        "f(1);",
        "fn() 1;",
        "let x: [Word];",
        "let (a, b) = c;",
        "if a {} else if let 1 = b {} else {}",
        "match a { (1, 2) | b => 1 }",
        "while a {}",
    ] {
        programs.push(f(s.repeat(200)));
    }
    let programs: Vec<Sources> = programs.into_iter().map(|p| vec![p]).collect();
    let refused = with_stack(|| programs.iter().filter(|p| parsed(&p[0], 0).is_err()).count());
    assert!(refused > 60 && programs.len() - refused > 60, "{refused} of {}", programs.len());
    compare_all(programs);
}

/// Every kind of part counts for its expression's height: each of these
/// has a chain in it that is one link too long to be there.
#[test]
#[ignore = "slow without optimisation"]
fn the_height_of_each_part() {
    let places = [
        "{ let (a, b): [Word; @] = c; }",
        "{ let (a, b) = @; }",
        "{ let (a, b) = c else { @ }; }",
        "{ let a: [Word; @]; }",
        "{ let mut a = @; }",
        "{ @; }",
        "{ @ }",
        "unsafe { @ }",
        "if @ {}",
        "if a { @ }",
        "if a {} else if b { @ }",
        "if a {} else { @ }",
        "if let 1 = @ {}",
        "if let 1 = a { @ }",
        "if let 1 = a {} else { @ }",
        "if a {} else if let 1 = @ {}",
        "while @ {}",
        "while a { @ }",
        "while let 1 = @ {}",
        "while let 1 = a { @ }",
        "loop { @ }",
        "for x in @ {}",
        "for x in a { @ }",
        "match @ {}",
        "match a { 1 if @ => 2 }",
        "match a { 1 => @ }",
        "f(1, @)",
        "(@)(1)",
        "(@).m()",
        "a.m(1, @)",
        "(@).a",
        "(@).0",
        "(@)?",
        "a[@]",
        "(@)[a]",
        "-(@)",
        "a * (@)",
        "@ < a",
        "a = @",
        "a[@] = b",
        "a += @",
        "a[@] += b",
        "(@) as Word",
        "a as [Word; @]",
        "@..",
        "..@",
        "(a, @)",
        "[a, @]",
        "[@; 1]",
        "[a; @]",
        "S { a: 1, b: @ }",
        "fn(x) @",
        "fn(x: [Word; @]) x",
        "return @",
        "a[[Word; @]]()",
        "a::b[*mut [[Word; @]]]()",
        "a[(Word, [Word; @])]()",
        "a[Vec[[Word; @]]]()",
    ];
    let mut programs: Vec<Sources> = Vec::new();
    with_stack(|| {
        for place in places {
            let of = |n: usize| {
                let chain = format!("1{}", " + 1".repeat(n));
                format!("fn f() {{ {} }}", place.replace('@', &chain))
            };
            let n = (990..=1000).find(|&n| parsed(&of(n), 0).is_err());
            programs.push(vec![of(n.unwrap_or_else(|| panic!("{place} is never too high")))]);
        }
    });
    compare_all(programs);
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
    let programs: Vec<Sources> =
        (0..count).map(|i| vec![broken(samples[i % 2], &mut random)]).collect();
    let refused = programs.iter().filter(|p| parsed(&p[0], 0).is_err()).count();
    assert!(refused * 3 > programs.len(), "only {refused} are refused");
    compare_all(programs);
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

/// The cases CASES names the directory of.
fn cases() -> Vec<String> {
    let dir = std::env::var("CASES").expect("CASES names the directory");
    let read = |f: std::io::Result<std::fs::DirEntry>| std::fs::read_to_string(f.unwrap().path());
    std::fs::read_dir(dir).unwrap().map(|f| read(f).unwrap()).collect()
}

/// The files of one kept case: a program's, or a text by itself.
fn sources_of(case: &str) -> Sources {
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
    let programs: Vec<Sources> = cases().iter().map(|c| sources_of(c)).collect();
    let is_refused = |p: &&Sources| p.iter().any(|s| parsed(s, 0).is_err());
    let refused = with_stack(|| programs.iter().filter(is_refused).count());
    println!("{} cases, {refused} of them refused", programs.len());
    assert!(programs.len() > 3000, "too few");
    compare_all(programs);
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
    let programs = vec![sources];
    compare(&programs).unwrap_or_else(|e| panic!("{e}"));
    let (out, heap) = run(&programs, true).unwrap();
    let (mut tokens, mut nodes, mut steps) = (0, 0, 0);
    for line in out.lines() {
        let n: Vec<u64> = line.split(' ').map(|n| n.parse().unwrap()).collect();
        (tokens, nodes, steps) = (tokens + n[0], n[1], steps + n[2]);
    }
    let lines: u64 = programs[0].iter().map(|s| s.lines().count() as u64).sum();
    println!(
        "{} files, {lines} lines, {tokens} tokens, {nodes} nodes: {} steps and {} trytes a line",
        files.len(),
        steps / lines,
        heap / lines
    );
}
