# bare.s with a global pointer: the same start, but gp holds the
# program's address and the section says so with .gp, so the compiler
# loads and stores global scalars by name (tests/programs.rs runs each
# program both ways). The stack has a reserve, as in bare.s: a program
# reaching it fails to build.

        .equ  POWER_OFF, -39366
        .equ  CONSOLE_OUT, -19683

        # The stack grows down from page 4. Below it, STACK_RESERVE trytes
        # (addresses STACK_TOP - STACK_RESERVE - 1 to STACK_TOP - 2, as the
        # words are centred) are a section of their own, so that a program
        # whose code and data reach them does not build: the assembler
        # and the linker refuse an address written twice, and name this
        # section. A third
        # of a page, 2,187 words, is the room a test's stack can count on;
        # the program has the rest of pages 2 to 4. A stack deeper than the
        # reserve is not checked, only a program too big for what is left.
        .equ  STACK_TOP, 4 * 19683
        .equ  STACK_RESERVE, 6561

        # Reset code and the stack reserve get sections of their own,
        # ahead of program, so that code linked in from other objects
        # (in text) follows program, in RAM.
        .section reset, 0
        li    sp, STACK_TOP
        li    gp, 2 * 19683
        j     _start

        .section stack, STACK_TOP - STACK_RESERVE
        .words STACK_RESERVE / 3

        .section program, 2 * 19683
        .gp   2 * 19683
_start: call  main
        li    t0, POWER_OFF
        sw    a0, 0(t0)

# putc(int c): print code point c on the console. Global, for programs
# linked from objects (docs/linker.md).
        .global putc
putc:   li    t0, CONSOLE_OUT
        sw    a0, 0(t0)
        ret
