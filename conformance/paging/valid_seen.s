# A store that makes a leaf entry valid reaches every hart's walks with
# no fence.vm (docs/isa.md 5.5 and 9.7).
#
# Hart 0 starts hart +1, which turns paging on and loads, in ring 0, from
# page 50, which nothing maps yet. Its handler counts each load page fault
# in DATA and returns to the load, running no fence.vm. Once hart +1 has
# faulted at least once, hart 0 makes page 50's leaf entry valid with a
# plain store, and no hart runs fence.vm. Hart +1's load must then succeed:
# its sys hands its handler the word it read, which the handler keeps and
# stops the hart, and hart 0 powers off with it, 7. An implementation that
# kept a walk that faulted, or never let the store reach the walker, would
# leave hart +1 faulting forever.
#
# The run's harts are 0 and +1 at --harts 3 (numbered outward from 0).
# Hart 0 runs untranslated in ring +1 throughout, as does each handler.

        .include "tables.s"
        .equ  PTBR, 1 + ROOT * PAGE
        .equ  SLOTS, -59049
        .equ  LOCAL, -78732
        .equ  STATE, -12
        .equ  START_PC, -9
        .equ  CONTROL, -3
        .equ  POWER, -39366
        .equ  LOAD_PAGE_FAULT, 7
        .equ  DATA, 200 * PAGE           # physical: hart +1's faults, then the word

        li    s0, SLOTS + 27             # hart +1
        la    t0, second
        sw    t0, START_PC(s0)
        li    t0, 1
        sw    t0, CONTROL(s0)
        li    s1, DATA
1:      lw    t0, 0(s1)                  # until it has faulted
        beqz  t0, 1b
        li    t1, LEAF0 + 3 * 50
        li    t2, LEAF + R + W + A + D + 60 * PAGE
        sw    t2, 0(t1)                  # valid now, and no fence.vm
2:      lw    t0, STATE(s0)              # until it has stopped
        bnez  t0, 2b
        lw    a0, 3(s1)
        li    t6, POWER
        sw    a0, 0(t6)

# Hart +1: paging on, a handler, then ring 0 at CODE.
second: li    t0, PTBR
        csrw  ptbr, t0
        la    t0, handler
        csrw  mtvec, t0
        li    t0, CODE * PAGE
        csrw  mtpc, t0
        li    t0, 0
        csrw  mtstatus, t0
        tret
handler:
        csrr  t3, mtcause
        li    t4, DATA
        li    t5, LOAD_PAGE_FAULT
        bne   t3, t5, said
        lw    t5, 0(t4)
        addi  t5, t5, 1
        sw    t5, 0(t4)
        tret                             # the load again, with no fence.vm
said:   sw    a2, 3(t4)
        li    t0, -1
        li    t1, LOCAL
        sw    t0, CONTROL(t1)            # stop
        brk                              # a stopped hart runs nothing more

        .org  LEAF0 + 3 * CODE
        .word LEAF + R + X + A + CODE * PAGE
        .org  CODE * PAGE
        li    t0, 50 * PAGE
        lw    a2, 0(t0)
        sys
        .org  60 * PAGE
        .word 7
