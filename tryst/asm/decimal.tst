// The float nearest a decimal literal (`from_decimal` in
// rust/core/src/float.rs): `-1.25e-3`, `inf`, `-inf` or `nan`, rounded
// once to nearest, on a tie toward zero (isa.md 7.11).
//
// Everything is exact, so the numbers are big. A literal may have any
// number of digits: the first HEAD give the float but for which side of
// a boundary the literal is on, and the rest are held against that
// boundary's own digits, one at a time.

use text;
use text::is_digit;

// A limb holds a digit of base 3^18. The largest number here is under
// 10^207, which 25 limbs hold.
const LIMBS: Word = 26;
const LIMB: Word = 387420489;

// The largest significand, (3^21 - 1) / 2, and the smallest normal one,
// (3^20 + 1) / 2.
const M_MAX: Word = 5230176601;
const M_NORMAL: Word = 1743392201;
// The place of a significand's last trit, at the least and at the most.
const Q_MIN: Word = -383;
const Q_MAX: Word = 343;
const SUBNORMAL: Word = -364;       // the exponents that mark one,
const SPECIAL: Word = 364;          // and an infinity or a NaN

// Enough that one of the last of them is under a tenth of a significand's
// last place.
const HEAD: Word = 12;

// An exponent is read as an i64.
const EXPONENT_MOST: DWord = 9223372036854775807;

// A natural number, least significant limb first, `len` of them in use;
// the limbs from `len` up are 0.
struct Big { limb: [Word; LIMBS], len: Word }

impl Big {
    fn new() -> Big { Big { limb: [0; LIMBS], len: 0 } }

    fn copy(self) -> Big { Big { limb: self.limb, len: self.len } }

    // `self x x + more`, both at most 9841, so that a word holds a limb's.
    fn mul(inout self, x: Word, more: Word) {
        let mut carry = more;
        for i in 0..self.len {
            let p = self.limb[i] * x + carry;
            self.limb[i] = p % LIMB;
            carry = p / LIMB;
        }
        if carry > 0 {
            self.limb[self.len] = carry;
            self.len += 1;
        }
    }

    // `self x 3^n`: whole limbs first.
    fn mul3(inout self, n: Word) {
        let limbs = n / 18;
        if limbs > 0 && self.len > 0 {
            for i in 0..self.len {
                let k = self.len - 1 - i;
                self.limb[k + limbs] = self.limb[k];
            }
            for i in 0..limbs { self.limb[i] = 0; }
            self.len += limbs;
        }
        let mut n = n % 18;
        while n > 0 {
            self.mul(1 << n.min(8), 0);
            n -= 8;
        }
    }

    fn mul10(inout self, n: Word) {
        for _ in 0..n / 3 { self.mul(1000, 0); }
        for _ in 0..n % 3 { self.mul(10, 0); }
    }

    // `self + o`, `o` no larger.
    fn add(inout self, o: Big) {
        let mut carry = 0;
        for i in 0..self.len {
            let s = self.limb[i] + o.limb[i] + carry;
            carry = if s >= LIMB { 1 } else { 0 };
            self.limb[i] = s - carry * LIMB;
        }
        if carry > 0 {
            self.limb[self.len] = 1;
            self.len += 1;
        }
    }

    // `self - o`, which must be at least 0.
    fn sub(inout self, o: Big) {
        let mut borrow = 0;
        for i in 0..self.len {
            let d = self.limb[i] - o.limb[i] - borrow;
            borrow = if d < 0 { 1 } else { 0 };
            self.limb[i] = d + borrow * LIMB;
        }
        while self.len > 0 && self.limb[self.len - 1] == 0 { self.len -= 1; }
    }

    fn less(self, o: Big) -> bool {
        if self.len != o.len { return self.len < o.len; }
        let mut i = self.len - 1;
        while i >= 0 && self.limb[i] == o.limb[i] { i -= 1; }
        i >= 0 && self.limb[i] < o.limb[i]
    }

    // How often `o` goes in `self`, which keeps the rest.
    fn divide(inout self, o: Big) -> Word {
        let mut n = 0;
        while !self.less(o) {
            self.sub(o);
            n += 1;
        }
        n
    }
}

// Whether `head`, and as much of `unit` as the digits of `rest` say after
// a decimal point, is more than `bound`.
fn exceeds(head: Big, unit: Big, rest: [Tryte], bound: Big) -> bool {
    if bound.less(head) { return true; }
    let mut gap = bound.copy();
    gap.sub(head);
    if !gap.less(unit) { return false; }
    for c in rest {
        if c == '.' { continue; }
        gap.mul(10, 0);
        let n = gap.divide(unit);
        if c as Word - '0' != n { return c as Word - '0' > n; }
    }
    false
}

// The digits of `t` after its sign, if an i64 holds them all.
fn exponent(t: [Tryte]) -> Option[DWord] {
    let negative = starts_with(t, "-");
    let digits = t[if negative || starts_with(t, "+") { 1 } else { 0 }..];
    if digits.len() == 0 { return None; }
    let most = if negative { EXPONENT_MOST + 1 } else { EXPONENT_MOST };
    let mut v: DWord = 0;
    for c in digits {
        if !is_digit(c) { return None; }
        v = v * 10 + c as DWord - '0';
        if v > most { return None; }
    }
    Some(if negative { -v } else { v })
}

