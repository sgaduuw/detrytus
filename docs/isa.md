# detrytus ISA

Version 0.19, **draft**. Everything here may change until the emulator
has run real programs against it. Sections marked *sketch* record a
direction, not a rule.

detrytus is a balanced-ternary instruction set in the spirit of the
Soviet Setun (1958) and Setun-70 (1970), rebuilt around what a modern
core offers an operating system: a load/store RISC design with
position-independent code, three privilege rings with trap delegation,
paged virtual memory, a timer, any number of harts up to the platform's
limit (hot-pluggable), a weak memory model with acquire/release atomics,
floating point, cache control and an entropy source. Where
ternary lets a feature be simpler than its binary equivalent, the spec
takes the simpler form and says so.

It is designed to host its own operating system. It is not designed to
run C-era binary software such as Linux, whose language and kernel
assume binary integers and 8-bit bytes throughout.

## 1. Notation

A **trit** takes one of three values: −1, 0, +1, written `-`, `0`, `+`.

A sequence of trits is written most significant first. In assembly a
balanced-ternary literal carries the prefix `0t`, the way `0b` marks
binary: `0t+0-` is 9 − 1 = 8. Decimal literals are also accepted and
are the default in this document.

Trit positions are numbered from 0 at the least significant end. `x[i]`
is trit `i` of `x`; `x[j:i]` is the field from trit `j` down to trit `i`
inclusive. A field is read as a balanced number in its own right, so a
field's value can be negative.

`wrap(x)` reduces an integer into the 27-trit word range by arithmetic
modulo 3²⁷, choosing the representative in
[−3,812,798,742,493, +3,812,798,742,493].

`Hn` is `(3ⁿ − 1) / 2`, the largest value an `n`-trit field holds.

## 2. Why balanced ternary changes the design

The rest of the spec leans on these properties.

- **No sign bit, no unsigned types.** The sign of a number is the sign
  of its most significant nonzero trit. There is exactly one kind of
  integer: no unsigned compares, no unsigned multiplies, no zero-extend
  versus sign-extend loads.
- **Negation is tritwise inversion.** Flipping every trit negates the
  value, so `not` and `neg` are the same operation and the range is
  symmetric: there is no most-negative number that cannot be negated,
  and no negative zero in either integers or floats.
- **Truncation rounds to nearest.** Dropping low trits leaves the
  nearest integer to the exact quotient. A right shift is therefore a
  correctly rounded division by a power of three.
- **Comparison never overflows.** Ordering is lexicographic on trits,
  most significant first, with `-` < `0` < `+`. A compare needs no
  subtraction.
- **A compare has three outcomes**, and the outcome is itself a value:
  it can be stored, branched on three ways, or used to select.
- **Fields split without carries.** Any integer is uniquely
  `hi × 3ⁿ + lo` with `lo` in the n-trit balanced range. Constants build
  from an upper and a lower immediate with no rounding fix-up, and an
  address splits into page number and offset just by cutting its trits.
- **Everything is centred.** Because fields are signed, a page, a word
  or a table is naturally centred on its base address rather than
  starting at it (section 5). This looks odd at first and removes every
  offset adjustment from address arithmetic.

The costs are real. Halving is not a shift, so algorithms built on
powers of two (binary search midpoints, buddy allocators, hash masks)
pay for a division or are redesigned around thirds. And everything
outside the core speaks binary: section 11 covers how detrytus talks to
it.

## 3. Data types

| Unit  | Trits | Range                         | Approx. binary equivalent |
|-------|-------|-------------------------------|---------------------------|
| trit  | 1     | −1 .. +1                      | 1.58 bits                 |
| tryte | 9     | ±9,841                        | 14.3 bits                 |
| word  | 27    | ±3,812,798,742,493            | 42.8 bits                 |
| float | 27    | about 10^±173, 9.5 digits      | between binary32 and binary64 |

The word is three trytes. Keeping every size a power of three keeps
every field boundary clean. A 27-trit address space is about 7.6 × 10¹²
trytes, roughly 13 TB of binary-equivalent storage, which is ample for
this project; open question 1 records the alternative.

## 4. Programmer-visible state

### 4.1 Registers

There are 27 general-purpose registers, each one word, named by a
balanced 3-trit index from −13 to +13: `r-13` .. `r-1`, `r0`, `r1` ..
`r13`. `r0` always reads as zero and ignores writes.

Integers and floats share this register file. There is no separate
floating-point register file, which keeps context switches small: a
microkernel saves 26 words and `pc`, nothing more.

The program counter `pc` is a separate word register. It holds a
multiple of 3, or one more than a multiple of 3 when it points at the
second slot of a compressed bundle (6.1).

### 4.2 Calling convention

| Register       | ABI name     | Role                         | Saved by |
|----------------|--------------|------------------------------|----------|
| `r0`           | `zero`       | constant zero                |          |
| `r1`..`r6`     | `a0`..`a5`   | arguments; `a0` returns      | caller   |
| `r7`..`r13`    | `t0`..`t6`   | temporaries                  | caller   |
| `r-1`..`r-9`   | `s0`..`s8`   | saved; `s0` is the frame pointer | callee |
| `r-10`         | `gp`         | global pointer               |          |
| `r-11`         | `tp`         | thread pointer (TLS)         |          |
| `r-12`         | `ra`         | return address               | caller   |
| `r-13`         | `sp`         | stack pointer                | callee   |

Positive registers are scratch; negative ones survive a call. The stack
grows toward negative addresses.

**The global pointer.** `gp` points into a program's data, so that one
`addi rd, gp, imm` forms the address of any global within ±21,523,360
trytes of it, and one `lw` or `sw` reaches the global itself: what
otherwise takes an `auipc` pair (7.7). A program sets `gp` once, before
it first uses it, with a pc-relative `auipc` + `addi`, and never changes
it after, so no function saves it. A trap handler that wants a `gp` of
its own saves the interrupted one first and puts it back before `tret`.
Where `gp` points is the program's choice: next to the globals it uses
most, since `c.lagp`, `c.lwgp` and `c.swgp` (6.1) reach ±363 trytes
of it, a word at a time. A boolean is a trit: `+` true, `-`
false, and `0` where a three-valued result needs "unknown".

## 5. Memory

### 5.1 Addressing

Memory is tryte-addressable. An address is a word, so addresses are
signed and run from −H27 to +H27, centred on 0. Address arithmetic wraps
like all integer arithmetic, so the address space is a ring of 3²⁷
trytes: one step past +H27 is −H27, and no address is the first or the
last.

### 5.2 Centred layout

An aligned unit of 3ᵏ trytes is centred on its address. Its address
must be a multiple of 3ᵏ, which in balanced ternary is exactly "the low
`k` trits of the address are 0", and the unit covers the address and
H`k` trytes on each side.

| Unit        | Trytes | Aligned to | Covers, for address `a`      |
|-------------|--------|------------|------------------------------|
| word        | 3      | 3          | `a−1` .. `a+1`               |
| cache line  | 27     | 27         | `a−13` .. `a+13`             |
| page        | 19,683 | 3⁹         | `a−9841` .. `a+9841`         |

This is what splitting balanced trits gives without help: the low `k`
trits of any address are a signed offset from the nearest multiple of
3ᵏ. Under a start-based layout a page centred on its offsets would need
an adjustment on every translation, and the last word of a page would
straddle the next one.

Centring and the ring fit together. Because 3²⁷ is a multiple of every
unit size, centred units tile the ring exactly and none of them
straddles the seam between +H27 and −H27. Under a start-based layout the
word at the highest aligned address, H27 − 1, would cover H27 − 1 and
H27 and then wrap round to −H27.

Centring decides which trytes make up a unit; byte order decides their
order inside it. A word is stored low trits first: tryte `a−1` holds
trits 8..0, `a` holds 17..9, and `a+1` holds 26..18. Significance grows
with address, the ternary form of little-endian.

A misaligned word access traps (cause +2). Branch targets are always
aligned words, and branch offsets count words. Fetching from a `pc`
whose low trit is `-` traps as a misaligned access, with `tval` = `pc`.

### 5.3 Physical address map

The sign of the physical page number (the physical address with its
low 9 trits cut off) selects one of three regions:

| Page number | Region |
|-------------|--------|
| positive    | RAM: cacheable, weakly ordered |
| zero        | boot page: reset firmware, readable and executable |
| negative    | MMIO: uncached, strongly ordered, no execution |

Deciding whether an access is memory or a device is a single trit test,
with no attribute table. Accessing an address that holds nothing traps
(cause +3).

### 5.4 Reset

On reset hart 0 starts with `pc` 0, inside the boot page. All registers
are 0, the current ring is +1, interrupts are disabled and translation
is off. The all-zero word is an illegal instruction (opcode 0), so
execution that runs into zeroed memory traps instead of sliding.

Every other hart present at reset starts *stopped*: it runs nothing
until a running hart starts it through the platform's hart controller
(5.6), at an address and with an argument of that hart's choosing, in
the same state as hart 0 at reset. Hart 0 is always present. Firmware
therefore needs no code to park secondary harts, and a hart plugged in
later behaves exactly like one that was present but not yet started.

### 5.5 Memory model

The memory model is weak, modelled on RISC-V's RVWMO and simplified
where RVWMO's extra freedom buys little: loads from the same address are
always ordered, and only three plain kinds of dependency carry order.

**Definitions.** A memory operation is a load, a store, or both at once
(an AMO, or an `sc` that succeeds), on a set of trytes. Program order is
the order of one hart's operations. An execution is legal when a
**global memory order** exists: one total order over every memory
operation of every hart and every device access to RAM, satisfying the
rules below.

