//! Litmus tests of parallel mode's memory order, at the `Port` (#114,
//! stage 4): for each shape isa.md 5.5 forbids on RAM, harts on host
//! threads run it through Ports many times, and no try may end in the
//! forbidden outcome. Interpreted guest programs cannot do this: the
//! interpreter puts tens of nanoseconds between two guest accesses,
//! which hid every reordering (CONTEXT.md, #114 stage 4). guest.rs runs
//! the same table as guest programs compiled by the JIT (#114, stage 5,
//! PR 5).
//!
//! Each case also has an allowed twin: the same shape without the
//! ordering the case checks, its fences kept as fences with empty sets,
//! so that it makes the Port calls a build without that barrier would.
//! Its count is printed, not asserted, and says whether this host
//! reorders there at all: a case can catch a broken ordering only on a
//! host where its twin shows. CONTEXT.md (#114, stage 4) records which
//! cases were seen to fail against broken builds, and on which hosts.
//!
//! What keeps the shapes honest:
//! - The words carry no reservation epoch, but in the cases about
//!   reservations: a store that clears one runs a full barrier
//!   (`Signals::cleared`), which would order what the case checks.
//! - The page is written before the tries: its first store installs it
//!   with an AcqRel compare-and-swap, a barrier of its own.
//! - Device accesses take one lock, which orders them all, so there are
//!   no MMIO shapes here (platform.md, Fences).
//!
//! Some orderings hold because the host's hardware keeps them, not
//! because Rust's memory model does (platform.md, Fences). Those cases
//! are not `miri`, and are skipped under Miri, whose model allows their
//! outcomes.

use std::any::Any;
use std::hint::black_box;
use std::sync::atomic::Ordering::{AcqRel, Acquire, Relaxed};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Mutex, MutexGuard};

use super::*;

// Compiled code cannot run under Miri, and the assembler reads the
// working directory, which Miri's isolation refuses.
#[cfg(not(miri))]
mod guest;

/// A word the harts share, on a host cache line of its own: 27 words,
/// 216 bytes, apart, in RAM page 1.
#[derive(Clone, Copy)]
struct Word(usize);

const X: Word = Word(0);
const Y: Word = Word(1);
const Z: Word = Word(2);
const WORDS: [Word; 3] = [X, Y, Z];

impl Word {
    fn addr(self) -> i64 {
        19683 + 81 * self.0 as i64
    }
}

/// `fence`'s sets (isa.md 7.12), as `pred` and `succ` take them.
const R: i64 = 1;
const W: i64 = 3;

/// A `fence` with empty sets, which orders nothing (isa.md 7.12): a
/// twin keeps one where its case has a fence, so it makes the same
/// Port calls as a build whose barrier for that fence is missing.
const NOP: Op = Op::Fence(0, 0);

/// A word whose three trytes are 1.
const ONES: i64 = 1 + TRYTE_MOD + TRYTE_MOD * TRYTE_MOD;

/// What a hart does, one access or ordering at a time, as a guest
/// instruction would ask the Port. Those that load put the value in the
/// hart's next register.
#[derive(Clone, Copy)]
enum Op {
    /// `sw`.
    St(Word, i64),
    /// `lw`.
    Ld(Word),
    /// `lt` of the tryte at the word's address plus the offset.
    LdTryte(Word, i64),
    /// `st` at the word's address plus the offset.
    StTryte(Word, i64, i64),
    /// `lw` again and again until the word is not 0: a reader polling a
    /// flag. Not compared with a constant, so the compiler cannot know
    /// the value afterwards and drop a dependency on it.
    Await(Word),
    /// `fence pred, succ`.
    Fence(i64, i64),
    /// `fence.i`.
    FenceI,
    /// An instruction fetch of the word.
    Fetch(Word),
    /// A page walk's load of the word, polling until it is not 0, then
    /// one more: as a walk reads an entry, then the table it points to.
    WalkAwait(Word),
    Walk(Word),
    /// `lr`.
    Lr(Word),
    /// `lr` again and again until the word is not 0.
    LrAwait(Word),
    /// `sc` of the value, which must succeed: nothing else stores to
    /// the word while it is reserved. Loads nothing.
    Sc(Word, i64),
    /// `lr`, add 1, `sc`, until the `sc` succeeds. Loads nothing.
    LrScAdd(Word),
    /// `amoswap` of the value: the old value.
    AmoSwap(Word, i64),
    /// `amoadd` of the value. Loads nothing.
    AmoAdd(Word, i64),
    /// An AMO that stores what it read, polling until that is not 0.
    AmoAwait(Word),
    /// A load, then a store of the value changed as the `Rmw` says: a
    /// read-modify-write without atomicity, for the twins of the
    /// atomicity cases. Loads nothing.
    LdSt(Word, Rmw),
    /// `lw` whose address depends on the last value loaded (rule 7).
    LdAddr(Word),
    /// `sw` whose value depends on the last value loaded.
    StData(Word, i64),
    /// `sw` after a branch on the last value loaded.
    StCtrl(Word, i64),
    /// `tfill` of `k` trytes of the tryte, from the word's address plus
    /// the offset up: one host compare-and-swap for a word it covers in
    /// part.
    Fill(Word, i64, i64, i64),
    /// Before a try: another hart's `lr` of the word, which then
    /// carries an epoch.
    Reserve(Word),
}
use Op::*;

