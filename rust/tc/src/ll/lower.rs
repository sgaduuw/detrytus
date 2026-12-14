//! LLVM IR into the back end's machine IR: binary integers on a
//! ternary machine (docs/rust.md).
//!
//! An integer of N bits lives in a word as its unsigned value, 0 to
//! 2^N - 1, and every operation that could leave that range wraps back
//! into it with `band`. A pointer is an address. A byte is a tryte
//! holding 0..255, and wider values are stored little-endian, a byte a
//! tryte, as LLVM's layout for a 32-bit target expects.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use super::ir::*;
use crate::Error;
use crate::alloc;

mod abi;
#[cfg(test)]
mod abi_fuzz;
#[cfg(test)]
mod abi_probe;
#[cfg(test)]
mod abi_time;
mod wide;
mod word;
use abi::State;
pub use abi::WordAbi;
pub use wide::WIDE_IR;

/// The floating-point functions the coprocessor does not do
/// (docs/rust.md, Floating point).
pub const FLOAT_IR: &str = include_str!("lower/float.ll");

const ARGS: [&str; 6] = ["a0", "a1", "a2", "a3", "a4", "a5"];

/// The widest integer held in one word. Wider ones, up to WIDE_BITS,
/// are held as two: the low 32 bits and the rest (docs/rust.md).
const MAX_BITS: u32 = 32;
const WIDE_BITS: u32 = 256;
/// 2^32 - 1, the mask of a low half.
const M32: i128 = (1 << 32) - 1;

/// The most an I- or S-type immediate holds: 16 trits (isa.md 6).
const IMM_MAX: i128 = (43_046_721 - 1) / 2;
/// The most an Addr's offset may be, leaving room for the offsets a
/// load or store of an aggregate adds to it.
const ADDR_OFF_MAX: i128 = IMM_MAX - 19_683;
/// How many times a function makes a large constant before it is made
/// once, at the start, instead (`share_constants`).
const SHARE_AT: usize = 4;

type R<T> = Result<T, String>;

/// A phi: its result, type and (value, predecessor) pairs.
type Phi = (String, Ty, Vec<(Val, String)>);

#[derive(Clone)]
enum V {
    /// One register per scalar (aggregates are flattened).
    Regs(Vec<&'static str>),
    /// A pointer known as a base register and an offset.
    Addr(&'static str, i128),
    /// An `i64` known to fit a word (`word::in_word`), as that word in
    /// one register; its two limbs are made only where they are needed
    /// (`leaves_of`).
    Word(&'static str),
}

/// One function lowered: its code, the helpers it calls, and how many
/// full 64-bit multiplies it has.
pub struct Lowered {
    pub body: Vec<String>,
    pub helpers: BTreeSet<&'static str>,
    pub wide_calls: BTreeSet<&'static str>,
    pub full_muls: usize,
}

pub struct Lower<'m> {
    m: &'m Module,
    syms: HashMap<String, String>,
    vregs: usize,
    // The function being lowered.
    fsym: String,
    body: Vec<String>,
    env: HashMap<String, V>,
    slots: i128,
    labels: HashMap<String, String>,
    /// For blocks with phis: their phis' (result, type, incoming).
    phis: HashMap<String, Vec<Phi>>,
    /// Compares whose only use is the branch ending their block.
    fused: HashMap<String, (String, Ty, Val, Val)>,
    /// Edge stubs made for the current block: label, phi copies, target.
    stubs: Vec<(String, String, String)>,
    stub_labels: HashMap<(String, String), String>,
    local_labels: usize,
    block: String,
    /// Allocas that ask for an alignment, by their offset from a base
    /// register made aligned at the function's start.
    aligned: HashMap<String, (&'static str, i128)>,
    /// The load and store helpers the program uses (`HELPERS`).
    pub helpers: BTreeSet<&'static str>,
    /// The 64-bit helper functions it calls (lower/wide.ll).
    pub wide_calls: BTreeSet<&'static str>,
    /// Lowering those helpers themselves: their operations in line.
    pub inline_wide: bool,
    /// The value of each register made by `li`, for folding.
    konst: HashMap<&'static str, i128>,
    /// The word each pair of limbs (low, high) was split from in this
    /// block, so that a builtin given a builtin's result takes the word
    /// as it is instead of joining it again (`join_word`).
    split_from: HashMap<(&'static str, &'static str), &'static str>,
    /// The `i64` values of the function being lowered that are held as
    /// one word (`V::Word`).
    words: HashSet<String>,
    /// The `i64` `add`, `sub` and `mul`s of the function that only reach
    /// a word (`word::wrap_only`): one word instruction each, a register
    /// that is the sum modulo 3^27 and not an `i64` for anything else.
    wrap: HashSet<String>,
    /// Of those, the ones holding 0 to 2^32 - 1 (`word::unsigned`):
    /// their limbs are the word and zero, with nothing to split.
    unsigned: HashSet<String>,
    /// The function being lowered returns one word (`abi`).
    ret_word: bool,
    /// Of those, the ones some use needs as limbs (`word::needs_limbs`).
    split: HashSet<String>,
    /// The limbs of each value in `split`, made once where it is defined.
    limbs: HashMap<String, Vec<&'static str>>,
    /// Whether a full 64-bit multiply goes to the helper: when the
    /// program has more than one, so that the helper costs less than
    /// copies. `translate_module` lowers with it on, and the one function
    /// with the one full multiply again with it off.
    pub mul_helper: bool,
    /// The full 64-bit multiplies lowered in the function (`full_mul64`).
    pub full_muls: usize,
    /// Pointers are signed (docs/rust.md, Pointers): `--signed-pointers`.
    pub signed_ptrs: bool,
    /// How an `i64` parameter or return of each local function travels,
    /// decided once for the module (`abi`). Empty, so every function
    /// keeps the limbs, until `translate_module` sets it.
    pub abi: WordAbi,
}

/// Helpers that load or store a 2-byte value, a byte a tryte, low byte
/// first: called with `jal t6`, the address in t5 and the value in t4,
/// changing only t2..t6 (alloc.rs, `hload` and `hstore`). A 4-byte value
/// needs none: `bld`, `blds` and `bst` move it in one instruction
/// (isa.md 7.8).
const HELPERS: [(&str, &str); 4] = [
    (
        "ll$ld2",
        "lt    t4, 1(t5)\nli    t3, 256\nmul   t4, t4, t3\nlt    t2, 0(t5)\nadd   t4, t4, t2",
    ),
    (
        "ll$st2",
        "li    t3, 256\nrem   t2, t4, t3\nst    t2, 0(t5)\ndiv   t4, t4, t3\nst    t4, 1(t5)",
    ),
    // Take and give back the lock around an atomic operation (ir.rs,
    // `expand_atomic`): a word that is 1 while held.
    (
        "ll$lock",
        "la    t5, ll$held\nli    t3, 1\nll$lock.again:\n\
         amoswap.aq t2, t3, (t5)\nbne   t2, zero, ll$lock.again",
    ),
    ("ll$unlock", "la    t5, ll$held\namoswap.rl t2, zero, (t5)"),
];

/// The assembly of the helpers in `used`.
pub fn helpers(used: &BTreeSet<&'static str>) -> Vec<String> {
    let mut out = Vec::new();
    for (name, body) in HELPERS {
        if used.contains(name) {
            out.push(String::new());
            out.push(format!("{name}:"));
            for l in body.lines().map(str::trim) {
                out.push(if l.ends_with(':') { l.to_string() } else { format!("        {l}") });
            }
            out.push("        jalr  zero, 0(t6)".into());
        }
    }
    out
}

/// The data the helpers in `used` need: the atomics' lock word.
pub fn helper_data(used: &BTreeSet<&'static str>) -> Vec<String> {
    let mut out = Vec::new();
    if used.contains("ll$lock") {
        out.push("ll$held:".into());
        out.push("        .words 1".into());
    }
    out
}

/// The bits of a floating-point constant of type `f`, given as those of
/// a double, and how many there are.
fn float_bits(double: u64, f: &str) -> R<(i128, u32)> {
    match f {
        "double" => Ok((double as i128, 64)),
        "float" => Ok(((f64::from_bits(double) as f32).to_bits() as i128, 32)),
        f => Err(format!("floating point ({f}) is not supported")),
    }
}

fn mask(bits: u32) -> i128 {
    (1i128 << bits) - 1
}

/// The `k` of a constant `3^k` that `shi rd, rs, k` multiplies by
/// (#150): isa.md 7.3 defines a left shift by `k` as `wrap(rs * 3^k)`,
/// which is the low word `mul` gives, for any sign. Not 1 (`k` = 0
/// needs no instruction) and not past 26, where the constant no longer
/// fits a word and a shift gives 0.
fn pow3_exponent(c: i128) -> Option<u32> {
    (1..=26).find(|&k| 3i128.pow(k) == c)
}

const REGISTERS: [&str; 33] = [
    "zero", "a0", "a1", "a2", "a3", "a4", "a5", "t0", "t1", "t2", "t3", "t4", "t5", "t6", "s0",
    "s1", "s2", "s3", "s4", "s5", "s6", "s7", "s8", "fp", "gp", "tp", "ra", "sp", "pc", "x", "r0",
    "r-0", "r+0",
];

/// An assembly name for an LLVM name: itself when the assembler
/// accepts it, else escaped.
fn symbol(name: &str) -> String {
    let ok = name.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '$'));
    let lower = name.to_ascii_lowercase();
    let register = REGISTERS.contains(&lower.as_str())
        || (lower.starts_with('r') && lower[1..].trim_start_matches('-').parse::<i32>().is_ok());
    if ok && !register {
        return name.to_string();
    }
    let mut s = String::from("ll$");
    for c in name.chars() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '.' {
            s.push(c);
        } else {
            s.push_str(&format!("${:x}$", c as u32));
        }
    }
    s
}

/// What a value refers to among globals and functions.
fn const_refs(c: &Const, out: &mut Vec<String>) {
    match c {
        Const::Global(n) => out.push(n.clone()),
        Const::Agg(v) => v.iter().for_each(|(_, c)| const_refs(c, out)),
        Const::Gep { base, idx, .. } => {
            const_refs(&base.1, out);
            idx.iter().for_each(|(_, c)| const_refs(c, out));
        }
        Const::Cast { from, .. } => const_refs(&from.1, out),
        Const::Bin { a, b, .. } => {
            const_refs(&a.1, out);
            const_refs(&b.1, out);
        }
        _ => {}
    }
}

fn val_refs(v: &Val, out: &mut Vec<String>) {
    if let Val::Const(c) = v {
        const_refs(c, out)
    }
}

fn instr_refs(op: &Op, out: &mut Vec<String>) {
    match op {
        Op::Bin { a, b, .. } | Op::Icmp { a, b, .. } => {
            val_refs(a, out);
            val_refs(b, out);
        }
        Op::Cast { v, .. } | Op::Freeze { v, .. } => val_refs(v, out),
        Op::Select { c, a, b, .. } => {
            val_refs(c, out);
            val_refs(a, out);
            val_refs(b, out);
        }
        Op::Phi { incoming, .. } => incoming.iter().for_each(|(v, _)| val_refs(v, out)),
        Op::Load { p, .. } => val_refs(p, out),
        Op::Store { v, p, .. } => {
            val_refs(v, out);
            val_refs(p, out);
        }
        Op::Alloca { n: Some((_, v)), .. } => val_refs(v, out),
        Op::Gep { base, idx, .. } => {
            val_refs(base, out);
            idx.iter().for_each(|(_, v)| val_refs(v, out));
        }
        Op::Call { callee, args, .. } => {
            val_refs(callee, out);
            args.iter().for_each(|(_, v)| val_refs(v, out));
        }
        Op::Fpu { args, .. } => args.iter().for_each(|(_, v)| val_refs(v, out)),
        Op::Br { c, .. } => val_refs(c, out),
        Op::Switch { v, .. } => val_refs(v, out),
        Op::Ret(Some((_, v))) => val_refs(v, out),
        Op::Extract { agg, .. } => val_refs(agg, out),
        Op::Insert { agg, v, .. } => {
            val_refs(agg, out);
            val_refs(v, out);
        }
        _ => {}
    }
}

fn val_locals<'a>(v: &'a Val, out: &mut Vec<&'a str>) {
    if let Val::Local(n) = v {
        out.push(n)
    }
}

/// The locals an instruction reads.
fn instr_uses(op: &Op) -> Vec<&str> {
    let mut out = Vec::new();
    match op {
        Op::Bin { a, b, .. } | Op::Icmp { a, b, .. } => {
            val_locals(a, &mut out);
            val_locals(b, &mut out);
        }
        Op::Cast { v, .. } | Op::Freeze { v, .. } => val_locals(v, &mut out),
        Op::Select { c, a, b, .. } => {
            val_locals(c, &mut out);
            val_locals(a, &mut out);
            val_locals(b, &mut out);
        }
        Op::Phi { incoming, .. } => incoming.iter().for_each(|(v, _)| val_locals(v, &mut out)),
        Op::Load { p, .. } => val_locals(p, &mut out),
        Op::Store { v, p, .. } => {
            val_locals(v, &mut out);
            val_locals(p, &mut out);
        }
        Op::Alloca { n: Some((_, v)), .. } => val_locals(v, &mut out),
        Op::Gep { base, idx, .. } => {
            val_locals(base, &mut out);
            idx.iter().for_each(|(_, v)| val_locals(v, &mut out));
        }
        Op::Call { callee, args, .. } => {
            val_locals(callee, &mut out);
            args.iter().for_each(|(_, v)| val_locals(v, &mut out));
        }
        Op::Fpu { args, .. } => args.iter().for_each(|(_, v)| val_locals(v, &mut out)),
        Op::Br { c, .. } => val_locals(c, &mut out),
        Op::Switch { v, .. } => val_locals(v, &mut out),
        Op::Ret(Some((_, v))) => val_locals(v, &mut out),
        Op::Extract { agg, .. } => val_locals(agg, &mut out),
        Op::Insert { agg, v, .. } => {
            val_locals(agg, &mut out);
            val_locals(v, &mut out);
        }
        _ => {}
    }
    out
}

