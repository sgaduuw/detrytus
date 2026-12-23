# The boot ROM: what page 0 holds when `detrytus run` or `detrytus debug`
# is given a disk and no program (docs/platform.md, Booting from a disk).
#
# With someone at the console it asks first, as OpenBSD's boot loader
# does: a banner and `boot> `, where Enter boots, as does saying nothing
# for AUTOBOOT milliseconds. Someone is there if the console has a size and
# nothing waits to be read from it: a run with --input, or whose console
# is closed, always has something waiting, and a pipe has no size, so
# those boot at once and no input meant for the image is taken.
#
# To boot, it reads block 0, finds the boot record in its words 3 to 8, reads the
# blocks the record names into consecutive RAM pages with one command,
# and jumps to the record's entry address in ring +1, untranslated, with
# a0 = 0, as a program loaded at address 0 starts, and a2 = 1 after
# `boot -s`, else 0. Nothing here uses a2 for anything else, so without
# that command it is as reset left it. A disk it cannot boot
# from gets a line on the console saying why, and power off with exit
# status BOOT_FAILED, or the prompt again if there was one.
#
# It polls the devices rather than take their interrupts, so it leaves
# the interrupt controller, the trap CSRs and other harts as reset left
# them, and puts the block device's registers back as reset left them.
# Page 1 is its scratch: the line typed is kept there, block 0 lands
# there, and the scatter list is built there; the image may load over it.

        .equ  PAGE,         19683
        .equ  CONSOLE_OUT,  -19683
        .equ  CONSOLE_IN,   -19680
        .equ  CONSOLE_ROWS, -19677       # 0 when the size is not known
        .equ  TYPED,        -255873      # PENDING of source 1, console input
        .equ  POWER_OFF,    -39366
        .equ  RAM_SIZE,     -39363       # how many RAM pages: 1 to N
        .equ  MONOTONIC,    -39354       # seconds since the start; then
        .equ  MONO_NANOS,   3            # ... from there, nanoseconds past them
        .equ  HART_STATE,   -59061       # hart 0's STATE: negative if absent
        .equ  HART_SLOT,    27           # from one hart's slot to the next
        .equ  HART_MAX,     364          # harts are -364 to 364
        .equ  NET_LINK,     -314952      # +1 with a link attached

        .equ  DISK,         -275562      # the block device's centre
        .equ  D_BLOCKS,     -9
        .equ  D_BLOCK,      -6
        .equ  D_COUNT,      -3
        .equ  D_LIST,       0
        .equ  D_COMMAND,    3
        .equ  D_STATUS,     6
        .equ  D_ACK,        9
        .equ  BLOCK_READ,   1
        .equ  BLOCK_BUSY,   1

        .equ  SCRATCH,      PAGE - 9840  # page 1's first word
        .equ  RECORD,       PAGE - 9831  # block 0's word 3, once in page 1
        .equ  R_MAGIC,      0            # the record's words, from RECORD
        .equ  R_FIRST,      3            # the image's first block
        .equ  R_COUNT,      6            # ... how many blocks it has
        .equ  R_PAGE,       9            # ... the RAM page the first goes to
        .equ  R_ENTRY,      12           # ... and where to start it
        .equ  BOOT_MAGIC,   20261128     # a disk without it is not bootable
        .equ  LIST_MAX,     6561         # list words page 1 holds: a page of words
        .equ  BOOT_FAILED,  1            # the exit status when it cannot boot

        .equ  AUTOBOOT,     5000         # milliseconds to wait at the prompt
        .equ  POLL,         20000        # ticks between looks for a key: 20 ms live
        .equ  LINE,         PAGE         # the line typed, in page 1
        .equ  LINE_MAX,     72
        .equ  DIGITS_END,   PAGE + 100   # a number's digits end here

boot:
        li    s0, DISK
        li    s1, SCRATCH
        li    s7, 0                      # s7: 1 with someone at the prompt
        li    t0, CONSOLE_ROWS
        lw    t0, 0(t0)
        beqz  t0, load
        li    t0, TYPED
        lw    t0, 0(t0)
        bnez  t0, load

        li    s7, 1
        la    a0, banner
        call  puts
        call  now
        addi  s8, a0, AUTOBOOT           # s8: when to boot unasked, 0 never
prompt:
        la    a0, ask
        call  puts
        li    s6, LINE                   # s6: the end of what is typed
key:
        li    t0, TYPED
        lw    t0, 0(t0)
        bnez  t0, typed
        beqz  s8, 1f
        call  now
        bge   a0, s8, entered            # nobody typed: an empty line
