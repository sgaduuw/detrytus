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
    )
}

/// The `i64` values made by an instruction `source` accepts, closed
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
    fits: impl Fn(i128) -> bool,
) -> HashSet<String> {
    let i64t = Ty::Int(64);
    let mut set = HashSet::new();
    // The phis, selects and freezes, with their inputs, to re-check.
    let mut joins: Vec<(&str, Vec<&Val>)> = Vec::new();
    for ins in func.blocks.iter().flat_map(|b| &b.instrs) {
        let Some(res) = ins.res.as_deref() else { continue };
        match &ins.op {
            op if source(op) => {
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
/// that is itself in `words`, and an operand of a compare done on words
/// (`word_compare`). Every other use counts, so a use not thought of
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
