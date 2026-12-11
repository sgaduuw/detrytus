//! The back end: a function's instructions on virtual registers, the
//! IR, into assembly.
//!
//! Code generation emits ordinary detrytus instructions whose operands
//! may be virtual registers (`%1`, `%2`, ...) as well as physical ones:
//! the argument registers around calls, `s0` and `sp` for memory. That
//! machine-level IR keeps the assembler's own vocabulary, so it reads
//! like the output, and it is what a later backend (an LLVM or Rust
//! one) would lower to as well. Here it is cleaned up and given
//! registers:
//!
//! 1. Within a block, values already computed are reused, and copies
//!    of values written once are read through.
//! 2. Instructions whose results nothing reads are removed.
//! 3. Liveness over the control flow graph gives the interference
//!    graph. Copies whose sides never interfere are merged (Briggs, so
//!    never at the cost of a spill), and the graph is coloured with the
//!    21 allocatable registers, a value preferring the register of its
//!    copy partner or operand. A value live across a call gets a saved
//!    register; one that finds no register is spilled to the frame and
//!    allocation runs again.
//! 4. Peepholes: branches over jumps, jumps to jumps, copies undone or
//!    to themselves, unreachable code and unused labels; then the frame
//!    is built around what was used.
//!
//! Small functions that call nothing are copied into their callers
//! before all this ([`inline`]).

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// Marks a line from an `asm` block: passed through untouched.
pub const RAW: &str = "\u{1}";

const ARGS: [&str; 6] = ["a0", "a1", "a2", "a3", "a4", "a5"];
const TEMPS: [&str; 7] = ["t0", "t1", "t2", "t3", "t4", "t5", "t6"];
const SAVED: [&str; 8] = ["s1", "s2", "s3", "s4", "s5", "s6", "s7", "s8"];

/// Three-register instructions: rd, rs1, rs2.
const ALU3: [&str; 24] = [
    "tlut", "add", "sub", "mul", "mulh", "div", "rem", "sh", "tmin", "tmax", "min", "max", "cmp",
    "divr", "remr", "tmul", "tsum", "tcons", "tany", "band", "bor", "bxor", "bsh", "and",
];
/// Instructions of the form rd, rs1[, immediates].
const ALU2: [&str; 11] =
    ["mv", "addi", "shi", "cmpi", "tex", "neg", "tabs", "abs", "lzt", "tzt", "nzt"];
const BRANCH2: [&str; 6] = ["beq", "bne", "blt", "bge", "ble", "bgt"];
const BRANCH1: [&str; 6] = ["beqz", "bnez", "bltz", "bgez", "blez", "bgtz"];

thread_local! {
    static NAMES: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
}

/// The name of virtual register `n`, the `n`th a module makes: `%`,
/// then eight digits counting down from 99,999,999.
///
/// The allocator takes registers in the order of their names, as
/// strings. One width makes that the order of the numbers, so a
/// function's code does not depend on how many registers the functions
/// before it made (as `%9980` after `%10000` would), and counting down
/// makes it the reverse of the order they were made in. [`colour`]
/// gives out colours in reverse again, so a value made early has the
/// first choice: the fewest steps of the orders tried (CONTEXT.md, #131).
pub fn vreg(n: usize) -> &'static str {
    NAMES.with(|names| {
        let mut names = names.borrow_mut();
        while names.len() <= n {
            let k = names.len();
            names.push(Box::leak(format!("%{:08}", 99_999_999 - k).into_boxed_str()));
        }
        names[n]
    })
}

/// A function's body, as code generation leaves it.
pub struct Func<'a> {
    pub name: &'a str,
    /// Words of result left in a0 (and a1) at the return: 0, 1 or 2.
    pub results: usize,
    /// Frame words code generation gave to locals in memory.
    pub slots: i128,
    /// Parameters past the sixth, which the callee reads from `s0`.
    pub stack_params: bool,
    pub body: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
enum Line {
    /// A comment or blank line.
    Text(String),
    Label(String),
    Raw(String),
    Op {
        op: String,
        args: Vec<String>,
    },
}

/// What an instruction reads and writes, among the registers the
/// allocator tracks (virtual ones, and `a0`..`a5`, `t0`..`t6`).
#[derive(Default)]
struct Effects {
    defs: Vec<String>,
    uses: Vec<String>,
    targets: Vec<String>,
    /// Whether control can go on to the next line.
    falls: bool,
    /// It must stay even when nothing reads its result.
    keep: bool,
    /// `mv rd, rs`: the two may share a register.
    copy: Option<(String, String)>,
}

fn tracked(r: &str) -> bool {
    r.starts_with('%') || ARGS.contains(&r) || TEMPS.contains(&r)
}

/// The register in `off(reg)`, if the operand is one.
fn base_of(arg: &str) -> Option<&str> {
    let open = arg.find('(')?;
    arg.ends_with(')').then(|| &arg[open + 1..arg.len() - 1])
}

fn clobbered() -> Vec<String> {
    ARGS.iter().chain(TEMPS.iter()).map(|r| r.to_string()).collect()
}

