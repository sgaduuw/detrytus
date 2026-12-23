// trylobite's trynum tests/model.rs and tests/spellings.rs, for Word,
// Tryte, Trit and DWord, which are Tryst's own primitives: their
// operators are checked against an independent balanced-ternary model.
//
// The model works on trit digit lists, as docs/isa.md defines the
// operations (wrap = keep the low trits, comparison lexicographic on
// trits, right shift = drop the low trits, tmin and tmax trit by trit),
// and works sums, products and comparisons a trit at a time on values
// from -54 to 54. A word's trits come from builtin::remr and
// builtin::divr (division by 3 rounded to nearest, whose remainder is
// the balanced trit). A DWord's come from its two words, read with
// `as Word` and `>> 27`, which the narrowing checks also test, so
// dword_halves_are_its_trits pins that reading to literals. Inputs are
// the edges plus pseudo-random values, fewer than trynum's 25,000 per
// type, since each runs on the emulated machine (the counts below say
// why).

extern fn putc(c: Word);

const WORD_TRITS: Word = 27;
const DWORD_TRITS: Word = 54;
const TRYTE_TRITS: Word = 9;

// The largest Tryte, Word and DWord, (3^n - 1)/2, and a DWord's unit
// for its high word, 3^27.
const H9: Word = 9841;
const H27: Word = 3812798742493;
const H54: DWord = 29074868501520029845195084;
const P27: DWord = 7625597484987;

// How many pseudo-random cases each type gets. trynum runs 25,000 a
// type on the host; a Word case here costs about 50,000 emulated steps,
// so these keep the whole file near 35 million, some ten seconds in a
// debug build.
const N_WORD: Word = 200;
const N_TRYTE: Word = 400;
const N_DWORD: Word = 60;

// The model.

// Room for the product of two DWords' trits.
const WIDE: Word = 108;

// A number as its balanced trits, lowest first, each -1, 0 or +1. The
// trits from `n` up are 0, so the model's loops stop at `n`, which keeps
// a word's checks from paying for a DWord product's width.
struct Trits { t: [Word; WIDE], n: Word }

fn blank() -> Trits {
    Trits { t: [0; WIDE], n: 0 }
}

fn copy(a: Trits) -> Trits {
    Trits { t: a.t, n: a.n }
}

// The trits of `x`.
fn of_word(x: Word) -> Trits {
    let mut r = blank();
    let mut v = x;
    for i in 0..WORD_TRITS {
        r.t[i] = builtin::remr(v, 3);
        v = builtin::divr(v, 3);
    }
    r.n = WORD_TRITS;
    r
}

// The trits of `x`: its low word's, then its high word's. The test
// dword_halves_are_its_trits holds the halves to literals.
fn of_dword(x: DWord) -> Trits {
    let mut r = of_word(x as Word);
    let high = of_word((x >> 27) as Word);
    for i in 0..WORD_TRITS {
        r.t[WORD_TRITS + i] = high.t[i];
    }
    r.n = DWORD_TRITS;
    r
}

// Column sums, the first `n` of them in use, as balanced trits,
// carrying as far as the carry goes.
fn normalised(col: [Word; WIDE], n: Word) -> Trits {
    let mut r = blank();
    let mut carry = 0;
    let mut i = 0;
    while i < n || carry != 0 {
        let s = col[i] + carry;
        r.t[i] = builtin::remr(s, 3);
        carry = builtin::divr(s, 3);
        i += 1;
    }
    r.n = i;
    r
}

fn add(a: Trits, b: Trits) -> Trits {
    let mut col: [Word; WIDE] = [0; WIDE];
    let n = builtin::max(a.n, b.n);
    for i in 0..n {
        col[i] = a.t[i] + b.t[i];
    }
    normalised(col, n)
}

fn neg(a: Trits) -> Trits {
    let mut r = blank();
    for i in 0..a.n {
        r.t[i] = -a.t[i];
    }
    r.n = a.n;
    r
}

// The whole product, by digit convolution.
fn mul(a: Trits, b: Trits) -> Trits {
    let mut col: [Word; WIDE] = [0; WIDE];
    for i in 0..a.n {
        if a.t[i] != 0 {
            for j in 0..b.n {
                col[i + j] += a.t[i] * b.t[j];
            }
        }
    }
    normalised(col, a.n + b.n)
}

