//! The checker in Tryst (`tryst/compiler/check`), as far as there is one,
//! held to the Rust one: what every struct and enum holds and derives and
//! how large it is, what type each `impl` is for, the constants, bounds
//! and what every function takes and gives.
//!
//! The Rust looks at more, and in between: what it refuses that the Tryst
//! takes is counted, and the lists in types.txt say what it must refuse.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use detrytus_tryst::check::{FromParam, Typed, check};
use detrytus_tryst::load::files;
use detrytus_tryst::resolve::{Def, ItemId, resolve};
use detrytus_tryst::syntax::{ExprId, Item, TraitItem};
use detrytus_tryst::types::{Derived, Field, Ty, missing, name};

use super::bare::*;
use super::names::places;
use super::programs::*;
use super::{cases, with_stack};

/// What the Rust finds of a program.
enum Found {
    /// It is refused before its types are looked at.
    Unread(String),
    Refused(String),
    /// What it has of each item, and the type of each node.
    Typed(String, BTreeMap<u32, String>),
}

fn found(root: &Path, crates: &[(String, PathBuf)], library: &Library) -> Found {
    let mut modules = match files(root, crates) {
        Ok(modules) => modules,
        Err(e) => return Found::Unread(format!("{e}\n").replace(" (os error 2)", "")),
    };
    put_library(&mut modules, library);
    let places = places(&modules);
    let program = match resolve(modules, crates.iter().map(|(name, _)| name.clone()).collect()) {
        Ok(p) => p,
        Err(e) => return Found::Unread(format!("{e}\n")),
    };
    match with_stack(|| check(program)) {
        Ok(t) => {
            let types = t.types.iter().map(|(ExprId(n), ty)| (*n, name(ty, &t.program)));
            Found::Typed(items(&t, &places), types.collect())
        }
        Err(e) => Found::Refused(format!("{e}\n")),
    }
}

fn items(t: &Typed, places: &[(usize, usize)]) -> String {
    let mut out = String::new();
    for (i, (_, item)) in t.program.items.iter().enumerate() {
        let (id, at) = (ItemId(i), places[i].0);
        match item {
            Item::Struct(_) => adt(t, id, at, std::slice::from_ref(&t.adts.structs[&id]), &mut out),
            Item::Enum(_) => adt(t, id, at, &t.adts.enums[&id], &mut out),
            Item::Impl(_) => {
                write!(out, "{at}: {}", name(&t.impl_self[&id], &t.program)).unwrap();
                for (n, ty) in t.impl_assoc.get(&id).into_iter().flatten() {
                    write!(out, " {n}={}", name(ty, &t.program)).unwrap();
                }
                out.push('\n');
                signatures(t, at, (0..).map(|k| Def::Method(id, k)), &mut out);
            }
            Item::Fn(_) | Item::Extern(_) => {
                signatures(t, at, std::iter::once(Def::Fn(id)), &mut out);
            }
            Item::Trait(of) => {
                let fns = (of.items.iter().enumerate())
                    .filter(|(_, i)| matches!(i, TraitItem::Fn(_)))
                    .map(|(j, _)| Def::TraitMethod(id, j as u32));
                signatures(t, at, fns, &mut out);
            }
            Item::Const(_) => match t.consts.get(&id) {
                Some(v) => writeln!(out, "{at}: {v}").unwrap(),
                None => writeln!(out, "{at}: Float").unwrap(),
            },
            _ => {}
        }
    }
    out
}

/// What functions take, give and view: a parameter's place, -2 for `self`,
/// or -1.
fn signatures(t: &Typed, at: usize, fns: impl Iterator<Item = Def>, out: &mut String) {
    for s in fns.map_while(|d| t.sigs.get(&d)) {
        let params: String = s.params.iter().map(|p| name(&p.ty, &t.program) + ";").collect();
        let views = match s.from {
            Some(FromParam::Param(n)) => n as i64,
            Some(FromParam::Receiver) => -2,
            None => -1,
        };
        writeln!(out, "{at}: {}({params}) {} {views}", s.name, name(&s.ret, &t.program)).unwrap();
    }
}