**Device accesses.** A device's reads and writes of RAM for a command
are memory operations in global memory order, so the load value axiom
says what its reads see. A read it makes when the command is given (a
block command's scatter list, a frame to send) comes right after the
store that gave the command, before any operation the rules below order
after that store. Its other accesses for the command (a block command's
pages, a received frame) come after the store that gave the command and
before every read of its registers or interrupt claim that shows the
command done. Each of these accesses is single-copy atomic per tryte, as
a block operation's are (7.14).

**Preserved program order.** If `a` comes before `b` in program order,
`a` also comes before `b` in the global memory order when any of these
holds:

1. **Same address:** `a` and `b` share a tryte, and `b` is a store, or
   both are loads.
2. **Fence:** a `fence` lies between them, with `a` in its `pred` set
   and `b` in its `succ` set.
3. **Acquire:** `a` carries `aq`.
4. **Release:** `b` carries `rl`.
5. **Release then acquire:** `a` carries `rl` and `b` carries `aq`, which
   makes annotated operations sequentially consistent with each other.
6. **Reservation:** `a` is an `lr` and `b` is the `sc` paired with it.
7. **Dependency:** `b`'s address is computed from the value `a`
   loaded; or `b` is a store whose data is computed from it; or `b` is
   a store after a branch whose condition is computed from it.
8. **Device order:** `a` and `b` both access MMIO.

**Axioms.**

- **Load value.** A load of a tryte returns the value written by the
  latest store to that tryte, taking the latest in global memory order
  among the stores that precede the load in global memory order or in
  its own hart's program order. A hart therefore sees its own stores at
  once, and other harts see a store at a single point. With no such
  store the value is 0.
- **Atomicity.** An AMO is a single operation. For an `sc` that
  succeeds, no store from another hart or a device to the reserved
  word falls between the `lr` and the `sc` in global memory order.
- **Progress.** No store is delayed forever: each one precedes all but
  finitely many operations in global memory order.

Aligned words and single trytes are single-copy atomic, and a word
access is always aligned (a misaligned one traps, 5.2). A binary load
or store (7.8) is two or four tryte accesses, each single-copy atomic;
they are not atomic together. `lwm` and `swm` are one word access per
register, not atomic as a whole. A block operation (7.14) is
single-copy atomic per tryte only, whatever its unit: another hart may
see some trytes of a unit written and not others, and a word that
`wsum` reads may mix trytes from before and after another hart's store
to it. Until 0.17 `wsum` read each word as one access.

Instruction fetch and page-table walks are separate observers. Fetch is
guaranteed to see a store, by any hart or device, only after a `fence.i`
that the store is ordered before (7.12), and walks are guaranteed to see
a store only after a `fence.vm` that the store is ordered before, in the
same sense, with one exception. A single-copy atomic word store (such as
`sw`, `swm`, an AMO, `cas` or an `sc` that succeeds) that makes valid a
page-table entry whose `V` trit was 0, at any level, needs no fence:
only finitely many of each hart's walks miss it, and once a walk on a
hart has seen it, that hart's later walks see it or a later store to the
entry. A walk's read of such an entry, once it sees the store, acts as a
load placed after the store in global memory order. The walk's later
reads, of the table the entry points to and below, and the walking
hart's loads and stores through the translation it finds, come after
that read, as if by a dependency (rule 7); the load value axiom then has
them see each store that precedes the entry's, or a later one to the
same trytes. So stores ordered before the entry's, by `fence w, w` or by
the entry's store carrying `rl` (rule 4), are published with it: a table
the entry points to, and a page it maps. A page a device filled is
ordered by `rl` too, or by `fence wi, w` after the read that shows the
command done (9.7). Fetch through the translation is not covered: it
still needs `fence.i` (7.12). Until 0.19 that store too needed
`fence.vm`.

Sequential consistency is one legal outcome, so an emulator that runs
harts one instruction at a time with no store buffering conforms
without further work. detrytus's rounds mode is such an emulator
(platform.md, Rounds and parallel mode): it is sequentially consistent,
which the ISA does not promise. Its parallel mode (`run --threads`) gives only
what this section says (with one known shortfall, platform.md
Reservations), so software needs every `fence` and `aq` or
`rl` the rules above call for, even where rounds mode runs it correctly
without them.

### 5.6 Multiple harts

A machine has one or more **harts** (hardware threads), each with its
own `pc`, registers, CSRs (both trap banks included), current ring, TLB
and `lr` reservation. They share everything else: all of physical
memory, which is coherent between them under the memory model above;
the devices; and one clock, the `time` CSR (8.2), which reads the same
on every hart. Each hart compares it against its own `timecmp`
registers (8.4), so each has its own timer interrupt.

**Numbering.** A hart's number, read from `hartid`, is balanced and
names its place in a tree of threes: the lowest trit is its position
within a triad (−1, 0, +1), the next trit the triad's position within a
group of nine, and so on up. A machine of 9 harts numbers them −4 to +4;
one of 27, −13 to +13. Hart 0, the middle of the middle triad at every
level, is the boot hart. Numbers are fixed slots, so a machine need not
fill them: with hot-plug, gaps are normal, and software must not assume
that harts −n..n all exist. Hardware may share caches within a triad
and connect triads as a ternary tree; the numbering follows such a
layout naturally, but the ISA does not require one. The platform sets
the largest number of harts (the reference platform allows 729, hart
numbers −364..+364).

**Starting, stopping, hot-plug.** A hart is *absent*, *stopped* or
*running*. A running hart starts a stopped one, at an entry address and
with one argument, through the platform's hart controller
(`platform.md`); the new hart begins in the reset state of 5.4 with
`a0` holding the argument. A hart stops only itself, which makes
removal cooperative: the kernel moves work off a hart, then the hart
stops, and only a stopped hart may be removed. A stopped hart holds no
state: its registers, TLB, reservation and pending messages are gone.
Harts may be added or removed while the machine runs; the controller
announces either with an external interrupt.

**Per-hart storage.** There is no hart-private memory: one address
means the same location on every hart. Software keeps per-hart data (a
stack, a trap save area, scheduler state) in ordinary RAM and reaches it
through `hartid`, the `scratch` CSRs (a trap handler swaps its area's
address in with `csrrw`), the `tp` register by convention, or the
argument it was started with.

**Signals and messages.** Each hart has a small mailbox in the hart
controller. One store to another hart's mailbox queues a word, 0 or
more, for it and
raises its software interrupt (cause −3), which stays pending while the
mailbox holds messages. A sender can address one hart, or every running
hart in a subtree of the numbering (all harts that agree with a number
except in its lowest `k` trits). Larger payloads go in shared RAM, with
the message saying where; the sender orders the two with `fence w, o`
between filling the buffer and sending, and the receiver with
`fence i, r` between taking the message and reading the buffer.

**Remote flushes.** `fence.vm` and `fence.i` act on the hart that runs
them. A kernel that changes a translation other harts may hold, or code
they may run, signals them and has each run the fence itself: the
usual shootdown. A stopped hart holds nothing to flush.

## 6. Instruction encoding

Every instruction is one 27-trit word. The opcode sits in the low five
trits, giving 243 major opcodes, numbered −121..+121. Opcode 0 is
permanently illegal. Each instruction has its own major opcode, so
decode is a single table lookup with no secondary function field.

Register fields keep the same position in every format that has them,
so the register file can be read before the format is known.

```
trit:  26 ........... 17 | 16 14 | 13 11 | 10  8 | 7   5 | 4   0
R      fn[10]            | rs3   | rs2   | rs1   | rd    | op
I      imm[16] ......................... | rs1   | rd    | op
S      imm[16] ......................... | rs1   | rs2   | op
B      off[13] ............... | rs2     | rs1   | h c c | op
T      offP[8] ..... | offN[8] .....     | rs1   | 0 0 h | op
U      imm[19] ................................  | rd    | op
J      off[19] ................................  | rd    | op
```

| Format | Fields |
|--------|--------|
| R | `rd`, `rs1`, `rs2`, `rs3`, `fn` (10 trits) |
| I | `rd`, `rs1`, `imm` (16 trits, ±21,523,360) |
| S | `rs2` (in the `rd` slot), `rs1`, `imm` (16 trits) |
| B | `cond` (trits 6..5), hint `h` (trit 7), `rs1`, `rs2`, `off` (13 trits, ±797,161 instructions) |
| T | hint `h` (trit 5), trits 7..6 zero, `rs1`, `offN`, `offP` (8 trits each, ±3,280 instructions) |
| U | `rd`, `imm` (19 trits) |
| J | `rd`, `off` (19 trits, ±581,130,733 instructions) |

Unused register fields must name `r0`, and unused `fn` or `imm` trits
must be 0. Anything else is an illegal instruction, which keeps that
encoding space free for later extensions.

Branch and jump targets are `pc + 3 × off`, relative to the address of
the branch itself.

### 6.1 Compressed bundles

A word whose opcode is +121 (`0t+++++`) is a **bundle**: two 11-trit
compressed instructions in place of one full instruction. Slot A is
trits 15..5 and runs first; slot B is trits 26..16. Every compressed
instruction expands to exactly one full instruction, so bundles add
density, not behaviour, and a decoder expands them before execution.

A compressed register field is 3 trits, so it reaches all 27 registers.
RISC-V's compressed forms reach only 8.

**Addressing.** Slot A's `pc` is the bundle's address `a`; slot B's is
`a + 1`. This uses the low trit of `pc`, which full instructions leave
at 0: `+` names slot B, and `-` is reserved. After slot B, execution
continues at `a + 3`. A taken branch in slot A skips slot B. Branch and
jump targets are always word addresses; slot B is entered only by
falling through, by `jalr` to a saved return address, or by `tret` after
a trap in slot B. An unused slot holds `c.nop`. Compressed branch
offsets are relative to the bundle's address, whichever slot holds them.

**The next instruction.** After slot A it is `a + 1`; after slot B,
`a + 3`. This is the address `c.jal` and `c.jalr` link and a `c.sys`
handler resumes at (7.10, 8.4).

**Traps in a bundle.** `tpc` is the slot's own address, so a `tret`
resumes the slot that trapped. An illegal slot (op 0, or a reserved op
or `f`) traps with cause +1 and `tval` = the whole bundle word; `tpc`'s
low trit says which slot it was. A `pc` whose low trit is `+` must point
into a bundle: if the word at `pc − 1` is not one, the fetch traps with
cause +1 and `tval` = that word.

```
trit:  10 9 | 8   6 | 5   3 | 2   0
CR     f[2] | rs    | rd    | op
CI     imm[5]       | rd    | op       imm: ±121
CJ     off[8]               | op       off: ±3,280 words
```

| Op | Format | Compressed | Expands to |
|----|--------|-----------|------------|
| 0  |    | (illegal; an all-zero slot traps) | |
| 1  | CR | `c.mv` (f 0), `c.add` (+1), `c.sub` (−1), `c.cmp` (+2), `c.mul` (−2), `c.min` (+3), `c.max` (−3), `c.tmin` (+4), `c.tmax` (−4) `rd, rs` | `addi rd, rs, 0`; otherwise the op as `rd = rd op rs` |
| 2  | CR | `c.lw` (f 0), `c.sw` (+1), `c.lt` (−1), `c.st` (+2) `rd, (rs)` | `lw rd, 0(rs)` etc.; for stores `rd` is the source |
| 3  | CR | `c.jr rs` (f 0), `c.jalr rs` (+1), `c.sys` (−1), `c.tret` (+2) | `jalr r0, 0(rs)`; `jalr ra, 0(rs)`; `sys`; `tret`, with `rs` and `rd` r0 |
| 4  | CI | `c.addi rd, imm` | `addi rd, rd, imm`; with `rd = r0` and `imm = 0` this is `c.nop` |
| 5  | CI | `c.li rd, imm` | `addi rd, r0, imm` |
| 6  | CI | `c.shi rd, imm` | `shi rd, rd, imm` |
| 7  | CI | `c.cmpi rd, imm` | `cmpi rd, rd, imm` |
| 8  | CI | `c.lwsp rd, imm` | `lw rd, 3·imm(sp)` |
| 9  | CI | `c.swsp rd, imm` | `sw rd, 3·imm(sp)` |
| 10 | CI | `c.beqz rd, imm` | `beq rd, r0, imm` |
| 11 | CI | `c.bnez rd, imm` | `bne rd, r0, imm` |
| 12 | CJ | `c.j off` | `jal r0, off` |
| 13 | CJ | `c.jal off` | `jal ra, off` |
| −1 | CR | `c.beq rd, rs, f` | `beq rd, rs, f` |
| −2 | CR | `c.bne rd, rs, f` | `bne rd, rs, f` |
| −3 | CR | `c.blt rd, rs, f` | `blt rd, rs, f` |
| −4 | CR | `c.ble rd, rs, f` | `ble rd, rs, f` |
| −5 | CI | `c.lip rd, imm` | `addi rd, r0, imm × 19,683`: a page address |
| −6 | CI | `c.lagp rd, imm` | `addi rd, gp, 3·imm`: a global's address (4.2) |
| −7 | CI | `c.lwgp rd, imm` | `lw rd, 3·imm(gp)`: a global's value |
| −8 | CI | `c.swgp rd, imm` | `sw rd, 3·imm(gp)` |

`c.jr ra` is `ret`. Unlisted opcodes and `f` values are reserved.

The two-register branches (−1 to −4) use `f` as their offset, ±4
words, which is the reach of a loop's closing branch. `bgt` and `bge`
are `blt` and `ble` with the registers swapped, so they need no forms
of their own. Compressed branches carry no hint.

The table was set against measured code (`detrytus asm --mix` and
`run --mix`): trylobite's kernel and programs, and its test suite.
Calls, loop branches, system calls and page addresses had no form in
the first table and were among the most frequent instructions without
one. With them, 64% of trylobite's instructions have a compressed form
(51% before), and pairing neighbours into bundles would save 21% of its
words (13% before). Forms that trylobite never uses (`c.shi`,
`c.cmpi`, `c.jalr`, `c.sub`, `c.cmp`, the min and max forms) stay
while one hand-written kernel is the only measure.

`c.lagp`, `c.lwgp` and `c.swgp` came with the `gp` convention (4.2),
which makes `la` one `addi` from `gp` and a global one load or store.
Putting trylobite's kernel globals and each program's data within their
reach takes its code from 977 words to 880 (910 with `gp` but no
compressed form, 886 with `c.lagp` alone). Globals are words, so their
offsets count words; a string `c.lagp` should reach can be aligned.

## 7. Instructions

There is one profile: every instruction in this section is mandatory.
Optional extensions fragment software, and a single-implementation
project gains nothing from them. The vector extension (12.1) is the
one planned exception.

All integer results pass through `wrap`.

### 7.1 Integer arithmetic (R)

| Op | Mnemonic | Semantics |
|----|----------|-----------|
| 1  | `add rd, rs1, rs2`  | `rs1 + rs2` |
| 2  | `sub rd, rs1, rs2`  | `rs1 − rs2` |
| 3  | `mul rd, rs1, rs2`  | low word of the 54-trit product |
| 4  | `mulh rd, rs1, rs2` | high word of the 54-trit product |
| 5  | `div rd, rs1, rs2`  | quotient truncated toward zero |
| 6  | `rem rd, rs1, rs2`  | remainder of `div`, with the sign of `rs1` |
| 7  | `divr rd, rs1, rs2` | quotient rounded to nearest, ties toward zero |
| 8  | `remr rd, rs1, rs2` | remainder of `divr`, at most half of `rs2` in magnitude |

The 54-trit product splits uniquely as `hi × 3²⁷ + lo`, so one `mulh`
does what RISC-V needs `mulh`, `mulhu` and `mulhsu` for.

`div`/`rem` give C's familiar semantics. `divr`/`remr` are the
ternary-native pair: the remainder lands in the balanced range, the
way a right shift does. Division cannot overflow, since the range is
symmetric. Division by zero traps with cause +10 (8.5) and leaves `rd`
unchanged. As for an illegal instruction, `tpc` is its address and
`tval` the instruction word (no compressed form divides), and `edeleg`
can send it to ring 0 like any other cause (8.3). A missing check in
software then fails loudly instead of giving a plausible number. Until
0.16 it did not trap: the quotient was 0 and the remainder `rs1`.

### 7.2 Compare, select, min/max (R)

| Op | Mnemonic | Semantics |
|----|----------|-----------|
| 9  | `cmp rd, rs1, rs2`      | `sign(rs1 − rs2)`, computed without overflow |
| 10 | `min rd, rs1, rs2`      | numeric minimum |
| 11 | `max rd, rs1, rs2`      | numeric maximum |
| 12 | `abs rd, rs1`           | magnitude (`rs2` must be `r0`) |
| 13 | `sel rd, rs1, rs2, rs3` | `rs2` if `rs1 < 0`, `0` if `rs1 = 0`, `rs3` if `rs1 > 0` |

With booleans as trits, `sel` is an ordinary select (false picks `rs2`,
true picks `rs3`), and an unknown condition yields 0. It reads three
registers, never four.

### 7.3 Shifts and trit fields (R, I)

| Op | Mnemonic | Format | Semantics |
|----|----------|--------|-----------|
| 14 | `sh rd, rs1, rs2`    | R | shift left by `rs2` trits; a negative `rs2` shifts right |
| 15 | `rot rd, rs1, rs2`   | R | rotate left by `rs2` trits, taken modulo 27 |
| 30 | `shi rd, rs1, imm`   | I | `sh` by an immediate |
| 31 | `roti rd, rs1, imm`  | I | `rot` by an immediate |
| 32 | `tex rd, rs1, pos, len` | I | `rd = rs1[pos+len−1 : pos]`, as a balanced value |
| 33 | `tins rd, rs1, pos, len` | I | `rd[pos+len−1 : pos] = rs1[len−1 : 0]`; other trits of `rd` keep their value |

A left shift by `n` is `wrap(rs1 × 3ⁿ)`. A right shift by `n` drops the
low `n` trits, which is `rs1 / 3ⁿ` rounded to nearest; ties cannot occur
because 3ⁿ is odd. Shifts of 27 or more trits give 0. One signed shift
replaces the usual three (left, logical right, arithmetic right).

For `tex` and `tins`, `pos` is `imm[3:0]` and `len` is `imm[7:4]`, with
`0 ≤ pos`, `1 ≤ len` and `pos + len ≤ 27`. They are the tools for
packing fields such as page-table entries.

### 7.4 Trit counting (R)

All take `rs2 = r0`.

| Op | Mnemonic | Semantics |
|----|----------|-----------|
| 16 | `lzt rd, rs1` | number of leading zero trits (27 for zero) |
| 17 | `tzt rd, rs1` | number of trailing zero trits (27 for zero): the power of 3 dividing `rs1` |
| 18 | `nzt rd, rs1` | number of nonzero trits |

These are the ternary counterparts of `clz`, `ctz` and `popcount`.

### 7.5 Tritwise logic (R)

| Op | Mnemonic | Semantics |
|----|----------|-----------|
| 19 | `tlut rd, rs1, rs2, table` | for each trit `i`: `rd[i] = table[3·(rs1[i]+1) + (rs2[i]+1)]` |

`table` is a 9-trit truth table held in `fn[8:0]` (`fn[9]` must be 0).
Entry `k` is the output for the input pair
`(a, b) = (k div 3 − 1, k mod 3 − 1)`, so entry 0 is `(-,-)` and entry 8
is `(+,+)`. One instruction expresses all 19,683 two-input trit
functions, the way AVX-512's `vpternlog` covers every three-input
boolean function.

The assembler names the common tables:

| Pseudo  | Function | Table (decimal) | Table (`0t`, entry 8 first) |
|---------|----------|-----------------|------------------------------|
| `tmin`  | Kleene AND, `min(a, b)`           | 5792  | `0t+0-00----` |
| `tmax`  | Kleene OR, `max(a, b)`            | 9728  | `0t++++00+0-` |
| `tmul`  | `a × b` (the ternary XNOR)        | 5824  | `0t+0-000-0+` |
| `tsum`  | `a + b` modulo 3, no carry        | −4160 | `0t-+0+0-0-+` |
| `tcons` | consensus: `a` if `a = b`, else 0 | 6560  | `0t+0000000-` |
| `tany`  | accept-anything: `sign(a + b)`    | 8960  | `0t++0+0-0--` |

Unary functions use `rs2 = r0`, so only entries 1, 4 and 7 matter. The
pseudo `tmap rd, rs, f` takes any of the 27 unary trit functions; for
example `tabs` (9490) maps every trit to its magnitude. Negation is
arithmetic `neg`.

Kleene logic gives a natural "unknown". A word can carry
true/false/unknown in each of its 27 trits, the shape of SQL `NULL`
semantics or an initialised/uninitialised shadow map, and `tmin`/`tmax`
propagate the unknowns correctly.

### 7.6 Binary operations (R)

| Op | Mnemonic | Semantics |
|----|----------|-----------|
| 20 | `band rd, rs1, rs2` | bitwise AND of the two's-complement forms |
| 21 | `bor rd, rs1, rs2`  | bitwise OR |
| 22 | `bxor rd, rs1, rs2` | bitwise XOR |
| 23 | `bsh rd, rs1, rs2`  | shift left by `rs2` bits; negative shifts right, rounding toward −∞ |

These treat each operand as an integer in infinite-precision two's
complement and wrap the result. They exist for the binary world:
checksums, CRCs, hash functions, network headers and cryptography
specified in bits. Ternary code has no need of them.

### 7.7 Immediates and PC-relative addressing (I, U)

| Op | Mnemonic | Format | Semantics |
|----|----------|--------|-----------|
| 34 | `addi rd, rs1, imm` | I | `rs1 + imm` |
| 35 | `cmpi rd, rs1, imm` | I | `sign(rs1 − imm)` |
| 36 | `lui rd, imm`       | U | `imm × 3⁸` |
| 37 | `auipc rd, imm`     | U | `pc + imm × 3⁸` |

`lui` + `addi` builds any constant, and `auipc` + `addi` or `auipc` + a
load reaches any address relative to `pc`, with the low 8 trits in the
second instruction and no carry correction (section 2). `auipc` is what
makes position-independent code and relocatable kernels practical.
With `gp` set (4.2), `addi rd, gp, imm` and a load or store from `gp`
reach a global in one instruction.

### 7.8 Loads and stores (I, S, R)

| Op | Mnemonic | Format | Semantics |
|----|----------|--------|-----------|
| −1 | `lt rd, imm(rs1)`  | I | load the tryte at `rs1 + imm`; upper trits are 0 |
| −2 | `lw rd, imm(rs1)`  | I | load the aligned word at `rs1 + imm` |
| −3 | `st rs2, imm(rs1)` | S | store trits 8..0 of `rs2` to the tryte at `rs1 + imm` |
| −4 | `sw rs2, imm(rs1)` | S | store `rs2` to the aligned word at `rs1 + imm` |
| −5 | `bld rd, imm(rs1)`  | I | load a 32-bit binary value from the 4 trytes at `rs1 + imm` |
| −6 | `blds rd, imm(rs1)` | I | as `bld`, the top byte taken as signed |
| −7 | `bst rs2, imm(rs1)` | S | store `rs2` mod 2³² as 4 bytes at `rs1 + imm` |
| −16 | `bldn rd, imm(rs1)`  | I | load a 32-bit binary value from 4 trytes, most significant first |
| −17 | `bldnh rd, imm(rs1)` | I | load a 16-bit binary value from 2 trytes, most significant first |
| −18 | `bstn rs2, imm(rs1)`  | S | store `rs2` mod 2³² as 4 bytes, most significant first |
| −19 | `bstnh rs2, imm(rs1)` | S | store `rs2` mod 2¹⁶ as 2 bytes, most significant first |
| −43 | `lwm rd, rs2, (rs1)` | R | load registers `rd` to `rs2` from consecutive words at `rs1` |
| −44 | `swm rd, rs2, (rs1)` | R | store registers `rd` to `rs2` to consecutive words at `rs1` |

Filling with zero trits preserves the value, so one tryte load does the
work of a signed and an unsigned pair.

**Binary loads and stores.** `bld`, `blds` and `bst` keep a 32-bit
binary integer in memory as 4 bytes, one a tryte, least significant
first, which is how binary data lives on detrytus (section 11). With
`a = rs1 + imm` and `t₀..t₃` the trytes at `a .. a+3`:

- `bld` sets `rd = t₀ + t₁·256 + t₂·256² + t₃·256³`.
- `blds` does the same with `t₃ − 256` in place of `t₃` when
  `t₃ ≥ 128`, so a value written as a two's-complement `i32` comes back
  signed.
- `bst` takes `v = rs2 mod 2³²` (0 ≤ `v` < 2³²) and stores byte `k` of
  `v` (0..255) to `a + k`. A negative `rs2` is stored as its
  two's-complement form, so `blds` returns it unchanged.

Neither load checks that the trytes hold bytes: a tryte outside 0..255
counts at its value, so the result is the same sum whatever memory
holds.

The address need not be aligned, since binary data sits at byte offsets
that are any residue mod 3. Four trytes can therefore span two pages.
The access is all or nothing: every tryte is translated and checked
before any is read or written, so a page or access fault leaves memory
and `rd` unchanged and the instruction restarts whole (9.6). For the
memory model each tryte is its own single-copy atomic access; the four
together are not one (5.5). Trytes in MMIO are read or written in
ascending address order.

**Network order.** `bldn`, `bldnh`, `bstn` and `bstnh` are the binary
loads and stores with the bytes the other way round, most significant
first, as network headers and most binary file formats keep them: with
`t₀..t₃` the trytes at `a .. a+3`, `bldn` sets
`rd = t₀·256³ + t₁·256² + t₂·256 + t₃`, and `bldnh` sets
`rd = t₀·256 + t₁`. `bstnh` stores `v = rs2 mod 2¹⁶`, high byte first.
Everything else (no alignment, all or nothing across a page, no check
that a tryte holds a byte, one access a tryte in ascending order) is as
for `bld`. There is no signed form: what a header holds in network order
is unsigned.

**Load and store multiple.** `lwm` and `swm` move the registers
numbered `rd` to `rs2`, in increasing index order, to or from the words
at `rs1`, `rs1 + 3`, and so on; `rd ≤ rs2` or the instruction is
illegal. A range that includes `r0` gives it a word as any other
register: `swm` stores 0 there and `lwm` reads and discards it, so a
whole register file is `swm r-13, r13, (sp)`, 27 words. `rs1` must be
word aligned. The access is all or nothing, as for the binary loads:
every word is translated and checked, and matched against the load or
store triggers (8.6), before any moves, so a fault or trigger leaves
memory and registers unchanged. `rs1` is read before any register is
written, so `lwm` may load the base register itself. Words in MMIO are
accessed in ascending address order.

### 7.9 Atomics (R)

The address is in `rs1` with no offset and must be word aligned. The
`rs3` field carries the ordering: trit 14 is acquire (`aq`), trit 15 is
release (`rl`), each `0` or `+`, and trit 16 is 0. Both together make
the operation sequentially consistent. Assembler suffixes: `.aq`, `.rl`,
`.aqrl`.

| Op  | Mnemonic | Semantics |
|-----|----------|-----------|
| −20 | `lr rd, (rs1)`            | load and reserve the word |
| −21 | `sc rd, rs2, (rs1)`       | store if the reservation holds; `rd = 0` on success, `+1` on failure |
| −22 | `amoswap rd, rs2, (rs1)`  | `rd = mem`; `mem = rs2` |
| −23 | `amoadd rd, rs2, (rs1)`   | `rd = mem`; `mem = rd + rs2` |
| −24 | `amomin rd, rs2, (rs1)`   | `rd = mem`; `mem = min(rd, rs2)` |
| −25 | `amomax rd, rs2, (rs1)`   | `rd = mem`; `mem = max(rd, rs2)` |
| −26 | `amotlut rd, rs2, (rs1), table` | `rd = mem`; `mem = tlut(rd, rs2, table)`, table in `fn[8:0]` |
| −27 | `cas rd, rs2, (rs1)`      | if `mem = rd` then `mem = rs2`; `rd = ` the old `mem` |
| −28 | `wrs rs1, rs2`            | wait until the reserved word may have changed, an interrupt is pending, or `time ≥ rs2 × 3²⁷ + rs1` (below) |

`amotlut` is one atomic instruction for every tritwise update: with
`tmax` it sets trits, with `tmin` it clears them, with `tsum` it cycles
them, which covers what RISC-V spreads across `amoand`, `amoor` and
`amoxor`. Every integer is signed, so `amomin`/`amomax` need no
unsigned variants. `cas` reads its expected value from `rd` (as x86's
`cmpxchg` does) so that it fits a three-register format.

**Atomics are RAM-only.** `lr`, `sc` and every AMO, `cas` included,
work on RAM. On the boot page or a device page (MMIO) each raises an
access fault (cause +3, the one cause a load or a store access fault
has there), before anything is read or written, so a device sees
nothing. `wrs` reads and writes no memory and cannot fault. An `sc`
that fails, for want of a reservation, never faults, a page fault or an
access fault alike: without its reservation it fails without
translating its address. One whose reservation holds but whose word is
not RAM does fault. Until 0.18 these were
left unsaid. A word on a device page has no place to keep a
reservation, and a device changes its registers without any store this
rule could see; detrytus's parallel mode keeps a reservation
stamp beside each RAM word, which MMIO lacks.

**When an `sc` fails.** An `sc` fails when the hart holds no
reservation on its word (it took none, a later `lr` replaced it, or a
trap ended it: taking a trap ends the hart's reservation), and whenever
another hart's or a device's store to the reserved word falls between
the `lr` and the `sc` (the atomicity axiom, 5.5). It may also fail
when the reserving hart's own store to that word falls between them, so
code between an `lr` and its `sc` should not store to the reserved
word: a loop that does may never succeed. An `sc` may also fail when
it reaches a physical word other than the one its `lr` reserved, for
example after a page table change that moves the virtual address: the
hart compares virtual addresses only. If that word is not RAM, the
fault of the paragraph above comes first, ahead of this "may fail": a
held `sc` to the boot page or a device page faults. A failed `cas` may
act as a store of the value it read, breaking reservations on that
word. Until 0.17 these were left unsaid, the physical-word rule until
0.18.
detrytus's rounds mode keeps the reservation across the hart's own
stores, and stores to the new word in the moved-address case; its
parallel mode does neither, because there an `sc` is one
host compare-and-swap of the reserved word that any store to it
defeats (with one known shortfall, platform.md Reservations).

**Waiting on a reservation.** `wrs rs1, rs2` (format S with `imm` zero,
`rs2` in the `rd` slot as a store's, no ordering trits) lets a hart
sleep until another hart may have changed a word it is watching, instead
of spinning on loads. The word is the one its last `lr` reserved. `wrs` returns, and execution goes on
with the next instruction, once one of these holds:

1. The hart holds no reservation: it never took one, or lost it, for
   instance to another hart's store to the reserved word (5.5).
2. An interrupt is pending and enabled in `ie` in either bank, whatever
   the current ring and `IE` bits: what ends a `wfi`.
3. `rs1` or `rs2` names a register other than `r0`, and
   `time ≥ rs2 × 3²⁷ + rs1`, with `time` the whole 54-trit count (8.2):
   a deadline in two words, low in `rs1` and high in `rs2`, so that a
   waiter can give up and do something else. `wrs rs1` is `wrs rs1, r0`,
   a deadline in one word: a value within a word, which is long past
   once `time` has passed the largest word. A deadline the machine
   cannot count to is never reached.

It may also return early for no reason, so it belongs in a loop that
checks the word again. It may return a little after a condition comes
to hold, a delay the platform keeps short (detrytus's: platform.md,
Waiting), but it never misses one: a wake-up can be
late, never lost. A hart that cannot wait may treat it as a no-op, as
it may `wfi`. `wrs` keeps the reservation, so an `sc` after it
succeeds if nothing broke the reservation meanwhile. It is not a memory
operation and orders nothing. It is legal in every ring: a user program
cannot keep a hart asleep, since the kernel's timer interrupt, enabled
in its `ie`, ends the wait.

Waiting for a lock to come free:

```
acquire: lr    t1, (a0)        # reserve the lock word
         beqz  t1, take        # free: try to take it
         wrs   zero            # held: sleep until someone writes it
         j     acquire
take:    li    t2, 1
         sc.aq t1, t2, (a0)    # 0 if no one got there first
         bnez  t1, acquire
```

No wake-up is lost: if the holder releases the lock between the `lr`
and the `wrs`, its store has already broken the reservation, and `wrs`
returns at once.

The deadline bounds a wait, so a hart can give up on a busy holder and
try other work: another queue's lock, or work to take from a neighbour.
A new `lr` simply replaces the reservation:

```
wait:    lr    t1, (a0)        # this queue's lock
         beqz  t1, take
         wrs   s5, s6          # sleep, but only until time s6:s5
         csrr  t2, timeh
         csrr  t0, time
         blt   t2, s6, wait    # woken before the deadline: look again
         bgt   t2, s6, late
         blt   t0, s5, wait    # the same high word: the low words decide
late:    addi  a0, a0, STRIDE  # the holder is busy: try the next queue
         mv    s6, t2
         addi  s5, t0, PATIENCE
         bge   s5, t0, wait
         addi  s6, s6, 1       # the low word wrapped: carry into the high
         j     wait
```

A stale high word only errs early, and `wrs` returns at once when its
deadline is due, so the loop settles.

The timer could end a wait too (rule 2), but it is the kernel's for
scheduling; a deadline of the wait's own leaves it alone.

### 7.10 Control transfer (B, T, J, I)

| Op  | Mnemonic | Format | Semantics |
|-----|----------|--------|-----------|
| −10 | `jal rd, label`           | J | `rd` = the next instruction; `pc = pc + 3 × off` |
| −11 | `jalr rd, imm(rs1)`       | I | `rd` = the next instruction; `pc = rs1 + imm`, which must be aligned or name a slot B |
| −12 | `b<cond> rs1, rs2, label` | B | if `cmp(rs1, rs2)` satisfies `cond`, `pc = pc + 3 × off` |
| −13 | `br3 rs1, Lneg, Lpos`     | T | `rs1 < 0`: `pc += 3 × offN`; `rs1 > 0`: `pc += 3 × offP`; `rs1 = 0`: fall through |

The next instruction is at `pc + 3` for a full instruction; in a
bundle it is the following slot or word (6.1).

The `cond` field of `b<cond>`:

| `cond` | Mnemonic | Taken when `cmp(rs1, rs2)` is |
|--------|----------|-------------------------------|
| 0      | `beq`    | 0      |
| +3     | `bne`    | −1, +1 |
| +1     | `bgt`    | +1     |
| −1     | `blt`    | −1     |
| +2     | `bge`    | 0, +1  |
| −2     | `ble`    | −1, 0  |
| −3, ±4 | reserved |        |

Negating an ordered `cond` mirrors the comparison, which is the same as
swapping the operands.

**Static prediction hints.** Formats B and T have a spare trit, used as
a hint at no cost. In `b<cond>` it is −1 for unlikely, 0 for no hint,
+1 for likely, written `.unlikely` / `.likely`. In `br3` it is the
predicted sign of `rs1`, written `.n` / `.z` / `.p`. Hints never change
behaviour.

`br3` is the instruction Setun's design points at: one compare, one
branch, three destinations. Its offsets are short; a far target goes
through a `jal` trampoline.

### 7.11 Floating point (R)

| Op | Mnemonic | Semantics |
|----|----------|-----------|
| 40 | `fadd rd, rs1, rs2`       | `rs1 + rs2` |
| 41 | `fsub rd, rs1, rs2`       | `rs1 − rs2` |
| 42 | `fmul rd, rs1, rs2`       | `rs1 × rs2` |
| 43 | `fdiv rd, rs1, rs2`       | `rs1 / rs2` |
| 44 | `fsqrt rd, rs1`           | `√rs1` |
| 45 | `fma rd, rs1, rs2, rs3`   | `rs1 × rs2 + rs3`, rounded once |
| 46 | `fmin rd, rs1, rs2`       | minimum; a NaN operand is ignored |
| 47 | `fmax rd, rs1, rs2`       | maximum; a NaN operand is ignored |
| 48 | `fcmp rd, rs1, rs2`       | three-way compare in total order, NaNs included |
| 49 | `fclass rd, rs1`          | class code (below) |
| 50 | `fcvt.f.i rd, rs1`        | integer to float |
| 51 | `fcvt.i.f rd, rs1`        | float to integer; out of range saturates, NaN gives 0 |
| 52 | `feq rd, rs1, rs2`        | `rs1 = rs2`: `+` true, `-` false, `0` if unordered |
| 53 | `flt rd, rs1, rs2`        | `rs1 < rs2`: `+` true, `-` false, `0` if unordered |
| 54 | `fle rd, rs1, rs2`        | `rs1 ≤ rs2`: `+` true, `-` false, `0` if unordered |

Arithmetic and conversion instructions take a rounding mode in
`fn[1:0]`: 0 nearest, +1 toward +∞, −1 toward −∞, +3 toward zero, −3
dynamic (from `fcsr`), others reserved; the trits above must be 0. The
common case, nearest, is the all-zero field. The assembler writes the
others as suffixes: `fdiv.rup`, `.rdn`, `.rtz`, `.dyn`.

**Format.** A float is one word: exponent `E = x[26:21]` (6 trits) and
significand `M = x[20:0]` (21 trits).

| `E` | Meaning |
|-----|---------|
| −363 .. +363 | normal: value = `M / 3²⁰ × 3^E`, with `M[20] ≠ 0`, or zero when `M = 0` |
| −364 | subnormal: value = `M / 3²⁰ × 3^−363`, `M[20]` may be 0 |
| +364 | `M = +3²⁰`: +∞; `M = −3²⁰`: −∞; any other `M`: NaN |

The sign is the sign of the significand, so there is no sign bit and no
negative zero. The all-zero word is integer 0 and float 0.0 at once.
Negation is `fsub rd, zero, rs`. A normalised significand has magnitude
between ½ and 1½, so the format holds about 9.5 decimal digits over a
range of about 10^±173.

**Rounding.** Every result is the exact one rounded once. Round to
nearest is truncation of the significand to 21 trits, with one
exception: just above the bottom of an exponent's range. There, at
significand ±(3²⁰ + 1)/2, the floats one exponent down are three times
closer together, and their largest, ±(3²¹ − 1)/2 at `E − 1`, is two of
their places away. A value that truncates to the bottom significand
while lying a third of a place or more below it (toward zero) is
nearer that largest one and rounds to it.

A tie needs a remainder of exactly half a place, which has an infinite
ternary expansion (½ = `0.+++…`). The exact result of an add,
subtract, multiply, `fma` or conversion has a finite expansion, so it
ties only at that exception, exactly a third of a place below the
bottom. A quotient can tie anywhere; a square root never does, since
(2k + 1)²/4 is not a whole number. Ties go toward zero.

The directed modes give the nearest float on their side of the exact
value: toward +∞, toward −∞, or toward zero. A result too large for
any float is ±∞ when rounding to nearest, and otherwise ±∞ or the
largest finite float of that sign, whichever the mode points to.

**NaNs.** An operation that makes a NaN, from NaN operands or an
invalid one such as ∞ − ∞, 0 × ∞, 0/0, ∞/∞ or the root of a negative
number, returns the default NaN: `E = +364`, `M = 0`. Payloads are not
carried through. `fmin` and `fmax` with two NaNs return the default
NaN.

**Comparisons.** IEEE 754 defines four relations between floats (less,
equal, greater, unordered) and a trit holds three. The two questions
programs actually ask each fit a trit:

- `feq`, `flt` and `fle` are predicates returning `+` true, `-` false,
  and `0` when an operand is NaN. Unordered is Kleene's unknown, so the
  predicates combine correctly under `tmin`/`tmax`, and C maps exactly:
  `if (a < b)` is `flt` then a branch when the result is above 0, and
  `if (!(a < b))` branches when it is 0 or below, which IEEE requires to
  be taken for NaN. `flt` and `fle` raise the invalid flag on a NaN;
  `feq` does not.
- `fcmp` is the three-way compare for sorting and searching. It uses the
  IEEE 754 total order adapted to this format: NaNs with a negative
  significand sort below −∞, other NaNs above +∞, and NaNs among
  themselves by significand. It raises no flags and always returns −1,
  0 or +1, so `br3` takes its result directly.

**`fclass`.** Returns one of: −4 −∞, −3 negative normal, −2 negative
subnormal, 0 zero, +2 positive subnormal, +3 positive normal, +4 +∞,
+1 NaN. The sign of the class is the sign of the value.

**Flags.** `fcsr` (8.2) records invalid, divide-by-zero, overflow,
underflow and inexact, as `+` trits that stay set until cleared, plus
the dynamic rounding mode, encoded as in `fn[1:0]`. An instruction
asking for the dynamic mode when `fcsr` holds dynamic or a reserved
mode is an illegal instruction. The flags:

- invalid: an operation that makes a NaN from operands that are not
  NaNs, `flt` or `fle` with a NaN operand, and `fcvt.i.f` of a NaN or
  of a value out of range (which raise nothing else);
- divide-by-zero: a finite nonzero value divided by zero, giving ±∞;
- overflow: a finite result too large for any float, with inexact;
- underflow: an inexact result whose exact value is smaller in
  magnitude than the smallest normal float, ±(3²⁰ + 1)/2 × 3^−383;
- inexact: the result differs from the exact one.

`fmin`, `fmax`, `fcmp` and `fclass` raise none, and NaN operands alone
raise nothing.

### 7.12 System (I, R)

| Op  | Mnemonic | Semantics |
|-----|----------|-----------|
| −30 | `sys`                     | trap with cause +4 (system call), `tval` = the next instruction |
| −31 | `tret`                    | return from trap (8.4) |
| −32 | `csrrw rd, csr, rs1`      | `rd = csr`; `csr = rs1` |
| −33 | `csrrtmax rd, csr, rs1`   | `rd = csr`; `csr = tmax(csr, rs1)`, tritwise |
| −34 | `csrrtmin rd, csr, rs1`   | `rd = csr`; `csr = tmin(csr, rs1)`, tritwise |
| −35 | `fence pred, succ`        | order the `pred` accesses before the `succ` accesses |
| −36 | `fence.i`                 | make stores ordered before it, by any hart or device, visible to this hart's instruction fetch |
| −37 | `fence.vm rs1, rs2`       | flush translations for address `rs1` and address space `rs2`; `r0` means all (9.7) |
| −38 | `wfi`                     | wait for an interrupt (may be a no-op) |
| −39 | `brk`                     | trap with cause +5 (breakpoint) |
| −40 | `cclean rs1`              | write back the cache line holding `rs1` |
| −41 | `cflush rs1`              | write back and invalidate the line |
| −42 | `cinval rs1`              | invalidate the line without writing back (ring 0 and above) |

CSR instructions use format I with the CSR number in `imm[8:0]`. When
the `rs1` field names `r0`, the CSR is read and not written, which gives
the read form `csrr rd, csr`; to write zero, use another register that
holds 0.

Interrupt-enable and similar CSR fields use `+` for on and `-` for off,
so `csrrtmax` with a mask of `+` on the chosen trits and `-` elsewhere
sets them, and `csrrtmin` with `-` on the chosen trits and `+` elsewhere
clears them, both atomically.

`fence` takes `pred` in `imm[3:0]` and `succ` in `imm[7:4]`, one trit
each for RAM reads, RAM writes, MMIO input and MMIO output, `+` to
include. A bare `fence` orders everything. The cache instructions are
for drivers that share buffers with devices.

`fence.i` orders every earlier memory operation of its hart before its
later instruction fetches. A store, by any hart or device, is ordered
before it when the store is one of those operations or precedes one of
them in global memory order, and the fetches after the `fence.i` see
that store or a later one to the same trytes. So a loader or JIT runs it
before executing code it just wrote. A hart runs it before executing
code another hart wrote, after a load or AMO of its own has seen the
hand-over: a flag the writer stored with `rl` or after `fence w, w`, a
lock it released with `rl`, or a message sent as 5.6 describes puts the
writer's code stores before that load or AMO in global memory order
(5.5, rules 2 and 4, and the load value axiom; for a message, 5.6). An
implementation may show new code sooner, without `fence.i`, as detrytus
does (platform.md, Rounds and parallel mode); software must not rely on
that. `run --strict-fence-i` shows a missing `fence.i`: a hart then
keeps the code it decoded until its own.

### 7.13 Pseudo-instructions

| Pseudo | Expansion |
|--------|-----------|
| `nop`             | `addi r0, r0, 0` |
| `mv rd, rs`       | `addi rd, rs, 0` |
| `li rd, imm`      | `addi`, or `lui` + `addi` |
| `la rd, symbol`   | `auipc` + `addi`, or `addi rd, gp, imm` where the program says where `gp` points |
| `lw rd, symbol` etc. | `lw rd, imm(gp)`, the same way: also `lt`, `sw`, `st` |
| `neg rd, rs` / `not rd, rs` | `sub rd, r0, rs` (the same operation) |
| `sgn rd, rs`      | `cmp rd, rs, r0` |
| `j label`         | `jal r0, label` |
| `call label`      | `auipc` + `jalr ra`, or `jal ra` when in reach |
| `ret`             | `jalr r0, 0(ra)` |
| `csrr rd, csr`    | `csrrw rd, csr, r0` |
| `tmin` etc.       | `tlut` with the table from 7.5 |

### 7.14 Block operations (R)

| Op  | Mnemonic | Semantics |
|-----|----------|-----------|
| −45 | `tmove rd, rs1, rs2` | copy `rs2` trytes from `rs1` to `rd`, correct when the two overlap |
| −46 | `tfill rd, rs1, rs2` | store trits 8..0 of `rs1` to `rs2` trytes from `rd` |
| −49 | `bsum rd, rs1, rs2`  | add `rs2` bytes from `rs1`, as 16-bit network-order words, into the ones'-complement sum `rd` |
| −50 | `wsum rd, rs1, rs2`  | fold `rs2` words from `rs1` into the checksum `rd` |

A load/store machine still moves, fills and checksums whole
buffers, and a loop of single-tryte instructions spends most of its
steps on loop overhead. These four do the whole buffer in one
instruction, as the storage-to-storage instructions of System/360 and
its successors (MVCL, CLCL, SRST, CKSM), the VAX string instructions
and x86 `rep movs` do. They are the one place detrytus departs from
load/store, and they keep the property that matters for an operating
system: every one can stop part-way and start again.

**Operands that move.** Each block operation reads its registers,
works through the buffer, and writes the registers back as it goes:
the addresses advance past what is done and the count falls by it. The
instruction is complete when the count reaches 0. `rd`, `rs1` and `rs2` must be three different
registers, or the instruction is illegal. Every register a block
operation writes must not be `r0`; the one register only read, the
tryte of `tfill` in `rs1`, may be `r0`, so `tfill rd, r0, rs2` clears
a buffer. A count of zero or below does nothing and leaves the
registers as they are.

**Stopping and resuming.** A block operation works in units: a tryte,
a word for `wsum`, a pair of bytes for `bsum` (or the last odd byte).
It may stop between units, never inside one, with `tpc` the block
operation itself and its registers holding the progress so far:

- to take a pending, enabled interrupt (8.4). An implementation stops
  for one within a bounded amount of progress, which the platform
  states; the reference platform stops within a page (19,683 trytes).
- on a page, access or misalignment fault, or a matching load or store
  trigger (8.6), with `tval` the address that failed: the units before
  it, in the order the operation visits them, are done, and the unit
  that holds it is not. A misaligned `wsum` faults with nothing done and
  `tval` = `rs1`.
- when `SS` (8.2) is set: the single step trap is taken after the block
  operation has made some progress, with `tpc` the block operation if
  it has not finished and the next instruction if it has.

The `tret` that returns runs it again, and it carries on from where it
was. A block operation retires once, when it completes, so `instret`
counts it once however often it stopped. A program can therefore not
tell an interrupted block operation from an uninterrupted one except by
time (`cycle` and `time`), and a kernel need do nothing special for
them. Each tryte access is single-copy atomic (5.5); a unit is not,
nor is the operation as a whole.

Trytes in MMIO are accessed in the order the operation visits them, the
source before the destination within a unit. A unit that stops on a fault after reading MMIO is
read again when the operation resumes, so a device whose reads have
side effects should be read with single loads instead.

**`tmove`.** Copies as if through a buffer: the result is the source as
it was, wherever source and destination overlap. The direction follows
from `d = wrap(rd − rs1)` alone. When `d > 0` the copy runs from the
top: the tryte at offset `rs2 − 1` first, with `rd` and `rs1` unchanged
and only `rs2` falling. Otherwise it runs from the bottom, with `rd` and
`rs1` advancing and `rs2` falling. Neither direction changes `d`, so a
resumed `tmove` copies the same way and ends with the same registers as
an uninterrupted one. The result is the source as it was whenever
`rs2` is at most half the address space, which every buffer a program
can name is.

**`tfill`.** Stores the tryte `rs1[8:0]` at `rd`, `rd + 1`, ...;
`rd` advances, `rs2` falls, `rs1` is unchanged.

**`bsum`.** The Internet checksum (RFC 1071), the one binary
calculation every machine on a network does on every packet. Each tryte
counts as a byte, its value modulo 256 (0..255), as `bst` stores it.
The bytes from `rs1` are taken in pairs, `t₀·256 + t₁`, and a last odd
byte as `t·256`. With `s = rd mod 2³²` to start, each pair is added and
the sum kept at most 65,535 by adding any carry above 16 bits back into
the bottom (the end-around carry), so once the first pair is added
`rd` holds a value from 0 to 65,535 at every point where `bsum` can
stop; before it, `rd` is as it was. With a count above zero,
`rd` ends as that 16-bit sum, which is congruent to `rd mod 2³²` plus
the pairs, modulo 65,535; the checksum a header carries is
`65,535 − rd`. Because a pair is one unit, a resumed `bsum` pairs the
bytes as an uninterrupted one would. Summing a buffer in pieces gives
the same result as summing it whole, as long as every piece but the
last has an even length.

**`wsum`.** The native checksum, for data that lives in trits: for each
word `w` from `rs1` (word aligned, `rs2` words), `rd = 2 × rd + w`,
through `wrap`. Two is a unit modulo 3²⁷ and its powers do not repeat
for 2 × 3²⁶ words, so every word counts wherever it is. Swapping two
different words `k` apart leaves the sum unchanged only when their
difference times `2ᵏ − 1` is a multiple of 3²⁷, which for words that
hold text or bytes never happens; a plain sum misses every swap, and a
trit rotation, whose weights repeat every 27 words, misses swaps 27
apart. A buffer summed in
pieces gives the same result as summed whole. This is the sum
trylobite's file server already stores, so adopting `wsum` leaves the
checksums on disk as they are.

## 8. Privilege, traps and interrupts

### 8.1 Rings

Privilege is a single trit, the **ring**:

| Ring | Role |
|------|------|
| −1   | user |
| 0    | supervisor: the kernel |
| +1   | machine: firmware or hypervisor |

The current ring is internal state, not a CSR. Ring +1 always runs with
translation off. Rings 0 and −1 run translated when `ptbr` enables it.

### 8.2 CSRs

A CSR number is 9 trits: `number = 6561 × ring + 2187 × access + index`,
where `ring` (trit 8) is the lowest ring allowed to access it, `access`
(trit 7) is `+` for read/write and `-` for read-only, and `index` is the
low 7 trits. Access rights fall out of the number, with no lookup table.
Writing a read-only CSR, or touching one from too low a ring, is an
illegal instruction.

Rings 0 and +1 each have their own **trap bank**, the same indices at a
different ring trit. That is how one trap handler can run in the kernel
while the firmware's state stays untouched.

| Index | Name      | Contents |
|-------|-----------|----------|
| 0     | `tstatus` | trap state for this ring (below) |
| 1     | `tvec`    | trap handler address and mode |
| 2     | `tpc`     | `pc` at the trap |
| 3     | `tcause`  | trap cause |
| 4     | `tval`    | faulting address or instruction; for `sys`, the next instruction |
| 5     | `scratch` | free for the handler |
| 6     | `ie`      | interrupt enables: trit `i` enables cause −`i` |
| 7     | `ip`      | interrupts pending: trit `i` for cause −`i` |
| 8     | `timecmp` | timer compare value, low word |
| 9     | `timecmph` | timer compare value, high word (8.4) |

Ring +1 bank numbers are 8748 + index (8748 .. 8757); ring 0 bank
numbers are 2187 + index (2187 .. 2196). Assembly names them with an `m` prefix for
ring +1 and `s` for ring 0: `mtvec`, `stvec`, and so on.

Other CSRs:

| CSR       | Number | Ring | Access | Contents |
|-----------|--------|------|--------|----------|
| `edeleg`  | 8768   | +1   | rw | exception delegation, trit `i` for cause +`i` |
| `ideleg`  | 8769   | +1   | rw | interrupt delegation, trit `i` for cause −`i` |
| `hartid`  | 4374   | +1   | ro | this hart's number, balanced (5.6) |
| `ptbr`    | 2197   | 0    | rw | page-table base and mode (9.2) |
| `entropy` | −2187  | 0    | ro | a fresh random word from a hardware source (platform.md, The entropy source) |
| `cycle`   | −8748  | −1   | ro | this hart's cycles since it started; the low word |
| `time`    | −8747  | −1   | ro | wall-clock ticks, one clock shared by every hart, rate set by the platform; the low word |
| `instret` | −8746  | −1   | ro | instructions this hart has retired since it started; the low word |
| `cycleh`  | −8745  | −1   | ro | the high word of `cycle` |
| `timeh`   | −8744  | −1   | ro | the high word of `time` |
| `instreth` | −8743 | −1   | ro | the high word of `instret` |
| `fcsr`    | −4374  | −1   | rw | float flags (trits 4..0: invalid, divide-by-zero, overflow, underflow, inexact) and rounding mode (trits 6..5) |

**The 54-trit counters.** `cycle`, `time` and `instret` count in 54
trits, read as two words: the value is `high × 3²⁷ + low`, with `cycleh`,
`timeh` and `instreth` the high words, as the split `mul` and `mulh` give a
product (7.1). `time` is 0 at reset and never wraps. A balanced word is
the same integer in 54 trits as in 27, so a high word of 0 is exactly the
value before 0.13. Read the high word, the low word and the high word
again, and repeat if it changed:

```
1:      csrr  t1, timeh
        csrr  t0, time
        csrr  t2, timeh
        bne   t1, t2, 1b
```

A difference of two low words, wrapped as `sub` wraps it, is the
difference of the counts when that fits a word; a deadline needs both
words, high first. A machine may count fewer than 54 trits, but it must
stop rather than wrap, and a compare value beyond what it counts is
never reached.

`tstatus` fields:

| Trit | Name  | Meaning |
|------|-------|---------|
| 0    | `PR`  | ring before the last trap into this ring |
| 1    | `IE`  | interrupts for this ring: `+` enabled, `-` disabled |
| 2    | `PIE` | `IE` before the last trap |
| 3    | `SUA` | ring 0 bank only: `+` lets the kernel access user pages |
| 4    | `SS`  | single step: `+` makes `tret` run one instruction, then trap with cause +9 (a block operation may trap part-way, 7.14) |

`tvec` trit 0 selects the mode, and the rest is the handler address
with that trit taken as 0:

- `0`, direct: every trap goes to the address.
- `+`, vectored: a trap goes to `address + 3 × cause`. Exceptions land
  above the address and interrupts below it, one instruction slot each,
  so one table centred on the address serves both kinds.

### 8.3 Delegation

Every trap starts targeted at ring +1. A delegation trit of `+` for its
cause sends it to ring 0 instead. `0` keeps it at ring +1, and `-` is
reserved, perhaps for user-level handlers later. Reset leaves both
delegation CSRs zero, so firmware sees everything until it hands traps
to the kernel. A trap never goes to a ring below the current one: a
delegated trap raised in ring +1 stays in ring +1.

### 8.4 Trap entry and return

On a trap into ring `r`, using ring `r`'s bank:

1. `tpc` = the trapping instruction (for an interrupt, the next one to
   run); `tcause` and `tval` are set.
2. `PR` = the current ring; `PIE` = `IE`; `IE` = `-`.
3. The current ring becomes `r`, and `pc` comes from `tvec`.

A `sys` handler resumes after the call at `tval`, the address of the
next instruction: `tpc + 3` for a full `sys`, and the following slot or
word for `c.sys` (6.1), where `tpc + 3` would be wrong. Until 0.10,
`tval` was 0 and handlers added 3 to `tpc`, which still works for a
full `sys`.

`tret` returns using the bank of the current ring: `pc = tpc`,
`IE = PIE`, current ring = `PR`. It is legal in rings 0 and +1.

An interrupt with cause −`i` is taken into its target ring `r` when
`ip[i]` and `ie[i]` are both `+` in `r`'s bank, and either the current
ring is below `r`, or it equals `r` with `IE = +`. Ring `r`'s timer
interrupt is pending whenever `time ≥ timecmph × 3²⁷ + timecmp`, with
`time` the whole 54-trit count and the compare value from `r`'s bank:
two integers compared, never their low words alone. Software clears it
by moving the compare value forward. `timecmph` is 0 at reset, so
software that writes `timecmp` alone sets a compare value within a word,
as before 0.13; once `time` has passed the largest word, every such
value is in the past. Nothing is latched: the interrupt follows the two
words as they stand at each instruction. Each hart has its own compare
registers and so its own timer interrupt, all against the shared `time`.

Writing the pair is two instructions, so the compare value is briefly
neither the old nor the new. Where the timer cannot be taken (in a
handler, or with its enable `-`), write them in either order. Elsewhere,
write the largest word to `timecmp`, then `timecmph`, then the new
`timecmp`: the compare value never dips below the smaller of the old
and the new one, so no interrupt comes that neither would have raised.
Writing the low word first, then the high word, can pass through a value
already in the past and take a spurious interrupt.

### 8.5 Causes

The sign of the cause separates interrupts from exceptions, the job
RISC-V gives the top bit of `mcause`.

| Cause | Kind |
|-------|------|
| +1 | illegal instruction |
| +2 | misaligned access |
| +3 | access fault (nothing at that physical address, or a forbidden region) |
| +4 | system call, ring in `tstatus.PR` |
| +5 | breakpoint |
| +6 | instruction page fault |
| +7 | load page fault |
| +8 | store page fault |
| −1 | timer interrupt |
| −2 | external interrupt: devices, and the hart controller announcing a hart added or a removal requested |
| −3 | software interrupt: this hart's mailbox holds a message (5.6), or software set `ip` trit 3 |
| +9 | single step |
| +10 | division by zero: `div`, `rem`, `divr` or `remr` with `rs2 = 0` (7.1) |

### 8.6 Debug

The kernel can debug programs, and firmware can debug the kernel, with
**triggers**: nine pairs of ring 0 CSRs, `tdaddr0`..`tdaddr8`
(2207..2215) and `tdctl0`..`tdctl8` (2217..2225).

| `tdctl` trit | Meaning |
|--------------|---------|
| 0 | `+`: match instruction fetch |
| 1 | `+`: match loads |
| 2 | `+`: match stores |
| 3 | `+`: match in ring −1 |
| 4 | `+`: match in ring 0 |
| 5 | match size: `0` the tryte, `+` the aligned word, `-` the page |
| 6 | action: `0` off, `+` breakpoint trap, `-` reserved for an external debugger |

A matching fetch traps before the instruction runs, and a matching load
or store traps before the access, with cause +5 and the address in
`tval`. Together with `SS` (8.2) this is what a debugger needs:
breakpoints without rewriting code, watchpoints, and stepping.

The emulator has its own debugger as well, outside the machine, which
needs none of this.

## 9. Virtual memory

### 9.1 Address split

A virtual address splits by cutting trits, with no arithmetic:

```
trit:  26 25 | 24 ....... 17 | 16 ........ 9 | 8 ........ 0
       root  | mid index (8) | leaf index (8)| page offset (9)
```

A page is 3⁹ = 19,683 trytes, centred on a multiple of 3⁹. Mid and leaf
tables hold 3⁸ = 6,561 one-word entries and so fill exactly one page
each. The root table has only 9 entries, 27 trytes: it fits in a single
cache line, which sits at the centre of the page `ptbr` names. The rest
of that page is free for the kernel, for example to hold the process's
own bookkeeping, so an address space costs very little until it maps
something.

Indices are signed, and a table is centred like everything else: entry
`i` is the word at `table + 3 × i`. A walk takes three steps, root, mid,
leaf, and the TLB hides them.

The sign of the root index gives a natural split, with the kernel in
negative addresses and user space in positive ones. Virtual page 0 is
left unmapped, so a null pointer (or anything within 9,841 trytes of one)
faults.

### 9.2 `ptbr`

| Trits  | Field | Meaning |
|--------|-------|---------|
| 0      | mode  | `0`: no translation; `+`: three-level paging; `-`: reserved |
| 8..1   | ASID  | address-space identifier (3⁸ of them), tags TLB entries |
| 26..9  | root  | physical page number of the page whose centre holds the root table |

A write that would set the reserved mode leaves `ptbr` unchanged.

### 9.3 Page-table entries

| Trits  | Field | Meaning |
|--------|-------|---------|
| 0      | `V`   | `0` invalid, `-` points to the next-level table, `+` maps a page |
| 1      | `R`   | `+` readable |
| 2      | `W`   | `+` writable |
| 3      | `X`   | `+` executable |
| 4      | `U`   | `+` user-accessible; `0` kernel only |
| 5      | `G`   | `+` global: present in every address space |
| 6      | `A`   | `+` accessed |
| 7      | `D`   | `+` dirty |
| 8      | `S`   | free for the operating system |
| 26..9  | `PPN` | physical page number |

One trit says both whether an entry is valid and whether it is a leaf
or a pointer, where RISC-V needs a valid bit plus the convention that
`R = W = X = 0` means "pointer". A zeroed table is all invalid entries.

### 9.4 The walk

A walk reads the root entry, then the mid entry, then the leaf entry,
stopping at the first `+` entry, which is the leaf. Page-table reads are
physical: they must land in RAM or the boot page, and one that lands in
device memory, or nowhere, is an access fault (cause +3).

A `+` entry in a mid table maps a superpage of 3¹⁷ trytes (3⁸ pages),
and one in the root table maps 3²⁵ trytes. A superpage's `PPN` must be
aligned to its size: its low 8 trits are 0 for a mid-level leaf, its low
16 for a root-level one. Virtual page `vpn` within the superpage maps to
physical page `PPN + k`, where `k` is the part of `vpn` the leaf does not
index.

These entries are reserved and make the walk fault:

- a `-` (pointer) entry in a leaf table, which has no level below it;
- a pointer with any of trits 1..7 nonzero: permissions belong to leaves;
- a leaf with `-` in any of trits 1..7;
- a superpage whose `PPN` is not aligned.

The `S` trit is never checked.

### 9.5 Permissions

An access needs, from its leaf:

| Access | Needs |
|--------|-------|
| instruction fetch | `X` |
| load, `lr` | `R` |
| store, `sc` | `W` |
| AMO, `cas` | `R` and `W` |

and in every case `A = +`, plus `D = +` for anything that writes.

The `U` trit divides the rings. Ring −1 may only touch pages with `U = +`.
Ring 0 never executes a `U = +` page, and loads or stores to one only
when `SUA` is set in its `tstatus`, so the kernel cannot follow a user
pointer by accident. Ring +1 is never translated.

The hardware does not set `A` or `D`. An access to a page whose `A` is
not `+`, or a store to one whose `D` is not `+`, takes a page fault, and
the kernel sets the trit. That keeps the walker simple and gives the
kernel exact working-set information.

### 9.6 Page faults

A failed walk or permission check is a page fault: cause +6 for an
instruction fetch, +7 for a load or `lr`, and +8 for a store, `sc`, AMO
or `cas` (an AMO faults as a store even when it lacks only `R`). `tval`
holds the faulting virtual address. An access fault (cause +3) also
reports the virtual address.

Alignment is checked before translation. Since a word never crosses a
page (5.2), one translation always covers a word access. A binary load
or store (7.8) is never misaligned but may span two pages: both are
translated and checked before any tryte moves, and `tval` holds the
address of the lowest tryte that fails.

`lwm` and `swm` are all or nothing in the same way, with `tval` the
address of the lowest word that fails; a misaligned `rs1` traps with
cause +2 and `tval` = `rs1` before anything moves. A block operation
(7.14) is not all or nothing: it faults with the units before the
failing access done, in the order it visits memory, and the unit that
holds it not, its registers showing that progress, and resumes from
there.

### 9.7 TLB and `fence.vm`

An implementation may cache the leaf entry of any translation that
succeeded, tagged with the current ASID, or with no ASID when `G = +`,
and may keep it until `fence.vm` removes it. It never caches a walk that
faulted. So after changing an entry that a translation may have
succeeded through, the kernel runs `fence.vm` on every hart that may
hold it (5.6, Remote flushes), and switching `ptbr` to a different ASID
needs none.

Making valid an entry whose `V` trit was 0, with one single-copy atomic
word store, needs no fence on any hart (5.5). The kernel fills the page
or table the entry maps first and orders those stores before the
entry's, with `fence w, w` (`fence wi, w` after the read that shows the
command done, for a page a device filled) or by giving the entry's store
`rl`; a walk that finds the entry then finds them too, and so do the
loads and stores through it. Fetch from the page still needs `fence.i`
on each hart that may run it (7.12). Until the store reaches a hart's
walks, a walk there, the storing hart's own included, may still fault on
the address. That walk is not kept, so a kernel treats a page fault on
an address whose entry is valid by then as spurious and returns to the
access, which walks again; the walks that miss the store are finitely
many. Any other change to an entry that a translation may have succeeded
through, a permission added to a valid leaf among them, still needs
`fence.vm`. A store of less than a word to an entry a walk can reach
gives walks no guarantee: a walk may see the entry torn, valid with part
of its page number, and use it before any fence, so a kernel makes such
an entry valid with one word store. A table no walk reaches yet may be
written any way; the store that links it in publishes it.

`fence.vm rs1, rs2` removes cached translations:

| `rs1` | `rs2` | Removes |
|-------|-------|---------|
| `r0` | `r0` | everything |
| address | `r0` | that page, in every address space, global entries included |
| `r0` | ASID | that address space's entries; global entries stay |
| address | ASID | that page in that address space; global entries stay |

`r0` here means the register field names `r0`, not a register holding 0:
ASID 0 is named with a register that holds 0.

`fence.vm` acts only on the hart that runs it; other harts are flushed
by asking them to run it (5.6).

## 10. Example: binary search with a three-way branch

```asm
# a0 = address of a sorted array of words, a1 = length, a2 = key.
# Returns the index of key in a0, or -1.
bsearch:
        li    t0, 0              # lo
        addi  t1, a1, -1         # hi
        li    t3, 2
loop:
        bgt   t0, t1, notfound
        add   t2, t0, t1
        div   t2, t2, t3         # mid: halving is a real division here
        shi   t4, t2, 1          # word index to tryte offset: x3 is one shift
        add   t4, t4, a0
        lw    t5, 0(t4)
        cmp   t6, a2, t5         # sign(key - a[mid])
        br3   t6, left, right    # -: go left, +: go right, 0: found
        mv    a0, t2
        ret
left:   addi  t1, t2, -1
        j     loop
right:  addi  t0, t2, 1
        j     loop
notfound:
        li    a0, -1
        ret
```

This shows both sides of the trade. The three-way outcome of the key
comparison costs one `cmp` and one `br3`, but the midpoint costs a
`div`, which a binary machine does with a shift. A ternary search that
splits the range in thirds would make that division a shift.

## 11. Living with binary

Files, networks and peripherals are binary. The ISA's part:

- The binary operations of 7.6 handle bit-specified algorithms.
- The binary loads and stores of 7.8 move a 32-bit value kept as 4
  bytes, at any address, in one instruction. Code translated from a
  binary language keeps its integers in memory that way.
- A device moves data as one byte per tryte (values 0..255), through
  MMIO in the negative page range. This wastes about 44% of each tryte
  and keeps drivers simple.
- For storage and transport, 5 trits pack into a byte (3⁵ = 243 ≤ 256),
  which wastes about 5%. Packing is done in software for now.

## 12. Sketches (not yet normative)

### 12.1 Vectors

A scalable vector extension in the style of RISC-V V or Arm SVE, with
packed trytes or words per lane. The third trit of a mask lane means
"inactive, leave unchanged", distinct from false.

### 12.2 Text

A tryte has 19,683 values, too few for all of Unicode (1,114,112 code
points) in one unit. A variable-length encoding can use the sign of the
first tryte: a non-negative tryte is a code point from 0 to 9,841
directly, which covers ASCII, Latin, Greek, Cyrillic, Hebrew, Arabic and
the main Indic scripts, and a negative tryte starts a two-tryte
sequence, whose 18 trits cover every code point with room to spare.

### 12.3 Platform

`platform.md` fixes the reference platform's MMIO devices: a console,
power control, the hart controller (5.6), an interrupt controller for
devices (page −13), a block device (page −14), a binary floating point
coprocessor (page −15) and a network device (page −16), at negative
page numbers like the rest.

## 13. Open questions

1. **`br3` reach.** Eight-trit offsets (±3,280 words) suit local
   dispatch; one longer offset may be worth more.
2. **Compressed coverage.** The slot assignments in 6.1 were set
   against one hand-written kernel; a compiler's output may want others.
3. **Hypervisor support.** Whether ring +1 should grow two-stage
   translation so detrytus can host detrytus guests.
4. **Trapping waits in user mode.** Whether ring 0 should be able to
   make `wfi` and `wrs` trap in ring −1, as RISC-V's `TW` bit does. Both
   are harmless there now, since the kernel's timer ends any wait.
5. **Removing hart 0.** Whether the boot hart may ever be removed, once
   another hart has taken over its duties.
