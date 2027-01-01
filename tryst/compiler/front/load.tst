// Loading a program's files (load.rs): the root, and a file for each
// `mod name;` (docs/tryst.md section 6), then each crate named to the
// compiler likewise (section 27), and the library last.

use asm::files::Files;
use asm::names::Names;
use asm::source::file_name;
use asm::text;
use fault::Error;
use fault::Fault;
use known;
use lex;
use lex::Tok;
use parse::Parser;
use paths::NO_PATH;
use syntax::Item;
use syntax::NO;
use syntax::Tree;

// A crate given to the compiler: its name and its root file.
pub struct Crate { pub name: String, pub path: String }

// A file. Each is one module, but those of the library are together the
// module `prelude`. A file's name does not tell it from every other: a
// program may have a library/vec.tst too.
#[derive(Copy, Clone)]
pub struct Module {
    pub path: Word,             // NO_PATH for the root
    pub file: Word,             // the file, as it was reached: a name
    pub parent: Word,           // the module whose `mod` names it, or NO
    pub line: Word,             // that `mod`'s, or 0
    pub first: Word,            // its items, from this one
    pub end: Word,              // to before this one
}

pub struct Program { pub names: Names, pub tree: Tree, pub modules: Vec[Module] }

// The modules are also what is still to be read, in order.
struct Loader {
    parser: Parser,
    modules: Vec[Module],
    real: Vec[Word],            // by module: its file's one name
}

// Reads the program at `root` with its crates, and the library, which is
// in the directory `library`: empty, or with a '/' at its end. Nodes are
// numbered on from one file to the next.
pub fn load[F: Files](
    inout disk: F, root: [Tryte], crates: [Crate], library: [Tryte]
) -> Result[Program, Error] {
    let mut l = Loader::new();
    l.check_crates(inout disk, crates, library)?;
    l.add(NO_PATH, root, NO, 0);
    for c in crates {
        let name = l.parser.names.id(c.name[..]);
        let path = l.parser.tree.paths.id(NO_PATH, name);
        l.add(path, c.path[..], NO, 0);
    }
    let mut at = 0;
    while at < l.modules.len() {
        l.read(inout disk, at, crates.len())?;
        at += 1;
    }
    l.library(inout disk, library)?;
    let (names, tree) = l.parser.done();
    Ok(Program { names: names, tree: tree, modules: l.modules })
}

fn error(file: [Tryte], line: Word, sink message: String) -> Error {
    Error { file: String::of(file), line: line, message: message }
}

impl Loader {
    fn new() -> Loader { Loader { parser: Parser::new(), modules: Vec::new(), real: Vec::new() } }

    fn add(inout self, path: Word, file: [Tryte], parent: Word, line: Word) {
        let file = self.parser.names.id(file);
        self.modules.push(Module { path: path, file: file, parent: parent, line: line, first: 0, end: 0 });
    }

    // About module `m` of the program: at its `mod`, if it has one.
    fn at_mod[T](self, m: Module, sink message: String) -> Result[T, Error] {
        let file = if m.parent == NO { m.file } else { self.modules[m.parent].file };
        Err(error(self.parser.names.text(file), m.line, message))
    }

    // Parses `text` as the file of module `at`.
    fn parse(inout self, at: Word, text: [Tryte]) -> Result[(), Error] {
        self.modules[at].first = self.parser.tree.items.len();
        if let Err(Fault { line, message }) = self.parser.file(text) {
            return Err(error(self.parser.names.text(self.modules[at].file), line, message));
        }
        self.modules[at].end = self.parser.tree.items.len();
        Ok(())
    }

