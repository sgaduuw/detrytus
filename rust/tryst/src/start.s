# Start code for Tryst programs on the bare machine, with no operating
# system (docs/tryst.md sections 6 and 9): reset enters here, the
# program runs from RAM page 2 with its stack below page 4, and main's
# result powers the machine off as the exit status. The layout is that
# of rust/tc/tests/bare.s, the Trice tests' start code. An operating
# system's start code comes with a later stage.

        .equ  POWER_OFF, -39366
        .equ  CONSOLE_OUT, -19683

        # The stack grows down from page 4. Below it, STACK_RESERVE trytes
        # are a section of their own, so that a program whose code and data
        # reach them does not build: the assembler refuses an address
        # written twice, and names this section.
        .equ  STACK_TOP, 4 * 19683
        .equ  STACK_RESERVE, 6561

        .section reset, 0
        li    sp, STACK_TOP
        j     _start

        .section stack, STACK_TOP - STACK_RESERVE
        .words STACK_RESERVE / 3

        .section program, 2 * 19683
_start: call  main
        li    t0, POWER_OFF
        sw    a0, 0(t0)

# putc(c: Word): print code point c on the console.
putc:   li    t0, CONSOLE_OUT
        sw    a0, 0(t0)
        ret

# tryst_panic(msg: [Tryte]): print `panicked: ` and the message, then
# power off with exit status 1. It never returns, so it keeps nothing.
tryst_panic:
        mv    s1, a0
        mv    s2, a1
        la    a0, tryst_panic$head
        li    a1, 10
        call  tryst_panic$print
        mv    a0, s1
        mv    a1, s2
        call  tryst_panic$print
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
        li    t3, -9842
        mul   t1, t1, t3
        add   t1, t1, t2
tryst_panic$put:
        sw    t1, 0(t0)
        j     tryst_panic$next
tryst_panic$done:
        ret

tryst_panic$head:
        .ascii "panicked: "
