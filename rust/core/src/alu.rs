//! Integer and tritwise operations, as pure functions of word values.
//! Each implements one rule of docs/isa.md section 7 and returns a value
//! already in word range. Ported from the original Python tools.

use std::ptr::NonNull;

use crate::trits::{WORD_MAX, WORD_MOD, WORD_TRITS, field, low, pow3, split_high, wrap, wrap_wide};

/// (high, low) words of the 54-trit product: a·b = hi·3²⁷ + lo.
pub fn mul_parts(a: i64, b: i64) -> (i64, i64) {
    let p = a as i128 * b as i128;
    let lo = wrap_wide(p);
    (((p - lo as i128) / WORD_MOD as i128) as i64, lo)
}

/// C-style division: quotient toward zero, remainder signed like a.
/// None for a zero divisor, which traps (isa.md 7.1).
pub fn div_trunc(a: i64, b: i64) -> Option<(i64, i64)> {
    if b == 0 {
        return None;
    }
    let q = a / b;
    Some((wrap(q), a - q * b))
}

/// Division rounding to nearest, ties toward zero; |rem| ≤ |b|/2.
/// None for a zero divisor, as div_trunc.
pub fn div_round(a: i64, b: i64) -> Option<(i64, i64)> {
    let (mut q, mut r) = div_trunc(a, b)?;
    if 2 * r.abs() > b.abs() {
        q += r.signum() * b.signum();
        r = a - q * b;
    }
    Some((wrap(q), r))
}

/// Shift left by n trits; a negative n shifts right, rounding to nearest.
pub fn shift(x: i64, n: i64) -> i64 {
    let w = WORD_TRITS as i64;
    if n >= w || n <= -w {
        0
    } else if n >= 0 {
        wrap_wide(x as i128 * pow3(n as u32) as i128)
    } else {
        split_high(x, (-n) as u32)
    }
}

/// Rotate left by n trits, n taken modulo 27.
pub fn rotate(x: i64, n: i64) -> i64 {
    let n = n.rem_euclid(WORD_TRITS as i64) as u32;
    if n == 0 {
        return x;
    }
    let keep = WORD_TRITS - n;
    low(x, keep) * pow3(n) + split_high(x, keep)
}

pub fn trit_insert(dest: i64, src: i64, pos: u32, len: u32) -> i64 {
    dest + (low(src, len) - field(dest, pos, len)) * pow3(pos)
}

pub fn leading_zero_trits(x: i64) -> i64 {
    (0..WORD_TRITS).rev().take_while(|&i| field(x, i, 1) == 0).count() as i64
}

pub fn trailing_zero_trits(mut x: i64) -> i64 {
    if x == 0 {
        return WORD_TRITS as i64;
    }
    let mut n = 0;
    while x % 3 == 0 {
        x /= 3;
        n += 1;
    }
    n
}

pub fn nonzero_trits(x: i64) -> i64 {
    (0..WORD_TRITS).filter(|&i| field(x, i, 1) != 0).count() as i64
}

/// Apply a 9-trit truth table to each trit pair of a and b.
pub fn tlut(a: i64, b: i64, table: i64) -> i64 {
    // The table's trits, read once, plus one: entry 3(a+1) + (b+1).
    let mut entry = [0u64; 9];
    let mut t = table;
    for e in &mut entry {
        let trit = low(t, 1);
        *e = (trit + 1) as u64;
        t = (t - trit) / 3;
    }
    // Each operand's trits plus one are its digits in plain base 3
    // once WORD_MAX is added; the result is built the same way.
    let (mut a, mut b) = ((a + WORD_MAX) as u64, (b + WORD_MAX) as u64);
    let (mut out, mut place) = (0u64, 1u64);
    for _ in 0..WORD_TRITS {
        out += entry[(3 * (a % 3) + b % 3) as usize] * place;
        a /= 3;
        b /= 3;
        place *= 3;
    }
    out as i64 - WORD_MAX
}

/// A truth table spread over three trits at a time: what `tlut` gives
/// for each pair of 3-trit groups, so applying it takes 9 lookups
/// rather than 27. Groups and results are read as plain base-3 digits,
/// each trit plus one.
///
/// The JIT embeds a pointer to the spread table in compiled code, taken
/// before the `TlutGroups` moves into its block. A `Box` would be
/// retagged as unique by that move, which invalidates the pointer under
/// Stacked Borrows (#173, tests/jit_pointers.rs under Miri). So the
/// table is an allocation of its own, reached through a raw pointer
/// that a move only copies: a pointer from `groups` stays valid, wherever
/// this moves, for as long as it lives. Nothing writes to the table
/// after `new`.
pub struct TlutGroups(NonNull<[u8; 729]>);

// SAFETY: TlutGroups owns its table as the `Box` it replaced did, and
// the table is never written after `new`, so it moves and shares as that
// box did.
unsafe impl Send for TlutGroups {}
unsafe impl Sync for TlutGroups {}