// The low `n` trits: the ISA's wrap to `n` trits.
fn low(a: Trits, n: Word) -> Trits {
    let mut r = copy(a);
    for i in n..a.n {
        r.t[i] = 0;
    }
    r.n = builtin::min(a.n, n);
    r
}

// Lexicographic, top trit first.
fn cmp(a: Trits, b: Trits) -> Trit {
    let mut i = builtin::max(a.n, b.n) - 1;
    while i >= 0 {
        if a.t[i] != b.t[i] {
            return if a.t[i] < b.t[i] { Trit::Neg } else { Trit::Pos };
        }
        i -= 1;
    }
    Trit::Zero
}

fn sign(a: Trits) -> Trit {
    cmp(a, blank())
}

fn magnitude(a: Trits) -> Trits {
    if sign(a) == Trit::Neg { neg(a) } else { copy(a) }
}

fn same(a: Trits, b: Trits) -> bool {
    cmp(a, b) == Trit::Zero
}

fn trit_min(a: Trits, b: Trits) -> Trits {
    let mut r = blank();
    r.n = builtin::max(a.n, b.n);
    for i in 0..r.n {
        r.t[i] = if a.t[i] < b.t[i] { a.t[i] } else { b.t[i] };
    }
    r
}

fn trit_max(a: Trits, b: Trits) -> Trits {
    let mut r = blank();
    r.n = builtin::max(a.n, b.n);
    for i in 0..r.n {
        r.t[i] = if a.t[i] > b.t[i] { a.t[i] } else { b.t[i] };
    }
    r
}

// A word shifted up `n` trits, kept to a word: `a x 3^n` wrapped.
fn shifted_up(a: Trits, n: Word) -> Trits {
    let mut r = blank();
    for i in 0..WORD_TRITS - n {
        r.t[i + n] = a.t[i];
    }
    r.n = WORD_TRITS;
    r
}

// A word with its low `n` trits dropped.
fn dropped(a: Trits, n: Word) -> Trits {
    let mut r = blank();
    for i in n..WORD_TRITS {
        r.t[i - n] = a.t[i];
    }
    r.n = WORD_TRITS;
    r
}

// Whether `q` and `r` are `a` divided by `b` truncating toward zero:
// `q x b + r = a`, `|r| < |b|`, and `r` is 0 or has `a`'s sign. Those
// fix `q` and `r`, as trynum's model's trunc_div gives them.
fn divides(q: Trits, r: Trits, a: Trits, b: Trits) -> bool {
    same(add(mul(q, b), r), a)
        && cmp(magnitude(r), magnitude(b)) == Trit::Neg
        && (sign(r) == Trit::Zero || sign(r) == sign(a))
}

// Inputs and messages.

// A pseudo-random word: a linear congruential generator modulo 3^27,
// which is a word's own wrapping. Its multiplier is 1 modulo 3 and its
// increment is not 0 modulo 3, so it visits every word.
struct Gen { s: Word }

fn next(inout g: Gen) -> Word {
    g.s = g.s.wrapping_mul(1640531527).wrapping_add(2654435761);
    g.s
}

// A few trits from the generator's high end, 0 to `n` - 1.
fn below(inout g: Gen, n: Word) -> Word {
    builtin::abs(next(inout g) >> 14) % n
}

fn clamp(v: Word, max: Word) -> Word {
    builtin::max(-max, builtin::min(v, max))
}

// A value in +-max, often at or next to an edge (trynum's Rng::pick).
fn pick(inout g: Gen, max: Word) -> Word {
    match below(inout g, 8) {
        0 => match below(inout g, 8) {
            0 => max,
            1 => -max,
            2 => max - 1,
            3 => -max + 1,
            4 => 0,
            5 => 1,
            6 => -1,
            _ => max / 2,
        },
        1 => {
            // 3^k plus or minus a little, inside the range.
            let k = below(inout g, 30);
            let mut p = 1;
            for i in 0..builtin::min(k, 26) {
                p = p * 3;
            }
            if k > 26 {
                p = max;
            }
            let v = clamp(p.wrapping_add(below(inout g, 3)).wrapping_sub(1), max);
            if below(inout g, 2) == 0 { v } else { -v }
        }
        2 => clamp(next(inout g) % 10000, max),
        _ => if max == H27 { next(inout g) } else { next(inout g) % (max + 1) },
    }
}