/// The centre of the binary floating point coprocessor's page, −15.
const FPU_CENTRE: i128 = -15 * 19683;

/// Intrinsics that do nothing here.
const NOPS: [&str; 7] = [
    "llvm.lifetime.",
    "llvm.assume",
    "llvm.experimental.noalias.scope.decl",
    "llvm.dbg.",
    "llvm.sideeffect",
    "llvm.donothing",
    "llvm.var.annotation",
];

impl<'m> Lower<'m> {
    pub fn new(m: &'m Module) -> Self {
        Lower {
            m,
            syms: HashMap::new(),
            vregs: 0,
            fsym: String::new(),
            body: Vec::new(),
            env: HashMap::new(),
            slots: 0,
            labels: HashMap::new(),
            phis: HashMap::new(),
            fused: HashMap::new(),
            stubs: Vec::new(),
            aligned: HashMap::new(),
            helpers: BTreeSet::new(),
            wide_calls: BTreeSet::new(),
            inline_wide: false,
            mul_helper: false,
            full_muls: 0,
            signed_ptrs: false,
            abi: WordAbi::default(),
            konst: HashMap::new(),
            split_from: HashMap::new(),
            words: HashSet::new(),
            wrap: HashSet::new(),
            unsigned: HashSet::new(),
            ret_word: false,
            split: HashSet::new(),
            limbs: HashMap::new(),
            stub_labels: HashMap::new(),
            local_labels: 0,
            block: String::new(),
        }
    }

    /// What `name` names, through any aliases.
    fn aliased<'a>(&'a self, mut name: &'a str) -> &'a str {
        for _ in 0..16 {
            match self.m.aliases.get(name) {
                Some(t) => name = t,
                None => break,
            }
        }
        name
    }

    fn sym(&mut self, name: &str) -> String {
        let name = &self.aliased(name).to_string();
        if let Some(s) = self.syms.get(name) {
            return s.clone();
        }
        let s = symbol(name);
        self.syms.insert(name.to_string(), s.clone());
        s
    }

    // --- types ---------------------------------------------------------

    fn resolve(&self, t: &Ty) -> R<Ty> {
        match t {
            Ty::Named(n) => match self.m.types.get(n) {
                Some(t) => self.resolve(t),
                None => Err(format!("type %{n} is opaque or unknown")),
            },
            t => Ok(t.clone()),
        }
    }

    fn align(&self, t: &Ty) -> R<u64> {
        Ok(match self.resolve(t)? {
            Ty::Int(b) => (b.div_ceil(8) as u64).next_power_of_two().clamp(1, 16),
            Ty::Ptr => 4,
            Ty::Float(f) => match f.as_str() {
                "half" | "bfloat" => 2,
                "float" => 4,
                _ => 8,
            },
            Ty::Array(_, e) | Ty::Vector(_, e) => self.align(&e)?,
            Ty::Struct(fs, packed) => {
                if packed {
                    1
                } else {
                    let mut a = 1;
                    for f in &fs {
                        a = a.max(self.align(f)?);
                    }
                    a
                }
            }
            t => return Err(format!("{t:?} has no size")),
        })
    }

    fn size(&self, t: &Ty) -> R<u64> {
        Ok(match self.resolve(t)? {
            Ty::Int(b) => {
                let bytes = b.div_ceil(8) as u64;
                bytes.next_multiple_of(self.align(&Ty::Int(b))?)
            }
            Ty::Ptr => 4,
            Ty::Float(_) => self.align(t)?,
            Ty::Array(n, e) | Ty::Vector(n, e) => n * self.size(&e)?,
            Ty::Struct(fs, packed) => {
                let mut off: u64 = 0;
                for f in &fs {
                    if !packed {
                        off = off.next_multiple_of(self.align(f)?);
                    }
                    off += self.size(f)?;
                }
                if packed { off } else { off.next_multiple_of(self.align(t)?) }
            }
            t => return Err(format!("{t:?} has no size")),
        })
    }

    fn field_offset(&self, fs: &[Ty], packed: bool, k: usize) -> R<u64> {
        let mut off: u64 = 0;
        for (i, f) in fs.iter().enumerate() {
            if !packed {
                off = off.next_multiple_of(self.align(f)?);
            }
            if i == k {
                return Ok(off);
            }
            off += self.size(f)?;
        }
        Err(format!("field {k} of a struct of {}", fs.len()))
    }

    /// The scalars of a type, with their byte offsets.
    fn leaves(&self, t: &Ty, base: u64, out: &mut Vec<(u64, Ty)>) -> R<()> {
        match self.resolve(t)? {
            Ty::Int(b) if b > MAX_BITS && b <= WIDE_BITS => {
                let n = wide::limbs(b);
                for i in 0..n {
                    let w = if i + 1 == n { b - MAX_BITS * (n as u32 - 1) } else { MAX_BITS };
                    out.push((base + 4 * i as u64, Ty::Int(w)));
                }
            }
            Ty::Int(b) => out.push((base, Ty::Int(self.bits(&Ty::Int(b))?))),
            Ty::Ptr => out.push((base, Ty::Ptr)),
            Ty::Array(n, e) => {
                let s = self.size(&e)?;
                for i in 0..n {
                    self.leaves(&e, base + i * s, out)?;
                }
            }
            Ty::Struct(fs, packed) => {
                for (k, f) in fs.iter().enumerate() {
                    let off = self.field_offset(&fs, packed, k)?;
                    self.leaves(f, base + off, out)?;
                }
            }
            // Held as the integer of its bits (docs/rust.md, Floating point).
            Ty::Float(f) if f == "float" => out.push((base, Ty::Int(32))),
            Ty::Float(f) if f == "double" => self.leaves(&Ty::Int(64), base, out)?,
            Ty::Float(f) => return Err(format!("floating point ({f}) is not supported")),
            Ty::Vector(..) => return Err("vectors are not supported".into()),
            Ty::Void => {}
            t => return Err(format!("{t:?} is not a value type")),
        }
        Ok(())
    }

    fn leaf_types(&self, t: &Ty) -> R<Vec<(u64, Ty)>> {
        let mut out = Vec::new();
        self.leaves(t, 0, &mut out)?;
        Ok(out)
    }

    /// Where the element at an extractvalue/insertvalue path starts among
    /// the leaves, how many it has, and its type.
    fn leaf_range(&self, t: &Ty, idx: &[u64]) -> R<(usize, usize, Ty)> {
        let mut start = 0;
        let mut cur = self.resolve(t)?;
        for &i in idx {
            match cur.clone() {
                Ty::Struct(fs, _) => {
                    for f in &fs[..i as usize] {
                        start += self.leaf_types(f)?.len();
                    }
                    cur = self.resolve(&fs[i as usize])?;
                }
                Ty::Array(_, e) => {
                    start += i as usize * self.leaf_types(&e)?.len();
                    cur = self.resolve(&e)?;
                }
                t => return Err(format!("cannot index into {t:?}")),
            }
        }
        let n = self.leaf_types(&cur)?.len();
        Ok((start, n, cur))
    }

    fn bits(&self, t: &Ty) -> R<u32> {
        match self.resolve(t)? {
            Ty::Int(b) if b <= MAX_BITS => Ok(b),
            Ty::Int(b) if b <= WIDE_BITS => {
                Err(format!("this operation on {b}-bit integers is not supported yet"))
            }
            Ty::Int(b) => Err(format!("{b}-bit integers are not supported yet")),
            Ty::Ptr => Ok(32),
            t => Err(format!("{t:?} is not an integer")),
        }
    }

    /// The width of an integer held in two words, if `t` is one.
    fn wide(&self, t: &Ty) -> R<Option<u32>> {
        match self.resolve(t)? {
            Ty::Int(b) if b > MAX_BITS && b <= WIDE_BITS => Ok(Some(b)),
            Ty::Int(b) if b > WIDE_BITS => Err(format!("{b}-bit integers are not supported yet")),
            _ => Ok(None),
        }
    }

    // --- emitting --------------------------------------------------------

    fn emit(&mut self, s: impl AsRef<str>) {
        self.body.push(format!("        {}", s.as_ref()));
    }

    fn label(&mut self, l: &str) {
        // The words split so far are forgotten at a label, keeping the
        // record to one block because that rule is plainly sound
        // (`join_word`). The limbs of a `V::Word` are not: they are
        // made where the word is defined, which dominates every use.
        self.split_from.clear();
        self.body.push(format!("{l}:"));
    }