1:      csrr  t1, time                   # sleep, rather than spin: wrs waits
        li    t0, POLL                   # for its deadline while it holds a
        add   t1, t1, t0                 # reservation, which sc then ends
        lr    t0, (s1)
        wrs   t1
        sc    t0, zero, (s1)
        j     key

typed:
        li    s8, 0                      # any key ends the countdown
        li    t0, CONSOLE_IN
        lw    a1, 0(t0)
        bltz  a1, closed
        li    s2, LINE
        li    t0, 10                     # Enter; a carriage return before it
        beq   a1, t0, entered            # is no more than another odd key
        li    t0, 8                      # Backspace, either way
        beq   a1, t0, rub
        li    t0, 127
        beq   a1, t0, rub
        li    t0, 21                     # Ctrl-U
        beq   a1, t0, rub_all
        li    t0, 32                     # other keys: printable ASCII only,
        blt   a1, t0, key                # which a tryte holds
        li    t0, 126
        bgt   a1, t0, key
        li    t0, LINE + LINE_MAX
        bge   s6, t0, key
        st    a1, 0(s6)
        addi  s6, s6, 1
        li    t0, CONSOLE_OUT
        sw    a1, 0(t0)
        j     key

rub:
        beq   s6, s2, key
        addi  s6, s6, -1
        la    a0, rubout
        call  puts
        j     key
rub_all:
        beq   s6, s2, key
        addi  s6, s6, -1
        la    a0, rubout
        call  puts
        j     rub_all

closed:                                  # nobody can answer now: boot, and
        li    s7, 0                      # power off if that fails; a line
        li    s6, LINE                   # without its Enter is no command
entered:
        li    s8, 0
        la    a0, newline
        call  puts
        li    s2, LINE
        li    t1, 32
1:      beq   s6, s2, load               # an empty line boots
        lt    t0, -1(s6)
        bne   t0, t1, 2f                 # spaces at the end say nothing
        addi  s6, s6, -1
        j     1b
2:      st    zero, 0(s6)

        la    s3, commands               # pairs of a name and where it goes
3:      lw    a1, 0(s3)
        beqz  a1, unknown
        mv    a0, s2
4:      lt    t0, 0(a0)
        lt    t1, 0(a1)
        bne   t0, t1, 5f
        beqz  t0, 6f
        addi  a0, a0, 1
        addi  a1, a1, 1
        j     4b
5:      addi  s3, s3, 6
        j     3b
6:      lw    t0, 3(s3)
        jalr  zero, 0(t0)

unknown:
        la    a0, not_known
        call  puts
        j     prompt

help:
        la    a0, help_text
        call  puts
        j     prompt

halt:
        li    t0, POWER_OFF
        sw    zero, 0(t0)

# machine: what the devices say of themselves.
machine:
        la    a0, memory
        call  puts
        li    a0, RAM_SIZE
        lw    a0, 0(a0)
        call  putn
        la    a0, pages
        call  puts

        li    a0, 0                      # the harts present
        li    t0, HART_STATE - HART_SLOT * HART_MAX
        li    t1, HART_STATE + HART_SLOT * HART_MAX
1:      lw    t2, 0(t0)
        bltz  t2, 2f
        addi  a0, a0, 1
2:      addi  t0, t0, HART_SLOT
        ble   t0, t1, 1b
        mv    s2, a0
        la    a0, harts
        call  puts
        mv    a0, s2
        call  putn

        la    a0, disk
        call  puts
        lw    a0, D_BLOCKS(s0)
        call  putn
        la    a0, net
        call  puts
        li    t0, NET_LINK
        lw    t0, 0(t0)
        la    a0, no_link
        beqz  t0, 3f
        la    a0, link
3:      call  puts
        j     prompt

single:
        li    a2, 1                      # for the image: single-user
load:
        lw    t0, D_BLOCKS(s0)
        la    a0, no_disk
        blez  t0, fail

        li    t0, 1                      # block 0 into page 1
        sw    t0, 0(s1)
        li    a0, 0
        li    a1, 1
        call  read

        li    s2, RECORD
        lw    t0, R_MAGIC(s2)
        li    t1, BOOT_MAGIC
        la    a0, no_record
        bne   t0, t1, fail
        lw    s3, R_FIRST(s2)
        lw    s4, R_COUNT(s2)
        lw    s5, R_PAGE(s2)
        lw    s6, R_ENTRY(s2)
        la    a0, bad_record
        blez  s4, fail                   # at least one block,
        li    t0, LIST_MAX
        bgt   s4, t0, fail               # no more than the list holds,
        blez  s5, fail                   # into RAM pages only,
        add   t0, s5, s4
        addi  t0, t0, -1                 # the last page
        li    t1, RAM_SIZE
        lw    t1, 0(t1)
        la    a0, too_big
        bgt   t0, t1, fail               # all of them on this machine

        beqz  s7, 1f                     # unattended, only the image speaks
        la    a0, booting
        call  puts
        mv    a0, s4
        call  putn
        la    a0, blocks_at
        call  puts
        mv    a0, s3
        call  putn
        la    a0, newline
        call  puts