fn effects(line: &Line) -> Effects {
    let mut e = Effects { falls: true, ..Default::default() };
    let reg = |s: &str| tracked(s).then(|| s.to_string());
    match line {
        Line::Text(_) | Line::Label(_) => {}
        Line::Raw(_) => {
            e.uses = ARGS.iter().map(|r| r.to_string()).collect();
            e.defs = clobbered();
            e.keep = true;
        }
        Line::Op { op, args } => {
            let op = op.as_str();
            let arg = |i: usize| args.get(i).map(String::as_str).unwrap_or("");
            if ALU3.contains(&op) {
                e.defs.extend(reg(arg(0)));
                e.uses.extend(reg(arg(1)));
                e.uses.extend(reg(arg(2)));
            } else if ALU2.contains(&op) {
                e.defs.extend(reg(arg(0)));
                e.uses.extend(reg(arg(1)));
                if op == "mv" && tracked(arg(0)) && tracked(arg(1)) {
                    e.copy = Some((arg(0).to_string(), arg(1).to_string()));
                }
            } else if op == "tins" {
                // Changes only a field of rd, so reads it too.
                e.defs.extend(reg(arg(0)));
                e.uses.extend(reg(arg(0)));
                e.uses.extend(reg(arg(1)));
            } else if op == "li" || op == "la" {
                e.defs.extend(reg(arg(0)));
            } else if op == "lw" || op == "lt" || op == "bld" || op == "blds" {
                e.defs.extend(reg(arg(0)));
                e.uses.extend(base_of(arg(1)).and_then(reg));
                e.keep = true;
            } else if op == "sw" || op == "st" || op == "bst" {
                e.uses.extend(reg(arg(0)));
                e.uses.extend(base_of(arg(1)).and_then(reg));
                e.keep = true;
            } else if BRANCH2.contains(&op) {
                e.uses.extend(reg(arg(0)));
                e.uses.extend(reg(arg(1)));
                e.targets.push(arg(2).to_string());
                e.keep = true;
            } else if BRANCH1.contains(&op) {
                e.uses.extend(reg(arg(0)));
                e.targets.push(arg(1).to_string());
                e.keep = true;
            } else if op == "br3" {
                e.uses.extend(reg(arg(0)));
                e.targets.push(arg(1).to_string());
                e.targets.push(arg(2).to_string());
                e.keep = true;
            } else if op == "j" {
                e.targets.push(arg(0).to_string());
                e.falls = false;
                e.keep = true;
            } else if op == "csrr" {
                // The machine's own instructions, from detrytus ll's
                // builtins (docs/rust.md, Words and the machine).
                e.defs.extend(reg(arg(0)));
                e.keep = true;
            } else if op == "csrw" {
                e.uses.extend(reg(arg(1)));
                e.keep = true;
            } else if op == "fence.vm" {
                e.uses.extend(reg(arg(0)));
                e.uses.extend(reg(arg(1)));
                e.keep = true;
            } else if op == "wfi" || op == "fence" {
                // A bare fence (an acquire-side atomic fence, docs/rust.md,
                // Atomics) touches no register, but must stay where it is.
                e.keep = true;
            } else if op == "hload" || op == "hstore" || op == "hcall" {
                // `hload SYM` / `hstore SYM`: a call to a small helper
                // that links through t6 and leaves the rest alone: it
                // reads an address in t5 (and, to store, a value in t4)
                // and changes t2..t6, a loaded value coming back in t4
                // (docs/rust.md, Size). `hcall SYM` reads nothing (the
                // lock helpers). Each becomes `jal t6, SYM`.
                if op != "hcall" {
                    e.uses.push("t5".into());
                }
                if op == "hstore" {
                    e.uses.push("t4".into());
                }
                e.defs = ["t2", "t3", "t4", "t5", "t6"].map(String::from).to_vec();
                e.keep = true;
            } else if op == "callr" {
                // `callr reg, n`: a call through a register (a function
                // pointer), with n arguments; it becomes `jalr ra, 0(reg)`.
                let n: usize = arg(1).parse().unwrap_or(ARGS.len());
                e.uses = ARGS[..n.min(ARGS.len())].iter().map(|r| r.to_string()).collect();
                e.uses.extend(reg(arg(0)));
                e.defs = clobbered();
                e.keep = true;
            } else if op == "call" || op == "sys" {
                let n: usize = args.last().and_then(|a| a.parse().ok()).unwrap_or(ARGS.len());
                e.uses = ARGS[..n.min(ARGS.len())].iter().map(|r| r.to_string()).collect();
                // A system call answers in argument registers and leaves
                // the rest as they were (trice.md 10).
                e.defs = if op == "sys" {
                    ARGS.iter().map(|r| r.to_string()).collect()
                } else {
                    clobbered()
                };
                e.keep = true;
            } else {
                // Anything else is taken to read and change everything a
                // call may.
                e.uses = ARGS.iter().map(|r| r.to_string()).collect();
                e.defs = clobbered();
                e.keep = true;
            }
            // Writes to registers the allocator does not track (sp)
            // must stay.
            if args.first().is_some_and(|a| !tracked(a) && a != "zero")
                && (ALU3.contains(&op) || ALU2.contains(&op))
            {
                e.keep = true;
            }
        }
    }
    e
}

fn parse(body: Vec<String>) -> Vec<Line> {
    body.into_iter()
        .map(|l| {
            if let Some(raw) = l.strip_prefix(RAW) {
                return Line::Raw(raw.to_string());
            }
            let t = l.trim();
            if t.is_empty() || t.starts_with('#') {
                Line::Text(l)
            } else if !l.starts_with(' ') && t.ends_with(':') {
                Line::Label(t[..t.len() - 1].to_string())
            } else {
                let (op, rest) = t.split_once(char::is_whitespace).unwrap_or((t, ""));
                let args = if rest.trim().is_empty() {
                    Vec::new()
                } else {
                    rest.split(',').map(|a| a.trim().to_string()).collect()
                };
                Line::Op { op: op.to_string(), args }
            }
        })
        .collect()
}

fn render(line: &Line) -> String {
    match line {
        Line::Text(t) => t.clone(),
        Line::Label(l) => format!("{l}:"),
        Line::Raw(r) => r.clone(),
        Line::Op { op, args } if op == "callr" => format!("        jalr  ra, 0({})", args[0]),
        Line::Op { op, args } if op == "hload" || op == "hstore" || op == "hcall" => {
            format!("        jal   t6, {}", args[0])
        }
        Line::Op { op, args } => {
            // A call's argument count was for the allocator only.
            let args = if op == "call" || op == "sys" {
                &args[..args.len().saturating_sub(1)]
            } else {
                &args[..]
            };
            if args.is_empty() {
                format!("        {op}")
            } else {
                format!("        {op:<5} {}", args.join(", "))
            }
        }
    }
}

/// Rename register `from` to `to` wherever it appears in an operand.
fn rename(line: &mut Line, from: &str, to: &str) {
    if let Line::Op { args, .. } = line {
        for a in args.iter_mut() {
            if a == from {
                *a = to.to_string();
            } else if let Some(b) = base_of(a)
                && b == from
            {
                let open = a.find('(').unwrap();
                *a = format!("{}({to})", &a[..open]);
            }
        }
    }
}

