//! The litmus table as guest programs under the JIT (#114, stage 5,
//! PR 5): one table, two runners. litmus.rs runs each case's
//! operations through Ports from Rust; here each case is made into a
//! guest program, its harts run on their threads with the JIT compiling
//! from the first visit (`Parallel::use_jit(1)`), and no try may end in
//! the forbidden outcome. So the accesses that race are compiled code's
//! own loads, stores and fences, as under `run --threads`. Interpreted,
//! a guest shows no reordering at all (CONTEXT.md, #114 stage 4), so
//! only the compiled run is made.
//!
//! A try is as at the Port: each hart's reset, a meet, its shape, its
//! loads stored to a line of its own, a meet, the leading hart (hart 0)
//! reading the outcome, a meet. A meet is an `amoadd` to the meet word,
//! then a poll of it, compiled, until every hart has arrived, then
//! `fence r, rw`: the poll is a plain load, and the fence keeps the
//! hart's next loads after it, as the Port meet's Acquire load does.
//! The AMO ends a compiled run, so the poll and the shape after it are
//! one compiled function and nothing of the thread's loop runs between
//! them.
//!
//! The leading hart keeps a table of the distinct outcomes in RAM, with
//! how often each came, and after the run the host judges each with the
//! case's own `forbidden`. A run that stops moving is given up through
//! `Tend::stop`, watching a word the leading hart writes after each try.
//!
//! Every case is checked to have run compiled: each hart may run at most
//! `INTERPRETED_PER_100_TRIES` instructions interpreted (`Report::compiled`
//! against `instret`), or a JIT that quietly stopped compiling a shape
//! would pass with nothing tested. Twins are printed, as at the Port;
//! CONTEXT.md records which showed here. The first case given up ends
//! the table: a harness that stalls once will stall again, and 20 s a
//! case would outlast CI's step before anything was printed.
//!
//! What the guest forms leave out or change:
//! - `fence.i`, a fetch and a page walk's load have no guest form, so
//!   "MP+fence w,w+fence.i" and "MP+fence w,w+page walk" run at the Port
//!   only: `fence.i` is never compiled, and a walk needs paging, for an
//!   emulator property the Port case pins.
//! - A twin's `fence` with empty sets is a raw word: the assembler
//!   refuses empty sets. Compiled, it still calls the memory's `fence`,
//!   which does nothing for it, so the twin makes the calls a build
//!   without that barrier would.
//! - Every `lr`, `sc` and AMO in a shape carries `.aqrl`. The Port is
//!   not told `aq` or `rl` (mapping.rs pins that), so the run is the
//!   same as with the suffixes a case's name gives, and with both each
//!   program is one isa.md 5.5 holds to the case's rule.
//! - `Reserve`, another context's `lr` before a try, is the next hart's
//!   `lr`, behind one more meet, so it reserves after the word's reset.
//! - A dependency is on a zero made from the loaded register
//!   (`sub t0, r, r`), which compiled code computes, not folds.

use std::fmt::Write as _;

use detrytus_asm::assemble;

use super::*;

/// The program in RAM page 0, the words and the lines below in page 1.
const PAGES: i64 = 2;

/// Line `k` of RAM page 1: lines 0 to 2 hold the words (`Word::addr`),
/// each 81 trytes, a host cache line of its own, from the next.
const fn line(k: i64) -> i64 {
    19_683 + 81 * k
}

/// The meet word.
const MET: i64 = line(3);
/// Hart h's loads, one word each, at `RESULTS + 81 h`.
const RESULTS: i64 = line(4);
/// Tries ended, which the leading hart stores after each.
const PROGRESS: i64 = line(8);
/// How many distinct outcomes the table holds; whether one more came
/// than it can; how many times an `sc` failed.
const ENTRIES: i64 = line(9);
const OVERFLOW: i64 = ENTRIES + 3;
const FAILED_SC: i64 = ENTRIES + 6;
/// The outcome of the try just ended, as the leading hart gathers it.
const CURRENT: i64 = line(10);
/// The outcomes seen, each a count and then the outcome's values.
const TABLE: i64 = line(11);
const MAX_OUTCOMES: i64 = 64;

