//! The assembler in Tryst (tryst/asm), held to the Rust one.
//!
//! `tryst/asm/bare/main.tst` is compiled once and run on the bare machine
//! for each case. The case's files go in on a disk, laid out as
//! `tryst/asm/bare/disk.tst` says, and the result comes back on it. It
//! must be what `detrytus_asm` makes of the same files, errors too.
//!
//! TRYST_ASM_RANDOM=6000 tries that many random programs, and every wrong
//! instruction instead of one for each error. `files_named_by_hand` takes
//! a list of files from TRYST_ASM_FILES, each assembled by its name, and
//! prints what each cost:
//!
//!     TRYST_ASM_FILES="a.s b.s" cargo test --release -p detrytus-cli \
//!         --test tryst_asm files_named_by_hand -- --ignored --nocapture

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use detrytus_asm::disasm::{disassemble, disassemble_slot};
use detrytus_asm::expr::{Token, read_tokens};
use detrytus_asm::source::{parse, resolve};
use detrytus_core::block::{BLOCK_TRYTES, Disk, MemoryDisk};
use detrytus_core::{Machine, Outcome, compressed, isa};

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

/// What `bare/main.tst` is asked to do, by its number there.
#[derive(Clone, Copy, PartialEq)]
enum Task {
    Both,
    Image,
    Tables,
}

struct Ran {
    statements: String,
    /// The image and its names, or the error, as `image_text` writes them.
    image: String,
    trytes: BTreeMap<i64, i64>,
    heap: i64,
    steps: u64,
}

/// What the Tryst program leaves on the disk: its text, and the trytes
/// after that. `size` is how many trytes an image may have.
fn run_program(case: &Case, task: Task, size: usize) -> (String, Vec<i16>, u64) {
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
    let mut head = vec![task as usize, files.len(), current.len()];
    head.extend(files.iter().flat_map(|(n, t)| [n.len(), t.len()]));
    let mut data = words(&head);
    data.extend(current);
    for (n, t) in &files {
        data.extend(n);
        data.extend(t);
    }
    let steps = 100_000_000 + 6_000 * data.len() as u64 + 500 * size as u64;
    data.resize(data.len().next_multiple_of(BLOCK_TRYTES), 0);
    let more = size.div_ceil(BLOCK_TRYTES) as i64;
    let blocks = (data.len() / BLOCK_TRYTES) as i64;
    // The result says more than the source: names in place of 1b.
    let mut disk = MemoryDisk::new(5 * blocks + more + 4);
    disk.write(0, &data);

    let (image, pages) = program();
    let mut machine = Machine::with_harts(pages + 16 * blocks + more + 30, 1, 1);
    for (&addr, &tryte) in image {
        machine.bus.poke(addr, tryte);
    }
    machine.bus.block.disk = Some(Box::new(disk));
    let steps = match machine.run(steps) {
        Outcome::Exit { code: 0, steps } => steps,
        other => {
            panic!("{other:?}: {}\n{:?}\n{}", machine.bus.console.text(), case.name, case.text)
        }
    };
    let disk = machine.bus.block.disk.as_mut().unwrap();
    let mut out = disk.read(0, disk.blocks());
    let end = out.iter().position(|&t| t == -9841).expect("a -9841 ends the text");
    let rest = out.split_off(end + 1);
    (text(&out[..end]), rest, steps)
}

/// What the Tryst assembler makes of a case, whose image has `size` trytes.
fn run(case: &Case, task: Task, size: usize) -> Ran {
    let (out, data, steps) = run_program(case, task, size);
    // The text of a statement holds no line of its own.
    let (statements, rest) = match out.strip_prefix("=\n") {
        Some(rest) => ("", rest),
        None => out.split_once("\n=\n").unwrap(),
    };
    let (heap, rest) = rest.split_once('\n').unwrap();
    let mut trytes = BTreeMap::new();
    let mut lines = Vec::new();
    let (mut at, mut next) = (0, i64::MIN);
    for line in rest.split_inclusive('\n') {
        let Some((from, len)) = line.strip_prefix("run ").and_then(|r| r.trim().split_once(' '))
        else {
            lines.push(line);
            continue;
        };
        let (from, len): (i64, usize) = (from.parse().unwrap(), len.parse().unwrap());
        assert!(from >= next && len > 0, "runs out of order: {line}");
        next = from + len as i64;
        trytes.extend((from..).zip(data[at..at + len].iter().map(|&t| i64::from(t))));
        at += len;
    }
    // The symbols come by number, and the labels as they were bound.
    lines.sort_by_key(|l| if l.starts_with("symbol ") { *l } else { "z" });
    Ran {
        statements: statements.to_string(),
        image: lines.concat(),
        trytes,
        heap: heap.parse().unwrap(),
        steps,
    }
}

/// The names of an image, or the error, as `run` gives them.
fn image_text(image: &Result<detrytus_asm::Image, detrytus_asm::AsmError>) -> String {
    let image = match image {
        Ok(i) => i,
        Err(e) => return format!("error {e}"),
    };
    let mut lines: Vec<String> =
        image.symbols.iter().map(|(name, v)| format!("symbol {v} {name}\n")).collect();
    lines.sort();
    lines.extend(image.label_order.iter().map(|name| format!("label {name}\n")));
    lines.concat()
}

