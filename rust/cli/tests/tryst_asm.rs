//! The assembler in Tryst (tryst/asm), held to the Rust one.
//!
//! `tryst/asm/bare/main.tst` is compiled once and run on the bare machine
//! for each case. The case's files go in on a disk, laid out as
//! `tryst/asm/bare/disk.tst` says, and the result comes back on it. It
//! must be what `detrytus_asm` makes of the same files, errors too.
//!
//! `files_named_by_hand` takes a list of files from TRYST_ASM_FILES,
//! each assembled by its name, and prints what each cost:
//!
//!     TRYST_ASM_FILES="a.s b.s" cargo test --release -p detrytus-cli \
//!         --test tryst_asm -- --ignored --nocapture

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use detrytus_asm::expr::{Token, read_tokens};
use detrytus_asm::source::{parse, resolve};
use detrytus_core::block::{BLOCK_TRYTES, Disk, MemoryDisk};
use detrytus_core::{Machine, Outcome};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

/// The program: its trytes and the RAM pages it needs.
fn program() -> &'static (BTreeMap<i64, i64>, i64) {
    static PROGRAM: OnceLock<(BTreeMap<i64, i64>, i64)> = OnceLock::new();
    PROGRAM.get_or_init(|| {
        let asm = root().join("tryst/asm");
        let crates = [("asm".to_string(), asm.join("lib.tst"))];
        let output = detrytus_tryst::compile_with(
            &asm.join("bare/main.tst"),
            &crates,
            &detrytus_tryst::Options::default(),
        )
        .unwrap_or_else(|e| panic!("does not compile: {e}"));
        let image = detrytus_asm::assemble(&output.assembly, Some("main.s")).unwrap();
        let (&top, _) = image.trytes.last_key_value().unwrap();
        (image.trytes, (top + BLOCK_TRYTES as i64 / 2).div_euclid(BLOCK_TRYTES as i64))
    })
}