/// What a hart's code keeps in registers: its tries left (s2), its meet
/// target (s7), the meet word (s8), 1 (t5), the words (s3 to s5), its
/// result line (s6), what it loads (`LOADS`), values other than 0 and 1
/// that it stores (`VALUES`). t0 to t3 are scratch; t4 is the meet's;
/// the leading hart also uses t6, a5 and tp, its table's count.
const LOADS: [&str; REGS] = ["a0", "a1", "a3", "a4"];
const VALUES: [&str; 4] = ["s0", "s1", "gp", "ra"];

fn word(w: Word) -> &'static str {
    ["s3", "s4", "s5"][w.0]
}

/// The equates and hart 0's start of the others.
const PRELUDE: &str = r#"
        .equ  SLOTS, -59049       # hart h's slot is centred on SLOTS + 27*h
        .equ  LOCAL, -78732       # the accessing hart's own slot
        .equ  START_PC, -9
        .equ  CONTROL, -3
        .equ  POWER, -39366
"#;

impl Rmw {
    /// The guest code that does what `of` does, from the word whose
    /// address is in `w`, through t0.
    fn guest(self, w: &str) -> String {
        let change = match self {
            Rmw::Inc => "addi  t0, t0, 1".to_string(),
            Rmw::LowTwoOnes => {
                let low = 2 * TRYTE_TRITS;
                format!(
                    "shi   t0, t0, -{low}\n        shi   t0, t0, {low}\n        \
                     addi  t0, t0, {}",
                    1 + TRYTE_MOD
                )
            }
        };
        format!("lw    t0, 0({w})\n        {change}\n        sw    t0, 0({w})")
    }
}

/// `fence`'s sets as the assembler spells them.
fn set(s: i64) -> &'static str {
    match s {
        R => "r",
        W => "w",
        _ if s == R + W => "rw",
        _ => unreachable!("no case orders the set {s}"),
    }
}

/// Assembly text, with labels of its own.
#[derive(Default)]
struct Asm {
    text: String,
    labels: usize,
}

impl Asm {
    fn put(&mut self, line: &str) {
        writeln!(self.text, "        {line}").unwrap();
    }

    fn label(&mut self) -> String {
        self.labels += 1;
        format!("g{}", self.labels)
    }

    fn at(&mut self, label: &str) {
        writeln!(self.text, "{label}:").unwrap();
    }

    /// Wait until every one of `n` harts has arrived at this meet.
    fn meet(&mut self, n: usize) {
        let poll = self.label();
        self.put(&format!("addi  s7, s7, {n}"));
        self.put("amoadd t4, t5, (s8)");
        self.at(&poll);
        self.put("lw    t4, 0(s8)");
        self.put(&format!("blt   t4, s7, {poll}"));
        self.put("fence r, rw");
    }
}

/// One hart's code as it is made: its values' registers, and how many
/// values it has loaded in this part of the try.
struct HartCode<'a> {
    asm: &'a mut Asm,
    values: Vec<i64>,
    loaded: usize,
}

