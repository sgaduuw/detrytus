// The instruction set as data (isa.rs in rust/core): instructions,
// registers, CSRs and tables by name, and an instruction's fields. The
// test compares each table here with the Rust one.

use names::Names;
use text;

#[derive(Copy, Clone)]
pub struct Op {
    pub name: Word,
    pub opcode: Word,
    pub format: Tryte,          // R, I, S, B, T, U or J
    pub syntax: [Tryte; 4],     // a letter for each operand, then 0
}

impl Op {
    pub fn count(self) -> Word { self.syntax[..].count(fn(c) c != 0) }

    pub fn has(self, letter: Tryte) -> bool { self.syntax[..].any(fn(c) c == letter) }

    pub fn atomic(self) -> bool { self.opcode >= -27 && self.opcode <= -20 }

    // The block operations, whose three registers move as they work.
    fn block(self) -> bool { self.opcode <= -45 }

    // Those that take a rounding mode.
    pub fn rounds(self) -> bool {
        self.opcode >= 40 && self.opcode <= 45 || self.opcode == 50 || self.opcode == 51
    }
}

const LWM: Word = -43;
const SWM: Word = -44;
const TFILL: Word = -46;
pub const WRS: Word = -28;

// Pseudo-instructions, in the order `Known::new` lists them.
pub const NOP: Word = 0;
pub const MV: Word = 1;
pub const NEG: Word = 2;
pub const NOT: Word = 3;
pub const SGN: Word = 4;
pub const J: Word = 5;
pub const CALL: Word = 6;
pub const RET: Word = 7;
pub const CSRR: Word = 8;
pub const CSRW: Word = 9;
pub const TABS: Word = 10;
pub const LI: Word = 11;
pub const LA: Word = 12;
pub const TMAP: Word = 13;
pub const LOGIC: Word = 14;         // to 19: tmin and the other tables of two
pub const BRANCH_ZERO: Word = 20;   // to 25: beqz and so on
pub const BRANCH: Word = 26;        // to 31: beq and so on

// What a c. mnemonic stands for (slots.tst): an instruction and, for each
// of its operands, a letter, then 0.
#[derive(Copy, Clone)]
pub struct Form { pub opcode: Word, pub takes: Word, pub args: [Tryte; 4], pub cond: Word }

#[derive(Copy, Clone)]
pub enum Mnemonic { Real(Op), Pseudo(Word), Slot(Form), Unknown }

// What each name means, by its number, or NONE. One table for each use:
// lt is an instruction and a condition, tmin a table and an instruction.
pub struct Known {
    pub ops: Vec[Op],
    forms: Vec[Form],
    // An index in `ops`; below 0 a pseudo's, -1 - it; or from SLOT down
    // one in `forms`.
    mnemonics: Vec[Word],
    pub registers: Vec[Word],
    pub csrs: Vec[Word],
    pub tables: Vec[Word],
}

const NONE: Word = -9841;
const SLOT: Word = -100;

pub fn get(t: Vec[Word], name: Word) -> Option[Word] {
    if name >= 0 && name < t.len() && t[name] != NONE { Some(t[name]) } else { None }
}

fn set(inout t: Vec[Word], name: Word, v: Word) {
    while t.len() <= name { t.push(NONE); }
    t[name] = v;
}

// `t`, or none for -, with 0 after it.
fn letters(t: [Tryte]) -> [Tryte; 4] {
    let mut out: [Tryte; 4] = [0; 4];
    for i in t.indices() { if t[i] != '-' { out[i] = t[i]; } }
    out
}

// What the disassembler calls a register.
pub fn register_name(r: Word) -> String {
    match r {
        0 => String::of("zero"),
        -10 => String::of("gp"),
        -11 => String::of("tp"),
        -12 => String::of("ra"),
        -13 => String::of("sp"),
        _ if r > 6 => format("t{}", r - 7),
        _ if r > 0 => format("a{}", r - 1),
        _ => format("s{}", -1 - r),
    }
}

// The names of `list` stand for `first` and up.
fn count(inout names: Names, inout t: Vec[Word], list: [Tryte], first: Word, step: Word) {
    let mut at = 0;
    let mut v = first;
    while at < list.len() {
        let name = names.id(text::word(list, inout at));
        set(inout t, name, v);
        v += step;
    }
}

// Those of `prefix` and a number from `first` to `last` stand for `v` and up.
fn numbered(inout names: Names, inout t: Vec[Word], prefix: [Tryte], first: Word, last: Word, v: Word, step: Word) {
    for i in first..last + 1 {
        let name = names.id(format("{}{}", prefix, i)[..]);
        set(inout t, name, v + (i - first) * step);
    }
}

