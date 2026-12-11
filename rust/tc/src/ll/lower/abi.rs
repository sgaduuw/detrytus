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
//! 6. The lowering itself calls it by name (`memcpy`, `memmove`,
//!    `memset`, `abort`), always with limbs.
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
//! # A parameter that is only truncated
//!
//! After the pass settles, a local function's `i64` parameter that is
//! not `Unsigned`, and that has at least one use, all of them a `trunc`
//! to 32 bits or fewer (#133), becomes [`Low32`](State::Low32). The
//! callee cannot tell the value from its low 32 bits, so a caller passes
//! just the low limb of its argument, one register, a constant's made at
//! the call (2^32 - 10 for -10), where the callee would have had to mask
//! the word. It is a fact about the callee's uses, not about the values
//! callers hold, so a `Low32` parameter says nothing of them (it is not
//! `is_word` or `is_unsigned`), and the callee takes its register as a
//! word and as unsigned, so its trunc is free.
//!
//! Nothing flows out of such a parameter: a trunc to an `i32` or narrower
//! is its only reader, and the value it makes is not an `i64`, so no
//! node of the graph reads the parameter, and the table that the pass
//! settled is still a fixed point with `Low32` in it. A parameter that is
//! also compared, stored, passed on (even to another `Low32`
//! parameter), returned, in a phi, truncated to more than 32 bits, or
//! unused, keeps its state. A return is never `Low32`.
//!
//! # The fixed point
//!
//! What a function knows of its values reads the states of its own
//! parameters and of the returns it calls, and what it passes and
//! returns sets states of other parameters and of its own return. So
//! every state starts at `Unsigned`, the best, and falls while some
//! value is worse: the greatest solution, which a cycle of calls keeps
//! unless something wide enters it. The states only fall, twice at
//! most, so the pass ends.
//!
//! The pass is one worklist over the values of the whole module (the
//! `Graph`). Its nodes are the `i64` values of the functions that pass
//! or return an `i64` to a local function, and the parameters and
//! returns of the local functions; each holds the two facts of word.rs
//! (fits a word, is 0 to 2^32 - 1). An edge says that one node holds a
//! fact only if another does: an input of a `phi`, `select` or
//! `freeze`, an argument of a call to the parameter it fills, a `ret`
//! value to its function's return, a callee's return to a call result.
//! A node that falls looks once at each edge that leaves it, so the
//! work is the number of values and edges, whatever the shape of the
//! calls: a chain of n calls costs n, and so does a function that calls
//! all of n links, where judging each function again for each fall
//! costs n squared. The result does not depend on the order of the
//! worklist, and is what `word::in_word_given` and `unsigned_given`
//! make of each function given the table: `WordAbi::seeds` is how the
//! lowering gets the table back into them.

use super::word::{
    Source, WORD_MAX, const_in_unsigned, const_in_word, division_inputs, guarded_adds, join_inputs,
    unsigned_source, word_source,
};
use super::*;

/// How an `i64` parameter or return travels. `Limbs`, `Word` and
/// `Unsigned` are the lattice of the pass, best last: what the values
/// that come in (or go out) are, so a state holds for every value that
/// crosses. `Low32` is not in it: it is a fact about the callee's uses,
/// given to a parameter after the pass has settled (see the module
/// documentation), so a state has no order and the pass compares the
/// three by [`State::rank`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
    /// One register, for a parameter only: the callee reads nothing but
    /// the low 32 bits of the value (every use is a `trunc` to 32 bits or
    /// fewer), and the caller passes just that low limb. Of the caller's
    /// value it says nothing: that may be any `i64`, so the register is
    /// not the value, and not evidence that the value is a word or
    /// unsigned. A return is never `Low32`.
    Low32,
}

impl State {
    /// Whether the register of a value in this state is the value, in the
    /// word range, so a word that holds it is a source for
    /// `word::in_word_given`. Not `Low32`: its register is only the low
    /// limb of the value.
    pub fn is_word(self) -> bool {
        matches!(self, State::Word | State::Unsigned)
    }

    /// Whether a value in this state is 0 to 2^32 - 1, so it is a source
    /// for `word::unsigned_given`.
    pub fn is_unsigned(self) -> bool {
        self == State::Unsigned
    }

    /// Whether it travels as one register, not two limbs.
    pub fn is_one_register(self) -> bool {
        self != State::Limbs
    }

