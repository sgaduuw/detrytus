# Tryst stage 5: the compiler in itself

Status: design agreed with the owner, 2026-12-31: option A in each of the
five decisions below. Input to one plan for each part. Builds on the
language design (`2026-12-13-native-language-design.md`, "Staging", stage
5), the stage 4 design (`2026-12-24-tryst-stage-4-design.md`),
`docs/tryst.md`, and trylobite's roadmap, milestone 4 (trylobite#214).

Each figure says how it is known: MEASURED, TRACED in the source, or
REASONED from what was measured. Measured on detrytus `2828e87` and
trylobite `9214c5db`, on an Apple M3 Pro.

## Intent

The Tryst compiler is a Rust program that runs on the host. Stage 5
writes it in Tryst, so that trylobite can build its own programs.

What success looks like:

1. The compiler in Tryst, built by the Rust one, compiles its own source
   to the same assembly as the Rust one does, byte for byte. That is the
   roadmap's fixed point, and more: the two compilers agree.
2. In the guest, an installed compiler and assembler build a new compiler
   and a new assembler from source, and those images equal the host's.

## What has to move

Lines with comments, without unit tests (MEASURED):

| Part | Lines | Why |
|------|------:|-----|
| `rust/tryst/src` | 24,368 | the compiler |
| `rust/tc/src/alloc.rs`, `alloc/fold.rs` | 2,490 | the back end it shares with Trice: registers, inlining, tail calls |
| `rust/asm/src` | 3,980 | the assembler; some 1,300 of these, the linker, objects and listings, do not move |
| of `rust/core/src`: `isa`, `compressed`, `trits`, part of `image` and `float` | about 2,000 | what the assembler takes from the machine: encodings, trits, images, and decimal text to a `Float` |

The library (`prelude.tst`, `library/`) is Tryst already. Trice's front
end and `detrytus ll` do not move, nor does the linker: a Tryst program
is compiled whole, and trylobite links only its Trice programs.

The assembler is in milestone 3's list (trylobite#213). It is taken here
because a compiler in the guest is of no use without it.

## Evidence: can a compiler run in the guest?

The Rust compiler was run on the largest Tryst programs with an allocator
that counts (MEASURED). A block of words counts 3 trytes for 8 bytes, a
128-bit integer 6 for its 16, and text one for one. "Source lines" counts
whole files, some of which a program uses only in part.

| Input | Source lines | Assembly lines | Checked tree, M trytes | Peak, M trytes | Allocations | Host instructions |
|-------|------:|------:|------:|------:|------:|------:|
| the kernel | 8,400 | 18,084 | 4 | 8 | 6.3 M | 5.2 G |
| fsd with tryfs | 22,400 | 27,099 | 11 | 16 | 10.8 M | 10.6 G |
| tryfs, its tests built in | 16,900 | 174,339 | 10 | 37 | 36.9 M | 31.4 G |

These are lower bounds for the same design in Tryst: a small number takes
a whole `Word` there, and an `Option` of a pointer a tag beside it.

### Memory: the compiler should fit, and the assembler does not

A process has 3,280 pages above its start for its image and heap: 64.6 M
trytes (trylobite `include/layout.s`, `USER_TOP`).

**The compiler's** peak has two parts: the checked tree, 500 to 600
trytes for each source line, and the lowering, 150 to 220 for each line
of assembly. For the compiler compiling itself, some 27,000 lines, that
is about 25 M at the kernel's rate of two lines of assembly for each of
source, and 31 M with the rounding of the allocator below. At the rate of
tryfs with its tests, ten for one, it is 59 M and 70 M, which does not
fit (REASONED). The assembler in Tryst, the program most like it, makes
ten for one (36,393 lines from 3,635, MEASURED 2027-01-01), so the larger
figure is the one to plan for. Names and types are therefore held once and referred to by
number, where the Rust holds a `String` or a tree in each place, and
finished code is one text, at 29 to 30 trytes a line where the Rust's
`String`s take 56 to 74. That should bring it to 44 to 46 M (REASONED).
Part 3's plan has the limits that hold it there.

**The assembler** needs more. On the 174,339 lines of tryfs with its
tests the Rust one peaks at 135 M trytes, near 800 for each line
(MEASURED). At that rate a process can assemble some 80,000 lines, and
the compiler's own assembly is 54,000 to 280,000 by the rates above. So
the assembler in Tryst must not keep each line's text and operands as the
Rust does. Its plan sets a limit in trytes for each line, and measures it
from the first pull request.

As built, its heap grows by 74 to 79 trytes for each line, the source
text included (MEASURED, 2027-01-01, the table under "Time"): 13.2 M for
tryfs with its tests. At that rate 280,000 lines take 22 M (REASONED).

### The allocator: too slow as it is