1:
        mv    t0, s1                     # the list: pages s5, s5 + 1, ...
        mv    t1, s5
        mv    t2, s4
1:      sw    t1, 0(t0)
        addi  t0, t0, 3
        addi  t1, t1, 1
        addi  t2, t2, -1
        bgtz  t2, 1b
        mv    a0, s3
        mv    a1, s4
        call  read

        sw    zero, D_BLOCK(s0)          # the block device's registers as
        li    t0, 1                      # reset left them: BLOCK 0, COUNT 1,
        sw    t0, D_COUNT(s0)            # LIST 0
        sw    zero, D_LIST(s0)
        li    a0, 0
        jalr  zero, 0(s6)

# read: blocks a0 .. a0 + a1 - 1 into the pages the list at s1 names,
# waiting for the command to finish. Returns only if it succeeded.
read:
        sw    a0, D_BLOCK(s0)
        sw    a1, D_COUNT(s0)
        sw    s1, D_LIST(s0)
        li    t0, BLOCK_READ
        sw    t0, D_COMMAND(s0)
        li    t1, BLOCK_BUSY
1:      lw    t0, D_STATUS(s0)
        beq   t0, t1, 1b
        sw    zero, D_ACK(s0)
        la    a0, read_failed
        bnez  t0, fail                   # BLOCK_FAILED
        ret

# fail: print "boot: ", the message at a0 and a newline, then ask again,
# or power off with nobody there to ask.
fail:
        mv    s2, a0
        la    a0, prefix
        call  puts
        mv    a0, s2
        call  puts
        la    a0, newline
        call  puts
        li    a2, 0                      # `boot -s` was for this boot only
        bnez  s7, prompt
        li    t0, POWER_OFF
        li    t1, BOOT_FAILED
        sw    t1, 0(t0)

# now: a0 = milliseconds since the machine started. Not `time`, which a
# live console never moves past a deadline waited for: each of the many
# short waits would lose what the host overslept. (With --clock this is
# `time` all the same, and a live wait runs long.)
now:
        li    t0, MONOTONIC
        lw    a0, 0(t0)
        lw    t1, MONO_NANOS(t0)
        li    t0, 1000
        mul   a0, a0, t0
        li    t0, 1000000
        div   t1, t1, t0
        add   a0, a0, t1
        ret

# putn: print a0, 0 or more, in decimal.
putn:
        li    t0, DIGITS_END
        st    zero, 0(t0)
        li    t1, 10
1:      rem   t2, a0, t1
        addi  t2, t2, 48                 # '0'
        addi  t0, t0, -1
        st    t2, 0(t0)
        div   a0, a0, t1
        bnez  a0, 1b
        mv    a0, t0                     # and on into puts

# puts: print the string at a0.
puts:
        li    t1, CONSOLE_OUT
1:      lt    t2, 0(a0)
        beqz  t2, 2f
        sw    t2, 0(t1)
        addi  a0, a0, 1
        j     1b
2:      ret

        .align 1
commands:
        .word c_boot, load, c_single, single, c_machine, machine, c_help, help, c_halt, halt, 0
c_boot:      .string "boot"
c_single:    .string "boot -s"
c_machine:   .string "machine"
c_help:      .string "help"
c_halt:      .string "halt"

banner:      .string ">> Detrytus BOOT 1.0\n"
ask:         .string "boot> "
rubout:      .tryte 8, 32, 8, 0        # back, a space over it, back
newline:     .string "\n"
not_known:   .string "unknown command; help lists them\n"
help_text:   .ascii  "boot     load the image on the disk and start it (or just Enter)\n"
             .ascii  "boot -s  the same, single-user if the image knows how\n"
             .ascii  "machine  what this machine has\n"
             .ascii  "help     this list\n"
             .string "halt     power off\n"
memory:      .string "memory: "
pages:       .string " pages\n"
harts:       .string "harts: "
disk:        .string "\ndisk0: "
net:         .string " blocks\nnet0: "
link:        .string "link up\n"
no_link:     .string "no link\n"
booting:     .string "booting disk0: "
blocks_at:   .string " blocks at "

prefix:      .string "boot: "
no_disk:     .string "no disk"
read_failed: .string "reading the disk failed"
no_record:   .string "no boot record in block 0"
bad_record:  .string "the boot record is not valid"
too_big:     .string "the image does not fit in RAM"