/// Liveness over the control flow graph: the registers live after
/// each line.
fn live_after(lines: &[Line], returns: usize) -> Vec<BTreeSet<String>> {
    let fx: Vec<Effects> = lines.iter().map(effects).collect();
    // Blocks: a label starts one, a branch or jump ends one.
    let mut starts = vec![0];
    for (i, line) in lines.iter().enumerate() {
        if matches!(line, Line::Label(_)) && i > 0 {
            starts.push(i);
        }
        if (!fx[i].targets.is_empty() || !fx[i].falls) && i + 1 < lines.len() {
            starts.push(i + 1);
        }
    }
    starts.sort();
    starts.dedup();
    let blocks: Vec<(usize, usize)> = starts
        .iter()
        .enumerate()
        .map(|(k, &s)| (s, starts.get(k + 1).copied().unwrap_or(lines.len())))
        .collect();
    let mut at_label = BTreeMap::new();
    for (b, &(s, e)) in blocks.iter().enumerate() {
        for line in &lines[s..e] {
            match line {
                Line::Label(l) => {
                    at_label.insert(l.clone(), b);
                }
                Line::Text(_) => {}
                _ => break,
            }
        }
    }
    let exit = blocks.len();
    let succs: Vec<Vec<usize>> = blocks
        .iter()
        .enumerate()
        .map(|(b, &(s, e))| {
            let mut out = Vec::new();
            let last = (s..e).rev().find(|&i| matches!(lines[i], Line::Op { .. } | Line::Raw(_)));
            let mut falls = true;
            if let Some(i) = last {
                for t in &fx[i].targets {
                    out.push(at_label.get(t).copied().unwrap_or(exit));
                }
                falls = fx[i].falls;
            }
            if falls {
                out.push(if b + 1 < blocks.len() { b + 1 } else { exit });
            }
            out
        })
        .collect();
    let exit_live: BTreeSet<String> = ARGS[..returns].iter().map(|r| r.to_string()).collect();
    let mut live_in = vec![BTreeSet::<String>::new(); blocks.len()];
    let mut live_out = vec![BTreeSet::<String>::new(); blocks.len()];
    loop {
        let mut changed = false;
        for b in (0..blocks.len()).rev() {
            let mut out = BTreeSet::new();
            for &s in &succs[b] {
                out.extend(if s == exit { exit_live.iter() } else { live_in[s].iter() }.cloned());
            }
            let mut live = out.clone();
            let (s, e) = blocks[b];
            for i in (s..e).rev() {
                for d in &fx[i].defs {
                    live.remove(d);
                }
                live.extend(fx[i].uses.iter().cloned());
            }
            if live != live_in[b] || out != live_out[b] {
                live_in[b] = live;
                live_out[b] = out;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let mut after = vec![BTreeSet::new(); lines.len()];
    for (b, &(s, e)) in blocks.iter().enumerate() {
        let mut live = live_out[b].clone();
        for i in (s..e).rev() {
            after[i] = live.clone();
            for d in &fx[i].defs {
                live.remove(d);
            }
            live.extend(fx[i].uses.iter().cloned());
        }
    }
    after
}

/// Remove instructions whose results nothing reads, until none is left.
///
/// A round goes back through each block, and what reads only for an
/// instruction it removes does not count as reading, so a chain of them
/// in one block goes in one round and not one a link.
fn dead_code(lines: &mut Vec<Line>, returns: usize) {
    loop {
        let after = live_after(lines, returns);
        let fx: Vec<Effects> = lines.iter().map(effects).collect();
        let mut dead = vec![false; lines.len()];
        // The registers live after line `i`, less those only a dead line
        // reads: kept from line to line inside a block.
        let mut live: BTreeSet<String> = BTreeSet::new();
        for i in (0..lines.len()).rev() {
            let ends = !fx[i].targets.is_empty()
                || !fx[i].falls
                || i + 1 == lines.len()
                || matches!(lines[i + 1], Line::Label(_));
            if ends {
                live = after[i].clone();
            }
            dead[i] = matches!(lines[i], Line::Op { .. })
                && !fx[i].keep
                && !fx[i].defs.is_empty()
                && fx[i].defs.iter().all(|d| d.starts_with('%') && !live.contains(d));
            if !dead[i] {
                for d in &fx[i].defs {
                    live.remove(d);
                }
                live.extend(fx[i].uses.iter().cloned());
            }
        }
        if !dead.contains(&true) {
            break;
        }
        let mut at = dead.iter();
        lines.retain(|_| !at.next().unwrap());
    }
}

/// How many instructions write each virtual register.
fn def_counts(lines: &[Line]) -> BTreeMap<String, usize> {
    let mut n = BTreeMap::new();
    for line in lines {
        for d in effects(line).defs {
            if d.starts_with('%') {
                *n.entry(d).or_insert(0) += 1;
            }
        }
    }
    n
}

/// The values computed so far in a block (`reuse`).
#[derive(Default)]
struct Held {
    /// The instruction that computed a value, and the register with it.
    value: HashMap<String, String>,
    /// The instructions each register may be in, to find those a write
    /// to it makes stale. One already forgotten may still be listed.
    of: HashMap<String, Vec<String>>,
    /// The loads among them, the same way.
    loads: Vec<String>,
}

impl Held {
    /// The registers `key` reads, among other words.
    fn words(key: &str) -> impl Iterator<Item = &str> {
        key.split([' ', ',', '(', ')'])
    }

    /// `r` holds what `key` computes.
    fn hold(&mut self, key: String, r: &str) {
        for w in Self::words(&key).chain([r]).filter(|w| tracked(w)) {
            self.of.entry(w.to_string()).or_default().push(key.clone());
        }
        if key.starts_with("lw ") || key.starts_with("lt ") {
            self.loads.push(key.clone());
        }
        self.value.insert(key, r.to_string());
    }

    /// `r` changes: forget what it holds and what reads it.
    fn forget(&mut self, r: &str) {
        for key in self.of.remove(r).into_iter().flatten() {
            if self.value.get(&key).is_some_and(|v| v == r || Self::words(&key).any(|w| w == r)) {
                self.value.remove(&key);
            }
        }
    }

    /// Memory changes: forget the loads.
    fn forget_loads(&mut self) {
        for key in self.loads.drain(..) {
            self.value.remove(&key);
        }
    }
}

/// Within a block, reuse a value already computed: a constant, an
/// address, a result of arithmetic on the same registers, or a global
/// loaded (or stored) since the last store. Then, for virtual registers
/// written once, read through copies.
///
/// Only loads of a global by name are reused, never loads through a
/// pointer, which may be a device's register.
fn reuse(lines: &mut [Line]) {
    let defs = def_counts(lines);
    let once = |r: &str| defs.get(r) == Some(&1);
    let mut held = Held::default();
    for slot in lines.iter_mut() {
        let line = slot.clone();
        let e = effects(&line);
        let mut key = None;
        if let Line::Op { op, args } = &line
            && args.first().is_some_and(|d| d.starts_with('%'))
        {
            let pure = op == "li"
                || op == "la"
                || ((ALU3.contains(&op.as_str()) || ALU2.contains(&op.as_str())) && op != "mv");
            let global = (op == "lw" || op == "lt") && base_of(&args[1]).is_none();
            if (pure || global) && !args[1..].contains(&args[0]) {
                key = Some(format!("{op} {}", args[1..].join(",")));
            }
        }
        if let Some(k) = &key
            && let Some(prev) = held.value.get(k)
        {
            let Line::Op { args, .. } = &line else { unreachable!() };
            *slot = Line::Op { op: "mv".into(), args: vec![args[0].clone(), prev.clone()] };
        }
        // Forget what this line changes. Control arriving from elsewhere
        // (a label) or a call ends the block; keeping a value over a call would cost a saved register,
        // more than computing it again.
        if matches!(line, Line::Label(_)) || e.defs.iter().any(|d| TEMPS.contains(&d.as_str())) {
            held = Held::default();
            continue;
        }
        for d in &e.defs {
            held.forget(d);
        }
        if let Line::Op { op, args } = &line
            && (op == "sw" || op == "st" || op == "bst")
        {
            held.forget_loads();
            // A word stored to a global is what loading it gives.
            if op == "sw" && base_of(&args[1]).is_none() && args[0].starts_with('%') {
                held.hold(format!("lw {}", args[1]), &args[0]);
            }
        }
        if let Some(k) = key
            && matches!(&*slot, Line::Op { op, .. } if op != "mv")
        {
            let Line::Op { args, .. } = &line else { unreachable!() };
            held.hold(k, &args[0]);
        }
    }
    // Copies: once `%b = %a` with both written once, %b is %a.
    let mut alias: BTreeMap<String, String> = BTreeMap::new();
    for line in lines.iter() {
        if let Line::Op { op, args } = line
            && op == "mv"
            && args[0].starts_with('%')
            && args[1].starts_with('%')
            && once(&args[0])
            && once(&args[1])
        {
            alias.insert(args[0].clone(), args[1].clone());
        }
    }
    // Each register of a chain of copies is pointed straight at its
    // start, so the chain is walked once and not again for every copy.
    let mut resolve = |r: &str| {
        let mut chain = Vec::new();
        let mut at = r;
        while let Some(a) = alias.get(at) {
            chain.push(at.to_string());
            at = a;
        }
        let start = at.to_string();
        for c in chain {
            alias.insert(c, start.clone());
        }
        start
    };
    for line in lines.iter_mut() {
        let e = effects(line);
        for u in e.uses {
            let to = resolve(&u);
            if to != u {
                // Only the operands read: the copy itself becomes a
                // copy to itself, removed as dead.
                if let Line::Op { args, .. } = line {
                    let first_is_def = !e.defs.is_empty();
                    for (k, a) in args.iter_mut().enumerate() {
                        if k == 0 && first_is_def {
                            continue;
                        }
                        if *a == u {
                            *a = to.clone();
                        } else if base_of(a) == Some(u.as_str()) {
                            let open = a.find('(').unwrap();
                            *a = format!("{}({to})", &a[..open]);
                        }
                    }
                }
            }
        }
    }
}

/// The registers values may be given, in order of preference: those a
/// call may change first, the saved ones (which cost a save) last.
fn colours() -> Vec<&'static str> {
    TEMPS.iter().chain(ARGS.iter().rev()).chain(SAVED.iter()).copied().collect()
}

type Graph = (BTreeMap<String, BTreeSet<String>>, Vec<(String, String)>);

/// The interference graph (each virtual register and the registers live
/// where it is written, both ways) and the copies between registers.
fn graph(lines: &[Line], returns: usize) -> Graph {
    let after = live_after(lines, returns);
    let mut adj: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut moves: Vec<(String, String)> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let e = effects(line);
        for r in e.defs.iter().chain(e.uses.iter()) {
            if r.starts_with('%') {
                adj.entry(r.clone()).or_default();
            }
        }
        if let Some(m) = &e.copy {
            moves.push(m.clone());
        }
        for d in &e.defs {
            for l in &after[i] {
                if l == d || e.copy.as_ref().is_some_and(|(_, src)| src == l) {
                    continue;
                }
                if d.starts_with('%') {
                    adj.entry(d.clone()).or_default().insert(l.clone());
                }
                if l.starts_with('%') {
                    adj.entry(l.clone()).or_default().insert(d.clone());
                }
            }
        }
    }
    (adj, moves)
}

/// The registers as coalescing merges them: each register a number,
/// each class of merged registers a slot holding its neighbours (the
/// slots of the classes it interferes with). A class is named by the
/// register the copies kept, which need not be its slot's own:
/// merging moves the smaller neighbour set into the larger, whichever
/// side that is, so a merge costs the smaller side's neighbours.
struct Classes {
    names: Vec<String>,
    /// Whether a register is virtual (`%n`).
    virt: Vec<bool>,
    /// Union-find over slots: a slot's class lives in its root.
    parent: Vec<usize>,
    /// The register a root slot's class is named by.
    label: Vec<usize>,
    adj: Vec<HashSet<usize>>,
    /// How many of a root slot's neighbours are busy (see `busy`).
    busy_near: Vec<usize>,
    /// The number of colours.
    k: usize,
}

impl Classes {
    /// The classes before any merge, one a register, and the moves as
    /// pairs of registers' numbers.
    fn new(
        adj: BTreeMap<String, BTreeSet<String>>,
        moves: &[(String, String)],
        k: usize,
    ) -> (Self, Vec<(usize, usize)>) {
        let mut index: HashMap<String, usize> = HashMap::new();
        let mut names = Vec::new();
        let mut id = |r: &String| {
            *index.entry(r.clone()).or_insert_with(|| {
                names.push(r.clone());
                names.len() - 1
            })
        };
        let mut edges = Vec::new();
        for (v, ns) in &adj {
            let v = id(v);
            edges.extend(ns.iter().map(|n| (v, id(n))));
        }
        let moves = moves.iter().map(|(a, b)| (id(a), id(b))).collect();
        let n = names.len();
        let mut c = Classes {
            virt: names.iter().map(|r| r.starts_with('%')).collect(),
            names,
            parent: (0..n).collect(),
            label: (0..n).collect(),
            adj: vec![HashSet::new(); n],
            busy_near: vec![0; n],
            k,
        };
        // Both ways: the graph has only the virtual registers' side.
        for (v, u) in edges {
            c.adj[v].insert(u);
            c.adj[u].insert(v);
        }
        for s in 0..n {
            c.busy_near[s] = c.adj[s].iter().filter(|&&u| c.busy(u)).count();
        }
        (c, moves)
    }

    /// The root slot of `s`'s class; each slot passed is pointed
    /// straight at it, so the next look is short.
    fn find(&mut self, s: usize) -> usize {
        let mut root = s;
        while self.parent[root] != root {
            root = self.parent[root];
        }
        let mut at = s;
        while self.parent[at] != root {
            at = std::mem::replace(&mut self.parent[at], root);
        }
        root
    }

    fn is_virtual(&self, s: usize) -> bool {
        self.virt[self.label[s]]
    }

    /// Whether a neighbour counts against Briggs: a fixed register, or
    /// a value with at least as many neighbours as colours.
    fn busy(&self, s: usize) -> bool {
        !self.is_virtual(s) || self.adj[s].len() >= self.k
    }

    /// Tell `s`'s neighbours (except `skip`) when `s` stopped or started
    /// counting as busy; `before` is what it was.
    fn busy_changed(&mut self, s: usize, before: bool, skip: usize) {
        let after = self.busy(s);
        if after == before {
            return;
        }
        for &u in self.adj[s].iter().filter(|&&u| u != skip) {
            if after {
                self.busy_near[u] += 1;
            } else {
                self.busy_near[u] -= 1;
            }
        }
    }

    /// Add or remove the interference between root slots `u` and `v`,
    /// keeping the busy counts right. A slot changes from busy to not
    /// (or back) only at k neighbours, or with fewer, so telling its
    /// neighbours costs at most k.
    fn set_edge(&mut self, u: usize, v: usize, present: bool) {
        if self.adj[u].contains(&v) == present {
            return;
        }
        let (bu, bv) = (self.busy(u), self.busy(v));
        if !present {
            self.busy_near[u] -= bv as usize;
            self.busy_near[v] -= bu as usize;
            self.adj[u].remove(&v);
            self.adj[v].remove(&u);
        } else {
            self.adj[u].insert(v);
            self.adj[v].insert(u);
        }
        self.busy_changed(u, bu, v);
        self.busy_changed(v, bv, u);
        if present {
            self.busy_near[u] += self.busy(v) as usize;
            self.busy_near[v] += self.busy(u) as usize;
        }
    }

    /// What coalescing makes of a copy between the classes of
    /// registers `a` and `b`.
    fn verdict(&mut self, palette: &[&str], a: usize, b: usize) -> Verdict {
        let (a, b) = (self.find(a), self.find(b));
        if a == b {
            return Verdict::Never;
        }
        let (keep, gone) = match (self.is_virtual(a), self.is_virtual(b)) {
            (true, true) => (a, b),
            (true, false) => (b, a),
            (false, true) => (a, b),
            (false, false) => return Verdict::Never,
        };
        if !self.is_virtual(keep) && !palette.contains(&self.names[self.label[keep]].as_str()) {
            return Verdict::Never;
        }
        if self.adj[gone].contains(&keep) {
            return Verdict::Never;
        }
        if self.is_virtual(keep) {
            // The busy neighbours of both, counting a shared one once.
            let (small, large) = if self.adj[keep].len() <= self.adj[gone].len() {
                (keep, gone)
            } else {
                (gone, keep)
            };
            let shared = self.adj[small]
                .iter()
                .filter(|&&u| self.busy(u) && self.adj[large].contains(&u))
                .count();
            if self.busy_near[keep] + self.busy_near[gone] - shared >= self.k {
                return Verdict::Refused;
            }
        }
        Verdict::Take(keep, gone)
    }

    /// Merge root slot `gone` into `keep`: one class, named by `keep`'s
    /// register, with both sides' neighbours.
    fn merge(&mut self, keep: usize, gone: usize) {
        let name = self.label[keep];
        let (large, small) =
            if self.adj[keep].len() >= self.adj[gone].len() { (keep, gone) } else { (gone, keep) };
        let ns: Vec<usize> = self.adj[small].iter().copied().collect();
        for u in ns {
            self.set_edge(small, u, false);
            self.set_edge(large, u, true);
        }
        self.parent[small] = large;
        let before = self.busy(large);
        self.label[large] = name;
        self.busy_changed(large, before, usize::MAX);
    }
}

/// What coalescing makes of a copy.
enum Verdict {
    /// Never: nothing a later merge does changes that.
    Never,
    /// Not now (Briggs): a later merge may change that.
    Refused,
    /// Merge the class in the second slot into the first's.
    Take(usize, usize),
}

/// Merge the two sides of a copy when they never hold different values
/// at once, so the copy disappears. Two virtual registers merge only
/// when the merged one still has fewer busy neighbours than there are
/// registers (Briggs), so merging never forces a spill; a virtual
/// register merges into a fixed one whenever they do not interfere.
fn coalesce(lines: &mut [Line], returns: usize) {
    let palette = colours();
    let (adj, moves) = graph(lines, returns);
    // The graph, kept up to date with the merges (the merged class's
    // neighbours are both sides'), so it is built once.
    let (mut classes, moves) = Classes::new(adj, &moves, palette.len());
    // Each round takes the first move, in order, that can be taken.
    // A move whose sides are one class, are both fixed, keep a fixed
    // register no value may have, or interfere can never be taken
    // later either: classes only merge, and a merged one's neighbours
    // are both sides'. It leaves the list for good, so a round looks
    // again only at the moves Briggs refused, which a merge may have
    // made safe, and the ones not yet looked at. `next[i]` is the move
    // after `i` still in the list.
    let mut next: Vec<usize> = (1..=moves.len()).collect();
    let mut head = 0;
    let mut merged = false;
    loop {
        let mut pick = None;
        let (mut before, mut i) = (None, head);
        while i < moves.len() {
            let verdict = classes.verdict(&palette, moves[i].0, moves[i].1);
            if matches!(verdict, Verdict::Refused) {
                before = Some(i);
            } else {
                match before {
                    Some(p) => next[p] = next[i],
                    None => head = next[i],
                }
            }
            if let Verdict::Take(keep, gone) = verdict {
                pick = Some((keep, gone));
                break;
            }
            i = next[i];
        }
        let Some((keep, gone)) = pick else { break };
        classes.merge(keep, gone);
        merged = true;
    }
    if !merged {
        return;
    }
    let mut to: HashMap<String, String> = HashMap::new();
    for r in 0..classes.names.len() {
        let root = classes.find(r);
        let name = classes.label[root];
        if name != r {
            to.insert(classes.names[r].clone(), classes.names[name].clone());
        }
    }
    for line in lines.iter_mut() {
        if let Line::Op { args, .. } = line {
            for a in args.iter_mut() {
                if let Some(t) = to.get(a.as_str()) {
                    *a = t.clone();
                } else if let Some(b) = base_of(a)
                    && let Some(t) = to.get(b)
                {
                    let open = a.find('(').unwrap();
                    *a = format!("{}({t})", &a[..open]);
                }
            }
        }
    }
}

/// The entries a register is in, by the index `of`.
fn at<'a>(of: &'a HashMap<&str, Vec<usize>>, r: &str) -> &'a [usize] {
    of.get(r).map_or(&[], Vec::as_slice)
}