// A CSR's number, by the lowest ring that may use it, and 1 if it may be
// written.
fn csr(ring: Word, access: Word, index: Word) -> Word { 6561 * ring + 2187 * access + index }

impl Known {
    pub fn new(inout names: Names) -> Known {
        let mut k = Known {
            ops: Vec::new(), forms: Vec::new(), mnemonics: Vec::new(), registers: Vec::new(), csrs: Vec::new(),
            tables: Vec::new(),
        };
        count(inout names, inout k.mnemonics, "nop mv neg not sgn j call ret csrr csrw tabs li la tmap", -1, -1);
        count(inout names, inout k.mnemonics, "tmin tmax tmul tsum tcons tany", -1 - LOGIC, -1);
        count(inout names, inout k.mnemonics, "beqz bnez bltz bgtz blez bgez", -1 - BRANCH_ZERO, -1);
        count(inout names, inout k.mnemonics, "beq bne bgt blt bge ble", -1 - BRANCH, -1);
        // By the sections of isa.md 7. A letter for each operand: d rd,
        // s rs1, t rs2, u rs3, i immediate, m imm(rs1), a (rs1),
        // L target, N and P those of br3, x table, c CSR, p and l a trit
        // field, F fence sets; - is none.
        k.add(inout names, "add 1 R dst sub 2 R dst mul 3 R dst mulh 4 R dst div 5 R dst rem 6 R dst");
        k.add(inout names, "divr 7 R dst remr 8 R dst");
        k.add(inout names, "cmp 9 R dst min 10 R dst max 11 R dst abs 12 R ds sel 13 R dstu");
        k.add(inout names, "sh 14 R dst rot 15 R dst shi 30 I dsi roti 31 I dsi tex 32 I dspl tins 33 I dspl");
        k.add(inout names, "lzt 16 R ds tzt 17 R ds nzt 18 R ds");
        k.add(inout names, "tlut 19 R dstx");
        k.add(inout names, "band 20 R dst bor 21 R dst bxor 22 R dst bsh 23 R dst");
        k.add(inout names, "addi 34 I dsi cmpi 35 I dsi lui 36 U di auipc 37 U di");
        k.add(inout names, "lt -1 I dm lw -2 I dm st -3 S tm sw -4 S tm bld -5 I dm blds -6 I dm bst -7 S tm");
        k.add(inout names, "bldn -16 I dm bldnh -17 I dm bstn -18 S tm bstnh -19 S tm lwm -43 R dta swm -44 R dta");
        k.add(inout names, "lr -20 R da sc -21 R dta amoswap -22 R dta amoadd -23 R dta amomin -24 R dta");
        k.add(inout names, "amomax -25 R dta amotlut -26 R dtax cas -27 R dta wrs -28 S st");
        k.add(inout names, "jal -10 J dL jalr -11 I dm b -12 B stL br3 -13 T sNP");
        k.add(inout names, "fadd 40 R dst fsub 41 R dst fmul 42 R dst fdiv 43 R dst fsqrt 44 R ds fma 45 R dstu");
        k.add(inout names, "fmin 46 R dst fmax 47 R dst fcmp 48 R dst fclass 49 R ds fcvt.f.i 50 R ds");
        k.add(inout names, "fcvt.i.f 51 R ds feq 52 R dst flt 53 R dst fle 54 R dst");
        k.add(inout names, "sys -30 I - tret -31 I - csrrw -32 I dcs csrrtmax -33 I dcs csrrtmin -34 I dcs");
        k.add(inout names, "fence -35 I F fence.i -36 I - fence.vm -37 R st wfi -38 I - brk -39 I -");
        k.add(inout names, "cclean -40 R s cflush -41 R s cinval -42 R s");
        k.add(inout names, "tmove -45 R dst tfill -46 R dst bsum -49 R dst wsum -50 R dst");

        // Operands it takes, and what the full one has for its own: a to c
        // those, z r g the registers zero ra gp, S and G b(sp) and b(gp),
        // J 0(a), < > the tables tmin tmax. Last a branch's condition.
        k.add_forms(inout names, "c.nop 0 34 zz0 0 c.mv 2 34 ab0 0 c.sys 0 -30 - 0 c.tret 0 -31 - 0");
        k.add_forms(inout names, "c.add 2 1 aab 0 c.sub 2 2 aab 0 c.cmp 2 9 aab 0 c.mul 2 3 aab 0");
        k.add_forms(inout names, "c.min 2 10 aab 0 c.max 2 11 aab 0 c.tmin 2 19 aab< 0 c.tmax 2 19 aab> 0");
        k.add_forms(inout names, "c.lw 2 -2 ab 0 c.sw 2 -4 ab 0 c.lt 2 -1 ab 0 c.st 2 -3 ab 0");
        k.add_forms(inout names, "c.jr 1 -11 zJ 0 c.jalr 1 -11 rJ 0 c.j 1 -10 za 0 c.jal 1 -10 ra 0");
        k.add_forms(inout names, "c.addi 2 34 aab 0 c.li 2 34 azb 0 c.lip 2 34 azb 0 c.shi 2 30 aab 0");
        k.add_forms(inout names, "c.cmpi 2 35 aab 0 c.lwsp 2 -2 aS 0 c.swsp 2 -4 aS 0 c.lagp 2 34 agb 0");
        k.add_forms(inout names, "c.lwgp 2 -2 aG 0 c.swgp 2 -4 aG 0 c.beqz 2 -12 azb 0 c.bnez 2 -12 azb 3");
        k.add_forms(inout names, "c.beq 3 -12 abc 0 c.bne 3 -12 abc 3 c.blt 3 -12 abc -1 c.ble 3 -12 abc -2");

        numbered(inout names, inout k.registers, "r", -13, 13, -13, 1);
        numbered(inout names, inout k.registers, "a", 0, 5, 1, 1);
        numbered(inout names, inout k.registers, "t", 0, 6, 7, 1);
        numbered(inout names, inout k.registers, "s", 0, 8, -1, -1);
        count(inout names, inout k.registers, "zero fp", 0, -1);
        count(inout names, inout k.registers, "gp tp ra sp", -10, -1);

        count(inout names, inout k.csrs,
            "mtstatus mtvec mtpc mtcause mtval mscratch mie mip mtimecmp mtimecmph", csr(1, 1, 0), 1);
        count(inout names, inout k.csrs,
            "ststatus stvec stpc stcause stval sscratch sie sip stimecmp stimecmph", csr(0, 1, 0), 1);
        count(inout names, inout k.csrs, "edeleg ideleg", csr(1, 1, 20), 1);
        count(inout names, inout k.csrs, "hartid", csr(1, -1, 0), 1);
        count(inout names, inout k.csrs, "ptbr", csr(0, 1, 10), 1);
        count(inout names, inout k.csrs, "entropy", csr(0, -1, 0), 1);
        count(inout names, inout k.csrs, "cycle time instret cycleh timeh instreth", csr(-1, -1, 0), 1);
        count(inout names, inout k.csrs, "fcsr", csr(-1, 1, 0), 1);
        numbered(inout names, inout k.csrs, "tdaddr", 0, 8, csr(0, 1, 20), 1);
        numbered(inout names, inout k.csrs, "tdctl", 0, 8, csr(0, 1, 30), 1);

        // What tlut looks up, a trit for each two (7.5).
        count(inout names, inout k.tables, "tmin", 5792, 1);
        count(inout names, inout k.tables, "tmax", 9728, 1);
        count(inout names, inout k.tables, "tmul", 5824, 1);
        count(inout names, inout k.tables, "tsum", -4160, 1);
        count(inout names, inout k.tables, "tcons", 6560, 1);
        count(inout names, inout k.tables, "tany", 8960, 1);
        count(inout names, inout k.tables, "tabs", 9490, 1);
        k
    }