// The same for a DWord.
fn pick_dword(inout g: Gen) -> DWord {
    match below(inout g, 8) {
        0 => match below(inout g, 8) {
            0 => H54,
            1 => -H54,
            2 => H54 - 1,
            3 => -H54 + 1,
            4 => 0,
            5 => 1,
            6 => -1,
            _ => H54 / 2,
        },
        1 => {
            let k = below(inout g, 30);
            let mut p: DWord = 1;
            for i in 0..k {
                p = p * 3;
            }
            let v = p + (below(inout g, 3) - 1) as DWord;
            if below(inout g, 2) == 0 { v } else { -v }
        }
        2 => (next(inout g) % 10000) as DWord,
        _ => next(inout g) as DWord * P27 + next(inout g) as DWord,
    }
}

fn put(c: Word) {
    // SAFETY: putc is the start code's; it writes the console only.
    unsafe { putc(c); }
}

fn print(s: [Tryte]) {
    for i in 0..s.len() {
        put(s[i] as Word);
    }
}

// `n` in decimal, as trynum's Word::write_decimal writes it.
fn print_word(n: Word) {
    let mut buf: [Word; 14] = [0; 14];
    let mut at = 14;
    let mut v = builtin::abs(n);
    loop {
        at -= 1;
        buf[at] = '0' + v % 10;
        v = v / 10;
        if v == 0 {
            break;
        }
    }
    if n < 0 {
        put('-');
    }
    for i in at..14 {
        put(buf[i]);
    }
}

fn print_dword(n: DWord) {
    print_word((n >> 27) as Word);
    print(" x 3^27 + ");
    print_word(n as Word);
}

// Panics unless `ok`, first naming the check, the case and its values.
fn expect(ok: bool, what: [Tryte], case: Word, a: Word, b: Word) {
    if !ok {
        print(what);
        print(" case ");
        print_word(case);
        print(": a=");
        print_word(a);
        print(" b=");
        print_word(b);
        put(' ');
        panic("not the model's answer");
    }
}

fn expect_dword(ok: bool, what: [Tryte], case: Word, a: DWord, b: DWord) {
    if !ok {
        print(what);
        print(" case ");
        print_word(case);
        print(": a=");
        print_dword(a);
        print(" b=");
        print_dword(b);
        put(' ');
        panic("not the model's answer");
    }
}

// The model's own footing.

// The model's trits of a few numbers whose trits are known, so that a
// wrong model cannot agree with a wrong machine: 13 is +++, -14 is
// -+++ read top first, and the largest word is 27 trits of +.
#[test]
fn the_model_reads_trits() {
    let t = of_word(13);
    assert(t.t[0] == 1 && t.t[1] == 1 && t.t[2] == 1 && t.t[3] == 0);
    let t = of_word(-14);
    assert(t.t[0] == 1 && t.t[1] == 1 && t.t[2] == 1 && t.t[3] == -1 && t.t[4] == 0);
    let t = of_word(H27);
    let u = of_word(-H27);
    for i in 0..WORD_TRITS {
        assert(t.t[i] == 1 && u.t[i] == -1);
    }
    assert(t.t[WORD_TRITS] == 0);
    // H27 + H27 wraps to -1 in a word; the model's sum has the carry.
    let s = add(t, t);
    assert(s.t[0] == -1 && s.t[WORD_TRITS] == 1);
    assert(same(low(s, WORD_TRITS), of_word(-1)));
    // 3 x 3 = 9, and (3^27 - 1)/2 squared needs 54 trits.
    assert(same(mul(of_word(3), of_word(3)), of_word(9)));
    assert(sign(mul(t, t)) == Trit::Pos);
}

