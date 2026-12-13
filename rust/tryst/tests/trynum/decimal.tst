// A float in decimal, as trylobite's trynum writes it
// (crates/trynum/src/decimal.rs and Float::write_decimal), ported to
// Tryst: the fewest significant digits that read back as the same
// float, the nearest of those (on a tie the one toward zero),
// positional with no exponent.
//
// The digits come from Burger and Dybvig's free-format algorithm
// ("Printing Floating-Point Numbers Quickly and Accurately", 1996): a
// positive float stands for every real that rounds to it, from half way
// down to the float below to half way up to the one above. Digits are
// made one at a time, and the first place at which a number of that
// many digits lies inside the interval ends them. With ties toward zero
// (isa.md 7.11) the low end rounds to the float below and is outside;
// the high end rounds to the float and is inside. The interval is
// lopsided at the bottom of an exponent's range, where the floats below
// are three times closer, and at the top, where the next float up has
// the next exponent.
//
// Everything is exact, so the numbers are big: up to about 10^186.
// trynum's `Big` has 16-bit limbs; here a limb is a Word holding a
// digit of base 3^18.

extern fn float_to_trits(x: Float) -> Word;

// 25 limbs of 3^18 pass 10^214, more than trynum's 44 limbs of 16 bits
// (past 10^211).
const LIMBS: Word = 25;
const LIMB: Word = 387420489;

// What `mul_pow` multiplies by at a time. A limb times a step, plus a
// carry, must stay inside a word: (3^18 - 1) x 3^8 is about 2.5 x 10^12,
// under a word's 3.8 x 10^12, and 3^18 x 10^4 would not be.
const STEP3: Word = 6561;
const PER3: Word = 8;
const STEP10: Word = 1000;
const PER10: Word = 3;

// The smallest and largest normal significands, (3^20 + 1)/2 and
// (3^21 - 1)/2, and the place of a subnormal's last trit.
const M_NORMAL: Word = 1743392201;
const M_MAX: Word = 5230176601;
const Q_MIN: Word = -383;

// The exponent that marks a subnormal (isa.md 7.11).
const E_SUBNORMAL: Word = -364;

// The longest decimal: a subnormal's "0." and 182 zeros before its
// digits, a sign, and room.
pub const LONGEST: Word = 200;

// A natural number, least significant limb first, `len` of them in use;
// the limbs from `len` up are 0.
struct Big { limb: [Word; LIMBS], len: Word }

impl Big {
    // `n`, at least 0.
    fn of(n: Word) -> Big {
        let mut b = Big { limb: [0; LIMBS], len: 0 };
        let mut n = n;
        while n > 0 {
            b.limb[b.len] = n % LIMB;
            n = n / LIMB;
            b.len += 1;
        }
        b
    }

    // trynum's Big is Copy; a Tryst struct is not, so a copy is made
    // field by field (the limbs are an array of words, which is Copy).
    fn copy(self) -> Big {
        Big { limb: self.limb, len: self.len }
    }

    // `self x x`, `x` at most STEP3.
    fn mul(inout self, x: Word) {
        let mut carry = 0;
        for i in 0..self.len {
            let p = self.limb[i] * x + carry;
            self.limb[i] = p % LIMB;
            carry = p / LIMB;
        }
        while carry > 0 {
            self.limb[self.len] = carry % LIMB;
            carry = carry / LIMB;
            self.len += 1;
        }
    }

    // `self x base^n`, in steps of `step`, which is `base^per`.
    fn mul_pow(inout self, base: Word, step: Word, per: Word, n: Word) {
        let mut n = n;
        while n >= per {
            self.mul(step);
            n -= per;
        }
        while n > 0 {
            self.mul(base);
            n -= 1;
        }
    }

    fn mul3(inout self, n: Word) {
        self.mul_pow(3, STEP3, PER3, n);
    }

    fn mul10(inout self, n: Word) {
        self.mul_pow(10, STEP10, PER10, n);
    }

