//! How an `i64` crosses a call to a function nothing outside the
//! translation can see (#123): as one register when it is a word, as two
//! limbs otherwise.
//!
//! The translation is of a whole program (mod.rs), so some functions are
//! known to be called only as `call @f(...)` from lowered code, with the
//! signature they are defined with. For those the convention is free to
//! change, and the module pass here decides how, once, so that a caller
//! and its callee cannot disagree. It makes a [`WordAbi`], which
//! `translate_module` hands to the [`Lower`] and the lowering reads.
//!
//! # Which functions are local
//!
//! A defined, reachable function keeps the old convention (every `i64`
//! as two limbs; abi.md 2.2) for the first of these [`Keep`] reasons:
//! 1. It is a root: the assembly calls it, or it is the entry.
//! 2. It is an alias's target: a call through the alias is not found by
//!    name, and the assembly may use the alias.
//! 3. It takes varargs.
//! 4. Its address is used: any mention of it that is not the callee of
//!    a call (stored, cast, compared, passed, returned, in a global's
//!    initialiser). A call through that address is indirect, and it
//!    passes limbs.
//! 5. Some call of it names a signature other than its definition's.
//!
//! Only lowered code counts: the functions `reachable` found and the
//! initialisers of the globals it found. A function that is none of
//! these is local, and every call of it is direct and matches.
//!
//! This is not linkage (`internal` and `private` in the IR): the
//! translation is closed, so an external function of a crate that
//! nothing outside calls is as local as an internal one, and linkage
//! would stop meaning anything if a crate were split into units.
//!
//! # The state of a parameter or return
//!
//! Each `i64` parameter and each `i64` return of a local function has a
//! [`State`]: [`Unsigned`](State::Unsigned) when every value that comes
//! in (or goes out) is 0 to 2^32 - 1, [`Word`](State::Word) when every
//! one fits a word (word.rs), else [`Limbs`](State::Limbs). A value is
//! judged by what the function it is in already knows (`word::in_word`
//! and `word::unsigned`), a constant by its value, and `undef` or
//! `poison` is anything, so it counts as the best. A parameter is only
//! as good as the worst argument of any call of its function; a return
//! only as good as the worst `ret` value.
//!
//! # The fixed point
//!
//! The judgement of a function reads the states of its own parameters
//! and of the returns it calls, and sets states of the parameters it
//! passes and of its own return. So every state starts at `Unsigned`,
//! the best, and falls while some value is worse: the greatest solution,
//! which a cycle of calls keeps unless something wide enters it. The
//! states only fall, twice at most, so the pass ends.
//!
//! A worklist makes it linear in the code: a function is looked at
//! again only when one of its inputs fell (a parameter of its own, or
//! the return of a function it calls), and a function that can pass or
//! return an `i64` to a local function is the only kind looked at at
//! all. A chain of n calls with a wide value at the head costs n looks,
//! where a pass over every function for each fall would cost n squared.
//! The result does not depend on the order of the worklist.

use std::collections::VecDeque;

use super::word::{
    WORD_MAX, const_in_unsigned, const_in_word, guarded_adds, in_word_given, unsigned_given,
};
use super::*;

/// How an `i64` parameter or return travels, best first: the order is
/// the lattice, and `min` of two states is the one both are good for.
///
/// The doc of each state is what holds for every value that crosses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum State {
    /// Two limbs: the convention of abi.md 2.2. Also what a parameter or
    /// return that is not an `i64` has, and every one of a function that
    /// is not local.
    Limbs,
    /// One register: the value is in the word range, so the word is the
    /// value (`V::Word`).
    Word,
    /// One register: the value is 0 to 2^32 - 1, so the word is also
    /// its low limb and its high limb is zero (`word::unsigned`).
    Unsigned,
}

impl State {
    /// Whether a value in this state is in the word range, so a word
    /// that holds it is a source for `word::in_word_given`.
    pub fn is_word(self) -> bool {
        self >= State::Word
    }