impl HartCode<'_> {
    fn value(&self, v: i64) -> &'static str {
        match v {
            0 => "zero",
            1 => "t5",
            _ => VALUES[self.values.iter().position(|&x| x == v).expect("collected")],
        }
    }

    /// A new label, here.
    fn mark(&mut self) -> String {
        let label = self.asm.label();
        self.asm.at(&label);
        label
    }

    /// The register the next load goes to.
    fn load(&mut self) -> &'static str {
        self.loaded += 1;
        LOADS[self.loaded - 1]
    }

    /// The register the last load went to, for a dependency on it.
    fn last(&self) -> &'static str {
        LOADS[self.loaded - 1]
    }

    /// `op` as guest code, or why it has none.
    fn op(&mut self, op: Op) -> Result<(), &'static str> {
        let text = match op {
            St(w, v) => format!("sw    {}, 0({})", self.value(v), word(w)),
            Ld(w) => format!("lw    {}, 0({})", self.load(), word(w)),
            LdTryte(w, at) => format!("lt    {}, {at}({})", self.load(), word(w)),
            StTryte(w, at, t) => format!("st    {}, {at}({})", self.value(t), word(w)),
            Await(w) => {
                let (poll, r) = (self.mark(), self.load());
                format!("lw    {r}, 0({})\n        beqz  {r}, {poll}", word(w))
            }
            Fence(0, 0) => {
                format!(".word {}", isa::encode(isa::by_name("fence").unwrap(), &[]).unwrap())
            }
            Fence(pred, succ) => format!("fence {}, {}", set(pred), set(succ)),
            FenceI => return Err("fence.i is never compiled"),
            Fetch(_) => return Err("a fetch has no guest form"),
            WalkAwait(_) | Walk(_) => return Err("a page walk needs paging"),
            Lr(w) => format!("lr.aqrl {}, ({})", self.load(), word(w)),
            LrAwait(w) => {
                let (poll, r) = (self.mark(), self.load());
                format!("lr.aqrl {r}, ({})\n        beqz  {r}, {poll}", word(w))
            }
            Sc(w, v) => {
                let held = self.asm.label();
                format!(
                    "sc.aqrl t0, {}, ({})\n        beqz  t0, {held}\n        \
                     li    t1, {FAILED_SC}\n        amoadd t0, t5, (t1)\n{held}:",
                    self.value(v),
                    word(w)
                )
            }
            LrScAdd(w) => {
                let (again, w) = (self.mark(), word(w));
                format!(
                    "lr.aqrl t0, ({w})\n        addi  t0, t0, 1\n        \
                     sc.aqrl t1, t0, ({w})\n        bnez  t1, {again}"
                )
            }
            AmoSwap(w, v) => {
                format!("amoswap.aqrl {}, {}, ({})", self.load(), self.value(v), word(w))
            }
            AmoAdd(w, v) => format!("amoadd.aqrl t0, {}, ({})", self.value(v), word(w)),
            AmoAwait(w) => {
                let (poll, r) = (self.mark(), self.load());
                format!("amoadd.aqrl {r}, zero, ({})\n        beqz  {r}, {poll}", word(w))
            }
            LdSt(w, rmw) => rmw.guest(word(w)),
            LdAddr(w) => {
                let zero = format!("sub   t0, {r}, {r}", r = self.last());
                format!(
                    "{zero}\n        add   t1, {}, t0\n        lw    {}, 0(t1)",
                    word(w),
                    self.load()
                )
            }
            StData(w, v) => format!(
                "sub   t0, {r}, {r}\n        add   t0, t0, {}\n        sw    t0, 0({})",
                self.value(v),
                word(w),
                r = self.last()
            ),
            StCtrl(w, v) => {
                let past = self.asm.label();
                format!(
                    "sub   t0, {r}, {r}\n        bnez  t0, {past}\n        sw    {}, 0({})\n{past}:",
                    self.value(v),
                    word(w),
                    r = self.last()
                )
            }
            // Its registers are set before the try (`prepare`): a block
            // operation moves them.
            Fill(_, _, _, t) => format!("tfill t2, {}, t3", self.value(t)),
            Reserve(w) => format!("lr    t0, ({})", word(w)),
        };
        self.asm.put(&text);
        Ok(())
    }

    /// What a `Fill` needs before the try: its address and count.
    fn prepare(&mut self, ops: &[Op]) {
        for &op in ops {
            if let Fill(w, at, k, _) = op {
                self.asm.put(&format!("addi  t2, {}, {at}", word(w)));
                self.asm.put(&format!("li    t3, {k}"));
            }
        }
    }
}