    // Instructions, each a name, an opcode, a format and its operands.
    fn add(inout self, inout names: Names, list: [Tryte]) {
        let mut at = 0;
        while at < list.len() {
            let name = names.id(text::word(list, inout at));
            let opcode = parse_word(text::word(list, inout at)).unwrap();
            let format = text::word(list, inout at)[0];
            let syntax = letters(text::word(list, inout at));
            set(inout self.mnemonics, name, self.ops.len());
            self.ops.push(Op { name: name, opcode: opcode, format: format, syntax: syntax });
        }
    }

    fn add_forms(inout self, inout names: Names, list: [Tryte]) {
        let mut at = 0;
        while at < list.len() {
            let name = names.id(text::word(list, inout at));
            let takes = parse_word(text::word(list, inout at)).unwrap();
            let opcode = parse_word(text::word(list, inout at)).unwrap();
            let args = letters(text::word(list, inout at));
            let cond = parse_word(text::word(list, inout at)).unwrap();
            set(inout self.mnemonics, name, SLOT - self.forms.len());
            self.forms.push(Form { opcode: opcode, takes: takes, args: args, cond: cond });
        }
    }

    pub fn mnemonic(self, name: Word) -> Mnemonic {
        match get(self.mnemonics, name) {
            Some(i) if i >= 0 => Mnemonic::Real(self.ops[i]),
            Some(i) if i > SLOT => Mnemonic::Pseudo(-1 - i),
            Some(i) => Mnemonic::Slot(self.forms[SLOT - i]),
            None => Mnemonic::Unknown,
        }
    }

