// The instructions the lowering writes, and what the back end knows of
// each (`effects` in alloc.rs). Those only Trice and LLVM code need are
// not here.

use asm::text;

pub const TEXT: Word = 0;           // a comment
pub const LABEL: Word = 1;
pub const ADD: Word = 2;            // to TMAX: the operands may change places
pub const MUL: Word = 3;
pub const TMAX: Word = 7;
pub const SUB: Word = 8;
pub const DIV: Word = 9;            // to REMR: trap on a zero
pub const REMR: Word = 12;
pub const TLUT: Word = 24;          // the last of three registers
pub const MV: Word = 25;
pub const ADDI: Word = 26;
pub const SHI: Word = 27;
pub const CMPI: Word = 28;
pub const NEG: Word = 30;
pub const LI: Word = 36;
pub const LA: Word = 37;            // those after it stay, whatever reads them, but for TINS
pub const TINS: Word = 54;
pub const TMOVE: Word = 55;
pub const BSUM: Word = 57;
pub const LW: Word = 58;
pub const LT: Word = 59;
pub const SW: Word = 60;
pub const ST: Word = 61;
pub const BEQ: Word = 94;           // the first with a target
pub const BNE: Word = 95;
pub const BLT: Word = 96;
pub const BGE: Word = 97;
pub const BLE: Word = 98;
pub const BGT: Word = 99;
pub const BEQZ: Word = 100;         // the same six, of 0
pub const BGTZ: Word = 105;
pub const BR3: Word = 106;
pub const J: Word = 107;
pub const JTAB: Word = 108;         // the last with a target
pub const RET: Word = 109;
pub const CALL: Word = 112;
pub const SYS: Word = 113;
pub const CALLNR: Word = 114;       // a call that never returns
pub const TAIL: Word = 115;         // a call that is a jump

pub const COUNT: Word = 116;

// Their names, in order from ADD on.
pub fn names() -> String {
    let mut s = String::of("add mul min max tmin tmax sub div rem divr remr mulh sh cmp tmul tsum tcons tany");
    s.append(" band bor bxor bsh tlut mv addi shi cmpi tex neg tabs abs lzt tzt nzt li la");
    s.append(" fadd fsub fmul fdiv fmin fmax fcmp feq flt fle fma fsqrt fclass");
    s.append(" fcvt.f.i fcvt.i.f fcvt.i.f.rtz tins tmove tfill bsum lw lt sw st");
    let atomics = "lr sc amoswap amoadd amomin amomax amotlut cas";
    let mut at = 0;
    while at < atomics.len() {
        let name = text::word(atomics, inout at);
        write(inout s, " {} {}.aq {}.rl {}.aqrl", name, name, name, name);
    }
    s.append(" beq bne blt bge ble bgt beqz bnez bltz bgez blez bgtz br3 j jtab ret csrr fence");
    s.append(" call sys callnr tail");
    s
}

// What an instruction's words are, a letter for each: w, r and b a
// register it writes, reads or both, n a number, l a label, s a symbol.
// m is a register read for an address, whose offset is the next word,
// and p one that is the whole address.
static LETTERS: [Tryte; 92] = [
    0, 0, 0, 0,             // 0: ret, a comment or a label
    'w', 'r', 'r', 0,       // 1
    'w', 'r', 'r', 'n',     // 2: tlut
    'w', 'r', 0, 0,         // 3
    'w', 'r', 'n', 0,       // 4
    'w', 'r', 'n', 'n',     // 5: tex
    'w', 'n', 0, 0,         // 6
    'w', 's', 0, 0,         // 7: la
    'w', 'r', 'r', 'r',     // 8: fma
    'b', 'r', 'n', 'n',     // 9: tins
    'b', 'b', 'b', 0,       // 10
    'b', 'r', 'b', 0,       // 11: tfill
    'w', 'm', 'n', 0,       // 12
    'r', 'm', 'n', 0,       // 13
    'w', 'p', 0, 0,         // 14: lr
    'w', 'r', 'p', 0,       // 15
    'w', 'r', 'p', 'n',     // 16: amotlut
    'b', 'r', 'p', 0,       // 17: cas
    'r', 'r', 'l', 0,       // 18
    'r', 'l', 'l', 0,       // 19: br3
    'r', 'l', 0, 0,         // 20
    'l', 0, 0, 0,           // 21: j
    's', 's', 0, 0,         // 22: fence
];

// call and its like, and jtab, are written by hand (show.tst): a call's
// words are a symbol and how many arguments it has, sys has only the
// second, and a jtab's are a register read, the table's label, and where
// its labels begin in `tables` and how many they are.
static FORM: [Tryte; COUNT] = [
    0, 0,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 2,     // add to tlut
    3, 4, 4, 4, 5, 3, 3, 3, 3, 3, 3,                                        // mv to nzt
    6, 7,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 8, 3, 3, 3, 3, 3,                         // fadd to fcvt.i.f.rtz
    9, 10, 11, 10,
    12, 12, 13, 13,
    14, 14, 14, 14, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15,         // lr to amoadd
    15, 15, 15, 15, 15, 15, 15, 15, 16, 16, 16, 16, 17, 17, 17, 17,
    18, 18, 18, 18, 18, 18, 20, 20, 20, 20, 20, 20, 19, 21, 20, 0,          // beq to ret
    6, 22,
    0, 0, 0, 0,
];

// Where its letters begin.
pub fn form(op: Word) -> Word { FORM[op] as Word * 4 }

pub fn letter(form: Word, k: Word) -> Tryte { LETTERS[form + k] }

pub fn reads(c: Tryte) -> bool { c == 'r' || c == 'm' || c == 'b' || c == 'p' }

pub fn writes(c: Tryte) -> bool { c == 'w' || c == 'b' }

pub fn is_register(c: Tryte) -> bool { reads(c) || c == 'w' }

// Whether control goes on to the next line.
pub fn falls(op: Word) -> bool { op < J || op > RET && op < CALLNR }

pub fn has_target(op: Word) -> bool { op >= BEQ && op <= JTAB }

// Whether its block ends with it.
pub fn ends(op: Word) -> bool { op >= BEQ && (op <= RET || op >= CALLNR) }

// Whether it may go when nothing reads its result: all others trap,
// reach memory, raise a flag or jump.
pub fn is_pure(op: Word) -> bool { op >= ADD && op <= LA && (op < DIV || op > REMR) || op == TINS }

pub fn commutes(op: Word) -> bool { op >= ADD && op <= TMAX }

// The branch taken where `op`, one of BEQ to BGTZ, is not.
pub fn inverse(op: Word) -> Word { if op % 2 == 0 { op + 1 } else { op - 1 } }
