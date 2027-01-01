// Constants folded into what uses them (alloc/fold.rs).

use clean;
use line::is_tracked;
use line::nones;
use line::zeros;
use line::Body;
use line::Line;
use ops;
use ops::ADD;
use ops::ADDI;
use ops::BEQ;
use ops::BGE;
use ops::BGT;
use ops::BLE;
use ops::BLT;
use ops::BNE;
use ops::LT;
use ops::LW;
use ops::MUL;
use ops::NEG;
use ops::SHI;
use ops::ST;
use ops::SUB;
use ops::SW;

// The largest immediate of an addi, and offset of a load or store.
pub const MOST: Word = 21523360;

pub fn fits(v: Word) -> bool { v <= MOST && v >= -MOST }

// Whether `a + b` does, and is not small only because it wrapped: that
// takes two far ones of the same sign.
fn sum_fits(a: Word, b: Word) -> bool { fits(a.wrapping_add(b)) && (fits(a) || (a < 0) != (b < 0)) }

// What the registers written once hold, as far as it is used: a constant,
// or another such register and a constant.
struct Known { kind: Vec[Word], base: Vec[Word], value: Vec[Word] }

const NOTHING: Word = 0;
const CONSTANT: Word = 1;
const OFFSET: Word = 2;

impl Known {
    // A register read before the line that writes it is a loop's, and its
    // value the last turn's.
    fn of(body: Body) -> Known {
        let count = clean::writes(body.lines[..], body.regs);
        let mut early = nones(body.regs);           // 0: read first
        let mut met = zeros(body.regs);
        for l in body.lines[..] {
            let form = ops::form(l.op);
            for k in 0..4 {
                let c = ops::letter(form, k);
                if c == 0 { break; }
                if ops::reads(c) && l.v[k] >= 0 && met[l.v[k]] == 0 { early[l.v[k]] = 0; }
            }
            for k in 0..3 {
                let c = ops::letter(form, k);
                if c == 0 { break; }
                if ops::writes(c) && l.v[k] >= 0 { met[l.v[k]] = 1; }
            }
        }
        let once = fn(r: Word) r >= 0 && count[r] == 1 && early[r] < 0;
        let mut known = Known { kind: zeros(body.regs), base: zeros(body.regs), value: zeros(body.regs) };
        for l in body.lines[..] {
            if l.op == ops::LI && once(l.v[0]) {
                known.kind[l.v[0]] = CONSTANT;
                known.value[l.v[0]] = l.v[1];
            } else if l.op == ADDI && once(l.v[0]) && once(l.v[1]) && l.v[0] != l.v[1] {
                known.kind[l.v[0]] = OFFSET;
                known.base[l.v[0]] = l.v[1];
                known.value[l.v[0]] = l.v[2];
            }
        }
        known
    }

    fn kind(self, r: Word) -> Word { if r < 0 { NOTHING } else { self.kind[r] } }
}

// Whether anything changed.
pub fn fold(inout body: Body) -> bool {
    let mut any = false;
    loop {
        let known = Known::of(body);
        let mut changed = false;
        let mut gone = false;
        for i in 0..body.lines.len() {
            let l = body.lines[i];
            if l.op < ADD || l.op > ops::BGTZ { continue; }
            match folded(l, known) {
                Folded::No => {}
                Folded::To(l) => {
                    body.lines[i] = l;
                    changed = true;
                }
                Folded::Gone => {
                    body.lines[i].op = -1;
                    changed = true;
                    gone = true;
                }
            }
        }
        if !changed { return any; }
        if gone { body.lines.retain(fn(l) l.op >= 0); }
        any = true;
    }
}

enum Folded { No, To(Line), Gone }

fn to(op: Word, a: Word, b: Word, c: Word) -> Folded { Folded::To(Line { op: op, v: [a, b, c, 0] }) }

fn folded(l: Line, known: Known) -> Folded {
    let op = l.op;
    let (d, a, b) = (l.v[0], l.v[1], l.v[2]);
    match op {
        ADD | SUB | MUL if is_tracked(d) => arithmetic(op, d, a, b, known),
        ADDI if is_tracked(d) => {
            match known.kind(a) {
                CONSTANT => to(ops::LI, d, known.value[a].wrapping_add(b), 0),
                _ if b == 0 => to(ops::MV, d, a, 0),
                OFFSET if sum_fits(known.value[a], b) => to(ADDI, d, known.base[a], known.value[a] + b),
                _ => Folded::No,
            }
        }
        SHI if is_tracked(d) && b == 0 => to(ops::MV, d, a, 0),
        NEG if is_tracked(d) && known.kind(a) == CONSTANT => to(ops::LI, d, -known.value[a], 0),
        LW | LT | SW | ST if known.kind(a) == OFFSET => {
            if sum_fits(b, known.value[a]) { to(op, d, known.base[a], b + known.value[a]) } else { Folded::No }
        }
        _ if op >= BEQ && op <= BGT => compared(op, d, a, b, known),
        _ if op >= ops::BEQZ && op <= ops::BGTZ && known.kind(d) == CONSTANT => {
            if holds(op - 6, known.value[d], 0) { to(ops::J, a, 0, 0) } else { Folded::Gone }
        }
        _ => Folded::No,
    }
}

fn arithmetic(op: Word, d: Word, a: Word, b: Word, known: Known) -> Folded {
    let right = known.kind(b) == CONSTANT;
    let left = known.kind(a) == CONSTANT;
    if left && right {
        let (x, y) = (known.value[a], known.value[b]);
        return to(ops::LI, d, match op {
            ADD => x.wrapping_add(y),
            SUB => x.wrapping_sub(y),
            _ => x.wrapping_mul(y),
        }, 0);
    }
    if !right && (!left || op == SUB) { return Folded::No; }
    // The other operand, and the constant.
    let (r, k) = if right { (a, known.value[b]) } else { (b, known.value[a]) };
    if op == MUL {
        if k == 0 { return to(ops::LI, d, 0, 0); }
        if k == 1 { return to(ops::MV, d, r, 0); }
        // Times 3^e is a shift.
        let e = builtin::tzt(k);
        return if k == 1 << e { to(SHI, d, r, e) } else { Folded::No };
    }
    if k == 0 { return to(ops::MV, d, r, 0); }
    if !fits(k) { return Folded::No; }
    to(ADDI, d, r, if op == ADD { k } else { -k })
}

// A branch on two registers.
fn compared(op: Word, a: Word, b: Word, label: Word, known: Known) -> Folded {
    let left = known.kind(a) == CONSTANT;
    let right = known.kind(b) == CONSTANT;
    if a == b || left && right {
        let taken = if a == b { holds(op, 0, 0) } else { holds(op, known.value[a], known.value[b]) };
        return if taken { to(ops::J, label, 0, 0) } else { Folded::Gone };
    }
    if right && known.value[b] == 0 { return to(op + 6, a, label, 0); }
    if left && known.value[a] == 0 {
        // 0 < b is b > 0.
        let turned = match op {
            BLT => BGT,
            BGT => BLT,
            BLE => BGE,
            BGE => BLE,
            _ => op,
        };
        return to(turned + 6, b, label, 0);
    }
    Folded::No
}

// Whether the branch is taken.
fn holds(op: Word, x: Word, y: Word) -> bool {
    match op {
        BEQ => x == y,
        BNE => x != y,
        BLT => x < y,
        BGE => x >= y,
        BLE => x <= y,
        _ => x > y,
    }
}