    // The instruction with this opcode, which there is.
    pub fn op(self, opcode: Word) -> Op {
        self.ops[self.ops[..].position(fn(op) op.opcode == opcode).unwrap()]
    }
}

#[derive(Copy, Clone)]
pub enum Field { Rd, Rs1, Rs2, Rs3, Imm, Off, OffN, OffP, Fn, Cond, Hint }

// The name an error has for one whose value may not fit.
impl Show for Field {
    fn show[W: Writer](self, inout w: W) {
        w.write(match self {
            Field::Off => "off",
            Field::OffN => "offn",
            Field::OffP => "offp",
            Field::Fn => "fn",
            _ => "imm",
        });
    }
}

// Its lowest trit and its width in `format`, which has it.
fn place(field: Field, format: Tryte) -> (Word, Word) {
    match field {
        Field::Rd => (5, 3),
        Field::Rs1 => (8, 3),
        Field::Rs2 => (if format == 'S' { 5 } else { 11 }, 3),
        Field::Rs3 => (14, 3),
        Field::Imm => if format == 'U' || format == 'J' { (8, 19) } else { (11, 16) },
        Field::Off => (14, 13),
        Field::OffN => (11, 8),
        Field::OffP => (19, 8),
        Field::Fn => (17, 10),
        Field::Cond => (5, 2),
        Field::Hint => (if format == 'T' { 5 } else { 7 }, 1),
    }
}

// A field of a word in `format`, which has it.
pub fn field(field: Field, format: Tryte, word: Word) -> Word {
    let (low, width) = place(field, format);
    builtin::remr(word >> low, 1 << width)
}

// A word being encoded, and the first field whose value does not fit.
pub struct Encoding { op: Op, word: Word, misfit: Option[(Field, DWord)] }

impl Encoding {
    pub fn new(op: Op) -> Encoding { Encoding { op: op, word: op.opcode, misfit: None } }

    // Once for each field.
    pub fn set(inout self, field: Field, v: DWord) {
        let (low, width) = place(field, self.op.format);
        let most = (1 << width) / 2;
        if v >= -most as DWord && v <= most as DWord {
            self.word += (v as Word) << low;
        } else if self.misfit.is_none() {
            self.misfit = Some((field, v));
        }
    }

    // The word, or why it is none.
    pub fn finish(self, names: Names) -> Result[Word, String] {
        if let Some((field, v)) = self.misfit {
            let (_, width) = place(field, self.op.format);
            return Err(format("{} = {} does not fit {} trits (±{})", field, v, width, (1 << width) / 2));
        }
        match self.illegal() {
            Some(why) => Err(format("{}: {}", names.text(self.op.name), why)),
            None => Ok(self.word),
        }
    }

    fn get(self, f: Field) -> Word { field(f, self.op.format, self.word) }

    // What `decode` refuses. Its other rules are on fields no operand
    // sets, or on values nothing here can give.
    fn illegal(self) -> Option[String] {
        let op = self.op;
        let (rd, rs1, rs2) = (self.get(Field::Rd), self.get(Field::Rs1), self.get(Field::Rs2));
        if (op.opcode == LWM || op.opcode == SWM) && rd > rs2 {
            return Some(String::of("rd must not be above rs2"));
        }
        if op.block() {
            if rd == rs1 || rd == rs2 || rs1 == rs2 {
                return Some(String::of("rd, rs1 and rs2 must be three different registers"));
            }
            // tfill only reads rs1, its tryte.
            if rd == 0 || rs2 == 0 || rs1 == 0 && op.opcode != TFILL {
                return Some(String::of("a register a block operation writes must not be r0"));
            }
        }
        if op.has('x') && self.get(Field::Fn).abs() > 9841 {
            return Some(String::of("fn[9] must be zero"));
        }
        if op.has('c') && self.get(Field::Imm).abs() > 9841 {
            return Some(String::of("imm above the CSR number must be zero"));
        }
        None
    }
}
