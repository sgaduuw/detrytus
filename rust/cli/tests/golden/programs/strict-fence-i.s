# Hart 0 copies "a0 = 1; return" into RAM and calls it, then starts the other hart,
# which stores "a0 = 20" over the copy. Hart 0 calls it again without a
# fence, then after fence.i, and exits with the sum of what it got.
# A hart keeps what it decoded until its own fence.i under --strict-fence-i
# (1 + 1 + 20 = 22); without it the store shows at once (1 + 20 + 20 = 41).
        .equ  CODE, 19683
        .equ  FLAG, 19683 + 30
start:  li    s2, CODE
        la    t0, one
        lw    t1, 0(t0)
        sw    t1, 0(s2)
        lw    t1, 3(t0)
        sw    t1, 3(s2)
        fence.i
        jalr  ra, 0(s2)             # decodes the copy: a0 = 1
        mv    s1, a0
        li    s0, -59049 - 27           # hart -1, the second of --harts 2
        la    t0, second
        sw    t0, -9(s0)
        li    t0, 1
        sw    t0, -3(s0)
        li    s3, FLAG
wait:   lw    t0, 0(s3)
        beqz  t0, wait
        jalr  ra, 0(s2)             # no fence: strict keeps a0 = 1
        add   s1, s1, a0
        fence.i
        jalr  ra, 0(s2)             # a0 = 20
        add   s1, s1, a0
        li    t6, -39366
        sw    s1, 0(t6)
second: li    s2, CODE
        la    t0, twenty
        lw    t1, 0(t0)
        sw    t1, 0(s2)
        li    t0, 1
        li    s3, FLAG
        sw    t0, 0(s3)
spin:   j     spin
one:    addi  a0, zero, 1
        ret
twenty: addi  a0, zero, 20