`library/heap.tst` keeps free blocks in one list by address, and takes
the first that fits. The compiler's own sequence of allocations was
replayed through that algorithm, each growth counted as a new block:

| Input | Blocks visited for each allocation |
|-------|------:|
| ipd, all of it | 1,640 |
| the kernel, stopped at three quarters | 2,042 |
| fsd, stopped at just over half | 1,502 |

For fsd that is over 16 G visits, some 80 G steps at about five each, so
near seven minutes in the allocator alone (REASONED). One list for each
small size, blocks of up to 486 trytes, needs no walk for those, and the
rest stay on the one list. In the same replay that visits 1 to 4 free
blocks for each allocation, and takes 20 M trytes for fsd where 16 M are
live, 10 M for the kernel where 8 M are, and 44 M for tryfs with its
tests where 37 M are (MEASURED). A Tryst program that keeps many blocks
gains.

### Time

The emulator ran a Tryst test image at 195 M steps a second on one hart
(MEASURED). How many guest steps replace a host instruction is a guess
until something is ported; from one to three, these follow (REASONED):

| In the guest | Host instructions | Minutes |
|---|---:|---:|
| compiling fsd | 10.6 G | 1 to 3 |
| the compiler compiling itself, at the kernel's rate | 17 G | 1.5 to 4.5 |
| the same, at the rate of tryfs with its tests | 50 G | 4 to 13 |

The assembler is ported, and takes the place of the guess for its part
(MEASURED, 2027-01-01, on the bare machine with its disk; the steps
include reading the source and writing out the result):

| Assembling | Lines | Heap, M trytes | Guest steps | Host instructions, the Rust one | Steps for each |
|---|---:|---:|---:|---:|---:|
| the kernel | 18,388 | 1.4 | 0.25 G | 1.13 G | 0.22 |
| fsd | 27,099 | 2.1 | 0.44 G | 2.01 G | 0.22 |
| the assembler itself | 36,393 | 2.8 | 0.64 G | 3.14 G | 0.20 |
| tryfs, its tests built in | 174,635 | 13.2 | 3.33 G | 17.04 G | 0.20 |

The last takes 23 seconds, 144 M steps a second. So assembling the
compiler, 54,000 to 280,000 lines, takes 7 to 40 seconds (REASONED).

One step does here what five host instructions do in the Rust one, since
the two do not do the same work. The Rust one also makes a listing, each
word disassembled in it, whether asked for or not; it copies all
statements in each round of `.compress`; and it holds operands as text,
which it reads again each time (TRACED; what each costs is not measured).
So the ratio is not one for the compiler, whose estimates above stand
until its first passes are measured.

The steps are spread out: no function takes more than 7% (MEASURED on the
first three and on ipd). Dropping a `Vec` of plain values, which walks its
elements for nothing, takes 2%.

## What the source uses that Tryst lacks

Counted by script in the code to port, without comments and unit tests,
so to within a few in a hundred:

| Rust | Uses | In Tryst |
|------|-----:|----------|
| `HashMap`, `BTreeMap` and the sets | in most modules | part 1: one ordered map in the library |
| `.clone()`, and derived `Clone`, `Eq` and `Ord` on types that hold a `Vec`, `Box` or `String` | 460 calls, 140 derives | refused by Tryst. A type becomes a number too, each distinct one held once, so equal types have equal numbers and a copy is free. The rest is written out |
| `format!` | about 800 | `format`. Some 50 use a form it lacks (`{:<16}`, `{:?}`, `{:02x}`) and take a function |
| match guards | 255 | decision 3 |
| `match` on text | about 240 arms | the names the compiler knows get fixed numbers, and the `match` is on those; elsewhere comparisons |
| `matches!` | about 240 | a `match` that gives a `bool`, or a method |
| `i128` | about 220 | see Risks |
| `let .. else` | about 165 | decision 3 |
| `Option<&T>` | about 100 | a bare borrow is refused as a type argument: an index in the `Option`, or a struct that holds a view (tryst.md 26) |
| `if let .. &&` | about 50 | a nested `if` |
| static tables that hold text, as of the instructions | 37 | comparisons from text to number. From number to text, a function that writes it to a `Writer`, or statics of trytes: a type that holds text goes in no collection, and no function returns a literal |
| structs that hold a borrow | about 20 | mostly a parameter for each thing borrowed: Tryst can hold a slice or a closure (tryst.md 26), not a struct or a map |
| type aliases | 20 | the type itself |
| `dyn Fn` | 15 | a generic closure. A function that recurses may pass its closure on, but not wrap it in a new one (tryst.md 13); those become an `enum` and a `match` |
| `include_str!` | 11 | generated Tryst, or data in an assembly file: a string in Tryst cannot span lines |
| splitting and trimming text | in the assembler and the back end | functions over `[Tryte]` in the library |
| decimal text to a `Float`, correctly rounded | 1 | ported with the assembler, then offered by the library (tryst.md 12 lists it as missing) |

