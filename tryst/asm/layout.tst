// Pass one (`layout` in assembler.rs): where each statement goes, and
// what each label is.

use expr::Symbols;
use pointer;
use pointer::Pointers;
use isa;
use isa::Known;
use isa::Mnemonic;
use names;
use names::ALIGN;
use names::ASCII;
use names::ASSERT;
use names::BALIGN;
use names::COMPRESS;
use names::EQU;
use names::FLOAT;
use names::GLOBAL;
use names::GP;
use names::NOCOMPRESS;
use names::NOGP;
use names::ORG;
use names::PART;
use names::SECTION;
use names::SET;
use names::STRING;
use names::TRYTE;
use names::WORD;
use names::WORDS;
use names::ZERO;
use fault::repr;
use operands;
use operands::Operand;
use operands::Operands;
use pseudo;
use slots;
use source;
use source::Bad;
use source::LABEL;
use source::Source;
use text;
use token;

pub const MOST: DWord = 3812798742493;      // the largest word

// The next free tryte of a section, and its load address less its run
// address.
#[derive(Copy, Clone)]
pub struct Place { loc: DWord, pub shift: DWord }

// So that the first word is at 0.
static START: Place = Place { loc: -1, shift: 0 };

pub struct Layout {
    pub ops: Operands,
    // For each statement its address; for an instruction of two words 1
    // more, since a word's address is a multiple of 3; and for one in the
    // second slot of a word 1 less than that word's.
    pub places: Vec[Word],
    pub labels: Vec[Word],              // as they were bound
    pub sections: OrdMap[Word, Place],  // by name, but for the current one
    pub size: DWord,                    // of all that is emitted
    pub slotted: Vec[bool],             // those that may go in a slot unasked
    open: bool,                         // the statement before can share its word
    section: Word,
    at: Place,
    pointers: Pointers,
    pending: Vec[Word],                 // statements whose labels wait
}

pub fn bad(i: Word, sink message: String) -> Bad { Bad { stmt: i, message: message } }

// a, if a word holds it: past that there is no memory.
pub fn address(a: DWord) -> Result[DWord, String] {
    if a > MOST || a < -MOST { Err(format("address {} is out of range", a)) } else { Ok(a) }
}

// The first multiple of n from a on.
fn up(a: DWord, n: DWord) -> DWord {
    let r = a % n;
    if r > 0 { a - r + n } else { a - r }
}

// How a mnemonic divides: what is before its last dot, and after it
// where that is a suffix.
pub fn split(ops: Operands, name: Word) -> (Mnemonic, Word) {
    let known = ops.known.mnemonic(name);
    let t = ops.source.names.text(name);
    match known {
        Mnemonic::Unknown => {
            let dot = operands::last(t, '.');
            if dot <= 0 { return (known, t.len()); }
            match ops.known.mnemonic(ops.source.names.find(t[..dot])) {
                Mnemonic::Slot(_) => (known, t.len()),      // these take none
                m => (m, dot),
            }
        }
        _ => (known, t.len()),
    }
}

// The operands, if there are n.
pub fn expect(ops: Operands, i: Word, args: [Operand], n: Word) -> Result[(), String] {
    if args.len() == n { return Ok(()); }
    Err(format("{} takes {} operand(s)", ops.source.names.text(ops.source.stmts[i].mnemonic), n))
}

// The count of a .zero or .words.
pub fn count(ops: Operands, i: Word, args: [Operand]) -> Result[Word, String] {
    expect(ops, i, args, 1)?;
    let n = ops.value(i, args[0], None)?;
    let mnemonic = ops.source.stmts[i].mnemonic;
    if mnemonic == WORDS && n < 0 { return Err(String::of(".words needs a count of 0 or more")); }
    if n > MOST || n < -MOST {
        return Err(format("{} {} is more than the address space holds", ops.source.names.text(mnemonic), n));
    }
    Ok(n as Word)
}

