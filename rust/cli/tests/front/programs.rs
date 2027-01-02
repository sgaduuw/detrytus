//! Whole programs: what the loader in Tryst (`tryst/compiler/front/load.tst`)
//! reads, in which order, and what it refuses, held to the Rust one.
//!
//! Each program has the library too, which takes the bare machine seconds
//! to read in an unoptimised build. So the tests `cargo test` runs give it
//! a small one, and the others the real one.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use detrytus_core::block::BLOCK_TRYTES;
use detrytus_tryst::load::{LIBRARY, files, is_public, item_name};
use detrytus_tryst::resolve::{LoadedModule, resolve};
use detrytus_tryst::syntax::{FnDef, Item, TraitItem, TypeKind, Variant, VariantKind};

use super::bare::*;
use super::names::{names, places};
use super::random::Random;
use super::{cases, parsed, pieces, program};

/// A program's files in a directory of its own; the root's path and the
/// crates' are in it too. The first file is the root, unless `root` names
/// another or the same in another way.
#[derive(Default, Clone)]
pub struct Case {
    pub files: Vec<(String, String)>,
    pub crates: Vec<(String, String)>,
    pub root: String,
}

impl Case {
    /// A program of `files`, each a name and a text.
    pub fn of(files: &[(&str, &str)], crates: &[(&str, &str)]) -> Case {
        let owned = |l: &[(&str, &str)]| {
            l.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>()
        };
        Case { files: owned(files), crates: owned(crates), root: files[0].0.to_string() }
    }

    /// A case TRYST_CASES kept: none if it is no program, or has a file
    /// outside its directory.
    pub fn kept(case: &str) -> Option<Case> {
        let mut out = Case::default();
        let mut rest = case;
        while let Some((line, after)) = rest.split_once('\n') {
            rest = after;
            let (word, arg) = line.split_once(' ').unwrap_or((line, ""));
            match word {
                "root" => out.root = arg.into(),
                "crate" => {
                    let (name, path) = arg.split_once(' ')?;
                    out.crates.push((name.into(), path.into()));
                }
                "file" => {
                    let (n, path) = arg.split_once(' ')?;
                    let n: usize = n.parse().ok()?;
                    out.files.push((path.into(), rest[..n].into()));
                    rest = &rest[n + 1..];
                }
                "text" => {
                    let n: usize = arg.split_once(' ')?.0.parse().ok()?;
                    out.files.push(("main.tst".into(), rest[..n].into()));
                    out.root = "main.tst".into();
                    rest = &rest[n + 1..];
                }
                _ => {}
            }
        }
        let inside = !out.root.starts_with('/')
            && out.crates.iter().all(|(_, p)| !p.starts_with('/'))
            && out.files.iter().all(|(p, _)| !p.starts_with('/'));
        inside.then_some(out)
    }
}

fn name(item: &Item) -> String {
    item_name(item).map_or(" impl".into(), |(name, line)| format!(" {name} {line}"))
}

