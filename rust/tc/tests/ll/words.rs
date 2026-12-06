//! The word builtins (docs/rust.md, Words and the machine): each is one
//! native instruction, so the results below are the machine's own
//! (wrapping at 27 trits; wdiv by zero gives 0, wrem the dividend).
//! Exits with the number of checks that failed, naming each.
#![no_std]

unsafe extern "C" {
    fn write(fd: i32, buf: *const u8, n: usize) -> isize;
    #[link_name = "detrytus.wadd"]
    fn wadd(a: i64, b: i64) -> i64;
    #[link_name = "detrytus.wsub"]
    fn wsub(a: i64, b: i64) -> i64;
    #[link_name = "detrytus.wmul"]
    fn wmul(a: i64, b: i64) -> i64;
    #[link_name = "detrytus.wmulh"]
    fn wmulh(a: i64, b: i64) -> i64;
    #[link_name = "detrytus.wdiv"]
    fn wdiv(a: i64, b: i64) -> i64;
    #[link_name = "detrytus.wrem"]
    fn wrem(a: i64, b: i64) -> i64;
    #[link_name = "detrytus.wcmp"]
    fn wcmp(a: i64, b: i64) -> i32;
    #[link_name = "detrytus.wmin"]
    fn wmin(a: i64, b: i64) -> i64;
    #[link_name = "detrytus.wmax"]
    fn wmax(a: i64, b: i64) -> i64;
    #[link_name = "detrytus.tmin"]
    fn tmin(a: i64, b: i64) -> i64;
    #[link_name = "detrytus.tmax"]
    fn tmax(a: i64, b: i64) -> i64;
    #[link_name = "detrytus.wsh"]
    fn wsh(a: i64, n: i32) -> i64;
}

/// (3^27 - 1) / 2, the largest word.
const WORD_MAX: i64 = 3_812_798_742_493;
/// 3^27, what a word's high half is worth in a product.
const RADIX: i128 = 7_625_597_484_987;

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
        check(b"wadd wraps", wadd(WORD_MAX, 1), -WORD_MAX);
        check(b"wsub wraps", wsub(-WORD_MAX, 1), WORD_MAX);
        check(b"wadd", wadd(40, -2), 38);
        check(b"wsub", wsub(40, 42), -2);
        check(b"negate", wsub(0, 7), -7);

        // 6e12 does not fit a word: hi * 3^27 + lo is the exact product.
        let lo = wmul(2_000_000, 3_000_000);
        let hi = wmulh(2_000_000, 3_000_000);
        check(b"wmul wraps", lo, 6_000_000_000_000 - RADIX as i64);
        check(b"wmulh", hi, 1);
        let exact = hi as i128 * RADIX + lo as i128;
        check(b"product", (exact == 6_000_000_000_000) as i64, 1);
        check(b"wmul small", wmul(-6, 7), -42);
        check(b"wmulh small", wmulh(-6, 7), 0);

        check(b"wdiv truncates", wdiv(-7, 2), -3);
        check(b"wrem dividend sign", wrem(-7, 2), -1);
        check(b"wdiv by zero", wdiv(5, 0), 0);
        check(b"wrem by zero", wrem(5, 0), 5);

        check(b"wcmp lt", wcmp(-1, 1) as i64, -1);
        check(b"wcmp eq", wcmp(4, 4) as i64, 0);
        check(b"wcmp gt", wcmp(WORD_MAX, -WORD_MAX) as i64, 1);

        check(b"wmin", wmin(-5, 3), -5);
        check(b"wmax", wmax(-5, 3), 3);

        // 13 is +++ and -13 is ---: trit by trit, min and max.
        check(b"tmin", tmin(13, -13), -13);
        check(b"tmax", tmax(13, -13), 13);
        // 4 is ++ and 2 is +-: the low trits (+, -) give - for min, + for max.
        check(b"tmin mixed", tmin(4, 2), 2);
        check(b"tmax mixed", tmax(4, 2), 4);

        check(b"wsh left", wsh(1, 3), 27);
        check(b"wsh right", wsh(27, -3), 1);
        // The top trit falls off: 26 pluses and a 0 is (3^27 - 3) / 2.
        check(b"wsh wraps", wsh(WORD_MAX, 1), WORD_MAX - 1);

        FAILS
    }
}
