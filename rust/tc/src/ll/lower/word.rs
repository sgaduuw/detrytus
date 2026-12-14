//! Which `i64` values of a function provably fit a word (#112), so the
//! lowering can hold them as one register instead of two limbs.
//!
//! A value is marked only when it is within ±(3^27 - 1)/2 on every path.
//! The sources are a word builtin's result, a `sext` or `zext` from 32
//! bits or fewer, an in-range constant, and a guarded `add` (#119): an
//! add of a constant that a dominating unsigned compare against a
//! constant bounds. A `phi`, `select` or `freeze` is marked when all its
//! inputs are. Other arithmetic, loads, call results and parameters are
//! never sources: they can hold any 64 bits, and an unmarked value only
//! costs the old limb code.

use super::*;

/// The largest value a word holds, (3^27 - 1) / 2.
pub(super) const WORD_MAX: i128 = 3_812_798_742_493;

/// The builtins whose `i64` result is a word. `lw32`, `wcmp` and the
/// float compares and `fclass` return an `i32`, and `sw` nothing, so
/// they are not here.
fn word_builtin(name: &str) -> bool {
    matches!(
        name,
        "detrytus.lw"
            | "detrytus.csrr"
            | "detrytus.tex"
            | "detrytus.tins"
            | "detrytus.wadd"
            | "detrytus.wsub"
            | "detrytus.wmul"
            | "detrytus.wmulh"
            | "detrytus.wdiv"
            | "detrytus.wrem"
            | "detrytus.wmin"
            | "detrytus.wmax"
            | "detrytus.tmin"
            | "detrytus.tmax"
            | "detrytus.wsh"
            | "detrytus.fadd"
            | "detrytus.fsub"
            | "detrytus.fmul"
            | "detrytus.fdiv"
            | "detrytus.fsqrt"
            | "detrytus.fma"
            | "detrytus.fmin"
            | "detrytus.fmax"
            | "detrytus.fcvt.f.i"
            | "detrytus.fcvt.i.f"
            | "detrytus.fcvt.i.f.rtz"
    )
}

/// `v` as the signed 64-bit value it names: a constant is read as its
/// bit pattern, so `-5` and `2^64 - 5` agree.
fn as_i64(v: i128) -> i128 {
    let s = v.rem_euclid(1 << 64);
    if s >= 1 << 63 { s - (1 << 64) } else { s }
}

/// Whether the `i64` constant `v` is within 0 to 2^32 - 1.
pub(super) fn const_in_unsigned(v: i128) -> bool {
    (0..=M32).contains(&as_i64(v))
}

/// Whether the `i64` constant `v` is within the word range.
pub(super) fn const_in_word(v: i128) -> bool {
    (-WORD_MAX..=WORD_MAX).contains(&as_i64(v))
}

/// A count of the steps the passes of this module and of abi.rs take
/// (a node taken off a worklist, an edge, an instruction, a block or an
/// item looked at), so a test can hold the work of a pass to its size,
/// a number that does not depend on the host the way a time does
/// (#181). Per thread, as tests run in parallel. Outside a test `tick`
/// and `add` are empty and inline away.
pub(super) mod steps {
    #[cfg(test)]
    use std::cell::Cell;
    #[cfg(test)]
    thread_local!(static COUNT: Cell<usize> = const { Cell::new(0) });

    /// One step.
    #[inline(always)]
    pub(in crate::ll::lower) fn tick() {
        add(1);
    }

    /// `n` steps, for a loop whose items are all looked at.
    #[inline(always)]
    pub(in crate::ll::lower) fn add(_n: usize) {
        #[cfg(test)]
        COUNT.with(|c| c.set(c.get() + _n));
    }

    /// The steps taken on this thread since the last call.
    #[cfg(test)]
    pub(in crate::ll::lower) fn take() -> usize {
        COUNT.with(|c| c.replace(0))
    }
}

/// The names of the `i64` values of `func` that fit a word.
#[cfg(test)]
pub(super) fn in_word(func: &Function) -> HashSet<String> {
    in_word_given(func, &guarded_adds(func, WORD_MAX), HashSet::new(), &WordAbi::default())
}

/// What makes the `i64` result of an instruction a source of marks
/// (the rule of `in_word_given` and `unsigned_given`, which the module
/// pass of abi.rs reads off too, so that it is made in one place).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Source<'a> {
    /// Not by itself.
    No,
    /// Always.
    Yes,
    /// When the return of this function is: a call of a local function.
    Ret(&'a str),
}

/// The `Source` of `op` for `in_word`: a word builtin, a `sext` or
/// `zext` from 32 bits or fewer, or a call whose return is a word.
pub(super) fn word_source(op: &Op) -> Source<'_> {
    match op {
        Op::Call { ret, callee: Val::Const(Const::Global(n)), .. } if *ret == Ty::Int(64) => {
            if word_builtin(n) {
                Source::Yes
            } else {
                Source::Ret(n)
            }
        }
        Op::Cast { op, from: Ty::Int(w), to, .. }
            if *to == Ty::Int(64) && *w <= 32 && (op == "sext" || op == "zext") =>
        {
            Source::Yes
        }
        _ => Source::No,
    }
}

/// The `Source` of `op` for `unsigned`: a `zext` from 32 bits or fewer,
/// or a call whose return is unsigned.
pub(super) fn unsigned_source(op: &Op) -> Source<'_> {
    match op {
        Op::Call { ret, callee: Val::Const(Const::Global(n)), .. } if *ret == Ty::Int(64) => {
            Source::Ret(n)
        }
        Op::Cast { op, from: Ty::Int(w), to, .. }
            if *to == Ty::Int(64) && *w <= 32 && op == "zext" =>
        {
            Source::Yes
        }
        _ => Source::No,
    }
}

/// The inputs of an `i64` `phi`, `select` or `freeze`, which `closure`
/// marks when all of them are.
pub(super) fn join_inputs(op: &Op) -> Option<Vec<&Val>> {
    let i64t = Ty::Int(64);
    match op {
        Op::Phi { ty, incoming } if *ty == i64t => Some(incoming.iter().map(|(v, _)| v).collect()),
        Op::Select { ty, a, b, .. } if *ty == i64t => Some(vec![a, b]),
        Op::Freeze { ty, v } if *ty == i64t => Some(vec![v]),
        _ => None,
    }
}

/// The operands of an `i64` `sdiv` or `srem` (#120), whose result is a
/// word when both are: the quotient and the remainder are no larger in
/// magnitude than the dividend (and a zero divisor traps, isa.md 7.1),
/// so it is a join for `in_word` and, unlike `join_inputs`, not for
/// `unsigned`: a remainder can be negative.
pub(super) fn division_inputs(op: &Op) -> Option<Vec<&Val>> {
    match op {
        Op::Bin { op, ty, a, b, .. } if *ty == Ty::Int(64) && (op == "sdiv" || op == "srem") => {
            Some(vec![a, b])
        }
        _ => None,
    }
}

/// `in_word`, given what the module pass assumes (`abi`): `params`, the
/// names of `func`'s parameters taken to be words, are sources, and so
/// is a call of a local function whose return is. `guarded` is
/// `guarded_adds(func, WORD_MAX)`, which no assumption changes, so the
/// pass makes it once.
pub(super) fn in_word_given(
    func: &Function,
    guarded: &HashSet<String>,
    params: HashSet<String>,
    abi: &WordAbi,
) -> HashSet<String> {
    closure(
        func,
        |op| match word_source(op) {
            Source::Yes => true,
            Source::Ret(n) => abi.ret(n).is_word(),
            Source::No => false,
        },
        |op| join_inputs(op).or_else(|| division_inputs(op)),
        const_in_word,
        guarded,
        params,
    )
}

/// The names of the `i64` values of `func` that hold 0 to 2^32 - 1: a
/// subset of `in_word`'s. Such a word is its own low limb and its high
/// limb is zero, as a `zext` was held before words, so it is never
/// split.
#[cfg(test)]
pub(super) fn unsigned(func: &Function) -> HashSet<String> {
    unsigned_given(func, &guarded_adds(func, M32), HashSet::new(), &WordAbi::default())
}

/// `unsigned`, given the module pass's assumptions as `in_word_given`
/// takes them: `params` are the ones taken to hold 0 to 2^32 - 1, and
/// `guarded` is `guarded_adds(func, M32)`.
pub(super) fn unsigned_given(
    func: &Function,
    guarded: &HashSet<String>,
    params: HashSet<String>,
    abi: &WordAbi,
) -> HashSet<String> {
    closure(
        func,
        |op| match unsigned_source(op) {
            Source::Yes => true,
            Source::Ret(n) => abi.ret(n).is_unsigned(),
            Source::No => false,
        },
        join_inputs,
        const_in_unsigned,
        guarded,
        params,
    )
}

