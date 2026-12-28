# detrytus ABI

Version 0.6, **draft**. How compiled code lays out data and calls
functions, so that code from different compilers (Trice first,
[`trice.md`](trice.md); a Rust backend later) and hand-written assembly
call each other with no glue. It builds on the register roles of
[`isa.md`](isa.md) 4.2 and settles what 4.2 leaves open. It says
nothing about any operating system: how a program starts and how it
makes system calls belongs to the OS (for trylobite, its
`docs/kernel.md`).

## 1. Data

### 1.1 Scalar types

| Type | Size | Alignment | Values |
|------|------|-----------|--------|
| trit | 1 tryte | 1 | −1, 0, +1 |
| boolean | 1 tryte | 1 | +1 true, −1 false, 0 unknown (isa.md 4.2) |
| tryte | 1 tryte | 1 | ±9,841 |
| word | 3 trytes | 3 | ±H27 |
| double word | 6 trytes | 3 | `high × 3²⁷ + low`, two words, low first |
| pointer | 3 trytes | 3 | an address |
| float | 3 trytes | 3 | isa.md 7.11 |

Every integer type is signed; there are no unsigned types to extend.
A tryte loaded with `lt` keeps its value in a full register, so a value
in a register is always the value itself, whatever type it came from.
Code that narrows a register to a tryte (to store it, or to pass it as
a tryte) keeps its low 9 trits, which is `st`'s behaviour.

The null pointer is 0.