// A DWord's halves, which of_dword reads, against literals: the largest
// is 54 trits of +, 3^27 + 1 - H27 is 1 above 27 trits of -.
#[test]
fn dword_halves_are_its_trits() {
    let t = of_dword(H54);
    let u = of_dword(-H54);
    for i in 0..DWORD_TRITS {
        assert(t.t[i] == 1 && u.t[i] == -1);
    }
    assert(t.t[DWORD_TRITS] == 0);
    let t = of_dword(3812798742494);
    for i in 0..WORD_TRITS {
        assert(t.t[i] == -1);
    }
    assert(t.t[WORD_TRITS] == 1 && t.t[WORD_TRITS + 1] == 0);
    assert(same(of_dword(-1), of_word(-1)));
    assert(same(of_dword(P27), shifted_dword_unit()));
}

// 3^27: one + at trit 27.
fn shifted_dword_unit() -> Trits {
    let mut r = blank();
    r.t[WORD_TRITS] = 1;
    r.n = WORD_TRITS + 1;
    r
}

// Word.

#[test]
fn word_matches_the_trit_model() {
    let mut g = Gen { s: 0x7e1ab17e };
    for i in 0..N_WORD {
        let a = pick(inout g, H27);
        let b = pick(inout g, H27);
        let ta = of_word(a);
        let tb = of_word(b);

        expect(same(of_word(a.wrapping_add(b)), low(add(ta, tb), WORD_TRITS)), "+", i, a, b);
        expect(same(of_word(a.wrapping_sub(b)), low(add(ta, neg(tb)), WORD_TRITS)), "-", i, a, b);
        let p = mul(ta, tb);
        expect(same(of_word(a.wrapping_mul(b)), low(p, WORD_TRITS)), "*", i, a, b);
        // trynum's mul_wide: the whole product, its low word and its high.
        expect(same(of_dword(a as DWord * b as DWord), p), "mul_wide", i, a, b);

        // A zero divisor traps; trynum.rs holds that separately.
        if b != 0 {
            expect(divides(of_word(a / b), of_word(a % b), ta, tb), "/ %", i, a, b);
        }
        expect(same(of_word(-a), neg(ta)), "neg", i, a, b);

        let o = cmp(ta, tb);
        expect((a <=> b) == o, "<=>", i, a, b);
        expect((a < b) == (o == Trit::Neg), "<", i, a, b);
        let lesser = if o == Trit::Pos { b } else { a };
        let greater = if o == Trit::Pos { a } else { b };
        expect(same(of_word(builtin::min(a, b)), of_word(lesser)), "min", i, a, b);
        expect(same(of_word(builtin::max(a, b)), of_word(greater)), "max", i, a, b);
        expect(same(of_word(a & b), trit_min(ta, tb)), "&", i, a, b);
        expect(same(of_word(a | b), trit_max(ta, tb)), "|", i, a, b);

        let n = below(inout g, 32);
        let up = if n >= WORD_TRITS { blank() } else { shifted_up(ta, n) };
        expect(same(of_word(a << n), up), "<<", i, a, n);
        expect(same(of_word(a >> n), dropped(ta, n)), ">>", i, a, n);

        // trynum's wrapping_new: a wider value made a word keeps its low
        // trits. Here the wider value is a DWord made of two words.
        let h = pick(inout g, H27);
        let raw = h as DWord * P27 + b as DWord;
        expect((raw as Word) == b && ((raw >> 27) as Word) == h, "narrowing", i, h, b);
    }
}

// Edge values, and the counts past a word, as trynum's u32 counts reach
// them (u32::MAX, i32::MAX and i32::MAX + 1).
static EDGES: [Word; 10] = [H27, -H27, H27 - 1, -H27 + 1, 1, -1, 0, 13, -14, 3812798742492 / 3];
static BIG_COUNTS: [Word; 3] = [4294967295, 2147483647, 2147483648];

fn shifts_by(a: Word, n: Word) {
    let t = of_word(a);
    let up = if n >= WORD_TRITS { blank() } else { shifted_up(t, n) };
    let down = if n >= WORD_TRITS { blank() } else { dropped(t, n) };
    expect(same(of_word(a << n), up), "<<", n, a, n);
    expect(same(of_word(a >> n), down), ">>", n, a, n);
}

#[test]
fn shifts_by_every_count_at_the_edges() {
    for e in 0..EDGES.len() {
        for n in 0..41 {
            shifts_by(EDGES[e], n);
        }
        for k in 0..BIG_COUNTS.len() {
            shifts_by(EDGES[e], BIG_COUNTS[k]);
        }
    }
}