// The text between the quotes of an operand, with its escapes applied:
// each character's number.
pub fn quoted(ops: Operands, i: Word, o: Operand) -> Result[Vec[DWord], String] {
    let t = ops.text(i, o);
    let end = t.len() - 1;
    if end < 1 || t[0] != '"' || t[end] != '"' || text::inside(t[..], end) {
        return Err(String::of("expected a double-quoted string"));
    }
    let mut out: Vec[DWord] = Vec::new();
    let mut at = 1;
    while at < end {
        let c = t[at];
        if c < 0 {
            out.push((-1 - c as DWord) * 9842 + t[at + 1] as DWord + 9842);
            at += 2;
        } else if c == '\\' && at + 1 < end {
            let Some(e) = token::escape(t[at + 1]) else {
                let next = at + (if t[at + 1] < 0 { 3 } else { 2 });
                return Err(token::unknown_escape(t[at + 1..next]));
            };
            out.push(e as DWord);
            at += 2;
        } else {
            out.push(c as DWord);
            at += 1;
        }
    }
    Ok(out)
}

// An .assert that fails: with what it says, or because it is not
// written as one; or because its condition has no value yet.
pub enum Failed { Check(String), Value(String) }

pub fn check(ops: Operands, i: Word, args: [Operand]) -> Result[(), Failed] {
    if args.len() != 2 {
        return Err(Failed::Check(String::of(".assert takes a condition and a \"message\"")));
    }
    let said = quoted(ops, i, args[1]).map_err(fn(m) Failed::Check(m))?;
    match ops.evaluate(args[0], None, true) {
        Ok(0) => {
            let mut message = String::new();
            for c in said[..] { message.push(c as Word); }
            Err(Failed::Check(message))
        }
        Ok(_) => Ok(()),
        Err(w) => Err(Failed::Value(ops.message(i, args[0], w))),
    }
}

impl Layout {
    pub fn new(sink mut source: Source) -> Layout {
        let known = Known::new(inout source.names);
        let n = source.stmts.len();
        let mut places: Vec[Word] = Vec::new();
        places.try_reserve(n);
        let ops = Operands { source: source, known: known, symbols: Symbols::new() };
        let slotted = slots::compressible(ops);
        Layout {
            ops: ops, slotted: slotted, open: false,
            places: places, labels: Vec::new(), sections: OrdMap::new(), size: 0,
            section: names::TEXT, at: START, pointers: Pointers::new(),
            pending: Vec::new(),
        }
    }

    // The word a statement shares is that of the one before it.
    pub fn second(self, i: Word) -> bool {
        i < self.places.len() && self.ops.source.stmts[i].mnemonic >= names::DIRECTIVES && builtin::remr(self.places[i], 3) == -1
    }

    // Whether an instruction fits a slot is known only once all have
    // their place, and without one that does not, those after it move. So
    // this repeats until each fits. Fewer may go in one each time.
    // ponytail: a chain of branches, each at the end of its reach over the
    // next, takes a round for every few of them, in the Rust one too, and
    // where things go depends on these rounds. Compiled code takes about 5.
    pub fn run(inout self) -> Result[(), Bad] {
        self.round()?;
        while slots::refuse(inout self) {
            self.ops.symbols.clear();
            self.places.truncate(0);
            self.labels.truncate(0);
            self.sections = OrdMap::new();
            self.pointers = Pointers::new();
            self.size = 0;
            self.section = names::TEXT;
            self.at = START;
            self.open = false;
            self.round()?;
        }
        Ok(())
    }

    fn round(inout self) -> Result[(), Bad] {
        let mut args: Vec[Operand] = Vec::new();
        for i in 0..self.ops.source.stmts.len() {
            let s = self.ops.source.stmts[i];
            if self.ops.source.end(i) > s.first && source::kind(self.ops.source.items[s.first]) == LABEL {
                self.pending.push(i);
            }
            // Where a statement that is not emitted would go, nobody asks.
            self.places.push(0);
            if s.mnemonic == names::NONE { continue; }
            if let Err(e) = self.lay(i, s.mnemonic, inout args) {
                // A check before it that already fails is the likelier
                // cause, such as a file assembled without the symbols it
                // asserts it needs.
                return Err(self.failed_check(i, inout args).unwrap_or(e));
            }
        }
        self.bind(self.at.loc)?;
        self.sections.insert(self.section, self.at);
        Ok(())
    }

