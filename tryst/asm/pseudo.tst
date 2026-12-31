// Pseudo-instructions, each one or two machine instructions (pseudo.rs).

use expr::Wrong;
use isa;
use isa::BRANCH;
use isa::BRANCH_ZERO;
use isa::CALL;
use isa::CSRR;
use isa::CSRW;
use isa::J;
use isa::LA;
use isa::LI;
use isa::LOGIC;
use isa::MV;
use isa::NEG;
use isa::NOP;
use isa::NOT;
use isa::RET;
use isa::SGN;
use isa::TABS;
use isa::TMAP;
use operands::Arg;
use operands::Operand;
use operands::Operands;

const ADDI: Word = 34;
const LUI: Word = 36;
const AUIPC: Word = 37;
const SUB: Word = 2;
const CMP: Word = 9;
const TLUT: Word = 19;
const JAL: Word = -10;
const JALR: Word = -11;
const B: Word = -12;
const CSRRW: Word = -32;
const RA: Word = -12;

const HALF_WORD: DWord = 3812798742493;
// What one addi can load.
const SHORT: DWord = 21523360;

// The conditions of beqz and so on, and of beq and so on.
static CONDITIONS: [Word; 12] = [0, 3, -1, 1, -2, 2, 0, 3, 1, -1, 2, -2];

// How many operands each takes; the b<cond> are held to those of b.
fn arity(p: Word) -> Word {
    match p {
        NOP | RET => 0,
        J | CALL => 1,
        MV | NEG | NOT | SGN | CSRR | CSRW | TABS | LI | LA => 2,
        TMAP => 3,
        _ => if p < BRANCH_ZERO { 3 } else { 2 },
    }
}

// Whether it needs two words, which layout decides, once: not when what
// li loads is known and small.
pub fn long(ops: Operands, p: Word, args: [Operand]) -> Result[bool, Wrong] {
    if p == LA { return Ok(true); }
    if p != LI || args.len() != 2 { return Ok(false); }
    match ops.evaluate(args[1], None, false) {
        Ok(v) => Ok(v > SHORT || v < -SHORT),
        Err(Wrong::Undefined(_) | Wrong::NoHere) => Ok(true),
        Err(w) => Err(w),
    }
}

// Puts the words of statement `i`, pseudo-instruction `p` by the name
// `name`, in `out`.
pub fn expand(
    ops: Operands, i: Word, p: Word, name: [Tryte], suffix: [Tryte], args: [Operand], pc: DWord, long: bool,
    inout out: Vec[DWord],
) -> Result[(), String] {
    let n = args.len();
    if p < BRANCH && n != arity(p) {
        return Err(format("{} takes {} operand(s), got {}", name, arity(p), n));
    }
    let arg = fn(k: Word) if k < n { Arg::Given(args[k]) } else { Arg::Value(0) };
    let (a, b, c) = (arg(0), arg(1), arg(2));
    let none = Arg::Reg(0);
    let mut one = fn(opcode: Word, list: [Arg], cond: Word, at: DWord) {
        ops.encode(i, ops.known.op(opcode), suffix, list, cond, at).map(fn(w) out.push(w as DWord))
    };
    match p {
        NOP => one(ADDI, [none, none, Arg::Value(0)][..], 0, pc),
        MV => one(ADDI, [a, b, Arg::Value(0)][..], 0, pc),
        NEG | NOT => one(SUB, [a, none, b][..], 0, pc),
        SGN => one(CMP, [a, b, none][..], 0, pc),
        J => one(JAL, [none, a][..], 0, pc),
        CALL => one(JAL, [Arg::Reg(RA), a][..], 0, pc),
        RET => one(JALR, [none, Arg::Memory(RA)][..], 0, pc),
        CSRR => one(CSRRW, [a, b, none][..], 0, pc),
        CSRW => {
            // From r0 it would only read (isa.md 7.12).
            if let Ok(0) = ops.register(i, args[1]) {
                return Err(String::of("csrw from zero writes nothing (a CSR instruction with r0 as its source only reads): write from a register holding 0"));
            }
            one(CSRRW, [none, a, b][..], 0, pc)
        }
        TABS => {
            let table = isa::get(ops.known.tables, ops.source.names.find("tabs")).unwrap();
            one(TLUT, [a, b, none, Arg::Value(table as DWord)][..], 0, pc)
        }
        LI => {
            let v = ops.value(i, args[1], Some(pc))?;
            if v > HALF_WORD || v < -HALF_WORD { return Err(format("{} does not fit a word", v)); }
            if !long { return one(ADDI, [a, none, Arg::Value(v)][..], 0, pc); }
            // lui gives all but the low 8 trits.
            one(LUI, [a, Arg::Value(v >> 8)][..], 0, pc)?;
            one(ADDI, [a, a, Arg::Value(v - (v >> 8 << 8))][..], 0, pc + 3)
        }
        LA => {
            let target = ops.value(i, args[1], Some(pc))?;
            let Some(v) = target.checked_sub(pc) else { return Err(ops.message(i, args[1], Wrong::Large)); };
            one(AUIPC, [a, Arg::Value(v >> 8)][..], 0, pc)?;
            one(ADDI, [a, a, Arg::Value(v - (v >> 8 << 8))][..], 0, pc + 3)
        }
        TMAP => {
            // The function's three trits, each for the three tlut looks at.
            let f = ops.value(i, args[2], Some(pc))?;
            let mut table = 0;
            for k in 0..3 { table += builtin::remr((f >> k) as Word, 3) * 13 << k * 3; }
            one(TLUT, [a, b, none, Arg::Value(table as DWord)][..], 0, pc)
        }
        _ if p < BRANCH_ZERO => {
            let table = isa::get(ops.known.tables, ops.source.names.find(name)).unwrap();
            one(TLUT, [a, b, c, Arg::Value(table as DWord)][..], 0, pc)
        }
        _ if p < BRANCH => one(B, [a, none, b][..], CONDITIONS[p - BRANCH_ZERO], pc),
        _ => {
            let mut list: Vec[Arg] = Vec::new();
            for o in args { list.push(Arg::Given(o)); }
            one(B, list[..], CONDITIONS[p - BRANCH_ZERO], pc)
        }
    }
}