// <, <=, > and >= on every pair of edges, equal pairs included, answer
// as the trit comparison does.
#[test]
fn comparisons_agree_with_cmp_at_the_edges() {
    for i in 0..9 {
        for j in 0..9 {
            let a = EDGES[i];
            let b = EDGES[j];
            let o = cmp(of_word(a), of_word(b));
            expect((a <=> b) == o, "<=>", i, a, b);
            expect((a < b) == (o == Trit::Neg), "<", i, a, b);
            expect((a <= b) == (o != Trit::Pos), "<=", i, a, b);
            expect((a > b) == (o == Trit::Pos), ">", i, a, b);
            expect((a >= b) == (o != Trit::Neg), ">=", i, a, b);
        }
    }
}

// DWord.

#[test]
fn dword_matches_the_trit_model() {
    let mut g = Gen { s: 0xd00b1e };
    for i in 0..N_DWORD {
        let a = pick_dword(inout g);
        let b = pick_dword(inout g);
        let ta = of_dword(a);
        let tb = of_dword(b);
        expect_dword(same(of_dword(a.wrapping_add(b)), low(add(ta, tb), DWORD_TRITS)), "+", i, a, b);
        expect_dword(same(of_dword(a.wrapping_sub(b)), low(add(ta, neg(tb)), DWORD_TRITS)), "-", i, a, b);
        let p = mul(ta, tb);
        expect_dword(same(of_dword(a.wrapping_mul(b)), low(p, DWORD_TRITS)), "*", i, a, b);
        if b != 0 {
            let ok = divides(of_dword(a / b), of_dword(a % b), ta, tb);
            expect_dword(ok, "/ %", i, a, b);
        }
        let o = cmp(ta, tb);
        expect_dword((a < b) == (o == Trit::Neg), "<", i, a, b);
        expect_dword(same(of_dword(-a), neg(ta)), "neg", i, a, b);
        // DWord::from(w).to_word(): widening keeps the value, and
        // narrowing gives it back.
        let w = pick(inout g, H27);
        expect(same(of_dword(w as DWord), of_word(w)), "widen", i, w, 0);
        expect((w as DWord) as Word == w, "narrow", i, w, 0);
    }
}

// Tryte.

#[test]
fn tryte_matches_the_trit_model() {
    let mut g = Gen { s: 7 };
    for i in 0..N_TRYTE {
        let a = pick(inout g, H9);
        let b = pick(inout g, H9);
        let x = a as Tryte;
        let y = b as Tryte;
        expect(x as Word == a && y as Word == b, "a tryte", i, a, b);
        // A tryte's trits are the low nine of its word's; the model keeps
        // to those.
        let ta = low(of_word(a), TRYTE_TRITS);
        let tb = low(of_word(b), TRYTE_TRITS);
        expect(same(of_word(x.wrapping_add(y) as Word), low(add(ta, tb), TRYTE_TRITS)), "+", i, a, b);
        expect(same(of_word(x.wrapping_sub(y) as Word), low(add(ta, neg(tb)), TRYTE_TRITS)), "-", i, a, b);
        let p = mul(ta, tb);
        expect(same(of_word(x.wrapping_mul(y) as Word), low(p, TRYTE_TRITS)), "*", i, a, b);
        if b != 0 {
            let ok = divides(of_word((x / y) as Word), of_word((x % y) as Word), ta, tb);
            expect(ok, "/ %", i, a, b);
        }
        expect((x < y) == (cmp(ta, tb) == Trit::Neg), "<", i, a, b);
        // try_from_word and wrapping_new: a word made a tryte keeps its
        // low nine trits.
        let w = pick(inout g, H27);
        expect(same(of_word((w as Tryte) as Word), low(of_word(w), TRYTE_TRITS)), "narrow", i, w, 0);
    }
}

// Trit.

static TRITS: [Trit; 3] = [Trit::Neg, Trit::Zero, Trit::Pos];

