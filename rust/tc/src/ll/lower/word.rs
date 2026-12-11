//! Which `i64` values of a function provably fit a word (#112), so the
//! lowering can hold them as one register instead of two limbs.
//!
//! A value is marked only when it is within ±(3^27 - 1)/2 on every path.
//! The sources are exhaustive: a word builtin's result, a `sext` or
//! `zext` from 32 bits or fewer, and an in-range constant. A `phi`,
//! `select` or `freeze` is marked when all its inputs are. Arithmetic,
//! loads, call results and parameters are never sources: they can hold
//! any 64 bits, and an unmarked value only costs the old limb code.

use super::*;

/// The largest value a word holds, (3^27 - 1) / 2.
const WORD_MAX: i128 = 3_812_798_742_493;

/// The builtins whose `i64` result is a word. `lw32` and `wcmp` return
/// an `i32`, and `sw` nothing, so they are not here.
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
    )
}

/// `v` as the signed 64-bit value it names: a constant is read as its
/// bit pattern, so `-5` and `2^64 - 5` agree.
fn as_i64(v: i128) -> i128 {
    let s = v.rem_euclid(1 << 64);
    if s >= 1 << 63 { s - (1 << 64) } else { s }
}

/// Whether the `i64` constant `v` is within the word range.
pub(super) fn const_in_word(v: i128) -> bool {
    (-WORD_MAX..=WORD_MAX).contains(&as_i64(v))
}

/// The names of the `i64` values of `func` that fit a word.
pub(super) fn in_word(func: &Function) -> HashSet<String> {
    closure(
        func,
        |op| match op {
            Op::Call { ret, callee: Val::Const(Const::Global(n)), .. } => {
                *ret == Ty::Int(64) && word_builtin(n)
            }
            Op::Cast { op, from: Ty::Int(w), to, .. } => {
                *to == Ty::Int(64) && *w <= 32 && (op == "sext" || op == "zext")
            }
            _ => false,
        },
        const_in_word,
        guarded_adds(func, WORD_MAX),
    )
}

