// What the floats tests share (rust/tryst/tests/trynum.rs generates
// them from floats.txt): trynum's Float operations as Tryst has them,
// and a check that names the case it fails on.
//
// floats.txt gives every float as the word that encodes it. Tryst stage
// 1 has no way to read a Word's trits as a Float (trynum's from_trits
// and to_trits), so floats.s gives two `extern fn`s that do. The same
// file gives the operations Tryst has no operator or builtin for.

extern fn putc(c: Word);
extern fn float_from_trits(w: Word) -> Float;
extern fn float_to_trits(x: Float) -> Word;
extern fn float_sqrt(x: Float) -> Float;
extern fn float_mul_add(x: Float, a: Float, b: Float) -> Float;
extern fn float_min(x: Float, y: Float) -> Float;
extern fn float_max(x: Float, y: Float) -> Float;
extern fn float_class(x: Float) -> Word;
extern fn float_to_word_round(x: Float) -> Word;

// SAFETY, for every `unsafe` below: each extern fn is one instruction
// in floats.s on registers it is given, and touches no memory.

pub fn float(w: Word) -> Float {
    unsafe { float_from_trits(w) }
}

pub fn bits(x: Float) -> Word {
    unsafe { float_to_trits(x) }
}

pub fn sqrt(x: Float) -> Float {
    unsafe { float_sqrt(x) }
}

pub fn mul_add(x: Float, a: Float, b: Float) -> Float {
    unsafe { float_mul_add(x, a, b) }
}

pub fn min(x: Float, y: Float) -> Float {
    unsafe { float_min(x, y) }
}

pub fn max(x: Float, y: Float) -> Float {
    unsafe { float_max(x, y) }
}

pub fn class(x: Float) -> Word {
    unsafe { float_class(x) }
}

pub fn to_word_round(x: Float) -> Word {
    unsafe { float_to_word_round(x) }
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