    // Reads the file of module `at`, and adds those its `mod`s name. The
    // modules after the root are `crates` crates.
    fn read[F: Files](inout self, inout disk: F, at: Word, crates: Word) -> Result[(), Error] {
        let m = self.modules[at];
        let file = String::of(self.parser.names.text(m.file));
        let real = disk.real(file[..]);
        let text = match disk.read(real[..]) {
            Ok(text) => text,
            Err(why) if m.parent == NO => return self.at_mod(m, format("cannot read {}: {}", file, why)),
            Err(why) => {
                let why = if why[..].same("No such file or directory") { String::of("there is no such file") } else { why };
                let name = self.parser.names.text(self.parser.tree.paths.name(m.path));
                let what = format("module `{}` is the file {}, which cannot be read: {}", name, file, why);
                return self.at_mod(m, what);
            }
        };
        let real = self.parser.names.id(real[..]);
        if let Some(i) = self.real[..].position(fn(r) r == real) {
            let path = self.modules[i].path;
            let first = if path == NO_PATH {
                String::of("the root module")
            } else {
                format("module `{}`", self.parser.tree.paths.text(self.parser.names, path))
            };
            return self.at_mod(m, format("{} is already loaded as {}: each file is one module", file, first));
        }
        self.real.push(real);
        self.parse(at, text[..])?;
        if at == 0 { self.check_root_names(crates)?; }
        self.add_mods(at, directory(file[..])[..])
    }

    fn add_mods(inout self, at: Word, dir: [Tryte]) -> Result[(), Error] {
        let m = self.modules[at];
        let before = self.modules.len();
        for i in m.first..self.modules[at].end {
            let item = self.parser.tree.items[i];
            let Item::Mod(name, _, line) = item else { continue; };
            let refused = if name == known::PRELUDE {
                String::of("`prelude` is the library that ships with the compiler: a module may not take its name")
            } else {
                let path = self.parser.tree.paths.id(m.path, name);
                match self.modules[before..].position(fn(c) c.path == path) {
                    None => {
                        let file = format("{}{}.tst", dir, self.parser.names.text(name));
                        self.add(path, file[..], at, line);
                        continue;
                    }
                    Some(c) => format(
                        "`{}` is already declared in this module, on line {}",
                        self.parser.names.text(name), self.modules[before + c].line
                    ),
                }
            };
            return Err(error(self.parser.names.text(m.file), line, refused));
        }
        Ok(())
    }

    fn library[F: Files](inout self, inout disk: F, dir: [Tryte]) -> Result[(), Error] {
        let path = self.parser.tree.paths.id(NO_PATH, known::PRELUDE);
        let files = "prelude library/heap library/vec library/boxed library/string library/sort library/map library/show library/float_text";
        let mut i = 0;
        while i < files.len() {
            let file = format("{}.tst", text::word(files, inout i));
            let real = disk.real(format("{}{}", dir, file)[..]);
            let text = disk.read(real[..]).map_err(fn(sink why) error(file[..], 0, format("cannot read {}{}: {}", dir, file, why)))?;
            self.add(path, file[..], NO, 0);
            self.parse(self.modules.len() - 1, text[..])?;
        }
        Ok(())
    }

    // A crate's name is an identifier, not one the compiler gives a
    // meaning, and given once. So a module's path is told from a crate's
    // by its first name alone, a crate's symbols (`NAME$..`) meet none of
    // the compiler's, and naming a crate changes the meaning of no name.
    fn check_crates[F: Files](
        inout self, inout disk: F, crates: [Crate], library: [Tryte]
    ) -> Result[(), Error] {
        if crates.len() == 0 { return Ok(()); }
        // Apart, since the library's nodes are numbered last.
        let mut prelude = Loader::new();
        prelude.library(inout disk, library)?;
        for i in crates.indices() {
            let name = crates[i].name[..];
            let refused = match self.reserved(name, prelude) {
                None if crates[..i].any(fn(c) c.name[..].same(name)) => format("the crate `{}` is named twice", name),
                None => continue,
                Some(why) => why,
            };
            return Err(error("--crate", 0, refused));
        }
        Ok(())
    }

