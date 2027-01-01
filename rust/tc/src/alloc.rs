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
//!    of values written once are read through. Constants are folded
//!    into what uses them: arithmetic on them, the branches they
//!    decide, a multiply by 3^k as a shift.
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
//!    is built around what was used, a call the return follows is made a
//!    jump that gives the frame back first (a tail call, [`tail_calls`]),
//!    and the code that only ends in a call that never returns (a panic)
//!    goes after the return.
//!
//! Small functions that make no `call` (a panic's `callnr` aside) are
//! copied into their callers before all this ([`inline`]); constants are
//! folded by [`fold`].

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

mod fold;
pub mod watch;
pub(crate) use fold::pow3_exponent;
use fold::{IMM_MAX, fold};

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
/// The ternary float instructions (isa.md 7.11) of the form rd, rs1,
/// rs2, and of the form rd, rs1. Most also raise flags in fcsr (all but
/// fmin, fmax, fcmp and fclass), so none is dropped when its result is
/// unused.
const FLOAT3: [&str; 10] =
    ["fadd", "fsub", "fmul", "fdiv", "fmin", "fmax", "fcmp", "feq", "flt", "fle"];
const FLOAT2: [&str; 5] = ["fsqrt", "fclass", "fcvt.f.i", "fcvt.i.f", "fcvt.i.f.rtz"];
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
struct Effects<'a> {
    defs: Vec<&'a str>,
    uses: Vec<&'a str>,
    targets: Vec<&'a str>,
    /// Whether control can go on to the next line.
    falls: bool,
    /// It must stay even when nothing reads its result.
    keep: bool,
    /// `mv rd, rs`: the two may share a register.
    copy: Option<(&'a str, &'a str)>,
}

fn tracked(r: &str) -> bool {
    r.starts_with('%') || ARGS.contains(&r) || TEMPS.contains(&r)
}

/// The register in `off(reg)`, if the operand is one.
fn base_of(arg: &str) -> Option<&str> {
    let open = arg.find('(')?;
    arg.ends_with(')').then(|| &arg[open + 1..arg.len() - 1])
}

/// `s` if the allocator tracks it.
fn reg(s: &str) -> Option<&str> {
    tracked(s).then_some(s)
}

fn clobbered() -> Vec<&'static str> {
    ARGS.iter().chain(TEMPS.iter()).copied().collect()
}

/// The atomics (isa.md 7.9), whose mnemonics carry an ordering suffix.
const ATOMICS: [&str; 8] = ["lr", "sc", "amoswap", "amoadd", "amomin", "amomax", "amotlut", "cas"];

/// The atomic `op` is, its ordering suffix (`.aq`, `.rl`, `.aqrl`) aside.
fn atomic(op: &str) -> Option<&'static str> {
    let (base, suffix) = op.split_once('.').unwrap_or((op, ""));
    let ordered = ["", "aq", "rl", "aqrl"].contains(&suffix);
    ATOMICS.iter().copied().find(|a| *a == base && ordered)
}

