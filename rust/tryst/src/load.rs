//! Loading a program's files: the root and that of each crate named to
//! the compiler (docs/tryst.md section 27), then a file for each
//! `mod name;` (section 6) in the order those are met.
//!
//! Public only for the crate's integration tests (tests/), which test it
//! directly; not a stable interface. `compile` is the entry.

use std::collections::HashMap;
use std::path::{Path as FsPath, PathBuf};

use crate::cases::Case;
use crate::lex::{Tok, tokens_of};
use crate::parse::parse_from;
use crate::resolve::{self, PRELUDE, Path, Program};
use crate::syntax::{Item, Module};
use crate::{Error, Options, resolve::LoadedModule};

/// The library that ships with the compiler (docs/tryst.md section 17),
/// loaded after the program's own files: each file's name and text, all
/// of them the one module `prelude`.
pub const LIBRARY: &[(&str, &str)] = &[
    ("prelude.tst", include_str!("prelude.tst")),
    ("library/heap.tst", include_str!("library/heap.tst")),
    ("library/vec.tst", include_str!("library/vec.tst")),
    ("library/boxed.tst", include_str!("library/boxed.tst")),
    ("library/string.tst", include_str!("library/string.tst")),
    ("library/sort.tst", include_str!("library/sort.tst")),
    ("library/map.tst", include_str!("library/map.tst")),
    ("library/show.tst", include_str!("library/show.tst")),
    ("library/float_text.tst", include_str!("library/float_text.tst")),
];

/// Reads the root file and every file it reaches with `mod name;`, then
/// resolves the names in them, the prelude's too.
pub fn load(root: &FsPath) -> Result<Program, Error> {
    load_with(root, &[])
}

/// The same with the crates `crates` names, each a name and its root file
/// (section 27). A crate's modules have paths that begin with its name.
pub fn load_with(root: &FsPath, crates: &[(String, PathBuf)]) -> Result<Program, Error> {
    load_for(root, crates, &Options::default())
}

/// The files that reads, before their names are resolved.
pub fn files(root: &FsPath, crates: &[(String, PathBuf)]) -> Result<Vec<LoadedModule>, Error> {
    load_modules(root, crates, &mut Case::new(root, crates, &Options::default()))
}

/// `load_with` for a build with the options `opts`, which only a case kept
/// of it tells.
pub(crate) fn load_for(
    root: &FsPath,
    crates: &[(String, PathBuf)],
    opts: &Options,
) -> Result<Program, Error> {
    let names: Vec<String> = crates.iter().map(|(name, _)| name.clone()).collect();
    let mut case = Case::new(root, crates, opts);
    resolve::resolve(load_modules(root, crates, &mut case)?, names)
}

/// A crate's name: an identifier, not one the compiler gives a meaning,
/// and given once. Checked where the names enter, so that a module's path
/// is told from a crate's by its first name alone, a crate's symbols
/// (`NAME$..`) meet none of the compiler's (`tryst$..`), and naming a crate
/// never changes what a name in scope means.
fn check_crate_names(crates: &[(String, PathBuf)]) -> Result<(), Error> {
    // The name comes from the command line, not from a file.
    let fail = |message: String| Err(Error::new("--crate", 0, message));
    let prelude = if crates.is_empty() { Vec::new() } else { prelude_names()? };
    for (i, (name, _)) in crates.iter().enumerate() {
        if name == "_" {
            return fail("`_` is not a name, so it cannot name a crate".into());
        }
        match tokens_of(name, "--crate").ok().as_deref() {
            Some([t]) if matches!(&t.tok, Tok::Ident(n) if n == name) => {}
            Some([t]) if matches!(t.tok, Tok::Keyword(_)) => {
                return fail(format!("`{name}` is a keyword, so it cannot name a crate"));
            }
            _ => return fail(format!("`{name}` is not a name, so it cannot name a crate")),
        }
        if name == PRELUDE {
            return fail(format!(
                "`{PRELUDE}` is the library that ships with the compiler: a crate may not take its name"
            ));
        }
        if name == "builtin" {
            return fail("`builtin` names the builtins and may not name a crate".into());
        }
        if name == "Self" {
            return fail(
                "`Self` names the type of the trait or impl it is written in (section 14), so it cannot name a crate"
                    .into(),
            );
        }
        if name == "tryst" {
            return fail(
                "`tryst` begins the compiler's own symbols (`tryst$entry`): a crate may not take its name"
                    .into(),
            );
        }
        if let Some(refusal) = resolve::register_name(name) {
            return fail(refusal);
        }
        if resolve::is_built_in(name) {
            return fail(format!("`{name}` is a built-in name, so it cannot name a crate"));
        }
        if prelude.contains(name) {
            return fail(format!(
                "`{name}` is a name of the prelude (section 17), so it cannot name a crate"
            ));
        }
        if crates[..i].iter().any(|(n, _)| n == name) {
            return fail(format!("the crate `{name}` is named twice"));
        }
    }
    Ok(())
}