/// What an `LdSt` stores of the value it loaded: data, not a closure,
/// so that a guest program can do the same (litmus/guest.rs).
#[derive(Clone, Copy)]
enum Rmw {
    /// The value plus 1.
    Inc,
    /// The word with its low two trytes 1 and its high tryte kept.
    LowTwoOnes,
}

impl Rmw {
    fn of(self, v: i64) -> i64 {
        match self {
            Rmw::Inc => v + 1,
            Rmw::LowTwoOnes => {
                let high = (v - low(v, 2 * TRYTE_TRITS)) / (TRYTE_MOD * TRYTE_MOD);
                1 + TRYTE_MOD + high * TRYTE_MOD * TRYTE_MOD
            }
        }
    }
}

/// The most values one hart loads in a case.
const REGS: usize = 4;
/// The most harts in a case.
const HARTS: usize = 4;

/// How a try ended: what each hart loaded, in order, and each word
/// after every hart was done.
struct Outcome {
    r: [[i64; REGS]; HARTS],
    m: [i64; 3],
}

impl Outcome {
    fn word(&self, w: Word) -> i64 {
        self.m[w.0]
    }
}

/// A shape, as isa.md 5.5 forbids it.
struct Case {
    /// The shape's name in the litmus literature, with what orders it.
    name: &'static str,
    /// What forbids the outcome: isa.md 5.5's preserved program order
    /// rules, its load value axiom (LV) or atomicity axiom, or 7.x.
    rule: &'static str,
    /// Whether Rust's memory model forbids the outcome too, so that Miri
    /// may judge the case. Otherwise only the hardware does.
    miri: bool,
    tries: u64,
    /// Each hart's accesses before a try, which also decide whose cache
    /// holds each word's line as the try starts.
    reset: &'static [&'static [Op]],
    harts: &'static [&'static [Op]],
    /// The same shape without the ordering under test, so allowed; none
    /// where nothing but coherence orders it, which the layout gives (a
    /// word is one host atomic).
    twin: Option<&'static [&'static [Op]]>,
    forbidden: fn(&Outcome) -> bool,
}