/// The names of the `i64` `add`s of `func` that a branch bounds to
/// 0 to `max` (#119): `%s = add i64 %x, K` where `%x` is tested against
/// a constant N by an unsigned compare, and the add sits where only the
/// in-range edge leads.
///
/// All of these hold:
/// 1. A block B ends in `br (icmp P %x, N), T, F`, the compare in B, N a
///    constant from 0 to the top of the word range.
/// 2. The in-range edge B to S, S being T or F as the predicate says, is
///    S's only way in (S is not B, not the entry, and has B as its one
///    predecessor), and S dominates the add's block.
/// 3. `ult N` on T or `uge N` on F bound `%x` to 0..N-1; `ule N` on T or
///    `ugt N` on F to 0..N. `%x` on the right mirrors the predicate.
/// 4. K is not negative and the top of that range plus K is at most
///    `max`.
///
/// This is read off the branch, not worked out by induction, so it holds
/// whether or not `%x` is itself a word: the guard alone bounds the
/// value at the add. Only adds in blocks the entry reaches are marked;
/// a dead block is never lowered.
pub(super) fn guarded_adds(func: &Function, max: i128) -> HashSet<String> {
    let i64t = Ty::Int(64);
    // The adds of a name and a constant, with their block.
    let mut adds: Vec<(&str, &str, i128, usize)> = Vec::new();
    for (k, b) in func.blocks.iter().enumerate() {
        steps::add(1 + b.instrs.len());
        for ins in &b.instrs {
            if let (Some(res), Op::Bin { op, ty, a, b, .. }) = (ins.res.as_deref(), &ins.op) {
                if op != "add" || *ty != i64t {
                    continue;
                }
                match (a, b) {
                    (Val::Local(x), Val::Const(Const::Int(c)))
                    | (Val::Const(Const::Int(c)), Val::Local(x)) => {
                        adds.push((res, x, as_i64(*c), k));
                    }
                    _ => {}
                }
            }
        }
    }
    let mut out = HashSet::new();
    if adds.is_empty() {
        return out;
    }
    let succs = successors(func);
    let mut preds = vec![0usize; func.blocks.len()];
    let mut only_pred = vec![usize::MAX; func.blocks.len()];
    for (k, ss) in succs.iter().enumerate() {
        steps::add(1 + ss.len());
        for &s in ss {
            preds[s] += 1;
            only_pred[s] = k;
        }
    }
    // The guard each block's entry carries: its one predecessor ends in
    // a branch on a compare of a name with a constant, and this block is
    // the in-range side. At most one per block, for one name, with the
    // top of the range the name holds there.
    let mut guard_at: Vec<Option<(&str, i128)>> = vec![None; func.blocks.len()];
    let index: HashMap<&str, usize> =
        func.blocks.iter().enumerate().map(|(k, b)| (b.label.as_str(), k)).collect();
    for (k, b) in func.blocks.iter().enumerate() {
        steps::add(1 + b.instrs.len());
        let Some(Op::Br { c: Val::Local(c), t, f }) = b.instrs.last().map(|i| &i.op) else {
            continue;
        };
        let Some((pred, x, n)) = b.instrs.iter().find_map(|i| match (&i.res, &i.op) {
            (Some(r), Op::Icmp { pred, ty, a, b }) if r == c && *ty == i64t => match (a, b) {
                (Val::Local(x), Val::Const(Const::Int(n))) => Some((pred.as_str(), x, *n)),
                (Val::Const(Const::Int(n)), Val::Local(x)) => Some((mirror(pred), x, *n)),
                _ => None,
            },
            _ => None,
        }) else {
            continue;
        };
        let n = as_i64(n);
        if !(0..=WORD_MAX).contains(&n) || t == f {
            continue;
        }
        // The edge that stays in range, and the top of the range there.
        let (edge, top) = match pred {
            "ult" => (t, n - 1),
            "uge" => (f, n - 1),
            "ule" => (t, n),
            "ugt" => (f, n),
            _ => continue,
        };
        let Some(&s) = index.get(edge.as_str()) else { continue };
        if top >= 0 && s != k && s != 0 && preds[s] == 1 && only_pred[s] == k {
            guard_at[s] = Some((x, top));
        }
    }
    // One preorder walk of the dominator tree. A block's guard holds in
    // it and in every block it dominates, which is its subtree, so the
    // guards in force at a block are the ones entered on the way down:
    // keep the tightest top per name, and restore it on the way out.
    // Linear in blocks, instructions and guards (#119).
    let order = reverse_postorder(func);
    let idom = dominators(func.blocks.len(), &succs, &order);
    let mut children = vec![Vec::new(); func.blocks.len()];
    for &k in order.iter().skip(1) {
        steps::tick();
        if let Some(d) = idom[k] {
            children[d].push(k);
        }
    }
    let mut adds_in: Vec<Vec<(&str, &str, i128)>> = vec![Vec::new(); func.blocks.len()];
    for (res, x, c, k) in adds {
        steps::tick();
        adds_in[k].push((res, x, c));
    }
    let mut in_force: HashMap<&str, i128> = HashMap::new();
    // Per block on the path: the next child to visit, and the name its
    // guard bounded with the top it held before.
    type Saved<'a> = Option<(&'a str, Option<i128>)>;
    let mut walk: Vec<(usize, usize, Saved)> = Vec::new();
    let mut entering = Some(0);
    loop {
        if let Some(k) = entering.take() {
            steps::tick();
            let saved = guard_at[k].map(|(x, top)| {
                let old = in_force.get(x).copied();
                in_force.insert(x, old.map_or(top, |o| o.min(top)));
                (x, old)
            });
            for &(res, x, c) in &adds_in[k] {
                steps::tick();
                if c >= 0 && in_force.get(x).is_some_and(|&top| top + c <= max) {
                    out.insert(res.to_string());
                }
            }
            walk.push((k, 0, saved));
        }
        steps::tick();
        let Some(top) = walk.last_mut() else { break };
        if let Some(&child) = children[top.0].get(top.1) {
            top.1 += 1;
            entering = Some(child);
        } else if let Some((_, _, Some((x, old)))) = walk.pop() {
            match old {
                Some(o) => in_force.insert(x, o),
                None => in_force.remove(x),
            };
        }
    }
    out
}

/// The predicate of `icmp P a, b` as `icmp P' b, a`.
fn mirror(pred: &str) -> &str {
    match pred {
        "ult" => "ugt",
        "ugt" => "ult",
        "ule" => "uge",
        "uge" => "ule",
        other => other,
    }
}

/// The immediate dominator of each block, from the entry (block 0),
/// by the iterative method of Cooper, Harvey and Kennedy over `rpo`, the
/// blocks the entry reaches in reverse postorder. The entry is its own;
/// a block the entry does not reach has none.
fn dominators(n: usize, succs: &[Vec<usize>], rpo: &[usize]) -> Vec<Option<usize>> {
    let mut idom = vec![None; n];
    if n == 0 {
        return idom;
    }
    let mut order = vec![usize::MAX; n];
    for (i, &k) in rpo.iter().enumerate() {
        steps::tick();
        order[k] = i;
    }
    let mut preds = vec![Vec::new(); n];
    for &k in rpo {
        steps::add(1 + succs[k].len());
        for &s in &succs[k] {
            preds[s].push(k);
        }
    }
    idom[0] = Some(0);
    let mut changed = true;
    while changed {
        changed = false;
        for &k in rpo.iter().skip(1) {
            steps::tick();
            let mut new: Option<usize> = None;
            for &p in &preds[k] {
                steps::tick();
                if idom[p].is_none() {
                    continue;
                }
                new = Some(match new {
                    None => p,
                    Some(mut a) => {
                        let mut b = p;
                        while a != b {
                            while order[a] > order[b] {
                                steps::tick();
                                a = idom[a].unwrap();
                            }
                            while order[b] > order[a] {
                                steps::tick();
                                b = idom[b].unwrap();
                            }
                        }
                        a
                    }
                });
            }
            if new != idom[k] {
                idom[k] = new;
                changed = true;
            }
        }
    }
    idom
}