    // The first check before statement `end` that fails with what is
    // known so far.
    fn failed_check(self, end: Word, inout args: Vec[Operand]) -> Option[Bad] {
        for i in 0..end {
            if self.ops.source.stmts[i].mnemonic != ASSERT { continue; }
            self.ops.list(i, inout args);
            if let Err(Failed::Check(m)) = check(self.ops, i, args[..]) { return Some(bad(i, m)); }
        }
        None
    }

    fn lay(inout self, i: Word, mnemonic: Word, inout args: Vec[Operand]) -> Result[(), Bad] {
        let open = self.open;
        self.open = false;
        if mnemonic >= names::DIRECTIVES {
            let (m, dot) = split(self.ops, mnemonic);
            let long = match m {
                Mnemonic::Pseudo(p) if p == isa::LI || p == isa::LA => {
                    self.ops.list(i, inout args);
                    if self.pointers.get(self.section).is_some() && dot == self.ops.source.names.text(mnemonic).len()
                        && pointer::applies(self.ops, i, m, args[..])
                    {
                        false
                    } else {
                        match pseudo::long(self.ops, p, args[..]) {
                            Ok(long) => long,
                            Err(w) => return Err(bad(i, self.ops.message(i, args[1], w))),
                        }
                    }
                }
                _ => false,
            };
            let share = match m {
                Mnemonic::Slot(_) => true,
                _ => self.slotted[i] && !long,
            };
            // A label starts a new word: nothing branches to a second slot.
            if share && open && self.pending.len() == 0 {
                self.places[i] = self.places[i - 1] - 1;
                return Ok(());
            }
            self.open = share;
            return self.lay_words(i, if long { 2 } else { 1 }, long);
        }
        self.ops.list(i, inout args);
        match mnemonic {
            STRING | ASCII | TRYTE | ZERO => {
                let n = self.trytes(i, mnemonic, args[..]).map_err(fn(m) bad(i, m))?;
                let at = self.at.loc;
                let end = address(at + n as DWord).map_err(fn(m) bad(i, m))?;
                self.places[i] = at as Word;
                self.size += n.max(0) as DWord;
                self.bind(at)?;
                self.at.loc = end;
                Ok(())
            }
            WORD | FLOAT => self.lay_words(i, args.len(), false),
            WORDS => {
                let n = count(self.ops, i, args[..]).map_err(fn(m) bad(i, m))?;
                self.lay_words(i, n, false)
            }
            SECTION => self.lay_section(i, args[..]),
            _ => self.directive(i, mnemonic, args[..]).map_err(fn(m) bad(i, m)),
        }
    }

    fn lay_words(inout self, i: Word, n: Word, long: bool) -> Result[(), Bad] {
        let at = up(self.at.loc + 1, 3);
        let size = 3 * n as DWord;
        let end = address(at + size - 1).map_err(fn(m) bad(i, m))?;
        self.places[i] = at as Word + (if long { 1 } else { 0 });
        self.size += size;
        self.bind(at)?;
        self.at.loc = end;
        Ok(())
    }

    fn trytes(self, i: Word, mnemonic: Word, args: [Operand]) -> Result[Word, String] {
        if mnemonic == TRYTE { return Ok(args.len()); }
        if mnemonic == ZERO { return count(self.ops, i, args); }
        expect(self.ops, i, args, 1)?;
        Ok(quoted(self.ops, i, args[0])?.len() + (if mnemonic == STRING { 1 } else { 0 }))
    }