    fn add(inout self, o: Big) {
        let mut carry = 0;
        let n = builtin::max(self.len, o.len);
        for i in 0..n {
            let s = self.limb[i] + o.limb[i] + carry;
            self.limb[i] = s % LIMB;
            carry = s / LIMB;
        }
        self.len = n;
        if carry > 0 {
            self.limb[n] = carry;
            self.len = n + 1;
        }
    }

    // `self - o`, which must be at least 0.
    fn sub(inout self, o: Big) {
        let mut borrow = 0;
        for i in 0..self.len {
            let take = o.limb[i] + borrow;
            if self.limb[i] >= take {
                self.limb[i] -= take;
                borrow = 0;
            } else {
                self.limb[i] = self.limb[i] + LIMB - take;
                borrow = 1;
            }
        }
        while self.len > 0 && self.limb[self.len - 1] == 0 {
            self.len -= 1;
        }
    }

    fn cmp(self, o: Big) -> Trit {
        if self.len != o.len {
            return self.len <=> o.len;
        }
        let mut i = self.len - 1;
        while i >= 0 {
            if self.limb[i] != o.limb[i] {
                return self.limb[i] <=> o.limb[i];
            }
            i -= 1;
        }
        Trit::Zero
    }

    // Whether `self + o >= s`.
    fn plus_reaches(self, o: Big, s: Big) -> bool {
        let mut sum = self.copy();
        sum.add(o);
        sum.cmp(s) != Trit::Neg
    }
}

// The digits of a positive float `m x 3^q` and where they go: the value
// is `0.d1 d2 ... x 10^k`. At most 12 digits (a float has under 10.1).
pub struct Digits { pub digit: [Word; 12], pub n: Word, pub k: Word }

// `a / b` rounded toward minus infinity, `b` > 0: trynum's div_euclid.
fn floor_div(a: Word, b: Word) -> Word {
    let q = a / b;
    if a % b < 0 { q - 1 } else { q }
}

// `x x 3^e x 10^-k` in place, the scaling shortest gives r, lo and hi
// (trynum loops over the three).
fn scale(inout x: Big, e: Word, k: Word) {
    x.mul3(builtin::max(e, 0));
    x.mul10(builtin::max(-k, 0));
}

fn times_ten(inout r: Big, inout lo: Big, inout hi: Big) {
    r.mul(10);
    lo.mul(10);
    hi.mul(10);
}

// The shortest digits of `m x 3^q`, `m` > 0 a float's significand, `q`
// its place (`E - 20`, or -383 for a subnormal).
pub fn shortest(m: Word, q: Word) -> Digits {
    // A word no operation makes may hold a normal value unnormalised.
    let mut m = m;
    let mut q = q;
    while m < M_NORMAL && q > Q_MIN {
        m = m * 3;
        q -= 1;
    }
    // In units of u = 3^(q-1)/2: v is 6m, the low end 2 or 3 below it
    // (2 at the bottom of an exponent's range, where the float below,
    // M_MAX at q - 1, is 2/3 of a place down), the high end 3 above (6
    // at M_MAX, where the float above, M_NORMAL at q + 1, is 2 places up).
    let below = if m == M_NORMAL && q > Q_MIN { 2 } else { 3 };
    let above = if m == M_MAX { 6 } else { 3 };
    let e = q - 1;
    // A first guess at k, where 10^k just passes the high end: log10 of
    // m x 3^q is about q x 0.47712 + 9.5. The loops below correct it.
    let mut k = floor_div(q * 47712 + 950000, 100000) + 1;
    // v / 10^k = r / s, and the ends' distances are lo / s and hi / s.
    let mut r = Big::of(6 * m);
    let mut lo = Big::of(below);
    let mut hi = Big::of(above);
    let mut s = Big::of(2);
    scale(inout r, e, k);
    scale(inout lo, e, k);
    scale(inout hi, e, k);
    s.mul3(builtin::max(-e, 0));
    s.mul10(builtin::max(k, 0));
    // The high end below 10^k (it is inside, so equal is too far)...
    while r.plus_reaches(hi, s) {
        s.mul(10);
        k += 1;
    }
    // ...and at least 10^(k - 1), so the first digit is not 0.
    loop {
        let mut ten = r.copy();
        ten.add(hi);
        ten.mul(10);
        if ten.cmp(s) != Trit::Neg {
            break;
        }
        times_ten(inout r, inout lo, inout hi);
        k -= 1;
    }
    let mut out = Digits { digit: [0; 12], n: 0, k: k };
    loop {
        times_ten(inout r, inout lo, inout hi);
        let mut d = 0;
        while r.cmp(s) != Trit::Neg {
            r.sub(s);
            d += 1;
        }
        // The digits so far are above the low end (outside), or with
        // one more on the last they are at most the high end (inside).
        let low_ok = r.cmp(lo) == Trit::Neg;
        let high_ok = r.plus_reaches(hi, s);
        if low_ok || high_ok {
            let mut twice = r.copy();
            twice.add(r);
            // Both: the nearer, and on a tie the one toward zero.
            let up = high_ok && (!low_ok || twice.cmp(s) == Trit::Pos);
            out.digit[out.n] = if up { d + 1 } else { d };
            out.n += 1;
            return out;
        }
        out.digit[out.n] = d;
        out.n += 1;
    }
}

