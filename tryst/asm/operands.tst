// Operands to instruction fields, and the encoding of one instruction
// (operands.rs). An error is a message about the statement.

use expr;
use expr::Symbols;
use expr::Wrong;
use fault::repr;
use isa;
use isa::Encoding;
use isa::Field;
use isa::Known;
use isa::Op;
use source;
use source::ARG;
use source::LABEL;
use source::NAME;
use source::OP;
use source::Source;
use source::TEXT;
use source::UNREAD;
use source::WIDE;
use text;
use token;
use token::Token;

const FENCE_ALL: Word = 40;

// An operand by its items: its ARG or TEXT, and where its tokens end.
#[derive(Copy, Clone)]
pub struct Operand { pub arg: Word, pub end: Word }

// What stands for an operand of a machine instruction: one as written,
// or what a pseudo-instruction puts there.
#[derive(Copy, Clone)]
pub enum Arg {
    Given(Operand),
    Reg(Word),
    Value(DWord),
    Memory(DWord, Word),
    From(Operand, Word),        // (it)(sp) or (it)(gp), or 0(it) for r0
}

pub struct Operands { pub source: Source, pub known: Known, pub symbols: Symbols }

fn trim(t: [Tryte]) -> [Tryte] from t {
    let start = text::skip(t, 0);
    t[start..text::trim_end(t, start)]
}

// The last `c` in `t`, or -1.
pub fn last(t: [Tryte], c: Tryte) -> Word {
    let mut i = t.len() - 1;
    while i >= 0 && (t[i] != c || text::inside(t, i)) { i -= 1; }
    i
}

impl Operands {
    // The operands of statement `i`, in place of what `out` had.
    pub fn list(self, i: Word, inout out: Vec[Operand]) {
        out.truncate(0);
        let t = self.source.items[..];
        let end = self.source.end(i);
        let mut at = self.source.stmts[i].first;
        while at < end && source::kind(t[at]) == LABEL { at += 1; }
        while at < end {
            let arg = at;
            at += 2;
            while at < end && source::kind(t[at]) != ARG && source::kind(t[at]) != TEXT {
                at += if source::kind(t[at]) == WIDE { 3 } else { 1 };
            }
            out.push(Operand { arg: arg, end: at });
        }
    }

    // As an error quotes it.
    pub fn text(self, i: Word, o: Operand) -> String {
        self.source.operand(i, o.arg, source::number(self.source.items[o.arg]))
    }

    // Its name, if that is all it is.
    pub fn name(self, o: Operand) -> Option[Word] {
        let t = self.source.items[o.arg + 2..o.end];
        if t.len() == 1 && source::kind(t[0]) == NAME { Some(source::number(t[0])) } else { None }
    }

    pub fn evaluate(self, o: Operand, here: Option[DWord], check: bool) -> Result[DWord, Wrong] {
        self.nested(o, here, check, 0)
    }

    // As part of an expression that puts it `depth` deep.
    pub fn nested(self, o: Operand, here: Option[DWord], check: bool, depth: Word) -> Result[DWord, Wrong] {
        let t = self.source.items[..];
        // Text is a quote, which begins no token.
        if source::kind(t[o.arg]) == TEXT { return Err(Wrong::Unread(source::number(t[o.arg]))); }
        expr::value(t[o.arg + 2..o.end], self.symbols, here, check, depth)
    }

    pub fn message(self, i: Word, o: Operand, w: Wrong) -> String {
        let t = self.text(i, o);
        let rest = match w {
            Wrong::Unread(place) => t.len() - self.source.operand(i, o.arg, place).len(),
            _ => 0,
        };
        expr::message(w, t[..], rest, self.source.names)
    }

    pub fn value(self, i: Word, o: Operand, here: Option[DWord]) -> Result[DWord, String] {
        match self.evaluate(o, here, false) {
            Ok(v) => Ok(v),
            Err(w) => Err(self.message(i, o, w)),
        }
    }

    // The value of text that is part of an operand.
    fn value_of(self, t: [Tryte], here: DWord) -> Result[DWord, String] {
        let mut items: Vec[Word] = Vec::new();
        let mut at = 0;
        while at < t.len() {
            let (tok, end) = token::next(t, text::skip(t, at));
            match tok {
                Token::Number(v) => source::push_value(inout items, v),
                // Reading the operand met every name there is.
                Token::Name | Token::Local => {
                    let name = self.source.names.find(t[text::skip(t, at)..end]);
                    items.push(source::item(NAME, name));
                }
                Token::Op(c) => items.push(source::item(OP, c as Word)),
                Token::Cmp(c) => items.push(source::item(source::CMP, c)),
                Token::Bad => { items.push(source::item(UNREAD, at)); break; }
            }
            at = end;
        }
        match expr::value(items[..], self.symbols, Some(here), false, 0) {
            Ok(v) => Ok(v),
            Err(w) => Err(expr::message(w, t, at, self.source.names)),
        }
    }