/// Colour the interference graph: a register for every virtual one, or
/// the virtual registers that must be spilled.
fn colour(lines: &[Line], returns: usize) -> Result<BTreeMap<String, String>, Vec<String>> {
    let (adj, moves) = graph(lines, returns);
    let palette = colours();
    let k = palette.len();
    // Simplify: take out a node with fewer neighbours than colours, or
    // else the busiest, optimistically.
    let mut degree: BTreeMap<String, usize> =
        adj.iter().map(|(v, n)| (v.clone(), n.len())).collect();
    let mut order = Vec::new();
    while !degree.is_empty() {
        let pick = degree
            .iter()
            .find(|(_, d)| **d < k)
            .or_else(|| degree.iter().max_by_key(|(_, d)| **d))
            .map(|(v, _)| v.clone())
            .unwrap();
        degree.remove(&pick);
        for n in &adj[&pick] {
            if let Some(d) = degree.get_mut(n) {
                *d -= 1;
            }
        }
        order.push(pick);
    }
    // The moves and the lines each register is in, in order, so looking
    // for a register's partner visits only those.
    let mut moves_of: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, (a, b)) in moves.iter().enumerate() {
        for r in [a, b] {
            let list = moves_of.entry(r).or_default();
            if list.last() != Some(&i) {
                list.push(i);
            }
        }
    }
    let mut lines_of: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, line) in lines.iter().enumerate() {
        if let Line::Op { args, .. } = line {
            for r in args {
                let list = lines_of.entry(r).or_default();
                if list.last() != Some(&i) {
                    list.push(i);
                }
            }
        }
    }
    let mut colour: BTreeMap<String, String> = BTreeMap::new();
    let mut spills = Vec::new();
    let mut used_saved: BTreeSet<&str> = BTreeSet::new();
    for v in order.iter().rev() {
        let taken: BTreeSet<&str> = adj[v]
            .iter()
            .map(|n| {
                if n.starts_with('%') { colour.get(n).map(String::as_str).unwrap_or("") } else { n }
            })
            .collect();
        let free: Vec<&str> = palette.iter().copied().filter(|c| !taken.contains(c)).collect();
        if free.is_empty() {
            // A spill's own temporary lives across one instruction:
            // spilling it again only makes another just like it, for
            // ever. Spill the busiest value live beside it instead.
            let pick = if v.starts_with(SPILL) {
                adj[v]
                    .iter()
                    .filter(|n| n.starts_with('%') && !n.starts_with(SPILL))
                    .max_by_key(|n| adj[*n].len())
                    .unwrap_or(v)
            } else {
                v
            };
            if !spills.contains(pick) {
                spills.push(pick.clone());
            }
            continue;
        }
        // Prefer the register of a value this one is copied from or to.
        let partner = at(&moves_of, v).iter().map(|&i| &moves[i]).find_map(|(a, b)| {
            let other = if a == v {
                b
            } else if b == v {
                a
            } else {
                return None;
            };
            let c = if other.starts_with('%') { colour.get(other)?.as_str() } else { other };
            free.iter().find(|f| **f == c).copied()
        });
        // Else the register of an operand of the instruction that writes
        // this one, or of the result of one reading it: `rd = rd op rs`
        // has a compressed form (isa.md 6.1), `rd = rs1 op rs2` none.
        let partner = partner.or_else(|| {
            at(&lines_of, v).iter().map(|&i| &lines[i]).find_map(|line| {
                let Line::Op { op, args } = line else { return None };
                let two =
                    ALU3.contains(&op.as_str()) || ["addi", "shi", "cmpi"].contains(&op.as_str());
                if !two || args.len() < 2 {
                    return None;
                }
                let swaps = ["add", "mul", "min", "max", "tmin", "tmax"].contains(&op.as_str());
                let mut others: Vec<&String> = Vec::new();
                if &args[0] == v {
                    others.push(&args[1]);
                    if swaps {
                        others.extend(args.get(2));
                    }
                } else if &args[1] == v || (swaps && args.get(2) == Some(v)) {
                    others.push(&args[0]);
                }
                others.into_iter().find_map(|o| {
                    let c = if o.starts_with('%') { colour.get(o)?.as_str() } else { o.as_str() };
                    free.iter().find(|f| **f == c).copied()
                })
            })
        });
        let choice = partner.unwrap_or_else(|| {
            if SAVED.contains(&free[0]) {
                free.iter().find(|c| used_saved.contains(*c)).copied().unwrap_or(free[0])
            } else {
                free[0]
            }
        });
        if SAVED.contains(&choice) {
            used_saved.insert(choice);
        }
        colour.insert(v.clone(), choice.to_string());
    }
    if spills.is_empty() { Ok(colour) } else { Err(spills) }
}

