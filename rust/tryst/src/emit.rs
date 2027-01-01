//! A program's assembly (docs/tryst.md section 6): the memory map, the
//! start code, each function in item order, then the data its code names
//! (string literals, float literals) and the statics that hold more than
//! zeros.

use std::collections::{BTreeMap, BTreeSet, HashMap};

mod map;
mod statics;

use crate::Error;
use crate::check::Typed;
use crate::lower::mono::{self, Instance};
use crate::lower::{self, Module};
use crate::resolve::{Def, ItemId, PRELUDE};
use crate::syntax::*;

/// The bare-machine start code (R5): `_start`, which calls `main` and
/// powers off with its result, `putc` and `tryst_panic`.
pub const START: &str = include_str!("start.s");

/// The start code's functions that only a program that calls them has
/// (sections 30 and 31), so that every other stays as it was.
const START_ON_DEMAND: [(&str, &str); 2] =
    [("tryst_brk", include_str!("start_heap.s")), ("tryst_write", include_str!("start_write.s"))];

/// The data a module's code names, as assembly lines.
#[derive(Default)]
pub(crate) struct Data {
    /// What a label of the compiler's own begins with after its `.`:
    /// a section's prefix and `$`, or nothing (section 28).
    prefix: String,
    lines: Vec<String>,
    strings: HashMap<Vec<i64>, String>,
    floats: HashMap<String, String>,
}

impl Data {
    /// The label of a string literal's trytes (section 10), each emitted
    /// once. A data label starts with `.`, which no Tryst symbol does, so
    /// it never meets a function's own labels (`sym$...`), which inlining
    /// renames by that prefix.
    pub fn string(&mut self, trytes: &[i64]) -> String {
        if let Some(l) = self.strings.get(trytes) {
            return l.clone();
        }
        let label = format!(".{}tryst$str${}", self.prefix, self.strings.len() + 1);
        // An empty string still gets a tryte, so its label names one.
        let values: Vec<String> = if trytes.is_empty() {
            vec!["0".into()]
        } else {
            trytes.iter().map(i64::to_string).collect()
        };
        self.data(&label, ".tryte", &values);
        self.strings.insert(trytes.to_vec(), label.clone());
        label
    }

    /// The label of a float literal's word.
    pub fn float(&mut self, text: &str) -> String {
        if let Some(l) = self.floats.get(text) {
            return l.clone();
        }
        let label = format!(".{}tryst$flt${}", self.prefix, self.floats.len() + 1);
        self.data(&label, ".float", &[text.to_string()]);
        self.floats.insert(text.to_string(), label.clone());
        label
    }

    /// `label`, then `values` under `directive`, a dozen to a line.
    fn data(&mut self, label: &str, directive: &str, values: &[String]) {
        for (i, chunk) in values.chunks(12).enumerate() {
            let head = if i == 0 { format!("{label}:") } else { String::new() };
            self.lines.push(format!("{head:<16}{directive} {}", chunk.join(", ")));
        }
    }
}

/// The assembly symbol of a function, method, `extern fn` or static
/// (section 6): its module path and name joined by `.` (a root item's
/// name alone), a method under its type's path, an `extern fn` the
/// symbol it names. A crate's begin with its name and `$` (section 27);
/// in a section, every one the program defines begins with the prefix and
/// `$` (section 28).
pub(crate) fn symbol(t: &Typed, def: Def) -> String {
    let p = &t.program;
    match def {
        Def::Fn(id) | Def::Static(id) => match &p.items[id.0].1 {
            Item::Extern(f) => f.name.clone(),
            // The host's data, by its name as written (section 28).
            Item::Static(s) if s.init.is_none() => s.name.clone(),
            _ => t.own(&p.spelled(&p.items[id.0].0, "$")),
        },
        Def::Method(imp, idx) => {
            let Item::Impl(i) = &p.items[imp.0].1 else { unreachable!("an impl") };
            t.own(&format!("{}.{}", p.spelled(&p.items[imp.0].0, "$"), i.methods[idx].name))
        }
        other => unreachable!("only functions and statics have symbols, not {other:?}"),
    }
}

/// The symbol start.s calls: `main` in a normal build, the test runner
/// (section 11) in a test image.
const ENTRY: &str = "tryst$entry";