    // What a name in any case stands for in one of the known tables.
    fn known(self, table: Vec[Word], name: Word) -> Option[Word] {
        let v = isa::get(table, name);
        if v.is_some() || !text::has_upper(self.source.names.text(name)) { return v; }
        isa::get(table, self.source.names.find(text::lower(self.source.names.text(name))[..]))
    }

    pub fn register(self, i: Word, o: Operand) -> Result[Word, String] {
        if let Some(name) = self.name(o) {
            if let Some(r) = self.known(self.known.registers, name) { return Ok(r); }
        }
        let t = self.text(i, o);
        self.register_of(t[..])
    }

    // r-1 is three tokens, and r - 1 is no register: only the text says.
    fn register_in(self, t: [Tryte]) -> Option[Word] {
        isa::get(self.known.registers, self.source.names.find(text::lower(trim(t))[..]))
    }

    fn register_of(self, t: [Tryte]) -> Result[Word, String] {
        self.register_in(t).ok_or_else(fn() format("not a register: {}", repr(t)))
    }

    // The register of an operand whose last three items are ( name ).
    fn base_item(self, o: Operand) -> Option[Word] {
        let t = self.source.items[o.arg + 2..o.end];
        let n = t.len();
        // Nearly every one ends in ( name ), and those three are items if
        // no WIDE before them has its words there.
        if n >= 3 && t[n - 1] == source::item(OP, ')' as Word) && t[n - 3] == source::item(OP, '(' as Word)
            && source::kind(t[n - 2]) == NAME
            && (n < 4 || source::kind(t[n - 4]) != WIDE) && (n < 5 || source::kind(t[n - 5]) != WIDE)
        {
            return self.known(self.known.registers, source::number(t[n - 2]));
        }
        None
    }

    // The register that imm(reg) or (reg) names, if `o` is that.
    pub fn base(self, i: Word, o: Operand) -> Option[Word] {
        if self.name(o).is_some() { return None; }
        let r = self.base_item(o);
        if r.is_some() { return r; }
        let t = self.text(i, o);
        let open = last(t[..], '(');
        if open < 0 || last(t[..], ')') != t.len() - 1 { return None; }
        self.register_in(t[open + 1..t.len() - 1])
    }

    // imm(reg) or (reg).
    fn memory(self, i: Word, o: Operand, here: DWord) -> Result[(DWord, Word), String] {
        if let Some(r) = self.base_item(o) {
            let t = self.source.items[o.arg + 2..o.end - 3];
            if t.len() == 0 { return Ok((0, r)); }
            if let Ok(v) = expr::value(t, self.symbols, Some(here), false, 0) { return Ok((v, r)); }
        }
        let t = self.text(i, o);
        self.memory_of(t[..], here)
    }

    fn memory_of(self, t: [Tryte], here: DWord) -> Result[(DWord, Word), String] {
        let open = last(t, '(');
        if open < 0 || last(t, ')') != t.len() - 1 {
            return Err(format("expected imm(reg), got {}", repr(t)));
        }
        let imm = trim(t[..open]);
        let v: DWord = if imm.len() == 0 { 0 } else { self.value_of(imm, here)? };
        Ok((v, self.register_of(t[open + 1..t.len() - 1])?))
    }

    // A branch target as a count of words from pc.
    fn offset(self, i: Word, o: Operand, pc: DWord) -> Result[DWord, String] {
        let target = self.value(i, o, Some(pc))?;
        let Some(d) = target.checked_sub(pc) else { return Err(self.message(i, o, Wrong::Large)); };
        if d % 3 != 0 { return Err(format("branch target {} is not word aligned", target)); }
        Ok(d / 3)
    }

    // A name from a table, or any value.
    fn named(self, table: Vec[Word], i: Word, o: Operand, pc: DWord) -> Result[DWord, String] {
        if let Some(name) = self.name(o) {
            if let Some(v) = self.known(table, name) { return Ok(v as DWord); }
        }
        self.value(i, o, Some(pc))
    }

    fn fence_set(self, i: Word, o: Operand) -> Result[Word, String] {
        let t = self.text(i, o);
        let mut v = 0;
        let mut bad = t.is_empty();
        for c in text::lower(t[..])[..] {
            let bit = match c { 'r' => 1, 'w' => 3, 'i' => 9, 'o' => 27, _ => 0 };
            if bit == 0 { bad = true; } else if v / bit % 3 == 0 { v += bit; }
        }
        if bad { return Err(format("fence set {}: use letters r, w, i, o", repr(t[..]))); }
        Ok(v)
    }