/// Text as Tryst holds it: a character past 9,841 is two trytes.
fn trytes(text: &str) -> Vec<i16> {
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

fn text(trytes: &[i16]) -> String {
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

fn words(values: &[usize]) -> Vec<i16> {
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

/// Source to assemble: the text of the file `name`, or of none.
struct Case<'a> {
    name: Option<&'a str>,
    text: &'a str,
}

/// Every file `text` includes, and those they do, by their real names.
fn included(text: &str, beside: &Path, found: &mut BTreeMap<String, String>) {
    for line in text.split(['\n', '\r']) {
        let Some((_, rest)) = line.to_ascii_lowercase().find(".include").map(|i| line.split_at(i))
        else {
            continue;
        };
        let Some(name) = rest.split('"').nth(1) else { continue };
        let path = resolve(&beside.join(name));
        let shown = path.display().to_string();
        if found.contains_key(&shown) {
            continue;
        }
        if let Ok(text) = std::fs::read_to_string(&path) {
            found.insert(shown, text.clone());
            included(&text, path.parent().unwrap(), found);
        }
    }
}

struct Ran {
    result: String,
    heap: i64,
    steps: u64,
}

/// What the Tryst assembler makes of a case.
fn run(case: &Case) -> Ran {
    let current = std::env::current_dir().unwrap().canonicalize().unwrap();
    let beside = match case.name {
        Some(n) => resolve(Path::new(n)).parent().unwrap().to_path_buf(),
        None => current.clone(),
    };
    let mut others = BTreeMap::new();
    included(case.text, &beside, &mut others);
    let mut files = vec![(case.name.unwrap_or(""), case.text)];
    files.extend(others.iter().map(|(n, t)| (n.as_str(), t.as_str())));

    let current = trytes(current.to_str().unwrap());
    let files: Vec<_> = files.iter().map(|(n, t)| (trytes(n), trytes(t))).collect();
    let mut head = vec![files.len(), current.len()];
    head.extend(files.iter().flat_map(|(n, t)| [n.len(), t.len()]));
    let mut data = words(&head);
    data.extend(current);
    for (n, t) in &files {
        data.extend(n);
        data.extend(t);
    }
    let size = data.len();
    data.resize(size.next_multiple_of(BLOCK_TRYTES), 0);
    let blocks = (data.len() / BLOCK_TRYTES) as i64;
    // The result says more than the source: names in place of 1b.
    let mut disk = MemoryDisk::new(4 * blocks + 4);
    disk.write(0, &data);

    let (image, pages) = program();
    let mut machine = Machine::with_harts(pages + 12 * blocks + 8, 1, 1);
    for (&addr, &tryte) in image {
        machine.bus.poke(addr, tryte);
    }
    machine.bus.block.disk = Some(Box::new(disk));
    let steps = match machine.run(20_000_000 + 3_000 * size as u64) {
        Outcome::Exit { code: 0, steps } => steps,
        other => panic!("{other:?}: {}", machine.bus.console.text()),
    };
    let disk = machine.bus.block.disk.as_mut().unwrap();
    let mut out = Vec::new();
    for b in 0..disk.blocks() {
        let block = disk.read(b, 1);
        if let Some(end) = block.iter().position(|&t| t == -9841) {
            out.extend(&block[..end]);
            break;
        }
        out.extend(block);
    }
    let out = text(&out);
    let (heap, result) = out.split_once('\n').unwrap();
    Ran { result: result.to_string(), heap: heap.parse().unwrap(), steps }
}

/// What the Rust one makes of it, written as `bare/main.tst` writes it.
fn expected(case: &Case) -> String {
    let statements = match parse(case.text, case.name) {
        Ok(s) => s,
        Err(e) => return format!("error {e}"),
    };
    let mut starts: HashMap<Option<String>, Vec<usize>> = HashMap::new();
    let mut out = String::new();
    let mut last = None;
    for s in statements {
        if last.as_ref() != Some(&s.file) {
            out.push_str(&format!("in {}\n", s.file.as_deref().unwrap_or("")));
            last = Some(s.file.clone());
        }
        let starts = starts.entry(s.file.clone()).or_insert_with(|| {
            let read = s.file.as_ref().filter(|f| Some(f.as_str()) != case.name);
            let text = read.map(|f| std::fs::read_to_string(f).unwrap());
            line_starts(text.as_deref().unwrap_or(case.text))
        });
        out.push_str(&starts[s.line - 1].to_string());
        for l in &s.labels {
            out.push_str(&format!(" {l}:"));
        }
        out.push_str(&format!(" {}", s.mnemonic));
        for o in &s.operands {
            out.push_str(&format!("|{o}"));
            if o.starts_with('"') || matches!(s.mnemonic.as_str(), ".string" | ".ascii") {
                continue;
            }
            let (tokens, unread) = read_tokens(o);
            for t in tokens {
                match t {
                    Token::Number(v) => out.push_str(&format!(" ={v}")),
                    Token::Name(n) => out.push_str(&format!(" ={n}")),
                    Token::Op(c) => out.push_str(&format!(" ={c}")),
                    Token::Cmp(c) => out.push_str(&format!(" ={c}")),
                }
            }
            if let Some((at, _)) = unread {
                out.push_str(&format!(" !{}", &o[at..]));
            }
        }
        out.push('\n');
    }
    out
}

/// Where each line of text begins, in trytes.
fn line_starts(text: &str) -> Vec<usize> {
    let mut starts = vec![0];
    let mut at = 0;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        at += if c as u32 > 9841 { 2 } else { 1 };
        if c == '\n' || c == '\r' && chars.peek() != Some(&'\n') {
            starts.push(at);
        }
    }
    starts
}

#[track_caller]
fn same(name: Option<&str>, text: &str) -> Ran {
    let case = Case { name, text };
    let (ran, want) = (run(&case), expected(&case));
    if ran.result != want {
        let line = ran.result.lines().zip(want.lines()).position(|(a, b)| a != b);
        let at = line.unwrap_or_else(|| ran.result.lines().count().min(want.lines().count()));
        panic!(
            "{}: line {at} of the result is\n  {:?}\nand should be\n  {:?}\n{}",
            name.unwrap_or("(no file)"),
            ran.result.lines().nth(at),
            want.lines().nth(at),
            if text.len() < 2000 { text } else { "" },
        );
    }
    ran
}

/// Runs f on each case, some at a time.
fn each<T: Sync>(cases: &[T], f: impl Fn(&T) + Sync) {
    program();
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

#[test]
fn the_crates_own_tests() {
    let output = detrytus_tryst::compile_tests(&root().join("tryst/asm/lib.tst"))
        .unwrap_or_else(|e| panic!("does not compile: {e}"));
    let image = detrytus_asm::assemble(&output.assembly, Some("main.s")).unwrap();
    let mut machine = Machine::with_harts(400, 1, 1);
    for (addr, tryte) in image.trytes {
        machine.bus.poke(addr, tryte);
    }
    let ran = machine.run(100_000_000);
    let text = machine.bus.console.text();
    assert!(matches!(ran, Outcome::Exit { code: 0, .. }), "{ran:?}\n{text}");
    assert!(text.contains("... ok"), "no test ran");
}

#[test]
fn the_golden_cases() {
    let file = std::fs::read_to_string(root().join("rust/cli/tests/golden/asm.toml")).unwrap();
    let cases: toml::Table = file.parse().unwrap();
    let cases: Vec<&str> = cases["case"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c.get("stdin").and_then(|s| s.as_str()))
        .collect();
    assert!(cases.len() >= 83, "{}", cases.len());
    each(&cases, |text| {
        same(None, text);
    });
}

#[test]
fn every_file_of_the_repository() {
    let list = std::process::Command::new("git")
        .args(["ls-files", "-z", "*.s"])
        .current_dir(root())
        .output()
        .unwrap();
    let list = String::from_utf8(list.stdout).unwrap();
    let files: Vec<&str> = list.split_terminator('\0').collect();
    assert!(files.len() >= 38, "{}", files.len());
    each(&files, |f| {
        let path = root().join(f);
        same(path.to_str(), &std::fs::read_to_string(&path).unwrap());
    });
}

/// Sources whose reading is easy to get wrong, each on its own.
const TRICKY: &[&str] = &[
    // Lines, blanks and comments.
    "",
    "\n\n",
    "a\r\nb\rc\n\rd\r\r\ne",
    "\tadd\u{b}a0 ,\u{c}a1\t, a2 \t# c\n  ; c\n",
    "ADDÄ a0, B\nÀb: Li A0, X\n",
    ".word 1 # ⚒ ♼ x\n.word 2 # -1, 13 is ♿\n.word 3\n",
    "x⚒y a⚒, ⚒ ,b⚒\n",
    "\u{a0}add a0\n.word\u{2028}1\n",
    // Quotes: a backslash before the closing one keeps it open.
    ".string \"a#b;c, d\" ; e\n.ascii \"\\\"#\", 1b, x # y\n",
    ".byte '\\\\', '#' # c\n.word ',', '\"', '#', ';'\n",
    "a\"b, c#d, e\"f # g\n",
    // The second trytes of these are the numbers of " # , ' and \.
    ".string \"⚔#\", ⚕ # c\n.word ⚞ x, ⚙, y # c\n.string \"⛎\" # c\n",
    ".word 'a, b\n.word \"a, b\n",
    // Operands.
    "x a, , b\nx ,\nx , ,\nx a,\nx a,  # c\nx (a, b), c\nx a), b, c\nx ((a), b), (c\n",
    "lw a0, 4 ( sp ) \n",
    // Labels.
    "x: y : z:w a\n1:2: 3 :\n: a\nx:: b\n$x: c\nx$.1: d\n1x: e\n.L1.0: f\n",
    "x:# c\nx:;\n  x:  \n",
    // Tokens.
    ".word 1+2-3*4/5%(6), 1 == 2, 1!=2, 1<2, 1 <= 2, 1>2, 1>=2, 1=2, 1!2, <=>\n",
    ".word 0x1F, 0xg, 0t+-0, 0t, 0t2, 'a', '\\n', '\\q', '\\⚒', '⚒', '', 'ab', '\n",
    ".word 423644304721, 423644304722, -423644304722, 3812798742494\n",
    ".word 29074868501520029845195084, 29074868501520029845195085, x\n",
    ".word 0x180cd7c79aad1080fa894c, 1 + 0x180cd7c79aad1080fa894d, 1 2 @ 3, x  @\n",
    "1: .word 1b @ 1b, 1b + 0t+00000000000000000000000000000000000000000000000000000000 1b\n",
    // Local labels, in every place a reference can and cannot be.
    "1: j 1b\n1: j 1f\n1: j 1b\n1: j 1f\n1:\n",
    "1: 1: .word 1b, 1f\n1:\n",
    "01: 1: .word 01b, 1b\n 0: .word 0b, 0b+1, (0b), -0b\n",
    "1: .word 1b-1b+1, 0x1b, x1b, x.1b, x$1b, 1bx, 1b.x, 1b$, '1', 1 1b, 1B\n",
    "1: 0: .word 0t+1b, 0t+0b, 0t+00+0b, 0t01b, 0t0b, 0t-00b\n00:\n",
    "1: .word 'a'1b, 'a' 1b, 1b'a', '1b', '\\1b', ' 1b'\n",
    // And of this one A's.
    "1: .word $ 1b, @1b$ 1b, ⚳1b ⚙1b, 1b ⚒\n",
    // And of this one 1's.
    ".word @⚣b\n",
    "1: .word 1b+1, 1f+1\n1:\n1:\n",
    "1: lw a0, 1b(sp)\n fence 1b\n .section 1b\n csrr a0, 1b\n .float 1b, 1.1b\n",
    "1: .string 1b, \"1b\"\n .ascii 2b\n .assert 1b, \"2b\"\n",
    "1: .word .L1.0, 1b\n",
    ".word 99999999999999999999999999999999b\n",
    ".word 99999999999999999999999999999999, 1f\n1:\n",
    // One that leads nowhere: the first of them in reading order.
    ".word 2b\n",
    ".word 2f\n",
    "2:\n .word 2f\n",
    " .word 3f, 2b\n",
    " .word 2b, 3f\n",
    " nop\n .word 1, 3f\n .word 2b\n",
    "1: .word 1f\n .word 1f\n 1:\n .word x, 1f\n .word 1f\n",
    " .word $ 3f, 2b\n",
    " .word 007f\n",
    "⚒ '⚒' 7b # c\n",
    // Includes that are none.
    ".include\n",
    ".include x\n",
    "nop\n x: .INCLUDE \"\"\n",
    ".include \"a\", \"b\"\n",
    ".include \"a\" \"b\"\n",
    ".include \"a\"b\n",
    ".include \"⚔\n",
    ".include \"a⚔b/⚡c\"\n",
    ".include \"nowhere/../x⚒.s\", # c\n",
    ".include \"/nowhere/./x.s\"\n",
    ".include \"⚡b/../nope.s\"\n",
    ".include \"nowhere/../../../x.s\"\n",
    " .word 1b\n .include x\n",
];

#[test]
fn sources_easy_to_get_wrong() {
    each(TRICKY, |text| {
        same(None, text);
    });
}

/// Sources of random pieces, the same ones every time.
#[test]
fn random_sources() {
    const PIECES: &[&str] = &[
        "0",
        "1",
        "2",
        "1b",
        "1f",
        "0b",
        "2f",
        "1:",
        "0:",
        "2:",
        "x:",
        "x",
        ".",
        "$",
        "'",
        "\"",
        "\\",
        "#",
        ";",
        ",",
        ",",
        "(",
        ")",
        " ",
        " ",
        "\t",
        "\n",
        "\n",
        "\r",
        "\r\n",
        "0t",
        "0x",
        "+",
        "-",
        "*",
        "<",
        "=",
        "!",
        "/",
        "a",
        "b",
        "f",
        "B",
        "⚒",
        "♼",
        "⚔",
        "⚕",
        "⚞",
        "⚙",
        "⛎",
        "⚡",
        "⚳",
        "é",
        "\u{a0}",
        ".word ",
        ".string ",
        ".ascii ",
        ".include ",
        "ADD ",
        "'a'",
        "'\\n'",
        "@",
        "99999999999999999999999999",
    ];
    let mut seed = 1u64;
    let mut random = |n: usize| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) as usize % n
    };
    let cases: Vec<String> = (0..250)
        .map(|_| {
            let middle: String =
                (0..3 + random(30)).map(|_| PIECES[random(PIECES.len())]).collect();
            // With labels around it, so that most references lead somewhere.
            format!("0:1:2: a\n{middle}\n0:1:2:")
        })
        .collect();
    let read = cases.iter().filter(|c| parse(c, None).is_ok()).count();
    assert!(read > 220, "only {read} are read without an error");
    each(&cases, |text| {
        same(None, text);
    });
}