/// The table. Each case's reset puts every word it writes back to 0.
static CASES: &[Case] = &[
    // --- coherence: one word, rule 1 and LV --------------------------
    Case {
        name: "CoRR",
        rule: "5.5 rule 1",
        miri: true,
        tries: 200_000,
        reset: &[&[], &[St(X, 0)]],
        harts: &[&[St(X, 1)], &[Ld(X), Ld(X)]],
        twin: None,
        forbidden: |o| o.r[1][..2] == [1, 0],
    },
    Case {
        name: "CoRR, a word then a tryte of it",
        rule: "5.5 rule 1 (share a tryte)",
        miri: true,
        tries: 200_000,
        reset: &[&[], &[St(X, 0)]],
        harts: &[&[St(X, ONES)], &[Ld(X), LdTryte(X, 1)]],
        twin: None,
        forbidden: |o| o.r[1][..2] == [ONES, 0],
    },
    Case {
        name: "CoWW",
        rule: "5.5 rule 1",
        miri: true,
        tries: 200_000,
        reset: &[&[], &[St(X, 0)]],
        harts: &[&[St(X, 1), St(X, 2)], &[Ld(X), Ld(X)]],
        twin: None,
        forbidden: |o| o.r[1][..2] == [2, 1] || o.word(X) == 1,
    },
    Case {
        name: "CoRW",
        rule: "5.5 rule 1, LV",
        miri: true,
        tries: 200_000,
        reset: &[&[St(X, 0)], &[]],
        harts: &[&[Ld(X), St(X, 2)], &[St(X, 1)]],
        twin: None,
        forbidden: |o| o.r[0][0] == 2 || (o.r[0][0] == 1 && o.word(X) == 1),
    },
    Case {
        name: "CoWR",
        rule: "5.5 LV",
        miri: true,
        tries: 200_000,
        reset: &[&[], &[St(X, 0)]],
        harts: &[&[St(X, 1), Ld(X)], &[St(X, 2)]],
        twin: None,
        forbidden: |o| o.r[0][0] == 0 || (o.r[0][0] == 2 && o.word(X) == 1),
    },
    // --- store buffering: a store, then a load of another word -------
    // Each hart's store goes to a line the other hart holds, so it
    // waits, and the load after it may go first.
    Case {
        name: "SB+fence w,r+fence w,r",
        rule: "5.5 rule 2",
        miri: true,
        tries: 200_000,
        reset: &[&[St(Y, 0)], &[St(X, 0)]],
        harts: &[&[St(X, 1), Fence(W, R), Ld(Y)], &[St(Y, 1), Fence(W, R), Ld(X)]],
        twin: Some(&[&[St(X, 1), NOP, Ld(Y)], &[St(Y, 1), NOP, Ld(X)]]),
        forbidden: |o| o.r[0][0] == 0 && o.r[1][0] == 0,
    },
    // Formerly `an_lr_orders_the_harts_earlier_store_before_it`, the
    // #114 stage 3 fix: an `lr` of a word that already carries an epoch
    // is one SeqCst host load, which an earlier Relaxed store may pass;
    // the Port's barrier before every `lr` keeps rule 4 for one with
    // `rl`. Another hart reserves y first, so the `lr` takes that path.
    // Hart 1's store to y clears that epoch, which runs a barrier of its
    // own after it (`Signals::cleared`), so hart 1 has its fence too,
    // and a failure here is the `lr`'s or the fence's.
    Case {
        name: "SB+lr.rl+fence w,r",
        rule: "5.5 rules 4 and 2",
        miri: true,
        tries: 200_000,
        reset: &[&[St(Y, 0), Reserve(Y)], &[St(X, 0)]],
        harts: &[&[St(X, 1), Lr(Y)], &[St(Y, 1), Fence(W, R), Ld(X)]],
        twin: Some(&[&[St(X, 1), Ld(Y)], &[St(Y, 1), Fence(W, R), Ld(X)]]),
        forbidden: |o| o.r[0][0] == 0 && o.r[1][0] == 0,
    },
    // An AMO keeps the hart's earlier store before it on the hardware
    // only: a SeqCst read-modify-write does not, in Rust's model.
    Case {
        name: "SB+amoswap.aqrl+fence w,r",
        rule: "5.5 rule 4",
        miri: false,
        tries: 200_000,
        reset: &[&[St(Y, 0)], &[St(X, 0)]],
        harts: &[&[St(X, 1), AmoSwap(Y, 1)], &[St(Y, 1), Fence(W, R), Ld(X)]],
        twin: Some(&[&[St(X, 1), Ld(Y)], &[St(Y, 1), Fence(W, R), Ld(X)]]),
        forbidden: |o| o.r[0][0] == 0 && o.r[1][0] == 0,
    },
    Case {
        name: "SB+amoadd.aqrl z between+fence w,r",
        rule: "5.5 rules 3 and 4",
        miri: false,
        tries: 200_000,
        reset: &[&[St(Y, 0), St(Z, 0)], &[St(X, 0)]],
        harts: &[&[St(X, 1), AmoAdd(Z, 1), Ld(Y)], &[St(Y, 1), Fence(W, R), Ld(X)]],
        twin: Some(&[&[St(X, 1), Ld(Y)], &[St(Y, 1), Fence(W, R), Ld(X)]]),
        forbidden: |o| o.r[0][0] == 0 && o.r[1][0] == 0,
    },
    // --- message passing: data, then a flag --------------------------
    // The writer holds the flag's line and the reader the data's, so
    // the flag can be seen first.
    Case {
        name: "MP+fence w,w+fence r,r",
        rule: "5.5 rule 2, LV",
        miri: true,
        tries: 200_000,
        reset: &[&[St(Y, 0)], &[St(X, 0)]],
        harts: &[&[St(X, 1), Fence(W, W), St(Y, 1)], &[Await(Y), Fence(R, R), Ld(X)]],
        twin: Some(&[&[St(X, 1), NOP, St(Y, 1)], &[Await(Y), NOP, Ld(X)]]),
        forbidden: |o| o.r[1][1] == 0,
    },
    Case {
        name: "MP+amoswap.rl+amo.aq",
        rule: "5.5 rules 3 and 4, LV",
        miri: true,
        tries: 200_000,
        reset: &[&[St(Y, 0)], &[St(X, 0)]],
        harts: &[&[St(X, 1), AmoSwap(Y, 1)], &[AmoAwait(Y), Ld(X)]],
        twin: Some(&[&[St(X, 1), St(Y, 1)], &[Await(Y), Ld(X)]]),
        forbidden: |o| o.r[1][1] == 0,
    },
    Case {
        name: "MP+fence w,w+address dependency",
        rule: "5.5 rules 2 and 7, LV",
        miri: false,
        tries: 200_000,
        reset: &[&[St(Y, 0)], &[St(X, 0)]],
        harts: &[&[St(X, 1), Fence(W, W), St(Y, 1)], &[Await(Y), LdAddr(X)]],
        twin: Some(&[&[St(X, 1), Fence(W, W), St(Y, 1)], &[Await(Y), Ld(X)]]),
        forbidden: |o| o.r[1][1] == 0,
    },
    // The `sc` keeps the store before it, after its `lr`: an `lr`
    // before the store would order it by its own barrier.
    Case {
        name: "MP+sc.rl+fence r,r",
        rule: "5.5 rules 4 and 2, LV",
        miri: true,
        tries: 200_000,
        reset: &[&[St(Y, 0)], &[St(X, 0)]],
        harts: &[&[Lr(Y), St(X, 1), Sc(Y, 1)], &[Await(Y), Fence(R, R), Ld(X)]],
        twin: Some(&[&[Lr(Y), St(X, 1), St(Y, 1)], &[Await(Y), Fence(R, R), Ld(X)]]),
        forbidden: |o| o.r[1][1] == 0,
    },
    Case {
        name: "MP+fence w,w+lr.aq",
        rule: "5.5 rules 2 and 3, LV",
        miri: true,
        tries: 200_000,
        reset: &[&[St(Y, 0)], &[St(X, 0)]],
        harts: &[&[St(X, 1), Fence(W, W), St(Y, 1)], &[LrAwait(Y), Ld(X)]],
        twin: Some(&[&[St(X, 1), Fence(W, W), St(Y, 1)], &[Await(Y), Ld(X)]]),
        forbidden: |o| o.r[1][1] == 0,
    },
    // A page walk that finds an entry another hart made valid after a
    // fence sees the table it points to (isa.md 5.5, since 0.19). The
    // emulator gives it by its walk's Acquire load (`PackedRam::walk_load`).
    Case {
        name: "MP+fence w,w+page walk",
        rule: "5.5 walks, 0.19",
        miri: true,
        tries: 200_000,
        reset: &[&[St(Y, 0)], &[St(X, 0)]],
        harts: &[&[St(X, 1), Fence(W, W), St(Y, 1)], &[WalkAwait(Y), Walk(X)]],
        twin: Some(&[&[St(X, 1), Fence(W, W), St(Y, 1)], &[Await(Y), Ld(X)]]),
        forbidden: |o| o.r[1][1] == 0,
    },
    // The same, then a load through the translation the walk found: it
    // sees the page filled before the entry (isa.md 5.5, since 0.19).
    Case {
        name: "MP+fence w,w+page walk+load",
        rule: "5.5 walks, 0.19, LV",
        miri: true,
        tries: 200_000,
        reset: &[&[St(Y, 0)], &[St(X, 0)]],
        harts: &[&[St(X, 1), Fence(W, W), St(Y, 1)], &[WalkAwait(Y), Ld(X)]],
        twin: Some(&[&[St(X, 1), Fence(W, W), St(Y, 1)], &[Await(Y), Ld(X)]]),
        forbidden: |o| o.r[1][1] == 0,
    },
    // Code handed over: stored, a fence, a flag; the hart that sees the
    // flag runs `fence.i` and fetches the new code.
    Case {
        name: "MP+fence w,w+fence.i",
        rule: "7.12, 5.5 rule 2, LV",
        miri: true,
        tries: 200_000,
        reset: &[&[St(Y, 0)], &[St(X, 0)]],
        harts: &[&[St(X, 1), Fence(W, W), St(Y, 1)], &[Await(Y), FenceI, Fetch(X)]],
        twin: Some(&[&[St(X, 1), Fence(W, W), St(Y, 1)], &[Await(Y), NOP, Fetch(X)]]),
        forbidden: |o| o.r[1][1] == 0,
    },
    // --- load buffering: a load, then a store to another word --------
    Case {
        name: "LB+fence r,w+fence r,w",
        rule: "5.5 rule 2",
        miri: false,
        tries: 200_000,
        reset: &[&[St(Y, 0)], &[St(X, 0)]],
        harts: &[&[Ld(X), Fence(R, W), St(Y, 1)], &[Ld(Y), Fence(R, W), St(X, 1)]],
        twin: Some(&[&[Ld(X), NOP, St(Y, 1)], &[Ld(Y), NOP, St(X, 1)]]),
        forbidden: |o| o.r[0][0] == 1 && o.r[1][0] == 1,
    },
    Case {
        name: "LB+data dependencies",
        rule: "5.5 rule 7",
        miri: false,
        tries: 200_000,
        reset: &[&[St(Y, 0)], &[St(X, 0)]],
        harts: &[&[Ld(X), StData(Y, 1)], &[Ld(Y), StData(X, 1)]],
        twin: Some(&[&[Ld(X), St(Y, 1)], &[Ld(Y), St(X, 1)]]),
        forbidden: |o| o.r[0][0] == 1 && o.r[1][0] == 1,
    },
    Case {
        name: "LB+control dependencies",
        rule: "5.5 rule 7",
        miri: false,
        tries: 200_000,
        reset: &[&[St(Y, 0)], &[St(X, 0)]],
        harts: &[&[Ld(X), StCtrl(Y, 1)], &[Ld(Y), StCtrl(X, 1)]],
        twin: Some(&[&[Ld(X), St(Y, 1)], &[Ld(Y), St(X, 1)]]),
        forbidden: |o| o.r[0][0] == 1 && o.r[1][0] == 1,
    },
    // --- more harts: multi-copy atomicity ----------------------------
    Case {
        name: "IRIW+fence r,r+fence r,r",
        rule: "5.5 rule 2, LV (multi-copy atomic)",
        miri: false,
        tries: 200_000,
        reset: &[&[], &[], &[St(Y, 0)], &[St(X, 0)]],
        harts: &[
            &[St(X, 1)],
            &[St(Y, 1)],
            &[Ld(X), Fence(R, R), Ld(Y)],
            &[Ld(Y), Fence(R, R), Ld(X)],
        ],
        twin: Some(&[&[St(X, 1)], &[St(Y, 1)], &[Ld(X), NOP, Ld(Y)], &[Ld(Y), NOP, Ld(X)]]),
        forbidden: |o| o.r[2][..2] == [1, 0] && o.r[3][..2] == [1, 0],
    },
    // The middle hart's store already waits on its poll of x, a control
    // dependency the hardware keeps, so natively this checks only the
    // reader's `fence r, r` and multi-copy atomicity. Rust's model has
    // no dependencies: under Miri the middle hart's fence counts too.
    Case {
        name: "WRC+fence r,w+fence r,r",
        rule: "5.5 rule 2, LV (multi-copy atomic)",
        miri: true,
        tries: 200_000,
        reset: &[&[], &[St(Y, 0)], &[St(X, 0)]],
        harts: &[&[St(X, 1)], &[Await(X), Fence(R, W), St(Y, 1)], &[Await(Y), Fence(R, R), Ld(X)]],
        twin: Some(&[&[St(X, 1)], &[Await(X), NOP, St(Y, 1)], &[Await(Y), NOP, Ld(X)]]),
        forbidden: |o| o.r[2][1] == 0,
    },
    // --- two stores each ---------------------------------------------
    Case {
        name: "2+2W+fence w,w+fence w,w",
        rule: "5.5 rule 2",
        miri: false,
        tries: 200_000,
        reset: &[&[St(Y, 0)], &[St(X, 0)]],
        harts: &[&[St(X, 1), Fence(W, W), St(Y, 2)], &[St(Y, 1), Fence(W, W), St(X, 2)]],
        twin: Some(&[&[St(X, 1), NOP, St(Y, 2)], &[St(Y, 1), NOP, St(X, 2)]]),
        forbidden: |o| o.word(X) == 1 && o.word(Y) == 1,
    },
    // The reader polls, so each try counts, and its store then also
    // waits on a control dependency (rule 7): what this checks is the
    // writer's fence. LB checks `fence r, w`.
    Case {
        name: "S+fence w,w+fence r,w",
        rule: "5.5 rule 2",
        miri: false,
        tries: 200_000,
        reset: &[&[St(Y, 0)], &[St(X, 0)]],
        harts: &[&[St(X, 2), Fence(W, W), St(Y, 1)], &[Await(Y), Fence(R, W), St(X, 1)]],
        twin: Some(&[&[St(X, 2), NOP, St(Y, 1)], &[Await(Y), NOP, St(X, 1)]]),
        forbidden: |o| o.word(X) == 2,
    },
    Case {
        name: "R+fence w,w+fence w,r",
        rule: "5.5 rule 2",
        miri: false,
        tries: 200_000,
        reset: &[&[St(Y, 0)], &[St(X, 0)]],
        harts: &[&[St(X, 1), Fence(W, W), St(Y, 1)], &[St(Y, 2), Fence(W, R), Ld(X)]],
        twin: Some(&[&[St(X, 1), NOP, St(Y, 1)], &[St(Y, 2), NOP, Ld(X)]]),
        forbidden: |o| o.word(Y) == 2 && o.r[1][0] == 0,
    },
    // --- atomicity -----------------------------------------------------
    Case {
        name: "lr/sc increments",
        rule: "5.5 atomicity axiom, 7.9",
        miri: true,
        tries: 200_000,
        reset: &[&[St(X, 0)], &[]],
        harts: &[&[LrScAdd(X)], &[LrScAdd(X)]],
        twin: Some(&[&[LdSt(X, Rmw::Inc)], &[LdSt(X, Rmw::Inc)]]),
        forbidden: |o| o.word(X) != 2,
    },
    Case {
        name: "amoadd increments",
        rule: "5.5 atomicity axiom, 7.9",
        miri: true,
        tries: 200_000,
        reset: &[&[St(X, 0)], &[]],
        harts: &[&[AmoAdd(X, 1)], &[AmoAdd(X, 1)]],
        twin: Some(&[&[LdSt(X, Rmw::Inc)], &[LdSt(X, Rmw::Inc)]]),
        forbidden: |o| o.word(X) != 2,
    },
    // A block run that covers a word in part, beside another hart's
    // tryte store to the rest of it: neither loses the other's trytes.
    Case {
        name: "tfill beside an st",
        rule: "5.5 single-copy atomicity, 7.14",
        miri: true,
        tries: 200_000,
        reset: &[&[St(X, 0)], &[]],
        harts: &[&[Fill(X, -1, 2, 1)], &[StTryte(X, 1, 1)]],
        twin: Some(&[&[LdSt(X, Rmw::LowTwoOnes)], &[StTryte(X, 1, 1)]]),
        forbidden: |o| o.word(X) != ONES,
    },
];