fn adt(t: &Typed, id: ItemId, at: usize, variants: &[Vec<Field>], out: &mut String) {
    write!(out, "{at}:").unwrap();
    for v in variants {
        let fields: String = v.iter().map(|f| name(&f.ty, &t.program) + ";").collect();
        write!(out, " [{fields}]").unwrap();
    }
    for d in t.derives.get(&id).into_iter().flatten() {
        write!(out, " {}", d.name()).unwrap();
    }
    let count = t.program.type_params.get(&id).map_or(0, Vec::len) as u32;
    let ty = Ty::Adt(id, (0..count).map(|i| Ty::Param(id, i)).collect());
    for d in Derived::ALL {
        if let Some(part) = missing(&ty, d, &t.derives, &|_, _| false) {
            write!(out, " -{}", name(&part, &t.program)).unwrap();
        }
    }
    match t.try_layout(&ty) {
        Ok(l) => write!(out, " {} {}", l.size, l.word_aligned).unwrap(),
        Err(_) => out.push_str(" no size"),
    }
    out.push_str(if t.holds_borrow(&ty) { " borrow\n" } else { "\n" });
}

/// The real library with nothing in its functions, but for each `const
/// fn`'s literal: most of what it takes to read it is there.
fn bodiless() -> Vec<(&'static str, String)> {
    whole().into_iter().map(|(file, text)| (file, emptied(&text))).collect()
}

fn emptied(source: &str) -> String {
    let mut out = String::new();
    // In how many braces this is, those of a body left out.
    let (mut depth, mut body) = (0, None);
    let mut head = String::new();
    for line in source.lines() {
        // No string or character of the library's has one brace alone.
        let code = line.split_once("//").map_or(line, |(code, _)| code);
        let (opened, closed) = (code.matches('{').count(), code.matches('}').count());
        if body.is_none() {
            head.push_str(code);
            head.push('\n');
            let is_fn = head.trim_start().trim_start_matches("pub ").starts_with("fn ");
            if is_fn && opened > 0 {
                out.push_str(head.split_once(" {").unwrap().0);
                out.push_str(" { panic(\"\") }\n");
                body = Some(depth);
                head.clear();
            } else if !is_fn || code.trim_end().ends_with(';') {
                out.push_str(&head);
                head.clear();
            }
        }
        depth += opened;
        depth -= closed;
        if body == Some(depth) {
            body = None;
        }
    }
    out
}

/// What came of one program.
#[derive(Debug, Clone, PartialEq)]
enum Came {
    Unread,
    /// Alike, but for so many nodes that only the Rust gives a type.
    Same(usize),
    /// Both refuse it, for the same.
    Refused(String),
    /// Only the Rust does, or for something else, which its passes the
    /// Tryst has not yet give.
    Later {
        rust: String,
        tryst: Option<String>,
    },
}

struct Cost {
    /// To load a program, resolve its names and check its types.
    steps: Vec<u64>,
    heap: u64,
}

