// What the floats tests share (rust/tryst/tests/trynum.rs generates
// them from floats.txt): trynum's Float operations as Tryst has them,
// and a check that names the case it fails on.
//
// floats.txt gives every float as the word that encodes it, and
// builtin::float and builtin::trits read a word's trits as a Float and
// back (trynum's from_trits and to_trits). The operations Tryst has no
// operator for are builtins too, one instruction each (docs/tryst.md
// section 9); these name them as trynum does.

extern fn putc(c: Word);

pub fn float(w: Word) -> Float {
    builtin::float(w)
}

pub fn bits(x: Float) -> Word {
    builtin::trits(x)
}

pub fn sqrt(x: Float) -> Float {
    builtin::fsqrt(x)
}

pub fn mul_add(x: Float, a: Float, b: Float) -> Float {
    builtin::fma(x, a, b)
}

pub fn min(x: Float, y: Float) -> Float {
    builtin::fmin(x, y)
}

pub fn max(x: Float, y: Float) -> Float {
    builtin::fmax(x, y)
}

pub fn class(x: Float) -> Word {
    builtin::fclass(x)
}

pub fn to_word_round(x: Float) -> Word {
    builtin::fround(x)
}

// trynum's partial_cmp, built from flt and feq as trynum builds it:
// Tryst's `<` and `==`.
pub enum Order { Less, Equal, Greater, Unordered }

pub fn partial(x: Float, y: Float) -> Order {
    if x < y {
        Order::Less
    } else if y < x {
        Order::Greater
    } else if x == y {
        Order::Equal
    } else {
        Order::Unordered
    }
}

// A predicate as a trit, as floats.rs's `kleene` gives it: 0 when a NaN
// leaves the pair unordered, else +1 or -1.
pub fn lt(x: Float, y: Float) -> Word {
    match partial(x, y) {
        Order::Less => 1,
        Order::Unordered => 0,
        _ => -1,
    }
}

pub fn le(x: Float, y: Float) -> Word {
    match partial(x, y) {
        Order::Less | Order::Equal => 1,
        Order::Unordered => 0,
        _ => -1,
    }
}

// floats.rs's eq: 0 when either is a NaN (a NaN is unequal to itself),
// else whether they are equal.
pub fn eq(x: Float, y: Float) -> Word {
    if x != x || y != y {
        0
    } else if x == y {
        1
    } else {
        -1
    }
}

fn put(c: Word) {
    // SAFETY: putc, in the start code, stores c to the console's
    // register and touches no other memory.
    unsafe { putc(c); }
}

pub fn print(s: [Tryte]) {
    for i in 0..s.len() {
        put(s[i] as Word);
    }
}

// `n` in decimal, as trynum's Word::write_decimal writes it.
pub fn print_word(n: Word) {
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

// Panics unless `got` is `want`, first printing which case it is.
pub fn check(case: Word, got: Word, want: Word) {
    if got != want {
        print("case ");
        print_word(case);
        print(": got ");
        print_word(got);
        print(", want ");
        print_word(want);
        put(' ');
        panic("not the model's answer");
    }
}