    /// Whether a value in this state is 0 to 2^32 - 1, so it is a source
    /// for `word::unsigned_given`.
    pub fn is_unsigned(self) -> bool {
        self == State::Unsigned
    }
}

/// Why a defined function keeps the old convention; see the module
/// documentation for each. In this order when more than one applies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keep {
    Root,
    Alias,
    Varargs,
    AddressTaken,
    Signature,
}

/// What the module pass decided: for each local function, the
/// [`State`] of each of its parameters and of its return; for each
/// other defined function, why it keeps limbs.
///
/// A function the table does not name (declared only, not reached, or a
/// helper of the wide-integer module) is not local and reads as
/// `Limbs` throughout, so the default table, empty, is today's
/// convention for everything.
#[derive(Clone, Default, Debug)]
pub struct WordAbi {
    params: HashMap<String, Vec<State>>,
    rets: HashMap<String, State>,
    kept: HashMap<String, Keep>,
}

impl WordAbi {
    /// The state of parameter `k` of `f`; `Limbs` unless `f` is local
    /// and the parameter an `i64` that every call gives a word.
    // The lowering of #123 reads it next; until then only the tests do.
    #[allow(dead_code)]
    pub fn param(&self, f: &str, k: usize) -> State {
        self.params.get(f).and_then(|p| p.get(k)).copied().unwrap_or(State::Limbs)
    }

    /// The state of the return of `f`, the same way.
    pub fn ret(&self, f: &str) -> State {
        self.rets.get(f).copied().unwrap_or(State::Limbs)
    }

    /// The names of the parameters of `f` that the table says are words,
    /// and those it says are unsigned: the seeds of `word::in_word_given`
    /// and `word::unsigned_given` for `f`. A function that is not local
    /// has none.
    ///
    /// The pass that makes the table and the lowering of `f` must both
    /// take their seeds from here, so that the decision is made in one
    /// place. Seeding more than the table says is the wrong-answer
    /// direction: an `Unsigned` seed for a parameter that is only a
    /// `Word` makes a `trunc` read the word as its low limb, which is
    /// wrong for -9. Seeding fewer only costs a use that joins limbs
    /// (`word_of`), for the fact still holds.
    pub fn seeds(&self, f: &Function) -> (HashSet<String>, HashSet<String>) {
        let (mut words, mut unsigned) = (HashSet::new(), HashSet::new());
        for ((_, p), s) in f.params.iter().zip(self.params.get(&f.name).into_iter().flatten()) {
            if s.is_word() {
                words.insert(p.clone());
            }
            if s.is_unsigned() {
                unsigned.insert(p.clone());
            }
        }
        (words, unsigned)
    }

    /// This table with every return on limbs. Safe, for it only drops
    /// facts (see `seeds`): a lowering that still returns limbs can use
    /// it until it returns words, so that a call result is not taken to
    /// be a word it is not bound as.
    // For the lowering of #123, which has parameters before returns.
    #[allow(dead_code)]
    pub fn without_returns(&self) -> WordAbi {
        WordAbi { rets: HashMap::new(), ..self.clone() }
    }

    /// Whether `f` is local: defined, reached, and every use a call
    /// that matches. Its `i64`s may travel as words.
    #[cfg(test)]
    pub fn is_local(&self, f: &str) -> bool {
        self.params.contains_key(f)
    }

    /// Why `f` keeps limbs, if it is a defined function that does.
    #[cfg(test)]
    pub fn kept(&self, f: &str) -> Option<Keep> {
        self.kept.get(f).copied()
    }

    /// The local functions, by name.
    #[cfg(test)]
    pub fn locals(&self) -> Vec<&str> {
        let mut v: Vec<&str> = self.params.keys().map(String::as_str).collect();
        v.sort();
        v
    }
}