/// The whole program, start code first. A test image (`tests`) needs no
/// `main` and runs the tests instead of it.
pub(crate) fn module(t: &Typed, tests: bool) -> Result<String, Error> {
    let root = &t.program.root_file;
    let has_main = t.program.items.iter().zip(&t.program.meta).any(|((_, item), meta)| {
        meta.module.is_empty() && matches!(item, Item::Fn(f) if f.name == "main")
    });
    let section = t.section.is_some();
    if !has_main && !tests && !section {
        return Err(Error::new(root, 0, "a program needs `fn main()` in its root module".into()));
    }
    let mut data = Data { prefix: t.own(""), ..Data::default() };
    let mut vregs = 0;
    let mut code =
        vec![format!("# Compiled by detrytus tryst from {root}: docs/tryst.md, docs/abi.md.")];
    // A section is part of a host program, which has the start code.
    if let Some(prefix) = &t.section {
        code.push(format!("# A server section, symbols under `{prefix}$` (section 28)."));
    } else {
        code.extend([String::new(), START.trim_end().to_string()]);
    }
    code.extend([
        String::new(),
        "# Tryst functions, then their data".to_string(),
        "        .compress".to_string(),
    ]);
    // The program's functions that are not generic, which are code as
    // they stand, and the statics. The prelude's and the crates' are code
    // only where the program calls them, and data only where code names
    // them, so a program pays for none it does not use.
    let mut roots = Vec::new();
    let mut statics = Vec::new();
    let mut entries = 0;
    for (i, (_, item)) in t.program.items.iter().enumerate() {
        let id = ItemId(i);
        let own = t.program.meta[i].module != [PRELUDE] && !t.program.in_crate(id);
        match item {
            // A normal build checks tests and leaves them out (section 11).
            // A section's entries are the root's `pub fn`s, and what they
            // call is code (section 28).
            Item::Fn(f) if section => {
                let entry = own && f.public && t.program.meta[i].module.is_empty() && !f.test;
                if entry && !as_written(t, Def::Fn(id)) {
                    let file = &t.program.meta[i].file;
                    let message = format!(
                        "`{}` is a `pub fn` entry of a section, which cannot be generic: the host calls it by its symbol",
                        f.name
                    );
                    return Err(Error::new(file, f.line, message));
                }
                if entry {
                    entries += 1;
                    roots.push(Instance::plain(t, Def::Fn(id)));
                }
            }
            Item::Impl(_) if section => {}
            Item::Fn(f) if own && as_written(t, Def::Fn(id)) && (tests || !f.test) => {
                roots.push(Instance::plain(t, Def::Fn(id)));
            }
            Item::Impl(imp) if own => {
                let defs = (0..imp.methods.len()).map(|k| Def::Method(id, k));
                roots.extend(defs.filter(|&d| as_written(t, d)).map(|d| Instance::plain(t, d)));
            }
            // An `extern static` is the host's: no data here.
            Item::Static(s) if s.init.is_some() => statics.push((id, s, own)),
            _ => {}
        }
    }
    if section && entries == 0 {
        return Err(Error::new(root, 0, "a section has no entry: no `pub fn` at its root".into()));
    }
    // A generic body is code only at the instances the program's calls
    // make of it; one no call makes emits nothing.
    let rooted = roots.len();
    let nodes = mono::instances(t, roots)?;
    let syms: Vec<String> = nodes.iter().map(|n| mono::symbol(t, &n.inst)).collect();
    // Lowered callees first, so a small one is there to copy into its
    // callers.
    let mut m = Module {
        t,
        data: &mut data,
        vregs: &mut vregs,
        inlinable: BTreeMap::new(),
        inlined: 0,
        sites: call_sites(&nodes, rooted, &syms),
        helpers: BTreeSet::new(),
        reached: BTreeSet::new(),
        trap_overflow: tests,
    };
    let mut lowered: Vec<Vec<String>> = vec![Vec::new(); nodes.len()];
    for i in callees_first(&nodes) {
        let inst = &nodes[i].inst;
        let file = &t.program.meta[mono::item_of(inst.def).0].file;
        lowered[i] = lower::function(&mut m, file, inst, is_main(t, inst.def))?;
    }
    // Written out in item order, a generic item's instances where it
    // stands, in the order they were made.
    let mut order: Vec<usize> = (0..nodes.len()).collect();
    // A closure's code goes after the function it is written in.
    order.sort_by_key(|&i| (place(nodes[i].inst.def), nodes[i].inst.closure));
    let kept = named(rooted, &lowered, &syms);
    for i in order {
        code.push(String::new());
        if kept[i] {
            code.push(comment(t, &nodes[i].inst));
            code.extend(std::mem::take(&mut lowered[i]));
        } else {
            // Where it would stand, so the reader of the assembly finds
            // where the code went.
            let what = comment(t, &nodes[i].inst);
            code.push(format!("{what}: copied into every caller, as {}", syms[i]));
        }
    }
    // The helpers the code calls, which call none.
    for sym in std::mem::take(&mut m.helpers) {
        let what = if sym == lower::DIV { "division" } else { "remainder" };
        code.push(String::new());
        code.push(format!("# {sym}: DWord {what}"));
        code.extend(lower::helper(&mut m, root, sym)?);
    }
    code.push(String::new());
    // A section has no entry of its own: the host calls its `pub fn`s.
    if tests {
        code.push("# The tests, in source order".to_string());
        code.extend(run_tests(t));
    } else if !section {
        code.push("# The entry".to_string());
        code.push(format!("{ENTRY}: j     main"));
    }
    // A static of zeros is reserved by the memory map, the rest stored.
    let mut reserved = Vec::new();
    let mut reserved_at = Vec::new();
    for (id, s, own) in statics {
        // As a function is code only where called, a static of the
        // prelude or of a crate is data only where code names it: a
        // section's zeros are its own, so a crate's test disk that the
        // server never touches must not cost it.
        if !own && !m.reached.contains(&id) {
            continue;
        }
        if statics::is_zero(t, id, s) && section {
            // The host owns the memory map, so the zeros are the
            // section's own data.
            statics::zero_data(t, id, m.data);
        } else if statics::is_zero(t, id, s) {
            reserved.push((symbol(t, Def::Static(id)), t.layout(&t.statics[&id])));
            reserved_at.push((id, s));
        } else {
            statics::static_data(t, id, s, m.data)?;
        }
    }
    if !section {
        let calls =
            |sym: &str| code.iter().any(|l| !l.starts_with('#') && names_in(l).any(|w| w == sym));
        let reached = START_ON_DEMAND.iter().filter(|(sym, _)| calls(sym));
        let extra: Vec<String> =
            reached.flat_map(|(_, s)| [String::new(), s.trim_end().to_string()]).collect();
        let after = code.iter().position(|l| l == "# Tryst functions, then their data");
        let after = after.expect("the functions follow the start code") - 1;
        code.splice(after..after, extra);
        // The map goes before the start code, which places the stack and
        // the program by it.
        let map = map::lines(&reserved).map_err(|i| {
            let (id, s) = reserved_at[i];
            let file = &t.program.meta[id.0].file;
            let message = format!(
                "the zeros of `{}` leave no address for the program: it would begin past {}, the largest word",
                s.name,
                crate::types::SIZE_MOST
            );
            Error::new(file, s.line, message)
        })?;
        code.splice(1..1, map);
    }
    let mut out = code.join("\n");
    out.push('\n');
    for line in &data.lines {
        out.push_str(line);
        out.push('\n');
    }
    out.push_str("        .nocompress\n");
    if !section {
        // The first tryte past the program, which the start code measures
        // the RAM it needs by.
        out.push_str("tryst$end:\n");
    }
    Ok(out)
}

