# Tryst stage 5: the compiler in itself

Status: design agreed with the owner, 2026-12-31: option A in each of the
five decisions below. Input to one plan for each part.
Builds on the language design (`2026-12-13-native-language-design.md`,
"Staging", stage 5), the stage 4 design
(`2026-12-24-tryst-stage-4-design.md`), `docs/tryst.md`, and trylobite's
roadmap, milestone 4 (trylobite#214).

Each figure says how it is known: MEASURED, or REASONED from what was
measured. Measured on detrytus `2828e87` and trylobite `9214c5db`, on an
Apple M3 Pro.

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
| `rust/asm/src` | 3,980 | the assembler, the linker included |
| of `rust/core/src`: `isa`, `compressed`, `trits`, part of `image` and `float` | about 2,000 | what the assembler takes from the machine: encodings, trits, images, and decimal text to a `Float` |

The library (`prelude.tst`, `library/`) is Tryst already. Trice's front
end and `detrytus ll` do not move: nothing in Tryst needs them.

The assembler is in milestone 3's list (trylobite#213). It is taken here
because a compiler in the guest is of no use without it.

## Evidence: can a compiler run in the guest?

The Rust compiler was run on the largest Tryst programs with an allocator
that counts. A block of 8-byte alignment counts 3 trytes for 8 bytes, and
text one for one.

| Input | Source lines, at most | Assembly lines | Peak, M trytes | Allocations | Host instructions |
|-------|------:|------:|------:|------:|------:|
| the kernel | 8,400 and the constants | 18,084 | 12 | 6.3 M | 5.2 G |
| fsd with tryfs | 22,400 | 27,099 | 27 | 10.8 M | 10.6 G |
| tryfs, its tests built in | 16,900 | 174,339 | 47 | 36.9 M | not taken |

### Memory: it fits, without much room

A process has 3,280 pages above its start for its image and heap: 64.6 M
trytes (trylobite `include/layout.s`, `USER_TOP`). Most of the peak is
the syntax tree: for fsd 20 M of the 27 M are there after loading, about
900 trytes for each source line.

For the compiler compiling itself (some 27,000 lines) the same rates give
a peak of about 40 M, and about 55 M with the allocator's rounding below
(REASONED). That fits, but growth would soon end it. So names are held
once and referred to by number, where the Rust holds a `String` in each
place, and the plan has a limit to hold (Goals).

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
small size needs no walk. In the same replay it takes 37 M trytes for fsd
where 27 M are live, and 17 M for the kernel where 12 M are (MEASURED).
Every Tryst program that uses the heap gains.

### Time

The emulator ran a Tryst test image at 195 M steps a second on one hart
(MEASURED). With one to three steps for each host instruction, a guess
until something is ported, fsd takes one to three minutes in the guest,
and the compiler itself two to seven. On the host the Rust compiler takes
0.7 s for fsd. So the guest can build itself, and the host should not be
made to wait for it (decision 5).

## What the source uses that Tryst lacks

Counted in the code to port, without comments, strings and unit tests:

| Rust | Uses | In Tryst |
|------|-----:|----------|
| `HashMap`, `BTreeMap` and the sets | in most modules | part 1: one ordered map in the library |
| `let .. else` | 280 | decision 3 |
| match guards | 255 | decision 3 |
| `matches!` | 236 | a `match` that gives a `bool`, or a method |
| `format!` | 788 | `format`, which exists |
| `i128` | 218 | `Word` with the checked methods, `DWord` where a product needs it; case by case |
| structs that hold a borrow | 20 | a borrow-holding type (tryst.md 26), or a parameter |
| `dyn Fn` | 15 | a generic closure. One that recurses makes a new type at each level, which tryst.md 12 limits to 64, so those become an `enum` and a `match` |
| type aliases | 20 | the type itself |
| splitting and trimming text | in the assembler and the back end | functions over `[Tryte]` in the library |
| decimal text to a `Float`, correctly rounded | 1 | ported with the assembler, and then offered by the library (tryst.md 12 lists it as missing) |

The order in which a Rust `HashMap` is walked differs from run to run, so
no output can depend on it (REASONED). An ordered map is therefore a safe
replacement for both kinds.

## The owner's decisions

Each was settled as A. The others are kept for the reasons against them.

### 1. What goes first

- **A. The assembler, then the compiler** (chosen, the long-lived
  order). It is a quarter of the size and uses the same things: maps,
  text, a large heap, files. It shows what the library still lacks, and
  gives the first real ratio of guest steps to host instructions, before
  the large part starts. It also has a use of its own: trylobite then
  assembles its own `.s` files.
- **B. The compiler first.** The fixed point can be shown sooner, since it
  compares assembly text. But the first try of everything new is then on
  the largest program, and nothing can be built in the guest until the
  assembler follows.

### 2. How close to the Rust

- **A. The same output, byte for byte, with data structures of its own**
  (chosen). The passes, their order and their rules stay as they
  are, so that a function in Tryst can be read beside its Rust. Names
  become numbers, and tables by expression or local become a `Vec`. The
  output is the test: any program, compiled by both, must give the same
  assembly, or the same error and warnings.
- **B. Line by line.** Quickest to write, but it brings 900 trytes a line
  and a `String` in each name along, with the ceiling close.
- **C. A new design.** It could be smaller and faster. It loses the
  comparison with the Rust, and with it the way to tell a bug from a
  choice.

### 3. What the language gains for it

- **A. Match guards and `let .. else`, and nothing else** (chosen).
  Together they are used 535 times. Without guards, each arm that has one
  must repeat what the later arms do, which is where a port goes wrong
  unseen. `let .. else` is a `match` the parser can write. Both serve
  every Tryst program. Stage 4 left guards out because the
  kernel had a plain rewriting for each.
- **B. Nothing.** Every use is rewritten by hand. The compiler stays a
  little smaller.
- **C. More:** type aliases, operator traits, `matches!`. Each is a
  convenience with a plain rewriting, and everything added must also be
  ported.

### 4. Where the source lives

- **A. In detrytus, `tryst/compiler/` and `tryst/asm/`** (chosen),
  beside the specification, the Rust they are compared with and the tests
  both must pass. trylobite already pins a detrytus revision
  (`detrytus.rev`), and takes these sources from it.
- **B. In trylobite,** as its other programs are. A language change is
  then always two pull requests in two repositories, and the comparison
  in CI crosses them.

### 5. What becomes of the Rust compiler

- **A. It stays, and the two are kept in step** (chosen). The host
  builds trylobite with it, in seconds. CI compiles the same programs
  with both and compares. It can also build the Tryst compiler from
  source alone, so no binary has to be trusted or kept. The price: from
  the fixed point on, each language change is written twice.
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
- An ordered map and set in the library, over keys that have `Ord`, and a
  way to key them by text.
- The text functions the assembler needs.
- Decision 3's two features, in the Rust compiler and tryst.md.

### Part 2: the assembler in Tryst

- `asm` and `link`, with what they need of `core`.
- It takes its files through a small trait, so the same code runs on the
  bare machine under test and in trylobite.
- Its images, listings and errors equal the Rust one's, for every `.s`
  file of both repositories and every case of the assembler's tests.
- `bin/asm` in trylobite.

### Part 3: the compiler in Tryst, to the fixed point

- Pass by pass, in the order they run: `lex`, `parse`, `load`, `resolve`,
  `check`, `exhaust`, `moves` and `exclusive`, then the lowering, the back
  end and `emit`. Each lands with a dump that both compilers write, and
  the dumps are compared, so a pass is proven before the next one starts.
- The fixed point, on the bare machine: Rust builds compiler 1; 1 builds
  2; 2 builds 3. The assembly of all three is the same.

### Part 4: in the guest (trylobite)

- `bin/tryst`, with the library's files in its image, as now.
- The guest builds the compiler and the assembler from sources on its
  disk, then builds them again with what it built. The images equal the
  host's.
- What memory and disk that takes is written down for milestone 3's
  "Limits".

## Goals

- Byte-equal output for every Tryst program in both repositories, and the
  same message for every refused program in the compiler's tests.
- The compiler compiles itself in at most 50 M trytes of heap, so that a
  fifth of the space is left to grow into. A plan that sees it pass that
  stops for the owner's word.
- The compiler compiles itself in the guest in under ten minutes.
- No program that uses the heap runs in more steps because of part 1's
  allocator, and trylobite's benchmark is taken before and after.

## Non-goals

- No new optimisation, and no change to what the compiler accepts beyond
  decision 3. A bug found on the way is fixed in both compilers, in a pull
  request of its own.
- No build driver, `/usr/src` or package: those are milestones 2 and 3.
- The kernel is not built in the guest here. Its entropy pool is still
  Rust, as are the parts of `login`, `passwd` and the SSH programs that
  use audited cryptography (stage 4, decision 3). "The new compiler
  builds everything else" waits for that design and for milestone 3.
- No separate compilation. A program is still compiled whole.
- No emulator, debugger, Trice or `ll` in Tryst.

## How each step is checked

- **Against the Rust,** as above. The programs are those of both
  repositories, so every feature in use is covered. The refused ones are
  in `rust/tryst/tests`.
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

- **Memory.** 55 M of 64.6 M is an estimate from other programs. Part 3's
  first two passes make the tree, and so measure it. If it does not hold,
  the choices are a more compact tree, or dropping each function's tree
  once it is lowered. A larger address space for a process is a change to
  trylobite's kernel, and the last resort.
- **Both compilers wrong alike.** The comparison cannot see a bug they
  share. The existing tests, which run what is compiled, can.
- **Undefined behaviour is not an issue, overflow is.** The Rust counts in
  64 and 128 bits, and a `Word` holds 42.8. The constants a program may
  write reach the edge of a `Word`, so each `i128` needs a look and a
  test at the edge.
- **Deep expressions.** The compiler accepts 1,000 levels (#164). In
  trylobite the stack grows as it is used, and has room; on the bare
  machine it must be measured.
- **A moving target.** Language changes during part 3 are written twice.
  It is best to make none that can wait.

## Left to the builder

- The sizes that get a list of their own, and what a `Vec` that grows
  through them costs.
- The map's structure.
- The form of the dumps, and how sources reach the compiler on the bare
  machine.
- The grouping of part 3 into pull requests.