/// The value times a zero the compiler cannot see. Added to an address
/// or a stored value it makes that depend on the value, as rule 7's
/// dependencies do, without changing it.
fn nothing_from(v: i64) -> i64 {
    v * black_box(0)
}

/// Whether the run was given up (`count`), looked at once every 4096
/// times round a wait, so a try that does not hang makes no access for
/// it.
fn given_up(stop: &AtomicBool, spins: &mut u32) -> bool {
    *spins = spins.wrapping_add(1);
    spins.is_multiple_of(4096) && stop.load(Relaxed)
}

/// One hart of a case on its thread: its port, its context, another
/// hart's context for `Reserve`, the values it loaded, and the run's
/// flag for giving up, which ends its waits.
struct Hart {
    port: Port,
    ctx: Context,
    other: Context,
    r: [i64; REGS],
    n: usize,
    stop: Arc<AtomicBool>,
}

impl Hart {
    fn new(shared: &Arc<Shared>, h: usize, stop: &Arc<AtomicBool>) -> Self {
        let port = Port::new(Arc::clone(shared), Fpu::default());
        let (ctx, other) = (Context::new(h as i64), Context::new(-1 - h as i64));
        Hart { port, ctx, other, r: [0; REGS], n: 0, stop: Arc::clone(stop) }
    }