fn compare(cases: &[Case], library: &Library) -> Result<(Vec<Came>, Cost), String> {
    let (text, want) = run_all(3, cases, library, |r, c| found(r, c, library))?;
    let mut got = text.as_str();
    let (mut came, mut steps) = (Vec::new(), Vec::new());
    for (case, want) in cases.iter().zip(want) {
        // A program of nothing has no lines.
        let end = if got.starts_with("= ") { 0 } else { got.find("\n= ").ok_or("no end")? + 1 };
        let (here, rest) = got.split_at(end);
        let (cost, rest) = rest[2..].split_once('\n').ok_or("no steps")?;
        steps = cost.split(' ').map(|n| n.parse().unwrap()).collect();
        got = rest;
        let wrong = |got: &str, want: &str| {
            Err(format!("Tryst has\n{got}\nand Rust\n{want}\nof {:?}", case.files))
        };
        // The items' lines have a `:` after the first number.
        let refused = (!here.starts_with(|c: char| c.is_ascii_digit())).then(|| here.to_string());
        came.push(match (refused, want) {
            (_, Found::Unread(e)) if e == here => Came::Unread,
            (_, Found::Unread(e)) => return wrong(here, &e),
            (Some(e), Found::Refused(want)) if e == want => Came::Refused(e),
            (tryst, Found::Refused(rust)) => Came::Later { rust, tryst },
            (Some(e), Found::Typed(..)) => return wrong(&e, "no error"),
            (None, Found::Typed(items, types)) => {
                let Some(nodes) = here.strip_prefix(items.as_str()) else {
                    let differ = here.lines().zip(items.lines()).find(|(g, w)| g != w);
                    let (g, w) = differ.unwrap_or(("other lines", ""));
                    return wrong(g, w);
                };
                let mut untyped = types.len();
                for line in nodes.lines() {
                    let (n, ty) = line.split_once(' ').ok_or("no node")?;
                    let want = types.get(&n.parse().map_err(|_| format!("no node: {line}"))?);
                    if want.is_none_or(|w| w != ty) {
                        return wrong(line, want.map_or("nothing", |w| w));
                    }
                    untyped -= 1;
                }
                Came::Same(untyped)
            }
        });
    }
    let heap = got.strip_prefix("heap ").and_then(|h| h.parse().ok()).ok_or("no heap")?;
    Ok((came, Cost { steps, heap }))
}

/// The sources of the compiler's own tests, where they declare types or
/// constants.
#[test]
#[ignore = "takes the cases TRYST_CASES kept, from CASES"]
fn every_programs_types() {
    // The others have no types of their own, and only functions.
    let declares =
        |c: &&String| ["struct ", "enum ", "impl", "const "].iter().any(|w| c.contains(w));
    let all: Vec<Case> = cases().iter().filter(declares).filter_map(|c| Case::kept(c)).collect();
    let library = bodiless();
    let (came, wrong) = (Mutex::new(Vec::new()), Mutex::new(Vec::new()));
    each(&all.chunks(20).collect::<Vec<_>>(), |run| match compare(run, &library) {
        Ok((c, _)) => came.lock().unwrap().extend(c),
        Err(e) => wrong.lock().unwrap().push(e),
    });
    let wrong = wrong.into_inner().unwrap();
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong[..wrong.len().min(8)].join("\n\n")
    );
    let mut later: HashMap<String, usize> = HashMap::new();
    let (mut same, mut refused, mut other) = (0, 0, 0);
    for c in came.into_inner().unwrap() {
        match c {
            Came::Unread => {}
            Came::Same(_) => same += 1,
            Came::Refused(_) => refused += 1,
            Came::Later { rust, tryst } => {
                if let Some(t) = tryst {
                    other += 1;
                    println!("Tryst: {t}Rust: {rust}");
                }
                let why = rust.split_once(": ").map_or("", |(_, why)| why);
                *later.entry(why.chars().filter(|c| !c.is_ascii_digit()).collect()).or_default() +=
                    1;
            }
        }
    }
    let mut later: Vec<_> = later.into_iter().collect();
    later.sort();
    for (why, n) in &later {
        print!("later {n}: {why}");
    }
    println!(
        "{} programs: {same} alike, {refused} refused alike, {other} for another reason",
        all.len()
    );
    // The Rust looks at all this half does before anything else.
    assert_eq!(other, 0);
}

/// The names the checker knows, with next to nothing in them.
fn small() -> Vec<(&'static str, String)> {
    let text = |file| match file {
        "prelude.tst" => {
            "use Option::None;\nuse Option::Some;\npub enum Option[T] { None, Some(T) }
             pub enum Order { Relaxed, SeqCst }
             pub trait Copy {}\npub trait Clone {}\npub trait Eq {}\npub trait Ord {}
             pub trait Sync {}\npub trait Drop { fn drop(inout self); }"
        }
        "library/vec.tst" => {
            "pub struct Vec[T] { at: *mut T, len: Word }\npub struct Box[T] { at: *mut T }"
        }
        "library/string.tst" => "pub struct String { all: Vec[Tryte] }",
        _ => "",
    };
    whole().into_iter().map(|(file, _)| (file, text(file).to_string())).collect()
}