/// Keep `v` in the frame word at `off` from `s0`: load it before each
/// use, store it after each write, through a new short-lived register.
/// The prefix of a spill's temporaries (spill).
const SPILL: &str = "%spill";

fn spill(lines: &mut Vec<Line>, v: &str, off: i128, fresh: &mut usize) {
    let mut out = Vec::with_capacity(lines.len());
    for mut line in lines.drain(..) {
        let e = effects(&line);
        let used = e.uses.iter().any(|u| u == v);
        let defined = e.defs.iter().any(|d| d == v);
        if !used && !defined {
            out.push(line);
            continue;
        }
        *fresh += 1;
        let t = format!("{SPILL}{fresh}");
        rename(&mut line, v, &t);
        if used {
            out.push(Line::Op { op: "lw".into(), args: vec![t.clone(), format!("{off}(s0)")] });
        }
        out.push(line);
        if defined {
            out.push(Line::Op { op: "sw".into(), args: vec![t, format!("{off}(s0)")] });
        }
    }
    *lines = out;
}

/// Drop copies to themselves, jumps to the next line, branches that
/// go nowhere, and code no jump reaches.
fn tidy(lines: &mut Vec<Line>) {
    // A jump or branch to a jump goes straight to where that one goes.
    let mut onward: BTreeMap<String, String> = BTreeMap::new();
    for (i, line) in lines.iter().enumerate() {
        if let Line::Label(name) = line
            && let Some(Line::Op { op, args }) =
                lines[i + 1..].iter().find(|l| !matches!(l, Line::Text(_) | Line::Label(_)))
            && op == "j"
        {
            onward.insert(name.clone(), args[0].clone());
        }
    }
    let last = |mut l: String| {
        for _ in 0..onward.len() {
            match onward.get(&l) {
                Some(to) if *to != l => l = to.clone(),
                _ => break,
            }
        }
        l
    };
    for line in lines.iter_mut() {
        let e = effects(line);
        if let Line::Op { args, .. } = line
            && !e.targets.is_empty()
        {
            for a in args.iter_mut() {
                if e.targets.contains(a) {
                    *a = last(a.clone());
                }
            }
        }
    }
    let invert = |op: &str| {
        let pairs = [
            ("beq", "bne"),
            ("blt", "bge"),
            ("ble", "bgt"),
            ("beqz", "bnez"),
            ("bltz", "bgez"),
            ("blez", "bgtz"),
        ];
        pairs.iter().find_map(|&(a, b)| {
            if op == a {
                Some(b)
            } else if op == b {
                Some(a)
            } else {
                None
            }
        })
    };
    loop {
        let before = lines.len();
        // A label nothing jumps to would keep its neighbours out of a bundle.
        let named: BTreeSet<String> = lines
            .iter()
            .flat_map(|l| match l {
                Line::Raw(r) => r
                    .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '$'))
                    .map(str::to_string)
                    .collect(),
                _ => effects(l).targets,
            })
            .collect();
        lines.retain(|l| !matches!(l, Line::Label(name) if !named.contains(name)));
        let mut changed = false;
        let next_label = |lines: &[Line], i: usize| {
            lines[i + 1..].iter().find(|l| !matches!(l, Line::Text(_))).and_then(|l| match l {
                Line::Label(name) => Some(name.clone()),
                _ => None,
            })
        };
        let mut out: Vec<Line> = Vec::with_capacity(lines.len());
        let mut unreachable = false;
        let mut skip_to = 0;
        changed |= lines.len() != before;
        for i in 0..lines.len() {
            if i == skip_to && i > 0 {
                continue;
            }
            let line = &lines[i];
            match line {
                Line::Label(_) => unreachable = false,
                Line::Op { .. } if unreachable => {
                    changed = true;
                    continue;
                }
                Line::Op { op, args } => {
                    if op == "mv" && args[0] == args[1] {
                        changed = true;
                        continue;
                    }
                    // `mv a, b` then `mv b, a`: b still holds it.
                    if op == "mv"
                        && let Some(Line::Op { op: p, args: before }) =
                            out.iter().rev().find(|l| !matches!(l, Line::Text(_)))
                        && p == "mv"
                        && before[0] == args[1]
                        && before[1] == args[0]
                    {
                        changed = true;
                        continue;
                    }
                    // A branch over a jump: branch on the opposite test.
                    let next = (i + 1..lines.len()).find(|&k| !matches!(lines[k], Line::Text(_)));
                    if let Some(inverse) = invert(op)
                        && let Some(n) = next
                        && let Line::Op { op: j, args: to } = &lines[n]
                        && j == "j"
                        && args.last() == next_label(lines, n).as_ref()
                    {
                        let mut args = args.clone();
                        *args.last_mut().unwrap() = to[0].clone();
                        out.push(Line::Op { op: inverse.into(), args });
                        skip_to = n;
                        changed = true;
                        continue;
                    }
                    let e = effects(line);
                    if !e.targets.is_empty()
                        && e.targets.iter().all(|t| Some(t.clone()) == next_label(lines, i))
                    {
                        changed = true;
                        continue;
                    }
                    if !e.falls {
                        unreachable = true;
                    }
                }
                _ => {}
            }
            out.push(line.clone());
        }
        *lines = out;
        if !changed {
            break;
        }
    }
    // `rd = rs op rd` as `rd = rd op rs` where op commutes, for the
    // compressed form.
    for line in lines.iter_mut() {
        if let Line::Op { op, args } = line
            && ["add", "mul", "min", "max", "tmin", "tmax"].contains(&op.as_str())
            && args[0] == args[2]
            && args[0] != args[1]
        {
            args.swap(1, 2);
        }
    }
}