    fn load(&mut self, v: i64) {
        self.r[self.n] = v;
        self.n += 1;
    }

    fn last(&self) -> i64 {
        self.r[self.n - 1]
    }

    fn read(&mut self, w: Word, access: Access) -> i64 {
        self.port.read(&mut self.ctx, w.addr(), 3, access).unwrap()
    }

    fn write(&mut self, w: Word, v: i64) {
        self.port.write(&mut self.ctx, w.addr(), 3, v).unwrap();
    }

    fn run(&mut self, ops: &[Op]) {
        self.n = 0;
        for &op in ops {
            self.op(op);
        }
    }

    fn op(&mut self, op: Op) {
        let (port, ctx) = (&mut self.port, &mut self.ctx);
        match op {
            St(w, v) => self.write(w, v),
            Ld(w) => {
                let v = self.read(w, Access::Load);
                self.load(v);
            }
            LdTryte(w, at) => {
                let v = port.read(ctx, w.addr() + at, 1, Access::Load).unwrap();
                self.load(v);
            }
            StTryte(w, at, t) => port.write(ctx, w.addr() + at, 1, t).unwrap(),
            Await(w) => {
                let mut spins = 0;
                let v = loop {
                    let v = self.read(w, Access::Load);
                    if v != 0 || given_up(&self.stop, &mut spins) {
                        break v;
                    }
                };
                self.load(v);
            }
            Fence(pred, succ) => port.fence(pred, succ),
            FenceI => assert!(port.fence_i(), "a Port's code may always be stale"),
            Fetch(w) => {
                let v = self.read(w, Access::Fetch);
                self.load(v);
            }
            WalkAwait(w) => {
                let mut spins = 0;
                let v = loop {
                    let v = port.walk_read(w.addr(), 3).unwrap();
                    if v != 0 || given_up(&self.stop, &mut spins) {
                        break v;
                    }
                };
                self.load(v);
            }
            Walk(w) => {
                let v = port.walk_read(w.addr(), 3).unwrap();
                self.load(v);
            }
            Lr(w) => {
                let v = port.load_reserved(ctx, w.addr()).unwrap();
                self.load(v);
            }
            LrAwait(w) => {
                let mut spins = 0;
                let v = loop {
                    let v = port.load_reserved(ctx, w.addr()).unwrap();
                    if v != 0 || given_up(&self.stop, &mut spins) {
                        break v;
                    }
                };
                self.load(v);
            }
            Sc(w, v) => assert!(port.store_conditional(ctx, w.addr(), v).unwrap(), "sc failed"),
            LrScAdd(w) => {
                let mut spins = 0;
                loop {
                    let v = port.load_reserved(ctx, w.addr()).unwrap();
                    if port.store_conditional(ctx, w.addr(), v + 1).unwrap()
                        || given_up(&self.stop, &mut spins)
                    {
                        break;
                    }
                }
            }
            AmoSwap(w, v) => {
                let old = port.update(ctx, w.addr(), |_| v).unwrap();
                self.load(old);
            }
            AmoAdd(w, v) => {
                port.update(ctx, w.addr(), |old| old + v).unwrap();
            }
            AmoAwait(w) => {
                let mut spins = 0;
                let v = loop {
                    let v = port.update(ctx, w.addr(), |old| old).unwrap();
                    if v != 0 || given_up(&self.stop, &mut spins) {
                        break v;
                    }
                };
                self.load(v);
            }
            LdSt(w, rmw) => {
                let v = self.read(w, Access::Load);
                self.write(w, rmw.of(v));
            }
            LdAddr(w) => {
                let at = w.addr() + nothing_from(self.last());
                let v = self.port.read(&mut self.ctx, at, 3, Access::Load).unwrap();
                self.load(v);
            }
            StData(w, v) => {
                let v = v + nothing_from(self.last());
                self.write(w, v);
            }
            StCtrl(w, v) => {
                if nothing_from(self.last()) == 0 {
                    self.write(w, v);
                }
            }
            Fill(w, at, k, t) => assert!(port.fill_trytes(ctx, w.addr() + at, k, t)),
            Reserve(w) => {
                port.load_reserved(&mut self.other, w.addr()).unwrap();
            }
        }
    }
}