/// The values other than 0 and 1 that `ops` store.
fn values(ops: &[Op]) -> Vec<i64> {
    let mut found = Vec::new();
    for &op in ops {
        let v = match op {
            St(_, v) | StTryte(_, _, v) | Sc(_, v) | AmoSwap(_, v) | AmoAdd(_, v) => v,
            StData(_, v) | StCtrl(_, v) | Fill(_, _, _, v) => v,
            _ => continue,
        };
        if v != 0 && v != 1 && !found.contains(&v) {
            found.push(v);
        }
    }
    found
}

/// How many values `ops` load (`Outcome::r`'s slots).
fn loads(ops: &[Op]) -> usize {
    let mut hart = HartCode { asm: &mut Asm::default(), values: values(ops), loaded: 0 };
    for &op in ops {
        let _ = hart.op(op);
    }
    hart.loaded
}

/// `case`'s reset with `harts` as one guest program, `tries` times: or
/// why it has no guest form.
fn program(case: &Case, harts: &[&[Op]], tries: u64) -> Result<String, &'static str> {
    let n = harts.len();
    let numbers = hart_numbers(n as i64);
    let slots: Vec<usize> = harts.iter().map(|ops| loads(ops)).collect();
    // A `Reserve` in hart h's reset is the next hart's, after one more
    // meet.
    let mut reserves = vec![Vec::new(); n];
    for (h, reset) in case.reset.iter().enumerate() {
        reserves[(h + 1) % n].extend(reset.iter().filter(|op| matches!(op, Reserve(_))));
    }
    let reserving = reserves.iter().any(|r| !r.is_empty());
    let mut asm = Asm::default();
    asm.text.push_str(PRELUDE);
    asm.put("li    t2, 1");
    for (h, &number) in numbers.iter().enumerate().skip(1) {
        asm.put(&format!("la    t1, hart{h}"));
        asm.put(&format!("li    s0, SLOTS + ({})", 27 * number));
        asm.put("sw    t1, START_PC(s0)");
        asm.put("sw    t2, CONTROL(s0)");
    }
    for (h, &ops) in harts.iter().enumerate() {
        let reset: Vec<Op> =
            case.reset[h].iter().copied().filter(|op| !matches!(op, Reserve(_))).collect();
        let all: Vec<Op> = reset.iter().chain(ops.iter()).copied().collect();
        let mut hart = HartCode { asm: &mut asm, values: values(&all), loaded: 0 };
        assert!(hart.values.len() <= VALUES.len(), "{}: too many values", case.name);
        hart.asm.at(&format!("hart{h}"));
        for (reg, v) in VALUES.iter().zip(&hart.values) {
            hart.asm.put(&format!("li    {reg}, {v}"));
        }
        for (w, k) in WORDS.iter().zip(0..) {
            hart.asm.put(&format!("li    {}, {}", word(*w), line(k)));
        }
        for line in [
            format!("li    s2, {tries}"),
            "li    s7, 0".into(),
            "li    t5, 1".into(),
            format!("li    s8, {MET}"),
            format!("li    s6, {}", RESULTS + 81 * h as i64),
            "li    tp, 0".into(),
        ] {
            hart.asm.put(&line);
        }
        let again = format!("try{h}");
        hart.asm.at(&again);
        for &op in &reset {
            hart.op(op)?;
        }
        hart.prepare(ops);
        if reserving {
            hart.asm.meet(n);
            for &op in &reserves[h] {
                hart.op(op)?;
            }
        }
        hart.asm.meet(n);
        hart.loaded = 0;
        for &op in ops {
            hart.op(op)?;
        }
        for (k, r) in LOADS.iter().enumerate().take(hart.loaded) {
            hart.asm.put(&format!("sw    {r}, {}(s6)", 3 * k));
        }
        hart.asm.meet(n);
        if h == 0 {
            record(&mut asm, &slots);
        }
        asm.meet(n);
        asm.put("addi  s2, s2, -1");
        if h == 0 {
            asm.put(&format!("li    t0, {tries}"));
            asm.put("sub   t0, t0, s2");
            asm.put(&format!("li    t6, {PROGRESS}"));
            asm.put("sw    t0, 0(t6)");
        }
        asm.put(&format!("bnez  s2, {again}"));
        if h == 0 {
            asm.put("li    t6, POWER");
            asm.put("sw    zero, 0(t6)");
        } else {
            asm.put("li    t1, LOCAL");
            asm.put("li    t0, -1");
            asm.put("sw    t0, CONTROL(t1)");
        }
    }
    Ok(asm.text)
}