/// The test runner, defined as the entry: for each test, in source order, `test NAME ... `,
/// the test, then `ok`. A panic inside a test never returns, so the
/// ones after it do not run. It gives 0, which `_start` powers off with.
fn run_tests(t: &Typed) -> Vec<String> {
    let put = |text: &str, out: &mut Vec<String>| {
        for c in text.chars() {
            out.push(format!("        li    a0, {}", u32::from(c)));
            out.push("        call  putc".to_string());
        }
    };
    let mut out = vec![
        format!("{ENTRY}:"),
        "        addi  sp, sp, -3".to_string(),
        "        sw    ra, 0(sp)".to_string(),
    ];
    // Where a test stands in the source: the lines of its modules' `mod`
    // items from the root down, then its own line. A module's tests
    // thus run where its `mod` item stands.
    let place = |(id, f): &(ItemId, &FnDef)| {
        let module = &t.program.meta[id.0].module;
        let mut at: Vec<usize> =
            (1..=module.len()).map(|n| t.program.mod_lines[&module[..n].to_vec()]).collect();
        at.push(f.line);
        at
    };
    let mut tests: Vec<(ItemId, &FnDef)> = t
        .program
        .items
        .iter()
        .enumerate()
        // A crate's tests are its own, run when it is the program.
        .filter_map(|(i, (_, item))| match item {
            Item::Fn(f) if f.test && !t.program.in_crate(ItemId(i)) => Some((ItemId(i), f)),
            _ => None,
        })
        .collect();
    tests.sort_by_key(place);
    for (id, _) in tests {
        put(&format!("test {} ... ", t.program.items[id.0].0.join("::")), &mut out);
        out.push(format!("        call  {}", symbol(t, Def::Fn(id))));
        put("ok\n", &mut out);
    }
    out.extend([
        "        lw    ra, 0(sp)".to_string(),
        "        addi  sp, sp, 3".to_string(),
        "        li    a0, 0".to_string(),
        "        ret".to_string(),
    ]);
    out
}