    /// The place in the lattice of the pass, worst first; `Low32` is not
    /// in it.
    #[cfg(test)]
    fn rank(self) -> u8 {
        match self {
            State::Limbs => 0,
            State::Word => 1,
            State::Unsigned => 2,
            State::Low32 => unreachable!("Low32 is not a state the pass settles"),
        }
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
    /// The lowering calls it by name itself (`memcpy`, `memmove`,
    /// `memset` for the intrinsics, `abort` for a trap), passing limbs.
    Lowering,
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
    /// and the parameter an `i64` that every call gives a word, or that
    /// `f` only truncates.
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
    /// has none. A `Low32` parameter is both: inside `f` its register is
    /// all there is, and it is read only by truncs.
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
            // A `Low32` parameter is read by truncs alone: seeded as
            // unsigned, so the trunc is its register as it is.
            if s.is_word() || *s == State::Low32 {
                words.insert(p.clone());
            }
            if s.is_unsigned() || *s == State::Low32 {
                unsigned.insert(p.clone());
            }
        }
        (words, unsigned)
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

/// The functions the lowering calls by name on its own, with limbs.
const LOWERING_CALLS: [&str; 4] = ["memcpy", "memmove", "memset", "abort"];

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
            } else if LOWERING_CALLS.contains(&symbol(n).as_str()) {
                Keep::Lowering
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
        let mut g = Graph::default();
        // The parameters and returns, which the calls tie together.
        let mut params: HashMap<&str, Vec<Option<usize>>> = HashMap::new();
        let mut rets: HashMap<&str, usize> = HashMap::new();
        let i64t = Ty::Int(64);
        for name in funcs {
            if !abi.params.contains_key(name) {
                continue;
            }
            let f = &self.m.funcs[name];
            let ps = f.params.iter().map(|(t, _)| (*t == i64t).then(|| g.node()));
            params.insert(name, ps.collect());
            if f.ret == i64t {
                rets.insert(name, g.node());
            }
        }
        let takes_i64 = |g: &str| params.get(g).is_some_and(|p| p.iter().any(Option::is_some));
        for name in funcs {
            let f = &self.m.funcs[name];
            let passes = f.blocks.iter().flat_map(|b| &b.instrs).any(|ins| {
                matches!(&ins.op, Op::Call { callee: Val::Const(Const::Global(g)), .. }
                    if takes_i64(g))
            });
            if passes || rets.contains_key(name.as_str()) {
                g.function(f, params.get(name.as_str()), &params, &rets);
            }
        }
        g.settle();
        for (name, ps) in params {
            let slots = abi.params.get_mut(name).expect("a local function is in the table");
            for (slot, p) in slots.iter_mut().zip(ps) {
                *slot = p.map_or(State::Limbs, |p| g.state(p));
            }
        }
        for (name, r) in rets {
            abi.rets.insert(name.to_string(), g.state(r));
        }
        self.truncated_params(funcs, abi);
    }

    /// Give `Low32` to each parameter that its function only truncates
    /// (#133), unless every caller already passes it unsigned, which is
    /// one register as it is.
    fn truncated_params(&self, funcs: &[String], abi: &mut WordAbi) {
        let i64t = Ty::Int(64);
        for name in funcs {
            let Some(states) = abi.params.get_mut(name) else { continue };
            let f = &self.m.funcs[name];
            // Per parameter: read by a trunc to 32 bits or fewer, and
            // read in any other way.
            let mut trunc: HashSet<&str> = HashSet::new();
            let mut other: HashSet<&str> = HashSet::new();
            let ps: HashSet<&str> = f
                .params
                .iter()
                .zip(states.iter())
                .filter(|((t, _), s)| *t == i64t && **s != State::Unsigned)
                .map(|((_, p), _)| p.as_str())
                .collect();
            if ps.is_empty() {
                continue;
            }
            for ins in f.blocks.iter().flat_map(|b| &b.instrs) {
                match &ins.op {
                    Op::Cast { op, from, v: Val::Local(u), to, .. }
                        if op == "trunc"
                            && *from == i64t
                            && matches!(self.resolve(to), Ok(Ty::Int(b)) if b <= 32) =>
                    {
                        trunc.insert(u);
                    }
                    op => other.extend(instr_uses(op)),
                }
            }
            for ((_, p), s) in f.params.iter().zip(states.iter_mut()) {
                if ps.contains(p.as_str())
                    && trunc.contains(p.as_str())
                    && !other.contains(p.as_str())
                {
                    *s = State::Low32;
                }
            }
        }
    }
}