    // Why no crate may have this name.
    fn reserved(inout self, name: [Tryte], prelude: Loader) -> Option[String] {
        if name.same("_") { return Some(String::of("`_` is not a name, so it cannot name a crate")); }
        let tok = match lex::tokens(name, inout self.parser.names) {
            Ok(toks) if toks.len() == 1 => toks[0].tok,
            _ => Tok::Int(0),
        };
        let n = match tok {
            Tok::Ident(n) if self.parser.names.text(n).same(name) => n,
            Tok::Fixed(k) if known::is_keyword(k) => {
                return Some(format("`{}` is a keyword, so it cannot name a crate", name));
            }
            _ => return Some(format("`{}` is not a name, so it cannot name a crate", name)),
        };
        if n == known::PRELUDE {
            return Some(String::of("`prelude` is the library that ships with the compiler: a crate may not take its name"));
        }
        if n == known::BUILTIN {
            return Some(String::of("`builtin` names the builtins and may not name a crate"));
        }
        if n == known::SELF_TYPE {
            return Some(String::of("`Self` names the type of the trait or impl it is written in (section 14), so it cannot name a crate"));
        }
        if n == known::TRYST {
            return Some(String::of("`tryst` begins the compiler's own symbols (`tryst$entry`): a crate may not take its name"));
        }
        if known::is_register(n) {
            return Some(format("`{}` is a register name, so it cannot name anything", name));
        }
        if known::is_built_in(n) {
            return Some(format("`{}` is a built-in name, so it cannot name a crate", name));
        }
        if prelude.gives(name) {
            return Some(format("`{}` is a name of the prelude (section 17), so it cannot name a crate", name));
        }
        None
    }

    // Whether an item that is `pub` has this name.
    fn gives(self, name: [Tryte]) -> bool {
        let n = self.parser.names.find(name);
        self.parser.tree.items[..].any(fn(i) {
            self.parser.tree.item_name(i).is_some_and(fn(i) i.public && i.name == n)
        })
    }

    // A path that starts at a name both the root module and a crate have
    // would mean either (section 27).
    fn check_root_names(self, crates: Word) -> Result[(), Error] {
        for i in self.parser.tree.items[..] {
            let Some(item) = self.parser.tree.item_name(i) else { continue; };
            let mut of_crate = fn(m: Module) self.parser.tree.paths.name(m.path) == item.name;
            let Some(c) = self.modules[1..crates + 1].position(inout of_crate) else { continue; };
            let name = String::of(self.parser.names.text(item.name));
            let message = format(
                "`{}` names both this item and the crate given as `--crate {}={}`; a crate's name may not be a name of the root module",
                name, name, self.parser.names.text(self.modules[c + 1].file)
            );
            return Err(error(self.parser.names.text(self.modules[0].file), item.line, message));
        }
        Ok(())
    }
}

// The directory of the file at `path`, with a '/' at its end; or empty. As
// the Rust has it: one '/' before the file's name, and no `.` but the first.
fn directory(path: [Tryte]) -> String {
    let mut end = file_name(path);
    loop {
        let dir = path[..end];
        if end > 1 && dir[end - 1] == '/' && !text::inside(dir, end - 1) { end -= 1; }
        else if ends_with(dir, "/.") && !text::inside(dir, end - 2) { end -= 1; }
        else { break; }
    }
    let mut dir = String::of(path[..end]);
    if end > 0 && !(end == 1 && path[0] == '/') { dir.append("/"); }
    dir
}

#[test]
fn a_directory_has_one_slash_at_its_end() {
    let is = fn(path: [Tryte], dir: [Tryte]) assert(directory(path)[..].same(dir));
    is("a.tst", "");
    is("b/a.tst", "b/");
    is("b//a.tst", "b/");
    is("./a.tst", "./");
    is("../a.tst", "../");
    is("/a.tst", "/");
    is("//a.tst", "/");
    is("/./a.tst", "/");
    is("b/./a.tst", "b/");
    is("b/.//./a.tst", "b/");
    is("b/c./a.tst", "b/c./");
    is("b/../a.tst", "b/../");
    is("♼/a.tst", "♼/");
}
