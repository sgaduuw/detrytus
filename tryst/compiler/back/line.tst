// A function's body: its lines (`Line` in alloc.rs), and the registers
// in them.

use ops;
use ops::CALL;
use ops::CALLNR;
use ops::SYS;
use ops::TAIL;
use ops::LABEL;
use ops::TEXT;

// An instruction and its words (ops.tst says what each is), 0 where it
// has none. A label has its name as the first, a comment its text.
#[derive(Copy, Clone)]
pub struct Line { pub op: Word, pub v: [Word; 4] }

// The registers the lowering makes are numbers from 0. The machine's are
// below that: those a value may be given in the order they are, so that
// colour c is register -1 - c, then the rest. The allocator tracks those
// a call may change.
pub const T0: Word = -1;
pub const A5: Word = -8;
pub const A0: Word = -13;
pub const S1: Word = -14;
pub const S8: Word = -21;
pub const FIXED: Word = 13;         // tracked
pub const COLOURS: Word = 21;
pub const SAVED: Word = 13;         // the first colour that costs a save

pub fn is_tracked(r: Word) -> bool { r >= A0 }

// Their names, but for zero's.
pub static REGISTERS: [Tryte; 75] = [
    't', '0', 0, 't', '1', 0, 't', '2', 0, 't', '3', 0, 't', '4', 0, 't', '5', 0, 't', '6', 0,
    'a', '5', 0, 'a', '4', 0, 'a', '3', 0, 'a', '2', 0, 'a', '1', 0, 'a', '0', 0,
    's', '1', 0, 's', '2', 0, 's', '3', 0, 's', '4', 0, 's', '5', 0, 's', '6', 0, 's', '7', 0, 's', '8', 0,
    0, 0, 0, 's', 'p', 0, 's', '0', 0, 'r', 'a', 0,
];
pub const ZERO: Word = -22;
pub const SP: Word = -23;
pub const S0: Word = -24;
pub const RA: Word = -25;

// Sets of colours, and so of tracked registers, as binary numbers.
pub static BIT: [Word; COLOURS] = [
    1, 2, 4, 8, 16, 32, 64, 128, 256, 512, 1024, 2048, 4096, 8192, 16384, 32768, 65536, 131072,
    262144, 524288, 1048576,
];
pub const TEMPS: Word = 127;
pub const ARGS: Word = 8064;
pub const CLOBBERED: Word = 8191;

pub fn bit(r: Word) -> Word { BIT[-1 - r] }

pub fn has(set: Word, c: Word) -> bool { builtin::band(set, BIT[c]) != 0 }

// The registers of the first `n` arguments.
pub fn arguments(n: Word) -> Word { if n >= 6 { ARGS } else { 8192 - 8192 / BIT[n] } }

pub struct Body {
    pub lines: Vec[Line],
    pub tables: Vec[Word],          // each jtab's labels
    pub regs: Word,                 // how many the lowering made
}

impl Body {
    pub fn new() -> Body { Body { lines: Vec::new(), tables: Vec::new(), regs: 0 } }

    pub fn push(inout self, op: Word, a: Word, b: Word, c: Word) {
        self.lines.push(Line { op: op, v: [a, b, c, 0] });
    }

    pub fn copy(self) -> Body {
        Body { lines: Vec::of(self.lines[..]), tables: Vec::of(self.tables[..]), regs: self.regs }
    }

    // Puts what `f` gives in place of each register the lowering made.
    pub fn rename[F: FnMut(Word) -> Word](inout self, inout f: F) {
        for inout l in self.lines[..] {
            let form = ops::form(l.op);
            for k in 0..4 {
                let c = ops::letter(form, k);
                if c == 0 { break; }
                if ops::is_register(c) && l.v[k] >= 0 { l.v[k] = f(l.v[k]); }
            }
        }
    }
}

impl Line {
    pub fn is_op(self) -> bool { self.op > LABEL }

    // A copy to itself, which merging copies leaves.
    pub fn is_idle(self) -> bool { self.op == ops::MV && self.v[0] == self.v[1] }

    // The tracked registers it reads, or changes, without naming them.
    pub fn reads_fixed(self) -> Word {
        match self.op {
            CALL | CALLNR | TAIL => arguments(self.v[1]),
            SYS => arguments(self.v[0]),
            _ => 0,
        }
    }

    pub fn writes_fixed(self) -> Word {
        match self.op {
            CALL => CLOBBERED,
            SYS => ARGS,
            _ => 0,
        }
    }

    // Where its first target is.
    pub fn target(self) -> Word {
        if self.op < ops::BEQZ { 2 } else if self.op < ops::J { 1 } else { 0 }
    }
}

// Calls `f` with each of a line's targets.
pub fn each_target[F: FnMut(Word)](l: Line, tables: [Word], inout f: F) {
    if !ops::has_target(l.op) { return; }
    if l.op == ops::JTAB {
        for t in tables[l.v[2]..l.v[2] + l.v[3]] { f(t); }
        return;
    }
    f(l.v[l.target()]);
    if l.op == ops::BR3 { f(l.v[2]); }
}

// Puts what `f` gives in place of each.
pub fn change_targets[F: Fn(Word) -> Word](inout l: Line, inout tables: Vec[Word], f: F) {
    if !ops::has_target(l.op) { return; }
    if l.op == ops::JTAB {
        for i in l.v[2]..l.v[2] + l.v[3] { tables[i] = f(tables[i]); }
        return;
    }
    let k = l.target();
    l.v[k] = f(l.v[k]);
    if l.op == ops::BR3 { l.v[2] = f(l.v[2]); }
}

// The first line from `at` on that is no comment, or how many there are.
pub fn next_line(lines: [Line], at: Word) -> Word {
    let mut i = at;
    while i < lines.len() && lines[i].op == TEXT { i += 1; }
    i
}

static ZEROS: [Word; 81] = [0; 81];
static NONES: [Word; 81] = [-1; 81];

fn filled(n: Word, of: [Word]) -> Vec[Word] {
    let mut v: Vec[Word] = Vec::new();
    v.try_reserve(n);
    while v.len() < n { v.append(of[..(n - v.len()).min(of.len())]); }
    v
}

// `n` times 0, and -1.
pub fn zeros(n: Word) -> Vec[Word] { filled(n, ZEROS[..]) }

pub fn nones(n: Word) -> Vec[Word] { filled(n, NONES[..]) }