/// How the facts of one value reach another.
#[derive(Clone, Copy, Debug)]
enum Edge {
    /// Both: a join's input, or a call result and the return it reads.
    Both,
    /// The word fact only, or the unsigned fact only, for a call result
    /// that only one of them reads off the return.
    Word,
    Unsigned,
    /// An argument to its parameter, or a returned value to its
    /// function's return: what `level` says of the value, as a state.
    Level,
}

/// The facts of the values the pass reads, across the whole module: the
/// `i64` values of the functions that pass or return one, and each local
/// function's parameters and returns.
///
/// Each node has the two facts `word::in_word_given` and
/// `word::unsigned_given` mark a value with: it fits a word, and it is
/// 0 to 2^32 - 1. Both start true, the best, and fall; an edge says
/// which facts of one node hold only if those of another do. A
/// parameter or return is a node too, and its [`State`] is read off the
/// two facts, so a call is an edge from each argument to a parameter,
/// and from a callee's return to its result.
///
/// The greatest solution of these edges is what `in_word_given` and
/// `unsigned_given` make of each function given the table: the table is
/// its fixed point.
#[derive(Default)]
struct Graph {
    word: Vec<bool>,
    unsigned: Vec<bool>,
    /// The edges that leave each node.
    out: Vec<Vec<(usize, Edge)>>,
}

impl Graph {
    fn node(&mut self) -> usize {
        self.word.push(true);
        self.unsigned.push(true);
        self.out.push(Vec::new());
        self.word.len() - 1
    }

    /// `to` holds the facts only if `from` does.
    fn edge(&mut self, from: usize, to: usize, e: Edge) {
        self.out[from].push((to, e));
    }

    /// `to` does not hold the word fact (`Edge::Word`) or the unsigned
    /// fact (`Edge::Unsigned`).
    fn never(&mut self, to: usize, fact: Edge) {
        match fact {
            Edge::Word => self.word[to] = false,
            _ => self.unsigned[to] = false,
        }
    }

    /// `to` holds neither fact.
    fn never_marked(&mut self, to: usize) {
        self.never(to, Edge::Word);
        self.never(to, Edge::Unsigned);
    }

    /// The facts of `v` flowing into `to`: the node of a name, or what
    /// a constant is worth. A name with no node is never marked.
    fn input(&mut self, names: &HashMap<&str, usize>, v: &Val, to: usize, e: Edge) {
        match v {
            Val::Local(n) => match names.get(n.as_str()) {
                Some(from) => self.edge(*from, to, e),
                None => self.never_marked(to),
            },
            Val::Const(Const::Int(k)) => {
                if !const_in_word(*k) {
                    self.never(to, Edge::Word);
                }
                if !const_in_unsigned(*k) {
                    self.never(to, Edge::Unsigned);
                }
            }
            // Anything will do for an argument or a return, nothing for
            // a join: `undef` there is not known to be in range.
            Val::Const(Const::Undef | Const::Zero) if matches!(e, Edge::Level) => {}
            Val::Const(_) => self.never_marked(to),
        }
    }

    /// The node `n` of a result that is made by `op`, for the fact `bit`
    /// (`Edge::Word` or `Edge::Unsigned`), when it is not a join: it
    /// holds if guarded or a source, or as the return of the callee does.
    fn fact(
        &mut self,
        n: usize,
        bit: Edge,
        (src, guarded): (Source, bool),
        rets: &HashMap<&str, usize>,
    ) {
        match src {
            _ if guarded => {}
            Source::Yes => {}
            Source::Ret(g) => match rets.get(g) {
                Some(r) => self.edge(*r, n, bit),
                None => self.never(n, bit),
            },
            Source::No => self.never(n, bit),
        }
    }

