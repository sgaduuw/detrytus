//! Whole programs: what the loader in Tryst (`tryst/compiler/front/load.tst`)
//! reads, in which order, and what it refuses, held to the Rust one.
//!
//! Each program has the library too, which takes the bare machine seconds
//! to read in an unoptimised build. So the tests `cargo test` runs give it
//! a small one, and the others the real one.

use std::path::{Path, PathBuf};

use detrytus_core::block::BLOCK_TRYTES;
use detrytus_tryst::load::files;
use detrytus_tryst::syntax::Item;

use super::bare::*;
use super::{cases, parsed, program};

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
}

impl Case {
    /// A case TRYST_CASES kept: none if it is no program, or has a file
    /// outside its directory.
    fn kept(case: &str) -> Option<Case> {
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
                "text" => return None,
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
    let (name, line) = match item {
        Item::Trait(t) => (&t.name, t.line),
        Item::Fn(f) => (&f.name, f.line),
        Item::Extern(f) => (&f.name, f.line),
        Item::Struct(s) => (&s.name, s.line),
        Item::Enum(e) => (&e.name, e.line),
        Item::Const(c) => (&c.name, c.line),
        Item::Static(s) => (&s.name, s.line),
        Item::Mod { name, line, .. } => (name, *line),
        Item::Use { path, line } => (path.last().unwrap(), *line),
        Item::Impl(_) => return " impl".into(),
    };
    format!(" {name} {line}")
}

/// The library's files in order, each a name and a text.
type Library = Vec<(String, String)>;

/// The real one.
fn library() -> Library {
    let src = root().join("rust/tryst/src");
    let dir = tempdir();
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("main.tst"), "").unwrap();
    let modules = files(&dir.join("main.tst"), &[]).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    let read = |file: String| {
        let text = std::fs::read_to_string(src.join(&file)).unwrap();
        (file, text)
    };
    modules.into_iter().skip(1).map(|m| read(m.file)).collect()
}

/// One of the same files with next to nothing in them.
fn small() -> Library {
    let text = |file: &str| match file {
        "prelude.tst" => "use Option::None;\npub enum Option { None }\nfn print_end() {}",
        "library/vec.tst" => "pub struct Vec {}\nimpl Vec {}",
        _ => "",
    };
    library().into_iter().map(|(f, _)| (f.clone(), text(&f).to_string())).collect()
}

/// What `bare/programs.tst` should write of a program.
fn expected(root: &Path, crates: &[(String, PathBuf)], library: &Library) -> String {
    let loaded = files(root, crates).map(|mut modules| {
        let own = modules.len() - library.len();
        let mut next_id = own.checked_sub(1).map_or(0, |last| modules[last].ast.next_expr_id);
        for (m, (_, text)) in modules[own..].iter_mut().zip(library) {
            m.ast = parsed(text, next_id).unwrap();
            next_id = m.ast.next_expr_id;
        }
        modules
    });
    match loaded {
        // After these are the host's own words.
        Err(e) => format!("{e}\n").replace(" (os error 2)", ""),
        Ok(modules) => {
            let mut out = String::new();
            for m in &modules {
                let items: String = m.ast.items.iter().map(name).collect();
                out.push_str(&format!("{} {} {}:{items}\n", m.path.join("::"), m.file, m.mod_line));
            }
            out + &format!("{} nodes\n", modules.last().unwrap().ast.next_expr_id)
        }
    }
}

