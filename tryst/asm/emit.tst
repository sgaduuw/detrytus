// Pass two (`emit` in assembler.rs): the trytes, now that every symbol
// is known.

use decimal;
use expr::Symbols;
use fault::Fault;
use fault::repr;
use pointer;
use pointer::Pointer;
use pointer::Pointers;
use isa::Mnemonic;
use layout;
use layout::Failed;
use layout::Layout;
use layout::MOST;
use layout::address;
use layout::bad;
use layout::count;
use layout::quoted;
use names;
use names::ASCII;
use names::ASSERT;
use names::FLOAT;
use names::Names;
use names::STRING;
use names::TRYTE;
use names::WORD;
use names::WORDS;
use names::ZERO;
use operands;
use operands::Operand;
use operands::Operands;
use pseudo;
use slots;
use source::Bad;

// Trytes at consecutive addresses that one section wrote, one after
// another: those of `data` from `start` on.
#[derive(Copy, Clone)]
pub struct Run { pub at: Word, pub len: Word, pub start: Word, section: Word }

pub struct Image {
    pub names: Names,
    pub symbols: Symbols,       // labels and .equ values
    pub labels: Vec[Word],      // the names of the labels, as they were bound
    pub runs: Vec[Run],         // by address
    pub data: Vec[Tryte],
}

struct Writing {
    runs: Vec[Run],
    data: Vec[Tryte],
    open: Word,                 // the run being written
    next: DWord,                // the address after it
    limit: DWord,               // the last address before another run
}

impl Writing {
    // An address may be written once.
    fn put(inout self, a: DWord, t: Tryte, section: Word, names: Names) -> Result[(), String] {
        if a != self.next || a > self.limit || section != self.runs[self.open].section {
            self.begin(a, section, names)?;
        }
        self.data.push(t);
        self.next = a + 1;
        Ok(())
    }

    // A word, its low 27 trits: `at` is its middle.
    fn put_word(inout self, at: DWord, v: Word, section: Word, names: Names) -> Result[(), String] {
        self.put(at - 1, v as Tryte, section, names)?;
        self.put(at, (v >> 9) as Tryte, section, names)?;
        self.put(at + 1, (v >> 18) as Tryte, section, names)
    }

    fn close(inout self) {
        if self.runs.len() > 0 {
            self.runs[self.open].len = self.data.len() - self.runs[self.open].start;
        }
    }

    fn begin(inout self, a: DWord, section: Word, names: Names) -> Result[(), String] {
        let a = address(a)? as Word;
        self.close();
        // The runs before k begin at a or before it.
        let mut k = 0;
        let mut end = self.runs.len();
        while k < end {
            let middle = (k + end) / 2;
            if self.runs[middle].at <= a { k = middle + 1; } else { end = middle; }
        }
        if k > 0 && self.runs[k - 1].at as DWord + self.runs[k - 1].len as DWord > a as DWord {
            let owner = self.runs[k - 1].section;
            let mut message = format("address {} assembled twice", a);
            if owner != section {
                write(inout message, ": section {} runs into section {}", names.text(section), names.text(owner));
            }
            return Err(message);
        }
        self.runs.insert(k, Run { at: a, len: 0, start: self.data.len(), section: section });
        self.open = k;
        self.limit = if k + 1 < self.runs.len() { self.runs[k + 1].at as DWord - 1 } else { MOST };
        Ok(())
    }
}

pub fn emit(sink l: Layout) -> Result[Image, Fault] {
    let mut w = Writing { runs: Vec::new(), data: Vec::new(), open: 0, next: MOST + 1, limit: 0 };
    // All at once: a Vec that grows leaves its old memory behind.
    if l.size <= MOST { w.data.try_reserve(l.size as Word); }
    let mut args: Vec[Operand] = Vec::new();
    let mut values: Vec[DWord] = Vec::new();
    let mut section = names::TEXT;
    let mut shift: DWord = 0;
    let mut pointers = Pointers::new();
    for i in 0..l.ops.source.stmts.len() {
        let mnemonic = l.ops.source.stmts[i].mnemonic;
        if mnemonic == names::NONE { continue; }
        if pointers.follow(l.ops, i, inout section, inout args) {
            shift = l.sections.values()[l.sections.find(section).unwrap()].shift;
            continue;
        }
        if l.second(i) { continue; }
        l.ops.list(i, inout args);
        let near = pointers.get(section);
        let shares = l.second(i + 1) || match l.ops.known.mnemonic(mnemonic) {
            Mnemonic::Slot(_) => true,
            _ => false,
        };
        let r = if shares {
            bundle(l, i, near, section, shift, inout args, inout values, inout w)
        } else {
            statement(l.ops, i, l.places[i], mnemonic, args[..], section, shift, near, inout values, inout w).map_err(fn(m) bad(i, m))
        };
        if let Err(b) = r { return Err(l.ops.source.fault(b)); }
    }
    w.close();
    Ok(Image { names: l.ops.source.names, symbols: l.ops.symbols, labels: l.labels, runs: w.runs, data: w.data })
}