/// What a value is worth as an argument or a returned value, given the
/// `i64` names of its function that are words and unsigned.
fn level(v: &Val, words: &HashSet<String>, unsigned: &HashSet<String>) -> State {
    match v {
        Val::Local(n) if unsigned.contains(n) => State::Unsigned,
        Val::Local(n) if words.contains(n) => State::Word,
        Val::Const(Const::Int(k)) if const_in_unsigned(*k) => State::Unsigned,
        Val::Const(Const::Int(k)) if const_in_word(*k) => State::Word,
        Val::Const(Const::Undef | Const::Zero) => State::Unsigned,
        _ => State::Limbs,
    }
}

/// Whether `call ret @g(args)` is how `g` is defined.
fn matches_definition(g: &Function, ret: &Ty, args: &[(Ty, Val)]) -> bool {
    g.ret == *ret
        && g.params.len() == args.len()
        && g.params.iter().zip(args).all(|((pt, _), (at, _))| pt == at)
}

impl<'m> Lower<'m> {
    /// The table for the translation of `funcs` and `globals` (what
    /// `reachable(roots)` found): see the module documentation.
    pub fn word_abi(&self, roots: &[&str], funcs: &[String], globals: &[String]) -> WordAbi {
        let kept = self.keepers(roots, funcs, globals);
        let mut abi = WordAbi::default();
        let i64t = Ty::Int(64);
        for name in funcs {
            if kept.contains_key(name) {
                continue;
            }
            let f = &self.m.funcs[name];
            let best = |t: &Ty| if *t == i64t { State::Unsigned } else { State::Limbs };
            abi.params.insert(name.clone(), f.params.iter().map(|(t, _)| best(t)).collect());
            abi.rets.insert(name.clone(), best(&f.ret));
        }
        abi.kept = kept;
        self.settle(funcs, &mut abi);
        abi
    }

    /// The reachable functions that keep limbs, and why.
    fn keepers(
        &self,
        roots: &[&str],
        funcs: &[String],
        globals: &[String],
    ) -> HashMap<String, Keep> {
        let roots: HashSet<&str> = roots.iter().map(|r| self.aliased(r)).collect();
        let targets: HashSet<&str> = self.m.aliases.keys().map(|a| self.aliased(a)).collect();
        // Every name mentioned other than as the callee of a call, and
        // every callee whose call does not match its definition.
        let mut taken: Vec<String> = Vec::new();
        let mut mismatched: HashSet<&str> = HashSet::new();
        for f in funcs {
            for ins in self.m.funcs[f].blocks.iter().flat_map(|b| &b.instrs) {
                match &ins.op {
                    Op::Call { ret, callee: Val::Const(Const::Global(n)), args } => {
                        args.iter().for_each(|(_, v)| val_refs(v, &mut taken));
                        if let Some(g) = self.m.funcs.get(n)
                            && !matches_definition(g, ret, args)
                        {
                            mismatched.insert(n);
                        }
                    }
                    op => instr_refs(op, &mut taken),
                }
            }
        }
        for g in globals {
            if let Some(Ok(c)) = &self.m.globals[g].init {
                const_refs(c, &mut taken);
            }
        }
        let taken: HashSet<&str> = taken.iter().map(String::as_str).collect();
        let mut kept = HashMap::new();
        for name in funcs {
            let n = name.as_str();
            let why = if roots.contains(n) {
                Keep::Root
            } else if targets.contains(n) {
                Keep::Alias
            } else if self.m.funcs[n].varargs {
                Keep::Varargs
            } else if taken.contains(n) {
                Keep::AddressTaken
            } else if mismatched.contains(n) {
                Keep::Signature
            } else {
                continue;
            };
            kept.insert(name.clone(), why);
        }
        kept
    }