pub fn from_decimal(t: [Tryte]) -> Option[Word] {
    let negative = starts_with(t, "-");
    let body = t[if negative || starts_with(t, "+") { 1 } else { 0 }..];
    if body.same("nan") && !negative { return Some(SPECIAL << 21); }
    let infinity = if negative { (SPECIAL << 21) - (1 << 20) } else { (SPECIAL << 21) + (1 << 20) };
    if body.same("inf") { return Some(infinity); }

    let end = body.position(fn(c) c == 'e' || c == 'E').unwrap_or(body.len());
    let power = if end < body.len() { exponent(body[end + 1..])? } else { 0 };
    let mantissa = body[..end];
    let point = mantissa.position(fn(c) c == '.').unwrap_or(end);
    let whole = mantissa[..point];
    let part = mantissa[(point + 1).min(end)..];
    if whole.len() + part.len() == 0 || !whole.all(is_digit) || !part.all(is_digit) { return None; }

    // The literal is 0.DIGITS x 10^size, the first of them not 0.
    let Some(first) = mantissa.position(fn(c) c != '0' && c != '.') else { return Some(0); };
    let least = power - part.len() as DWord;
    if least < -EXPONENT_MOST - 1 { return None; }
    let digits = end - first - (if first < point && point < end { 1 } else { 0 });
    let size = least + digits as DWord;
    // Past the largest float, and under half the smallest.
    if size > 174 { return Some(infinity); }
    if size < -183 { return Some(0); }
    let size = size as Word;

    // It is head / one places of 3^q, and `unit` is one of the head's last
    // digit.
    let mut head = Big::new();
    let mut taken = 0;
    let mut at = first;
    while taken < HEAD && at < end {
        if mantissa[at] != '.' {
            head.mul(10, mantissa[at] as Word - '0');
            taken += 1;
        }
        at += 1;
    }
    let rest = mantissa[at..];
    let mut unit = Big::new();
    unit.mul(1, 1);
    let mut one = unit.copy();
    let tens = size - taken;
    head.mul10(tens.max(0));
    unit.mul10(tens.max(0));
    one.mul10((-tens).max(0));
    // At or a few under the first place where the significand fits:
    // log3(10) is 2.0959.
    let mut q = ((size - 1) * 20959 / 10000 - 22).max(Q_MIN);
    head.mul3((-q).max(0));
    unit.mul3((-q).max(0));
    one.mul3(q.max(0));
    // Twice each, since half ways are asked for.
    head.mul(2, 0);
    unit.mul(2, 0);
    // The float after M_MAX is two places on, so M_MAX is nearest up to
    // one place past it, (3^21 + 1) / 2.
    let mut all = one.copy();
    all.mul3(21);
    loop {
        let mut most = all.copy();
        most.add(one);
        if !exceeds(head, unit, rest, most) { break; }
        one.mul(3, 0);
        all.mul(3, 0);
        q += 1;
        if q > Q_MAX { return Some(infinity); }
    }
    // The significand a trit at a time, from the highest.
    let mut two = all.copy();
    two.add(all);
    let mut m = 0;
    for _ in 0..21 {
        head.mul(3, 0);
        m = m * 3 + head.divide(two);
    }
    unit.mul3(21);
    if exceeds(head, unit, rest, all) { m += 1; }
    m = m.min(M_MAX);
    if m == 0 { return Some(0); }
    let e = if m < M_NORMAL { SUBNORMAL } else { q + 20 };
    Some((e << 21) + (if negative { -m } else { m }))
}

#[test]
fn a_sum_and_a_difference_carry() {
    let mut a = Big::new();
    a.mul(1, 1);
    a.mul3(36);
    let mut b = Big::new();
    b.mul(1, 1);
    a.sub(b);
    assert_eq(a.len, 2);
    assert(a.limb[0] == LIMB - 1 && a.limb[1] == LIMB - 1);
    a.add(b);
    assert_eq(a.len, 3);
    assert(a.limb[0] == 0 && a.limb[1] == 0 && a.limb[2] == 1);
}

#[test]
fn literals() {
    let at = fn(t: [Tryte]) from_decimal(t).unwrap();
    assert_eq(at("1"), 1 << 20);
    assert_eq(at("0.5"), (-1 << 21) + M_MAX);
    assert_eq(at("-.5e0"), (-1 << 21) - M_MAX);
    assert_eq(at("1e400"), at("inf"));
    assert_eq(at("-1e5000000000000"), at("-inf"));
    assert_eq(at("-1e-9223372036854775807"), 0);
    assert_eq(at("0.000e9"), 0);
    let list = "x . 1e 1.2.3 --1 -nan 1e9223372036854775808";
    let mut i = 0;
    while i < list.len() { assert(from_decimal(text::word(list, inout i)).is_none()); }
    assert(from_decimal("").is_none());
}