/// The leading hart's count of the try just ended: gather its outcome
/// (each hart's loads, `slots[h]` of them, then the words) into
/// CURRENT, then add 1 to its entry in the table, adding the entry if
/// it is new.
fn record(asm: &mut Asm, slots: &[usize]) {
    asm.put(&format!("li    t6, {CURRENT}"));
    let mut at = 0;
    for (h, &k) in slots.iter().enumerate() {
        asm.put(&format!("li    a5, {}", RESULTS + 81 * h as i64));
        for j in 0..k {
            asm.put(&format!("lw    t0, {}(a5)", 3 * j));
            asm.put(&format!("sw    t0, {}(t6)", 3 * at));
            at += 1;
        }
    }
    for w in WORDS {
        asm.put(&format!("lw    t0, 0({})", word(w)));
        asm.put(&format!("sw    t0, {}(t6)", 3 * at));
        at += 1;
    }
    let (find, next, new, full, done) =
        (asm.label(), asm.label(), asm.label(), asm.label(), asm.label());
    let entry = 3 * (at as i64 + 1);
    asm.put(&format!("li    t2, {TABLE}"));
    asm.put("mv    t3, tp");
    asm.at(&find);
    asm.put(&format!("beqz  t3, {new}"));
    for j in 0..at {
        asm.put(&format!("lw    t0, {}(t2)", 3 * (j + 1)));
        asm.put(&format!("lw    t1, {}(t6)", 3 * j));
        asm.put(&format!("bne   t0, t1, {next}"));
    }
    asm.put("lw    t0, 0(t2)");
    asm.put("addi  t0, t0, 1");
    asm.put("sw    t0, 0(t2)");
    asm.put(&format!("j     {done}"));
    asm.at(&next);
    asm.put(&format!("addi  t2, t2, {entry}"));
    asm.put("addi  t3, t3, -1");
    asm.put(&format!("j     {find}"));
    asm.at(&new);
    asm.put(&format!("li    t0, {MAX_OUTCOMES}"));
    asm.put(&format!("bge   tp, t0, {full}"));
    for j in 0..at {
        asm.put(&format!("lw    t1, {}(t6)", 3 * j));
        asm.put(&format!("sw    t1, {}(t2)", 3 * (j + 1)));
    }
    asm.put("sw    t5, 0(t2)");
    asm.put("addi  tp, tp, 1");
    asm.put(&format!("li    t0, {ENTRIES}"));
    asm.put("sw    tp, 0(t0)");
    asm.put(&format!("j     {done}"));
    asm.at(&full);
    asm.put(&format!("li    t0, {OVERFLOW}"));
    asm.put("sw    t5, 0(t0)");
    asm.at(&done);
}

/// The most instructions one hart may run interpreted in a run, in
/// hundredths of a try. A build that compiles everything interprets a
/// handful (0 to 16 here: starting and stopping); a shape or meet that
/// is not compiled costs a decline, 8 interpreted steps, every try. A
/// share of all instructions cannot tell them apart where the meets
/// spin long (IRIW, or a host with fewer cores than harts).
const INTERPRETED_PER_100_TRIES: i64 = 1;

