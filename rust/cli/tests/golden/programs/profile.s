# Two functions with known step counts, for `run --profile`: main calls
# f (3 steps) and g (8 steps, with a local label loop) four times.

        .equ  POWER_OFF, -39366

start:
        li    s0, 4
again:
        call  f
        call  g
        addi  s0, s0, -1
        bnez  s0, again
        li    t1, POWER_OFF
        sw    zero, 0(t1)

f:
        addi  a0, a0, 1
        addi  a0, a0, 1
        ret

g:
        li    a2, 3
g$L1:
        addi  a2, a2, -1
        bnez  a2, g$L1
        ret