impl TlutGroups {
    pub fn new(table: i64) -> Self {
        let mut entry = [0u8; 9];
        let mut t = table;
        for e in &mut entry {
            let trit = low(t, 1);
            *e = (trit + 1) as u8;
            t = (t - trit) / 3;
        }
        let mut groups = Box::new([0u8; 729]);
        for (i, g) in groups.iter_mut().enumerate() {
            let (mut a, mut b) = (i / 27, i % 27);
            let (mut out, mut place) = (0, 1);
            for _ in 0..3 {
                out += entry[3 * (a % 3) + b % 3] * place;
                a /= 3;
                b /= 3;
                place *= 3;
            }
            *g = out;
        }
        TlutGroups(NonNull::from(Box::leak(groups)))
    }

    /// `tlut(a, b, table)` for the table this was made from.
    pub fn apply(&self, a: i64, b: i64) -> i64 {
        Self::apply_groups(self.groups(), a, b)
    }

    /// The spread table itself, which stays put while this lives: a
    /// pointer from it stays valid wherever this moves.
    pub fn groups(&self) -> &[u8; 729] {
        // SAFETY: the table lives as long as self and is never written.
        unsafe { self.0.as_ref() }
    }

    /// `apply`, given `groups()`.
    pub fn apply_groups(groups: &[u8; 729], a: i64, b: i64) -> i64 {
        let (mut a, mut b) = ((a + WORD_MAX) as u64, (b + WORD_MAX) as u64);
        let (mut out, mut place) = (0u64, 1u64);
        for _ in 0..WORD_TRITS / 3 {
            out += groups[(27 * (a % 27) + b % 27) as usize] as u64 * place;
            a /= 27;
            b /= 27;
            place *= 27;
        }
        out as i64 - WORD_MAX
    }
}

impl Drop for TlutGroups {
    fn drop(&mut self) {
        // SAFETY: the table came from a leaked Box (`new`), taken back
        // once, here.
        drop(unsafe { Box::from_raw(self.0.as_ptr()) });
    }
}

/// 2ⁿ modulo 3²⁷, for a left binary shift by a large n.
fn pow2_mod(mut n: i64) -> i128 {
    let m = WORD_MOD as i128;
    let (mut base, mut out) = (2i128, 1i128);
    while n > 0 {
        if n & 1 == 1 {
            out = out * base % m;
        }
        base = base * base % m;
        n >>= 1;
    }
    out
}

/// Shift the two's-complement form left by n bits; negative n shifts
/// right. A left shift by a huge n is still defined after wrapping,
/// since wrap(x·2ⁿ) only needs 2ⁿ modulo 3²⁷.
pub fn binary_shift(x: i64, n: i64) -> i64 {
    if n >= 0 {
        wrap_wide(x as i128 * pow2_mod(n))
    } else {
        // Any shift of 63 or more leaves only the sign, as in Python.
        wrap(x >> (-n).min(63))
    }
}

/// The value of a byte, and the binary width a binary load or store
/// moves (7.8): 4 bytes, 32 bits.
const BYTE: i64 = 256;
const BINARY_MOD: i64 = 1 << 32;

/// What `bld` (or `blds`, `signed`) loads from trytes `t`, lowest
/// address first: t0 + t1·256 + t2·256² + t3·256³, with the top byte
/// taken as signed for `blds` when it is 128 or more. Trytes outside
/// 0..255 count at their value: the spec checks nothing.
pub fn binary_join(t: [i64; 4], signed: bool) -> i64 {
    let top = if signed && t[3] >= BYTE / 2 { t[3] - BYTE } else { t[3] };
    ((top * BYTE + t[2]) * BYTE + t[1]) * BYTE + t[0]
}

/// The bytes `bst` stores for `v`, lowest address first: those of
/// v mod 2³², so a negative value goes in as its two's complement.
pub fn binary_split(v: i64) -> [i64; 4] {
    let mut v = v.rem_euclid(BINARY_MOD);
    let mut out = [0; 4];
    for byte in &mut out {
        *byte = v % BYTE;
        v /= BYTE;
    }
    out
}

/// What `bldn` (4 trytes) or `bldnh` (2) loads from trytes `t`, lowest
/// address first: the most significant byte first, as network headers
/// keep them. Trytes outside 0..255 count at their value, as for `bld`.
pub fn network_join(t: &[i64]) -> i64 {
    t.iter().fold(0, |v, &byte| v * BYTE + byte)
}