/// Compares the programs of one part of types.txt; `good` says what should
/// come of each.
fn types_of(part: &str, good: impl Fn(&Case, &Came) -> bool + Sync) {
    let library = small();
    let cases = listed_in(include_str!("types.txt"), part);
    let wrong = Mutex::new(String::new());
    each(&cases.chunks(cases.len().div_ceil(8)).collect::<Vec<_>>(), |cases| {
        match compare(cases, &library) {
            Ok((came, _)) => {
                for (case, c) in cases.iter().zip(came).filter(|(case, c)| !good(case, c)) {
                    writeln!(wrong.lock().unwrap(), "{c:?}\n  {:?}", case.files).unwrap();
                }
            }
            Err(e) => writeln!(wrong.lock().unwrap(), "{e}").unwrap(),
        }
    });
    let wrong = wrong.into_inner().unwrap();
    assert!(wrong.is_empty(), "{wrong}");
}

/// Each way a type or a constant can be wrong.
#[test]
fn refused_types() {
    types_of("refused", |_, c| matches!(c, Came::Refused(_)));
}

/// And what comes close, or tells the checker from one with a mistake.
/// Without functions every node has its type.
#[test]
fn taken_types() {
    types_of("taken", |case, c| match c {
        Came::Same(untyped) => *untyped == 0 || case.files.iter().any(|f| f.1.contains("fn ")),
        _ => false,
    });
}

/// Every operator at the edges of each width, where both sides are
/// constants of their own.
#[test]
fn operators_at_the_edges() {
    let most = |trits| (3i128.pow(trits) - 1) / 2;
    let mut cases = Vec::new();
    for (ty, trits) in [("Trit", 1), ("Tryte", 9), ("Word", 27), ("DWord", 54)] {
        let most = most(trits);
        let mut values = vec![0, 1, 2, 5, most / 2, most / 2 + 1, most - 1, most];
        values.retain(|v| *v <= most);
        values.dedup();
        values = values.iter().flat_map(|v| [*v, -v]).collect();
        let mut text = String::new();
        for (i, v) in values.iter().enumerate() {
            let value = match (ty, v) {
                ("Trit", v) => ["Trit::Neg", "Trit::Zero", "Trit::Pos"][(v + 1) as usize].into(),
                _ => v.to_string(),
            };
            writeln!(text, "const V{i}: {ty} = {value};\nconst N{i}: {ty} = -V{i};").unwrap();
            for to in ["Trit", "Tryte", "Word", "DWord"] {
                writeln!(text, "const C{i}{to}: {to} = V{i} as {to};").unwrap();
            }
        }
        let same = ["+", "-", "*", "/", "%"].map(|op| (op, ty));
        let other = [("&", ty), ("|", ty), ("<=>", "Trit")];
        let compared = ["==", "!=", "<", "<=", ">", ">="].map(|op| (op, "bool"));
        let all = same.iter().filter(|_| trits > 1).chain(&other).chain(&compared);
        for (n, (op, gives)) in all.enumerate() {
            for (i, a) in values.iter().enumerate() {
                for (j, b) in values.iter().enumerate() {
                    if *b != 0 || !["/", "%"].contains(op) {
                        writeln!(text, "const R{n}_{i}_{j}: {gives} = V{i} {op} V{j}; // {a} {b}")
                            .unwrap();
                    }
                }
            }
        }
        if trits > 1 {
            let t = i128::from(trits);
            for (i, _) in values.iter().enumerate() {
                for by in [0, 1, 2, t - 1, t, t + 1, 2 * t, most_of_a_word()] {
                    for (name, by) in [("P", by), ("M", -by)] {
                        let k = by.abs();
                        writeln!(text, "const L{i}{name}{k}: {ty} = V{i} << {by};").unwrap();
                        writeln!(text, "const S{i}{name}{k}: {ty} = V{i} >> {by};").unwrap();
                    }
                }
            }
        }
        cases.push(Case::of(&[("main.tst", &text)], &[]));
    }
    let library = small();
    each(&cases, |case| {
        let (came, _) = compare(std::slice::from_ref(case), &library)
            .unwrap_or_else(|e| panic!("{}", &e[..e.len().min(300)]));
        assert!(matches!(came[..], [Came::Same(_)]), "{came:?}");
    });
}

