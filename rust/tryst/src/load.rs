//! Loading a program's files: the root, and a file for each `mod name;`
//! (docs/tryst.md section 6).
//!
//! Public only for the crate's integration tests (tests/), which test it
//! directly; not a stable interface. `compile` is the entry.

use std::collections::HashMap;
use std::path::{Path as FsPath, PathBuf};

use crate::lex::tokens;
use crate::parse::parse_from;
use crate::resolve::{self, PRELUDE, Path, Program};
use crate::syntax::{Item, Module};
use crate::{Error, resolve::LoadedModule};

/// The library that ships with the compiler (docs/tryst.md section 17),
/// loaded after the program's own files as the module `prelude`.
const PRELUDE_SOURCE: &str = include_str!("prelude.tst");
const PRELUDE_FILE: &str = "prelude.tst";

/// Reads the root file and every file it reaches with `mod name;`, then
/// resolves the names in them, the prelude's too.
pub fn load(root: &FsPath) -> Result<Program, Error> {
    resolve::resolve(load_modules(root)?)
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

/// Every file, the root first, then in the order `mod` items name them.
/// Expression ids run on from one file to the next, so each is unique in
/// the program.
fn load_modules(root: &FsPath) -> Result<Vec<LoadedModule>, Error> {
    let mut loaded: Vec<LoadedModule> = Vec::new();
    let mut seen: HashMap<PathBuf, Path> = HashMap::new();
    let mut pending = vec![Pending { fs: root.to_path_buf(), module: Vec::new(), origin: None }];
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
        let canonical = std::fs::canonicalize(&fs).unwrap_or_else(|_| fs.clone());
        if let Some(first) = seen.get(&canonical) {
            let o = origin.as_ref().expect("the root is first");
            return Err(Error::new(
                &o.file,
                o.line,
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
        let ast: Module = parse_from(&tokens(&source, &file)?, &file, next_id)?;
        next_id = ast.next_expr_id;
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
    let ast = parse_from(&tokens(PRELUDE_SOURCE, PRELUDE_FILE)?, PRELUDE_FILE, next_id)?;
    loaded.push(LoadedModule {
        path: vec![PRELUDE.to_string()],
        file: PRELUDE_FILE.to_string(),
        mod_line: 0,
        ast,
    });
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