/// Allocate registers for a function and build its frame: the lines
/// after its label.
pub fn finish(f: Func) -> Result<Vec<String>, String> {
    let mut lines = parse(f.body);
    reuse(&mut lines);
    let mut spills: i128 = 0;
    let mut fresh = 0;
    let colours = loop {
        dead_code(&mut lines, f.results);
        coalesce(&mut lines, f.results);
        match colour(&lines, f.results) {
            Ok(c) => break c,
            Err(vs) => {
                if spills > 1000 {
                    return Err("too many values for the registers and the frame".into());
                }
                for v in vs {
                    spills += 1;
                    let off = -3 * (2 + f.slots + spills);
                    spill(&mut lines, &v, off, &mut fresh);
                }
            }
        }
    };
    for line in lines.iter_mut() {
        let regs: Vec<String> = {
            let e = effects(line);
            e.defs.into_iter().chain(e.uses).filter(|r| r.starts_with('%')).collect()
        };
        for r in regs {
            rename(line, &r, &colours[&r]);
        }
    }
    tidy(&mut lines);

    let saved: Vec<&str> =
        SAVED.iter().copied().filter(|s| colours.values().any(|c| c == s)).collect();
    let calls = lines.iter().any(|l| match l {
        Line::Raw(_) => true,
        // A system call traps and comes back, leaving ra alone.
        Line::Op { op, .. } => {
            let e = effects(l);
            op != "sys"
                && op != "hload"
                && op != "hstore"
                && op != "hcall"
                && e.defs.len() > 1
                && e.keep
                && e.targets.is_empty()
        }
        _ => false,
    });
    let memory = f.slots + spills;
    let fp = memory > 0 || f.stack_params;
    let ret_label = format!("{}$ret", f.name);
    let jumped = lines.iter().any(|l| match l {
        Line::Raw(r) => r.contains(&ret_label),
        _ => effects(l).targets.contains(&ret_label),
    });
    let ret = format!("{ret_label}:");
    let mut out = Vec::new();
    let emit = |out: &mut Vec<String>, s: String| out.push(format!("        {s}"));
    let body: Vec<String> = lines.iter().map(render).collect();
    if !fp && !calls && saved.is_empty() {
        // Nothing to keep: no frame (abi.md 2.4).
        out.extend(body);
        if jumped {
            out.push(ret.clone());
        }
        emit(&mut out, "ret".into());
    } else if !fp {
        // Nothing in memory: ra (if calls change it) and the saved
        // registers, reached from sp, with no frame pointer.
        let mut keep: Vec<&str> = Vec::new();
        if calls {
            keep.push("ra");
        }
        keep.extend(saved.iter());
        let frame = 3 * keep.len() as i128;
        emit(&mut out, format!("addi  sp, sp, {}", -frame));
        for (k, r) in keep.iter().enumerate() {
            emit(&mut out, format!("sw    {r}, {}(sp)", frame - 3 - 3 * k as i128));
        }
        out.extend(body);
        if jumped {
            out.push(ret.clone());
        }
        for (k, r) in keep.iter().enumerate().rev() {
            emit(&mut out, format!("lw    {r}, {}(sp)", frame - 3 - 3 * k as i128));
        }
        emit(&mut out, format!("addi  sp, sp, {frame}"));
        emit(&mut out, "ret".into());
    } else {
        // A frame pointer: ra at -3(s0), the caller's s0 at -6, the
        // locals and spills below, then the saved registers.
        let save_at = |k: usize| -3 * (2 + memory + k as i128 + 1);
        let frame = 3 * (2 + memory + saved.len() as i128);
        emit(&mut out, format!("addi  sp, sp, {}", -frame));
        emit(&mut out, format!("sw    ra, {}(sp)", frame - 3));
        emit(&mut out, format!("sw    s0, {}(sp)", frame - 6));
        emit(&mut out, format!("addi  s0, sp, {frame}"));
        for (k, r) in saved.iter().enumerate() {
            emit(&mut out, format!("sw    {r}, {}(s0)", save_at(k)));
        }
        out.extend(body);
        if jumped {
            out.push(ret.clone());
        }
        for (k, r) in saved.iter().enumerate() {
            emit(&mut out, format!("lw    {r}, {}(s0)", save_at(k)));
        }
        emit(&mut out, "mv    sp, s0".into());
        emit(&mut out, "lw    ra, -3(sp)".into());
        emit(&mut out, "lw    s0, -6(sp)".into());
        emit(&mut out, "ret".into());
    }
    Ok(out)
}