/// The names the prelude gives programs, which a crate may not take.
fn prelude_names() -> Result<Vec<String>, Error> {
    let mut names = Vec::new();
    for (file, source) in LIBRARY {
        let ast = parse_from(&tokens_of(source, file)?, file, 0)?;
        let public = ast.items.iter().filter(|i| is_public(i));
        names.extend(public.filter_map(item_name).map(|(n, _)| n.clone()));
    }
    Ok(names)
}

pub fn is_public(item: &Item) -> bool {
    match item {
        Item::Trait(t) => t.public,
        Item::Fn(f) => f.public,
        Item::Extern(f) => f.public,
        Item::Struct(s) => s.public,
        Item::Enum(e) => e.public,
        Item::Const(c) => c.public,
        Item::Static(s) => s.public,
        Item::Mod { public, .. } => *public,
        Item::Use { .. } | Item::Impl(_) => false,
    }
}

/// An item's name and line; `None` for an `impl`, which has none. A
/// `use` names what it brings in.
pub fn item_name(item: &Item) -> Option<(&String, usize)> {
    Some(match item {
        Item::Trait(t) => (&t.name, t.line),
        Item::Fn(f) => (&f.name, f.line),
        Item::Extern(f) => (&f.name, f.line),
        Item::Struct(s) => (&s.name, s.line),
        Item::Enum(e) => (&e.name, e.line),
        Item::Const(c) => (&c.name, c.line),
        Item::Static(s) => (&s.name, s.line),
        Item::Mod { name, line, .. } => (name, *line),
        Item::Use { path, line } => (path.last().expect("a use path has a segment"), *line),
        Item::Impl(_) => return None,
    })
}

/// A name of the root module that is also a crate's: a path that starts
/// at it would mean either (section 27).
fn check_root_names(file: &str, ast: &Module, crates: &[(String, PathBuf)]) -> Result<(), Error> {
    for (name, line) in ast.items.iter().filter_map(item_name) {
        if let Some((_, path)) = crates.iter().find(|(n, _)| n == name) {
            return Err(Error::new(
                file,
                line,
                format!(
                    "`{name}` names both this item and the crate given as `--crate {name}={}`; a crate's name may not be a name of the root module",
                    path.display()
                ),
            ));
        }
    }
    Ok(())
}

/// Where a file's module is declared, for an error about the file.
struct Origin {
    file: String,
    line: usize,
}

struct Pending {
    fs: PathBuf,
    module: Path,
    origin: Option<Origin>,
}