/// The library's files in order, each a name and a text.
pub type Library = [(&'static str, String)];

pub fn whole() -> Vec<(&'static str, String)> {
    LIBRARY.iter().map(|&(f, text)| (f, text.to_string())).collect()
}

/// The library with every name a program reaches, and nothing in it. What
/// a program may declare or implement itself is as in the real one: the
/// signature of an `extern fn`, and which of a trait's functions have a
/// body.
fn hollow() -> Vec<(&'static str, String)> {
    let text = |text| parsed(text, 0).unwrap().items.iter().map(|i| declared(i, text)).collect();
    LIBRARY.iter().map(|&(f, t)| (f, text(t))).collect()
}

fn declared(item: &Item, source: &str) -> String {
    let public = if item_name(item).is_some() && is_public(item) { "pub " } else { "" };
    let text = match item {
        Item::Use { path, .. } => format!("use {};", path.join("::")),
        Item::Fn(f) => format!("fn {}() {{}}", f.name),
        Item::Extern(f) => {
            let (_, rest) = source.split_once(&format!("extern fn {}(", f.name)).unwrap();
            format!("extern fn {}({};", f.name, rest.split_once(';').unwrap().0)
        }
        Item::Struct(s) => format!("struct {} {{}}", s.name),
        Item::Const(c) => format!("const {}: Word = 0;", c.name),
        Item::Static(c) => format!("static {}: Word = 0;", c.name),
        Item::Enum(e) => {
            let variant = |v: &Variant| match v.kind {
                VariantKind::Unit => format!("{}, ", v.name),
                _ => format!("{}(Word), ", v.name),
            };
            format!("enum {} {{ {}}}", e.name, e.variants.iter().map(variant).collect::<String>())
        }
        Item::Trait(t) => {
            let one = |i: &TraitItem| match i {
                TraitItem::Fn(f) if f.body.is_some() => format!("fn {}() {{}} ", f.name),
                TraitItem::Fn(f) => format!("fn {}(); ", f.name),
                TraitItem::Type { name, .. } => format!("type {name}; "),
            };
            format!("trait {} {{ {}}}", t.name, t.items.iter().map(one).collect::<String>())
        }
        Item::Impl(i) if i.trait_.is_none() => {
            let ty = match &i.self_ty.kind {
                TypeKind::Path(p) | TypeKind::Generic(p, _) => format!(" {}", p.join("::")),
                _ => "[T] [T]".into(),
            };
            let one =
                |m: &FnDef| format!("{}fn {}() {{}} ", if m.public { "pub " } else { "" }, m.name);
            format!("impl{ty} {{ {}}}", i.methods.iter().map(one).collect::<String>())
        }
        Item::Impl(_) => return String::new(),
        Item::Mod { .. } => unreachable!("the library has no modules"),
    };
    format!("{public}{text}\n")
}

/// One of the same files with next to nothing in them.
fn small() -> Vec<(&'static str, String)> {
    let text = |file: &str| {
        match file {
        "prelude.tst" => {
            "use Option::None;\nuse Option::Some;\npub enum Option { None, Some(Word) }
             pub trait Copy {}\npub trait Clone {}\npub trait Eq {}\npub trait Ord {}
             pub trait Sync {}\npub trait Show {}\nfn print_end() { tail(); Vec::grow(); }\nextern fn tryst_brk(at: Word) -> Word;"
        }
        "library/vec.tst" => {
            "pub struct Vec {}\nfn tail() {}\nimpl Show for Word {}\nimpl Vec { pub fn new() {} fn grow() {} }
             impl[T] [T] { pub fn same() { Vec::grow(); print_end(); } }"
        }
        _ => "",
    }
    };
    LIBRARY.iter().map(|&(f, _)| (f, text(f).to_string())).collect()
}

/// Gives a program another library than the real one. How many nodes it
/// then has.
pub fn put_library(modules: &mut [LoadedModule], library: &Library) -> u32 {
    let own = modules.len() - library.len();
    let mut next_id = modules[own - 1].ast.next_expr_id;
    for (m, (_, text)) in modules[own..].iter_mut().zip(library) {
        m.ast = parsed(text, next_id).unwrap_or_else(|e| panic!("{e:?} in {text}"));
        next_id = m.ast.next_expr_id;
    }
    next_id
}

/// What `bare/programs.tst` should write of a program.
fn expected(root: &Path, crates: &[(String, PathBuf)], library: &Library) -> String {
    match files(root, crates) {
        // After these are the host's own words.
        Err(e) => format!("{e}\n").replace(" (os error 2)", ""),
        Ok(mut modules) => {
            let next_id = put_library(&mut modules, library);
            let mut out = String::new();
            for m in &modules {
                let items: String = m.ast.items.iter().map(name).collect();
                out.push_str(&format!("{} {} {}:{items}\n", m.path.join("::"), m.file, m.mod_line));
            }
            let places = places(&modules);
            let crates = crates.iter().map(|(name, _)| name.clone()).collect();
            let found = match resolve(modules, crates) {
                Ok(p) => names(&p, &places),
                Err(e) => format!("{e}\n"),
            };
            out + &format!("{next_id} nodes\n{found}")
        }
    }
}

#[derive(Debug)]
struct Cost {
    /// To load it, and if it loads to resolve its names.
    steps: Vec<u64>,
    /// The last line of what it gave: the modules of its items, or what is
    /// refused.
    last: String,
}

/// Runs `bare/programs.tst` for some programs, its task being `task`. What
/// it wrote, and what `rust` made of each: of its root's path and its
/// crates'.
pub fn run_all<T>(
    task: usize,
    cases: &[Case],
    library: &Library,
    rust: impl Fn(&Path, &[(String, PathBuf)]) -> T,
) -> Result<(String, Vec<T>), String> {
    // With no link in it, as the disk has none.
    let dir = std::env::temp_dir().canonicalize().unwrap();
    let dir = dir.join(format!("front-{}-{:?}", std::process::id(), std::thread::current().id()));
    let mut entries = vec![("/library/".to_string(), String::new())];
    entries
        .extend(library.iter().map(|(name, text)| (format!("/library/{name}"), text.to_string())));
    let mut want = Vec::new();
    for (i, case) in cases.iter().enumerate() {
        let here = dir.join(i.to_string());
        for (name, text) in &case.files {
            let path = here.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, text).unwrap();
            entries.push((path.display().to_string(), text.clone()));
        }
        // Not joined: what is odd about a path stays.
        let at = |name: &str| format!("{}/{name}", here.display());
        let crates: Vec<(String, PathBuf)> =
            case.crates.iter().map(|(n, p)| (n.clone(), at(p).into())).collect();
        let root = at(&case.root);
        entries[0].1.push_str(&format!("{}\n{root}\n", crates.len()));
        for (name, path) in &crates {
            entries[0].1.push_str(&format!("{name}\n{}\n", path.display()));
        }
        want.push(rust(Path::new(&root), &crates));
    }
    std::fs::remove_dir_all(&dir).unwrap();

    let entries: Vec<_> = entries.iter().map(|(n, t)| (trytes(n), trytes(t))).collect();
    let mut head = vec![task, entries.len(), 1];
    head.extend(entries.iter().flat_map(|(n, t)| [n.len(), t.len()]));
    let mut data = words(&head);
    data.extend(trytes("/"));
    entries.iter().for_each(|(n, t)| data.extend(n.iter().chain(t)));
    let blocks = data.len().div_ceil(BLOCK_TRYTES) as i64;
    let steps = 1_000_000_000 + 100_000_000 * cases.len() as u64 + 20_000 * data.len() as u64;
    let limits = Limits { blocks: 20 * blocks + 20, pages: 100 * blocks + 400, steps };
    let (text, ..) = program().run(data, limits)?;
    Ok((text, want))
}

/// Compares some programs in one run. Gives what each cost, and the most
/// heap one took, or what is wrong.
fn compare(cases: &[Case], library: &Library) -> Result<(Vec<Cost>, u64), String> {
    let (text, want) = run_all(2, cases, library, |root, crates| expected(root, crates, library))?;
    let mut got = text.as_str();
    let mut costs = Vec::new();
    for (case, want) in cases.iter().zip(want) {
        let Some(rest) = got.strip_prefix(want.as_str()).and_then(|r| r.strip_prefix("= ")) else {
            let end = got.find("\n= ").unwrap_or(got.len());
            let got = &got[..end];
            let differ = got.lines().zip(want.lines()).position(|(g, w)| g != w);
            let at = differ.unwrap_or(got.lines().count().min(want.lines().count()));
            let from = |s: &str| s.lines().skip(at).take(3).collect::<Vec<_>>().join("\n");
            let (got, want) = (from(got), from(&want));
            return Err(format!("Tryst has\n{got}\nand Rust\n{want}\nof {:?}", case.files));
        };
        let (steps, rest) = rest.split_once('\n').ok_or("no steps")?;
        let steps = steps.split(' ').map(|n| n.parse().unwrap()).collect();
        costs.push(Cost { steps, last: want.lines().last().unwrap().into() });
        got = rest;
    }
    let heap = got.strip_prefix("heap ").and_then(|h| h.parse().ok()).ok_or("no heap")?;
    Ok((costs, heap))
}

fn check(cases: &[Case], library: &Library) {
    compare(cases, library).unwrap_or_else(|e| panic!("{e}"));
}

/// The root and each crate's, then their modules level by level, then the
/// library: with a module in each that has another's name.
#[test]
fn files_in_order() {
    check(
        &[Case::of(
            &[
                ("main.tst", "mod b;\nuse b::c;\nfn f() {}\nmod library;\nimpl S {}\npub mod a;"),
                ("b.tst", "pub mod c;\nconst K: Word = 1 + 2;"),
                ("library.tst", "mod d;"),
                ("a.tst", "fn fs() {}"),
                ("c.tst", "trait T {}\nenum E { A }\nextern static X: Word;"),
                ("d.tst", "struct S {}"),
                ("fs/lib.tst", "pub mod vec;\nextern fn g();\nstatic Y: Word = 1;"),
                ("fs/vec.tst", "use asm::x;"),
                ("library/vec.tst", "pub fn x() {}\nmod string;"),
                ("library/string.tst", ""),
            ],
            &[("fs", "fs/lib.tst"), ("asm", "library/vec.tst")],
        )],
        &small(),
    );
}

/// What the loader refuses, and programs that come close.
#[test]
fn refused_files() {
    let of = Case::of;
    let mut cases = vec![
        of(&[("main.tst", "\nmod a;")], &[]),
        of(&[("main.tst", "mod a;"), ("a.tst", "\n\nmod b;")], &[]),
        of(&[("main.tst", "mod a;\nmod a;"), ("a.tst", "")], &[]),
        of(&[("main.tst", "mod a;\nmod b;\n\nmod a;\nmod b;")], &[]),
        of(&[("main.tst", "mod prelude;")], &[]),
        of(&[("main.tst", "fn f() {}\nmod main;")], &[]),
        of(&[("main.tst", "mod a;"), ("a.tst", "mod b;"), ("b.tst", "\nmod a;")], &[]),
        of(&[("main.tst", "mod a;\nmod b;\n\nmod b;")], &[]),
        // What is wrong in a file comes before what its `mod`s name, and
        // that in the order they are read.
        of(&[("main.tst", "mod prelude;\nfn")], &[]),
        of(&[("main.tst", "mod a;\nmod b;"), ("a.tst", "mod c;"), ("b.tst", "fn")], &[]),
        of(&[("main.tst", "mod a;\nmod b;"), ("a.tst", "'"), ("b.tst", "fn")], &[]),
    ];
    // Where a file is, as the Rust's paths have it.
    for root in ["main.tst", "/main.tst", ".//./main.tst", "c/../main.tst", "c/.//d.tst"] {
        let files = [("main.tst", "mod a;"), ("c/d.tst", "mod a;")];
        cases.push(Case { root: root.into(), ..of(&files, &[]) });
    }
    cases.push(Case { root: "none.tst".into(), ..of(&[("main.tst", "")], &[]) });
    // Wide characters whose second tryte is a '/'.
    cases.push(of(&[("\u{26a1}/\u{26a1}.tst", "mod a;")], &[]));
    check(&cases, &small());
}

/// Names no crate may have.
#[test]
fn refused_crates() {
    let main = [("main.tst", "fn f() {}"), ("c.tst", "fn")];
    let names = [
        "_",
        "",
        "a b",
        "if x",
        "1",
        "+",
        "a//",
        " a",
        "'",
        "if",
        "from",
        "while ",
        "self",
        "prelude",
        "builtin",
        "Self",
        "tryst",
        "zero",
        "r13",
        "s8",
        "bool",
        "eprintln",
        "panic",
        "Vec",
        "print_end",
        "Option",
        "max",
        // Taken, and then refused for what is in them.
        "None",
        "Zero",
        "r14",
        "S1",
        "a6",
        "assert_ne",
        "heap_start",
        "crate",
        "c",
    ];
    let mut cases: Vec<Case> = names.iter().map(|n| Case::of(&main, &[(n, "c.tst")])).collect();
    let lib = [("main.tst", "use b::x;\nfn c() {}\nmod b;"), ("c.tst", ""), ("d.tst", "fn")];
    for crates in [
        &[("x", "c.tst"), ("y", "d.tst"), ("x", "c.tst")][..],
        &[("x", "c.tst"), ("if", "d.tst"), ("x", "c.tst")],
        &[("c", "c.tst"), ("b", "c.tst")],
        &[("x", "c.tst"), ("b", "./c.tst")],
        &[("y", "c.tst"), ("c", "d.tst")],
        &[("y", "none.tst")],
    ] {
        cases.push(Case::of(&lib, crates));
    }
    let twice = [("main.tst", ""), ("c.tst", "mod d;"), ("d.tst", "\nmod c;")];
    cases.push(Case::of(&twice, &[("x", "c.tst"), ("y", "c.tst")]));
    cases.push(Case::of(&twice, &[("x", "c.tst"), ("y", "./c.tst")]));
    cases.push(Case::of(&twice, &[("x", "c.tst")]));
    cases.push(Case::of(&twice, &[("x", "main.tst")]));
    check(&cases, &small());
}

/// Every name in the library, whether it gives it to programs or not.
#[test]
#[ignore = "slow without optimisation"]
fn a_crate_named_as_in_the_library() {
    let mut cases = Vec::new();
    for (_, text) in LIBRARY {
        for (name, _) in parsed(text, 0).unwrap().items.iter().filter_map(item_name) {
            cases.push(Case::of(&[("main.tst", "fn")], &[(name, "main.tst")]));
        }
    }
    assert!(cases.len() > 100, "{}", cases.len());
    let runs: Vec<&[Case]> = cases.chunks(20).collect();
    let library = whole();
    each(&runs, |run| check(run, &library));
}

/// What the Rust says of a program of one file with the real library:
/// nothing, or why it is refused. None if it does not load.
fn refusal(case: &Case) -> Option<String> {
    let mut modules: Vec<LoadedModule> = Vec::new();
    for (file, text) in
        std::iter::once(("main.tst", case.files[0].1.as_str())).chain(LIBRARY.iter().copied())
    {
        let next = modules.last().map_or(0, |m| m.ast.next_expr_id);
        let path = if modules.is_empty() { vec![] } else { vec!["prelude".into()] };
        let ast = parsed(text, next).ok()?;
        modules.push(LoadedModule { path, file: file.into(), mod_line: 0, ast });
    }
    let has_mod = modules[0].ast.items.iter().any(|i| matches!(i, Item::Mod { .. }));
    (!has_mod).then(|| resolve(modules, vec![]).err().map_or(String::new(), |e| e.to_string()))
}

/// The sources of the compiler's own tests.
#[test]
#[ignore = "takes the cases TRYST_CASES kept, from CASES"]
fn every_program() {
    let all: Vec<Case> = cases().iter().filter_map(|c| Case::kept(c)).collect();
    println!("{} programs", all.len());
    assert!(all.len() > 3000, "too few");
    let (some, one): (Vec<Case>, Vec<Case>) =
        all.into_iter().partition(|c| c.files.len() != 1 || !c.crates.is_empty());
    let library = whole();
    each(&some.chunks(20).collect::<Vec<_>>(), |run| check(run, &library));
    let (library, same) = (hollow(), AtomicUsize::new(0));
    each(&one.chunks(20).collect::<Vec<_>>(), |run| {
        let (costs, _) = compare(run, &library).unwrap_or_else(|e| panic!("{e}"));
        for (case, cost) in run.iter().zip(&costs) {
            let Some(real) = refusal(case) else { continue };
            // Without numbers: a line may be one of the library's.
            let why = |s: &str| -> String {
                let text = s.split_once(": ").map_or("", |(_, why)| why);
                text.chars().filter(|c| !c.is_ascii_digit()).collect()
            };
            assert_eq!(why(&cost.last), why(&real), "the hollow library differs: {:?}", case.files);
            same.fetch_add(1, Relaxed);
        }
    });
    let same = same.into_inner();
    println!("{same} of one file as with the real library");
    assert!(same > 3000, "too few");
}

/// The compiler's front end and the assembler, as their tests build them,
/// and what reading them costs.
#[test]
#[ignore = "slow without optimisation"]
fn the_repositorys() {
    for case in &own_programs() {
        let (costs, heap) =
            compare(std::slice::from_ref(case), &whole()).unwrap_or_else(|e| panic!("{e}"));
        println!("{}: {:?} steps, {heap} trytes", case.root, costs[0].steps);
    }
}

/// The repository's own, the largest last.
pub fn own_programs() -> Vec<Case> {
    let tryst = root().join("tryst");
    let mut files = Vec::new();
    super::files_in(&tryst, &mut files);
    let files: Vec<(String, String)> = files
        .iter()
        .map(|f| {
            let name = f.strip_prefix(&tryst).unwrap().display().to_string();
            (name, std::fs::read_to_string(f).unwrap())
        })
        .collect();
    let crates = [
        ("asm", "asm/lib.tst"),
        ("disk", "asm/bare/disk.tst"),
        ("front", "compiler/front/lib.tst"),
        ("check", "compiler/check/lib.tst"),
        ("back", "compiler/back/lib.tst"),
    ];
    let of = |(main, count): (&str, usize)| {
        let crates = crates[..count].iter().map(|(n, p)| (n.to_string(), p.to_string())).collect();
        Case { files: files.clone(), crates, root: main.into() }
    };
    [("asm/bare/main.tst", 1), ("compiler/bare/front.tst", 4), ("compiler/bare/main.tst", 5)]
        .map(of)
        .into()
}

/// The programs of one part of names.txt.
fn listed(part: &str) -> Vec<Case> {
    listed_in(include_str!("names.txt"), part)
}

pub fn listed_in(list: &str, part: &str) -> Vec<Case> {
    let (_, list) = list.split_once(&format!("= {part}\n")).unwrap();
    let lines = list.lines().take_while(|l| !l.is_empty());
    let case = |line: &str| {
        let line = line.replace("\\n", "\n");
        let mut files = line.split(" ## ");
        let mut case = Case::of(&[("main.tst", files.next().unwrap())], &[]);
        for file in files {
            let (name, text) = file.split_once(':').unwrap();
            let path = format!("{}.tst", name.trim_start_matches('+'));
            if let Some(name) = name.strip_prefix('+') {
                case.crates.push((name.into(), path.clone()));
            }
            case.files.push((path, text.into()));
        }
        case
    };
    lines.map(case).collect()
}

/// Compares them, and sees that each loads, and that all or none resolve.
fn names_of(part: &str, resolve: bool) {
    let library = small();
    let cases = listed(part);
    each(&cases.chunks(cases.len().div_ceil(8)).collect::<Vec<_>>(), |cases| {
        let (costs, _) = compare(cases, &library).unwrap_or_else(|e| panic!("{e}"));
        let good = |c: &Cost| c.steps.len() == 2 && c.last.starts_with("modules ") == resolve;
        let wrong = cases.iter().zip(&costs).filter(|(_, c)| !good(c));
        let wrong: String =
            wrong.map(|(case, c)| format!("{}\n  {:?}\n", c.last, case.files)).collect();
        assert!(wrong.is_empty(), "{wrong}");
    });
}

/// Each way a name can be wrong.
#[test]
fn refused_names() {
    names_of("refused", false);
}

/// And what comes close, or tells the resolver from one with a mistake.
#[test]
fn resolved_names() {
    names_of("taken", true);
}

/// A program with `mid` in as many `open` and `close` as the parser takes.
pub fn deepest(open: &str, mid: &str, close: &str, text: impl Fn(&str) -> String) -> String {
    let of = |n: usize| text(&format!("{}{mid}{}", open.repeat(n), close.repeat(n)));
    let (mut good, mut bad) = (1, 1001);
    while bad - good > 1 {
        let n = (good + bad) / 2;
        if parsed(&of(n), 0).is_ok() { good = n } else { bad = n }
    }
    of(good)
}

/// Bodies and types as deep as a tree may be.
#[test]
#[ignore = "slow without optimisation"]
fn deep_names() {
    let around = |open: &str, mid: &str, close: &str| {
        let text =
            |nested: &str| format!("struct S {{ a: Word }}\nfn f(x: Word) {{ {nested}; }}\n");
        Case::of(&[("main.tst", &deepest(open, mid, close, text))], &[])
    };
    let cases: Vec<Case> = [
        around("", "x", " + x"),
        around("x + (", "x", ")"),
        around("", "x", ".f(x)"),
        around("if x == x { x } else ", "{ x }", ""),
        around("{ let y = ", "x", "; y }"),
        around("[", "x", "]"),
        around("f(", "x", ")"),
        around("fn(z) ", "x", ""),
        around("fn(z) { x; ", "x", " }"),
        around("match x { y if y == x => ", "x", " }"),
        around("if let y = x { ", "x", " }"),
        around("while x == x { ", "x;", " }"),
        around("for y in x { ", "x;", " }"),
        around("unsafe { ", "x", " }"),
        around("S { a: ", "x", " }"),
        around("-", "x", ""),
        around("[1; ", "1", "]"),
        around("x as [", "Word", "]"),
        around("x as (", "Word", ", Word)"),
        around("match x { (", "_", ", _) => 1 }"),
        around("1 || 1 && 1 == 1 <=> 1 | 1 & 1 << 1 + 1 * S { a: ", "x", " }"),
    ]
    .into();
    let (costs, _) = compare(&cases, &small()).unwrap_or_else(|e| panic!("{e}"));
    for (case, cost) in cases.iter().zip(costs) {
        assert!(cost.last.starts_with("modules "), "{}: {:?}", cost.last, case.files);
    }
}

/// Good programs with one or two names put in another's place. SEED,
/// in the environment, gives other ones.
pub fn misnamed(good: &[Case], count: usize) -> Vec<Case> {
    let seed = std::env::var("SEED").map_or(1, |s| s.parse().unwrap());
    let mut random = Random(seed);
    let is_name = |p: &str| p.starts_with(|c: char| c.is_alphabetic() || c == '_');
    let one = |_| {
        let mut case = good[random.below(good.len())].clone();
        let texts: Vec<String> = case.files.iter().map(|(_, t)| t.clone()).collect();
        let names: Vec<&str> =
            texts.iter().flat_map(|t| pieces(t)).filter(|p| is_name(p)).collect();
        for _ in 0..1 + random.below(2) {
            let (_, text) = &mut case.files[random.below(texts.len())];
            let mut parts = pieces(text);
            let places: Vec<usize> = (0..parts.len()).filter(|&i| is_name(parts[i])).collect();
            if !places.is_empty() {
                parts[random.of(&places)] = random.of(&names);
                *text = parts.concat();
            }
        }
        case
    };
    (0..count).map(one).collect()
}

#[test]
#[ignore = "slow without optimisation"]
fn many_misnamed() {
    let all = misnamed(&listed("taken"), 4000);
    let library = small();
    let runs: Vec<&[Case]> = all.chunks(50).collect();
    let resolved = AtomicUsize::new(0);
    each(&runs, |run| {
        let (costs, _) = compare(run, &library).unwrap_or_else(|e| panic!("{e}"));
        let some = costs.iter().filter(|c| c.last.starts_with("modules ")).count();
        resolved.fetch_add(some, Relaxed);
    });
    let resolved = resolved.into_inner();
    println!("{resolved} of {} resolve", all.len());
    assert!(resolved * 8 > all.len() && resolved * 2 < all.len());
}