#[test]
fn long_lines_take_no_square_of_their_length() {
    each(
        &[
            format!(" .word @ {}\n", "1".repeat(3000)),
            format!(" .word 0{}\n", "0".repeat(3000)),
            format!(" x {}\n", ",".repeat(5_000)),
            format!(" .word 1{}\n", ", 1".repeat(3_000)),
        ],
        |text| {
            same(None, text);
        },
    );
}

#[test]
fn includes() {
    let dir = std::env::temp_dir().join(format!("detrytus-tryst-asm-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    let dir = dir.canonicalize().unwrap();
    let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
    write("part.s", "part: .word 1f\n .include \"sub/deep.s\"\n1:\n");
    write("sub/deep.s", "1: .word 1b\n .include \"../sub/./leaf.s\"\n .word 1f");
    write("sub/leaf.s", "");
    write("lost.s", " nop\n\n .word 5f # lost\n");
    write("bad.s", "\n .include x\n");
    write("self.s", " .include \"sub/../self.s\"\n");
    write("ring.s", " .include \"sub/ring.s\"\n");
    write("sub/ring.s", " .include \"../ring.s\"\n");
    for i in 0..40 {
        write(&format!("n{i}.s"), &format!("n{i}: .include \"n{}.s\"\n .word {i}\n", i + 1));
    }
    write("n40.s", " nop");
    let path = |name: &str| dir.join(name).display().to_string();
    let mut cases = Vec::new();
    for (name, text) in [
        (
            "main.s",
            "1: .include \"part.s\"\n .word 1b\n .include \"part.s\"\n .include \"part.s\"\n",
        ),
        ("main.s", " .word 9f\n .include \"lost.s\"\n"),
        ("main.s", " .include \"lost.s\"\n .word 9b\n"),
        ("main.s", " .include \"bad.s\"\n"),
        ("main.s", " .include \"sub/leaf.s\"\n .include \"sub/leaf.s\"\n x:"),
        ("main.s", " .include \"none.s\"\n"),
        ("self.s", " .include \"sub/../self.s\"\n"),
        ("main.s", " .include \"self.s\"\n"),
        ("main.s", " .include \"ring.s\"\n"),
        ("main.s", " .include \"n8.s\"\n"),
        ("main.s", " .include \"n9.s\"\n"),
        ("main.s", " .include \"n10.s\"\n"),
    ] {
        cases.push((Some(path(name)), text.to_string()));
    }
    cases.push((Some(path("main.s")), format!(" .include \"{}\"\n", path("sub/leaf.s"))));
    // From no file, one level more, by whole paths.
    for i in 7..11 {
        cases.push((None, format!(" .include \"{}\"\n", path(&format!("n{i}.s")))));
    }
    // Room kept for a file's statements leaves enough to read another.
    for lines in [11_000, 15_000, 16_000, 20_000, 28_000] {
        let blank = "\n".repeat(lines);
        cases.push((Some(path("main.s")), format!("{blank} .include \"n40.s\"\n")));
    }
    each(&cases, |(name, text)| {
        same(name.as_deref(), text);
    });
    // Both sides of the limit were met.
    let error = |c: &(Option<String>, String)| parse(&c.1, c.0.as_deref()).err();
    let deep = cases.iter().filter_map(error).filter(|e| e.message.contains("deeply")).count();
    assert_eq!(deep, 4);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
#[ignore = "takes its files from TRYST_ASM_FILES"]
fn files_named_by_hand() {
    let files = std::env::var("TRYST_ASM_FILES").expect("TRYST_ASM_FILES names no files");
    let files: Vec<&str> = files.split_whitespace().collect();
    each(&files, |f| {
        let text = std::fs::read_to_string(f).unwrap_or_else(|e| panic!("{f}: {e}"));
        let ran = same(Some(f), &text);
        let lines = text.lines().count().max(1) as f64;
        println!(
            "{f}: {lines} lines, {:.1} trytes of heap and {:.0} steps a line",
            ran.heap as f64 / lines,
            ran.steps as f64 / lines
        );
    });
}
