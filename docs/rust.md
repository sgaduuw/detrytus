# Rust on detrytus

Version 0.1, **draft**. How a `no_std` Rust program runs on detrytus:
rustc compiles it as for a 32-bit binary machine and writes LLVM IR,
and `detrytus ll` translates that IR into detrytus assembly through the
back end Trice uses ([`trice.md`](trice.md)), following
[`abi.md`](abi.md). The binary integers Rust assumes are carried on the
ternary machine as described below. The reasons for this approach, and
the alternatives that were rejected, are in `CONTEXT.md` ("Rust through
LLVM IR").

## Building a program

rustc compiles for the built-in target `riscv32imac-unknown-none-elf`,
which has 32-bit pointers, a `usize` of 32 bits and little-endian data.
No RISC-V code is ever run: only the IR is used. `core` is built from
source alongside the program (`-Zbuild-std`, which `RUSTC_BOOTSTRAP=1`
allows on a stable toolchain), so that its IR is there too; with
`-Zbuild-std=core,alloc` and `alloc-*.ll` given too, a program may
use `alloc` (`Vec`, `String`, `Box`, `format!`) over a
`#[global_allocator]` it or its runtime defines. rustc then defines
`__rust_alloc` and the rest in the program's module; the marker
function its allocator shim would add at link time
(`__rust_no_alloc_shim_is_unstable_v2`) is taken as doing nothing.
Panics
abort at once (`-Cpanic=immediate-abort`): a panic becomes a call to
`abort` and none of core's formatting comes in with it.

```sh
rustup target add riscv32imac-unknown-none-elf
rustup component add rust-src
# a cargo project whose crate type is staticlib, release profile with
# opt-level = "s" (smaller than "z" here, since "z" keeps iterator
# methods out of line), panic = "abort", codegen-units = 1
RUSTC_BOOTSTRAP=1 \
RUSTFLAGS="--emit=llvm-ir,link -Zunstable-options -Cpanic=immediate-abort" \
cargo build --release -Zbuild-std=core --target riscv32imac-unknown-none-elf
# cargo leaves the IR in deps/ before 1.100, in build/CRATE/HASH/out/ since
ir=$(find target/riscv32imac-unknown-none-elf/release -name 'prog-*.ll' -o -name 'core-*.ll')
detrytus ll --include start.s $ir -o prog.s
```

`detrytus ll FILE.ll... [--include FILE]... [-o OUT]` reads the modules
together, keeps what `main` reaches and writes one assembly file (or an
image, for `-o OUT.dti`) that `.include`s each `--include` first. A
private name that two modules share (`@alloc_...`, `@vtable.0`) is kept
apart by giving the second module's a suffix (`.m1`). Names no module
defines are left to the included assembly. Every top-level line must
be one of LLVM's top-level forms (a definition, declaration, global,
type, attribute group, metadata, comdat, `source_filename`, `target`,
`module asm` with its strings, `uselistorder`), and a file must hold at
least one: anything else is refused with the file and the line, since
it means the wrong file, two run together or one cut short, not
something to skip. `--prune` writes the
reachable part of the modules as one LLVM IR module instead, which is
how the tests keep only what they need of core; `--root NAME` (any
number of times) prunes from those functions instead of `main`.
Three options are for a kernel (Words and the machine, below):
`--root NAME` (any number of times) keeps those functions and what they
reach instead of `main`, which a kernel does not have;
`--signed-pointers` makes pointers signed (Pointers); and
`--sections CODE,DATA` puts the code in section CODE and the static
data in DATA, sections the including assembly has placed, ending back
in CODE. `--no-binary-float` refuses a program whose code would use the
binary floating point coprocessor (Floating point), for a system that
does not map it.

## What the program and its runtime agree on

The program defines `main` as

```rust
#[unsafe(no_mangle)]
pub extern "C" fn main(argc: i32, argv: *const *const u8) -> i32
```

and the included assembly provides:

