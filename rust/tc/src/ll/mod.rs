//! `detrytus ll`: LLVM IR, as rustc writes it for a 32-bit target, into
//! detrytus assembly through the same back end as Trice (docs/rust.md).
//!
//! The whole program is translated at once: the modules given (a
//! program's crate and `core`, say) are read together, and only what
//! `main` reaches is lowered, so core's many functions cost nothing
//! unless used. Names no module defines are left to the assembly the
//! output includes: the start code, `memcpy` and friends, system calls.

mod ir;
mod lower;

use std::path::Path;

use crate::{Error, Output};

fn read(paths: &[&Path]) -> Result<(ir::Module, String), Error> {
    let mut m = ir::Module::default();
    let mut shown = Vec::new();
    for (k, p) in paths.iter().enumerate() {
        let name = p.display().to_string();
        let text = std::fs::read_to_string(p).map_err(|e| {
            Error::new(&name, 0, format!("cannot read it: {}", e.kind().to_string().to_lowercase()))
        })?;
        ir::parse(&text, &name, k, &mut m)?;
        shown.push(name);
    }
    Ok((m, shown.join(", ")))
}

/// How a translation differs from the default, which suits a user
/// program.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// Pointers are signed addresses, two's complement in memory and in
    /// integers, so an address below 0 can be one (docs/rust.md,
    /// Pointers). A kernel needs it; a program running above 0 does not.
    pub signed_pointers: bool,
    /// The functions to keep, and what they reach; `main` when empty. A
    /// kernel has no `main` but entry points its assembly calls.
    ///
    /// The roots are also the calling-convention boundary: assembly may
    /// call only a root. Every other function may take an `i64` as one
    /// register (#123), which assembly does not know to pass.
    pub roots: Vec<String>,
    /// The sections for code and for data, by name: code that keeps
    /// its data apart (a kernel's pages) names two the including
    /// assembly has placed. The output ends back in the code section.
    pub sections: Option<(String, String)>,
    /// Refuse code that would use the binary floating point coprocessor
    /// (docs/platform.md, page −15): a system that does not map it, and
    /// has the machine's own ternary floats instead, wants a build error
    /// rather than a page fault (docs/rust.md, Floating point).
    pub no_binary_float: bool,
}

/// Translate the LLVM IR modules at `paths` into one assembly file that
/// includes `includes` first (paths as `.include` should name them).
pub fn translate(paths: &[&Path], includes: &[String]) -> Result<Output, Error> {
    translate_with(paths, includes, &Options::default())
}

/// `translate`, with `options`.
pub fn translate_with(
    paths: &[&Path],
    includes: &[String],
    options: &Options,
) -> Result<Output, Error> {
    let (mut m, shown) = read(paths)?;
    with_float(&mut m)?;
    translate_module(&m, &shown, includes, options)
}

/// Add the floating-point functions (lower/float.ll) to a module: what
/// it defines and the module does not, each with its IR text, as for
/// the module's own (a diagnostic quotes it). Only what the program
/// calls is lowered, so a program without floating point pays nothing.
fn with_float(m: &mut ir::Module) -> Result<(), Error> {
    let mut fm = ir::Module::default();
    // Its own private names get a suffix of their own (ir::parse).
    ir::parse(lower::FLOAT_IR, FLOAT_FILE, 999, &mut fm)?;
    let mut source = std::mem::take(&mut fm.source);
    let mut text = |kind: char, name: &String| {
        if let Some(t) = source.remove(&(kind, name.clone())) {
            m.source.entry((kind, name.clone())).or_insert(t);
        }
    };
    for (k, v) in fm.funcs {
        if !m.funcs.contains_key(&k) && !m.aliases.contains_key(&k) {
            text('f', &k);
            m.decls.remove(&k);
            m.funcs.insert(k, v);
        }
    }
    for (k, v) in fm.aliases {
        if !m.funcs.contains_key(&k) && !m.aliases.contains_key(&k) {
            text('a', &k);
            m.decls.remove(&k);
            m.aliases.insert(k, v);
        }
    }
    for (k, v) in fm.globals {
        text('g', &k);
        m.globals.entry(k).or_insert(v);
    }
    for (k, v) in fm.types {
        text('t', &k);
        m.types.entry(k).or_insert(v);
    }
    for d in fm.decls {
        if !m.funcs.contains_key(&d) && !m.aliases.contains_key(&d) {
            text('d', &d);
            m.decls.insert(d);
        }
    }
    Ok(())
}