/// Wait until `n` arrivals in all, this one included: the harts start
/// and end each try together. False if the run was given up first.
fn meet(met: &AtomicU64, n: u64, stop: &AtomicBool) -> bool {
    met.fetch_add(1, AcqRel);
    let mut spins = 0u32;
    while met.load(Acquire) < n {
        if given_up(stop, &mut spins) {
            return false;
        }
        // A hart descheduled while the others spin (more harts than
        // free cores) would otherwise cost them a time slice a meeting.
        if spins.is_multiple_of(4096) {
            thread::yield_now();
        } else {
            std::hint::spin_loop();
        }
    }
    true
}

/// Gives the run up if its hart's thread panics, so the other harts
/// stop waiting for it.
struct GiveUpOnPanic<'a>(&'a AtomicBool);

impl Drop for GiveUpOnPanic<'_> {
    fn drop(&mut self) {
        if thread::panicking() {
            self.0.store(true, Relaxed);
        }
    }
}

/// One run of a case's harts: what their threads share.
struct Run<'a> {
    case: &'static Case,
    harts: &'static [&'static [Op]],
    tries: u64,
    shared: &'a Arc<Shared>,
    met: AtomicU64,
    /// What each hart loaded in the try just ended.
    seen: Vec<[AtomicI64; REGS]>,
    /// How many tries have ended, set between tries: `count` gives a
    /// run up when it stops moving.
    ended: &'a AtomicU64,
    stop: &'a Arc<AtomicBool>,
}

