# The heap's memory on the bare machine (docs/tryst.md section 30), in a
# program that uses the heap: from the end of the program to the end of
# RAM, all of it there from the start.

# tryst_brk(end: Word) -> Word: make memory reach tryte `end`, the first
# one past it, and give where it ends now; -1 if RAM ends before that.
# Memory only grows, so an `end` within it, 0 too, only asks.
tryst_brk:
        la    t0, tryst_brk$end
        lw    t1, 0(t0)
        bnez  t1, tryst_brk$known
        la    t1, tryst$end
tryst_brk$known:
        ble   a0, t1, tryst_brk$done
        # Page p of RAM ends with tryte p * 19683 + 9841.
        li    t2, RAM_SIZE
        lw    t2, 0(t2)
        li    t3, 19683
        mul   t2, t2, t3
        li    t3, 9842
        add   t2, t2, t3
        bgt   a0, t2, tryst_brk$none
        mv    t1, a0
tryst_brk$done:
        sw    t1, 0(t0)
        mv    a0, t1
        ret
tryst_brk$none:
        li    a0, -1
        ret

# Where memory ends; 0 before the first call.
tryst_brk$end:  .word 0