fn most_of_a_word() -> i128 {
    (3i128.pow(27) - 1) / 2
}

/// Types and constants as deep as a tree may be, chains of them, and a
/// type met again and again at larger arguments.
#[test]
#[ignore = "slow without optimisation"]
fn deep_types() {
    let good = |text: String| (Case::of(&[("main.tst", &text)], &[]), true);
    let bad = |text: String| (Case::of(&[("main.tst", &text)], &[]), false);
    let field = |open, close| {
        let text = |ty: &str| {
            format!(
                "struct S[T] {{ a: {ty}, t: T }}\nstruct R {{ r: S[R2] }}\n#[derive(Eq)]\nstruct R2 {{ a: {ty} }}"
            )
        };
        deepest(open, "Word", close, text).replace("S[R2]", "S[Word]")
    };
    let value = |ty: &str, open, mid, close| {
        deepest(open, mid, close, |v| format!("const A: {ty} = {v};\nconst B: Word = 2;"))
    };
    let links = |n: usize, link: &dyn Fn(usize) -> String| -> String {
        (0..n).map(|i| link(i) + "\n").collect()
    };
    let holds = "struct W[T] { t: T }";
    let names = "struct W[T] { t: *mut T }";
    let nested = |wrap: &str, arg: &str, n: usize| {
        let link = |i| format!("struct S{i}[T] {{ s: W[S{}[{arg}]] }}", i + 1);
        format!("{wrap}\n{}struct S{n}[T] {{ t: *mut T }}", links(n, &link))
    };
    // A bound met through as many `impl`s as there are levels.
    let bounded = |n: usize| {
        let ty = format!("{}Word{}", "Option[".repeat(n), "]".repeat(n));
        format!(
            "trait T {{}}\nimpl T for Word {{}}\nimpl[X: T] T for Option[X] {{}}\nstruct G[X: T] {{ x: X }}\nstruct S {{ g: G[{ty}] }}"
        )
    };
    let copied = |last: &str| {
        let text = |ty: &str| format!("struct G[X: Copy] {{ x: X }}\nstruct S {{ g: G[{ty}] }}");
        deepest("(", last, ", Word)", text)
    };
    let given = |text: fn(&str) -> String| deepest("(", "Word", ", Word)", text);
    let constant = |next: usize| format!("const K{}: Word = K{next} + 1;", next - 1);
    let in_cast = |next: usize| {
        let sum = " + 1".repeat(900);
        format!("const K{}: Word = (0 as *const [Word; K{next}]) as Word{sum};", next - 1)
    };
    let all: Vec<(Case, bool)> = [
        good(field("[", "; 1]")),
        good(field("*mut ", "")),
        good(field("(", ", Tryte)")),
        good(value("Word", "", "B", " + B")),
        good(value("Word", "B + (", "B", ")")),
        good(value("Word", "-", "B", "")),
        good(value("bool", "true || (", "true", ")")),
        good(value("Word", "", "B", " as Tryte as Word")),
        good(value("Word", "(0 as *const [Word; ", "B", "]) as Word")),
        good(value("Word", "(0 as *const ", "Word", ") as Word")),
        good(links(3000, &|i| constant(i + 1)) + "const K3000: Word = 1;"),
        good(links(20, &|i| in_cast(i + 1)) + "const K20: Word = 1;"),
        bad(links(3000, &|i| constant(i + 1)) + "const K3000: Word = K0;"),
        good(
            links(250, &|i| format!("struct S{i} {{ s: S{}, t: Tryte }}", i + 1))
                + "struct S250 {}",
        ),
        bad(links(250, &|i| format!("struct S{i} {{ s: S{} }}", i + 1)) + "struct S250 { s: S0 }"),
        good(
            links(250, &|i| format!("#[derive(Eq)]\nstruct S{i}[T] {{ s: S{}[T], t: T }}", i + 1))
                + "#[derive(Eq)]\nstruct S250[T] { t: T }",
        ),
        good(
            links(14, &|i| format!("struct S{i}[T] {{ s: S{}[(T, T)] }}", i + 1))
                + "struct S14[T] { t: *mut T }",
        ),
        good(
            links(63, &|i| format!("struct S{i}[T] {{ s: S{}[Option[T]] }}", i + 1))
                + "struct S63[T] { t: *mut T }",
        ),
        good(bounded(64)),
        bad(bounded(65)),
        good(copied("Word")),
        bad(copied("String")),
        // What functions take and give, and an `impl`'s against its trait's.
        good(given(|ty| format!("extern fn f(sink a: {ty}) -> {ty};"))),
        good(given(|ty| {
            format!("trait T {{ fn f[F: Fn(Self, {ty})](a: {ty}); }}\nimpl T for Word {{ fn f[F: Fn(Word, {ty})](a: {ty}) {{}} }}")
        })),
        good(given(|ty| {
            format!("struct G[F: Fn({ty})] {{ f: F }}\nstruct S[F: Fn({ty})] {{ g: G[F] }}")
        })),
        // A type inside itself at larger arguments, 64 times and once more.
        good(nested(holds, "(T, Word)", 65)),
        bad(nested(holds, "(T, Word)", 66)),
        good(nested(names, "(T, Word)", 65)),
        bad(nested(names, "(T, Word)", 66)),
        // At arguments no larger, or not inside itself, as often as it may.
        good(nested(holds, "T", 70)),
        good(nested(names, "T", 70)),
        good(
            links(70, &|i| format!("struct S{i}[T] {{ s: S{}[(T, Word)] }}", i + 1))
                + "struct S70[T] { t: *mut T }",
        ),
        good(format!("{names}\nstruct S {{ {} }}", {
            let field = |i| format!("f{i}: W[{}Word{}], ", "(".repeat(i), ", Word)".repeat(i));
            (0..70).map(field).collect::<String>()
        })),
    ]
    .into();
    let library = small();
    each(&all, |(case, good)| {
        let (came, cost) = compare(std::slice::from_ref(case), &library)
            .unwrap_or_else(|e| panic!("{}", &e[..e.len().min(300)]));
        let text = &case.files[0].1[..60.min(case.files[0].1.len())];
        println!("{:?} steps, {} trytes: {text}", cost.steps, cost.heap);
        match &came[0] {
            Came::Same(_) => assert!(good, "{text}"),
            Came::Refused(e) => assert!(!good, "{e}: {text}"),
            other => panic!("{other:?}: {text}"),
        }
    });
}