impl Run<'_> {
    /// Hart `h`'s thread: every try, from its reset, meeting the others
    /// before and after; `after` runs once all are done, and before any
    /// hart's next reset, so it reads the words as the try left them.
    /// Hart 0 counts the tries that ended. Each hart leaves at the
    /// first meet after the run is given up.
    fn hart(&self, h: usize, mut after: impl FnMut(&mut Hart)) {
        let _panics = GiveUpOnPanic(self.stop);
        let n = self.harts.len() as u64;
        let meet = |k: u64| meet(&self.met, n * k, self.stop);
        let mut hart = Hart::new(self.shared, h, self.stop);
        for i in 0..self.tries {
            hart.run(self.case.reset[h]);
            if !meet(3 * i + 1) {
                return;
            }
            hart.run(self.harts[h]);
            for (slot, &v) in self.seen[h].iter().zip(&hart.r[..hart.n]) {
                slot.store(v, Relaxed);
            }
            if !meet(3 * i + 2) {
                return;
            }
            after(&mut hart);
            if !meet(3 * i + 3) {
                return;
            }
            if h == 0 {
                self.ended.store(i + 1, Relaxed);
            }
        }
    }

    /// How the try just ended, read by `hart` once all are done.
    fn outcome(&self, hart: &mut Hart) -> Outcome {
        let mut o = Outcome { r: [[0; REGS]; HARTS], m: [0; 3] };
        for (r, seen) in o.r.iter_mut().zip(&self.seen) {
            for (v, slot) in r.iter_mut().zip(seen) {
                *v = slot.load(Relaxed);
            }
        }
        for (v, &w) in o.m.iter_mut().zip(&WORDS) {
            *v = hart.read(w, Access::Load);
        }
        o
    }
}