/// Whether `def` is the program's `main`, in its root module.
fn is_main(t: &Typed, def: Def) -> bool {
    let Def::Fn(id) = def else { return false };
    t.program.meta[id.0].module.is_empty()
        && matches!(&t.program.items[id.0].1, Item::Fn(f) if f.name == "main")
}

/// Where `def` stands in the source: its item, then its place there.
fn place(def: Def) -> (usize, usize) {
    match def {
        Def::Fn(id) => (id.0, 0),
        Def::Method(id, k) => (id.0, k),
        Def::TraitMethod(id, j) => (id.0, j as usize),
        other => unreachable!("a function, not {other:?}"),
    }
}

/// Whether `def` is code as it stands: it is not generic and takes no
/// `Order`, which makes an instance per value (ruling E).
fn as_written(t: &Typed, def: Def) -> bool {
    !t.generic_body(def) && mono::order_params(t, def).is_empty()
}

/// The comment before an instance's code: its name, or its symbol when
/// it is a method or generic, and where it is written.
fn comment(t: &Typed, inst: &Instance) -> String {
    let id = mono::item_of(inst.def);
    let file = &t.program.meta[id.0].file;
    if let Some(c) = inst.closure {
        let line = t.adts.closures[c.0 as usize].line;
        return format!("# closure {}, {file}:{line}", mono::symbol(t, inst));
    }
    if inst.drops {
        return format!("# {}: drops a value", mono::symbol(t, inst));
    }
    let line = mono::body(t, inst.def).expect("an instance has a body").line;
    match (&t.program.items[id.0].1, inst.types.is_empty() && inst.orders.is_empty()) {
        (Item::Fn(f), true) => format!("# fn {}, {file}:{line}", f.name),
        _ => format!("# fn {}, {file}:{line}", mono::symbol(t, inst)),
    }
}

/// How many calls of each instance the code makes, by symbol. A root
/// counts as called from outside too: the host, the start code or the
/// test runner may call it, and a program's own functions are code
/// whether called or not, so no copy of one ever stands in for it.
fn call_sites(nodes: &[mono::Node], rooted: usize, syms: &[String]) -> HashMap<String, usize> {
    let mut sites: HashMap<String, usize> = HashMap::new();
    for (i, n) in nodes.iter().enumerate() {
        if i < rooted {
            *sites.entry(syms[i].clone()).or_default() += 2;
        }
        for &c in &n.calls {
            *sites.entry(syms[c].clone()).or_default() += 1;
        }
    }
    sites
}

/// The names in a line of assembly.
fn names_in(line: &str) -> impl Iterator<Item = &str> {
    line.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '$' | '.')))
}

/// Which instances are written out: the roots, and those that code
/// written out names. One every caller holds a copy of is named by none
/// and left out, its calls the copies' to make (section 27: a crate's
/// and the prelude's functions are code only where something calls them).
fn named(rooted: usize, lowered: &[Vec<String>], syms: &[String]) -> Vec<bool> {
    let index: HashMap<&str, usize> =
        syms.iter().enumerate().map(|(i, s)| (s.as_str(), i)).collect();
    let mut keep = vec![false; syms.len()];
    let mut todo: Vec<usize> = (0..rooted).collect();
    keep[..rooted].fill(true);
    while let Some(i) = todo.pop() {
        let words = lowered[i].iter().flat_map(|l| names_in(l));
        for w in words {
            if let Some(&k) = index.get(w)
                && !std::mem::replace(&mut keep[k], true)
            {
                todo.push(k);
            }
        }
    }
    keep
}

/// The indices of `nodes` in an order where each instance comes after the
/// ones it calls, unless they call it back (recursion). A depth-first
/// walk of the calls with a stack of its own, so a long chain of calls
/// costs no host stack.
fn callees_first(nodes: &[mono::Node]) -> Vec<usize> {
    let mut seen = vec![false; nodes.len()];
    let mut order = Vec::with_capacity(nodes.len());
    for start in 0..nodes.len() {
        if seen[start] {
            continue;
        }
        seen[start] = true;
        // Each entry: an instance and how many of its calls are walked.
        let mut stack = vec![(start, 0)];
        while let Some((i, next)) = stack.last_mut() {
            if let Some(&c) = nodes[*i].calls.get(*next) {
                *next += 1;
                if !seen[c] {
                    seen[c] = true;
                    stack.push((c, 0));
                }
            } else {
                order.push(*i);
                stack.pop();
            }
        }
    }
    order
}
