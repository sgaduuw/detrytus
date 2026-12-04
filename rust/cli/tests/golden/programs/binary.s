# A binary store and load (isa.md 7.8) under watchpoints: the access
# covers 4 trytes from its address, so a watch on the last one fires.
        .equ  POWER_OFF, -39366
start:  li    t0, 19690
        li    t1, 3355607553
        bst   t1, 0(t0)
        bld   a1, 0(t0)
        li    t6, POWER_OFF
        sw    zero, 0(t6)