- start code that calls it with `argv` laid out as Rust expects, 4
  bytes per pointer (an operating system's argument block may differ:
  trylobite's holds words, so its start code makes a copy);
- `memcpy`, `memmove`, `memset`, `memcmp` and `bcmp` (LLVM calls them
  for copies and comparisons), `strlen` (LLVM recognises the loop), and
  `abort`, for panics;
- whatever `extern "C"` functions the program declares, such as system
  calls.

Each takes and returns its values as the translated code holds them
(Binary integers, below): an `i32` result such as `memcmp`'s that is
below 0 is returned as its unsigned value, `2^32` more, or code that
tests its sign bit (`lshr` by 31, as core's sort does) reads it wrong.

`rust/tc/tests/ll/bare.s` is such a runtime for the bare machine.

## Binary integers on a ternary machine

| Rust and LLVM | detrytus |
|---------------|----------|
| a byte (`u8`, `i8`, `bool`) in memory | one tryte holding 0..255, as devices use (isa.md 11) |
| `u16`, `u32` in memory | 2 or 4 trytes, low byte first, each 0..255 |
| a pointer in memory | 4 trytes, low byte first, each 0..255 (with `--signed-pointers`, the address in two's complement: Pointers) |
| an N-bit integer in a register | a word holding its unsigned value, 0 .. 2ᴺ − 1 |
| a 33- to 256-bit integer in registers | a word per 32 bits, low first (Wide integers) |
| `i1` (a comparison) | 0 or 1 |
| a pointer in a register | the address |

LLVM's integers have no sign of their own, so one form serves both:
the unsigned value. An operation that can leave the range (`add`,
`sub`, `mul`, `shl`, `trunc`) wraps back with `band` against 2ᴺ − 1,
unless LLVM marks it `nuw`, which promises it does not wrap. The
binary operations of isa.md 7.6 do the bitwise work: `and`, `or` and
`xor` are `band`, `bor` and `bxor`, and the shifts are `bsh`. Unsigned
division, remainder and comparison work on the stored value directly.
For the signed ones (`sdiv`, `srem`, `ashr`, `slt` and so on) a value
is first made signed, `(x ⊕ 2ᴺ⁻¹) − 2ᴺ⁻¹`, and the result wrapped
again.

A 32-bit product can reach 2⁶⁴, beyond a word (about 2⁴¹·⁸), so `mul`
is done in 16-bit halves unless one side is a constant small enough, or
the type is at most 20 bits, for the product to fit. A comparison that
a branch uses becomes a compare-and-branch; one kept as a value is
`cmp` followed by a `tlut` that maps its −1/0/+1 to 0 or 1.

A load of a 2- or 4-byte value calls a small helper that reads its
trytes and joins them; a store calls one that splits it (see Size).
A load or store touches the integer's bits rounded up to bytes, LLVM's
store size, and no more: an `i24`, which SROA makes of the bytes beside
an enum's tag, is 3 bytes, though it takes 4 in an array.
A struct or array value is held as one register per scalar in it (a
slice is two: pointer and length).

A shift left first drops the bits that would go past the type,
`(x mod 2^(N − k)) << k`, since a word holds only about 42 bits and
`bsh` would otherwise wrap in ternary (up to 20 bits it shifts and
wraps after). For a count known only at run time the `mod` is a `band`
with `(2ᴺ − 1) >> k`, which is 0 once `k` reaches the width, not a
remainder: such a shift is poison, not undefined behaviour, so rustc
may run it and discard the result, and a remainder by 0 would trap
(#151).

### Wide integers

An integer wider than 32 bits does not fit a word, so it is held in
limbs of a word each, low first: 32 bits apiece, the last holding what
is left, each as its unsigned value. A `u64` is two limbs, a `u128`
four. In memory it is the bytes LLVM expects, the limbs one after the
other. Everywhere values are only moved (phis, selects, loads and
stores, arguments, results, struct fields) a wide integer is just its
limbs, as a slice is two scalars. The operations are worked out on the
limbs:

- `add` and `sub` carry or borrow from one limb to the next, found by
  comparing the limb's result with 2³² − 1 or with 0;
- `and`, `or`, `xor` work on each limb;
- shifts by a constant move whole limbs and then bits across them,
  masking a limb first so that it never grows past what a word holds;
  `ashr` takes the last limb signed, so that `bsh` brings in its sign;
- `mul` works in 16-bit pieces, adding up the pieces of each column
  of the product (sixteen products of two 16-bit pieces and a carry
  still fit a word), and leaves out the pieces a constant or a
  zero-extended value has none of;
- `udiv` and `urem` by a constant below 2²⁵ go a 16-bit digit at a
  time from the top, as long division does by hand, which is what
  core's formatting needs (it divides by 10 000 and by 100);
- the rest, too big to repeat at every use, are helper functions
  written in LLVM IR (`rust/tc/src/ll/lower/wide.ll`) and lowered like
  the program, only those it uses: division by anything else a bit at
  a time, signed division, shifts by an amount known at run time, and
  multiplication of two unknown values (for 64 bits, only when a
  program does it more than once, and only when neither value is known
  to fit 32 bits: one whose high limb is zero, from a `zext`, a mask or
  a shift, or that the word analysis holds as 0 to 2³² − 1, is done in
  line, four piece products for two such values and seven for one,
  instead of the helper's ten and its call). The 128-bit shifts are
  made of the 64-bit ones. A helper returns its four limbs in
  `a0`..`a3`, which only these helpers do: Rust returns a `u128` through memory
  (abi.md 2.3);
- comparisons weigh the limbs' −1/0/+1 by powers of three, the last
  limb the heaviest, which gives a word with the comparison's sign:
  `eq` and `ne` test the limbs' `bxor` instead;
- `zext`, `sext` and `trunc` add, fill or drop limbs;
- a `switch` tests each case limb by limb, low first, going on to the
  next case at the first limb that differs: LLVM makes a chain of
  comparisons of an `i64` (or of an `i63`, once it knows the sign bit)
  into one.

64-bit unsigned division of values within a word uses the machine's own
`div`, and the 64-bit remainder and signed division reach it through
that routine. A zero divisor, 64-bit or 128-bit, goes to `div` as well,
off that fast path, so that it traps (isa.md 7.1) rather than run the
bit loop: dividing by zero traps whichever way the translator divides.

Widths in between (33 to 63 bits, 65 to 127, up to 256) get the
operations done on the limbs, not the helpers. Core formats a `u128`
by multiplying it as a 256-bit integer by a constant and shifting,
which is how it divides by 10¹⁹, so 256 bits are needed too.

### 64-bit integers that fit a word

An `i64` the translator can prove is within a word's range,
±(3²⁷ − 1)/2, on every path is held as that word in one register
instead of two limbs (`rust/tc/src/ll/lower/word.rs`). Its limbs are
made only if some use needs them (64-bit arithmetic, memory, a call
or a return, or a comparison not done on words), and then once, where the value is
defined (a phi at the start of its block), which every use comes
after: a split is a `band` for the low limb and a `bsh` and a `band`
for the high one. A word made before a loop is not split again each
turn. A word that only moves (from one builtin to another, through a
phi, a `select` or a `freeze`, or from `lw` to `sw`) is never split,
and a phi or `select` of such words moves one register, not two.

The sources are few, and anything else keeps its limbs:

- the `i64` result of a word builtin (`lw`, `csrr`, `tex`, `tins`,
  `wadd` through `wsh`, and the float builtins that return an `i64`:
  Words and the machine), which is the word the instruction wrote;
- a `sext` or `zext` to `i64` of an integer of 32 bits or fewer: the
  `zext`'s word is the value itself, which is also its own low limb
  with a high limb of zero, so it is never split, and nor is a phi,
  `select` or `freeze` of such values and constants 0 to 2³² − 1;
- an `i64` constant within the range;
- a guarded add: `add i64 %x, K` for a constant `K` of 0 or more, in a
  block that a branch on `icmp` of the same `%x` against a constant `N`
  (0 up to the largest word) bounds from above, `%x < N` with `ult` or
  `uge` or `%x <= N` with `ule` or `ugt`, read on the side of the branch
  the block is on. The bound's edge must dominate the add (its target has
  only the branch's block as predecessor, and dominates the add's
  block), and `N - 1 + K` or `N + K` must still fit a word. The rule
  reads the value's range off the compare, so it needs no induction
  over the loop: `%x` is below `N` wherever the add runs, whatever
  `%x` was before, and the sum is below `N + K`. `unsigned` takes it
  too when that sum is at most 2³² − 1. A counter that a loop's top test
  bounds this way (`for i in 0..64`: its phi, fed by 0 and by the add)
  is then a word through the loop's phi like any other, and its compare
  and its step are one instruction each (`bge` or `blt`, `addi`);
- a `phi`, `select` or `freeze` all of whose inputs are one of these;
  a loop's phi fed by a builtin each turn qualifies.

The guarded add has limits, each one a rule, not a missed case: the bound
is unsigned (`slt` bounds a value from above but not from below, so a
negative `%x` would make the sum negative or wrap), a constant (a bound
in a register may be any 64 bits), tested before the add (a loop that
tests at the bottom, after the add, has no guard in front of it), and `K`
is not negative (`add %x, -1` under `ult N` can give −1, which is a
word but not unsigned). A counter not bounded this way keeps its limbs.

Other `i64` arithmetic (`add` without such a guard, `sub`, `mul`, `shl`
and the rest) is not a source, even on two values that fit: the result
can leave the range (a product of two words, or the largest word plus
one), and no operation here checks. Neither is an `i64` loaded from
memory, a parameter or a call's result, which can hold any 64 bits (but
see the next section for a local function's); the memory layout is
unchanged, so a word stored is split there, and so is a word passed to or
returned from a function that is not local, whose values arrive as limbs.

A comparison of two words, or of a word and a constant in the range,
compares the words: one `cmp` and a `tlut` for a value, or one
compare-and-branch when a branch uses it. A word's order is the signed
order of its `i64`, so `eq`, `ne` and the signed predicates always take
this path. The unsigned ones do only when both sides are known not to
be negative (a `zext`, a phi, `select` or `freeze` of those, or a
constant from 0 up), since `i64`'s unsigned order puts every negative
value above every other; otherwise they compare limbs as before.

### Arithmetic whose result is only wrapped

An `i64` `add`, `sub` or `mul` is not a word source (above): its result
can leave the word's range. When every use of the result wraps it to a
word anyway, the range does not matter, and the operation is one word
instruction on the words of its operands, with no limb made (`wrap_only`
in `rust/tc/src/ll/lower/word.rs`). The common shape is `lw`, plus or
minus a constant, then `sw`: a counter in the kernel's tables.

Why it is sound. A join of limbs into a word (`join_word`) yields the
value wrapped to 27 trits, and `detrytus.sw` and the other builtins
below keep a word, so the `i64` they see is already `x` modulo 3²⁷. A
word `add`, `sub` or `mul` wraps there too, and arithmetic modulo 3²⁷
commutes with add, sub and mul over the integers: the word op on the
wrapped operands is the wrap of the exact result. That is the `i64` the
limbs hold as long as the exact result does not itself wrap at 2⁶⁴,
which the operation must show:

- an `add` or `sub` whose operands are both words (or constants within
  the range) cannot, since the sum is under 2⁴³;
- an operation marked `nsw` cannot, by what `nsw` says; its operands may
  be words, other such operations, or limb values (the join of the
  operand is then taken, which is exact because the result is only
  wrapped);
- a `mul` without `nsw` can pass 2⁶⁴ even for two words, so it is never
  a word op, and neither is an `add` or `sub` without `nsw` that has an
  operand known only as limbs.

No overflow check is needed, and none of this changes a value the
program can see.

A result qualifies when every use is one of:

- an `i64` argument of a builtin that wraps it to a word: `detrytus.sw`,
  `csrw`, `tex`, `tins`, `fence.vm`, `wadd`, `wsub`, `wmul`, `wmulh`,
  `wdiv`, `wrem`, `wmin`, `wmax`, `tmin`, `tmax`, `wcmp`, `wsh` and
  the float builtins (`fadd` through `fclass`)
  (`wraps_i64_args`; each takes its `i64` arguments through `word()`, so
  the lowering reads their words);
- an operand of another such operation that itself qualifies.

Any other use needs the exact `i64`: a store of the `i64`, a compare, a
call argument, a return, a `phi`, a `trunc`, a shift. The analysis is a
backward greatest fixed point: every candidate starts in, and a use of
the second kind takes the candidate and, through it, its operands out.
A sum that is stored by `sw` and also compared keeps its limbs. A
qualifying value is held as a word but is **not** a word source:
`in_word` and `unsigned` do not see it, so it never reaches a word
compare, a split, a word parameter or a return. Reading one as an `i64`
(through `leaves_of`) would split its value modulo 3²⁷, which is not the
`i64`, so the lowering refuses with an internal error (`only reaches a
word (wrap_only) but is read as an i64`) instead of guessing. The error
means the analysis missed a use: a new `Op` left out of `instr_uses`, or
a builtin in `wraps_i64_args` that now reads an argument as limbs. A
function with no such operation is translated as before.

Signed division and remainder. An `sdiv` or `srem` of `i64` whose
operands are both words is one `div` or `rem` on the words, and its
result is a word (a source for `in_word`, not for `unsigned`: a quotient
may be negative). The instruction truncates toward zero and a remainder
takes the dividend's sign, as LLVM's `sdiv` and `srem` do (docs/isa.md,
`div` and `rem`), and the quotient's magnitude is at most the dividend's, so it
is a word; `INT_MIN / -1` cannot arise from words. Division by zero is
undefined in LLVM, and rustc checks for a zero divisor before it
divides, so only undefined behaviour reaches it, and it traps on every
path: a word `div` or `rem`, a narrow type, and the limb helpers. An
`sdiv` or `srem` with an operand held as limbs still calls `ll$sdiv64`
or `ll$srem64`, and `udiv` and `urem` always do (or divide inline by a
small constant): they need both operands known not to be negative, a
state the analysis does not have.

### Words across calls to local functions

The translation is of a whole program, so some functions are known to
be reached only by direct calls from translated code. For those the
calling convention is free to change, and an `i64` parameter or result
that is always a word travels in one register instead of two, with the
callee treating it as a word source (`rust/tc/src/ll/lower/abi.rs`).
The rule is the program's, not the linkage's: an `internal` function and
an `external` one of a crate that nothing else calls are the same.

A function is **local** when it is defined and reachable and none of
these holds. Every other function keeps limbs for every `i64`:

- it is a root (the assembly calls it, or it is the entry): roots are
  the convention boundary, and assembly may call only roots;
- it is an alias's target, since the assembly may use the alias;
- it takes varargs;
- its address is used: any mention that is not the callee of a call
  (stored, cast, compared, passed or returned, in a global's
  initialiser), because a call through the address passes limbs;
- some call of it names a signature other than its definition's.

`memcpy`, `memmove`, `memset` and `abort`, which the lowering calls by
name with limbs, keep limbs the same way.

Each `i64` parameter and each `i64` result of a local function is in one
of three states, decided once for the whole module, so a caller and its
callee cannot disagree (a fourth, **Low32**, is for a parameter only and
is given after them, below):

- **Unsigned**: every value that comes in is 0 to 2³² − 1. One register,
  a word source and an `unsigned` one in the callee, and a `trunc` to
  `i32` of it is free.
- **Word**: every value fits a word. One register and a word source,
  but not unsigned: a parameter that is passed −9 is a word, and the
  callee's `trunc` to `i32` has to mask the low 32 bits (a `li` and a
  `band`), where limbs gave the low limb for nothing. (A parameter that
  is only truncated is **Low32** instead, below.)
- **Limbs**: some value is not known to fit, such as a load or a
  parameter of a root. The old convention, two registers.

A parameter is as good as the worst argument of any call of its
function. An argument is good when the caller already knows it as a
word (its own word analysis, which includes its own word parameters and
the results of local functions it calls), is a constant in range, or is
`undef` or `poison`, which count as the best. One call that passes a
load keeps that parameter on limbs for every caller. A result is as good
as the worst value of any `ret`: a function that returns a word on one
path and a load on another returns limbs on all. The states start at
Unsigned and fall until stable, so a cycle of calls (a recursive walk)
stays a word unless something wide enters it. Each parameter and result
has its own state, so a function can take one word and one pair of limbs.

The convention for a word is the old one with the second register
dropped. Arguments still fill `a0` to `a5` in order and then the stack,
a word taking one slot where an `i64` took two. A word result comes back
in `a0` alone. In the callee a word parameter is a word from its first
instruction, split once, where it is defined, only if a use needs its
limbs; in the caller a call's word result is a word source. Indirect
calls, the wide-integer helpers and everything on the list above keep
limbs, and a word that crosses to one of them is split at the call, as
before.

The saving is the marshalling at calls into local functions: the caller
builds one register instead of two (a small negative constant is one
`li`, not two), the callee no longer joins two limbs into the word it
wants (about twelve instructions before a `sw` of an `i64`), and a result
that is compared or stored stays a word, which also frees registers in
the caller's loops. It can move cost as well: a Word parameter that the
callee truncates and also reads in some other way gains a mask there. One that the callee
only truncates does not, because of Low32:

**Low32** (#133). If every use of a local function's `i64` parameter is a
`trunc` to `i32` or narrower, and it has at least one, the callee cannot
tell the value from its low 32 bits, and those travel in one register,
whatever the callers hold: a word, a word that is not unsigned (−10), or
limbs. It is a fact about the callee's uses, not about the callers'
values, so it is given after the states above settle, to a parameter
that is not already Unsigned (which is one register as it is), and
nothing flows out of such a parameter: a trunc is its only reader, so the
settled table stays a fixed point. The caller passes the low limb of the
argument (for a constant, only its low 32 bits are made, at the call: 2³² − 10 for −10),
never the argument as a word; the callee takes the register as a word and
unsigned, so the `trunc` is free, with `nuw` or without, and a `trunc`
to `i8` or `i16` masks that register as usual. A parameter that is also
compared, stored, passed on, returned, in a phi, truncated to more than
32 bits, or not read at all, keeps the state above. A result is never
Low32. A caller's mask for a value it holds as a word is made where that
word is defined, as for any use of its limbs.

### Pointers

A pointer is an unsigned 32-bit number, as LLVM sees it, which a
program running above address 0 needs no more of: its addresses, and
the bytes that stand for them, are the same numbers. A kernel runs
below 0 too (trylobite's code near −68 900, its device pages from −9 to
−1 pages), so `--signed-pointers` makes pointers signed: in a register
a pointer is the address itself, below 0 or above, reaching ±2³¹
trytes balanced around 0 as the machine's addresses are. Where it
meets memory or an integer it becomes its 32 bits in two's complement
and back:

- a pointer is stored with `bst`, which stores 2³² more for a
  negative address, and loaded with `blds`, which reads the top byte
  back as signed (isa.md 7.8), so it costs what a `u32` does;
- `ptrtoint` gives the 32 bits (2³² more when the address is below 0),
  `inttoptr` takes the signed value of the low 32;
- a pointer in static data is those bytes, worked out from the label
  by the assembler; a number made into a pointer is its own bytes.

Comparisons of pointers compare the addresses. That is LLVM's
unsigned order wherever both sit on the same side of 0, which holds
for any two addresses in one object as long as no object straddles
address 0; page 0 is never mapped for that and other reasons. Copies
(`memcpy`) and arithmetic (`getelementptr`) are unchanged: one moves
bytes, the other adds to the address.

It costs time, not room: on trylobite's sort benchmark, whose programs
load pointers all the time, 10% more steps (810 to 892 million) and
about 2% more code. So it is a switch, for the code that needs it.

## Calls and frames

Calls follow abi.md: each scalar argument takes one of `a0`..`a5`, a
slice or a 64-bit integer two, and words after the sixth go on the
stack, the seventh at `0(sp)` (abi.md 2.2): core's formatting calls
`pad_integral` with eight. A result of one or two scalars comes back in
`a0` and `a1`: rustc's IR has already split a small struct or tuple into
those scalars, so they follow abi.md 2.3's rules for scalars, and its
rule for aggregate results, which returns them in memory, does not
apply. A larger Rust result comes back through the pointer rustc passes
as an ordinary first argument (`sret`), which ll does not hand back in
`a0`, as abi.md 2.3 allows. (An `i64` that is a word, passed to or returned from a
function only called directly, takes one register, or a trunc-only
parameter its low limb alone: Words across calls to local functions.) A call through a function pointer (a trait object's vtable, a
`fn` value) is `jalr ra`. An `alloca` gets room in the frame, below
`s0`. Static data is emitted byte by byte; a pointer in it is four
trytes worked out from the label by the assembler. An `alias` is
another name for what it aliases.

### Alignment

Some of core relies on alignment: `fmt::Arguments` tells a pointer to
its arguments from the length of a plain string by the pointer's low
bit, which is 0 only because the arguments are aligned to 4. So what
LLVM asks to align is aligned, in the binary sense: the address is a
multiple of the alignment. Static data gets `.balign N`, which the
assembler turns into padding (assembler.md). An `alloca` with an
alignment of 2 or more is placed against a base register made at the
function's start, `s0` plus an offset rounded down with `band` against
−A, since the frame pointer itself may be anywhere; the frame has A − 1
trytes to spare for it.

## Floating point

`f32` and `f64` are IEEE 754 binary floats, which run on the binary
floating point coprocessor, a device on page −15 (`docs/platform.md`);
the core's own floats are ternary (isa.md 7.11) and do not stand in
for them. A `float` is held as the integer of its bits, one word, a
`double` as a 64-bit integer, two; in memory both are the IEEE 754
bytes. Those are the words the coprocessor takes, so an operation is
its operands stored into A and B, the operation into OP, and the
result loaded from R. When the IR is read (`ir.rs`, `expand_float`),
each floating-point operation becomes such an `Op::Fpu`, or calls and
integer operations where the coprocessor has no operation:

- `fadd`, `fsub`, `fmul`, `fdiv` are `FPU_ADD` and the rest; `frem`
  calls `fmod`;
- `fcmp` is one `FPU_CMP`, whose answer the lowering turns into 0
  (less), 1 (equal), 2 (greater) or 3 (unordered), and each predicate
  one or two integer comparisons of that;
- `fptosi`, `fptoui`, `sitofp`, `uitofp` to and from 32 or 64 bits are
  `FPU_TO_I32`, `FPU_FROM_U64` and the rest, extending or truncating
  narrower integers; 128 bits call `__fixdfti` and kin; `fpext` and
  `fptrunc` are `FPU_CVT`;
- Rust's `as` casts are `llvm.fptosi.sat` and `llvm.fptoui.sat`; the
  coprocessor's conversions (and `__fixdfti` and kin for 128 bits)
  already saturate and turn a NaN into 0, so 32 bits and wider is one
  operation, and narrower ones are clamped after;
- `fneg`, `llvm.fabs` and `llvm.copysign` work on the sign bit;
- `llvm.sqrt`, `fma`, `fmuladd`, `minnum`, `maxnum`, `minimumnum` and
  `maximumnum` are coprocessor operations; `floor`, `ceil`, `trunc`,
  `round`, `rint`, `roundeven`, `nearbyint`, `minimum` and `maximum`
  call library functions (`floorf`, `fminimum`, ...).

The library functions are our own, in `rust/tc/src/ll/lower/float.ll`,
written in LLVM IR as `lower/wide.ll` is, and translated with the
program; only what the program calls is lowered, so a program without
floating point pays nothing. They do their arithmetic on the
coprocessor: rounding to an integer cuts fraction bits off, or adds and
takes away 2^52 for ties to even; `fmod` is long division of the
significands, which is exact; conversions from 128 bits convert the top
64 bits with a sticky bit and scale by a power of two, so they round
once. The `float` versions widen to `double` and narrow the answer,
which is exact for all but those conversions, which have their own.
`rust/tc/tests/float_lib.rs` runs each against the host's answers.

Floating point brought in what core's float code needs: `llvm.ctlz`,
`llvm.umin` and the like on 64- and 128-bit integers, `llvm.ctpop`,
`llvm.fshl`/`fshr` (funnel shifts) and `llvm.ucmp`/`scmp`. Core's
formatting of floats (`{}`, `{:.3}`, `{:e}`) works: Grisu with Dragon
as its fallback, as on any target. It is not small: most of
`rust/tc/tests/ll/floats.rs` is float formatting.

### Without the coprocessor

A system may leave page −15 unmapped and give its programs the
machine's ternary floats instead, through the `detrytus.f*` builtins
(Words and the machine); an `f32` or `f64` that slipped into such a
program would fault at its first coprocessor operation. With
`--no-binary-float`, `detrytus ll` refuses it at translation:

```
detrytus: prog.ll:12: @_ZN4prog3avg17h…E: uses the binary floating point coprocessor (--no-binary-float): %q = fdiv double %s, %n
```

The error names the function and the IR line. A call into a library
function that uses the coprocessor is named at the caller (`calls @floor
(lower/float.ll), which uses ...`). Only the functions translated are
checked, those the roots reach, so core's float code a program does not
call fails nothing, as it costs nothing. What the coprocessor never
sees passes: `fneg`, `llvm.fabs` and `llvm.copysign` on the sign bit, a
`bitcast`, and `frem` on doubles (`fmod`, integer long division); the
`float` `fmodf` widens to `double` on the coprocessor and is refused.
The check is of the code `detrytus ll` writes, which reaches page −15
only through `Op::Fpu`; a pointer the program forms to that page itself
is a memory access like any other. A library function the program reaches other than
by a call (its address taken) is named itself, in `lower/float.ll`.
`--prune` writes IR rather than code and does not take the option.

## Atomics

The target, `riscv32imac`, has atomics up to 32 bits, so core's
`AtomicU32`, `AtomicBool` and the rest come out as LLVM's `load atomic`,
`store atomic`, `atomicrmw` and `cmpxchg`. Bytes in memory are trytes,
four to a `u32`, while detrytus's atomic instructions work on whole
words (isa.md 7.9), so an atomic `u32` cannot be one `amoadd`. Instead
the program has one lock, a word `ll$held`, and every atomic
operation becomes its plain operations between taking it and giving it
back: `atomicrmw max` is a load, a comparison, a select and a store,
`cmpxchg` a load, an `eq`, a select and a store. Taking the lock is a
call to `ll$lock`, which spins on `amoswap.aq` until the word was 0;
`ll$unlock` puts 0 back with `amoswap.rl`. Both are `jal t6` helpers
that change only `t2`..`t6` (`hcall` in alloc.rs), as the load and
store helpers do.

One kind takes no lock: a Relaxed load (`monotonic` or `unordered`)
of one tryte, an `i8`, so a `bool`'s or a `u8`'s, is a plain `lt`. A
single tryte is single-copy atomic (isa.md 5.5; with harts running in
parallel, #114 has to keep it so: a tryte store into a host word holding
its neighbours must be an atomic update of that word), and Relaxed asks only
for that and for coherence, which loads from one address keep by
themselves. Every locked operation stores to the tryte at most once,
with its final value (a failed `cmpxchg` stores the old value back),
so the load sees the value before it or after it, never one between.
The back end reuses only loads of a global by name, never one through
a register as this one is, so a spin loop on a flag reloads it on
every turn. The rest keep the lock:

- Stores, even Relaxed ones, and every read-modify-write: a plain
  store could land between another hart's locked load and store of the
  same tryte, and be lost.
- Anything wider than a tryte, which is several tryte accesses and
  can tear.
- Acquire and stronger. Under the lock, a Release store is ordered
  only by `ll$unlock`'s `amoswap.rl`: the writer's earlier data stores
  and its flag store all precede the unlock in global memory order, but
  not each other. A lock-free Acquire load (`lt` and `fence r, rw`)
  could therefore see the flag before the data. Taking the lock to read
  is what orders it after the writer's unlock, so a plain load and a
  fence are not enough.

A fence between threads that is acquire, acq_rel or seq_cst becomes a
bare `fence`, then the lock taken and given back, in that order. A
lock-free Relaxed load is outside the lock: the `fence` orders it
before the lock's `amoswap.aq`, and if that load saw a store made under
the lock, the lock can only be taken after that store's unlock, whose
`amoswap.rl` follows everything its hart did before it; what follows
the fence comes after the `amoswap.aq` (isa.md 5.5, rule 3). So
`while !READY.load(Relaxed) {} fence(Acquire)` sees what the writer
stored before setting `READY`. The bare `fence` also orders earlier
stores before later loads, which a seq_cst fence needs when the loads
take no lock. A release fence becomes nothing: every store and
read-modify-write after it takes the lock, whose unlock's `amoswap.rl`
orders everything before it, lock-free loads included, and a hart that
synchronizes with that store does so through the lock (a locked load,
or a lock-free load and an acquire fence). A `syncscope("singlethread")`
fence becomes nothing, as a hart sees its own accesses in order. The
cost is a lock round trip per acquire-side fence, 13 steps.

So atomic operations are atomic against each other on any number of
harts, which is what Rust promises; a plain access racing an atomic
one is undefined behaviour in Rust anyway. A thread preempted while it
holds the lock makes others spin until it runs again, which is slow but
correct. `atomicrmw` on floats and the wrapping increments
(`uinc_wrap`) are refused.

## Words and the machine

A kernel handles what no user program does: whole ternary words
(saved registers, system-call arguments, page-table entries, messages),
CSRs, and the instructions only ring 0 runs. Rust reaches them through
builtins, functions named `detrytus.*` that the translator turns into
the instructions in place instead of calls. Rust declares them with
`#[link_name]`:

```rust
unsafe extern "C" {
    #[link_name = "detrytus.lw"]
    fn lw(p: *const u8) -> i64;
}
```

A word is an `i64` on the Rust side: its value, which a word holds up to
±(3²⁷ − 1)/2, about ±3.8 × 10¹², so an `i64` holds every one exactly and
Rust's own arithmetic and comparisons work on it. The translator joins
the two limbs into one word on the way in (`mul`, `add`) and splits a
word into limbs on the way out (`band`, `bsh`); a value outside
a word's range does not survive the trip. A builtin's result stays the
word it is until something needs its limbs (64-bit integers that fit a
word), so a builtin given another's result, in the same block or
through a phi, takes the word as it is: a chain of word builtins costs
an instruction each (and `wcmp` a `band`), plus joining any arguments
that are limbs, and a split only if the result meets `i64`
arithmetic, memory, a call, a return, or a comparison not done on
words.

| Builtin | Does |
|---------|------|
| `lw(p) -> i64`, `sw(p, w)` | the aligned word at `p` (a misaligned one traps) |
| `lw32(p) -> i32` | the aligned word at `p` as an `i32`, for a word known to fit one (a state, a small count): one `band` instead of the four that split a word into limbs |
| `csrr(csr) -> i64`, `csrw(csr, w)` | a CSR, by number (isa.md 8.2); `csr` must be a constant |
| `tex(w, pos, len) -> i64`, `tins(w, v, pos, len) -> i64` | a trit field of `w`, and `w` with it replaced by `v` (isa.md 7.3); `pos` and `len` constants, `0 ≤ pos`, `1 ≤ len`, `pos + len ≤ 27` |
| `wadd`, `wsub`, `wmul`, `wmulh`, `wdiv`, `wrem(a, b) -> i64` | `add`, `sub`, `mul` (low word), `mulh` (high word of the 54-trit product, so `hi × 3²⁷ + lo` is exact), `div` (truncates), `rem` (sign of `a`) |
| `wmin`, `wmax(a, b) -> i64` | `min`, `max` |
| `tmin`, `tmax(a, b) -> i64` | the trit-wise Kleene AND and OR (isa.md, the trit-function instruction); `tmin(+++, ---)` is `---` |
| `wcmp(a, b) -> i32` | `cmp`: −1, 0 or +1, as one limb |
| `wsh(w, n) -> i64` | `sh`: `w` shifted left by `n` trits, `n` an `i32`; negative shifts right |
| `fence.vm(addr, asid)` | flush translations; a null `addr` or a 0 `asid` means all (isa.md 9.7) |
| `wfi()` | wait for an interrupt |
| `fadd`, `fsub`, `fmul`, `fdiv`, `fmin`, `fmax(a, b) -> i64` | the ternary float instruction of that name (isa.md 7.11) |
| `fsqrt(a) -> i64`, `fma(a, b, c) -> i64` | `fsqrt`; `fma`, `a × b + c` rounded once |
| `fcvt.f.i(n) -> i64`, `fcvt.i.f(f) -> i64` | integer to float, `n` taken as a word (modulo 3²⁷); float to integer, saturating at ±(3²⁷ − 1)/2, NaN giving 0 |
| `fcvt.i.f.rtz(f) -> i64` | `fcvt.i.f.rtz`: float to integer toward zero, as Rust's `as` within a word's range (it saturates at a word's bounds, not an `i64`'s) |
| `fcmp(a, b) -> i32` | `fcmp`: −1, 0 or +1 in the total order, NaNs included, as one limb |
| `feq`, `flt`, `fle(a, b) -> i32` | +1 true, −1 false, 0 if an operand is NaN, as one limb |
| `fclass(a) -> i32` | the class code, −4 to +4, as one limb |

The arithmetic builtins give what the instruction gives: a result
wraps at 27 trits as the ISA does (nothing is checked here), and
`wdiv` and `wrem` by zero trap with cause +10, as the instructions do.
Negation needs no builtin: `wsub(0, x)` negates trit by trit in balanced ternary.

A float builtin works on ternary floats (isa.md 7.11), not on `f32` or
`f64`: a float is a word, its exponent in the top six trits and its
significand in the rest, so it is an `i64` here like any word, and a
chain of float and word builtins stays in registers as words do. All
round to nearest, the all-zero mode field, but for `fcvt.i.f.rtz`,
which truncates; the other modes have no builtin until something needs
one. Most raise flags in `fcsr`, which `csrr` reads, so none is
left out, even when its result is unused. Negation is `fsub(0, x)`:
negating the word would negate the exponent too.

Each is a call to Rust, so it is never left out or moved past other
memory accesses: `lw` and `sw` serve device registers as well as
memory. `tret` and trap entry have no builtin: they belong in the
assembly stub around the Rust code, which saves and restores every
register.

## Size

Faithful bytes cost room: a `u32` in memory is four trytes to read
and join, and every wrap is a `band`. Memory has to stay a byte a
tryte, since LLVM reads integers as bytes and bytes as integers
(`memcpy` of a struct, a `u64` read as two `u32`s), so a value cannot
simply live in a word there. What helps instead:

- **Binary loads and stores.** A 4-byte load or store is one
  instruction, `bld` or `bst` (isa.md 7.8), at any address: the
  machine joins or splits the bytes. A 2-byte one is a call, `jal t6`,
  to a helper (`ll$ld2`, `ll$st2`) emitted once, with the address in
  `t5` and the value in `t4`. The helpers change only `t2`..`t6`,
  which the register allocator knows (`hload` and `hstore` in
  alloc.rs), so values in other registers stay.
- **Large constants made once.** A constant beyond `addi`'s range
  costs two instructions; one a function makes four times or more
  (mostly 2³² − 1, the mask that wraps 32-bit results) is made once at
  its start.
- **Folding.** The signed form of a constant is worked out at once,
  and 64-bit operations leave out halves known to be zero.

On trylobite, a Rust hello is 367 trytes, its runtime included, an
echo written with iterators 596 (671 before these), against 147 for
the Trice echo, and `rfact`, which prints a table of 64-bit factorials
with `println!`, 3 960 (5 715 before). `rust/tc/tests/ll/fmt.rs`,
which formats integers, strings, padding and `Debug`, is about 14 000
trytes on the bare machine.

## Not yet

The translator refuses these with an error that names the function and
the line:

- integers wider than 256 bits; for widths other than 64 and 128,
  shifts by a variable amount and division by anything but a constant
  below 2²⁵;
- `half`, `fp128` and the other floating-point types, vectors,
  varargs;
- results of more than four words;
- variable-sized `alloca`;
- `llvm.cttz`; `llvm.smul.with.overflow` and the overflow intrinsics
  `llvm.bswap` and `llvm.bitreverse` on integers wider than a word
  (those of up to 32 bits are done: `umul`, `uadd`, `usub`, `sadd`,
  `ssub`).