/// Why a guest run has no count.
enum Failed {
    /// No try ended for `GIVE_UP`: the run was given up.
    Stalled(String),
    /// Anything else.
    Wrong(String),
}

impl Failed {
    fn why(&self) -> &str {
        match self {
            Failed::Stalled(why) | Failed::Wrong(why) => why,
        }
    }
}

/// What a guest run of a case's harts came to.
struct Counted {
    /// Tries that ended in the forbidden outcome.
    forbidden: u64,
    /// Each distinct outcome, as the table read it, with its count.
    outcomes: Vec<(String, u64)>,
    /// The most instructions a hart ran interpreted.
    interpreted: i64,
}

/// Run `harts` from `case`'s reset as a guest program, `tries` times,
/// compiled, and count the tries that ended in `case`'s forbidden
/// outcome. Or why there is no count: no try ended for `GIVE_UP`, the
/// run ended otherwise than by its power-off, an `sc` failed, more
/// outcomes came than the table holds, or a hart ran more than
/// `INTERPRETED_PER_100_TRIES` instructions interpreted.
fn count(case: &Case, harts: &[&[Op]], text: &str, tries: u64) -> Result<Counted, Failed> {
    use Failed::{Stalled, Wrong};
    let n = harts.len();
    assert!(n <= HARTS && case.reset.len() == n, "{}: a reset for each hart", case.name);
    let image = assemble(text, None).map_err(|e| Wrong(format!("does not assemble: {e:?}")))?;
    let mut m = Parallel::new(PAGES, 1, n as i64);
    m.use_jit(1);
    for (&addr, &tryte) in &image.trytes {
        m.bus().poke(addr, tryte);
    }
    let report = m.run_with(|tend| {
        let (mut last, mut since) = (None, Instant::now());
        while !tend.wait(Duration::from_secs(1)) {
            let now = tend.devices(|bus| bus.peek(PROGRESS, 3));
            if now != last {
                (last, since) = (now, Instant::now());
            } else if since.elapsed() >= GIVE_UP {
                tend.stop();
            }
        }
    });
    let mut peek = |at: i64| m.bus().peek(at, 3).expect("RAM");
    match report.ended {
        Ended::Exit(0) => {}
        Ended::Stopped => {
            let secs = GIVE_UP.as_secs();
            let done = peek(PROGRESS);
            return Err(Stalled(format!("no try ended for {secs} s, after {done} of {tries}")));
        }
        ended => return Err(Wrong(format!("ended {ended:?}"))),
    }
    if peek(FAILED_SC) != 0 {
        return Err(Wrong(format!("an sc failed {} times", peek(FAILED_SC))));
    }
    if peek(OVERFLOW) != 0 {
        return Err(Wrong(format!("more than {MAX_OUTCOMES} distinct outcomes")));
    }
    let mut interpreted = 0;
    for (h, &all) in &report.instret {
        let slow = all - report.compiled[h];
        interpreted = interpreted.max(slow);
        if slow * 100 > tries as i64 * INTERPRETED_PER_100_TRIES {
            return Err(Wrong(format!("hart {h} ran {slow} of {all} instructions interpreted")));
        }
    }
    let slots: Vec<usize> = harts.iter().map(|ops| loads(ops)).collect();
    let values = slots.iter().sum::<usize>() + WORDS.len();
    let entry = 3 * (values as i64 + 1);
    let (mut forbidden, mut outcomes) = (0, Vec::new());
    for e in 0..peek(ENTRIES) {
        let at = TABLE + e * entry;
        let mut read = (1..).map(|j| peek(at + 3 * j));
        let mut o = Outcome { r: [[0; REGS]; HARTS], m: [0; 3] };
        for (r, &k) in o.r.iter_mut().zip(&slots) {
            r[..k].iter_mut().for_each(|v| *v = read.next().unwrap());
        }
        o.m.iter_mut().for_each(|v| *v = read.next().unwrap());
        let times = peek(at) as u64;
        let shown: Vec<String> =
            o.r[..n].iter().zip(&slots).map(|(r, &k)| format!("{:?}", &r[..k])).collect();
        outcomes.push((format!("r {} m {:?}", shown.join(" "), o.m), times));
        if (case.forbidden)(&o) {
            forbidden += times;
        }
    }
    let total: u64 = outcomes.iter().map(|(_, t)| t).sum();
    if total != tries {
        return Err(Wrong(format!("the table counts {total} tries of {tries}")));
    }
    Ok(Counted { forbidden, outcomes, interpreted })
}

