# Start code for Tryst programs on the bare machine, with no operating
# system (docs/tryst.md sections 6 and 9): reset enters here, the stack
# grows down from the top of RAM page tryst$stack_pages toward the boot
# page, the program runs from tryst$program, above the stack and the
# statics of zeros (the compiler's memory map sets both), and main's
# result powers the machine off as the exit status. An operating
# system's start code comes with a later stage.

        .equ  POWER_OFF, -39366
        .equ  CONSOLE_OUT, -19683
        # A character past a tryte is a lead tryte, then the next: its code
        # point is -lead * LEAD_SCALE + next (docs/tryst.md section 10).
        .equ  LEAD_SCALE, 9842
        # The length of tryst_panic$head, `panicked: `. (A label after the
        # text would not do: the assembler may align it past the text.)
        .equ  HEAD_LENGTH, 10

        # sp starts on the word just above the stack's last page, which
        # nothing pushes to: the first push is the top word of that page.
        # A stack that outgrows its pages stores into the boot page, which
        # refuses the store: an access fault stops the machine there.
        .equ  STACK_TOP, (tryst$stack_pages + 1) * 19683 - 9840

        .section reset, 0
        li    sp, STACK_TOP
        j     _start

        .section program, tryst$program
_start: call  tryst$entry
        li    t0, POWER_OFF
        sw    a0, 0(t0)

# putc(c: Word): print code point c on the console.
putc:   li    t0, CONSOLE_OUT
        sw    a0, 0(t0)
        ret

# tryst_panic(msg: [Tryte]): print `panicked: ` and the message and a
# newline, then power off with exit status 1. It never returns, so it
# keeps nothing.
tryst_panic:
        mv    s1, a0
        mv    s2, a1
        la    a0, tryst_panic$head
        li    a1, HEAD_LENGTH
        call  tryst_panic$print
        mv    a0, s1
        mv    a1, s2
        call  tryst_panic$print
        li    t0, CONSOLE_OUT
        li    a0, 10
        sw    a0, 0(t0)
        li    t0, POWER_OFF
        li    a0, 1
        sw    a0, 0(t0)

# Print the [Tryte] at a0, a1 trytes long, a character at a time
# (docs/tryst.md section 10): a negative tryte is a lead, and with the
# tryte after it, -lead * 9842 + next, is the code point.
tryst_panic$print:
        li    t0, CONSOLE_OUT
tryst_panic$next:
        blez  a1, tryst_panic$done
        lt    t1, 0(a0)
        addi  a0, a0, 1
        addi  a1, a1, -1
        bgez  t1, tryst_panic$put
        blez  a1, tryst_panic$done
        lt    t2, 0(a0)
        addi  a0, a0, 1
        addi  a1, a1, -1
        li    t3, -LEAD_SCALE
        mul   t1, t1, t3
        add   t1, t1, t2
tryst_panic$put:
        sw    t1, 0(t0)
        j     tryst_panic$next
tryst_panic$done:
        ret

tryst_panic$head:
        .ascii "panicked: "
