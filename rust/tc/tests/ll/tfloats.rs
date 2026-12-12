//! The ternary float builtins (docs/rust.md, Words and the machine): each
//! is one instruction of isa.md 7.11, so the results below are the
//! machine's own. A float is a word, exponent E in trits 26..21 and
//! significand M in 20..0, so its word is E * 3^21 + M; the expected
//! words were worked out from isa.md 7.11 alone, not by running it.
//! Exits with the number of checks that failed, naming each.
#![no_std]

unsafe extern "C" {
    fn write(fd: i32, buf: *const u8, n: usize) -> isize;
    #[link_name = "detrytus.fadd"]
    fn fadd(a: i64, b: i64) -> i64;
    #[link_name = "detrytus.fsub"]
    fn fsub(a: i64, b: i64) -> i64;
    #[link_name = "detrytus.fmul"]
    fn fmul(a: i64, b: i64) -> i64;
    #[link_name = "detrytus.fdiv"]
    fn fdiv(a: i64, b: i64) -> i64;
    #[link_name = "detrytus.fsqrt"]
    fn fsqrt(a: i64) -> i64;
    #[link_name = "detrytus.fma"]
    fn fma(a: i64, b: i64, c: i64) -> i64;
    #[link_name = "detrytus.fmin"]
    fn fmin(a: i64, b: i64) -> i64;
    #[link_name = "detrytus.fmax"]
    fn fmax(a: i64, b: i64) -> i64;
    #[link_name = "detrytus.fcmp"]
    fn fcmp(a: i64, b: i64) -> i32;
    #[link_name = "detrytus.feq"]
    fn feq(a: i64, b: i64) -> i32;
    #[link_name = "detrytus.flt"]
    fn flt(a: i64, b: i64) -> i32;
    #[link_name = "detrytus.fle"]
    fn fle(a: i64, b: i64) -> i32;
    #[link_name = "detrytus.fclass"]
    fn fclass(a: i64) -> i32;
    #[link_name = "detrytus.fcvt.f.i"]
    fn fcvt_f_i(n: i64) -> i64;
    #[link_name = "detrytus.fcvt.i.f"]
    fn fcvt_i_f(f: i64) -> i64;
    #[link_name = "detrytus.fcvt.i.f.rtz"]
    fn fcvt_i_f_rtz(f: i64) -> i64;
}

/// (3^27 - 1) / 2, the largest word.
const WORD_MAX: i64 = 3_812_798_742_493;
/// 3^20: 1.0 is E = 0, M = 3^20.
const ONE: i64 = 3_486_784_401;
/// 1/3 is exact: E = -1, M = 3^20, so -3^21 + 3^20.
const THIRD: i64 = -6_973_568_802;
/// 1/2 lies a third of a place below E = 0's bottom significand, so it
/// rounds to E = -1's largest, M = (3^21 - 1)/2: the exception in 7.11's
/// rounding.
const HALF: i64 = -5_230_176_602;
/// 2.7 and the square root of 2, rounded to nearest.
const TWO_POINT_SEVEN: i64 = 13_598_459_164;
const SQRT2: i64 = 4_931_057_789;
/// 1 + 3^-20 (E = 0, M = 3^20 + 1); its square rounded, 1 + 2 * 3^-20;
/// and what fma leaves of the square less that, 3^-40 (E = -40, M = 3^20).
const A: i64 = ONE + 1;
const A2: i64 = ONE + 2;
const TINY: i64 = -414_927_343_719;
/// E = +364: M = 0 the default NaN, M = +3^20 +inf, M = -3^20 -inf.
const NAN: i64 = 3_807_568_565_892;
const INF: i64 = NAN + ONE;
const NEG_INF: i64 = NAN - ONE;
/// The smallest subnormal: E = -364, M = 1.
const SUB: i64 = -NAN + 1;
/// Its negative, E = -364, M = -1 (negating the word would negate E too).
const NEG_SUB: i64 = SUB - 2;

static mut FAILS: i32 = 0;

#[inline(never)]
fn check(name: &[u8], got: i64, want: i64) {
    if got != want {
        unsafe {
            write(1, name.as_ptr(), name.len());
            write(1, b"\n".as_ptr(), 1);
            FAILS += 1;
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn main(_argc: i32, _argv: *const *const u8) -> i32 {
    unsafe {
        let one = fcvt_f_i(1);
        let two = fcvt_f_i(2);
        check(b"fcvt.f.i", one, ONE);
        check(b"fadd", fadd(one, one), two);
        check(b"fsub negates", fsub(0, one), -ONE);
        check(b"fmul", fmul(two, fcvt_f_i(3)), fcvt_f_i(6));
        check(b"fdiv exact third", fdiv(one, fcvt_f_i(3)), THIRD);
        check(b"fdiv half", fdiv(one, two), HALF);
        let tps = fdiv(fcvt_f_i(27), fcvt_f_i(10));
        check(b"fdiv 2.7", tps, TWO_POINT_SEVEN);
        check(b"fsqrt", fsqrt(two), SQRT2);

        // Separately the square rounds away 3^-40; fma keeps it.
        check(b"fmul rounds", fmul(A, A), A2);
        check(b"fmul then fadd", fadd(fmul(A, A), -A2), 0);
        check(b"fma rounds once", fma(A, A, -A2), TINY);

        let nan = fdiv(0, 0);
        check(b"0/0 is the default NaN", nan, NAN);
        check(b"1/0", fdiv(one, 0), INF);
        check(b"-1/0", fdiv(-ONE, 0), NEG_INF);

        check(b"fmin ignores NaN", fmin(nan, one), ONE);
        check(b"fmax", fmax(-ONE, one), ONE);
        check(b"fmin", fmin(-ONE, one), -ONE);

        check(b"fcmp lt", fcmp(-ONE, one) as i64, -1);
        check(b"fcmp eq", fcmp(two, two) as i64, 0);
        check(b"fcmp NaN above inf", fcmp(nan, INF) as i64, 1);
        check(b"feq", feq(one, one) as i64, 1);
        check(b"feq false", feq(one, two) as i64, -1);
        check(b"feq NaN", feq(nan, nan) as i64, 0);
        check(b"flt", flt(one, two) as i64, 1);
        check(b"flt false", flt(two, one) as i64, -1);
        check(b"flt NaN", flt(nan, one) as i64, 0);
        check(b"fle", fle(two, two) as i64, 1);
        check(b"fle NaN", fle(one, nan) as i64, 0);

        check(b"fclass -inf", fclass(NEG_INF) as i64, -4);
        check(b"fclass negative normal", fclass(-ONE) as i64, -3);
        check(b"fclass negative subnormal", fclass(NEG_SUB) as i64, -2);
        check(b"fclass zero", fclass(0) as i64, 0);
        check(b"fclass NaN", fclass(nan) as i64, 1);
        check(b"fclass positive subnormal", fclass(SUB) as i64, 2);
        check(b"fclass positive normal", fclass(one) as i64, 3);
        check(b"fclass +inf", fclass(INF) as i64, 4);

        check(b"fcvt.i.f nearest", fcvt_i_f(tps), 3);
        check(b"fcvt.i.f.rtz", fcvt_i_f_rtz(tps), 2);
        check(b"fcvt.i.f.rtz negative", fcvt_i_f_rtz(fsub(0, tps)), -2);
        check(b"fcvt.i.f saturates", fcvt_i_f(INF), WORD_MAX);
        check(b"fcvt.i.f saturates below", fcvt_i_f(NEG_INF), -WORD_MAX);
        check(b"fcvt.i.f NaN", fcvt_i_f(nan), 0);

        FAILS
    }
}