/// Compares some programs in one run. Gives the steps each took and the
/// most heap one did, or what is wrong.
fn compare(cases: &[Case], library: &Library) -> Result<(Vec<u64>, u64), String> {
    let dir = tempdir();
    let mut entries = vec![("/library/".to_string(), String::new())];
    entries.extend(library.iter().map(|(name, text)| (format!("/library/{name}"), text.clone())));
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
        want.push(expected(Path::new(&root), &crates, library));
    }
    std::fs::remove_dir_all(&dir).unwrap();

    let entries: Vec<_> = entries.iter().map(|(n, t)| (trytes(n), trytes(t))).collect();
    let mut head = vec![2, entries.len(), 1];
    head.extend(entries.iter().flat_map(|(n, t)| [n.len(), t.len()]));
    let mut data = words(&head);
    data.extend(trytes("/"));
    entries.iter().for_each(|(n, t)| data.extend(n.iter().chain(t)));
    let blocks = data.len().div_ceil(BLOCK_TRYTES) as i64;
    let steps = 1_000_000_000 + 100_000_000 * cases.len() as u64 + 20_000 * data.len() as u64;
    let limits = Limits { blocks: 20 * blocks + 20, pages: 100 * blocks + 400, steps };
    let (text, ..) = program().run(data, limits)?;
    let mut got = text.as_str();
    let mut costs = Vec::new();
    for (case, want) in cases.iter().zip(want) {
        let Some(rest) = got.strip_prefix(want.as_str()).and_then(|r| r.strip_prefix("= ")) else {
            let end = got.find("\n= ").unwrap_or(got.len());
            let got = &got[..end];
            return Err(format!("Tryst has\n{got}\nand Rust\n{want}of {:?}", case.files));
        };
        let (steps, rest) = rest.split_once('\n').ok_or("no steps")?;
        costs.push(steps.parse().map_err(|_| "no steps")?);
        got = rest;
    }
    let heap = got.strip_prefix("heap ").and_then(|h| h.parse().ok()).ok_or("no heap")?;
    Ok((costs, heap))
}

fn tempdir() -> PathBuf {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    let n = COUNT.fetch_add(1, Ordering::Relaxed);
    // With no link in it, as the disk has none.
    std::env::temp_dir().canonicalize().unwrap().join(format!("front-{}-{n}", std::process::id()))
}

fn check(cases: &[Case], library: &Library) {
    compare(cases, library).unwrap_or_else(|e| panic!("{e}"));
}

/// The root's modules level by level, then each crate's, then the library:
/// with a module in each that has another's name.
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
    let library = library();
    let mut cases = Vec::new();
    for (_, text) in &library {
        for item in &parsed(text, 0).unwrap().items {
            let name = name(item);
            let name = name.trim().split(' ').next().unwrap();
            if name != "impl" {
                cases.push(Case::of(&[("main.tst", "fn")], &[(name, "main.tst")]));
            }
        }
    }
    assert!(cases.len() > 100, "{}", cases.len());
    let runs: Vec<&[Case]> = cases.chunks(20).collect();
    each(&runs, |run| check(run, &library));
}

/// Those of more than one file, or with a crate: how one file is read is
/// `every_case`'s in tryst_front.rs.
#[test]
#[ignore = "takes the cases TRYST_CASES kept, from CASES"]
fn every_program() {
    let all: Vec<Case> = cases().iter().filter_map(|c| Case::kept(c)).collect();
    let some: Vec<Case> =
        all.into_iter().filter(|c| c.files.len() != 1 || !c.crates.is_empty()).collect();
    println!("{} programs of some files", some.len());
    assert!(some.len() > 100, "too few");
    let runs: Vec<&[Case]> = some.chunks(20).collect();
    let library = library();
    each(&runs, |run| check(run, &library));
}

/// The compiler's front end and the assembler, as their tests build them,
/// and what reading them costs.
#[test]
#[ignore = "slow without optimisation"]
fn the_repositorys() {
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
        ("back", "compiler/back/lib.tst"),
    ];
    for (main, count) in
        [("asm/bare/main.tst", 1), ("compiler/bare/front.tst", 3), ("compiler/bare/main.tst", 4)]
    {
        let crates = crates[..count].iter().map(|(n, p)| (n.to_string(), p.to_string())).collect();
        let case = Case { files: files.clone(), crates, root: main.into() };
        let (steps, heap) = compare(&[case], &library()).unwrap_or_else(|e| panic!("{e}"));
        println!("{main}: {} steps, {heap} trytes", steps[0]);
    }
}