/// The `i64` values made by an instruction `source` accepts, or named in
/// `guarded` or `seeds` (parameters the module pass assumes), closed
/// under `phi`, `select` and `freeze` with constants `fits` accepts.
///
/// An optimistic fixed point: every `i64` phi, select and freeze starts
/// marked and is unmarked while some input is not. Starting high is
/// what lets a loop phi fed by a builtin stay marked; a cycle through
/// an unmarked value (a counter's `add`) still collapses, because the
/// `add` is never marked and drags its phi out.
///
/// A worklist of the joins known bad does the unmarking, so each join
/// is looked at again only when one of its inputs goes: linear in the
/// joins and their inputs, where a pass over all of them for each
/// round of removals was quadratic on a chain (#127).
fn closure(
    func: &Function,
    source: impl Fn(&Op) -> bool,
    join: impl for<'a> Fn(&'a Op) -> Option<Vec<&'a Val>>,
    fits: impl Fn(i128) -> bool,
    guarded: &HashSet<String>,
    seeds: HashSet<String>,
) -> HashSet<String> {
    let mut set = seeds;
    // The phis, selects and freezes, with their inputs, to re-check.
    let mut joins: Vec<(&str, Vec<&Val>)> = Vec::new();
    for ins in func.blocks.iter().flat_map(|b| &b.instrs) {
        steps::tick();
        let Some(res) = ins.res.as_deref() else { continue };
        if source(&ins.op) || guarded.contains(res) {
            set.insert(res.to_string());
        } else if let Some(inputs) = join(&ins.op) {
            set.insert(res.to_string());
            joins.push((res, inputs));
        }
    }
    // Constants are not instructions: a join's input is a name or a
    // constant, judged here.
    let fits = |set: &HashSet<String>, v: &Val| match v {
        Val::Local(n) => set.contains(n),
        Val::Const(Const::Int(k)) => fits(*k),
        Val::Const(_) => false,
    };
    // Which joins read a name, to re-check only those when it goes.
    let mut users: HashMap<&str, Vec<&str>> = HashMap::new();
    for (res, ins) in &joins {
        steps::add(1 + ins.len());
        for v in ins {
            if let Val::Local(n) = v {
                users.entry(n).or_default().push(res);
            }
        }
    }
    // The joins bad at the start; each removal makes its users bad.
    // A join is removed once, so the work is O(joins + inputs).
    let mut bad: Vec<&str> = joins
        .iter()
        .filter(|(_, ins)| {
            steps::add(1 + ins.len());
            !ins.iter().all(|v| fits(&set, v))
        })
        .map(|(res, _)| *res)
        .collect();
    while let Some(r) = bad.pop() {
        steps::tick();
        if set.remove(r) {
            let us = users.get(r).into_iter().flatten().inspect(|_| steps::tick());
            bad.extend(us.filter(|u| set.contains(**u)));
        }
    }
    set
}

/// Whether an `icmp pred ty a, b` is done as one compare of two words:
/// both operands are words (in `words`, or constants in the range).
///
/// A word's own order (`cmp`, `blt` and the rest) is the signed order
/// of the `i64` it holds, which is what `eq`, `ne` and the signed
/// predicates ask. The unsigned order of an `i64` puts every negative
/// value above every other, so the unsigned predicates take this path
/// only when both operands are known not negative (in `unsigned`, or a
/// constant from 0 to the top of the range), where the two orders
/// agree; otherwise they compare limbs. Deriving the unsigned order on
/// words would cost a sign test on each side, which `usize` and `u64`
/// values, mostly `zext`s, do not need.
pub(super) fn word_compare(
    pred: &str,
    ty: &Ty,
    a: &Val,
    b: &Val,
    words: &HashSet<String>,
    unsigned: &HashSet<String>,
) -> bool {
    let signed_order = matches!(pred, "eq" | "ne" | "slt" | "sgt" | "sle" | "sge");
    let fits = |v: &Val| match v {
        Val::Local(n) if signed_order => words.contains(n),
        Val::Local(n) => unsigned.contains(n),
        Val::Const(Const::Int(k)) if signed_order => const_in_word(*k),
        Val::Const(Const::Int(k)) => (0..=WORD_MAX).contains(&as_i64(*k)),
        Val::Const(_) => false,
    };
    *ty == Ty::Int(64) && fits(a) && fits(b)
}

/// Whether the builtin `name` takes each of its `i64` arguments as a
/// word, reduced to the 27 trits a word holds: the lowering reads one
/// through `word_of`, which joins limbs to their value modulo 3^27. The
/// i32 count of `wsh`, a pointer and a constant are not `i64` arguments.
/// Keep this in step with `Lower::builtin` in lower.rs: a name belongs
/// here only while that reads every one of its `i64` arguments through
/// `word_of`.
fn wraps_i64_args(name: &str) -> bool {
    matches!(
        name,
        "detrytus.sw"
            | "detrytus.csrw"
            | "detrytus.tex"
            | "detrytus.tins"
            | "detrytus.fence.vm"
            | "detrytus.wadd"
            | "detrytus.wsub"
            | "detrytus.wmul"
            | "detrytus.wmulh"
            | "detrytus.wdiv"
            | "detrytus.wrem"
            | "detrytus.wmin"
            | "detrytus.wmax"
            | "detrytus.tmin"
            | "detrytus.tmax"
            | "detrytus.wcmp"
            | "detrytus.wsh"
            | "detrytus.fadd"
            | "detrytus.fsub"
            | "detrytus.fmul"
            | "detrytus.fdiv"
            | "detrytus.fsqrt"
            | "detrytus.fma"
            | "detrytus.fmin"
            | "detrytus.fmax"
            | "detrytus.fcvt.f.i"
            | "detrytus.fcvt.i.f"
            | "detrytus.fcvt.i.f.rtz"
            | "detrytus.fcmp"
            | "detrytus.feq"
            | "detrytus.flt"
            | "detrytus.fle"
            | "detrytus.fclass"
    )
}

/// Whether `v` is a word: a name in `words` or a constant that fits.
fn is_word_val(v: &Val, words: &HashSet<String>) -> bool {
    match v {
        Val::Local(n) => words.contains(n),
        Val::Const(Const::Int(k)) => const_in_word(*k),
        Val::Const(_) => false,
    }
}

/// The names of the `i64` `add`, `sub` and `mul`s of `func` whose
/// result only ever reaches a word (#120), so each is one word
/// instruction on the words of its operands, with no limbs made.
///
/// A word is an `i64` kept modulo 3^27, and the join of limbs (`join_word`)
/// and the word `add`, `sub` and `mul` all wrap there. Arithmetic modulo
/// 3^27 commutes with add, sub and mul on the integers, so a word op on
/// the wrapped operands gives the wrap of the exact result. That is the
/// `i64` the limbs hold as long as the exact result is not itself wrapped
/// at 2^64: an `nsw` op says so, and so does an `add` or `sub` of two
/// words, whose sum is under 2^43. A `mul` of words may pass 2^64, so it
/// needs `nsw`, like any op with an operand that is no word.
///
/// A value is marked when every use of it is one of
/// 1. an `i64` argument of a builtin that wraps it (`wraps_i64_args`),
/// 2. an operand of another such op that is itself marked.
///
/// Any other use (a store of the `i64`, a compare, a call argument, a
/// return, a phi, a trunc, a shift) needs the exact value, which the
/// wrapped word does not hold. Greatest fixed point: every op that could
/// be one starts marked, and one with a use of the other kind, or whose
/// own mark goes, takes its operands' with it. A value `words` holds
/// already is not here, and a marked value is not a word for anything
/// else: it must not seed `in_word`.
pub(super) fn wrap_only(func: &Function, words: &HashSet<String>) -> HashSet<String> {
    let i64t = Ty::Int(64);
    // The ops that could be word ops, with their operands to unmark.
    let mut ops: HashMap<&str, Vec<&str>> = HashMap::new();
    for ins in func.blocks.iter().flat_map(|b| &b.instrs) {
        let (Some(res), Op::Bin { op, flags, ty, a, b }) = (ins.res.as_deref(), &ins.op) else {
            continue;
        };
        let word_operands = is_word_val(a, words) && is_word_val(b, words);
        let fits = flags.iter().any(|f| f == "nsw") || (op != "mul" && word_operands);
        let shape = *ty == i64t && matches!(op.as_str(), "add" | "sub" | "mul");
        if shape && fits && !words.contains(res) {
            ops.insert(res, instr_uses(&ins.op));
        }
    }
    // The ops with a use that is neither of the two kinds.
    let mut bad: Vec<&str> = Vec::new();
    for ins in func.blocks.iter().flat_map(|b| &b.instrs) {
        match &ins.op {
            Op::Call { callee: Val::Const(Const::Global(n)), args, .. } if wraps_i64_args(n) => {
                for (t, v) in args {
                    if let Val::Local(u) = v
                        && *t != i64t
                    {
                        bad.push(u);
                    }
                }
            }
            Op::Bin { .. } if ins.res.as_deref().is_some_and(|r| ops.contains_key(r)) => {}
            op => bad.extend(instr_uses(op)),
        }
    }
    let mut set: HashSet<&str> = ops.keys().copied().collect();
    while let Some(r) = bad.pop() {
        if set.remove(r) {
            bad.extend(ops[r].iter().filter(|u| set.contains(**u)));
        }
    }
    set.into_iter().map(String::from).collect()
}

