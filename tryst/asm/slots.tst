// Compressed instructions, two to a word (docs/isa.md 6.1): what each
// c. mnemonic stands for, and which slot a full instruction fits
// (slots.rs, and compressed.rs in rust/core).

use emit;
use isa;
use isa::Field;
use isa::Form;
use isa::Mnemonic;
use isa::Op;
use layout::Layout;
use names;
use operands::Arg;
use operands::Operand;
use operands::Operands;
use pointer::Pointer;
use pointer::Pointers;

// The opcode of a word that is two slots.
const BUNDLE: Word = 121;
// c.nop, for a slot nothing goes in.
pub const NOP: Word = 4;

const GP: Word = -10;               // the registers
const RA: Word = -12;
const SP: Word = -13;
const PAGE: Word = 19683;

pub fn bundle(a: Word, b: Word) -> Word { BUNDLE + (a << 5) + (b << 16) }

// The slot that stands for `word`, one instruction, if there is one.
pub fn fit(word: Word) -> Option[Word] {
    let trits = fn(low: Word, width: Word) builtin::remr(word >> low, 1 << width);
    let (opcode, rd, rs1, rs2, imm) = (trits(0, 5), trits(5, 3), trits(8, 3), trits(11, 3), trits(11, 16));
    let near = fn(v: Word) v.abs() <= 121;
    let words = imm % 3 == 0 && near(imm / 3);
    // With an immediate, and with two registers.
    let ci = fn(op: Word, v: Word) Some(op + (rd << 3) + (v << 6));
    let cr = fn(op: Word, f: Word, rs: Word, rd: Word) Some(op + (rd << 3) + (rs << 6) + (f << 9));
    match opcode {
        34 => {     // addi
            if rs1 == 0 {
                if rd == 0 && imm == 0 { return Some(NOP); }
                if near(imm) { return ci(5, imm); }
                if imm % PAGE == 0 && near(imm / PAGE) { return ci(-5, imm / PAGE); }
            }
            if imm == 0 { return cr(1, 0, rs1, rd); }
            if rs1 == GP && words { return ci(-6, imm / 3); }
            if rs1 == rd && near(imm) { return ci(4, imm); }
        }
        1 | 2 | 9 | 3 | 10 | 11 if rd == rs1 => {   // add sub cmp mul min max
            return cr(1, match opcode { 1 => 1, 2 => -1, 9 => 2, 3 => -2, 10 => 3, _ => -3 }, rs2, rd);
        }
        19 if rd == rs1 => {    // tlut
            match trits(17, 10) {
                5792 => return cr(1, 4, rs2, rd),       // tmin
                9728 => return cr(1, -4, rs2, rd),      // tmax
                _ => {}
            }
        }
        // lw and sw, whose rs2 is where rd is.
        -2 | -4 if rs1 == SP && words => return ci(if opcode == -2 { 8 } else { 9 }, imm / 3),
        -2 | -4 if rs1 == GP && words => return ci(if opcode == -2 { -7 } else { -8 }, imm / 3),
        -1 | -2 | -3 | -4 if imm == 0 => {
            return cr(2, match opcode { -2 => 0, -4 => 1, -1 => -1, _ => 2 }, rs1, rd);
        }
        -11 if imm == 0 && rd == 0 => return cr(3, 0, rs1, 0),      // jalr
        -11 if imm == 0 && rd == RA => return cr(3, 1, rs1, 0),
        -30 => return cr(3, -1, 0, 0),              // sys
        -31 => return cr(3, 2, 0, 0),               // tret
        30 | 35 if rd == rs1 && near(imm) => return ci(if opcode == 30 { 6 } else { 7 }, imm),  // shi cmpi
        -12 if trits(7, 1) == 0 => {                // b, without a hint
            let (cond, off) = (trits(5, 2), trits(14, 13));
            // Either side may be r0 where the order is nothing.
            if (rs1 == 0 || rs2 == 0) && near(off) && (cond == 0 || cond == 3) {
                return Some((if cond == 0 { 10 } else { 11 }) + (rs1 + rs2 << 3) + (off << 6));
            }
            if off.abs() > 4 { return None; }
            return match cond {
                0 => cr(-1, off, rs2, rs1),
                3 => cr(-2, off, rs2, rs1),
                -1 => cr(-3, off, rs2, rs1),
                1 => cr(-3, off, rs1, rs2),
                -2 => cr(-4, off, rs2, rs1),
                2 => cr(-4, off, rs1, rs2),
                _ => None,
            };
        }
        -10 if rd == 0 || rd == RA => {             // jal
            let off = trits(8, 19);
            if off.abs() <= 3280 { return Some((if rd == 0 { 12 } else { 13 }) + (off << 3)); }
        }
        _ => {}
    }
    None
}