    // One machine instruction of statement `i`, with a branch's condition
    // if it has one.
    pub fn encode(self, i: Word, op: Op, suffix: [Tryte], args: [Arg], cond: Word, pc: DWord) -> Result[Word, String] {
        let mut e = Encoding::new(op);
        let name = self.source.names.text(op.name);
        if cond != 0 { e.set(Field::Cond, cond as DWord); }
        // wrs takes a deadline of one word or two.
        let wrs = op.opcode == isa::WRS;
        let takes = op.count();
        if op.has('F') {
            let sets = match args.len() {
                0 => FENCE_ALL + 81 * FENCE_ALL,
                2 => self.fence_set(i, given(args[0]))? + 81 * self.fence_set(i, given(args[1]))?,
                _ => return Err(String::of("fence takes no operands, or pred, succ")),
            };
            e.set(Field::Imm, sets as DWord);
        } else if args.len() != takes && !(wrs && args.len() == 1) {
            let count = if wrs { String::of("1 or 2") } else { format("{}", takes) };
            return Err(format("{} takes {} operand(s), got {}", name, count, args.len()));
        } else {
            let mut pos: DWord = 0;
            for k in 0..args.len() {
                let a = args[k];
                match op.syntax[k] {
                    'd' => e.set(Field::Rd, self.reg(i, a)?),
                    's' => e.set(Field::Rs1, self.reg(i, a)?),
                    't' => e.set(Field::Rs2, self.reg(i, a)?),
                    'u' => e.set(Field::Rs3, self.reg(i, a)?),
                    'i' => e.set(Field::Imm, match a {
                        Arg::Value(v) => v,
                        _ => self.value(i, given(a), Some(pc))?,
                    }),
                    'm' => {
                        let (imm, r) = match a {
                            Arg::Memory(imm, r) => (imm, r),
                            Arg::From(o, r) => {
                                let t = self.text(i, o);
                                let t = if r == 0 { format("0({})", t) } else { format("({})({})", t, isa::register_name(r)) };
                                self.memory_of(t[..], pc)?
                            }
                            _ => self.memory(i, given(a), pc)?,
                        };
                        e.set(Field::Imm, imm);
                        e.set(Field::Rs1, r as DWord);
                    }
                    'a' => {
                        let (imm, r) = self.memory(i, given(a), pc)?;
                        if imm != 0 {
                            if op.atomic() { return Err(String::of("atomics take no offset: write (reg)")); }
                            return Err(format("{} takes no offset: write (reg)", name));
                        }
                        e.set(Field::Rs1, r as DWord);
                    }
                    'L' => {
                        let field = if op.format == 'B' { Field::Off } else { Field::Imm };
                        e.set(field, self.offset(i, given(a), pc)?);
                    }
                    'N' => e.set(Field::OffN, self.offset(i, given(a), pc)?),
                    'P' => e.set(Field::OffP, self.offset(i, given(a), pc)?),
                    'x' => e.set(Field::Fn, match a {
                        Arg::Value(v) => v,
                        _ => self.named(self.known.tables, i, given(a), pc)?,
                    }),
                    'c' => e.set(Field::Imm, self.named(self.known.csrs, i, given(a), pc)?),
                    'p' => pos = self.value(i, given(a), Some(pc))?,
                    _ => {
                        let len = self.value(i, given(a), Some(pc))?;
                        if pos < 0 || len < 1 || pos > 27 || len > 27 || pos + len > 27 {
                            return Err(format("trit field {}+{} is outside the word", pos, len));
                        }
                        e.set(Field::Imm, pos + 81 * len);
                    }
                }
            }
        }
        if suffix.len() > 0 && !apply_suffix(op, suffix, inout e) {
            return Err(format("{} takes no suffix .{}", name, suffix));
        }
        e.finish(self.source.names)
    }

    fn reg(self, i: Word, a: Arg) -> Result[DWord, String] {
        match a {
            Arg::Reg(r) => Ok(r as DWord),
            _ => Ok(self.register(i, given(a))? as DWord),
        }
    }
}

fn given(a: Arg) -> Operand {
    match a {
        Arg::Given(o) => o,
        _ => panic("an operand of its own kind"),
    }
}

// The operands of an instruction as written.
pub fn all(args: [Operand]) -> Vec[Arg] {
    let mut list: Vec[Arg] = Vec::new();
    for o in args { list.push(Arg::Given(o)); }
    list
}

// Sets what the suffix says, if `op` takes it.
fn apply_suffix(op: Op, suffix: [Tryte], inout e: Encoding) -> bool {
    // Sets `field` to the value that belongs to the word of `list`.
    let mut one = fn(field: Field, list: [Tryte], values: [Word]) {
        let mut at = 0;
        for v in values {
            if text::word(list, inout at).same(suffix) {
                e.set(field, v as DWord);
                return true;
            }
        }
        false
    };
    if op.rounds() { return one(Field::Fn, "rup rdn rtz dyn", [1, -1, 3, -3][..]); }
    if op.atomic() { return one(Field::Rs3, "aq rl aqrl", [1, 3, 4][..]); }
    if op.format == 'T' { return one(Field::Hint, "n z p", [-1, 0, 1][..]); }
    op.format == 'B' && one(Field::Hint, "likely unlikely", [1, -1][..])
}