    /// Lower the states in `abi`, all `Unsigned` (or `Limbs` for what is
    /// not an `i64`) on entry, to the greatest solution.
    fn settle(&self, funcs: &[String], abi: &mut WordAbi) {
        let i64t = Ty::Int(64);
        // The local functions with an `i64` to pass or return.
        let live: HashSet<&str> = funcs
            .iter()
            .map(String::as_str)
            .filter(|f| {
                abi.ret(f) != State::Limbs
                    || abi.params.get(*f).is_some_and(|p| p.iter().any(|s| *s != State::Limbs))
            })
            .collect();
        // The functions worth judging: those calling a live one, and
        // live ones that return an `i64`. Each with its guarded adds,
        // which no assumption changes.
        let mut callers: HashMap<&str, Vec<&str>> = HashMap::new();
        let mut judged: Vec<&str> = Vec::new();
        for f in funcs {
            let mut calls = false;
            for ins in self.m.funcs[f].blocks.iter().flat_map(|b| &b.instrs) {
                if let Op::Call { callee: Val::Const(Const::Global(g)), .. } = &ins.op
                    && let Some(g) = live.get(g.as_str())
                {
                    let c = callers.entry(g).or_default();
                    if c.last() != Some(&f.as_str()) {
                        c.push(f);
                    }
                    calls = true;
                }
            }
            if calls || abi.ret(f) != State::Limbs {
                judged.push(f);
            }
        }
        let judged_set: HashSet<&str> = judged.iter().copied().collect();
        let guards: HashMap<&str, (HashSet<String>, HashSet<String>)> = judged
            .iter()
            .map(|f| {
                (
                    *f,
                    (
                        guarded_adds(&self.m.funcs[*f], WORD_MAX),
                        guarded_adds(&self.m.funcs[*f], M32),
                    ),
                )
            })
            .collect();
        let mut queue: VecDeque<&str> = judged.iter().copied().collect();
        let mut queued: HashSet<&str> = queue.iter().copied().collect();
        while let Some(name) = queue.pop_front() {
            queued.remove(name);
            let f = &self.m.funcs[name];
            let (words, unsigned) = abi.seeds(f);
            let (gw, gu) = &guards[name];
            let words = in_word_given(f, gw, words, abi);
            let unsigned = unsigned_given(f, gu, unsigned, abi);
            // What this function passes and returns, as it stands.
            let mut passed: Vec<(&str, usize, State)> = Vec::new();
            let mut ret = State::Unsigned;
            for ins in f.blocks.iter().flat_map(|b| &b.instrs) {
                match &ins.op {
                    Op::Call { callee: Val::Const(Const::Global(g)), args, .. }
                        if live.contains(g.as_str()) =>
                    {
                        for (k, (t, v)) in args.iter().enumerate() {
                            if *t == i64t {
                                passed.push((g, k, level(v, &words, &unsigned)));
                            }
                        }
                    }
                    Op::Ret(Some((t, v))) if *t == i64t => {
                        ret = ret.min(level(v, &words, &unsigned));
                    }
                    _ => {}
                }
            }
            let mut again: Vec<&str> = Vec::new();
            for (g, k, s) in passed {
                let slot = &mut abi.params.get_mut(g).expect("a live function is local")[k];
                if s < *slot {
                    *slot = s;
                    again.push(g);
                }
            }
            if let Some(r) = abi.rets.get_mut(name)
                && ret < *r
            {
                *r = ret;
                again.extend(callers.get(name).into_iter().flatten());
            }
            for g in again {
                if judged_set.contains(g) && queued.insert(g) {
                    queue.push_back(g);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The table for IR `src` (what a test writes, with `@main` the
    /// root unless `roots` says otherwise).
    fn table(src: &str, roots: &[&str]) -> WordAbi {
        let mut m = Module::default();
        crate::ll::ir::parse(src, "t.ll", 0, &mut m).unwrap();
        let low = Lower::new(&m);
        let (funcs, globals, _) = low.reachable(roots);
        low.word_abi(roots, &funcs, &globals)
    }

    /// `main`'s body `calls` and the other functions `rest`, with a
    /// wide `i64` (`%wide`, a load) and a `ptr` (`%q`) in `main`.
    fn program(calls: &str, rest: &str) -> WordAbi {
        let src = format!(
            "declare void @use(ptr)\n@tbl = internal constant [1 x ptr] [ptr @h]\n\
             define void @main(ptr %q) {{\nstart:\n  %wide = load i64, ptr %q, align 8\n\
             {calls}  ret void\n}}\n{rest}"
        );
        table(&src, &["main"])
    }

    /// `g(i64 %p)` that does nothing.
    const G: &str = "define internal void @g(i64 %p) {\nstart:\n  ret void\n}\n";
    /// What calls it with 5.
    const CALL_G: &str = "  call void @g(i64 5)\n";

    #[test]
    fn a_function_only_called_directly_is_local() {
        let t = program(CALL_G, G);
        assert!(t.is_local("g"));
        assert_eq!(t.kept("g"), None);
        assert_eq!(t.locals(), ["g"]);
        // The root is not local: it is called from the assembly.
        assert_eq!(t.kept("main"), Some(Keep::Root));
    }

    #[test]
    fn every_other_use_of_a_function_keeps_limbs() {
        let uses = [
            ("stored", "  store ptr @g, ptr %q, align 4\n", ""),
            ("compared", "  %c = icmp eq ptr @g, null\n", ""),
            ("passed", "  call void @use(ptr @g)\n", ""),
            ("cast", "  %i = ptrtoint ptr @g to i32\n", ""),
            ("selected", "  %s = select i1 true, ptr @g, ptr null\n", ""),
            ("in a call's own argument", "  call void @g(i64 5)\n  call void @use(ptr @g)\n", ""),
            (
                "in a constant expression",
                "  store ptr getelementptr (i8, ptr @g, i32 4), ptr %q, align 4\n",
                "",
            ),
        ];
        for (what, calls, _) in uses {
            let t = program(&format!("{CALL_G}{calls}"), G);
            assert_eq!(t.kept("g"), Some(Keep::AddressTaken), "{what}");
            assert_eq!(t.param("g", 0), State::Limbs, "{what}");
        }
    }

    #[test]
    fn an_address_in_a_reachable_global_keeps_limbs() {
        // @tbl holds @h and `main` reads @tbl: the call through the
        // table is indirect.
        let h = "define internal void @h(i64 %p) {\nstart:\n  ret void\n}\n";
        let t = program("  call void @h(i64 5)\n  %f = load ptr, ptr @tbl, align 4\n", h);
        assert_eq!(t.kept("h"), Some(Keep::AddressTaken));
        // Nothing reads @tbl: it is not lowered, and `h` stays local.
        let t = program("  call void @h(i64 5)\n", h);
        assert!(t.is_local("h"));
    }

    #[test]
    fn an_alias_target_keeps_limbs_even_when_called_by_name() {
        let src = format!(
            "@a = internal alias void (i64), ptr @g\n\
             define void @main() {{\nstart:\n  call void @g(i64 5)\n  call void @a(i64 5)\n  ret void\n}}\n{G}"
        );
        let t = table(&src, &["main"]);
        assert_eq!(t.kept("g"), Some(Keep::Alias));
        // A root named by its alias is the target, so it is a root.
        let t = table(&src, &["a"]);
        assert_eq!(t.kept("g"), Some(Keep::Root));
    }

    #[test]
    fn a_root_called_by_another_function_keeps_limbs() {
        let src =
            format!("define void @main() {{\nstart:\n  call void @g(i64 5)\n  ret void\n}}\n{G}");
        let t = table(&src, &["main", "g"]);
        assert_eq!(t.kept("g"), Some(Keep::Root));
        assert_eq!(t.param("g", 0), State::Limbs);
    }

    #[test]
    fn a_function_with_varargs_keeps_limbs() {
        let g = "define internal void @g(i64 %p, ...) {\nstart:\n  ret void\n}\n";
        let t = program("  call void (i64, ...) @g(i64 5)\n", g);
        assert_eq!(t.kept("g"), Some(Keep::Varargs));
    }

    #[test]
    fn a_call_that_is_not_the_definition_keeps_limbs() {
        // Fewer arguments, another type, another return: each makes the
        // callee's convention a guess.
        for call in [
            "  call void @g()\n",
            "  call void @g(i32 5)\n",
            "  call void @g(i64 5, i64 6)\n",
            "  %r = call i64 @g(i64 5)\n",
        ] {
            let t = program(&format!("{CALL_G}{call}"), G);
            assert_eq!(t.kept("g"), Some(Keep::Signature), "{call}");
        }
    }

    #[test]
    fn a_use_in_a_function_nothing_reaches_does_not_count() {
        let dead = "define internal void @dead(ptr %q) {\nstart:\n  call void @g(i64 %w)\n  \
                    store ptr @g, ptr %q, align 4\n  ret void\n}\n";
        let t = program(CALL_G, &format!("{G}{dead}"));
        assert!(t.is_local("g"));
        assert_eq!(t.param("g", 0), State::Unsigned);
        assert!(!t.is_local("dead") && t.kept("dead").is_none());
    }

    /// The state of `@g`'s first parameter when main passes `arg`.
    fn passed(arg: &str) -> State {
        let pre = "  %a = call i64 @detrytus.lw(ptr %q)\n  %z = zext i32 7 to i64\n  \
                   %s = sext i32 -7 to i64\n";
        let t = program(&format!("{pre}  call void @g(i64 {arg})\n"), G);
        t.param("g", 0)
    }

    #[test]
    fn what_a_call_passes_decides_the_state() {
        assert_eq!(passed("5"), State::Unsigned);
        assert_eq!(passed("0"), State::Unsigned);
        assert_eq!(passed("4294967295"), State::Unsigned);
        assert_eq!(passed("%z"), State::Unsigned);
        // The state is the value's range, not its look: -9 is a word,
        // and so is 2^32, but neither is unsigned.
        assert_eq!(passed("-9"), State::Word);
        assert_eq!(passed("4294967296"), State::Word);
        assert_eq!(passed("%a"), State::Word);
        assert_eq!(passed("%s"), State::Word);
        // Past the word range, or not known to be inside it.
        assert_eq!(passed("3812798742494"), State::Limbs);
        assert_eq!(passed("%wide"), State::Limbs);
        // Anything will do for these.
        assert_eq!(passed("undef"), State::Unsigned);
        assert_eq!(passed("poison"), State::Unsigned);
    }

    #[test]
    fn one_wide_call_keeps_the_parameter_on_limbs_for_all() {
        let t =
            program("  call void @g(i64 5)\n  call void @g(i64 %wide)\n  call void @g(i64 6)\n", G);
        assert_eq!(t.param("g", 0), State::Limbs);
        // The weakest call decides, not the last: -9 after 5 is a word.
        let t =
            program("  call void @g(i64 5)\n  call void @g(i64 -9)\n  call void @g(i64 6)\n", G);
        assert_eq!(t.param("g", 0), State::Word);
    }

    #[test]
    fn each_parameter_has_its_own_state_and_only_an_i64_has_one() {
        let g =
            "define internal void @g(ptr %a, i64 %b, i32 %c, i64 %d) {\nstart:\n  ret void\n}\n";
        let t = program("  call void @g(ptr %q, i64 5, i32 5, i64 %wide)\n", g);
        let states: Vec<State> = (0..4).map(|k| t.param("g", k)).collect();
        assert_eq!(states, [State::Limbs, State::Unsigned, State::Limbs, State::Limbs]);
        // Past the end, and for a function not in the table, is limbs.
        assert_eq!(t.param("g", 4), State::Limbs);
        assert_eq!(t.param("nothing", 0), State::Limbs);
    }

    #[test]
    fn a_parameter_passed_on_is_as_good_as_the_caller_s() {
        let src = |entry: &str| {
            program(
                &format!("  call void @g(i64 {entry})\n"),
                "define internal void @g(i64 %p) {\nstart:\n  call void @h(i64 %p)\n  ret void\n}\n\
                 define internal void @h(i64 %p) {\nstart:\n  ret void\n}\n",
            )
        };
        let t = src("5");
        assert_eq!((t.param("g", 0), t.param("h", 0)), (State::Unsigned, State::Unsigned));
        let t = src("-9");
        assert_eq!((t.param("g", 0), t.param("h", 0)), (State::Word, State::Word));
        let t = src("%wide");
        assert_eq!((t.param("g", 0), t.param("h", 0)), (State::Limbs, State::Limbs));
    }

    #[test]
    fn arithmetic_on_a_parameter_is_not_a_word() {
        // `add` is a source only when a guard bounds it (#119).
        let t = program(
            CALL_G,
            "define internal void @g(i64 %p) {\nstart:\n  %n = add i64 %p, 1\n  \
             call void @h(i64 %n)\n  ret void\n}\n\
             define internal void @h(i64 %p) {\nstart:\n  ret void\n}\n",
        );
        assert_eq!((t.param("g", 0), t.param("h", 0)), (State::Unsigned, State::Limbs));
    }

    #[test]
    fn a_cycle_is_as_good_as_every_way_into_it() {
        let cycle = "define internal void @a(i64 %p) {\nstart:\n  call void @b(i64 %p)\n  ret void\n}\n\
                     define internal void @b(i64 %p) {\nstart:\n  call void @a(i64 %p)\n  ret void\n}\n";
        // Only words enter: the assumption that it stays unsigned holds.
        let t = program("  call void @a(i64 5)\n", cycle);
        assert_eq!((t.param("a", 0), t.param("b", 0)), (State::Unsigned, State::Unsigned));
        let t = program("  call void @a(i64 5)\n  call void @b(i64 -9)\n", cycle);
        assert_eq!((t.param("a", 0), t.param("b", 0)), (State::Word, State::Word));
        // One wide entry anywhere takes both down.
        let t = program("  call void @a(i64 5)\n  call void @b(i64 %wide)\n", cycle);
        assert_eq!((t.param("a", 0), t.param("b", 0)), (State::Limbs, State::Limbs));
        // The fall goes all the way round, though the functions it
        // reaches were looked at before it began: a wide entry at `c`
        // takes `a` down, and `a` takes `b` down, which `b` alone
        // would never have seen.
        let three: String = ["a", "b", "c"]
            .iter()
            .zip(["b", "c", "a"])
            .map(|(f, next)| {
                format!(
                    "define internal void @{f}(i64 %p) {{\nstart:\n  call void @{next}(i64 %p)\n  ret void\n}}\n"
                )
            })
            .collect();
        let t = program("  call void @a(i64 5)\n  call void @c(i64 %wide)\n", &three);
        let states: Vec<State> = ["a", "b", "c"].iter().map(|f| t.param(f, 0)).collect();
        assert_eq!(states, [State::Limbs; 3]);
        // And so does a cycle that makes the value wider each time round.
        let grows = "define internal void @a(i64 %p) {\nstart:\n  %n = add i64 %p, 1\n  \
                     call void @a(i64 %n)\n  ret void\n}\n";
        let t = program("  call void @a(i64 5)\n", grows);
        assert_eq!(t.param("a", 0), State::Limbs);
        // A loop's phi in the cycle: the value comes back as itself.
        let phi = "define internal void @a(i64 %p) {\nstart:\n  br label %l\nl:\n  \
                   %x = phi i64 [ %p, %start ], [ %y, %l ]\n  %y = call i64 @detrytus.wadd(i64 %x, i64 1)\n  \
                   call void @a(i64 %y)\n  br label %l\n}\n";
        let t = program("  call void @a(i64 5)\n", phi);
        assert_eq!(t.param("a", 0), State::Word);
    }

    /// `@r`'s return state, for a body that returns as `rets` says.
    fn returns(rets: &str) -> State {
        let body = format!("define internal i64 @r(ptr %q, i1 %c) {{\nstart:\n  {rets}\n}}\n");
        let t = program("  %v = call i64 @r(ptr %q, i1 true)\n", &body);
        t.ret("r")
    }

    #[test]
    fn a_return_is_as_good_as_its_worst_path() {
        assert_eq!(returns("ret i64 5"), State::Unsigned);
        assert_eq!(returns("ret i64 -1"), State::Word);
        assert_eq!(returns("%z = zext i32 3 to i64\n  ret i64 %z"), State::Unsigned);
        assert_eq!(returns("%v = load i64, ptr %q, align 8\n  ret i64 %v"), State::Limbs);
        let two = |a: &str, b: &str| {
            returns(&format!(
                "%x = load i64, ptr %q, align 8\n  br i1 %c, label %a, label %b\na:\n  ret i64 {a}\nb:\n  ret i64 {b}"
            ))
        };
        assert_eq!(two("5", "6"), State::Unsigned);
        assert_eq!(two("5", "-1"), State::Word);
        // Wide on one path: limbs on every path.
        assert_eq!(two("5", "%x"), State::Limbs);
        assert_eq!(two("%x", "5"), State::Limbs);
    }

    #[test]
    fn a_return_other_than_an_i64_or_of_a_root_is_limbs() {
        let t = program(
            "  %v = call i32 @s()\n",
            "define internal i32 @s() {\nstart:\n  ret i32 5\n}\n",
        );
        assert_eq!(t.ret("s"), State::Limbs);
        assert_eq!(t.ret("main"), State::Limbs);
    }

    #[test]
    fn a_return_passed_through_another_return_and_on_to_a_call() {
        let rest = |inner: &str| {
            format!(
                "define internal i64 @outer() {{\nstart:\n  %r = call i64 @inner()\n  ret i64 %r\n}}\n\
                 define internal i64 @inner() {{\nstart:\n  {inner}\n}}\n{G}"
            )
        };
        let calls = "  %x = call i64 @outer()\n  call void @g(i64 %x)\n";
        let t = program(calls, &rest("ret i64 7"));
        assert_eq!(t.ret("inner"), State::Unsigned);
        assert_eq!(t.ret("outer"), State::Unsigned);
        // `g` is given the result, and no other call: as good as it.
        assert_eq!(t.param("g", 0), State::Unsigned);
        let t = program(calls, &rest("ret i64 -7"));
        assert_eq!(
            (t.ret("inner"), t.ret("outer"), t.param("g", 0)),
            (State::Word, State::Word, State::Word)
        );
    }

    #[test]
    fn the_seeds_are_the_parameters_the_table_calls_words_and_unsigned() {
        let g =
            "define internal void @g(ptr %a, i64 %b, i64 %c, i64 %d) {\nstart:\n  ret void\n}\n";
        let src = format!(
            "define void @main(ptr %q) {{\nstart:\n  %w = load i64, ptr %q, align 8\n  \
             call void @g(ptr %q, i64 5, i64 -9, i64 %w)\n  ret void\n}}\n{g}"
        );
        let mut m = Module::default();
        crate::ll::ir::parse(&src, "t.ll", 0, &mut m).unwrap();
        let low = Lower::new(&m);
        let (funcs, globals, _) = low.reachable(&["main"]);
        let abi = low.word_abi(&["main"], &funcs, &globals);
        let names = |s: HashSet<String>| {
            let mut v: Vec<String> = s.into_iter().collect();
            v.sort();
            v
        };
        let (words, unsigned) = abi.seeds(&m.funcs["g"]);
        // `b` is unsigned and so a word too; `d` is neither.
        assert_eq!(names(words), ["b", "c"]);
        assert_eq!(names(unsigned), ["b"]);
        // A function that is not local has none.
        let (words, unsigned) = abi.seeds(&m.funcs["main"]);
        assert!(words.is_empty() && unsigned.is_empty());
    }

    #[test]
    fn a_table_without_returns_keeps_the_parameters_and_drops_the_returns() {
        let t = program(
            "  %r = call i64 @r(i64 -9)\n",
            "define internal i64 @r(i64 %p) {\nstart:\n  ret i64 %p\n}\n",
        );
        assert_eq!((t.param("r", 0), t.ret("r")), (State::Word, State::Word));
        let t = t.without_returns();
        assert_eq!((t.param("r", 0), t.ret("r")), (State::Word, State::Limbs));
        assert!(t.is_local("r"));
    }
}