/// The part of the modules at `paths` that `roots` (usually `main`)
/// reach, as one LLVM IR module: what a test needs of core, without
/// the rest of it.
pub fn prune(paths: &[&Path], roots: &[&str]) -> Result<String, Error> {
    let (m, shown) = read(paths)?;
    for r in roots {
        if !m.funcs.contains_key(*r) && !m.aliases.contains_key(*r) {
            return Err(Error::new(&shown, 0, format!("no function {r}")));
        }
    }
    let low = lower::Lower::new(&m);
    let (funcs, globals, external) = low.reachable(roots);
    let mut body = Vec::new();
    for g in &globals {
        body.push(m.source[&('g', g.clone())].clone());
    }
    for f in &funcs {
        body.push(String::new());
        body.push(m.source[&('f', f.clone())].clone());
    }
    let mut text = body.join("\n");
    // The aliases the text names.
    let mut aliases: Vec<&String> = m.aliases.keys().collect();
    aliases.sort();
    let mut lines = Vec::new();
    for a in aliases {
        let at = format!("@{a}");
        if roots.contains(&a.as_str())
            || text.match_indices(&at).any(|(i, _)| {
                !text[i + at.len()..]
                    .starts_with(|c: char| c.is_alphanumeric() || "._$-".contains(c))
            })
        {
            lines.push(m.source[&('a', a.clone())].clone());
        }
    }
    if !lines.is_empty() {
        text = format!("{}\n{text}", lines.join("\n"));
    }
    // Declarations of what is used but not defined, intrinsics included.
    let mut decls: Vec<&String> = m
        .decls
        .iter()
        .filter(|d| {
            external.contains_key(*d)
                || ((d.starts_with("llvm.") || d.starts_with("detrytus."))
                    && text.contains(&format!("@{d}(")))
        })
        .collect();
    decls.sort();
    let mut tail = vec![String::new()];
    for d in decls {
        tail.push(m.source[&('d', d.clone())].clone());
    }
    // The named types the text uses, and the types they use.
    let mut names: Vec<&String> = m.types.keys().collect();
    names.sort();
    let mut types: Vec<String> = Vec::new();
    let mut scan = text.clone() + &tail.join("\n");
    loop {
        let before = types.len();
        for n in &names {
            let line = &m.source[&('t', (*n).clone())];
            let quoted = format!("%\"{n}\"");
            let bare = format!("%{n}");
            let used = scan.contains(&quoted)
                || scan.match_indices(&bare).any(|(i, _)| {
                    !scan[i + bare.len()..]
                        .starts_with(|c: char| c.is_alphanumeric() || "._$-".contains(c))
                });
            if used && !types.contains(line) {
                types.push(line.clone());
                scan.push_str(line);
            }
        }
        if types.len() == before {
            break;
        }
    }
    types.sort();
    text = format!(
        "; Pruned by detrytus ll from {shown}: what {} reach{}.\n{}\n{text}\n{}\n",
        if roots.len() == 1 { roots[0] } else { "the roots given" },
        if roots.len() == 1 { "es" } else { "" },
        types.join("\n"),
        tail.join("\n")
    );
    Ok(text)
}

/// The file lower/float.ll's functions come from (`with_float`).
const FLOAT_FILE: &str = "lower/float.ll";

/// `--no-binary-float`: an error for the first of `funcs`, the functions
/// to be emitted, that would use the binary floating point coprocessor.
/// Only `Op::Fpu` reaches the device (lowered to the page −15
/// registers), whether parsed from a float operation in the function or
/// in a lower/float.ll function it calls. A function the roots do not
/// reach is not emitted, so its floats cannot run and are no error.
fn refuse_binary_float(m: &ir::Module, funcs: &[String]) -> Result<(), Error> {
    let instrs = |f: &str| m.funcs[f].blocks.iter().flat_map(|b| &b.instrs);
    fn callee(i: &ir::Instr) -> Option<&str> {
        match &i.op {
            ir::Op::Call { callee: ir::Val::Const(ir::Const::Global(g)), .. } => Some(g),
            _ => None,
        }
    }
    let is_fpu = |i: &ir::Instr| matches!(i.op, ir::Op::Fpu { .. });
    // The float library's functions that reach the device, directly or
    // through another of them.
    let library: Vec<&str> =
        funcs.iter().map(String::as_str).filter(|f| m.funcs[*f].file == FLOAT_FILE).collect();
    let mut device: Vec<&str> = library.iter().copied().filter(|f| instrs(f).any(is_fpu)).collect();
    loop {
        let more: Vec<&str> = library
            .iter()
            .copied()
            .filter(|f| !device.contains(f))
            .filter(|f| instrs(f).filter_map(callee).any(|g| device.contains(&g)))
            .collect();
        if more.is_empty() {
            break;
        }
        device.extend(more);
    }
    let refuse = |f: &ir::Function, i: &ir::Instr, why: String| {
        // The IR line the operation came from, as the source has it.
        let text = m.source[&('f', f.name.clone())]
            .lines()
            .nth(i.line.saturating_sub(f.line))
            .map_or("", str::trim);
        Error::new(&f.file, i.line, format!("@{}: {why} (--no-binary-float): {text}", f.name))
    };
    const USES: &str = "uses the binary floating point coprocessor";
    for name in funcs.iter().filter(|f| m.funcs[*f].file != FLOAT_FILE) {
        let f = &m.funcs[name];
        for i in instrs(name) {
            if is_fpu(i) {
                return Err(refuse(f, i, USES.into()));
            }
            if let Some(g) = callee(i).filter(|g| device.contains(g)) {
                let why = format!("calls @{g} ({FLOAT_FILE}), which {USES}");
                return Err(refuse(f, i, why));
            }
        }
    }
    // Reached some other way (an address taken, say): the function itself.
    if let Some(name) = device.first() {
        let f = &m.funcs[*name];
        let i = instrs(name).find(|i| is_fpu(i)).or_else(|| instrs(name).next());
        if let Some(i) = i {
            return Err(refuse(f, i, USES.into()));
        }
    }
    Ok(())
}

