# Read the entropy CSR three times and print each word. Without --seed
# the words come from the host's random source and differ every run;
# `detrytus run --seed 1 examples/entropy.s` prints the same every run.

        .equ  DIGITS, 19683            # page 1, RAM: putn's digits go below

start:
        li    s0, 3
1:      csrr  a0, entropy
        call  putn
        li    a0, '\n'
        call  putc
        addi  s0, s0, -1
        bnez  s0, 1b
        li    a0, 0
        j     halt

# putn: print a0 in decimal, with a minus sign when negative.
# Clobbers t0 .. t4.
putn:   bgez  a0, 3f
        mv    t4, a0
        li    t0, CONSOLE_OUT
        li    t1, '-'
        sw    t1, 0(t0)
        neg   a0, t4
3:      li    t0, 10
        li    t4, DIGITS
        mv    t1, t4             # digits go below DIGITS, last first
1:      rem   t2, a0, t0
        addi  t2, t2, '0'
        addi  t1, t1, -1
        st    t2, 0(t1)
        div   a0, a0, t0
        bnez  a0, 1b
        li    t3, CONSOLE_OUT
2:      lt    t2, 0(t1)
        sw    t2, 0(t3)
        addi  t1, t1, 1
        bne   t1, t4, 2b
        ret

putc:   li    t0, CONSOLE_OUT
        sw    a0, 0(t0)
        ret

        .include "lib/console.s"