// trynum's trit.rs: from a word, negation, tmin and tmax, here on every
// pair.
#[test]
fn trit_matches_the_model() {
    for i in 0..3 {
        let t = TRITS[i];
        let tw = t as Word;
        expect(tw == i - 1, "as Word", i, tw, 0);
        expect((-t) as Word == -tw, "neg", i, tw, 0);
        expect(tw as Trit == t, "from a word", i, tw, 0);
        for j in 0..3 {
            let u = TRITS[j];
            let uw = u as Word;
            let lesser = if tw < uw { tw } else { uw };
            let greater = if tw > uw { tw } else { uw };
            expect((t & u) as Word == lesser, "&", i, tw, uw);
            expect((t | u) as Word == greater, "|", i, tw, uw);
            expect((t <=> u) == (tw <=> uw), "<=>", i, tw, uw);
        }
    }
    // trynum's try_from_word(2) is None; Tryst's `as` keeps the low trit.
    expect(2 as Trit == Trit::Neg, "2 as Trit", 2, 0, 0);
}

// Spellings.

// Hept's 27 digits, indexed by the digit's value + 13 (trynum's
// Word::HEPT_DIGITS).
static HEPT_DIGITS: [Tryte; 27] = ['M', 'N', 'P', 'Q', 'R', 'S', 'T', 'U', 'V', 'W', 'X', 'Y', 'Z',
    '0', '1', '2', '3', '4', '5', '6', '7', '8', '9', 'A', 'B', 'C', 'D'];

// trynum's Word::write_balanced: the digits of `trits` trits each, most
// significant first, each `digits[value + half]`, into `out`; gives how
// many. (trynum gives them to a closure in one call; stage 1 has none.)
fn write_balanced(v: Word, trits: Word, digits: [Tryte], half: Word, inout out: [Tryte; 27]) -> Word {
    let mut buf: [Tryte; 27] = [0; 27];
    let mut at = 27;
    let mut v = v;
    loop {
        // A right shift drops the low trits and rounds to nearest, so
        // what it leaves behind is the balanced digit.
        let high = v >> trits;
        let digit = v - (high << trits);
        at -= 1;
        buf[at] = digits[digit + half];
        v = high;
        if v == 0 {
            break;
        }
    }
    for i in at..27 {
        out[i - at] = buf[i];
    }
    27 - at
}

fn write_tern(v: Word, inout out: [Tryte; 27]) -> Word {
    write_balanced(v, 1, "-0+", 1, inout out)
}

fn write_hept(v: Word, inout out: [Tryte; 27]) -> Word {
    write_balanced(v, 3, HEPT_DIGITS[..], 13, inout out)
}

// A digit's value, read with the plan's alphabet written out digit by
// digit, not HEPT_DIGITS.
fn digit_value(c: Tryte, hept: bool) -> Word {
    if hept {
        let plan = "MNPQRSTUVWXYZ0123456789ABCD";
        for i in 0..plan.len() {
            if plan[i] == c {
                return i - 13;
            }
        }
        panic("not a hept digit");
    }
    match c {
        '-' => -1,
        '0' => 0,
        '+' => 1,
        _ => panic("not a tern digit"),
    }
}

fn parse(s: [Tryte], hept: bool) -> Word {
    let base = if hept { 27 } else { 3 };
    let mut v = 0;
    for i in 0..s.len() {
        v = v * base + digit_value(s[i], hept);
    }
    v
}

// The fewest balanced digits of `base` that hold `v`.
fn min_digits(v: Word, base: Word) -> Word {
    let mut k = 1;
    let mut half = (base - 1) / 2;
    while builtin::abs(v) > half {
        k += 1;
        half = half * base + (base - 1) / 2;
    }
    k
}

fn check_spelling(v: Word) {
    let mut t: [Tryte; 27] = [0; 27];
    let nt = write_tern(v, inout t);
    expect(parse(t[0..nt], false) == v, "tern read back", v, nt, 0);
    expect(nt == min_digits(v, 3), "tern minimal", v, nt, 0);
    let mut h: [Tryte; 27] = [0; 27];
    let nh = write_hept(v, inout h);
    expect(parse(h[0..nh], true) == v, "hept read back", v, nh, 0);
    expect(nh == min_digits(v, 27), "hept minimal", v, nh, 0);

    // Hept is Tern taken three trits at a time: Tern padded on the
    // left with 0s to a multiple of three, each triple a hept digit,
    // and the leading 0s dropped but one.
    let plan = "MNPQRSTUVWXYZ0123456789ABCD";
    let pad = (3 - nt % 3) % 3;
    let mut triples: [Tryte; 9] = [0; 9];
    let mut nf = 0;
    let mut i = 0;
    while i < nt + pad {
        let mut d = 0;
        for j in i..i + 3 {
            let trit = if j < pad { 0 } else { digit_value(t[j - pad], false) };
            d = d * 3 + trit;
        }
        triples[nf] = plan[13 + d];
        nf += 1;
        i += 3;
    }
    let mut start = 0;
    while nf - start > 1 && triples[start] == '0' {
        start += 1;
    }
    let mut agree = nf - start == nh;
    for k in 0..nh {
        agree = agree && triples[start + k] == h[k];
    }
    expect(agree, "hept is tern in triples", v, nh, nf - start);
}