/// Translate LLVM IR given as text, for tests.
pub fn translate_text(text: &str, includes: &[String]) -> Result<Output, Error> {
    translate_text_with(text, includes, &Options::default())
}

/// `translate_text`, with `options`.
pub fn translate_text_with(
    text: &str,
    includes: &[String],
    options: &Options,
) -> Result<Output, Error> {
    let mut m = ir::Module::default();
    ir::parse(text, "input.ll", 0, &mut m)?;
    with_float(&mut m)?;
    translate_module(&m, "input.ll", includes, options)
}

/// A `Lower` for `m` with what `options` set on it: the one place, for
/// the program and for the wide-integer helpers lowered with it.
fn lowerer<'m>(m: &'m ir::Module, options: &Options) -> lower::Lower<'m> {
    let mut low = lower::Lower::new(m);
    low.signed_ptrs = options.signed_pointers;
    low
}

fn translate_module(
    m: &ir::Module,
    shown: &str,
    includes: &[String],
    options: &Options,
) -> Result<Output, Error> {
    let mut roots: Vec<&str> = options.roots.iter().map(String::as_str).collect();
    if roots.is_empty() {
        roots.push("main");
    }
    for r in &roots {
        if !m.funcs.contains_key(*r) && !m.aliases.contains_key(*r) {
            return Err(Error::new(shown, 0, format!("no function {r}")));
        }
    }
    let mut low = lowerer(m, options);
    let (funcs, globals, external) = low.reachable(&roots);
    if options.no_binary_float {
        refuse_binary_float(m, &funcs)?;
    }
    // The word state of every local function's i64 parameters and
    // returns, decided once for the module (lower/abi.rs).
    low.abi = low.word_abi(&roots, &funcs, &globals);
    // A full 64-bit multiply goes to ll$mul64 only if the module has
    // another (#147). Lowering is what knows which multiplies are full
    // (an operand may be a limb with a zero high limb, not only a
    // zext), so lower with the helper on, and lower the one function
    // again without it if exactly one full multiply came up.
    low.mul_helper = true;

    let mut out =
        vec![format!("# Translated by detrytus ll from {shown}: docs/rust.md, docs/abi.md.")];
    for i in includes {
        out.push(format!("        .include \"{i}\""));
    }
    if !external.is_empty() {
        let names: Vec<&str> = external.keys().map(String::as_str).collect();
        out.push(format!("# From elsewhere: {}.", names.join(", ")));
    }
    if let Some((code, _)) = &options.sections {
        out.push(format!("        .section {code}"));
    }
    out.push("        .compress".into());
    // Each function with the module-level state it made (the helpers
    // it calls), so that one can be lowered again and replace its
    // contribution whole.
    let mut lowered = Vec::new();
    for f in &funcs {
        lowered.push(low.lower_function(&m.funcs[f])?);
    }
    if lowered.iter().map(|l| l.full_muls).sum::<usize>() == 1
        && let Some(i) = lowered.iter().position(|l| l.full_muls == 1)
    {
        low.mul_helper = false;
        lowered[i] = low.lower_function(&m.funcs[&funcs[i]])?;
    }
    for l in &lowered {
        out.extend(l.body.iter().cloned());
        low.helpers.extend(&l.helpers);
        low.wide_calls.extend(&l.wide_calls);
    }
    out.push(String::new());
    // The wide-integer helper functions used, and those they use.
    if !low.wide_calls.is_empty() {
        let mut hm = ir::Module::default();
        ir::parse(lower::WIDE_IR, "lower/wide.ll", 0, &mut hm)?;
        let roots: Vec<&str> = low.wide_calls.iter().copied().collect();
        let mut wl = lowerer(&hm, options);
        wl.inline_wide = true;
        let (hfuncs, _, _) = wl.reachable(&roots);
        for f in &hfuncs {
            out.extend(wl.function(&hm.funcs[f])?);
        }
        low.helpers.extend(wl.helpers.iter().copied());
    }
    out.extend(lower::helpers(&low.helpers));
    out.push(String::new());
    if let Some((_, data)) = &options.sections {
        out.push(format!("        .section {data}"));
    }
    out.extend(lower::helper_data(&low.helpers));
    for g in &globals {
        out.extend(low.global(&m.globals[g])?);
    }
    out.push("        .nocompress".into());
    if let Some((code, _)) = &options.sections {
        out.push(format!("        .section {code}"));
    }
    let mut assembly = out.join("\n");
    assembly.push('\n');
    Ok(Output { assembly, warnings: Vec::new() })
}