    fn vreg(&mut self) -> &'static str {
        self.vregs += 1;
        alloc::vreg(self.vregs)
    }

    fn new_label(&mut self) -> String {
        self.local_labels += 1;
        format!("{}$S{}", self.fsym, self.local_labels)
    }

    fn li(&mut self, v: i128) -> &'static str {
        if v == 0 {
            return "zero";
        }
        let r = self.vreg();
        self.emit(format!("li    {r}, {v}"));
        self.konst.insert(r, v);
        r
    }

    /// Large constants (beyond an `addi`, so two instructions each) that
    /// the code makes more than once, made once at the start instead,
    /// in a register of their own; mostly the masks that wrap 32-bit
    /// results. Returns the code with them taken out of it.
    fn share_constants(&mut self, code: Vec<String>) -> Vec<String> {
        let big = |v: i128| !(-265_720..=265_720).contains(&v);
        let mut count: BTreeMap<i128, usize> = BTreeMap::new();
        let parse = |l: &str| -> Option<(String, i128)> {
            let rest = l.trim().strip_prefix("li    ")?;
            let (r, v) = rest.split_once(", ")?;
            Some((r.to_string(), v.parse().ok()?))
        };
        for l in &code {
            if let Some((_, v)) = parse(l)
                && big(v)
            {
                *count.entry(v).or_default() += 1;
            }
        }
        let mut shared: BTreeMap<i128, &'static str> = BTreeMap::new();
        for (v, n) in count {
            if n >= SHARE_AT {
                let r = self.vreg();
                self.emit(format!("li    {r}, {v}"));
                shared.insert(v, r);
            }
        }
        code.into_iter()
            .map(|l| match parse(&l) {
                Some((r, v)) if shared.contains_key(&v) => {
                    format!("        mv    {r}, {}", shared[&v])
                }
                _ => l,
            })
            .collect()
    }

    /// Wrap `r` in place to `bits` bits.
    fn wrap(&mut self, r: &'static str, bits: u32) {
        let m = self.li(mask(bits));
        self.emit(format!("band  {r}, {r}, {m}"));
    }

    /// The signed value of `r`, an unsigned `bits`-bit one.
    fn signed(&mut self, r: &'static str, bits: u32) -> &'static str {
        if r == "zero" {
            return r;
        }
        if let Some(&v) = self.konst.get(r) {
            return self.li(Self::as_signed(v, bits));
        }
        let h = self.li(1i128 << (bits - 1));
        let d = self.vreg();
        self.emit(format!("bxor  {d}, {r}, {h}"));
        self.emit(format!("sub   {d}, {d}, {h}"));
        d
    }

    /// A pointer as the 32 bits that stand for it in memory and in
    /// integers: the address, which may be negative, in two's complement
    /// (docs/rust.md, Pointers).
    fn ptr_to_bits(&mut self, r: &'static str) -> &'static str {
        if r == "zero" {
            return r;
        }
        if let Some(&v) = self.konst.get(r) {
            return self.li(Self::canon(v, 32));
        }
        let d = self.vreg();
        let m = self.li(mask(32));
        self.emit(format!("band  {d}, {r}, {m}"));
        d
    }

    /// The address that 32 bits stand for: their signed value.
    fn bits_to_ptr(&mut self, r: &'static str) -> &'static str {
        if r == "zero" {
            return r;
        }
        if let Some(&v) = self.konst.get(r) {
            return self.li(Self::as_signed(v, 32));
        }
        self.signed(r, 32)
    }

    /// `r * 3^k` as `shi`.
    fn shi(&mut self, r: &str, k: u32) -> &'static str {
        let d = self.vreg();
        self.emit(format!("shi   {d}, {r}, {k}"));
        d
    }

    fn op3(&mut self, op: &str, a: &str, b: &str) -> &'static str {
        let d = self.vreg();
        self.emit(format!("{op:5} {d}, {a}, {b}"));
        d
    }

    // --- constants -------------------------------------------------------

    /// A constant integer as its unsigned value in `bits` bits.
    fn canon(v: i128, bits: u32) -> i128 {
        v.rem_euclid(1i128 << bits)
    }

    /// A constant integer as a signed value, from its `bits`-bit form.
    fn as_signed(v: i128, bits: u32) -> i128 {
        let c = Self::canon(v, bits);
        if c >= 1i128 << (bits - 1) { c - (1i128 << bits) } else { c }
    }

    /// The assembler expression for a constant address, if it is one.
    fn const_addr(&mut self, c: &Const) -> R<Option<String>> {
        Ok(match c {
            Const::Global(n) => Some(self.sym(n)),
            Const::Gep { src, base, idx } => {
                let Some(b) = self.const_addr(&base.1)? else {
                    return Err("a constant getelementptr not based on a global".into());
                };
                let off = self.const_gep_offset(src, idx)?;
                Some(if off == 0 { b } else { format!("{b} + {off}") })
            }
            Const::Cast { op, from, .. }
                if matches!(op.as_str(), "ptrtoint" | "inttoptr" | "bitcast" | "addrspacecast") =>
            {
                self.const_addr(&from.1)?
            }
            // An address plus or minus a number (ptrtoint of a global, add).
            Const::Bin { op, a, b } if matches!(op.as_str(), "add" | "sub") => {
                let (Some(x), Some(k)) = (self.const_addr(&a.1)?, self.const_int(&b.1, &b.0)?)
                else {
                    return Ok(None);
                };
                let k = Self::as_signed(k, self.bits(&b.0)?);
                let k = if op == "sub" { -k } else { k };
                Some(format!("{x} + {k}"))
            }
            _ => None,
        })
    }

    fn const_gep_offset(&self, src: &Ty, idx: &[(Ty, Const)]) -> R<i128> {
        let mut off = 0i128;
        let mut cur = src.clone();
        for (k, (it, ic)) in idx.iter().enumerate() {
            let Const::Int(i) = ic else {
                return Err(format!("constant index {ic:?}"));
            };
            let i = Self::as_signed(*i, self.bits(it).unwrap_or(32).max(1));
            if k == 0 {
                off += i * self.size(src)? as i128;
                continue;
            }
            match self.resolve(&cur)? {
                Ty::Struct(fs, packed) => {
                    off += self.field_offset(&fs, packed, i as usize)? as i128;
                    cur = fs[i as usize].clone();
                }
                Ty::Array(_, e) => {
                    off += i * self.size(&e)? as i128;
                    cur = *e;
                }
                t => return Err(format!("cannot index into {t:?}")),
            }
        }
        Ok(off)
    }

    /// A constant scalar's value, if it is a number.
    fn const_int(&self, c: &Const, t: &Ty) -> R<Option<i128>> {
        Ok(match c {
            Const::Int(v) => Some(Self::canon(*v, self.bits(t)?)),
            Const::Null | Const::Undef | Const::Zero => Some(0),
            // A pointer made from a number (a dangling NonNull, say).
            Const::Cast { op, from, .. }
                if matches!(op.as_str(), "inttoptr" | "ptrtoint" | "bitcast")
                    && matches!(from.1, Const::Int(_)) =>
            {
                let bits = self.bits(t)?;
                let v = self.const_int(&from.1, &from.0)?;
                if self.signed_ptrs && self.resolve(t)? == Ty::Ptr {
                    // An address: the signed value of its 32 bits.
                    v.map(|v| Self::as_signed(v, 32))
                } else {
                    v.map(|v| Self::canon(v, bits))
                }
            }
            _ => None,
        })
    }

    fn const_reg(&mut self, c: &Const, t: &Ty) -> R<&'static str> {
        if let Some(v) = self.const_int(c, t)? {
            return Ok(self.li(v));
        }
        if let Some(a) = self.const_addr(c)? {
            let r = self.vreg();
            self.emit(format!("la    {r}, {a}"));
            // An address as an integer is its 32 bits, held unsigned as
            // every narrow integer is (docs/rust.md, Pointers); a sext
            // of it relies on that.
            if self.signed_ptrs && matches!(self.resolve(t)?, Ty::Int(_)) {
                return Ok(self.ptr_to_bits(r));
            }
            return Ok(r);
        }
        Err(format!("constant {c:?} is not supported"))
    }

    fn const_leaves(&mut self, c: &Const, t: &Ty) -> R<Vec<&'static str>> {
        let t = self.resolve(t)?;
        match (c, &t) {
            (Const::Undef | Const::Zero | Const::Null, _) => {
                Ok(vec!["zero"; self.leaf_types(&t)?.len()])
            }
            (Const::Agg(es), _) => {
                let mut out = Vec::new();
                for (et, ec) in es {
                    out.extend(self.const_leaves(ec, et)?);
                }
                Ok(out)
            }
            (Const::Bytes(bs), _) => Ok(bs.iter().map(|&b| self.li(b as i128)).collect()),
            (Const::Float(b), Ty::Float(f)) => {
                let (k, bits) = float_bits(*b, f)?;
                Ok(wide::const_limbs(k, bits).into_iter().map(|k| self.li(k)).collect())
            }
            (Const::Int(v), Ty::Int(b)) if self.wide(&t)?.is_some() => {
                Ok(wide::const_limbs(*v, *b).into_iter().map(|k| self.li(k)).collect())
            }
            _ => Ok(vec![self.const_reg(c, &t)?]),
        }
    }

    // --- values ----------------------------------------------------------

    fn leaves_of(&mut self, v: &Val, t: &Ty) -> R<Vec<&'static str>> {
        match v {
            Val::Const(c) => self.const_leaves(c, t),
            Val::Local(n) => match self.env.get(n).cloned() {
                Some(V::Regs(r)) => Ok(r),
                Some(V::Addr(base, off)) => Ok(vec![self.materialise(base, off)]),
                // A value that only reaches a word (word.rs `wrap_only`)
                // holds its i64 modulo 3^27, so no split can give the i64
                // back: reading it here means the analysis missed a use.
                Some(V::Word(_)) if self.wrap.contains(n) => Err(format!(
                    "internal error: %{n} only reaches a word (wrap_only) but is read as an i64"
                )),
                // Whatever takes an i64's limbs (arithmetic, a compare, a
                // store, a call, a return) gets them here, made once where
                // the word was defined (`split_at_definition`).
                Some(V::Word(w)) => {
                    if self.unsigned.contains(n) {
                        return Ok(vec![w, "zero"]);
                    }
                    match self.limbs.get(n) {
                        Some(l) => Ok(l.clone()),
                        // A use `needs_limbs` did not count: split here,
                        // for this use alone, which is always right.
                        None => Ok(self.split_word(w)),
                    }
                }
                None => Err(format!("%{n} is used before it is defined")),
            },
        }
    }

    /// `v`, an `i64`, as one word, or `None` if it is not two limbs: a
    /// `V::Word` is its register, an in-range constant is made as it
    /// is, and anything else is joined from its limbs.
    fn word_of(&mut self, v: &Val, t: &Ty) -> R<Option<&'static str>> {
        match v {
            Val::Local(n) => {
                if let Some(V::Word(w)) = self.env.get(n) {
                    return Ok(Some(w));
                }
            }
            Val::Const(Const::Int(k)) if word::const_in_word(*k) => {
                if self.resolve(t)? == Ty::Int(64) {
                    return Ok(Some(self.li(Self::as_signed(*k, 64))));
                }
            }
            Val::Const(_) => {}
        }
        Ok(match self.leaves_of(v, t)?[..] {
            [lo, hi] => Some(self.join_word(lo, hi)),
            _ => None,
        })
    }

    /// Whether the value `res` names is held as one word.
    fn is_word(&self, res: &Option<String>) -> bool {
        res.as_ref().is_some_and(|r| self.words.contains(r))
    }

    /// The registers a phi, select or freeze copies from `v`: its word
    /// when the result is held as one, else its leaves.
    fn copied(&mut self, v: &Val, t: &Ty, word: bool) -> R<Vec<&'static str>> {
        if !word {
            return self.leaves_of(v, t);
        }
        match self.word_of(v, t)? {
            Some(w) => Ok(vec![w]),
            None => Err("a value held as a word is not an i64".into()),
        }
    }

    /// Bind `res` to the registers `regs`: one word, or leaves.
    fn bind(&mut self, res: &Option<String>, regs: Vec<&'static str>, word: bool) {
        match (res, word) {
            (Some(r), true) => {
                self.env.insert(r.clone(), V::Word(regs[0]));
                self.split_at_definition(r, regs[0]);
            }
            _ => self.set(res, regs),
        }
    }

    /// Split the word `w` of `name` now, at its definition, if some use
    /// needs its limbs: once, where it dominates every use, so a word
    /// made before a loop is not split again each turn. The limbs stay
    /// right wherever the value is in scope. Only a phi's and a select's
    /// registers are written after they are bound: a select's before
    /// its binding, and a phi's in the edge stubs into its block, which
    /// read every source before they write and then enter the block,
    /// where the phi is split again.
    fn split_at_definition(&mut self, name: &str, w: &'static str) {
        if self.split.contains(name) && !self.unsigned.contains(name) {
            let l = self.split_word(w);
            self.limbs.insert(name.to_string(), l);
        }
    }

    /// `a + b`, `a - b` or `a * b` of two `i64`s as one word instruction
    /// on the words of the operands. For an add held as a word (word.rs
    /// `guarded_adds`) nothing wraps, as a word's magnitude is below 2^42;
    /// for an op that only reaches a word (`wrap_only`, #120) the result
    /// is the exact one modulo 3^27, which is all its users read. A
    /// constant that fits is an immediate for an add or sub.
    fn word_bin(&mut self, op: &str, a: &Val, b: &Val) -> R<&'static str> {
        let t = Ty::Int(64);
        let not_i64 = "a word op of a value that is not an i64";
        // A constant goes second where the order does not matter.
        let swap = op != "sub" && matches!(a, Val::Const(_));
        let (x, y) = if swap { (b, a) } else { (a, b) };
        let rx = self.word_of(x, &t)?.ok_or(not_i64)?;
        if let (Val::Const(Const::Int(k)), "add" | "sub") = (y, op)
            && word::const_in_word(*k)
        {
            let k = Self::as_signed(*k, 64);
            let d = self.vreg();
            self.add_imm(d, rx, if op == "sub" { -k } else { k });
            return Ok(d);
        }
        let ry = self.word_of(y, &t)?.ok_or(not_i64)?;
        Ok(self.op3(op, rx, ry))
    }

    fn materialise(&mut self, base: &'static str, off: i128) -> &'static str {
        let d = self.vreg();
        self.add_imm(d, base, off);
        d
    }

    /// `d = base + off`: an `addi` when `off` fits its 16 trits, else
    /// the constant in a register first.
    fn add_imm(&mut self, d: &str, base: &str, off: i128) {
        if off == 0 {
            self.emit(format!("mv    {d}, {base}"));
        } else if off.abs() <= IMM_MAX {
            self.emit(format!("addi  {d}, {base}, {off}"));
        } else {
            let k = self.li(off);
            self.emit(format!("add   {d}, {base}, {k}"));
        }
    }

    fn scalar(&mut self, v: &Val, t: &Ty) -> R<&'static str> {
        let l = self.leaves_of(v, t)?;
        if l.len() != 1 {
            return Err(format!("expected a single value, found {} parts", l.len()));
        }
        Ok(l[0])
    }

    /// A wide integer constant's value, if `v` is one: unsigned below
    /// 127 bits, as written (sign-extended) from there.
    fn wide_const(&self, v: &Val, bits: u32) -> Option<i128> {
        match v {
            Val::Const(Const::Int(k)) if bits < 127 => Some(Self::canon(*k, bits)),
            Val::Const(Const::Int(k)) => Some(*k),
            Val::Const(Const::Zero | Const::Null | Const::Undef) => Some(0),
            _ => None,
        }
    }

    /// A pointer as base and offset.
    fn addr(&mut self, p: &Val) -> R<(&'static str, i128)> {
        if let Val::Local(n) = p
            && let Some(V::Addr(b, o)) = self.env.get(n)
        {
            return Ok((b, *o));
        }
        Ok((self.scalar(p, &Ty::Ptr)?, 0))
    }

    fn set(&mut self, res: &Option<String>, regs: Vec<&'static str>) {
        if let Some(r) = res {
            self.env.insert(r.clone(), V::Regs(regs));
        }
    }

    // --- memory ----------------------------------------------------------

    /// The address `off(base)` into t5, for a helper.
    fn helper_address(&mut self, base: &str, off: i128) {
        self.add_imm("t5", base, off);
    }

    /// The bytes a load or store of scalar `t` touches: LLVM's store size,
    /// which for an integer is its bits rounded up to bytes, not its
    /// alloc size (an i24 is 3 bytes, though it takes 4 in an array).
    fn store_size(&self, t: &Ty) -> R<i128> {
        Ok(match self.resolve(t)? {
            Ty::Int(b) => b.div_ceil(8) as i128,
            t => self.size(&t)? as i128,
        })
    }

    fn load_scalar(&mut self, t: &Ty, base: &str, off: i128) -> R<&'static str> {
        let bytes = self.store_size(t)?;
        if bytes > 4 {
            return Err(format!("{}-byte values are not supported yet", bytes));
        }
        if bytes == 4 {
            // A signed pointer's top byte is signed (docs/rust.md, Pointers).
            let op = if self.signed_ptrs && self.resolve(t)? == Ty::Ptr { "blds" } else { "bld" };
            let d = self.vreg();
            self.emit(format!("{op:<5} {d}, {off}({base})"));
            return Ok(d);
        }
        if bytes == 2 {
            self.helper_address(base, off);
            self.emit("hload ll$ld2");
            self.helpers.insert("ll$ld2");
            let d = self.vreg();
            self.emit(format!("mv    {d}, t4"));
            return Ok(d);
        }
        let d = self.vreg();
        self.emit(format!("lt    {d}, {}({base})", off + bytes - 1));
        if bytes > 1 {
            let eight = self.li(8);
            for k in (0..bytes - 1).rev() {
                let t = self.vreg();
                self.emit(format!("bsh   {d}, {d}, {eight}"));
                self.emit(format!("lt    {t}, {}({base})", off + k));
                self.emit(format!("bor   {d}, {d}, {t}"));
            }
        }
        Ok(d)
    }

    fn store_scalar(&mut self, t: &Ty, v: &'static str, base: &str, off: i128) -> R<()> {
        let bytes = self.store_size(t)?;
        if bytes > 4 {
            return Err(format!("{}-byte values are not supported yet", bytes));
        }
        if bytes == 4 {
            // bst stores mod 2^32, so a negative pointer goes in as its
            // two's complement too.
            self.emit(format!("bst   {v}, {off}({base})"));
            return Ok(());
        }
        if bytes == 1 || v == "zero" {
            for k in 0..bytes {
                self.emit(format!("st    {v}, {}({base})", off + k));
            }
            return Ok(());
        }
        if bytes == 2 {
            self.emit(format!("mv    t4, {v}"));
            self.helper_address(base, off);
            self.emit("hstore ll$st2");
            self.helpers.insert("ll$st2");
            return Ok(());
        }
        let m = self.li(255);
        let back = self.li(-8);
        let mut cur = v;
        for k in 0..bytes {
            if k > 0 {
                let n = self.vreg();
                self.emit(format!("bsh   {n}, {cur}, {back}"));
                cur = n;
            }
            if k < bytes - 1 {
                let b = self.vreg();
                self.emit(format!("band  {b}, {cur}, {m}"));
                self.emit(format!("st    {b}, {}({base})", off + k));
            } else {
                self.emit(format!("st    {cur}, {}({base})", off + k));
            }
        }
        Ok(())
    }

    // --- instructions ----------------------------------------------------

    fn bin(&mut self, op: &str, flags: &[String], t: &Ty, a: &Val, b: &Val) -> R<&'static str> {
        let bits = self.bits(t)?;
        let nuw = flags.iter().any(|f| f == "nuw");
        // Before the operands are made: a constant 3^k is not.
        if op == "mul"
            && let Some(d) = self.mul_by_pow3(t, bits, nuw, a, b)?
        {
            return Ok(d);
        }
        let ra = self.scalar(a, t)?;
        let rb = self.scalar(b, t)?;
        let d = match op {
            "add" | "sub" => {
                let d = self.op3(op, ra, rb);
                if !nuw {
                    self.wrap(d, bits);
                }
                d
            }
            "mul" => self.mul(t, bits, nuw, a, b, ra, rb)?,
            "udiv" => self.op3("div", ra, rb),
            "urem" => self.op3("rem", ra, rb),
            "sdiv" | "srem" => {
                let sa = self.signed(ra, bits);
                let sb = self.signed(rb, bits);
                let d = self.op3(if op == "sdiv" { "div" } else { "rem" }, sa, sb);
                self.wrap(d, bits);
                d
            }
            // A word holds about 42 bits, so the bits that a shift would
            // push past `bits` go first: (x mod 2^(bits - k)) << k.
            "shl" if nuw => self.op3("bsh", ra, rb),
            "shl" => match b {
                Val::Const(c) if self.const_int(c, t)?.is_some() => {
                    let k = self.const_int(c, t)?.unwrap_or(0).min(bits as i128);
                    let m = self.li(mask(bits - k as u32));
                    let low = self.op3("band", ra, m);
                    self.op3("bsh", low, rb)
                }
                _ if bits <= 20 => {
                    let d = self.op3("bsh", ra, rb);
                    self.wrap(d, bits);
                    d
                }
                // The mask shifted down is 2^(bits - k) - 1, and 0 once
                // k reaches the width. That count is legal IR (the shift
                // is poison, often selected away after), so no division
                // here: a remainder by 2^(bits - k) traps there (#151).
                _ => {
                    let m = self.li(mask(bits));
                    let down = self.vreg();
                    self.emit(format!("neg   {down}, {rb}"));
                    let keep = self.op3("bsh", m, down);
                    let low = self.op3("band", ra, keep);
                    self.op3("bsh", low, rb)
                }
            },
            "lshr" | "ashr" => {
                let n = match b {
                    Val::Const(c) if self.const_int(c, t)?.is_some() => {
                        let v = self.const_int(c, t)?.unwrap();
                        self.li(-v)
                    }
                    _ => {
                        let n = self.vreg();
                        self.emit(format!("neg   {n}, {rb}"));
                        n
                    }
                };
                if op == "lshr" {
                    self.op3("bsh", ra, n)
                } else {
                    let sa = self.signed(ra, bits);
                    let d = self.op3("bsh", sa, n);
                    self.wrap(d, bits);
                    d
                }
            }
            "and" => self.op3("band", ra, rb),
            "or" => self.op3("bor", ra, rb),
            "xor" => self.op3("bxor", ra, rb),
            op => return Err(format!("the {op} instruction is not supported")),
        };
        Ok(d)
    }

    /// The values of `a` and `b` of a multiply, if they are constants.
    fn mul_consts(&self, t: &Ty, a: &Val, b: &Val) -> R<(Option<i128>, Option<i128>)> {
        let k = |v: &Val| match v {
            Val::Const(c) => self.const_int(c, t),
            _ => Ok(None),
        };
        Ok((k(a)?, k(b)?))
    }

    /// Whether a multiply is one word instruction and a wrap: the
    /// product fits a word (about 2^41.8).
    fn mul_in_word(bits: u32, nuw: bool, ka: Option<i128>, kb: Option<i128>) -> bool {
        let small = |v: Option<i128>| v.is_some_and(|v| v < 1 << (41 - bits.min(41)));
        nuw || bits <= 20 || small(ka) || small(kb)
    }

    /// A multiply by a constant 3^k as `shi` (#150), with no `li` and no
    /// `mul`, if it is one word instruction (`mul_in_word`; past a word
    /// the halves below are needed, and `shi` would drop what they
    /// keep). The wrap that follows stays.
    fn mul_by_pow3(
        &mut self,
        t: &Ty,
        bits: u32,
        nuw: bool,
        a: &Val,
        b: &Val,
    ) -> R<Option<&'static str>> {
        let (ka, kb) = self.mul_consts(t, a, b)?;
        if !Self::mul_in_word(bits, nuw, ka, kb) {
            return Ok(None);
        }
        let (x, k) = match (ka.and_then(pow3_exponent), kb.and_then(pow3_exponent)) {
            (_, Some(k)) => (a, k),
            (Some(k), _) => (b, k),
            _ => return Ok(None),
        };
        let rx = self.scalar(x, t)?;
        let d = self.shi(rx, k);
        if !nuw {
            self.wrap(d, bits);
        }
        Ok(Some(d))
    }

    #[allow(clippy::too_many_arguments)]
    fn mul(
        &mut self,
        t: &Ty,
        bits: u32,
        nuw: bool,
        a: &Val,
        b: &Val,
        ra: &'static str,
        rb: &'static str,
    ) -> R<&'static str> {
        let (ka, kb) = self.mul_consts(t, a, b)?;
        if Self::mul_in_word(bits, nuw, ka, kb) {
            let d = self.op3("mul", ra, rb);
            if !nuw {
                self.wrap(d, bits);
            }
            return Ok(d);
        }
        // Halves of 16 bits: a*b = al*bl + ((ah*bl + al*bh) mod 2^16) * 2^16.
        let k = self.li(65536);
        let m = self.li(65535);
        let al = self.op3("band", ra, m);
        let ah = self.op3("div", ra, k);
        let bl = self.op3("band", rb, m);
        let bh = self.op3("div", rb, k);
        let p = self.op3("mul", al, bl);
        let q = self.op3("mul", ah, bl);
        let r = self.op3("mul", al, bh);
        self.emit(format!("add   {q}, {q}, {r}"));
        self.emit(format!("band  {q}, {q}, {m}"));
        self.emit(format!("mul   {q}, {q}, {k}"));
        self.emit(format!("add   {p}, {p}, {q}"));
        self.wrap(p, bits);
        Ok(p)
    }

    fn signed_pred(pred: &str) -> bool {
        pred.starts_with('s')
    }

    fn cmp_operands(
        &mut self,
        pred: &str,
        t: &Ty,
        a: &Val,
        b: &Val,
    ) -> R<(&'static str, &'static str)> {
        if word::word_compare(pred, t, a, b, &self.words, &self.unsigned) {
            // Two words, compared as they are (`word_compare`).
            let ra = self.word_of(a, t)?;
            let rb = self.word_of(b, t)?;
            if let (Some(ra), Some(rb)) = (ra, rb) {
                return Ok((ra, rb));
            }
            return Err("a compare of words on a value that is not an i64".into());
        }
        if let Some(bits) = self.wide(t)? {
            return self.wide_cmp_operands(pred, bits, t, a, b);
        }
        let bits = self.bits(t)?;
        let mut ra = self.scalar(a, t)?;
        let mut rb = self.scalar(b, t)?;
        if Self::signed_pred(pred) {
            ra = self.signed(ra, bits);
            rb = self.signed(rb, bits);
        }
        Ok((ra, rb))
    }

    /// The table that turns `cmp`'s -1/0/+1, with `rs2` = 1, into 1 when
    /// the predicate holds and 0 when not: entry 3(c+1)+2 for each c.
    fn icmp_table(pred: &str) -> R<i128> {
        let holds: &[i128] = match pred {
            "eq" => &[0],
            "ne" => &[-1, 1],
            "ult" | "slt" => &[-1],
            "ule" | "sle" => &[-1, 0],
            "ugt" | "sgt" => &[1],
            "uge" | "sge" => &[0, 1],
            p => return Err(format!("comparison {p} is not supported")),
        };
        Ok(holds.iter().map(|c| 3i128.pow((3 * (c + 1) + 2) as u32)).sum())
    }

    fn branch_op(pred: &str) -> R<&'static str> {
        Ok(match pred {
            "eq" => "beq",
            "ne" => "bne",
            "ult" | "slt" => "blt",
            "ule" | "sle" => "ble",
            "ugt" | "sgt" => "bgt",
            "uge" | "sge" => "bge",
            p => return Err(format!("comparison {p} is not supported")),
        })
    }

    fn icmp(&mut self, pred: &str, t: &Ty, a: &Val, b: &Val) -> R<&'static str> {
        let (ra, rb) = self.cmp_operands(pred, t, a, b)?;
        let table = Self::icmp_table(pred)?;
        let c = self.op3("cmp", ra, rb);
        let one = self.li(1);
        let d = self.vreg();
        self.emit(format!("tlut  {d}, {c}, {one}, {table}"));
        Ok(d)
    }

    fn cast(
        &mut self,
        op: &str,
        flags: &[String],
        from: &Ty,
        v: &Val,
        to: &Ty,
    ) -> R<Vec<&'static str>> {
        // A float's bits are already the integer's.
        if op == "bitcast"
            && (matches!(self.resolve(from)?, Ty::Float(_))
                || matches!(self.resolve(to)?, Ty::Float(_)))
        {
            return self.leaves_of(v, from);
        }
        if self.wide(from)?.is_some() || self.wide(to)?.is_some() {
            return self.wide_cast(op, flags, from, v, to);
        }
        Ok(vec![self.narrow_cast(op, flags, from, v, to)?])
    }

    fn narrow_cast(
        &mut self,
        op: &str,
        flags: &[String],
        from: &Ty,
        v: &Val,
        to: &Ty,
    ) -> R<&'static str> {
        self.bits(from)?;
        self.bits(to)?;
        let r = self.scalar(v, from)?;
        let d = self.vreg();
        self.emit(format!("mv    {d}, {r}"));
        match op {
            "trunc" => {
                if !flags.iter().any(|f| f == "nuw") {
                    let bits = self.bits(to)?;
                    self.wrap(d, bits);
                }
            }
            "zext" | "bitcast" | "addrspacecast" => {}
            "inttoptr" => {
                let fb = self.bits(from)?;
                if self.signed_ptrs && fb >= 32 {
                    let p = self.bits_to_ptr(d);
                    self.emit(format!("mv    {d}, {p}"));
                }
            }
            "sext" => {
                let fb = self.bits(from)?;
                let tb = self.bits(to)?;
                let s = self.signed(r, fb);
                self.emit(format!("mv    {d}, {s}"));
                self.wrap(d, tb);
            }
            "ptrtoint" => {
                let tb = self.bits(to)?;
                if tb < 32 {
                    self.wrap(d, tb);
                } else if self.signed_ptrs {
                    // A negative address as its 32 bits: 2^32 more.
                    // Pointers are mostly above 0, so a branch costs
                    // less than a wrap.
                    let up = self.new_label();
                    self.emit(format!("bge   {d}, zero, {up}"));
                    let k = self.li(1i128 << 32);
                    self.emit(format!("add   {d}, {d}, {k}"));
                    self.label(&up);
                }
            }
            op => return Err(format!("the {op} cast is not supported")),
        }
        Ok(d)
    }

    fn intrinsic(
        &mut self,
        name: &str,
        ret: &Ty,
        args: &[(Ty, Val)],
    ) -> R<Option<Vec<&'static str>>> {
        if NOPS.iter().any(|p| name.starts_with(p)) {
            return Ok(Some(vec![]));
        }
        let base = name.split('.').take(2).collect::<Vec<_>>().join(".");
        let arg = |s: &mut Self, k: usize| -> R<&'static str> {
            let (t, v) = &args[k];
            s.scalar(v, t)
        };
        let t = args.first().map(|a| a.0.clone()).unwrap_or(Ty::Void);
        Ok(Some(match base.as_str() {
            "llvm.umin" | "llvm.umax" => {
                let a = arg(self, 0)?;
                let b = arg(self, 1)?;
                vec![self.op3(if base == "llvm.umin" { "min" } else { "max" }, a, b)]
            }
            "llvm.smin" | "llvm.smax" => {
                let bits = self.bits(&t)?;
                let a = arg(self, 0)?;
                let b = arg(self, 1)?;
                let sa = self.signed(a, bits);
                let sb = self.signed(b, bits);
                let d = self.op3(if base == "llvm.smin" { "min" } else { "max" }, sa, sb);
                self.wrap(d, bits);
                vec![d]
            }
            "llvm.abs" if self.wide(&t)?.is_some() => {
                let bits = self.wide(&t)?.unwrap_or(WIDE_BITS);
                self.wide_abs(&args[0].1, &t, bits)?
            }
            "llvm.ctpop" => {
                let limbs = self.leaves_of(&args[0].1, &t)?;
                let n = limbs.len();
                let mut sum = "zero";
                for l in limbs {
                    let c = self.ctpop(l);
                    sum = if sum == "zero" { c } else { self.op3("add", sum, c) };
                }
                let mut out = vec![sum];
                out.resize(n, "zero");
                out
            }
            "llvm.ctlz" if self.wide(&t)?.is_some() => {
                let bits = self.wide(&t)?.unwrap_or(WIDE_BITS);
                self.wide_ctlz(&args[0].1, &t, bits)?
            }
            "llvm.ctlz" => {
                let bits = self.bits(&t)?;
                let x0 = arg(self, 0)?;
                vec![self.ctlz(x0, bits)]
            }
            "llvm.abs" => {
                let bits = self.bits(&t)?;
                let a = arg(self, 0)?;
                let s = self.signed(a, bits);
                let d = self.vreg();
                self.emit(format!("abs   {d}, {s}"));
                self.wrap(d, bits);
                vec![d]
            }
            "llvm.expect" => vec![arg(self, 0)?],
            "llvm.uadd" | "llvm.usub" if name.contains("with.overflow") => {
                let bits = self.bits(&t)?;
                let a = arg(self, 0)?;
                let b = arg(self, 1)?;
                let op = if base == "llvm.uadd" { "add" } else { "sub" };
                let d = self.op3(op, a, b);
                // Out of range above (add) or below zero (sub).
                let ov = self.vreg();
                if op == "add" {
                    let m = self.li(mask(bits));
                    let c = self.op3("cmp", d, m);
                    self.emit(format!("max   {ov}, {c}, zero"));
                } else {
                    let c = self.op3("cmp", d, "zero");
                    let n = self.op3("min", c, "zero");
                    self.emit(format!("neg   {ov}, {n}"));
                }
                self.wrap(d, bits);
                vec![d, ov]
            }
            "llvm.umul" if name.contains("with.overflow") && self.wide(&t)?.is_none() => {
                // The product wraps as mul's does; it overflowed when a is
                // not 0 and b > mask / a (a of 0 makes that mask: never).
                let bits = self.bits(&t)?;
                let a = arg(self, 0)?;
                let b = arg(self, 1)?;
                let d = self.mul(&t, bits, false, &args[0].1, &args[1].1, a, b)?;
                let m = self.li(mask(bits));
                let one = self.li(1);
                let a1 = self.op3("max", a, one);
                let q = self.op3("div", m, a1);
                let c = self.op3("cmp", b, q);
                let ov = self.op3("max", c, "zero");
                vec![d, ov]
            }
            "llvm.sadd" | "llvm.ssub"
                if name.contains("with.overflow") && self.wide(&t)?.is_none() =>
            {
                // As signed values the sum fits a word; it overflowed when
                // it is outside -2^(bits-1) .. 2^(bits-1) - 1.
                let bits = self.bits(&t)?;
                let a = arg(self, 0)?;
                let b = arg(self, 1)?;
                let sa = self.signed(a, bits);
                let sb = self.signed(b, bits);
                let op = if base == "llvm.sadd" { "add" } else { "sub" };
                let d = self.op3(op, sa, sb);
                let hi = self.li((1i128 << (bits - 1)) - 1);
                let lo = self.li(-(1i128 << (bits - 1)));
                let above = self.op3("cmp", d, hi);
                let above = self.op3("max", above, "zero");
                let below = self.op3("cmp", lo, d);
                let below = self.op3("max", below, "zero");
                let ov = self.op3("add", above, below);
                self.wrap(d, bits);
                vec![d, ov]
            }
            "llvm.bitreverse" | "llvm.bswap" if self.wide(&t)?.is_none() => {
                let bits = self.bits(&t)?;
                let x = arg(self, 0)?;
                let w = if base == "llvm.bswap" { 8 } else { 1 };
                vec![self.reverse_pieces(x, bits, w)]
            }
            "llvm.bitreverse" | "llvm.bswap" => {
                // Limb i of the result is limb n - 1 - i reversed, when
                // every limb is a whole 32 bits (u64, u128: SHA-512's
                // big-endian words and lengths).
                let bits = self.wide(&t)?.unwrap_or(WIDE_BITS);
                if bits % MAX_BITS != 0 {
                    return Err(format!("{base} of {bits}-bit integers is not supported yet"));
                }
                let w = if base == "llvm.bswap" { 8 } else { 1 };
                let a = self.leaves_of(&args[0].1, &t)?;
                let mut out = vec![];
                for l in a.iter().rev() {
                    out.push(self.reverse_pieces(l, MAX_BITS, w));
                }
                out
            }
            "llvm.uadd" | "llvm.usub" if name.contains(".sat.") => {
                let bits = self.bits(&t)?;
                let a = arg(self, 0)?;
                let b = arg(self, 1)?;
                if base == "llvm.uadd" {
                    let d = self.op3("add", a, b);
                    let m = self.li(mask(bits));
                    vec![self.op3("min", d, m)]
                } else {
                    let d = self.op3("sub", a, b);
                    vec![self.op3("max", d, "zero")]
                }
            }
            "llvm.memcpy" | "llvm.memmove" | "llvm.memset" => {
                let f = &base[5..];
                self.call_named(f, &args[..3], ret)?
            }
            "llvm.trap" | "llvm.debugtrap" | "llvm.ubsantrap" => {
                self.emit("call  abort, 0");
                vec![]
            }
            _ => return Ok(None),
        }))
    }

    // --- words and the machine's own instructions --------------------------

    /// A word's value, held as an `i64` (two limbs, low first), as one
    /// word: the value must be one a word can hold, ±(3²⁷ − 1)/2.
    ///
    /// Limbs that `split_word` made from a word earlier in this block
    /// are that word again, so it is used as it is. That holds because
    /// a register is written only while the instruction making it is
    /// lowered, before it is bound to a value (the in-place `band`s of
    /// `wrap` and `split_word` itself come first). The only registers
    /// written again later are a phi's and a select's, which
    /// `split_at_definition` does split: a select's are written before
    /// it is bound, so before its split, and a phi's only in the edge
    /// stubs, each of which starts at a `label` that forgets the record.
    /// A split's word and limbs are therefore unchanged until the block
    /// ends, where `label` forgets them all.
    fn join_word(&mut self, lo: &'static str, hi: &'static str) -> &'static str {
        if let Some(&w) = self.split_from.get(&(lo, hi)) {
            return w;
        }
        if hi == "zero" {
            return lo;
        }
        let h = self.signed(hi, 32);
        let k = self.li(1i128 << 32);
        let d = self.op3("mul", h, k);
        self.op3("add", d, lo)
    }

    /// A word as an `i64`'s two limbs: its value in two's complement.
    /// The high limb is the word shifted right, which rounds down: taking
    /// the low limb away first and dividing would go past the bottom of
    /// a word for one within 2^32 of it, and wrap.
    fn split_word(&mut self, w: &'static str) -> Vec<&'static str> {
        if w == "zero" {
            return vec!["zero", "zero"];
        }
        let m = self.li(mask(32));
        let lo = self.op3("band", w, m);
        let k = self.li(-32);
        let hi = self.op3("bsh", w, k);
        self.emit(format!("band  {hi}, {hi}, {m}"));
        self.split_from.insert((lo, hi), w);
        vec![lo, hi]
    }

    /// A constant argument of a builtin: the number it must be.
    fn builtin_const(&self, name: &str, args: &[(Ty, Val)], k: usize) -> R<i128> {
        match args.get(k) {
            Some((t, Val::Const(c))) => match self.const_int(c, t)? {
                Some(v) => Ok(Self::as_signed(v, self.bits(t)?)),
                None => Err(format!("{name}: argument {} must be a constant number", k + 1)),
            },
            _ => Err(format!("{name}: argument {} must be a constant number", k + 1)),
        }
    }

    /// The machine's words and privileged instructions, for a kernel
    /// (docs/rust.md, Words and the machine): calls to `detrytus.*`,
    /// which Rust declares with `#[link_name]`, each a few instructions
    /// in place. A word is an `i64` on the Rust side; one returned is
    /// the `V::Word` of the register the instruction wrote. Every `i64`
    /// argument is read through `word_of`: word.rs `wraps_i64_args` relies
    /// on that, so a builtin added here that reads an `i64` otherwise
    /// must not be listed there.
    fn builtin(&mut self, name: &str, args: &[(Ty, Val)]) -> R<V> {
        let want = |n: usize| -> R<()> {
            if args.len() == n {
                Ok(())
            } else {
                Err(format!("{name} takes {n} arguments, not {}", args.len()))
            }
        };
        let word = |s: &mut Self, k: usize| -> R<&'static str> {
            let (t, v) = &args[k];
            match s.word_of(v, t)? {
                Some(w) => Ok(w),
                None => Err(format!("{name}: argument {} must be an i64 (a word)", k + 1)),
            }
        };
        let field = |s: &Self| -> R<(i128, i128)> {
            let n = args.len();
            let (pos, len) =
                (s.builtin_const(name, args, n - 2)?, s.builtin_const(name, args, n - 1)?);
            if pos < 0 || len < 1 || pos + len > 27 {
                return Err(format!("{name} needs 0 <= pos, 1 <= len and pos + len <= 27"));
            }
            Ok((pos, len))
        };
        Ok(match name {
            // lw(p) -> i64, sw(p, w): the aligned word at p.
            "detrytus.lw" => {
                want(1)?;
                let (base, off) = self.addr(&args[0].1)?;
                let w = self.vreg();
                self.emit(format!("lw    {w}, {off}({base})"));
                V::Word(w)
            }
            // lw32(p) -> i32: the aligned word at p as an i32, for a word
            // known to fit one (a state, a count): its low limb only, one
            // `band` instead of the four that split it.
            "detrytus.lw32" => {
                want(1)?;
                let (base, off) = self.addr(&args[0].1)?;
                let w = self.vreg();
                self.emit(format!("lw    {w}, {off}({base})"));
                let m = self.li(mask(32));
                V::Regs(vec![self.op3("band", w, m)])
            }
            "detrytus.sw" => {
                want(2)?;
                let w = word(self, 1)?;
                let (base, off) = self.addr(&args[0].1)?;
                self.emit(format!("sw    {w}, {off}({base})"));
                V::Regs(vec![])
            }
            // csrr(csr) -> i64, csrw(csr, w): csr a constant, a CSR's number.
            "detrytus.csrr" => {
                want(1)?;
                let csr = self.builtin_const(name, args, 0)?;
                let w = self.vreg();
                self.emit(format!("csrr  {w}, {csr}"));
                V::Word(w)
            }
            "detrytus.csrw" => {
                want(2)?;
                let csr = self.builtin_const(name, args, 0)?;
                let mut w = word(self, 1)?;
                if w == "zero" {
                    // csrw from zero would only read (assembler.md).
                    w = self.vreg();
                    self.emit(format!("mv    {w}, zero"));
                }
                self.emit(format!("csrw  {csr}, {w}"));
                V::Regs(vec![])
            }
            // tex(w, pos, len) -> i64, tins(w, v, pos, len) -> i64: a
            // trit field, and w with one replaced (isa.md 7.3).
            "detrytus.tex" => {
                want(3)?;
                let (pos, len) = field(self)?;
                let w = word(self, 0)?;
                let d = self.vreg();
                self.emit(format!("tex   {d}, {w}, {pos}, {len}"));
                V::Word(d)
            }
            "detrytus.tins" => {
                want(4)?;
                let (pos, len) = field(self)?;
                let w = word(self, 0)?;
                let v = word(self, 1)?;
                let d = self.vreg();
                self.emit(format!("mv    {d}, {w}"));
                self.emit(format!("tins  {d}, {v}, {pos}, {len}"));
                V::Word(d)
            }
            // fence_vm(addr, asid): addr a pointer, asid a word; null and
            // 0 mean all (isa.md 9.7).
            "detrytus.fence.vm" => {
                want(2)?;
                let a = self.scalar(&args[0].1, &Ty::Ptr)?;
                let s = word(self, 1)?;
                self.emit(format!("fence.vm {a}, {s}"));
                V::Regs(vec![])
            }
            // wadd, wsub, wmul, wmulh, wdiv, wrem, wmin, wmax, tmin, tmax
            // (w, w) -> i64: the instruction of that name, on whole
            // words; a result wraps as the machine's does, and wdiv and
            // wrem by zero trap (isa.md 7.1), as the instructions do.
            "detrytus.wadd" | "detrytus.wsub" | "detrytus.wmul" | "detrytus.wmulh"
            | "detrytus.wdiv" | "detrytus.wrem" | "detrytus.wmin" | "detrytus.wmax"
            | "detrytus.tmin" | "detrytus.tmax" => {
                want(2)?;
                let op = match name {
                    "detrytus.wadd" => "add",
                    "detrytus.wsub" => "sub",
                    "detrytus.wmul" => "mul",
                    "detrytus.wmulh" => "mulh",
                    "detrytus.wdiv" => "div",
                    "detrytus.wrem" => "rem",
                    "detrytus.wmin" => "min",
                    "detrytus.wmax" => "max",
                    "detrytus.tmin" => "tmin",
                    _ => "tmax",
                };
                let a = word(self, 0)?;
                let b = word(self, 1)?;
                let d = self.op3(op, a, b);
                V::Word(d)
            }
            // wcmp(a, b) -> i32: -1, 0 or 1 as an i32's one limb, so the
            // `band` that makes -1 the limb 2^32 - 1, as lw32 does.
            "detrytus.wcmp" => {
                want(2)?;
                let a = word(self, 0)?;
                let b = word(self, 1)?;
                let d = self.op3("cmp", a, b);
                let m = self.li(mask(32));
                V::Regs(vec![self.op3("band", d, m)])
            }
            // wsh(w, n) -> i64: n a plain i32 (not a word), taken signed
            // so a negative count shifts right. A narrower count would
            // arrive unsigned and shift the wrong way, so it is refused.
            "detrytus.wsh" => {
                want(2)?;
                if args[1].0 != Ty::Int(32) {
                    return Err(format!("{name}: argument 2 must be an i32 (a count)"));
                }
                let a = word(self, 0)?;
                let n = self.scalar(&args[1].1, &args[1].0)?;
                let n = self.signed(n, 32);
                let d = self.op3("sh", a, n);
                V::Word(d)
            }
            // The ternary floats (isa.md 7.11), a float being a word:
            // fadd, fsub, fmul, fdiv, fmin, fmax(a, b), fsqrt(a),
            // fma(a, b, c), fcvt.f.i(n), fcvt.i.f(f) and fcvt.i.f.rtz(f)
            // -> i64, each its instruction, rounding to nearest (the
            // all-zero mode field) but for fcvt.i.f.rtz, which truncates
            // as Rust's `as` does.
            "detrytus.fadd" | "detrytus.fsub" | "detrytus.fmul" | "detrytus.fdiv"
            | "detrytus.fmin" | "detrytus.fmax" => {
                want(2)?;
                let a = word(self, 0)?;
                let b = word(self, 1)?;
                V::Word(self.op3(&name["detrytus.".len()..], a, b))
            }
            "detrytus.fsqrt"
            | "detrytus.fcvt.f.i"
            | "detrytus.fcvt.i.f"
            | "detrytus.fcvt.i.f.rtz" => {
                want(1)?;
                let a = word(self, 0)?;
                let d = self.vreg();
                self.emit(format!("{:5} {d}, {a}", &name["detrytus.".len()..]));
                V::Word(d)
            }
            "detrytus.fma" => {
                want(3)?;
                let a = word(self, 0)?;
                let b = word(self, 1)?;
                let c = word(self, 2)?;
                let d = self.vreg();
                self.emit(format!("fma   {d}, {a}, {b}, {c}"));
                V::Word(d)
            }
            // fcmp, feq, flt, fle(a, b) and fclass(a) -> i32: a trit
            // (fclass a small code), as one limb, the `band` making a
            // negative one 2^32 less, as wcmp does.
            "detrytus.fcmp" | "detrytus.feq" | "detrytus.flt" | "detrytus.fle"
            | "detrytus.fclass" => {
                let op = &name["detrytus.".len()..];
                let d = if op == "fclass" {
                    want(1)?;
                    let a = word(self, 0)?;
                    let d = self.vreg();
                    self.emit(format!("fclass {d}, {a}"));
                    d
                } else {
                    want(2)?;
                    let a = word(self, 0)?;
                    let b = word(self, 1)?;
                    self.op3(op, a, b)
                };
                let m = self.li(mask(32));
                V::Regs(vec![self.op3("band", d, m)])
            }
            "detrytus.wfi" => {
                want(0)?;
                self.emit("wfi");
                V::Regs(vec![])
            }
            _ => return Err(format!("{name} is not a detrytus builtin")),
        })
    }

    /// Leading zeros of the `bits`-bit value in `x0`, by halving:
    /// whenever `x >> s` is not zero, `s` fewer leading zeros and keep
    /// that; what is left is 0 or 1.
    /// `x`, a `bits`-bit value, with its pieces of `w` bits in reverse
    /// order (bytes for bswap, bits for bitreverse), piece by piece:
    /// piece k moves to place n - 1 - k, by a multiply or a divide by a
    /// power of two.
    fn reverse_pieces(&mut self, x: &'static str, bits: u32, w: u32) -> &'static str {
        let n = bits / w;
        let piece = self.li((1i128 << w) - 1);
        let mut d = "zero";
        for k in 0..n {
            let from = k * w;
            let to = (n - 1 - k) * w;
            let p = if from == 0 {
                self.op3("band", x, piece)
            } else {
                let s = self.li(1i128 << from);
                let q = self.op3("div", x, s);
                self.op3("band", q, piece)
            };
            let p = if to == 0 {
                p
            } else {
                let s = self.li(1i128 << to);
                self.op3("mul", p, s)
            };
            d = if d == "zero" { p } else { self.op3("add", d, p) };
        }
        d
    }

    fn ctlz(&mut self, x0: &'static str, bits: u32) -> &'static str {
        let x = self.vreg();
        self.emit(format!("mv    {x}, {x0}"));
        let n = self.vreg();
        self.emit(format!("li    {n}, {bits}"));
        let mut step = 1;
        while step * 2 < bits {
            step *= 2;
        }
        while step >= 1 {
            let back = self.li(-(step as i128));
            let t = self.op3("bsh", x, back);
            let skip = self.new_label();
            self.emit(format!("beqz  {t}, {skip}"));
            self.emit(format!("addi  {n}, {n}, {}", -(step as i128)));
            self.emit(format!("mv    {x}, {t}"));
            self.label(&skip);
            step /= 2;
        }
        self.op3("sub", n, x)
    }

    /// The number of ones in a value of up to 32 bits, by adding up
    /// pairs, then nibbles, then bytes, so that nothing passes the word.
    fn ctpop(&mut self, x: &'static str) -> &'static str {
        if x == "zero" {
            return x;
        }
        let k = |s: &mut Self, v: i128| s.li(v);
        let m1 = k(self, 0x5555_5555);
        let m2 = k(self, 0x3333_3333);
        let m4 = k(self, 0x0F0F_0F0F);
        let h = {
            let s = k(self, -1);
            self.op3("bsh", x, s)
        };
        let h = self.op3("band", h, m1);
        let x = self.op3("sub", x, h);
        let l = self.op3("band", x, m2);
        let h = {
            let s = k(self, -2);
            self.op3("bsh", x, s)
        };
        let h = self.op3("band", h, m2);
        let x = self.op3("add", l, h);
        let h = {
            let s = k(self, -4);
            self.op3("bsh", x, s)
        };
        let x = self.op3("add", x, h);
        let x = self.op3("band", x, m4);
        let h = {
            let s = k(self, -8);
            self.op3("bsh", x, s)
        };
        let x = self.op3("add", x, h);
        let h = {
            let s = k(self, -16);
            self.op3("bsh", x, s)
        };
        let x = self.op3("add", x, h);
        let m = k(self, 63);
        self.op3("band", x, m)
    }

    /// A call to `sym`, or through the register `via`.
    fn call_named(&mut self, sym: &str, args: &[(Ty, Val)], ret: &Ty) -> R<Vec<&'static str>> {
        self.call_to(Ok(sym), None, args, ret)
    }

    /// `local` is the name of the callee when it is a function the
    /// module pass knows (`abi`): its word parameters are one register.
    fn call_to(
        &mut self,
        callee: Result<&str, &'static str>,
        local: Option<&str>,
        args: &[(Ty, Val)],
        ret: &Ty,
    ) -> R<Vec<&'static str>> {
        let mut regs = Vec::new();
        for (k, (t, v)) in args.iter().enumerate() {
            match local.map_or(State::Limbs, |f| self.abi.param(f, k)) {
                State::Word | State::Unsigned => match self.word_of(v, t)? {
                    Some(w) => regs.push(w),
                    None => return Err("a word argument is not an i64".into()),
                },
                // The callee reads only the low 32 bits: the low limb of
                // the value, whatever the value is (a constant's, made
                // here, so the callee has no mask to apply). Not
                // `word_of`: the value need not be a word.
                State::Low32 => match v {
                    // Only the low 32 bits are made: the high limb is
                    // never read, and would count as a use of a shared
                    // constant (`share_constants`).
                    Val::Const(Const::Int(k)) => regs.push(self.li(Self::canon(*k, 32))),
                    _ => match self.leaves_of(v, t)?[..] {
                        [lo, _] => regs.push(lo),
                        _ => return Err("a low-limb argument is not an i64".into()),
                    },
                },
                State::Limbs => regs.extend(self.leaves_of(v, t)?),
            }
        }
        // Words after the sixth go on the stack, the seventh at 0(sp)
        // (abi.md 2.2), in room the caller makes for the call.
        let extra = regs.len().saturating_sub(ARGS.len()) as i128;
        if extra > 0 {
            self.emit(format!("addi  sp, sp, {}", -3 * extra));
            for (k, r) in regs[ARGS.len()..].iter().enumerate() {
                self.emit(format!("sw    {r}, {}(sp)", 3 * k));
            }
        }
        for (k, r) in regs.iter().take(ARGS.len()).enumerate() {
            self.emit(format!("mv    {}, {r}", ARGS[k]));
        }
        let n = regs.len().min(ARGS.len());
        match callee {
            Ok(sym) => self.emit(format!("call  {sym}, {n}")),
            Err(via) => self.emit(format!("callr {via}, {n}")),
        }
        if extra > 0 {
            self.emit(format!("addi  sp, sp, {}", 3 * extra));
        }
        // A word comes back in a0 alone (`abi`).
        let n = if local.is_some_and(|f| self.abi.ret(f).is_word()) {
            1
        } else {
            self.leaf_types(ret)?.len()
        };
        if n > 4 {
            return Err("a result of more than four words is not supported yet".into());
        }
        let mut out = Vec::new();
        for a in ARGS.iter().take(n) {
            let d = self.vreg();
            self.emit(format!("mv    {d}, {a}"));
            out.push(d);
        }
        Ok(out)
    }

    fn call(&mut self, ret: &Ty, callee: &Val, args: &[(Ty, Val)]) -> R<V> {
        let name = match callee {
            Val::Const(Const::Global(n)) => n,
            _ => {
                let r = self.scalar(callee, &Ty::Ptr)?;
                return Ok(V::Regs(self.call_to(Err(r), None, args, ret)?));
            }
        };
        if name.starts_with("llvm.") {
            return match self.intrinsic(name, ret, args)? {
                Some(r) => Ok(V::Regs(r)),
                None => Err(format!("the intrinsic {name} is not supported yet")),
            };
        }
        // rustc's allocator shim defines this marker for a program that
        // uses alloc, at link time; a call to it does nothing.
        if name.ends_with("___rust_no_alloc_shim_is_unstable_v2") {
            return Ok(V::Regs(vec![]));
        }
        let sym = self.sym(name);
        let regs = self.call_to(Ok(&sym), Some(name), args, ret)?;
        Ok(if self.abi.ret(name).is_word() { V::Word(regs[0]) } else { V::Regs(regs) })
    }

    // --- control flow ----------------------------------------------------

    /// The label a branch from the current block to `to` goes to: the
    /// block's own, or a stub that first sets the block's phis.
    fn target(&mut self, to: &str) -> R<String> {
        let Some(label) = self.labels.get(to).cloned() else {
            return Err(format!("no block %{to}"));
        };
        if !self.phis.contains_key(to) {
            return Ok(label);
        }
        let key = (self.block.clone(), to.to_string());
        if let Some(s) = self.stub_labels.get(&key) {
            return Ok(s.clone());
        }
        let stub = self.new_label();
        self.stub_labels.insert(key, stub.clone());
        self.stubs.push((stub.clone(), to.to_string(), label));
        Ok(stub)
    }

    /// Emit the stubs the current block's terminator made.
    fn emit_stubs(&mut self) -> R<()> {
        let stubs = std::mem::take(&mut self.stubs);
        for (stub, to, label) in stubs {
            self.label(&stub);
            let phis = self.phis[&to].clone();
            let mut moves = Vec::new();
            for (res, t, incoming) in &phis {
                let Some((v, _)) = incoming.iter().find(|(_, from)| *from == self.block) else {
                    return Err(format!("phi %{res} has no value for %{}", self.block));
                };
                let (dst, word) = match self.env.get(res).cloned() {
                    Some(V::Regs(dst)) => (dst, false),
                    Some(V::Word(d)) => (vec![d], true),
                    _ => unreachable!(),
                };
                let src = self.copied(v, t, word)?;
                for (d, s) in dst.iter().zip(src) {
                    let tmp = self.vreg();
                    self.emit(format!("mv    {tmp}, {s}"));
                    moves.push((*d, tmp));
                }
            }
            for (d, tmp) in moves {
                self.emit(format!("mv    {d}, {tmp}"));
            }
            self.emit(format!("j     {label}"));
        }
        Ok(())
    }

    fn terminator(&mut self, op: &Op) -> R<()> {
        match op {
            Op::Jump(l) => {
                let t = self.target(l)?;
                self.emit(format!("j     {t}"));
            }
            Op::Br { c, t, f } => {
                let tl = self.target(t)?;
                let fl = self.target(f)?;
                match c {
                    Val::Local(n) if self.fused.contains_key(n) => {
                        let (pred, ty, a, b) = self.fused[n].clone();
                        let (ra, rb) = self.cmp_operands(&pred, &ty, &a, &b)?;
                        let op = Self::branch_op(&pred)?;
                        self.emit(format!("{op:5} {ra}, {rb}, {tl}"));
                    }
                    Val::Const(k) => {
                        let v = self.const_int(k, &Ty::Int(1))?.unwrap_or(1);
                        let l = if v != 0 { &tl } else { &fl };
                        self.emit(format!("j     {l}"));
                        return self.emit_stubs();
                    }
                    _ => {
                        let r = self.scalar(c, &Ty::Int(1))?;
                        self.emit(format!("bnez  {r}, {tl}"));
                    }
                }
                self.emit(format!("j     {fl}"));
            }
            Op::Switch { ty, v, default, cases } if self.wide(ty)?.is_some() => {
                // A wide value is a word per 32 bits, low first: a case
                // matches when every limb does.
                let bits = self.wide(ty)?.unwrap_or(MAX_BITS);
                let regs = self.leaves_of(v, ty)?;
                for (c, l) in cases {
                    let t = self.target(l)?;
                    let c = Self::canon(*c, bits);
                    let next = self.new_label();
                    for (k, r) in regs.iter().enumerate() {
                        let limb = self.li((c >> (32 * k)) & 0xffff_ffff);
                        if k + 1 < regs.len() {
                            self.emit(format!("bne   {r}, {limb}, {next}"));
                        } else {
                            self.emit(format!("beq   {r}, {limb}, {t}"));
                        }
                    }
                    self.label(&next);
                }
                let t = self.target(default)?;
                self.emit(format!("j     {t}"));
            }
            Op::Switch { ty, v, default, cases } => {
                let r = self.scalar(v, ty)?;
                let bits = self.bits(ty)?;
                for (c, l) in cases {
                    let t = self.target(l)?;
                    let k = self.li(Self::canon(*c, bits));
                    self.emit(format!("beq   {r}, {k}, {t}"));
                }
                let t = self.target(default)?;
                self.emit(format!("j     {t}"));
            }
            Op::Ret(v) => {
                if let Some((t, v)) = v {
                    let regs = if self.ret_word {
                        match self.word_of(v, t)? {
                            Some(w) => vec![w],
                            None => return Err("a word result is not an i64".into()),
                        }
                    } else {
                        self.leaves_of(v, t)?
                    };
                    if regs.len() > 4 {
                        return Err("a result of more than four words is not supported yet".into());
                    }
                    for (k, r) in regs.iter().enumerate() {
                        self.emit(format!("mv    {}, {r}", ARGS[k]));
                    }
                }
                self.emit(format!("j     {}$ret", self.fsym));
            }
            Op::Unreachable => self.emit(format!("j     {}$ret", self.fsym)),
            _ => unreachable!(),
        }
        self.emit_stubs()
    }

    fn instr(&mut self, ins: &Instr) -> R<()> {
        let res = &ins.res;
        match &ins.op {
            Op::Bin { op, flags, ty, a, b } => {
                if op == "add" && *ty == Ty::Int(64) && self.is_word(res) {
                    let d = self.word_bin(op, a, b)?;
                    self.bind(res, vec![d], true);
                    return Ok(());
                }
                // Both operands words (word.rs `division_inputs`): the
                // machine's `div` and `rem` truncate toward zero and
                // give the remainder the dividend's sign, as LLVM does.
                if (op == "sdiv" || op == "srem") && *ty == Ty::Int(64) && self.is_word(res) {
                    let t = Ty::Int(64);
                    let not_i64 = "a word op of a value that is not an i64";
                    let x = self.word_of(a, &t)?.ok_or(not_i64)?;
                    let y = self.word_of(b, &t)?.ok_or(not_i64)?;
                    let d = self.op3(if op == "sdiv" { "div" } else { "rem" }, x, y);
                    self.bind(res, vec![d], true);
                    return Ok(());
                }
                // Only a word reads it (`wrap_only`): it is not split.
                if let Some(r) = res.as_ref().filter(|r| self.wrap.contains(*r)) {
                    let d = self.word_bin(op, a, b)?;
                    self.env.insert(r.clone(), V::Word(d));
                    return Ok(());
                }
                if let Some(bits) = self.wide(ty)? {
                    let d = self.wide_bin(op, bits, ty, a, b)?;
                    self.set(res, d);
                    return Ok(());
                }
                let d = self.bin(op, flags, ty, a, b)?;
                self.set(res, vec![d]);
            }
            Op::Icmp { pred, ty, a, b } => {
                if res.as_ref().is_some_and(|r| self.fused.contains_key(r)) {
                    return Ok(());
                }
                let d = self.icmp(pred, ty, a, b)?;
                self.set(res, vec![d]);
            }
            Op::Cast { op, flags, from, v, to } => {
                if op == "bitcast" || op == "addrspacecast" || op == "inttoptr" {
                    // A pointer stays what it was, an Addr included.
                    if let Val::Local(n) = v
                        && let Some(V::Addr(b, o)) = self.env.get(n).cloned()
                        && let Some(r) = res
                    {
                        self.env.insert(r.clone(), V::Addr(b, o));
                        return Ok(());
                    }
                }
                if self.is_word(res) {
                    // A sext or zext of 32 bits or fewer (word.rs). Every
                    // narrow integer is held unsigned, 0 to 2^N - 1, an
                    // address made an integer included (`const_reg`), so
                    // the zext's word is that register and the sext's is
                    // its signed value.
                    let fb = self.bits(from)?;
                    let r = self.scalar(v, from)?;
                    let w = match op.as_str() {
                        "zext" => r,
                        "sext" => self.signed(r, fb),
                        op => return Err(format!("a {op} cast held as a word")),
                    };
                    self.bind(res, vec![w], true);
                    return Ok(());
                }
                let d = self.cast(op, flags, from, v, to)?;
                self.set(res, d);
            }
            Op::Select { c, ty, a, b } => {
                let rc = self.scalar(c, &Ty::Int(1))?;
                let word = self.is_word(res);
                let la = self.copied(a, ty, word)?;
                let lb = self.copied(b, ty, word)?;
                let ds: Vec<&'static str> = (0..la.len()).map(|_| self.vreg()).collect();
                for (d, s) in ds.iter().zip(&lb) {
                    self.emit(format!("mv    {d}, {s}"));
                }
                let skip = self.new_label();
                self.emit(format!("beqz  {rc}, {skip}"));
                for (d, s) in ds.iter().zip(&la) {
                    self.emit(format!("mv    {d}, {s}"));
                }
                self.label(&skip);
                self.bind(res, ds, word);
            }
            Op::Phi { .. } => {}
            Op::Load { ty, p } => {
                let (base, off) = self.addr(p)?;
                let mut regs = Vec::new();
                for (loff, lt) in self.leaf_types(ty)? {
                    regs.push(self.load_scalar(&lt, base, off + loff as i128)?);
                }
                self.set(res, regs);
            }
            Op::Store { ty, v, p } => {
                let regs = self.leaves_of(v, ty)?;
                let (base, off) = self.addr(p)?;
                for ((loff, lt), r) in self.leaf_types(ty)?.into_iter().zip(regs) {
                    self.store_scalar(&lt, r, base, off + loff as i128)?;
                }
            }
            Op::Alloca { .. } if res.as_ref().is_some_and(|r| self.aligned.contains_key(r)) => {
                let r = res.clone().unwrap_or_default();
                let (b, o) = self.aligned[&r];
                self.env.insert(r, V::Addr(b, o));
            }
            Op::Alloca { ty, n, .. } => {
                let count = match n {
                    None => 1,
                    Some((nt, Val::Const(c))) => match self.const_int(c, nt)? {
                        Some(k) => k as u64,
                        None => return Err("a variable-sized alloca is not supported".into()),
                    },
                    Some(_) => return Err("a variable-sized alloca is not supported".into()),
                };
                let size = self.size(ty)? * count;
                let words = (size.div_ceil(3)).max(1) as i128;
                self.slots += words;
                let off = -3 * (2 + self.slots) - 1;
                if let Some(r) = res {
                    self.env.insert(r.clone(), V::Addr("s0", off));
                }
            }
            Op::Gep { flags, src, base, idx } => {
                let nuw = flags.iter().any(|f| f == "nuw");
                let (b, mut off) = self.addr(base)?;
                let mut terms: Vec<(&'static str, u64)> = Vec::new();
                let mut cur = src.clone();
                for (k, (it, iv)) in idx.iter().enumerate() {
                    let elem = if k == 0 {
                        src.clone()
                    } else {
                        match self.resolve(&cur)? {
                            Ty::Struct(fs, packed) => {
                                let Val::Const(Const::Int(i)) = iv else {
                                    return Err("a struct index that is not constant".into());
                                };
                                off += self.field_offset(&fs, packed, *i as usize)? as i128;
                                cur = fs[*i as usize].clone();
                                continue;
                            }
                            Ty::Array(_, e) => *e,
                            t => return Err(format!("cannot index into {t:?}")),
                        }
                    };
                    let scale = self.size(&elem)?;
                    let ibits = self.bits(it)?;
                    match iv {
                        Val::Const(c) if self.const_int(c, it)?.is_some() => {
                            let i = Self::as_signed(self.const_int(c, it)?.unwrap(), ibits);
                            off += i * scale as i128;
                        }
                        _ => {
                            let mut r = self.scalar(iv, it)?;
                            if !nuw {
                                r = self.signed(r, ibits);
                            }
                            terms.push((r, scale));
                        }
                    }
                    if k > 0 {
                        cur = elem;
                    }
                }
                let mut acc = b;
                if off.abs() > ADDR_OFF_MAX {
                    // Beyond what an Addr's users can add in one
                    // instruction (a load or store, with its leaves'
                    // offsets on top): into the base now.
                    acc = self.materialise(acc, off);
                    off = 0;
                }
                for (r, s) in terms {
                    let term = if s == 1 {
                        r
                    } else {
                        match pow3_exponent(s as i128) {
                            Some(k) => self.shi(r, k),
                            None => {
                                let k = self.li(s as i128);
                                self.op3("mul", r, k)
                            }
                        }
                    };
                    acc = self.op3("add", acc, term);
                }
                if let Some(r) = res {
                    self.env.insert(r.clone(), V::Addr(acc, off));
                }
            }
            Op::Call { ret, callee, args } => {
                let is_builtin =
                    matches!(callee, Val::Const(Const::Global(n)) if n.starts_with("detrytus."));
                let v = match callee {
                    Val::Const(Const::Global(n)) if n.starts_with("detrytus.") => {
                        self.builtin(n, args)?
                    }
                    _ => self.call(ret, callee, args)?,
                };
                match (v, res) {
                    (V::Word(_), None) if !is_builtin => {}
                    // The analysis marks every word builtin's i64 result;
                    // one it does not (declared another type) gets limbs.
                    (V::Word(w), _) if !self.is_word(res) => {
                        let l = self.split_word(w);
                        self.set(res, l);
                    }
                    (V::Word(w), _) => self.bind(res, vec![w], true),
                    (v, Some(r)) => {
                        self.env.insert(r.clone(), v);
                    }
                    (_, None) => {}
                }
            }
            Op::Extract { ty, agg, idx } => {
                let all = self.leaves_of(agg, ty)?;
                let (s, n, _) = self.leaf_range(ty, idx)?;
                self.set(res, all[s..s + n].to_vec());
            }
            Op::Insert { ty, agg, vty, v, idx } => {
                let mut all = self.leaves_of(agg, ty)?;
                let new = self.leaves_of(v, vty)?;
                let (s, n, _) = self.leaf_range(ty, idx)?;
                all.splice(s..s + n, new);
                self.set(res, all);
            }
            Op::Freeze { ty, v } => {
                let word = self.is_word(res);
                let src = self.copied(v, ty, word)?;
                let mut out = Vec::new();
                for s in src {
                    let d = self.vreg();
                    self.emit(format!("mv    {d}, {s}"));
                    out.push(d);
                }
                self.bind(res, out, word);
            }
            Op::Fpu { code, args, ret } => {
                // Operands into A, B and C, the operation into OP, the
                // result out of R (docs/platform.md, page −15).
                let base = self.li(FPU_CENTRE);
                for (k, (t, v)) in args.iter().enumerate() {
                    for (j, r) in self.leaves_of(v, t)?.into_iter().enumerate() {
                        self.emit(format!(
                            "sw    {r}, {}({base})",
                            -9 + 6 * k as i64 + 3 * j as i64
                        ));
                    }
                }
                let c = self.li(*code as i128);
                self.emit(format!("sw    {c}, 9({base})"));
                let n = self.leaf_types(ret)?.len();
                let mut out = Vec::new();
                for j in 0..n {
                    let d = self.vreg();
                    self.emit(format!("lw    {d}, {}({base})", 12 + 3 * j));
                    out.push(d);
                }
                if code.abs() == FPU_CMP {
                    self.emit(format!("addi  {0}, {0}, 1", out[0]));
                }
                self.set(res, out);
            }
            Op::Lock | Op::Unlock => {
                let name = if matches!(ins.op, Op::Lock) { "ll$lock" } else { "ll$unlock" };
                self.emit(format!("hcall {name}"));
                self.helpers.insert(name);
            }
            Op::Fence => self.emit("fence"),
            Op::Atomic { op, .. } => return Err(format!("atomic {op} was not expanded")),
            Op::Float { op, .. } => return Err(format!("{op} was not expanded")),
            Op::Other(what) => return Err(format!("{what} is not supported")),
            Op::Br { .. } | Op::Jump(_) | Op::Switch { .. } | Op::Ret(_) | Op::Unreachable => {
                self.terminator(&ins.op)?
            }
        }
        Ok(())
    }

    /// Room for the allocas that ask for an alignment of 2 or more, and
    /// a base register for them. The frame pointer's value is not known
    /// to be aligned, so the base is rounded down at run time, `band`
    /// with -A, in an area with A - 1 trytes to spare. Core relies on
    /// this: `fmt::Arguments` tells a pointer from a length by its low
    /// bit.
    fn align_allocas(&mut self, f: &Function) -> R<()> {
        let mut at: Vec<(String, u64)> = Vec::new();
        let mut end: u64 = 0;
        let mut most: u64 = 1;
        for b in &f.blocks {
            for i in &b.instrs {
                if let (Op::Alloca { ty, n: None, align }, Some(r)) = (&i.op, &i.res)
                    && *align >= 2
                {
                    let a = (*align).max(self.align(ty)?);
                    let off = end.next_multiple_of(a);
                    end = off + self.size(ty)?.max(1);
                    most = most.max(a);
                    at.push((r.clone(), off));
                }
            }
        }
        if at.is_empty() {
            return Ok(());
        }
        let words = (end + most - 1).div_ceil(3) as i128;
        self.slots += words;
        let start = -3 * (2 + self.slots) - 1;
        let base = self.vreg();
        self.emit(format!("addi  {base}, s0, {}", start + most as i128 - 1));
        let m = self.li(-(most as i128));
        self.emit(format!("band  {base}, {base}, {m}"));
        for (r, off) in at {
            self.aligned.insert(r, (base, off as i128));
        }
        Ok(())
    }

    /// `function`, with the module-level state it made kept apart: the
    /// helpers it calls and its full 64-bit multiplies. Lowering it again
    /// gives a contribution that replaces the first whole, with nothing
    /// of the first left behind. Each call takes the state at its end,
    /// so it starts empty; the assert is for a caller that adds to it in
    /// between, whose additions would otherwise be lost to the join.
    pub fn lower_function(&mut self, f: &Function) -> Result<Lowered, Error> {
        debug_assert!(
            self.helpers.is_empty() && self.wide_calls.is_empty() && self.full_muls == 0,
            "module state set outside lower_function would be dropped"
        );
        let body = self.function(f)?;
        Ok(Lowered {
            body,
            helpers: std::mem::take(&mut self.helpers),
            wide_calls: std::mem::take(&mut self.wide_calls),
            full_muls: std::mem::take(&mut self.full_muls),
        })
    }

    pub fn function(&mut self, f: &Function) -> Result<Vec<String>, Error> {
        let fail =
            |line: usize, msg: String| Error::new(&f.file, line, format!("@{}: {msg}", f.name));
        self.fsym = self.sym(&f.name);
        self.body.clear();
        self.env.clear();
        self.slots = 0;
        self.labels.clear();
        self.phis.clear();
        self.fused.clear();
        self.stubs.clear();
        self.stub_labels.clear();
        self.local_labels = 0;
        self.aligned.clear();
        // The IR as lowered, after the parser's expansions.
        // The parameters the module pass made words are sources.
        let (words, unsigned) = self.abi.seeds(f);
        self.words =
            word::in_word_given(f, &word::guarded_adds(f, word::WORD_MAX), words, &self.abi);
        self.unsigned = word::unsigned_given(f, &word::guarded_adds(f, M32), unsigned, &self.abi);
        self.wrap = word::wrap_only(f, &self.words);
        self.split = word::needs_limbs(f, &self.words, &self.unsigned, &self.wrap);
        self.ret_word = self.abi.ret(&f.name).is_word();
        self.limbs.clear();
        if f.varargs {
            return Err(fail(f.line, "functions with varargs are not supported".into()));
        }
        for (i, b) in f.blocks.iter().enumerate() {
            self.labels.insert(b.label.clone(), format!("{}$L{i}", self.fsym));
        }
        // Uses, for fusing a compare into its branch.
        let mut uses: HashMap<&str, usize> = HashMap::new();
        for b in &f.blocks {
            for i in &b.instrs {
                for u in instr_uses(&i.op) {
                    *uses.entry(u).or_default() += 1;
                }
            }
        }
        for b in &f.blocks {
            if let Some(Instr { op: Op::Br { c: Val::Local(c), .. }, .. }) = b.instrs.last()
                && uses.get(c.as_str()) == Some(&1)
                && let Some(Instr { op: Op::Icmp { pred, ty, a, b: bb }, .. }) =
                    b.instrs.iter().find(|i| i.res.as_deref() == Some(c))
            {
                self.fused.insert(c.clone(), (pred.clone(), ty.clone(), a.clone(), bb.clone()));
            }
            for i in &b.instrs {
                if let Op::Phi { ty, incoming } = &i.op {
                    let res = i.res.clone().unwrap_or_default();
                    let v = if self.words.contains(&res) {
                        V::Word(self.vreg())
                    } else {
                        let n = self.leaf_types(ty).map_err(|e| fail(i.line, e))?.len();
                        V::Regs((0..n).map(|_| self.vreg()).collect())
                    };
                    self.env.insert(res.clone(), v);
                    self.phis.entry(b.label.clone()).or_default().push((
                        res,
                        ty.clone(),
                        incoming.clone(),
                    ));
                }
            }
        }
        // Parameters arrive in a0.. (abi.md 2.2); a word is one register
        // (`abi`; a trunc-only one too), and the call counts the slots the
        // same way.
        let mut k = 0;
        for (i, (t, name)) in f.params.iter().enumerate() {
            let word = self.abi.param(&f.name, i).is_one_register();
            let n = if word { 1 } else { self.leaf_types(t).map_err(|e| fail(f.line, e))?.len() };
            let mut regs = Vec::new();
            for _ in 0..n {
                let r = self.vreg();
                if k < ARGS.len() {
                    self.emit(format!("mv    {r}, {}", ARGS[k]));
                } else {
                    // The caller's words at 0(sp), 3(sp), ... on entry,
                    // where s0 points (abi.md 2.2).
                    self.emit(format!("lw    {r}, {}(s0)", 3 * (k - ARGS.len())));
                }
                regs.push(r);
                k += 1;
            }
            if word {
                // Split at most once, here, if some use needs the limbs.
                self.bind(&Some(name.clone()), regs, true);
            } else {
                self.env.insert(name.clone(), V::Regs(regs));
            }
        }
        self.align_allocas(f).map_err(|e| fail(f.line, e))?;
        let results = if self.ret_word {
            1
        } else {
            self.leaf_types(&f.ret).map_err(|e| fail(f.line, e))?.len()
        };
        if results > 4 {
            return Err(fail(
                f.line,
                "a result of more than four words is not supported yet".into(),
            ));
        }
        // Blocks are lowered so that each comes after the blocks that
        // dominate it (reverse postorder), since LLVM may place a block
        // before the one defining a value it uses, but are written out
        // in their own order.
        let start = std::mem::take(&mut self.body);
        let mut code: Vec<Vec<String>> = vec![Vec::new(); f.blocks.len()];
        for k in reverse_postorder(f) {
            let b = &f.blocks[k];
            self.block = b.label.clone();
            let l = self.labels[&b.label].clone();
            self.label(&l);
            // A phi held as a word is defined here, on every entry.
            for (res, _, _) in self.phis.get(&b.label).cloned().unwrap_or_default() {
                if let Some(V::Word(w)) = self.env.get(&res).cloned() {
                    self.split_at_definition(&res, w);
                }
            }
            for i in &b.instrs {
                self.instr(i).map_err(|e| fail(i.line, e))?;
            }
            code[k] = std::mem::take(&mut self.body);
        }
        self.body = start;
        let blocks: Vec<String> = code.into_iter().flatten().collect();
        let blocks = self.share_constants(blocks);
        self.body.extend(blocks);
        let ret = format!("        j     {}$ret", self.fsym);
        if self.body.last() == Some(&ret) {
            self.body.pop();
        }
        let body = std::mem::take(&mut self.body);
        let done = alloc::finish(alloc::Func {
            name: &self.fsym.clone(),
            results,
            slots: self.slots,
            stack_params: k > ARGS.len(),
            body,
        })
        .map_err(|m| fail(f.line, m))?;
        let mut out = vec![String::new(), format!("# @{}, {}:{}", f.name, f.file, f.line)];
        out.push(format!("{}:", self.fsym));
        out.extend(done);
        Ok(out)
    }

    // --- data --------------------------------------------------------------

    /// A constant's bytes, each a tryte expression.
    fn bytes(&mut self, c: &Const, t: &Ty, out: &mut Vec<String>) -> R<()> {
        let t = self.resolve(t)?;
        let size = self.size(&t)? as usize;
        let start = out.len();
        match (c, &t) {
            (Const::Zero | Const::Undef | Const::Null, _) => {
                out.extend(std::iter::repeat_n("0".to_string(), size));
            }
            (Const::Bytes(bs), _) => out.extend(bs.iter().map(|b| b.to_string())),
            (Const::Agg(es), Ty::Struct(fs, packed)) => {
                for (k, (et, ec)) in es.iter().enumerate() {
                    let off = self.field_offset(fs, *packed, k)? as usize;
                    while out.len() - start < off {
                        out.push("0".into());
                    }
                    self.bytes(ec, et, out)?;
                }
            }
            (Const::Agg(es), _) => {
                for (et, ec) in es {
                    self.bytes(ec, et, out)?;
                }
            }
            (Const::Float(b), Ty::Float(f)) => {
                let (k, _) = float_bits(*b, f)?;
                for j in 0..size as u32 {
                    out.push(((k >> (8 * j)) & 255).to_string());
                }
            }
            (Const::Int(v), Ty::Int(w)) => {
                // The value as code stores it: canonical in its width,
                // zeros above it (a load does not mask), two's
                // complement and sign-extended below it past 128 bits.
                for k in 0..size as u32 {
                    let byte = (v >> (8 * k).min(127)) & 255;
                    let kept = w.saturating_sub(8 * k).min(8);
                    out.push((byte & ((1i128 << kept) - 1)).to_string());
                }
            }
            _ => {
                // A pointer made from a number (a dangling NonNull, say)
                // is that number; anything else an address. Either way
                // its bytes are two's complement: an address may be
                // negative (docs/rust.md, Pointers).
                if let Some(v) = self.const_int(c, &t)? {
                    let u = Self::canon(v, 8 * size as u32);
                    for k in 0..size as u32 {
                        out.push(((u >> (8 * k)) & 255).to_string());
                    }
                } else {
                    let Some(a) = self.const_addr(c)? else {
                        return Err(format!("constant {c:?} is not supported in data"));
                    };
                    // The assembler's `/` and `%` truncate.
                    let u = if self.signed_ptrs {
                        format!("(({a}) % 4294967296 + 4294967296) % 4294967296")
                    } else {
                        format!("({a})")
                    };
                    // An integer narrower than the address keeps its low
                    // bits only, canonical in its width like any other.
                    let w = if let Ty::Int(w) = t { w } else { 8 * size as u32 };
                    let mut div = 1i128;
                    for k in 0..size as u32 {
                        let m = 1i128 << w.saturating_sub(8 * k).min(8);
                        out.push(if m == 1 {
                            "0".to_string()
                        } else if div == 1 {
                            format!("{u} % {m}")
                        } else {
                            format!("{u} / {div} % {m}")
                        });
                        div *= 256;
                    }
                }
            }
        }
        while out.len() - start < size {
            out.push("0".into());
        }
        Ok(())
    }

    pub fn global(&mut self, g: &Global) -> Result<Vec<String>, Error> {
        let fail = |msg: String| Error::new(&g.file, g.line, format!("@{}: {msg}", g.name));
        let Some(init) = &g.init else { return Ok(vec![]) };
        let init = init.clone().map_err(fail)?;
        let mut bytes = Vec::new();
        self.bytes(&init, &g.ty, &mut bytes).map_err(fail)?;
        let mut out = Vec::new();
        if g.align >= 2 {
            out.push(format!("        .balign {}", g.align));
        }
        out.push(format!("{}:", self.sym(&g.name)));
        if bytes.is_empty() {
            return Ok(out);
        }
        for chunk in bytes.chunks(16) {
            out.push(format!("        .tryte {}", chunk.join(", ")));
        }
        Ok(out)
    }

    /// Functions and globals reachable from `roots`, in the order found;
    /// and the external names they use.
    pub fn reachable(&self, roots: &[&str]) -> (Vec<String>, Vec<String>, BTreeMap<String, ()>) {
        let mut seen = HashSet::new();
        let mut funcs = Vec::new();
        let mut globals = Vec::new();
        let mut external = BTreeMap::new();
        let mut todo: Vec<String> = roots.iter().rev().map(|s| s.to_string()).collect();
        while let Some(n) = todo.pop() {
            let n = self.aliased(&n).to_string();
            if !seen.insert(n.clone()) {
                continue;
            }
            let mut refs = Vec::new();
            if let Some(f) = self.m.funcs.get(&n) {
                funcs.push(n.clone());
                for b in &f.blocks {
                    for i in &b.instrs {
                        instr_refs(&i.op, &mut refs);
                    }
                }
            } else if let Some(g) = self.m.globals.get(&n) {
                globals.push(n.clone());
                if let Some(Ok(c)) = &g.init {
                    const_refs(c, &mut refs);
                }
            } else if !n.starts_with("llvm.") && !n.starts_with("detrytus.") {
                external.insert(n.clone(), ());
            }
            for r in refs.into_iter().rev() {
                if !seen.contains(&r) {
                    todo.push(r);
                }
            }
        }
        (funcs, globals, external)
    }
}

/// The indices of the blocks each block of `f` can go to, from the
/// terminator; a label that names no block is dropped.
fn successors(f: &Function) -> Vec<Vec<usize>> {
    let index: HashMap<&str, usize> =
        f.blocks.iter().enumerate().map(|(k, b)| (b.label.as_str(), k)).collect();
    f.blocks
        .iter()
        .map(|b| {
            word::steps::tick();
            let labels: Vec<&String> = match b.instrs.last().map(|i| &i.op) {
                Some(Op::Jump(l)) => vec![l],
                Some(Op::Br { t, f, .. }) => vec![t, f],
                Some(Op::Switch { default, cases, .. }) => {
                    std::iter::once(default).chain(cases.iter().map(|(_, l)| l)).collect()
                }
                _ => Vec::new(),
            };
            labels.into_iter().filter_map(|l| index.get(l.as_str()).copied()).collect()
        })
        .collect()
}

/// The blocks of `f` that its entry reaches, in reverse postorder: every
/// block after those that dominate it.
fn reverse_postorder(f: &Function) -> Vec<usize> {
    let all = successors(f);
    let succs = |k: usize| {
        word::steps::add(1 + all[k].len());
        all[k].clone()
    };
    let mut seen = vec![false; f.blocks.len()];
    let mut post = Vec::new();
    // Depth first without recursion: (block, successors still to visit).
    let mut stack: Vec<(usize, Vec<usize>)> = Vec::new();
    if !f.blocks.is_empty() {
        seen[0] = true;
        let mut s = succs(0);
        s.reverse();
        stack.push((0, s));
    }
    while let Some((k, rest)) = stack.last_mut() {
        word::steps::tick();
        if let Some(n) = rest.pop() {
            if !seen[n] {
                seen[n] = true;
                let mut s = succs(n);
                s.reverse();
                stack.push((n, s));
            }
        } else {
            post.push(*k);
            stack.pop();
        }
    }
    post.reverse();
    post
}