/// Every file: the root and each crate's, then those `mod` items name, in
/// the order the items are met, and the library's last. Expression ids run on from one file to
/// the next, so each is unique in the program.
fn load_modules(
    root: &FsPath,
    crates: &[(String, PathBuf)],
    case: &mut Case,
) -> Result<Vec<LoadedModule>, Error> {
    check_crate_names(crates)?;
    let mut loaded: Vec<LoadedModule> = Vec::new();
    let mut seen: HashMap<PathBuf, Path> = HashMap::new();
    let mut pending = vec![Pending { fs: root.to_path_buf(), module: Vec::new(), origin: None }];
    pending.extend(crates.iter().map(|(name, fs)| Pending {
        fs: fs.clone(),
        module: vec![name.clone()],
        origin: None,
    }));
    let mut next_id = 0;
    let mut at = 0;
    while at < pending.len() {
        let Pending { fs, module, origin } = std::mem::replace(
            &mut pending[at],
            Pending { fs: PathBuf::new(), module: Vec::new(), origin: None },
        );
        at += 1;
        let file = fs.display().to_string();
        let source = read(&fs, &file, &module, origin.as_ref())?;
        case.file(&fs, &source);
        let canonical = std::fs::canonicalize(&fs).unwrap_or_else(|_| fs.clone());
        if let Some(first) = seen.get(&canonical) {
            // A crate's root has no `mod` item to name: the error is the file's.
            let (at, line) = origin.as_ref().map_or((&file, 0), |o| (&o.file, o.line));
            return Err(Error::new(
                at,
                line,
                format!(
                    "{file} is already loaded as {}: each file is one module",
                    if first.is_empty() {
                        "the root module".to_string()
                    } else {
                        format!("module `{}`", first.join("::"))
                    }
                ),
            ));
        }
        seen.insert(canonical, module.clone());
        let ast: Module = parse_from(&tokens_of(&source, &file)?, &file, next_id)?;
        next_id = ast.next_expr_id;
        if module.is_empty() {
            check_root_names(&file, &ast, crates)?;
        }
        let dir = fs.parent().map(FsPath::to_path_buf).unwrap_or_default();
        let mut declared: HashMap<&str, usize> = HashMap::new();
        for item in &ast.items {
            if let Item::Mod { name, line, .. } = item {
                if name == PRELUDE {
                    return Err(Error::new(
                        &file,
                        *line,
                        format!(
                            "`{PRELUDE}` is the library that ships with the compiler: a module may not take its name"
                        ),
                    ));
                }
                if let Some(first) = declared.insert(name, *line) {
                    return Err(Error::new(
                        &file,
                        *line,
                        format!("`{name}` is already declared in this module, on line {first}"),
                    ));
                }
                let mut child = module.clone();
                child.push(name.clone());
                pending.push(Pending {
                    fs: dir.join(format!("{name}.tst")),
                    module: child,
                    origin: Some(Origin { file: file.clone(), line: *line }),
                });
            }
        }
        loaded.push(LoadedModule {
            path: module,
            file,
            mod_line: origin.as_ref().map_or(0, |o| o.line),
            ast,
        });
    }
    for (file, source) in LIBRARY {
        let ast = parse_from(&tokens_of(source, file)?, file, next_id)?;
        next_id = ast.next_expr_id;
        loaded.push(LoadedModule {
            path: vec![PRELUDE.to_string()],
            file: file.to_string(),
            mod_line: 0,
            ast,
        });
    }
    Ok(loaded)
}

fn read(fs: &FsPath, file: &str, module: &Path, origin: Option<&Origin>) -> Result<String, Error> {
    std::fs::read_to_string(fs).map_err(|e| match origin {
        Some(o) => {
            let what = if e.kind() == std::io::ErrorKind::NotFound {
                "there is no such file".to_string()
            } else {
                e.to_string()
            };
            Error::new(
                &o.file,
                o.line,
                format!(
                    "module `{}` is the file {file}, which cannot be read: {what}",
                    module.last().map_or("", String::as_str)
                ),
            )
        }
        None => Error::new(file, 0, format!("cannot read {file}: {e}")),
    })
}
