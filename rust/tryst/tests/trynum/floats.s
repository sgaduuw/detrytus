# What trynum's `sys` module is to its Float (crates/trynum/src/sys.rs),
# for the Tryst tests in floats.tst: each `extern fn` is one instruction.
# Tryst stage 1 has these as neither operators nor builtins
# (docs/tryst.md sections 4 and 9), so floats.txt's sqrt, fma, min, max,
# class and towr lines reach the machine through these, and so check the
# `extern fn` ABI for Float, not a Tryst operator. A Float is a word in
# a register (abi.md), so a Word's trits as a Float, and back, is the
# register itself.

# float_from_trits(w: Word) -> Float, float_to_trits(x: Float) -> Word
float_from_trits:
float_to_trits:
        ret

# float_sqrt(x: Float) -> Float
float_sqrt:
        fsqrt a0, a0
        ret

# float_mul_add(x: Float, a: Float, b: Float) -> Float: x * a + b, rounded once
float_mul_add:
        fma   a0, a0, a1, a2
        ret

# float_min(x: Float, y: Float) -> Float
float_min:
        fmin  a0, a0, a1
        ret

# float_max(x: Float, y: Float) -> Float
float_max:
        fmax  a0, a0, a1
        ret

# float_class(x: Float) -> Word: fclass's code
float_class:
        fclass a0, a0
        ret

# float_to_word_round(x: Float) -> Word: the nearest word, saturating
float_to_word_round:
        fcvt.i.f a0, a0
        ret
