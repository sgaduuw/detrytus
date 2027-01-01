// The global pointer (gp.rs): under `.gp E`, `la rd, symbol` is one
// `addi rd, gp, symbol - E`, and a load or store may name a symbol
// instead of `imm(reg)`. Each section keeps its own `.gp`.
//
// The Rust one writes such a statement anew before layout. Here it stays
// as it is, and each pass follows which `.gp` is in force.

use expr;
use expr::Wrong;
use isa::LA;
use isa::Mnemonic;
use layout;
use names;
use operands::Arg;
use operands::Operand;
use operands::Operands;
use pseudo::ADDI;
use source::Bad;

const GP: Word = -10;               // the register
// How far an offset of 16 trits reaches.
const REACH: DWord = 21523360;

// What gp holds: the operand of a `.gp`, and its statement.
#[derive(Copy, Clone)]
pub struct Pointer { stmt: Word, value: Operand }

// By section, those that have one.
pub struct Pointers { all: OrdMap[Word, Pointer] }

impl Pointers {
    pub fn new() -> Pointers { Pointers { all: OrdMap::new() } }

    // Statement `i` is a .gp, or a .nogp, in `section`.
    pub fn set(inout self, section: Word, i: Word, args: [Operand]) {
        if args.len() == 0 {
            self.all.remove(section);
        } else {
            self.all.insert(section, Pointer { stmt: i, value: args[0] });
        }
    }

    // Whether statement `i` says what section follows, or what gp holds
    // there.
    pub fn follow(inout self, ops: Operands, i: Word, inout section: Word, inout args: Vec[Operand]) -> bool {
        let m = ops.source.stmts[i].mnemonic;
        if m != names::SECTION && m != names::GP && m != names::NOGP { return false; }
        ops.list(i, inout args);
        if m == names::SECTION {
            section = ops.source.names.find(ops.text(i, args[0])[..]);
        } else {
            self.set(section, i, args[..]);
        }
        true
    }

    pub fn get(self, section: Word) -> Option[Pointer] { self.all.find(section).map(fn(k) self.all.values()[k]) }
}

// Every .gp has its operand, and a .nogp none: before anything else is
// wrong.
pub fn check(ops: Operands) -> Result[(), Bad] {
    let mut args: Vec[Operand] = Vec::new();
    for i in 0..ops.source.stmts.len() {
        let m = ops.source.stmts[i].mnemonic;
        if m != names::GP && m != names::NOGP { continue; }
        ops.list(i, inout args);
        layout::expect(ops, i, args[..], if m == names::GP { 1 } else { 0 }).map_err(fn(e) layout::bad(i, e))?;
    }
    Ok(())
}

// Whether a .gp changes statement `i`, `m` with no suffix: an la, but for
// la gp, which gives gp its value, or a load or store with no base.
pub fn applies(ops: Operands, i: Word, m: Mnemonic, args: [Operand]) -> bool {
    if args.len() != 2 { return false; }
    match m {
        Mnemonic::Pseudo(LA) => ops.register(i, args[0]).unwrap_or(0) != GP,
        Mnemonic::Real(op) if op.opcode <= -1 && op.opcode >= -4 => ops.base(i, args[1]).is_none(),
        _ => false,
    }
}

// The word of a statement that `p` changes. What is wrong with the symbol
// or with gp's value is said of that; what is wrong with the difference,
// of the operand it is in the Rust one.
pub fn encode(ops: Operands, i: Word, m: Mnemonic, args: [Operand], p: Pointer, pc: DWord) -> Result[Word, String] {
    // Parentheses go around both, and in a load or store around the
    // difference.
    let (op, around) = match m {
        Mnemonic::Real(op) => (op, 2),
        _ => (ops.known.op(ADDI), 1),
    };
    let mut wrong: Option[Wrong] = None;
    let mut value = fn(i: Word, o: Operand) {
        match ops.nested(o, Some(pc), false, around) {
            Err(Wrong::Deep) => {
                wrong = Some(Wrong::Deep);
                ops.value(i, o, Some(pc))
            }
            Err(w) => Err(ops.message(i, o, w)),
            Ok(v) => Ok(v),
        }
    };
    let symbol = value(i, args[1])?;
    // ponytail: read again for each statement, as in the Rust one, so a
    // long E costs its length each time. Real ones are short. If that
    // changes, keep the value of one without '.' in the Pointer, and how
    // deep it is: a load allows one parenthesis less than an la.
    let e = value(p.stmt, p.value)?;
    let texts = fn() (ops.text(i, args[1]), ops.text(p.stmt, p.value));
    let distance = match symbol.checked_sub(e) {
        Some(d) => d,
        None => {
            wrong = Some(wrong.unwrap_or(Wrong::Large));
            0
        }
    };
    if distance > REACH || distance < -REACH {
        let (s, e) = texts();
        return Err(format("{} is {} trytes from gp ({}), beyond the 16 trits an offset holds", s, distance, e));
    }
    if let Some(w) = wrong {
        ops.register(i, args[0])?;
        let (s, e) = texts();
        let t = if around == 2 { format("(({}) - ({}))", s, e) } else { format("({}) - ({})", s, e) };
        return Err(expr::message(w, t[..], 0, ops.source.names));
    }
    if around == 2 { return ops.encode(i, op, "", [Arg::Given(args[0]), Arg::Memory(distance, GP)][..], 0, pc); }
    ops.encode(i, op, "", [Arg::Given(args[0]), Arg::Reg(GP), Arg::Value(distance)][..], 0, pc)
}