// Write `-` if `negative`, then the digits positionally, into `buf`;
// gives the length written. (trynum hands the bytes to a closure; Tryst
// has no closures in stage 1, so the caller's buffer takes them.)
pub fn write(negative: bool, d: Digits, inout buf: [Tryte; LONGEST]) -> Word {
    for i in 0..LONGEST {
        buf[i] = '0';
    }
    let mut at = 0;
    if negative {
        buf[at] = '-';
        at += 1;
    }
    if d.k <= 0 {
        // 0.000ddd: the zeros are already in the buffer.
        buf[at + 1] = '.';
        at += 2 + builtin::abs(d.k);
    }
    for i in 0..d.n {
        if d.k > 0 && i == d.k {
            buf[at] = '.';
            at += 1;
        }
        buf[at] = '0' + d.digit[i] as Tryte;
        at += 1;
    }
    if d.k > d.n {
        // Whole: the zeros are there already.
        at += d.k - d.n;
    }
    at
}

// A float's exponent and significand: `E = x[26:21]`, `M = x[20:0]`.
// (trynum gives a tuple; stage 1 has none.)
pub struct Fields { pub e: Word, pub m: Word }

pub fn fields(x: Word) -> Fields {
    // Dropping the low 21 balanced trits leaves E; what they were is M.
    let e = x >> 21;
    Fields { e: e, m: x - (e << 21) }
}

fn put(s: [Tryte], inout buf: [Tryte; LONGEST]) -> Word {
    for i in 0..s.len() {
        buf[i] = s[i];
    }
    s.len()
}

// The float in decimal, as Rust's `{}` writes an `f64` (trynum's
// Float::write_decimal): `NaN`, `inf`, `-inf`, `0`, or the shortest
// digits, `-` first when negative. Written into `buf`; gives the length.
pub fn write_float(x: Float, inout buf: [Tryte; LONGEST]) -> Word {
    // trynum asks fclass; Tryst's comparisons tell the same classes.
    let infinity = 1.0 / 0.0;
    if x != x {
        return put("NaN", inout buf);
    }
    if x == infinity {
        return put("inf", inout buf);
    }
    if x == -infinity {
        return put("-inf", inout buf);
    }
    if x == 0.0 {
        return put("0", inout buf);
    }
    // SAFETY: float_to_trits only moves a register; every float is a word.
    let f = fields(unsafe { float_to_trits(x) });
    let q = if f.e == E_SUBNORMAL { Q_MIN } else { f.e - 20 };
    let negative = f.m < 0;
    let digits = shortest(if negative { -f.m } else { f.m }, q);
    write(negative, digits, inout buf)
}