/// Run `harts`, one host thread each, `tries` times from `case`'s reset,
/// and count the tries that end in `case`'s forbidden outcome. Or why
/// there is no count: a hart panicked, or no try ended for `GIVE_UP`,
/// a hang. A slow host, with no core to spare for each hart, only takes
/// longer.
fn count(case: &'static Case, harts: &'static [&'static [Op]], tries: u64) -> Result<u64, String> {
    let n = harts.len();
    assert!(n <= HARTS && case.reset.len() == n, "{}: a reset for each hart", case.name);
    let m = Parallel::new(2, 1, n as i64);
    let shared = Arc::clone(&m.shared);
    let (ended, stop) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicBool::new(false)));
    let mut first = Hart::new(&shared, 0, &stop);
    // The page's first store installs it, a barrier of its own.
    WORDS.iter().for_each(|&w| first.write(w, 0));
    let (tx, rx) = mpsc::channel();
    // Not `within`: the thread is joined, so none outlives the test,
    // which Miri reports.
    let leader = {
        let (ended, stop) = (Arc::clone(&ended), Arc::clone(&stop));
        thread::spawn(move || {
            let seen = (0..n).map(|_| Default::default()).collect();
            let met = AtomicU64::new(0);
            let run =
                Run { case, harts, tries, shared: &shared, met, seen, ended: &ended, stop: &stop };
            let mut forbidden = 0;
            thread::scope(|s| {
                for h in 1..n {
                    let run = &run;
                    s.spawn(move || run.hart(h, |_| {}));
                }
                run.hart(0, |hart| forbidden += (case.forbidden)(&run.outcome(hart)) as u64);
            });
            let _ = tx.send(forbidden);
        })
    };
    let (mut last, mut since) = (0, Instant::now());
    let counted = loop {
        match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(forbidden) => break Ok(forbidden),
            // The leader panicked: its join says why.
            Err(RecvTimeoutError::Disconnected) => break Err(String::new()),
            Err(RecvTimeoutError::Timeout) => {
                let now = ended.load(Relaxed);
                if now != last {
                    (last, since) = (now, Instant::now());
                } else if since.elapsed() >= GIVE_UP {
                    stop.store(true, Relaxed);
                    if let Err(RecvTimeoutError::Timeout) = rx.recv_timeout(GIVE_UP) {
                        panic!("{}: given up, its harts did not stop", case.name);
                    }
                    let secs = GIVE_UP.as_secs();
                    break Err(format!("no try ended for {secs} s, after {now} of {tries}"));
                }
            }
        }
    };
    // A hart that gave up a wait goes on with what it last read, which
    // may well panic (an `sc` that fails): the hang is the news.
    match (counted, leader.join()) {
        (Err(why), _) if !why.is_empty() => Err(why),
        (counted, Ok(())) => counted,
        (_, Err(panic)) => Err(format!("a hart panicked: {}", panic_message(&*panic))),
    }
}

/// What a thread panicked with, when it was a message.
fn panic_message(panic: &(dyn Any + Send)) -> &str {
    panic
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| panic.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("(not a message)")
}

/// Tries a case makes under Miri, which is slow, and whose emulated
/// store buffers show a reordering in a few tries where hardware needs
/// thousands.
const MIRI_TRIES: u64 = 20;

/// Held by each table's test while it runs. libtest runs tests on
/// threads at once, and the Port table and the guest table (guest.rs)
/// each want the host's cores: run together they share them, and the
/// twins show less, a third as often in one run seen. One at a time,
/// each table's counts are its own.
static LITMUS: Mutex<()> = Mutex::new(());

/// `LITMUS`, held: also when the other table's test failed holding it.
fn one_table_at_a_time() -> MutexGuard<'static, ()> {
    LITMUS.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Every case of the table: no try may end in its forbidden outcome.
/// Each case's count and its twin's are printed (`--show-output`).
///
/// A debug build runs too much host code between two accesses for a
/// store still to be waiting: it never showed the `lr` case's
/// reordering without its barrier (CONTEXT.md, #114 stage 3), so it
/// skips this test: run it with `cargo test --release`.
#[test]
#[cfg_attr(
    all(debug_assertions, not(miri)),
    ignore = "needs an optimised build to see reorderings: cargo test --release"
)]
fn no_litmus_case_ends_in_its_forbidden_outcome() {
    let _alone = one_table_at_a_time();
    let shown = |counted: &Result<u64, String>| match counted {
        Ok(n) => n.to_string(),
        Err(why) => format!("failed ({why})"),
    };
    let mut failed = Vec::new();
    for case in CASES {
        if cfg!(miri) && !case.miri {
            println!("{:<36} skipped: only the hardware forbids it", case.name);
            continue;
        }
        let tries = if cfg!(miri) { MIRI_TRIES } else { case.tries };
        let start = Instant::now();
        let forbidden = count(case, case.harts, tries);
        let twin = case.twin.map(|t| count(case, t, tries));
        println!(
            "{:<36} {:<34} miri {:<5} tries {tries}: forbidden {}, twin {}, {:.2} s",
            case.name,
            case.rule,
            case.miri,
            shown(&forbidden),
            twin.as_ref().map_or("none".to_string(), shown),
            start.elapsed().as_secs_f64()
        );
        match forbidden {
            Ok(0) => {}
            Ok(n) => failed.push(format!("{} ({}): {n} of {tries}", case.name, case.rule)),
            Err(why) => failed.push(format!("{}: {why}", case.name)),
        }
        if let Some(Err(why)) = twin {
            failed.push(format!("{}, its twin: {why}", case.name));
        }
    }
    assert!(failed.is_empty(), "failed: {failed:#?}");
}