The order in which a Rust `HashMap` is walked differs from run to run,
and each place that walks one was read: none lets the order reach the
output (TRACED). An ordered map is therefore a safe replacement for both
kinds.

## The owner's decisions

Each was settled as A. The others are kept for the reasons against them.

### 1. What goes first

- **A. The assembler, then the compiler** (chosen, the long-lived order).
  It is less than a quarter of the size and uses the same things: maps,
  text, a large heap, files. It shows what the library still lacks, and
  gives the first real ratio of guest steps to host instructions, before
  the large part starts. It also has a use of its own: trylobite then
  assembles its own `.s` files.
- **B. The compiler first.** The fixed point can be shown sooner, since
  it compares assembly text. But the first try of everything new is then
  on the largest program, and nothing can be built in the guest until the
  assembler follows.

### 2. How close to the Rust

- **A. The same output, byte for byte, with data structures of its own**
  (chosen). The passes, their order and their rules stay as they are, so
  that a function in Tryst can be read beside its Rust. Names become
  numbers, and tables by expression or local become a `Vec`. The output
  is the test: any program, compiled by both, must give the same
  assembly, or the same error and warnings.
- **B. Line by line.** Quickest to write, but it brings a `String` in
  each name along, and for the assembler 800 trytes a line, which does
  not fit. Tryst also refuses much of it (the table above).
- **C. A new design.** It could be smaller and faster. It loses the
  comparison with the Rust, and with it the way to tell a bug from a
  choice.

### 3. What the language gains for it

- **A. Match guards and `let .. else`, and nothing else** (chosen).
  Together they are used some 420 times. Without guards, each arm that
  has one must repeat what the later arms do, which is where a port goes
  wrong unseen. `let .. else` is a `match` the parser can write. Both
  serve every Tryst program. Stage 4 left guards out because the kernel
  had a plain rewriting for each.
- **B. Nothing.** Every use is rewritten by hand. The compiler stays a
  little smaller.
- **C. More:** type aliases, operator traits, `matches!`. Each is a
  convenience with a plain rewriting, and everything added must also be
  ported.

### 4. Where the source lives

- **A. In detrytus, `tryst/compiler/` and `tryst/asm/`** (chosen), beside
  the specification, the Rust they are compared with and the tests both
  must pass. trylobite already pins a detrytus revision (`detrytus.rev`),
  and takes these sources from it.
- **B. In trylobite,** as its other programs are. A language change is
  then always two pull requests in two repositories, and the comparison
  in CI crosses them.

### 5. What becomes of the Rust compiler

- **A. It stays, and the two are kept in step** (chosen). The host builds
  trylobite with it, in seconds. CI compiles the same programs with both
  and compares. It can also build the Tryst compiler from source alone,
  so no binary has to be trusted or kept. The price: from the fixed point
  on, each language change is written twice.
- **B. It is frozen at the fixed point.** Changes are written once, in
  Tryst, and the compiler's own source keeps to the old language so the
  Rust can still build it. But every host build that uses something new
  then runs on the emulator, minutes where it takes seconds.
- **C. It is removed.** Building anything then starts from a binary.

A can turn into B whenever the guest builds everything trylobite ships.
That is the time to ask again.

## Parts

Each part gets its own plan, and is of use without the next.

### Part 1: the ground (detrytus)

- The heap keeps a list for each small size. Large blocks go on as now.
- One ordered map in the library, which with `()` for its values is a
  set, over keys with a trait of the library's own that gives an order.
  `Ord` will not do: it cannot be derived for a type that holds a `Vec`,
  a `Box` or a `String`, nor written by hand. A lookup gives an index, or
  an `Option` of a struct that holds a view (`from self`), since an
  `Option` takes no bare slice.
- The text functions the assembler needs.
- Decision 3's two features, in the Rust compiler and tryst.md.

### Part 2: the assembler in Tryst

- `asm` to an image, with what it needs of `core`. No objects, linker or
  listings.
- It takes its files through a small trait, so the same code runs on the
  bare machine under test and in trylobite.
- Its images and errors equal the Rust one's, for every `.s`
  file of both repositories and every case of the assembler's tests.
- `bin/asm` in trylobite. It also writes a program file, the form the
  guest runs (`EXEC_MAGIC`, the size, the trytes), which trylobite's
  `tools/fs.py` makes from an image today.

### Part 3: the compiler in Tryst, to the fixed point

- Pass by pass, in the order they run: `lex`, `parse`, `load`, `resolve`,
  `check`, `exhaust`, `moves` and `exclusive`, then the lowering, the
  back end and `emit`. Each lands with a dump that both compilers write,
  and the dumps are compared, so a pass is proven before the next one
  starts.