// Statement `i` and the one after it, if that shares its word.
fn bundle(
    l: Layout, i: Word, near: Option[Pointer], section: Word, shift: DWord, inout args: Vec[Operand],
    inout values: Vec[DWord], inout w: Writing,
) -> Result[(), Bad] {
    let at = l.places[i];
    let a = slots::slot(l.ops, i, args[..], at, near, inout values).map_err(fn(m) bad(i, m))?;
    let mut b = slots::NOP;
    if l.second(i + 1) {
        l.ops.list(i + 1, inout args);
        b = slots::slot(l.ops, i + 1, args[..], at, near, inout values).map_err(fn(m) bad(i + 1, m))?;
    }
    w.put_word(at as DWord + shift, slots::bundle(a, b), section, l.ops.source.names).map_err(fn(m) bad(i, m))
}

// All its values first, so that one with none comes before one that does
// not fit.
fn statement(
    ops: Operands, i: Word, at: Word, mnemonic: Word, args: [Operand], section: Word, shift: DWord,
    near: Option[Pointer], inout values: Vec[DWord], inout w: Writing,
) -> Result[(), String] {
    values.truncate(0);
    match mnemonic {
        ASSERT => return match layout::check(ops, i, args) {
            Ok(_) => Ok(()),
            Err(Failed::Check(m) | Failed::Value(m)) => Err(m),
        },
        ZERO | WORDS => {
            let n = count(ops, i, args)?;
            let first = at as DWord + shift - (if mnemonic == WORDS { 1 } else { 0 });
            for k in 0..(if mnemonic == WORDS { 3 * n } else { n }) { w.put(first + k as DWord, 0, section, ops.source.names)?; }
            return Ok(());
        }
        STRING | ASCII | TRYTE => {
            if mnemonic == TRYTE {
                for o in args { values.push(ops.value(i, o, Some(at as DWord))?); }
            } else {
                values.append(quoted(ops, i, args[0])?[..]);
                if mnemonic == STRING { values.push(0); }
            }
            for k in values[..].indices() {
                let v = values[k];
                if v > 9841 || v < -9841 { return Err(format("{} does not fit a tryte", v)); }
                w.put((at + k) as DWord + shift, v as Tryte, section, ops.source.names)?;
            }
            return Ok(());
        }
        // A word is stored as given: its low 27 trits.
        WORD => for o in args { values.push(ops.value(i, o, Some(at as DWord))?); },
        FLOAT => for o in args {
            let t = ops.text(i, o);
            let Some(v) = decimal::from_decimal(t[..]) else {
                return Err(format("not a floating point number: '{}'", t));
            };
            values.push(v as DWord);
        },
        _ if mnemonic < names::DIRECTIVES => return Ok(()),
        _ => instruction(ops, i, mnemonic, args, at, near, inout values)?,
    }
    let at = (at - builtin::remr(at, 3)) as DWord + shift;
    for k in values[..].indices() {
        w.put_word(at + 3 * k as DWord, values[k] as Word, section, ops.source.names)?;
    }
    Ok(())
}

// The words of an instruction. `at` is as in `Layout.places`.
pub fn instruction(ops: Operands, i: Word, mnemonic: Word, args: [Operand], at: Word, near: Option[Pointer], inout values: Vec[DWord]) -> Result[(), String] {
    let long = at % 3 != 0;
    let pc = (if long { at - 1 } else { at }) as DWord;
    let t = ops.source.names.text(mnemonic);
    let (known, dot) = layout::split(ops, mnemonic);
    let suffix = t[(dot + 1).min(t.len())..];
    if let Some(p) = near {
        if dot == t.len() && pointer::applies(ops, i, known, args) {
            values.push(pointer::encode(ops, i, known, args, p, pc)? as DWord);
            return Ok(());
        }
    }
    match known {
        Mnemonic::Real(op) => {
            values.push(ops.encode(i, op, suffix, operands::all(args)[..], 0, pc)? as DWord);
            Ok(())
        }
        Mnemonic::Pseudo(p) => pseudo::expand(ops, i, p, t[..dot], suffix, args, pc, long, inout values),
        _ => Err(format("unknown instruction {}", repr(t))),
    }
}