/// Every case of the table that has a guest form, as a guest program
/// compiled on hart threads: no try may end in its forbidden outcome,
/// and no hart may run more than `INTERPRETED_PER_100_TRIES` of its
/// instructions interpreted. Each case's count, its twin's and the most
/// instructions a hart interpreted are printed (`--show-output`), and a
/// failed case's outcomes. The first case or twin given up ends the
/// table.
///
/// Release builds only, as the Port table: a debug build's compiled
/// code and helpers are too slow to race, and the table too slow to
/// run.
#[test]
#[cfg_attr(debug_assertions, ignore = "needs an optimised build: cargo test --release")]
fn no_guest_litmus_case_ends_in_its_forbidden_outcome() {
    let _alone = one_table_at_a_time();
    let mut failed = Vec::new();
    let start = Instant::now();
    for case in CASES {
        let made = program(case, case.harts, case.tries);
        let twin = case.twin.map(|t| (t, program(case, t, case.tries)));
        let text = match made {
            Ok(text) => text,
            Err(why) => {
                println!("{:<36} skipped: {why}; at the Port only", case.name);
                continue;
            }
        };
        let began = Instant::now();
        let counted = count(case, case.harts, &text, case.tries);
        let stalled = |c: &Result<Counted, Failed>| matches!(c, Err(Failed::Stalled(_)));
        let twin = match (&counted, twin) {
            (c, Some((t, text))) if !stalled(c) => {
                Some(count(case, t, &text.expect("a case's twin has its form"), case.tries))
            }
            _ => None,
        };
        let shown = |c: &Result<Counted, Failed>| match c {
            Ok(c) => c.forbidden.to_string(),
            Err(why) => format!("failed ({})", why.why()),
        };
        let interpreted = |c: &Result<Counted, Failed>| match c {
            Ok(c) => c.interpreted.to_string(),
            Err(_) => "n/a".to_string(),
        };
        println!(
            "{:<36} {:<34} tries {}: forbidden {}, twin {}, interpreted {}{}, {:.2} s",
            case.name,
            case.rule,
            case.tries,
            shown(&counted),
            twin.as_ref().map_or("none".to_string(), shown),
            interpreted(&counted),
            twin.as_ref().map_or(String::new(), |t| format!(" (twin {})", interpreted(t))),
            began.elapsed().as_secs_f64()
        );
        let given_up = stalled(&counted) || twin.as_ref().is_some_and(stalled);
        match counted {
            Ok(c) if c.forbidden == 0 => {}
            Ok(c) => failed.push(format!(
                "{} ({}): {} of {}, outcomes {:#?}",
                case.name, case.rule, c.forbidden, case.tries, c.outcomes
            )),
            Err(why) => failed.push(format!("{}: {}", case.name, why.why())),
        }
        if let Some(Err(why)) = twin {
            failed.push(format!("{}, its twin: {}", case.name, why.why()));
        }
        if given_up {
            println!("given up: the cases after it were not run");
            failed.push(format!("{}: given up, so the cases after it were not run", case.name));
            break;
        }
    }
    println!("all cases: {:.2} s", start.elapsed().as_secs_f64());
    assert!(failed.is_empty(), "failed: {failed:#?}");
}