/// Good programs with a name or two in another's place.
#[test]
#[ignore = "slow without optimisation"]
fn many_mistyped() {
    let all = misnamed(&listed_in(include_str!("types.txt"), "taken"), 4000);
    let library = small();
    let count = Mutex::new([0; 4]);
    each(&all.chunks(50).collect::<Vec<_>>(), |run| {
        let (came, _) = compare(run, &library).unwrap_or_else(|e| panic!("{e}"));
        for (c, case) in came.iter().zip(*run) {
            let i = match c {
                Came::Unread => 0,
                Came::Same(_) => 1,
                Came::Refused(_) => 2,
                Came::Later { rust, tryst: None } => {
                    println!("{rust}  {:?}", case.files);
                    3
                }
                other => panic!("{other:?}\n{:?}", case.files),
            };
            count.lock().unwrap()[i] += 1;
        }
    });
    let count = count.into_inner().unwrap();
    println!("{count:?}: unread, alike, refused alike, refused by the Rust alone");
}

/// The assembler, and the compiler itself.
#[test]
#[ignore = "slow without optimisation"]
fn the_repositorys_types() {
    for case in &own_programs() {
        let (came, cost) =
            compare(std::slice::from_ref(case), &whole()).unwrap_or_else(|e| panic!("{e}"));
        assert!(matches!(came[..], [Came::Same(_)]), "{came:?}");
        println!("{}: {:?} steps, {} trytes", case.root, cost.steps, cost.heap);
    }
}