    /// The nodes of the values of `f`, and the edges into them and into
    /// the parameters and return that `f` feeds.
    fn function(
        &mut self,
        f: &Function,
        own: Option<&Vec<Option<usize>>>,
        params: &HashMap<&str, Vec<Option<usize>>>,
        rets: &HashMap<&str, usize>,
    ) {
        let (gw, gu) = (guarded_adds(f, WORD_MAX), guarded_adds(f, M32));
        let instrs = || f.blocks.iter().flat_map(|b| &b.instrs);
        // The values with a node: parameters, and every result a source
        // or a join can mark. Any other is never marked.
        let mut names: HashMap<&str, usize> = HashMap::new();
        for ((_, p), n) in f.params.iter().zip(own.into_iter().flatten()) {
            if let Some(n) = n {
                names.insert(p, *n);
            }
        }
        for ins in instrs() {
            let Some(res) = ins.res.as_deref() else { continue };
            if word_source(&ins.op) != Source::No
                || unsigned_source(&ins.op) != Source::No
                || gw.contains(res)
                || gu.contains(res)
                || join_inputs(&ins.op).is_some()
                || division_inputs(&ins.op).is_some()
            {
                names.insert(res, self.node());
            }
        }
        for ins in instrs() {
            if let Some(res) = ins.res.as_deref()
                && let Some(&n) = names.get(res)
            {
                // As `closure` has it: a source or a guarded add is
                // marked whatever its inputs are, a join if all are.
                if let Some(inputs) = join_inputs(&ins.op) {
                    for v in inputs {
                        self.input(&names, v, n, Edge::Both);
                    }
                } else if let Some(inputs) = division_inputs(&ins.op) {
                    // A word if both operands are, never unsigned.
                    for v in inputs {
                        self.input(&names, v, n, Edge::Word);
                    }
                    self.never(n, Edge::Unsigned);
                } else {
                    let w = (word_source(&ins.op), gw.contains(res));
                    let u = (unsigned_source(&ins.op), gu.contains(res));
                    self.fact(n, Edge::Word, w, rets);
                    self.fact(n, Edge::Unsigned, u, rets);
                }
            }
            match &ins.op {
                Op::Call { callee: Val::Const(Const::Global(g)), args, .. } => {
                    let ps = params.get(g.as_str()).into_iter().flatten();
                    for ((t, v), p) in args.iter().zip(ps) {
                        if let (Ty::Int(64), Some(p)) = (t, p) {
                            self.input(&names, v, *p, Edge::Level);
                        }
                    }
                }
                Op::Ret(Some((Ty::Int(64), v))) => {
                    if let Some(r) = rets.get(f.name.as_str()) {
                        self.input(&names, v, *r, Edge::Level);
                    }
                }
                _ => {}
            }
        }
    }

    /// Let every fall reach what depends on it, to the greatest
    /// solution. A node falls at most twice, and its edges are looked
    /// at once for each fall, so the work is the size of the graph.
    fn settle(&mut self) {
        let mut queue: Vec<usize> = (0..self.word.len()).collect();
        while let Some(x) = queue.pop() {
            let (w, u) = (self.word[x], self.unsigned[x]);
            for &(y, e) in &self.out[x] {
                let (cw, cu) = match e {
                    Edge::Both => (w, u),
                    Edge::Word => (w, true),
                    Edge::Unsigned => (true, u),
                    Edge::Level => (w || u, u),
                };
                if (self.word[y] && !cw) || (self.unsigned[y] && !cu) {
                    self.word[y] &= cw;
                    self.unsigned[y] &= cu;
                    queue.push(y);
                }
            }
        }
    }

    /// The state a parameter or return has: unsigned if it holds that,
    /// else a word if it holds that.
    fn state(&self, n: usize) -> State {
        if self.unsigned[n] {
            State::Unsigned
        } else if self.word[n] {
            State::Word
        } else {
            State::Limbs
        }
    }
}

