# A second hart for tests of atomics between harts, included after
# bare.s on a machine with harts 0 and -1 (docs/platform.md, Harts).
# start_hart(f) starts hart -1, which calls f() on a stack of its own
# and stops.

        .equ  SLOT, -3 * 19683 - 27       # hart -1's slot
        .equ  START_PC, -9
        .equ  START_ARG, -6
        .equ  CONTROL, -3

start_hart:
        li    t0, SLOT
        la    t1, 1f
        sw    t1, START_PC(t0)
        sw    a0, START_ARG(t0)
        li    t1, 1
        sw    t1, CONTROL(t0)
        ret
1:      li    sp, 7 * 19683               # below main's stack at 9 pages
        jalr  ra, 0(a0)
        li    t0, SLOT
        li    t1, -1
        sw    t1, CONTROL(t0)