// The slot of statement `i`, in the word at `at`.
pub fn slot(ops: Operands, i: Word, args: [Operand], at: Word, near: Option[Pointer], inout values: Vec[DWord]) -> Result[Word, String] {
    let mnemonic = ops.source.stmts[i].mnemonic;
    if let Mnemonic::Slot(form) = ops.known.mnemonic(mnemonic) {
        return by_hand(ops, i, form, args, at as DWord);
    }
    values.truncate(0);
    emit::instruction(ops, i, mnemonic, args, at, near, inout values)?;
    fit(values[0] as Word).ok_or_else(fn() String::of("does not fit a slot"))
}

// A c. instruction takes the operands of the full one, less those its
// form fixes.
fn by_hand(ops: Operands, i: Word, form: Form, args: [Operand], pc: DWord) -> Result[Word, String] {
    let name = ops.source.names.text(ops.source.stmts[i].mnemonic);
    if args.len() != form.takes {
        return Err(format("{} takes {} operand(s), got {}", name, form.takes, args.len()));
    }
    let mut list: Vec[Arg] = Vec::new();
    for c in form.args[..] {
        list.push(match c {
            'a' => Arg::Given(args[0]),
            'b' => Arg::Given(args[1]),
            'c' => Arg::Given(args[2]),
            'z' => Arg::Reg(0),
            'r' => Arg::Reg(RA),
            'g' => Arg::Reg(GP),
            'S' => Arg::From(args[1], SP),
            'G' => Arg::From(args[1], GP),
            'J' => Arg::From(args[0], 0),
            '0' => Arg::Value(0),
            '<' => Arg::Value(5792),
            '>' => Arg::Value(9728),
            _ => break,
        });
    }
    let op = ops.known.op(form.opcode);
    let word = ops.encode(i, op, "", list[..], form.cond, pc)?;
    fit(word).ok_or_else(fn() format("{} does not fit {}", written(ops, op, word, pc), name))
}

// The instruction as the disassembler has it (disasm.rs): one of those
// that may not fit, so none with a letter that is not here.
fn written(ops: Operands, op: Op, word: Word, pc: DWord) -> String {
    let field = fn(f: Field) isa::field(f, op.format, word);
    let mut out = String::of(ops.source.names.text(op.name));
    if op.format == 'B' {
        out.append(match field(Field::Cond) { 0 => "eq", 3 => "ne", -1 => "lt", _ => "le" });
    }
    for k in 0..op.count() {
        out.append(if k == 0 { " " } else { ", " });
        match op.syntax[k] {
            'd' => out.append(isa::register_name(field(Field::Rd))[..]),
            's' => out.append(isa::register_name(field(Field::Rs1))[..]),
            't' => out.append(isa::register_name(field(Field::Rs2))[..]),
            'i' => write(inout out, "{}", field(Field::Imm)),
            'm' => write(inout out, "{}({})", field(Field::Imm), isa::register_name(field(Field::Rs1))),
            _ => write(inout out, "{}", pc + 3 * field(if op.format == 'B' { Field::Off } else { Field::Imm }) as DWord),
        }
    }
    out
}

// Those under .compress, which may go in a slot unasked. A c. mnemonic
// there counts too, though it goes in one either way.
pub fn compressible(ops: Operands) -> Vec[bool] {
    let mut on = false;
    let mut found: Vec[bool] = Vec::new();
    found.try_reserve(ops.source.stmts.len());
    for s in ops.source.stmts[..] {
        let m = s.mnemonic;
        if m == names::COMPRESS { on = true; }
        if m == names::NOCOMPRESS { on = false; }
        found.push(on && m >= names::DIRECTIVES && ops.source.names.text(m)[0] != '.');
    }
    found
}

// Takes from `l.slotted` those that share a word and do not fit a slot
// there, and says whether there were any: then it is to be laid out
// again.
pub fn refuse(inout l: Layout) -> bool {
    let mut any = false;
    let mut args: Vec[Operand] = Vec::new();
    let mut values: Vec[DWord] = Vec::new();
    let mut section = names::TEXT;
    let mut pointers = Pointers::new();
    for i in 0..l.ops.source.stmts.len() {
        if pointers.follow(l.ops, i, inout section, inout args) || !l.slotted[i] { continue; }
        let second = l.second(i);
        if !second && !l.second(i + 1) { continue; }
        l.ops.list(i, inout args);
        let at = if second { l.places[i] + 1 } else { l.places[i] };
        if slot(l.ops, i, args[..], at, pointers.get(section), inout values).is_err() {
            l.slotted[i] = false;
            any = true;
        }
    }
    any
}