// trynum checks -100,000 to 100,000 and 100,000 values at each end of a
// word; here five hundred on each side of zero and 150 at each
// end, and the largest k-trit values and their neighbours for every k.
#[test]
fn spellings_read_back_minimal_and_agree() {
    for v in -500..501 {
        check_spelling(v);
    }
    let mut h = 0;
    for k in 1..28 {
        // The largest k-trit value, (3^k - 1)/2.
        h = h * 3 + 1;
        check_spelling(h - 1);
        check_spelling(h);
        check_spelling(-h);
        check_spelling(-h + 1);
        if h < H27 {
            check_spelling(h + 1);
            check_spelling(-h - 1);
        }
    }
    for d in 0..150 {
        check_spelling(H27 - d);
        check_spelling(-H27 + d);
    }
}

fn spelled_hept(v: Word, want: [Tryte]) -> bool {
    let mut h: [Tryte; 27] = [0; 27];
    let n = write_hept(v, inout h);
    let mut ok = n == want.len();
    for i in 0..n {
        ok = ok && i < want.len() && h[i] == want[i];
    }
    ok
}

#[test]
fn the_plans_examples() {
    expect(spelled_hept(0, "0"), "0", 0, 0, 0);
    expect(spelled_hept(13, "D"), "13", 0, 0, 0);
    expect(spelled_hept(-13, "M"), "-13", 0, 0, 0);
    expect(spelled_hept(14, "1M"), "14", 0, 0, 0);
    expect(spelled_hept(-14, "ZD"), "-14", 0, 0, 0);
    expect(spelled_hept(9841, "DDD"), "9841", 0, 0, 0);
    expect(spelled_hept(-9841, "MMM"), "-9841", 0, 0, 0);
    expect(spelled_hept(H27, "DDDDDDDDD"), "WORD_MAX", 0, 0, 0);
    expect(spelled_hept(-H27, "MMMMMMMMM"), "-WORD_MAX", 0, 0, 0);
    expect(spelled_hept(1, "1"), "1", 0, 0, 0);
    expect(spelled_hept(-1, "Z"), "-1", 0, 0, 0);
}

// DWord's bounds, signs and wrap on every pair of edges, so they do not
// rest on which values the generator happens to pick. 3^27 + 1 is a wide
// divisor whose low word is 1: 1 over it is 0, which a division by the
// low word alone would get wrong.
static DWORD_EDGES: [DWord; 8] = [H54, -H54, H54 - 1, -H54 + 1, 0, 1, -1, P27 + 1];

#[test]
fn dword_edges_match_the_trit_model() {
    for i in 0..DWORD_EDGES.len() {
        for j in 0..DWORD_EDGES.len() {
            let a = DWORD_EDGES[i];
            let b = DWORD_EDGES[j];
            let ta = of_dword(a);
            let tb = of_dword(b);
            expect_dword(same(of_dword(a.wrapping_add(b)), low(add(ta, tb), DWORD_TRITS)), "+", i, a, b);
            expect_dword(same(of_dword(a.wrapping_sub(b)), low(add(ta, neg(tb)), DWORD_TRITS)), "-", i, a, b);
            expect_dword(same(of_dword(a.wrapping_mul(b)), low(mul(ta, tb), DWORD_TRITS)), "*", i, a, b);
            if b != 0 {
                expect_dword(divides(of_dword(a / b), of_dword(a % b), ta, tb), "/ %", i, a, b);
            }
            expect_dword((a < b) == (cmp(ta, tb) == Trit::Neg), "<", i, a, b);
        }
    }
}