/// The names of the `i64` values of `func` that hold 0 to 2^32 - 1: a
/// subset of `in_word`'s. Such a word is its own low limb and its high
/// limb is zero, as a `zext` was held before words, so it is never
/// split.
pub(super) fn unsigned(func: &Function) -> HashSet<String> {
    closure(
        func,
        |op| match op {
            Op::Cast { op, from: Ty::Int(w), to, .. } => {
                *to == Ty::Int(64) && *w <= 32 && op == "zext"
            }
            _ => false,
        },
        |v| (0..=M32).contains(&as_i64(v)),
        guarded_adds(func, M32),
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
/// value at the add.
pub(super) fn guarded_adds(func: &Function, max: i128) -> HashSet<String> {
    let i64t = Ty::Int(64);
    // The adds of a name and a constant, with their block.
    let mut adds: Vec<(&str, &str, i128, usize)> = Vec::new();
    for (k, b) in func.blocks.iter().enumerate() {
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
        for &s in ss {
            preds[s] += 1;
            only_pred[s] = k;
        }
    }
    let idom = dominators(func.blocks.len(), &succs);
    let dominates = |a: usize, mut b: usize| loop {
        if a == b {
            return true;
        }
        match idom[b] {
            Some(d) if d != b => b = d,
            _ => return false,
        }
    };
    // The guards: for each name, the edge targets that bound it and the
    // largest value it holds there.
    let mut guards: HashMap<&str, Vec<(usize, i128)>> = HashMap::new();
    let index: HashMap<&str, usize> =
        func.blocks.iter().enumerate().map(|(k, b)| (b.label.as_str(), k)).collect();
    for (k, b) in func.blocks.iter().enumerate() {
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
            guards.entry(x).or_default().push((s, top));
        }
    }
    for (res, x, c, k) in adds {
        let bounded = guards.get(x).into_iter().flatten();
        if c >= 0 && bounded.into_iter().any(|&(s, top)| top + c <= max && dominates(s, k)) {
            out.insert(res.to_string());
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
/// by the iterative method of Cooper, Harvey and Kennedy over reverse
/// postorder. The entry is its own; a block the entry does not reach
/// has none.
fn dominators(n: usize, succs: &[Vec<usize>]) -> Vec<Option<usize>> {
    let mut idom = vec![None; n];
    if n == 0 {
        return idom;
    }
    // Reverse postorder from the entry, and each block's place in it.
    let mut seen = vec![false; n];
    let mut post = Vec::new();
    let mut stack = vec![(0usize, 0usize)];
    seen[0] = true;
    while let Some((k, i)) = stack.last_mut() {
        if let Some(&s) = succs[*k].get(*i) {
            *i += 1;
            if !seen[s] {
                seen[s] = true;
                stack.push((s, 0));
            }
        } else {
            post.push(*k);
            stack.pop();
        }
    }
    let rpo: Vec<usize> = post.into_iter().rev().collect();
    let mut order = vec![usize::MAX; n];
    for (i, &k) in rpo.iter().enumerate() {
        order[k] = i;
    }
    let mut preds = vec![Vec::new(); n];
    for &k in &rpo {
        for &s in &succs[k] {
            preds[s].push(k);
        }
    }
    idom[0] = Some(0);
    let mut changed = true;
    while changed {
        changed = false;
        for &k in rpo.iter().skip(1) {
            let mut new: Option<usize> = None;
            for &p in &preds[k] {
                if idom[p].is_none() {
                    continue;
                }
                new = Some(match new {
                    None => p,
                    Some(mut a) => {
                        let mut b = p;
                        while a != b {
                            while order[a] > order[b] {
                                a = idom[a].unwrap();
                            }
                            while order[b] > order[a] {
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
/// `guarded`, closed under `phi`, `select` and `freeze` with constants
/// `fits` accepts.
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
    fits: impl Fn(i128) -> bool,
    guarded: HashSet<String>,
) -> HashSet<String> {
    let i64t = Ty::Int(64);
    let mut set = HashSet::new();
    // The phis, selects and freezes, with their inputs, to re-check.
    let mut joins: Vec<(&str, Vec<&Val>)> = Vec::new();
    for ins in func.blocks.iter().flat_map(|b| &b.instrs) {
        let Some(res) = ins.res.as_deref() else { continue };
        match &ins.op {
            op if source(op) || guarded.contains(res) => {
                set.insert(res.to_string());
            }
            Op::Phi { ty, incoming } if *ty == i64t => {
                set.insert(res.to_string());
                joins.push((res, incoming.iter().map(|(v, _)| v).collect()));
            }
            Op::Select { ty, a, b, .. } if *ty == i64t => {
                set.insert(res.to_string());
                joins.push((res, vec![a, b]));
            }
            Op::Freeze { ty, v } if *ty == i64t => {
                set.insert(res.to_string());
                joins.push((res, vec![v]));
            }
            _ => {}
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
        .filter(|(_, ins)| !ins.iter().all(|v| fits(&set, v)))
        .map(|(res, _)| *res)
        .collect();
    while let Some(r) = bad.pop() {
        if set.remove(r) {
            bad.extend(users.get(r).into_iter().flatten().filter(|u| set.contains(**u)));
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

/// The values of `words` that some use needs as limbs, so they are
/// split once, where they are defined (a phi at the start of its
/// block), which dominates every use. A use that takes the word as it
/// is does not count: an argument of a `detrytus.` builtin (each takes
/// its `i64` arguments as words), an input of a phi, select or freeze
/// that is itself in `words`, an operand of an `add` that is (#119), and
/// an operand of a compare done on words (`word_compare`). Every other use counts, so a use not thought of
/// here costs a split, never a wrong value.
pub(super) fn needs_limbs(
    func: &Function,
    words: &HashSet<String>,
    unsigned: &HashSet<String>,
) -> HashSet<String> {
    let mut out = HashSet::new();
    for ins in func.blocks.iter().flat_map(|b| &b.instrs) {
        let as_word = match &ins.op {
            Op::Call { callee: Val::Const(Const::Global(n)), .. } => n.starts_with("detrytus."),
            Op::Phi { .. } | Op::Select { .. } | Op::Freeze { .. } => {
                ins.res.as_ref().is_some_and(|r| words.contains(r))
            }
            // A guarded add held as a word adds the words of its operands.
            Op::Bin { op, ty, .. } if op == "add" && *ty == Ty::Int(64) => {
                ins.res.as_ref().is_some_and(|r| words.contains(r))
            }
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
        let got = needs_limbs(f, &in_word(f), &unsigned(f));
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
    #[cfg(unix)]
    fn a_chain_of_joins_twice_as_long_takes_about_twice_as_long() {
        // The analysis alone, where translating a whole function would
        // bury it in other work: a pass of the fixed point per join made
        // this chain quadratic (#127). Linear growth doubles the time,
        // quadratic quadruples it; so the test takes the ratio, of this
        // thread's CPU time (waiting for a core does not count), each
        // size the least of fifteen runs taken in turn.
        // The twin for whole functions is
        // `translating_a_function_twice_the_size_takes_about_twice_as_long`
        // (tests/ll.rs): CPU clock, least of N, the 3.0 limit kept in step.
        let cpu = || {
            let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
            // SAFETY: t is a valid timespec for clock_gettime to fill.
            assert_eq!(unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut t) }, 0);
            std::time::Duration::new(t.tv_sec as u64, t.tv_nsec as u32)
        };
        let time = |f: &Function| {
            let start = cpu();
            let (words, unsigned) = (in_word(f), unsigned(f));
            let took = cpu() - start;
            // Nothing in the chain fits.
            assert!(words.is_empty() && unsigned.is_empty());
            took
        };
        // A few tens of milliseconds for n in a debug build.
        let n = 2000;
        let (one, two) = (freeze_chain(n), freeze_chain(2 * n));
        let (mut small, mut large) = (std::time::Duration::MAX, std::time::Duration::MAX);
        for _ in 0..15 {
            small = small.min(time(&one));
            large = large.min(time(&two));
        }
        let ratio = large.as_secs_f64() / small.as_secs_f64();
        assert!(ratio < 3.0, "{n} joins took {small:?}, {} took {large:?}: {ratio:.2}x", 2 * n);
    }
}