/// A function small enough to copy into its callers, as code generation
/// left it: it reads its arguments from a0.. and leaves its result in
/// a0, as a call would.
pub struct Inline {
    pub body: Vec<String>,
}

/// Whether `body`, the code of function `name`, can be copied into its
/// callers: it calls nothing, holds nothing in memory and has no `asm`.
/// Returns the count of its instructions other than copies, which
/// coalescing usually removes.
pub fn inline_cost(body: &[String], slots: i128, stack_params: bool) -> Option<usize> {
    if slots > 0 || stack_params {
        return None;
    }
    let mut cost = 0;
    for line in parse(body.to_vec()) {
        match &line {
            Line::Raw(_) => return None,
            Line::Op { op, .. } if op == "call" => return None,
            Line::Op { op, .. } if op != "mv" => cost += 1,
            _ => {}
        }
    }
    Some(cost)
}

/// `line` with each register or label name passed through `f`.
fn retoken(line: &str, f: &mut dyn FnMut(&str) -> Option<String>) -> String {
    let token = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '$' || c == '%';
    let mut s = String::new();
    let mut word = String::new();
    let mut flush = |word: &mut String, s: &mut String| {
        match f(word) {
            Some(w) => s.push_str(&w),
            None => s.push_str(word),
        }
        word.clear();
    };
    for c in line.chars() {
        if token(c) {
            word.push(c);
        } else {
            flush(&mut word, &mut s);
            s.push(c);
        }
    }
    flush(&mut word, &mut s);
    s
}

fn effects_of(line: &str) -> Effects {
    effects(&parse(vec![line.to_string()])[0])
}