/// The values of `words` that some use needs as limbs, so they are
/// split once, where they are defined (a phi at the start of its
/// block), which dominates every use. A use that takes the word as it
/// is does not count: an argument of a `detrytus.` builtin (each takes
/// its `i64` arguments as words), an input of a phi, select or freeze
/// that is itself in `words`, an operand of an `add` that is (#119) or an
/// op in `wrap` (#120), and
/// an operand of a compare done on words (`word_compare`). Every other
/// use counts, so a use not thought of here costs a split, never a wrong
/// value.
pub(super) fn needs_limbs(
    func: &Function,
    words: &HashSet<String>,
    unsigned: &HashSet<String>,
    wrap: &HashSet<String>,
) -> HashSet<String> {
    let mut out = HashSet::new();
    for ins in func.blocks.iter().flat_map(|b| &b.instrs) {
        let as_word = match &ins.op {
            Op::Call { callee: Val::Const(Const::Global(n)), .. } => n.starts_with("detrytus."),
            Op::Phi { .. } | Op::Select { .. } | Op::Freeze { .. } => {
                ins.res.as_ref().is_some_and(|r| words.contains(r))
            }
            // A guarded add held as a word adds the words of its operands.
            // An op that only reaches a word takes the words of its
            // operands too (`wrap_only`, #120), and so does a signed
            // division held as a word.
            Op::Bin { op, ty, .. } => ins.res.as_ref().is_some_and(|r| {
                wrap.contains(r)
                    || (*ty == Ty::Int(64)
                        && matches!(op.as_str(), "add" | "sdiv" | "srem")
                        && words.contains(r))
            }),
            Op::Icmp { pred, ty, a, b } => word_compare(pred, ty, a, b, words, unsigned),
            _ => false,
        };
        if as_word {
            continue;
        }
        for u in instr_uses(&ins.op) {
            if words.contains(u) {
                out.insert(u.to_string());
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The wrap-only values of `@f` (#120), from a body written as IR.
    fn wrapped(body: &str) -> HashSet<String> {
        let src = format!("define i64 @f(i64 %p, ptr %q, i1 %k) {{\nstart:\n{body}}}\n");
        let mut m = Module::default();
        crate::ll::ir::parse(&src, "t.ll", 0, &mut m).unwrap();
        let f = &m.funcs["f"];
        wrap_only(f, &in_word(f))
    }

    fn wrap_yes(body: &str, names: &[&str]) {
        let got = wrapped(body);
        for n in names {
            assert!(got.contains(*n), "{n} should be wrap-only: {got:?}\n{body}");
        }
    }

    fn wrap_no(body: &str, names: &[&str]) {
        let got = wrapped(body);
        for n in names {
            assert!(!got.contains(*n), "{n} must not be wrap-only: {got:?}\n{body}");
        }
    }

    const SW: &str = "  call void @detrytus.sw(ptr %q, i64 %s)\n";

    #[test]
    fn a_word_plus_a_constant_that_is_only_stored_is_wrap_only() {
        let body = format!("{LW}  %s = add i64 %a, 1\n{SW}  ret i64 0\n");
        wrap_yes(&body, &["s"]);
        let body = format!("{LW}  %s = sub i64 %a, 1\n{SW}  ret i64 0\n");
        wrap_yes(&body, &["s"]);
    }

    #[test]
    fn a_sum_that_is_also_compared_returned_or_stored_as_i64_is_not() {
        for other in [
            "  %c = icmp eq i64 %s, 0\n  ret i64 0\n",
            "  ret i64 %s\n",
            "  store i64 %s, ptr %q, align 8\n  ret i64 0\n",
            "  %t = trunc i64 %s to i32\n  ret i64 0\n",
            "  %t = shl i64 %s, 1\n  ret i64 0\n",
            "  %t = call i64 @other(i64 %s)\n  ret i64 0\n",
        ] {
            let body = format!("{LW}  %s = add i64 %a, 1\n{SW}{other}");
            wrap_no(&body, &["s"]);
        }
    }

    #[test]
    fn a_sum_that_is_already_a_word_is_not_a_wrap_only_value() {
        // A guarded add is a word, held as one by in_word.
        let body = "  %c = icmp ult i64 %p, 100\n  br i1 %c, label %in, label %out\n\
                    in:\n  %s = add i64 %p, 1\n  call void @detrytus.sw(ptr %q, i64 %s)\n  \
                    ret i64 0\nout:\n  ret i64 0\n";
        wrap_no(body, &["s"]);
    }

    #[test]
    fn a_chain_of_nsw_mul_and_add_into_sw_is_wrap_only_throughout() {
        // The shape of out_trytes: (t2 * 19683 + t1) * 19683 + t0.
        let body = "  %m = mul nsw i64 %p, 19683\n  %a1 = add nsw i64 %m, 5\n  \
                    %m2 = mul nsw i64 %a1, 19683\n  %s = add nsw i64 %m2, 7\n  \
                    call void @detrytus.sw(ptr %q, i64 %s)\n  ret i64 0\n";
        wrap_yes(body, &["m", "a1", "m2", "s"]);
    }

    #[test]
    fn a_link_with_another_use_leaves_the_chain_but_not_its_users() {
        // %a1 is also returned: it leaves, and so does %m, which only
        // feeds it. %s still reaches sw, and takes %a1 as the i64 it is.
        let body = "  %m = mul nsw i64 %p, 19683\n  %a1 = add nsw i64 %m, 5\n  \
                    %s = add nsw i64 %a1, 7\n  call void @detrytus.sw(ptr %q, i64 %s)\n  \
                    ret i64 %a1\n";
        wrap_yes(body, &["s"]);
        wrap_no(body, &["a1", "m"]);
    }

    #[test]
    fn a_mul_of_words_without_nsw_is_not_a_word_op() {
        let b = "  %b = call i64 @detrytus.lw(ptr %q)\n";
        let body = format!("{LW}{b}  %s = mul i64 %a, %b\n{SW}  ret i64 0\n");
        wrap_no(&body, &["s"]);
        let body = format!("{LW}{b}  %s = mul nsw i64 %a, %b\n{SW}  ret i64 0\n");
        wrap_yes(&body, &["s"]);
    }

    #[test]
    fn an_add_without_nsw_of_a_value_that_is_not_a_word_is_not() {
        // %p may be any i64: the exact sum may wrap at 2^64, and then
        // the wrapped i64 is not the sum modulo 3^27.
        let body = "  %s = add i64 %p, 1\n  call void @detrytus.sw(ptr %q, i64 %s)\n  ret i64 0\n";
        wrap_no(body, &["s"]);
        let body =
            "  %s = add nsw i64 %p, 1\n  call void @detrytus.sw(ptr %q, i64 %s)\n  ret i64 0\n";
        wrap_yes(body, &["s"]);
        // Nor is the add of a wrap-only value, which is no word.
        let body = format!("{LW}  %m = mul nsw i64 %a, 3\n  %s = add i64 %m, 1\n{SW}  ret i64 0\n");
        wrap_no(&body, &["s", "m"]);
    }

    #[test]
    fn a_sum_feeding_a_phi_select_or_freeze_is_not() {
        let body = format!(
            "{LW}  %s = add i64 %a, 1\n{SW}  br label %j\nj:\n  %f = phi i64 [ %s, %start ]\n  ret i64 0\n"
        );
        wrap_no(&body, &["s"]);
        let sel = "  %t = select i1 %k, i64 %s, i64 3\n";
        wrap_no(&format!("{LW}  %s = add i64 %a, 1\n{SW}{sel}  ret i64 0\n"), &["s"]);
        let fr = "  %t = freeze i64 %s\n";
        wrap_no(&format!("{LW}  %s = add i64 %a, 1\n{SW}{fr}  ret i64 0\n"), &["s"]);
    }

    #[test]
    fn every_builtin_that_wraps_its_i64_is_a_wrapping_use() {
        for call in [
            "call i64 @detrytus.wadd(i64 %s, i64 1)",
            "call i64 @detrytus.wmul(i64 2, i64 %s)",
            "call i64 @detrytus.wmin(i64 %s, i64 %s)",
            "call i32 @detrytus.wcmp(i64 %s, i64 1)",
            "call i64 @detrytus.wsh(i64 %s, i32 1)",
            "call i64 @detrytus.tex(i64 %s, i32 1, i32 2)",
            "call i64 @detrytus.tins(i64 %s, i64 %s, i32 1, i32 2)",
            "call void @detrytus.csrw(i32 3, i64 %s)",
            "call void @detrytus.fence.vm(ptr %q, i64 %s)",
        ] {
            let body = format!("{LW}  %s = add i64 %a, 1\n  %r = {call}\n  ret i64 0\n");
            wrap_yes(&body, &["s"]);
        }
    }

    #[test]
    fn a_builtin_argument_that_is_not_an_i64_is_not_a_wrapping_use() {
        // A count is an i32: a sum made one by trunc is a use as limbs.
        // A call that is not a builtin takes the i64 whole.
        let body = format!(
            "{LW}  %s = add nsw i64 %a, 1\n  %c = trunc i64 %s to i32\n  \
             %r = call i64 @detrytus.wsh(i64 %a, i32 %c)\n  ret i64 0\n"
        );
        wrap_no(&body, &["s"]);
        let body =
            format!("{LW}  %s = add nsw i64 %a, 1\n  %r = call i64 @other(i64 %s)\n  ret i64 0\n");
        wrap_no(&body, &["s"]);
    }

    #[test]
    fn a_long_chain_of_wrap_only_ops_is_decided() {
        // A chain through one operand, the end stored; the start is also
        // returned, which takes only the start out.
        let mut body = String::from("  %v0 = add nsw i64 %p, 1\n");
        for i in 1..200 {
            body.push_str(&format!("  %v{i} = add nsw i64 %v{}, 1\n", i - 1));
        }
        body.push_str("  call void @detrytus.sw(ptr %q, i64 %v199)\n  ret i64 %v0\n");
        let got = wrapped(&body);
        assert!(!got.contains("v0"), "v0 is returned");
        assert_eq!(got.len(), 199);
    }

    /// The marked names of `@f`, from a function body written as IR.
    fn marked(body: &str) -> HashSet<String> {
        let src = format!("define i64 @f(i64 %p, ptr %q) {{\nstart:\n{body}}}\n");
        let mut m = Module::default();
        crate::ll::ir::parse(&src, "t.ll", 0, &mut m).unwrap();
        in_word(&m.funcs["f"])
    }

    fn yes(body: &str, names: &[&str]) {
        let got = marked(body);
        for n in names {
            assert!(got.contains(*n), "{n} should fit a word: {got:?}\n{body}");
        }
    }

    fn no(body: &str, names: &[&str]) {
        let got = marked(body);
        for n in names {
            assert!(!got.contains(*n), "{n} must not be marked: {got:?}\n{body}");
        }
    }

    const LW: &str = "  %a = call i64 @detrytus.lw(ptr %q)\n";

    #[test]
    fn every_listed_builtin_is_a_source() {
        for b in [
            "lw", "csrr", "tex", "tins", "wadd", "wsub", "wmul", "wmulh", "wdiv", "wrem", "wmin",
            "wmax", "tmin", "tmax", "wsh",
        ] {
            let body = format!("  %a = call i64 @detrytus.{b}(i64 1, i64 2)\n  ret i64 %a\n");
            yes(&body, &["a"]);
        }
    }

    #[test]
    fn a_builtin_that_is_not_a_word_is_not_a_source() {
        // A made-up i64 builtin is unknown, and so is any other call.
        no("  %a = call i64 @detrytus.nope(i64 1)\n  ret i64 %a\n", &["a"]);
        no("  %a = call i64 @helper(i64 1)\n  ret i64 %a\n", &["a"]);
    }

    #[test]
    fn an_unsigned_spelling_is_judged_by_its_i64_value() {
        yes("  %s = select i1 %c, i64 18446744073709551611, i64 5\n  ret i64 %s\n", &["s"]);
        no("  %s = select i1 %c, i64 9223372036854775807, i64 5\n  ret i64 %s\n", &["s"]);
    }

    #[test]
    fn extensions_and_small_constants_fit() {
        let body = "  %a = sext i32 %x to i64\n  %b = zext i16 %y to i64\n  \
                    %c = zext i32 %z to i64\n  ret i64 %a\n";
        yes(body, &["a", "b", "c"]);
    }

    #[test]
    fn a_wide_extension_does_not_fit() {
        // An i33 can hold 2^33, still a word, but only 32 bits or fewer
        // is on the list.
        no("  %a = zext i33 %x to i64\n  %b = sext i48 %y to i64\n  ret i64 %a\n", &["a", "b"]);
    }

    #[test]
    fn constants_fit_up_to_the_word_edge() {
        let body = format!(
            "{LW}  %m = select i1 %c, i64 {WORD_MAX}, i64 5\n  \
             %n = select i1 %c, i64 -{WORD_MAX}, i64 -5\n  \
             %o = select i1 %c, i64 {}, i64 5\n  \
             %p2 = select i1 %c, i64 -{}, i64 5\n  ret i64 %a\n",
            WORD_MAX + 1,
            WORD_MAX + 1
        );
        yes(&body, &["m", "n"]);
        no(&body, &["o", "p2"]);
    }

    #[test]
    fn phi_select_and_freeze_of_marked_values_are_marked() {
        let body = "  %a = call i64 @detrytus.lw(ptr %q)\n  \
                    %b = call i64 @detrytus.csrr(i64 3)\n  br i1 %c, label %l, label %r\n\
                    l:\n  br label %j\nr:\n  br label %j\n\
                    j:\n  %p1 = phi i64 [ %a, %l ], [ %b, %r ]\n  \
                    %s = select i1 %c, i64 %a, i64 7\n  %f = freeze i64 %a\n  ret i64 %p1\n";
        yes(body, &["p1", "s", "f"]);
    }

    #[test]
    fn arithmetic_loads_calls_and_parameters_are_not_marked() {
        let body = "  %a = call i64 @detrytus.lw(ptr %q)\n  %add = add i64 %a, %a\n  \
                    %mul = mul i64 %a, %a\n  %shl = shl i64 %a, 3\n  \
                    %ld = load i64, ptr %q, align 8\n  %cl = call i64 @other(i64 %a)\n  \
                    %t = trunc i64 %a to i32\n  %pi = ptrtoint ptr %q to i64\n  \
                    %bc = bitcast i64 %a to i64\n  ret i64 %p\n";
        no(body, &["add", "mul", "shl", "ld", "cl", "p", "pi", "bc"]);
        yes(body, &["a"]);
    }

    #[test]
    fn a_phi_select_or_freeze_with_one_unmarked_input_is_not_marked() {
        let body = "  %a = call i64 @detrytus.lw(ptr %q)\n  %w = add i64 %a, 1\n  \
                    br i1 %c, label %l, label %r\nl:\n  br label %j\nr:\n  br label %j\n\
                    j:\n  %p1 = phi i64 [ %a, %l ], [ %w, %r ]\n  \
                    %p2 = phi i64 [ %a, %l ], [ %p, %r ]\n  \
                    %s = select i1 %c, i64 %a, i64 %w\n  %f = freeze i64 %w\n  \
                    %k = select i1 %c, i64 %a, i64 4000000000000\n  ret i64 %p1\n";
        no(body, &["p1", "p2", "s", "f", "k"]);
    }

    #[test]
    fn a_loop_phi_fed_by_a_builtin_is_marked() {
        let body = "  %a = call i64 @detrytus.lw(ptr %q)\n  br label %h\n\
                    h:\n  %i = phi i64 [ %a, %start ], [ %n, %h ]\n  \
                    %n = call i64 @detrytus.wadd(i64 %i, i64 1)\n  \
                    %d = icmp eq i64 %n, 0\n  br i1 %d, label %x, label %h\nx:\n  ret i64 %i\n";
        yes(body, &["i", "n"]);
    }

    #[test]
    fn a_loop_counter_stepped_by_add_is_not_marked() {
        let body = "  br label %h\nh:\n  %i = phi i64 [ 0, %start ], [ %n, %h ]\n  \
                    %n = add i64 %i, 1\n  %d = icmp eq i64 %n, 9\n  \
                    br i1 %d, label %x, label %h\nx:\n  ret i64 %i\n";
        no(body, &["i", "n"]);
    }

    #[test]
    fn two_phis_feeding_each_other_with_one_wide_input_are_both_unmarked() {
        // The cycle has an unmarked entry edge: nothing in it may stand.
        let body = "  %w = add i64 %p, 1\n  br label %h\n\
                    h:\n  %i = phi i64 [ %w, %start ], [ %j, %h ]\n  \
                    %j = phi i64 [ 0, %start ], [ %i, %h ]\n  \
                    %d = icmp eq i64 %j, 9\n  br i1 %d, label %x, label %h\nx:\n  ret i64 %i\n";
        no(body, &["i", "j"]);
    }

    #[test]
    fn a_cycle_of_phis_and_constants_alone_is_marked() {
        // Every value that can ever reach the cycle is an in-range
        // constant, so the optimistic start is sound.
        let body = "  br label %h\nh:\n  %i = phi i64 [ 1, %start ], [ %j, %h ]\n  \
                    %j = phi i64 [ 2, %start ], [ %i, %h ]\n  \
                    %d = icmp eq i64 %j, 9\n  br i1 %d, label %x, label %h\nx:\n  ret i64 %i\n";
        yes(body, &["i", "j"]);
    }

    #[test]
    fn unsigned_words_are_zexts_and_small_constants_closed_under_joins() {
        let body = "  %a = zext i32 %x to i64\n  %b = sext i32 %x to i64\n  \
                    %c = zext i8 %y to i64\n  br i1 %k, label %l, label %r\n\
                    l:\n  br label %j\nr:\n  br label %j\n\
                    j:\n  %p1 = phi i64 [ %a, %l ], [ %c, %r ]\n  \
                    %p2 = phi i64 [ %a, %l ], [ %b, %r ]\n  \
                    %s1 = select i1 %k, i64 %a, i64 4294967295\n  \
                    %s2 = select i1 %k, i64 %a, i64 4294967296\n  \
                    %s3 = select i1 %k, i64 %a, i64 -1\n  %f = freeze i64 %p1\n  ret i64 %f\n";
        let src = format!("define i64 @f(i32 %x, i8 %y, i1 %k) {{\nstart:\n{body}}}\n");
        let mut m = Module::default();
        crate::ll::ir::parse(&src, "t.ll", 0, &mut m).unwrap();
        let got = unsigned(&m.funcs["f"]);
        for n in ["a", "c", "p1", "s1", "f"] {
            assert!(got.contains(n), "{n}: {got:?}");
        }
        for n in ["b", "p2", "s2", "s3"] {
            assert!(!got.contains(n), "{n}: {got:?}");
        }
    }

    #[test]
    fn only_uses_that_take_limbs_ask_for_a_split() {
        // %a goes only to a builtin, a word phi and a word select: no
        // split. %b feeds an add, %c a store, %d a call, %e a select
        // that is not a word (its other input is wide), %f an unsigned
        // compare of a value that may be negative. %h only meets
        // compares done on words, signed and with a constant.
        let body = "  %a = call i64 @detrytus.lw(ptr %q)\n  %b = call i64 @detrytus.lw(ptr %q)\n  \
                    %c = call i64 @detrytus.lw(ptr %q)\n  %d = call i64 @detrytus.lw(ptr %q)\n  \
                    %e = call i64 @detrytus.lw(ptr %q)\n  %f = call i64 @detrytus.lw(ptr %q)\n  \
                    %w = call i64 @detrytus.wadd(i64 %a, i64 1)\n  %s = select i1 %k, i64 %a, i64 2\n  \
                    %x = add i64 %b, 1\n  store i64 %c, ptr %q, align 8\n  \
                    %y = call i64 @other(i64 %d)\n  %g = icmp ult i64 %f, 3\n  \
                    %h = call i64 @detrytus.lw(ptr %q)\n  %g2 = icmp slt i64 %h, %a\n  \
                    %g3 = icmp eq i64 %h, -4\n  \
                    br label %j\nj:\n  %p1 = phi i64 [ %a, %start ]\n  \
                    %s2 = select i1 %k, i64 %e, i64 %p\n  ret i64 %p1\n";
        let src = format!("define i64 @f(i64 %p, ptr %q, i1 %k) {{\nstart:\n{body}}}\n");
        let mut m = Module::default();
        crate::ll::ir::parse(&src, "t.ll", 0, &mut m).unwrap();
        let f = &m.funcs["f"];
        let got = needs_limbs(f, &in_word(f), &unsigned(f), &HashSet::new());
        assert!(!got.contains("a") && !got.contains("h"), "{got:?}");
        for n in ["b", "c", "d", "e", "f"] {
            assert!(got.contains(n), "{n}: {got:?}");
        }
    }

    #[test]
    fn a_compare_is_on_words_only_when_both_sides_are() {
        let words: HashSet<String> = ["w", "v", "u"].map(String::from).into();
        let unsigned: HashSet<String> = ["u"].map(String::from).into();
        let i64t = Ty::Int(64);
        let l = |n: &str| Val::Local(n.into());
        let k = |v: i128| Val::Const(Const::Int(v));
        let on = |p: &str, a: &Val, b: &Val| word_compare(p, &i64t, a, b, &words, &unsigned);
        for p in ["eq", "ne", "slt", "sgt", "sle", "sge"] {
            assert!(on(p, &l("w"), &l("v")), "{p}");
            assert!(on(p, &l("w"), &k(-WORD_MAX)), "{p}");
            assert!(!on(p, &l("w"), &k(WORD_MAX + 1)), "{p}");
            assert!(!on(p, &l("w"), &l("x")), "{p}");
            assert!(!on(p, &l("w"), &Val::Const(Const::Undef)), "{p}");
        }
        for p in ["ult", "ugt", "ule", "uge"] {
            // Only values known not negative keep the order.
            assert!(on(p, &l("u"), &l("u")), "{p}");
            assert!(on(p, &l("u"), &k(WORD_MAX)), "{p}");
            assert!(!on(p, &l("u"), &k(-1)), "{p}");
            assert!(!on(p, &l("u"), &l("w")), "{p}");
            assert!(!on(p, &l("w"), &k(0)), "{p}");
        }
        assert!(!word_compare("slt", &Ty::Int(32), &l("w"), &l("v"), &words, &unsigned));
    }

    #[test]
    fn values_of_other_types_are_never_in_the_set() {
        let body = "  %a = call i32 @detrytus.lw32(ptr %q)\n  %w = call i32 @detrytus.wcmp(i64 1, i64 2)\n  \
                    %s = select i1 %c, i32 %a, i32 1\n  %f = freeze i32 %a\n  ret i64 %p\n";
        let got = marked(body);
        assert!(got.is_empty(), "{got:?}");
    }

    /// A counter loop: `%i` runs from 0, `%n = add i64 %i, STEP` after the
    /// guard `icmp PRED i64 %i, N`; `T` and `F` are the blocks it goes to.
    fn counter(pred: &str, n: &str, step: &str, t: &str, f: &str) -> String {
        format!(
            "  br label %h\nh:\n  %i = phi i64 [ 0, %start ], [ %n, %body ]\n  \
             %c = icmp {pred} i64 %i, {n}\n  br i1 %c, label %{t}, label %{f}\n\
             body:\n  %n = add i64 %i, {step}\n  br label %h\nx:\n  ret i64 %i\n"
        )
    }

    /// The marked names of `@f` under both analyses.
    fn marked_both(body: &str) -> (HashSet<String>, HashSet<String>) {
        let src = format!("define i64 @f(i64 %p, ptr %q) {{\nstart:\n{body}}}\n");
        let mut m = Module::default();
        crate::ll::ir::parse(&src, "t.ll", 0, &mut m).unwrap();
        (in_word(&m.funcs["f"]), unsigned(&m.funcs["f"]))
    }

    fn both(body: &str, names: &[&str]) {
        let (w, u) = marked_both(body);
        for n in names {
            assert!(w.contains(*n) && u.contains(*n), "{n} in both: {w:?} {u:?}\n{body}");
        }
    }

    #[test]
    fn a_signed_division_of_words_is_a_word_but_not_unsigned() {
        // Both operands words (#120): the quotient and the remainder
        // are words. A remainder may be negative, so neither is unsigned,
        // not even of two unsigned values.
        let z = "  %x = zext i32 1 to i64\n  %y = zext i32 2 to i64\n";
        let body = format!("{LW}{z}  %d = sdiv i64 %a, %x\n  %r = srem i64 %d, %y\n  ret i64 %r\n");
        let (w, u) = marked_both(&body);
        for n in ["d", "r"] {
            assert!(w.contains(n), "{n} is a word: {w:?}");
            assert!(!u.contains(n), "{n} is not unsigned: {u:?}");
        }
        let body = format!("{z}  %d = sdiv i64 %x, %y\n  ret i64 %d\n");
        let (w, u) = marked_both(&body);
        assert!(w.contains("d") && !u.contains("d"), "{w:?} {u:?}");
    }

    #[test]
    fn a_signed_division_needs_both_operands_to_be_words() {
        no("  %d = sdiv i64 %p, 3\n  ret i64 %d\n", &["d"]);
        no("  %d = srem i64 3, %p\n  ret i64 %d\n", &["d"]);
        no(&format!("{LW}  %d = sdiv i64 %a, 3811111111111111\n  ret i64 %d\n"), &["d"]);
        // udiv and urem are not part of it.
        no(&format!("{LW}  %d = udiv i64 %a, 3\n  ret i64 %d\n"), &["d"]);
        no(&format!("{LW}  %d = urem i64 %a, 3\n  ret i64 %d\n"), &["d"]);
        yes(&format!("{LW}  %d = srem i64 %a, -3\n  ret i64 %d\n"), &["d"]);
    }

    #[test]
    fn a_counter_under_ult_is_marked() {
        both(&counter("ult", "64", "1", "body", "x"), &["i", "n"]);
    }

    #[test]
    fn a_counter_exiting_on_true_is_bounded_on_false() {
        both(&counter("ugt", "37", "1", "x", "body"), &["i", "n"]);
    }

    #[test]
    fn the_four_predicates_read_against_their_edge() {
        both(&counter("ule", "64", "1", "body", "x"), &["i", "n"]);
        both(&counter("uge", "64", "1", "x", "body"), &["i", "n"]);
        // The wrong side of each is not bounded.
        for (p, t, f) in [("ult", "x", "body"), ("ule", "x", "body")] {
            no(&counter(p, "64", "1", t, f), &["i", "n"]);
        }
        for (p, t, f) in [("ugt", "body", "x"), ("uge", "body", "x")] {
            no(&counter(p, "64", "1", t, f), &["i", "n"]);
        }
    }

    #[test]
    fn the_mirrored_compare_counts() {
        let mirrored = counter("ugt", "64", "1", "body", "x").replace("i64 %i, 64", "i64 64, %i");
        both(&mirrored, &["i", "n"]);
        let wrong = counter("ult", "64", "1", "body", "x").replace("i64 %i, 64", "i64 64, %i");
        no(&wrong, &["i", "n"]);
    }

    #[test]
    fn the_wrong_side_is_not_bounded() {
        no(&counter("ugt", "37", "1", "body", "x"), &["i", "n"]);
    }

    #[test]
    fn a_guard_that_does_not_dominate_does_not_count() {
        // The add block is also entered straight from the entry block.
        let body = "  br i1 %k, label %h, label %body\nh:\n  \
                    %i = phi i64 [ 0, %start ], [ %n, %body ]\n  \
                    %c = icmp ult i64 %i, 64\n  br i1 %c, label %body, label %x\n\
                    body:\n  %n = add i64 %i, 1\n  br label %h\nx:\n  ret i64 %i\n";
        no(body, &["i", "n"]);
    }

    #[test]
    fn a_merge_that_can_be_entered_around_the_guard_does_not_count() {
        // S has one predecessor, but the add's block is also reached from
        // the exit side: S does not dominate it.
        let body = "  br label %h\nh:\n  %i = phi i64 [ 0, %start ], [ %n, %m ]\n  \
                    %c = icmp ult i64 %i, 64\n  br i1 %c, label %a, label %e\n\
                    a:\n  br label %m\ne:\n  br i1 %k, label %m, label %x\n\
                    m:\n  %n = add i64 %i, 1\n  br label %h\nx:\n  ret i64 %i\n";
        no(body, &["i", "n"]);
    }

    #[test]
    fn a_body_with_two_predecessors_does_not_count() {
        let body = "  br label %h\nh:\n  %i = phi i64 [ 0, %start ], [ %n, %body ]\n  \
                    %c = icmp ult i64 %i, 64\n  br i1 %c, label %body, label %side\n\
                    side:\n  br i1 %k, label %body, label %x\n\
                    body:\n  %n = add i64 %i, 1\n  br label %h\nx:\n  ret i64 %i\n";
        no(body, &["i", "n"]);
    }

    #[test]
    fn a_dominated_merge_block_counts() {
        // The env_len shape: the add is in a merge block the stay edge
        // dominates, though the merge has two predecessors itself.
        let body = "  br label %h\nh:\n  %i = phi i64 [ 0, %start ], [ %n, %m ]\n  \
                    %c = icmp ult i64 %i, 59049\n  br i1 %c, label %a, label %x\n\
                    a:\n  br i1 %k, label %l, label %r\nl:\n  br label %m\nr:\n  br label %m\n\
                    m:\n  %n = add i64 %i, 1\n  br label %h\nx:\n  ret i64 %i\n";
        both(body, &["i", "n"]);
    }

    #[test]
    fn a_negative_step_is_not_marked() {
        no(&counter("ult", "64", "-1", "body", "x"), &["i", "n"]);
    }

    #[test]
    fn the_edge_of_the_range() {
        // N = 64 under ult gives at most 63, so a step of WORD_MAX - 63
        // reaches the top exactly.
        let top = (WORD_MAX - 63).to_string();
        let over = (WORD_MAX - 62).to_string();
        let (w, _) = marked_both(&counter("ult", "64", &top, "body", "x"));
        assert!(w.contains("n"), "{w:?}");
        let (w, _) = marked_both(&counter("ult", "64", &over, "body", "x"));
        assert!(!w.contains("n"), "{w:?}");
        // The unsigned set stops at 2^32 - 1.
        let u32top = (M32 - 63).to_string();
        let u32over = (M32 - 62).to_string();
        let (w, u) = marked_both(&counter("ult", "64", &u32top, "body", "x"));
        assert!(w.contains("n") && u.contains("n"), "{w:?} {u:?}");
        let (w, u) = marked_both(&counter("ult", "64", &u32over, "body", "x"));
        assert!(w.contains("n") && !u.contains("n"), "{w:?} {u:?}");
        // The bound itself may sit at the top; ule counts N, not N - 1.
        let (w, _) = marked_both(&counter("ule", &WORD_MAX.to_string(), "0", "body", "x"));
        assert!(w.contains("n"), "{w:?}");
        let (w, _) = marked_both(&counter("ule", &WORD_MAX.to_string(), "1", "body", "x"));
        assert!(!w.contains("n"), "{w:?}");
        let (w, _) = marked_both(&counter("ult", &(WORD_MAX + 1).to_string(), "0", "body", "x"));
        assert!(!w.contains("n"), "{w:?}");
        // An empty range bounds nothing worth marking.
        no(&counter("ult", "0", "1", "body", "x"), &["n"]);
    }

    #[test]
    fn a_bound_that_is_not_a_constant_does_not_count() {
        no(&counter("ult", "%p", "1", "body", "x"), &["i", "n"]);
    }

    #[test]
    fn a_counter_with_no_bound_keeps_its_limbs() {
        let body = "  br label %h\nh:\n  %i = phi i64 [ 0, %start ], [ %n, %h ]\n  \
                    %n = add i64 %i, 1\n  br i1 %k, label %x, label %h\nx:\n  ret i64 %i\n";
        no(body, &["i", "n"]);
    }

    #[test]
    fn a_signed_bound_does_not_count() {
        no(&counter("slt", "64", "1", "body", "x"), &["i", "n"]);
    }

    /// `@f` as a chain of `n` freezes, each of the one before, from a
    /// load the analysis cannot bound: every one falls out, in order.
    fn freeze_chain(n: usize) -> Function {
        let mut body = String::from("  %v0 = load i64, ptr %q, align 8\n");
        for k in 0..n {
            body += &format!("  %v{} = freeze i64 %v{k}\n", k + 1);
        }
        body += &format!("  ret i64 %v{n}\n");
        let src = format!("define i64 @f(i64 %p, ptr %q) {{\nstart:\n{body}}}\n");
        let mut m = Module::default();
        crate::ll::ir::parse(&src, "t.ll", 0, &mut m).unwrap();
        m.funcs.remove("f").unwrap()
    }

    #[test]
    fn a_chain_of_joins_twice_as_long_takes_about_twice_as_long() {
        // The analysis alone, where translating a whole function would
        // bury it in other work: a pass of the fixed point per join made
        // this chain quadratic (#127). Linear growth doubles the steps
        // of the worklist, quadratic quadruples them, so the test takes
        // the ratio. Steps, not time, which on a busy host gave 3.2 for
        // a linear pass (#181).
        let count = |n: usize| {
            let f = freeze_chain(n);
            steps::take();
            let (words, unsigned) = (in_word(&f), unsigned(&f));
            let took = steps::take();
            // Nothing in the chain fits.
            assert!(words.is_empty() && unsigned.is_empty());
            took
        };
        let n = 2000;
        let (small, large) = (count(n), count(2 * n));
        let ratio = large as f64 / small as f64;
        eprintln!("joins: {n} joins {small} steps, {} joins {large} steps: {ratio:.2}x", 2 * n);
        assert!(ratio < 2.2, "{n} joins took {small} steps, {} took {large}: {ratio:.2}x", 2 * n);
    }

    /// `@f` as `n` diamonds in a row, each adding to `%p` and then testing
    /// it against a constant: the guards never dominate an add.
    fn guard_chain(n: usize) -> Function {
        let mut body = String::from("  br label %d0\n");
        for k in 0..n {
            body += &format!(
                "d{k}:\n  %a{k} = add i64 %p, 1\n  %c{k} = icmp ult i64 %p, 100\n  \
                 br i1 %c{k}, label %s{k}, label %e{k}\ns{k}:\n  br label %d{n1}\n\
                 e{k}:\n  br label %d{n1}\n",
                n1 = k + 1
            );
        }
        body += &format!("d{n}:\n  ret i64 %p\n");
        let src = format!("define i64 @f(i64 %p, ptr %q) {{\nstart:\n{body}}}\n");
        let mut m = Module::default();
        crate::ll::ir::parse(&src, "t.ll", 0, &mut m).unwrap();
        m.funcs.remove("f").unwrap()
    }

    #[test]
    fn a_chain_of_guards_twice_as_long_takes_about_twice_as_long() {
        // The analysis alone. The walk down the dominator tree made this
        // linear; a guard that was looked for from each add made it cubic
        // (#119). Steps of the walk (a block entered, an add judged), not
        // time (#181): the ratio of times gave 3.2 on a busy host for
        // linear passes elsewhere.
        let count = |n: usize| {
            let f = guard_chain(n);
            steps::take();
            let (words, unsigned) = (in_word(&f), unsigned(&f));
            let took = steps::take();
            // No guard dominates an add.
            assert!(!words.contains("a0") && !unsigned.contains("a0"));
            took
        };
        let n = 200;
        let (small, large) = (count(n), count(2 * n));
        let ratio = large as f64 / small as f64;
        eprintln!("guards: {n} guards {small} steps, {} guards {large} steps: {ratio:.2}x", 2 * n);
        assert!(ratio < 2.2, "{n} guards took {small} steps, {} took {large}: {ratio:.2}x", 2 * n);
    }

    #[test]
    fn the_mirrored_ule_and_uge_count() {
        let mirror = |p, t, f| counter(p, "64", "1", t, f).replace("i64 %i, 64", "i64 64, %i");
        // `ule 64, %i` is `%i uge 64`: in range on the false edge only.
        both(&mirror("ule", "x", "body"), &["i", "n"]);
        no(&mirror("ule", "body", "x"), &["i", "n"]);
        // `uge 64, %i` is `%i ule 64`: in range on the true edge only.
        both(&mirror("uge", "body", "x"), &["i", "n"]);
        no(&mirror("uge", "x", "body"), &["i", "n"]);
    }

    #[test]
    fn a_looser_inner_guard_neither_widens_nor_ends_the_outer_one() {
        // `ult 64` bounds %p to 63 in %in and below. The inner `ult
        // WORD_MAX` is looser: in %deep the tighter 63 still holds, and
        // after %deep's subtree the outer bound holds again in %side.
        // Either add reaches WORD_MAX exactly from 63.
        let k = WORD_MAX - 63;
        // Both orders of the siblings in the walk: the guarded %deep first
        // (uge, false edge) and last (ult, true edge).
        for (pred, t, f) in [("ult", "deep", "side"), ("uge", "side", "deep")] {
            let body = format!(
                "  br label %o\no:\n  %c1 = icmp ult i64 %p, 64\n  br i1 %c1, label %in, label %x\n\
                 in:\n  %c2 = icmp {pred} i64 %p, {WORD_MAX}\n  br i1 %c2, label %{t}, label %{f}\n\
                 deep:\n  %a = add i64 %p, {k}\n  br label %x\n\
                 side:\n  %b = add i64 %p, {k}\n  br label %x\n\
                 x:\n  ret i64 %p\n"
            );
            yes(&body, &["a", "b"]);
        }
    }

    /// A small deterministic generator, so a failure replays.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            self.0 >> 33
        }
        fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }
    }

    /// The blocks reachable from the entry without `skip_node` or the
    /// `skip_edges`.
    fn reach(
        n: usize,
        succs: &[Vec<usize>],
        skip_node: Option<usize>,
        skip_edges: &[(usize, usize)],
    ) -> Vec<bool> {
        let mut seen = vec![false; n];
        if skip_node == Some(0) {
            return seen;
        }
        let mut todo = vec![0];
        seen[0] = true;
        while let Some(k) = todo.pop() {
            for &s in &succs[k] {
                if Some(s) == skip_node || skip_edges.contains(&(k, s)) || seen[s] {
                    continue;
                }
                seen[s] = true;
                todo.push(s);
            }
        }
        seen
    }

    /// Random functions of a parameter %x with unsigned guards on it and
    /// adds of it: every add marked must be unreachable once every edge
    /// that bounds %x to a range whose top plus K fits is cut.
    #[test]
    fn guarded_adds_only_mark_adds_every_path_bounds() {
        let mut r = Rng(0xdead_beef);
        let preds = ["ult", "ule", "ugt", "uge", "slt", "eq"];
        let mut marked_total = 0;
        for _ in 0..2000 {
            let n = 2 + r.below(8) as usize;
            let mut text = String::from("define i64 @f(i64 %x, i1 %k) {\n");
            // block -> (successors, Option<(edge index bounded, top)>)
            let mut succs = vec![Vec::new(); n];
            let mut bound: Vec<Option<(usize, i128)>> = vec![None; n];
            let mut adds: Vec<(String, usize, i128)> = Vec::new();
            for b in 0..n {
                text += &format!("b{b}:\n");
                for j in 0..r.below(3) {
                    let k = [0i128, 1, 7, 63, 64, WORD_MAX - 63, WORD_MAX, -1][r.below(8) as usize];
                    let name = format!("a{b}_{j}");
                    if r.below(2) == 0 {
                        text += &format!("  %{name} = add i64 %x, {k}\n");
                    } else {
                        text += &format!("  %{name} = add i64 {k}, %x\n");
                    }
                    adds.push((name, b, k));
                }
                let tgt = |r: &mut Rng| 1 + r.below(n as u64 - 1) as usize;
                match r.below(5) {
                    0 | 1 => {
                        let p = preds[r.below(preds.len() as u64) as usize];
                        let nv = [0i128, 1, 64, WORD_MAX, WORD_MAX + 1, -1][r.below(6) as usize];
                        let (t, f) = (tgt(&mut r), tgt(&mut r));
                        let mirrored = r.below(2) == 0;
                        if mirrored {
                            text += &format!("  %c{b} = icmp {p} i64 {nv}, %x\n");
                        } else {
                            text += &format!("  %c{b} = icmp {p} i64 %x, {nv}\n");
                        }
                        text += &format!("  br i1 %c{b}, label %b{t}, label %b{f}\n");
                        succs[b] = vec![t, f];
                        let own_mirror = |q: &str| {
                            match q {
                                "ult" => "ugt",
                                "ugt" => "ult",
                                "ule" => "uge",
                                "uge" => "ule",
                                o => o,
                            }
                            .to_string()
                        };
                        let pe_s = if mirrored { own_mirror(p) } else { p.to_string() };
                        let pe = pe_s.as_str();
                        let nn = as_i64(nv);
                        let sem = match pe {
                            "ult" => Some((0, nn - 1)),
                            "uge" => Some((1, nn - 1)),
                            "ule" => Some((0, nn)),
                            "ugt" => Some((1, nn)),
                            _ => None,
                        };
                        // The truth: the edge bounds %x to [0, top] only if
                        // it is taken on that outcome alone and N is not
                        // negative (unsigned).
                        if let Some((e, top)) = sem
                            && t != f
                            && nn >= 0
                            && top >= 0
                        {
                            bound[b] = Some((e, top));
                        }
                    }
                    2 => {
                        let (t, f) = (tgt(&mut r), tgt(&mut r));
                        text += &format!("  br i1 %k, label %b{t}, label %b{f}\n");
                        succs[b] = vec![t, f];
                    }
                    3 => {
                        let t = tgt(&mut r);
                        text += &format!("  br label %b{t}\n");
                        succs[b] = vec![t];
                    }
                    _ => {
                        if r.below(2) == 0 {
                            let (d, c) = (tgt(&mut r), tgt(&mut r));
                            text +=
                                &format!("  switch i64 %x, label %b{d} [ i64 3, label %b{c} ]\n");
                            succs[b] = vec![d, c];
                        } else {
                            text += "  ret i64 %x\n";
                        }
                    }
                }
            }
            text += "}\n";
            let mut m = Module::default();
            crate::ll::ir::parse(&text, "t.ll", 0, &mut m).unwrap();
            let f = &m.funcs["f"];
            for max in [WORD_MAX, M32] {
                let got = guarded_adds(f, max);
                for (name, blk, k) in &adds {
                    if !got.contains(name) {
                        continue;
                    }
                    marked_total += 1;
                    let kk = as_i64(*k);
                    let mut cut = Vec::new();
                    let mut ok = kk >= 0;
                    for b in 0..n {
                        if let Some((e, top)) = bound[b]
                            && top + kk <= max
                        {
                            cut.push((b, succs[b][e]));
                        }
                    }
                    ok &= !reach(n, &succs, None, &cut)[*blk];
                    assert!(ok, "{name} marked under {max}\n{text}");
                }
            }
        }
        assert!(marked_total > 100, "fuzz too weak: {marked_total}");
    }
}
