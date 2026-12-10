# Start code and runtime for Rust programs translated by detrytus ll,
# on the bare machine, as the tests run them: main(argc, argv) gets one
# argument, "prog", its result powers the machine off as the exit code,
# and write() prints to the console. The stack has a reserve (see
# STACK_RESERVE): a program reaching it fails to build.

        .equ  POWER_OFF, -39366
        .equ  CONSOLE_OUT, -19683

        # The stack grows down from page 9. Below it, STACK_RESERVE trytes
        # (addresses STACK_TOP - STACK_RESERVE - 1 to STACK_TOP - 2, as the
        # words are centred) are a section of their own, so that a program
        # whose code and data reach them does not build: the assembler
        # and the linker refuse an address written twice, and name this
        # section. A page is the room a test's stack can count on; the
        # program has the rest of pages 2 to 9. A stack deeper than the reserve is not checked,
        # only a program too big for what is left.
        .equ  STACK_TOP, 9 * 19683
        .equ  STACK_RESERVE, 19683

        # Reset and the stack reserve come ahead of program, so that code
        # linked in from other objects (in text) follows program.
        .section reset, 0
        li    sp, STACK_TOP
        j     _start

        .section stack, STACK_TOP - STACK_RESERVE
        .words STACK_RESERVE / 3

        .section program, 2 * 19683
_start: li    a0, 2
        la    a1, argv
        call  main
        li    t0, POWER_OFF
        sw    a0, 0(t0)

# abort(): what a panic does; exit code 134, as SIGABRT gives.
abort:  li    a0, 134
        li    t0, POWER_OFF
        sw    a0, 0(t0)

# write(fd, buf, n): print n bytes at buf; returns n.
write:  li    t0, CONSOLE_OUT
        mv    t1, a1
        add   t2, a1, a2
1:      bge   t1, t2, 2f
        lt    t3, 0(t1)
        sw    t3, 0(t0)
        addi  t1, t1, 1
        j     1b
2:      mv    a0, a2
        ret

# strlen(s)
strlen: mv    t0, a0
1:      lt    t1, 0(t0)
        beqz  t1, 2f
        addi  t0, t0, 1
        j     1b
2:      sub   a0, t0, a0
        ret

# memcpy(dst, src, n) and memmove: returns dst.
memmove:
        blt   a1, a0, 3f
memcpy: mv    t0, a0
        add   t2, a1, a2
1:      bge   a1, t2, 2f
        lt    t1, 0(a1)
        st    t1, 0(t0)
        addi  a1, a1, 1
        addi  t0, t0, 1
        j     1b
2:      ret
3:      add   t0, a0, a2              # backwards, for an overlap above
        add   a1, a1, a2
4:      beq   t0, a0, 2b
        addi  t0, t0, -1
        addi  a1, a1, -1
        lt    t1, 0(a1)
        st    t1, 0(t0)
        j     4b

# memset(dst, byte, n): returns dst.
memset: mv    t0, a0
        add   t2, a0, a2
1:      bge   t0, t2, 2f
        st    a1, 0(t0)
        addi  t0, t0, 1
        j     1b
2:      ret

# memcmp(a, b, n) and bcmp: <0, 0 or >0 as the first difference, an
# i32, so a negative one is held as its unsigned value (plus 2^32).
bcmp:
memcmp: add   t2, a0, a2
1:      bge   a0, t2, 2f
        lt    t0, 0(a0)
        lt    t1, 0(a1)
        bne   t0, t1, 3f
        addi  a0, a0, 1
        addi  a1, a1, 1
        j     1b
2:      li    a0, 0
        ret
3:      sub   a0, t0, t1
        bgez  a0, 4f
        li    t0, 4294967296
        add   a0, a0, t0
4:      ret

# The arguments: pointers as Rust lays them out, 4 bytes each.
argv:   .tryte (prog) % 256, (prog) / 256 % 256, (prog) / 65536 % 256, (prog) / 16777216 % 256
        .tryte (arg1) % 256, (arg1) / 256 % 256, (arg1) / 65536 % 256, (arg1) / 16777216 % 256
prog:   .string "prog"
arg1:   .string " hi there  9 "

# Two aligned words, for tests of the word builtins (detrytus.lw, .sw).
testwords: .words 2