/// Copy the bodies of the functions in `callees` over the calls to them
/// in `body`, each with its own virtual registers (from `fresh`) and
/// labels (numbered by `count`).
///
/// The caller sets the argument registers just before the call, and
/// the copy's first lines move them to its parameters. Fixed registers
/// do not coalesce, so the arguments go through new virtual registers
/// instead, where the caller sets them in straight-line code.
pub fn inline(
    body: Vec<String>,
    callees: &BTreeMap<String, Inline>,
    count: &mut usize,
    fresh: &mut dyn FnMut() -> &'static str,
) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(body.len());
    for line in body {
        let words: Vec<&str> = line.split_whitespace().collect();
        let callee = match words.as_slice() {
            ["call", name, n] if !line.starts_with(RAW) => {
                let name = name.trim_end_matches(',');
                callees.get(name).map(|c| (name.to_string(), c, n.parse::<usize>().unwrap_or(0)))
            }
            _ => None,
        };
        let Some((name, callee, n)) = callee else {
            out.push(line);
            continue;
        };
        *count += 1;
        let k = *count;

        // The straight-line run before the call.
        let run = out
            .iter()
            .rposition(|l| {
                !l.trim_start().starts_with('#') && {
                    let e = effects_of(l);
                    l.ends_with(':')
                        || l.starts_with(RAW)
                        || !e.targets.is_empty()
                        || e.defs.len() > 1
                }
            })
            .map_or(0, |i| i + 1);
        let mut args: BTreeMap<String, &'static str> = BTreeMap::new();
        for a in ARGS.iter().take(n) {
            let first = out[run..].iter().find_map(|l| {
                if l.trim_start().starts_with('#') {
                    return None;
                }
                let e = effects_of(l);
                if e.uses.iter().any(|u| u == a) {
                    Some(false)
                } else if e.defs.iter().any(|d| d == a) {
                    Some(true)
                } else {
                    None
                }
            });
            if first == Some(true) {
                let v = fresh();
                args.insert(a.to_string(), v);
                for l in out[run..].iter_mut() {
                    if !l.trim_start().starts_with('#') {
                        *l = retoken(l, &mut |w| (w == *a).then(|| v.to_string()));
                    }
                }
            }
        }

        let prefix = format!("{name}$");
        let mut regs: BTreeMap<String, &'static str> = BTreeMap::new();
        let mut params = true;
        for l in &callee.body {
            if l.trim_start().starts_with('#') {
                out.push(l.clone());
                continue;
            }
            // The leading copies from argument registers take the
            // caller's values.
            let words: Vec<&str> = l.split([' ', ',']).filter(|w| !w.is_empty()).collect();
            params &= matches!(words.as_slice(), ["mv", _, a] if ARGS.contains(a));
            out.push(retoken(l, &mut |w| {
                if w.starts_with('%') {
                    Some(regs.entry(w.to_string()).or_insert_with(&mut *fresh).to_string())
                } else if w.starts_with(&prefix) {
                    Some(format!("{w}_{k}"))
                } else if params {
                    args.get(w).map(|v| v.to_string())
                } else {
                    None
                }
            }));
        }
        out.push(format!("{name}$ret_{k}:"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// core's `fmt_inner` for u128 as `detrytus ll` lowered it inside one
    /// trylobite program (its first line: results, slots, stack_params).
    /// Its virtual registers' numbers depend on the rest of the program,
    /// and so does the order the allocator meets them in: with these, it
    /// once spilled a spill's own temporary, which only makes another,
    /// a thousand times over, and gave up.
    #[test]
    fn a_spills_temporary_is_never_spilled_again() {
        assert!(fmt_inner(0).is_ok());
    }

    /// `fmt_inner`, its registers' numbers `by` higher.
    fn fmt_inner(by: usize) -> Result<Vec<String>, String> {
        let text = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/ll/spill_loop.txt"));
        let (head, body) = text.split_once('\n').unwrap();
        let head: Vec<&str> = head.split(' ').collect();
        let higher = |token: &str| {
            let n: usize = token.strip_prefix('%')?.parse().ok()?;
            Some(vreg(n + by).to_string())
        };
        finish(Func {
            name: "fmt_inner",
            results: head[0].parse().unwrap(),
            slots: head[1].parse().unwrap(),
            stack_params: head[2] == "true",
            body: body.lines().map(|l| retoken(l, &mut |t| higher(t))).collect(),
        })
    }

    /// Where a function's registers start in the module makes no
    /// difference to its code (#131). `fmt_inner` fills the registers
    /// and spills, so nearly any change of order shows; its numbers
    /// are 914 to 2,264, and those added take them past a power of ten
    /// part of the way, where plain numbers' order as strings turns
    /// over.
    #[test]
    fn a_function_does_not_depend_on_where_its_registers_start() {
        let first = fmt_inner(0).unwrap();
        for by in [60, 8_500, 97_737] {
            assert!(fmt_inner(by).unwrap() == first, "{by} higher");
        }
    }

    /// Coalescing keeps each class's count of busy neighbours as merges
    /// go, rather than counting for every Briggs test. Random graphs,
    /// with few colours so classes cross the busy line often, merged at
    /// random: every count, and every Briggs answer, matches counting
    /// afresh.
    #[test]
    fn coalescing_keeps_its_busy_counts_right() {
        let mut seed = 12345u64;
        let mut rand = |n: usize| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as usize % n
        };
        let fixed = ["a0", "a1", "t0"];
        for _ in 0..200 {
            let n = 4 + rand(20);
            let reg = |i: usize| if i < 3 { fixed[i].to_string() } else { format!("%{i}") };
            let mut adj: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
            for v in 3..n {
                adj.entry(reg(v)).or_default();
                for _ in 0..rand(6) {
                    let u = rand(n);
                    if u != v {
                        adj.get_mut(&reg(v)).unwrap().insert(reg(u));
                        if u >= 3 {
                            adj.entry(reg(u)).or_default().insert(reg(v));
                        }
                    }
                }
            }
            let (mut c, _) = Classes::new(adj, &[], 3);
            let m = c.names.len();
            for _ in 0..m {
                let (a, b) = (c.find(rand(m)), c.find(rand(m)));
                if a == b || c.adj[a].contains(&b) || (!c.is_virtual(a) && !c.is_virtual(b)) {
                    continue;
                }
                let (keep, gone) = if c.is_virtual(a) { (b, a) } else { (a, b) };
                let both: BTreeSet<usize> = c.adj[keep].union(&c.adj[gone]).copied().collect();
                let briggs = both.iter().filter(|&&u| c.busy(u)).count() >= c.k;
                let refused = matches!(c.verdict(&fixed, keep, gone), Verdict::Refused);
                assert_eq!(refused, briggs && c.is_virtual(keep));
                c.merge(keep, gone);
                let roots: Vec<usize> = (0..m).filter(|&s| c.find(s) == s).collect();
                for s in roots {
                    let count = c.adj[s].iter().filter(|&&u| c.busy(u)).count();
                    assert_eq!(c.busy_near[s], count);
                }
            }
        }
    }
}