- The fixed point, on the bare machine: Rust builds compiler 1; 1 builds
  2; 2 builds 3. The assembly of all three is the same.
- Part 3's plan changes two of these. The back end comes first, since it
  is 71% of the time (MEASURED on the assembler) and can be compared
  without any other pass. And CI runs compiler 1 only: if it writes its
  own source as the Rust does, compiler 2 is the same program, and its run
  the same run.

### Part 4: in the guest (trylobite)

- `bin/tryst`, with the library's files in its image, as now, and what
  the host's tools add to a compiled program (its start code and the
  assembly it calls).
- The guest builds the compiler and the assembler from sources on its
  disk, then builds them again with what it built. The program files
  equal the host's.
- What memory and disk that takes is written down for milestone 3's
  "Limits".

## Goals

- Byte-equal output for every Tryst program in both repositories, and the
  same message for every refused program in the compiler's tests. The
  host system's own words in an error, as for a file that cannot be read,
  are left out of the comparison.
- The compiler compiles itself in at most 50 M trytes of heap, so that a
  fifth of the space is left to grow into. A plan that sees it pass that
  stops for the owner's word. The assembler assembles the result within
  the same limit.
- The compiler compiles itself in the guest in under ten minutes, and the
  assembler assembles that in under five. The largest
  estimate for the compiler is past the first, so it is a goal to work
  for. The second holds on the bare machine, by far ("Time").
- No server, and nothing in trylobite's benchmark, runs in more steps
  because of part 1's allocator.

## Non-goals

- No new optimisation, and no change to what the compiler accepts beyond
  decision 3. A bug found on the way is fixed in both compilers, in a
  pull request of its own.
- No build driver, `/usr/src` or package: those are milestones 2 and 3.
- The kernel is not built in the guest here. Its entropy pool is still
  Rust, as are the parts of `login`, `passwd` and the SSH programs that
  use audited cryptography (stage 4, decision 3). "The new compiler
  builds everything else" waits for that design and for milestone 3, so
  the roadmap's stage 5 stays open after this.
- No separate compilation. A program is still compiled whole.
- No emulator, debugger, linker, Trice or `ll` in Tryst.

## How each step is checked

- **Against the Rust,** as above. Both are called with the same relative
  paths, since the assembly's comments name the source files. The
  programs are those of both repositories, so every feature in use is
  covered. The refused ones are in `rust/tryst/tests`.
- **The rules are broken one by one** in the Tryst, as in the ports so
  far. A break that no comparison notices gets a program that does.
- **Beyond the programs there are:** the compiler's own source, the
  largest Tryst program by far, is itself a test of both.
- **Memory and steps** in each pull request of parts 2 and 3, for the
  kernel and for fsd.
- **CI time.** Comparing everything on the emulator is slow. A pull
  request compares the small programs, and the whole set and the fixed
  point run when the compiler changes.

## Risks

- **Memory.** Whether the compiler fits turns on how much assembly its
  own source makes. Part 2 gives a first figure, from a program of the
  same kind; part 3's first passes measure the tree, and its first
  lowering the rest. If it does not hold, the choices are a more compact
  tree, or dropping each function's tree once it is lowered. A larger
  address space for a process is a change to trylobite's kernel, and the
  last resort.
- **Order hidden in names.** The back end numbers registers in the order
  their names sort as text (`rust/tc/src/alloc.rs`, `Facts`), and its
  choices follow. Names that become numbers have to keep that order, or
  the output differs.
- **Both compilers wrong alike.** The comparison cannot see a bug they
  share. The existing tests, which run what is compiled, can.
- **Wide numbers.** The Rust counts in 128 bits. A `Word` holds 42.8 and
  a `DWord` 85.6. The compiler's constant multiplication has steps up to
  six times what a `DWord` holds, and the assembler evaluates every
  expression in 128 bits, so it accepts some programs a `DWord` cannot
  follow. Part 2's plan settles this first: narrow the Rust assembler to
  a `DWord` and say so in `docs/assembler.md`, which gives no limit
  today, or port a wider number.
- **Deep expressions.** The compiler accepts 1,000 levels (#164). In
  trylobite the stack grows as it is used, and has room. On the bare
  machine it is 243 pages, 4.8 M trytes; the Rust compiler is given 8 MB,
  about 3 M trytes if all words.
- **A moving target.** Language changes during part 3 are written twice.
  It is best to make none that can wait.

## Left to the builder

- The sizes that get a list of their own, and what a `Vec` that grows
  through them costs.
- The map's structure.
- The form of the dumps, and how sources reach the compiler on the bare
  machine.
- The grouping of part 3 into pull requests.