A double word (Tryst's `DWord`) puts its low word first, at the lower
address, as the ISA orders its two-word values (isa.md 7.9's `wrs`
deadline, 8.2's 54-trit counters).

A slice (Tryst's `[T]`) is two words: the address of its first element,
then its length in elements. An empty slice may have any address.

### 1.2 Centred layout

A word-aligned object is centred on its address, like every aligned
unit (isa.md 5.2). Its address is a multiple of 3 and names the centre
of its first word, so the object begins one tryte below its address. An
object with alignment 1 begins at its address.

Struct fields are placed in declaration order by the rule the assembler
uses for `.word` and `.tryte` (assembler.md, Layout), measured from the
struct's address:

1. A cursor starts at −1 for a word-aligned struct, at 0 otherwise. A
   struct is word-aligned when any field is.
2. A field of alignment 1 goes at the cursor, which then moves past it.
3. A word-aligned field goes at the first multiple of 3 whose tryte
   below is at or after the cursor, and the cursor moves past its last
   tryte.
4. The struct's size runs from its first tryte to its last, rounded up
   to a multiple of 3 when it is word-aligned, so that arrays tile.

```
struct example {        offset   trytes
    int   a;              0      -1 .. 1
    tryte b;              2       2
    tryte c;              3       3
    int   d;              6       5 .. 7     (tryte 4 is padding)
};                       size 9, word-aligned
```

An array's elements follow one another at a stride of the element's
size, and the array's address is its first element's. A struct of words
only has the familiar offsets 0, 3, 6 and so on.

### 1.3 Enums

An enum (Tryst's, [`tryst.md`](tryst.md); Trice has none) is a tag
saying which variant it holds, then that variant's payload:

1. The tag holds the variant's index, counted from 0 in declaration
   order.
2. The tag is a tryte, unless any variant's payload has a word-aligned
   field, in which case the tag is a word and the enum is word-aligned.
3. Each variant is laid out as a struct (1.2) whose first field is the
   tag and whose other fields are the variant's, in order, so its
   payload starts at the tag's end.
4. The enum's size is its largest variant's, rounded up to a multiple
   of 3 when it is word-aligned.

A fieldless enum, whose variants carry nothing, is its tag alone: one
tryte.

```
enum Shape {            tag     payload offsets
    Dot,                  0       (none)
    Circle(Word),         1       3
    Line(Word, Tryte),    2       3, 5
};                       tag a word at 0 (-1 .. 1), size 9, word-aligned
                         (Line ends at tryte 5: 7 trytes, rounded up)

enum Key {              tag     payload offsets
    None,                 0       (none)
    Char(Tryte),          1       1
    Pair(Trit, Tryte),    2       1, 2
};                       tag a tryte at 0, size 3
```

## 2. Calls

### 2.1 Registers

The roles are isa.md 4.2's:

| Register | Name | Role | Kept across a call |
|----------|------|------|--------------------|
| `r1`..`r6` | `a0`..`a5` | arguments; results in `a0`, `a1` | no |
| `r7`..`r13` | `t0`..`t6` | temporaries | no |
| `r-1`..`r-9` | `s0`..`s8` | saved; `s0` the frame pointer when there is one | yes |
| `r-10` | `gp` | global pointer, set once at start | never changes |
| `r-11` | `tp` | thread pointer, reserved | never changes |
| `r-12` | `ra` | return address | no |
| `r-13` | `sp` | stack pointer | yes |

### 2.2 Arguments

The first six arguments go in `a0` to `a5`, one register each, in
order. A tryte, trit or boolean argument travels as its value in a full
register.

Arguments after the sixth go on the stack: at the call, the seventh is
the word at `0(sp)`, the eighth at `3(sp)`, and so on. The caller makes
that room and owns it.

A double word or a slice argument takes two argument places, as if
it were two word arguments: the low word then the high, or the address
then the length. It never splits between `a5` and the stack: when only
`a5` is left, the whole value goes on the stack, and `a5` stays unused.

A struct, enum or array argument is passed as a pointer to a copy the
caller makes; the callee may change the copy.

Tryst has one exception. A **one-word struct**, which is a `Copy` struct
whose only field is a word, a raw pointer or another one-word struct
(tryst.md section 7), is passed as that word, in the next argument
place. Other compilers have no such type: where an `extern fn` in Tryst
takes one, the other side declares a word. In memory its layout is
section 1's, as for any struct.

### 2.3 Results

A result of one word or smaller is in `a0`. A result of two words is in
`a0` (the first) and `a1` (the second): a value and a status, or a
pointer and a length. A double word comes back as its low word in
`a0` and its high word in `a1`, and a slice as its address in `a0` and
its length in `a1`. A larger result is written to memory the caller
provides: its address is passed as a hidden first argument in `a0`,
which moves the visible arguments along by one. The callee need not
hand that address back: after the call `a0` holds nothing the caller
may rely on.

A struct, enum or array result, whatever its size, is returned the same
way (except Tryst's one-word struct, 2.2, which comes back in `a0`): in
memory the caller provides, never in registers: the one-word and
two-word rules are for scalars, double words and slices. So an aggregate
has one form wherever it goes, the layout of section 1 in memory, as it
does as an argument (2.2), and neither side packs its trytes into a
register or unpacks them. A Tryst method's receiver is a visible
argument: the hidden address comes before it.

This rule is for an aggregate the function returns as one. A compiler
that has already split a value into scalars returns those scalars by
the rules above: rustc's IR gives a small Rust struct or tuple back as
one or two scalars, which `detrytus ll` returns in `a0` and `a1`
([`rust.md`](rust.md), Calls and frames). Those are scalars, not
aggregates.

A function that can fail and otherwise returns a value that is never
negative reports failure as a negative result, compared by sign or by a
named constant, never by a bare −1.

### 2.4 The stack

The stack grows toward negative addresses. `sp` always holds a multiple
of 3 and points at the last word pushed, so a push is `addi sp, sp, -3`
then `sw x, 0(sp)`. A function that needs a frame lowers `sp` once on
entry by a multiple of 3 and raises it by the same amount before it
returns. There is no red zone: memory below `sp` may change at any time.

A function may end in a tail call: it restores what it saved and gives
its frame back, so `sp`, `ra` and the saved registers are as it found
them, then jumps to the callee, which returns to the function's
caller. A return address therefore names the caller's caller's call
site, not a call of the function on the way. Nothing the callee is
handed may point into the frame given back, and its stack arguments
would be in it, so a function makes a tail call only to a callee whose
arguments all go in registers.

A frame holds, from the top: the saved `ra` (functions that make calls),
the saved `s` registers it uses, then its locals. Placing the most used
locals nearest `sp` lets `c.lwsp` and `c.swsp` (isa.md 6.1) reach them.

A function with a frame pointer sets `s0` to the value `sp` had on
entry, and saves `ra` at `-3(s0)` and the caller's `s0` at `-6(s0)`, so
a debugger can walk the chain. Other functions need not keep one.

### 2.5 Code

A function's entry point is an aligned word. A return address may name
slot B of a bundle (isa.md 6.1), so a function returns with `jalr zero,
0(ra)` (`ret`), never by adding to `ra`.

### 2.6 Closures

A closure (tryst.md section 24) is a value laid out as a struct
(1.2) of what it keeps of each name it captures, in the order its body
first uses them:

- a value it copies or moves in is that value, laid out as in memory;
- a name it borrows, `let` or `inout`, is a pointer to the borrowed
  place, except a slice, which is a view already and is kept as its
  address and length.

A closure that captures nothing has size 0. A closure value is an
aggregate, so it is passed and returned as one (2.2, 2.3).

A closure's code is a function whose first argument, after the hidden
address of an aggregate result, is the address of the closure's value;
its own parameters follow, as any function's do. The code reads its
captures from that value and changes an `inout` one through the
pointer, so the value itself is changed only by a `FnOnce` closure,
which a call uses up.

Each closure has a type of its own, and a function that takes one is
made once for each closure type it is given (tryst.md section 13), so a
call through a closure calls that closure's code by name: nothing is
called through a pointer and nothing is boxed. A closure written in a
generic function has a type, and code, for each instance of that
function. A function or method passed where a closure is taken is a
value of size 0, whose type names the function, and a call through it
is a call of that function.

### 2.7 Dropping

Where a type needs dropping (tryst.md section 29), Tryst makes one
function that drops a value of it: the value's address in `a0`, no
result. It calls the type's own `drop`, then drops the value's parts.
A `sink` argument is the callee's to drop, whether it is passed in
registers or by address. An `extern fn` drops nothing, so Tryst does
not give one such a value.

## 3. Symbols

A program assembled from one source shares one symbol table among all
its names (assembler.md, Includes); one linked from objects shares its
global names (linker.md). A compiler
emits a function or global under its source name, so listings and the
debugger show it, and names the labels it invents with a `$`, which
assembly names may contain but source identifiers may not. Tryst names
a closure's code after the function it is written in, then `.$c` and
the closure's number (`main.$c0`), and a type's drop function (2.7) as
its `Drop` method would be named, then `.$all`.

A name another object uses is made `.global`. The object format and
the linker are in [`linker.md`](linker.md); a Rust backend will use
them as well.

Two functions are named by Tryst's library and defined by the target,
and only a program that uses the heap or prints needs them (tryst.md
sections 30 and 31). Both follow section 2:

| Symbol | Takes | Gives |
|--------|-------|-------|
| `tryst_brk` | `a0`, an address memory should reach, or 0 to ask | `a0`, where memory ends now, or a negative number |
| `tryst_write` | `a0`, 1 for output or 2 for errors; `a1`, an address; `a2`, a count of trytes | nothing |