/// The bytes `bstn` (N = 4) or `bstnh` (N = 2) stores for `v`, lowest
/// address first: those of v mod 2^(8N), most significant first.
pub fn network_split<const N: usize>(v: i64) -> [i64; N] {
    let mut v = v.rem_euclid(1 << (8 * N));
    let mut out = [0; N];
    for byte in out.iter_mut().rev() {
        *byte = v % BYTE;
        v /= BYTE;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binary_values_split_and_join_back() {
        // Bytes 01 82 02 C8, low first: every position different.
        let v = 0xC8_02_82_01_i64;
        assert_eq!(binary_split(v), [0x01, 0x82, 0x02, 0xC8]);
        assert_eq!(binary_join([0x01, 0x82, 0x02, 0xC8], false), v);
        assert_eq!(binary_join([0x01, 0x82, 0x02, 0xC8], true), v - (1 << 32));
        for v in [0, 1, 255, 256, (1 << 31) - 1, 1 << 31, (1 << 32) - 1] {
            assert_eq!(binary_join(binary_split(v), false), v, "{v}");
        }
        // Stored mod 2^32: a negative value comes back signed from blds.
        for v in [-1, -(1 << 31), -12345] {
            assert_eq!(binary_join(binary_split(v), true), v, "{v}");
        }
        assert_eq!(binary_split(1 << 32), [0; 4]);
        assert_eq!(binary_split(-1), [255; 4]);
        // Trytes that are not bytes count at their value.
        assert_eq!(binary_join([-1, 0, 0, 0], false), -1);
        assert_eq!(binary_join([0, 0, 0, 300], false), 300 << 24);
        assert_eq!(binary_join([0, 0, 0, 300], true), 44 << 24);
    }

    #[test]
    fn network_order_is_most_significant_first() {
        assert_eq!(network_split::<4>(0xC802_8201), [0xC8, 0x02, 0x82, 0x01]);
        assert_eq!(network_join(&[0xC8, 0x02, 0x82, 0x01]), 0xC802_8201);
        assert_eq!(network_split::<2>(0x1_ABCD), [0xAB, 0xCD]);
        assert_eq!(network_split::<2>(-1), [255, 255]);
        assert_eq!(network_join(&[0xAB, 0xCD]), 0xABCD);
        for v in [0, 1, 255, 256, (1 << 32) - 1] {
            assert_eq!(network_join(&network_split::<4>(v)), v, "{v}");
            let mut low_first = binary_split(v);
            low_first.reverse();
            assert_eq!(network_split::<4>(v), low_first, "{v}");
        }
        assert_eq!(network_join(&[300, 0]), 300 * 256);
    }
    use crate::trits::WORD_MAX;

    #[test]
    fn division_rounds_as_specified() {
        assert_eq!(div_trunc(-7, 2), Some((-3, -1)));
        assert_eq!(div_round(8, 3), Some((3, -1)));
        assert_eq!(div_round(-8, 3), Some((-3, 1)));
        assert_eq!(div_trunc(5, 0), None);
        assert_eq!(div_round(5, 0), None);
    }

    #[test]
    fn mulh_is_the_high_word() {
        let (hi, lo) = mul_parts(WORD_MAX, WORD_MAX - 5);
        assert_eq!(hi, 1_906_399_371_244);
        assert_eq!(
            hi as i128 * WORD_MOD as i128 + lo as i128,
            WORD_MAX as i128 * (WORD_MAX - 5) as i128
        );
    }

    #[test]
    fn shifts_and_rotations() {
        assert_eq!(shift(1, 3), 27);
        assert_eq!(shift(41, -1), 14);
        assert_eq!(shift(5, 27), 0);
        assert_eq!(rotate(1, -1), pow3(26)); // trit 0 comes round to trit 26
        assert_eq!(rotate(rotate(12345, 5), -5), 12345);
    }

    #[test]
    fn trit_counts() {
        assert_eq!(trailing_zero_trits(54), 3);
        assert_eq!(nonzero_trits(81 - 9 + 1), 3);
        assert_eq!(leading_zero_trits(1), 26);
        assert_eq!(leading_zero_trits(0), 27);
    }

    #[test]
    fn tlut_matches_its_definition() {
        // Trit by trit, as docs/isa.md defines it.
        fn reference(a: i64, b: i64, table: i64) -> i64 {
            (0..WORD_TRITS)
                .map(|i| {
                    let (ta, tb) = (field(a, i, 1), field(b, i, 1));
                    field(table, (3 * (ta + 1) + tb + 1) as u32, 1) * pow3(i)
                })
                .sum()
        }
        let mut x: i64 = 1958;
        let mut next = || {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (x >> 20) % WORD_MAX
        };
        for _ in 0..20_000 {
            let (a, b, t) = (next(), next(), low(next(), 9));
            assert_eq!(tlut(a, b, t), reference(a, b, t), "{a} {b} {t}");
        }
        for _ in 0..2_000 {
            let t = low(next(), 9);
            let groups = TlutGroups::new(t);
            for _ in 0..10 {
                let (a, b) = (next(), next());
                assert_eq!(groups.apply(a, b), reference(a, b, t), "{a} {b} {t}");
            }
        }
        for (a, b) in [(WORD_MAX, -WORD_MAX), (-WORD_MAX, WORD_MAX), (0, 0)] {
            for t in [-9841, 9841, 5792, 0] {
                assert_eq!(tlut(a, b, t), reference(a, b, t));
                assert_eq!(TlutGroups::new(t).apply(a, b), reference(a, b, t));
            }
        }
    }

    #[test]
    fn tlut_applies_tmin() {
        let tmin = 5792; // docs/isa.md 7.5
        // 0t+0-+ and 0t+++- give 0t+0--
        assert_eq!(tlut(25, 38, tmin), 23);
    }

    #[test]
    fn binary_shift_matches_twos_complement() {
        assert_eq!(binary_shift(3, 2), 12);
        assert_eq!(binary_shift(-8, -2), -2);
        assert_eq!(binary_shift(-1, -100), -1);
    }
}