/// Check that `abi` is a fixed point, the way the lowering sees the
/// functions `funcs`: with the seeds `abi` gives each, `in_word_given`
/// and `unsigned_given` (the per-function judgement the pass replaces
/// with one graph) mark values that, over every call and every `ret`,
/// give each parameter and return exactly the state `abi` has. It does
/// not say the fixed point is the greatest; the fuzz does.
#[cfg(test)]
pub(super) fn assert_fixed_point(low: &Lower, funcs: &[String], abi: &WordAbi) {
    use super::word::{in_word_given, unsigned_given};
    let i64t = Ty::Int(64);
    let level = |v: &Val, w: &HashSet<String>, u: &HashSet<String>| match v {
        Val::Local(n) if u.contains(n) => State::Unsigned,
        Val::Local(n) if w.contains(n) => State::Word,
        Val::Const(Const::Int(k)) if const_in_unsigned(*k) => State::Unsigned,
        Val::Const(Const::Int(k)) if const_in_word(*k) => State::Word,
        Val::Const(Const::Undef | Const::Zero) => State::Unsigned,
        _ => State::Limbs,
    };
    let worse = |a: State, b: State| if a.rank() <= b.rank() { a } else { b };
    let mut params: HashMap<(&str, usize), State> = HashMap::new();
    let mut rets: HashMap<&str, State> = HashMap::new();
    for name in funcs {
        let f = &low.m.funcs[name];
        let (sw, su) = abi.seeds(f);
        let w = in_word_given(f, &guarded_adds(f, WORD_MAX), sw, abi);
        let u = unsigned_given(f, &guarded_adds(f, M32), su, abi);
        for ins in f.blocks.iter().flat_map(|b| &b.instrs) {
            match &ins.op {
                Op::Call { callee: Val::Const(Const::Global(g)), args, .. } if abi.is_local(g) => {
                    for (k, (_, v)) in args.iter().enumerate().filter(|(_, (t, _))| *t == i64t) {
                        let at = params.entry((g.as_str(), k)).or_insert(State::Unsigned);
                        *at = worse(*at, level(v, &w, &u));
                    }
                }
                Op::Ret(Some((t, v))) if *t == i64t && abi.is_local(name) => {
                    let at = rets.entry(name.as_str()).or_insert(State::Unsigned);
                    *at = worse(*at, level(v, &w, &u));
                }
                _ => {}
            }
        }
    }
    for name in funcs.iter().filter(|n| abi.is_local(n)) {
        let f = &low.m.funcs[name];
        for (k, (t, _)) in f.params.iter().enumerate() {
            let want = if *t == i64t {
                params.get(&(name.as_str(), k)).copied().unwrap_or(State::Unsigned)
            } else {
                State::Limbs
            };
            // `Low32` is the callee's own fact: it stands where the
            // callers' state is not unsigned, and then holds nothing of it.
            let got = match abi.param(name, k) {
                State::Low32 => {
                    assert_ne!(want, State::Unsigned, "parameter {k} of {name} is Low32");
                    want
                }
                s => s,
            };
            assert_eq!(got, want, "parameter {k} of {name}");
        }
        let want = if f.ret == i64t {
            rets.get(name.as_str()).copied().unwrap_or(State::Unsigned)
        } else {
            State::Limbs
        };
        assert_eq!(abi.ret(name), want, "return of {name}");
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
        let abi = low.word_abi(roots, &funcs, &globals);
        assert_fixed_point(&low, &funcs, &abi);
        abi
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
    fn a_signed_division_of_words_passes_a_word_never_unsigned() {
        // g divides its parameter by 3 and passes the result on (#120):
        // a word if g's parameter is one, never unsigned (a remainder can
        // be negative), and limbs if the caller's value is wide.
        let g = "define internal void @g(i64 %p) {\nstart:\n  %n = srem i64 %p, 3\n  \
                 call void @h(i64 %n)\n  ret void\n}\n\
                 define internal void @h(i64 %p) {\nstart:\n  ret void\n}\n";
        let t = program(CALL_G, g);
        assert_eq!((t.param("g", 0), t.param("h", 0)), (State::Unsigned, State::Word));
        let t = program("  call void @g(i64 -5)\n", g);
        assert_eq!((t.param("g", 0), t.param("h", 0)), (State::Word, State::Word));
        let t = program("  call void @g(i64 %wide)\n", g);
        assert_eq!((t.param("g", 0), t.param("h", 0)), (State::Limbs, State::Limbs));
    }

    #[test]
    fn a_guarded_add_is_a_word_or_unsigned_by_its_bound() {
        // An `add` of 1 where an unsigned compare against N bounds the
        // operand (#119): 0 to N is unsigned when N fits 32 bits, a
        // word when it only fits the word range.
        let g = |n: u64| {
            format!(
                "define internal void @g(i64 %p) {{\nstart:\n  %c = icmp ult i64 %p, {n}\n  \
                 br i1 %c, label %in, label %out\nin:\n  %n = add i64 %p, 1\n  \
                 call void @h(i64 %n)\n  ret void\nout:\n  ret void\n}}\n\
                 define internal void @h(i64 %p) {{\nstart:\n  ret void\n}}\n"
            )
        };
        let t = program(CALL_G, &g(100));
        assert_eq!(t.param("h", 0), State::Unsigned);
        let t = program(CALL_G, &g(1 << 32));
        assert_eq!(t.param("h", 0), State::Word);
        let t = program(CALL_G, &g(1 << 42));
        assert_eq!(t.param("h", 0), State::Limbs);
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
    fn a_function_the_lowering_calls_by_name_keeps_limbs() {
        for name in ["memcpy", "memmove", "memset", "abort"] {
            let f = format!("define internal void @{name}(i64 %p) {{\nstart:\n  ret void\n}}\n");
            let t = program(&format!("  call void @{name}(i64 5)\n"), &f);
            assert_eq!(t.kept(name), Some(Keep::Lowering), "{name}");
            assert!(!t.is_local(name), "{name}");
        }
    }

    /// `@g(i64 %p)` with `body` after its entry, and what it needs.
    fn trunc_callee(body: &str) -> String {
        format!(
            "declare void @sink(i32)\ndeclare void @sink64(i64)\n\
             define internal void @g(i64 %p) {{\nstart:\n{body}  ret void\n}}\n"
        )
    }

    /// The state of `@g`'s parameter for a callee that does `body` with
    /// it, called with `arg`.
    fn param_with(body: &str, arg: &str) -> State {
        program(&format!("  call void @g(i64 {arg})\n"), &trunc_callee(body)).param("g", 0)
    }

    const TRUNC: &str = "  %t = trunc i64 %p to i32\n  call void @sink(i32 %t)\n";

    #[test]
    fn a_parameter_only_truncated_is_low32_for_word_and_limb_callers() {
        // -9 is a word and not unsigned: the shape of retry_if.
        assert_eq!(param_with(TRUNC, "-9"), State::Low32);
        // A wide value the callers hold in limbs: only its low limb is read.
        assert_eq!(param_with(TRUNC, "%wide"), State::Low32);
        assert_eq!(param_with(TRUNC, "3812798742494"), State::Low32);
        // One caller of each kind.
        let t = program("  call void @g(i64 5)\n  call void @g(i64 %wide)\n", &trunc_callee(TRUNC));
        assert_eq!(t.param("g", 0), State::Low32);
    }

    #[test]
    fn a_parameter_only_truncated_stays_unsigned_when_every_caller_is() {
        assert_eq!(param_with(TRUNC, "5"), State::Unsigned);
        assert_eq!(param_with(TRUNC, "4294967295"), State::Unsigned);
    }

    #[test]
    fn a_truncation_to_32_bits_or_fewer_counts_each_time() {
        let many = "  %a = trunc i64 %p to i8\n  %b = trunc i64 %p to i16\n  \
                    %c = trunc nuw i64 %p to i32\n  %d = trunc i64 %p to i1\n  \
                    call void @sink(i32 %c)\n";
        assert_eq!(param_with(many, "-9"), State::Low32);
    }

    #[test]
    fn any_other_use_of_a_truncated_parameter_keeps_its_state() {
        let uses = [
            ("compared", "  %c = icmp eq i64 %p, 7\n"),
            ("stored", "  store i64 %p, ptr @slot, align 8\n"),
            ("passed to a declaration", "  call void @sink64(i64 %p)\n"),
            ("forwarded to a local", "  call void @h(i64 %p)\n"),
            ("added", "  %n = add i64 %p, 1\n"),
            ("shifted", "  %n = lshr i64 %p, 32\n"),
            ("selected", "  %n = select i1 true, i64 %p, i64 3\n"),
            ("frozen", "  %n = freeze i64 %p\n"),
            ("truncated to 48 bits", "  %n = trunc i64 %p to i48\n"),
            ("truncated to 33 bits", "  %n = trunc i64 %p to i33\n"),
            ("cast to a pointer", "  %n = inttoptr i64 %p to ptr\n"),
        ];
        for (what, body) in uses {
            let rest = format!(
                "@slot = internal global i64 0\n\
                 define internal void @h(i64 %p) {{\nstart:\n  ret void\n}}\n{}",
                trunc_callee(&format!("{TRUNC}{body}"))
            );
            let t = program("  call void @g(i64 -9)\n", &rest);
            assert_eq!(t.param("g", 0), State::Word, "{what}");
        }
        // The same for a function that returns the parameter.
        let g = "define internal i64 @g(i64 %p) {\nstart:\n  %t = trunc i64 %p to i32\n  \
                 ret i64 %p\n}\n";
        let t = program("  %v = call i64 @g(i64 -9)\n", g);
        assert_eq!(t.param("g", 0), State::Word);
    }

    #[test]
    fn a_truncated_parameter_in_a_phi_is_not_low32() {
        let g = "define internal void @g(i64 %p, i1 %c) {\nstart:\n  \
                 br i1 %c, label %a, label %b\na:\n  br label %j\nb:\n  br label %j\nj:\n  \
                 %x = phi i64 [ %p, %a ], [ 3, %b ]\n  %t = trunc i64 %x to i32\n  ret void\n}\n";
        let t = program("  call void @g(i64 -9, i1 true)\n", g);
        assert_eq!(t.param("g", 0), State::Word);
    }

    #[test]
    fn an_unused_parameter_is_not_low32() {
        assert_eq!(param_with("", "-9"), State::Word);
        assert_eq!(param_with("", "%wide"), State::Limbs);
    }

    #[test]
    fn a_kept_function_s_truncated_parameter_is_limbs() {
        // Address taken, and a root: the old convention, whatever the uses.
        let t = program("  call void @g(i64 -9)\n  call void @use(ptr @g)\n", &trunc_callee(TRUNC));
        assert_eq!((t.kept("g"), t.param("g", 0)), (Some(Keep::AddressTaken), State::Limbs));
        let src = format!(
            "define void @main() {{\nstart:\n  call void @g(i64 -9)\n  ret void\n}}\n{}",
            trunc_callee(TRUNC)
        );
        let t = table(&src, &["main", "g"]);
        assert_eq!((t.kept("g"), t.param("g", 0)), (Some(Keep::Root), State::Limbs));
    }

    #[test]
    fn a_return_is_never_low32() {
        // A function that only has its result truncated by the caller.
        let t = program(
            "  %v = call i64 @r(ptr %q)\n  %t = trunc i64 %v to i32\n",
            "define internal i64 @r(ptr %q) {\nstart:\n  %v = load i64, ptr %q, align 8\n  ret i64 %v\n}\n",
        );
        assert_eq!(t.ret("r"), State::Limbs);
    }

    #[test]
    fn each_parameter_is_low32_on_its_own_uses() {
        let g = "declare void @sink(i32)\n\
                 define internal i32 @g(i64 %a, i64 %b, i64 %c) {\nstart:\n  \
                 %t = trunc i64 %a to i32\n  %u = trunc i64 %c to i32\n  \
                 %w = add i64 %b, 1\n  %v = trunc i64 %w to i32\n  \
                 %r = add i32 %t, %u\n  %s = add i32 %r, %v\n  ret i32 %s\n}\n";
        let t = program("  %r = call i32 @g(i64 -9, i64 -9, i64 %wide)\n", g);
        let states: Vec<State> = (0..3).map(|k| t.param("g", k)).collect();
        assert_eq!(states, [State::Low32, State::Word, State::Low32]);
    }

    #[test]
    fn the_seeds_make_a_low32_parameter_a_word_and_unsigned() {
        let g = "define internal void @g(i64 %a, i64 %b) {\nstart:\n  \
                 %t = trunc i64 %a to i32\n  %c = icmp eq i64 %b, 1\n  ret void\n}\n";
        let src = format!(
            "define void @main(ptr %q) {{\nstart:\n  %w = load i64, ptr %q, align 8\n  \
             call void @g(i64 %w, i64 -9)\n  ret void\n}}\n{g}"
        );
        let mut m = Module::default();
        crate::ll::ir::parse(&src, "t.ll", 0, &mut m).unwrap();
        let low = Lower::new(&m);
        let (funcs, globals, _) = low.reachable(&["main"]);
        let abi = low.word_abi(&["main"], &funcs, &globals);
        assert_eq!((abi.param("g", 0), abi.param("g", 1)), (State::Low32, State::Word));
        let (words, unsigned) = abi.seeds(&m.funcs["g"]);
        assert_eq!((words.contains("a"), unsigned.contains("a")), (true, true));
        assert_eq!((words.contains("b"), unsigned.contains("b")), (true, false));
    }
}