/// The statements the Rust one reads, written as `bare/main.tst` writes it.
fn statements(case: &Case) -> String {
    let statements = match parse(case.text, case.name) {
        Ok(s) => s,
        Err(_) => return String::new(),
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
    out.trim_end_matches('\n').to_string()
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
fn agree(case: &Case, what: &str, got: &str, want: &str) {
    if got == want {
        return;
    }
    let line = got.lines().zip(want.lines()).position(|(a, b)| a != b);
    let at = line.unwrap_or_else(|| got.lines().count().min(want.lines().count()));
    panic!(
        "{}: line {at} of the {what} is\n  {:?}\nand should be\n  {:?}\n{}",
        case.name.unwrap_or("(no file)"),
        got.lines().nth(at),
        want.lines().nth(at),
        if case.text.len() < 2000 { case.text } else { "" },
    );
}

/// Both assemblers on one source.
#[track_caller]
fn same(name: Option<&str>, text: &str, task: Task) -> Ran {
    let case = Case { name, text };
    let image = detrytus_asm::assemble(text, name);
    let ran = run(&case, task, image.as_ref().map_or(0, |i| i.trytes.len()));
    if task == Task::Both {
        agree(&case, "statements", &ran.statements, &statements(&case));
    }
    agree(&case, "image", &ran.image, &image_text(&image));
    let want = image.map(|i| i.trytes).unwrap_or_default();
    let first = ran.trytes.iter().zip(&want).find(|(a, b)| a != b);
    let count = (ran.trytes.len(), want.len());
    assert!(ran.trytes == want, "trytes {count:?}, first apart {first:?}\n{name:?}\n{text}");
    ran
}

/// Runs f on each case, some at a time.
fn each<T: Sync, R>(cases: &[T], f: impl Fn(&T) -> R + Sync) {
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

/// Instructions, registers, CSRs and tables, each by its name.
#[test]
fn the_tables() {
    let (out, _, _) = run_program(&Case { name: None, text: "" }, Task::Tables, 0);
    let mut want: Vec<String> = Vec::new();
    for op in isa::OPS {
        let letters: String = op
            .syntax
            .split(',')
            .map(|l| match l {
                "pos" => "p",
                "len" => "l",
                other => other,
            })
            .collect();
        let format = format!("{:?}", op.format).replace("FB", "B");
        want.push(format!("op {} {} {format} {letters}", op.name, op.opcode));
    }
    let numbered = ["r", "a", "t", "s"].map(|p| (-20..=20).map(move |i| format!("{p}{i}")));
    let named = ["zero", "fp", "gp", "tp", "ra", "sp"].map(String::from);
    for name in numbered.into_iter().flatten().chain(named) {
        want.extend(isa::reg_number(&name).map(|r| format!("register {name} {r}")));
    }
    want.extend(isa::csrs().iter().map(|(name, n)| format!("csr {name} {n}")));
    want.extend(isa::tables().iter().map(|(name, v)| format!("table {name} {v}")));
    let mut got: Vec<&str> = out.lines().collect();
    got.sort();
    want.sort();
    assert_eq!(got, want);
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
    each(&cases, |text| same(None, text, Task::Both));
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
        same(path.to_str(), &std::fs::read_to_string(&path).unwrap(), Task::Both);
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
    each(TRICKY, |text| same(None, text, Task::Both));
}

/// Values, sections, addresses and checks: each on its own.
const PLACED: &[&str] = &[
    // Further apart than a word holds.
    " .org -3812798742492\nnop\n .org 9000\nnop\n",
    " .org -3812798742492\n .tryte 1\n .org 3\n .tryte 1\n",
    " .org 9000\nnop\n .org -3812798742492\nnop\n",
    // Expressions.
    ".equ a, 7\n.tryte a*-3+1, (a-2)*(a+2), -a/2, a/-2, -a%4, a%-4, --a, -(-a), +a, 7-3-2, 7*5/3*2\n",
    ".equ a, 7\n.tryte a==7, a!=7, a<=7, a>=8, a<8, a>7, (1<2)+(2<1), -(1==1)\n",
    ".tryte 1==2, 2==2, 3==2, 1!=2, 2!=2, 3!=2, 1<=2, 2<=2, 3<=2, 1>=2, 2>=2, 3>=2\n",
    ".tryte 1<2, 2<2, 3<2, 1>2, 2>2, 3>2\n",
    ".tryte 1/0\n",
    ".tryte 1%(2-2)\n",
    ".tryte 1<2<3\n",
    ".tryte 1==1==1\n",
    ".tryte (1\n",
    ".tryte (1 2)\n",
    ".tryte 1 2\n",
    ".tryte 1)\n",
    ".tryte )\n",
    ".tryte *1\n",
    ".tryte 1+\n",
    ".tryte ()\n",
    ".tryte <=1\n",
    ".tryte 1 + == 2\n",
    ".tryte x\n",
    ".tryte x + 1/0\n",
    ".tryte 1/0 + x\n",
    ".tryte x @\n",
    ".tryte 1/0 @ x\n",
    ".tryte 1 + '\\q'\n",
    ".tryte 1 + '\\⚒' 2\n",
    ".tryte '\\\n",
    ".tryte '\\qz'\n",
    ".tryte '\\⚒z\n",
    ".tryte 1 + 0t+0-+0-+0-+0-+0-+0-+0-+0-+0-+0-+0-+0-+0-+0-+0-+0-+0-+0-+0-+0-+0-+0-+0-+0-+0-+0-+0-+0- 3\n",
    ".tryte 1 + 0xffffffffffffffffffffffffffff + 3\n",
    ".tryte 1 + 99999999999999999999999999999999 + 3\n",
    ".tryte \"a\"\n",
    ".tryte 1 \"a\"\n",
    ".tryte defined(x)\n",
    ".tryte defined\n",
    ".tryte 1,,2\n",
    ".tryte 'a', '⚒', '⚔'\n",
    ".word 29074868501520029845195084 + 1\n",
    ".word -29074868501520029845195084 - 1\n",
    ".word 29074868501520029845195084 * 2\n",
    ".word 29074868501520029845195084 - 29074868501520029845195083\n",
    ".word 29074868501520029845195084 == -29074868501520029845195084\n",
    ".word 3812798742494, -3812798742494, 7625597484987, 29074868501520029845195084\n",
    ".tryte 9841, -9841, 9842\n",
    ".tryte 1, -9842\n",
    ".tryte 5, 9842, x\n",
    // '.' is the statement's address for each operand.
    ".tryte 1\n.word ., . - 1, .\n.tryte ., .\n",
    ".equ here, .\n",
    ".word .x, .1\n",
    // Names.
    ".equ a, 1\n.equ a, 2\n",
    ".equ a, b\n.equ b, 1\n",
    ".equ b, 1\n.set a, b + 1\n.tryte a\n",
    "a:\n.equ a, 1\n",
    "a: nop\na: nop\n",
    "a: a: nop\n",
    ".equ 5 x, 3\n.equ \"q\", 4\n.equ , 5\n.equ 5 x, 6\n",
    ".equ a\n",
    ".equ a, 1, 2\n",
    ".equ a, 1 1\n",
    ".equ ⚔x⚒, 1\n.tryte ⚔x⚒\n.equ ⚔x⚒, 1\n",
    ".global\n",
    ".global a, 1+, \"\n.part\n",
    ".part x\n",
    // Trytes and words, and what they are aligned to.
    ".tryte\n.word\n.words 0\n.zero 0\na: .string \"\"\nb: .ascii \"\"\nc:\n",
    "a: .tryte 1\nb: .word 2\nc: .tryte 3, 4\nd: .words 2\ne: .zero 5\nf: .string \"xy\"\ng: .ascii \"z\"\nh:\n",
    ".tryte 1\na:\nb:\n.word 1\nc: .part\n.tryte 1\n",
    ".tryte 1\na:\n.align 2\nb: .tryte 1\n",
    ".zero 5\n.zero -3\na: .tryte 7\n",
    ".tryte 1, 2, 3\n.zero -3\n.tryte 7\n",
    ".zero 7625597484988\n",
    ".zero -7625597484988\n",
    ".tryte 1, 2\n.zero 3812798742493\n",
    ".zero -3812798742493\na:\n.zero 5\n",
    ".words -1\n",
    ".words 3812798742494\n",
    ".words 2000000000000\n",
    ".zero\n",
    ".zero 1, 2\n",
    ".zero x\n",
    ".words x\n",
    ".zero .\n",
    // Text.
    ".string \"a\\n\\t\\0\\\\\\'\\\"b\", 1\n",
    ".string \"a\\n\\t\\0\\\\\\'\\\"b\"\n.ascii \"é⚒♼\"\n",
    ".string \"a⚔\"\n",
    ".string \"a\\qb⚔\"\n",
    ".string \"a\\⚒b\"\n",
    ".string \"a\\⚔b\"\n",
    ".string a\n",
    ".string \"\n",
    ".string \"a\n",
    ".string \"a\" b\n",
    ".string\n",
    ".ascii \"⚔\n",
    ".string \"a\\\"\n",
    ".string \"\\\"\n",
    // Addresses.
    ".org 9\na: .word 1\n.org 0\nb: .word 2\n.org -9\nc: .word 3\n.org 3\n.tryte 1\n",
    ".org 4\n",
    ".org x\n",
    ".org\n",
    ".org 3812798742495\n",
    ".org 3812798742492\n.word 1\n",
    ".org 3812798742492\n.word 1\n.tryte 1\n",
    ".org 3812798742492\n.word 1\n.word 1\n",
    ".org 3812798742492\n.tryte 1, 2, 3, 4\n",
    ".org -3812798742492\n.word 1\n.zero -5\n",
    ".org -3812798742495\n",
    ".tryte 1\n.align 0\na: .align 1\nb: .align 3\nc: .align 3\nd: .tryte 1\n",
    ".align 27\na:\n.org 3\n.align 27\n",
    ".align 26\na:\n",
    ".align 28\n",
    ".align -1\n",
    ".align x\n",
    ".align\n",
    ".tryte 1\n.balign 1\na: .balign 5\nb: .balign 5\nc: .balign 7\nd:\n.org -30\n.balign 7\ne:\n.balign 9\nf:\n",
    ".balign 0\n",
    ".balign -3\n",
    ".balign 29074868501520029845195084\n",
    ".tryte 1\n.balign 29074868501520029845195084\n",
    ".balign\n",
    // Writing where something is.
    ".word 1\n.org 0\n.word 2\n",
    ".word 1\n.org 3\n.word 1\n.org -3\n.word 1\n.tryte 1, 2\n",
    ".org 9\n.tryte 9\n.org 0\n.zero 9\n.tryte 1\n.tryte 2\n",
    ".org 9\n.tryte 9\n.org 0\n.zero 9\n.tryte 1, 2, 3\n",
    ".word 0\n.org 0\n.tryte 1, 9842\n",
    ".tryte 1\n.org 3\n.tryte 2\n.org 6\n.tryte 3\n.org 3\n.tryte 4\n",
    // Sections.
    ".section data, 90\na: .word 1\n.section text\nb: .word 2\n.section data\nc: .word 3\n.section text\nd:\n",
    ".section data, 90, 900\na: .word a\nb: la a0, a\n.tryte ., 7\n.words 1\n.zero 2\n.string \"x\"\n",
    ".section data, 90, 900\n.word 1\n.section more, 93, 9\n.word 1\n",
    ".section data, 90, 900\n.word 1\n.section more, 87, 9\n.word 1, 2\n",
    ".section data, 0\n.word 1\n.section text\n.word 1\n",
    ".section data, 90\n.section data\n.section data, 90\n",
    ".section data, 90\n.section text\n.section data, 90\n",
    ".section data, 3812798742495, 0\n",
    ".section data, 90\n.word 1\n.section more, 93\n.word 2\n.section data\n.word 3\n",
    ".section text, 90\n",
    ".section text\n.word 1\n.section text\n.word 2\n",
    ".section data\n",
    ".section 1 + 2\n",
    ".section 1 + 2, 9\n.word 1\n.section text\n.section 1 + 2\n.word 2\n",
    ".section , 9\n.word 1\n",
    ".section ,\n",
    ".section data, 90, 900, 9\n",
    ".section data, 91\n",
    ".section data, 90, 901\n",
    ".section data, 91, 901\n",
    ".section data, 91, 900\n",
    ".section data, x\n",
    ".section data, 90, x\n",
    ".section data, 3812798742495\n",
    ".section data, 0, 3812798742495\n",
    ".section data, 3812798742492, 0\n.word 1, 2\n",
    ".section data, 3812798742492, 0\n.word 1\n",
    ".section data, 90\na:\n.section text\nb:\nc:\n.section data\nd:\n",
    "a:\n.section data, 90\n.word 1\na:\n.section text\n",
    // Checks, and which comes first when something is wrong.
    ".assert 1, \"no\"\n.assert a == 0, \"⚒\"\na: .assert 0, \"yes ⚔\\n.\"\n",
    ".assert defined(a), \"no a\"\n",
    ".assert defined(a) + defined(b), \"no\"\n.equ a, 1\n",
    ".assert defined(a), \"no a\"\na:\n",
    ".assert defined(1), \"no\"\n",
    ".assert defined(a, \"no\"\n",
    ".assert defined(, \"no\"\n",
    ".assert defined(a b), \"no\"\n",
    ".assert defined, \"no\"\n",
    ".assert defined + 1, \"no\"\n.equ defined, 1\n",
    ".assert defined(defined(a)), \"no\"\n",
    ".assert 2, \"no\"\n.assert -1, \"no\"\n",
    ".assert 1\n",
    ".assert 1, 2\n",
    ".assert x, 2\n",
    ".assert x, \"no\"\n",
    ".assert ., \"no\"\n",
    ".assert 1, \"\\q\"\n",
    ".assert defined(a), \"no a\"\n.org x\n",
    ".assert x, \"no x\"\n.assert 1\n.assert 0, \"no\"\n.org x\n",
    ".org x\n.assert 0, \"no\"\n",
    ".assert defined(a), \"no a\"\n.equ a, 1\n.org x\n",
    ".assert 0, \"no\"\na:\na: nop\n",
    ".assert 0, \"no\"\nnop\na:\na:\n",
    ".assert 0, \"no\"\nli a0, 1/0\n",
    ".assert 0, \"no\"\nadd a0, 1\n",
    "add a0, 1\n.assert 0, \"no\"\n",
    ".word x\n.org y\n",
    // Operands of instructions.
    " br3 a0, .+60000, .+90000\n",
    " wrs.aq a0, a1\n",
    " tex a0, a1, 3, 0\n",
    " tex a0, a1, -1, 3\n",
    " tex a0, a1, 28, -1\n",
    " tex a0, a1, 20, 8\n",
    " lw a0, 4 @ 1(r-1)\n",
    " lw a0, 4( r-1 )\n lw a0, ( r-1\t)\n",
    " lw a0, 4(a0⚛\n",
    " lw a0, ⚚a0)\n",
    " lw a0, 4⚚(a0)\n",
    " li a0, 1/0, 3\n",
    // The two words of these are what the tokens of (a0) would be.
    " lw a0, 2760466289565299 a0)\n",
    " lw a0, 1792015408972307)\n",
    // What is not there.
    ".byte 1\n",
    ".TRYTE 1\n.Org 9\n.WORD 2\n",
    ".\n",
    "foo a0\n",
    "foo.bar a0\n",
    ".foo.bar\n",
    "⚔x⚒.y\n",
    "add.⚔ a0, a1, a2\n",
];

#[test]
fn values_and_places() {
    each(PLACED, |text| same(None, text, Task::Both));
    let deep = |n: usize| {
        let (open, close) = ("(".repeat(n), ")".repeat(n));
        [
            format!(".tryte {open}1{close}\n"),
            format!(".tryte {}1\n", "-".repeat(n)),
            format!(".tryte {}1{}\n", "-(".repeat(n / 2), ")".repeat(n / 2)),
            format!(".tryte {}1\n", "(1)*-1+".repeat(n.min(150))),
            format!(".tryte (1) + {open}1{close}, 1/0\n"),
        ]
    };
    let cases: Vec<String> = [98, 99, 100, 101, 102, 2000].into_iter().flat_map(deep).collect();
    assert_eq!(cases.iter().filter(|c| detrytus_asm::assemble(c, None).is_ok()).count(), 16);
    each(&cases, |text| same(None, text, Task::Both));
}

/// How many random programs to try, when more is asked for than each run
/// of the tests has time for.
fn by_hand() -> Option<usize> {
    std::env::var("TRYST_ASM_RANDOM").ok().map(|n| n.parse().unwrap())
}

/// The pseudo-instructions, with the letters of their operands.
const PSEUDOS: &[(&str, &str)] = &[
    ("nop", ""),
    ("mv", "d,s"),
    ("neg", "d,s"),
    ("not", "d,s"),
    ("sgn", "d,s"),
    ("j", "L"),
    ("call", "L"),
    ("ret", ""),
    ("csrr", "d,c"),
    ("csrw", "c,s"),
    ("tabs", "d,s"),
    ("li", "d,v"),
    ("la", "d,v"),
    ("tmap", "d,s,x"),
    ("tmin", "d,s,t"),
    ("tmax", "d,s,t"),
    ("tmul", "d,s,t"),
    ("tsum", "d,s,t"),
    ("tcons", "d,s,t"),
    ("tany", "d,s,t"),
    ("beqz", "s,L"),
    ("bnez", "s,L"),
    ("bltz", "s,L"),
    ("bgtz", "s,L"),
    ("blez", "s,L"),
    ("bgez", "s,L"),
    ("beq", "s,t,L"),
    ("bne", "s,t,L"),
    ("bgt", "s,t,L"),
    ("blt", "s,t,L"),
    ("bge", "s,t,L"),
    ("ble", "s,t,L"),
];

/// The compressed instructions, in the same way: `o` is an offset from a
/// register the form fixes, `j` a register that a jump goes to.
const SLOTS: &[(&str, &str)] = &[
    ("c.nop", ""),
    ("c.mv", "d,s"),
    ("c.add", "d,s"),
    ("c.sub", "d,s"),
    ("c.cmp", "d,s"),
    ("c.mul", "d,s"),
    ("c.min", "d,s"),
    ("c.max", "d,s"),
    ("c.tmin", "d,s"),
    ("c.tmax", "d,s"),
    ("c.lw", "d,m"),
    ("c.sw", "t,m"),
    ("c.lt", "d,m"),
    ("c.st", "t,m"),
    ("c.jr", "j"),
    ("c.jalr", "j"),
    ("c.sys", ""),
    ("c.tret", ""),
    ("c.addi", "d,i"),
    ("c.li", "d,i"),
    ("c.shi", "d,i"),
    ("c.cmpi", "d,i"),
    ("c.lwsp", "d,o"),
    ("c.swsp", "t,o"),
    ("c.beqz", "s,L"),
    ("c.bnez", "s,L"),
    ("c.j", "L"),
    ("c.jal", "L"),
    ("c.beq", "s,t,L"),
    ("c.bne", "s,t,L"),
    ("c.blt", "s,t,L"),
    ("c.ble", "s,t,L"),
    ("c.lip", "d,i"),
    ("c.lagp", "d,i"),
    ("c.lwgp", "d,o"),
    ("c.swgp", "t,o"),
];

/// Every mnemonic, with the letters of its operands.
fn mnemonics() -> Vec<(&'static str, Vec<&'static str>)> {
    let real = isa::OPS.iter().map(|op| (op.name, op.syntax));
    let all = real.chain(PSEUDOS.iter().copied()).chain(SLOTS.iter().copied());
    all.map(|(n, s)| (n, s.split(',').filter(|l| !l.is_empty()).collect())).collect()
}

const REGISTERS: &[&str] =
    &["a0", "a1", "a2", "s0", "t6", "zero", "r0", "r-1", "r13", "r-13", "sp", "RA", "R-5", "Fp"];
const VALUES: &[&str] = &[
    "0",
    "1",
    "-1",
    "4",
    "13",
    "27",
    "3280",
    "9841",
    "9842",
    "-9842",
    "29524",
    "29525",
    "21523360",
    "21523361",
    "-21523361",
    "581130733",
    "581130734",
    "3812798742493",
    "3812798742494",
    "-3812798742494",
    "one",
    "one*-2",
    "far",
    "near",
    "near-.",
    ".",
    "'a'",
    "tmin",
    "fcsr",
    "MTVEC",
    "none",
    "1/0",
];
const TARGETS: &[&str] =
    &["near", "near", ".", ".+3", ".-6", ". + 9840", ". - 9843", ".+2391483", ".-2391486", "far"];

/// Operands of the kind a letter asks for.
fn fitting(letter: &str) -> Vec<String> {
    let own = |t: &[&str]| t.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    match letter {
        "d" | "s" | "t" | "u" | "j" => own(REGISTERS),
        "i" | "v" | "o" => own(VALUES),
        "m" => {
            let mut all =
                own(&["(a0)", " ( Sp )", "4*(1+1)(a1)", "(4)(r-3)", "0t+0-(r-3)", "()(a0)"]);
            all.extend(VALUES.iter().map(|v| format!("{v}(a0)")));
            all
        }
        "a" => own(&["(a1)", "0(a0)", "one-1(r-1)", "1(a0)", "none(a0)"]),
        "L" | "N" | "P" => own(TARGETS),
        "x" => {
            own(&["tmin", "TANY", "tabs", "0", "9841", "9842", "-29524", "29525", "one", "none"])
        }
        "c" => own(&["mtstatus", "FCSR", "tdctl8", "cycle", "0", "9841", "9842", "one", "none"]),
        "pos" => own(&["0", "3", "26", "27", "28", "-1", "one", "none"]),
        "len" => own(&["1", "3", "27", "0", "28", "-1", "one", "none"]),
        other => panic!("an operand {other}"),
    }
}

/// What no letter asks for, or not all.
const ODD: &[&str] = &[
    "",
    "a6",
    "r14",
    "r01",
    "r - 1",
    "r+1",
    "(",
    ")",
    "a0)",
    "(a0",
    "(a0) ",
    "(a0)+1",
    "4(a0)(a1)",
    "4 5(a0)",
    "4@(a0)",
    "4(a0⚔)",
    "⚤(a0⚥",
    "\"a0\"",
    "\"(a0)\"",
    "1 2",
    "near+1",
    "a0",
    "5",
    "99999999999999999999999999999(a0)",
    "29074868501520029845195084",
    "-29074868501520029845195084",
    "@",
    "(a0)(a0)",
    "1(r-1)",
    "1(r - 1)",
    "1((a0))",
    "0x10(a0)",
    "423644304722(a0)",
];

const SUFFIXES: &[&str] = &[
    "",
    ".rup",
    ".rdn",
    ".rtz",
    ".dyn",
    ".aq",
    ".rl",
    ".aqrl",
    ".n",
    ".z",
    ".p",
    ".likely",
    ".unlikely",
    ".",
    ".x",
    ".i",
    ".⚒",
];

/// Each instruction with each operand and suffix it may have, and odd ones
/// for each kind of operand once: a source for each line that is wrong,
/// and one for many that are right.
#[test]
fn every_instruction() {
    let start = ".equ one, 1\n.equ far, 100000002\n nop\nnear: nop\n .org 300\n";
    let mut lines = [
        "fence rw, IO",
        "fence r, rwio",
        "fence a, r",
        "fence r",
        "fence , r",
        "fence",
        "fence rrr, ooi",
        "fence r w, r",
        "wrs (a0)",
        "wrs a0",
        "wrs a0, a1",
    ]
    .map(String::from)
    .to_vec();
    let mut tried = std::collections::HashSet::new();
    for (name, letters) in mnemonics() {
        let real = isa::by_name(name).map(|op| op.format);
        let letters: Vec<_> = letters.into_iter().filter(|l| *l != "F").collect();
        let right: Vec<String> = letters
            .iter()
            .enumerate()
            .map(|(k, l)| fitting(l)[if matches!(*l, "s" | "t" | "u") { k } else { 0 }].clone())
            .collect();
        for suffix in SUFFIXES {
            lines.push(format!("{name}{suffix} {}", right.join(", ")));
        }
        lines.push(format!("{} {}", name.to_uppercase(), right.join(", ")));
        lines.push(format!("{name} {}", [&right[..], &["a0".to_string()]].concat().join(", ")));
        if !right.is_empty() {
            lines.push(format!("{name} {}", right[1..].join(", ")));
        }
        for (k, letter) in letters.iter().enumerate() {
            let odd =
                if tried.insert((*letter, real.map(|f| format!("{f:?}")))) { ODD } else { &[] };
            for other in fitting(letter).into_iter().chain(odd.iter().map(|s| s.to_string())) {
                let mut with = right.clone();
                with[k] = other;
                lines.push(format!("{name} {}", with.join(", ")));
            }
        }
    }
    // Of the lines with the same error but for its names and numbers one
    // is enough, unless asked for more.
    let most = if by_hand().is_some() { usize::MAX } else { 1 };
    let mut seen: HashMap<String, usize> = HashMap::new();
    let (mut good, mut bad) = (Vec::new(), Vec::new());
    for line in lines {
        // Not every slot reaches near from where a chunk of them ends.
        let away = if line.to_lowercase().starts_with("c.") { " .org 600\n" } else { "" };
        let Err(e) = detrytus_asm::assemble(&format!("{start}{away}{line}\n"), None) else {
            good.push(line);
            continue;
        };
        let word = line.split(' ').next().unwrap();
        let name = if word.starts_with("c.") { word } else { word.split('.').next().unwrap() };
        // The full instruction of one that fits no slot has its registers.
        let kind = if e.message.contains(" does not fit c.") {
            name.to_string()
        } else {
            e.message.replace(name, "").replace(|c: char| c.is_ascii_digit(), "")
        };
        let count = seen.entry(kind).or_default();
        *count += 1;
        // An instruction may not be: a rule of its own, for each register.
        if *count <= most || e.message.starts_with(&format!("{name}: ")) {
            bad.push(line);
        }
    }
    println!("{} good, {} bad", good.len(), bad.len());
    assert!(good.len() > 2000 && bad.len() > 150, "{} good, {} bad", good.len(), bad.len());
    let mut cases: Vec<String> =
        good.chunks(200).map(|c| format!("{start}{}\n", c.join("\n"))).collect();
    cases.extend(good.chunks(100).map(|c| format!("{start}.compress\n{}\n", c.join("\n"))));
    for c in &cases {
        assert_eq!(detrytus_asm::assemble(c, None).err().map(|e| e.message), None);
    }
    cases.extend(bad.into_iter().map(|l| format!("{start}{l}\n")));
    each(&cases, |text| same(None, text, Task::Image));
}

/// Every slot there is, by its mnemonic, and the full instruction it
/// stands for under .compress: all of them by hand.
#[test]
fn every_slot() {
    let step = if by_hand().is_some() { 1 } else { 61 };
    let half = 3i64.pow(11) / 2;
    let slots: Vec<(i64, i64)> = (-half..=half)
        .step_by(step)
        .filter_map(|slot| compressed::expand(slot).map(|word| (slot, word)))
        .collect();
    assert!(slots.len() > 100_000 / step, "{}", slots.len());
    let of = |write: &(dyn Fn(i64, i64, Option<i64>) -> String + Sync), first: &str| {
        let lines = slots.iter().enumerate().map(|(k, &(slot, word))| {
            // Two to a word, so this is where each will be.
            write(slot, word, Some(k as i64 / 2 * 3)) + "\n"
        });
        first.to_string() + &lines.collect::<String>()
    };
    let cases = [
        of(&|slot, _, pc| disassemble_slot(slot, pc), ""),
        of(&|_, w, pc| disassemble(w, pc), ".compress\n"),
    ];
    each(&cases, |text| {
        let ran = same(None, text, Task::Image);
        assert_eq!(ran.trytes.len(), slots.len().div_ceil(2) * 3);
    });
}

/// Under .compress, each instruction that has a slot with values about
/// the last that fit, and registers that fit and do not.
#[test]
fn the_edges_of_slots() {
    let mut lines = Vec::new();
    let near = [0, 1, 3, 4, 121, 122, 363, 364, 366, 19683];
    let far = [121 * 19683, 122 * 19683, 121 * 19683 + 1];
    let both: Vec<i64> = near.iter().chain(&far).flat_map(|v| [*v, -v]).collect();
    let registers = ["zero", "a0", "sp", "gp", "ra"];
    for v in &both {
        for a in registers {
            for name in ["addi", "shi", "cmpi"] {
                lines.extend(registers.map(|b| format!("{name} {a}, {b}, {v}")));
            }
            for name in ["lw", "sw", "lt", "st", "jalr"] {
                lines.extend(registers.map(|b| format!("{name} {a}, {v}({b})")));
            }
        }
    }
    for a in registers {
        for b in registers {
            for c in ["zero", "ra"] {
                for name in
                    ["add", "sub", "mul", "div", "cmp", "min", "max", "sh", "tmin", "tmax", "tmul"]
                {
                    lines.push(format!("{name} {a}, {b}, {c}"));
                }
                lines.push(format!("tlut {a}, {b}, {c}, 5792"));
                lines.push(format!("sel {a}, {b}, {c}, a1"));
            }
            for off in [0, 1, 4, 5, 121, 122] {
                for off in [off, -off] {
                    for cond in ["eq", "ne", "gt", "lt", "ge", "le", "eq.likely"] {
                        lines.push(format!("b{cond} {a}, {b}, .{:+}", 3 * off));
                    }
                }
            }
        }
        for off in [0, 1, 3280, 3281] {
            lines.extend([off, -off].map(|off| format!("jal {a}, .{:+}", 3 * off)));
        }
    }
    lines.extend(
        ["sys", "tret", "brk", "wfi", "ret", "neg a0, a0", "tabs a0, a0"].map(String::from),
    );
    // Beside one that fits; and by hand, beside each other too.
    let some = if by_hand().is_some() { &["nop\n", ""][..] } else { &["nop\n"] };
    let mut cases = Vec::new();
    for first in some {
        for lines in lines.chunks(700) {
            let lines: String = lines.iter().map(|l| format!("{first}{l}\n")).collect();
            cases.push(format!(".compress\n{lines}"));
        }
    }
    each(&cases, |text| {
        assert!(!same(None, text, Task::Image).trytes.is_empty());
    });
}

/// Which instructions share a word.
const PAIRED: &[&str] = &[
    // By hand.
    "c.nop\nc.nop\nc.nop\n",
    "c.nop\nx: c.nop\n .word x\n",
    "c.nop\nx:\nc.nop\nc.nop\n",
    "c.nop\n\n# nothing\nc.nop\n",
    "c.nop\n .equ x, 1\nc.nop\n",
    "c.nop\n .assert 1, \"no\"\nc.nop\n",
    "c.nop\n .tryte\nc.nop\n",
    "c.nop\n .word 7\nc.nop\n .tryte 1, 2\nc.nop\nc.sys\n",
    "c.nop\nnop\nc.nop\nc.nop\n",
    ".section a, 90, 900\nc.nop\n.section text\nc.nop\n.section a\nc.nop\n",
    // What is wrong with one, and which of two is said to be.
    "c.nop\nc.lwsp a0, 1\n",
    "c.lwsp a0, 1\nc.lwsp a0, 2\n",
    "c.j x\nc.j y\n",
    "c.nop 1\n",
    "c.nop\nc.mv a0\n",
    "c.nop.x\n",
    "c.li.aq a0, 1\n",
    "c.zip a0\n",
    "c.\n",
    "C.NOP\nC.Mv a0, A1\n",
    " .org 3812798742492\nc.nop\nc.nop\nc.nop\n",
    " .org 0\nc.nop\n .org 0\nc.nop\nc.nop\n",
    // A second slot counts from its word.
    "c.nop\nc.j .\nc.li a0, .\nc.j .+3\n",
    ".compress\nnop\nj .\nli a0, .\nbeqz a0, .+3\n",
    // Unasked.
    ".compress\nnop\nnop\n.nocompress\nnop\nnop\n",
    ".compress\nnop\n.compress\nnop\n",
    ".compress\n.nocompress\nnop\nnop\n",
    ".compress 1\nnop\n",
    ".nocompress x, y\n",
    ".compress\nnop\nc.nop\nnop\nc.nop\n",
    ".compress\nnop\nli a0, 100000000\nnop\nla a0, 0\nnop\n",
    ".compress\nnop\nli a0, x\nnop\nx:\n",
    ".compress\n .equ x, 7\nnop\nli a0, x\nnop\n",
    ".compress\nnop\n.nothing\nnop\n",
    ".compress\nnop\nnothing\nnop\n",
    ".compress\nnop\n.\nnop\n",
    ".compress\nnop\nmv a0\n",
    ".compress\nnop\nj x\nnop\n",
    ".compress\n .gp x\nnop\nla a0, x\nlw a0, x\nsw a0, x\n lt a0, x\nx: nop\n",
    ".compress\n .gp x-600\nnop\nla a0, x\nlw a0, x\nx: nop\n",
    ".compress\n .gp .\nnop\nla a0, 9\nnop\nlw a0, 9\n",
    ".compress\n .gp 0\nnop\nnop\n .nogp\nnop\nlw a0, 3\n",
    ".compress\n.section a, 900\n.gp 9\nnop\nla a0, 9\n.section text\nnop\nla a0, 9\n.section a\nnop\nla a0, 9\n",
    // The second of these fits until the first does not: a round more.
    ".compress\nbeq a0, a1, 1f\nadd a0, a0, a1\naddi a0, a0, 122\nadd a0, a0, a1\nadd a0, a0, a1\n\
     addi a0, a0, 122\nadd a0, a0, a1\nnop\nnop\n1: nop\n",
    // Each round starts from nothing: what gp holds, the section, and
    // whether the last instruction has room beside it.
    ".compress\nnop\naddi a0, a0, 122\nla a0, 9\n .gp 0\nnop\n",
    ".compress\nnop\naddi a0, a0, 122\n.section b, 900\nnop\n",
    "c.nop\n.compress\nnop\naddi a0, a0, 122\nnop\n",
    // What stands alone is not tried: this fits once it has moved.
    ".compress\ny: addi a1, a1, 122\nadd a0, a0, a1\naddi a1, a1, 122\nadd a0, a0, a1\n\
     addi a0, zero, 132 - (x - y)\nx: nop\n",
    // What is no instruction takes a word of its own.
    " .org 300\n.compress\nnop\n.nothing\nx: .tryte 1\n .align x\n",
    " .org 300\nc.nop\nc.nop.x\nx: .tryte 1\n .align x\n",
    // The names of registers.
    "c.addi t0, 122\n",
    "c.addi t6, 122\n",
    "c.addi a5, 122\n",
    "c.addi s0, 122\n",
    "c.addi s8, 122\n",
    "c.addi tp, 122\n",
    // What is wrong in a later round only.
    ".compress\nnop\naddi a0, a0, 122\nnop\nnop\nx:\n .assert x < 8, \"far\"\n .org x\n .zero 6 - x\n .org 1\n",
];

#[test]
fn what_shares_a_word() {
    each(PAIRED, |text| same(None, text, Task::Both));
}

/// Under .compress, branches near the end of their reach, so that one
/// that does not fit moves others out of it.
#[test]
fn random_rounds() {
    let count = by_hand().unwrap_or(120);
    let mut random = random(count as u64 + 7);
    let mut cases = Vec::new();
    for _ in 0..count {
        let lines = [20, 60, 300][random(3)];
        let labels: Vec<usize> = (0..lines).filter(|_| random(4) == 0).collect();
        let mut text = String::from(".compress\n");
        for i in 0..lines {
            if labels.contains(&i) {
                text.push_str(&format!("x{i}: "));
            }
            let near = |random: &mut dyn FnMut(usize) -> usize, reach: usize| {
                let some: Vec<_> = labels.iter().filter(|l| l.abs_diff(i) <= reach).collect();
                if some.is_empty() { ".".into() } else { format!("x{}", some[random(some.len())]) }
            };
            text.push_str(&match random(12) {
                0..3 => format!("beq a0, a1, {}", near(&mut random, 12)),
                3 => format!("bge a0, a1, {}", near(&mut random, 12)),
                4..6 => format!("bnez a0, {}", near(&mut random, 260)),
                6 => format!("addi a0, a0, {}", [121, 122][random(2)]),
                7 => format!("li a0, {} - {}", near(&mut random, 300), near(&mut random, 300)),
                8 => format!("c.j {}", near(&mut random, 300)),
                9 => ["div a0, a1, a2", ".word 1", ".nocompress\n.compress"][random(3)].into(),
                _ => "add a0, a0, a1".into(),
            });
            text.push('\n');
        }
        cases.push(text);
    }
    let right = cases.iter().filter(|c| detrytus_asm::assemble(c, None).is_ok()).count();
    assert!(right * 10 > count * 8, "only {right} of {count} are right");
    each(&cases, |text| same(None, text, Task::Image));
}

/// What a load or store may name under a .gp, and what it may not.
const NEAR: &[&str] = &[
    "near",
    "near",
    "near + 3",
    "near + 21523360",
    "near + 21523361",
    "near - 21523361",
    ".",
    "x1",
    "x2 - 1",
    "far",
    "4(sp)",
    "(a0)",
    "(near)",
    "4(near)",
    "none",
    "near < 5",
    "1 +",
];

/// Statements under a .gp, each on its own.
const POINTED: &[&str] = &[
    // What it changes, and what it does not.
    "la a0, x\n la gp, x\n la GP, x\n la r-10, x\n la r-9, x\n",
    "lw a0, x\n lt a0, x\n sw a0, x\n st a0, x\n LW A0, x\n La A0, x\n",
    "bld a0, x\n",
    "lwm a0, x, a1\n",
    "li a0, x\n call x\n j x\n .word x\n",
    "la.p a0, x\n",
    ".assert y - x == 9, \"size\"\n la.p a0, x\ny: nop\n",
    "lw.p a0, x\n",
    "la a0\n",
    "la a0, x, x\n",
    "lw a0\n",
    "lw a0, x, x\n",
    // Whether an operand has a base.
    "lw a0, 4(sp)\n lw a0, (r-1)\n lw a0, 4 ( Sp )\n lw a0, 4(r-1)\n sw a0, (x)\n sw a0, (x) \n",
    "lw a0, 4(r - 1)\n",
    "lw a0, (x) + (1)\n lw a0, 3 * (x)\n",
    "lw a0, 4(x)\n",
    "lw a0, @(sp)\n",
    "lw a0, @(x)\n",
    "lw a0, \"(sp)\n",
    "lw a0, \"x\"\n",
    "lw a0, ')'\n lw a0, '('\n",
    "lw a0, )sp)\n",
    "lw a0, (spx\n",
    "lw a0, x)\n",
    "lw a0, ⚒(sp)\n",
    "lw a0, ⚒\n",
    // What is wrong, and in which words.
    "la a0, none\n",
    "la none, none\n",
    "la none, x\n",
    "lw none, x\n",
    "la none, 1 <\n",
    "la a0, x == x == x\n la none, 1\n",
    "la a0, 1 / 0\n",
    "la a0, x + 21523360\n la a0, x - 21523360\n",
    "la a0, x + 21523361\n",
    "sw a0, x - 21523361\n",
    "la none, x + 21523361\n",
    "la a0, defined(x)\n",
    "la a0,\n",
    "la , x\n",
    // Where it is.
    "la a0, .\n lw a0, . + 3\n",
    "1: la a0, 1b\n lw a0, 1f\n1: nop\n",
    // Another section, back again, and its end.
    " .section b, 900\n la a0, x\n lw a0, x(sp)\n .section text\n la a0, x\n",
    " .section b, 900\n lw a0, x\n",
    " .section b, 900\n .gp 900\n la a0, 903\n .section text\n la a0, x\n .section b\n la a0, 903\n",
    " .nogp\n la a0, x\n nop\n",
    " .nogp\n lw a0, x\n",
    " .nogp\n .nogp\n .gp x + 3\n la a0, x\n",
    " .section  b , 900\n .gp 900\n .section b\n la a0, 903\n",
    // An operand too many or too few comes before anything else is wrong.
    " x\n .gp\n",
    " .org 1\n .nogp 1\n .gp\n",
    " .gp 1, 2\n",
    " .gp ,\n la a0, x\n",
    " .gp none\n nop\n",
    " .gp none\n la a0, x\n",
    " .gp none + 1\n lw none, x\n",
    " .gp \"x\"\n la a0, x\n",
    " .gp x @\n la a0, x\n",
    " .gp .\n la a0, x\n la a0, . + 3\n",
    "1: .gp 1b\n1: la a0, 1b\n lw a0, 1b\n",
    "1: .gp 1b 1\n1: la a0, 1b\n",
    "1: .gp 1b + 100000000\n1: la a0, 1b\n",
    " .gp gp\ngp: la a0, gp\n",
    // The difference passes what a value may be.
    " .gp -29074868501520029845195084\n la a0, 1\n",
    " .gp -29074868501520029845195084\n lw a0, 1\n",
    " .gp -29074868501520029845195084\n lw none, 1\n",
    " .gp -29074868501520029845195084\n la a0, 0\n",
];

#[test]
fn the_global_pointer() {
    let mut cases: Vec<String> =
        POINTED.iter().map(|t| format!(" .gp x\n nop\nx: nop\n{t}")).collect();
    // It puts parentheses around both.
    for n in [98, 99, 100, 101] {
        let deep = format!("{}1{}", "(".repeat(n), ")".repeat(n));
        for (e, to) in [("0", &deep[..]), (&deep[..], "0"), (&deep[..], "99999999")] {
            for line in ["la a0,", "lw a0,", "la none,", "lw none,"] {
                cases.push(format!(" .gp {e}\n {line} {to}\n"));
            }
        }
    }
    let (open, close) = ("(".repeat(99), ")".repeat(99));
    let least = "-29074868501520029845195084";
    cases.push(format!(" .gp {open}{least}{close}\n la a0, 1\n"));
    cases.push(format!(" .gp {open}0{close}\n la a0, 3\n lw a0, 3\n"));
    each(&cases, |text| same(None, text, Task::Both));
}

/// A number by its digits, divided. What is left is dropped.
fn divide(digits: &mut [u32], by: u32) {
    let mut left = 0;
    for d in digits {
        let v = left * 10 + *d;
        *d = v / by;
        left = v % by;
    }
}

/// `digits`, a number, times or by 3 as often as `n` says, and by 2.
fn half_scaled(digits: &str, n: i32) -> String {
    let mut digits: Vec<u32> = digits.bytes().map(|b| u32::from(b - b'0')).collect();
    for _ in 0..-n {
        divide(&mut digits, 3);
    }
    for _ in 0..n {
        let mut carry = 0;
        for d in digits.iter_mut().rev() {
            let v = *d * 3 + carry;
            *d = v % 10;
            carry = v / 10;
        }
        assert_eq!(carry, 0);
    }
    divide(&mut digits, 2);
    digits.iter().map(|d| char::from_digit(*d, 10).unwrap()).collect()
}

/// n / 2 x 3^q, with `after` digits past the point, and how many are before
/// it: as many as 3^343 needs.
fn halves(n: usize, q: i32, after: usize) -> (String, usize) {
    let n = n.to_string();
    (half_scaled(&format!("{}{n}{}", "0".repeat(170), "0".repeat(after)), q), 170 + n.len())
}

/// A literal for .float: of any size, or on or beside the middle between
/// two floats.
fn float_literal(random: &mut impl FnMut(usize) -> usize) -> String {
    let sign = pick(random, &["", "", "-", "+"]);
    if random(2) == 0 {
        let mut digits: String =
            (0..random(30)).map(|_| char::from_digit(random(10) as u32, 10).unwrap()).collect();
        if random(4) != 0 {
            digits.insert(random(digits.len() + 1), '.');
        }
        let power = match random(4) {
            0 => String::new(),
            1 => format!("e{}", random(400) as i32 - 200),
            2 => format!("E{:+}", random(20) as i32 - 10),
            _ => format!("e-{}", 170 + random(25)),
        };
        return format!("{sign}{digits}{power}");
    }
    // Significands at both ends of their range, or within it.
    let (least, most) = (1743392201, 5230176601);
    let m = match random(6) {
        0 => least + random(2),
        1 => most - random(2),
        2 => random(least),
        _ => least + random(most - least),
    };
    let q = match random(6) {
        0 => -383 + random(2) as i32,
        1 => 343 - random(2) as i32,
        2 => random(20) as i32 - 10,
        _ => random(727) as i32 - 383,
    };
    let after = if q < 0 { [10, 30, 230, 460][random(4)] } else { 1 };
    let (mut digits, whole) = halves(2 * m + 1 + random(2), q, after);
    match random(4) {
        0 => digits.push('1'),
        1 => digits.push_str("000"),
        // One less in the last place that is not 0.
        2 => {
            let at = digits.rfind(|c| c != '0').unwrap_or(0);
            let less = digits.as_bytes()[at].saturating_sub(1).max(b'0');
            digits.replace_range(at.., &format!("{}9", less as char));
        }
        _ => {}
    }
    if digits.len() >= whole && random(2) == 0 {
        digits.insert(whole, '.');
        return format!("{sign}{digits}");
    }
    format!("{sign}{}e{}", digits.trim_start_matches('0'), whole as i64 - digits.len() as i64)
}

/// Literals of floats, each on its own.
const FLOATS: &[&str] = &[
    "0",
    "-0",
    "0.0e99",
    "1",
    "+1.",
    ".5",
    "-1.25e-3",
    "00012.500",
    "1E5",
    "1e+5",
    "1e-005",
    "inf",
    "+inf",
    "-inf",
    "nan",
    "+nan",
    "-nan",
    "Inf",
    "infinity",
    "NaN",
    ".",
    "-",
    "+",
    "e5",
    ".e5",
    "1e",
    "1e+",
    "1e-",
    "1e--5",
    "1e5.0",
    "1e5e5",
    "1.2.3",
    "--1",
    "+-1",
    "1_0",
    "0x10",
    "1 5",
    "1 .5",
    "x",
    "'1'",
    "\"1\"",
    "⚒",
    "1⚒",
    "1e⚒",
    "⚔",
    "1f",
    "1b",
    "1.1b",
    ", 1",
    // An exponent is an i64, and past the places of the digits it is too.
    "1e5000000000000",
    "-1e5000000000000",
    "1e-5000000000000",
    "1e9223372036854775807",
    "1e9223372036854775808",
    "1e-9223372036854775808",
    "1.5e-9223372036854775808",
    "0.0e-9223372036854775808",
    "1e-9223372036854775809",
    "0e99999999999999999999",
    "1e000000000000000000000000000000000000005",
    // About the ends of the range.
    "1e173",
    "2.3e173",
    "2.4e173",
    "9.9e173",
    "1e300",
    "1e-300",
    "1e1000",
    "1e-1000",
    "1e174",
    "9e174",
    "0.00000001e182",
    "1e-182",
    "1e-183",
    "9e-184",
    "9.2e-184",
    "9.9e-184",
    "1e-184",
    "100000000000000000000000000000e-213",
];

#[test]
fn floats() {
    let count = by_hand().unwrap_or(600);
    let mut random = random(count as u64);
    let mut literals: Vec<String> = (0..count).map(|_| float_literal(&mut random)).collect();
    // The floats at the ends of a significand's and an exponent's range,
    // and half a place from them.
    for m in [0, 1, 1743392200, 1743392201, 5230176600, 5230176601] {
        for q in [-383, -382, 0, 342, 343] {
            for n in [2 * m, 2 * m + 1] {
                let (digits, whole) = halves(n, q, 400);
                literals.push(format!("{}.{}", &digits[..whole], &digits[whole..]));
            }
        }
    }
    let read = |t: &String| detrytus_asm::float_literal(t).is_ok();
    let (good, bad): (Vec<_>, Vec<_>) = literals.into_iter().partition(read);
    assert!(good.len() * 10 > count * 9 && bad.len() * 100 > count / 2, "{} wrong", bad.len());
    let line = |t: &str| format!("1: .float {t}\n1:\n");
    let mut cases: Vec<String> =
        good.chunks(60).map(|c| format!(" .float {}\n", c.join("\n .float 1, "))).collect();
    cases.extend(bad.iter().take(10).map(|t| line(t)));
    let (right, wrong): (Vec<&str>, Vec<&str>) =
        FLOATS.iter().partition(|t| detrytus_asm::float_literal(t).is_ok());
    cases.push(right.iter().map(|t| line(t)).collect());
    cases.extend(wrong.iter().map(|t| line(t)));
    // Every digit counts, however many there are: exactly half way, and
    // just past it.
    for more in ["", "0", "1", "00001"] {
        cases.push(line(&format!("1743392203.5{}{more}", "0".repeat(600))));
    }
    // The first digits put these in the wrong place if they are only 11.
    for near in ["10000000010999999e-179", "10000000071999999e19"] {
        cases.push(line(near));
    }
    each(&cases, |text| same(None, text, Task::Image));
}

/// Whole programs of random statements, most of them right.
#[test]
fn random_programs() {
    let count = by_hand().unwrap_or(120);
    let mut random = random(count as u64);
    let all = mnemonics();
    let small = ["0", "1", "2", "3", "9", "one", "one + 2", "-1", "-3", "near - near + 4", "x1"];
    let mut cases = Vec::new();
    for _ in 0..count {
        let mut text = String::from(
            ".equ one, 1\n.equ far, 100000002\n.section data, 9000, 90000\n.section text\nnear:\n",
        );
        for i in 0..pick(&mut random, &["2", "5", "9", "20"]).parse().unwrap() {
            if pick(&mut random, &["", "", "l"]) == "l" {
                text.push_str(&format!("x{i}: "));
            }
            let line = match pick(&mut random, &["i", "i", "i", "g", "d", "d", "p"]).as_str() {
                "g" => format!(
                    "{} {}, {}",
                    pick(&mut random, &["la", "la", "lw", "lt", "sw", "st"]),
                    pick(&mut random, &["a0", "a0", "t3", "gp", "none"]),
                    pick(&mut random, NEAR),
                ),
                "i" => {
                    let (name, letters) = &all[random(all.len())];
                    let operands: Vec<String> = letters
                        .iter()
                        .filter(|l| **l != "F")
                        .map(|l| {
                            let right = fitting(l);
                            let right: Vec<&str> = right.iter().map(String::as_str).collect();
                            // Those that fit come first.
                            let few = &right[..right.len().min(6)];
                            let odd = pick(
                                &mut random,
                                &["", "", "", "", "", "", "", "", "", "", "", "", "o"],
                            );
                            pick(&mut random, if odd == "o" { ODD } else { few })
                        })
                        .collect();
                    let suffix = if random(8) == 0 { SUFFIXES[random(SUFFIXES.len())] } else { "" };
                    format!("{name}{suffix} {}", operands.join(", "))
                }
                "d" => {
                    let what = pick(
                        &mut random,
                        &[".tryte", ".word", ".zero", ".words", ".string", ".ascii", ".float"],
                    );
                    match what.as_str() {
                        ".string" | ".ascii" => {
                            format!(
                                "{what} {}",
                                pick(&mut random, &["\"\"", "\"a⚒\"", "\"\\n b\"", "\"⚔\""])
                            )
                        }
                        ".float" => format!("{what} {}", float_literal(&mut random)),
                        ".zero" | ".words" => format!("{what} {}", pick(&mut random, &small)),
                        _ => format!(
                            "{what} {}, {}",
                            pick(&mut random, &small),
                            pick(&mut random, VALUES)
                        ),
                    }
                }
                _ => pick(
                    &mut random,
                    &[
                        ".section data",
                        ".section text",
                        ".section data",
                        ".section text",
                        ".section more, 9300",
                        ".org 600",
                        ".org 603",
                        ".org -90",
                        ".align 2",
                        ".balign 7",
                        ".align one",
                        ".assert near == 0, \"moved\"",
                        ".assert defined(x1), \"no x1\"",
                        ".equ two, one + one",
                        ".gp near",
                        ".gp near",
                        ".gp x1 + 9",
                        ".gp far",
                        ".nogp",
                        ".compress",
                        ".compress",
                        ".nocompress",
                        "near:",
                    ],
                ),
            };
            text.push_str(&line);
            text.push('\n');
        }
        cases.push(text);
    }
    let right = cases.iter().filter(|c| detrytus_asm::assemble(c, None).is_ok()).count();
    assert!(right * 10 > count, "only {right} of {count} are right");
    each(&cases, |text| same(None, text, Task::Image));
}

fn pick(random: &mut impl FnMut(usize) -> usize, from: &[&str]) -> String {
    from[random(from.len())].to_string()
}

/// The same numbers every time for a seed, each below what is asked for.
fn random(mut seed: u64) -> impl FnMut(usize) -> usize {
    move |n| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) as usize % n
    }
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
    let mut random = random(1);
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
    each(&cases, |text| same(None, text, Task::Both));
}

/// Twice the lines take about twice the steps.
#[test]
fn many_lines_take_no_square_of_their_number() {
    // Two of these pairs come to the same in a hash that multiplies by 29.
    let pairs =
        |i: usize| (0..11).map(|b| if i >> b & 1 == 0 { "aw" } else { "bZ" }).collect::<String>();
    let shapes: [&(dyn Fn(usize) -> String + Sync); 4] = [
        &|n| "1: lw a0, 1b-1b(r-1)\n".repeat(n),
        &|n| format!("7:\n{}", "1: lw a0, 7b-7b(r-1)\n".repeat(n)),
        &|n| (0..n).map(|i| format!(".equ {}, 1\n", pairs(i))).collect(),
        // Names that differ in one character, of one tryte or of two.
        &|n| (0..n as u32).map(|i| format!(" x{}\n", char::from_u32(9142 + i).unwrap())).collect(),
    ];
    each(&shapes, |shape| {
        let [one, two] = [700, 1400].map(|n| same(None, &shape(n), Task::Image).steps);
        assert!(two * 10 < one * 24, "{one} steps, and {two} for twice as many: {}", shape(1));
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
        |text| same(None, text, Task::Both),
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
        same(name.as_deref(), text, Task::Both);
    });
    // Both sides of the limit were met.
    let error = |c: &(Option<String>, String)| parse(&c.1, c.0.as_deref()).err();
    let deep = cases.iter().filter_map(error).filter(|e| e.message.contains("deeply")).count();
    assert_eq!(deep, 4);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The largest Tryst programs there are here: the assembler, and its tests.
#[test]
#[ignore = "takes long unless optimised"]
fn what_the_compiler_writes() {
    let asm = root().join("tryst/asm");
    let crates = [("asm".to_string(), asm.join("lib.tst"))];
    let options = detrytus_tryst::Options::default();
    let sources = [
        detrytus_tryst::compile_with(&asm.join("bare/main.tst"), &crates, &options),
        detrytus_tryst::compile_tests(&asm.join("lib.tst")),
    ]
    .map(|output| output.unwrap_or_else(|e| panic!("does not compile: {e}")).assembly);
    assert!(sources.iter().all(|s| s.contains(".compress") && s.lines().count() > 10_000));
    each(&sources, |text| {
        let ran = same(None, text, Task::Image);
        // At the first, 280,000 lines, the most the compiler is thought to
        // make of itself, take less than half of what a process has.
        let lines = text.lines().count() as i64;
        assert!(ran.heap <= 100 * lines, "{} trytes of heap for {lines} lines", ran.heap);
        assert!(ran.steps as i64 <= 130_000 * lines, "{} steps for {lines} lines", ran.steps);
    });
}

#[test]
#[ignore = "takes its files from TRYST_ASM_FILES"]
fn files_named_by_hand() {
    let files = std::env::var("TRYST_ASM_FILES").expect("TRYST_ASM_FILES names no files");
    let files: Vec<&str> = files.split_whitespace().collect();
    each(&files, |f| {
        let text = std::fs::read_to_string(f).unwrap_or_else(|e| panic!("{f}: {e}"));
        let ran = same(Some(f), &text, Task::Image);
        let lines = text.lines().count().max(1) as f64;
        println!(
            "{f}: {lines} lines, {:.1} trytes of heap and {:.0} steps a line",
            ran.heap as f64 / lines,
            ran.steps as f64 / lines
        );
    });
}