fn effects(line: &Line) -> Effects<'_> {
    let mut e = Effects { falls: true, ..Default::default() };
    match line {
        Line::Text(_) | Line::Label(_) => {}
        Line::Raw(_) => {
            e.uses = ARGS.to_vec();
            e.defs = clobbered();
            e.keep = true;
        }
        Line::Op { op, args } => {
            let op = op.as_str();
            let arg = |i: usize| args.get(i).map_or("", String::as_str);
            if ALU3.contains(&op) {
                e.defs.extend(reg(arg(0)));
                e.uses.extend(reg(arg(1)));
                e.uses.extend(reg(arg(2)));
                // A division traps on a zero divisor (isa.md 7.1), so it
                // stays even when nothing reads its result, as a load does.
                if ["div", "rem", "divr", "remr"].contains(&op) {
                    e.keep = true;
                }
            } else if ALU2.contains(&op) {
                e.defs.extend(reg(arg(0)));
                e.uses.extend(reg(arg(1)));
                if op == "mv" && tracked(arg(0)) && tracked(arg(1)) {
                    e.copy = Some((arg(0), arg(1)));
                }
            } else if FLOAT3.contains(&op) || FLOAT2.contains(&op) || op == "fma" {
                e.defs.extend(reg(arg(0)));
                for a in &args[1..] {
                    e.uses.extend(reg(a));
                }
                e.keep = true;
            } else if op == "tins" {
                // Changes only a field of rd, so reads it too.
                e.defs.extend(reg(arg(0)));
                e.uses.extend(reg(arg(0)));
                e.uses.extend(reg(arg(1)));
            } else if ["tmove", "tfill", "bsum"].contains(&op) {
                // A block operation (isa.md 7.14) moves its addresses on,
                // counts its count down and adds to its sum: it reads and
                // writes all three, but for the tryte `tfill` only reads.
                for (i, a) in args.iter().enumerate() {
                    e.uses.extend(reg(a));
                    if !(op == "tfill" && i == 1) {
                        e.defs.extend(reg(a));
                    }
                }
                e.keep = true;
            } else if op == "li" || op == "la" {
                e.defs.extend(reg(arg(0)));
            } else if op == "lw" || op == "lt" || op == "bld" || op == "blds" {
                e.defs.extend(reg(arg(0)));
                e.uses.extend(base_of(arg(1)).and_then(reg));
                e.keep = true;
            } else if let Some(atomic) = atomic(op) {
                // `lr rd, (rs1)`, `cas rd, rs2, (rs1)`, the rest `rd, rs2,
                // (rs1)` (amotlut with its table after): each writes rd
                // and reaches memory; `cas` reads its expected value
                // from rd (isa.md 7.9).
                e.defs.extend(reg(arg(0)));
                if atomic == "cas" {
                    e.uses.extend(reg(arg(0)));
                }
                for a in &args[1..] {
                    e.uses.extend(base_of(a).map_or(reg(a), reg));
                }
                e.keep = true;
            } else if op == "sw" || op == "st" || op == "bst" {
                e.uses.extend(reg(arg(0)));
                e.uses.extend(base_of(arg(1)).and_then(reg));
                e.keep = true;
            } else if BRANCH2.contains(&op) {
                e.uses.extend(reg(arg(0)));
                e.uses.extend(reg(arg(1)));
                e.targets.push(arg(2));
                e.keep = true;
            } else if BRANCH1.contains(&op) {
                e.uses.extend(reg(arg(0)));
                e.targets.push(arg(1));
                e.keep = true;
            } else if op == "br3" {
                e.uses.extend(reg(arg(0)));
                e.targets.push(arg(1));
                e.targets.push(arg(2));
                e.keep = true;
            } else if op == "ret" {
                // Written only once registers are given, where a jump to
                // the return of a function with no frame was ([`finish`]).
                e.falls = false;
                e.keep = true;
            } else if op == "j" {
                e.targets.push(arg(0));
                e.falls = false;
                e.keep = true;
            } else if op == "jtab" {
                // `jtab reg, TABLE, L0, L1, ...`: a jump to the address in
                // reg, which is one of the labels', read from the table of
                // them that [`render`] puts after it, at TABLE.
                e.uses.extend(reg(arg(0)));
                e.targets.extend(args[2..].iter().map(String::as_str));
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
                // A fence, bare (an acquire-side atomic fence, docs/rust.md,
                // Atomics) or with its sets (`fence r, rw`, Tryst's ordered
                // loads and stores), touches no register, but must stay
                // where it is.
                e.keep = true;
            } else if op == "hload" || op == "hstore" || op == "hcall" {
                // `hload SYM` / `hstore SYM`: a call to a small helper
                // that links through t6 and leaves the rest alone: it
                // reads an address in t5 (and, to store, a value in t4)
                // and changes t2..t6, a loaded value coming back in t4
                // (docs/rust.md, Size). `hcall SYM` reads nothing (the
                // lock helpers). Each becomes `jal t6, SYM`.
                if op != "hcall" {
                    e.uses.push("t5");
                }
                if op == "hstore" {
                    e.uses.push("t4");
                }
                e.defs = vec!["t2", "t3", "t4", "t5", "t6"];
                e.keep = true;
            } else if op == "callr" {
                // `callr reg, n`: a call through a register (a function
                // pointer), with n arguments; it becomes `jalr ra, 0(reg)`.
                let n: usize = arg(1).parse().unwrap_or(ARGS.len());
                e.uses = ARGS[..n.min(ARGS.len())].to_vec();
                e.uses.extend(reg(arg(0)));
                e.defs = clobbered();
                e.keep = true;
            } else if op == "callnr" || op == TAIL {
                // `callnr SYM, n`: a call of a function that never returns
                // (Tryst's `tryst_panic`): it reads its arguments, and
                // control goes nowhere after it, so nothing is live across
                // it and it needs no `ra` kept. It becomes `call SYM`. A
                // tail call ([`tail_calls`]) is the same to this function.
                let n: usize = args.last().and_then(|a| a.parse().ok()).unwrap_or(ARGS.len());
                e.uses = ARGS[..n.min(ARGS.len())].to_vec();
                e.falls = false;
                e.keep = true;
            } else if op == "call" || op == "sys" {
                let n: usize = args.last().and_then(|a| a.parse().ok()).unwrap_or(ARGS.len());
                e.uses = ARGS[..n.min(ARGS.len())].to_vec();
                // A system call answers in argument registers and leaves
                // the rest as they were (trice.md 10).
                e.defs = if op == "sys" { ARGS.to_vec() } else { clobbered() };
                e.keep = true;
            } else {
                // Anything else is taken to read and change everything a
                // call may.
                e.uses = ARGS.to_vec();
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
        Line::Op { op, args } if op == "jtab" => {
            let words = args[2..].chunks(8).map(|c| format!("\n        .word {}", c.join(", ")));
            format!("        jalr  zero, 0({})\n{}:{}", args[0], args[1], words.collect::<String>())
        }
        Line::Op { op, args } if op == "hload" || op == "hstore" || op == "hcall" => {
            format!("        jal   t6, {}", args[0])
        }
        Line::Op { op, args } => {
            // A call's argument count was for the allocator only.
            let (op, args) = match op.as_str() {
                "call" | "sys" => (op.as_str(), &args[..args.len().saturating_sub(1)]),
                "callnr" => ("call", &args[..args.len().saturating_sub(1)]),
                _ => (op.as_str(), &args[..]),
            };
            if args.is_empty() {
                format!("        {op}")
            } else {
                format!("        {op:<5} {}", args.join(", "))
            }
        }
    }
}

/// `line` as code generation writes it, so that [`parse`] reads it back
/// the same: the IR, not the assembly [`render`] makes of it.
fn ir_line(line: &Line) -> String {
    match line {
        Line::Text(t) => t.clone(),
        Line::Label(l) => format!("{l}:"),
        Line::Raw(r) => format!("{RAW}{r}"),
        Line::Op { op, args } if args.is_empty() => format!("        {op}"),
        Line::Op { op, args } => format!("        {op:<5} {}", args.join(", ")),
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

/// What an instruction reads and writes, as numbers: [`Effects`] with
/// each register replaced by its number in [`Facts`].
struct Fx {
    defs: Vec<usize>,
    uses: Vec<usize>,
    targets: Vec<String>,
    falls: bool,
    keep: bool,
    copy: Option<(usize, usize)>,
}

/// A function's tracked registers as numbers, for the passes that look
/// at every line: the same registers, in the same order as their names
/// sort as strings (so `%` ones first, then `a0`.., then `t0`..), and
/// each line's effects on them. Looking registers up by name once,
/// not at every pass, is what keeps these passes cheap.
struct Facts {
    names: Vec<String>,
    /// The virtual registers are the first `virt` numbers.
    virt: usize,
    fx: Vec<Fx>,
}

impl Facts {
    /// The facts of `lines`. The registers the function returns in are
    /// numbered even when no line names them: they are live at the end.
    fn new(lines: &[Line], returns: usize) -> Self {
        let all: Vec<Effects> = lines.iter().map(effects).collect();
        let mut names: Vec<&str> = ARGS[..returns].to_vec();
        names.extend(all.iter().flat_map(|e| e.defs.iter().chain(&e.uses)).copied());
        names.sort_unstable();
        names.dedup();
        let number: HashMap<&str, usize> = names.iter().enumerate().map(|(i, n)| (*n, i)).collect();
        let id = |r: &&str| number[*r];
        let fx = all
            .iter()
            .map(|e| Fx {
                defs: e.defs.iter().map(id).collect(),
                uses: e.uses.iter().map(id).collect(),
                targets: e.targets.iter().map(|t| t.to_string()).collect(),
                falls: e.falls,
                keep: e.keep,
                copy: e.copy.as_ref().map(|(a, b)| (id(a), id(b))),
            })
            .collect();
        let virt = names.iter().take_while(|n| n.starts_with('%')).count();
        let names = names.into_iter().map(String::from).collect();
        Facts { names, virt, fx }
    }
}

/// Liveness over the control flow graph: the blocks, and the registers
/// live at the end of each. What is live after a line is found from
/// that, walking its block backward ([`Flow::walk`]), so no set is kept
/// for every line.
struct Flow {
    /// Each block's first line, and the one after its last.
    blocks: Vec<(usize, usize)>,
    /// The blocks control may go to from each; `blocks.len()` is the
    /// function's end.
    succs: Vec<Vec<usize>>,
    /// The registers live out of a block, in order.
    live_out: Vec<Vec<usize>>,
}

/// `a` and `b` merged, in order, each number once.
fn sorted_union(mut a: Vec<usize>, b: impl Iterator<Item = usize>) -> Vec<usize> {
    a.extend(b);
    a.sort_unstable();
    a.dedup();
    a
}

impl Flow {
    fn new(lines: &[Line], facts: &Facts, returns: usize) -> Self {
        let fx = &facts.fx;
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
        let mut at_label: HashMap<&str, usize> = HashMap::new();
        for (b, &(s, e)) in blocks.iter().enumerate() {
            for line in &lines[s..e] {
                match line {
                    Line::Label(l) => {
                        at_label.insert(l, b);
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
                let last =
                    (s..e).rev().find(|&i| matches!(lines[i], Line::Op { .. } | Line::Raw(_)));
                let mut falls = true;
                if let Some(i) = last {
                    for t in &fx[i].targets {
                        out.push(at_label.get(t.as_str()).copied().unwrap_or(exit));
                    }
                    falls = fx[i].falls;
                }
                if falls {
                    out.push(if b + 1 < blocks.len() { b + 1 } else { exit });
                }
                out
            })
            .collect();
        // What a block reads before it writes it, and what it writes.
        let mut written = vec![false; facts.names.len()];
        let (reads, writes): (Vec<Vec<usize>>, Vec<Vec<usize>>) = blocks
            .iter()
            .map(|&(s, e)| {
                let (mut reads, mut writes) = (Vec::new(), Vec::new());
                for f in &fx[s..e] {
                    reads.extend(f.uses.iter().copied().filter(|&u| !written[u]));
                    for &d in &f.defs {
                        if !written[d] {
                            written[d] = true;
                            writes.push(d);
                        }
                    }
                }
                for &d in &writes {
                    written[d] = false;
                }
                writes.sort_unstable();
                (sorted_union(reads, std::iter::empty()), writes)
            })
            .unzip();
        let exit_live: Vec<usize> = (0..returns)
            .map(|r| facts.names.binary_search_by(|n| n.as_str().cmp(ARGS[r])).unwrap())
            .collect();
        let mut live_in = vec![Vec::<usize>::new(); blocks.len()];
        let mut live_out = vec![Vec::<usize>::new(); blocks.len()];
        loop {
            let mut changed = false;
            for b in (0..blocks.len()).rev() {
                let mut out = Vec::new();
                for &s in &succs[b] {
                    out.extend(if s == exit { &exit_live } else { &live_in[s] }.iter().copied());
                }
                out.sort_unstable();
                out.dedup();
                let through = out.iter().copied().filter(|r| writes[b].binary_search(r).is_err());
                let live = sorted_union(reads[b].clone(), through);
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
        Flow { blocks, succs, live_out }
    }

    /// `live` set to the registers live out of block `b`.
    fn enter(&self, b: usize, live: &mut BTreeSet<usize>) {
        live.clear();
        live.extend(&self.live_out[b]);
    }

    /// Walk block `b` backward with one live set, calling `each` on each
    /// line with the registers live after it.
    fn walk(
        &self,
        b: usize,
        facts: &Facts,
        live: &mut BTreeSet<usize>,
        mut each: impl FnMut(usize, &BTreeSet<usize>),
    ) {
        self.enter(b, live);
        let (s, e) = self.blocks[b];
        for i in (s..e).rev() {
            each(i, live);
            for &d in &facts.fx[i].defs {
                live.remove(&d);
            }
            for &u in &facts.fx[i].uses {
                live.insert(u);
            }
        }
    }
}

/// Remove instructions whose results nothing reads, until none is left.
///
/// A round goes back through each block, and what reads only for an
/// instruction it removes does not count as reading, so a chain of them
/// in one block goes in one round and not one a link.
fn dead_code(lines: &mut Vec<Line>, returns: usize) {
    loop {
        let facts = Facts::new(lines, returns);
        let flow = Flow::new(lines, &facts, returns);
        let mut dead = vec![false; lines.len()];
        // The registers live after a line, less those only a dead line
        // reads: kept from line to line inside a block.
        let mut live = BTreeSet::new();
        for (b, &(s, e)) in flow.blocks.iter().enumerate() {
            flow.enter(b, &mut live);
            for i in (s..e).rev() {
                let f = &facts.fx[i];
                dead[i] = matches!(lines[i], Line::Op { .. })
                    && !f.keep
                    && !f.defs.is_empty()
                    && f.defs.iter().all(|&d| d < facts.virt && !live.contains(&d));
                if !dead[i] {
                    for &d in &f.defs {
                        live.remove(&d);
                    }
                    for &u in &f.uses {
                        live.insert(u);
                    }
                }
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
                match n.get_mut(d) {
                    Some(c) => *c += 1,
                    None => {
                        n.insert(d.to_string(), 1);
                    }
                }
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
        if matches!(line, Line::Label(_)) || e.defs.iter().any(|d| TEMPS.contains(d)) {
            held = Held::default();
            continue;
        }
        for d in &e.defs {
            held.forget(d);
        }
        // An atomic writes memory, or orders the loads after it, as a
        // fence does: a load before one is not a load after it.
        if let Line::Op { op, .. } = &line
            && (atomic(op).is_some() || op == "fence")
        {
            held.forget_loads();
        }
        if let Line::Op { op, args } = &line
            && ["sw", "st", "bst", "tmove", "tfill"].contains(&op.as_str())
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
        let (uses, first_is_def) = {
            let e = effects(line);
            (e.uses.iter().map(|u| u.to_string()).collect::<Vec<_>>(), !e.defs.is_empty())
        };
        for u in uses {
            let to = resolve(&u);
            if to != u {
                // Only the operands read: the copy itself becomes a
                // copy to itself, removed as dead.
                if let Line::Op { args, .. } = line {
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

/// Reuse values and fold constants ([`reuse`], [`fold`]) until neither
/// finds more: a fold can make a copy that reuse reads through, and a
/// value reused can make a register written once that a fold uses.
fn clean(lines: &mut Vec<Line>) {
    reuse(lines);
    while fold(lines) {
        reuse(lines);
    }
}

/// The registers values may be given, in order of preference: those a
/// call may change first, the saved ones (which cost a save) last.
fn colours() -> Vec<&'static str> {
    TEMPS.iter().chain(ARGS.iter().rev()).chain(SAVED.iter()).copied().collect()
}

/// The interference graph on registers' numbers, and the copies between
/// registers.
struct Graph {
    names: Vec<String>,
    /// The virtual registers are the first `virt` numbers.
    virt: usize,
    /// Each virtual register's neighbours, in order: the registers live
    /// where it is written, and those it is live where they are written.
    /// A fixed register's list is empty: the graph has only the virtual
    /// registers' side.
    adj: Vec<Vec<usize>>,
    moves: Vec<(usize, usize)>,
    /// What spilling each virtual register costs: a load before each
    /// line that reads it and a store after each that writes it (`spill`).
    cost: Vec<u64>,
}

impl Graph {
    /// How good a register is to spill while it has `degree` neighbours:
    /// the more neighbours it frees a register for, and the fewer loads
    /// and stores it would need, the better (#125). A spill's own
    /// temporary, or a register `legalise` made, is worth nothing, so
    /// simplify takes it out last and it is coloured before the values
    /// beside it: spilling it would only make another just like it.
    fn spill_worth(&self, v: usize, degree: usize) -> u64 {
        if made_here(&self.names[v]) {
            return 0;
        }
        ((degree as u64) << 24) / self.cost[v].max(1)
    }
}

/// The interference graph (each virtual register and the registers live
/// where it is written, both ways) and the copies between registers.
fn graph(lines: &[Line], returns: usize) -> Graph {
    let facts = Facts::new(lines, returns);
    let flow = Flow::new(lines, &facts, returns);
    let mut adj = vec![BTreeSet::new(); facts.names.len()];
    let mut live = BTreeSet::new();
    let mut here = Vec::new();
    for b in 0..flow.blocks.len() {
        flow.walk(b, &facts, &mut live, |i, live| {
            let f = &facts.fx[i];
            if f.defs.is_empty() {
                return;
            }
            here.clear();
            here.extend(live.iter().copied());
            for &d in &f.defs {
                for &l in &here {
                    if l == d || f.copy.is_some_and(|(_, src)| src == l) {
                        continue;
                    }
                    if d < facts.virt {
                        adj[d].insert(l);
                    }
                    if l < facts.virt {
                        adj[l].insert(d);
                    }
                }
            }
        });
    }
    // A block operation's three registers must differ (isa.md 7.14),
    // though its tryte, sum or count may hold the value another does: none of
    // them may share a register, by a copy merged or a colour.
    for (i, line) in lines.iter().enumerate() {
        if matches!(line, Line::Op { op, .. } if ["tmove", "tfill", "bsum"].contains(&op.as_str()))
        {
            let f = &facts.fx[i];
            let regs: BTreeSet<usize> = f.uses.iter().chain(&f.defs).copied().collect();
            for &a in &regs {
                for &b in regs.iter().filter(|&&b| b != a) {
                    if a < facts.virt {
                        adj[a].insert(b);
                    }
                }
            }
        }
    }
    let moves = facts.fx.iter().filter_map(|f| f.copy).collect();
    let adj = adj.into_iter().map(|n| n.into_iter().collect()).collect();
    let mut cost = vec![0; facts.virt];
    for f in &facts.fx {
        for side in [&f.uses, &f.defs] {
            let mut regs: Vec<usize> = side.iter().copied().filter(|&r| r < facts.virt).collect();
            regs.sort_unstable();
            regs.dedup();
            for r in regs {
                cost[r] += 1;
            }
        }
    }
    Graph { names: facts.names, virt: facts.virt, adj, moves, cost }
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
    /// The classes before any merge, one a register, from the graph's
    /// neighbour lists.
    fn new(names: Vec<String>, adj: &[Vec<usize>], k: usize) -> Self {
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
        for (v, ns) in adj.iter().enumerate() {
            for &u in ns {
                c.adj[v].insert(u);
                c.adj[u].insert(v);
            }
        }
        for s in 0..n {
            c.busy_near[s] = c.adj[s].iter().filter(|&&u| c.busy(u)).count();
        }
        c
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
    let Graph { names, adj, moves, .. } = graph(lines, returns);
    // The graph, kept up to date with the merges (the merged class's
    // neighbours are both sides'), so it is built once.
    let mut classes = Classes::new(names, &adj, palette.len());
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

/// The order to take the virtual registers out of the graph in
/// (simplify): one with fewer neighbours than colours, the first by
/// name, or else the best to spill ([`Graph::spill_worth`]), the last
/// of those by name, optimistically.
/// Colouring goes through the order backward.
fn simplify(g: &Graph, k: usize) -> Vec<usize> {
    let mut degree: Vec<usize> = g.adj.iter().map(Vec::len).collect();
    let mut low: BTreeSet<usize> = (0..g.virt).filter(|&v| degree[v] < k).collect();
    // The rest, by worth and then name: the last is the one to take.
    let worth = |v: usize, d: usize| g.spill_worth(v, d);
    let mut high: BTreeSet<(u64, usize)> =
        (0..g.virt).filter(|&v| degree[v] >= k).map(|v| (worth(v, degree[v]), v)).collect();
    let mut gone = vec![false; g.virt];
    let mut order = Vec::with_capacity(g.virt);
    while let Some(pick) = low.pop_first().or_else(|| high.pop_last().map(|(_, v)| v)) {
        gone[pick] = true;
        for &n in g.adj[pick].iter().filter(|&&n| n < g.virt && !gone[n]) {
            if degree[n] == k {
                high.remove(&(worth(n, k), n));
                low.insert(n);
            } else if degree[n] > k {
                high.remove(&(worth(n, degree[n]), n));
                high.insert((worth(n, degree[n] - 1), n));
            }
            degree[n] -= 1;
        }
        order.push(pick);
    }
    order
}

/// Colour the interference graph: a register for every virtual one, or
/// the virtual registers that must be spilled.
fn colour(lines: &[Line], returns: usize) -> Result<HashMap<String, &'static str>, Vec<String>> {
    let g = graph(lines, returns);
    let (names, adj, moves) = (&g.names, &g.adj, &g.moves);
    let palette = colours();
    let k = palette.len();
    let order = simplify(&g, k);
    // The place of a register in the palette, if it is in it: a virtual
    // one by what it was given so far.
    let index: HashMap<&str, usize> =
        names.iter().enumerate().map(|(i, n)| (n.as_str(), i)).collect();
    let mut given: Vec<Option<usize>> = vec![None; g.virt];
    let place = |r: &str, given: &[Option<usize>]| -> Option<usize> {
        if r.starts_with('%') {
            given[*index.get(r)?]
        } else {
            palette.iter().position(|p| *p == r)
        }
    };
    // The moves and the lines each register is in, in order, so looking
    // for a register's partner visits only those.
    let mut moves_of: Vec<Vec<usize>> = vec![Vec::new(); g.virt];
    for (i, &(a, b)) in moves.iter().enumerate() {
        for r in [a, b] {
            if r < g.virt && moves_of[r].last() != Some(&i) {
                moves_of[r].push(i);
            }
        }
    }
    let mut lines_of: Vec<Vec<usize>> = vec![Vec::new(); g.virt];
    for (i, line) in lines.iter().enumerate() {
        if let Line::Op { args, .. } = line {
            for r in args.iter().filter_map(|a| index.get(a.as_str())).filter(|&&r| r < g.virt) {
                if lines_of[*r].last() != Some(&i) {
                    lines_of[*r].push(i);
                }
            }
        }
    }
    let mut spills: Vec<usize> = Vec::new();
    let mut used_saved = [false; 32];
    for &v in order.iter().rev() {
        let mut taken = 0u32;
        for &n in &adj[v] {
            let c = if n < g.virt { given[n] } else { place(&names[n], &given) };
            if let Some(c) = c {
                taken |= 1 << c;
            }
        }
        let free: Vec<usize> = (0..k).filter(|c| taken >> c & 1 == 0).collect();
        if free.is_empty() {
            // A spill's own temporary lives across one instruction:
            // spilling it again only makes another just like it, for
            // ever. So may a register `legalise` made: in a frame past an
            // immediate's reach its reload is built in `%far` registers
            // again. Spill the value live beside it best to spill instead.
            let pick = if made_here(&names[v]) {
                adj[v]
                    .iter()
                    .copied()
                    .filter(|&n| n < g.virt && !made_here(&names[n]))
                    .max_by_key(|&n| g.spill_worth(n, adj[n].len()))
                    .unwrap_or(v)
            } else {
                v
            };
            if !spills.contains(&pick) {
                spills.push(pick);
            }
            continue;
        }
        let free_at = |c: Option<usize>| c.filter(|c| free.contains(c));
        // Prefer the register of a value this one is copied from or to.
        let partner = moves_of[v].iter().map(|&i| moves[i]).find_map(|(a, b)| {
            let other = if a == v {
                b
            } else if b == v {
                a
            } else {
                return None;
            };
            free_at(place(&names[other], &given))
        });
        // Else the register of an operand of the instruction that writes
        // this one, or of the result of one reading it: `rd = rd op rs`
        // has a compressed form (isa.md 6.1), `rd = rs1 op rs2` none.
        let partner = partner.or_else(|| {
            let name = names[v].as_str();
            lines_of[v].iter().map(|&i| &lines[i]).find_map(|line| {
                let Line::Op { op, args } = line else { return None };
                let two =
                    ALU3.contains(&op.as_str()) || ["addi", "shi", "cmpi"].contains(&op.as_str());
                if !two || args.len() < 2 {
                    return None;
                }
                let swaps = ["add", "mul", "min", "max", "tmin", "tmax"].contains(&op.as_str());
                let mut others: Vec<&String> = Vec::new();
                if args[0] == name {
                    others.push(&args[1]);
                    if swaps {
                        others.extend(args.get(2));
                    }
                } else if args[1] == name || (swaps && args.get(2).is_some_and(|a| a == name)) {
                    others.push(&args[0]);
                }
                others.into_iter().find_map(|o| free_at(place(o, &given)))
            })
        });
        let choice = partner.unwrap_or_else(|| {
            if SAVED.contains(&palette[free[0]]) {
                free.iter().copied().find(|&c| used_saved[c]).unwrap_or(free[0])
            } else {
                free[0]
            }
        });
        if SAVED.contains(&palette[choice]) {
            used_saved[choice] = true;
        }
        given[v] = Some(choice);
    }
    if !spills.is_empty() {
        return Err(spills.into_iter().map(|v| names[v].clone()).collect());
    }
    Ok((0..g.virt).map(|v| (names[v].clone(), palette[given[v].unwrap()])).collect())
}

/// Keep `v` in the frame word at `off` from `s0`: load it before each
/// use, store it after each write, through a new short-lived register.
/// The prefix of a spill's temporaries (spill).
const SPILL: &str = "%spill";

/// Whether `name` is a register the allocator made itself, for a spill
/// ([`spill`]) or an immediate out of reach ([`legalise`]).
fn made_here(name: &str) -> bool {
    name.starts_with(SPILL) || name.starts_with(FAR)
}

fn spill(lines: &mut Vec<Line>, v: &str, off: i128, fresh: &mut usize) {
    let mut out = Vec::with_capacity(lines.len());
    for mut line in lines.drain(..) {
        let e = effects(&line);
        let used = e.uses.contains(&v);
        let defined = e.defs.contains(&v);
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

/// The prefix of the registers [`legalise`] makes.
const FAR: &str = "%far";

/// Whether `v` fits the immediate of formats I and S.
fn fits(v: i128) -> bool {
    v.abs() <= IMM_MAX
}

/// Builds in a register each offset and `addi` immediate past the 16
/// trits an instruction holds (isa.md 6): a constant index or a field
/// far into a big static, or a slot or spill far down a big frame.
/// `lw r, K(b)` becomes `li x, K`, `add y, b, x`, `lw r, 0(y)`, and
/// `addi d, s, K` becomes `li x, K`, `add d, s, x`; folding keeps them
/// apart, since it makes only immediates that fit.
fn legalise(lines: &mut Vec<Line>, fresh: &mut usize) {
    let mut far = || {
        *fresh += 1;
        format!("{FAR}{fresh}")
    };
    let li = |r: &str, k: i128| Line::Op { op: "li".into(), args: vec![r.into(), k.to_string()] };
    let mut out = Vec::with_capacity(lines.len());
    for mut line in lines.drain(..) {
        if let Line::Op { op, args } = &mut line {
            let imm = args.get(2).and_then(|a| a.parse::<i128>().ok());
            if op == "addi"
                && let Some(k) = imm.filter(|&k| !fits(k))
            {
                let x = far();
                out.push(li(&x, k));
                *op = "add".into();
                args[2] = x;
            }
            for a in args.iter_mut() {
                let Some(base) = base_of(a).map(String::from) else { continue };
                let Ok(off) = a[..a.len() - base.len() - 2].parse::<i128>() else { continue };
                if fits(off) {
                    continue;
                }
                let (x, y) = (far(), far());
                out.push(li(&x, off));
                out.push(Line::Op { op: "add".into(), args: vec![y.clone(), base, x] });
                *a = format!("0({y})");
            }
        }
        out.push(line);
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
        let targets: Vec<String> = effects(line).targets.iter().map(|t| t.to_string()).collect();
        if let Line::Op { args, .. } = line
            && !targets.is_empty()
        {
            for a in args.iter_mut() {
                if targets.contains(a) {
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
            .flat_map(|l| -> Vec<String> {
                match l {
                    Line::Raw(r) => r
                        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '$'))
                        .map(str::to_string)
                        .collect(),
                    _ => effects(l).targets.into_iter().map(str::to_string).collect(),
                }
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
                    // A table stays: the `la` before it names it.
                    let e = effects(line);
                    if !e.targets.is_empty()
                        && op != "jtab"
                        && e.targets.iter().all(|t| next_label(lines, i).as_deref() == Some(*t))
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

/// Trytes in a page (platform.md, Memory map): a stack probe's stride.
const PAGE: i128 = 19683;

/// The stores that probe a frame of `frame` trytes before sp moves to
/// make it: the word just below sp, then a page lower at a time, top
/// down, then the frame's bottom. The caller's lowest store may be most
/// of a page above sp (a frame under a page whose locals are not written
/// yet has stored only its top words), so the first probe is within a
/// word of sp, and no two stores are more than a page apart. Then no
/// page is skipped: a stack run out stores into the page below its last
/// (the boot page, for Tryst's bare machine, docs/tryst.md section 9)
/// and faults there, where a frame of a page or more could otherwise
/// step over it. Memory below sp is free (abi.md 2.4), so the stores
/// change nothing. A smaller frame needs none: its first save (`ra`, or
/// in a leaf its first saved register) is within a word of the caller's
/// sp. (A frame with no frame pointer holds only `ra` and the saved
/// registers, never a page.)
fn probes(frame: i128) -> Vec<String> {
    if frame < PAGE {
        return Vec::new();
    }
    let mut at: Vec<i128> = (0..).map(|k| 3 + k * PAGE).take_while(|&d| d < frame).collect();
    at.push(frame);
    // Past an immediate's reach, through t0, which holds nothing on
    // entry (abi.md 2.1).
    at.into_iter()
        .flat_map(|d| match fits(d) {
            true => vec![format!("sw    zero, {}(sp)", -d)],
            false => vec![
                format!("li    t0, {}", -d),
                "add   t0, sp, t0".into(),
                "sw    zero, 0(t0)".into(),
            ],
        })
        .collect()
}

/// The most trytes a frame may have: all the RAM `detrytus` gives unless
/// told otherwise, 59,049 pages. No program could run one larger there,
/// and each page of a frame costs up to three lines of probes.
const FRAME_MOST: i128 = 59049 * PAGE;

/// Allocate registers for a function and build its frame: the lines
/// after its label.
pub fn finish(f: Func) -> Result<Vec<String>, String> {
    if !watch::on() {
        return finished(f);
    }
    let Func { name, results, slots, stack_params, ref body } = f;
    let (name, body) = (name.to_string(), body.clone());
    let code = finished(f);
    let (seen, before) = (code.clone(), None);
    watch::see(watch::Seen { name, results, slots, stack_params, body, code: seen, before });
    code
}

fn finished(f: Func) -> Result<Vec<String>, String> {
    let mut lines = parse(f.body);
    let mut fresh = 0;
    legalise(&mut lines, &mut fresh);
    clean(&mut lines);
    let mut spills: i128 = 0;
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
                legalise(&mut lines, &mut fresh);
            }
        }
    };
    for line in lines.iter_mut() {
        let regs: Vec<String> = {
            let e = effects(line);
            e.defs
                .into_iter()
                .chain(e.uses)
                .filter(|r| r.starts_with('%'))
                .map(String::from)
                .collect()
        };
        for r in regs {
            rename(line, &r, colours[&r]);
        }
    }
    let ret_label = format!("{}$ret", f.name);
    let (mut lines, cold) = cold_blocks(lines);
    // The return as a label at the end, so that tidying drops a jump or
    // branch to it from the line before (one that jumped over the cold
    // blocks, say); whether it is still there says whether anything
    // jumps to it.
    lines.push(Line::Label(ret_label.clone()));
    tidy(&mut lines);
    let memory = f.slots + spills;
    let fp = memory > 0 || f.stack_params;
    // Tidied again, a tail call's jump to the return goes, and so do
    // labels only that jump named.
    let marked = !fp && tail_calls(&mut lines, &cold);
    if marked {
        tidy(&mut lines);
    }
    let saved: Vec<&str> =
        SAVED.iter().copied().filter(|s| colours.values().any(|c| c == s)).collect();
    let calls = lines.iter().chain(&cold).any(|l| match l {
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
    let frameless = !fp && !calls && saved.is_empty();
    // With no frame left, a jump to the return is the return: what the
    // tail calls leave of an `if` whose other arm is a value.
    if marked && frameless {
        let end = end_labels(&lines);
        for l in lines.iter_mut() {
            if matches!(l, Line::Op { op, args } if op == "j" && end.contains(&args[0])) {
                *l = Line::Op { op: "ret".into(), args: Vec::new() };
            }
        }
        tidy(&mut lines);
    }
    let jumped = matches!(lines.last(), Some(Line::Label(l)) if *l == ret_label);
    if jumped {
        lines.pop();
    }
    // Whether control reaches the epilogue at the end: not when the
    // body's last line is a tail call (no label after it, which a jump
    // could reach) and nothing jumps to the return.
    let ends_in_tail = matches!(
        lines.iter().rev().find(|l| !matches!(l, Line::Text(_))),
        Some(Line::Op { op, .. }) if op == TAIL
    );
    let epilogue = jumped || !ends_in_tail;
    let ret = format!("{ret_label}:");
    let mut out = Vec::new();
    let emit = |out: &mut Vec<String>, s: String| out.push(format!("        {s}"));
    // The body, each tail call as the frame's restores, then a jump.
    let body = |restores: &[String]| -> Vec<String> {
        let mut body = Vec::new();
        for l in &lines {
            match l {
                Line::Op { op, args } if op == TAIL => {
                    body.extend(restores.iter().cloned());
                    body.push(format!("        j     {}", args[0]));
                }
                _ => body.push(render(l)),
            }
        }
        body
    };
    if frameless {
        // Nothing to keep: no frame (abi.md 2.4).
        out.extend(body(&[]));
        if jumped {
            out.push(ret.clone());
        }
        if epilogue {
            emit(&mut out, "ret".into());
        }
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
        let mut restores = Vec::new();
        for (k, r) in keep.iter().enumerate().rev() {
            emit(&mut restores, format!("lw    {r}, {}(sp)", frame - 3 - 3 * k as i128));
        }
        emit(&mut restores, format!("addi  sp, sp, {frame}"));
        out.extend(body(&restores));
        if jumped {
            out.push(ret.clone());
        }
        if epilogue {
            out.extend(restores);
            emit(&mut out, "ret".into());
        }
    } else {
        // A frame pointer: ra at -3(s0), the caller's s0 at -6, the
        // locals and spills below, then the saved registers.
        let save_at = |k: usize| -3 * (2 + memory + k as i128 + 1);
        let frame = 3 * (2 + memory + saved.len() as i128);
        if frame > FRAME_MOST {
            return Err(format!(
                "the function's locals need {frame} trytes of stack, more than {FRAME_MOST}, 59049 pages"
            ));
        }
        // The saved registers' stores or loads, from s0; past an
        // immediate's reach, from t0, which holds nothing on entry or at
        // the return (abi.md 2.1, 2.3).
        let saves = |out: &mut Vec<String>, op: &str| {
            let near = fits(save_at(saved.len()));
            if !near && !saved.is_empty() {
                emit(out, format!("li    t0, {}", save_at(0)));
                emit(out, "add   t0, s0, t0".into());
            }
            for (k, r) in saved.iter().enumerate() {
                match near {
                    true => emit(out, format!("{op}    {r}, {}(s0)", save_at(k))),
                    false => emit(out, format!("{op}    {r}, {}(t0)", -3 * k as i128)),
                }
            }
        };
        for p in probes(frame) {
            emit(&mut out, p);
        }
        if fits(frame) {
            emit(&mut out, format!("addi  sp, sp, {}", -frame));
            emit(&mut out, format!("sw    ra, {}(sp)", frame - 3));
            emit(&mut out, format!("sw    s0, {}(sp)", frame - 6));
            emit(&mut out, format!("addi  s0, sp, {frame}"));
        } else {
            // sp moved by a register, and ra and the caller's s0 saved
            // from the old sp, the new s0, never below sp (abi.md 2.4).
            emit(&mut out, format!("li    t0, {}", -frame));
            emit(&mut out, "add   sp, sp, t0".into());
            emit(&mut out, "sub   t0, sp, t0".into());
            emit(&mut out, "sw    ra, -3(t0)".into());
            emit(&mut out, "sw    s0, -6(t0)".into());
            emit(&mut out, "mv    s0, t0".into());
        }
        saves(&mut out, "sw");
        out.extend(body(&[]));
        if jumped {
            out.push(ret.clone());
        }
        saves(&mut out, "lw");
        // Both read before sp rises past them: nothing below sp is safe
        // (abi.md 2.4).
        emit(&mut out, "lw    ra, -3(s0)".into());
        emit(&mut out, "lw    t0, -6(s0)".into());
        emit(&mut out, "mv    sp, s0".into());
        emit(&mut out, "mv    s0, t0".into());
        emit(&mut out, "ret".into());
    }
    // Past the return, in the frame the body made: none of them returns.
    out.extend(cold.iter().map(render));
    Ok(out)
}

/// A tail call, as [`tail_calls`] marks it: `tail SYM, n`.
const TAIL: &str = "tail";

/// Mark the calls in tail position in `lines`, a function's body that
/// ends in its return label, as [`TAIL`]: a `call` that falls into the
/// return or is followed by a `j` to a label with only labels after it.
/// [`finish`] writes each as the frame's restores and a jump to the
/// callee, which then returns to this function's caller.
///
/// Only in a frame with no frame pointer, which holds nothing but ra and
/// saved registers, so nothing the callee is handed points into what is
/// given back; and not in a function with `asm`, which may rely on the
/// frame. Not marked: `callr` (a restore may change its register),
/// `callnr`, `sys` and the helper calls. Returns whether it marked any.
fn tail_calls(lines: &mut [Line], cold: &[Line]) -> bool {
    if lines.iter().chain(cold).any(|l| matches!(l, Line::Raw(_))) {
        return false;
    }
    let at_end = end_labels(lines);
    let mut marked = false;
    for i in 0..lines.len() {
        if !matches!(&lines[i], Line::Op { op, .. } if op == "call") {
            continue;
        }
        let next = lines[i + 1..].iter().find(|l| matches!(l, Line::Op { .. }));
        let tail = next.is_none_or(|l| {
            matches!(l, Line::Op { op, args }
                if op == "j" && args.first().is_some_and(|a| at_end.contains(a)))
        });
        if tail && let Line::Op { op, .. } = &mut lines[i] {
            *op = TAIL.into();
            marked = true;
        }
    }
    marked
}

/// The labels at the end of `lines`, which only the return follows (the
/// join of an `if` whose arms both return a call, say).
fn end_labels(lines: &[Line]) -> HashSet<String> {
    lines
        .iter()
        .rev()
        .filter(|l| !matches!(l, Line::Text(_)))
        .map_while(|l| match l {
            Line::Label(name) => Some(name.clone()),
            _ => None,
        })
        .collect()
}

/// `lines` without their cold blocks, and those blocks. A cold block
/// is a label (or a run of them) that control only jumps to, never
/// falls into, then straight-line code ending in a call that never
/// returns (`callnr`, a panic). Placed after the function's return
/// ([`finish`]), the code that returns runs on without jumping over
/// them. Blocks of the same code are kept once, the branches to the
/// others sent to it, since each copy of a small function brings its
/// own. A block a `br3` reaches stays where it is: `br3` reaches 3,280
/// words (isa.md 7.10), and code generation placed it within them.
fn cold_blocks(lines: Vec<Line>) -> (Vec<Line>, Vec<Line>) {
    let near: HashSet<String> = lines
        .iter()
        .filter(|l| matches!(l, Line::Op { op, .. } if op == "br3"))
        .flat_map(|l| effects(l).targets.iter().map(|t| t.to_string()).collect::<Vec<_>>())
        .collect();
    let mut hot: Vec<Line> = Vec::with_capacity(lines.len());
    let mut cold: Vec<Line> = Vec::new();
    let mut same: HashMap<String, String> = HashMap::new();
    let mut to: HashMap<String, String> = HashMap::new();
    let mut i = 0;
    while i < lines.len() {
        // Control falls in from the line before unless it is a jump or
        // the like; the function's first line it enters.
        let fallen = match hot.iter().rev().find(|l| !matches!(l, Line::Text(_))) {
            Some(l @ Line::Op { .. }) => effects(l).falls,
            _ => true,
        };
        let end =
            if matches!(lines[i], Line::Label(_)) && !fallen { cold_end(&lines, i) } else { None };
        let end = end.filter(|&e| {
            !lines[i..=e].iter().any(|l| matches!(l, Line::Label(n) if near.contains(n)))
        });
        let Some(end) = end else {
            hot.push(lines[i].clone());
            i += 1;
            continue;
        };
        let block = &lines[i..=end];
        let code: Vec<String> = block
            .iter()
            .filter(|l| matches!(l, Line::Op { .. }))
            .filter(|l| !matches!(l, Line::Op { op, args } if op == "mv" && args[0] == args[1]))
            .map(ir_line)
            .collect();
        let labels = block.iter().filter_map(|l| match l {
            Line::Label(name) => Some(name.clone()),
            _ => None,
        });
        match same.get(&code.join("\n")) {
            Some(first) => to.extend(labels.map(|l| (l, first.clone()))),
            None => {
                let first = labels.clone().next().expect("a cold block starts with a label");
                same.insert(code.join("\n"), first);
                cold.extend(block.iter().filter(|l| {
                    !matches!(l, Line::Op { op, args } if op == "mv" && args[0] == args[1])
                }).cloned());
            }
        }
        i = end + 1;
    }
    for line in hot.iter_mut() {
        let targets: Vec<String> = effects(line).targets.iter().map(|t| t.to_string()).collect();
        if let Line::Op { args, .. } = line {
            for a in args.iter_mut().filter(|a| targets.contains(a)) {
                if let Some(first) = to.get(a.as_str()) {
                    *a = first.clone();
                }
            }
        }
    }
    (hot, cold)
}

/// The last line of the cold block whose labels start at `lines[start]`
/// ([`cold_blocks`]), if one does.
fn cold_end(lines: &[Line], start: usize) -> Option<usize> {
    let mut code = false;
    for (i, line) in lines.iter().enumerate().skip(start) {
        match line {
            Line::Text(_) => {}
            Line::Label(_) if !code => {}
            Line::Label(_) | Line::Raw(_) => return None,
            Line::Op { op, .. } => {
                code = true;
                if op == "callnr" {
                    return Some(i);
                }
                let e = effects(line);
                if !e.targets.is_empty() || !e.falls {
                    return None;
                }
            }
        }
    }
    None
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

/// `body`, the code of function `name` leaving `results` words, if it
/// can be copied into its callers as Tryst copies (docs/tryst.md does not
/// say how): cleaned up as [`finish`] begins (values reused, dead code
/// removed), so a copy carries none of that, and its cost, the
/// instructions other than copies on the paths that return, laid out as
/// [`finish`] would lay them out. A call that never returns (`callnr`,
/// a panic) is on no such path, so a bounds check costs its compare and
/// branch and not its panic. Refused, as by [`inline_cost`]: a body with
/// a call that returns, memory in the frame, parameters on the stack or
/// `asm`.
pub fn inline_candidate(
    name: &str,
    body: &[String],
    results: usize,
    slots: i128,
    stack_params: bool,
) -> Option<(Vec<String>, usize)> {
    if slots > 0 || stack_params {
        return None;
    }
    let mut lines = parse(body.to_vec());
    let refused = |l: &Line| match l {
        Line::Raw(_) => true,
        Line::Op { op, .. } => op == "call",
        _ => false,
    };
    if lines.iter().any(refused) {
        return None;
    }
    clean(&mut lines);
    dead_code(&mut lines, results);
    let kept = lines.iter().map(ir_line).collect();
    Some((kept, returning_cost(lines, name, results)))
}

/// The instructions other than copies in `lines` on a path from the
/// entry to the return ([`inline_candidate`]), once the cold blocks are
/// out of the way and jumps to the next line gone.
fn returning_cost(lines: Vec<Line>, name: &str, results: usize) -> usize {
    let (mut lines, _) = cold_blocks(lines);
    lines.push(Line::Label(format!("{name}$ret")));
    tidy(&mut lines);
    let facts = Facts::new(&lines, results);
    let flow = Flow::new(&lines, &facts, results);
    let exit = flow.blocks.len();
    let mut entered = vec![false; exit + 1];
    let mut todo = vec![0];
    while let Some(b) = todo.pop() {
        if !std::mem::replace(&mut entered[b], true) && b < exit {
            todo.extend(&flow.succs[b]);
        }
    }
    // Backward from the end: a block returns if one it goes to does.
    let mut returns = vec![false; exit + 1];
    returns[exit] = true;
    loop {
        let mut changed = false;
        for b in (0..exit).rev() {
            if !returns[b] && flow.succs[b].iter().any(|&s| returns[s]) {
                returns[b] = true;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let hot = |b: usize| entered[b] && returns[b];
    // A table's entries are words of the copy too.
    let size = |l: &Line| match l {
        Line::Op { op, .. } if op == "mv" => 0,
        Line::Op { op, args } if op == "jtab" => args.len() - 1,
        Line::Op { .. } => 1,
        _ => 0,
    };
    let ops = |&(s, e): &(usize, usize)| lines[s..e].iter().map(size).sum::<usize>();
    flow.blocks.iter().enumerate().filter(|&(b, _)| hot(b)).map(|(_, r)| ops(r)).sum()
}

/// `line` with each register or label name passed through `f`. A name
/// takes the characters the assembler's do, `.` included, so a dotted
/// symbol (Tryst's `num.add`, its label `num.add$3`) is one name.
fn retoken(line: &str, f: &mut dyn FnMut(&str) -> Option<String>) -> String {
    let token = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '$' | '%' | '.');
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

/// What `f` makes of the effects of the one line `line`.
fn with_effects<R>(line: &str, f: impl FnOnce(&Effects) -> R) -> R {
    f(&effects(&parse(vec![line.to_string()])[0]))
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

        // The straight-line run before the call. A call that never
        // returns ends it too: it reads the argument registers, which
        // its line does not name, so what sets them must keep its names.
        let run = out
            .iter()
            .rposition(|l| {
                !l.trim_start().starts_with('#') && {
                    l.ends_with(':')
                        || l.starts_with(RAW)
                        || with_effects(l, |e| {
                            !e.targets.is_empty() || !e.falls || e.defs.len() > 1
                        })
                }
            })
            .map_or(0, |i| i + 1);
        let mut args: BTreeMap<String, &'static str> = BTreeMap::new();
        for a in ARGS.iter().take(n) {
            let first = out[run..].iter().find_map(|l| {
                if l.trim_start().starts_with('#') {
                    return None;
                }
                with_effects(l, |e| {
                    if e.uses.contains(a) {
                        Some(false)
                    } else if e.defs.contains(a) {
                        Some(true)
                    } else {
                        None
                    }
                })
            });
            // Where the value the call reads is set: the run's first
            // line, if it writes `a` before anything reads it; else its
            // last write of `a`, if that does not read `a` too. A
            // function's first call takes the second way: its parameters'
            // copies at its entry read the argument registers first.
            let from = match first {
                Some(true) => Some(run),
                Some(false) => (run..out.len())
                    .rev()
                    .filter(|&i| !out[i].trim_start().starts_with('#'))
                    .find(|&i| with_effects(&out[i], |e| e.defs.contains(a)))
                    .filter(|&i| !with_effects(&out[i], |e| e.uses.contains(a))),
                None => None,
            };
            if let Some(from) = from {
                let v = fresh();
                args.insert(a.to_string(), v);
                for l in out[from..].iter_mut() {
                    if !l.trim_start().starts_with('#') {
                        *l = retoken(l, &mut |w| (w == *a).then(|| v.to_string()));
                    }
                }
            }
        }

        // The copy's labels are its own: those under the callee's name
        // (its return label among them, defined after the copy) and every
        // other label the body defines, such as those of copies the
        // callee holds of its own callees, which a caller's own copies
        // could otherwise repeat.
        let prefix = format!("{name}$");
        let defined: BTreeSet<&str> = callee
            .body
            .iter()
            .filter_map(|l| match l.trim_start().strip_prefix("jtab") {
                Some(args) => args.split(',').nth(1).map(str::trim),
                None => l.strip_suffix(':').filter(|l| !l.starts_with(' ')),
            })
            .collect();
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
                } else if w.starts_with(&prefix) || defined.contains(w) {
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

    /// A tail call before a label that a branch reaches is a jump, and
    /// the label still leads to a return: the body does not end there.
    #[test]
    fn a_tail_call_before_a_reached_label_keeps_the_return() {
        let body = vec![
            "        beqz  a0, f$1".to_string(),
            "        call  g, 1".to_string(),
            "f$1:".to_string(),
        ];
        let out = finish(Func { name: "f", results: 1, slots: 0, stack_params: false, body });
        let out: Vec<String> = out.unwrap().iter().map(|l| l.trim().to_string()).collect();
        assert_eq!(out, ["beqz  a0, f$1", "j     g", "f$1:", "ret"]);
    }

    /// A callee whose symbol has dots keeps its labels its own when it is
    /// copied in: `num.abs$1` becomes `num.abs$1_1`, and the other
    /// copy's `_2`, so the two copies' labels never meet.
    #[test]
    fn inlining_renames_dotted_labels_whole() {
        let callee = Inline {
            body: vec![
                format!("        mv    {}, a0", vreg(1)),
                format!("        bgez  {}, num.abs$1", vreg(1)),
                format!("        neg   {}, {}", vreg(1), vreg(1)),
                "num.abs$1:".to_string(),
                format!("        mv    a0, {}", vreg(1)),
            ],
        };
        let callees = BTreeMap::from([("num.abs".to_string(), callee)]);
        let body =
            vec!["        call  num.abs, 1".to_string(), "        call  num.abs, 1".to_string()];
        let (mut count, mut n) = (0, 100);
        let out = inline(body, &callees, &mut count, &mut || {
            n += 1;
            vreg(n)
        });
        let labels: Vec<&String> = out.iter().filter(|l| l.ends_with(':')).collect();
        assert_eq!(labels, ["num.abs$1_1:", "num.abs$ret_1:", "num.abs$1_2:", "num.abs$ret_2:"]);
        assert!(out.iter().any(|l| l.ends_with("num.abs$1_2")), "{out:#?}");
        assert!(!out.iter().any(|l| l.contains("call")), "{out:#?}");
    }

    /// A function's first call, whose arguments its own parameters'
    /// copies read first at its entry, still gives the copy its
    /// arguments in new virtual registers, which coalesce, not in the
    /// argument registers, which do not.
    #[test]
    fn a_first_calls_arguments_go_through_new_registers() {
        let callee = Inline {
            body: vec![
                format!("        mv    {}, a0", vreg(1)),
                format!("        mv    {}, a1", vreg(2)),
                format!("        add   {}, {}, {}", vreg(3), vreg(1), vreg(2)),
                format!("        mv    a0, {}", vreg(3)),
            ],
        };
        let callees = BTreeMap::from([("sum".to_string(), callee)]);
        let body: Vec<String> = vec![
            format!("        mv    {}, a0", vreg(10)),
            format!("        mv    {}, a1", vreg(11)),
            format!("        addi  {}, {}, 1", vreg(12), vreg(10)),
            format!("        mv    a1, {}", vreg(11)),
            format!("        mv    a0, {}", vreg(12)),
            "        call  sum, 2".to_string(),
        ];
        let (mut count, mut n) = (0, 100);
        let out = inline(body, &callees, &mut count, &mut || {
            n += 1;
            vreg(n)
        });
        // The precondition: the entry's copies read a0 and a1 first.
        assert!(out[0].ends_with("a0") && out[1].ends_with("a1"), "{out:#?}");
        // Past them, only the copy's result is in a0.
        let named = |l: &&String| l.contains("a0") || l.contains("a1");
        let rest: Vec<&String> = out[2..].iter().filter(named).collect();
        assert_eq!(rest, [&format!("        mv    a0, {}", vreg(105))], "{out:#?}");
    }

    /// A callee that holds a copy of another function brings that copy's
    /// labels (`mx$1_1`, `mx$ret_1`) with it. The callee's own code may
    /// stay in the program beside the copy (Tryst keeps every function;
    /// Trice keeps one something else names), and it defines those
    /// labels too, so every label the copied body defines is renamed,
    /// not only those under the callee's own name.
    #[test]
    fn inlining_renames_the_labels_of_copies_inside_a_copy() {
        // `big` as it stands once its own call of `mx` was copied in, as
        // the first copy the program made.
        let big = Inline {
            body: vec![
                format!("        mv    {}, a0", vreg(1)),
                format!("        bgez  {}, mx$1_1", vreg(1)),
                format!("        neg   {}, {}", vreg(1), vreg(1)),
                "mx$1_1:".to_string(),
                "mx$ret_1:".to_string(),
                format!("        beqz  {}, big$1", vreg(1)),
                "        j     mx$ret_1".to_string(),
                "big$1:".to_string(),
                format!("        mv    a0, {}", vreg(1)),
            ],
        };
        let own: Vec<String> = big
            .body
            .iter()
            .filter_map(|l| l.strip_suffix(':'))
            .filter(|l| !l.starts_with(' '))
            .map(str::to_string)
            .collect();
        let callees = BTreeMap::from([("big".to_string(), big)]);
        let body = vec!["        call  big, 1".to_string()];
        // The program's count of copies goes on from `big`'s own.
        let (mut count, mut n) = (1, 100);
        let out = inline(body, &callees, &mut count, &mut || {
            n += 1;
            vreg(n)
        });
        let labels: Vec<&str> = out
            .iter()
            .filter_map(|l| l.strip_suffix(':'))
            .filter(|l| !l.starts_with(' '))
            .collect();
        let mut unique = labels.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), labels.len(), "a label defined twice: {labels:?}");
        // None is one `big`'s own code defines.
        for l in &own {
            assert!(!labels.contains(&l.as_str()), "{l} is big's own: {labels:?}");
        }
        // Each branch in the copy of `big` reaches a label of that copy.
        assert!(labels.contains(&"big$ret_2"), "{labels:?}");
        for target in ["mx$1_1_2", "mx$ret_1_2", "big$1_2"] {
            assert!(labels.contains(&target), "{target} not defined: {labels:?}");
            assert!(out.iter().any(|l| l.ends_with(&format!(" {target}"))), "{out:#?}");
        }
    }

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

    /// What to spill weighs what it costs (#125): with a register short,
    /// a value read on eight lines (in a loop) stays in a register, and
    /// the values read on one line each, after the loop, go to the frame,
    /// though they have as many neighbours. The cost counts lines, not
    /// turns of a loop. The values are loaded, since constants would be
    /// folded into the adds and hold no register.
    #[test]
    fn a_value_read_on_many_lines_is_not_the_one_spilled() {
        let cold = colours().len();
        let mut body = vec![
            "mv %n, a0".to_string(),
            "mv %p, a1".into(),
            "lw %hot, 0(%p)".into(),
            "li %i, 0".into(),
        ];
        body.extend((0..cold).map(|c| format!("lw %c{c:02}, {}(%p)", 3 * (c + 1))));
        body.push("f$L1:".into());
        body.extend((0..8).map(|_| "add %i, %i, %hot".to_string()));
        body.push("blt %i, %n, f$L1".into());
        body.push("mv %s, %i".into());
        body.extend((0..cold).map(|c| format!("add %s, %s, %c{c:02}")));
        body.push("mv a0, %s".into());
        let body =
            body.into_iter().map(|l| if l.ends_with(':') { l } else { format!("        {l}") });
        let out = finish(Func {
            name: "f",
            results: 1,
            slots: 0,
            stack_params: false,
            body: body.collect(),
        })
        .unwrap();
        let start = out.iter().position(|l| l == "f$L1:").unwrap();
        let end = out.iter().position(|l| l.contains("blt")).unwrap();
        let in_loop = &out[start..end];
        assert!(in_loop.iter().all(|l| !l.contains("(s0)")), "a load in the loop: {out:#?}");
        assert!(out.iter().any(|l| l.contains("(s0)")), "nothing spilled: {out:#?}");
    }

    /// A register `legalise` made is never the one spilled, as a spill's
    /// own temporary is not: in a frame past an immediate's reach its
    /// reload would be built in `%far` registers again. Two loads of one
    /// far place share their address (reuse), which then lives across
    /// more values than there are registers.
    #[test]
    fn a_far_address_is_not_the_value_spilled() {
        // Loads from far down the frame, from far into what a0 points
        // at, and those stored far down the frame.
        let shapes = [
            |c: i128| vec![format!("lw %c{c:03}, {}(s0)", -24_000_000 + 3 * c)],
            |c: i128| vec![format!("lw %c{c:03}, {}(%p)", 22_000_000 + 3 * c)],
            |c: i128| {
                vec![
                    format!("lw %c{c:03}, {}(%p)", 22_000_000 + 3 * c),
                    format!("sw %c{c:03}, {}(s0)", -24_000_000 - 3 * c),
                ]
            },
        ];
        for (n, shape) in [22, 25, 30, 40, 60].into_iter().flat_map(|n| shapes.map(|s| (n, s))) {
            let mut body = vec!["mv %p, a0".to_string()];
            body.extend((0..n).flat_map(shape));
            body.push("lw %first, 22500000(%p)".into());
            body.push("li %s, 0".into());
            for c in 0..n {
                body.push(format!("add %s, %s, %c{c:03}"));
                body.push(format!("sw %s, {}(%p)", 23_000_000 + 3 * c));
            }
            body.extend(
                ["lw %again, 22500000(%p)", "add %s, %s, %again", "add %s, %s, %first"]
                    .map(String::from),
            );
            body.push("mv a0, %s".into());
            let mut lines = parse(body.into_iter().map(|l| format!("        {l}")).collect());
            // `finish`'s rounds, keeping what each spills.
            let mut fresh = 0;
            legalise(&mut lines, &mut fresh);
            clean(&mut lines);
            let mut spilled: Vec<String> = Vec::new();
            loop {
                dead_code(&mut lines, 1);
                coalesce(&mut lines, 1);
                let Err(vs) = colour(&lines, 1) else { break };
                assert!(spilled.len() < 1000, "{n}: spilling for ever");
                for v in vs {
                    let off = -3 * (2 + 8_000_000 + spilled.len() as i128 + 1);
                    spill(&mut lines, &v, off, &mut fresh);
                    spilled.push(v);
                }
                legalise(&mut lines, &mut fresh);
            }
            assert!(!spilled.is_empty(), "{n}: nothing spilled");
            assert!(spilled.iter().all(|v| !v.starts_with(FAR)), "{n}: {spilled:?}");
        }
    }

    /// Whether every offset and `addi` immediate of `out` fits 16 trits.
    fn immediates_fit(out: &[String]) -> bool {
        out.iter().all(|l| {
            let Line::Op { op, args } = &parse(vec![l.clone()])[0] else { return true };
            let offsets = args.iter().filter_map(|a| {
                let base = base_of(a)?;
                a[..a.len() - base.len() - 2].parse::<i128>().ok()
            });
            let addi = args.get(2).filter(|_| op == "addi").and_then(|a| a.parse::<i128>().ok());
            offsets.chain(addi).all(fits)
        })
    }

    /// A spill far down a frame of 8,000,000 words of locals, past what
    /// an immediate reaches from s0, is loaded and stored through a
    /// register, as the slots past the reach are.
    #[test]
    fn a_spill_past_the_immediate_is_reached_through_a_register() {
        let n = colours().len() + 2;
        let mut body = vec!["mv %p, a0".to_string()];
        body.extend((0..n).map(|c| format!("lw %c{c:02}, {}(%p)", 3 * c)));
        body.push("li %s, 0".into());
        body.extend((0..n).map(|c| format!("add %s, %s, %c{c:02}")));
        body.push("mv a0, %s".into());
        let body = body.into_iter().map(|l| format!("        {l}")).collect();
        let slots = 8_000_000;
        let out = finish(Func { name: "f", results: 1, slots, stack_params: false, body }).unwrap();
        // The first spill's place, from s0.
        let first = -3 * (2 + slots + 1);
        assert!(!fits(first));
        let spilled =
            |l: &String| l.contains(&format!(", {first}")) || l.contains(&format!("{first}("));
        assert!(out.iter().any(spilled), "nothing spilled: {out:#?}");
        assert!(immediates_fit(&out), "{out:#?}");
    }

    /// The prologue of a function whose frame is `slots` words of locals
    /// and calls a function, up to its first save.
    fn prologue(slots: i128) -> Vec<String> {
        let body = ["call  g, 0", "li    a0, 1"].map(|l| format!("        {l}")).to_vec();
        let out = finish(Func { name: "f", results: 1, slots, stack_params: false, body }).unwrap();
        let first_save = out.iter().position(|l| l.contains("sw    ra")).unwrap();
        out[..first_save].iter().map(|l| l.trim().to_string()).collect()
    }

    /// A return reads ra, the caller's s0 and the saved registers before sp
    /// rises past them: memory below sp may change at any time (abi.md
    /// 2.4), as when a kernel puts a signal's frame there. In a near frame
    /// and in one past an immediate's reach.
    #[test]
    fn nothing_is_loaded_after_sp_rises() {
        for slots in [9, 16_777_000] {
            let body = ["mv %1, a0", "call  g, 0", "add   a0, a0, %1"];
            let body = body.map(|l| format!("        {l}")).to_vec();
            let out = finish(Func { name: "f", results: 1, slots, stack_params: false, body });
            let out = out.unwrap();
            assert!(out.iter().any(|l| l.contains("lw    s")), "no saved register: {out:#?}");
            let up = out.iter().position(|l| l.trim() == "mv    sp, s0").unwrap();
            assert!(out[up..].iter().all(|l| !l.contains('(')), "{:#?}", &out[up..]);
        }
    }

    /// A frame of a page or more is probed before sp moves: a store just
    /// below sp, then a page lower at a time, top down, then at its
    /// bottom, so a stack run out meets the page below it (the boot page,
    /// for Tryst, docs/tryst.md section 9) and cannot step over it. A
    /// smaller frame's first save is within a word of its top already,
    /// and its prologue is as it was.
    #[test]
    fn a_frame_of_a_page_or_more_is_probed_top_down() {
        // Two words for ra and s0 above the locals: 2.6 pages in all.
        let frame = 3 * (2 + 16_777);
        assert_eq!(
            prologue(16_777),
            [
                "sw    zero, -3(sp)".to_string(),
                "sw    zero, -19686(sp)".to_string(),
                "sw    zero, -39369(sp)".to_string(),
                format!("sw    zero, {}(sp)", -frame),
                format!("addi  sp, sp, {}", -frame),
            ]
        );
        // A frame of exactly two pages.
        assert_eq!(
            prologue(2 * 6561 - 2),
            [
                "sw    zero, -3(sp)",
                "sw    zero, -19686(sp)",
                "sw    zero, -39366(sp)",
                "addi  sp, sp, -39366"
            ]
        );
        // Under a page, no probe.
        assert_eq!(prologue(6561 - 3), ["addi  sp, sp, -19680"]);
    }

    #[test]
    fn a_frame_may_take_all_the_ram_and_no_more() {
        // Two words of each frame are ra and the caller's s0.
        let most = FRAME_MOST / 3 - 2;
        let body = |slots| {
            finish(Func { name: "f", results: 0, slots, stack_params: false, body: vec![] })
        };
        assert!(body(most).is_ok());
        let e = body(most + 1).unwrap_err();
        assert!(e.contains("need 1162261470 trytes of stack, more than 1162261467"), "{e}");
    }

    /// What makes the probes a guard: the caller's lowest store may be up
    /// to a page above sp (a frame under a page whose locals are not
    /// written yet stores only its top words), so the first probe is
    /// within a word of sp, each next one at most a page lower, and the
    /// last at the frame's bottom. A page's gap between two word stores
    /// leaves fewer than a page of trytes between them, so no page is
    /// skipped.
    #[test]
    fn the_first_probe_is_within_a_word_of_sp_and_none_is_a_page_past_the_last() {
        for frame in (PAGE..5 * PAGE).step_by(3 * 997).chain([PAGE, 2 * PAGE, 2 * PAGE + 3]) {
            let at: Vec<i128> = probes(frame)
                .iter()
                .map(|p| {
                    let off = p.strip_prefix("sw    zero, ").unwrap().strip_suffix("(sp)").unwrap();
                    -off.parse::<i128>().unwrap()
                })
                .collect();
            assert_eq!(at[0], 3, "{frame}: {at:?}");
            assert_eq!(*at.last().unwrap(), frame, "{frame}: {at:?}");
            assert!(at.windows(2).all(|w| w[0] < w[1] && w[1] - w[0] <= PAGE), "{frame}: {at:?}");
        }
    }

    /// A block operation (isa.md 7.14) moves its address registers on and
    /// counts its count down, so it reads and writes all three: a copy
    /// of an address that is read again after it gets a register of its
    /// own, and the count's `li` stays.
    #[test]
    fn a_block_move_changes_its_registers() {
        let body = [
            "mv    %from, a0",
            "mv    %to, a1",
            "li    %n, 9",
            "mv    %s, %from",
            "mv    %d, %to",
            "tmove %d, %s, %n",
            "lw    a0, 0(%from)",
        ]
        .map(|l| format!("        {l}"))
        .to_vec();
        let out =
            finish(Func { name: "f", results: 1, slots: 0, stack_params: false, body }).unwrap();
        let tmove = out.iter().find(|l| l.contains("tmove")).expect("the tmove stays");
        let regs: Vec<&str> =
            tmove.trim().trim_start_matches("tmove").split(',').map(str::trim).collect();
        let load = out.iter().find(|l| l.contains("lw")).unwrap();
        let base = load.split('(').nth(1).unwrap().trim_end_matches(')');
        assert!(!regs.contains(&base), "the address read after is one tmove moves: {out:#?}");
        assert!(out.iter().any(|l| l.contains("li")), "the count is gone: {out:#?}");
    }

    /// `bsum` reads and writes all three as `tmove` does, its sum too
    /// (isa.md 7.14).
    #[test]
    fn a_byte_sum_changes_its_registers() {
        with_effects("bsum %1, %2, %3", |e| {
            assert_eq!(e.uses, ["%1", "%2", "%3"]);
            assert_eq!(e.defs, ["%1", "%2", "%3"]);
            assert!(e.keep);
        });
    }

    /// Its registers are three, though the sum holds what the count does
    /// and nothing reads the result.
    #[test]
    fn a_byte_sums_registers_differ_when_its_sum_is_its_count() {
        let body = ["li    %s, 5", "mv    %p, a0", "li    %n, 5", "bsum  %s, %p, %n"]
            .map(|l| format!("        {l}"))
            .to_vec();
        let out =
            finish(Func { name: "f", results: 0, slots: 0, stack_params: false, body }).unwrap();
        let bsum = out.iter().find(|l| l.contains("bsum")).expect("the bsum stays");
        let regs: BTreeSet<&str> =
            bsum.trim().trim_start_matches("bsum").split(',').map(str::trim).collect();
        assert_eq!(regs.len(), 3, "{out:#?}");
    }

    /// `tfill` moves its address on and counts its count down, but only
    /// reads its tryte (isa.md 7.14): an address read after it gets a
    /// register of its own, while a copy of the tryte may share the
    /// original's register.
    #[test]
    fn a_block_fill_reads_its_tryte() {
        let body = [
            "mv    %v, a0",
            "mv    %to, a1",
            "li    %n, 9",
            "mv    %c, %v",
            "mv    %d, %to",
            "tfill %d, %c, %n",
            "add   a0, %v, %to",
        ]
        .map(|l| format!("        {l}"))
        .to_vec();
        let out =
            finish(Func { name: "f", results: 1, slots: 0, stack_params: false, body }).unwrap();
        let operands = |op: &str| -> Vec<String> {
            let line =
                out.iter().find(|l| l.trim_start().starts_with(&format!("{op} "))).expect(op);
            line.trim().trim_start_matches(op).split(',').map(|a| a.trim().to_string()).collect()
        };
        let (fill, add) = (operands("tfill"), operands("add"));
        assert_ne!(fill[0], add[2], "the address read after is the one tfill moves: {out:#?}");
        assert_ne!(fill[2], add[2], "the count shares the address's register: {out:#?}");
        assert_eq!(fill[1], add[1], "the tryte was copied to another register: {out:#?}");
        assert!(out.iter().any(|l| l.contains("li")), "the count is gone: {out:#?}");
    }

    /// A block operation's registers differ even when two of them hold
    /// one value (isa.md 7.14): a fill of trytes 5 over 5 trytes reuses
    /// the tryte's constant for the count, a copy whose sides do not
    /// otherwise interfere, and still gets three registers.
    #[test]
    fn a_block_fills_registers_differ_when_its_tryte_is_its_count() {
        let body = ["mv    %to, a0", "li    %v, 5", "li    %n, 5", "tfill %to, %v, %n"]
            .map(|l| format!("        {l}"))
            .to_vec();
        let out =
            finish(Func { name: "f", results: 0, slots: 0, stack_params: false, body }).unwrap();
        let fill = out.iter().find(|l| l.trim_start().starts_with("tfill ")).expect("tfill");
        let regs: Vec<&str> =
            fill.trim().trim_start_matches("tfill").split(',').map(str::trim).collect();
        assert!(regs[0] != regs[1] && regs[1] != regs[2] && regs[0] != regs[2], "{out:#?}");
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
            // The fixed registers' numbers come after the virtual ones, as
            // names sort.
            let name = |i: usize| if i < 3 { fixed[i].to_string() } else { format!("%{i:03}") };
            let number = |i: usize| if i < 3 { n - 3 + i } else { i - 3 };
            let mut names: Vec<String> = (0..n).map(name).collect();
            names.sort();
            let mut adj: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); n];
            for v in 3..n {
                for _ in 0..rand(6) {
                    let u = rand(n);
                    if u != v {
                        adj[number(v)].insert(number(u));
                        if u >= 3 {
                            adj[number(u)].insert(number(v));
                        }
                    }
                }
            }
            let adj: Vec<Vec<usize>> = adj.into_iter().map(|s| s.into_iter().collect()).collect();
            let mut c = Classes::new(names, &adj, 3);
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

    /// `reuse` gives back a held value only while it still is one: what
    /// is asked for a second time is computed again when a register it
    /// reads, the register holding it, or the memory it loads changed.
    #[test]
    fn reuse_forgets_what_changed() {
        let third = |first: &str, between: &str, again: &str| {
            let body = [first, between, again].map(|l| format!("        {l}")).to_vec();
            let mut lines = parse(body);
            reuse(&mut lines);
            render(&lines[2]).trim().to_string()
        };
        let sum = ("add %5, %1, %2", "add %6, %1, %2");
        assert_eq!(third(sum.0, "li %7, 1", sum.1), "mv    %6, %5");
        for changes in ["addi %1, %1, 1", "addi %2, %2, 1", "li %5, 9", "call g, 0"] {
            assert_eq!(third(sum.0, changes, sum.1), "add   %6, %1, %2", "{changes}");
        }
        let load = ("lw %5, G", "lw %6, G");
        assert_eq!(third(load.0, "li %7, 1", load.1), "mv    %6, %5");
        // A block operation writes memory too (isa.md 7.14).
        for changes in [
            "sw %7, H",
            "st %7, 0(%8)",
            "bst %7, H",
            "li %5, 9",
            "tmove %7, %8, %9",
            "tfill %7, %8, %9",
        ] {
            assert_eq!(third(load.0, changes, load.1), "lw    %6, G", "{changes}");
        }
        assert_eq!(third("sw %7, H", "sw %5, G", load.1), "mv    %6, %5");
        assert_eq!(third(load.0, "bsum %7, %8, %9", load.1), "mv    %6, %5");
    }

    /// The atomics (isa.md 7.9) write `rd` and read their operands and
    /// their bare address `(rs1)`, whatever ordering suffix they carry;
    /// `cas` reads its expected value from `rd` as well. Each stays even
    /// when nothing reads its result, as a store does.
    #[test]
    fn atomics_record_their_registers() {
        let regs = |line: &str| {
            with_effects(line, |e| {
                let mut uses: Vec<String> = e.uses.iter().map(|u| u.to_string()).collect();
                uses.sort();
                let defs: Vec<String> = e.defs.iter().map(|d| d.to_string()).collect();
                (defs, uses, e.keep)
            })
        };
        let own = |defs: &[&str], uses: &[&str]| {
            let v = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
            (v(defs), v(uses), true)
        };
        for sfx in ["", ".aq", ".rl", ".aqrl"] {
            assert_eq!(regs(&format!("lr{sfx} %1, (%2)")), own(&["%1"], &["%2"]), "lr{sfx}");
            for op in ["sc", "amoswap", "amoadd", "amomin", "amomax"] {
                let line = format!("{op}{sfx} %1, %2, (%3)");
                assert_eq!(regs(&line), own(&["%1"], &["%2", "%3"]), "{line}");
            }
            let line = format!("amotlut{sfx} %1, %2, (%3), 3280");
            assert_eq!(regs(&line), own(&["%1"], &["%2", "%3"]), "{line}");
            let line = format!("cas{sfx} %1, %2, (%3)");
            assert_eq!(regs(&line), own(&["%1"], &["%1", "%2", "%3"]), "{line}");
        }
        for fence in ["fence", "fence rw, rw", "fence r, rw", "fence rw, w"] {
            assert_eq!(regs(fence), own(&[], &[]), "{fence}");
        }
    }

    /// An atomic changes memory (and one with `aq` orders the loads after
    /// it), and a fence orders loads: a global loaded before one is
    /// loaded again after it, never taken from the register it was
    /// loaded into.
    #[test]
    fn no_load_is_reused_across_an_atomic_or_a_fence() {
        let third = |between: &str| {
            let body = ["lw %5, G", between, "lw %6, G"].map(|l| format!("        {l}")).to_vec();
            let mut lines = parse(body);
            reuse(&mut lines);
            render(&lines[2]).trim().to_string()
        };
        // The precondition: with nothing between, the second load is reused.
        assert_eq!(third("li %7, 1"), "mv    %6, %5");
        for between in [
            "lr.aq %7, (%9)",
            "sc.rl %7, %8, (%9)",
            "amoswap %7, %8, (%9)",
            "amoadd %7, %8, (%9)",
            "amomin.aqrl %7, %8, (%9)",
            "amomax %7, %8, (%9)",
            "amotlut %7, %8, (%9), 3280",
            "cas %7, %8, (%9)",
            "fence",
            "fence r, rw",
        ] {
            assert_eq!(third(between), "lw    %6, G", "{between}");
        }
    }

    /// A function `f` of one argument that jumps through a table to
    /// `arms`, given `a0` from 0 up to their number less one; `rest` is
    /// its arms' code, which leaves its result in `a0`.
    fn table(arms: &[&str], rest: &[&str]) -> Vec<String> {
        let mut body: Vec<String> = [
            "        mv    %v, a0",
            "        la    %b, f$tab",
            "        shi   %i, %v, 1",
            "        add   %i, %i, %b",
            "        lw    %t, 0(%i)",
        ]
        .map(String::from)
        .to_vec();
        body.push(format!("        jtab  %t, f$tab, {}", arms.join(", ")));
        body.extend(rest.iter().map(|l| l.to_string()));
        body
    }

    fn made(body: Vec<String>) -> Vec<String> {
        finish(Func { name: "f", results: 1, slots: 0, stack_params: false, body }).unwrap()
    }

    /// The exit status of a program that calls `f`, made of `code`, with `arg`.
    fn result(code: &[String], arg: i64) -> i64 {
        let start = format!(
            "_start:\n        li    a0, {arg}\n        call  f\n        li    t1, -39366\n        sw    a0, 0(t1)\n"
        );
        let source = format!("{start}f:\n{}\n", code.join("\n"));
        let image = detrytus_asm::assemble(&source, Some("f.s"))
            .unwrap_or_else(|e| panic!("{e}\n{source}"));
        let mut machine = detrytus_core::Machine::with_harts(3, 1, 1);
        for (addr, tryte) in image.trytes {
            machine.bus.poke(addr, tryte);
        }
        match machine.run(10_000) {
            detrytus_core::Outcome::Exit { code, .. } => code,
            other => panic!("{other:?}\n{source}"),
        }
    }

    /// Each arm is reached, a value only one of them reads is kept for it,
    /// and code after the jump that nothing names is dropped.
    #[test]
    fn a_table_reaches_every_arm() {
        let mut body = table(
            &["f$1", "f$2", "f$1", "f$3"],
            &[
                "        li    a0, 99",
                "f$1:",
                "        li    a0, 5",
                "        j     f$ret",
                "f$2:",
                "        addi  a0, %k, 0",
                "        j     f$ret",
                "f$3:",
                "        li    a0, 7",
            ],
        );
        body.insert(1, "        shi   %k, a0, 2".into());
        let code = made(body);
        assert!(!code.iter().any(|l| l.contains("99")), "{code:#?}");
        assert_eq!([0, 1, 2, 3].map(|a| result(&code, a)), [5, 9, 5, 7], "{code:#?}");
    }

    /// A jump to a jump is shortened in the table too, and an arm that
    /// only panics goes after the return and is shared.
    #[test]
    fn a_tables_entries_follow_their_blocks() {
        let code = made(table(
            &["f$1", "f$2", "f$3", "f$4"],
            &[
                "f$1:",
                "        j     f$4",
                "f$2:",
                "        li    a0, 1",
                "        callnr stop, 1",
                "f$3:",
                "        li    a0, 1",
                "        callnr stop, 1",
                "f$4:",
                "        li    a0, 7",
            ],
        ));
        let words = code.iter().find(|l| l.contains(".word")).unwrap();
        assert!(words.ends_with(".word f$4, f$2, f$2, f$4"), "{code:#?}");
        let at = |s: &str| code.iter().position(|l| l.trim() == s).unwrap();
        assert!(at("ret") < at("f$2:"), "{code:#?}");
        assert_eq!(code.iter().filter(|l| l.contains("call  stop")).count(), 1);
    }

    /// Arms with no code leave a jump to the next line, which goes, but
    /// not one through a table: the `la` before it names the table.
    #[test]
    fn a_table_of_empty_arms_stays() {
        let on = "        j     f$3";
        let rest = ["f$1:", on, "f$2:", on, "f$3:", "        li    a0, 7"];
        let code = made(table(&["f$1", "f$2"], &rest));
        assert!(code.iter().any(|l| l.ends_with(".word f$3, f$3")), "{code:#?}");
        assert_eq!([0, 1].map(|a| result(&code, a)), [7, 7], "{code:#?}");
    }

    #[test]
    fn a_table_of_a_hundred_arms() {
        let labels: Vec<String> = (0..100).map(|i| format!("f${i}")).collect();
        let arms: Vec<&str> = labels.iter().map(String::as_str).collect();
        let mut body = table(&arms, &[]);
        for (i, l) in labels.iter().enumerate() {
            body.extend([
                format!("{l}:"),
                format!("        li    a0, {}", 1000 - i),
                "        j     f$ret".into(),
            ]);
        }
        let code = made(body);
        for i in 0..100 {
            assert_eq!(result(&code, i), 1000 - i);
        }
    }

    /// `f` copied twice into `g`, and `g` twice into `h`: each table is
    /// defined once, and named by the `la` and the jump of its own copy.
    #[test]
    fn a_copied_table_is_its_copys_own() {
        let arms =
            ["f$1:", "        li    a0, 5", "        j     f$ret", "f$2:", "        li    a0, 7"];
        let twice = |name: &str| {
            let call = format!("        call  {name}, 1");
            vec![call.clone(), "        addi  a0, a0, -5".into(), call]
        };
        let (mut count, mut n) = (0, 0);
        let mut fresh = || {
            n += 1;
            vreg(n)
        };
        let f = BTreeMap::from([("f".to_string(), Inline { body: table(&["f$1", "f$2"], &arms) })]);
        let g = inline(twice("f"), &f, &mut count, &mut fresh);
        let g = BTreeMap::from([("g".to_string(), Inline { body: g })]);
        let h = inline(twice("g"), &g, &mut count, &mut fresh);
        let code = made(h);
        let tables: BTreeSet<&String> = code.iter().filter(|l| l.contains(".word")).collect();
        assert_eq!(tables.len(), 4, "{code:#?}");
        // 0 gives 5, less 5 is 0, and so on through all four.
        assert_eq!(result(&code, 0), 5, "{code:#?}");
    }

    /// A copy carries its table, so the entries count.
    #[test]
    fn a_tables_entries_are_part_of_a_copys_cost() {
        let cost = |entries: usize| {
            let arms: Vec<&str> = ["f$1", "f$2"].into_iter().cycle().take(entries).collect();
            let rest = [
                "f$1:",
                "        li    a0, 5",
                "        j     f$ret",
                "f$2:",
                "        li    a0, 7",
            ];
            inline_candidate("f", &table(&arms, &rest), 1, 0, false).unwrap().1
        };
        assert_eq!(cost(90) - cost(10), 80);
    }
}