    // Those that emit nothing.
    fn directive(inout self, i: Word, mnemonic: Word, args: [Operand]) -> Result[(), String] {
        match mnemonic {
            EQU | SET => {
                expect(self.ops, i, args, 2)?;
                let v = self.ops.value(i, args[1], None)?;
                let name = self.named(i, args[0]);
                self.define(name, v)?;
            }
            GLOBAL => {
                if args.len() == 0 { return Err(String::of(".global takes one or more names")); }
            }
            PART => expect(self.ops, i, args, 0)?,
            ORG => {
                expect(self.ops, i, args, 1)?;
                let a = self.ops.value(i, args[0], None)?;
                if a % 3 != 0 {
                    return Err(String::of(".org needs a word-aligned address (a multiple of 3)"));
                }
                self.at.loc = address(a)? - 1;
            }
            ALIGN => {
                expect(self.ops, i, args, 1)?;
                let power = self.ops.value(i, args[0], None)?;
                if power < 0 || power > 27 {
                    return Err(format(".align takes a power of 3 from 0 to 27, not {}", power));
                }
                self.at.loc = address(up(self.at.loc + 1, 1 << power as Word))? - 1;
            }
            BALIGN => {
                expect(self.ops, i, args, 1)?;
                let n = self.ops.value(i, args[0], None)?;
                if n < 1 { return Err(format(".balign takes a positive number, not {}", n)); }
                self.at.loc = address(up(self.at.loc, n))?;
            }
            COMPRESS | NOCOMPRESS => expect(self.ops, i, args, 0)?,
            GP | NOGP => self.pointers.set(self.section, i, args),
            // .assert is checked once every symbol is known, and an
            // .include has become what it includes.
            _ => {}
        }
        Ok(())
    }

    // The number of the name an operand is, whatever its text.
    fn named(inout self, i: Word, o: Operand) -> Word {
        if let Some(name) = self.ops.name(o) { return name; }
        let t = self.ops.text(i, o);
        self.ops.source.names.id(t[..])
    }

    fn define(inout self, name: Word, v: DWord) -> Result[(), String] {
        if self.ops.symbols.get(name).is_some() {
            return Err(format("symbol {} defined twice", repr(self.ops.source.names.text(name))));
        }
        self.ops.symbols.set(name, v);
        Ok(())
    }

    // The labels that wait are at `a`.
    fn bind(inout self, a: DWord) -> Result[(), Bad] {
        for k in 0..self.pending.len() {
            let i = self.pending[k];
            let end = self.ops.source.end(i);
            let mut at = self.ops.source.stmts[i].first;
            while at < end && source::kind(self.ops.source.items[at]) == LABEL {
                let name = source::number(self.ops.source.items[at]);
                self.define(name, a).map_err(fn(m) bad(i, m))?;
                self.labels.push(name);
                at += 1;
            }
        }
        self.pending.truncate(0);
        Ok(())
    }

    // A section is placed once, where it is first used, and goes on from
    // where it was left after that.
    fn lay_section(inout self, i: Word, args: [Operand]) -> Result[(), Bad] {
        let n = args.len();
        if n < 1 || n > 3 { return Err(bad(i, String::of(".section takes NAME, or NAME, LOAD[, RUN]"))); }
        let name = self.named(i, args[0]);
        if name == self.section && n == 1 { return Ok(()); }
        let old = self.sections.find(name);
        let known = name == self.section || old.is_some();
        let next = if n > 1 {
            if known {
                let t = self.ops.source.names.text(name);
                return Err(bad(i, format("section {} is already placed", repr(t))));
            }
            self.place(i, args).map_err(fn(m) bad(i, m))?
        } else if let Some(k) = old {
            self.sections.values()[k]
        } else {
            let t = self.ops.source.names.text(name);
            return Err(bad(i, format("section {} needs an address the first time: .section {}, ADDR", repr(t), t)));
        };
        // Labels before the switch name the end of the section left.
        self.bind(self.at.loc)?;
        self.sections.insert(self.section, self.at);
        self.section = name;
        self.at = next;
        Ok(())
    }

    fn place(self, i: Word, args: [Operand]) -> Result[Place, String] {
        let load = self.ops.value(i, args[1], None)?;
        let run = if args.len() == 3 { self.ops.value(i, args[2], None)? } else { load };
        if run % 3 != 0 {
            return Err(String::of("a section starts at a word-aligned address (a multiple of 3)"));
        }
        if load % 3 != 0 {
            return Err(String::of("a section's load and run addresses must differ by a multiple of 3"));
        }
        address(load)?;
        Ok(Place { loc: address(run)? - 1, shift: load - run })
    }
}
